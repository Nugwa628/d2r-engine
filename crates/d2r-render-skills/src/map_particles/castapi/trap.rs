//! The missiles of the server's trap
//! monsters in the connected client.
//!
//! The trap is a server monster (monstats chargeboltsentry, lightningsentry, infernosentry, deathsentry,
//! wakeofdestruction; AI AssassinSentry / DeathSentry). It attacks through the monster skill path, which sends `0x4C`
//! (skill on a unit) or `0x4D` (skill at a point) and no missile packet, so the client draws the skill's missiles from
//! that message, as for the hydra (`hydra::server`). The d2r-client trap watch pushes one [`TrapCast`]
//! per message; [`trap_frame`] starts the program units at the trap's external unit.
//!
//! SOURCE (installed tables, read at the first cast of a skill and level):
//! - skills.txt 306 BoltSentry: srvdofunc 17 (the Charged Bolt server function), srvmissilea sentrychargedbolt,
//!   cltdofunc 23, calc1 `ln12 + skill('Shock Field'.blvl)/skill('Charged Bolt Sentry'.par6)`, Param1 5, Param2 0.
//!   The bolts run the approved Charged Bolt 38 paths (`chargedbolt`: lanes, seeds, lifetime cap, heading).
//!   The count drawn is the `ln12` term (skillcalc `par1+(lvl-1)*par2`, the level from the message). The Shock Field
//!   term needs the trap owner's Shock Field base level, which the client is not sent for a monster: UNRESOLVED
//!   (the drawn count is the lower bound).
//! - skills.txt 313 sentry lightning: no srvdofunc, srvmissile sentrylightningbolt (Vel 30, Light 4, pCltDoFunc 8,
//!   Range `10 + (lvl * 2)` evaluated at the message level): one straight missile from the trap toward the target,
//!   the program's ribbon spanning the emission point and the moving owner (the lightning HYPOTHESIS).
//! - skills.txt 324 death sentry ltng: srvmissile sentrylightningbolt2, the same row values and the same installed
//!   program (Lightning.particles) as 313, drawn the same way.
//! - skills.txt 281 Wake Of Destruction Sentry: srvdofunc 125 / cltdofunc 70 (`SKILLS_SrvDo125_WakeOfDestruction`,
//!   `MISSMODE_SrvDo31_WakeOfDestructionMaker_BaalColdMaker`, pinned D2MOO classic source; D2R parity HYPOTHESIS).
//!   `wake of destruction maker` (Vel 10, Range `25 + (lvl * 2)`) moves straight along `fwd`; on each subtile cell
//!   crossing (`D2Common_10234`) it spawns two `wake of destruction` submissiles (Vel 8, Range 20) moving along
//!   `+perp` and `-perp`. Both resolve via `ground_fire_small.json` `UnitSourceSkillFilterComponent`
//!   `"Wake of Destruction Sentry"` to `vfx_ground_fire_small_WD.particles`.
//! - skills.txt 311 mon inferno sentry: srvstfunc 53 / srvdofunc 95 / cltdofunc 77 (`SKILLS_SrvSt53_MonInferno`,
//!   `SKILLS_SrvDo095_MonInferno`, pinned D2MOO classic source; D2R parity HYPOTHESIS). Fires `inferno sentry 1`
//!   (Vel 12, `flamethrower.json` `"mon inferno sentry"` -> `vfx_flamethrower.particles`, offset `[0, 5, 0]`) every
//!   `calc3` (3) ticks for `calc2` (`par1 + skill('Wake of Fire Sentry'.blvl)`) ticks, with each flame's range set to
//!   `calc1` (`ln34/2 + skill('Wake of Fire Sentry'.blvl)`).
//! - skills.txt 312 mon death sentry: srvdofunc 55 / cltdofunc 78 (`AITHINK_Fn_DeathSentry` sends `0x4C` with
//!   `target_id` = the corpse unit). Spawns stationary `corpseexplosion` (`corpse_explode_guts.json` ->
//!   `vfx_corpse_explosion.particles`, Range 13) at the target corpse position (`deathsentryexplode` /
//!   `expansion_dethsentry_02.json` has no particle program in HD).
//! - Not drawn (WITHHELD): 256 Shock Field / 262 Wake of Fire Sentry (player skills).
//!
//! HOST POLICY: the origin is the trap's external unit position (plan HD, its ground height); a unit target aims at
//! that unit's external position, a point target at the trap position plus the message's act-HD offset from the trap.
//! Damage, hits and sounds are the server's (not drawn here). New work, human approval none.
//! Off: `D2R_TRAP_MISSILES=0`.

use super::chargedbolt::{cell_centre_world, lanes, policies, charged_bolt_velocity, world_cell, ChargedPlan, LIFETIME_CAP};
use super::{EffectMotion, EffectUnit, Fixed, Scaled, Straight};
use crate::map_particles::cast::{hd_missile, int, json_of, tsv_rows, missile_unit_plan, Creation, MissilePlan, Read, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
use crate::map_particles::diablo::{classic_subtiles_per_frame, CLASSIC_HZ};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// `monseq.txt` `seq_infernosentry` event frame (`event = 1` at frame 9 of 14 -> 0.36 s at 25 Hz).
pub const INFERNO_SENTRY_RELEASE_TICKS: u32 = 9;
pub const INFERNO_SENTRY_RELEASE_S: f32 = INFERNO_SENTRY_RELEASE_TICKS as f32 / CLASSIC_HZ;
/// Dynamic point light stride for Wake of Fire wave pairs so multi-trap volleys stay inside the 64-light grid cap.
const WAKE_WAVE_LIGHT_STRIDE: u32 = 3;
/// Dynamic point light stride for Wake of Inferno flame bursts so multi-sentry streams stay inside the light grid cap.
const INFERNO_BURST_LIGHT_STRIDE: u32 = 2;

pub const OFF_ENV: &str = "D2R_TRAP_MISSILES";
pub const WAKE_OF_DESTRUCTION_SENTRY: u32 = 281;
pub const BOLT_SENTRY: u32 = 306;
pub const MON_INFERNO_SENTRY: u32 = 311;
pub const MON_DEATH_SENTRY: u32 = 312;
pub const SENTRY_LIGHTNING: u32 = 313;
pub const DEATH_SENTRY_LIGHTNING: u32 = 324;
pub const NECROMAGE_MISSILE: u32 = 338;
pub const PACK_KEY_BASE: u32 = 0x1204_7000;
/// Key base for Acts II-IV connected monster missile programs packed in `pack_plans`.
pub const MONSTER_PACK_KEY_BASE: u32 = 0x1204_8000;
/// Key base for skill-filtered connected monster/boss missile variants packed in `pack_plans`.
pub const MONSTER_FILTERED_PACK_KEY_BASE: u32 = 0x1204_8800;
/// Skill-filtered missile rows whose HD entity uses `UnitSourceSkillFilterComponent` with a skill name
/// distinct from the missile row name (e.g. Baal Blood Mana `curseeffectred`/`cursecast`, Baal Taunt
/// `baal taunt lightning trail`, Nihlathak Corpse Explosion `explodingarrowexp`, PrimeFirewall `vampirefirewall`).
pub const MONSTER_FILTERED_PACK_MISSILES: &[(&str, &str)] = &[
    ("curseeffectred", "Blood Mana"),
    ("cursecast", "Blood Mana"),
    ("baal taunt lightning trail", "Baal Taunt"),
    ("explodingarrowexp", "Corpse Explosion"),
    ("vampirefirewall", "VampireFirewall"),
];
/// Acts II-V & Act Boss monster missile rows whose HD `.particles` programs are packed for connected monster
/// casts & ranged attacks (Act I rows `spike1`, `shafire1`, `cr_arrow1`, `skbowarrow1`, `bighead1`, `raven1..2`,
/// `andypoisonbolt`, `andarielspray`, `skmage1..4` are already packed by `map_monster_missile::MISSILES`).
pub const MONSTER_PACK_MISSILES: &[&str] = &[
    "unholybolt1",
    "vampirefireball",
    "vampirefirewallmaker",
    "vampiremeteorcenter",
    "vampiremeteor",
    "firehead",
    "monsterlight",
    "monglacialspike",
    "poisonball",
    "primepoisoncloud",
    "fingermagespider",
    "monbonespirit",
    "mephisto",
    "mephistoexplosion",
    "mephfrostnova",
    "chargedstrikebolt",
    "diablight",
    "diabfire",
    "diabwallmaker",
    "diabwall",
    "undeadmissile1",
    "undeadmissile2",
    "undeadmissile3",
    "undeadmissile4",
    "succubusmiss",
    "goospit1",
    "goospit2",
    "goospit3",
    "goospit4",
    "goospit5",
    "goosplat",
    "viper_bonespear",
    "willowisplightningbolt",
    "fetishinferno1",
    "megademoninferno",
    "impinfernoflame1",
    "impfireball",
    "imp charged bolt",
    "impmiss21",
    "baal nova",
    "baal inferno",
    "baal cold maker",
    "baal cold trail",
    "baal spawn monsters",
    "baal spawn monsters exp",
    "baalcorpseexplodeexpl",
    "baalclonedeath",
    "baalteleport",
    "baal taunt lightning trail",
    "baal taunt poison",
    "blizzard1",
    "blizzardexplode1",
    "curseeffectred",
    "cursecast",
    "cursedecrepify",
    "curseweaken",
    "corpseexplosion",
    "frozenhorror arcticblast1",
    "frozenhorror arcticblast2",
    "vampirefirewall",
    "coldarrow",
    "firearrow",
    "explodingarrow",
    "freezingarrow",
    "firebolt",
    "chargedbolt",
    "infernoflame1",
    "iceblast",
    "lightningbolt",
    "glacialspike",
    "frostnova",
    "fireball",
    "healing vortex",
    "imp teleport",
    "shout",
    "battlecry",
    "blowgun",
    "highpriestlightning",
    "curseamplifydamage",
    "chainlightning",
    "catapultchargedball on",
    "catapultchargedball",
    "catapult spike ball",
    "catapult cold ball",
    "catapult plague ball",
    "catapult meteor ball",
    "viper_fire",
    "viper_poisjav",
    "baallightningtrail",
    "suicidecorpseexplode",
    "suicideiceexplode",
    "vine beast attack",
    "diablogeddonrock",
    "diablogeddonexplosion",
    "diablogeddonfire",
];
pub const TRAP_POLICY: &str = "move trap missiles: server trap monster 0x4C / 0x4D -> skills.txt missile from the trap's external unit (BoltSentry 306 = Charged Bolt 38 paths x calc1; sentry lightning 313 / death sentry ltng 324 = straight sentrylightningbolt(2); Wake Of Destruction Sentry 281 = straight maker + perpendicular submissiles on cell crossings; mon inferno sentry 311 = flamethrower stream every calc3 ticks for calc2 ticks with Range calc1; mon death sentry 312 = corpseexplosion at target corpse); HOST POLICY origin = trap external unit, synergy blvl = local player's hard rank; new work, approval none; D2R_TRAP_MISSILES=0 off";

pub fn on() -> bool {
    std::env::var(OFF_ENV).map_or(true, |v| v.trim() != "0")
}

/// One trap attack the server sent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrapCast {
    /// Server id of the trap monster.
    pub trap: u32,
    pub skill: u32,
    pub level: u8,
    /// `0x4C` monster target (server id).
    pub target: Option<u32>,
    /// `0x4D` point (or a unit target without an external unit): act HD offset from the trap.
    pub aim_delta_xz: Option<[f32; 2]>,
}

/// Connected non-trap monster cast (`0x4C`/`0x4D`) or ranged attack (`0x6C` `ATTACK1`/`ATTACK2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonsterProjectileKind {
    SkillCast { skill: u32, level: u8 },
    RangedAttack { monmode: u8 },
}

/// Queued connected monster projectile VFX event.
#[derive(Clone, Debug, PartialEq)]
pub struct MonsterProjectile {
    pub monster: u32,
    pub monstats: String,
    pub kind: MonsterProjectileKind,
    pub target: Option<u32>,
    pub aim_delta_xz: Option<[f32; 2]>,
    /// Server ids of the enemies of an allied caster, whose cast may name only a sweep point; empty for other casters.
    pub foes: Vec<u32>,
    /// Map-plan HD ground point the server gave the caster: the start of its shots while its body is not drawn.
    pub origin_xz: Option<[f32; 2]>,
    /// The caster fights for the players.
    pub allied: bool,
}

impl MonsterProjectile {
    fn prey(&self) -> Prey {
        if crate::classfx::amazon::is_friendly_or_trap(&self.monstats) {
            Prey::Monsters
        } else if self.allied {
            Prey::Unknown
        } else {
            Prey::Defenders
        }
    }
}

/// Model missile flight queued by a connected monster ranged attack (e.g. `cr_arrow1`, `skbowarrow1`, `raven1`, `blowgun`).
#[derive(Clone, Debug, PartialEq)]
pub struct MonsterModelLaunch {
    pub owner_id: u32,
    pub missile: String,
    pub origin: [f32; 3],
    pub dir: [f32; 3],
    pub speed: f32,
    pub life_s: f32,
    pub delay_s: f32,
    pub prey: Prey,
}

/// Whom a server unit's missile ends at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prey {
    Monsters,
    /// The players and their minions.
    Defenders,
    /// A revived monster, whose targets are not told apart from its own side here.
    Unknown,
}

static QUEUE: Mutex<Vec<TrapCast>> = Mutex::new(Vec::new());
static MONSTER_QUEUE: Mutex<Vec<MonsterProjectile>> = Mutex::new(Vec::new());
static MONSTER_MODEL_LAUNCHES: Mutex<Vec<MonsterModelLaunch>> = Mutex::new(Vec::new());
static MONSTER_TABLES: Mutex<Option<Result<Arc<MonsterTables>, String>>> = Mutex::new(None);
static MONSTER_MISSILES_CACHE: Mutex<BTreeMap<(String, String), Option<MonsterMissileSpec>>> = Mutex::new(BTreeMap::new());
static PLANS: Mutex<BTreeMap<(u32, u8), Result<Arc<TrapPlan>, String>>> = Mutex::new(BTreeMap::new());
static LINES: Mutex<(u32, BTreeMap<u32, u32>)> = Mutex::new((0, BTreeMap::new()));
/// The local player's hard (base) skill ranks by skill id (`blvl` in the skill calcs).
static SKILL_ROWS: Mutex<Option<Arc<Vec<BTreeMap<String, String>>>>> = Mutex::new(None);
static BLVL: Mutex<BTreeMap<u32, u8>> = Mutex::new(BTreeMap::new());

/// The host's local player hard rank of `skill` (`None`: unknown). HOST POLICY: a trap is the local player's own
/// (the trap's owner is not read from the server), so its `skill('X'.blvl)` terms read these ranks.
pub fn set_local_blvl(skill: u32, blvl: Option<u8>) {
    let mut g = BLVL.lock().unwrap_or_else(|e| e.into_inner());
    match blvl {
        Some(b) => g.insert(skill, b),
        None => g.remove(&skill),
    };
}

/// The `skill('A'.blvl)/skill('B'.par6)` term of BoltSentry calc1 (integer division as the classic calc; a zero
/// divisor gives 0), from the skills rows and `blvl(id)`; `Err` when the calc has another shape or a name is unknown.
pub fn blvl_term(calc: &str, rows: &[BTreeMap<String, String>], blvl: impl Fn(u32) -> Option<u8>) -> Result<i32, String> {
    let c: String = calc.chars().filter(|c| !c.is_whitespace()).collect();
    let rest = c.strip_prefix("ln12+").ok_or(format!("calc1 {calc:?}: not ln12 + term"))?;
    let (a, b) = rest.split_once('/').ok_or(format!("calc1 {calc:?}: no divisor"))?;
    let named = |t: &str, field: &str| -> Option<String> { Some(t.strip_prefix("skill('")?.strip_suffix(&format!("'.{field})"))?.to_string()) };
    let (an, bn) = (named(a, "blvl").ok_or(format!("calc1 term {a:?}"))?, named(b, "par6").ok_or(format!("calc1 term {b:?}"))?);
    // The calc was read without blanks, so the names compare without blanks.
    let by_name = |n: &str| rows.iter().find(|r| r.get("skill").is_some_and(|v| v.replace(' ', "").eq_ignore_ascii_case(n)));
    let ar = by_name(&an).ok_or(format!("skills.txt has no skill {an}"))?;
    let br = by_name(&bn).ok_or(format!("skills.txt has no skill {bn}"))?;
    let id = int(ar, "*Id").ok_or(format!("skills.txt {an} has no *Id"))? as u32;
    let lv = i32::from(blvl(id).ok_or(format!("local hard rank of {an} ({id}) unknown"))?);
    let div = int(br, "Param6").unwrap_or(0);
    Ok(if div == 0 { 0 } else { lv / div })
}

pub fn push(c: TrapCast) {
    if on() {
        QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push(c);
    }
}

pub fn push_monster_projectile(m: MonsterProjectile) {
    if on() {
        let mut q = MONSTER_QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() < 256 {
            q.push(m);
        }
    }
}

/// Whether a monster's model missile waits for [`take_monster_model_launches`].
pub(crate) fn monster_model_launches_pending() -> bool {
    !MONSTER_MODEL_LAUNCHES.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

pub fn take_monster_model_launches() -> Vec<MonsterModelLaunch> {
    std::mem::take(&mut *MONSTER_MODEL_LAUNCHES.lock().unwrap_or_else(|e| e.into_inner()))
}

pub fn reset() {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).clear();
    MONSTER_QUEUE.lock().unwrap_or_else(|e| e.into_inner()).clear();
    MONSTER_MODEL_LAUNCHES.lock().unwrap_or_else(|e| e.into_inner()).clear();
    super::boss_deaths::reset();
}

#[derive(Clone, Debug)]
pub enum TrapPlan {
    /// BoltSentry (306): the Charged Bolt chain with the trap's count and missile row.
    Charged { chain: ChargedPlan, plan: MissilePlan, unresolved: String, calc1: String, ln12: usize },
    /// One straight missile toward the target (313 / 324).
    Bolt(MissilePlan),
    /// Wake Of Destruction Sentry (281): straight maker spawning two perpendicular fire waves per cell crossing.
    Wake { maker: MissilePlan, wave: MissilePlan },
    /// mon inferno sentry (311): flame stream repeating every `cadence` ticks for `base_duration + blvl` ticks.
    Inferno { flame: MissilePlan, base_range: i32, base_duration: i32, cadence: i32, synergy_skill: u32 },
    /// mon death sentry (312): stationary corpse explosion guts (`corpseexplosion`) + fiery explosion flash
    /// (`explodingarrowexp` with `"Corpse Explosion"` skill filter) at the target corpse.
    CorpseExplosion { guts: MissilePlan, blast: Option<MissilePlan> },
    /// NecromageMissile (338): Skeleton Mage elemental bolts (`necromage1..4` = pos, cld, fir, lht).
    MageBolts(Box<[MissilePlan; 4]>),
}

fn scaled_motion(motion: Arc<dyn EffectMotion>, plan: &MissilePlan) -> Arc<dyn EffectMotion> {
    let scale = plan.programs.first().map_or(1.0, |v| v.scale);
    if scale == 1.0 { motion } else { Arc::new(Scaled { inner: motion, scale }) }
}

