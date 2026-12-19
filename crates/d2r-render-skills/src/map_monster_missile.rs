//! path Seam B: monster-owned missiles.
//!
//! A monster attack whose monstats mode names a missile (`MissA1` / `MissA2`) launches that missiles.txt row at the
//! action frame of the attack, from the monster's position, toward its target (the character), owned by the monster.
//! The flight runs on the classic missile step and unit contact of d2r-game (`MissileTracer`, `UnitContact`) with the
//! monster as the owner: the row's `CollideType` picks what it can hit, `LastCollide` and the hostility guard keep it
//! off its owner and the other monsters, and it ends at the character, a missile barrier or its Range. The drawn
//! missile is the program of the row's HD entity (`data/hd/missiles/missiles.json`), packed and bound with the cast
//! programs (cast hook), and stops where the flight ended.
//!
//! Damage on the character is WITHHELD until Seam A (character life, defence, hit roll) exists: an end at the
//! character is counted and prints the SOURCE damage roll the missile would deal.
//!
//! # Sources and labels
//!
//! SOURCE classic reference D2MOO 2eef3a65 (the D2R equivalence is HYPOTHESIS throughout):
//! * D2Game `ai/MonsterMode.cpp` `MONSTERMODE_UpdateAttackOrSkill`: at the mode's action frame the mode's missile
//!   (`D2Common_11050`) is created by `SKILLS_CreateMissileAtOffset(game, missile, unit, 0, level, 0, 0, 0, 0, 1)`
//!   with level = difficultylevels `MonsterSkillBonus` + 1; else the melee hit (`MONSTERMODE_AllocateTargetCombat`).
//!   A Quill Rat (base id `quillrat1`) then fires `aip3` more at the target +-5 sub-tiles (signs from the `'SEIS'`
//!   seed, high word = unit id), level 1, toward the target point.
//! * D2Game `SKILLS/Skills.cpp` `SKILLS_CreateMissileAtOffset` and `MISSILES/Missiles.cpp`
//!   `MISSILES_CreateMissileFromParams`: origin = the owner's position, the path targets the target unit; velocity
//!   `(Vel + level * VelLev / 8) << 8`, then `* 75 / 100`; Range = `Range + level * LevRange`; a target on the
//!   owner's own sub-tile becomes the point (+1, +1); a target 100 or more sub-tiles away on an axis gives no missile.
//! * D2Common `Units/Missile.cpp` `MISSILE_CalculateDamageData`, `MISSILE_GetMinDamage` / `GetMaxDamage`, D2Skills.cpp
//!   `SKILLS_CalculateDamageBonusByLevel`: a row without `Skill` deals `(MinDamage + level bonus) << HitShift` plus
//!   `SrcDamage * (owner STAT_MINDAMAGE << 8) / 128` (max likewise).
//! * D2Game `ai/MonsterMode.cpp` (mode damage stats) and D2Common `DataTbls/MonsterTbls.cpp`
//!   `DATATBLS_CalculateMonsterStatsByLevel`: the owner's STAT_MINDAMAGE / MAXDAMAGE / TOHIT in an attack mode are
//!   monstats `A1MinD` / `A1MaxD` / `A1TH` (A2 for MONMODE_ATTACK2) x monlvl `DM` / `TH` of the monster level / 100
//!   (`NoRatio`: unscaled).
//! * D2Game `MISSILES/MissMode.cpp` `MISSMODE_RollDamageValue`: min + `RollLimited(max - min)` on the missile seed.
//!
//! HOST POLICY: Normal difficulty, non-ladder monlvl columns, one player (no player-count damage bonus), the monster
//! level is the monstats `Level` (as hp); the missile seed is the host stream (map seed, launch serial); the
//! to-hit roll, block, resists and life loss belong to Seam A (every contact counts as a hit, nothing is applied);
//! the aim is trunc(4096 x the unit vector from the monster to the target position) (as the player casts).
//! Off: `D2R_MONSTER_MISSILES=0` (a missile attack then stays withheld, as before).
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use d2r_game::missile_collision::{cell_of, q16_to_world, world_to_q16, End, MissileRow, MissileTracer, TickOutcome, UnitQuery, UnknownPolicy};
use d2r_game::missile_unit_hit::{HitRolls, MissileUnitState, TargetUnit, UnitContact, UnitRef, UnitType};
use d2r_game::walkability::CollisionGrid;

use crate::map_units::{apply_ratio, level_bonus, roll_damage256, D2Seed, UnitId, UnitKind, UnitMode, UnitRegistry};

/// The unique mod missiles of a dying or damaged unique (fire / cold / lightning enchanted).
#[path = "map_umod_missile.rs"]
pub mod umod;

/// Off switch: `D2R_MONSTER_MISSILES=0`.
pub const MONSTER_MISSILES_ENV: &str = "D2R_MONSTER_MISSILES";

/// ON unless `D2R_MONSTER_MISSILES=0`.
pub fn on() -> bool {
    std::env::var(MONSTER_MISSILES_ENV).map_or(true, |v| v.trim() != "0")
}

/// The missiles of the shooting kinds (packed at start): spike1 (quillrat1 MissA2), shafire1 (fallenshaman1
/// ShamanFire: skills.txt `srvmissilea` + monstats chain id 0), cr_arrow1 (cr_archer1 MissA1), skbowarrow1
/// (sk_archer1 MissA1), bighead1 (bighead1 MissA2) and raven1 (bloodraven MissA1). A row flies only when monster
/// registers its kind; each is a plain `pSrvDoFunc` 1 row of the Seam B route. andypoisonbolt / andarielspray: Andariel's
/// AndyPoisonBolt (generic srvmissile route) and AndrialSpray (SrvDo088). skmage1..4: the Skeleton Mage MissA1 rows
/// (SrcDamage 128; their damage is the owner's monstats El columns of A1).
pub const MISSILES: &[&str] = &["spike1", "shafire1", "cr_arrow1", "skbowarrow1", "bighead1", "raven1", "raven2", "andypoisonbolt", "andarielspray", "skmage1", "skmage2", "skmage3", "skmage4", "coldunique", "lightunique", "monstercorpseexplode"];

/// The skills.txt path (installed data, CASC layout).
pub const SKILLS_TXT: &str = "data/global/excel/skills.txt";

/// Off switch of the monster skill casts (the AI decision and the missile skill route): `D2R_MONSTER_SKILLS=0`.
pub const MONSTER_SKILLS_ENV: &str = "D2R_MONSTER_SKILLS";

/// ON unless `D2R_MONSTER_SKILLS=0`.
pub fn skills_on() -> bool {
    std::env::var(MONSTER_SKILLS_ENV).map_or(true, |v| v.trim() != "0")
}

/// The skills.txt srvdofunc values whose whole server work is one missile from `srvmissilea` (this module creates it).
/// SOURCE `SKILLS_SrvDo085_UnholyBolt_ShamanFire`: missile `srvmissilea` + the monstats chain id, created by
/// `SKILLS_CreateMissileAtOffset` at the unit's target with the skill level.
pub const MISSILE_SRVDO: &[i32] = &[85];

/// The installed monumod.txt (unique mod constants).
pub const UMOD_TXT: &str = "data/global/excel/monumod.txt";

/// SOURCE `SKILLS_SrvDo088_AndrialSpray`: srvdofunc 88.
pub const SPRAY_SRVDO: i32 = 88;
/// SOURCE `SKILLS_SrvDo092_QuickStrike`: srvdofunc 92.
pub const QUICKSTRIKE_SRVDO: i32 = 92;

/// Which server route the event frame of a monster skill takes (SOURCE `SKILLS_SrvDoFunc`, Skills.cpp: the
/// `srvdofunc` table, then the generic `srvmissile` route).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillRoute {
    /// srvdofunc 85 ([`MISSILE_SRVDO`], ShamanFire): `srvmissilea` + the monstats chain id.
    ChainA,
    /// srvdofunc 88 (AndrialSpray): `srvmissilea` toward the spray offset of the sequence frame.
    Spray,
    /// srvdofunc 0 (the table's null entry) with `srvmissile`: `SKILLS_CreateMissileAtOffset(srvmissile)` (no lob).
    Generic,
    /// srvdofunc 92 (Quick Strike) with `srvmissilea`: `SKILLS_CreateMissileAtOffset(srvmissilea)` at the target.
    QuickStrike,
    /// Another srvdofunc: monster's dispatch. UNRESOLVED: a nonzero srvdofunc together with `srvmissile` (both run
    /// in the source; no Act 1 monster skill has it).
    Other(i32),
}

/// The route of skills.txt row `s` ([`SkillRoute`]).
pub fn skill_route(s: &SkillRow) -> SkillRoute {
    if MISSILE_SRVDO.contains(&s.srvdofunc) {
        SkillRoute::ChainA
    } else if s.srvdofunc == SPRAY_SRVDO {
        SkillRoute::Spray
    } else if s.srvdofunc == 0 && !s.srvmissile.is_empty() {
        SkillRoute::Generic
    } else if s.srvdofunc == QUICKSTRIKE_SRVDO && !s.srvmissilea.is_empty() {
        SkillRoute::QuickStrike
    } else {
        SkillRoute::Other(s.srvdofunc)
    }
}

/// SOURCE `lutTanToDirection` (Step.cpp): the angle column of the 128 tangent entries.
const TAN_ANGLE: [u8; 128] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 5,
    5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7,
];

/// SOURCE `PATH_ComputeDirection` / `PATH_GetDirectionVector` (Step.cpp): the 64-step direction from sub-tile `a` to
/// sub-tile `b` (both at the sub-tile centre, so the 16.16 deltas are whole sub-tiles).
pub fn path_direction(a: [i64; 2], b: [i64; 2]) -> u8 {
    let (dx, dy) = ((b[0] - a[0]).abs(), (b[1] - a[1]).abs());
    let (x_less, y_less) = (a[0] <= b[0], a[1] <= b[1]);
    let swap = dx > dy;
    let (lo, hi) = if swap { (dy, dx) } else { (dx, dy) };
    let tangent = if hi != 0 { (127 * lo / hi) as usize } else { 0 };
    let mut angle = TAN_ANGLE[tangent.min(127)] as i32;
    if swap {
        angle = (-1 - angle) & 0xF;
    }
    if !y_less {
        angle = (-1 - angle) & 0x1F;
    }
    if x_less {
        angle = (-1 - angle) & 0x3F;
    }
    ((angle + 8) & 0x3F) as u8
}

/// SOURCE `D2Common_11053` (Monsters.cpp): a 64-step direction to one of 8.
pub fn dir8(dir64: u8) -> u8 {
    const T: [u8; 64] = [
        0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 3, 4, 4, 4, 4, 4, 4, 4, 4, 5, 5, 5, 5, 5, 5, 5, 5, 6, 6, 6, 6, 6, 6, 6, 6, 7, 7, 7, 7, 7, 7, 7, 7, 0, 0, 0, 0,
    ];
    T[(dir64 & 0x3F) as usize]
}

/// SOURCE `D2Common_11055` (Monsters.cpp): the sub-tile offset of direction entry `i` (0..31).
pub fn subtile_offset(i: u8) -> [i64; 2] {
    const X: [i8; 32] = [0, -1, -1, -1, 0, 1, 1, 1, 0, -1, -2, -2, -2, -2, -2, -1, 0, 1, 2, 2, 2, 2, 2, 1, 0, -3, -3, -3, 0, 3, 3, 3];
    const Y: [i8; 32] = [-1, -1, 0, 1, 1, 1, 0, -1, -2, -2, -2, -1, 0, 1, 2, 2, 2, 2, 2, 1, 0, -1, -2, -2, -3, -3, 0, 3, 3, 3, 0, -3];
    let i = (i & 31) as usize;
    [X[i] as i64, Y[i] as i64]
}

/// SOURCE `SKILLS_SrvDo088_AndrialSpray`: the spray table (8 directions x 9 frames; 99 = no offset) and the origin
/// direction entries.
const SPRAY_DIRS: [u8; 72] = [
    27, 14, 15, 3, 99, 7, 21, 22, 31, 26, 12, 13, 2, 99, 6, 19, 20, 30, 25, 10, 11, 1, 99, 5, 17, 18, 29, 24, 8, 9, 0, 99, 4, 15, 16, 28, 31, 22, 23, 7, 99, 3, 13, 14, 27, 30, 20, 7, 6, 99, 2, 1, 12, 26, 29,
    18, 19, 5, 99, 1, 9, 10, 25, 28, 16, 17, 4, 99, 0, 23, 8, 24,
];
const SPRAY_ORIGIN_DIRS: [u8; 8] = [29, 28, 27, 26, 25, 24, 31, 30];

/// SOURCE `SKILLS_SrvDo088_AndrialSpray`: the missile's target sub-tile offset from the caster for a cast whose
/// target sub-tile (`SKILLS_SrvSt46_AndrialSpray`: param 1 / 2) is `target - caster`, at sequence frame `frame`
/// (`UNITS_GetShiftedFrameMetrics`): origin offset `D2Common_11055(origin dir[D2Common_11053(dir) & 7])` plus the spray
/// offset of entry `9 x index + clamp(frame - 4, 0, 8)`.
pub fn spray_offset(caster: [i64; 2], target: [i64; 2], frame: i32) -> [i64; 2] {
    let idx = (dir8(path_direction(caster, target)) & 7) as usize;
    let mut o = subtile_offset(SPRAY_ORIGIN_DIRS[idx]);
    let s = SPRAY_DIRS[9 * idx + (frame - 4).clamp(0, 8) as usize];
    if s != 99 {
        let d = subtile_offset(s);
        o = [o[0] + d[0], o[1] + d[1]];
    }
    o
}

/// cast plan key of a monster missile: this base + the missiles.txt `*ID` (never a skills.txt id).
pub const PLAN_BASE: u32 = 0x1161_0000;

/// Server frames per second (one missile tick per frame).
pub const HZ: f32 = 25.0;

/// The host player's id in the missile target list (the only player).
pub const PLAYER_ID: u32 = 0;

/// Host seed stream of the missile units (HOST POLICY, see the module notes).
const MISSILE_SEED_STREAM: u64 = 0x1161_5EED_0B0B_0000;

/// SOURCE multi-character constant `'SEIS'` of the Quill Rat extra spikes (low seed word).
pub const SEIS: u32 = u32::from_be_bytes(*b"SEIS");

/// The cast plan key of missiles.txt row id `id`.
pub fn plan_key(id: i32) -> u32 {
    PLAN_BASE + id.max(0) as u32
}

/// Render preparation only. Hostile launch admission uses MISSILES.
pub(crate) const COMPANION_MISSILES: &[&str] = &["necromage1", "necromage2", "necromage3", "necromage4", "taintedfireball", "vine beast neutral", "vine beast walk 1", "vine beast attack", "plague vines trail", "plague vines wither",
    "corpseexplosion", "monstercorpseexplode", "revivesmall", "revivemedium", "revivelarge", "binddemonchannel",
    // The second walk pod, the vine death and the corpse cycler's recycler children.
    "vine beast walk 2", "vine beast death", "recycler vine", "recycler explosion"];

/// Monster missile plans and independently prepared native clip and hold plans.
pub fn params() -> String {
    if on() {
        let companion_fx = if cfg!(feature = "map-viewer") { " fire-golem-holy-fire raised-mage-wrists" } else { "" };
        format!(" monster {MISSILES:?} companions {COMPANION_MISSILES:?}{companion_fx}{}", impact_params()) // Impact sub-plans in the pack
    } else {
        #[cfg(feature = "map-particles")]
        {
            independent_params(crate::map_particles::castapi::monfx::warlock_demon::params())
        }
        #[cfg(not(feature = "map-particles"))]
        {
            String::new()
        }
    }
}

#[cfg(feature = "map-particles")]
fn independent_params(native: &str) -> String {
    // Arrival keys follow the ordinary clips, whose switches can change the first free key.
    if native.is_empty() {
        String::new()
    } else {
        format!("{}{native}", crate::map_particles::castapi::monfx::clip_params())
    }
}

/// The missiles.txt columns of the launch and the damage that `MissileRow` does not carry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MissileDamage {
    pub name: String,
    pub hit_class: u8,
    pub id: i32,
    pub vel: i32,
    pub vel_lev: i32,
    pub range: i32,
    pub lev_range: i32,
    /// `SrcDamage`: the owner's damage share in 1/128.
    pub src_damage: i32,
    pub hit_shift: i32,
    pub min_damage: i32,
    pub max_damage: i32,
    pub min_lev: [i32; 5],
    pub max_lev: [i32; 5],
    /// `Skill` (a row with a skill takes the skill's damage: UNRESOLVED here).
    pub skill: String,
    pub etype: String,
    /// `DmgSymPerCalc` (synergy formula; not ported: a row that has one is flagged).
    pub dmg_sym_per_calc: String,
    /// `EMin`, `EMax` and their per-level columns `MinELev1..5`, `MaxELev1..5` (elemental damage of `EType`).
    pub e_min: i32,
    pub e_max: i32,
    pub min_e_lev: [i32; 5],
    pub max_e_lev: [i32; 5],
    /// `EDmgSymPerCalc` (not ported: a row that has one is flagged).
    pub e_dmg_sym_per_calc: String,
    /// `ELen` and `ELevLen1..3` (the elemental length in frames).
    pub e_len: i32,
    pub e_lev_len: [i32; 3],
}

/// The skills.txt columns of a monster skill cast.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillRow {
    pub skill: String,
    pub id: i32,
    pub srvdofunc: i32,
    /// The generic route's missile ([`SkillRoute::Generic`]).
    pub srvmissile: String,
    pub srvmissilea: String,
    /// D2R skills.txt `localdelay` / `globaldelay` (the classic `delay` column split in two; frames; blank = none).
    /// Read only: the cool-down route comes with the first monster skill that has one (ShamanFire has none).
    pub local_delay: i32,
    pub global_delay: i32,
    /// skills.txt `Param1..Param8` (the `par1..par8` of the skill formulas).
    pub params: [i32; 8],
}

/// The monstats.txt damage columns of a kind at Normal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MonsterDamage {
    pub armor: i32,
    pub crit: i32,
    pub monstats: String,
    pub base_id: String,
    pub level: i32,
    pub no_ratio: bool,
    /// monstats `maxHP` (Normal).
    pub max_hp: i32,
    /// `A1MinD`, `A2MinD`; `A1MaxD`, `A2MaxD`; `A1TH`, `A2TH`.
    pub a_min: [i32; 2],
    pub a_max: [i32; 2],
    pub a_th: [i32; 2],
    pub next_in_class: String,
    /// SOURCE (MonsterTbls.cpp BaseId / NextInClass linker): the place of the row in the chain of its BaseId row (0 for
    /// the base row).
    pub chain_id: i32,
    /// `Skill1..3`, `Sk1mode..Sk3mode`, `Sk1lvl..Sk3lvl`.
    pub skills: [String; 3],
    pub sk_modes: [String; 3],
    pub sk_lvls: [i32; 3],
    /// `El1..3Mode`, `Type`, `Pct`, `MinD`, `MaxD`, `Dur` (Normal columns).
    pub el: [ElemCol; 3],
}

/// One monstats elemental mode column set (`El<n>Mode` .. `El<n>Dur`, Normal).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ElemCol {
    pub mode: String,
    pub etype: String,
    pub pct: i32,
    pub min_d: i32,
    pub max_d: i32,
    pub dur: i32,
}

/// The owner's elemental stats of one mode (SOURCE `MONSTERMODE` El loop): STAT_<type>MINDAM / MAXDAM values (whole
/// points; poison already x 10, in 1/256 life per frame) and the length (cold `COLDLENGTH`, poison `2 x Dur`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnerElem {
    pub etype: String,
    pub min: i32,
    pub max: i32,
    pub len: i32,
}

