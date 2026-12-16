//! The ordinary Paladin short-sword attack and the selected Might caster stat.
use super::{Read, int, selected_aura, tsv_rows};
use crate::corpse::{LivingHandle, in_town, resolve_living};
use crate::map_actor::PlayerActor;
use crate::map_cows::companions::DefenseRolls;
use crate::map_monsters::{MASK_PLAYER_FLYING, units_test_collision};
use crate::map_particles::castapi::{
    collision,
    diabskills::{ANIMDATA, read_animdata, event_tick},
};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_player_hit::{player_level, roll_melee_pct256};
use crate::map_units::{
    D2Seed, PLAYER_SIZE, Unit, UnitRegistry, in_melee_range, with_units,
};
use crate::weaponcast::MountedWeaponStats;
use d2r_game::{path::cell_of, skills::Tsv, walkability::CollisionGrid};
use std::{collections::BTreeMap, sync::Mutex};

pub const MIGHT: u32 = 98;
use crate::classes::PALADIN_ATTACK_CLIP as CLIP;
type Row = BTreeMap<String, String>;
mod sacrifice;
mod start_sound;
pub use start_sound::MeleeStartSound;
mod smite;
mod conversion;
pub use smite::{SMITE_HIT_CLASS, SmiteStartSound};
pub mod stun_overlay;
#[cfg(test)]
pub(crate) mod tests;

struct Combat {
    strength: i32,
    dexterity: i32,
    attack_rating: i32,
    might: [i32; 2],
    sacrifice: Option<sacrifice::Rules>,
    smite: Option<smite::Rules>,
    conversion: Option<conversion::Rules>,
    contact_s: f32,
    defenses: DefenseRolls,
    seed: D2Seed,
}

static COMBAT: Mutex<Option<Combat>> = Mutex::new(None);

impl Combat {
    fn read(read: Read, might: &Row, skills: &[Row]) -> Result<Self, String> {
        if !crate::skill_identity::retail(MIGHT) || !crate::skill_identity::retail(0) {
            return Err("Might or Attack skill id is not retail".into());
        }
        let matches = |row: &Row, fields: &[(&str, &str)]| {
            fields
                .iter()
                .all(|&(key, value)| row.get(key).is_some_and(|s| s == value))
        };
        if !matches(
            might,
            &[
                ("*Id", "98"),
                ("charclass", "pal"),
                ("srvdofunc", "65"),
                ("aurastate", "might"),
                ("aurastat1", "damagepercent"),
                ("aurastatcalc1", "ln34"),
            ],
        ) || !skills.iter().any(|row| {
            matches(
                row,
                &[
                    ("*Id", "0"),
                    ("skill", "Attack"),
                    ("anim", "A1"),
                    ("srvstfunc", "1"),
                    ("srvdofunc", "1"),
                    ("SrcDam", "128"),
                    ("leftskill", "1"),
                ],
            )
        }) {
            return Err("unrecognized installed Might or Attack row".into());
        }
        let stat = |row: &Row, key: &str| int(row, key).ok_or_else(|| format!("missing {key}"));
        let chars = tsv_rows(&read("data/global/excel/charstats.txt")?);
        let pal = chars
            .iter()
            .find(|r| matches(r, &[("class", "Paladin")]))
            .ok_or("missing Paladin")?;
        let dexterity = stat(pal, "dex")?;
        let action = read_animdata(&read(ANIMDATA)?, "PAA11HS")?;
        let mut contacts = action
            .events
            .iter()
            .filter(|&&(f, k)| f < action.frames && k == 1);
        let &(frame, _) = contacts.next().ok_or("no PAA11HS contact")?;
        if contacts.next().is_some() {
            return Err("ambiguous PAA11HS contact".into());
        }
        let ticks = event_tick(frame, action.speed).ok_or("PAA11HS speed missing")?;
        let table =
            |name: &str| read(&format!("data/global/excel/{name}.txt")).map(|b| Tsv::parse(&b));
        let weapons = read("data/global/excel/weapons.txt").map(|b| tsv_rows(&b));
        Ok(Self {
            strength: stat(pal, "str")?,
            conversion: crate::skill_identity::retail(116)
                .then(|| skills.iter().find(|r| matches(r, &[("*Id", "116")])).and_then(conversion::Rules::read))
                .flatten(),
            dexterity,
            attack_rating: 5 * dexterity - 35 + stat(pal, "ToHitFactor")?,
            might: [stat(might, "Param3")?, stat(might, "Param4")?],
            sacrifice: crate::skill_identity::retail(96)
                .then(|| {
                    skills
                        .iter()
                        .find(|r| matches(r, &[("*Id", "96")]))
                        .and_then(|row| sacrifice::Rules::read(row, weapons.as_deref().unwrap_or_default()))
                })
                .flatten(),
            contact_s: ticks as f32 / CLASSIC_HZ,
            smite: crate::skill_identity::retail(97)
                .then(|| {
                    skills
                        .iter()
                        .find(|r| matches(r, &[("*Id", "97")]))
                        .and_then(|row| {
                            smite::Rules::read(read, row, weapons.as_ref().ok()?)
                                .inspect_err(|e| eprintln!("Smite unavailable: {e}"))
                                .ok()
                        })
                })
                .flatten(),
            defenses: DefenseRolls::read(
                &table("monstats")?,
                &table("monlvl")?,
                &table("armor")?,
                0,
            )?,
            seed: D2Seed::for_unit(0, 0),
        })
    }