/// Case-insensitive `UnitSourceSkillFilterComponent` selection (matches `firewall::source_program`
/// so `"Wake Of Destruction Sentry"` in skills.txt selects `"Wake of Destruction Sentry"` in `ground_fire_small.json`,
/// and `"mon inferno sentry"` selects its dedicated entity in `flamethrower.json`).
fn source_vfx_icase(read: Read, map: &Value, missile: &str, skill_name: &str) -> Result<(String, crate::map_particles::entity_vfx::EntityVfx), String> {
    let entity = hd_missile(map, missile).ok_or(format!("{MISSILES_JSON} has no entry for {missile}"))?;
    let path = format!("data/hd/missiles/{entity}.json");
    let def = json_of(read, &path)?;
    let mut unfiltered = Vec::new();
    let mut defaults = Vec::new();
    let mut matching = Vec::new();
    for e in def["entities"].as_array().into_iter().flatten() {
        let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
        let has_vfx = comps.iter().any(|c| c["type"] == "VfxDefinitionComponent" && c["filename"].as_str().is_some_and(|f| !f.is_empty()));
        if !has_vfx {
            continue;
        }
        match comps.iter().find(|c| c["type"] == "UnitSourceSkillFilterComponent").map(|c| c["sourceSkill"].as_str().unwrap_or("")) {
            None => unfiltered.push(e.clone()),
            Some("") => defaults.push(e.clone()),
            Some(s) if s.eq_ignore_ascii_case(skill_name) => matching.push((e.clone(), s.to_string())),
            Some(_) => {}
        }
    }
    let mut selected = unfiltered;
    let exact_skill = match matching.into_iter().next() {
        Some((m, exact)) => {
            selected.push(m);
            Some(exact)
        }
        None => {
            selected.extend(defaults);
            (!skill_name.is_empty()).then(|| skill_name.to_string())
        }
    };
    let filtered = serde_json::json!({ "entities": selected });
    let vfx = crate::map_particles::entity_vfx::resolve_one(&filtered, &path, exact_skill.as_deref())
        .map_err(|e| if e == format!("{path}: no program") { format!("{path}: no program for {skill_name}") } else { e })?;
    Ok((entity, vfx))
}

fn plan_row_icase(read: Read, map: &Value, m: &BTreeMap<String, String>, skill: u32, name: &str, range_frames: f32) -> Result<MissilePlan, String> {
    let missile = m.get("Missile").cloned().unwrap_or_default();
    let vel = int(m, "Vel").unwrap_or(0);
    let sub = if vel > 0 { classic_subtiles_per_frame(vel) } else { 0.0 };
    let (entity, vfx) = source_vfx_icase(read, map, &missile, name)?;
    Ok(MissilePlan {
        skill,
        skill_name: name.to_string(),
        creation: Creation::Single,
        missile,
        vel,
        subtiles_per_frame: sub,
        speed_world_per_s: sub * 2.0 * CLASSIC_HZ,
        range_frames,
        accel: int(m, "Accel").unwrap_or(0),
        light: int(m, "Light"),
        explosion: m.get("ExplosionMissile").filter(|v| !v.is_empty()).cloned(),
        always_explode: int(m, "AlwaysExplode") == Some(1),
        entity,
        program: vfx.program.clone(),
        offset: vfx.offset,
        programs: vec![vfx],
        track_transition: None,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
        model_missile: false,
    })
}

/// Pack plans registered with `class_plans` so every trap missile program (in particular
/// `vfx_ground_fire_small_WD.particles` for Wake of Fire) is prepared into the session catalogue.
pub fn pack_plans(read: Read) -> Vec<(u32, Result<MissilePlan, String>)> {
    if !on() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for skill in [WAKE_OF_DESTRUCTION_SENTRY, BOLT_SENTRY, MON_INFERNO_SENTRY, MON_DEATH_SENTRY, SENTRY_LIGHTNING, DEATH_SENTRY_LIGHTNING, NECROMAGE_MISSILE] {
        if !crate::skill_identity::retail(skill) {
            continue;
        }
        match trap_plan(read, skill, 1) {
            Ok(TrapPlan::MageBolts(bolts)) => {
                for (i, bolt) in bolts.into_iter().enumerate() {
                    out.push((PACK_KEY_BASE + skill + i as u32, Ok(bolt)));
                }
            }
            Ok(p) => {
                let plan = match p {
                    TrapPlan::Charged { plan, .. } | TrapPlan::Bolt(plan) | TrapPlan::CorpseExplosion { guts: plan, .. } => plan,
                    TrapPlan::Wake { maker, .. } => maker,
                    TrapPlan::Inferno { flame, .. } => flame,
                    TrapPlan::MageBolts(_) => unreachable!(),
                };
                out.push((PACK_KEY_BASE + skill, Ok(plan)));
            }
            Err(e) => out.push((PACK_KEY_BASE + skill, Err(e))),
        }
    }
    // Pack additional Acts II-IV monster missile particle programs (skipping model-only / empty entities).
    if let (Ok(m_bytes), Ok(map)) = (read(MISSILES_TXT), json_of(read, MISSILES_JSON)) {
        let missiles = tsv_rows(&m_bytes);
        for (i, &mname) in MONSTER_PACK_MISSILES.iter().enumerate() {
            let Some(m) = missiles.iter().find(|r| r.get("Missile").is_some_and(|v| v.eq_ignore_ascii_case(mname))) else {
                continue;
            };
            let frames = int(m, "Range").filter(|r| *r > 0).unwrap_or(40) as f32;
            let key = MONSTER_PACK_KEY_BASE + i as u32;
            if let Ok(plan) = monster_plan_row(read, &map, m, key, mname, frames) {
                out.push((key, Ok(plan)));
            }
        }
        for (i, &(mname, sname)) in MONSTER_FILTERED_PACK_MISSILES.iter().enumerate() {
            let Some(m) = missiles.iter().find(|r| r.get("Missile").is_some_and(|v| v.eq_ignore_ascii_case(mname))) else {
                continue;
            };
            let frames = int(m, "Range").filter(|r| *r > 0).unwrap_or(40) as f32;
            let key = MONSTER_FILTERED_PACK_KEY_BASE + i as u32;
            if let Ok(plan) = monster_plan_row(read, &map, m, key, sname, frames) {
                out.push((key, Ok(plan)));
            }
        }
    }
    out.extend(super::boss_deaths::pack_plans(read));
    out
}

/// Like [`source_vfx_icase`], but for multi-entity monster missiles picks the first matching/unfiltered/default
/// `.particles` entity rather than refusing, and returns `Err` for model-only entities so they route to `modelmissile`.
fn monster_source_program(read: Read, map: &Value, missile: &str, skill_name: &str) -> Result<(String, String, [f32; 3]), String> {
    let entity = hd_missile(map, missile).ok_or_else(|| format!("{MISSILES_JSON} has no entry for {missile}"))?;
    let path = format!("data/hd/missiles/{entity}.json");
    let def = json_of(read, &path)?;
    let mut unfiltered = Vec::new();
    let mut defaults = Vec::new();
    let mut matching = Vec::new();
    for e in def["entities"].as_array().into_iter().flatten() {
        let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
        let of = |t: &str| comps.iter().find(|c| c["type"] == t).copied();
        let Some(vfx) = of("VfxDefinitionComponent") else { continue };
        let Some(file) = vfx["filename"].as_str().filter(|f| !f.is_empty()) else { continue };
        let hard_kill = vfx["hardKillOnDestroy"].as_bool().unwrap_or(false);
        let t = of("TransformDefinitionComponent");
        let v3 = |k: &str, d: [f32; 3]| t.map_or(d, |t| ["x", "y", "z"].map(|c| t[k][c].as_f64().unwrap_or(0.) as f32));
        let pick = (file.to_string(), v3("position", [0.; 3]), hard_kill);
        match of("UnitSourceSkillFilterComponent").map(|c| c["sourceSkill"].as_str().unwrap_or("")) {
            None => unfiltered.push(pick),
            Some("") => defaults.push(pick),
            Some(s) if !skill_name.is_empty() && s.eq_ignore_ascii_case(skill_name) => matching.push(pick),
            Some(_) => {}
        }
    }
    let chosen = matching.into_iter().next().or_else(|| defaults.into_iter().next()).or_else(|| unfiltered.into_iter().next());
    let Some((program, offset, hard_kill)) = chosen else {
        return Err(format!("{path}: no particle program for {missile}"));
    };
    crate::map_particles::cast::note_missile_hard_kill(&program, hard_kill);
    Ok((entity, program, offset))
}

fn monster_plan_row(read: Read, map: &Value, m: &BTreeMap<String, String>, key: u32, skill_name: &str, range_frames: f32) -> Result<MissilePlan, String> {
    let missile = m.get("Missile").cloned().unwrap_or_default();
    let vel = int(m, "Vel").unwrap_or(0);
    let sub = if vel > 0 { classic_subtiles_per_frame(vel) } else { 0.0 };
    let (entity, program, offset) = monster_source_program(read, map, &missile, skill_name)?;
    Ok(MissilePlan {
        skill: key,
        skill_name: skill_name.to_string(),
        creation: Creation::Single,
        missile,
        vel,
        subtiles_per_frame: sub,
        speed_world_per_s: sub * 2.0 * CLASSIC_HZ,
        range_frames,
        accel: int(m, "Accel").unwrap_or(0),
        light: int(m, "Light"),
        explosion: m.get("ExplosionMissile").filter(|v| !v.is_empty()).cloned(),
        always_explode: int(m, "AlwaysExplode") == Some(1),
        entity,
        program,
        offset,
        programs: Vec::new(),
        track_transition: None,
        subs: Vec::new(),
        caster: None,
        caster_withheld: None,
        model_missile: false,
    })
}

#[derive(Clone, Debug)]
struct MonAttackRow {
    code: String,
    miss_a1: Option<String>,
    miss_a2: Option<String>,
    miss_c: Option<String>,
    miss_s1: Option<String>,
    miss_s2: Option<String>,
    miss_s3: Option<String>,
    miss_s4: Option<String>,
    chain_offset: i32,
}

#[derive(Clone, Debug)]
struct MonSkillRow {
    name: String,
    srvdofunc: i32,
    srvmissile: Option<String>,
    srvmissilea: Option<String>,
    cltmissile: Option<String>,
    cltmissilea: Option<String>,
    cltmissileb: Option<String>,
    cltmissilec: Option<String>,
    param1: i32,
    param2: i32,
    calc2: Option<i32>,
    calc3: Option<i32>,
}

#[derive(Clone, Debug)]
struct MonsterTables {
    monstats: BTreeMap<String, MonAttackRow>,
    skills: BTreeMap<u32, MonSkillRow>,
    missiles: BTreeMap<String, BTreeMap<String, String>>,
    missiles_by_id: BTreeMap<i32, String>,
    missiles_json: Value,
    animdata: Option<Vec<u8>>,
}

impl MonsterTables {
    fn load(read: Read) -> Result<Self, String> {
        let ms_rows = tsv_rows(&read("data/global/excel/monstats.txt")?);
        let mut base_idx: BTreeMap<String, i32> = BTreeMap::new();
        for (idx, r) in ms_rows.iter().enumerate() {
            let Some(id) = r.get("Id").filter(|v| !v.is_empty()) else { continue };
            let hc = int(r, "hcIdx").unwrap_or(idx as i32);
            base_idx.insert(id.to_ascii_lowercase(), hc);
        }
        let mut monstats = BTreeMap::new();
        for (idx, r) in ms_rows.iter().enumerate() {
            let Some(id) = r.get("Id").filter(|v| !v.is_empty()) else { continue };
            let lower = id.to_ascii_lowercase();
            let hc = int(r, "hcIdx").unwrap_or(idx as i32);
            let base = r.get("BaseId").filter(|v| !v.is_empty()).map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| lower.clone());
            let chain_offset = (hc - base_idx.get(&base).copied().unwrap_or(hc)).max(0);
            let opt = |col: &str| r.get(col).map(|v| v.trim()).filter(|v| !v.is_empty() && *v != "0").map(str::to_ascii_lowercase);
            let code = r.get("Code").map(|v| v.trim().to_ascii_uppercase()).unwrap_or_default();
            monstats.insert(
                lower,
                MonAttackRow {
                    code,
                    miss_a1: opt("MissA1"),
                    miss_a2: opt("MissA2"),
                    miss_c: opt("MissC"),
                    miss_s1: opt("MissS1"),
                    miss_s2: opt("MissS2"),
                    miss_s3: opt("MissS3"),
                    miss_s4: opt("MissS4"),
                    chain_offset,
                },
            );
        }
        let sk_rows = tsv_rows(&read(SKILLS_TXT)?);
        let mut skills = BTreeMap::new();
        for r in sk_rows.iter() {
            let Some(id) = int(r, "*Id").filter(|&i| i >= 0) else { continue };
            let opt = |col: &str| r.get(col).map(|v| v.trim()).filter(|v| !v.is_empty()).map(str::to_ascii_lowercase);
            skills.insert(
                id as u32,
                MonSkillRow {
                    name: r.get("skill").cloned().unwrap_or_default(),
                    srvdofunc: int(r, "srvdofunc").unwrap_or(0),
                    srvmissile: opt("srvmissile"),
                    srvmissilea: opt("srvmissilea"),
                    cltmissile: opt("cltmissile"),
                    cltmissilea: opt("cltmissilea"),
                    cltmissileb: opt("cltmissileb"),
                    cltmissilec: opt("cltmissilec"),
                    param1: int(r, "Param1").unwrap_or(0),
                    param2: int(r, "Param2").unwrap_or(0),
                    calc2: int(r, "calc2"),
                    calc3: int(r, "calc3"),
                },
            );
        }
        let m_rows = tsv_rows(&read(MISSILES_TXT)?);
        let mut missiles = BTreeMap::new();
        let mut missiles_by_id = BTreeMap::new();
        for r in m_rows.iter() {
            let Some(name) = r.get("Missile").filter(|v| !v.is_empty()) else { continue };
            let lower = name.to_ascii_lowercase();
            if let Some(id) = int(r, "*ID") {
                missiles_by_id.insert(id, lower.clone());
            }
            missiles.insert(lower, r.clone());
        }
        let missiles_json = json_of(read, MISSILES_JSON)?;
        let animdata = read(crate::map_avatar::diablo_timing::ANIMDATA).ok();
        Ok(Self { monstats, skills, missiles, missiles_by_id, missiles_json, animdata })
    }

    /// Resolve the first `animdata.d2` action event tick for `monstats_lower` in COF mode `cof_mode`.
    fn action_ticks(&self, monstats_lower: &str, cof_mode: &str) -> Option<u32> {
        let bytes = self.animdata.as_deref()?;
        let code = &self.monstats.get(monstats_lower)?.code;
        if code.is_empty() {
            return None;
        }
        const WCLASSES: [&str; 7] = ["HTH", "1HS", "2HS", "BOW", "2HT", "1HT", "STF"];
        let mode_up = cof_mode.trim().to_ascii_uppercase();
        for wc in WCLASSES {
            let cof = format!("{code}{mode_up}{wc}");
            if let Ok(ad) = crate::map_avatar::diablo_timing::read_animdata(bytes, &cof) {
                if let Some((frame, _)) = ad.events.first().copied() {
                    if let Some(tick) = crate::map_avatar::diablo_timing::event_tick(frame, ad.speed) {
                        return Some(tick);
                    }
                }
            }
        }
        None
    }

    fn missile_param2(&self, missile_name: &str) -> Option<i32> {
        self.missiles.get(&missile_name.to_ascii_lowercase()).and_then(|r| int(r, "Param2"))
    }

    fn chained_missile(&self, base_missile: &str, offset: i32) -> String {
        if offset > 0 {
            if let Some(base_id) = self.missiles.get(base_missile).and_then(|r| int(r, "*ID")) {
                // clamp chained `srvdofunc == 85` missiles (e.g. `unholybolt1..4` for Baal Wave 2
                // `unraveler5` / Act V guest `unraveler6..9`, `shafire1..5` for `fallenshaman6..8`) within the
                // same numbered family prefix so high `hcIdx - base_hcIdx` offsets never overshoot into
                // unrelated missiles (`sanctuarycenter`, `magicarrow`).
                let stem = base_missile.trim_end_matches(|c: char| c.is_ascii_digit());
                let mut best = base_missile;
                for step in 1..=offset {
                    let Some(cand) = self.missiles_by_id.get(&(base_id + step)) else { break };
                    if !stem.is_empty() && cand.starts_with(stem) && cand[stem.len()..].chars().all(|c| c.is_ascii_digit()) {
                        best = cand.as_str();
                    } else {
                        break;
                    }
                }
                return best.to_string();
            }
        }
        base_missile.to_string()
    }
}

#[derive(Clone, Debug)]
enum MonsterMissileSpec {
    Particle(MissilePlan),
    Model { missile: String, speed_world_per_s: f32, range_s: f32 },
}

/// The spec's speed already holds the classic 75 % velocity scale ([`classic_subtiles_per_frame`]).
fn resolve_monster_missile(read: Read, tables: &MonsterTables, missile_name: &str, skill_name: &str) -> Option<MonsterMissileSpec> {
    let key = (missile_name.to_ascii_lowercase(), skill_name.to_ascii_lowercase());
    {
        let g = MONSTER_MISSILES_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = g.get(&key) {
            return cached.clone();
        }
    }
    let resolved = (|| -> Option<MonsterMissileSpec> {
        let row = tables.missiles.get(&key.0)?;
        let vel = int(row, "Vel").unwrap_or(0);
        let range_frames = int(row, "Range").filter(|r| *r > 0).unwrap_or(35) as f32;
        if let Ok(plan) = monster_plan_row(read, &tables.missiles_json, row, MONSTER_PACK_KEY_BASE, skill_name, range_frames) {
            return Some(MonsterMissileSpec::Particle(plan));
        }
        // Fallback: model-only missile (e.g. `arrow.json` -> cr_arrow*, skbowarrow*, raven1; `blowdart` -> blowgun).
        if super::modelmissile::register_row(read, &key.0, row, &tables.missiles_json).is_ok() {
            let sub = if vel > 0 { classic_subtiles_per_frame(vel) } else { 0.75 };
            let speed_world_per_s = sub * 2.0 * CLASSIC_HZ;
            return Some(MonsterMissileSpec::Model { missile: key.0.clone(), speed_world_per_s, range_s: range_frames / CLASSIC_HZ });
        }
        None
    })();
    MONSTER_MISSILES_CACHE.lock().unwrap_or_else(|e| e.into_inner()).insert(key, resolved.clone());
    resolved
}

fn server_pose(id: u32) -> Option<([f32; 3], Option<f32>)> {
    crate::map_external_units::with_external_units(|s| {
        s.poses()
            .filter_map(|(k, pose)| crate::world_frame::server_unit(k).filter(|(sid, _)| *sid == id).map(|(_, g)| (g, pose)))
            .max_by_key(|(g, _)| *g)
            .map(|(_, p)| p)
    })
}

/// The drawn pose of a caster, else its server point at the height of its target.
fn monster_origin(drawn: Option<([f32; 3], Option<f32>)>, server_xz: Option<[f32; 2]>, target: Option<[f32; 3]>) -> Option<([f32; 3], Option<f32>)> {
    drawn.or_else(|| server_xz.map(|p| ([p[0], target.map_or(0.0, |t| t[1]), p[1]], None)))
}

fn monster_straight_unit(plan: &MissilePlan, origin: [f32; 3], dir: [f32; 3], delay_s: f32, label: String) -> EffectUnit {
    let range_s = (plan.range_frames / CLASSIC_HZ).max(0.12);
    EffectUnit {
        missile: None,
        program: plan.program.clone(),
        anchor: origin,
        delay_s,
        life_s: range_s,
        offset: plan.offset,
        track: None,
        missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
        motion: scaled_motion(Arc::new(Straight { dir, speed: plan.speed_world_per_s, range_s }), plan),
        running_for_life: false,
        hide_at_end: crate::map_particles::cast::missile_hard_kill_end(&plan.program),
        light: plan.light.is_some(),
        label,
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: false,
    }
}

/// The monster attack tables, parsed once per process.
fn monster_tables(read: Read) -> Result<Arc<MonsterTables>, String> {
    let mut g = MONSTER_TABLES.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(|| MonsterTables::load(read).map(Arc::new)).clone()
}

/// Parses the monster attack and death tables with the cast plans, not at first use on the frame thread.
pub(crate) fn prepare_monster_tables(read: Read) {
    if on() {
        let mut slot = MONSTER_TABLES.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            if let Ok(tables) = MonsterTables::load(read) {
                *slot = Some(Ok(Arc::new(tables)));
            }
        }
        drop(slot);
        crate::map_particles::defenders::note_sizes(read);
    }
    super::andariel::prepare(read);
    super::boss_deaths::prepare(read);
    super::suicide::prepare(read);
}

fn requires_explicit_target_point(srvdofunc: i32) -> bool {
    srvdofunc == 43
}