/// The elemental range of a missile (1/256 life; poison per frame) and its length (frames), by type.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ElemRange {
    pub etype: String,
    pub range256: [i32; 2],
    pub len: i32,
}

/// SOURCE roll order of `MISSMODE_FillDamageParams`: fire, magic, lightning, cold, poison (other types after).
const MISSILE_ELEM_ORDER: [&str; 5] = ["fire", "mag", "ltng", "cold", "pois"];

/// The installed tables of the monster missiles.
#[derive(Clone, Debug, Default)]
pub struct Tables {
    pub monlvl_ac: Vec<i32>,
    pub missiles: BTreeMap<String, (MissileRow, MissileDamage)>,
    pub monsters: BTreeMap<String, MonsterDamage>,
    /// monlvl `DM` and `TH` (Normal, non-ladder) by level (row order).
    pub monlvl: Vec<(i32, i32)>,
    /// difficultylevels `MonsterSkillBonus` of Normal.
    pub skill_bonus: i32,
    /// Every missiles.txt row id (`*ID`) and its name (the skill route adds the chain id to a row id).
    pub missile_ids: BTreeMap<i32, String>,
    /// skills.txt rows by skill name (empty until [`Tables::with_skills`]).
    pub skills: BTreeMap<String, SkillRow>,
    /// monumod.txt `constants` by row (empty until [`Tables::with_umods`]; SOURCE `MONSTERUNIQUE_GetMonUModTxtRecord`).
    pub umod_const: Vec<i32>,
    /// difficultylevels `ChampionDamageBonus` of Normal (None: no column, no scaling as without a record).
    pub champion_dmg_bonus: Option<i32>,
    /// monlvl `HP` (Normal, non-ladder) by level (row order).
    pub monlvl_hp: Vec<i32>,
    /// difficultylevels `MonsterCEDamagePercent` of Normal (the fire enchanted death explosion).
    pub ce_dmg_pct: Option<i32>,
    /// `Vel` and `VelLev` of every missiles.txt row (`DATATBLS_GetMissileVelocityFromMissilesTxt`).
    pub missile_vel: BTreeMap<String, (i32, i32)>,
}

/// Header-keyed rows of a tab-separated table.
fn rows(text: &str) -> Vec<BTreeMap<String, String>> {
    let mut lines = text.lines();
    let Some(head) = lines.next() else { return Vec::new() };
    let head: Vec<&str> = head.split('\t').map(str::trim).collect();
    lines.filter(|l| !l.trim().is_empty()).map(|l| head.iter().zip(l.split('\t').chain(std::iter::repeat(""))).map(|(h, v)| (h.to_string(), v.trim().to_string())).collect()).collect()
}

fn int(r: &BTreeMap<String, String>, k: &str) -> i32 {
    r.get(k).and_then(|v| v.parse().ok()).unwrap_or(0)
}

impl Tables {
    pub(crate) fn target_defense(&self, registry: &UnitRegistry, unit: &crate::map_units::Unit) -> Option<(i32, i32)> {
        let monster = self.monsters.get(&unit.monstats)?;
        let level = (monster.level + unit.level_add).max(1);
        let base = if monster.no_ratio { monster.armor } else {
            apply_ratio(monster.armor, *self.monlvl_ac.get(level as usize)?, 100)
        };
        Some((registry.battle_cry_defense(unit.id, base), level))
    }

    /// Reads the rows of `missiles` and of every monstats row, the monlvl columns and the Normal skill bonus.
    pub fn parse(missiles_txt: &[u8], monstats_txt: &[u8], monlvl_txt: &[u8], difficultylevels_txt: &[u8], missiles: &[&str]) -> Result<Self, String> {
        let tsv = d2r_game::skills::Tsv::parse(missiles_txt);
        let text = String::from_utf8_lossy(missiles_txt);
        let mrows = rows(&text);
        let mut out = Tables::default();
        for name in missiles {
            let row = MissileRow::find(&tsv, name).ok_or_else(|| format!("missiles.txt has no row {name}"))?;
            let m = mrows.iter().find(|r| r.get("Missile").map(String::as_str) == Some(*name)).ok_or_else(|| format!("missiles.txt has no row {name}"))?;
            let lev = |p: &str| std::array::from_fn(|i| int(m, &format!("{p}{}", i + 1)));
            let d = MissileDamage {
                name: name.to_string(),
                hit_class: int(m, "HitClass") as u8,
                id: int(m, "*ID"),
                vel: int(m, "Vel"),
                vel_lev: int(m, "VelLev"),
                range: int(m, "Range"),
                lev_range: int(m, "LevRange"),
                src_damage: int(m, "SrcDamage"),
                hit_shift: int(m, "HitShift"),
                min_damage: int(m, "MinDamage"),
                max_damage: int(m, "MaxDamage"),
                min_lev: lev("MinLevDam"),
                max_lev: lev("MaxLevDam"),
                skill: m.get("Skill").cloned().unwrap_or_default(),
                etype: m.get("EType").cloned().unwrap_or_default(),
                dmg_sym_per_calc: m.get("DmgSymPerCalc").cloned().unwrap_or_default(),
                e_len: int(m, "ELen"),
                e_lev_len: std::array::from_fn(|i| int(m, &format!("ELevLen{}", i + 1))),
                e_min: int(m, "EMin"),
                e_max: int(m, "EMax"),
                min_e_lev: lev("MinELev"),
                max_e_lev: lev("MaxELev"),
                e_dmg_sym_per_calc: m.get("EDmgSymPerCalc").cloned().unwrap_or_default(),
            };
            out.missiles.insert(name.to_string(), (row, d));
        }
        for m in &mrows {
            if let (Some(n), Some(id)) = (m.get("Missile").filter(|v| !v.is_empty()), m.get("*ID").and_then(|v| v.parse::<i32>().ok())) {
                out.missile_ids.insert(id, n.clone());
            }
            if let Some(n) = m.get("Missile").filter(|v| !v.is_empty()) {
                out.missile_vel.insert(n.clone(), (int(m, "Vel"), int(m, "VelLev")));
            }
        }
        for r in rows(&String::from_utf8_lossy(monstats_txt)) {
            let Some(id) = r.get("Id").filter(|v| !v.is_empty()).cloned() else { continue };
            // Header case differs between table versions (installed: `noRatio`).
            let cell = |c: &str| r.iter().find(|(h, _)| h.eq_ignore_ascii_case(c)).map(|(_, v)| v.as_str());
            let flag = |c: &str| cell(c).is_some_and(|v| !v.is_empty() && v != "0");
            out.monsters.insert(
                id.to_ascii_lowercase(),
                MonsterDamage {
                    armor: int(&r, "AC"),
                    crit: int(&r, "Crit"),
                    monstats: id.clone(),
                    base_id: r.get("BaseId").cloned().unwrap_or_default(),
                    level: int(&r, "Level"),
                    no_ratio: flag("NoRatio"),
                    max_hp: cell("maxHP").and_then(|v| v.parse().ok()).unwrap_or(0),
                    a_min: [int(&r, "A1MinD"), int(&r, "A2MinD")],
                    a_max: [int(&r, "A1MaxD"), int(&r, "A2MaxD")],
                    a_th: [int(&r, "A1TH"), int(&r, "A2TH")],
                    next_in_class: r.get("NextInClass").cloned().unwrap_or_default(),
                    chain_id: 0,
                    skills: std::array::from_fn(|i| r.get(&format!("Skill{}", i + 1)).cloned().unwrap_or_default()),
                    sk_modes: std::array::from_fn(|i| r.get(&format!("Sk{}mode", i + 1)).cloned().unwrap_or_default()),
                    sk_lvls: std::array::from_fn(|i| int(&r, &format!("Sk{}lvl", i + 1))),
                    el: std::array::from_fn(|i| {
                        let k = |s: &str| format!("El{}{s}", i + 1);
                        ElemCol {
                            mode: r.get(&k("Mode")).cloned().unwrap_or_default(),
                            etype: r.get(&k("Type")).cloned().unwrap_or_default().to_ascii_lowercase(),
                            pct: int(&r, &k("Pct")),
                            min_d: int(&r, &k("MinD")),
                            max_d: int(&r, &k("MaxD")),
                            dur: int(&r, &k("Dur")),
                        }
                    }),
                },
            );
        }
        // SOURCE (MonsterTbls.cpp linker): walk the NextInClass chain from the BaseId row; the step at which a row is
        // met is its chain id (at most 255 steps; a row pointing to itself ends the chain).
        let ids: Vec<String> = out.monsters.keys().cloned().collect();
        for id in ids {
            let base = out.monsters[&id].base_id.to_ascii_lowercase();
            let mut at = if base.is_empty() { id.clone() } else { base };
            let mut chain = 0;
            loop {
                if at == id {
                    out.monsters.get_mut(&id).unwrap().chain_id = chain;
                    break;
                }
                let Some(next) = out.monsters.get(&at).map(|m| m.next_in_class.to_ascii_lowercase()) else { break };
                chain += 1;
                if next.is_empty() || next == at || chain > 255 {
                    break;
                }
                at = next;
            }
        }
        out.monlvl = rows(&String::from_utf8_lossy(monlvl_txt)).iter().map(|r| (int(r, "DM"), int(r, "TH"))).collect();
        out.monlvl_hp = rows(&String::from_utf8_lossy(monlvl_txt)).iter().map(|r| int(r, "HP")).collect();
        out.monlvl_ac = rows(&String::from_utf8_lossy(monlvl_txt)).iter().map(|r| int(r, "AC")).collect();
        if out.monlvl.is_empty() {
            return Err("monlvl.txt has no records".into());
        }
        let diff = rows(&String::from_utf8_lossy(difficultylevels_txt));
        out.skill_bonus = diff.first().map_or(0, |r| int(r, "MonsterSkillBonus"));
        out.champion_dmg_bonus = diff.first().and_then(|r| r.get("ChampionDamageBonus")).and_then(|v| v.parse().ok());
        out.ce_dmg_pct = diff.first().and_then(|r| r.get("MonsterCEDamagePercent")).and_then(|v| v.parse().ok());
        Ok(out)
    }

    /// Adds the monumod.txt `constants` column (row order; the unique mod damage of Seam A reads it).
    pub fn with_umods(mut self, monumod_txt: &[u8]) -> Self {
        self.umod_const = rows(&String::from_utf8_lossy(monumod_txt)).iter().map(|r| int(r, "constants")).collect();
        self
    }

    /// Adds the skills.txt rows (the monster skill casts read `srvdofunc`, `srvmissilea`, `localdelay` and `globaldelay`).
    pub fn with_skills(mut self, skills_txt: &[u8]) -> Self {
        for r in rows(&String::from_utf8_lossy(skills_txt)) {
            let Some(name) = r.get("skill").filter(|v| !v.is_empty()).cloned() else { continue };
            self.skills.insert(
                name.clone(),
                SkillRow { skill: name, id: int(&r, "*Id"), srvdofunc: int(&r, "srvdofunc"), srvmissile: r.get("srvmissile").cloned().unwrap_or_default(), srvmissilea: r.get("srvmissilea").cloned().unwrap_or_default(), local_delay: int(&r, "localdelay"), global_delay: int(&r, "globaldelay"), params: std::array::from_fn(|i| int(&r, &format!("Param{}", i + 1))) },
            );
        }
        self
    }

    /// The missile of skill `skill` cast by monstats `monstats` ([`skill_route`]): SOURCE
    /// `SKILLS_SrvDo085_UnholyBolt_ShamanFire` the `srvmissilea` row id + the monster's chain id;
    /// `SKILLS_SrvDo088_AndrialSpray` the `srvmissilea` row; the generic route the `srvmissile` row. Err when a row is
    /// missing or the route has no missile.
    pub fn skill_missile(&self, monstats: &str, skill: &str) -> Result<String, String> {
        let s = self.skills.get(skill).ok_or_else(|| format!("skills.txt has no row {skill}"))?;
        let named = |col: &str, name: &str| self.missile_ids.values().find(|n| n.eq_ignore_ascii_case(name)).cloned().ok_or_else(|| format!("{skill}: {col} {name:?} is not a missiles.txt row"));
        match skill_route(s) {
            SkillRoute::ChainA => {}
            SkillRoute::Spray | SkillRoute::QuickStrike => return named("srvmissilea", &s.srvmissilea),
            SkillRoute::Generic => return named("srvmissile", &s.srvmissile),
            SkillRoute::Other(f) => return Err(format!("{skill}: srvdofunc {f} has no missile route here")),
        }
        let base = self.missile_ids.iter().find(|(_, n)| n.eq_ignore_ascii_case(&s.srvmissilea)).map(|(i, _)| *i).ok_or_else(|| format!("{skill}: srvmissilea {:?} is not a missiles.txt row", s.srvmissilea))?;
        let chain = self.monsters.get(&monstats.to_ascii_lowercase()).map_or(0, |m| m.chain_id);
        self.missile_ids.get(&(base + chain)).cloned().ok_or_else(|| format!("{skill}: missiles.txt has no row {} ({} + chain id {chain})", base + chain, s.srvmissilea))
    }
}

static TABLES: Mutex<Option<Arc<Tables>>> = Mutex::new(None);

/// Installs the tables for the viewer's monster missiles (cast start hook).
pub fn note_tables(t: Tables) {
    if let Ok(mut g) = TABLES.lock() {
        *g = Some(Arc::new(t));
    }
}

fn global_tables() -> Option<Arc<Tables>> {
    TABLES.lock().ok().and_then(|g| g.clone())
}

/// SOURCE skill level of a monster missile: `MonsterSkillBonus + 1` (a mercenary's own level is not used here).
pub fn missile_level(skill_bonus: i32) -> i32 {
    skill_bonus + 1
}

/// Monster missile aim, including the original same-cell offset and maximum per-axis distance.
pub(crate) fn monster_aim(origin: [f32; 3], target: [f32; 3]) -> Option<([f32; 3], [i64; 2])> {
    let from = cell_of(world_to_q16(origin[0], origin[2]));
    let to = cell_of(world_to_q16(target[0], target[2]));
    if (to[0] - from[0]).abs() >= 100 || (to[1] - from[1]).abs() >= 100 { return None; }
    let delta = if from == to { [2., 2.] } else { [target[0] - origin[0], target[2] - origin[2]] };
    let length = (delta[0] * delta[0] + delta[1] * delta[1]).sqrt().max(1e-6);
    let dir = [delta[0] / length, 0., delta[1] / length];
    Some((dir, [dir[0], dir[2]].map(|n| (f64::from(n) * 4096.).trunc() as i64)))
}

/// SOURCE `(Vel + level * VelLev / 8)` (before the `<< 8` and the 75 %).
pub fn missile_vel(d: &MissileDamage, level: i32) -> i32 {
    d.vel + level * d.vel_lev / 8
}

/// SOURCE `Range + level * LevRange` (25 Hz frames).
pub fn missile_range(d: &MissileDamage, level: i32) -> i32 {
    d.range + level * d.lev_range
}

/// World (HD) units per second of a missile of velocity `vel`: `((vel << 8) * 75 / 100)` Q16 per frame on a 4096 aim
/// is `16 * v / 65536` sub-tiles per frame (2 HD per sub-tile, 25 frames per second).
pub fn speed_world_per_s(vel: i32) -> f32 {
    let v = ((vel as i64) << 8) * 75 / 100;
    16.0 * v as f32 / 65536.0 * 2.0 * HZ
}

/// The owner's mode damage stats (STAT_MINDAMAGE, STAT_MAXDAMAGE, STAT_TOHIT) in attack slot `slot` (0 = A1, 1 = A2).
pub fn owner_stats(t: &Tables, m: &MonsterDamage, slot: usize) -> (i32, i32, i32) {
    let level = m.level.clamp(0, t.monlvl.len() as i32 - 1) as usize;
    let (dm, th) = t.monlvl[level];
    let s = slot.min(1);
    if m.no_ratio {
        (m.a_min[s], m.a_max[s], m.a_th[s])
    } else {
        (apply_ratio(dm, m.a_min[s], 100), apply_ratio(dm, m.a_max[s], 100), apply_ratio(th, m.a_th[s], 100))
    }
}

/// The physical damage range of a missile (1/256 hit points): SOURCE `MISSILE_CalculateDamageData` for a row without
/// `Skill` and an owner without a weapon. `Err` for what is not ported (a row with `Skill` or `DmgSymPerCalc`).
pub fn damage_range(d: &MissileDamage, level: i32, owner_min: i32, owner_max: i32) -> Result<[i32; 2], String> {
    if !d.skill.is_empty() {
        return Err(format!("{}: Skill {} damage not ported (UNRESOLVED)", d.name, d.skill));
    }
    if !d.dmg_sym_per_calc.is_empty() {
        return Err(format!("{}: DmgSymPerCalc {} not ported (UNRESOLVED)", d.name, d.dmg_sym_per_calc));
    }
    let shift = d.hit_shift.clamp(0, 31);
    let mut min = (d.min_damage + level_bonus(level, d.min_lev)) << shift;
    let mut max = (d.max_damage + level_bonus(level, d.max_lev)) << shift;
    if d.src_damage != 0 {
        min += d.src_damage * (owner_min << 8) / 128;
        max += d.src_damage * (owner_max << 8) / 128;
    }
    Ok([min, max])
}

/// The elemental damage range of a missile (1/256 hit points): SOURCE `MISSILE_GetMinElemDamage` /
/// `MISSILE_GetMaxElemDamage` for a row without `Skill`: `(EMin + level bonus of MinELev) << HitShift` (and the max
/// alike). None without `EType`; `Err` for an `EDmgSymPerCalc` formula (not ported).
pub fn elem_range(d: &MissileDamage, level: i32) -> Result<Option<(String, [i32; 2])>, String> {
    if d.etype.is_empty() {
        return Ok(None);
    }
    if !d.skill.is_empty() {
        return Err(format!("{}: Skill {} damage not ported (UNRESOLVED)", d.name, d.skill));
    }
    if !d.e_dmg_sym_per_calc.is_empty() {
        return Err(format!("{}: EDmgSymPerCalc {} not ported (UNRESOLVED)", d.name, d.e_dmg_sym_per_calc));
    }
    let shift = d.hit_shift.clamp(0, 31);
    Ok(Some((d.etype.clone(), [(d.e_min + level_bonus(level, d.min_e_lev)) << shift, (d.e_max + level_bonus(level, d.max_e_lev)) << shift])))
}