    fn aura_percent(&self, aura: u32, rank: i32) -> i32 {
        if crate::skill_identity::retail(aura) && aura == MIGHT && rank > 0 {
            self.might[0] + (rank - 1) * self.might[1]
        } else {
            super::concentration_damage(aura, rank)
        }
    }

    fn percent(&self, weapon: &MountedWeaponStats, aura: u32, rank: i32) -> i32 {
        self.strength * weapon.str_bonus / 100 + self.dexterity * weapon.dex_bonus / 100 + self.aura_percent(aura, rank)
    }

    fn release(
        &mut self,
        pending: &Strike,
        registry: &mut UnitRegistry,
        grid: &CollisionGrid,
        origin: [f32; 3],
        aura: u32,
    ) -> Option<()> {
        let rank = registry.damage_tables()?.level;
        let target = pending.target(registry, grid, origin)?;
        let hit = self.defenses.hit(
            &mut self.seed,
            target,
            registry,
            self.attack_rating,
            0,
            player_level(),
        )?;
        if !hit {
            return Some(());
        }
        let weapon = &pending.weapon;
        let percent = self.percent(weapon, aura, rank);
        let damage = roll_melee_pct256(&mut self.seed, weapon.damage[0], weapon.damage[1], percent);
        // Attack has SrcDam 128: Holy Fire's caster fire stats join the strike (classic SUnitDmg.cpp 354-367).
        match super::damage_aura::caster_fire256(registry) {
            Some(fire) => registry.damage_fire_strike(pending.target.id, "Attack", [damage; 2], fire),
            None => registry.damage_physical_table(pending.target.id, "Attack", None, [damage; 2]),
        };
        Some(())
    }
}

pub(super) fn install(read: Read, might: &Row, skills: &[Row], install: bool) {
    if install {
        let combat = Combat::read(read, might, skills)
            .inspect_err(|e| eprintln!("Paladin normal attack unavailable: {e}"))
            .ok();
        *COMBAT.lock().unwrap_or_else(|e| e.into_inner()) = combat;
    }
}

struct Strike {
    left_slot: bool,
    target: LivingHandle,
    weapon: MountedWeaponStats,
    contact_s: f32,
    sacrifice: Option<sacrifice::Contact>,
    conversion: Option<conversion::Contact>,
    skill: StrikeSkill,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StrikeSkill {
    Attack,
    Conversion,
    Sacrifice,
    Smite,
}

impl StrikeSkill {
    fn id(self) -> u32 {
        match self {
            Self::Attack => 0,
            Self::Sacrifice => 96,
            Self::Smite => 97,
            Self::Conversion => 116,
        }
    }

    fn animation(self) -> (&'static str, &'static str) {
        match self {
            Self::Smite => ("1hs_skill1", "Skill1"),
            Self::Attack | Self::Sacrifice | Self::Conversion => (CLIP, "Attack1"),
        }
    }
}

impl Strike {
    fn target<'a>(
        &self,
        registry: &'a UnitRegistry,
        grid: &CollisionGrid,
        origin: [f32; 3],
    ) -> Option<&'a Unit> {
        let (unit, in_reach) = melee_target(registry, grid, self.target, origin, &self.weapon)?;
        in_reach.then_some(unit)
    }
}