fn monster_projectiles_frame(s: &mut super::super::ParticleStreamer, root_path: &std::path::Path, read: Read) {
    let items: Vec<MonsterProjectile> = std::mem::take(&mut *MONSTER_QUEUE.lock().unwrap_or_else(|e| e.into_inner()));
    if items.is_empty() || !on() {
        return;
    }
    let Ok(tables) = monster_tables(read) else { return };
    for c in items {
        let Some((origin, facing)) = monster_origin(server_pose(c.monster), c.origin_xz, c.target.and_then(server_pos)) else { continue };
        let aim = c
            .target
            .and_then(server_pos)
            .or_else(|| c.aim_delta_xz.map(|d| [origin[0] + d[0], origin[1], origin[2] + d[1]]))
            .or_else(|| facing.map(|f| [origin[0] + f.cos() * 12.0, origin[1], origin[2] + f.sin() * 12.0]));
        let Some(aim) = aim else { continue };
        let (dx, dz) = (aim[0] - origin[0], aim[2] - origin[2]);
        let len = dx.hypot(dz);
        let dir = if len > 1e-4 { [dx / len, 0.0, dz / len] } else { [0.0, 0.0, 1.0] };
        let mon_lower = c.monstats.to_ascii_lowercase();
        let prey = c.prey();
        let mut units: Vec<EffectUnit> = Vec::new();
        let mut models: Vec<MonsterModelLaunch> = Vec::new();
        match c.kind {
            MonsterProjectileKind::RangedAttack { monmode } => {
                let Some(mon) = tables.monstats.get(&mon_lower) else { continue };
                let Some(raw_mname) = (match monmode {
                    4 => mon.miss_a1.as_deref(),
                    5 => mon.miss_a2.as_deref(),
                    7 => mon.miss_c.as_deref(),
                    10 => mon.miss_s1.as_deref(),
                    11 => mon.miss_s2.as_deref(),
                    12 => mon.miss_s3.as_deref(),
                    13 => mon.miss_s4.as_deref(),
                    _ => None,
                }) else {
                    continue;
                };
                // Act V catapults declare `MissA1 = catapultchargedball on` (stationary loader marker, Vel=0);
                // map each catapult variant (`catapult1..4`) to its launched boulder missile row.
                let mname = if raw_mname.eq_ignore_ascii_case("catapultchargedball on") {
                    match mon_lower.as_str() {
                        "catapult2" => "catapult spike ball",
                        "catapult3" => "catapult cold ball",
                        "catapult4" => "catapult plague ball",
                        _ => "catapultchargedball",
                    }
                } else {
                    raw_mname
                };
                // Resolve the ranged attack release frame from animdata.d2 (e.g. Quill Rat SIA2HTH = 5 ticks),
                // falling back to 4 ticks when offline.
                let cof_mode = match monmode {
                    5 => "A2",
                    7 => "SC",
                    10 => "S1",
                    11 => "S2",
                    12 => "S3",
                    13 => "S4",
                    _ => "A1",
                };
                let delay_s = tables.action_ticks(&mon_lower, cof_mode).unwrap_or(4) as f32 / CLASSIC_HZ;
                let Some(spec) = resolve_monster_missile(read, &tables, mname, "") else { continue };
                match spec {
                    MonsterMissileSpec::Model { missile, speed_world_per_s, range_s } => {
                        models.push(MonsterModelLaunch { owner_id: c.monster, missile, origin, dir, speed: speed_world_per_s, life_s: range_s, delay_s, prey });
                    }
                    MonsterMissileSpec::Particle(mut plan) => {
                        if mon_lower.starts_with("catapult") && plan.speed_world_per_s <= 0.0 {
                            let sub = classic_subtiles_per_frame(12);
                            plan.speed_world_per_s = sub * 2.0 * CLASSIC_HZ;
                        }
                        let mut unit = monster_straight_unit(&plan, origin, dir, delay_s, format!("mon {} {mname}", c.monster));
                        unit.missile = Some(plan.missile.clone());
                        units.push(unit);
                    }
                }
            }
            MonsterProjectileKind::SkillCast { skill, level } => {
                let retail = crate::skill_identity::retail(skill);
                // self/ally armor & enchant buffs (Frozen/Shiver/Chilling Armor, Enchant) do not fire
                // their retaliation/secondary missile on cast (e.g. Chilling Armor 60 `srvmissile = icebolt`).
                if retail && matches!(skill, 40 | 50 | 52 | 60) {
                    continue;
                }
                let Some(sk) = tables.skills.get(&skill) else { continue };
                if requires_explicit_target_point(sk.srvdofunc) && c.target.is_none() && c.aim_delta_xz.is_none() {
                    continue;
                }
                let chain_offset = tables.monstats.get(&mon_lower).map_or(0, |m| m.chain_offset);
                let pick_missile = || -> Option<String> {
                    // druid-skills3: srvdofunc 132 (`SKILLS_SrvDo132_ImpFireMissile`, D2MOO SkillDruid.cpp, public legacy
                    // code reconstruction, 1.14d 0x005D2090) creates ONE missile, srvmissilea + the caster's monster chain
                    // index (imp1..imp5 -> impmiss21..25).
                    if matches!(sk.srvdofunc, 85 | 132) {
                        return sk.srvmissilea.as_deref().map(|base| tables.chained_missile(base, chain_offset));
                    }
                    // Oblivion Knight DoomKnightMissile (335, srvdofunc 148): cycle all 4 elemental skulls.
                    if sk.srvdofunc == 148 {
                        static DK_ELEM: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                        const DK_SKULLS: [&str; 4] = ["undeadmissile1", "undeadmissile2", "undeadmissile3", "undeadmissile4"];
                        let idx = DK_ELEM.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % DK_SKULLS.len();
                        return Some(DK_SKULLS[idx].to_string());
                    }
                    // DiabWall (197, CASC srvdofunc 102): prefer visible `diabwall` trail program.
                    if matches!(sk.srvdofunc, 102 | 153) {
                        return Some("diabwall".to_string());
                    }
                    // Baal Teleport (329) & Baal Clone Teleport (331, CASC srvdofunc 98): teleport burst at origin.
                    if matches!(sk.srvdofunc, 98 | 151) {
                        return Some(if retail && skill == 331 { "baalclonedeath" } else { "baalteleport" }.to_string());
                    }
                    // Baal Taunt (284) names invisible `baal taunt control`; emit `baal taunt poison` burst.
                    if retail && skill == 284 {
                        return Some("baal taunt poison".to_string());
                    }
                    // Baal Corpse Explode (285, srvdofunc 141) has empty missile columns; emit `baalcorpseexplodeexpl`.
                    if retail && skill == 285 {
                        return Some("baalcorpseexplodeexpl".to_string());
                    }
                    // Diablogeddon (349, Diablo Clone / Uber Diablo): `diablogeddoncontrol` is null; use `diablogeddonrock`.
                    if retail && skill == 349 {
                        return Some("diablogeddonrock".to_string());
                    }
                    // Fire Wall skills (`VampireFirewall` 170, `PrimeFirewall` 188, `CountessFirewall` 321,
                    // `Fire Wall` 51, CASC srvdofunc 24): resolve visible `vampirefirewall` flame pillars.
                    if sk.srvdofunc == 24 {
                        return Some("vampirefirewall".to_string());
                    }
                    // Mephisto Blizzard (59) & Hierophant MonBlizzard (205, CASC srvdofunc 28):
                    // `blizzardcenter` / `monblizcenter` are null in missiles.json; use `blizzard1`.
                    if retail && matches!(skill, 59 | 205) {
                        return Some("blizzard1".to_string());
                    }
                    sk.srvmissile
                        .clone()
                        .or_else(|| sk.srvmissilea.clone())
                        .or_else(|| sk.cltmissile.clone())
                        .or_else(|| sk.cltmissilea.clone())
                };
                let Some(mname) = pick_missile() else { continue };
                let filter_name = if retail && skill == 188 { "VampireFirewall" } else { sk.name.as_str() };
                let spec = resolve_monster_missile(read, &tables, &mname, filter_name).or_else(|| {
                    // When the server missile is a logic-only invisible carrier (e.g. Druid Vine skills 294/307/325:
                    // `plague vines` / `recycler delay` / `vine recycler delay` -> null), fall back to `cltmissile`/`cltmissilea`
                    // (e.g. `vine beast attack` -> `expansion_pod_attack_1` -> `vfx_vine_beast_attack1.particles`).
                    let clt = sk.cltmissile.as_deref().or(sk.cltmissilea.as_deref())?;
                    if clt.eq_ignore_ascii_case(&mname) {
                        return None;
                    }
                    resolve_monster_missile(read, &tables, clt, filter_name)
                });
                let splits = tables.missiles.get(&mname.to_ascii_lowercase()).is_some_and(|m| int(m, "pCltHitFunc") == Some(25));
                if !retail && (spec.is_none() || splits) && let Some(cast) = super::generic_cast_at(skill, monster_skill_level(level)) {
                    let mut foes: Vec<[f32; 3]> = c.foes.iter().filter_map(|id| live_server_pos(*id)).collect();
                    if prey == Prey::Defenders {
                        foes.extend(crate::map_particles::defenders::live_positions(origin[1], &c.foes));
                    }
                    if foes.is_empty() {
                        foes.push(aim);
                    }
                    match generic_monster_units(&cast, origin, aim, dir, &foes) {
                        Ok(found) if !found.is_empty() => {
                            let (model, program): (Vec<_>, Vec<_>) = found.into_iter().partition(|u| u.model_missile);
                            models.extend(model.into_iter().filter_map(|u| model_launch(u, prey, c.monster)));
                            start_monster_units(s, root_path, &c, origin, aim, program, models);
                            continue;
                        }
                        Ok(_) => {}
                        Err(e) => line(0x10000 + skill, || format!("monster {} skill {skill} WITHHELD ({e})", c.monstats)),
                    }
                }
                let Some(spec) = spec else { continue };
                match spec {
                    MonsterMissileSpec::Model { missile, speed_world_per_s, range_s } => {
                        let delay_s = if mon_lower == "bloodraven" && retail && skill == 168 {
                            6.0 / CLASSIC_HZ
                        } else {
                            0.0
                        };
                        models.push(MonsterModelLaunch { owner_id: c.monster, missile, origin, dir, speed: speed_world_per_s, life_s: range_s, delay_s, prey });
                    }
                    MonsterMissileSpec::Particle(plan) => match sk.srvdofunc {
                        // Nova rings (PrimeIceNova 190, MephFrostNova 346, DiabFire 195, Baal Nova 316, Frost Nova 44, Nova 48, Poison Nova 92)
                        // and PrimePoisonNova (192, srvdofunc 99: `primepoisoncloud` has Vel=0 in CASC, so expand stationary
                        // clouds into 2 concentric rings around Mephisto instead of stacking 32 clouds at `[0,0]`).
                        22 | 99 => {
                            let release_s = match skill {
                                195 if retail => tables.action_ticks(&mon_lower, "S1").unwrap_or(8) as f32 / CLASSIC_HZ,
                                192 | 346 if retail => tables.action_ticks(&mon_lower, "A2").unwrap_or(0) as f32 / CLASSIC_HZ,
                                44 if retail && mon_lower.contains("izual") => tables.action_ticks(&mon_lower, "SC").unwrap_or(0) as f32 / CLASSIC_HZ,
                                316 if retail => tables.action_ticks(&mon_lower, "S3").unwrap_or(0) as f32 / CLASSIC_HZ,
                                _ => 0.0,
                            };
                            if sk.srvdofunc == 99 && plan.speed_world_per_s <= 0.0 {
                                let life_s = (plan.range_frames / CLASSIC_HZ).max(1.2);
                                for (ring_idx, (radius, count, delay_s)) in [(6.0f32, 6usize, 0.0f32), (12.0f32, 10usize, 0.12f32)].into_iter().enumerate() {
                                    for i in 0..count {
                                        let a = (i as f32) * std::f32::consts::TAU / (count as f32) + (ring_idx as f32) * 0.31;
                                        let d = [a.cos(), 0.0, a.sin()];
                                        let anchor = [origin[0] + d[0] * radius, origin[1], origin[2] + d[2] * radius];
                                        units.push(EffectUnit {
                                            missile: None,
                                            program: plan.program.clone(),
                                            anchor,
                                            delay_s: release_s + delay_s,
                                            life_s,
                                            offset: plan.offset,
                                            track: None,
                                            missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
                                            motion: Arc::new(Fixed { dir: d }),
                                            running_for_life: false,
                                            hide_at_end: false,
                                            light: plan.light.is_some(),
                                            label: format!("mon {} {} r{ring_idx}_{i}", c.monster, sk.name),
                                            host_ints: Vec::new(),
                                            seed: None,
                                            policies: Vec::new(),
                                            model_missile: false,
                                        });
                                    }
                                }
                            } else {
                                const RING: usize = 32;
                                for i in 0..RING {
                                    let a = (i as f32) * std::f32::consts::TAU / (RING as f32);
                                    let d = [a.cos(), 0.0, a.sin()];
                                    units.push(monster_straight_unit(&plan, origin, d, release_s, format!("mon {} {} {i}", c.monster, sk.name)));
                                }
                            }
                        }
                        // Fire Wall line (`VampireFirewall` 170, `PrimeFirewall` 188, `CountessFirewall` 321,
                        // `Fire Wall` 51, srvdofunc 24): 9 burning pillars perpendicular to caster->aim.
                        24 => {
                            let release_s = if retail && skill == 188 {
                                tables.action_ticks(&mon_lower, "S3").unwrap_or(12) as f32 / CLASSIC_HZ
                            } else {
                                0.0
                            };
                            let perp = [-dir[2], 0.0, dir[0]];
                            let life_s = (plan.range_frames / CLASSIC_HZ).max(2.0);
                            for idx in -4..=4i32 {
                                let step = (idx as f32) * 2.0;
                                let anchor = [aim[0] + perp[0] * step, aim[1], aim[2] + perp[2] * step];
                                units.push(EffectUnit {
                                    missile: None,
                                    program: plan.program.clone(),
                                    anchor,
                                    delay_s: release_s + (idx.abs() as f32) * 0.04,
                                    life_s,
                                    offset: plan.offset,
                                    track: None,
                                    missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
                                    motion: Arc::new(Fixed { dir }),
                                    running_for_life: false,
                                    hide_at_end: false,
                                    light: plan.light.is_some(),
                                    label: format!("mon {} {} p{idx}", c.monster, sk.name),
                                    host_ints: Vec::new(),
                                    seed: None,
                                    policies: Vec::new(),
                                    model_missile: false,
                                });
                            }
                        }
                        // AndrialSpray (164): 9-frame sweeping poison cone at monseq frames 4..=12 (`ANSCHTH`).
                        88 => {
                            let csub = [(origin[0] / 2.0).round() as i64, (origin[2] / 2.0).round() as i64];
                            let tsub = [(aim[0] / 2.0).round() as i64, (aim[2] / 2.0).round() as i64];
                            for frame in 4..=12 {
                                let off = crate::map_monster_missile::spray_offset(csub, tsub, frame);
                                let (ox, oz) = (off[0] as f32, off[1] as f32);
                                let n = ox.hypot(oz);
                                let d = if n > 1e-4 { [ox / n, 0.0, oz / n] } else { dir };
                                units.push(monster_straight_unit(&plan, origin, d, frame as f32 / CLASSIC_HZ, format!("mon {} spray f{frame}", c.monster)));
                            }
                        }
                        // Charged Bolt fan (PrimeBolt 186 `calc1 = lvl+2`, ImpBolt 322, Charged Bolt 38).
                        17 => {
                            let count = if retail && skill == 186 {
                                (i32::from(level.max(1)) + 2).clamp(3, 16) as usize
                            } else {
                                (sk.param1 + (i32::from(level.max(1)) - 1) * sk.param2).clamp(3, 16) as usize
                            };
                            let release_s = if retail && skill == 186 {
                                tables.action_ticks(&mon_lower, "A2").unwrap_or(0) as f32 / CLASSIC_HZ
                            } else {
                                0.0
                            };
                            let spread_total = 0.65f32;
                            for i in 0..count {
                                let frac = if count <= 1 { 0.0 } else { (i as f32) / ((count - 1) as f32) - 0.5 };
                                let a = frac * spread_total;
                                let (sa, ca) = a.sin_cos();
                                let d = [dir[0] * ca - dir[2] * sa, 0.0, dir[0] * sa + dir[2] * ca];
                                units.push(monster_straight_unit(&plan, origin, d, release_s, format!("mon {} {} {i}", c.monster, sk.name)));
                            }
                        }
                        // Baal Cold Missiles / Hoarfrost (318, srvdofunc 139): `SKILLS_SrvDo139_BaalColdMissiles` +
                        // `MISSMODE_SrvDo31_WakeOfDestructionMaker_BaalColdMaker` — straight `baal cold maker`
                        // spawning perpendicular `baal cold trail` waves along `+perp` and `-perp` on each subtile crossing.
                        139 => {
                            let release_s = tables.action_ticks(&mon_lower, "A1").unwrap_or(0) as f32 / CLASSIC_HZ;
                            units.push(monster_straight_unit(&plan, origin, dir, release_s, format!("mon {} hoarfrost maker", c.monster)));
                            let trail_plan = match resolve_monster_missile(read, &tables, "baal cold trail", &sk.name) {
                                Some(MonsterMissileSpec::Particle(tp)) => tp,
                                _ => plan.clone(),
                            };
                            let perp = [-dir[2], 0.0, dir[0]];
                            let total_frames = (plan.range_frames.round() as u32).clamp(1, 50);
                            let mut prev_cell = ((origin[0] / 2.0).floor() as i32, (origin[2] / 2.0).floor() as i32);
                            for tick in 1..=total_frames {
                                let t_s = tick as f32 / CLASSIC_HZ;
                                let dist = plan.speed_world_per_s * t_s;
                                let px = origin[0] + dir[0] * dist;
                                let pz = origin[2] + dir[2] * dist;
                                let cell = ((px / 2.0).floor() as i32, (pz / 2.0).floor() as i32);
                                if cell == prev_cell {
                                    continue;
                                }
                                prev_cell = cell;
                                let pos = [px, origin[1], pz];
                                for (sign, tag) in [(1.0f32, "L"), (-1.0f32, "R")] {
                                    let wdir = [perp[0] * sign, 0.0, perp[2] * sign];
                                    units.push(monster_straight_unit(
                                        &trail_plan,
                                        pos,
                                        wdir,
                                        release_s + t_s,
                                        format!("mon {} hoarfrost {tag}{tick}", c.monster),
                                    ));
                                }
                            }
                        }
                        // Inferno / Mana Rift / Arctic Blast streams (Inferno 41, FetishInferno 178, Imp Inferno 282, Baal Inferno 317, MegademonInferno 319, Horror Arctic Blast 323).
                        // Shared Inferno (skill 41) uses calc1 = ln12/2; monster SrvDo095 skills use `SKILLS_UpdateInfernoAnimationParameters`
                        // (`missiles.txt Param2 + level - 1`, clamped 1..=255 — fixing `baal inferno` whose raw Range is 2048).
                        19 | 95 | 126 => {
                            let mut flame_plan = plan;
                            let cadence_ticks = sk.calc3.filter(|&c| c > 0).map_or(super::inferno::REPEAT_FRAMES, |c| c as u32);
                            let (count, base_delay_s) = if retail && skill == super::inferno::INFERNO {
                                flame_plan.range_frames = super::inferno::inferno_range(i32::from(level.max(1)), sk.param1, sk.param2) as f32;
                                let dur_ticks = sk.calc2.filter(|&d| d > 0).map_or(16u32, |d| d as u32);
                                let flames = (dur_ticks / cadence_ticks).clamp(1, 16);
                                let release = if mon_lower == "act3hire" {
                                    tables.action_ticks(&mon_lower, "SC").map_or(0.0, |t| t as f32 / CLASSIC_HZ)
                                } else {
                                    0.0
                                };
                                (flames, release)
                            } else if sk.srvdofunc == 95 {
                                if let Some(p2) = tables.missile_param2(&mname) {
                                    let frames = (p2 + i32::from(level.max(1)) - 1).clamp(1, 255);
                                    flame_plan.range_frames = frames as f32;
                                }
                                let dur_ticks = sk.param1.max(1) as u32;
                                let flames = dur_ticks.div_ceil(cadence_ticks).clamp(1, 16);
                                let release = match skill {
                                    317 if retail => 11.0 / CLASSIC_HZ, // seq_baalinferno event frame 11
                                    323 if retail => 7.0 / CLASSIC_HZ,  // seq_nihlathakarctic event frame 7
                                    _ => 0.0,
                                };
                                (flames, release)
                            } else {
                                (8u32, 0.0)
                            };
                            let cadence_s = cadence_ticks as f32 / CLASSIC_HZ;
                            for i in 0..count {
                                units.push(monster_straight_unit(
                                    &flame_plan,
                                    origin,
                                    dir,
                                    base_delay_s + (i as f32) * cadence_s,
                                    format!("mon {} {} {i}", c.monster, sk.name),
                                ));
                            }
                        }
                        // DiabLight (193): Red Lightning Hose (`SKILLS_SrvSt53_MonInferno` + `SKILLS_SrvDo152_DiabLight`).
                        // Fires from DISCHTH event frame 9 every `calc3` (2) ticks while `< calc2` (`Param1` = 40):
                        // frames 9, 11, ..., 41 = 17 missiles with cltdofunc 56 velocity jitter and `hardKillOnDestroy`.
                        152 => {
                            let first = tables.action_ticks(&mon_lower, "SC").unwrap_or(9);
                            let duration = sk.param1.max(1) as u32;
                            let every = sk.calc3.filter(|&v| v > 0).map_or(2u32, |v| v as u32);
                            let mut hose_plan = plan;
                            if let Some(p2) = tables.missile_param2(&mname) {
                                hose_plan.range_frames = (p2 + i32::from(level.max(1)) - 1).clamp(1, 255) as f32;
                            }
                            let mut seed = super::diablight::Seed { low: c.monster.wrapping_mul(0x9e37_79b9) ^ (origin[0].to_bits()), high: 666 };
                            let mut f = first;
                            let mut idx = 0u32;
                            loop {
                                let mut mp = hose_plan.clone();
                                if super::diablight::jitter_on() {
                                    let v = super::diablight::client_vel(&mut seed, mp.vel).max(1);
                                    mp.speed_world_per_s = classic_subtiles_per_frame(v) * 2.0 * CLASSIC_HZ;
                                }
                                let mut u = monster_straight_unit(&mp, origin, dir, f as f32 / CLASSIC_HZ, format!("mon {} diablight {idx}", c.monster));
                                u.hide_at_end = true;
                                units.push(u);
                                if f >= duration || idx >= 20 {
                                    break;
                                }
                                f += every;
                                idx += 1;
                            }
                        }
                        // DiabWall (197, Firestorm, CASC srvdofunc 102): `SKILLS_SrvDo102_DiabWall` spawns `lvl`
                        // snaking `diabwallmaker` trails (Vel 20, Range capped to 77) dropping stationary `diabwall`
                        // flames (Range 36) along every cell crossing (`MISSMODE_SrvDo12_DiabWallMaker`).
                        102 | 153 => {
                            let release_s = tables.action_ticks(&mon_lower, "S3").unwrap_or(12) as f32 / CLASSIC_HZ;
                            let maker_plan = match resolve_monster_missile(read, &tables, "diabwallmaker", &sk.name) {
                                Some(MonsterMissileSpec::Particle(mp)) => Some(mp),
                                _ => None,
                            };
                            let count = usize::from(level.max(1)).clamp(1, 5);
                            let caster_cell = world_cell(origin);
                            let target_cell = world_cell(aim);
                            let maker_vel = maker_plan.as_ref().map_or(20, |mp| mp.vel.max(1));
                            let maker_range = maker_plan.as_ref().map_or(80, |mp| mp.range_frames.round() as i32);
                            let lifetime = (maker_range.max(1) as u32).min(LIFETIME_CAP);
                            let maker_life_s = lifetime as f32 / CLASSIC_HZ;
                            let flame_life_s = (plan.range_frames / CLASSIC_HZ).max(0.5);
                            for idx in 0..count {
                                let m = super::diabwall::maker(idx, caster_cell, target_cell, lifetime, maker_vel);
                                if let Some(mp) = &maker_plan {
                                    let anchor = cell_centre_world(caster_cell, origin[1]);
                                    units.push(EffectUnit {
                                        missile: None,
                                        program: mp.program.clone(),
                                        anchor,
                                        delay_s: release_s,
                                        life_s: maker_life_s,
                                        offset: mp.offset,
                                        track: None,
                                        missile_frames: Some((lifetime as f32, CLASSIC_HZ)),
                                        motion: Arc::new(super::diabwall::MakerMotion { maker: m.clone(), aim: dir }),
                                        running_for_life: false,
                                        hide_at_end: false,
                                        light: mp.light.is_some(),
                                        label: format!("mon {} diabwallmaker {idx}", c.monster),
                                        host_ints: Vec::new(),
                                        seed: None,
                                        policies: Vec::new(),
                                        model_missile: false,
                                    });
                                }
                                for (k, pos_q16) in super::diabwall::children(&m) {
                                    let anchor = [
                                        (pos_q16[0] as f64 / 65536.0 * 2.0) as f32,
                                        origin[1],
                                        (pos_q16[1] as f64 / 65536.0 * 2.0) as f32,
                                    ];
                                    units.push(EffectUnit {
                                        missile: None,
                                        program: plan.program.clone(),
                                        anchor,
                                        delay_s: release_s + (k + 1) as f32 / CLASSIC_HZ,
                                        life_s: flame_life_s,
                                        offset: plan.offset,
                                        track: None,
                                        missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
                                        motion: Arc::new(Fixed { dir }),
                                        running_for_life: false,
                                        hide_at_end: false,
                                        light: plan.light.is_some(),
                                        label: format!("mon {} diabwall {idx}_{k}", c.monster),
                                        host_ints: Vec::new(),
                                        seed: None,
                                        policies: Vec::new(),
                                        model_missile: false,
                                    });
                                }
                            }
                        }
                        // Diablogeddon (349, srvdofunc 124): Diablo Clone / Uber Diablo Armageddon rocks around caster.
                        124 if retail && skill == 349 => {
                            let release_s = tables.action_ticks(&mon_lower, "S3").unwrap_or(12) as f32 / CLASSIC_HZ;
                            let exp_plan = match resolve_monster_missile(read, &tables, "diablogeddonexplosion", &sk.name) {
                                Some(MonsterMissileSpec::Particle(ep)) => Some(ep),
                                _ => None,
                            };
                            let fire_plan = match resolve_monster_missile(read, &tables, "diablogeddonfire", &sk.name) {
                                Some(MonsterMissileSpec::Particle(fp)) => Some(fp),
                                _ => None,
                            };
                            let offsets: [[f32; 2]; 8] = [
                                [6.0, 2.0], [-5.0, 5.0], [3.0, -7.0], [-7.0, -3.0],
                                [9.0, -4.0], [-3.0, 9.0], [4.0, 7.0], [-8.0, 4.0],
                            ];
                            let rock_s = (plan.range_frames / CLASSIC_HZ).max(0.5);
                            for (idx, [ox, oz]) in offsets.into_iter().enumerate() {
                                let anchor = [origin[0] + ox, origin[1], origin[2] + oz];
                                let drop_s = release_s + (idx as f32) * 0.45;
                                units.push(EffectUnit {
                                    missile: None,
                                    program: plan.program.clone(),
                                    anchor,
                                    delay_s: drop_s,
                                    life_s: rock_s,
                                    offset: plan.offset,
                                    track: None,
                                    missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
                                    motion: Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }),
                                    running_for_life: false,
                                    hide_at_end: false,
                                    light: plan.light.is_some(),
                                    label: format!("mon {} diablogeddon rock {idx}", c.monster),
                                    host_ints: Vec::new(),
                                    seed: None,
                                    policies: Vec::new(),
                                    model_missile: false,
                                });
                                if let Some(ep) = &exp_plan {
                                    units.push(EffectUnit {
                                        missile: None,
                                        program: ep.program.clone(),
                                        anchor,
                                        delay_s: drop_s + rock_s,
                                        life_s: (ep.range_frames / CLASSIC_HZ).max(0.45),
                                        offset: ep.offset,
                                        track: None,
                                        missile_frames: Some((ep.range_frames, CLASSIC_HZ)),
                                        motion: Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }),
                                        running_for_life: false,
                                        hide_at_end: false,
                                        light: ep.light.is_some(),
                                        label: format!("mon {} diablogeddon exp {idx}", c.monster),
                                        host_ints: Vec::new(),
                                        seed: None,
                                        policies: Vec::new(),
                                        model_missile: false,
                                    });
                                }
                                if let Some(fp) = &fire_plan {
                                    units.push(EffectUnit {
                                        missile: None,
                                        program: fp.program.clone(),
                                        anchor,
                                        delay_s: drop_s + rock_s,
                                        life_s: (fp.range_frames / CLASSIC_HZ).max(1.2),
                                        offset: fp.offset,
                                        track: None,
                                        missile_frames: Some((fp.range_frames, CLASSIC_HZ)),
                                        motion: Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }),
                                        running_for_life: false,
                                        hide_at_end: false,
                                        light: fp.light.is_some(),
                                        label: format!("mon {} diablogeddon fire {idx}", c.monster),
                                        host_ints: Vec::new(),
                                        seed: None,
                                        policies: Vec::new(),
                                        model_missile: false,
                                    });
                                }
                            }
                        }
                        // Stationary ground bursts at target (Curse AoE 30/112, Nihlathak Corpse Explosion 55, Baal Taunt 284, Baal CE/Spawn 140/141/143)
                        // or origin (Baal Teleport 329 / Imp Teleport 330 / Baal Clone Teleport 331 / Shout 138 / Battle Cry 146).
                        30 | 55 | 98 | 112 | 140 | 141 | 143 | 151 if !(retail && matches!(skill, 138 | 146 | 330)) => {
                            let anchor = if matches!(sk.srvdofunc, 98 | 151) { origin } else { aim };
                            units.push(EffectUnit {
                                missile: None,
                                program: plan.program.clone(),
                                anchor,
                                delay_s: 0.0,
                                life_s: (plan.range_frames / CLASSIC_HZ).max(0.45),
                                offset: plan.offset,
                                track: None,
                                missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
                                motion: Arc::new(Fixed { dir }),
                                running_for_life: false,
                                hide_at_end: false,
                                light: plan.light.is_some(),
                                label: format!("mon {} {}", c.monster, sk.name),
                                host_ints: Vec::new(),
                                seed: None,
                                policies: Vec::new(),
                                model_missile: false,
                            });
                            // Nihlathak Corpse Explosion (351, srvdofunc 55): also emit `cltmissileb` (`explodingarrowexp`
                            // with `"Corpse Explosion"` skill filter) alongside `corpseexplosion` guts.
                            if retail && skill == 351 {
                                if let Some(b_name) = sk.cltmissileb.as_deref()
                                    && let Some(MonsterMissileSpec::Particle(bp)) = resolve_monster_missile(read, &tables, b_name, "Corpse Explosion")
                                {
                                    units.push(EffectUnit {
                                        missile: None,
                                        program: bp.program.clone(),
                                        anchor: aim,
                                        delay_s: 0.0,
                                        life_s: (bp.range_frames / CLASSIC_HZ).max(0.45),
                                        offset: bp.offset,
                                        track: None,
                                        missile_frames: Some((bp.range_frames, CLASSIC_HZ)),
                                        motion: Arc::new(Fixed { dir }),
                                        running_for_life: false,
                                        hide_at_end: false,
                                        light: bp.light.is_some(),
                                        label: format!("mon {} {} blast", c.monster, sk.name),
                                        host_ints: Vec::new(),
                                        seed: None,
                                        policies: Vec::new(),
                                        model_missile: false,
                                    });
                                }
                            }
                            // Baal Defense Curse (309) & Blood Mana (310): also emit `cltmissilec` (`cursecast`) on caster.
                            if retail && matches!(skill, 309 | 310) {
                                if let Some(c_name) = sk.cltmissilec.as_deref()
                                    && let Some(MonsterMissileSpec::Particle(cp)) = resolve_monster_missile(read, &tables, c_name, &sk.name)
                                {
                                    units.push(EffectUnit {
                                        missile: None,
                                        program: cp.program.clone(),
                                        anchor: origin,
                                        delay_s: 0.0,
                                        life_s: (cp.range_frames / CLASSIC_HZ).max(0.45),
                                        offset: cp.offset,
                                        track: None,
                                        missile_frames: Some((cp.range_frames, CLASSIC_HZ)),
                                        motion: Arc::new(Fixed { dir }),
                                        running_for_life: false,
                                        hide_at_end: false,
                                        light: cp.light.is_some(),
                                        label: format!("mon {} {} cast", c.monster, sk.name),
                                        host_ints: Vec::new(),
                                        seed: None,
                                        policies: Vec::new(),
                                        model_missile: false,
                                    });
                                }
                            }
                        }
                        // Baal Taunt (284, srvdofunc 28): poison + lightning taunt burst at aim.
                        28 if retail && skill == 284 => {
                            units.push(EffectUnit {
                                missile: None,
                                program: plan.program.clone(),
                                anchor: aim,
                                delay_s: 0.0,
                                life_s: (plan.range_frames / CLASSIC_HZ).max(0.6),
                                offset: plan.offset,
                                track: None,
                                missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
                                motion: Arc::new(Fixed { dir }),
                                running_for_life: false,
                                hide_at_end: false,
                                light: plan.light.is_some(),
                                label: format!("mon {} {}", c.monster, sk.name),
                                host_ints: Vec::new(),
                                seed: None,
                                policies: Vec::new(),
                                model_missile: false,
                            });
                            if let Some(MonsterMissileSpec::Particle(lp)) = resolve_monster_missile(read, &tables, "baal taunt lightning trail", "Baal Taunt") {
                                units.push(EffectUnit {
                                    missile: None,
                                    program: lp.program.clone(),
                                    anchor: aim,
                                    delay_s: 0.16,
                                    life_s: (lp.range_frames / CLASSIC_HZ).max(0.5),
                                    offset: lp.offset,
                                    track: None,
                                    missile_frames: Some((lp.range_frames, CLASSIC_HZ)),
                                    motion: Arc::new(Fixed { dir }),
                                    running_for_life: false,
                                    hide_at_end: false,
                                    light: lp.light.is_some(),
                                    label: format!("mon {} {} lightning", c.monster, sk.name),
                                    host_ints: Vec::new(),
                                    seed: None,
                                    policies: Vec::new(),
                                    model_missile: false,
                                });
                            }
                        }
                        // Mephisto Blizzard (59) & Hierophant MonBlizzard (205, srvdofunc 28): falling `blizzard1` shards
                        // + `blizzardexplode1` impact bursts around target aim.
                        28 if retail && matches!(skill, 59 | 205) => {
                            let release_s = if mon_lower.contains("mephisto") {
                                tables.action_ticks(&mon_lower, "A2").unwrap_or(0) as f32 / CLASSIC_HZ
                            } else {
                                0.0
                            };
                            let exp_plan = match resolve_monster_missile(read, &tables, "blizzardexplode1", &sk.name) {
                                Some(MonsterMissileSpec::Particle(ep)) => Some(ep),
                                _ => None,
                            };
                            let offsets = [
                                [0.0f32, 0.0], [-4.5, -2.5], [4.5, -2.0], [-3.0, 4.0],
                                [3.5, 3.5], [-6.0, 1.0], [5.5, -4.0], [0.5, -5.5],
                            ];
                            let shard_s = (plan.range_frames / CLASSIC_HZ).max(0.36);
                            for (idx, [ox, oz]) in offsets.into_iter().enumerate() {
                                let delay_s = release_s + (idx as f32) * 0.16;
                                let anchor = [aim[0] + ox, aim[1], aim[2] + oz];
                                units.push(EffectUnit {
                                    missile: None,
                                    program: plan.program.clone(),
                                    anchor,
                                    delay_s,
                                    life_s: shard_s,
                                    offset: plan.offset,
                                    track: None,
                                    missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
                                    motion: Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }),
                                    running_for_life: false,
                                    hide_at_end: false,
                                    light: plan.light.is_some(),
                                    label: format!("mon {} blizzard shard {idx}", c.monster),
                                    host_ints: Vec::new(),
                                    seed: None,
                                    policies: Vec::new(),
                                    model_missile: false,
                                });
                                if let Some(ep) = &exp_plan {
                                    units.push(EffectUnit {
                                        missile: None,
                                        program: ep.program.clone(),
                                        anchor,
                                        delay_s: delay_s + shard_s * 0.7,
                                        life_s: (ep.range_frames / CLASSIC_HZ).max(0.35),
                                        offset: ep.offset,
                                        track: None,
                                        missile_frames: Some((ep.range_frames, CLASSIC_HZ)),
                                        motion: Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }),
                                        running_for_life: false,
                                        hide_at_end: false,
                                        light: ep.light.is_some(),
                                        label: format!("mon {} blizzard exp {idx}", c.monster),
                                        host_ints: Vec::new(),
                                        seed: None,
                                        policies: Vec::new(),
                                        model_missile: false,
                                    });
                                }
                            }
                        }
                        // VampireMeteor (171): ground indicator at target + falling meteor impact.
                        28 => {
                            let ind_s = (plan.range_frames / CLASSIC_HZ).max(0.5);
                            units.push(EffectUnit {
                                missile: None,
                                program: plan.program.clone(),
                                anchor: aim,
                                delay_s: 0.0,
                                life_s: ind_s,
                                offset: plan.offset,
                                track: None,
                                missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
                                motion: Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }),
                                running_for_life: false,
                                hide_at_end: false,
                                light: plan.light.is_some(),
                                label: format!("mon {} {} indicator", c.monster, sk.name),
                                host_ints: Vec::new(),
                                seed: None,
                                policies: Vec::new(),
                                model_missile: false,
                            });
                            if let Some(MonsterMissileSpec::Particle(drop_plan)) = resolve_monster_missile(read, &tables, "vampiremeteor", &sk.name) {
                                units.push(EffectUnit {
                                    missile: None,
                                    program: drop_plan.program.clone(),
                                    anchor: aim,
                                    delay_s: ind_s,
                                    life_s: (drop_plan.range_frames / CLASSIC_HZ).max(0.4),
                                    offset: drop_plan.offset,
                                    track: None,
                                    missile_frames: Some((drop_plan.range_frames, CLASSIC_HZ)),
                                    motion: Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }),
                                    running_for_life: false,
                                    hide_at_end: false,
                                    light: drop_plan.light.is_some(),
                                    label: format!("mon {} {} drop", c.monster, sk.name),
                                    host_ints: Vec::new(),
                                    seed: None,
                                    policies: Vec::new(),
                                    model_missile: false,
                                });
                            }
                        }
                        // Imp Teleport (330, Nihlathak), Ancient Barbarian Shout (138), and
                        // Act V Barbarian Hireling Battle Cry (146) stationary bursts at origin.
                        _ if retail && matches!(skill, 138 | 146 | 330) => {
                            units.push(EffectUnit {
                                missile: None,
                                program: plan.program.clone(),
                                anchor: origin,
                                delay_s: 0.0,
                                life_s: (plan.range_frames / CLASSIC_HZ).max(0.45),
                                offset: plan.offset,
                                track: None,
                                missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
                                motion: Arc::new(Fixed { dir }),
                                running_for_life: false,
                                hide_at_end: false,
                                light: plan.light.is_some(),
                                label: format!("mon {} {}", c.monster, sk.name),
                                host_ints: Vec::new(),
                                seed: None,
                                policies: Vec::new(),
                                model_missile: false,
                            });
                        }
                        // All other straight-flight monster skill projectiles (ShamanFire 160/355, UnHolyBolt 157/354,
                        // AndyPoisonBolt 201, VampireFireball 169, VampireMissile 333, PrimeLightning 185, ZakarumLightning 332,
                        // PrimeSpike 189, PrimePoisonball 191, FingerMageSpider 196, MonBoneSpirit 211, MephistoMissile 334,
                        // DoomKnightMissile 335, MonFire/Cold/Exploding/FreezingArrow 340..343, SuccubusBolt 345, ShamanIce 348, etc.).
                        _ => {
                            let delay_s = if retail && mon_lower.starts_with("fallenshaman") && matches!(skill, 160 | 348 | 355) {
                                tables.action_ticks(&mon_lower, "A2").map_or(0.0, |t| t as f32 / CLASSIC_HZ)
                            } else if retail && skill == 201 {
                                tables.action_ticks(&mon_lower, "A1").unwrap_or(9) as f32 / CLASSIC_HZ
                            } else if retail && matches!(skill, 185 | 334) {
                                tables.action_ticks(&mon_lower, "A2").unwrap_or(0) as f32 / CLASSIC_HZ
                            } else {
                                0.0
                            };
                            let mut unit = monster_straight_unit(&plan, origin, dir, delay_s, format!("mon {} {}", c.monster, sk.name));
                            unit.missile = Some(plan.missile.clone());
                            units.push(unit);
                            // Mephisto Skull Missile (334) and Baal Monster Spawn (286): emit their landing impact burst
                            // (`mephistoexplosion` / `baal spawn monsters exp`) on arrival.
                            if retail && matches!(skill, 286 | 334) && plan.speed_world_per_s > 0.0 {
                                let exp_row = if skill == 286 {
                                    Some("baal spawn monsters exp")
                                } else {
                                    plan.explosion.as_deref()
                                };
                                if let Some(exp_name) = exp_row
                                    && let Some(MonsterMissileSpec::Particle(ep)) = resolve_monster_missile(read, &tables, exp_name, &sk.name)
                                {
                                    let max_dist = plan.speed_world_per_s * (plan.range_frames / CLASSIC_HZ);
                                    let travel_dist = len.clamp(2.0, max_dist);
                                    let travel_s = travel_dist / plan.speed_world_per_s;
                                    let hit_pos = [origin[0] + dir[0] * travel_dist, origin[1], origin[2] + dir[2] * travel_dist];
                                    units.push(EffectUnit {
                                        missile: None,
                                        program: ep.program.clone(),
                                        anchor: hit_pos,
                                        delay_s: delay_s + travel_s,
                                        life_s: (ep.range_frames / CLASSIC_HZ).max(0.4),
                                        offset: ep.offset,
                                        track: None,
                                        missile_frames: Some((ep.range_frames, CLASSIC_HZ)),
                                        motion: Arc::new(Fixed { dir }),
                                        running_for_life: false,
                                        hide_at_end: false,
                                        light: ep.light.is_some(),
                                        label: format!("mon {} {} impact", c.monster, sk.name),
                                        host_ints: Vec::new(),
                                        seed: None,
                                        policies: Vec::new(),
                                        model_missile: false,
                                    });
                                }
                            }
                        }
                    },
                }
            }
        }
        start_monster_units(s, root_path, &c, origin, aim, units, models);
    }
}

