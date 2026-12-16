//! Player-owned actors live outside the hostile registry. Only presentation merges both rosters.
use crate::map_monsters::{HD_PER_S_PER_VELOCITY, in_melee_range_on};
use crate::map_units::{
    self as units, D2Seed, UnitKind, UnitMode as Mode, UnitRegistry,
};
use d2r_game::path::{self as nav, Chaser, FrameBudget, PathGrid, UnitSize};
use d2r_game::skills::Tsv;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::sync::{LazyLock, Mutex};

#[path = "companion_bear.rs"]
mod bear;
pub(crate) use bear::DefenseRolls;
#[path = "companion_barriers.rs"]
pub mod barriers;
#[path = "companion_goat.rs"]
mod goat;
#[path = "companion_holy_fire.rs"]
mod holy_fire;
#[path = "companion_mastery.rs"]
mod mastery;
#[path = "companion_prayer.rs"]
mod prayer;
#[path = "companion_might.rs"]
pub(crate) mod might;
#[cfg(all(test, feature = "map-viewer"))]
#[path = "companion_might_test.rs"]
pub(crate) mod might_test;
#[cfg(test)]
#[path = "companion_prayer_test.rs"]
mod prayer_test;
#[path = "companion_skeleton_mastery.rs"]
mod skeleton_mastery;
#[path = "companion_raise_skeleton.rs"]
pub(super) mod raise_skeleton;
#[path = "companion_skeletal_mage.rs"]
mod skeletal_mage;
#[path = "companion_mage_wrists.rs"]
pub(super) mod mage_wrists;
#[path = "companion_fire_golem_fx.rs"]
pub(super) mod fire_golem_fx;
/// The cast pack job's moving-owner capacity hosts (raised mage wrists only).
pub(crate) use mage_wrists::wrist_capacity_hosts;
pub(crate) use holy_fire::fx::golem_aura_pack_host; // CL1.skill-103 pack host
/// The cast entry key token of the wrist pose-track generation.
pub(crate) use mage_wrists::wrist_tracks_params;
#[path = "companion_summon_resist.rs"]
mod summon_resist;
#[path = "companion_fire_death.rs"]
mod fire_death;
#[path = "companion_bind.rs"]
pub mod bind;
#[path = "companion_bound_actor.rs"]
mod bound_actor;
#[path = "companion_corpse_fx.rs"]
mod corpse_fx;
#[path = "companion_defiler.rs"]
mod defiler;
#[path = "companion_unsummon_fx.rs"]
pub mod death_fx;

pub fn death_effects_frame(streamer: &mut crate::map_particles::ParticleStreamer, root: &std::path::Path) {
    death_fx::frame(streamer, root);
    holy_fire::fx::frame(streamer, root);
    mage_wrists::frame(streamer, root);
    fire_golem_fx::frame(streamer, root);
}
#[path = "companion_incoming.rs"]
pub(crate) mod incoming;
#[path = "companion_iron.rs"]
mod iron;
#[path = "companion_lifecycle.rs"]
mod lifecycle;
#[path = "companion_owner_move.rs"]
mod owner_move;
pub use owner_move::owner_moved;
#[path = "companion_plague.rs"]
pub mod plague;
#[path = "companion_projectile.rs"]
pub mod projectile;
#[path = "companion_revive.rs"]
mod revive;
#[path = "companion_spirit_aura.rs"]
mod spirit_aura; // CL1.skill-226
#[path = "companion_spirit_wolf.rs"]
mod spirit_wolf; // CL1.skill-227
#[path = "companion_support.rs"]
pub mod support;
#[path = "companion_vines.rs"]
pub mod vines; // The client host drives server-fed vines
pub use support::{Aura, SupportFrame, hero_aura};
pub const FRIENDLY_BIT: u64 = 1 << 63;

#[derive(Clone, Debug)]
pub enum Attack {
    Physical([i32; 2]),
    Clay { range: [i32; 2], slow_pct: i32 },
    Skeleton { normal256: [i32; 2], damage_percent: i32, shield_roll: Option<u32> },
    Original(DonorStrikes),
    FireStrike([i32; 2], [i32; 2], holy_fire::Aura, incoming::FireDefense),
    Blood {
        range: [i32; 2],
        leech_percent: i32,
        owner_percent: i32,
        drain: std::sync::Arc<BTreeMap<String, i32>>,
    },
    SpiritWolf(spirit_wolf::SpiritWolf), // CL1.skill-227
    DireWolf([i32; 2], spirit_wolf::SummonStats), // CL1.skill-237
    Mage { corpse_element: Option<u8> },
    Plague(std::sync::Arc<plague::Plague>),
    Defiler([i32; 2], defiler::Link),
    Iron {
        base: [i32; 2],
        bonus_armor: i32,
        thorns256: i32,
    },

    Aura(Aura),
    Recycle(support::Recycler),
}

/// Original monster damage, with flat bonuses applied before off-weapon damagepercent.
#[derive(Clone, Copy, Debug)]
pub struct DonorStrikes {
    base256: [[i32; 2]; 2],
    flat256: i64,
    percent: i64,
}

impl DonorStrikes {
    fn range(self, slot: usize, aura_percent: i32) -> [i32; 2] {
        let multiplier = 100 + self.percent + i64::from(aura_percent);
        self.base256[slot].map(|d| {
            (i64::from(d) + self.flat256).saturating_mul(multiplier)
                .div_euclid(100).clamp(0, i64::from(i32::MAX)) as i32
        })
    }
}

#[derive(Clone, Debug)]
pub struct Spec {
    pub skill: u32,
    pub name: String,
    pub monster: String,
    pub hd_dir: String,
    pub pet_type: String,
    pub mana256: i32,
    pub max: usize,
    pub spawn: Mode,
    pub attack: Attack,
    pub attacks_left: Option<i32>,
    pub acquire_cells: i32,
    pub leash_cells: i32,
    pub flying: bool,
    pub shots: Vec<projectile::Shot>,
    rage: Option<(support::Recycler, u32)>,
    pod: Option<std::sync::Arc<vines::Pod>>,
}

/// The installed skills use these literal expressions. The viewer has no invested sibling skills.
fn pet_limit(expr: &str, params: &[i32; 8], level: i32, mastery: i32) -> Option<usize> {
    let compact: String = expr
        .trim_matches('"')
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let n = match compact.as_str() {
        "1" => 1,
        "lvl" => level,
        "min(lvl,par2)" => level.min(params[1]),
        "min(lvl,par3)" => level.min(params[2]),
        "(lvl<4)?lvl:(2+lvl/3)" => {
            if level < 4 {
                level
            } else {
                2 + level / 3
            }
        }
        "(skill('DemonicMastery'.blvl)>=10)?3:((skill('DemonicMastery'.blvl)>=5)?2:1)" => {
            1 + i32::from(mastery >= 5) + i32::from(mastery >= 10)
        }
        _ => return None,
    };
    usize::try_from(n).ok().filter(|n| *n > 0)
}

pub fn rank() -> i32 {
    std::env::var(crate::map_monsters::SKILL_LEVEL_ENV)
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(1)
        .clamp(1, 60)
}

pub fn is_summon(skill: u32) -> bool {
    crate::skill_identity::retail(skill)
        && matches!(
            skill,
            3 | 32
                | 70
                | 75
                | 80
                | 85
                | 90
                | 94
                | 95
                | 221
                | 222
                | 226
                | 227
                | 231
                | 236
                | 237
                | 241
                | 246
                | 247
                | 373
                | 376
                | 377
                | 382
        )
}

