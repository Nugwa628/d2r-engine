//! The Druid's spirits and scavengers never issue a melee attack.
use super::*;
use crate::corpse;
use crate::map_player_hit as hero;
use d2r_game::missile_unit_hit::eval_skill_calc;

#[derive(Clone, Copy, Debug, Default)]
pub struct Aura {
    pub radius: i32,
    pub life_percent: i32,
    pub damage_percent: i32,
    pub attack_rate_percent: i32,
    pub retaliation256: i32,
    /// CL1.skill-226: the spirit's own life percent from its summon skill `calc1` (SrvDo119), applied once at spawn.
    pub summon_life_percent: i32,
}
static HERO_AURA: LazyLock<Mutex<Aura>> = LazyLock::new(|| Mutex::new(Aura::default()));
pub fn hero_aura() -> Aura {
    *HERO_AURA.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Copy, Debug)]
pub struct Recycler {
    pub skill: u32,
    pub percent: i32,
    pub radius: i32,
    pub delay: f32,
    pub repeat: f32,
}

pub fn support_attack(
    id: u32,
    skill: &[String],
    skills: &Tsv,
    mon: &[String],
    monsters: &Tsv,
    missiles: &Tsv,
    lvl: i32,
) -> Option<Attack> {
    if !crate::skill_identity::retail(id) {
        return None;
    }
    let s = |key: &str| skills.get(skill, key);
    let n = |key: &str| monsters.get(mon, key).parse::<i32>().ok();
    let vine = matches!(id, 231 | 241);
    let ability = s(if vine { "sumskill2" } else { "sumskill1" });
    if ability.is_empty() || s(if vine { "sumsk2calc" } else { "sumsk1calc" }) != "lvl" {
        return None;
    }
    let row = skills
        .rows
        .iter()
        .find(|r| skills.get(r, "skill") == ability)?;
    let a = |key: &str| skills.get(row, key);
    let params = std::array::from_fn(|i| a(&format!("Param{}", i + 1)).parse().unwrap_or(0));
    let calc = |key: &str| eval_skill_calc(a(key), &params, lvl, &|_| None).ok();
    let radius = calc("aurarangecalc")?;
    if vine {
        if monsters.get(mon, "AI") != "CycleOfLife" || monsters.get(mon, "Skill1") != ability {
            return None;
        }
        let delay = missiles
            .rows
            .iter()
            .find(|r| missiles.get(r, "Missile") == a("srvmissilea"))?;
        let frames = |k: &str| missiles.get(delay, k).parse::<i32>().ok();
        let skill = a("*Id").parse().ok()?;
        if !crate::skill_identity::retail(skill) {
            return None;
        }
        return Some(Attack::Recycle(Recycler {
            skill,
            percent: calc(if skill == 307 { "calc1" } else { "calc2" })?,
            radius: radius.clamp(5, 50).min(n("aip2")?),
            delay: (frames("Range")? - frames("Param1")?) as f32 / 25.,
            repeat: n("aip1")? as f32 / 25.,
        }));
    }
    // The recipient rules in companion_spirit_aura.rs follow this aura filter (player | monster | not in town | aligned).
    if monsters.get(mon, "AI") != "Totem"
        || a("srvdofunc") != "65"
        || a("aurafilter") != super::spirit_aura::SPIRIT_AURA_FILTER
        || s("srvdofunc") != "119"
    {
        return None;
    }
    // SrvDo119 then SetSummonPassiveStats: the summon skill's own calc1 at the cast level is the spirit's life percent.
    let summon_params = std::array::from_fn(|i| s(&format!("Param{}", i + 1)).parse().unwrap_or(0));
    let mut aura = Aura {
        radius,
        summon_life_percent: eval_skill_calc(s("calc1"), &summon_params, lvl, &|_| None).ok()?,
        ..Default::default()
    };
    match (id, a("aurastat1")) {
        (226, "item_maxhp_percent") => aura.life_percent = calc("aurastatcalc1")?,
        (236, "item_tohit_percent") if a("aurastat2") == "damagepercent" => {
            aura.attack_rate_percent = calc("aurastatcalc1")?;
            aura.damage_percent = calc("aurastatcalc2")?;
        }
        (246, "item_attackertakesdamage") if a("aurastatcalc1") == "edmn" => {
            let lev = std::array::from_fn(|i| a(&format!("EMinLev{}", i + 1)).parse().unwrap_or(0));
            aura.retaliation256 = (a("EMin").parse::<i32>().ok()?
                + units::level_bonus(lvl, lev))
                << a("HitShift").parse::<i32>().ok()?;
        }
        _ => return None,
    }
    Some(Attack::Aura(aura))
}

