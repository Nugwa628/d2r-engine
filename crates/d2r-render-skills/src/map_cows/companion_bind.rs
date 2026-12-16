//! Bind Demon server start/refresh, species-specific capture and conversion commit.
use crate::map_player_hit::{can_afford_cast_mana, spend_player_mana};
use crate::map_units::{D2Seed, Unit, UnitClass, UnitKind, UnitRegistry};
use d2r_game::skills::Tsv;
use std::collections::BTreeMap;
#[path = "companion_bind_chain.rs"]
pub(super) mod chain;
pub use chain::bind_chain_frame;

#[derive(Clone, Copy, Debug)]
pub struct BindRanks {
    pub effective: i32,
    pub learned: i32,
    pub death_mark_learned: i32,
}

/// A live hostile and the incarnation/quality admitted at press. Resurrections invalidate it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BindTarget {
    pub id: u64,
    kind: usize,
    death: u64,
    class: UnitClass,
}

struct Rule {
    species: String,
    hp_below: i32,
    elite_divisor: Option<i32>,
    hp_cap: i32,
}

pub struct BindingBook {
    ordinary: BTreeMap<String, Rule>,
    unique: BTreeMap<u32, Rule>,
    mana: BTreeMap<String, String>,
    start_mana256: i32,
    chance_min: i32,
    chance_max: i32,
    physical_percent: [i32; 2],
    physical_flat: [i32; 2],
    boss: crate::map_monsters::BossTables,
}

fn compact(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != '"')
        .collect()
}

fn number_between(value: &str, before: &str, after: &str) -> Option<i32> {
    value
        .strip_prefix(before)?
        .strip_suffix(after)?
        .parse()
        .ok()
}