pub fn specs(
    skills: &Tsv,
    monsters: &Tsv,
    pets: &Tsv,
    missiles: &Tsv,
    directories: &serde_json::Value,
    level: i32,
) -> Vec<Spec> {
    skills
        .rows
        .iter()
        .filter_map(|row| {
            let s = |key: &str| skills.get(row, key);
            let id = s("*Id").parse().ok()?;
            if !is_summon(id) {
                return None;
            }
            let name = s("summon");
            let mon = monsters
                .rows
                .iter()
                .find(|r| monsters.get(r, "Id").eq_ignore_ascii_case(name))?;
            let m = |key: &str| monsters.get(mon, key);
            if m("Align") != "1" || m("noRatio") != "1" {
                return None;
            }
            let monster = m("Id").to_owned();
            let hd_dir = directories
                .as_object()?
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(&monster))?
                .1
                .as_str()?
                .to_owned();
            if !pets
                .rows
                .iter()
                .any(|r| pets.get(r, "pet type") == s("pettype"))
            {
                return None;
            }
            let params =
                std::array::from_fn(|i| s(&format!("Param{}", i + 1)).parse().unwrap_or(0));
            let max = pet_limit(s("petmax"), &params, level, 0)?;
            let spawn = match s("summode") {
                "S1" => Mode::Skill1,
                "S3" => Mode::Skill3,
                "NU" => Mode::Neutral,
                _ => return None,
            };
            let value = |key: &str| s(key).parse::<i32>().unwrap_or(0);
            let skill_range = |base: &str, increment: &str| {
                let levels = std::array::from_fn(|i| value(&format!("{increment}{}", i + 1)));
                (value(base) + units::level_bonus(level, levels)) << value("HitShift")
            };
            let base = || {
                Some([
                    m("A1MinD").parse::<i32>().ok()? << 8,
                    m("A1MaxD").parse::<i32>().ok()? << 8,
                ])
            };
            let scale = |r: [i32; 2], pct: i32| r.map(|d| d + units::apply_ratio(d, pct, 100));
            let skill_physical = || {
                [
                    skill_range("MinDam", "MinLevDam"),
                    skill_range("MaxDam", "MaxLevDam"),
                ]
            };
            let skill_element = || {
                [
                    skill_range("EMin", "EMinLev"),
                    skill_range("EMax", "EMaxLev"),
                ]
            };
            let attack = match (id, m("AI")) {
                (32, "NecroPet") => Attack::Physical(base()?),
                (90, "NecroPet")
                    if s("srvstfunc") == "20"
                        && s("srvdofunc") == "57"
                        && s("TargetItem") == "1"
                        && s("aurastate") == "thorns"
                        && s("aurastatcalc1") == "edmn" =>
                {
                    Attack::Iron {
                        base: base()?,
                        bonus_armor: level * params[7],
                        thorns256: skill_element()[0],
                    }
                }
                (80, "NecroPet") if m("Skill1") == "NecromageMissile" && m("Sk1mode") == "A1" => {
                    Attack::Mage { corpse_element: None }
                }
                (70, "NecroPet") if s("calc2") == "par1" => Attack::Skeleton {
                    normal256: base()?.map(|v| v + skill_element()[0]),
                    damage_percent: (level - 3).max(0) * params[2],
                    shield_roll: (level > 2).then_some(u32::try_from(params[0]).ok()?),
                },
                (75, "NecroPet") if s("aurastat1") == "item_slow" && s("aurastatcalc1") == "dm34"
                    && s("auraevent1") == "damagedinmelee" && s("auraeventfunc1") == "27" =>
                    Attack::Clay { range: scale(base()?, (level - 1) * params[1]),
                        slow_pct: goat::diminishing(params[2], params[3], level) },
                (85, "NecroPet") if s("auraevent1") == "domeleedamage" && s("auraeventfunc1") == "23" && s("calc2") == "dm12" => {
                    let factor = 110 * level / (level + 6);
                    let drain = monsters.rows.iter().filter_map(|r| {
                        let pct = monsters.get(r, "Drain").parse::<i32>().ok()?;
                        (pct > 0).then(|| (monsters.get(r, "Id").to_owned(), pct))
                    }).collect();
                    Attack::Blood {
                        range: scale(base()?, (level - 1) * params[3]),
                        leech_percent: (params[0] + (params[1] - params[0]) * factor / 100).min(params[1]),
                        owner_percent: params[2],
                        drain: std::sync::Arc::new(drain),
                    }
                }
                (94, "NecroPet") => Attack::FireStrike(base()?, skill_element(), holy_fire::Aura::read(skills, row, level)?, incoming::FireDefense::read(skills, row, level)?),
                (221, "Raven") => Attack::Physical(skill_physical()),
                (237, "DruidWolf") => { // CL1.skill-237
                    Attack::DireWolf(skill_physical(), spirit_wolf::SummonStats::read(skills, row, level).filter(|s| s.sight)?)
                }
                (227, "DruidWolf") => {
                    Attack::SpiritWolf(spirit_wolf::SpiritWolf::read(skills, row, level, skill_element())?)
                }
                (247, "DruidBear") => {
                    Attack::Physical(scale(skill_physical(), params[0] + (level - 1) * params[1]))
                }
                (373, "GenericPet") => {
                    Attack::Physical(scale(base()?, params[4] + (level - 1) * params[5]))
                }
                (377, "GenericPet")
                    if s("sumskill1") == "Health Link"
                        && m("Skill1") == "Health Link"
                        && m("Sk1mode") == "S1" =>
                {
                    Attack::Defiler(
                        scale(base()?, params[1] * (level - 1)),
                        defiler::Link::read(skills, level)?,
                    )
                }
                (376, "GenericPet") => Attack::Physical(base()?),
                (222, "Vines") if m("Skill1") == "Vine Attack" && m("Sk1mode") == "S1" => {
                    Attack::Plague(std::sync::Arc::new(plague::Plague::read(
                        skills,
                        missiles,
                        level,
                        skill_element(),
                        m("aip1").parse().ok()?,
                    )?))
                }
                (226 | 236 | 246, "Totem") | (231 | 241, "CycleOfLife") => {
                    support::support_attack(id, row, skills, mon, monsters, missiles, level)?
                }
                _ => return None,
            };
            let (acquire_cells, leash_cells) = match m("AI") {
                "Vines" => (m("aip2").parse().ok()?, m("aip5").parse().ok()?),
                "DruidWolf" => (m("aip4").parse().ok()?, m("aip5").parse().ok()?),
                "Raven" => (m("aip5").parse().ok()?, m("aip5").parse().ok()?),
                "DruidBear" => (28, 28),
                "GenericPet" => (m("aip1").parse().ok()?, m("aip1").parse().ok()?),
                _ => (24, 28),
            };
            let mut shots = Vec::new();
            if matches!(id, 80 | 376) {
                let ability = if id == 80 {
                    s("sumskill1")
                } else {
                    s("sumskill2")
                };
                let ability_row = skills
                    .rows
                    .iter()
                    .find(|r| skills.get(r, "skill") == ability)?;
                let missile = skills.get(
                    ability_row,
                    if id == 80 {
                        "srvmissilea"
                    } else {
                        "srvmissile"
                    },
                );
                let first = d2r_game::missile_collision::MissileRow::find(missiles, missile)?;
                let rank = if id == 80 {
                    ((level - 2) / 2).max(1)
                } else {
                    level
                };
                for i in 0..if id == 80 { 4 } else { 1 } {
                    let row = missiles.rows.iter().find(|r| {
                        missiles.get(r, "*ID").parse::<i32>().ok() == Some(first.id + i)
                    })?;
                    let row = d2r_game::missile_collision::MissileRow::from_tsv(missiles, row);
                    if !projectile::NAMES.contains(&row.name.as_str())
                        || row.srv_do_func != 1
                        || !row.collide_kill
                    {
                        return None;
                    }
                    let radius = if row.srv_hit_func == 1 {
                        let p = std::array::from_fn(|i| {
                            skills
                                .get(ability_row, &format!("Param{}", i + 1))
                                .parse()
                                .unwrap_or(0)
                        });
                        d2r_game::missile_unit_hit::srv_hit_area_radius(
                            row.srv_hit_par[0],
                            skills.get(ability_row, "calc1"),
                            &p,
                            rank,
                        )
                        .ok()?
                    } else {
                        0
                    };
                    shots.push(projectile::Shot {
                        row,
                        skill: ability.into(),
                        rank,
                        radius,
                        donor: None,
                    });
                }
            }
            let cost = ["mana", "lvlmana", "minmana", "manashift"]
                .map(|field| (field.to_owned(), s(field).to_owned()))
                .into_iter()
                .collect();
            let mana256 = crate::classfx::cast_mana_cost256(&cost, level).ok()?;
            let rage = if id == 237 {
                let row = skills
                    .rows
                    .iter()
                    .find(|r| skills.get(r, "skill") == m("Skill1"))?;
                let r = |col: &str| skills.get(row, col);
                if r("srvdofunc") != "137"
                    || r("aurastate") != "fenris_rage"
                    || r("auralencalc") != "par1"
                    || r("aurastatcalc1") != "par2"
                    || m("Sk1mode") != "A1"
                {
                    return None;
                }
                let rage_skill = r("*Id").parse().ok()?;
                if !crate::skill_identity::retail(rage_skill) {
                    return None;
                }
                Some((
                    support::Recycler {
                        skill: rage_skill,
                        percent: r("Param2").parse().ok()?,
                        radius: 10.min((acquire_cells - 1) / 2),
                        delay: r("Param1").parse::<f32>().ok()? / 25.,
                        repeat: 0.,
                    },
                    m("aip3").parse().ok()?,
                ))
            } else {
                None
            };
            let pod = if vines::is_vine(&monster) {
                Some(std::sync::Arc::new(vines::Pod::read(skills, missiles)?))
            } else {
                None
            };
            Some(Spec {
                pod,
                rage,
                mana256,
                shots,
                skill: id,
                name: s("skill").into(),
                monster,
                hd_dir,
                pet_type: s("pettype").into(),
                max,
                spawn,
                attack,
                attacks_left: (id == 221).then_some(params[4] + (level - 1) * params[5]),
                acquire_cells,
                leash_cells,
                flying: id == 221 || m("flying") == "1",
            })
        })
        .collect()
}