/// Most program units one monster cast starts.
const GENERIC_UNIT_CAP: usize = 256;
/// Most end-of-range steps followed after the first shots of a monster cast.
const GENERIC_CHAIN_STEPS: usize = 8;

fn monster_skill_level(level: u8) -> u32 {
    u32::from(level).max(1)
}

/// The units a modded monster skill's own rows place: its invisible carriers followed to what they spawn, aimed at `foes`.
fn generic_monster_units(cast: &super::GenericCast, origin: [f32; 3], aim: [f32; 3], dir: [f32; 3], foes: &[[f32; 3]]) -> Result<Vec<EffectUnit>, String> {
    let input = super::CastInput {
        origin,
        target: aim,
        facing: dir,
        release: crate::map_particles::cast::Release { time: 0.0, bone: String::new(), offset: [0.0; 3] },
        release_rel: None,
        clip: String::new(),
        clip_s: 0.0,
        caster: None,
        grid: super::collision(),
    };
    crate::map_particles::generic::with_targets(foes, || {
        let mut units = cast.spawn(&input)?;
        if units.len() > GENERIC_UNIT_CAP {
            return Err(format!("{} units, more than {GENERIC_UNIT_CAP}", units.len()));
        }
        let mut newest = 0;
        for _ in 0..GENERIC_CHAIN_STEPS {
            // A step past the cap is left out; the shots before it still draw.
            let Ok(next) = cast.ground_hits(&input, &units[newest..]) else { break };
            if next.is_empty() || units.len() + next.len() > GENERIC_UNIT_CAP {
                break;
            }
            newest = units.len();
            units.extend(next);
        }
        units.retain(EffectUnit::is_visible);
        Ok(units)
    })
}