impl BindingBook {
    /// Each enabled monpet entry must match the installed formula family and the exact monster
    /// (or superunique) index. A missing entry, including a missing superunique override, denies.
    pub fn read(read: &dyn Fn(&str) -> Result<Vec<u8>, String>) -> Result<Self, String> {
        let table =
            |name: &str| read(&format!("data/global/excel/{name}.txt")).map(|b| Tsv::parse(&b));
        if !crate::skill_identity::retail(382) {
            return Err("Bind Demon row missing".into());
        }
        let skills = table("skills")?;
        let row = skills
            .rows
            .iter()
            .find(|r| skills.get(r, "*Id") == "382")
            .ok_or("Bind Demon row missing")?;
        let s = |k| skills.get(row, k);
        if [
            ("skill", "Bind Demon"),
            ("srvstfunc", "64"),
            ("srvdofunc", "158"),
            ("usemanaondo", ""),
            ("srvmissilea", "binddemonchannelmaker"),
            ("pettype", "binddemon"),
            ("petmax", "1"),
            ("anim", "SQ"),
            ("seqnum", "6"),
            ("TargetableOnly", "1"),
            ("LineOfSight", "4"),
        ]
        .iter()
        .any(|&(k, v)| s(k) != v)
        {
            return Err("unrecognized Bind Demon skill dispatch".into());
        }
        let integer = |k| {
            s(k).parse::<i32>()
                .map_err(|_| format!("invalid Bind Demon {k}"))
        };
        if s("passivestat3") != "damagepercent"
            || compact(s("passivecalc3")) != "(ln56+(skill('DemonicMastery'.ln21)))"
            || s("passivestat9") != "item_normaldamage"
            || s("passivecalc9") != "ln43"
        {
            return Err("unrecognized bound physical damage formula".into());
        }
        for (key, expr) in [
            ("calc2", "(lvl>=5)?5:0"),
            ("calc3", "(lvl>=10)?6:0"),
            ("calc4", "(lvl>=15)?27:0"),
            ("calc5", "(lvl>=20)?30:0"),
        ] {
            if compact(s(key)) != expr {
                return Err("unknown bound affix progression".into());
            }
        }
        let text = |n: &str| {
            read(&format!("data/global/excel/{n}.txt"))
                .map(|v| String::from_utf8_lossy(&v).into_owned())
        };
        let monstats = text("monstats")?;
        let superuniques = text("superuniques")?;
        let boss = crate::map_monsters::BossTables::parse(
            &superuniques,
            &text("monumod")?,
            &monstats,
            &text("monlvl")?,
            Some(&text("difficultylevels")?),
        );
        let mut book = Self {
            boss,
            ordinary: BTreeMap::new(),
            unique: BTreeMap::new(),
            mana: ["mana", "lvlmana", "minmana", "manashift"]
                .map(|k| (k.to_owned(), s(k).to_owned()))
                .into_iter()
                .collect(),
            start_mana256: integer("startmana")?
                .checked_mul(256)
                .ok_or("Bind Demon startmana overflow")?,
            chance_min: integer("Param3")?,
            chance_max: integer("Param4")?,
            physical_percent: [integer("Param5")?, integer("Param6")?],
            physical_flat: [integer("Param13")?, integer("Param14")?],
        };
        let pets = table("monpet")?;
        let monsters = Tsv::parse(monstats.as_bytes());
        let specials = Tsv::parse(superuniques.as_bytes());
        for row in &pets.rows {
            let p = |k| pets.get(row, k);
            if p("bindchancecalc").is_empty() {
                continue;
            }
            let invalid = || format!("unrecognized monpet rule for {}", p("monster"));
            let hp_below = number_between(
                &compact(p("bindchancecalc")),
                "(pcl1*pcl2*(hpct<",
                "))?(pcl3+pcl4):0",
            )
            .filter(|n| (1..=100).contains(n))
            .ok_or_else(invalid)?;
            if compact(p("calc1")) != "((sksrc('BindDemon'.sctk)%12)==0)"
                || compact(p("calc3")) != "sksrc('BindDemon'.dm34)+(sksrc('DeathMark'.blvl))"
                || compact(p("calc5")) != "stat('maxhp'.accr)/256"
                || p("BoundStat1") != "maxhp"
                || !p("BoundStat2").is_empty()
            {
                return Err(invalid());
            }
            let cap = compact(p("BoundCalc1"));
            let hp_cap: i32 = cap
                .strip_prefix("((pcl5>")
                .and_then(|s| s.split_once(')'))
                .and_then(|(n, _)| n.parse().ok())
                .filter(|&n| n > 0)
                .ok_or_else(invalid)?;
            if cap
                != format!(
                    "((pcl5>{hp_cap})?(min(pcl5,{hp_cap}+({}*(stat('monster_playercount'.accr)-1)))):pcl5)",
                    hp_cap / 20
                )
            {
                return Err(invalid());
            }
            let index: u32 = p("*index").parse().map_err(|_| invalid())?;
            let name = p("monster");
            let (species, divisor) = match compact(p("calc2")).as_str() {
                "(sksrc('BindDemon'.blvl)>=20)?1:0" => {
                    let su = specials
                        .rows
                        .iter()
                        .find(|r| {
                            specials.get(r, "Superunique") == name
                                && specials.get(r, "hcIdx") == p("*index")
                        })
                        .ok_or_else(invalid)?;
                    let divisor = number_between(&compact(p("calc4")), "(100-hpct)/", "")
                        .filter(|&n| n > 0)
                        .ok_or_else(invalid)?;
                    (specials.get(su, "Class"), Some(divisor))
                }
                "(sksrc('BindDemon'.blvl)>=(((elte==1)+(elte==4))?15:((elte==2)?10:0)))"
                    if compact(p("calc4"))
                        == "((100-hpct)/((elte==1+elte==4)?20:((elte==2)?10:5)))" =>
                {
                    (name, None)
                }
                _ => return Err(invalid()),
            };
            if !monsters.rows.iter().any(|r| {
                monsters.get(r, "Id") == species
                    && monsters.get(r, "demon") == "1"
                    && (divisor.is_some() || monsters.get(r, "*hcIdx") == p("*index"))
            }) {
                return Err(invalid());
            }
            let rule = Rule {
                species: species.to_owned(),
                hp_below,
                elite_divisor: divisor,
                hp_cap,
            };
            let previous = if divisor.is_some() {
                book.unique.insert(index, rule)
            } else {
                book.ordinary.insert(name.to_owned(), rule)
            };
            if previous.is_some() {
                return Err(invalid());
            }
        }
        if book.ordinary.is_empty() {
            return Err("no installed Bind Demon species".into());
        }
        Ok(book)
    }