fn melee_target<'a>(
    registry: &'a UnitRegistry,
    grid: &CollisionGrid,
    handle: LivingHandle,
    origin: [f32; 3],
    weapon: &MountedWeaponStats,
) -> Option<(&'a Unit, bool)> {
    let unit = resolve_living(registry, handle)?;
    if weapon.range_adder < 0 || in_town(registry, unit.pos) {
        return None;
    }
    let [a, b] = [origin, unit.pos].map(|p| cell_of([p[0], p[2]]));
    let in_reach = !in_town(registry, origin)
        && in_melee_range(a, b, PLAYER_SIZE, unit.size[0], weapon.range_adder as u32, 0)
        && !units_test_collision(grid, a, PLAYER_SIZE, b, unit.size[0], MASK_PLAYER_FLYING);
    Some((unit, in_reach))
}

/// Resolve the same live handle, range and obstruction used at swing start and contact.
pub fn sacrifice_approach(
    handle: LivingHandle,
    origin: [f32; 3],
    weapon: &MountedWeaponStats,
) -> Option<([f32; 2], bool)> {
    if crate::map_player_hit::player_life().is_some_and(|p| p.life256 <= 0) {
        return None;
    }
    let grid = collision()?;
    with_units(|registry| {
        let (unit, in_reach) = melee_target(registry, &grid, handle, origin, weapon)?;
        Some(([unit.pos[0], unit.pos[2]], in_reach))
    })
}

#[derive(Default)]
pub struct NormalAttack {
    pending: Option<Strike>,
    start_sound: Option<MeleeStartSound>,
}

impl NormalAttack {
    pub fn start(
        &mut self,
        actor: &mut PlayerActor,
        target: LivingHandle,
        weapon: MountedWeaponStats,
    ) -> bool {
        self.start_equipped(actor, target, weapon, StrikeSkill::Attack)
    }

    pub fn start_sacrifice(
        &mut self,
        actor: &mut PlayerActor,
        target: LivingHandle,
        weapon: MountedWeaponStats,
    ) -> bool {
        self.start_equipped(actor, target, weapon, StrikeSkill::Sacrifice)
    }

    pub fn start_conversion(&mut self, actor: &mut PlayerActor, target: LivingHandle, weapon: MountedWeaponStats) -> bool {
        self.start_equipped(actor, target, weapon, StrikeSkill::Conversion)
    }

    pub fn start_left_conversion(&mut self, actor: &mut PlayerActor, target: LivingHandle, weapon: MountedWeaponStats) -> bool {
        if !self.start_conversion(actor, target, weapon) { return false; }
        self.pending.as_mut().unwrap().left_slot = true;
        true
    }

    pub fn update_left_conversion(&mut self, selected: bool) {
        if !selected && self.pending.as_ref().is_some_and(|s| s.left_slot) { self.pending = None; }
    }

    pub fn start_smite(
        &mut self,
        actor: &mut PlayerActor,
        target: LivingHandle,
        weapon: MountedWeaponStats,
    ) -> bool {
        self.start_equipped(actor, target, weapon, StrikeSkill::Smite)
    }