fn model_launch(u: EffectUnit, prey: Prey, owner_id: u32) -> Option<MonsterModelLaunch> {
    let (_, dir) = u.motion.path(0.0);
    Some(MonsterModelLaunch { owner_id, missile: u.missile?, origin: u.anchor, dir, speed: u.motion.speed_at(0.0), life_s: u.life_s, delay_s: u.delay_s, prey })
}

/// The direction and speed of a motion that goes straight on; None for every other motion.
pub(crate) fn straight_course(motion: &dyn EffectMotion, life_s: f32) -> Option<([f32; 3], f32)> {
    let (_, dir) = motion.path(0.0);
    let speed = motion.speed_at(0.0);
    let (end, _) = motion.path(life_s);
    let off = (0..3).map(|j| (end[j] - dir[j] * speed * life_s).abs()).fold(0.0, f32::max);
    (speed > 0.0 && dir[1] == 0.0 && off < 0.05).then_some((dir, speed))
}

/// The flight time of a server unit's shot up to the first wall. Ground the plan does not know never stops it.
pub(crate) fn wall_life(missile: &str, origin: [f32; 3], dir: [f32; 3], life_s: f32) -> f32 {
    let Some((grid, row)) = super::collision().zip(crate::map_particles::cast::missile_row(missile)) else { return life_s };
    wall_end(&grid, row, origin, dir, life_s)
}

fn wall_end(grid: &d2r_game::walkability::CollisionGrid, mut row: d2r_game::missile_collision::MissileRow, origin: [f32; 3], dir: [f32; 3], life_s: f32) -> f32 {
    use d2r_game::missile_collision::{BlockCause, End};
    row.range = (life_s * CLASSIC_HZ).round() as i32;
    let contact = crate::map_particles::cast::trace_dirs(grid, &row, origin, &[dir]).into_iter().next();
    let contact = contact.filter(|c| matches!(c.end, End::Barrier(b) if b.cause == BlockCause::Flags));
    crate::map_particles::cast::wall_range_s(contact.as_ref(), life_s)
}

fn start_monster_units(
    s: &mut super::super::ParticleStreamer,
    root_path: &std::path::Path,
    c: &MonsterProjectile,
    origin: [f32; 3],
    aim: [f32; 3],
    units: Vec<EffectUnit>,
    mut models: Vec<MonsterModelLaunch>,
) {
    for m in &mut models {
        m.life_s = wall_life(&m.missile, m.origin, m.dir, m.life_s);
    }
    if !models.is_empty() {
        MONSTER_MODEL_LAUNCHES.lock().unwrap_or_else(|e| e.into_inner()).extend(models);
    }
    let mut started = 0;
    let total = units.len();
    let skill = match c.kind {
        MonsterProjectileKind::SkillCast { skill, .. } => skill,
        MonsterProjectileKind::RangedAttack { .. } => crate::classfx::amazon::ATTACK,
    };
    for mut unit in units {
        let missile = unit.missile.clone();
        let course = straight_course(&*unit.motion, unit.life_s);
        let mut walled = false;
        if let Some((missile, (dir, _))) = missile.as_ref().zip(course) {
            let life_s = wall_life(missile, unit.anchor, dir, unit.life_s);
            walled = life_s < unit.life_s;
            unit.life_s = life_s;
        }
        if let Ok(mut fx) = super::super::cast::CastFx::equipment_fx(root_path, &s.catalogue, unit) {
            if walled {
                fx.rest_at_end();
            }
            if let Some(missile) = missile {
                match c.prey() {
                    Prey::Monsters => fx.end_at_monsters(&missile, skill, c.monster),
                    Prey::Defenders => fx.end_at_defenders(&missile, course),
                    Prey::Unknown => {}
                }
            }
            s.casts.push(fx);
            started += 1;
        }
    }
    if started > 0 {
        let log_key = match c.kind {
            MonsterProjectileKind::SkillCast { skill, .. } => 0x10000 + skill,
            MonsterProjectileKind::RangedAttack { monmode } => 0x20000 + u32::from(monmode),
        };
        line(log_key, || format!("monster {} ({}) {:?} ({:.1},{:.1})->({:.1},{:.1}): {started}/{total}", c.monster, c.monstats, c.kind, origin[0], origin[2], aim[0], aim[2]));
    }
}

fn skill_row<'a>(rows: &'a [BTreeMap<String, String>], skill: u32) -> Result<&'a BTreeMap<String, String>, String> {
    rows.iter().find(|r| int(r, "*Id") == Some(skill as i32)).ok_or(format!("skills.txt has no row {skill}"))
}

/// `a + (lvl * b)` (the installed missiles.txt Range of the sentry bolts), or a plain integer.
pub fn range_at(text: &str, level: i32) -> Option<i32> {
    let t: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if let Ok(v) = t.parse::<i32>() {
        return Some(v);
    }
    let (a, rest) = t.split_once("+(lvl*")?;
    let b = rest.strip_suffix(')')?;
    Some(a.parse::<i32>().ok()? + level * b.parse::<i32>().ok()?)
}

/// The plan of one trap skill at the message level; `Err` names why it is not drawn.
pub fn trap_plan(read: Read, skill: u32, level: u8) -> Result<TrapPlan, String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    if let Ok(mut g) = SKILL_ROWS.lock() {
        if g.is_none() {
            *g = Some(Arc::new(skills.iter().cloned().collect()));
        }
    }
    let s = skill_row(&skills, skill)?;
    let name = s.get("skill").cloned().unwrap_or_default();
    let missiles = tsv_rows(&read(MISSILES_TXT)?);
    let map = json_of(read, MISSILES_JSON)?;
    let level = i32::from(level.max(1));
    let missile_row = |col: &str| -> Result<&BTreeMap<String, String>, String> {
        let m = s.get(col).filter(|v| !v.is_empty()).ok_or(format!("skills.txt {skill} {name} has no {col}"))?;
        missiles.iter().find(|r| r.get("Missile") == Some(m)).ok_or(format!("missiles.txt has no row {m}"))
    };
    if !crate::skill_identity::retail(skill) {
        return Err(format!("skills.txt {skill} {name} is not a retail trap skill"));
    }
    match skill {
        BOLT_SENTRY => {
            if int(s, "srvdofunc") != Some(17) {
                return Err(format!("skills.txt {skill} srvdofunc {:?}, the port covers 17", int(s, "srvdofunc")));
            }
            let calcs = tsv_rows(&read("data/global/excel/skillcalc.txt")?);
            let ln12 = calcs.iter().find(|r| r.get("code").map(String::as_str) == Some("ln12")).and_then(|r| r.get("*Description")).map(|v| v.replace(' ', "")).unwrap_or_default();
            if ln12 != "par1+(lvl-1)*par2" {
                return Err(format!("skillcalc.txt ln12 {ln12:?}, the port covers par1+(lvl-1)*par2"));
            }
            let calc1 = s.get("calc1").cloned().unwrap_or_default();
            let count = (int(s, "Param1").unwrap_or(0) + (level - 1) * int(s, "Param2").unwrap_or(0)).clamp(0, 24) as usize;
            let m = missile_row("srvmissilea")?;
            let mut plan = missile_unit_plan(read, &map, m, skill, &name, Creation::Single, 0)?;
            let vel = int(m, "Vel").unwrap_or(0) + level * int(m, "VelLev").unwrap_or(0) / 8;
            let range_frames = int(m, "Range").unwrap_or(0);
            let chain = ChargedPlan {
                skill_name: name.clone(),
                level,
                count,
                missile: plan.missile.clone(),
                vel,
                stored_vel: charged_bolt_velocity(vel),
                range_frames,
                lifetime_ticks: (range_frames.max(0) as u32).min(LIFETIME_CAP),
                light: int(m, "Light"),
                entity: plan.entity.clone(),
                program: plan.program.clone(),
                offset: plan.offset,
            };
            plan.range_frames = chain.lifetime_ticks as f32;
            let unresolved = format!("calc1 {calc1:?}: ln12 {count} + the owner's blvl term per cast (HOST POLICY: the local player's hard rank; ownership not read)");
            Ok(TrapPlan::Charged { chain, plan, unresolved, calc1, ln12: count })
        }
        SENTRY_LIGHTNING | DEATH_SENTRY_LIGHTNING => {
            let m = missile_row("srvmissile")?;
            let range = m.get("Range").cloned().unwrap_or_default();
            let frames = range_at(&range, level).ok_or(format!("missiles.txt {} Range {range:?} not evaluated", m.get("Missile").cloned().unwrap_or_default()))?;
            // The row with its Range formula evaluated (missile_unit_plan reads an integer Range).
            let mut row = m.clone();
            row.insert("Range".into(), frames.to_string());
            let mut plan = missile_unit_plan(read, &map, &row, skill, &name, Creation::Single, 0)?;
            plan.range_frames = frames as f32;
            Ok(TrapPlan::Bolt(plan))
        }
        WAKE_OF_DESTRUCTION_SENTRY => {
            if int(s, "srvdofunc") != Some(125) || int(s, "cltdofunc") != Some(70) {
                return Err(format!("skills.txt {skill} srvdofunc {:?} cltdofunc {:?}, expected 125 / 70", int(s, "srvdofunc"), int(s, "cltdofunc")));
            }
            let m = missile_row("srvmissilea")?;
            let range = m.get("Range").cloned().unwrap_or_default();
            let frames = range_at(&range, level).ok_or(format!("missiles.txt {} Range {range:?} not evaluated", m.get("Missile").cloned().unwrap_or_default()))?;
            let sub_name = m.get("CltSubMissile1").or_else(|| m.get("SubMissile1")).filter(|v| !v.is_empty()).ok_or("wake of destruction maker has no SubMissile1")?;
            let sm = missiles.iter().find(|r| r.get("Missile") == Some(sub_name)).ok_or(format!("missiles.txt has no row {sub_name}"))?;
            let sub_frames = int(sm, "Range").filter(|r| *r > 0).ok_or(format!("missiles.txt {sub_name} has no Range"))?;
            let maker = plan_row_icase(read, &map, m, skill, &name, frames as f32)?;
            let wave = plan_row_icase(read, &map, sm, skill, &name, sub_frames as f32)?;
            Ok(TrapPlan::Wake { maker, wave })
        }
        MON_INFERNO_SENTRY => {
            if int(s, "srvstfunc") != Some(53) || int(s, "srvdofunc") != Some(95) {
                return Err(format!("skills.txt {skill} srvstfunc {:?} srvdofunc {:?}, expected 53 / 95", int(s, "srvstfunc"), int(s, "srvdofunc")));
            }
            let m = missile_row("srvmissilea")?;
            // calc1 = ln34/2 + skill('Wake of Fire Sentry'.blvl); calc2 = par1 + skill('Wake of Fire Sentry'.blvl); calc3 = 3.
            let ln34 = int(s, "Param3").unwrap_or(40) + (level - 1) * int(s, "Param4").unwrap_or(0);
            let base_range = (ln34 / 2).max(1);
            let base_duration = int(s, "Param1").unwrap_or(15).max(1);
            let cadence = int(s, "calc3").unwrap_or(3).max(1);
            let synergy_skill = skills
                .iter()
                .find(|r| r.get("skill").is_some_and(|v| v.eq_ignore_ascii_case("Wake of Fire Sentry")))
                .and_then(|r| int(r, "*Id"))
                .unwrap_or(262) as u32;
            let flame = plan_row_icase(read, &map, m, skill, &name, base_range as f32)?;
            Ok(TrapPlan::Inferno { flame, base_range, base_duration, cadence, synergy_skill })
        }
        MON_DEATH_SENTRY => {
            if int(s, "srvdofunc") != Some(55) || int(s, "cltdofunc") != Some(78) {
                return Err(format!("skills.txt {skill} srvdofunc {:?} cltdofunc {:?}, expected 55 / 78", int(s, "srvdofunc"), int(s, "cltdofunc")));
            }
            let m = missile_row("cltmissilea")?;
            let frames = int(m, "Range").filter(|r| *r > 0).ok_or("corpseexplosion has no Range")?;
            let guts = plan_row_icase(read, &map, m, skill, &name, frames as f32)?;
            // `deathsentryexplode` (`expansion_dethsentry_02.json`) carries no HD particle program; pair the guts
            // burst with the installed `"Corpse Explosion"` blast (`explodingarrowexp` -> `vfx_exp_arrow_explode_corpse_explosion.particles`),
            // matching Necromancer Corpse Explosion (74) and Nihlathak Corpse Explosion (351).
            let blast = missiles
                .iter()
                .find(|r| r.get("Missile").is_some_and(|v| v.eq_ignore_ascii_case("explodingarrowexp")))
                .and_then(|bm| {
                    let bframes = int(bm, "Range").filter(|r| *r > 0).unwrap_or(16);
                    plan_row_icase(read, &map, bm, skill, "Corpse Explosion", bframes as f32).ok()
                });
            Ok(TrapPlan::CorpseExplosion { guts, blast })
        }
        NECROMAGE_MISSILE => {
            let mut bolts = Vec::with_capacity(4);
            for mname in ["necromage1", "necromage2", "necromage3", "necromage4"] {
                let m = missiles.iter().find(|r| r.get("Missile").map(String::as_str) == Some(mname))
                    .ok_or_else(|| format!("missiles.txt has no row {mname}"))?;
                let frames = int(m, "Range").filter(|r| *r > 0).unwrap_or(30);
                bolts.push(plan_row_icase(read, &map, m, skill, &name, frames as f32)?);
            }
            Ok(TrapPlan::MageBolts(Box::new(bolts.try_into().map_err(|_| "expected 4 necromage bolts")?)))
        }
        _ => Err(format!("skills.txt {skill} {name} (srvdofunc {:?}, cltdofunc {:?}) is not ported", int(s, "srvdofunc"), int(s, "cltdofunc"))),
    }
}