/// The owner's elemental stats of mode `mode` (monmode code: `A1`, `A2`, `S1`, `SQ`, ...): SOURCE `MONSTERMODE` El
/// loop (D2Game MonsterMode.cpp, mode stats) for each `El<n>Mode` equal to the mode: the `El<n>Pct` roll on the unit
/// seed (`seed % 100 < Pct`, no roll at 100 or more), then `DATATBLS_CalculateMonsterStatsByLevel` flag 0x40: monlvl
/// `DM` x `El<n>MinD` / `MaxD` / 100 and `El<n>Dur`; `rand` picks fire / lightning / magic / cold / poison
/// (`seed % 5 + 1`, length 25 without Dur); poison x 10 and length x 2.
/// UNRESOLVED (notes): El2 / El3 (the classic reference passes `0x40 + i`, which reads the El1 columns for every i);
/// NoRatio rows (the classic reference writes the S1 fields there, so the elemental stats stay 0: taken as 0, a
/// HYPOTHESIS for D2R); the types without a damage stat on the character side (life / mana / stamina drain, stun,
/// burn, freeze) are named and not applied.
pub fn owner_elem(t: &Tables, m: &MonsterDamage, mode: &str, seed: &mut D2Seed) -> (Vec<OwnerElem>, Vec<String>) {
    let (mut out, mut notes) = (Vec::new(), Vec::new());
    if mode.is_empty() {
        return (out, notes);
    }
    for (i, c) in m.el.iter().enumerate() {
        if c.mode.is_empty() || !c.mode.eq_ignore_ascii_case(mode) || c.pct <= 0 {
            continue;
        }
        if c.pct < 100 && (seed.roll() as u32) % 100 >= c.pct as u32 {
            continue;
        }
        if i > 0 {
            notes.push(format!("El{} {} {}..{} of mode {mode} UNRESOLVED (the classic reference passes 0x40 + {i}, which reads the El1 columns), not applied", i + 1, c.etype, c.min_d, c.max_d));
            continue;
        }
        let (min, max) = if m.no_ratio {
            notes.push(format!("El1 {} of a NoRatio row: 0 (the classic reference writes the S1 fields; HYPOTHESIS for D2R)", c.etype));
            (0, 0)
        } else {
            let level = m.level.clamp(0, t.monlvl.len() as i32 - 1) as usize;
            let dm = t.monlvl.get(level).map_or(0, |v| v.0);
            (apply_ratio(dm, c.min_d, 100), apply_ratio(dm, c.max_d, 100))
        };
        let mut dur = c.dur;
        let mut etype = c.etype.clone();
        if etype == "rand" {
            etype = ["fire", "ltng", "mag", "cold", "pois"][((seed.roll() as u32) % 5) as usize].to_string();
            if dur == 0 {
                dur = 25;
            }
        }
        match etype.as_str() {
            "fire" | "ltng" | "mag" => out.push(OwnerElem { etype, min, max, len: 0 }),
            "cold" => out.push(OwnerElem { etype, min, max, len: dur }),
            "pois" => out.push(OwnerElem { etype, min: 10 * min, max: 10 * max, len: 2 * dur }),
            other => notes.push(format!("El1 {other} {min}..{max} length {dur} of mode {mode} UNRESOLVED (no such stat on the character side), not applied")),
        }
    }
    (out, notes)
}

/// The elemental ranges of a missile: SOURCE `MISSILE_CalculateDamageData`: the row's own `EType` range
/// ([`elem_range`]), plus the owner's elemental stats for a row with `SrcDamage` (`MISSILE_AddStatsToDamage(owner,
/// 8)`: fire / lightning / magic / cold `<< 8`, poison and lengths unshifted), then `MISSILE_CalculateFinalDamage`
/// (x `SrcDamage` / 128 when it is not 128; the poison length is not scaled). In the roll order of
/// `MISSMODE_FillDamageParams`. The row's own length is [`elem_len`].
pub fn missile_elems(d: &MissileDamage, level: i32, owner: &[OwnerElem]) -> Result<Vec<ElemRange>, String> {
    fn add(out: &mut Vec<ElemRange>, t: &str, r: [i32; 2], len: i32) {
        match out.iter_mut().find(|e| e.etype == t) {
            Some(e) => {
                e.range256[0] += r[0];
                e.range256[1] += r[1];
                e.len += len;
            }
            None => out.push(ElemRange { etype: t.to_string(), range256: r, len }),
        }
    }
    let mut out = Vec::new();
    if let Some((t, r)) = elem_range(d, level)? {
        add(&mut out, &t.to_ascii_lowercase(), r, elem_len(d, level));
    }
    if d.src_damage != 0 {
        for o in owner {
            let sh = if o.etype == "pois" { 0 } else { 8 };
            add(&mut out, &o.etype, [o.min << sh, o.max << sh], o.len);
        }
        if d.src_damage != 128 {
            for e in &mut out {
                e.range256 = e.range256.map(|v| d.src_damage * v / 128);
                if e.etype == "cold" {
                    e.len = d.src_damage * e.len / 128;
                }
            }
        }
    }
    out.sort_by_key(|e| MISSILE_ELEM_ORDER.iter().position(|t| *t == e.etype).unwrap_or(MISSILE_ELEM_ORDER.len()));
    Ok(out)
}

/// SOURCE `MISSILE_GetElementalLength`: `ELen` at level 0 or below; else `ELen` + the level steps of `ELevLen1`
/// (levels 2-8), `ELevLen2` (9-16) and `ELevLen3` (from 17).
pub fn elem_len(d: &MissileDamage, level: i32) -> i32 {
    let l = d.e_lev_len;
    if level <= 0 {
        d.e_len
    } else if level > 16 {
        7 * l[0] + (level - 16) * l[2] + 8 * l[1] + d.e_len
    } else if level > 8 {
        7 * l[0] + (level - 8) * l[1] + d.e_len
    } else {
        l[0] * (level - 1) + d.e_len
    }
}

/// What the event frame of a monster skill did ([`MonsterMissiles::cast_skill`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillDo {
    /// The skill's missile was launched (Seam B flight `serial`).
    Missile { serial: u64, missile: String },
    /// The srvdofunc is not a missile route of this module (the caller dispatches it).
    NotMissile { srvdofunc: i32 },
    /// Nothing happened (why, also printed).
    Withheld(String),
}

/// How a monster missile ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndKind {
    /// The handler took the character and removed the missile.
    Player,
    Monster(crate::corpse::LivingHandle),
    Companion(u64),
    Barrier,
    RangeEnd,
}

/// The end of one flight.
#[derive(Clone, Debug, PartialEq)]
pub struct FlightEnd {
    /// 25 Hz tick of the end (tick 1 = the first step) and its age (tick / 25 s).
    pub tick: u32,
    pub age_s: f32,
    pub kind: EndKind,
    pub cell: [i64; 2],
    /// The SOURCE damage roll at a character end (1/256 hit points, every type), applied by Seam A.
    pub roll256: Option<i32>,
    /// The elemental rolls (SOURCE order; `roll256` holds the physical roll + fire / lightning / magic / cold; poison
    /// is carried, not applied).
    pub elem256: Vec<crate::map_player_hit::ElemPart>,
}

/// State shared between the flight and its drawn missile.
#[derive(Debug, Default)]
pub struct FlightShared {
    end_s: Mutex<Option<f32>>,
    pub(crate) root_rotation: Option<[f32; 4]>,
}

impl FlightShared {
    pub(crate) fn with_root(root_rotation: Option<[f32; 4]>) -> Self {
        Self { root_rotation, ..Default::default() }
    }
    /// The age (s) at which the flight ended; None while it flies.
    pub fn end_s(&self) -> Option<f32> {
        self.end_s.lock().ok().and_then(|g| *g)
    }
    pub(crate) fn set_end(&self, s: f32) {
        if let Ok(mut g) = self.end_s.lock() {
            g.get_or_insert(s);
        }
    }
}

/// One launch, for the drawn missile (cast drains these).
#[derive(Clone, Debug)]
pub struct Launch {
    pub serial: u64,
    pub unit: UnitId,
    pub monstats: String,
    pub missile: String,
    pub plan_key: u32,
    /// World position of the launch (the monster's ground position at its shoot frame).
    pub origin: [f32; 3],
    /// Floor-plane unit direction (world x, 0, z).
    pub dir: [f32; 3],
    pub speed_world_per_s: f32,
    /// Range in seconds.
    pub life_s: f32,
    pub shared: Arc<FlightShared>,
    /// Policy lines printed with the first drawn missile of the row.
    pub policies: Vec<String>,
}

/// The to-hit rolls of a monster missile: SOURCE `SUNITDMG_IsHitSuccessful(owner, unit, missile TOHIT, 1)` at a
/// character contact through Seam A (`map_player_hit`); other units and an off Seam A always hit.
struct SeamAHit<'a> {
    defender: Option<(i32,i32)>,
    attacker_seed: Option<&'a Mutex<D2Seed>>,
    owner: UnitId,
    monstats: &'a str,
    missile: &'a str,
    owner_level: i32,
    owner_to_hit: i32,
    map_seed: u64,
}

impl HitRolls for SeamAHit<'_> {
    fn to_hit(&mut self, to_hit_stat: i32, unit: &TargetUnit) -> bool {
        if unit.kind != UnitType::Player {
            return self.defender.is_some_and(|(armor,level)| {
                let chance = crate::map_player_hit::chance_to_hit(self.owner_to_hit + to_hit_stat, 0, armor, self.owner_level, level);
                self.attacker_seed.is_some_and(|rng| crate::map_player_hit::roll_to_hit(
                    &mut rng.lock().unwrap_or_else(|e|e.into_inner()), chance))
            });
        }
        crate::map_player_hit::with_player(self.map_seed, |p| p.missile_to_hit(self.owner, self.monstats, self.missile, self.owner_level, to_hit_stat, self.owner_to_hit)).unwrap_or(true)
    }
}

/// One flying monster missile (the unit side).
struct CurseAim {
    converted_pair: bool,
    target: crate::corpse::LivingHandle,
    owner_life: crate::corpse::LivingHandle,
    attacker_seed: Arc<Mutex<D2Seed>>,
    tables: Arc<Tables>,
    pass: Vec<(i32,Vec<crate::map_player_hit::ElemPart>)>,
}

pub struct MonsterFlight {
    curse_aim: Option<CurseAim>,
    #[cfg(feature = "map-viewer")]
    companion_fire: Option<FireSource>,
    pub serial: u64,
    pub owner: UnitId,
    pub monstats: String,
    pub row: Arc<MissileRow>,
    pub level: i32,
    tracer: MissileTracer,
    state: MissileUnitState,
    frame0: u64,
    age_s: f32,
    damage: Result<[i32; 2], String>,
    /// The elemental ranges ([`missile_elems`]).
    elems: Vec<ElemRange>,
    to_hit: i32,
    seed: D2Seed,
    /// The owner's monstats Level (Seam A to-hit) and the map seed (Seam A seed streams).
    owner_level: i32,
    map_seed: u64,
    pub end: Option<FlightEnd>,
    /// Character contacts the handler ran on (a removing one ends the flight).
    pub player_hits: u32,
    shared: Arc<FlightShared>,
    /// The missile's STAT_DAMAGEPERCENT from the owner (unique mod strong on a SrcDamage row).
    dmg_pct: i32,
    /// Damage rolls of character contacts that did not remove the missile (a row without `CollideKill`, coldunique):
    /// the step applies them through Seam A.
    pass_hits: Vec<(i32, Vec<crate::map_player_hit::ElemPart>)>,
}

#[cfg(feature = "map-viewer")]
struct FireSource {
    seed: Arc<Mutex<D2Seed>>,
    crit: i32,
    class: u8,
}

/// SOURCE `MISSMODE_FillDamageParams` with a target: physical += max(damage percent, -90) x physical / 100.
pub fn missile_dmg_pct(phys256: i32, pct: i32) -> i32 {
    if pct == 0 {
        return phys256;
    }
    phys256 + (pct.max(-90) * phys256) / 100
}

impl MonsterFlight {
    fn advance_combat(&mut self, age: f32, grid: &CollisionGrid, reg: &mut UnitRegistry, player: [f32;3]) -> Option<FlightEnd> {
        if self.curse_aim.is_none() { return self.advance(age, grid, reg, player); }
        while self.age_s < age && self.end.is_none() {
            let next = age.min((self.tracer.tick + 1) as f32 / HZ);
            let end = self.advance(next, grid, reg, player);
            let aim = self.curse_aim.as_mut().unwrap();
            let mut hits = std::mem::take(&mut aim.pass);
            if let Some(FlightEnd { kind: EndKind::Monster(_), roll256: Some(roll), elem256, .. }) = &end {
                hits.push((*roll, elem256.clone()));
            }
            for (roll, parts) in hits {
                let Some(target) = crate::corpse::resolve_actor(reg, aim.target) else { continue };
                let owner = crate::corpse::resolve_actor(reg, aim.owner_life);
                if (aim.converted_pair && !owner.is_some_and(|u| u.converted() != target.converted()))
                    || (target.converted() && owner.is_some_and(|u| u.converted())) { continue; }
                let mut channels = [0i32;6];
                channels[0] = roll - crate::map_player_hit::direct_sum(&parts);
                let mut poison_len = 0;
                for part in parts {
                    let index = match part.etype.as_str() { "mag"=>1, "fire"=>2, "ltng"=>3, "cold"=>4, "pois"=>5, _=>continue };
                    channels[index] = channels[index].saturating_add(part.dmg256);
                    if index == 5 { poison_len = poison_len.max(part.len); }
                }
                let crit = aim.tables.monsters.get(&self.monstats).is_some_and(|m| crate::map_player_hit::roll_crit(
                    &mut aim.attacker_seed.lock().unwrap_or_else(|e| e.into_inner()),m.crit));
                if crit {
                    for d in &mut channels { *d = d.saturating_mul(2); }
                }
                reg.hostile_contact_packet(aim.owner_life, aim.target, Some(&self.row.name), channels, poison_len,None,crit);
            }
            if end.is_some() { return end; }
        }
        None
    }
    fn owner_ref(&self) -> UnitRef {
        UnitRef { kind: UnitType::Monster, id: self.owner as u32 }
    }

    /// The units the missile can meet this tick: the character (hostile to a monster owner), then every registry unit
    /// in id order (not hostile to a monster owner: SOURCE `SUNIT_AreUnitsHostile` between two monsters; the owner
    /// itself is in the list and the guards skip it).
    fn targets(r: &UnitRegistry, player: [f32; 3], selected: Option<crate::corpse::LivingHandle>) -> Vec<TargetUnit> {
        let mut v = Vec::with_capacity(r.units().len() + 1);
        let mut p = TargetUnit::player(PLAYER_ID, cell_of(world_to_q16(player[0], player[2])));
        p.hostile_to_owner = true;
        if selected.is_none() { v.push(p); }
        for u in r.units() {
            let mut t = TargetUnit::monster(u.id as u32, cell_of(world_to_q16(u.pos[0], u.pos[2])), u.size[0].min(255) as u8);
            t.alive = u.live();
            t.hostile_to_owner = selected.is_some_and(|h| h.id == u.id && h.life_generation == u.life_generation && u.targetable());
            v.push(t);
        }
        v
    }

    /// Runs every 25 Hz tick due by flight age `age_s` on `grid` against the character at `player` and the units of
    /// `r`. Returns the end when it happened in these ticks.
    pub fn advance(&mut self, age_s: f32, grid: &CollisionGrid, r: &UnitRegistry, player: [f32; 3]) -> Option<FlightEnd> {
        self.advance_targets(age_s, grid, r, player, &[])
    }

    fn advance_targets(&mut self, age_s: f32, grid: &CollisionGrid, r: &UnitRegistry,
        player: [f32; 3], pets: &[(u64, TargetUnit)]) -> Option<FlightEnd> {
        self.age_s = age_s;
        let due = (age_s.max(0.0) * HZ + 1e-4).floor() as u32;
        while self.end.is_none() && self.tracer.tick < due {
            let mut list = Self::targets(r, player, self.curse_aim.as_ref().map(|c| c.target));
            if r.unit(self.owner).is_some_and(|actor| actor.converted()) {
                list.retain(|t| t.kind != UnitType::Player);
            } else {
                list.extend(pets.iter().map(|(_, t)| t.clone()));
            }
            let row = self.row.clone();
            let owner = self.owner_ref();
            let defender = self.curse_aim.as_ref().and_then(|c| {
                let u = crate::corpse::resolve_actor(r, c.target)?;
                c.tables.target_defense(r, u)
            });
            let rolls = SeamAHit { defender, attacker_seed: self.curse_aim.as_ref().map(|c| c.attacker_seed.as_ref()),
                owner: self.owner, monstats: &self.monstats, missile: &row.name, owner_level: self.owner_level, owner_to_hit: self.to_hit, map_seed: self.map_seed };
            let mut contact = UnitContact::new(&row, &mut list, Some(owner), rolls);
            contact.state = self.state.clone();
            contact.frame0 = self.frame0;
            contact.frames_left = self.tracer.frame - 1;
            let out = {
                let mut p = |q: UnitQuery| contact.probe(q);
                self.tracer.tick(grid, Some(&mut p))
            };
            self.state = contact.state.clone();
            let outcomes = std::mem::take(&mut contact.outcomes);
            drop(contact);
            let tick = self.tracer.tick;
            let cell = cell_of(self.tracer.pos);
            let mut end = None;
            for o in outcomes.into_iter().filter(|o| o.guard.is_none()) {
                let kind = if o.unit.kind == UnitType::Player {
                    self.player_hits += 1;
                    EndKind::Player
                } else if let Some(c) = self.curse_aim.as_ref().filter(|c| o.unit.kind == UnitType::Monster && u64::from(o.unit.id) == c.target.id) {
                    EndKind::Monster(c.target)
                } else if let Some((id, _)) = pets.iter().find(|(_, t)| o.unit.kind == UnitType::Monster && t.id == o.unit.id) {
                    EndKind::Companion(*id)
                } else { continue };
                // SOURCE `MISSMODE_FillDamageParams`: the physical roll, then the fire / magic / lightning / cold /
                // poison rolls in that order, each `MISSMODE_RollDamageValue` (0 without both ends > 0, no seed use).
                let (roll, elem256) = if o.damage {
                    match self.damage.as_ref() {
                        Ok(r) => {
                            let phys = roll_damage256(&mut self.seed, *r);
                            let mut parts = Vec::new();
                            for e in &self.elems {
                                parts.push(crate::map_player_hit::ElemPart { etype: e.etype.clone(), dmg256: roll_damage256(&mut self.seed, e.range256), len: e.len });
                            }
                            let physical256 = missile_dmg_pct(phys, self.dmg_pct);
                            #[cfg(feature = "map-particles")]
                            if self.monstats == "quillrat1" && self.row.name == "spike1" && crate::classfx::sweep_on() {
                                println!("906 classes battle cry ranged roll {}", serde_json::json!({
                                    "unit": self.owner, "serial": self.serial, "launch_tick": self.frame0,
                                    "contact_tick": self.frame0 + u64::from(tick), "src_damage": self.row.src_damage,
                                    "percent": self.dmg_pct, "raw_physical256": phys, "physical256": physical256,
                                    "elemental256": crate::map_player_hit::direct_sum(&parts),
                                }));
                            }
                            (Some(physical256 + crate::map_player_hit::direct_sum(&parts)), parts)
                        }
                        Err(_) => (None, Vec::new()),
                    }
                } else {
                    (None, Vec::new())
                };
                if o.removed {
                    end = Some(FlightEnd { tick, age_s: tick as f32 / HZ, kind, cell: o.cell, roll256: roll, elem256 });
                    break;
                }
                // SOURCE: the contact handler damaged the character and the missile flies on (no CollideKill).
                if let Some(v) = roll {
                    if let Some(c) = &mut self.curse_aim { c.pass.push((v,elem256)); }
                    else { self.pass_hits.push((v, elem256)); }
                }
            }
            if end.is_none() {
                if let TickOutcome::Ended(c) = out {
                    let kind = match c.end {
                        End::Barrier(_) => Some(EndKind::Barrier),
                        End::RangeEnd { .. } => Some(EndKind::RangeEnd),
                        End::Unit(_) => None,
                    };
                    end = kind.map(|kind| FlightEnd { tick, age_s: tick as f32 / HZ, kind, cell, roll256: None, elem256: Vec::new() });
                }
            }
            if let Some(e) = &end {
                self.tracer.done = true;
                self.shared.set_end(e.age_s);
                self.end = end.clone();
                return end;
            }
        }
        None
    }
}

/// Counters per monstats kind.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct MissileStats {
    pub launches: u64,
    /// Quill Rat `aip3` extra spikes (in `launches` too).
    pub extra: u64,
    pub withheld_off: u64,
    pub withheld_tables: u64,
    pub withheld_grid: u64,
    /// SOURCE: no missile for a target 100+ sub-tiles away on an axis.
    pub too_far: u64,
    pub ended_player: u64,
    pub ended_monster: u64,
    pub ended_barrier: u64,
    pub ended_range: u64,
    /// The SOURCE damage rolls of the character ends (1/256 hit points), not applied.
    pub rolled256: i64,
}