#[derive(Default)]
pub struct SupportFrame {
    pub needs_life: bool,
    pub needs_mana: bool,
    pub heal_life_percent: i32,
    pub heal_mana_percent: i32,
    pub aura: Aura,
    pub melee_attackers: Vec<u64>,
    pub chills: Vec<(u64, String, i32, i32)>,
    pub blood_owner_life: Option<hero::PlayerLife>,
    pub blood_owner_gain256: i32,
    pub(super) life_tap_cues: Vec<(units::HeroCurseRecipient, [f32; 3])>,
    pub(super) life_tap_player: Vec<(i32, [f32; 3])>,
}
impl SupportFrame {
    pub fn read(cursor: &mut u64) -> Self {
        let life = hero::player_life();
        Self {
            needs_life: life.is_some_and(|p| p.life256 > 0 && p.life256 < p.max256),
            blood_owner_life: life,
            needs_mana: hero::current_player_mana().is_some_and(|p| p.current256 < p.max256),
            melee_attackers: hero::take_player_hits(cursor)
                .into_iter()
                .filter(|h| h.melee && h.damage256 > 0)
                .map(|h| h.attacker)
                .collect(),
            ..Default::default()
        }
    }
    pub(super) fn blood_golem_heal(&mut self, pet: &mut units::Unit, cap256: i32, gain: i32, owner_pct: i32, owner_pos: [f32;3]) {
        let Some(owner) = self.blood_owner_life else { return };
        if gain <= 0 || owner.life256 <= 0 || !pet.live() { return; }
        let owner_room = (owner.max256 - owner.life256 - self.blood_owner_gain256).max(0);
        let first = units::apply_ratio(gain, owner_pct, 100).min(owner_room);
        let pet_gain = (gain - first).min((cap256 - pet.hp256).max(0));
        pet.hp256 += pet_gain;
        pet.hp = pet.hp256 >> 8;
        self.blood_owner_gain256 += (gain - pet_gain).min(owner_room);
        self.life_tap_cues.push((units::HeroCurseRecipient::Companion(pet.id | FRIENDLY_BIT), pet.pos));
        if owner_pct > 0 {
            self.life_tap_cues.push((units::HeroCurseRecipient::Player, owner_pos));
        }
    }
    pub(super) fn apply_player_recovery(&self, life: &mut i32, max: i32) -> bool {
        if *life <= 0 || max <= 0 { return false; }
        for &(heal, _) in &self.life_tap_player {
            *life = life.saturating_add(heal).min(max);
        }
        true
    }
    pub fn publish(&self, seed: u64) {
        for &(owner, pos) in &self.life_tap_cues {
            crate::classfx::life_tap_healed(owner, pos);
        }
        if !self.life_tap_player.is_empty() {
            let accepted = hero::with_player(seed, |p| self.apply_player_recovery(&mut p.life256,p.max256));
            if accepted == Some(true) {
                for &(_, pos) in &self.life_tap_player {
                    crate::classfx::life_tap_healed(units::HeroCurseRecipient::Player, pos);
                }
            }
        }
        *HERO_AURA.lock().unwrap_or_else(|e| e.into_inner()) = self.aura;
        for (id, skill, frames, effect) in &self.chills {
            crate::map_particles::hitend::skill_chill_now(*id, skill, *frames, *effect);
        }
        static OAK: Mutex<i32> = Mutex::new(0);
        let mut prior = OAK.lock().unwrap_or_else(|e| e.into_inner());
        if *prior != 0 || self.aura.life_percent != 0 || self.heal_life_percent > 0 || self.blood_owner_gain256 > 0 {
            hero::with_player(seed, |p| {
                if p.life256 > 0 {
                    p.life256 = p.life256.saturating_add(self.blood_owner_gain256).min(p.max256);
                }
                let base = p.max256 - *prior;
                let bonus = units::apply_ratio(base, self.aura.life_percent, 100);
                if *prior != bonus {
                    let old = p.max256;
                    p.max256 = base + bonus;
                    p.life256 =
                        units::apply_ratio(p.life256, p.max256, old.max(1)).min(p.max256);
                    *prior = bonus;
                }
                if self.heal_life_percent > 0 && p.life256 > 0 {
                    let max = p.max256 >> 8;
                    p.life256 = ((p.life256 >> 8)
                        + units::apply_ratio(max, self.heal_life_percent, 100))
                    .min(max)
                        << 8;
                }
            });
        }
        if self.heal_mana_percent > 0 {
            if let Some(mana) = hero::current_player_mana() {
                let max = mana.max256 >> 8;
                let next = ((mana.current256 >> 8)
                    + units::apply_ratio(max, self.heal_mana_percent, 100))
                .min(max)
                    << 8;
                hero::restore_player_mana((next - mana.current256).max(0));
            }
        }
    }
}