    fn start_equipped(
        &mut self,
        actor: &mut PlayerActor,
        target: LivingHandle,
        weapon: MountedWeaponStats,
        mut skill: StrikeSkill,
    ) -> bool {
        if !crate::skill_identity::retail(skill.id())
            || actor.action().is_some()
            || weapon.code != "ssd"
            || weapon.family != "1hs"
            || weapon.range_adder < 0
            || crate::map_player_hit::player_life().is_some_and(|p| p.life256 <= 0)
        {
            return false;
        }
        let Ok(mut combat) = COMBAT.lock() else {
            return false;
        };
        let Some(combat) = combat.as_mut() else {
            return false;
        };
        if skill == StrikeSkill::Smite {
            let Some(affordable) = combat.smite.as_ref().and_then(smite::Rules::affordable) else {
                return false;
            };
            if !affordable {
                skill = StrikeSkill::Attack;
            } // installed AttackNoMana
        }
        let (clip, state) = skill.animation();
        if skill == StrikeSkill::Conversion {
            let Some(affordable) = combat.conversion.as_ref().and_then(conversion::Rules::affordable) else { return false };
            if !affordable { skill = StrikeSkill::Attack; }
        }
        let contact_s = if skill == StrikeSkill::Smite {
            combat.smite.as_ref().unwrap().contact_s
        } else {
            combat.contact_s
        };
        let mut strike = Strike {
            left_slot: false,
            target,
            weapon,
            contact_s,
            sacrifice: None,
            conversion: None,
            skill,
        };
        let Some(grid) = collision() else {
            return false;
        };
        if !actor.set().duration(clip).is_ok_and(|s| s >= contact_s) {
            return false;
        }
        let Some(pos) = with_units(|reg| {
            let unit = strike.target(reg, &grid, actor.at())?;
            let pos = unit.pos;
            if skill == StrikeSkill::Sacrifice {
                strike.sacrifice =
                    Some(sacrifice::Contact::roll(combat, reg, unit, &strike.weapon)?);
            }
            if skill == StrikeSkill::Conversion {
                strike.conversion = Some(conversion::Contact::roll(combat, reg, unit, &strike.weapon)?);
            }
            Some(pos)
        }) else {
            return false;
        };
        if actor.play_action_as(clip, Some(state)).is_err() {
            return false;
        }
        actor.face(pos);
        self.start_sound = match skill {
            StrikeSkill::Attack | StrikeSkill::Conversion => None,
            StrikeSkill::Sacrifice => combat.sacrifice.as_ref().and_then(|r| r.sound.as_ref())
                .and_then(|cue| cue.mounted(&strike.weapon)),
            StrikeSkill::Smite => combat.smite.as_ref().and_then(|r| r.sound(&strike.weapon)),
        };
        self.pending = Some(strike);
        true
    }

    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn take_smite_start_sound(&mut self) -> Option<SmiteStartSound> {
        crate::skill_identity::retail(97).then(|| self.start_sound.take_if(|cue| cue.skill == 97)).flatten()
    }

    pub fn take_sacrifice_start_sound(&mut self) -> Option<MeleeStartSound> {
        crate::skill_identity::retail(96).then(|| self.start_sound.take_if(|cue| cue.skill == 96)).flatten()
    }

    pub fn cancel_deselected_skill(&mut self, selected: Option<(String, u32)>) {
        let id = match self.pending.as_ref().map(|s| s.skill) {
            Some(StrikeSkill::Sacrifice) => 96,
            Some(StrikeSkill::Smite) => 97,
            Some(StrikeSkill::Conversion) if self.pending.as_ref().is_some_and(|s| !s.left_slot) => 116,
            _ => return,
        };
        if !selected.is_some_and(|(class, skill)| crate::skill_identity::retail(skill) && class == "pal" && skill == id) {
            self.pending = None;
        }
    }

    pub fn tick(
        &mut self,
        actor: Option<&PlayerActor>,
        weapon: Option<&MountedWeaponStats>,
    ) {
        let Some(strike) = &self.pending else { return };
        let Some(actor) = actor.filter(|a| {
            a.action() == Some(strike.skill.animation().0) && weapon == Some(&strike.weapon)
        }) else {
            self.pending = None;
            return;
        };
        if actor.action_time().unwrap_or_default() < strike.contact_s {
            return;
        }
        let strike = self.pending.take().unwrap();
        if let Some(contact) = &strike.sacrifice {
            with_units(|reg| contact.release(reg, &strike, actor.at()));
            return;
        }
        if let Some(grid) = collision()
            && let Ok(mut combat) = COMBAT.lock()
            && let Some(combat) = combat.as_mut()
        {
            with_units(|reg| {
                if strike.skill == StrikeSkill::Smite {
                    smite::release(combat, &strike, reg, &grid, actor.at())
                } else if let Some(packet) = &strike.conversion {
                    packet.release(combat, &strike, reg, &grid, actor.at())
                } else {
                    combat.release(&strike, reg, &grid, actor.at(), selected_aura())
                }
            });
        }
    }
}