/// The monster missiles of the viewer (owned by the AI, `MonsterAi::missiles`).
pub struct MonsterMissiles {
    curse_seeds: BTreeMap<(UnitId,u64),Arc<Mutex<D2Seed>>>,
    pub on: bool,
    tables: Option<Arc<Tables>>,
    /// Test grid; None = the plan collision grid (castapi).
    pub grid: Option<Arc<CollisionGrid>>,
    flights: Vec<MonsterFlight>,
    launched: Vec<Launch>,
    serial: u64,
    map_seed: u64,
    announced: BTreeSet<String>,
    pub stats: BTreeMap<String, MissileStats>,
    /// Every flight end (kept for the session report and the tests).
    pub ends: Vec<(u64, String, FlightEnd)>,
    /// Character contacts of missiles that flew on: (serial, missile, damage roll 1/256).
    pub pass_hits: Vec<(u64, String, i32)>,
    /// The unique mod missiles of dying / damaged uniques ([`umod`]).
    umod: umod::UmodState,
}

impl MonsterMissiles {
    pub(crate) fn launch_cursor(&self) -> u64 { self.serial }

    fn shooter_seed(&mut self, r: &UnitRegistry, actor: &crate::map_units::Unit) -> Arc<Mutex<D2Seed>> {
        self.curse_seeds.retain(|&(id, life), _| r.unit(id).is_some_and(|u| u.live() && u.life_generation == life));
        self.curse_seeds.entry((actor.id, actor.life_generation)).or_insert_with(|| Arc::new(Mutex::new(
            D2Seed::for_unit(self.map_seed ^ crate::map_player_hit::ATTACKER_SEED_STREAM, actor.id)))).clone()
    }

    pub(crate) fn bind_launched_target(&mut self, since: u64, r: &UnitRegistry, owner: u64, target: Option<crate::corpse::LivingHandle>) {
        let (Some(target), Some(actor)) = (target,r.unit(owner)) else { return };
        let Some(tables) = self.tables() else { return };
        let attacker_seed = self.shooter_seed(r, actor);
        for f in self.flights.iter_mut().rev().take_while(|f| f.serial > since).filter(|f| f.owner == owner) {
            let owner_life = crate::corpse::LivingHandle { id:owner,life_generation:actor.life_generation };
            f.curse_aim = Some(CurseAim { converted_pair: r.conversion_opponents(actor, target), target, owner_life, attacker_seed:attacker_seed.clone(), tables:tables.clone(), pass:Vec::new() });
        }
    }
    pub fn new(map_seed: u64) -> Self {
        Self { curse_seeds:BTreeMap::new(), on: on(), tables: None, grid: None, flights: Vec::new(), launched: Vec::new(), serial: 0, map_seed, announced: BTreeSet::new(), stats: BTreeMap::new(), ends: Vec::new(), pass_hits: Vec::new(), umod: Default::default() }
    }
    /// Test / host tables (else the ones the cast start noted).
    pub fn with_tables(mut self, t: Tables) -> Self {
        self.tables = Some(Arc::new(t));
        self
    }
    pub(crate) fn use_shared_tables(&mut self, tables: Arc<Tables>) {
        self.tables = Some(tables);
    }
    fn tables(&mut self) -> Option<Arc<Tables>> {
        if self.tables.is_none() {
            self.tables = global_tables();
        }
        self.tables.clone()
    }
    fn grid(&self) -> Option<Arc<CollisionGrid>> {
        if let Some(g) = &self.grid {
            return Some(g.clone());
        }
        #[cfg(feature = "map-particles")]
        {
            crate::map_particles::castapi::collision()
        }
        #[cfg(not(feature = "map-particles"))]
        {
            None
        }
    }
    /// The AI may start a missile attack with `missile` (on, and the row is installed).
    pub fn ready(&mut self, missile: &str) -> bool {
        self.on && !missile.is_empty() && self.tables().is_some_and(|t| t.missiles.contains_key(missile))
    }
    /// The map seed (Seam A seed streams).
    pub fn map_seed(&self) -> u64 {
        self.map_seed
    }
    /// The launch tables (Seam A reads the monster mode stats from them).
    pub fn launch_tables(&mut self) -> Option<Arc<Tables>> {
        self.tables()
    }
    /// Live flights.
    pub fn flying(&self) -> usize {
        self.flights.len()
    }
    /// The launches since the last call (the drawn missiles).
    pub fn drain_launched(&mut self) -> Vec<Launch> {
        std::mem::take(&mut self.launched)
    }