/// The program units of one trap cast from `origin` toward `aim` (plan HD world).
pub fn trap_units(p: &TrapPlan, origin: [f32; 3], aim: [f32; 3], label: &str) -> Vec<EffectUnit> {
    match p {
        TrapPlan::Charged { chain, plan, calc1, ln12, .. } => {
            let mut chain = chain.clone();
            let term = BLVL.lock().ok().and_then(|g| {
                let rows = SKILL_ROWS.lock().ok()?.clone()?;
                blvl_term(calc1, &rows, |id| g.get(&id).copied()).ok()
            });
            chain.count = (*ln12 as i32 + term.unwrap_or(0)).clamp(0, 24) as usize;
            let chain = &chain;
            let anchor = cell_centre_world(world_cell(origin), origin[1]);
            let policies = policies(chain);
            lanes(chain, origin, aim)
                .into_iter()
                .map(|lane| {
                    let n = lane.lane;
                    EffectUnit {
                        missile: None,
                        program: plan.program.clone(),
                        anchor,
                        delay_s: 0.0,
                        life_s: lane.life_s(),
                        offset: plan.offset,
                        track: None,
                        missile_frames: Some(chain.missile_frames()),
                        motion: scaled_motion(crate::classfx::charged_bolt_path::motion(lane, anchor, aim, chain.stored_vel), plan),
                        running_for_life: false,
                        hide_at_end: false,
                        light: true,
                        label: format!("{label} {} {n}", chain.skill_name),
                        policies: if n == 0 { policies.clone() } else { Vec::new() },
                        host_ints: Vec::new(),
                        seed: Some(n as u32 + 1),
                        model_missile: false,
                    }
                })
                .collect()
        }
        TrapPlan::Bolt(plan) => {
            let (dx, dz) = (aim[0] - origin[0], aim[2] - origin[2]);
            let n = (dx * dx + dz * dz).sqrt();
            let dir = if n > 1e-6 { [dx / n, 0.0, dz / n] } else { [0.0, 0.0, 1.0] };
            let range_s = plan.range_frames / CLASSIC_HZ;
            vec![EffectUnit {
                missile: None,
                program: plan.program.clone(),
                anchor: origin,
                delay_s: 0.0,
                life_s: range_s,
                offset: plan.offset,
                track: None,
                missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
                motion: scaled_motion(Arc::new(Straight { dir, speed: plan.speed_world_per_s, range_s }), plan),
                running_for_life: false,
                hide_at_end: false,
                light: plan.light.is_some(),
                label: format!("{label} {}", plan.skill_name),
                host_ints: Vec::new(),
                seed: None,
                policies: Vec::new(),
                model_missile: false,
            }]
        }
        TrapPlan::Wake { maker, wave } => {
            let (dx, dz) = (aim[0] - origin[0], aim[2] - origin[2]);
            let n = (dx * dx + dz * dz).sqrt();
            let fwd = if n > 1e-6 { [dx / n, 0.0, dz / n] } else { [0.0, 0.0, 1.0] };
            let perp = [-fwd[2], 0.0, fwd[0]];
            let maker_s = maker.range_frames / CLASSIC_HZ;
            let wave_s = wave.range_frames / CLASSIC_HZ;
            let mut units = vec![EffectUnit {
                missile: None,
                program: maker.program.clone(),
                anchor: origin,
                delay_s: 0.0,
                life_s: maker_s,
                offset: maker.offset,
                track: None,
                missile_frames: Some((maker.range_frames, CLASSIC_HZ)),
                motion: scaled_motion(Arc::new(Straight { dir: fwd, speed: maker.speed_world_per_s, range_s: maker_s }), maker),
                running_for_life: false,
                hide_at_end: false,
                light: maker.light.is_some(),
                label: format!("{label} {} maker", maker.skill_name),
                host_ints: Vec::new(),
                seed: None,
                policies: Vec::new(),
                model_missile: false,
            }];
            let step_world = maker.speed_world_per_s / CLASSIC_HZ;
            let mut last_cell = world_cell(origin);
            let mut crossing: u32 = 0;
            let ticks = maker.range_frames.round().max(0.0) as u32;
            for tick in 1..=ticks {
                let d = step_world * tick as f32;
                let pos = [origin[0] + fwd[0] * d, origin[1], origin[2] + fwd[2] * d];
                let cell = world_cell(pos);
                if cell != last_cell {
                    last_cell = cell;
                    let delay_s = tick as f32 / CLASSIC_HZ;
                    let emit_light = wave.light.is_some() && crossing % WAKE_WAVE_LIGHT_STRIDE == 0;
                    crossing += 1;
                    for (side, dir) in [("L", perp), ("R", [-perp[0], 0.0, -perp[2]])] {
                        units.push(EffectUnit {
                            missile: None,
                            program: wave.program.clone(),
                            anchor: pos,
                            delay_s,
                            life_s: wave_s,
                            offset: wave.offset,
                            track: None,
                            missile_frames: Some((wave.range_frames, CLASSIC_HZ)),
                            motion: scaled_motion(Arc::new(Straight { dir, speed: wave.speed_world_per_s, range_s: wave_s }), wave),
                            running_for_life: false,
                            hide_at_end: false,
                            light: emit_light,
                            label: format!("{label} {} wave {tick}{side}", wave.skill_name),
                            host_ints: Vec::new(),
                            seed: None,
                            policies: Vec::new(),
                            model_missile: false,
                        });
                    }
                }
            }
            units
        }
        TrapPlan::Inferno { flame, base_range, base_duration, cadence, synergy_skill } => {
            let (dx, dz) = (aim[0] - origin[0], aim[2] - origin[2]);
            let n = (dx * dx + dz * dz).sqrt();
            let dir = if n > 1e-6 { [dx / n, 0.0, dz / n] } else { [0.0, 0.0, 1.0] };
            let blvl = BLVL.lock().ok().and_then(|g| g.get(synergy_skill).copied()).map(i32::from).unwrap_or(0);
            let range_frames = (*base_range + blvl).max(1) as f32;
            let duration_ticks = (*base_duration + blvl).max(1);
            let step = (*cadence).max(1);
            let range_s = range_frames / CLASSIC_HZ;
            let mut units = Vec::new();
            let mut tick = 0;
            let mut burst_idx: u32 = 0;
            while tick < duration_ticks {
                units.push(EffectUnit {
                    missile: None,
                    program: flame.program.clone(),
                    anchor: origin,
                    delay_s: INFERNO_SENTRY_RELEASE_S + tick as f32 / CLASSIC_HZ,
                    life_s: range_s,
                    offset: flame.offset,
                    track: None,
                    missile_frames: Some((range_frames, CLASSIC_HZ)),
                    motion: scaled_motion(Arc::new(Straight { dir, speed: flame.speed_world_per_s, range_s }), flame),
                    running_for_life: false,
                    hide_at_end: false,
                    light: flame.light.is_some() && burst_idx % INFERNO_BURST_LIGHT_STRIDE == 0,
                    label: format!("{label} {} t{tick}", flame.skill_name),
                    host_ints: Vec::new(),
                    seed: None,
                    policies: Vec::new(),
                    model_missile: false,
                });
                tick += step;
                burst_idx += 1;
            }
            units
        }
        TrapPlan::CorpseExplosion { guts, blast } => {
            let guts_s = guts.range_frames / CLASSIC_HZ;
            let mut units = vec![EffectUnit {
                missile: None,
                program: guts.program.clone(),
                anchor: aim,
                delay_s: 0.0,
                life_s: guts_s,
                offset: guts.offset,
                track: None,
                missile_frames: Some((guts.range_frames, CLASSIC_HZ)),
                motion: scaled_motion(Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }), guts),
                running_for_life: false,
                hide_at_end: false,
                light: guts.light.is_some(),
                label: format!("{label} {}", guts.skill_name),
                host_ints: Vec::new(),
                seed: None,
                policies: Vec::new(),
                model_missile: false,
            }];
            if let Some(bp) = blast {
                let blast_s = (bp.range_frames / CLASSIC_HZ).max(0.45);
                units.push(EffectUnit {
                    missile: None,
                    program: bp.program.clone(),
                    anchor: aim,
                    delay_s: 0.0,
                    life_s: blast_s,
                    offset: bp.offset,
                    track: None,
                    missile_frames: Some((bp.range_frames, CLASSIC_HZ)),
                    motion: scaled_motion(Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }), bp),
                    running_for_life: false,
                    hide_at_end: false,
                    light: bp.light.is_some(),
                    label: format!("{label} {} blast", guts.skill_name),
                    host_ints: Vec::new(),
                    seed: None,
                    policies: Vec::new(),
                    model_missile: false,
                });
            }
            units
        }
        TrapPlan::MageBolts(bolts) => {
            let b = &bolts[0];
            let dir = {
                let (dx, dz) = (aim[0] - origin[0], aim[2] - origin[2]);
                let len = dx.hypot(dz);
                if len > 1e-4 { [dx / len, 0.0, dz / len] } else { [0.0, 0.0, 1.0] }
            };
            let range_s = b.range_frames / CLASSIC_HZ;
            vec![EffectUnit {
                missile: None,
                program: b.program.clone(),
                anchor: origin,
                delay_s: 0.0,
                life_s: range_s,
                offset: b.offset,
                track: None,
                missile_frames: Some((b.range_frames, CLASSIC_HZ)),
                motion: scaled_motion(Arc::new(Straight { dir, speed: b.speed_world_per_s, range_s }), b),
                running_for_life: false,
                hide_at_end: false,
                light: b.light.is_some(),
                label: format!("{label} {}", b.missile),
                host_ints: Vec::new(),
                seed: None,
                policies: Vec::new(),
                model_missile: false,
            }]
        }
    }
}

/// Element index (`0=pos, 1=cld, 2=fir, 3=lht`) of a connected `necromage` external unit from its `0xAC` parts.
fn necromage_element(id: u32) -> usize {
    crate::map_external_units::with_external_units(|s| {
        s.iter()
            .filter_map(|(k, u)| crate::world_frame::server_unit(k).filter(|(sid, _)| *sid == id).map(|(_, g)| (g, u)))
            .max_by_key(|(g, _)| *g)
            .and_then(|(_, u)| u.parts.as_ref())
            .and_then(|p| p.code("special4").or_else(|| p.code("special5")))
            .map(|c| match c {
                "pos" => 0,
                "cld" => 1,
                "fir" => 2,
                "lht" => 3,
                _ => 2,
            })
            .unwrap_or(2)
    })
}

/// Resolve a trap cast's world aim position from the live target position, the packet's `aim_delta_xz`,
/// or (for directional trap projectiles, never corpse-targeted Death Sentry CE) the trap's current facing.
fn resolve_trap_aim(
    skill: u32,
    origin: [f32; 3],
    facing: Option<f32>,
    target_pos: Option<[f32; 3]>,
    aim_delta_xz: Option<[f32; 2]>,
) -> Option<[f32; 3]> {
    target_pos
        .or_else(|| aim_delta_xz.map(|d| [origin[0] + d[0], origin[1], origin[2] + d[1]]))
        .or_else(|| {
            (skill != MON_DEATH_SENTRY)
                .then_some(facing)
                .flatten()
                .map(|f| [origin[0] + f.cos() * 12.0, origin[1], origin[2] + f.sin() * 12.0])
        })
}

/// The position of a server id (latest generation).
fn server_pos(id: u32) -> Option<[f32; 3]> {
    server_pose(id).map(|(pos, _)| pos)
}

/// [`server_pos`] of a unit that is still alive.
fn live_server_pos(id: u32) -> Option<[f32; 3]> {
    use crate::map_units::UnitMode;
    crate::map_external_units::with_external_units(|s| {
        s.iter()
            .filter_map(|(k, u)| crate::world_frame::server_unit(k).filter(|(sid, _)| *sid == id).map(|(_, g)| (g, u)))
            .max_by_key(|(g, _)| *g)
            .filter(|(_, u)| u.life > 0.0 && !matches!(u.mode, UnitMode::Death | UnitMode::Dead))
            .map(|(_, u)| u.pos)
    })
}

fn line(skill: u32, text: impl FnOnce() -> String) {
    let mut g = LINES.lock().unwrap_or_else(|e| e.into_inner());
    let (total, per) = &mut *g;
    let n = per.entry(skill).or_default();
    *n += 1;
    if *total < 60 && (*n <= 3 || n.is_power_of_two()) {
        *total += 1;
        println!("906 trap {}", text());
    }
}