    fn rule(&self, u: &Unit) -> Option<&Rule> {
        let rule = match u.class {
            UnitClass::SuperUnique(i) => self.unique.get(&i)?,
            _ => self.ordinary.get(&u.monstats)?,
        };
        (u.monstats == rule.species).then_some(rule)
    }

    pub fn target(&self, u: &Unit, rank: BindRanks) -> Result<BindTarget, String> {
        if !u.targetable() || u.hp256 <= 0 || u.hp_max <= 0 || self.rule(u).is_none() {
            return Err("no bindable living demon".into());
        }
        let minimum = match u.class {
            UnitClass::SuperUnique(_) => 20,
            UnitClass::Unique | UnitClass::Minion => 15,
            UnitClass::Champion => 10,
            UnitClass::Normal => 0,
        };
        if rank.learned < minimum || rank.effective < 1 || rank.death_mark_learned < 0 {
            return Err("Bind Demon rank requirement".into());
        }
        Ok(BindTarget {
            id: u.id,
            death: u.corpse_death,
            kind: u.kind,
            class: u.class,
        })
    }

    fn resolve<'a>(
        &self,
        reg: &'a UnitRegistry,
        h: BindTarget,
        ranks: BindRanks,
    ) -> Option<&'a Unit> {
        let u = reg.unit(h.id)?;
        (self.target(u, ranks).ok()? == h && reg.kind(u.kind).monstats == u.monstats).then_some(u)
    }

    pub fn admit(
        &self,
        h: BindTarget,
        ranks: BindRanks,
        reg: &UnitRegistry,
    ) -> Result<(), String> {
        self.resolve(reg, h, ranks)
            .ok_or("Bind Demon target changed")?;
        let cost = crate::classfx::cast_mana_cost256(&self.mana, ranks.effective)?;
        if can_afford_cast_mana(cost.max(self.start_mana256)) != Some(true) {
            return Err("insufficient Bind Demon start mana".into());
        }
        Ok(())
    }

    pub(super) fn apply_affixes(
        &self,
        u: &mut Unit,
        k: &UnitKind,
        rank: i32,
    ) -> Result<(), String> {
        use crate::map_monsters::{UModInit, umod_init};
        if rank >= 15 {
            return Err("bound Spectral Hit and aura attacks unavailable".into());
        }
        if rank < 5 {
            return Ok(());
        }
        let t = &self.boss;
        let init = UModInit {
            umods: &t.umods,
            kind_resist: k.resist,
            base_level: *t
                .levels
                .get(&u.monstats)
                .ok_or("bound monster level missing")?,
            monlvl_dm: &t.monlvl_dm,
            difficulty: t.difficulty,
            champion: false,
            champion_dmg_bonus: t.champion_dmg_bonus,
            velocity: *t
                .velocities
                .get(&u.monstats)
                .ok_or("bound monster velocity missing")?,
        };
        for (level, id) in [(5, 5), (10, 6)] {
            if rank >= level && !u.umods.contains(&id) {
                // The bind function requests assignment with unique flag one. The original
                // initializer sets the unique bit and calls the corresponding modifier with one.
                umod_init(u, id, true, &init)?;
                u.umods.push(id);
                if u.class == UnitClass::Normal {
                    u.class = UnitClass::Unique;
                }
            }
        }
        Ok(())
    }

    pub(super) fn physical(&self, strikes: &mut super::DonorStrikes, rank: i32, unit_percent: i32) {
        let linear = |p: [i32; 2]| i64::from(p[0]) + i64::from(rank - 1) * i64::from(p[1]);
        strikes.flat256 = linear(self.physical_flat) * 256;
        strikes.percent = linear(self.physical_percent) + i64::from(unit_percent);
    }

    fn chance(&self, rule: &Rule, u: &Unit, rank: BindRanks) -> i32 {
        let pct = (i64::from(u.hp256) * 100 / (i64::from(u.hp_max) * 256)).clamp(0, 100) as i32;
        if pct >= rule.hp_below {
            return 0;
        }
        // Installed moncode postfix evaluates ((elte == (1 + elte)) == 4) to false.
        let divisor = rule
            .elite_divisor
            .unwrap_or(if u.class == UnitClass::Champion {
                10
            } else {
                5
            });
        let level = i64::from(rank.effective);
        let growth = 110 * level / (level + 6);
        let base = (i64::from(self.chance_min)
            + growth * (i64::from(self.chance_max) - i64::from(self.chance_min)) / 100)
            .min(i64::from(self.chance_max));
        (base + i64::from(rank.death_mark_learned) + i64::from((100 - pct) / divisor))
            .clamp(0, i64::from(i32::MAX)) as i32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindProgress {
    Holding,
    Bound,
    Ended,
}

pub struct BindChannel {
    target: BindTarget,
    ranks: BindRanks,
    tick: u32,
    elapsed: f64,
    debit: i32,
    state: BindProgress,
}

impl BindChannel {
    pub(super) fn effective_rank(&self) -> i32 {
        self.ranks.effective
    }

    pub fn open(
        book: &BindingBook,
        target: BindTarget,
        ranks: BindRanks,
        reg: &UnitRegistry,
    ) -> Result<Self, String> {
        book.admit(target, ranks, reg)?;
        let debit = crate::classfx::cast_mana_cost256(&book.mana, ranks.effective)?;
        if !pay(debit) {
            return Err("Bind Demon initial debit declined".into());
        }
        Ok(Self {
            target,
            ranks,
            tick: 1,
            elapsed: 0.,
            debit,
            state: BindProgress::Holding,
        })
    }

    pub fn advance(
        &mut self,
        book: &BindingBook,
        reg: &mut UnitRegistry,
        held: Option<BindTarget>,
        dt: f32,
        seed: &mut D2Seed,
        publish: impl FnMut(&Unit, &UnitKind, i32) -> bool,
    ) -> BindProgress {
        self.advance_with(book, reg, held, dt, seed, pay, publish)
    }

    fn advance_with(
        &mut self,
        book: &BindingBook,
        reg: &mut UnitRegistry,
        held: Option<BindTarget>,
        dt: f32,
        seed: &mut D2Seed,
        mut charge: impl FnMut(i32) -> bool,
        mut publish: impl FnMut(&Unit, &UnitKind, i32) -> bool,
    ) -> BindProgress {
        if self.state != BindProgress::Holding {
            return self.state;
        }
        let expiry = if self.tick == 1 {
            20.0 / 25.0
        } else {
            7.0 / 25.0
        };
        let elapsed = self.elapsed + f64::from(dt);
        if held != Some(self.target)
            || !dt.is_finite()
            || dt < 0.
            || elapsed >= expiry
            || book.resolve(reg, self.target, self.ranks).is_none()
        {
            self.state = BindProgress::Ended;
            return self.state;
        }
        self.elapsed = elapsed;
        // Nominal held input every two classic game frames. The published channel costs and
        // once-per-second roll match 12 of these refreshes, independently of display framerate.
        const REFRESH: f64 = 2. / 25.;
        while self.elapsed + f64::from(f32::EPSILON) >= REFRESH {
            self.elapsed = (self.elapsed - REFRESH).max(0.);
            if !charge(self.debit) {
                self.state = BindProgress::Ended;
                break;
            }
            self.tick = self.tick.wrapping_add(1);
            if self.tick % 12 != 0 {
                continue;
            }
            let u = book
                .resolve(reg, self.target, self.ranks)
                .expect("registry exclusively held since validation");
            let rule = book.rule(u).expect("validated monpet entry");
            let chance = book.chance(rule, u, self.ranks);
            if chance <= 0 || seed.roll_limited(100) as i32 > chance {
                continue;
            }
            // The publisher must return true only after registering the original AI and stats.
            // It borrows the hostile so failure leaves the original identity intact.
            if publish(u, reg.kind(u.kind), u.hp_max.min(rule.hp_cap)) {
                let removed = reg.remove(self.target.id);
                debug_assert!(removed);
                self.state = BindProgress::Bound;
            } else {
                self.state = BindProgress::Ended;
            }
            break;
        }
        self.state
    }
}

fn pay(amount: i32) -> bool {
    spend_player_mana(amount).is_some_and(|(_, _, ok)| ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    const RANK: BindRanks = BindRanks {
        effective: 1,
        learned: 1,
        death_mark_learned: 0,
    };

    fn registry(name: &str, class: UnitClass) -> (UnitRegistry, u64) {
        let mut reg = UnitRegistry::new();
        let mut kind = UnitKind::hell_bovine();
        kind.monstats = name.into();
        let k = reg.add_kind(kind);
        let id = reg.spawn_class(k, [0.; 3], 0., class);
        let u = reg.unit_mut(id).unwrap();
        u.hp = 100;
        u.hp_max = 100;
        u.hp256 = 100 << 8;
        (reg, id)
    }

    #[test]
    #[ignore = "requires D2R_GAME_FILES with installed Fallen assets"]
    fn installed_bound_fallen_converts_and_hits() {
        use super::super::{Roster, SupportFrame};
        use crate::{map_cows::Cows, map_monsters as mm, map_units as units};
        // Installed mana and damage share a process-lifetime player. Isolate this ordinary
        // admission test so unrelated hostile damage tests retain their original runtime.
        const IN_CHILD: &str = "D2R_BOUND_FALLEN_TEST_CHILD";
        if std::env::var_os(IN_CHILD).is_none() {
            let module = module_path!().split_once("::").unwrap().1;
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    &format!("{module}::installed_bound_fallen_converts_and_hits"),
                    "--nocapture",
                ])
                .env(IN_CHILD, "1")
                .output()
                .expect("isolated installed test process");
            let stdout = String::from_utf8_lossy(&result.stdout);
            assert!(
                result.status.success() && stdout.contains("1 passed"),
                "{stdout}\n{}",
                String::from_utf8_lossy(&result.stderr)
            );
            return;
        }
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());
        let excel = |s: &str| {
            String::from_utf8_lossy(&read(&format!("data/global/excel/{s}.txt")).unwrap())
                .into_owned()
        };
        let mon = excel("monstats");
        let ms2 = excel("monstats2");
        let ml = excel("monlvl");
        let skills = excel("skills");
        let missiles = excel("missiles");
        let mut k =
            mm::kind_from_tables(UnitKind::blank("fallen1", "fallen1"), &mon, &ms2).0;
        mm::apply_hp_tables(&mut k, &mon, &ml);
        mm::apply_resist_tables(&mut k, &mon);
        let ad = units::animdata_records(&read("data/global/animdata.d2").unwrap()).unwrap();
        k.hit_frames = units::hit_frames_from_animdata(&k, &ad).0;
        mm::kind_skills(&mut k, &mon, &skills, &excel("monseq"), &missiles);
        let (_original, mut loaded) = Cows::load_kinds(&read, vec![k], 1);
        let k = loaded.pop().expect("original Fallen body and clips");
        let mut reg = UnitRegistry::new();
        reg.set_damage_tables(
            Some(mm::damage_tables(&skills, &missiles, None, 1).unwrap()),
            D2Seed::for_unit(42, 3),
        );
        let index = reg.add_kind(k);
        let mut roster = Roster::new(vec![], 42);
        roster.load_revives(&read, 1);
        roster.load_binding(&read);
        struct Cells(u16);
        impl d2r_game::path::PathGrid for Cells {
            fn mask(&self, _: d2r_game::path::Cell) -> u16 {
                self.0
            }
        }
        crate::map_player_hit::note_tables_from(&read);
        crate::map_player_hit::select_player_mana_class("Warlock");
        crate::map_player_hit::with_player(42, |_| ()).unwrap();
        let chain_events = || {
            crate::map_particles::castapi::take_life_events()
                .into_iter()
                .filter(|l| l.skill == 382 && l.missile == "binddemonchannel")
                .map(|l| l.world)
                .collect::<Vec<_>>()
        };
        chain_events();
        let book = BindingBook::read(&read).unwrap();
        let origin = [24., 0., 24.];
        let caster = [16., 0., 22.];
        let mut previous = None;
        for _ in 0..2 {
            let id = reg.spawn(index, origin, 0.3);
            let u = reg.unit_mut(id).unwrap();
            u.hp_max = 100;
            u.hp = 50;
            u.hp256 = 50 << 8;
            let components = u.components;
            let h = book.target(u, RANK).unwrap();
            assert!(
                roster
                    .bind_open_at(
                        &reg,
                        h,
                        caster,
                        &Cells(d2r_game::path::mask::DOOR),
                        RANK
                    )
                    .is_err()
            );
            assert!(chain_events().is_empty());
            assert_eq!(crate::classfx::take_bind_demon_opening(), None);
            roster
                .bind_open_at(&reg, h, caster, &Cells(0), RANK)
                .unwrap();
            assert_eq!(crate::classfx::take_bind_demon_opening(), Some([caster, origin]));
            roster
                .bind_open_at(&reg, h, caster, &Cells(0), RANK)
                .unwrap();
            assert_eq!(crate::classfx::take_bind_demon_opening(), None);
            assert_eq!(
                chain_events(),
                [origin],
                "one original linked-missile cue per admitted opener"
            );
            roster.bind_interrupt();
            assert_eq!(crate::classfx::take_bind_demon_opening(), None);
            assert_eq!(
                roster.bind_step(&mut reg, true, caster, &Cells(0), 0.08),
                BindProgress::Ended
            );
            assert!(chain_events().is_empty());
            let mut channel = BindChannel {
                target: h,
                ranks: RANK,
                tick: 11,
                elapsed: 0.,
                debit: 200,
                state: BindProgress::Holding,
            };
            let mut seed = D2Seed { lo: 0, hi: 0 };
            assert_eq!(
                channel.advance_with(
                    &book,
                    &mut reg,
                    Some(h),
                    0.08,
                    &mut seed,
                    |n| n == 200,
                    |u, k, cap| roster.publish_bound(&book, u, k, cap, 1).is_ok()
                ),
                BindProgress::Bound
            );
            assert!(reg.unit(id).is_none());
            assert_eq!(roster.pets.len(), 1);
            let friendly = roster.actors.unit(roster.pets[0].id).unwrap();
            assert_eq!(
                (
                    friendly.monstats.as_str(),
                    friendly.components,
                    friendly.facing,
                    friendly.hp,
                    friendly.hp_max
                ),
                ("fallen1", components, 0.3, 100, 100)
            );
            if let Some(old) = previous {
                assert!(!roster.active(old | super::super::FRIENDLY_BIT));
                assert_eq!(
                    roster.actors.unit(old).unwrap().mode,
                    units::UnitMode::Death
                );
            }
            previous = Some(friendly.id);
        }
        let other = reg.spawn(index, [32., 0., 24.], 0.);
        let u = reg.unit_mut(other).unwrap();
        u.hp_max = 1000;
        u.hp = 1000;
        u.hp256 = 1000 << 8;
        let grid = d2r_game::walkability::CollisionGrid {
            width: 128,
            height: 128,
            flags: vec![0; 128 * 128],
            known: vec![1; 128 * 128],
            sha256: String::new(),
        };
        let mut support = SupportFrame::default();
        for _ in 0..1500 {
            roster.tick(
                &mut reg,
                &grid,
                origin,
                1. / 60.,
                false,
                &|_, _| Some(0.),
                &mut support,
            );
            if reg.unit(other).unwrap().hp < 1000 {
                break;
            }
        }
        assert!(
            reg.unit(other).unwrap().hp < 1000,
            "source Fallen AI must land its original attack"
        );
        roster.clear();
        assert!(roster.pets.is_empty() && roster.actors.units().is_empty());
    }

    #[test]
    #[ignore = "requires D2R_GAME_FILES with installed tables"]
    fn installed_bind_demon_rules_and_channel() {
        let files = d2r_assets::gamefiles::require();
        let book = BindingBook::read(&|p| files.read(p).map_err(|e| e.to_string())).unwrap();
        assert_eq!((book.ordinary.len(), book.unique.len()), (149, 22));
        let mut strikes = super::super::DonorStrikes {
            base256: [[256, 512], [1280, 1536]], flat256: 0, percent: 0,
        };
        book.physical(&mut strikes, 1, 13);
        for slot in 0..2 {
            for aura in [0, 40, 230] {
                let expected = strikes.base256[slot].map(|d| {
                    (i64::from(d) + i64::from(book.physical_flat[0]) * 256)
                        * i64::from(100 + book.physical_percent[0] + 13 + aura) / 100
                });
                assert_eq!(strikes.range(slot, aura).map(i64::from), expected);
            }
        }
        assert_eq!(book.start_mana256, 2304);
        assert_eq!(
            crate::classfx::cast_mana_cost256(&book.mana, 1).unwrap(),
            200
        );
        let (mut reg, id) = registry("fallen1", UnitClass::Normal);
        let h = book.target(reg.unit(id).unwrap(), RANK).unwrap();
        let fresh = || BindChannel {
            target: h,
            ranks: RANK,
            tick: 1,
            elapsed: 0.,
            debit: 200,
            state: BindProgress::Holding,
        };
        let mut seed = D2Seed { lo: 0, hi: 24 };
        let initial = seed;
        let mut channel = fresh();
        let mut paid = 200; // opening refresh
        for _ in 0..11 {
            assert_eq!(
                channel.advance_with(
                    &book,
                    &mut reg,
                    Some(h),
                    0.08,
                    &mut seed,
                    |n| {
                        paid += n;
                        true
                    },
                    |_, _, _| panic!("full health")
                ),
                BindProgress::Holding
            );
        }
        assert_eq!((paid, channel.tick, seed), (2400, 12, initial));
        let u = reg.unit_mut(id).unwrap();
        u.hp_max = 15000;
        u.hp = 11250;
        u.hp256 = u.hp << 8;
        assert_eq!(book.chance(book.rule(u).unwrap(), u, RANK), 24);
        let mut rejected = fresh();
        rejected.tick = 11;
        assert_eq!(
            rejected.advance_with(
                &book,
                &mut reg,
                Some(h),
                0.08,
                &mut seed,
                |_| true,
                |_, _, _| false
            ),
            BindProgress::Ended
        );
        assert!(reg.unit(id).is_some());
        let mut retry = fresh();
        retry.tick = 11;
        seed = initial;
        assert_eq!(
            retry.advance_with(
                &book,
                &mut reg,
                Some(h),
                0.08,
                &mut seed,
                |_| true,
                |u, k, cap| u.id == id && k.monstats == "fallen1" && cap == 12000
            ),
            BindProgress::Bound
        );
        assert!(reg.unit(id).is_none());
        assert_eq!(
            retry.advance_with(
                &book,
                &mut reg,
                Some(h),
                0.08,
                &mut seed,
                |_| panic!(),
                |_, _, _| panic!()
            ),
            BindProgress::Bound
        );

        let (mut reg, id) = registry("fallen1", UnitClass::Normal);
        let target = book.target(reg.unit(id).unwrap(), RANK).unwrap();
        let active = || BindChannel {
            target,
            ranks: RANK,
            tick: 2,
            elapsed: 0.,
            debit: 200,
            state: BindProgress::Holding,
        };
        let mut stopped = active();
        assert_eq!(
            stopped.advance_with(
                &book,
                &mut reg,
                None,
                0.,
                &mut seed,
                |_| panic!(),
                |_, _, _| panic!()
            ),
            BindProgress::Ended
        );
        let mut expired = active();
        assert_eq!(
            expired.advance_with(
                &book,
                &mut reg,
                Some(target),
                0.29,
                &mut seed,
                |_| panic!(),
                |_, _, _| panic!()
            ),
            BindProgress::Ended
        );
        let mut unpaid = active();
        assert_eq!(
            unpaid.advance_with(
                &book,
                &mut reg,
                Some(target),
                0.08,
                &mut seed,
                |_| false,
                |_, _, _| panic!()
            ),
            BindProgress::Ended
        );
        let mut stale = active();
        reg.unit_mut(id).unwrap().corpse_death += 1;
        assert_eq!(
            stale.advance_with(
                &book,
                &mut reg,
                Some(target),
                0.08,
                &mut seed,
                |_| panic!(),
                |_, _, _| panic!()
            ),
            BindProgress::Ended
        );

        let (reg, id) = registry("fallen2", UnitClass::SuperUnique(3));
        let u = reg.unit(id).unwrap();
        assert!(
            book.target(
                u,
                BindRanks {
                    effective: 50,
                    learned: 19,
                    ..RANK
                }
            )
            .is_err()
        );
        assert!(
            book.target(
                u,
                BindRanks {
                    effective: 20,
                    learned: 20,
                    ..RANK
                }
            )
            .is_ok()
        );
        let (reg, id) = registry("fallen1", UnitClass::SuperUnique(3));
        assert!(
            book.target(
                reg.unit(id).unwrap(),
                BindRanks {
                    effective: 20,
                    learned: 20,
                    ..RANK
                }
            )
            .is_err()
        );
    }
}
