//! Revive retains the donor's body and drives its original AI against hostiles.
use super::*;
use crate::map_monster_ai::{AiFn, MonsterAi};
use crate::map_monster_missile::{Tables, owner_stats};
use std::sync::Arc;

pub struct Revives {
    cost: i32,
    cap: usize,
    duration: f32,
    hp_percent: i32,
    velocity_percent: i32,
    pub ai: MonsterAi,
    damage: Arc<Tables>,
}

#[cfg(test)]
#[path = "companion_revive_tests.rs"]
mod tests;

impl Revives {
    pub(super) fn start_shaman_cast(&mut self, actors: &mut UnitRegistry, pet: &mut Pet, target: &units::Unit) {
        for cast in self.ai.take_skill_casts() {
            if cast.unit != pet.id || cast.skill != "ShamanFire" || cast.target_unit.is_some() {
                continue;
            }
            let actor = actors.unit(pet.id).unwrap();
            let skills = &actors.kind(actor.kind).skills;
            let Some(index) = skills.iter().position(|s| s.slot as usize == cast.slot) else { continue };
            if actors.start_skill(pet.id, index, cast.level, target.pos, Some(target.id)) {
                pet.target = None;
                pet.spell_target = Some(target.into());
            }
        }
    }

    pub fn read(
        read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
        seed: u64,
        rank: i32,
    ) -> Result<Self, String> {
        let excel = |name: &str| read(&format!("data/global/excel/{name}.txt"));
        let monstats = excel("monstats")?;
        let extended = excel("monstats2")?;
        let skill_bytes = excel("skills")?;
        let skills = Tsv::parse(&skill_bytes);
        if !crate::skill_identity::retail(95) {
            return Err("Revive row missing".into());
        }
        let row = skills
            .rows
            .iter()
            .find(|r| skills.get(r, "*Id") == "95")
            .ok_or("Revive row missing")?;
        let s = |c: &str| skills.get(row, c);
        if s("srvstfunc") != "21" || s("srvdofunc") != "58"
            || s("LineOfSight") != "4" || s("InTown") == "1"
            || s("pettype") != "revive"
            || s("petmax") != "lvl"
            || s("summode") != "NU"
            || s("calc2") != "ln34"
        {
            return Err("Revive source function unresolved".into());
        }
        let cost = crate::classfx::cast_mana_cost256(
            &["mana", "lvlmana", "minmana", "manashift"]
                .map(|k| (k.to_string(), s(k).to_string()))
                .into_iter()
                .collect(),
            rank,
        )?;
        let n = |c: &str| s(c).parse::<i32>().unwrap_or(0);
        let names = crate::map_monsters::APPROVED_KINDS
            .iter()
            .map(|k| k.monstats)
            .collect::<Vec<_>>();
        let (mut ai, _) = MonsterAi::from_tables(
            &String::from_utf8_lossy(&monstats),
            &String::from_utf8_lossy(&extended),
            &names,
            0,
            seed,
        );
        let missiles = excel("missiles")?;
        let missile_rows = Tsv::parse(&missiles);
        let available: Vec<_> = ["spike1", "shafire1"].into_iter().filter(|name|
            d2r_game::missile_collision::MissileRow::find(&missile_rows, name).is_some()
        ).collect();
        let damage = Arc::new(Tables::parse(
            &missiles,
            &monstats,
            &excel("monlvl")?,
            &excel("difficultylevels")?,
            &available,
        )?.with_skills(&skill_bytes));
        ai.missiles.use_shared_tables(damage.clone());
        ai.skill_played("fallenshaman1", "ShamanFire");
        Ok(Self {
            cost,
            cap: rank as usize,
            duration: (n("Param3") + (rank - 1) * n("Param4")) as f32 / 25.,
            hp_percent: n("Param1"),
            velocity_percent: n("Param5"),
            ai,
            damage,
        })
    }
    pub(super) fn spec(&self, k: &UnitKind, skill: u32) -> Result<Spec, String> {
        let row = self
            .ai
            .row(&k.monstats)
            .ok_or("Revive requires an available original AI")?;
        let revive = skill == 95 && crate::skill_identity::retail(95);
        // Spellcasters and missile monsters need their own friendly skill dispatch.
        let melee_ai = matches!(
            row.fun,
            Some(
                AiFn::Zombie
                    | AiFn::Skeleton
                    | AiFn::Fallen
                    | AiFn::Brute
                    | AiFn::Goatman
                    | AiFn::BloodHawk
                    | AiFn::CorruptRogue
            )
        ) || (revive && row.fun == Some(AiFn::CorruptLancer) && row.skills.iter().all(String::is_empty));
        let quill = revive && k.monstats == "quillrat1" && row.fun == Some(AiFn::QuillRat)
            && row.miss_a == ["", "spike1"] && k.missiles == row.miss_a && row.param(2) == 0
            && k.hit_seconds("attack2").is_some_and(|t| t > 0.);
        let shaman = revive && k.monstats == "fallenshaman1" && row.fun == Some(AiFn::FallenShaman)
            && row.skills == ["Resurrect", "ShamanFire", ""] && row.miss_a.iter().all(String::is_empty);
        if !shaman && (!(quill || melee_ai && row.miss_a.iter().all(String::is_empty))
            || k.skills.iter().any(|s| s.mode.is_some())) {
            return Err(format!(
                "{} has an unresolved friendly skill or AI",
                k.monstats
            ));
        }
        let mon = self
            .damage
            .monsters
            .get(&k.monstats)
            .ok_or("Revive melee stats missing")?;
        if mon.el.iter().any(|e| !e.etype.is_empty() && e.pct > 0) {
            return Err("revived elemental melee packet unresolved".into());
        }
        let mut strikes = [[0; 2]; 2];
        for (i, strike) in strikes.iter_mut().enumerate() {
            let (lo, hi, _) = owner_stats(&self.damage, mon, i);
            *strike = [lo << 8, hi << 8];
        }
        let mut shots = Vec::new();
        if quill {
            let (shot, damage) = projectile::Shot::quill(&self.damage, mon)?;
            strikes[1] = damage;
            shots.push(shot);
        }
        if shaman {
            // Revive clears the old minion ownership. The friendly shaman has no
            // owned Fallen for the original AI's Resurrect scan.
            let fire = k.skills.iter().find(|s| s.slot == 2 && s.skill == "ShamanFire"
                && s.skill_id == 160 && crate::skill_identity::retail(160) && s.srvdofunc == 85 && s.mode == Some(Mode::Attack2)
                && s.mode_cell == "seq_shamanresurrect")
                .ok_or("ShamanFire sequence unavailable")?;
            if !k.clip_seconds.iter().any(|(clip, seconds)| clip == "attack2" && *seconds > 0.)
                || !k.cast_action_seconds(fire).is_some_and(|t| t > 0. && t < k.clip_seconds("attack2"))
            {
                return Err("ShamanFire action frame unavailable".into());
            }
            shots.push(projectile::Shot::shaman(&self.damage, &k.monstats, fire)?);
        }
        Ok(Spec {
            skill: 95,
            name: "Revive".into(),
            monster: k.monstats.clone(),
            hd_dir: k.hd_dir.clone(),
            pet_type: "revive".into(),
            mana256: self.cost,
            max: self.cap,
            spawn: Mode::Neutral,
            attack: Attack::Original(DonorStrikes { base256: strikes, flat256: 0, percent: 0 }),
            attacks_left: None,
            acquire_cells: row.target_range(),
            leash_cells: row.target_range(),
            flying: false,
            shots,
            rage: None,
            pod: None,
        })
    }
}