struct Pet {
    id: u64,
    spec: Spec,
    path: Chaser,
    target: Option<u64>,
    spell_target: Option<crate::corpse::LivingHandle>,
    wait: f32,
    expires: Option<f32>,
    recovery: Option<(support::Recycler, f32)>,
    eat: Option<crate::corpse::CorpseHandle>,
    visible: vines::Visible,
    equipment: Option<crate::ground_item::GroundItem>,
    movement_rate: f32,
    golem: Option<mastery::Stats>,
    skeleton: Option<skeleton_mastery::Stats>,
    max_life256: i32,
    oak_life256: i32, // CL1.skill-226: the Oak Sage bonus inside max_life256
    might: might::Recipient,
    #[cfg(feature = "map-viewer")]
    thorns: crate::classfx::paladin_thorns::Recipient, // CL1.skill-103
    golem_regen256: i32,
    rage_seconds: f32,
    bear_strike: Option<bear::Strike>,
    goat: goat::State,
    holy_fire: Option<holy_fire::State>,
    golem_fx: Option<holy_fire::fx::Presentation>,
    seed: D2Seed,
}

pub struct Roster {
    pub specs: Vec<Spec>,
    actors: UnitRegistry,
    pets: Vec<Pet>,
    might: might::Source,
    barriers: barriers::Barriers,
    // Retired actors keep their original death clip, outside gameplay and pet-type limits.
    retired: BTreeMap<u64, u32>,
    unsummon_types: BTreeSet<String>,
    // CL1.skill-54: pettype.txt owner-move branch per pet type (warp / range / kill), with the pettype row.
    owner_moves: BTreeMap<String, (usize, owner_move::OwnerMove)>,
    corpse_rules: crate::map_monsters::SpawnRules,
    seed: u64,
    skeleton_owner_seed: D2Seed,
    mage_elements: skeletal_mage::CorpseElements,
    flights: Vec<projectile::Flight>,
    trails: Vec<plague::Trails>,
    revoked_links: Vec<u64>,
    next_shot: u64,
    revives: Option<revive::Revives>,
    corpse_effects: Option<corpse_fx::CorpseEffects>,
    fire_death: Option<fire_death::DeathBlast>,
    golem_mastery_book: Option<mastery::Book>,
    golem_mastery_rank: u8,
    skeleton_mastery: Option<skeleton_mastery::Book>,
    skeleton_mastery_rank: u8,
    summon_resist: Option<summon_resist::Source>,
    summon_resist_rank: u8,
    binding: Option<bound_actor::BindingState>,
    incoming: Option<incoming::Incoming>,
    bear: Option<bear::Bear>,
    goat: Option<goat::Goat>,
    cold: Option<crate::map_particles::hitend::ColdTables>,
}

impl Roster {
    pub fn new(specs: Vec<Spec>, seed: u64) -> Self {
        Self {
            specs,
            actors: UnitRegistry::new(),
            pets: vec![],
            might: Default::default(),
            barriers: barriers::Barriers::default(),
            retired: BTreeMap::new(),
            unsummon_types: BTreeSet::new(),
            owner_moves: BTreeMap::new(),
            corpse_rules: crate::map_monsters::SpawnRules::from_env(),
            seed,
            skeleton_owner_seed: D2Seed::for_unit(seed, 0),
            mage_elements: Default::default(),
            flights: vec![],
            trails: vec![],
            revoked_links: vec![],
            next_shot: 0,
            revives: None,
            corpse_effects: None,
            fire_death: None,
            golem_mastery_book: None,
            golem_mastery_rank: 0,
            skeleton_mastery: None,
            skeleton_mastery_rank: 0,
            summon_resist: None,
            summon_resist_rank: 0,
            binding: None,
            incoming: None,
            bear: None,
            goat: None,
            cold: None,
        }
    }
    pub fn kinds(&self) -> &[UnitKind] {
        self.actors.kinds()
    }
    pub fn slots(&self) -> u32 {
        let mut limits = BTreeMap::<&str, usize>::new();
        for s in &self.specs {
            let limit = limits.entry(&s.pet_type).or_default();
            *limit = (*limit).max(s.max);
        }
        let live = limits.values().sum::<usize>() as u32
            + self.revives.as_ref().map_or(0, |_| rank() as u32)
            + u32::from(self.binding.is_some());
        2 * live + self.corpse_rules.max_corpses as u32
    }
    pub fn register(&mut self, kind: UnitKind) {
        self.actors.add_kind(kind);
    }
    pub fn ready(&self, skill: u32) -> Result<(&Spec, &UnitKind), String> {
        if !crate::skill_identity::retail(skill) {
            return Err("companion ability or source actor unresolved".into());
        }
        let spec = self
            .specs
            .iter()
            .find(|s| s.skill == skill)
            .ok_or_else(|| {
                match skill {
                    90 => "Iron Golem requires a consumable eligible metal ground item",
                    95 => "Revive requires the selected corpse's own actor, AI and expiry",
                    382 => "Bind Demon requires a living eligible demon",
                    _ => "companion ability or source actor unresolved",
                }
                .to_string()
            })?;
        let k = self
            .actors
            .kind_index(&spec.monster)
            .map(|i| self.actors.kind(i))
            .ok_or("companion actor unavailable")?;
        Self::check_actor(spec, k)?;
        if skill == 247 && !self.bear.as_ref().is_some_and(|bear| bear.ready(k)) {
            return Err("Summon Grizzly attack sequence unavailable".into());
        }
        if skill == 373 && !self.goat.as_ref().is_some_and(|goat| goat.ready(k)) {
            return Err("Summon Goatman attack or skill grants unavailable".into());
        }
        Ok((spec, k))
    }
    fn check_actor(spec: &Spec, k: &UnitKind) -> Result<(), String> {
        let action = match spec.attack {
            Attack::Aura(_) => Mode::Neutral,
            Attack::Recycle(_) | Attack::Plague(_) => Mode::Skill1,
            _ => Mode::Attack1,
        };
        for mode in [Mode::Neutral, Mode::Walk, spec.spawn, action] {
            if !k
                .clip_seconds
                .iter()
                .any(|(c, d)| c == mode.clip() && *d > 0.)
            {
                return Err(format!("{} has no source {} clip", k.monstats, mode.clip()));
            }
        }
        if action == Mode::Attack1 && !k.hit_seconds("attack1").is_some_and(|t| t > 0.) {
            return Err(format!("{} attack action frame unresolved", k.monstats));
        }
        Ok(())
    }
    pub fn destination(
        &self,
        skill: u32,
        at: [f32; 3],
        grid: &impl PathGrid,
    ) -> Result<[f32; 3], String> {
        if skill == 90 && crate::skill_identity::retail(90) {
            return Err("Iron Golem requires an eligible metal ground item".into());
        }
        let (spec, k) = self.ready(skill)?;
        // SummonPet retries a blocked point on the source rings (flags without 4).
        Self::place(spec, k, at, grid).map(|()| at).or_else(|error| {
            let size = UnitSize::from_size_x(k.size[0] as i32);
            let mask = if spec.flying { nav::mask::FLYING_UNIT } else { nav::mask::MONSTER_PATH };
            super::summon_rings::retry(grid, self.seed, at, size, mask).ok_or(error)
        })
    }
    fn place(
        spec: &Spec,
        k: &UnitKind,
        at: [f32; 3],
        grid: &impl PathGrid,
    ) -> Result<(), String> {
        let size = UnitSize::from_size_x(k.size[0] as i32);
        let mask = if spec.flying {
            nav::mask::FLYING_UNIT
        } else {
            nav::mask::MONSTER_PATH
        };
        if !at.iter().all(|p| p.is_finite()) || nav::blocked(grid, nav::cell_of(xz(at)), size, mask)
        {
            return Err("summon destination is blocked".into());
        }
        Ok(())
    }
    pub fn admit(&self, skill: u32, at: [f32; 3], grid: &impl PathGrid) -> Result<(), String> {
        self.destination(skill, at, grid)?;
        if crate::map_player_hit::can_afford_cast_mana(self.ready(skill)?.0.mana256)
            != Some(true)
        {
            return Err("insufficient cast mana".into());
        }
        Ok(())
    }
    pub fn spawn_paid(
        &mut self,
        skill: u32,
        at: [f32; 3],
        grid: &impl PathGrid,
    ) -> Result<u64, String> {
        self.spawn_if(skill, at, grid, Self::pay_summon)
    }
    fn pay_summon(cost: i32) -> bool {
        crate::map_player_hit::spend_player_mana(cost).is_some_and(|(_, _, ok)| ok)
    }