    /// The shoot frame of unit `id` in attack `mode` (the action frame of its clip): SOURCE
    /// `MONSTERMODE_UpdateAttackOrSkill`. Returns true when the mode has a missile (the melee hit is then not done),
    /// whether or not one could be launched. `aip3` is the kind's AI param 3 (Quill Rat extra spikes).
    pub fn shoot(&mut self, r: &UnitRegistry, kind: &UnitKind, id: UnitId, mode: UnitMode, player: [f32; 3], aip3: i32) -> bool {
        let slot = match mode {
            UnitMode::Attack1 => 0,
            UnitMode::Attack2 => 1,
            _ => return false,
        };
        let missile = kind.missiles[slot].clone();
        if missile.is_empty() {
            return false;
        }
        let stats_key = kind.monstats.clone();
        if !self.on {
            self.stats.entry(stats_key).or_default().withheld_off += 1;
            return true;
        }
        let Some(t) = self.tables() else {
            self.stats.entry(stats_key).or_default().withheld_tables += 1;
            println!("906 path monster missile {} {missile} WITHHELD (missile tables not loaded)", kind.monstats);
            return true;
        };
        let Some((row, d)) = t.missiles.get(&missile).cloned() else {
            self.stats.entry(stats_key).or_default().withheld_tables += 1;
            println!("906 path monster missile {} {missile} WITHHELD (row not in the packed list {MISSILES:?})", kind.monstats);
            return true;
        };
        let Some(grid) = self.grid() else {
            self.stats.entry(stats_key).or_default().withheld_grid += 1;
            println!("906 path monster missile {} {missile} WITHHELD (no plan collision grid)", kind.monstats);
            return true;
        };
        let Some(u) = r.unit(id).cloned() else { return true };
        let mon = t.monsters.get(&kind.monstats.to_ascii_lowercase()).cloned();
        let level = missile_level(t.skill_bonus);
        let origin = u.pos;
        let target = [player[0], player[1], player[2]];
        self.launch(r, &grid, &t, &row, &d, mon.as_ref(), slot, id, &kind.monstats, origin, target, level, false, None);
        // SOURCE: a Quill Rat (base id quillrat1) fires aip3 more spikes at the target +-5 sub-tiles, level 1.
        if mon.as_ref().is_some_and(|m| m.base_id.eq_ignore_ascii_case("quillrat1")) && aip3 > 0 {
            let mut seed = D2Seed { lo: SEIS, hi: id as u32 };
            let (mut ox, mut oy) = (5i64, 5i64);
            let tc = cell_of(world_to_q16(player[0], player[2]));
            for _ in 0..aip3 {
                if seed.roll() as u32 & 1 != 0 {
                    ox = -ox;
                }
                if seed.roll() as u32 & 1 != 0 {
                    oy = -oy;
                }
                // The path target point is a sub-tile: its centre in world units (2 HD per sub-tile).
                let p = [(2 * (tc[0] + ox) + 1) as f32, player[1], (2 * (tc[1] + oy) + 1) as f32];
                self.launch(r, &grid, &t, &row, &d, mon.as_ref(), slot, id, &kind.monstats, origin, p, 1, true, None);
            }
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn launch(&mut self, r: &UnitRegistry, grid: &Arc<CollisionGrid>, t: &Tables, row: &MissileRow, d: &MissileDamage, mon: Option<&MonsterDamage>, slot: usize, id: UnitId, monstats: &str, origin: [f32; 3], target: [f32; 3], level: i32, extra: bool, skill: Option<&SkillRow>) -> Option<u64> {
        let _ = grid;
        // A unique mod ring missile (umod): its own velocity and creation text, no owner mode stats.
        let ring = self.umod.ring_next.take();
        let st = self.stats.entry(monstats.to_string()).or_default();
        // SOURCE (Missiles.cpp): sub-tile positions; a target on the owner's sub-tile becomes (+1, +1); 100 or more
        // sub-tiles on an axis: no missile.
        let Some((dir, aim)) = monster_aim(origin, target) else {
            st.too_far += 1;
            return None;
        };
        let vel = ring.as_ref().and_then(|g| g.vel).unwrap_or_else(|| missile_vel(d, level));
        let range = missile_range(d, level);
        let mut frow = row.clone();
        frow.vel = vel;
        frow.range = range;
        let frow = Arc::new(frow);
        let start = world_to_q16(origin[0], origin[2]);
        let tracer = MissileTracer::new(&frow, start, aim, None, UnknownPolicy::Block);
        let owner = UnitRef { kind: UnitType::Monster, id: id as u32 };
        let mut state = MissileUnitState::new(&frow, Some(owner));
        let (omin, omax, oth) = match mon {
            Some(m) => owner_stats(t, m, slot),
            None => (0, 0, 0),
        };
        // SOURCE `Skills.cpp` (missile params): a monster's TOHIT becomes the missile's TOHIT (`nAttBonus`) when it is
        // not 0; the collision passes it to `SUNITDMG_IsHitSuccessful` for a row with `ToHit` (Seam A).
        state.to_hit_stat = oth;
        let converted_level_delta = r.unit(id).filter(|u| u.converted()).map_or(0, |u| u.level_add);
        let owner_level = mon.map_or(1, |m| (m.level + converted_level_delta).max(1));
        let mut damage = match mon {
            Some(_) => damage_range(d, level, omin, omax),
            None => Err(format!("monstats has no row {monstats}")),
        };
        self.serial += 1;
        let serial = self.serial;
        let mut seed = D2Seed::for_unit(self.map_seed ^ MISSILE_SEED_STREAM, serial);
        // SOURCE MonsterMode El columns of the owner's mode (A1 / A2 action modes; a sequence skill plays mode SQ,
        // HYPOTHESIS from AITACTICS_UseSequenceSkill); HOST: the Pct roll on the missile seed at the launch.
        let mode_code = match skill {
            Some(s) => mon
                .and_then(|m| m.skills.iter().position(|k| k.eq_ignore_ascii_case(&s.skill)).map(|i| m.sk_modes[i].clone()))
                .map(|md| if md.to_ascii_lowercase().starts_with("seq_") { "SQ".to_string() } else { md })
                .unwrap_or_default(),
            None => format!("A{}", slot + 1),
        };
        let (mut owner_elems, mut elem_notes) = match (mon, &ring) {
            (Some(m), None) => owner_elem(t, m, &mode_code, &mut seed),
            _ => (Vec::new(), Vec::new()),
        };
        // SOURCE `MISSILE_SetDamageStats` of a SrcDamage row: the owner's stats join the missile damage
        // (`MISSILE_AddStatsToDamage`: the unique mod elemental stats; STAT_DAMAGEPERCENT into the missile's damage
        // percent, applied to the physical roll at the hit by `MISSMODE_FillDamageParams`, at least -90).
        // HOST POLICY: a spectral hit element is rolled at the launch on the missile seed (SOURCE: at the mode start).
        let curse = if d.src_damage != 0 { r.monster_curse(id) } else { None };
        let curse_pct = curse.map_or(0, |state| state.damage_pct);
        #[cfg(feature = "map-particles")]
        if monstats == "quillrat1" && d.name == "spike1" && crate::classfx::sweep_on() {
            println!("906 classes battle cry ranged launch {}", serde_json::json!({
                "unit": id, "serial": serial, "launch_tick": r.frame, "src_damage": d.src_damage,
                "percent": curse_pct, "active_until": curse.map(|state| state.expire),
            }));
        }
        let mut dmg_pct = curse_pct + if d.src_damage != 0 { r.unit(id).map_or(0, |u| u.converted_might(r.frame)) } else { 0 };
        if let (Some(m), Some(u), true) = (mon, crate::map_player_hit::unit_umods(id), d.src_damage != 0) {
            let s = crate::map_player_hit::umod_stats(t, &u, u.level.unwrap_or(m.level));
            let roll = s.spectral.map(|_| seed.roll() as u32 % 5);
            owner_elems = crate::map_player_hit::merge_umod_elems(&owner_elems, &s, roll);
            dmg_pct += s.dmg_pct;
            let spectral = roll.map_or(String::new(), |r| format!(", spectral element {}", ["fire", "ltng", "mag", "cold", "pois"][r as usize]));
            elem_notes.push(format!("owner umods {:?} (unique {}): damage {} %{spectral}", u.mods, u.unique, s.dmg_pct));
        }
        if let Some(curse) = curse {
            elem_notes.push(format!("owner {}: physical damage {curse_pct} %", curse.kind.name()));
        }
        // SOURCE `MISSILE_GetMinElemDamage` / `MISSILE_GetMaxElemDamage` (EType, EMin / EMax + MinELev / MaxELev) and
        // the owner's elemental stats of a SrcDamage row.
        let elems = match missile_elems(d, level, &owner_elems) {
            Ok(e) => e,
            Err(x) => {
                damage = Err(x);
                Vec::new()
            }
        };
        st.launches += 1;
        if extra {
            st.extra += 1;
        }
        let shared = Arc::new(FlightShared::default());
        let speed = speed_world_per_s(vel);
        let life_s = range as f32 / HZ;
        let first = self.announced.insert(format!("{monstats}/{}", d.name));
        let how = if let Some(g) = &ring { g.how.clone() } else { match skill {
            Some(s) if skill_route(s) == SkillRoute::ChainA => format!(
                "SOURCE SKILLS_SrvDo{:03} ({}, skills.txt srvmissilea {} + monstats chain id {}) / SKILLS_CreateMissileAtOffset / MISSILES_CreateMissileFromParams: {} at the sequence event frame, skill level {level} (monstats Sk<n>lvl + MonsterSkillBonus {}), owner stats of the A1 slot (SOURCE MonsterMode: the sequence mode takes the A1 branch)",
                s.srvdofunc,
                s.skill,
                s.srvmissilea,
                mon.map_or(0, |m| m.chain_id),
                d.name,
                t.skill_bonus
            ),
            Some(s) if skill_route(s) == SkillRoute::Spray => format!(
                "SOURCE SKILLS_SrvSt46_AndrialSpray (the target sub-tile at the cast start) / SKILLS_SrvDo088_AndrialSpray ({}, skills.txt srvmissilea {}): one {} per event frame of the sequence from the caster toward caster + D2Common_11055(origin entry of D2Common_11053(PATH_ComputeDirection to the target) & 7) + the spray entry of frame - 4 (clamped 0..8), MISSILES_CreateMissileFromParams flags 0x20, skill level {level} (monstats Sk<n>lvl + MonsterSkillBonus {})",
                s.skill,
                s.srvmissilea,
                d.name,
                t.skill_bonus
            ),
            Some(s) if skill_route(s) == SkillRoute::QuickStrike => format!(
                "SOURCE SKILLS_SrvSt50_QuickStrike / SKILLS_SrvDo092_QuickStrike ({}, skills.txt srvmissilea {}) / SKILLS_CreateMissileAtOffset / MISSILES_CreateMissileFromParams: {} at the sequence event frame toward the target, skill level {level} (monstats Sk<n>lvl + MonsterSkillBonus {}), owner stats of the A1 slot",
                s.skill,
                s.srvmissilea,
                d.name,
                t.skill_bonus
            ),
            Some(s) => format!(
                "SOURCE SKILLS_SrvDoFunc generic route ({}: srvdofunc {} = no function, skills.txt srvmissile {}, no lob flag) / SKILLS_CreateMissileAtOffset / MISSILES_CreateMissileFromParams: {} at the action frame of mode {mode_code}, skill level {level} (monstats Sk<n>lvl + MonsterSkillBonus {})",
                s.skill,
                s.srvdofunc,
                s.srvmissile,
                d.name,
                t.skill_bonus
            ),
            None => format!("SOURCE MONSTERMODE_UpdateAttackOrSkill / SKILLS_CreateMissileAtOffset / MISSILES_CreateMissileFromParams: {} at the A{} action frame, level {level} (MonsterSkillBonus {} + 1)", d.name, slot + 1, t.skill_bonus),
        } };
        let rule = format!(
            "{how}, Vel {} + {level} x VelLev {} / 8 = {vel}, Range {range}, CollideType {}, Size {}, owner = the monster (LastCollide {}, other monsters not hostile); damage {:?} /256 (owner A{}MinD/MaxD x monlvl DM: {omin}..{omax}, to-hit {oth}){}; HOST: Normal, one player, aim trunc(4096 x dir to the target position), missile seed host stream, the character contact rolls the SOURCE to-hit and applies the blow through Seam A (map_player_hit; with D2R_PLAYER_DAMAGE=0 every contact counts as a hit and nothing is applied); off {MONSTER_MISSILES_ENV}=0{}; NOT approved by the user",
            d.vel,
            d.vel_lev,
            frow.collide_type,
            frow.size,
            frow.last_collide,
            damage,
            slot + 1,
            if elems.is_empty() {
                String::new()
            } else {
                format!(
                    "; elements {} /256 (SOURCE EMin / EMax + MinELev / MaxELev level bonus << HitShift {}, plus the owner's monstats El columns of mode {mode_code} for a SrcDamage row)",
                    elems.iter().map(|e| format!("{} {:?}{}", e.etype, e.range256, if e.len > 0 { format!(" length {}", e.len) } else { String::new() })).collect::<Vec<_>>().join(", "),
                    d.hit_shift
                )
            },
            if skill.is_some() { format!(", skill casts {MONSTER_SKILLS_ENV}=0") } else { String::new() }
        );
        println!(
            "906 path monster missile launch {serial}: unit {id} {monstats} {}{} frame {} from [{:.1}, {:.1}] dir [{:.3}, {:.3}] to [{:.1}, {:.1}]{}{}",
            d.name,
            match skill {
                Some(s) => format!(" (skill {} level {level})", s.skill),
                None if extra => " (Quill Rat aip3 extra spike)".to_string(),
                None => String::new(),
            },
            r.frame,
            origin[0],
            origin[2],
            dir[0],
            dir[2],
            target[0],
            target[2],
            if elem_notes.is_empty() { String::new() } else { format!("; El: {}", elem_notes.join("; ")) },
            if first { format!("; {rule}") } else { String::new() }
        );
        #[cfg(feature = "map-viewer")]
        let companion_fire = r.unit(id).zip(mon).and_then(|(u, m)| {
            (u.class == crate::map_units::UnitClass::Normal && u.umods.is_empty()
                && !r.curse_neutral(id) && d.src_damage == 0 && d.etype == "fire"
                && damage.is_ok() && !elems.is_empty() && elems.iter().all(|e| e.etype == "fire")
                && frow.collide_kill && !(frow.pierce && state.owner_has_pierce && state.pierce_index != 0)
                && !frow.to_hit && frow.srv_hit_func == 0)
                .then(|| FireSource { seed: self.shooter_seed(r, u), crit: m.crit, class: d.hit_class })
        });
        self.flights.push(MonsterFlight { curse_aim:None, #[cfg(feature = "map-viewer")] companion_fire, serial, owner: id, monstats: monstats.to_string(), row: frow, level, tracer, state, frame0: r.frame, age_s: 0.0, damage, elems, to_hit: oth, seed, owner_level, map_seed: self.map_seed, end: None, player_hits: 0, shared: shared.clone(), dmg_pct, pass_hits: Vec::new() });
        self.launched.push(Launch { serial, unit: id, monstats: monstats.to_string(), missile: d.name.clone(), plan_key: plan_key(d.id), origin, dir, speed_world_per_s: speed, life_s, shared, policies: if first { vec![rule] } else { Vec::new() } });
        Some(serial)
    }

    /// The event frame of a monster skill (monster plays the `Sk<n>mode` sequence and calls this at its event
    /// frame): SOURCE `SKILLS_SrvDo085_UnholyBolt_ShamanFire` for the srvdofunc values of [`MISSILE_SRVDO`]: the
    /// `srvmissilea` row + the monstats chain id, launched from the unit toward `target` at skill level `level`, owner
    /// stats of the A1 slot. Other srvdofunc values come back as `NotMissile` (the caller dispatches them).
    #[allow(clippy::too_many_arguments)]
    pub fn cast_skill(&mut self, r: &UnitRegistry, monstats: &str, id: UnitId, skill: &str, level: i32, target: [f32; 3]) -> SkillDo {
        self.cast_skill_seq(r, monstats, id, skill, level, target, None)
    }

    /// [`Self::cast_skill`] with the sequence frame of the event (`UNITS_GetShiftedFrameMetrics`), which the
    /// spray route ([`SkillRoute::Spray`], called on every event frame of `seq_andarielspray`) needs; `target` is
    /// the cast's target position at the start (SOURCE `SKILLS_SrvSt46_AndrialSpray` keeps the target sub-tile).
    #[allow(clippy::too_many_arguments)]
    pub fn cast_skill_seq(&mut self, r: &UnitRegistry, monstats: &str, id: UnitId, skill: &str, level: i32, target: [f32; 3], seq_frame: Option<i32>) -> SkillDo {
        let withheld = |why: String| {
            println!("906 path monster skill {monstats} unit {id} {skill} WITHHELD ({why})");
            SkillDo::Withheld(why)
        };
        if !skills_on() {
            return withheld(format!("{MONSTER_SKILLS_ENV}=0"));
        }
        let Some(t) = self.tables() else { return withheld("missile tables not loaded".into()) };
        let Some(s) = t.skills.get(skill).cloned() else { return withheld(format!("skills.txt has no row {skill} (skills not loaded?)")) };
        let route = skill_route(&s);
        if let SkillRoute::Other(f) = route {
            return SkillDo::NotMissile { srvdofunc: f };
        }
        if !self.on {
            self.stats.entry(monstats.to_string()).or_default().withheld_off += 1;
            return withheld(format!("{MONSTER_MISSILES_ENV}=0"));
        }
        let missile = match t.skill_missile(monstats, skill) {
            Ok(m) => m,
            Err(e) => return withheld(e),
        };
        let Some((row, d)) = t.missiles.get(&missile).cloned() else {
            self.stats.entry(monstats.to_string()).or_default().withheld_tables += 1;
            return withheld(format!("{missile} not in the packed list {MISSILES:?}"));
        };
        let Some(grid) = self.grid() else {
            self.stats.entry(monstats.to_string()).or_default().withheld_grid += 1;
            return withheld("no plan collision grid".into());
        };
        let Some(u) = r.unit(id).cloned() else { return withheld("no such unit".into()) };
        let mon = t.monsters.get(&monstats.to_ascii_lowercase()).cloned();
        let target = match (route, seq_frame) {
            (SkillRoute::Spray, None) => return withheld(format!("{skill}: the spray route needs the sequence frame (SOURCE UNITS_GetShiftedFrameMetrics)")),
            (SkillRoute::Spray, Some(f)) => {
                let o = spray_offset(cell_of(world_to_q16(u.pos[0], u.pos[2])), cell_of(world_to_q16(target[0], target[2])), f);
                let w = q16_to_world([o[0] << 16, o[1] << 16]);
                [u.pos[0] + w[0], u.pos[1], u.pos[2] + w[1]]
            }
            _ => target,
        };
        match self.launch(r, &grid, &t, &row, &d, mon.as_ref(), 0, id, monstats, u.pos, target, level, false, Some(&s)) {
            Some(serial) => SkillDo::Missile { serial, missile },
            None => SkillDo::Withheld(format!("{missile}: target 100+ sub-tiles away (SOURCE: no missile)")),
        }
    }

    /// A monster skill can be cast through [`Self::cast_skill`]: skills on, missiles on, the skill's srvdofunc is a
    /// missile route and its missile for `monstats` is packed.
    pub fn skill_ready(&mut self, monstats: &str, skill: &str) -> bool {
        if !skills_on() || !self.on {
            return false;
        }
        let Some(t) = self.tables() else { return false };
        t.skills.get(skill).is_some_and(|s| !matches!(skill_route(s), SkillRoute::Other(_))) && t.skill_missile(monstats, skill).is_ok_and(|m| t.missiles.contains_key(&m))
    }

    /// One viewer frame of `dt` s: every flight runs its due 25 Hz ticks against the character at `player` and the
    /// units of `r`; ended flights print their line and leave.
    pub fn step(&mut self, r: &mut UnitRegistry, player: [f32; 3], dt: f32) {
        self.step_with_recipients(r, player, dt,
            #[cfg(feature = "map-viewer")] &crate::map_cows::companions::ROSTER);
    }

    pub(crate) fn step_with_recipients(&mut self, r: &mut UnitRegistry, player: [f32; 3], dt: f32,
        #[cfg(feature = "map-viewer")] roster: &Mutex<crate::map_cows::companions::Roster>) {
        // The unique mod missiles: deaths and hits of uniques since the last step, their due casts, the lightning bolts.
        self.umod_step(r, player, dt);
        if self.flights.is_empty() {
            return;
        }
        let Some(grid) = self.grid() else { return };
        let mut done = Vec::new();
        for (i, f) in self.flights.iter_mut().enumerate() {
            let age = f.age_s + dt.max(0.0);
            #[cfg(feature = "map-viewer")]
            if f.companion_fire.is_some() && f.curse_aim.is_none() {
                let mut roster = roster.lock().unwrap_or_else(|e| e.into_inner());
                let mut pets = Vec::new();
                // UnitContact takes u32 monster IDs. Reserve a collision-free suffix for
                // this trace and retain the full roster handle for the damage transaction.
                let mut next = u32::MAX;
                for c in roster.incoming_candidates() {
                    if crate::corpse::in_town(r, c.pos) { continue; }
                    while r.units().iter().any(|u| u.id as u32 == next) {
                        next -= 1;
                    }
                    let mut t = TargetUnit::monster(next, cell_of(world_to_q16(c.pos[0], c.pos[2])), c.size.min(255) as u8);
                    t.good_alignment = true;
                    pets.push((c.id, t));
                    next -= 1;
                }
                if let Some(end) = f.advance_targets(age, &grid, r, player, &pets) {
                    if let (EndKind::Companion(id), Some(roll)) = (end.kind, end.roll256) {
                        let source = f.companion_fire.as_ref().unwrap();
                        let crit = crate::map_player_hit::roll_crit(&mut source.seed.lock().unwrap_or_else(|e| e.into_inner()), source.crit);
                        let fire = crate::map_player_hit::direct_sum(&end.elem256);
                        let factor = if crit { 2 } else { 1 };
                        roster.fire_contact(id, Some(&f.row.name), (roll - fire).saturating_mul(factor),
                            fire.saturating_mul(factor), Some(source.class), crit);
                    }
                    done.push((i, end));
                }
                continue;
            }
            if let Some(e) = f.advance_combat(age, &grid, r, player) {
                done.push((i, e));
            }
        }
        self.deliver_pass_hits();
        for (i, e) in done.into_iter().rev() {
            let f = self.flights.remove(i);
            let st = self.stats.entry(f.monstats.clone()).or_default();
            match e.kind {
                EndKind::Player => st.ended_player += 1,
                EndKind::Monster(_) | EndKind::Companion(_) => st.ended_monster += 1,
                EndKind::Barrier => st.ended_barrier += 1,
                EndKind::RangeEnd => st.ended_range += 1,
            }
            if let Some(v) = e.roll256 {
                st.rolled256 += v as i64;
            }
            // Seam A: the blow of a character end (its to-hit roll ran at the contact).
            let applied = match (&e.kind, e.roll256) {
                (EndKind::Player, Some(v)) => crate::map_player_hit::with_player(self.map_seed, |p| p.missile_end(f.owner, &f.monstats, &f.row.name, f.owner_level, v, e.elem256.clone())).flatten(),
                _ => None,
            };
            let seam_a = match &applied {
                Some(h) => format!("applied by Seam A (hit seq {}, life {:.2} of {:.2}, get-hit {})", h.seq, h.life256 as f32 / 256.0, h.max256 as f32 / 256.0, h.recover),
                None => format!("not applied (Seam A off or without tables; {}=0 off)", crate::map_player_hit::PLAYER_DAMAGE_ENV),
            };
            if let Some(h) = applied {
                crate::map_player_hit::publish_hits(vec![h]);
            }
            let what = match (&e.kind, e.roll256, &f.damage) {
                (EndKind::Player, Some(v), Ok(d)) => format!(
                    "ends at the character: SOURCE damage roll {:.2} hit points ({v}/256: physical of [{}, {}) /256{}, MISSILE_CalculateDamageData + MISSMODE_FillDamageParams; missile to-hit {}) {seam_a}",
                    v as f32 / 256.0,
                    d[0],
                    d[1],
                    e.elem256.iter().zip(&f.elems).map(|(p, r)| format!(" + {} {} of [{}, {}] /256", p.etype, p.dmg256, r.range256[0], r.range256[1])).collect::<String>(),
                    f.to_hit
                ),
                (EndKind::Player, _, Err(x)) => format!("ends at the character: damage UNRESOLVED ({x}), not applied"),
                (EndKind::Player, None, _) => "ends at the character (the handler applied no damage)".to_string(),
                (EndKind::Monster(h), ..) => format!("ends at monster {} life {}",h.id,h.life_generation),
                (EndKind::Companion(id), ..) => format!("ends at companion {id}"),
                (EndKind::Barrier, ..) => "ends at a missile barrier".to_string(),
                (EndKind::RangeEnd, ..) => "ends at its Range".to_string(),
            };
            println!("906 path monster missile {} {} {}: tick {} ({:.2} s) cell {:?} {what}", f.serial, f.monstats, f.row.name, e.tick, e.age_s, e.cell);
            // The end for its impact effects.
            let kind = match e.kind {
                EndKind::Player | EndKind::Monster(_) | EndKind::Companion(_) => d2r_game::missile_collision::EndKind::Unit,
                EndKind::Barrier => d2r_game::missile_collision::EndKind::Barrier,
                EndKind::RangeEnd => d2r_game::missile_collision::EndKind::RangeEnd,
            };
            publish_end(EndFx { serial: f.serial, monstats: f.monstats.clone(), missile: f.row.name.clone(), world_xz: d2r_game::missile_collision::q16_to_world(f.tracer.pos), cell: e.cell, tick: e.tick, hit: d2r_game::missile_collision::hit_result(&f.row, kind) });
            self.ends.push((f.serial, f.monstats.clone(), e));
        }
    }
}

static LAUNCHES: Mutex<Vec<Launch>> = Mutex::new(Vec::new());

/// Most launches kept for the drawn missiles between two drains (HOST: a host without the particle lane drains none).
const LAUNCH_QUEUE_CAP: usize = 64;

/// The launches for the sound thread (its own drain; bounded like the
/// drawn-missile queue, so a host without audio drops the oldest).
static AUDIO_LAUNCHES: Mutex<Vec<Launch>> = Mutex::new(Vec::new());

/// The launches since the last sound drain (audio plays missiles.txt `TravelSound`).
pub fn take_audio_launches() -> Vec<Launch> {
    AUDIO_LAUNCHES.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

/// The launches of this frame for the drawn missiles (monster hook).
pub fn publish(v: Vec<Launch>) {
    if v.is_empty() {
        return;
    }
    if let Ok(mut q) = AUDIO_LAUNCHES.lock() {
        q.extend(v.iter().cloned());
        let n = q.len();
        if n > LAUNCH_QUEUE_CAP {
            q.drain(..n - LAUNCH_QUEUE_CAP);
        }
    }
    if let Ok(mut q) = LAUNCHES.lock() {
        q.extend(v);
        let n = q.len();
        if n > LAUNCH_QUEUE_CAP {
            q.drain(..n - LAUNCH_QUEUE_CAP);
        }
    }
}

/// The launches since the last drain (cast hook).
pub fn take_launches() -> Vec<Launch> {
    LAUNCHES.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

/// The end of one flight for its impact effects (drawn by cast).
#[derive(Clone, Debug)]
pub struct EndFx {
    pub serial: u64,
    pub monstats: String,
    pub missile: String,
    /// World (x, z) of the flight's Q16 position at the end tick.
    pub world_xz: [f32; 2],
    pub cell: [i64; 2],
    pub tick: u32,
    /// d2r-game `hit_result` of the end (character = unit contact).
    pub hit: d2r_game::missile_collision::HitResult,
}

static ENDS: Mutex<Vec<EndFx>> = Mutex::new(Vec::new());

/// Queues a flight end (bounded like the launches).
pub(crate) fn publish_end(e: EndFx) {
    if let Ok(mut q) = ENDS.lock() {
        q.push(e);
        let n = q.len();
        if n > LAUNCH_QUEUE_CAP {
            q.drain(..n - LAUNCH_QUEUE_CAP);
        }
    }
}

/// The flight ends since the last drain (cast hook).
pub fn take_ends() -> Vec<EndFx> {
    ENDS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

/// Launches or flight ends wait for the drawn-missile drain (cast `select`). The particle
/// lane asks this so that a monster missile launched before the player's first cast is drawn at its launch frame.
pub fn pending() -> bool {
    LAUNCHES.lock().is_ok_and(|q| !q.is_empty()) || ENDS.lock().is_ok_and(|q| !q.is_empty())
}

/// The impact part of the prepared-entry params (empty without the particle lane).
fn impact_params() -> String {
    #[cfg(feature = "map-particles")]
    {
        crate::map_particles::castapi::monfx::params()
    }
    #[cfg(not(feature = "map-particles"))]
    {
        String::new()
    }
}

#[cfg(feature = "map-particles")]
mod draw {
    use super::*;
    use crate::map_particles::cast::{int, json_of, tsv_rows, missile_unit_plan, Creation, MissilePlan, Read, MISSILES_JSON, MISSILES_TXT};
    use crate::map_particles::castapi::EffectMotion;

    /// The drawn missile: straight along the launch direction at the row speed, at rest from the flight end on.
    pub struct FlightMotion {
        pub dir: [f32; 3],
        pub speed: f32,
        pub range_s: f32,
        pub shared: Arc<FlightShared>,
    }
    impl FlightMotion {
        fn stop_s(&self) -> f32 {
            self.shared.end_s().unwrap_or(self.range_s).min(self.range_s)
        }
    }
    impl EffectMotion for FlightMotion {
        fn rotation_at(&self, _t: f32) -> Option<[f32; 4]> {
            self.shared.root_rotation
        }
        fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
            let tt = t.clamp(0.0, self.stop_s());
            (self.dir.map(|c| c * self.speed * tt), self.dir)
        }
        fn speed_at(&self, t: f32) -> f32 {
            if t < self.stop_s() {
                self.speed
            } else {
                0.0
            }
        }
        fn end_s(&self) -> Option<f32> {
            self.shared.end_s()
        }
    }

    /// The motion of a launch's drawn missile.
    pub fn motion(l: &Launch) -> Arc<dyn EffectMotion> {
        Arc::new(FlightMotion { dir: l.dir, speed: l.speed_world_per_s, range_s: l.life_s, shared: l.shared.clone() })
    }

    fn plan_level(read: Read) -> i32 {
        read("data/global/excel/difficultylevels.txt")
            .ok()
            .and_then(|b| rows(&String::from_utf8_lossy(&b)).first().map(|r| super::int(r, "MonsterSkillBonus")))
            .map_or(1, missile_level)
    }

    #[allow(clippy::too_many_arguments)]
    fn model_or_sub_plan(
        read: Read,
        map: &serde_json::Value,
        missiles: &[BTreeMap<String, String>],
        m: &BTreeMap<String, String>,
        key: u32,
        name: &str,
        level: i32,
        err: String,
    ) -> std::result::Result<MissilePlan, String> {
        if !err.ends_with(": no program") {
            return Err(err);
        }
        let Some(entity) = crate::map_particles::cast::hd_missile(map, name) else {
            return Err(err);
        };
        let def = json_of(read, &format!("data/hd/missiles/{entity}.json")).map_err(|_| err.clone())?;
        let is_model = crate::map_particles::castapi::modelmissile::model_entity(&def).is_ok();
        let (subs, notes) = crate::map_particles::castapi::monfx::end_subs(read, map, missiles, m, key, name);
        if !is_model && subs.is_empty() {
            return Err(err);
        }
        for n in notes {
            println!("906 monfx {n}");
        }
        let d = MissileDamage {
            name: name.to_string(),
            vel: int(m, "Vel").unwrap_or(0),
            vel_lev: int(m, "VelLev").unwrap_or(0),
            range: int(m, "Range").unwrap_or(0),
            lev_range: int(m, "LevRange").unwrap_or(0),
            ..Default::default()
        };
        let vel = missile_vel(&d, level);
        let speed = speed_world_per_s(vel);
        Ok(MissilePlan {
            skill: key,
            skill_name: name.to_string(),
            creation: Creation::Single,
            missile: name.to_string(),
            vel,
            subtiles_per_frame: speed / (2.0 * HZ),
            speed_world_per_s: speed,
            range_frames: missile_range(&d, level).max(1) as f32,
            accel: int(m, "Accel").unwrap_or(0),
            light: int(m, "Light"),
            explosion: m.get("ExplosionMissile").filter(|v| !v.is_empty()).cloned(),
            always_explode: int(m, "AlwaysExplode") == Some(1),
            entity,
            program: String::new(),
            offset: [0.0; 3],
            programs: Vec::new(),
            track_transition: None,
            subs,
            caster: None,
            caster_withheld: None,
            model_missile: false,
        })
    }

    fn plan_row(
        read: Read,
        map: &serde_json::Value,
        missiles: &[BTreeMap<String, String>],
        m: &BTreeMap<String, String>,
        key: u32,
        name: &str,
        level: i32,
    ) -> std::result::Result<MissilePlan, String> {
        let base = if COMPANION_MISSILES.contains(&name) && int(m, "Vel").unwrap_or(0) == 0 {
            crate::map_particles::cast::entity_program(read, map, &name.replace(' ', "_"), name).and_then(|(entity, program, offset, track_transition)| {
                let range_frames = if name == "plague vines trail" { 100 + 25 * level } else { int(m, "Range").ok_or_else(|| "stationary missile range unavailable".to_string())? };
                Ok(MissilePlan {
                    skill: key,
                    skill_name: name.to_string(),
                    creation: Creation::Single,
                    missile: name.to_string(),
                    vel: 0,
                    subtiles_per_frame: 0.,
                    speed_world_per_s: 0.,
                    range_frames: range_frames as f32,
                    accel: 0,
                    light: int(m, "Light"),
                    explosion: None,
                    always_explode: int(m, "AlwaysExplode") == Some(1),
                    entity,
                    program,
                    offset,
                    programs: Vec::new(),
                    track_transition,
                    subs: vec![],
                    caster: None,
                    caster_withheld: None,
                    model_missile: false,
                })
            })
        } else {
            missile_unit_plan(read, map, m, key, name, Creation::Single, 0)
        };
        let mut p = match base {
            Ok(p) => p,
            Err(err) => return model_or_sub_plan(read, map, missiles, m, key, name, level, err),
        };
        let d = MissileDamage { name: name.to_string(), vel: int(m, "Vel").unwrap_or(0), vel_lev: int(m, "VelLev").unwrap_or(0), range: int(m, "Range").unwrap_or(0), lev_range: int(m, "LevRange").unwrap_or(0), ..Default::default() };
        p.vel = missile_vel(&d, level);
        p.subtiles_per_frame = speed_world_per_s(p.vel) / (2.0 * HZ);
        p.speed_world_per_s = speed_world_per_s(p.vel);
        if !COMPANION_MISSILES.contains(&name) || p.vel > 0 { p.range_frames = missile_range(&d, level).max(1) as f32; }
        let (subs, notes) = crate::map_particles::castapi::monfx::end_subs(read, map, missiles, m, key, name);
        for n in notes {
            println!("906 monfx {n}");
        }
        p.subs = subs;
        Ok(p)
    }

    /// The cast plans of [`MISSILES`] (key [`plan_key`]): the row's motion at the SOURCE monster level and
    /// the program of its HD entity. Empty when off.
    pub fn plans(read: Read) -> Vec<(u32, std::result::Result<MissilePlan, String>)> {
        if !on() {
            return Vec::new();
        }
        let missiles = match read(MISSILES_TXT) {
            Ok(b) => tsv_rows(&b),
            Err(e) => return MISSILES.iter().map(|m| (PLAN_BASE, Err(format!("{m}: {e}")))).collect(),
        };
        let map = json_of(read, MISSILES_JSON);
        let level = plan_level(read);
        let mut seen = std::collections::BTreeSet::new();
        let plans = MISSILES.iter().chain(COMPANION_MISSILES)
            .map(|name| {
                let Some(m) = missiles.iter().find(|r| r.get("Missile").map(String::as_str) == Some(*name)) else {
                    return (PLAN_BASE, Err(format!("missiles.txt has no row {name}")));
                };
                let key = plan_key(int(m, "*ID").unwrap_or(0));
                let plan = map.as_ref().map_err(|e| e.clone()).and_then(|map| plan_row(read, map, &missiles, m, key, name, level));
                (key, plan)
            })
            .filter(|(key, result)| result.is_err() || seen.insert(*key));
        #[cfg(feature = "map-viewer")]
        let plans = plans.chain(crate::map_cows::companions::death_fx::plans(read));
        plans.collect()
    }

    /// cast start (the frame-thread state build): the plans, and the tables for the launches noted once.
    pub fn start_plans(read: Read) -> Vec<(u32, std::result::Result<MissilePlan, String>)> {
        // Seam A (character blows) reads its tables here too, also with the monster missiles off.
        crate::map_player_hit::note_tables_from(read);
        let damage_on = crate::map_player_hit::on();
        if !on() && !damage_on {
            return Vec::new();
        }
        // The monster mode stats serve the launches and the Seam A melee blows (noted with the missiles off too;
        // `MonsterMissiles::ready` stays false then).
        let t = (|| -> std::result::Result<Tables, String> {
            let t = Tables::parse(&read(MISSILES_TXT)?, &read("data/global/excel/monstats.txt")?, &read("data/global/excel/monlvl.txt")?, &read("data/global/excel/difficultylevels.txt")?, MISSILES)?;
            // The unique mods (Seam A melee) read monumod.txt; without it they add nothing.
            let t = match read(UMOD_TXT) {
                Ok(b) => t.with_umods(&b),
                Err(e) => {
                    println!("906 path unique mod damage WITHHELD ({UMOD_TXT}: {e})");
                    t
                }
            };
            // The monster skill casts (ShamanFire srvdo 85) read skills.txt; without it they stay withheld.
            Ok(match read(SKILLS_TXT) {
                Ok(b) => t.with_skills(&b),
                Err(e) => {
                    println!("906 path monster skills WITHHELD ({SKILLS_TXT}: {e})");
                    t
                }
            })
        })();
        match t {
            Ok(t) => {
                if on() {
                    println!("906 path monster missiles: {} row(s) {:?} for the launches (Seam B, {MONSTER_MISSILES_ENV}=0 off; NOT approved by the user)", t.missiles.len(), t.missiles.keys().collect::<Vec<_>>());
                    println!("906 path monster skills: {} skills.txt row(s), missile routes: srvdofunc {MISSILE_SRVDO:?} (SOURCE SrvDo085 ShamanFire: srvmissilea + chain id), {SPRAY_SRVDO} (SrvDo088 AndrialSpray), {QUICKSTRIKE_SRVDO} (SrvDo092 Quick Strike: srvmissilea), 0 + srvmissile (generic, AndyPoisonBolt); {}", t.skills.len(), if skills_on() { format!("{MONSTER_SKILLS_ENV}=0 off") } else { format!("OFF ({MONSTER_SKILLS_ENV}=0)") });
                }
                note_tables(t);
            }
            Err(e) => println!("906 path monster missiles WITHHELD (tables: {e})"),
        }
        if !on() {
            return Vec::new();
        }
        let plans = plans(read);
        for (k, p) in &plans {
            match p {
                Ok(p) => {
                    let program = if p.program.is_empty() { "<model/sub>" } else { p.program.as_str() };
                    println!("906 path monster missile plan {}: key {k:#x}, entity {}, program {program}, vel {}, {:.1} world/s, Range {} frames", p.missile, p.entity, p.vel, p.speed_world_per_s, p.range_frames);
                }
                Err(e) => println!("906 path monster missile plan WITHHELD ({e})"),
            }
        }
        plans
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        fn read(rel: &str) -> std::result::Result<Vec<u8>, String> {
            let root = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
            d2r_assets::gamefiles::require().read_io(rel).map_err(|e| format!("{rel}: {e}"))
        }

        #[test]
        fn plan_level_uses_the_first_difficulty_bonus_or_defaults_to_one() {
            assert_eq!(plan_level(&|_| Ok(b"MonsterSkillBonus\n2\n7\n".to_vec())), 3);
            assert_eq!(plan_level(&|_| Ok(b"MonsterSkillBonus\ninvalid\n".to_vec())), 1);
            assert_eq!(plan_level(&|_| Ok(b"MonsterSkillBonus\n".to_vec())), 1);
            assert_eq!(plan_level(&|_| Err("missing table".into())), 1);
        }

        #[test]
        fn model_only_arrow_and_hit_sub_missiles_plan_while_death_sentry_stub_stays_refused() {
            let missiles_txt = concat!(
                "Missile\t*ID\tVel\tVelLev\tRange\tLevRange\tExplosionMissile\n",
                "raven1\t135\t16\t0\t50\t0\t\n",
                "raven_exploding\t137\t16\t0\t50\t0\ttestexp\n",
                "sub_carrier\t138\t12\t0\t30\t0\ttestexp\n",
                "deathsentry\t139\t12\t0\t30\t0\t\n",
                "testexp\t140\t0\t0\t15\t0\t\n",
            );
            let map = serde_json::json!({
                "raven1": "arrow",
                "raven_exploding": "arrow",
                "sub_carrier": "death_sentry",
                "deathsentry": "death_sentry",
                "testexp": "test_exp",
            });
            let arrow_json = serde_json::json!({
                "dependencies": {"particles": [], "models": [{"path": "data/hd/missiles/arrow/arrow.model"}]},
                "entities": [
                    {"name": "entity_root", "components": [{"type": "UnitRootComponent", "doNotInheritRotation": false}]},
                    {"name": "entity_vfx", "components": [
                        {"type": "ModelDefinitionComponent", "filename": "data/hd/missiles/arrow/arrow.model"},
                        {"type": "TransformDefinitionComponent", "position": {"x": 0.0, "y": 5.0, "z": 0.0}, "orientation": {"x": 0.0, "y": 0.0, "z": 0.0, "w": 1.0}, "scale": {"x": 1.25, "y": 1.25, "z": 1.25}, "inheritOnlyPosition": false}
                    ]}
                ]
            }).to_string();
            let death_sentry_json = serde_json::json!({"entities": []}).to_string();
            let exp_json = serde_json::json!({
                "entities": [{"name": "root", "components": [{"type": "VfxDefinitionComponent", "filename": "fx/test_exp.particles"}]}]
            }).to_string();
            let files: BTreeMap<&str, Vec<u8>> = BTreeMap::from([
                ("data/hd/missiles/arrow.json", arrow_json.into_bytes()),
                ("data/hd/missiles/death_sentry.json", death_sentry_json.into_bytes()),
                ("data/hd/missiles/test_exp.json", exp_json.into_bytes()),
            ]);
            let read = |rel: &str| files.get(rel).cloned().ok_or_else(|| format!("{rel} absent"));
            let missiles = tsv_rows(missiles_txt.as_bytes());
            let row = |name: &str| missiles.iter().find(|r| r.get("Missile").map(String::as_str) == Some(name)).unwrap();

            let arrow = plan_row(&read, &map, &missiles, row("raven1"), plan_key(135), "raven1", 1).unwrap();
            assert_eq!(arrow.entity, "arrow");
            assert!(arrow.program.is_empty());
            assert_eq!((arrow.vel, arrow.range_frames), (16, 50.0));
            assert!(arrow.subs.is_empty());

            let exploding = plan_row(&read, &map, &missiles, row("raven_exploding"), plan_key(137), "raven_exploding", 1).unwrap();
            assert_eq!(exploding.entity, "arrow");
            assert!(exploding.program.is_empty());
            assert!(exploding.subs.iter().any(|s| s.plan.missile == "testexp" && s.plan.program == "fx/test_exp.particles"));

            let carrier = plan_row(&read, &map, &missiles, row("sub_carrier"), plan_key(138), "sub_carrier", 1).unwrap();
            assert_eq!(carrier.entity, "death_sentry");
            assert!(carrier.program.is_empty());
            assert!(carrier.subs.iter().any(|s| s.plan.missile == "testexp"));

            let err = plan_row(&read, &map, &missiles, row("deathsentry"), plan_key(139), "deathsentry", 1).unwrap_err();
            assert_eq!(err, "data/hd/missiles/death_sentry.json: no program");
        }

        /// The installed spike1 row: its HD entity program as the plan, at the SOURCE monster level (Vel 11, Range 40),
        /// and the drawn speed equal to the flight step; the tables for the launches parse.
        #[test]
        #[ignore = "reads the installed tables and the HD missile entity (D2R_GAME_FILES, D2R_ROOT)"]
        fn installed_spike1_plan_and_tables() {
            let _ = d2r_assets::gamefiles::init_from_env();
            let plans = plans(&read);
            let unique_keys: std::collections::BTreeSet<_> = plans.iter().map(|(key,_)|*key).collect();
            assert_eq!(plans.len(), unique_keys.len());
            assert!(plans.len() >= MISSILES.iter().chain(COMPANION_MISSILES).collect::<std::collections::BTreeSet<_>>().len());
            for (k, p) in &plans {
                println!("plan {k:#x}: {:?}", p.as_ref().map(|p| (&p.missile, &p.entity, &p.program, p.vel, p.range_frames)));
            }
            let fire = plans.iter().find(|(k, _)| *k == PLAN_BASE + 22).expect("shafire1 plan");
            let fire = fire.1.as_ref().unwrap_or_else(|e| panic!("shafire1 plan: {e}"));
            assert_eq!((fire.vel, fire.range_frames), (8, 40.0));
            // Shafire1 at *ID 22 with its shamanexp impact sub-plan.
            assert_eq!(fire.missile, "shafire1");
            assert!(fire.subs.iter().any(|s| s.plan.missile == "shamanexp"), "{:?}", fire.subs.iter().map(|s| s.plan.missile.clone()).collect::<Vec<_>>());
            // Raven2 (*ID 136) = fire_arrow program + fireexplode impact; raven1 (*ID 135)
            // has only the arrow model (no particle program): its plan is refused (model missiles UNRESOLVED).
            let (_, rp) = plans.iter().find(|(k, _)| *k == PLAN_BASE + 136).expect("raven2 plan");
            let rp = rp.as_ref().unwrap_or_else(|e| panic!("raven2 plan: {e}"));
            assert_eq!(rp.program, "data/hd/vfx/particles/missiles/fire_arrow/fx_fire_projectile_arrow.particles");
            assert!(rp.subs.iter().any(|s| s.plan.missile == "fireexplode"), "{:?}", rp.subs.iter().map(|s| s.plan.missile.clone()).collect::<Vec<_>>());
            let raven1 = plans.iter().find(|(k, _)| *k == PLAN_BASE + 135).map(|(_, p)| p.as_ref().map(|p| p.program.clone()));
            println!("raven1 plan: {raven1:?}");
            let (key, p) = &plans[0];
            let p = p.as_ref().unwrap_or_else(|e| panic!("spike1 plan: {e}"));
            println!("spike1 plan key {key:#x}: entity {} program {} offset {:?} light {:?} vel {} {} world/s range {}", p.entity, p.program, p.offset, p.light, p.vel, p.speed_world_per_s, p.range_frames);
            assert_eq!(*key, PLAN_BASE + 7);
            assert!(!p.program.is_empty());
            assert_eq!((p.vel, p.range_frames), (11, 40.0));
            assert!((p.speed_world_per_s - speed_world_per_s(11)).abs() < 1e-4);
            let t = Tables::parse(&read(MISSILES_TXT).unwrap(), &read("data/global/excel/monstats.txt").unwrap(), &read("data/global/excel/monlvl.txt").unwrap(), &read("data/global/excel/difficultylevels.txt").unwrap(), MISSILES).unwrap();
            let (row, d) = &t.missiles["spike1"];
            println!("spike1 row {row:?}
{d:?}
quillrat1 {:?}
skill bonus {} monlvl[1] {:?}", t.monsters["quillrat1"], t.skill_bonus, t.monlvl[1]);
            assert_eq!((row.collide_type, row.last_collide, row.size, d.id), (3, true, 1, 7));
            assert_eq!(t.skill_bonus, 0);
            let level = missile_level(t.skill_bonus);
            let (omin, omax, oth) = owner_stats(&t, &t.monsters["quillrat1"], 1);
            assert_eq!(damage_range(d, level, omin, omax), Ok([256 + 128 * (omin << 8) / 128, 512 + 128 * (omax << 8) / 128]));
            println!("quillrat1 A2 owner stats {omin}..{omax} to-hit {oth}");
            // ShamanFire: the installed skills.txt row, the fallenshaman chain and shafire1's fire damage.
            let t = t.with_skills(&read(SKILLS_TXT).unwrap());
            assert_eq!((t.skills["ShamanFire"].id, t.skills["ShamanFire"].srvdofunc, t.skills["ShamanFire"].srvmissilea.as_str()), (160, 85, "shafire1"));
            assert_eq!(t.skills["Resurrect"].srvdofunc, 97);
            assert_eq!(skill_route(&t.skills["AndrialSpray"]), SkillRoute::Spray);
            assert_eq!(skill_route(&t.skills["AndyPoisonBolt"]), SkillRoute::Generic);
            assert_eq!(skill_route(&t.skills["Resurrect"]), SkillRoute::Other(97));
            assert_eq!(t.skill_missile("andariel", "AndrialSpray"), Ok("andarielspray".into()));
            assert_eq!(t.skill_missile("andariel", "AndyPoisonBolt"), Ok("andypoisonbolt".into()));
            assert!(t.missiles.contains_key("andarielspray") && t.missiles.contains_key("andypoisonbolt"));
            assert_eq!(skill_route(&t.skills["Quick Strike"]), SkillRoute::QuickStrike);
            assert_eq!(skill_route(&t.skills["Nest"]), SkillRoute::Other(91));
            assert_eq!(t.skill_missile("bloodraven", "Quick Strike"), Ok("raven1".into()));
            // Skeleton Mages: SrcDamage rows, so the owner's A1 El columns are the bolt's element.
            for (mon, missile, etype) in [("skmage_pois1", "skmage1", "pois"), ("skmage_cold1", "skmage2", "cold"), ("skmage_fire1", "skmage3", "fire"), ("skmage_ltng1", "skmage4", "ltng")] {
                let mut sd = crate::map_units::D2Seed::for_unit(5, 5);
                let (own, notes) = owner_elem(&t, &t.monsters[mon], "A1", &mut sd);
                let el = missile_elems(&t.missiles[missile].1, 1, &own).unwrap();
                println!("{mon} {missile}: owner {own:?} {notes:?} -> {el:?}");
                assert_eq!(el.iter().map(|e| e.etype.as_str()).collect::<Vec<_>>(), vec![etype]);
            }
            assert_eq!((1..=5).map(|i| t.monsters[&format!("fallenshaman{i}")].chain_id).collect::<Vec<_>>(), vec![0, 1, 2, 3, 4]);
            assert_eq!((1..=5).map(|i| t.skill_missile(&format!("fallenshaman{i}"), "ShamanFire").unwrap()).collect::<Vec<_>>(), (1..=5).map(|i| format!("shafire{i}")).collect::<Vec<_>>());
            let m = &t.monsters["fallenshaman1"];
            assert_eq!((m.skills[1].as_str(), m.sk_modes[1].as_str(), m.sk_lvls[1] + t.skill_bonus), ("ShamanFire", "seq_shamanresurrect", 1));
            let (_, d) = &t.missiles["shafire1"];
            assert_eq!(elem_range(d, 1), Ok(Some(("fire".into(), [256, 1024]))));
            assert_eq!(damage_range(d, 1, 0, 0), Ok([0, 0]));
            // The arrows and the Bighead bolt: plain rows (SrcDamage 128, no Skill / DmgSymPerCalc), so their damage is
            // the owner's mode damage; bighead1 names EType ltng without EMin / EMax (a 0 roll, no layer).
            for (name, monstats, slot) in [("cr_arrow1", "cr_archer1", 0), ("skbowarrow1", "sk_archer1", 0), ("bighead1", "bighead1", 1), ("raven1", "bloodraven", 0)] {
                let (row, d) = &t.missiles[name];
                let (omin, omax, oth) = owner_stats(&t, &t.monsters[monstats], slot);
                println!("{name}: vel {} range {} to-hit {} owner {monstats} A{} {omin}..{omax} TH {oth}: damage {:?} elem {:?}", row.vel, row.range, row.to_hit, slot + 1, damage_range(d, 1, omin, omax), elem_range(d, 1));
                assert_eq!(d.src_damage, 128);
                assert!(damage_range(d, 1, omin, omax).is_ok() && elem_range(d, 1).is_ok());
            }
            assert_eq!(elem_range(&t.missiles["bighead1"].1, 1), Ok(Some(("ltng".into(), [0, 0]))));
            // SOURCE MonsterMode El1 columns: the Bighead A2 bolt carries the owner's lightning (El1 A2 ltng 100 %);
            // El2 A1 ltng has no Pct, so A1 sets nothing.
            let mut s = D2Seed::for_unit(1, 1);
            let bh = &t.monsters["bighead1"];
            let (oe, notes) = owner_elem(&t, bh, "A2", &mut s);
            let el = missile_elems(&t.missiles["bighead1"].1, 1, &oe).unwrap();
            println!("bighead1 level {} A2 owner elements {oe:?} notes {notes:?}: bolt elements {el:?}", bh.level);
            assert!(oe.len() == 1 && oe[0].etype == "ltng" && oe[0].max >= oe[0].min && oe[0].min > 0 && notes.is_empty());
            assert_eq!(el, vec![ElemRange { etype: "ltng".into(), range256: [oe[0].min << 8, oe[0].max << 8], len: 0 }]);
            assert_eq!(owner_elem(&t, bh, "A1", &mut s), (Vec::new(), Vec::new()));
            // Andariel A1 poison (33..33, Dur 30): x 10 per frame, length 60; Duriel A2 stun and Wraith A1 mana are
            // named, not applied.
            let an = &t.monsters["andariel"];
            let (oe, _) = owner_elem(&t, an, "A1", &mut s);
            println!("andariel level {} A1 owner elements {oe:?}", an.level);
            assert!(oe.len() == 1 && oe[0].etype == "pois" && oe[0].len == 60 && oe[0].min % 10 == 0 && oe[0].min > 0);
            let (oe, notes) = owner_elem(&t, &t.monsters["duriel"], "A2", &mut s);
            assert!(oe.is_empty() && notes.len() == 1 && notes[0].contains("stun"), "{notes:?}");
            let fallen1 = &t.monsters["fallen1"];
            assert_eq!(owner_elem(&t, fallen1, "A1", &mut s), (Vec::new(), Vec::new()), "El1 fire without Pct");
            // Andariel's missiles (not packed yet): SOURCE poison ranges and lengths of the installed rows.
            let read_one = |name: &str| {
                let tt = Tables::parse(&read(MISSILES_TXT).unwrap(), &read("data/global/excel/monstats.txt").unwrap(), &read("data/global/excel/monlvl.txt").unwrap(), &read("data/global/excel/difficultylevels.txt").unwrap(), &[name]).unwrap();
                tt.missiles[name].1.clone()
            };
            for name in ["andypoisonbolt", "andarielspray"] {
                let d = read_one(name);
                println!("{name}: phys {:?} elems {:?} len at level 1 {}", damage_range(&d, 1, 0, 0), missile_elems(&d, 1, &[]), elem_len(&d, 1));
                assert_eq!(missile_elems(&d, 1, &[]).unwrap()[0].etype, "pois");
            }
            assert_eq!(elem_len(&read_one("andypoisonbolt"), 1), 800);
            assert_eq!(elem_len(&read_one("andypoisonbolt"), 3), 820);
        }
    }
}
#[cfg(feature = "map-particles")]
pub use draw::{motion, plans, start_plans, FlightMotion};

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::map_units::UnitKind;

    #[cfg(feature = "map-particles")]
    #[test]
    fn native_plans_keep_distinct_keys_with_monster_missiles_off() {
        use crate::map_particles::castapi::monfx::clip_params;
        assert_eq!(independent_params(""), "");
        let tags = [" warlock-demon-arrivals-v1", " warlock-demon-ground-v1", " warlock-demon-arrivals-ground-v1"];
        let keys = tags.map(independent_params);
        for (i, key) in keys.iter().enumerate() {
            assert_eq!(key, &format!("{}{}", clip_params(), tags[i]));
            assert!(!keys[..i].contains(key));
        }
    }

    const MISSILES: &str = "Missile\t*ID\tVel\tMaxVel\tVelLev\tRange\tLevRange\tCollideType\tCollideKill\tLastCollide\tSize\tToHit\tSrcDamage\tHitShift\tMinDamage\tMinLevDam1\tMinLevDam2\tMinLevDam3\tMinLevDam4\tMinLevDam5\tMaxDamage\tMaxLevDam1\tMaxLevDam2\tMaxLevDam3\tMaxLevDam4\tMaxLevDam5\tpSrvDoFunc\n\
spike1\t7\t10\t10\t8\t40\t\t3\t1\t1\t1\t1\t128\t8\t1\t3\t3\t3\t3\t3\t2\t3\t3\t3\t3\t3\t1\n";
    const MONSTATS: &str = "Id\tBaseId\tLevel\tNoRatio\tA1MinD\tA1MaxD\tA1TH\tA2MinD\tA2MaxD\tA2TH\nquillrat1\tquillrat1\t1\t\t51\t101\t101\t15\t25\t134\nzombie1\tzombie1\t1\t\t1\t2\t3\t0\t0\t0\n";
    const MONLVL: &str = "Level\tTH\tDM\n0\t1\t1\n1\t8\t2\n2\t17\t5\n";
    const DIFF: &str = "Name\tMonsterSkillBonus\nNormal\t0\nNightmare\t3\n";

    /// The test tables (spike1 and the Quill Rat as installed at Normal; a zombie without missile damage).
    pub(crate) fn tables() -> Tables {
        Tables::parse(MISSILES.as_bytes(), MONSTATS.as_bytes(), MONLVL.as_bytes(), DIFF.as_bytes(), &["spike1"]).unwrap()
    }
    /// An open `w` x `h` sub-tile grid (every cell known, no flags).
    pub(crate) fn open(w: u32, h: u32) -> Arc<CollisionGrid> {
        Arc::new(CollisionGrid { width: w, height: h, flags: vec![0; (w * h) as usize], known: vec![1; (w * h) as usize], sha256: String::new() })
    }
    fn rat() -> UnitKind {
        let mut k = UnitKind::blank("quillrat1", "quillrat1");
        k.missiles = [String::new(), "spike1".into()];
        k.size = [2, 2];
        k
    }
    /// World position of the centre of sub-tile `c`.
    fn at(c: [i64; 2]) -> [f32; 3] {
        [(2 * c[0] + 1) as f32, 0.0, (2 * c[1] + 1) as f32]
    }
    fn world(kinds: Vec<UnitKind>, units: &[(usize, [i64; 2])]) -> (UnitRegistry, Vec<UnitId>) {
        let mut r = UnitRegistry::default();
        for k in kinds {
            r.add_kind(k);
        }
        let ids = units.iter().map(|(k, c)| r.spawn(*k, at(*c), 0.0)).collect();
        (r, ids)
    }
    fn missiles(grid: Arc<CollisionGrid>) -> MonsterMissiles {
        let mut m = MonsterMissiles::new(3129).with_tables(tables());
        m.on = true;
        m.grid = Some(grid);
        m
    }
    // The installed shafire1 / shafire2 rows (Normal), the fallenshaman1 / 2 chain and the two shaman skills.
    const SHAMAN_MISSILES: &str = "Missile\t*ID\tVel\tMaxVel\tVelLev\tRange\tLevRange\tCollideType\tCollideKill\tLastCollide\tSize\tToHit\tSrcDamage\tHitShift\tMinDamage\tMaxDamage\tEType\tEMin\tMinELev1\tMinELev2\tMinELev3\tMinELev4\tMinELev5\tEMax\tMaxELev1\tMaxELev2\tMaxELev3\tMaxELev4\tMaxELev5\tGetHit\tpSrvDoFunc\n\
shafire1\t22\t8\t8\t\t40\t\t3\t1\t1\t1\t\t\t8\t\t\tfire\t1\t10\t10\t10\t10\t10\t4\t10\t10\t10\t10\t10\t1\t1\n\
shafire2\t23\t10\t10\t\t40\t\t3\t1\t1\t1\t\t\t8\t\t\tfire\t2\t10\t10\t10\t10\t10\t6\t10\t10\t10\t10\t10\t1\t1\n";
    const SHAMAN_MONSTATS: &str = "Id\tBaseId\tNextInClass\tLevel\tNoRatio\tA1MinD\tA1MaxD\tA1TH\tA2MinD\tA2MaxD\tA2TH\tSkill1\tSk1mode\tSk1lvl\tSkill2\tSk2mode\tSk2lvl\n\
fallenshaman1\tfallenshaman1\tfallenshaman2\t2\t\t34\t101\t101\t\t\t\tResurrect\tseq_shamanresurrect\t1\tShamanFire\tseq_shamanresurrect\t1\n\
fallenshaman2\tfallenshaman1\tfallenshaman3\t6\t\t41\t121\t93\t\t\t\tResurrect\tseq_shamanresurrect\t1\tShamanFire\tseq_shamanresurrect\t1\n";
    const SHAMAN_SKILLS: &str = "skill\t*Id\tsrvstfunc\tsrvdofunc\tsrvmissilea\tlocaldelay\tglobaldelay\nShamanFire\t160\t\t85\tshafire1\t\t\nResurrect\t181\t\t97\t\t\t\n";

    /// The shaman tables (shafire1 packed; shafire2 a row id only, so fallenshaman2's missile is withheld).
    pub(crate) fn shaman_tables() -> Tables {
        Tables::parse(SHAMAN_MISSILES.as_bytes(), SHAMAN_MONSTATS.as_bytes(), MONLVL.as_bytes(), DIFF.as_bytes(), &["shafire1"]).unwrap().with_skills(SHAMAN_SKILLS.as_bytes())
    }
    fn shaman() -> UnitKind {
        let mut k = UnitKind::blank("fallenshaman1", "fallenshaman1");
        k.size = [2, 2];
        k
    }

    #[test]
    fn shaman_fire_missile_is_srvmissilea_plus_the_chain_id_with_source_fire_damage() {
        let t = shaman_tables();
        assert_eq!((t.monsters["fallenshaman1"].chain_id, t.monsters["fallenshaman2"].chain_id), (0, 1));
        assert_eq!(t.monsters["fallenshaman1"].skills[1], "ShamanFire");
        assert_eq!((t.monsters["fallenshaman1"].sk_modes[1].as_str(), t.monsters["fallenshaman1"].sk_lvls[1]), ("seq_shamanresurrect", 1));
        assert_eq!(t.skills["ShamanFire"], SkillRow { skill: "ShamanFire".into(), id: 160, srvdofunc: 85, srvmissile: String::new(), srvmissilea: "shafire1".into(), local_delay: 0, global_delay: 0, params: t.skills["ShamanFire"].params });
        assert_eq!(t.skill_missile("fallenshaman1", "ShamanFire"), Ok("shafire1".into()));
        assert_eq!(t.skill_missile("fallenshaman2", "ShamanFire"), Ok("shafire2".into()));
        assert!(t.skill_missile("fallenshaman1", "Resurrect").is_err(), "Resurrect has no srvmissilea");
        let (row, d) = &t.missiles["shafire1"];
        assert_eq!((row.vel, row.range, row.to_hit, d.hit_shift, d.e_min, d.e_max), (8, 40, false, 8, 1, 4));
        // Physical damage 0 (MinDamage / MaxDamage blank, no SrcDamage): its roll is 0 and uses no seed.
        assert_eq!(damage_range(d, 1, 34, 101), Ok([0, 0]));
        // SOURCE elemental damage: (EMin + level bonus) << HitShift; level 1 has no bonus, level 2 adds MinELev1 10.
        assert_eq!(elem_range(d, 1), Ok(Some(("fire".into(), [256, 1024]))));
        assert_eq!(elem_range(d, 2), Ok(Some(("fire".into(), [11 << 8, 14 << 8]))));
        assert_eq!(elem_range(&t.missiles["shafire1"].1, 1).unwrap().unwrap().0, "fire");
        assert_eq!(elem_range(&tables().missiles["spike1"].1, 1), Ok(None));
        // The sequence mode takes the A1 stats: fallenshaman1 level 2, monlvl 2 TH 17 % / DM 5 %.
        assert_eq!(owner_stats(&t, &t.monsters["fallenshaman1"], 0), (1, 5, 17));
    }

    #[test]
    fn shaman_fire_cast_launches_shafire1_and_the_fire_roll_reaches_the_character() {
        let (mut r, ids) = world(vec![shaman()], &[(0, [20, 20])]);
        let mut m = MonsterMissiles::new(3129).with_tables(shaman_tables());
        m.on = true;
        m.grid = Some(open(80, 80));
        assert!(m.skill_ready("fallenshaman1", "ShamanFire"));
        assert!(!m.skill_ready("fallenshaman1", "Resurrect"), "srvdo 97 is not a missile route");
        assert!(!m.skill_ready("fallenshaman2", "ShamanFire"), "shafire2 is not packed");
        let player = at([30, 20]);
        assert_eq!(m.cast_skill(&r, "fallenshaman1", ids[0], "Resurrect", 1, player), SkillDo::NotMissile { srvdofunc: 97 });
        assert!(matches!(m.cast_skill(&r, "fallenshaman1", ids[0], "NoSuchSkill", 1, player), SkillDo::Withheld(_)));
        assert_eq!(m.flying(), 0);
        let SkillDo::Missile { serial, missile } = m.cast_skill(&r, "fallenshaman1", ids[0], "ShamanFire", 1, player) else { panic!("no missile") };
        assert_eq!((serial, missile.as_str()), (1, "shafire1"));
        let l = m.drain_launched().remove(0);
        assert_eq!((l.origin, l.dir, l.plan_key), (at([20, 20]), [1.0, 0.0, 0.0], PLAN_BASE + 22));
        assert!((l.speed_world_per_s - speed_world_per_s(8)).abs() < 1e-4);
        run(&mut m, &mut r, player, 60);
        assert_eq!(m.flying(), 0);
        let (_, kind, e) = &m.ends[0];
        assert_eq!((kind.as_str(), &e.kind), ("fallenshaman1", &EndKind::Player));
        assert_eq!(e.elem256.len(), 1);
        let fire = e.elem256.iter().find(|p| p.etype == "fire").expect("fire part").dmg256;
        assert!((256..1024).contains(&fire), "{fire}");
        assert_eq!(e.roll256, Some(fire), "physical 0 + fire");
        // fallenshaman2's chain row is not packed: withheld, nothing flies.
        let (r2, ids2) = world(vec![shaman()], &[(0, [20, 20])]);
        assert!(matches!(m.cast_skill(&r2, "fallenshaman2", ids2[0], "ShamanFire", 1, player), SkillDo::Withheld(_)));
        assert_eq!(m.flying(), 0);
        // Missiles off: withheld.
        m.on = false;
        assert!(!m.skill_ready("fallenshaman1", "ShamanFire"));
        assert!(matches!(m.cast_skill(&r, "fallenshaman1", ids[0], "ShamanFire", 1, player), SkillDo::Withheld(_)));
    }

    // The installed andarielspray / andypoisonbolt rows (Normal, the columns the route reads), Andariel's skills.
    const ANDY_MISSILES: &str = "Missile\t*ID\tVel\tMaxVel\tVelLev\tRange\tLevRange\tCollideType\tCollideKill\tLastCollide\tSize\tToHit\tSrcDamage\tHitShift\tMinDamage\tMaxDamage\tEType\tEMin\tEMax\tELen\tELevLen1\tpSrvDoFunc\n\
andarielspray\t32\t15\t15\t\t40\t\t3\t1\t1\t1\t\t\t\t1792\t2560\tpois\t32\t64\t400\t10\t1\n\
andypoisonbolt\t203\t20\t20\t\t50\t\t3\t1\t1\t1\t\t\t\t1280\t1792\tpois\t32\t64\t800\t10\t1\n";
    const ANDY_MONSTATS: &str = "Id\tBaseId\tLevel\tNoRatio\tA1MinD\tA1MaxD\tA1TH\tSkill1\tSk1mode\tSk1lvl\tSkill2\tSk2mode\tSk2lvl\n\
andariel\tandariel\t2\t\t76\t238\t153\tAndrialSpray\tseq_andarielspray\t1\tAndyPoisonBolt\tA1\t1\n";
    const ANDY_SKILLS: &str = "skill\t*Id\tsrvstfunc\tsrvdofunc\tsrvmissile\tsrvmissilea\tlocaldelay\tglobaldelay\nAndrialSpray\t164\t46\t88\t\tandarielspray\t\t\nAndyPoisonBolt\t201\t\t\tandypoisonbolt\t\t\t\n";

    /// Andariel's tables (both missiles packed; the monlvl rows of the test tables, so level 2).
    pub(crate) fn andy_tables() -> Tables {
        Tables::parse(ANDY_MISSILES.as_bytes(), ANDY_MONSTATS.as_bytes(), MONLVL.as_bytes(), DIFF.as_bytes(), &["andarielspray", "andypoisonbolt"]).unwrap().with_skills(ANDY_SKILLS.as_bytes())
    }

    // Blood Raven's tables: raven1 (installed values), her two skills.
    const RAVEN_MISSILES: &str = "Missile\t*ID\tVel\tMaxVel\tVelLev\tRange\tLevRange\tCollideType\tCollideKill\tLastCollide\tSize\tToHit\tSrcDamage\tHitShift\tpSrvDoFunc\n\
raven1\t135\t16\t16\t\t50\t\t3\t1\t1\t1\t1\t128\t8\t1\n";
    const RAVEN_MONSTATS: &str = "Id\tBaseId\tLevel\tNoRatio\tA1MinD\tA1MaxD\tA1TH\tSkill1\tSk1mode\tSk1lvl\tSkill2\tSk2mode\tSk2lvl\n\
bloodraven\tbloodraven\t2\t\t60\t95\t100\tNest\tseq_bloodravencast\t1\tQuick Strike\tseq_brquickstrike\t1\n\
crownest1\tcrownest1\t2\t\t\t\t\tNest\tseq_nestlay\t1\t\t\t\n";
    const RAVEN_SKILLS: &str = "skill\t*Id\tsrvstfunc\tsrvdofunc\tsrvmissile\tsrvmissilea\tlocaldelay\tglobaldelay\nNest\t167\t49\t91\t\t\t\t\nQuick Strike\t168\t50\t92\t\traven1\t\t\n";

    /// Blood Raven's tables (raven1 packed, Nest and Quick Strike; the Foul Crow Nest's Nest row).
    pub(crate) fn raven_tables() -> Tables {
        Tables::parse(RAVEN_MISSILES.as_bytes(), RAVEN_MONSTATS.as_bytes(), MONLVL.as_bytes(), DIFF.as_bytes(), &["raven1"]).unwrap().with_skills(RAVEN_SKILLS.as_bytes())
    }

    #[test]
    fn quick_strike_launches_srvmissilea_at_the_target_and_nest_is_monsters() {
        let t = raven_tables();
        assert_eq!(skill_route(&t.skills["Quick Strike"]), SkillRoute::QuickStrike);
        assert_eq!(skill_route(&t.skills["Nest"]), SkillRoute::Other(91));
        let mut k = UnitKind::blank("bloodraven", "bloodraven");
        k.size = [2, 2];
        let (r, ids) = world(vec![k], &[(0, [20, 20])]);
        let mut m = MonsterMissiles::new(11).with_tables(raven_tables());
        m.on = true;
        m.grid = Some(open(80, 80));
        assert!(m.skill_ready("bloodraven", "Quick Strike") && !m.skill_ready("bloodraven", "Nest"));
        let player = at([20, 30]);
        assert_eq!(m.cast_skill(&r, "bloodraven", ids[0], "Nest", 1, player), SkillDo::NotMissile { srvdofunc: 91 });
        let SkillDo::Missile { missile, .. } = m.cast_skill(&r, "bloodraven", ids[0], "Quick Strike", 1, player) else { panic!("no raven1") };
        assert_eq!(missile, "raven1");
        let l = m.drain_launched().remove(0);
        assert_eq!((l.dir, l.plan_key), ([0.0, 0.0, 1.0], PLAN_BASE + 135));
    }

    /// SOURCE `MISSILE_SetDamageStats` / `MISSILE_AddStatsToDamage` / `MISSMODE_FillDamageParams`: a SrcDamage missile
    /// (raven1) carries the owner's unique mod stats: strong adds its damage percent to the physical roll, spectral hit
    /// an element. The raven is unit 61+ (60 idle units far away first) so no parallel test shares its registry entry.
    #[test]
    fn src_damage_missiles_carry_the_owner_unique_mods() {
        assert_eq!((missile_dmg_pct(1000, 135), missile_dmg_pct(1000, -200), missile_dmg_pct(1000, 0)), (2350, 100, 1000));
        let mut t = raven_tables();
        t.umod_const = vec![20, 100, 75, 50, 200, 150, 100, 300, 200, 100, 75, 100, 50, 100, 75, 150, 0, 33, 33, 0, 50, 50, 33, 33, 33, 50, 50, 50, 66, 66, 66, 100, 100, 100];
        t.champion_dmg_bonus = Some(90);
        let shot = |umods: Option<Vec<u8>>| {
            let mut k = UnitKind::blank("bloodraven", "bloodraven");
            k.size = [2, 2];
            let mut units: Vec<(usize, [i64; 2])> = (0..60).map(|i| (0, [78, i + 5])).collect();
            units.push((0, [20, 20]));
            let (mut r, ids) = world(vec![k], &units);
            let raven = *ids.last().unwrap();
            if let Some(mods) = &umods {
                crate::map_player_hit::set_unit_umods(raven, crate::map_player_hit::UMods { mods: mods.clone(), unique: true, level: None });
            }
            let mut m = MonsterMissiles::new(11).with_tables(t.clone());
            m.on = true;
            m.grid = Some(open(80, 80));
            let player = at([20, 30]);
            assert!(matches!(m.cast_skill(&r, "bloodraven", raven, "Quick Strike", 1, player), SkillDo::Missile { .. }));
            run(&mut m, &mut r, player, 60);
            crate::map_player_hit::set_unit_umods(raven, crate::map_player_hit::UMods::default());
            let (_, _, e) = m.ends.iter().find(|(_, _, e)| e.kind == EndKind::Player).cloned().expect("raven1 reaches the character");
            e
        };
        let plain = shot(None);
        let strong = shot(Some(vec![5]));
        let p = plain.roll256.unwrap();
        assert!(p > 0 && plain.elem256.is_empty(), "{plain:?}");
        assert_eq!(strong.roll256, Some(missile_dmg_pct(p, 135)), "{strong:?}");
        let spectral = shot(Some(vec![27]));
        assert_eq!(spectral.elem256.len(), 1, "{spectral:?}");
    }

    /// SOURCE `PATH_GetDirectionVector`: +X+Y is 0, +Y is 7, -X is 23, -Y is 40, +X is 56; `D2Common_11053` folds
    /// them to 0, 1, 3, 5, 7 and the spray origin entries give (3, 3), (0, 3), (-3, 0), (0, -3), (3, 0).
    #[test]
    fn spray_direction_tables_follow_the_source() {
        for (to, d64, d8, origin) in [([10, 10], 0, 0, [3, 3]), ([0, 10], 7, 1, [0, 3]), ([-10, 0], 23, 3, [-3, 0]), ([0, -10], 40, 5, [0, -3]), ([10, 0], 56, 7, [3, 0])] {
            let d = path_direction([0, 0], to);
            assert_eq!((d, dir8(d)), (d64, d8), "{to:?}");
            assert_eq!(spray_offset([0, 0], to, 8), origin, "frame 8 is entry 99 (no spray offset)");
        }
        // A target 1 sub-tile off the axis still folds to the axis (tangent 12 -> angle 0).
        assert_eq!(dir8(path_direction([5, 5], [15, 6])), 7);
        // +X, frames 4..12 (the monseq event frames) and the clamps.
        let sweep: Vec<[i64; 2]> = (4..=12).map(|f| spray_offset([0, 0], [10, 0], f)).collect();
        assert_eq!(sweep, vec![[3, 3], [3, 2], [4, 2], [3, 1], [3, 0], [3, -1], [4, -2], [3, -2], [3, -3]]);
        assert_eq!(spray_offset([0, 0], [10, 0], 0), sweep[0]);
        assert_eq!(spray_offset([0, 0], [10, 0], 17), sweep[8]);
    }

    #[test]
    fn andariel_poison_bolt_takes_the_generic_route_and_the_spray_one_missile_per_event_frame() {
        let t = andy_tables();
        assert_eq!(skill_route(&t.skills["AndrialSpray"]), SkillRoute::Spray);
        assert_eq!(skill_route(&t.skills["AndyPoisonBolt"]), SkillRoute::Generic);
        assert_eq!(t.skill_missile("andariel", "AndrialSpray"), Ok("andarielspray".into()));
        assert_eq!(t.skill_missile("andariel", "AndyPoisonBolt"), Ok("andypoisonbolt".into()));
        let mut k = UnitKind::blank("andariel", "andariel");
        k.size = [3, 3];
        let (r, ids) = world(vec![k], &[(0, [40, 40])]);
        let mut m = MonsterMissiles::new(77).with_tables(andy_tables());
        m.on = true;
        m.grid = Some(open(120, 120));
        assert!(m.skill_ready("andariel", "AndrialSpray") && m.skill_ready("andariel", "AndyPoisonBolt"));
        let player = at([50, 40]);
        let SkillDo::Missile { missile, .. } = m.cast_skill(&r, "andariel", ids[0], "AndyPoisonBolt", 1, player) else { panic!("no bolt") };
        assert_eq!(missile, "andypoisonbolt");
        let l = m.drain_launched().remove(0);
        assert_eq!((l.dir, l.plan_key), ([1.0, 0.0, 0.0], PLAN_BASE + 203));
        assert!(matches!(m.cast_skill(&r, "andariel", ids[0], "AndrialSpray", 1, player), SkillDo::Withheld(_)), "the spray needs the frame");
        for f in 4..=12 {
            let SkillDo::Missile { missile, .. } = m.cast_skill_seq(&r, "andariel", ids[0], "AndrialSpray", 1, player, Some(f)) else { panic!("frame {f}") };
            assert_eq!(missile, "andarielspray");
        }
        let ls = m.drain_launched();
        assert_eq!(ls.len(), 9);
        for (l, o) in ls.iter().zip([[3, 3], [3, 2], [4, 2], [3, 1], [3, 0], [3, -1], [4, -2], [3, -2], [3, -3]]) {
            let n = ((o[0] * o[0] + o[1] * o[1]) as f32).sqrt();
            assert!((l.dir[0] - o[0] as f32 / n).abs() < 1e-5 && (l.dir[2] - o[1] as f32 / n).abs() < 1e-5, "{:?} vs {o:?}", l.dir);
            assert_eq!((l.origin, l.plan_key), (at([40, 40]), PLAN_BASE + 32));
        }
        // SOURCE poison: the row's own range (no SrcDamage) with its ELen.
        let f = m.flights.iter().find(|f| f.row.range == 40).expect("spray flight");
        assert_eq!((f.elems[0].etype.as_str(), f.elems[0].len), ("pois", 400));
    }

    fn run(m: &mut MonsterMissiles, r: &mut UnitRegistry, player: [f32; 3], frames: usize) {
        let _player = crate::map_player_hit::tests::isolated_player();
        for _ in 0..frames {
            m.step(r, player, 0.04);
        }
    }

    #[test]
    fn spike1_row_values_level_velocity_range_and_damage_are_source() {
        let t = tables();
        let (row, d) = &t.missiles["spike1"];
        assert_eq!((row.vel, row.range, row.collide_type, row.size, row.last_collide, row.collide_kill, row.to_hit), (10, 40, 3, 1, true, true, true));
        assert_eq!((d.id, d.vel_lev, d.src_damage, d.hit_shift, d.min_damage, d.max_damage), (7, 8, 128, 8, 1, 2));
        // Normal: MonsterSkillBonus 0 + 1.
        let level = missile_level(t.skill_bonus);
        assert_eq!(level, 1);
        assert_eq!(missile_vel(d, level), 11);
        assert_eq!(missile_range(d, level), 40);
        // A2 x monlvl level 1 DM 2 % / TH 8 %: 15 -> 0, 25 -> 0, to-hit 134 -> 10.
        let m = &t.monsters["quillrat1"];
        assert_eq!(owner_stats(&t, m, 1), (0, 0, 10));
        // (1 + 0) << 8 .. (2 + 0) << 8, the owner share 0.
        assert_eq!(damage_range(d, level, 0, 0), Ok([256, 512]));
        // An owner share: 128 x (3 << 8) / 128.
        assert_eq!(damage_range(d, level, 3, 4), Ok([256 + 768, 512 + 1024]));
        // Level 2 adds MinLevDam1 / MaxLevDam1 (3) before the shift.
        assert_eq!(damage_range(d, 2, 0, 0), Ok([4 << 8, 5 << 8]));
        let mut seed = D2Seed { lo: 1, hi: 2 };
        for _ in 0..50 {
            let v = roll_damage256(&mut seed, [256, 512]);
            assert!((256..512).contains(&v), "{v}");
        }
        assert_eq!(roll_damage256(&mut seed, [0, 512]), 0);
        // 11 -> (11 << 8) * 75 / 100 = 2112 Q16 per tick on a 4096 aim = 0.5156 sub-tiles = 25.78 world/s.
        assert!((speed_world_per_s(11) - 25.78125).abs() < 1e-4);
    }

    #[test]
    fn the_shoot_frame_launches_from_the_monster_toward_the_target_and_the_mode_without_missile_does_not() {
        let (r, ids) = world(vec![rat()], &[(0, [20, 20])]);
        let mut m = missiles(open(80, 80));
        let player = at([30, 20]);
        assert!(!m.shoot(&r, &r.kinds()[0], ids[0], UnitMode::Attack1, player, 0), "A1 has no missile: the melee hit");
        assert_eq!(m.flying(), 0);
        assert!(m.shoot(&r, &r.kinds()[0], ids[0], UnitMode::Attack2, player, 0));
        assert_eq!(m.flying(), 1);
        let l = m.drain_launched();
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].origin, at([20, 20]));
        assert_eq!(l[0].dir, [1.0, 0.0, 0.0]);
        assert_eq!(l[0].plan_key, PLAN_BASE + 7);
        assert!((l[0].life_s - 1.6).abs() < 1e-6);
        assert_eq!(m.stats["quillrat1"].launches, 1);
        // Off: the missile mode is withheld (no flight), and still no melee hit.
        m.on = false;
        assert!(m.shoot(&r, &r.kinds()[0], ids[0], UnitMode::Attack2, player, 0));
        assert_eq!((m.flying(), m.stats["quillrat1"].withheld_off), (1, 1));
        assert!(!m.ready("spike1"));
        m.on = true;
        assert!(m.ready("spike1") && !m.ready("cr_arrow1") && !m.ready(""));
    }

    #[test]
    fn hero_curse_missile_tracks_exact_life_and_keeps_original_wall_and_range_ends() {
        for (kill, wall, immune) in [(false,false,false),(true,false,false),(false,true,false),(false,false,true)] {
            let mut k = rat();
            k.corpse.hostile = true;
            k.hp_range = [50;2];
            let (mut r,ids) = world(vec![k],&[(0,[10,20]),(0,[22,20])]);
            let (owner, victim) = (ids[0],ids[1]);
            let target = crate::corpse::LivingHandle { id:victim, life_generation:r.unit(victim).unwrap().life_generation };
            if immune { r.unit_mut(victim).unwrap().resist_add[0] = 100; }
            let mut grid = open(80,80);
            if wall { Arc::make_mut(&mut grid).flags[20*80+15] = 4; }
            let mut m = missiles(grid);
            let hero = at([15,20]);
            let before = r.unit(victim).unwrap().hp256;
            let mut seen = false;
            for _ in 0..24 {
                let serial = m.launch_cursor();
                let prior_ends = m.ends.len();
                assert!(m.shoot(&r,&r.kinds()[0],owner,UnitMode::Attack2,at([22,20]),0));
                let launched = m.launch_cursor();
                m.bind_launched_target(serial,&r,owner,Some(target));
                if kill && r.unit(victim).unwrap().live() {r.kill(victim,"fixture",None);}
                m.step(&mut r,hero,3.);
                assert_eq!((m.flying(),m.ends.len()),(0,prior_ends+1));
                assert_eq!(m.ends.last().unwrap().0,launched);
                let e = &m.ends.last().unwrap().2;
                assert_ne!(e.kind,EndKind::Player);
                if kill { assert_eq!(e.kind,EndKind::RangeEnd); break; }
                if wall { assert_eq!(e.kind,EndKind::Barrier); break; }
                assert_eq!(e.kind,EndKind::Monster(target));
                if e.roll256.is_some_and(|v|v>0) { seen=true; break; }
            }
            if !wall && !kill {
                assert!(seen);
                assert_eq!(r.unit(victim).unwrap().hp256 < before,!immune);
            }
            assert_eq!(m.stats["quillrat1"].ended_player,0);
        }
    }

    #[test]
    fn source_damage_spikes_snapshot_only_the_active_curse_at_launch() {
        use crate::map_units::{MonsterCurse, MonsterCurseKind};
        let (mut r, ids) = world(vec![rat()], &[(0, [20, 20])]);
        let id = ids[0];
        let player = at([30, 20]);
        let grid = open(80, 80);
        let shoot = |r: &UnitRegistry| {
            let mut missiles = missiles(grid.clone());
            assert!(missiles.shoot(r, &r.kinds()[0], id, UnitMode::Attack2, player, 0));
            missiles
        };
        let mut ordinary = shoot(&r);
        let battle = MonsterCurse { kind: MonsterCurseKind::BattleCry, rank: 20, began: 0,
            expire: 1, armor_pct: -88, damage_pct: -44 };
        let weaken = MonsterCurse { kind: MonsterCurseKind::Weaken, damage_pct: -52,
            armor_pct: 0, ..battle };
        r.apply_monster_curse(id, battle).unwrap();
        let mut battle_spike = shoot(&r);
        r.apply_monster_curse(id, weaken).unwrap();
        let mut weakened_spike = shoot(&r);
        r.step_frames(0.08);
        assert!(r.monster_curse(id).is_none());

        for volley in [&mut ordinary, &mut battle_spike, &mut weakened_spike] {
            run(volley, &mut r, player, 60);
            assert!(volley.ends.iter().any(|(_, _, end)| end.kind == EndKind::Player));
        }
        let roll = |volley: &MonsterMissiles| volley.ends[0].2.roll256.unwrap();
        let raw = roll(&ordinary);
        assert_eq!(roll(&battle_spike), missile_dmg_pct(raw, -44));
        assert_eq!(roll(&weakened_spike), missile_dmg_pct(raw, -52));
        assert_eq!(battle_spike.ends[0].2.tick, ordinary.ends[0].2.tick);
        assert_eq!(weakened_spike.ends[0].2.tick, ordinary.ends[0].2.tick);
        assert!(weakened_spike.ends[0].2.elem256.is_empty());
    }

    #[test]
    fn the_spike_ends_at_the_standing_character_with_the_source_roll() {
        let (mut r, ids) = world(vec![rat()], &[(0, [20, 20])]);
        let mut m = missiles(open(80, 80));
        let player = at([30, 20]);
        m.shoot(&r, &r.kinds()[0], ids[0], UnitMode::Attack2, player, 0);
        let l = m.drain_launched().remove(0);
        run(&mut m, &mut r, player, 60);
        assert_eq!(m.flying(), 0);
        let (_, kind, e) = &m.ends[0];
        assert_eq!(kind, "quillrat1");
        assert_eq!(e.kind, EndKind::Player);
        // 0.5156 sub-tiles per tick from the centre of x 20: the plus-shaped character footprint (size 2) at x 30 is
        // touched from x 29 on (tick 17: 20.5 + 17 x 0.5156 = 29.27).
        assert_eq!(e.cell[1], 20);
        assert!((28..=30).contains(&e.cell[0]), "{e:?}");
        assert!((14..=19).contains(&e.tick), "{e:?}");
        let v = e.roll256.unwrap();
        assert!((256..512).contains(&v), "{v}");
        assert_eq!(m.stats["quillrat1"].ended_player, 1);
        // The drawn missile stops at the end age.
        assert_eq!(l.shared.end_s(), Some(e.age_s));
    }

    #[test]
    fn owner_and_other_monsters_are_skipped_and_the_spike_flies_on_to_the_character() {
        // A zombie stands on the line between the rat and the character: not hostile to the rat's missile.
        let mut z = UnitKind::blank("zombie1", "zombie1");
        z.size = [2, 2];
        let (mut r, ids) = world(vec![rat(), z], &[(0, [20, 20]), (1, [25, 20])]);
        let mut m = missiles(open(80, 80));
        let player = at([32, 20]);
        m.shoot(&r, &r.kinds()[0], ids[0], UnitMode::Attack2, player, 0);
        run(&mut m, &mut r, player, 60);
        let (_, _, e) = &m.ends[0];
        assert_eq!(e.kind, EndKind::Player, "{e:?}");
        assert!(e.cell[0] >= 30, "the spike passed the zombie at x 25: {e:?}");
    }

    #[test]
    fn the_spike_ends_at_its_range_without_a_target_and_at_a_barrier() {
        let (mut r, ids) = world(vec![rat()], &[(0, [10, 10])]);
        let mut m = missiles(open(200, 200));
        // A character far up the diagonal but off the line after launch: it moves away (out of the path).
        let aim = at([60, 10]);
        m.shoot(&r, &r.kinds()[0], ids[0], UnitMode::Attack2, aim, 0);
        run(&mut m, &mut r, at([10, 150]), 60);
        let (_, _, e) = &m.ends[0];
        assert_eq!((e.kind, e.tick), (EndKind::RangeEnd, 40));
        assert_eq!(e.roll256, None);
        // A missile barrier (0x4) across x 15.
        let mut g = CollisionGrid { width: 80, height: 80, flags: vec![0; 6400], known: vec![1; 6400], sha256: String::new() };
        for z in 0..80 {
            g.flags[z * 80 + 15] = 0x4;
        }
        let mut m = missiles(Arc::new(g));
        m.shoot(&r, &r.kinds()[0], ids[0], UnitMode::Attack2, aim, 0);
        run(&mut m, &mut r, aim, 60);
        let (_, _, e) = &m.ends[0];
        assert_eq!(e.kind, EndKind::Barrier, "{e:?}");
        assert!(e.cell[0] < 15, "{e:?}");
    }

    #[test]
    fn a_target_too_far_gives_no_missile_and_a_target_on_the_own_subtile_aims_plus_one() {
        let (r, ids) = world(vec![rat()], &[(0, [10, 10])]);
        let mut m = missiles(open(300, 300));
        m.shoot(&r, &r.kinds()[0], ids[0], UnitMode::Attack2, at([110, 10]), 0);
        assert_eq!((m.flying(), m.stats["quillrat1"].too_far), (0, 1));
        m.shoot(&r, &r.kinds()[0], ids[0], UnitMode::Attack2, at([10, 10]), 0);
        let l = m.drain_launched();
        assert_eq!(l.len(), 1);
        let s = std::f32::consts::FRAC_1_SQRT_2;
        assert!((l[0].dir[0] - s).abs() < 1e-6 && (l[0].dir[2] - s).abs() < 1e-6, "{:?}", l[0].dir);
    }

    #[test]
    fn quill_rat_aip3_extra_spikes_follow_the_seis_seed() {
        let (r, ids) = world(vec![rat()], &[(0, [20, 20])]);
        let mut m = missiles(open(80, 80));
        let player = at([30, 20]);
        m.shoot(&r, &r.kinds()[0], ids[0], UnitMode::Attack2, player, 2);
        let l = m.drain_launched();
        assert_eq!(l.len(), 3);
        assert_eq!(m.stats["quillrat1"].extra, 2);
        // The sign rolls of the 'SEIS' seed, high word = unit id.
        let mut seed = D2Seed { lo: SEIS, hi: ids[0] as u32 };
        let (mut ox, mut oy) = (5i64, 5i64);
        for spike in &l[1..] {
            if seed.roll() as u32 & 1 != 0 {
                ox = -ox;
            }
            if seed.roll() as u32 & 1 != 0 {
                oy = -oy;
            }
            let t = at([30 + ox, 20 + oy]);
            let to = [t[0] - spike.origin[0], t[2] - spike.origin[2]];
            let n = (to[0] * to[0] + to[1] * to[1]).sqrt();
            assert!((spike.dir[0] - to[0] / n).abs() < 1e-6 && (spike.dir[2] - to[1] / n).abs() < 1e-6);
        }
        assert_eq!(SEIS, 0x5345_4953);
    }
}