impl Roster {
    pub(super) fn advance_actor_frames(&mut self, dt: f32, regen_off: bool) {
        let golem = self.pets.iter().find(|pet| pet.golem_regen256 > 0);
        // A poison list expires before the regen event on its last frame. Capture its
        // expiry before step_frames removes it, including when a tick spans that frame.
        let prior = self.actors.frame;
        let blocked_until = golem.and_then(|pet| self.actors.poisoned_until(pet.id));
        self.actors.step_frames(dt);
        let frames = self.actors.frame.saturating_sub(
            prior.max(blocked_until.unwrap_or(0).saturating_sub(1)),
        );
        let Some(pet) = golem.filter(|_| !regen_off && frames > 0) else { return };
        let Some(unit) = self.actors.unit_mut(pet.id) else { return };
        if !unit.live() || unit.no_regen || unit.hp256 <= 0 || unit.hp256 >= pet.max_life256 { return }
        let ticks = i32::try_from(frames).unwrap_or(i32::MAX);
        let gain = pet.golem_regen256.saturating_mul(ticks);
        unit.hp256 = unit.hp256.saturating_add(gain).min(pet.max_life256);
        unit.hp = unit.hp256 >> 8;
    }
}

pub(super) fn recycler_target(
    enemies: &UnitRegistry,
    own: [f32; 2],
    spec: Recycler,
) -> Option<(corpse::CorpseHandle, [f32; 3])> {
    enemies
        .units()
        .iter()
        .filter_map(|u| {
            let h = corpse::handle_for(enemies, spec.skill, u.id)?;
            let d = nav::source_distance(nav::cell_of(own), nav::cell_of(xz(u.pos)));
            (d <= spec.radius).then_some((d, h, u.pos))
        })
        .min_by_key(|(d, h, _)| (*d, h.id))
        .map(|(_, h, p)| (h, p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "uses the installed Blood Golem rows, actor and attack action"]
    fn installed_blood_golem_regenerates_on_server_frames_independently_of_melee_steal() {
        use d2r_game::walkability::CollisionGrid;
        let files = d2r_assets::gamefiles::require();
        let read = |p: &str| files.read(p).map_err(|e| e.to_string());
        let excel = |name: &str| read(&format!("data/global/excel/{name}.txt")).unwrap();
        let mons = excel("monstats");
        let mon2 = excel("monstats2");
        let levels = excel("monlvl");
        let skills = Tsv::parse(&excel("skills"));
        let row = skills.rows.iter().find(|row| skills.get(row, "*Id") == "85").unwrap();
        assert_eq!(["auraeventfunc1", "auraeventfunc2", "auraeventfunc3", "Param5", "Param6"]
            .map(|k| skills.get(row, k)), ["23", "26", "26", "0", "25"]);
        let grid = CollisionGrid { width: 96, height: 96, flags: vec![0; 9216],
            known: vec![1; 9216], sha256: String::new() };
        let at = [40., 0., 40.];
        let directories = serde_json::from_slice(&read("data/hd/character/monsters.json").unwrap()).unwrap();
        let mut enemies = UnitRegistry::new();
        enemies.set_damage_tables(Some(units::DamageTables::default()), D2Seed::for_unit(37, 1));
        let mut support = SupportFrame { blood_owner_life: Some(hero::PlayerLife {
            life256: 10 << 8, max256: 100 << 8 }), ..Default::default() };
        let spawn = |r: &mut Roster, skill| r.spawn_if(skill, at, &grid, |_| true).unwrap() & !FRIENDLY_BIT;
        let tick = |r: &mut Roster, e: &mut UnitRegistry, dt, s: &mut SupportFrame| {
            r.tick(e, &grid, at, dt, false, &|_, _| Some(0.), s)
        };
        for rank in [1, 3] {
            let mut rows = specs(&skills, &Tsv::parse(&mons), &Tsv::parse(&excel("pettype")),
                &Tsv::parse(&excel("missiles")), &directories, rank);
            rows.retain(|s| matches!(s.skill, 75 | 85));
            let mut roster = Roster::new(rows.clone(), 37);
            roster.load_golem_mastery(&read, rank, 1);
            for spec in rows {
                let mut kind = holy_fire::installed_actor(&read, &spec, &mons, &mon2);
                crate::map_monsters::apply_hp_tables(&mut kind, &String::from_utf8_lossy(&mons), &String::from_utf8_lossy(&levels));
                crate::map_monsters::apply_resist_tables(&mut kind, &String::from_utf8_lossy(&mons));
                roster.register(kind);
            }
            let id = spawn(&mut roster, 85);
            let cap = roster.pets[0].max_life256;
            assert_eq!(cap, (201 * 256) * (100 + 20 * (rank - 1)) / 100);
            assert_eq!(roster.pets[0].golem_regen256, 37);
            let hp = |r: &Roster, i| r.actors.unit(i).unwrap().hp256;
            roster.actors.companion_melee_contact(id, 32 << 8, None, false);
            let start = hp(&roster, id);
            assert_eq!(cap - start, 32 << 8);
            tick(&mut roster, &mut enemies, 0.02, &mut support);
            assert_eq!(hp(&roster, id), start);
            tick(&mut roster, &mut enemies, 0.021, &mut support);
            assert_eq!(hp(&roster, id), start + 37);
            tick(&mut roster, &mut enemies, 0.96, &mut support);
            assert_eq!(hp(&roster, id), start + 25 * 37);
            assert_eq!(support.blood_owner_gain256, 0);
            assert!(support.life_tap_cues.is_empty());
            assert!(roster.actors.poison(id, 1, 3, "test"));
            let pre_poison = hp(&roster, id);
            tick(&mut roster, &mut enemies, 0.16, &mut support);
            assert_eq!(hp(&roster, id), pre_poison - 2 + 2 * 37);
            enemies.regen_off = true;
            let paused = hp(&roster, id);
            tick(&mut roster, &mut enemies, 0.201, &mut support);
            assert_eq!(hp(&roster, id), paused);
            enemies.regen_off = false;
            tick(&mut roster, &mut enemies, 12., &mut support);
            assert_eq!(hp(&roster, id), cap);
            if rank == 3 {
                let mut target = crate::map_monsters::kind_from_tables(
                    UnitKind::blank("fallen1", "fallen1"), &String::from_utf8_lossy(&mons), &String::from_utf8_lossy(&mon2)).0;
                target.hp_range = [512; 2];
                let k = enemies.add_kind(target);
                let victim = enemies.spawn(k, [42., 0., 40.], 0.);
                let initial = enemies.unit(victim).unwrap().hp256;
                enemies.regen_off = true;
                roster.actors.companion_melee_contact(id, 100 << 8, None, false);
                let wounded = hp(&roster, id);
                for _ in 0..300 {
                    tick(&mut roster, &mut enemies, 0.05, &mut support);
                    if !support.life_tap_cues.is_empty() { break; }
                }
                let damage = initial - enemies.unit(victim).unwrap().hp256;
                assert!(damage > 0);
                let stolen = units::apply_ratio(damage, 102, 100);
                let owner = units::apply_ratio(stolen, 30, 100);
                assert_eq!(support.blood_owner_gain256, owner);
                assert_eq!(hp(&roster, id) - wounded, stolen - owner);
                assert_eq!(support.life_tap_cues.len(), 2);
                println!("Rank 3 A1 on Fallen dealt {damage} HP256, returned {owner} to owner and {} to golem", stolen - owner);
                enemies.remove(victim);
                enemies.regen_off = false;
            }
            let fresh = spawn(&mut roster, 85);
            assert_ne!(id, fresh);
            assert_eq!(hp(&roster, fresh), cap);
            assert_eq!(roster.pets.len(), 1);
            roster.actors.kill(fresh, "test", None);
            tick(&mut roster, &mut enemies, 1., &mut support);
            assert!(roster.pets.is_empty());
            assert!(roster.actors.unit(fresh).is_none_or(|u| !u.live() && u.hp256 == 0));
            let clay = spawn(&mut roster, 75);
            roster.actors.companion_melee_contact(clay, 8 << 8, None, false);
            let other_hp = hp(&roster, clay);
            tick(&mut roster, &mut enemies, 1., &mut support);
            assert_eq!(hp(&roster, clay), other_hp);
            roster.clear();
            assert!(roster.actors.unit(clay).is_none());
            println!("Blood Golem rank {rank}: base regen 37 HP256 per frame, 25 frames +925 HP256, cap {cap}");
        }
    }

    #[test]
    fn blood_golem_splits_actual_gain_and_caps_drain_before_overkill() {
        let mut reg = UnitRegistry::new();
        reg.set_damage_tables(Some(units::DamageTables { level: 1, ..Default::default() }), D2Seed::for_unit(17, 1));
        let mut kind = UnitKind::blank("target", "");
        kind.hp_range = [10; 2];
        kind.resist[0] = 50;
        let k = reg.add_kind(kind);
        let victim = reg.spawn(k, [0.; 3], 0.);
        let mut pet = reg.unit(victim).unwrap().clone();
        let drained = reg.blood_golem_melee(victim, [100 << 8; 2], 50);
        assert_eq!(drained, 10 << 8);
        assert!(!reg.unit(victim).unwrap().live());
        let undrainable = reg.spawn(k, [1.; 3], 0.);
        assert_eq!(reg.blood_golem_melee(undrainable, [4 << 8; 2], 0), 0);
        assert_eq!(reg.unit(undrainable).unwrap().hp, 8);
        let mut support = SupportFrame { blood_owner_life: Some(hero::PlayerLife { life256: 3 << 8, max256: 10 << 8 }), ..Default::default() };
        pet.hp = 5;
        pet.hp256 = 5 << 8;
        support.blood_golem_heal(&mut pet, 10 << 8, drained, 30, [0.;3]);
        assert_eq!((pet.hp256, support.blood_owner_gain256), (10 << 8, 5 << 8));
        support.blood_golem_heal(&mut pet, 10 << 8, drained, 30, [0.;3]);
        assert_eq!(support.life_tap_cues.len(),4);
        assert_eq!(support.blood_owner_gain256, 7 << 8);
    }
}