    /// Called inside the exact corpse's successful-commit callback, before the donor is consumed.
    pub fn raise_paid(&mut self, skill: u32, at: [f32;3], donor: &str, grid: &impl PathGrid) -> Result<u64,String> {
        self.spawn_with_donor_if(skill, at, Some(donor), grid, Self::pay_summon)
    }
    pub fn spawn_if(
        &mut self,
        skill: u32,
        at: [f32; 3],
        grid: &impl PathGrid,
        pay: impl FnOnce(i32) -> bool,
    ) -> Result<u64, String> {
        self.spawn_with_donor_if(skill, at, None, grid, pay)
    }
    fn spawn_with_donor_if(
        &mut self, skill: u32, at: [f32;3], donor: Option<&str>, grid: &impl PathGrid, pay: impl FnOnce(i32)->bool,
    ) -> Result<u64,String> {
        let at = self.destination(skill, at, grid)?;
        let mut spec = self.ready(skill)?.0.clone();
        if let Attack::Mage { corpse_element } = &mut spec.attack {
            *corpse_element = donor.and_then(|name| self.mage_elements.get(name));
        }
        let index = self.actors.kind_index(&spec.monster).unwrap();
        self.create(spec, index, at, pay)
    }
    fn create(
        &mut self,
        spec: Spec,
        index: usize,
        at: [f32; 3],
        pay: impl FnOnce(i32) -> bool,
    ) -> Result<u64, String> {
        self.create_equipped(spec, index, at, None, pay)
    }