impl Pet {
    /// The corpse donor supplies the sequence. Its original hostile target must still
    /// be the same life at release; later flight contacts are spatial.
    pub(super) fn shaman_action(&mut self, actors: &mut UnitRegistry, enemies: &UnitRegistry,
        dt: f32, town: bool, serial: &mut u64) -> Option<projectile::Flight>
    {
        let actor = actors.unit(self.id)?;
        let cast = actor.cast.as_ref()?;
        let kind = actors.kind(actor.kind);
        let skill = kind.skills.get(cast.skill)?;
        if town {
            self.spell_target = None;
        }
        if actors.is_frozen(self.id) || actor.clip_t + dt < kind.cast_action_seconds(skill)? {
            return None;
        }
        let target = crate::corpse::resolve_living(enemies, self.spell_target.take()?)?;
        if !enemies.companion_enemy(target) { return None; }
        let origin = actor.pos;
        let shot = self.spec.shots.first()?;
        actors.skill_action(self.id)?;
        *serial += 1;
        let flight = projectile::Flight::launch(*serial, self.id, &self.spec.monster, shot.clone(), origin, target.pos);
        println!(
            "906 companion Revive ShamanFire release pet={} hostile={} {} missile={} from [{:.1},{:.1}] to [{:.1},{:.1}] launched={}",
            self.id | FRIENDLY_BIT, target.id, target.monstats, shot.row.name,
            origin[0], origin[2], target.pos[0], target.pos[2], flight.is_some()
        );
        flight
    }
}