/// The queued trap casts and monster projectiles start their program units (`CastFx::equipment_fx`).
pub fn trap_frame(s: &mut super::super::ParticleStreamer, root_path: &std::path::Path) {
    let legacy = root_path.join(crate::map_particles::cast::EXTRACTED);
    let read = |rel: &str| d2r_assets::gamefiles::read_under(&legacy, rel).map_err(|e| format!("{rel}: {e}"));
    { let _h = d2r_assets::hitch::span("monster shots"); monster_projectiles_frame(s, root_path, &read); }
    let _h = d2r_assets::hitch::span("death effects and traps");
    super::andariel::frame(s, root_path, &read); // Andariel death control units
    super::boss_deaths::frame(s, root_path, &read); // Boss death control units
    super::suicide::frame(s, root_path, &read); // Suicide minion explosion units
    let casts: Vec<TrapCast> = std::mem::take(&mut *QUEUE.lock().unwrap_or_else(|e| e.into_inner()));
    if casts.is_empty() || !on() {
        return;
    }
    for c in casts {
        let plan = {
            let mut g = PLANS.lock().unwrap_or_else(|e| e.into_inner());
            g.entry((c.skill, c.level))
                .or_insert_with(|| {
                    let p = trap_plan(&read, c.skill, c.level).map(Arc::new);
                    match &p {
                        Ok(p) => match &**p {
                            TrapPlan::Charged { chain, unresolved, .. } => println!("906 trap skill {} level {}: {} x{} {} lifetime {} ticks ({unresolved}); {TRAP_POLICY}", c.skill, c.level, chain.missile, chain.count, chain.program, chain.lifetime_ticks),
                            TrapPlan::Bolt(b) => println!("906 trap skill {} level {}: {} -> {} Range {} frames, {} world/s; {TRAP_POLICY}", c.skill, c.level, b.missile, b.program, b.range_frames, b.speed_world_per_s),
                            TrapPlan::Wake { maker, wave } => println!("906 trap skill {} level {}: {} ({} frames) + {} ({} frames) -> {}; {TRAP_POLICY}", c.skill, c.level, maker.missile, maker.range_frames, wave.missile, wave.range_frames, maker.program),
                            TrapPlan::Inferno { flame, base_range, base_duration, cadence, .. } => println!("906 trap skill {} level {}: {} -> {} base range {} duration {} cadence {}; {TRAP_POLICY}", c.skill, c.level, flame.missile, flame.program, base_range, base_duration, cadence),
                            TrapPlan::CorpseExplosion { guts, blast } => println!("906 trap skill {} level {}: {} -> {} Range {} frames (blast {:?}); {TRAP_POLICY}", c.skill, c.level, guts.missile, guts.program, guts.range_frames, blast.as_ref().map(|b| &b.program)),
                            TrapPlan::MageBolts(bolts) => println!("906 trap skill {} level {}: necromage1..4 -> {}..{}; {TRAP_POLICY}", c.skill, c.level, bolts[0].program, bolts[3].program),
                        },
                        Err(e) => println!("906 trap skill {} level {} WITHHELD ({e})", c.skill, c.level),
                    }
                    p
                })
                .clone()
        };
        let Ok(plan) = plan else { continue };
        let Some((origin, facing)) = server_pose(c.trap) else {
            line(c.skill, || format!("skill {} of trap {} not drawn: no external unit", c.skill, c.trap));
            continue;
        };
        let aim = resolve_trap_aim(c.skill, origin, facing, c.target.and_then(server_pos), c.aim_delta_xz);
        let Some(aim) = aim else {
            line(c.skill, || format!("skill {} of trap {} not drawn: target {:?} has no position", c.skill, c.trap, c.target));
            continue;
        };
        let label = format!("trap {}", c.trap);
        let units = match &*plan {
            TrapPlan::MageBolts(bolts) => {
                let b = &bolts[necromage_element(c.trap).min(3)];
                let dir = {
                    let (dx, dz) = (aim[0] - origin[0], aim[2] - origin[2]);
                    let len = dx.hypot(dz);
                    if len > 1e-4 { [dx / len, 0.0, dz / len] } else { [0.0, 0.0, 1.0] }
                };
                let range_s = b.range_frames / CLASSIC_HZ;
                super::push_life(super::LifeEvent {
                    skill: NECROMAGE_MISSILE,
                    missile: b.missile.clone(),
                    world: origin,
                    life_s: range_s,
                    after_cast_s: 0.0,
                    program: b.program.clone(),
                    live_end: false,
                });
                vec![EffectUnit {
                    missile: None,
                    program: b.program.clone(),
                    anchor: origin,
                    delay_s: 0.0,
                    life_s: range_s,
                    offset: b.offset,
                    track: None,
                    missile_frames: Some((b.range_frames, CLASSIC_HZ)),
                    motion: scaled_motion(Arc::new(Straight { dir, speed: b.speed_world_per_s, range_s }), b),
                    running_for_life: false,
                    hide_at_end: false,
                    light: b.light.is_some(),
                    label: format!("{label} {}", b.missile),
                    host_ints: Vec::new(),
                    seed: None,
                    policies: Vec::new(),
                    model_missile: false,
                }]
            }
            _ => {
                // emit authentic 3D `LifeEvent` / `HitEvent` audio for ALL Assassin trap attacks
                // (Charged Bolt Sentry 306, Wake of Fire, Wake of Inferno 311, Death Sentry CE 312, Lightning Sentry 313).
                match &*plan {
                    TrapPlan::Charged { chain, .. } => {
                        super::push_life(super::LifeEvent {
                            skill: c.skill,
                            missile: chain.missile.clone(),
                            world: origin,
                            life_s: (chain.lifetime_ticks as f32 / CLASSIC_HZ).max(0.1),
                            after_cast_s: 0.0,
                            program: chain.program.clone(),
                            live_end: false,
                        });
                    }
                    TrapPlan::Bolt(b) => {
                        super::push_life(super::LifeEvent {
                            skill: c.skill,
                            missile: b.missile.clone(),
                            world: origin,
                            life_s: (b.range_frames / CLASSIC_HZ).max(0.1),
                            after_cast_s: 0.0,
                            program: b.program.clone(),
                            live_end: false,
                        });
                    }
                    TrapPlan::Wake { maker, .. } => {
                        super::push_life(super::LifeEvent {
                            skill: c.skill,
                            missile: maker.missile.clone(),
                            world: origin,
                            life_s: (maker.range_frames / CLASSIC_HZ).max(0.2),
                            after_cast_s: 0.0,
                            program: maker.program.clone(),
                            live_end: false,
                        });
                    }
                    TrapPlan::Inferno { flame, base_range, base_duration, synergy_skill, .. } => {
                        let blvl = BLVL.lock().ok().and_then(|g| g.get(synergy_skill).copied()).map(i32::from).unwrap_or(0);
                        let life_s = ((*base_duration + *base_range + 2 * blvl).max(1) as f32 / CLASSIC_HZ).max(0.2);
                        super::push_life(super::LifeEvent {
                            skill: c.skill,
                            missile: flame.missile.clone(),
                            world: origin,
                            life_s,
                            after_cast_s: INFERNO_SENTRY_RELEASE_S,
                            program: flame.program.clone(),
                            live_end: false,
                        });
                    }
                    TrapPlan::CorpseExplosion { guts, blast } => {
                        // Death Sentry 312: `explodingarrowexp` (`explosion_medium_1`) + `skills.txt` 312 `prgsound` (`necromancer_corpseexp_1`).
                        let blast_prog = blast.as_ref().map_or_else(|| guts.program.clone(), |b| b.program.clone());
                        super::push_life(super::LifeEvent {
                            skill: c.skill,
                            missile: "explodingarrowexp".into(),
                            world: aim,
                            life_s: (guts.range_frames / CLASSIC_HZ).max(0.2),
                            after_cast_s: 0.0,
                            program: blast_prog,
                            live_end: false,
                        });
                        super::push_hit(super::HitEvent {
                            skill: guts.skill_name.clone(),
                            missile: guts.missile.clone(),
                            after_cast_s: 0.0,
                            world: aim,
                            hit_sound: Some("necromancer_corpseexp_1".into()),
                            wall: false,
                        });
                    }
                    TrapPlan::MageBolts(_) => {}
                }
                trap_units(&plan, origin, aim, &label)
            }
        };
        let n = units.len();
        let mut started = 0;
        for unit in units {
            match super::super::cast::CastFx::equipment_fx(root_path, &s.catalogue, unit) {
                Ok(fx) => {
                    s.casts.push(fx);
                    started += 1;
                }
                Err(e) => line(c.skill, || format!("skill {} unit not started: {e}", c.skill)),
            }
        }
        line(c.skill, || format!("skill {} level {} trap {} at ({:.1}, {:.1}) -> ({:.1}, {:.1}): {started}/{n} units", c.skill, c.level, c.trap, origin[0], origin[2], aim[0], aim[2]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The installed game files (`D2R_GAME_FILES`).
    fn read_game(rel: &str) -> Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
    }

    fn check_cast_table_lifetime(fail: bool) {
        use crate::map_particles::cast::{EXTRACTED, preload_probe};
        use std::path::PathBuf;
        assert!(on());
        assert!(MONSTER_TABLES.lock().unwrap().is_none(), "requires a fresh process");
        let _ = d2r_assets::gamefiles::require();
        let root = PathBuf::from(std::env::var_os("D2R_ROOT").expect("D2R_ROOT"));
        let retained = preload_probe::build(&root, fail);
        let prepared = MONSTER_TABLES.lock().unwrap().clone();
        if !fail {
            assert!(matches!(&prepared, Some(Ok(_))), "successful preload missing");
        }
        let count = std::cell::Cell::new(0usize);
        let legacy = root.join(EXTRACTED);
        let tables = monster_tables(&|rel| {
            assert!(fail, "successful preload reread {rel}");
            if rel == "data/global/excel/monstats.txt" {
                count.set(count.get() + 1);
            }
            d2r_assets::gamefiles::read_under(&legacy, rel).map_err(|e| format!("{rel}: {e}"))
        }).expect("first demand after cast setup must recover");
        if fail {
            assert!(prepared.is_none(), "speculative failure occupied the slot");
            assert_eq!(count.get(), 1);
        } else {
            assert!(Arc::ptr_eq(&prepared.unwrap().unwrap(), &tables));
        }
        assert!(!tables.monstats.is_empty() && !tables.skills.is_empty());
        let row = retained.rows.iter().find(|r| !retained.get(r, "Missile").is_empty()).unwrap();
        let name = retained.get(row, "Missile").to_ascii_lowercase();
        assert!(tables.missiles.contains_key(&name));
        let cached = monster_tables(&|_| panic!("second demand reread")).unwrap();
        assert!(Arc::ptr_eq(&tables, &cached));
    }

    #[test]
    #[ignore = "installed cast setup, fresh process"]
    fn failed_cast_preload_recovers_after_shared_tables_retire() {
        check_cast_table_lifetime(true);
    }

    #[test]
    #[ignore = "installed cast setup, fresh process"]
    fn successful_cast_preload_survives_shared_table_retirement() {
        check_cast_table_lifetime(false);
    }

    #[test]
    fn monster_pack_missiles_excludes_dummy_and_includes_bosses() {
        assert!(!MONSTER_PACK_MISSILES.contains(&"mummy1"), "mummy1 is a 0-layer dummy");
        for want in [
            "willowisplightningbolt",
            "baal nova",
            "baal inferno",
            "baal cold maker",
            "baal cold trail",
            "diablight",
            "diabfire",
            "diabwall",
            "mephfrostnova",
            "undeadmissile2",
            "undeadmissile3",
            "undeadmissile4",
            "megademoninferno",
        ] {
            assert!(MONSTER_PACK_MISSILES.contains(&want), "missing {want}");
        }
    }

    #[test]
    fn a_shot_stops_at_a_wall_but_not_at_unknown_ground() {
        let row = d2r_game::missile_collision::MissileRow { vel: 20, max_vel: 20, range: 10, collide_type: 3, collide_kill: true, size: 1, ..Default::default() };
        let end = |flags: u16, known: u8| {
            let (w, h) = (64u32, 16u32);
            let mut grid = d2r_game::walkability::CollisionGrid { width: w, height: h, flags: vec![0; (w * h) as usize], known: vec![1; (w * h) as usize], sha256: String::new() };
            for y in 0..h {
                let at = (y * w + 20) as usize;
                (grid.flags[at], grid.known[at]) = (flags, known);
            }
            wall_end(&grid, row.clone(), [11.0, 0.0, 11.0], [1.0, 0.0, 0.0], 1.2)
        };
        let wall = end(0x4, 1);
        assert!((0.56..=0.68).contains(&wall), "29 units away at 46.9 units/s: {wall}");
        assert_eq!(end(0, 1), 1.2, "open ground: the whole life, not the row's shorter range");
        assert_eq!(end(0, 0), 1.2, "ground the plan does not know");
    }

    #[test]
    fn only_straight_motions_have_a_course() {
        let dir = [1.0, 0.0, 0.0];
        assert_eq!(straight_course(&Straight { dir, speed: 30.0, range_s: 2.0 }, 2.0), Some((dir, 30.0)));
        assert_eq!(straight_course(&Fixed { dir }, 2.0), None);
    }

    #[test]
    fn sentry_range_formula() {
        assert_eq!(range_at("10 +  (lvl *  2)", 3), Some(16));
        assert_eq!(range_at("98", 7), Some(98));
        assert_eq!(range_at("lvl*2", 1), None);
    }

    #[test]
    #[ignore = "needs the installed tables (D2R_GAME_FILES)"]
    fn installed_trap_plans() {
        let read = |rel: &str| read_game(rel);
        for (skill, level) in [(281u32, 3u8), (306, 3), (306, 20), (311, 3), (312, 3), (313, 3), (324, 3), (338, 3), (256, 3)] {
            match trap_plan(&read, skill, level) {
                Ok(p @ TrapPlan::Charged { .. }) => {
                    let TrapPlan::Charged { chain, plan, unresolved, calc1, .. } = &p else { unreachable!() };
                    println!("TRAP {skill} L{level}: charged {} x{} vel {} life {} program {} ({unresolved})", chain.missile, chain.count, chain.vel, chain.lifetime_ticks, plan.program);
                    assert_eq!(chain.missile, "sentrychargedbolt");
                    assert_eq!(chain.count, 5);
                    let rows: Vec<_> = tsv_rows(&read(SKILLS_TXT).unwrap()).iter().cloned().collect();
                    // Retail level 3: Shock Field (256) hard rank 3, Param6 3 -> +1 = 6 bolts.
                    assert_eq!(blvl_term(calc1, &rows, |id| (id == 256).then_some(3)), Ok(1));
                    // Preset hard rank 20 -> +6 = 11 bolts.
                    assert_eq!(blvl_term(calc1, &rows, |id| (id == 256).then_some(20)), Ok(6));
                    assert!(blvl_term(calc1, &rows, |_| None).is_err());
                    set_local_blvl(256, Some(3));
                    assert_eq!(trap_units(&p, [10.0, 0.0, 10.0], [30.0, 0.0, 10.0], "t").len(), 6);
                    set_local_blvl(256, Some(20));
                    assert_eq!(trap_units(&p, [10.0, 0.0, 10.0], [30.0, 0.0, 10.0], "t").len(), 11);
                    set_local_blvl(256, None);
                }
                Ok(TrapPlan::Bolt(b)) => {
                    println!("TRAP {skill} L{level}: bolt {} range {} speed {} program {}", b.missile, b.range_frames, b.speed_world_per_s, b.program);
                    assert!(matches!(skill, 313 | 324), "{skill}");
                    assert_eq!(b.range_frames, 10.0 + 2.0 * level as f32);
                    let u = trap_units(&TrapPlan::Bolt(b), [0.0; 3], [10.0, 0.0, 0.0], "t");
                    assert_eq!(u.len(), 1);
                }
                Ok(p @ TrapPlan::Wake { .. }) => {
                    let TrapPlan::Wake { maker, wave } = &p else { unreachable!() };
                    println!("TRAP {skill} L{level}: wake maker {} ({}f) + wave {} ({}f) -> {}", maker.missile, maker.range_frames, wave.missile, wave.range_frames, maker.program);
                    assert_eq!(skill, WAKE_OF_DESTRUCTION_SENTRY);
                    assert!(maker.program.ends_with("vfx_ground_fire_small_WD.particles"), "{}", maker.program);
                    assert_eq!(maker.range_frames, 25.0 + 2.0 * level as f32);
                    assert_eq!(wave.range_frames, 20.0);
                    let u = trap_units(&p, [0.0; 3], [20.0, 0.0, 0.0], "t");
                    assert!(u.len() >= 10 && u.len() % 2 == 1, "maker + symmetric L/R waves, got {}", u.len());
                    let lit = u.iter().filter(|unit| unit.light).count();
                    assert!(lit >= 3 && lit < u.len() / 2, "Wake of Fire wave lights must be strided (got {lit}/{})", u.len());
                }
                Ok(p @ TrapPlan::Inferno { .. }) => {
                    let TrapPlan::Inferno { flame, base_range, base_duration, cadence, synergy_skill } = &p else { unreachable!() };
                    println!("TRAP {skill} L{level}: inferno {} -> {} off {:?} base_r {} base_d {} cad {} syn {}", flame.missile, flame.program, flame.offset, base_range, base_duration, cadence, synergy_skill);
                    assert_eq!(skill, MON_INFERNO_SENTRY);
                    assert!(flame.program.ends_with("vfx_flamethrower.particles"), "{}", flame.program);
                    assert_eq!(flame.offset, [0.0, 5.0, 0.0]);
                    assert_eq!((*base_range, *base_duration, *cadence, *synergy_skill), (20, 15, 3, 262));
                    set_local_blvl(262, Some(3));
                    // Level 3 synergy: duration 18 ticks, cadence 3 -> ticks 0,3,6,9,12,15 = 6 bursts, starting at seq_infernosentry frame 9.
                    let u3 = trap_units(&p, [0.0; 3], [20.0, 0.0, 0.0], "t");
                    assert_eq!(u3.len(), 6);
                    assert!((u3[0].delay_s - INFERNO_SENTRY_RELEASE_S).abs() < 1e-5, "delay={}", u3[0].delay_s);
                    assert_eq!(u3.iter().filter(|unit| unit.light).count(), 3);
                    set_local_blvl(262, Some(20));
                    // Level 20 synergy: duration 35 ticks, cadence 3 -> 12 bursts.
                    assert_eq!(trap_units(&p, [0.0; 3], [20.0, 0.0, 0.0], "t").len(), 12);
                    set_local_blvl(262, None);
                }
                Ok(p @ TrapPlan::CorpseExplosion { .. }) => {
                    let TrapPlan::CorpseExplosion { guts, blast } = &p else { unreachable!() };
                    println!("TRAP {skill} L{level}: ce {} ({}f) -> {} + blast {:?}", guts.missile, guts.range_frames, guts.program, blast.as_ref().map(|b| &b.program));
                    assert_eq!(skill, MON_DEATH_SENTRY);
                    assert!(guts.program.ends_with("vfx_corpse_explosion.particles"), "{}", guts.program);
                    let blast_plan = blast.as_ref().expect("Death Sentry CE must resolve explodingarrowexp blast");
                    assert!(blast_plan.program.ends_with("vfx_exp_arrow_explode_corpse_explosion.particles"), "{}", blast_plan.program);
                    let u = trap_units(&p, [0.0; 3], [14.0, 0.0, 8.0], "t");
                    assert_eq!(u.len(), 2);
                    assert_eq!(u[0].anchor, [14.0, 0.0, 8.0]);
                    assert_eq!(u[1].anchor, [14.0, 0.0, 8.0]);
                }
                Ok(p @ TrapPlan::MageBolts(_)) => {
                    let TrapPlan::MageBolts(bolts) = &p else { unreachable!() };
                    println!("TRAP {skill} L{level}: mage bolts {:?}", bolts.iter().map(|b| (&b.missile, &b.program)).collect::<Vec<_>>());
                    assert_eq!(skill, NECROMAGE_MISSILE);
                    assert_eq!(bolts.len(), 4);
                    let u = trap_units(&p, [0.0; 3], [14.0, 0.0, 8.0], "t");
                    assert_eq!(u.len(), 1);
                }
                Err(e) => {
                    println!("TRAP {skill} L{level}: WITHHELD {e}");
                    assert!(!matches!(skill, 281 | 306 | 311 | 312 | 313 | 324 | 338), "{skill}: {e}");
                }
            }
        }
        let packed = pack_plans(&read);
        assert!(packed.len() >= 10, "expected >= 10 packed plans, got {}", packed.len());
        assert!(packed.iter().all(|(_, r)| r.is_ok()), "{packed:?}");
    }

    /// verify CASC missile & srvdofunc parity for Act Bosses & iconic monsters (`DiabWall 197` srvdofunc 102,
    /// `Baal Teleport 329` / `Baal Clone Teleport 331` srvdofunc 98, `PrimePoisonNova 192` srvdofunc 99, `Mephisto
    /// Blizzard 59`, `NihlathakCorpseExplosion 351` srvdofunc 55, `Horror Arctic Blast 323`, `MonCurseCast 212`
    /// srvdofunc 112, Sand Maggot `goospit1..5`, and Gloam `willowisp1` `MissC = willowisplightningbolt`).
    #[test]
    fn boss_monster_special_attacks() {
        let game = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let game = Mutex::new(game);
        let read = |p: &str| game.lock().unwrap().read_raw(p).map_err(|e| format!("{p}: {}", e.0));
        let tables = MonsterTables::load(&read).expect("MonsterTables");
        assert_eq!(tables.skills.get(&197).map(|s| s.srvdofunc), Some(102), "DiabWall srvdofunc");
        assert_eq!(tables.skills.get(&329).map(|s| s.srvdofunc), Some(98), "Baal Teleport srvdofunc");
        assert_eq!(tables.skills.get(&331).map(|s| s.srvdofunc), Some(98), "Baal Clone Teleport srvdofunc");
        assert_eq!(tables.skills.get(&192).map(|s| s.srvdofunc), Some(99), "PrimePoisonNova srvdofunc");
        assert_eq!(tables.skills.get(&351).map(|s| s.srvdofunc), Some(55), "NihlathakCorpseExplosion srvdofunc");
        assert_eq!(tables.skills.get(&212).map(|s| s.srvdofunc), Some(112), "MonCurseCast srvdofunc");
        assert_eq!(
            tables.monstats.get("willowisp1").and_then(|m| m.miss_c.as_deref()),
            Some("willowisplightningbolt"),
            "Gloam MissC"
        );
        for missile in [
            "diabwall", "baalteleport", "baalclonedeath", "primepoisoncloud",
            "blizzard1", "curseeffectred", "corpseexplosion",
            "frozenhorror arcticblast1", "goospit1", "goospit2", "willowisplightningbolt",
        ] {
            let resolved = resolve_monster_missile(&read, &tables, missile, "");
            assert!(
                matches!(resolved, Some(MonsterMissileSpec::Particle(_))),
                "expected CASC particle plan for {missile}, got {resolved:?}"
            );
        }
    }

    /// A monster missile that is a plain model is registered for drawing when it is resolved.
    #[test]
    fn a_monster_model_missile_is_registered() {
        let read = |p: &str| -> Result<Vec<u8>, String> {
            let text = match p {
                "data/global/excel/monstats.txt" => "Id\tBaseId\n",
                "data/global/excel/skills.txt" => "skill\t*Id\n",
                "data/global/excel/missiles.txt" => "Missile\t*ID\tVel\tRange\ntestjavelin\t0\t24\t40\n",
                MISSILES_JSON => r#"{"testjavelin":"m"}"#,
                "data/hd/missiles/m.json" => r#"{"entities":[{"components":[{"type":"ModelDefinitionComponent","filename":"m.model"}]}]}"#,
                "m.model" => "",
                _ => return Err(format!("{p} missing")),
            };
            Ok(text.as_bytes().to_vec())
        };
        let tables = MonsterTables::load(&read).unwrap();
        assert!(matches!(resolve_monster_missile(&read, &tables, "testjavelin", ""), Some(MonsterMissileSpec::Model { .. })));
        assert!(super::super::modelmissile::is_registered("testjavelin"), "the scene can draw the launched model");
    }

    /// A monster missile flies at its missiles.txt velocity with the classic 75 % scale applied once, as a particle
    /// program and as a model; a model row without a velocity keeps the 0.75 subtile fallback.
    #[test]
    fn monster_missile_speed_scales_velocity_once() {
        let read = |p: &str| -> Result<Vec<u8>, String> {
            let text = match p {
                "data/global/excel/monstats.txt" => "Id\tBaseId\n",
                "data/global/excel/skills.txt" => "skill\t*Id\n",
                "data/global/excel/missiles.txt" => "Missile\t*ID\tVel\tRange\nspeedtestmodel\t0\t24\t40\nspeedtestparticle\t1\t24\t40\nspeedteststill\t2\t0\t40\n",
                MISSILES_JSON => r#"{"speedtestmodel":"m","speedtestparticle":"p","speedteststill":"m"}"#,
                "data/hd/missiles/m.json" => r#"{"entities":[{"components":[{"type":"ModelDefinitionComponent","filename":"m.model"}]}]}"#,
                "data/hd/missiles/p.json" => r#"{"dependencies":{"particles":[{"path":"p.particles"}]},"entities":[{"components":[{"type":"VfxDefinitionComponent","filename":"p.particles"}]}]}"#,
                "m.model" => "",
                _ => return Err(format!("{p} missing")),
            };
            Ok(text.as_bytes().to_vec())
        };
        let tables = MonsterTables::load(&read).unwrap();
        let read = |p: &str| if p.ends_with(".txt") || p == MISSILES_JSON { Err(format!("{p} read again for a shot")) } else { read(p) };
        let speed = |missile: &str| match resolve_monster_missile(&read, &tables, missile, "").unwrap() {
            MonsterMissileSpec::Particle(p) => ("particle", p.speed_world_per_s),
            MonsterMissileSpec::Model { speed_world_per_s, .. } => ("model", speed_world_per_s),
        };
        // Vel 24: 1.125 subtiles a frame, 2 world units a subtile, 25 frames a second.
        assert_eq!(speed("speedtestmodel"), ("model", 56.25));
        assert_eq!(speed("speedtestparticle"), ("particle", 56.25));
        assert_eq!(speed("speedteststill"), ("model", 37.5));
        assert!(super::super::modelmissile::is_registered("speedtestmodel"), "the scene can draw the launched model");
    }

    /// druid-skills3 (user verdict 2026-12-11, Spirit of Barbs video: "it should only be one fireball"): Imp Fire
    /// Missile (299) is srvdofunc 132, one missile per cast (D2MOO `SKILLS_SrvDo132_ImpFireMissile`), chained by the
    /// caster's monster chain index; it is not an Inferno stream.
    #[test]
    fn imp_fire_missile_is_one_chained_missile() {
        let game = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let game = Mutex::new(game);
        let read = |p: &str| game.lock().unwrap().read_raw(p).map_err(|e| format!("{p}: {}", e.0));
        let tables = MonsterTables::load(&read).expect("MonsterTables");
        let sk = tables.skills.get(&299).expect("skill 299");
        assert_eq!(sk.srvdofunc, 132, "Imp Fire Missile");
        assert_eq!(sk.srvmissilea.as_deref(), Some("impmiss21"));
        let chain: Vec<(String, i32, String)> = ["imp1", "imp2", "imp3", "imp4", "imp5"]
            .iter()
            .map(|m| {
                let o = tables.monstats.get(*m).map_or(-1, |r| r.chain_offset);
                (m.to_string(), o, tables.chained_missile("impmiss21", o))
            })
            .collect();
        println!("IMPFIRE chain {chain:?}");
        for (i, (_, _, missile)) in chain.iter().enumerate() {
            assert_eq!(missile, &format!("impmiss2{}", i + 1));
        }
        let resolved = resolve_monster_missile(&read, &tables, "impmiss21", "Imp Fire Missile");
        assert!(matches!(resolved, Some(MonsterMissileSpec::Particle(_))), "impmiss21: {resolved:?}");
    }

    /// Priority 1 & 2 CASC parity sweep across ALL Act Bosses, Vampires, Archers, Oblivion Knights,
    /// and Farming Superuniques (`andarielspray`, `andypoisonbolt`, Mephisto, Diablo, Baal, `vampirefireball`,
    /// `firehead`, `coldarrow`, `undeadmissile1..4`, `vampirefirewall`, `curseweaken`, `glacialspike`,
    /// `frostnova`, `fireball`, `baalcorpseexplodeexpl`, `baal taunt poison`) + BE5.andariel-spray-trails
    /// local `-Z` comet-trail orientation verification.
    #[test]
    fn boss_monster_superunique_and_andariel_spray_parity() {
        let game = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let game = Mutex::new(game);
        let read = |p: &str| game.lock().unwrap().read_raw(p).map_err(|e| format!("{p}: {}", e.0));
        let tables = MonsterTables::load(&read).expect("MonsterTables");

        // Verify srvdofunc parity for Priority 1 & 2 boss/superunique skills.
        assert_eq!(tables.skills.get(&164).map(|s| s.srvdofunc), Some(88), "AndrialSpray");
        assert_eq!(tables.skills.get(&170).map(|s| s.srvdofunc), Some(24), "VampireFirewall");
        assert_eq!(tables.skills.get(&188).map(|s| s.srvdofunc), Some(24), "PrimeFirewall");
        assert_eq!(tables.skills.get(&321).map(|s| s.srvdofunc), Some(24), "CountessFirewall");
        assert_eq!(tables.skills.get(&186).map(|s| s.srvdofunc), Some(17), "PrimeBolt");
        assert_eq!(tables.skills.get(&192).map(|s| s.srvdofunc), Some(99), "PrimePoisonNova");
        assert_eq!(tables.skills.get(&316).map(|s| s.srvdofunc), Some(22), "Baal Nova");
        assert_eq!(tables.skills.get(&317).map(|s| s.srvdofunc), Some(95), "Baal Inferno");
        assert_eq!(tables.skills.get(&318).map(|s| s.srvdofunc), Some(139), "Baal Cold Missiles");
        assert_eq!(tables.skills.get(&285).map(|s| s.srvdofunc), Some(141), "Baal Corpse Explode");
        assert_eq!(tables.skills.get(&335).map(|s| s.srvdofunc), Some(148), "DoomKnightMissile");

        // Verify EVERY boss, iconic monster, and superunique missile resolves cleanly to a CASC particle plan.
        let required = [
            "andarielspray", "andypoisonbolt",
            "monsterlight", "chargedstrikebolt", "primepoisoncloud", "mephisto", "mephfrostnova", "blizzard1",
            "diablight", "diabfire", "diabwall", "vampirefirewall",
            "baal nova", "baal inferno", "baal cold maker", "baalclonedeath", "baalcorpseexplodeexpl", "baal taunt poison",
            "vampirefireball", "firehead", "coldarrow",
            "undeadmissile1", "undeadmissile2", "undeadmissile3", "undeadmissile4",
            "curseeffectred", "cursedecrepify", "curseweaken",
            "corpseexplosion", "frozenhorror arcticblast1",
            "glacialspike", "frostnova", "fireball",
            "healing vortex", "imp teleport", "shout",
        ];
        for missile in required {
            let resolved = resolve_monster_missile(&read, &tables, missile, "");
            assert!(
                matches!(resolved, Some(MonsterMissileSpec::Particle(_))),
                "ord28/ord32: expected CASC particle plan for {missile}, got {resolved:?}"
            );
        }
        // verify Summoner is wired in EXTERNAL_CLIP_KINDS and its CASC cast timeline SpawnVFX loads.
        assert!(
            super::super::monfx::EXTERNAL_CLIP_KINDS.iter().any(|&(m, h)| m == "summoner" && h == "summoner"),
            "ord32: summoner must be in EXTERNAL_CLIP_KINDS"
        );
        let sum_tl: Value = json_of(&read, &super::super::monfx::timelines_path("summoner")).expect("summoner timelines");
        let (sum_clips, _) = super::super::monfx::kind_clips(&sum_tl);
        assert!(
            sum_clips.values().flat_map(|(evs, _)| evs).any(|e| e.program.contains("FX_Summoner_Cast_FX")),
            "ord32: summoner cast SpawnVFX must resolve: {sum_clips:?}"
        );

        // BE5.andariel-spray-trails: verify `andariel_spell.particles` (`andarielspray`) runs with `native_axes: true`
        // (local `-Z` orientation via `scene.orientation_f_norm_float3`, never `+Z` fallback) across 4 headings.
        let MonsterMissileSpec::Particle(spray_plan) = resolve_monster_missile(&read, &tables, "andarielspray", "AndrialSpray").unwrap() else {
            panic!("andarielspray particle plan");
        };
        let raw = read(&spray_plan.program).expect("andariel_spell.particles");
        let program = Arc::new(d2r_particles::pvm::EffectProgram::bind(&raw).expect("bind andariel_spell.particles"));
        for dir in [[1.0f32, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]] {
            let cfg = d2r_particles::pvm::runtime::InstanceConfig {
                seed: d2r_particles::pvm::runtime::SeedPolicy::Native { root_word: 7 },
                slot_rule: d2r_particles::pvm::runtime::SlotRule::Native,
                missile_frames: Some((spray_plan.range_frames, CLASSIC_HZ)),
                native_axes: true,
                ..Default::default()
            };
            let mut inst = crate::map_particles::cast::new_instance(program.clone(), cfg).expect("instance");
            let q = crate::map_particles::diablo::heading_quat(dir);
            let mut total_live = 0usize;
            for step in 0..8 {
                let t = step as f32 / 60.0;
                let pos = [dir[0] * spray_plan.speed_world_per_s * t, 0.0, dir[2] * spray_plan.speed_world_per_s * t];
                inst.set_owner_pose(pos, q);
                inst.tick_frame(1.0 / 60.0).expect("tick");
                total_live += (0..inst.pools.len()).map(|l| inst.alive(l)).sum::<usize>();
            }
            assert!(total_live > 0, "andariel_spell.particles produced live particles for dir {dir:?}");
        }
    }

    #[test]
    fn resolve_trap_aim_falls_back_to_facing_except_death_sentry_ce() {
        let origin = [100.0, 1.5, 200.0];
        // Explicit target position always wins.
        assert_eq!(
            resolve_trap_aim(WAKE_OF_DESTRUCTION_SENTRY, origin, Some(0.0), Some([110.0, 1.5, 204.0]), Some([4.0, 2.0])),
            Some([110.0, 1.5, 204.0])
        );
        // Aim delta is used when the target unit has no external position.
        assert_eq!(
            resolve_trap_aim(SENTRY_LIGHTNING, origin, Some(0.0), None, Some([6.0, -4.0])),
            Some([106.0, 1.5, 196.0])
        );
        // Directional trap skills fall back to trap facing when neither target nor delta is available.
        for skill in [WAKE_OF_DESTRUCTION_SENTRY, BOLT_SENTRY, MON_INFERNO_SENTRY, SENTRY_LIGHTNING, DEATH_SENTRY_LIGHTNING] {
            let aim = resolve_trap_aim(skill, origin, Some(0.0), None, None).expect("facing fallback");
            assert!((aim[0] - 112.0).abs() < 1e-4 && (aim[2] - 200.0).abs() < 1e-4, "skill {skill}: {aim:?}");
        }
        // Corpse-targeted Death Sentry CE never falls back to facing without a corpse position.
        assert_eq!(resolve_trap_aim(MON_DEATH_SENTRY, origin, Some(0.0), None, None), None);
    }

    #[test]
    fn iron_wolf_inferno_shaman_fire_and_quill_rat_spike_timing_and_missiles() {
        let game = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let game = Mutex::new(game);
        let read = |p: &str| game.lock().unwrap().read_raw(p).map_err(|e| format!("{p}: {}", e.0));
        let tables = MonsterTables::load(&read).expect("MonsterTables");

        // Iron Wolf (act3hire) Inferno 41: SC cast action frame (IWSC1HS = 7), calc2 = 20 ticks, calc1 = ln12/2.
        assert_eq!(tables.action_ticks("act3hire", "SC"), Some(7));
        let inferno = tables.skills.get(&super::super::inferno::INFERNO).expect("skill 41 Inferno");
        assert_eq!(inferno.srvdofunc, 19);
        assert_eq!(inferno.calc2, Some(20));
        assert_eq!(super::super::inferno::inferno_range(1, inferno.param1, inferno.param2), 17);
        assert_eq!(super::super::inferno::inferno_range(6, inferno.param1, inferno.param2), 25);
        assert!(matches!(
            resolve_monster_missile(&read, &tables, "infernoflame1", "Inferno"),
            Some(MonsterMissileSpec::Particle(ref p)) if p.program.ends_with("vfx_flamethrower.particles")
        ));

        // Fallen Shaman (fallenshaman1..5): seq_shamanresurrect A2 action frame (FSA2HTH = 12), chained shafire1..5.
        assert_eq!(tables.action_ticks("fallenshaman1", "A2"), Some(12));
        for n in 1..=5 {
            let mon = format!("fallenshaman{n}");
            let offset = tables.monstats.get(&mon).expect(&mon).chain_offset;
            let missile = tables.chained_missile("shafire1", offset);
            assert_eq!(missile, format!("shafire{n}"));
            assert!(matches!(
                resolve_monster_missile(&read, &tables, &missile, "ShamanFire"),
                Some(MonsterMissileSpec::Particle(ref p)) if p.program.ends_with("vfx_shaman_fireball_trail.particles")
            ));
        }

        // Quill Rat (quillrat1..8): A2 action frame (SIA2HTH = 5), single MissA2 spike1..6.
        assert_eq!(tables.action_ticks("quillrat1", "A2"), Some(5));
        for (mon, want) in [
            ("quillrat1", "spike1"),
            ("quillrat2", "spike2"),
            ("quillrat3", "spike3"),
            ("quillrat4", "spike4"),
            ("quillrat5", "spike5"),
            ("quillrat6", "spike6"),
        ] {
            let miss = tables.monstats.get(mon).and_then(|r| r.miss_a2.as_deref());
            assert_eq!(miss, Some(want), "{mon} MissA2");
            assert!(matches!(
                resolve_monster_missile(&read, &tables, want, ""),
                Some(MonsterMissileSpec::Particle(ref p)) if p.program.ends_with("vfx_spikefiend_missile.particles")
            ));
        }
    }

    #[test]
    fn source_vfx_icase_and_trap_units_propagate_scale() {
        let map = serde_json::json!({ "wake of destruction": "ground_fire_small" });
        let entity_json = serde_json::json!({
            "entities": [
                {
                    "name": "default_fire",
                    "components": [
                        { "type": "VfxDefinitionComponent", "filename": "data/hd/vfx/default.particles" },
                        { "type": "UnitSourceSkillFilterComponent", "sourceSkill": "" }
                    ]
                },
                {
                    "name": "wake_fire",
                    "components": [
                        { "type": "VfxDefinitionComponent", "filename": "data/hd/vfx/wake.particles" },
                        { "type": "UnitSourceSkillFilterComponent", "sourceSkill": "Wake of Destruction Sentry" },
                        { "type": "TransformDefinitionComponent", "scale": { "x": 1.5, "y": 1.5, "z": 1.5 } }
                    ]
                }
            ]
        });
        let bytes = serde_json::to_vec(&entity_json).unwrap();
        let read = |rel: &str| {
            if rel == "data/hd/missiles/ground_fire_small.json" { Ok(bytes.clone()) } else { Err(format!("missing {rel}")) }
        };
        let mut row = BTreeMap::new();
        row.insert("Missile".into(), "wake of destruction".into());
        row.insert("Vel".into(), "8".into());
        let plan = plan_row_icase(&read, &map, &row, WAKE_OF_DESTRUCTION_SENTRY, "Wake Of Destruction Sentry", 20.0).unwrap();
        assert_eq!(plan.program, "data/hd/vfx/wake.particles");
        assert_eq!(plan.programs.len(), 1);
        assert_eq!(plan.programs[0].scale, 1.5);
        let units = trap_units(&TrapPlan::Bolt(plan), [0.0; 3], [10.0, 0.0, 0.0], "t");
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].motion.scale_at(0.25), 1.5);
    }

    /// The active files with the package named by `D2R_MOD_DIR` mounted over them.
    fn read_package(rel: &str) -> Result<Vec<u8>, String> {
        let package = std::path::PathBuf::from(std::env::var_os("D2R_MOD_DIR").expect("set D2R_MOD_DIR"));
        std::fs::read(package.join(rel)).or_else(|_| read_game(rel))
    }

    #[test]
    fn a_modded_skill_with_invisible_carriers_draws_the_shots_they_split_into() {
        let missiles = "Missile\t*ID\tCelFile\tVel\tRange\tpSrvDoFunc\tpCltDoFunc\tCltParam1\tCltParam2\tCltSubMissile1\tpCltHitFunc\tcHitPar1\tcHitPar2\tCltHitSubMissile1\tCollideKill\n\
            spawner\t1\tnull\t\t8\t15\t19\t4\t8\tcarrier\t\t\t\t\t\n\
            carrier\t2\tnull\t\t1\t1\t1\t\t\t\t25\t30\t1\tshot\t\n\
            shot\t3\t\t32\t50\t1\t1\t\t\t\t\t\t\t\t1\n";
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), "skill\t*Id\tsrvdofunc\tsrvmissile\tcltmissile\nsentry shot\t901\t\tspawner\tspawner\n".to_string()),
            (MISSILES_TXT.to_string(), missiles.to_string()),
            (MISSILES_JSON.to_string(), r#"{"spawner":"null","carrier":"null","shot":"shot"}"#.to_string()),
            ("data/hd/missiles/null.json".to_string(), r#"{"entities":[]}"#.to_string()),
            (
                "data/hd/missiles/shot.json".to_string(),
                r#"{"entities":[{"name":"root","components":[{"type":"VfxDefinitionComponent","filename":"data/hd/vfx/shot.particles"}]}]}"#.to_string(),
            ),
        ]);
        let read = |rel: &str| files.get(rel).map(|v| v.clone().into_bytes()).ok_or(format!("{rel}: missing"));
        let cast = super::super::GenericCast::resolve(&read, 901).unwrap();
        let target = [0.0, 0.0, 20.0];
        // A stationary shooter's cast names a sweep point, not the enemy its shots go to.
        let units = generic_monster_units(&cast, [0.0; 3], [100.0, 0.0, 0.0], [1.0, 0.0, 0.0], &[target]).unwrap();
        assert!(!units.is_empty());
        for u in &units {
            assert!(u.program.ends_with("shot.particles"));
            let (at, dir) = u.motion.path(u.life_s);
            assert!(dir[2] > 0.99 && (at[2] - 20.0).abs() < 2.0, "{at:?} {dir:?}");
        }
    }

    #[test]
    fn a_caster_without_a_drawn_body_shoots_from_its_server_point() {
        let drawn = ([1.0, 2.0, 3.0], Some(0.5));
        assert_eq!(monster_origin(Some(drawn), Some([9.0, 9.0]), None), Some(drawn));
        assert_eq!(monster_origin(None, Some([7.0, 8.0]), Some([0.0, 1.5, 0.0])), Some(([7.0, 1.5, 8.0], None)));
        assert_eq!(monster_origin(None, None, None), None);
    }

    #[test]
    fn a_chain_of_visible_missiles_is_followed_to_its_last_step() {
        let missiles = "Missile\t*ID\tCelFile\tVel\tRange\tpSrvDoFunc\tpCltDoFunc\tpCltHitFunc\tcHitPar1\tcHitPar2\tCltHitSubMissile1\n\
            step1\t1\t\t12\t10\t1\t1\t25\t25\t1\tstep2\n\
            step2\t2\t\t12\t10\t1\t1\t25\t25\t1\tstep3\n\
            step3\t3\t\t12\t10\t1\t1\t\t\t\t\n";
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), "skill\t*Id\tsrvdofunc\tsrvmissile\tcltmissile\nsentry chain\t902\t\tstep1\tstep1\n".to_string()),
            (MISSILES_TXT.to_string(), missiles.to_string()),
            (MISSILES_JSON.to_string(), r#"{"step1":"shot","step2":"shot","step3":"shot"}"#.to_string()),
            (
                "data/hd/missiles/shot.json".to_string(),
                r#"{"entities":[{"name":"root","components":[{"type":"VfxDefinitionComponent","filename":"data/hd/vfx/shot.particles"}]}]}"#.to_string(),
            ),
        ]);
        let read = |rel: &str| files.get(rel).map(|v| v.clone().into_bytes()).ok_or(format!("{rel}: missing"));
        let cast = super::super::GenericCast::resolve(&read, 902).unwrap();
        let target = [0.0, 0.0, 40.0];
        let units = generic_monster_units(&cast, [0.0; 3], target, [0.0, 0.0, 1.0], &[target]).unwrap();
        let steps: Vec<_> = units.iter().filter_map(|u| u.missile.as_deref()).collect();
        assert_eq!(steps, ["step1", "step2", "step3"]);
        for (n, u) in units.iter().enumerate() {
            let step = u.life_s * u.motion.speed_at(0.0);
            assert!((u.anchor[2] - n as f32 * step).abs() < 0.5 && (u.delay_s - n as f32 * u.life_s).abs() < 0.05, "{n}: {:?} {}", u.anchor, u.delay_s);
        }
    }

    #[test]
    fn monster_generic_skill_cast_uses_clamped_level() {
        assert_eq!(monster_skill_level(0), 1);
        assert_eq!(monster_skill_level(1), 1);
        assert_eq!(monster_skill_level(15), 15);
        let missiles = "Missile\t*ID\tVel\tRange\tpSrvDoFunc\tpCltDoFunc\nscaling_shot\t1\t16\t5+2*lvl\t1\t1\n";
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), "skill\t*Id\tsrvdofunc\tsrvmissile\tcltmissile\nscale shot\t903\t\tscaling_shot\tscaling_shot\n".to_string()),
            (MISSILES_TXT.to_string(), missiles.to_string()),
            (MISSILES_JSON.to_string(), r#"{"scaling_shot":"shot"}"#.to_string()),
            (
                "data/hd/missiles/shot.json".to_string(),
                r#"{"entities":[{"name":"root","components":[{"type":"VfxDefinitionComponent","filename":"data/hd/vfx/shot.particles"}]}]}"#.to_string(),
            ),
        ]);
        let read = |rel: &str| files.get(rel).map(|v| v.clone().into_bytes()).ok_or(format!("{rel}: missing"));
        let target = [0.0, 0.0, 30.0];
        let c0 = super::super::GenericCast::resolve_at(&read, 903, monster_skill_level(0)).unwrap();
        let c1 = super::super::GenericCast::resolve_at(&read, 903, monster_skill_level(1)).unwrap();
        let c15 = super::super::GenericCast::resolve_at(&read, 903, monster_skill_level(15)).unwrap();
        let u0 = generic_monster_units(&c0, [0.0; 3], target, [0.0, 0.0, 1.0], &[target]).unwrap();
        let u1 = generic_monster_units(&c1, [0.0; 3], target, [0.0, 0.0, 1.0], &[target]).unwrap();
        let u15 = generic_monster_units(&c15, [0.0; 3], target, [0.0, 0.0, 1.0], &[target]).unwrap();
        assert_eq!(u0[0].missile_frames, Some((7.0, 25.0)));
        assert_eq!(u1[0].missile_frames, Some((7.0, 25.0)));
        assert_eq!(u15[0].missile_frames, Some((35.0, 25.0)));
    }

    /// Every skill of the package's stationary shooters places a visible unit that reaches its target.
    #[test]
    #[ignore = "needs a mod package: D2R_MOD_DIR, D2R_GAME, D2R_GAME_FILES"]
    fn package_stationary_shooters_draw_their_shots() {
        let read = |rel: &str| read_package(rel);
        let tables = MonsterTables::load(&read).unwrap();
        let (origin, aim, dir) = ([0.0; 3], [0.0, 0.0, 24.0], [0.0, 0.0, 1.0]);
        let mut missing = Vec::new();
        let mut checked = std::collections::BTreeSet::new();
        for r in tsv_rows(&read("data/global/excel/monstats.txt").unwrap()).iter().filter(|r| r.get("AI").is_some_and(|a| a == "DesertTurret")) {
            let Some((id, sk)) = r.get("Skill1").filter(|v| !v.is_empty()).and_then(|n| tables.skills.iter().find(|(_, s)| s.name.eq_ignore_ascii_case(n))) else { continue };
            if !checked.insert(*id) {
                continue;
            }
            let hand = [&sk.srvmissile, &sk.srvmissilea, &sk.cltmissile, &sk.cltmissilea]
                .into_iter()
                .flatten()
                .any(|m| resolve_monster_missile(&read, &tables, m, &sk.name).is_some());
            let units = super::super::GenericCast::resolve(&read, *id).and_then(|g| generic_monster_units(&g, origin, aim, dir, &[aim]));
            let mut programs: BTreeMap<String, usize> = BTreeMap::new();
            for u in units.iter().flatten() {
                *programs.entry(u.program.rsplit('/').next().unwrap_or("").to_string()).or_default() += 1;
            }
            let ends = units.iter().flatten().map(|u| u.motion.path(u.life_s).0[2] + u.anchor[2]).fold(0.0f32, f32::max);
            println!("{} {id} {}: hand {hand}, rows {:?}, farthest {ends:.1}, last {:.2}s", r["Id"], sk.name, units.as_ref().map(|_| &programs), units.iter().flatten().map(|u| u.delay_s + u.life_s).fold(0.0f32, f32::max));
            let too_many = units.as_ref().is_err_and(|e| e.contains("more than"));
            if !hand && !too_many && programs.is_empty() {
                missing.push(sk.name.clone());
            }
        }
        assert!(checked.len() > 1);
        assert!(missing.is_empty(), "no visible shot: {missing:?}");
    }

    #[test]
    fn only_target_point_area_casts_skip_missing_target_point() {
        assert!(requires_explicit_target_point(43));
        assert!(!requires_explicit_target_point(140));
        assert!(!requires_explicit_target_point(141));
        assert!(!requires_explicit_target_point(22));
    }
}