    fn create_equipped(&mut self, mut spec: Spec, index: usize, at: [f32; 3],
        item: Option<&crate::ground_item::GroundItem>, pay: impl FnOnce(i32) -> bool) -> Result<u64, String> {
        let kind = self.actors.kind(index);
        let skill = spec.skill;
        let mut path = Chaser::new(UnitSize::from_size_x(kind.size[0] as i32));
        path.arrive_hd = kind.melee_arrive_hd();
        if spec.flying {
            path.move_mask = nav::mask::FLYING_UNIT;
        }
        if !pay(spec.mana256) {
            return Err("insufficient cast mana at release".into());
        }
        let id = self.actors.spawn(index, at, 0.);
        let mut seed = D2Seed::for_unit(self.seed, id | FRIENDLY_BIT);
        let k = self.actors.kind(index);
        let mut components = units::roll_components(&mut seed, &k.components);
        if let Attack::Skeleton { shield_roll, .. } = spec.attack {
            raise_skeleton::apply_components(&mut components, self.skeleton_mastery_rank, &mut self.skeleton_owner_seed, shield_roll);
        }
        if let Attack::Mage { corpse_element } = spec.attack {
            raise_skeleton::apply_mage(&mut components, self.skeleton_mastery_rank,
                &mut self.skeleton_owner_seed, corpse_element);
        }
        let hp = units::roll_hp(&mut seed, k.hp_range, 0);
        // Monster initialization sets HPREGEN before the summon skill modifies maximum life.
        let golem_regen256 = if crate::skill_identity::retail(skill) && matches!(skill, 85 | 90) { units::regen_per_frame256(hp, k.damage_regen) } else { 0 };
        let golem = self.golem_mastery_book.as_ref().and_then(|b| b.summon(skill, self.golem_mastery_rank, hp));
        let skeleton = self.skeleton_mastery.as_ref().and_then(|book| book.train(&mut spec, self.skeleton_mastery_rank, hp));
        let max256 = skeleton.map(|s| s.max_life256).or_else(|| golem.map(|g| g.max_life256)).unwrap_or(hp << 8);
        let max256 = spirit_aura::spawn_life256(&spec.attack, max256);
        let grizzly = self.bear.as_ref().filter(|_| skill == 247 && crate::skill_identity::retail(247)).map(|b| *b.spawn_stats()); // CL1.skill-247
        let u = self.actors.unit_mut(id).unwrap();
        let max256 = spirit_wolf::apply_spawn(&spec.attack, grizzly.as_ref(), u, max256);
        u.components = components;
        u.hp = max256 >> 8;
        u.hp_max = u.hp;
        u.hp256 = max256;
        if let Attack::FireStrike(_, _, _, defense) = spec.attack {
            u.resist_add[2] += defense.fire_resist;
        }
        if let Some(source) = &self.summon_resist {
            source.apply(u, &spec, item, self.summon_resist_rank);
        }
        self.actors.set_mode(id, spec.spawn);
        while self
            .pets
            .iter()
            .filter(|p| p.spec.pet_type == spec.pet_type)
            .count()
            >= spec.max
        {
            let oldest = self
                .pets
                .iter()
                .position(|p| p.spec.pet_type == spec.pet_type)
                .unwrap();
            self.retire(oldest, "Pet limit");
        }
        path.stagger(id as u32);
        let holy_fire = match spec.attack {
            Attack::FireStrike(_, _, aura, _) => Some(holy_fire::State::new(aura, self.actors.frame)),
            _ => None,
        };
        let golem_fx = match spec.attack {
            Attack::FireStrike(..) => Some(crate::classfx::GolemAura::HolyFire),
            Attack::Iron { .. } => {
                let aura = crate::classfx::GolemAura::IronThorns;
                aura.started(id | FRIENDLY_BIT, at);
                Some(aura)
            }
            _ => None,
        }.map(|aura| holy_fire::fx::Presentation::new(aura, at));
        println!(
            "906 companion spawn skill={skill} actor={} friendly={} position={at:?} type={} limit={}",
            spec.monster,
            id | FRIENDLY_BIT,
            spec.pet_type,
            spec.max
        );
        self.pets.push(Pet {
            id,
            spec,
            path,
            target: None,
            spell_target: None,
            wait: 0.,
            recovery: None,
            eat: None,
            equipment: item.cloned(),
            movement_rate: 1. + golem.map_or(0, |g| g.velocity_pct) as f32 / 100.,
            golem,
            skeleton,
            max_life256: max256,
            oak_life256: 0,
            might: Default::default(),
            #[cfg(feature = "map-viewer")]
            thorns: Default::default(),
            golem_regen256,
            visible: Default::default(),
            rage_seconds: 0.,
            bear_strike: None,
            goat: Default::default(),
            holy_fire,
            golem_fx,
            expires: None,
            seed,
        });
        Ok(id | FRIENDLY_BIT)
    }
    pub fn clear(&mut self) {
        self.golem_mastery_rank = 0;
        self.skeleton_mastery_rank = 0;
        self.skeleton_owner_seed = D2Seed::for_unit(self.seed, 0);
        self.summon_resist_rank = 0;
        death_fx::reset();
        vines::reset();
        if let Some(blast) = &mut self.fire_death {
            blast.clear(self.actors.frame);
        }
        self.bind_interrupt();
        self.clear_corpse_effects();
        self.flights.clear();
        self.trails.clear();
        self.clear_barriers();
        for (id, _) in std::mem::take(&mut self.retired) {
            self.actors.remove(id);
        }
        for pet in self.pets.drain(..) {
            if pet.spec.skill == 377 && crate::skill_identity::retail(377) {
                self.revoked_links.push(pet.id | FRIENDLY_BIT);
            }
            self.actors.remove(pet.id);
        }
    }
    pub fn tick(
        &mut self,
        enemies: &mut UnitRegistry,
        grid: &d2r_game::walkability::CollisionGrid,
        owner: [f32; 3],
        dt: f32,
        town: bool,
        floor: &dyn Fn(f32, f32) -> Option<f32>,
        support: &mut SupportFrame,
    ) {
        if !dt.is_finite() || dt <= 0. {
            return;
        }
        self.clear_retired_links(enemies);
        #[cfg(feature = "map-viewer")]
        self.tick_paladin_auras(enemies, owner);
        self.advance_corpse_effects(dt);
        // The vine pods' Range ends and the recycler delays; a delay hides the corpse it
        // consumed at its hide frame (classic NODRAW; the corpse was already spent by consume_if).
        if vines::on() {
            for id in vines::tick(dt) {
                if enemies.unit(id).is_some_and(|u| u.mode == Mode::Dead && u.corpse_death == 0) {
                    enemies.remove(id);
                }
            }
        }
        self.flights.retain_mut(|f| f.tick(dt, grid, enemies));
        self.trails
            .retain_mut(|t| !town && t.tick(dt, enemies, &mut self.next_shot, floor));
        let mut budget = FrameBudget::default();
        // CL1.skill-226: classic spirit aura recipients (squared sub-tile range, no town room) and the Oak Sage life.
        let aura = self.spirit_aura_source();
        let towns = enemies.corpse_towns.clone();
        let aura_at = |pos: [f32; 3]| spirit_aura::recipient(aura, pos, &towns);
        self.apply_oak_sage_life(aura, &towns);
        self.publish_spirit_aura(aura, &towns, owner); // Target state overlays
        // The live summons for their body effect entities.
        let summons: Vec<_> = self.pets.iter().filter_map(|p| {
            self.actors.unit(p.id).filter(|u| u.live()).map(|u| crate::classfx::summon_body::Summon {
                skill: p.spec.skill, unit: p.id | FRIENDLY_BIT, monstats: u.monstats.clone(), pos: u.pos, facing: u.facing,
            })
        }).collect();
        crate::classfx::summon_body::publish(summons);
        support.aura = aura_at(owner);
        if support.aura.retaliation256 > 0 {
            for &id in &support.melee_attackers {
                enemies.damage_element_table(
                    id,
                    "Barbs Aura",
                    None,
                    0,
                    [support.aura.retaliation256; 2],
                );
            }
        }
        let mut occupancy = nav::Occupancy::default();
        for u in self
            .actors
            .units()
            .iter()
            .chain(enemies.units())
            .filter(|u| u.live())
        {
            occupancy.add_unit(
                nav::cell_of(xz(u.pos)),
                UnitSize::from_size_x(u.size[0] as i32),
                nav::mask::MONSTER,
            );
        }
        let kinds = self
            .pets
            .iter()
            .any(|p| matches!(p.spec.attack, Attack::Original(_)))
            .then(|| self.actors.kinds().to_vec());
        if let Some(r) = &mut self.revives {
            r.ai.begin(&self.actors);
        }
        for p in &mut self.pets {
            if let Some(t) = &mut p.expires {
                *t -= dt;
                if *t <= 0. {
                    continue;
                }
            }
            let u = self.actors.unit(p.id).unwrap();
            if !u.live() {
                if p.spec.skill == 377 && crate::skill_identity::retail(377) {
                    enemies.revoke_health_links(p.id | FRIENDLY_BIT);
                }
                continue;
            }
            let kind = self.actors.kind(u.kind);
            let own = xz(u.pos);
            let might = p.might.percent(enemies.frame);
            let mut recipient_aura = aura_at(u.pos);
            recipient_aura.damage_percent += might;
            if u.cast.is_some() && p.spec.skill == 95 && crate::skill_identity::retail(95) && p.spec.monster == "fallenshaman1" {
                self.flights.extend(p.shaman_action(&mut self.actors, enemies, dt, town, &mut self.next_shot));
                continue;
            }
            p.spell_target = None;
            if p.goat.pending() {
                if let Some(goat) = &mut self.goat {
                    goat.advance(&mut p.goat, &mut p.seed, p.id | FRIENDLY_BIT, u, kind,
                        dt, town, grid, enemies, recipient_aura);
                }
                continue;
            }
            if p.bear_strike.is_some() {
                if let Some(bear) = &mut self.bear {
                    bear.advance(&mut p.bear_strike, &mut p.seed, p.id | FRIENDLY_BIT, u, kind,
                        dt, town, grid, enemies, recipient_aura);
                }
                continue;
            }
            if let Some(pod) = &p.spec.pod {
                p.visible.update(pod, u, dt, &mut self.next_shot);
            }
            p.rage_seconds = (p.rage_seconds - dt).max(0.);
            if let Some((r, remaining)) = &mut p.recovery {
                *remaining -= dt;
                if *remaining <= 0. {
                    if crate::skill_identity::retail(r.skill) {
                        if r.skill == 307 {
                            support.heal_life_percent = r.percent;
                        } else {
                            support.heal_mana_percent = r.percent;
                        }
                    }
                    p.recovery = None;
                }
            }
            if u.mode == Mode::Skill1 {
                if let (Attack::Defiler(_, cfg), Some(id), Some(at)) =
                    (&p.spec.attack, p.target, kind.hit_seconds("skill1"))
                {
                    if u.clip_t + dt >= at {
                        p.target = None;
                        if !town {
                            enemies.install_health_links(
                                p.id | FRIENDLY_BIT,
                                id,
                                cfg.percent,
                                cfg.cap,
                                cfg.count,
                                cfg.radius,
                                cfg.frames,
                            );
                        }
                    }
                }
                if let (Attack::Plague(cfg), Some(id), Some(at)) =
                    (&p.spec.attack, p.target, kind.hit_seconds("skill1"))
                {
                    if u.clip_t + dt >= at {
                        p.target = None;
                        if let Some(t) = enemies
                            .unit(id)
                            .filter(|t| !town && enemies.companion_enemy(t))
                        {
                            self.trails
                                .push(plague::Trails::start(cfg.clone(), p.id, t.pos));
                        }
                    }
                }
                if let (Some(h), Attack::Recycle(r), Some(at)) =
                    (p.eat, &p.spec.attack, kind.hit_seconds("skill1"))
                {
                    if u.clip_t + dt >= at {
                        p.eat = None;
                        let needed = crate::skill_identity::retail(r.skill)
                            && if r.skill == 307 {
                                support.needs_life
                            } else {
                                support.needs_mana
                            };
                        let mut body = None;
                        if needed
                            && crate::corpse::consume_if(enemies, r.skill, h, |b| {
                                body = Some(b.pos);
                                in_melee_range_on(grid, kind, own, xz(b.pos), b.size[0])
                            })
                        {
                            p.recovery = Some((*r, r.delay));
                            p.wait = r.repeat;
                            // Cltprgfunc1 93, the recycler delay on the eaten corpse.
                            if let (Some(pod), Some(at), true) = (&p.spec.pod, body, vines::on()) {
                                vines::recycle(pod, r.skill, p.id | FRIENDLY_BIT, &p.spec.monster, Some(h.id), at, u.facing);
                            }
                        }
                    }
                }
            }
            if matches!(u.mode, Mode::Attack1 | Mode::Attack2) {
                if let (Some(h), Some((rage, _)), Some(at)) =
                    (p.eat, p.spec.rage, kind.hit_seconds(u.mode.clip()))
                {
                    if u.clip_t + dt >= at {
                        p.eat = None;
                        if !town
                            && crate::corpse::consume_if(enemies, rage.skill, h, |body| {
                                in_melee_range_on(grid, kind, own, xz(body.pos), body.size[0])
                            })
                        {
                            p.rage_seconds = rage.delay;
                        }
                    }
                    continue;
                }
                if let (Some(id), Some(at)) = (p.target, kind.hit_seconds(u.mode.clip())) {
                    if u.clip_t + dt >= at {
                        p.target = None;
                        let shoot = if crate::skill_identity::retail(p.spec.skill) {
                            match p.spec.skill {
                                80 => p.spec.shots.get(u.components[11] as usize),
                                95 if u.mode == Mode::Attack2 && p.spec.monster == "quillrat1" => p.spec.shots.first(),
                                376 if u.mode == Mode::Attack2 => p.spec.shots.first(),
                                _ => None,
                            }
                        } else {
                            None
                        };
                        if let Some(shot) = shoot {
                            if let Some(t) = enemies
                                .unit(id)
                                .filter(|t| !town && enemies.companion_enemy(t))
                            {
                                self.next_shot += 1;
                                if let Some(f) = projectile::Flight::launch(
                                    self.next_shot,
                                    p.id,
                                    &p.spec.monster,
                                    shot.at_action(&p.spec.attack, might),
                                    u.pos,
                                    t.pos,
                                ) {
                                    self.flights.push(f);
                                }
                            }
                            continue;
                        }
                        if !town
                            && enemies.unit(id).is_some_and(|t| {
                                enemies.companion_enemy(t)
                                    && in_melee_range_on(grid, kind, own, xz(t.pos), t.size[0])
                            })
                        {
                            let target = enemies.unit(id).unwrap();
                            if let (Some(golem), Some(book)) = (p.golem, &mut self.golem_mastery_book) {
                                let slot = usize::from(u.mode == Mode::Attack2);
                                if !book.connects(golem, slot, &mut p.seed, target, enemies, recipient_aura.attack_rate_percent) {
                                    continue;
                                }
                            }
                            if let Some(stats) = p.skeleton.filter(|s| s.attack_rating.is_some()) {
                                if !self.incoming.as_mut().is_some_and(|data| data.skeleton_connects(stats, &mut p.seed, target, enemies, recipient_aura.attack_rate_percent)) {
                                    continue;
                                }
                            }
                            let before = target.hp256;
                            let mut blood_heal = None;
                            enemies.with_companion_attacker(p.id | FRIENDLY_BIT, |enemies| match p
                                .spec
                                .attack
                            {
                                Attack::Original(ranges) => {
                                    let slot = usize::from(u.mode == Mode::Attack2);
                                    enemies.damage_physical_table(
                                        id,
                                        &p.spec.name,
                                        None,
                                        ranges.range(slot, might),
                                    );
                                }
                                Attack::Physical(range) | Attack::DireWolf(range, _) | Attack::Clay { range, .. } | Attack::Defiler(range, _) | Attack::Iron{base:range,..} => {
                                    let pct = recipient_aura.damage_percent
                                        + if p.rage_seconds > 0. {
                                            p.spec.rage.map_or(0, |(r, _)| r.percent)
                                        } else {
                                            0
                                        };
                                    let hit = enemies.damage_physical_table(
                                        id,
                                        &p.spec.name,
                                        None,
                                        range.map(|d| d + units::apply_ratio(d, pct, 100)),
                                    );
                                    if let Attack::Clay { slow_pct, .. } = p.spec.attack
                                        && hit != units::UnitHitResult::NoUnit {
                                        enemies.apply_slowed(id, slow_pct, units::SlowEvent::DealtMelee);
                                    }
                                }
                                Attack::Skeleton { normal256, damage_percent, .. } => {
                                    let percent = damage_percent + recipient_aura.damage_percent;
                                    enemies.damage_physical_table(id, &p.spec.name, None,
                                        normal256.map(|d| d + units::apply_ratio(d, percent, 100)));
                                }
                                Attack::FireStrike(physical, mut fire, aura, _) => {
                                    if p.holy_fire.as_ref().is_some_and(|s| s.active) {
                                        for (damage, bonus) in fire.iter_mut().zip(aura.melee256) {
                                            *damage += bonus;
                                        }
                                    }
                                    enemies.damage_fire_strike(
                                        id,
                                        &p.spec.name,
                                        physical.map(|d| d + units::apply_ratio(d, might, 100)),
                                        fire,
                                    );
                                }
                                Attack::Blood { range, leech_percent, owner_percent, ref drain } => {
                                    let pct = recipient_aura.damage_percent;
                                    let range = range.map(|d| d + units::apply_ratio(d, pct, 100));
                                    let drain = drain.get(&enemies.unit(id).unwrap().monstats).copied().unwrap_or(0);
                                    let base = enemies.blood_golem_melee(id, range, drain);
                                    blood_heal = Some((units::apply_ratio(base, leech_percent, 100), owner_percent));
                                }
                                Attack::Aura(_)
                                | Attack::Recycle(_)
                                | Attack::Mage { .. }
                                | Attack::Plague(_) => {}
                                Attack::SpiritWolf(spirit_wolf::SpiritWolf { cold256: range, cold_frames: len, .. }) => {
                                    if let (Some(cold),Some(t))=(&self.cold,enemies.unit(id)) {
                                        if let Some(target)=cold.targets.get(&t.monstats) {
                                            let n=d2r_game::missile_unit_hit::length_after_cold_resist(len,enemies.effective_resist(t)[4]);
                                            if let d2r_game::missile_unit_hit::ColdOutcome::Cold{frames,cold_effect}=d2r_game::missile_unit_hit::cold_outcome(n,target,cold.cold_div) {
                                                support.chills.push((id,p.spec.name.clone(),frames,cold_effect));
                                            }
                                        }
                                    }
                                    enemies.damage_element_table(
                                        id,
                                        &p.spec.name,
                                        None,
                                        4,
                                        range,
                                    );
                                }
                            });
                            let after = enemies.unit(id).unwrap().hp256;
                            if let Some((gain, owner_pct)) = blood_heal {
                                let unit = self.actors.unit_mut(p.id).unwrap();
                                let cap = p.max_life256;
                                support.blood_golem_heal(unit, cap, gain, owner_pct, owner);
                            }
                            println!(
                                "906 companion attack skill={} pet={} hostile={id} action={at:.4} hp256={before}->{after}",
                                p.spec.skill,
                                p.id | FRIENDLY_BIT
                            );
                            if after < before {
                                if let Some(left) = &mut p.spec.attacks_left {
                                    *left -= 1;
                                }
                            }
                        }
                    }
                }
                continue;
            }
            if !u.mode.looped() {
                continue;
            }
            p.wait = (p.wait - dt).max(0.);
            if p.wait > 0. {
                continue;
            }
            let distance = |a, b| nav::source_distance(nav::cell_of(a), nav::cell_of(b));
            let far = distance(own, xz(owner)) > p.spec.leash_cells;
            let support_pet = matches!(p.spec.attack, Attack::Aura(_) | Attack::Recycle(_));
            let corpse = match p.spec.attack {
                Attack::Recycle(r)
                    if !far
                        && crate::skill_identity::retail(r.skill)
                        && (if r.skill == 307 {
                            support.needs_life
                        } else {
                            support.needs_mana
                        }) =>
                {
                    support::recycler_target(enemies, own, r).map(|(h, pos)| (r, h, pos))
                }
                _ => None,
            };
            let has_opponent = p.spec.rage.is_some()
                && enemies.units().iter().any(|e| {
                    enemies.companion_enemy(e) && distance(own, xz(e.pos)) <= p.spec.acquire_cells
                });
            let corpse = corpse.or_else(|| {
                let (r, chance) = p.spec.rage?;
                if town
                    || far
                    || p.rage_seconds > 0.
                    || (has_opponent && p.seed.roll_limited(100) >= chance)
                {
                    return None;
                }
                support::recycler_target(enemies, own, r).map(|(h, pos)| (r, h, pos))
            });
            if let Some((r, h, pos)) = corpse {
                let target_size = enemies.unit(h.id).unwrap().size[0];
                if in_melee_range_on(grid, kind, own, xz(pos), target_size) {
                    if r.skill == 314 && crate::skill_identity::retail(314) {
                        p.eat = Some(h);
                        p.target = None;
                        self.actors.set_mode(p.id, Mode::Attack1);
                    } else if crate::skill_identity::retail(r.skill) {
                        p.eat = Some(h);
                        self.actors.set_mode(p.id, Mode::Skill1);
                    }
                    continue;
                }
            }
            let target = (!town && !far && !support_pet)
                .then(|| {
                    enemies
                        .units()
                        .iter()
                        .filter(|e| enemies.companion_enemy(e))
                        .map(|e| (distance(own, xz(e.pos)), e))
                        .filter(|(d, _)| *d <= p.spec.acquire_cells)
                        .min_by_key(|(d, e)| (*d, e.id))
                        .map(|(_, e)| e)
                })
                .flatten();
            let goal = corpse.map_or_else(
                || target.map_or(xz(owner), |e| xz(e.pos)),
                |(_, _, pos)| xz(pos),
            );
            if let Some(t) = target.filter(|_| corpse.is_none()) {
                if matches!(p.spec.attack, Attack::Original(_)) {
                    if let (Some(book), Some(kinds)) = (&mut self.revives, &kinds) {
                        let frame = crate::map_monster_ai::AiFrame {
                            target: t.pos,
                            target_size: t.size[0],
                            dt,
                            walk_rate: p.movement_rate,
                            floor,
                            level_id: None,
                        };
                        book.ai.unit_tick(
                            &mut self.actors,
                            grid,
                            &occupancy,
                            kinds,
                            p.id,
                            &frame,
                            &mut budget,
                        );
                        if p.spec.monster == "fallenshaman1" {
                            book.start_shaman_cast(&mut self.actors, p, t);
                            if p.spell_target.is_some() { continue; }
                        }
                        if self
                            .actors
                            .unit(p.id)
                            .is_some_and(|u| matches!(u.mode, Mode::Attack1 | Mode::Attack2))
                        {
                            p.target = Some(t.id);
                        }
                    }
                    continue;
                }
                let melee = in_melee_range_on(grid, kind, own, goal, t.size[0]);
                if melee && p.spec.skill == 373 && crate::skill_identity::retail(373) {
                    if self.goat.as_mut().is_some_and(|goat|
                        goat.start(&mut p.goat, &mut p.seed, kind, u, t, enemies, recipient_aura)) {
                        self.actors.unit_mut(p.id).unwrap().facing =
                            (goal[1] - own[1]).atan2(goal[0] - own[0]);
                        self.actors.set_mode(p.id, Mode::Attack1);
                    }
                    continue;
                }
                if melee && p.spec.skill == 247 && crate::skill_identity::retail(247) {
                    if let Some((mode, delay, strike)) = self.bear.as_mut().and_then(|bear|
                        bear.start(&mut p.seed, kind, u, t, enemies, recipient_aura)) {
                        p.bear_strike = Some(strike);
                        p.wait = delay;
                        self.actors.unit_mut(p.id).unwrap().facing = (goal[1] - own[1]).atan2(goal[0] - own[0]);
                        self.actors.set_mode(p.id, mode);
                    }
                    continue;
                }
                if let Attack::Defiler(_, cfg) = p.spec.attack {
                    if enemies.can_health_link(p.id | FRIENDLY_BIT, t.id, cfg.cap)
                        && kind.hit_seconds("skill1").is_some_and(|t| t > 0.)
                        && !crate::map_monsters::units_test_collision(
                            grid,
                            nav::cell_of(own),
                            kind.size[0],
                            nav::cell_of(goal),
                            t.size[0],
                            nav::mask::MISSILE_BARRIER,
                        )
                    {
                        p.target = Some(t.id);
                        self.actors.unit_mut(p.id).unwrap().facing =
                            (goal[1] - own[1]).atan2(goal[0] - own[0]);
                        self.actors.set_mode(p.id, Mode::Skill1);
                        continue;
                    }
                }
                if let Attack::Plague(cfg) = &p.spec.attack {
                    if enemies.is_poisoned(t.id)
                        || enemies.effective_resist(t)[5] >= 100
                    {
                        self.actors.set_mode(p.id, Mode::Neutral);
                        continue;
                    }
                    if melee && kind.hit_seconds("skill1").is_some_and(|t| t > 0.) {
                        p.target = Some(t.id);
                        p.wait = cfg.cooldown;
                        self.actors.set_mode(p.id, Mode::Skill1);
                        continue;
                    }
                }
                let retail = crate::skill_identity::retail(p.spec.skill);
                let shoot = retail && (matches!(p.spec.skill, 80) || (p.spec.skill == 376 && !melee));
                let mode = if shoot && p.spec.skill == 376 {
                    Mode::Attack2
                } else {
                    Mode::Attack1
                };
                let sight = !crate::map_monsters::units_test_collision(
                    grid,
                    nav::cell_of(own),
                    kind.size[0],
                    nav::cell_of(goal),
                    t.size[0],
                    nav::mask::MISSILE_BARRIER,
                );
                if (melee || (shoot && sight))
                    && kind.hit_seconds(mode.clip()).is_some_and(|s| s > 0.)
                {
                    if retail
                        && matches!(p.spec.skill, 32 | 70 | 75 | 85 | 90 | 94)
                        && p.seed.roll_limited(100) >= 80
                    {
                        self.actors.set_mode(p.id, Mode::Neutral);
                        p.wait = 10. / 25.;
                        continue;
                    }
                    self.actors.unit_mut(p.id).unwrap().facing =
                        (goal[1] - own[1]).atan2(goal[0] - own[0]);
                    self.actors.set_mode(p.id, mode);
                    p.target = Some(t.id);
                    continue;
                }
            } else if corpse.is_none() && distance(own, goal) <= 7 {
                self.actors.set_mode(p.id, Mode::Neutral);
                continue;
            }
            let step = p.path.next_step(
                grid,
                own,
                goal,
                kind.velocity * p.movement_rate * p.goat.walk_rate(enemies.frame) * HD_PER_S_PER_VELOCITY,
                dt,
                &mut budget,
            );
            if let Some(y) = floor(step.pos[0], step.pos[1]).filter(|y| y.is_finite()) {
                let u = self.actors.unit_mut(p.id).unwrap();
                u.pos = [step.pos[0], y, step.pos[1]];
                u.facing = step.facing;
                self.actors.set_mode(
                    p.id,
                    if step.moved {
                        Mode::Walk
                    } else {
                        Mode::Neutral
                    },
                );
            }
        }
        // Incoming hits and reflected melee can have entered DT before this frame advance.
        if self.fire_death.is_some()
            && let Some(index) = self.pets.iter().position(|p| {
                p.spec.skill == 94 && crate::skill_identity::retail(94) && self.actors.unit(p.id).is_some_and(|u| u.mode == Mode::Death)
            })
        {
            self.retire(index, "Pet lifetime");
        }
        self.advance_actor_frames(dt, enemies.regen_off);
        self.advance_barriers(enemies, owner, grid, floor);
        for pet in &mut self.pets {
            if let (Some(fx), Some(actor)) = (&pet.golem_fx, self.actors.unit(pet.id).filter(|u| u.live())) {
                *fx.pose.lock().unwrap_or_else(|e| e.into_inner()) = (actor.pos, actor.facing);
            }
            if let (Some(state), Some(actor)) = (&mut pet.holy_fire, self.actors.unit(pet.id).filter(|u| u.live())) {
                state.update(self.actors.frame, actor, &mut pet.seed, enemies, grid, town);
            }
        }
        for index in (0..self.pets.len()).rev() {
            let p = &self.pets[index];
            if p.spec.attacks_left == Some(0)
                || p.expires.is_some_and(|t| t <= 0.)
                || self.actors.unit(p.id).is_none_or(|u| !u.live())
            {
                self.retire(index, "Pet lifetime");
            }
        }
        self.clear_retired_links(enemies);
        if let Some(blast) = &mut self.fire_death {
            blast.advance(&self.actors, enemies, &mut self.next_shot);
        }
        self.apply_life_tap(enemies, owner, support);
        let goat = self.pets.iter().find(|p| p.spec.skill == 373 && crate::skill_identity::retail(373));
        let golem = self.pets.iter().find(|p| p.golem.is_some());
        self.actors.advance_rated(dt, &|u| {
            if matches!(u.mode, Mode::Walk | Mode::Run) && let Some(pet) = golem.filter(|p| p.id == u.id) {
                return pet.movement_rate;
            }
            goat.filter(|p| p.id == u.id).map_or(1., |p| p.goat.clip_rate(u.mode, enemies.frame))
        });
        self.cull_retired(owner);
    }
    pub fn clear_retired_links(&mut self, enemies: &mut UnitRegistry) {
        for caster in self.revoked_links.drain(..) {
            enemies.revoke_health_links(caster);
        }
    }