impl Roster {
    pub fn load_revives(&mut self, read: &dyn Fn(&str) -> Result<Vec<u8>, String>, rank: i32) {
        self.load_unsummon(read);
        self.mage_elements = skeletal_mage::CorpseElements::read(read);
        self.load_bear(read, crate::map_player_hit::player_level());
        self.load_goat(read, crate::map_player_hit::player_level());
        self.corpse_effects = corpse_fx::CorpseEffects::read(read);
        self.fire_death = fire_death::DeathBlast::read(read);
        self.load_golem_mastery(read, rank, crate::map_player_hit::player_level());
        let skills = read("data/global/excel/skills.txt").ok().map(|b| Tsv::parse(&b));
        self.summon_resist = skills.as_ref().and_then(summon_resist::Source::read);
        self.skeleton_mastery = skills.as_ref().and_then(|s| skeleton_mastery::Book::read(s,
            &Tsv::parse(&read("data/global/excel/monstats.txt").ok()?),
            &Tsv::parse(&read("data/global/excel/monlvl.txt").ok()?), rank, crate::map_player_hit::player_level()));
        self.incoming = incoming::Incoming::read(read, crate::map_player_hit::player_level(), self.seed).ok();
        self.cold = read("data/global/excel/monstats.txt")
            .and_then(|ms| {
                read("data/global/excel/difficultylevels.txt").and_then(|dl| {
                    crate::map_particles::hitend::ColdTables::parse(&ms, &dl)
                })
            })
            .ok();
        match Revives::read(read, self.seed, rank) {
            Ok(r) => self.revives = Some(r),
            Err(e) => println!("906 companion Revive unavailable ({e})"),
        }
    }
    fn revive_spec(&self, k: &UnitKind) -> Result<(&Revives, Spec), String> {
        if !crate::skill_identity::retail(95) {
            return Err("Revive tables unavailable".into());
        }
        let book = self.revives.as_ref().ok_or("Revive tables unavailable")?;
        let spec = book.spec(k, 95)?;
        Self::check_actor(&spec, k)?;
        Ok((book, spec))
    }

    pub(crate) fn supports_revive(&self, k: &UnitKind) -> bool {
        self.revive_spec(k).is_ok()
    }