    fn apply_life_tap(&mut self, enemies: &mut UnitRegistry, owner: [f32; 3], support: &mut SupportFrame) {
        use units::HeroCurseRecipient::*;
        for (recipient, heal) in enemies.take_life_tap_recoveries() {
            let pet_cap = match recipient {
                Companion(id) => self.pets.iter().find(|p| (p.id | FRIENDLY_BIT) == id).map(|p| p.max_life256),
                _ => None,
            };
            let unit = match recipient {
                Player => {
                    support.life_tap_player.push((heal, owner));
                    continue;
                }
                Companion(id) if id & FRIENDLY_BIT != 0 => self.actors.unit_mut(id & !FRIENDLY_BIT),
                Companion(_) => None,
                Monster(id) => enemies.unit_mut(id),
            };
            if let Some(u) = unit.filter(|u| u.live() && u.hp256 > 0 && u.hp_max > 0) {
                u.hp256 = u.hp256.saturating_add(heal).min(pet_cap.unwrap_or_else(|| u.hp_max.saturating_mul(256)));
                u.hp = u.hp256 >> 8;
                support.life_tap_cues.push((recipient, u.pos));
            }
        }
    }
    pub fn clips(&self) -> Vec<units::UnitClip> {
        let mut clips = self.actors.clips();
        for c in &mut clips {
            c.id |= FRIENDLY_BIT;
        }
        clips
    }
}

/// Resolve animation filenames from the actor's actual state machine. Compound pets can use
/// another monster's archive or a player rig while retaining their own state bindings.
pub(super) fn load_actor(
    read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    k: &mut UnitKind,
    entity: &[u8],
    entity_path: &str,
) -> Result<(crate::map_actor::ActorSet, Vec<String>), String> {
    load_actor_tier(read, k, entity, entity_path, 0)
}

pub(super) fn load_actor_tier(
    read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    k: &mut UnitKind,
    entity: &[u8],
    entity_path: &str,
    tier: u8,
) -> Result<(crate::map_actor::ActorSet, Vec<String>), String> {
    use crate::map_actor::{ActorSet, PreviewAnimation};
    use d2r_assets::actor::{read_actor_definition, read_actor_definition_parts};
    let mut variant = "lit".to_string();
    let definition = if matches!(k.monstats.as_str(), "necroskeleton" | "necromage") {
        variant = format!("{}-tier-{tier}", k.monstats);
        raise_skeleton::body_definition(k, entity, tier)?
    } else if let Ok(definition) = read_actor_definition(entity, &variant) {
        definition
    } else {
            let mut selected = BTreeMap::new();
            for (i, name) in [
                "head", "torso", "legs", "rarm", "larm", "rhand", "lhand", "shield", "special1",
            ]
            .iter()
            .enumerate()
            {
                if let Some(v) = k.components.get(i).and_then(|c| c.first()) {
                    selected.insert(name.to_string(), v.clone());
                }
            }
            variant = selected
                .iter()
                .map(|(p, v)| format!("{p}={v}"))
                .collect::<Vec<_>>()
                .join(",");
            read_actor_definition_parts(entity, &selected).map_err(|e| e.to_string())?
    };
    if k.monstats == "warputriddefiler" {
        let records = units::animdata_records(&read("data/global/animdata.d2")?)?;
        let key = units::animdata_key(&k.code, Mode::Skill1, &k.base_w);
        let r = records
            .get(&key)
            .filter(|r| r.first_tagged > 0 && r.frames > r.first_tagged)
            .ok_or("Defiler S1 action unavailable")?;
        k.hit_frames
            .push(("skill1".into(), r.first_tagged, r.frames));
    }
    let mut machine = definition.state_machine.clone();
    let mut stance = k.base_w.to_ascii_lowercase();
    if k.monstats == "valkyrie" {
        // Skill server function 16 enables STATE_VALKYRIE; the transformed live modes use
        // player class 0, with the weapon class of the equipped spear (MonEquip).
        let table =
            |name: &str| read(&format!("data/global/excel/{name}.txt")).map(|b| Tsv::parse(&b));
        let states = table("states")?;
        if !states.rows.iter().any(|r| {
            states.get(r, "state") == "valkyrie"
                && states.get(r, "transform") == "1"
                && states.get(r, "disguise") == "1"
                && states.get(r, "gfxtype") == "2"
                && states.get(r, "gfxclass") == "0"
        }) {
            return Err("Valkyrie disguise state unavailable".into());
        }
        let equipment = table("monequip")?;
        let weapons = table("weapons")?;
        let level = rank();
        let weapon = equipment
            .rows
            .iter()
            .filter(|r| {
                equipment.get(r, "monster") == "valkyrie" && equipment.get(r, "loc1") == "rarm"
            })
            .filter_map(|r| {
                Some((
                    equipment.get(r, "level").parse::<i32>().ok()?,
                    equipment.get(r, "item1"),
                ))
            })
            .filter(|(min, _)| *min <= level)
            .max_by_key(|(min, _)| *min)
            .ok_or("Valkyrie equipment row unavailable")?
            .1;
        stance = weapons
            .rows
            .iter()
            .find(|r| weapons.get(r, "code") == weapon)
            .map(|r| weapons.get(r, "wclass").to_string())
            .ok_or("Valkyrie weapon class unavailable")?;
        let amazon = read("data/hd/character/player/amazon.json")?;
        let rig = read_actor_definition(&amazon, "lit").map_err(|e| e.to_string())?;
        if definition.skeleton != rig.skeleton {
            return Err("Valkyrie disguise skeleton mismatch".into());
        }
        machine = rig.state_machine;
        let records = units::animdata_records(&read("data/global/animdata.d2")?)?;
        let key = units::animdata_key("AM", Mode::Attack1, &stance);
        let rec = records
            .get(&key)
            .filter(|r| r.first_tagged > 0 && r.first_tagged < r.frames)
            .ok_or("Amazon equipped A1 action unavailable")?;
        k.hit_frames.retain(|(name, ..)| name != "attack1");
        k.hit_frames
            .push(("attack1".into(), rec.first_tagged, rec.frames));
    }
    let state: serde_json::Value =
        serde_json::from_slice(&read(&machine)?).map_err(|e| e.to_string())?;
    let paths: BTreeMap<_, _> = state["animations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| Some((a["name"].as_str()?, a["filename"].as_str()?)))
        .collect();
    let mut archives = BTreeMap::new();
    let mut clips = Vec::new();
    for s in state["states"].as_array().into_iter().flatten() {
        let Some(mode) = s["name"]
            .as_str()
            .and_then(|v| v.strip_prefix("State_"))
            .map(str::to_ascii_lowercase)
        else {
            continue;
        };
        if !super::COW_CLIPS.contains(&mode.as_str()) && mode != "skill3" {
            continue;
        }
        let Some(bindings) = s["animationBindings"].as_object() else {
            continue;
        };
        let first = |v: &serde_json::Value| v.as_array()?.first()?.as_str().map(str::to_owned);
        let mut options: Vec<_> = bindings.values().filter_map(first).collect();
        options.sort();
        options.dedup();
        let Some(name) = bindings
            .get(&stance)
            .and_then(first)
            .or_else(|| (options.len() == 1).then(|| options.remove(0)))
        else {
            continue;
        };
        let Some(path) = paths.get(name.as_str()) else {
            continue;
        };
        let Some((dir, key)) = path.rsplit_once('/') else {
            continue;
        };
        let Some(key) = key.strip_suffix(".animation") else {
            continue;
        };
        let archive = format!("{dir}/combined.animations");
        let data = archives.entry(archive.clone()).or_insert_with(|| {
            read(&archive).and_then(|b| d2r_assets::gr2::Reader::new(&b).map_err(|e| e.to_string()))
        });
        let clip = data
            .as_mut()
            .ok()
            .and_then(|r| d2r_animation::decode::read_animation(r, key).ok())
            .or_else(|| {
                let bytes = read(path).ok()?;
                let mut r = d2r_assets::gr2::Reader::new(&bytes).ok()?;
                d2r_animation::decode::read_animation(&mut r, key).ok()
            });
        if let Some(clip) = clip {
            clips.push((mode, clip));
        }
    }
    let names = clips.iter().map(|(n, _)| n.clone()).collect();
    let actor = ActorSet::load_preview(
        &mut super::ReadSource(read),
        entity_path,
        entity,
        &variant,
        &definition,
        0,
        PreviewAnimation::Compound(clips),
    )
    .map_err(|e| e.to_string())?;
    Ok((actor, names))
}

fn xz(p: [f32; 3]) -> [f32; 2] {
    [p[0], p[2]]
}
pub static ROSTER: LazyLock<Mutex<Roster>> = LazyLock::new(|| Mutex::new(Roster::new(vec![], 0)));

pub(crate) fn position_facing(id: u64) -> Option<([f32; 3], f32)> {
    if id & FRIENDLY_BIT == 0 { return None; }
    let roster = ROSTER.lock().unwrap_or_else(|e| e.into_inner());
    roster.actors.unit(id & !FRIENDLY_BIT).filter(|u| u.live()).map(|u| (u.pos, u.facing))
}

pub fn revive_color_ids() -> BTreeSet<u64> {
    ROSTER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .revived_ids()
}

pub fn render_units<T>(mut map: impl FnMut(&units::Unit, &UnitKind, u64) -> T) -> Vec<T> {
    let r = ROSTER.lock().unwrap_or_else(|e| e.into_inner());
    r.actors
        .units()
        .iter()
        .filter(|u| !vines::is_vine(&u.monstats))
        .map(|u| map(u, r.actors.kind(u.kind), u.id | FRIENDLY_BIT))
        .collect()
}