    pub fn admit_revive(
        &self,
        k: &UnitKind,
        owner: [f32; 3],
        at: [f32; 3],
        grid: &impl PathGrid,
    ) -> Result<(), String> {
        let (_, spec) = self.revive_spec(k)?;
        if !super::bound_actor::visible(owner, at, grid) {
            return Err("Revive corpse is out of sight".into());
        }
        Self::place(&spec, k, at, grid)?;
        if crate::map_player_hit::can_afford_cast_mana(spec.mana256) != Some(true) {
            return Err("insufficient cast mana".into());
        }
        Ok(())
    }
    fn revive_if(
        &mut self,
        k: &UnitKind,
        body: &units::Unit,
        at: [f32; 3],
        grid: &impl PathGrid,
        pay: impl FnOnce(i32) -> bool,
    ) -> Result<u64, String> {
        let (r, mut spec) = self.revive_spec(k)?;
        Self::place(&spec, k, at, grid)?;
        let (duration, hp_percent, speed) = (r.duration, r.hp_percent, r.velocity_percent);
        let hp_percent = hp_percent + self.skeleton_mastery.as_ref().map_or(0, |b| b.train_revive(&mut spec, self.skeleton_mastery_rank));
        let index = self
            .actors
            .kind_index(&k.monstats)
            .unwrap_or_else(|| self.actors.add_kind(k.clone()));
        let id = self.create(spec, index, at, pay)?;
        let u = self.actors.unit_mut(id & !FRIENDLY_BIT).unwrap();
        u.facing = body.facing;
        u.components = body.components;
        u.last_hit_class = body.last_hit_class;
        u.no_xp = true;
        let mon = &self.revives.as_ref().unwrap().damage.monsters[&body.monstats];
        let level = crate::map_player_hit::player_level().min(mon.level).max(1);
        let hp = units::apply_ratio(u.hp256, level, mon.level.max(1)).max(1);
        u.hp256 = hp + units::apply_ratio(hp, hp_percent, 100);
        u.hp = u.hp256 >> 8;
        u.hp_max = u.hp;
        println!(
            "906 Revive corpse={} death={} friendly={} life={} model={} facing={} components={:?}",
            body.id, body.corpse_death, id, u.life_generation, k.hd_dir, u.facing, u.components
        );
        let pet = self.pets.last_mut().unwrap();
        pet.max_life256 = u.hp256;
        // SKILLS_InitializeRevivedMonster schedules the first AI think 15 game frames later.
        pet.wait = 15. / 25.;
        pet.expires = Some(duration);
        pet.movement_rate = 1. + speed as f32 / 100.;
        Ok(id)
    }
    /// Resolve the pressed death under the caller's exclusive registry borrow. The source
    /// kind, components, facing and release position all belong to that incarnation.
    pub fn revive_corpse_if(
        &mut self,
        enemies: &mut UnitRegistry,
        handle: crate::corpse::CorpseHandle,
        grid: &impl PathGrid,
        floor: &dyn Fn(f32, f32) -> Option<f32>,
        pay: impl FnOnce(i32) -> bool,
    ) -> Result<u64, String> {
        if !crate::skill_identity::retail(95) {
            return Err("Revive tables unavailable".into());
        }
        let body = crate::corpse::resolve(enemies, 95, handle).ok_or("corpse is no longer eligible")?;
        let [x, _, z] = body.pos;
        let y = floor(x, z).filter(|y| y.is_finite()).ok_or("Revive floor unavailable")?;
        let kind = enemies.kind(body.kind).clone();
        let mut result = Err("corpse is no longer eligible".into());
        crate::corpse::consume_if(enemies, 95, handle, |body| {
            result = self.revive_if(&kind, body, [x, y, z], grid, pay);
            result.is_ok()
        });
        result
    }

    pub fn revive_paid(
        &mut self,
        enemies: &mut UnitRegistry,
        handle: crate::corpse::CorpseHandle,
        grid: &impl PathGrid,
        floor: &dyn Fn(f32, f32) -> Option<f32>,
    ) -> Result<u64, String> {
        self.revive_corpse_if(enemies, handle, grid, floor, |cost| {
            crate::map_player_hit::spend_player_mana(cost).is_some_and(|(_, _, ok)| ok)
        })
    }
}
