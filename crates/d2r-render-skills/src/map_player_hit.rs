//! path Seam A: monster blows on the character. Life, defence and block come from the
//! installed charstats row and the character level. The to-hit roll, damage, critical strike, hit class and get-hit
//! recovery gate follow the classic reference rules. The blows come from monster `PlayerAttacked` melee events and
//! from the end of a Seam B monster missile at the character (`map_monster_missile`).
//!
//! SOURCE (classic reference D2MOO 2eef3a65, D2Game unless noted):
//! * Life: `PlayerStats.cpp` new character `HITPOINTS = MAXHP = (charstats vit + hpadd) << 8` at level 1; a level up
//!   adds `levels x LifePerLevel << 6` (charstats `LifePerLevel` in quarter points).
//! * Defence: D2Common `UNITS_GetDefense` = `DEXTERITY / 4 + ARMORCLASS` (+ item / skill percent, none here);
//!   `SUNITDMG_IsHitSuccessful` adds `ARMORCLASS_VS_HTH` or `_VS_MISSILE` (none here).
//! * Block: D2Common `UNITS_GetBlockRate` is 0 for a player without an equipped shield; `SUNITDMG_ApplyDodge` gives
//!   nothing without evade / avoid / dodge / weapon block stats, so no defender roll happens.
//! * To-hit: `SUNITDMG_IsHitSuccessful` with a monster attacker: attack rate `stat value + 5 x DEX + TOHIT`, percent
//!   from `ITEM_TOHIT_PERCENT` (0); chance `clamp(2 x AL x factor / (DL + AL), 5, 95)` with
//!   `factor = 100 x hit / (hit + defence)`; the roll is `attacker seed % 100 < chance`.
//!   Melee: `MONSTERMODE_AllocateTargetCombat` calls `SUNITDMG_GetResultFlags(.., 0, 0)` (stat value 0);
//!   a player defender in run mode is hit without a roll. Missile: `MISSMODE` collision calls
//!   `IsHitSuccessful(owner, unit, missile TOHIT, 1)` only for a missiles.txt row with `ToHit`; the missile TOHIT is
//!   the monster's TOHIT (`Skills.cpp` `nAttBonus`).
//! * Monster mode stats: `MonsterMode.cpp` sets MINDAMAGE / MAXDAMAGE / TOHIT from the A1 or A2 columns for the
//!   mode (Seam B `owner_stats`, monlvl DM / TH ratio).
//! * Melee damage: `SUNITDMG_ApplyDamageBonuses` for a unit without a weapon: `max(MIN, 1) << 8` ..
//!   `max(MAX, 2) << 8`, max raised to min + 256 when not above, damage percent `DAMAGEPERCENT + STRENGTH` (0 for
//!   these monsters), `min + RollLimited(max - min)` on the attacker seed; source damage 128 = whole.
//! * Critical strike: `D2GAME_MONSTER_ApplyCriticalDamage` (Monster.cpp): monstats `Crit` percent on the attacker
//!   seed doubles every damage and sets hit class layer 0x10 (`SUNITDMG_SetHitClass`).
//! * Hit class: melee `dwHitClass |= UNITS_GetHitClass(attacker)` = monstats2 `HitClass`; missile
//!   `(hit class & 0xF0) | missiles.txt HitClass`; then, only while no layer bit is set (a critical strike sets 0x10
//!   first), `SUNITDMG_GetHitClass` gives 0xD for a base of 0 and adds the element layer of the first element with
//!   damage from a rotating start: cold 0x30, fire 0x20, lightning 0x40, poison 0x50 (the start matters only with
//!   two or more elements; one element per missile here). Enum `D2C_HitClassIds` (D2Common `D2DataTbls.h`).
//! * Elemental missile damage (ShamanFire `shafire1`): the missile's elemental roll adds to the total; resists are 0
//!   without gear (Normal), so it keeps 100 %.
//! * Get-hit: `GetResultFlags` sets GETHIT on a successful melee hit; a missile sets it from missiles.txt `GetHit`
//!   (`MISSMODE_SetDamageFlags`). The player branch of the damage result enters player mode 4 when the
//!   unit is stunned or `SUNITDMG_ShouldSkipHitRecovery` is false: skip when frozen, all poison, total < 256,
//!   total < max / d, total < max / (d / 2) with a defender roll bit 0 clear, total < max / (d / 4) with bits 0-1
//!   clear; d = 8 (hit class 2, 6, 10, 11), 64 (5), 32 (4, 8), else 16 (the whole value with layers).
//! * Total: `SUNITDMG_CalculateTotalDamage` keeps full damage at zero resistance. The Paladin resistance auras
//!   reduce the matching elemental damage after the critical roll. WILLDIE when `total & ~0xFF > hp & ~0xFF`.
//!
//! HOST POLICY (said on the start line): the character is the Sorceress at level `D2R_PLAYER_LEVEL` (default 1,
//! the new character), base character stats (no stat points, no gear, no potions); **life stops at 1** (no death,
//! WILLDIE never set, the get-hit gate runs as for any hit); the attacker and defender seeds are host streams
//! (map seed and unit id, as the AI seed); the viewer passes no player mode, so the run-mode automatic hit is not
//! applied; no life regeneration (not ported); Normal difficulty, one player. Off: `D2R_PLAYER_DAMAGE=0` (no
//! events, no life change; weaponcast then keeps its `PlayerAttacked` get-hit).
//! UNRESOLVED: monstats elemental modes (`El1Mode`..) on a blow are not ported (none of the viewer kinds use them on
//! A1 / A2 at Normal is not verified); stun, freeze and poison states of the character are not tracked.

use std::collections::BTreeMap;
use std::sync::{Mutex, atomic::{AtomicU64, Ordering}};

use crate::map_monster_missile::{owner_stats, Tables};
use crate::map_units::{D2Seed, UnitEventKind, UnitId, UnitRegistry};

/// classes hooks used by Seam A. classfx exists with `map-particles`; without it (the default-feature
/// build) each hook is its own off path: defence unchanged, base mana rate, no sweep line (perf feature-gate repair).
mod class {
    #[cfg(feature = "map-particles")]
    pub(super) use crate::classfx::sweep_on;
    #[cfg(feature = "map-particles")]
    pub(super) fn defense(flat: i32) -> i32 {
        if crate::skill_identity::retail(crate::classfx::frozen_armor::ID)
            || crate::skill_identity::retail(crate::classfx::shiver_armor::ID)
        {
            crate::classfx::frozen_armor::defense(flat)
        } else {
            flat
        }
    }
    #[cfg(feature = "map-particles")]
    pub(super) fn regen_per_frame256(class: &str, multiplier: i32) -> i32 {
        if crate::skill_identity::retail(crate::classfx::warmth::ID) {
            crate::classfx::warmth::regen_per_frame256(class, multiplier)
        } else {
            multiplier
        }
    }
    #[cfg(not(feature = "map-particles"))]
    pub(super) fn defense(flat: i32) -> i32 {
        flat
    }
    #[cfg(not(feature = "map-particles"))]
    pub(super) fn regen_per_frame256(_class: &str, multiplier: i32) -> i32 {
        multiplier
    }
    #[cfg(not(feature = "map-particles"))]
    pub(super) fn sweep_on() -> bool {
        false
    }
}

pub const PLAYER_DAMAGE_ENV: &str = "D2R_PLAYER_DAMAGE";
pub const PLAYER_LEVEL_ENV: &str = "D2R_PLAYER_LEVEL";
/// HOST POLICY: the viewer's character class row.
pub const PLAYER_CLASS: &str = "Sorceress";
/// HOST POLICY seed streams (xor with the map seed).
pub(crate) const ATTACKER_SEED_STREAM: u64 = 0x5EA_A11_A77;
const PLAYER_SEED_STREAM: u64 = 0x5EA_A11_DEF;
/// Events kept for readers between two takes.
const HIT_QUEUE_CAP: usize = 256;

/// Seam A is on unless `D2R_PLAYER_DAMAGE=0`.
pub fn on() -> bool {
    std::env::var(PLAYER_DAMAGE_ENV).map_or(true, |v| v.trim() != "0")
}

/// HOST POLICY character level: `D2R_PLAYER_LEVEL` (1..99), default 1.
pub fn player_level() -> i32 {
    std::env::var(PLAYER_LEVEL_ENV).ok().and_then(|v| v.trim().parse::<i32>().ok()).map_or(1, |v| v.clamp(1, 99))
}

/// `MONSTERUNIQUE_CalculatePercentage(value, pct, div)` as 64-bit `value x pct / div`.
fn scale_percent(value: i32, pct: i32, div: i32) -> i32 {
    if div == 0 {
        return 0;
    }
    (value as i64 * pct as i64 / div as i64) as i32
}

/// The charstats columns Seam A uses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CharStats {
    pub class: String,
    pub strength: i32,
    pub dexterity: i32,
    pub vitality: i32,
    pub hpadd: i32,
    /// Quarter points per level.
    pub life_per_level: i32,
    pub to_hit_factor: i32,
    pub block_factor: i32,
}

impl CharStats {
    /// Max life (1/256) at `level`: SOURCE `(vit + hpadd) << 8` + `(level - 1) x LifePerLevel << 6`.
    pub fn max_life256(&self, level: i32) -> i32 {
        ((self.vitality + self.hpadd) << 8) + (((level.max(1) - 1) * self.life_per_level) << 6)
    }
    /// SOURCE `UNITS_GetDefense` without gear: DEX / 4.
    pub fn defense(&self) -> i32 {
        self.dexterity / 4
    }
}

/// missiles.txt columns of a monster missile for the hit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MissileHit {
    pub hit_class: u32,
    pub to_hit: bool,
    pub get_hit: bool,
    pub soft_hit: bool,
    pub knock_back: i32,
}

/// The table rows of Seam A.
#[derive(Clone, Debug, Default)]
pub struct HitTables {
    pub chars: CharStats,
    mana_profiles: BTreeMap<String, ManaProfile>,
    /// monstats `Crit` (lower-case Id).
    pub crit: BTreeMap<String, i32>,
    /// monstats2 `HitClass` (lower-case Id).
    pub hit_class: BTreeMap<String, u32>,
    pub missiles: BTreeMap<String, MissileHit>,
}

fn rows(text: &str) -> Vec<BTreeMap<String, String>> {
    let mut lines = text.lines();
    let Some(head) = lines.next() else { return Vec::new() };
    let head: Vec<&str> = head.split('\t').map(str::trim).collect();
    lines.filter(|l| !l.trim().is_empty()).map(|l| head.iter().zip(l.split('\t').chain(std::iter::repeat(""))).map(|(h, v)| (h.to_string(), v.trim().to_string())).collect()).collect()
}

fn int(r: &BTreeMap<String, String>, k: &str) -> i32 {
    r.get(k).and_then(|v| v.parse().ok()).unwrap_or(0)
}

impl HitTables {
    pub fn parse(charstats_txt: &[u8], monstats_txt: &[u8], monstats2_txt: &[u8], missiles_txt: &[u8], class: &str) -> Result<Self, String> {
        let char_rows = rows(&String::from_utf8_lossy(charstats_txt));
        let c = char_rows.iter()
            .find(|r| r.get("class").is_some_and(|v| v.eq_ignore_ascii_case(class)))
            .ok_or_else(|| format!("charstats.txt has no row {class}"))?;
        let chars = CharStats {
            class: class.to_string(),
            strength: int(c, "str"),
            dexterity: int(c, "dex"),
            vitality: int(c, "vit"),
            hpadd: int(c, "hpadd"),
            life_per_level: int(c, "LifePerLevel"),
            to_hit_factor: int(c, "ToHitFactor"),
            block_factor: int(c, "BlockFactor"),
        };
        if chars.vitality + chars.hpadd <= 0 {
            return Err(format!("charstats.txt {class}: vit + hpadd is {}", chars.vitality + chars.hpadd));
        }
        let mut out = HitTables { chars, ..Default::default() };
        for row in &char_rows {
            if let (Some(name), Some(profile)) = (row.get("class"), ManaProfile::parse(row)) {
                out.mana_profiles.insert(name.to_ascii_lowercase(), profile);
            }
        }
        for r in rows(&String::from_utf8_lossy(monstats_txt)) {
            if let Some(id) = r.get("Id").filter(|v| !v.is_empty()) {
                out.crit.insert(id.to_ascii_lowercase(), int(&r, "Crit"));
            }
        }
        for r in rows(&String::from_utf8_lossy(monstats2_txt)) {
            if let Some(id) = r.get("Id").filter(|v| !v.is_empty()) {
                out.hit_class.insert(id.to_ascii_lowercase(), int(&r, "HitClass").max(0) as u32);
            }
        }
        for r in rows(&String::from_utf8_lossy(missiles_txt)) {
            if let Some(id) = r.get("Missile").filter(|v| !v.is_empty()) {
                let flag = |k: &str| int(&r, k) != 0;
                out.missiles.insert(
                    id.clone(),
                    MissileHit { hit_class: int(&r, "HitClass").max(0) as u32, to_hit: flag("ToHit"), get_hit: flag("GetHit"), soft_hit: flag("SoftHit"), knock_back: int(&r, "KnockBack") },
                );
            }
        }
        Ok(out)
    }
}

#[derive(Clone, Copy, Debug)]
struct ManaProfile {
    energy: u8,
    per_level: u8,
    regen: u8,
}

impl ManaProfile {
    fn parse(row: &BTreeMap<String, String>) -> Option<Self> {
        let field = |key: &str| row.get(key)?.parse::<u8>().ok();
        Some(Self { energy: field("int")?, per_level: field("ManaPerLevel")?, regen: field("ManaRegen")? })
    }

    fn at_level(self, level: i32) -> ManaState {
        // PLRSTATS_SetStatsForNew character energy and PLRSTATS_LevelUp quarter points.
        let max256 = (i32::from(self.energy) << 8) + (((level.clamp(1, 99) - 1) * i32::from(self.per_level)) << 6);
        // EVENTS_ManaRegen, with no equipment, resource effects or invested energy.
        let divisor = if self.regen == 0 { 7500 } else { 25 * i32::from(self.regen) };
        ManaState { value: PlayerMana { current256: max256, max256 }, per_frame256: (max256 / divisor).max(1) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct PlayerMana {
    pub current256: i32,
    pub max256: i32,
}

struct ManaState {
    value: PlayerMana,
    per_frame256: i32,
}

impl ManaState {
    fn can_afford_cast(&self, amount256: i32, unlimited: bool) -> bool {
        amount256 >= 0 && (unlimited || amount256 <= self.value.current256)
    }

    fn spend_cast(&mut self, amount256: i32, unlimited: bool) -> bool {
        if !self.can_afford_cast(amount256, unlimited) {
            return false;
        }
        if !unlimited {
            self.value.current256 -= amount256;
        }
        true
    }

    fn restore(&mut self, amount256: i32) {
        self.value.current256 += amount256.clamp(0, self.value.max256 - self.value.current256);
    }
}

/// SOURCE `SUNITDMG_IsHitSuccessful`: the chance to hit in percent (5..95).
pub fn chance_to_hit(attack_rate: i32, to_hit_pct: i32, defense: i32, attacker_level: i32, defender_level: i32) -> i32 {
    let mut def = defense;
    let mut hit = attack_rate + scale_percent(attack_rate, to_hit_pct, 100);
    if defense < 0 {
        hit -= defense;
        def = 0;
    }
    if hit < 0 {
        def -= hit;
        hit = 0;
    }
    def = def.max(0);
    let div = hit + def;
    let factor = if div != 0 { 100 * hit / div } else { 100 };
    let levels = defender_level + attacker_level;
    // HOST guard: the source divides by the level sum; both levels are at least 1 here.
    let chance = if levels > 0 { 2 * attacker_level * factor / levels } else { 95 };
    chance.clamp(5, 95)
}

/// SOURCE roll of `IsHitSuccessful`: `attacker seed % 100 < chance`.
pub fn roll_to_hit(seed: &mut D2Seed, chance: i32) -> bool {
    ((seed.roll() as u32) % 100) < chance as u32
}

/// SOURCE `SUNITDMG_ShouldSkipHitRecovery` divisor for the whole hit class value.
pub fn recovery_divisor(hit_class: u32) -> i32 {
    match hit_class {
        2 | 6 | 10 | 11 => 8,
        5 => 64,
        4 | 8 => 32,
        _ => 16,
    }
}

/// SOURCE `SUNITDMG_ShouldSkipHitRecovery`, player branch (no frozen or all-poison blows here). The defender seed
/// rolls only when the earlier tests reach it.
pub fn skip_hit_recovery(seed: &mut D2Seed, total256: i32, max256: i32, hit_class: u32) -> bool {
    if total256 < 256 {
        return true;
    }
    let d = recovery_divisor(hit_class);
    if total256 < max256 / d {
        return true;
    }
    if total256 < max256 / (d / 2) && seed.roll() & 1 == 0 {
        return true;
    }
    if total256 < max256 / (d / 4) && seed.roll() & 3 == 0 {
        return true;
    }
    false
}

/// SOURCE `SUNITDMG_GetHitClass` element layer of a missiles.txt `EType` with damage (None for the others).
pub fn elem_layer(etype: &str) -> Option<u32> {
    match etype.to_ascii_lowercase().as_str() {
        "cold" => Some(0x30),
        "fire" => Some(0x20),
        "ltng" => Some(0x40),
        "pois" => Some(0x50),
        _ => None,
    }
}

/// One elemental part of a blow (SOURCE `D2DamageStrc` field): `dmg256` in 1/256 life (poison: per frame) and the
/// length in frames (cold, poison).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ElemPart {
    pub etype: String,
    pub dmg256: i32,
    pub len: i32,
}

/// The parts that take life at once (fire, lightning, magic, cold). Poison runs as a state
/// ([`PlayerHits::advance`]); other types have no life stat.
pub fn direct_elem(etype: &str) -> bool {
    matches!(etype, "fire" | "ltng" | "mag" | "cold")
}

/// The sum of the direct parts.
pub fn direct_sum(parts: &[ElemPart]) -> i32 {
    parts.iter().filter(|p| direct_elem(&p.etype)).map(|p| p.dmg256.max(0)).sum()
}

/// SOURCE hit class of a blow: `0x10 | base` for a critical strike (`SUNITDMG_SetHitClass`; GetHitClass is then
/// skipped), else `SUNITDMG_GetHitClass`: base (0xD for 0) | the layer of the first element with damage in the table
/// cold, fire, lightning, poison from the rotating start `rotation % 4` (the SOURCE static counter steps on every
/// call; HOST: one counter per character).
pub fn hit_class(base: u32, crit: bool, parts: &[ElemPart], rotation: &mut u32) -> u32 {
    const MAP: [&str; 4] = ["cold", "fire", "ltng", "pois"];
    let base = base & 0xF;
    if crit {
        return 0x10 | base;
    }
    let start = (*rotation % 4) as usize;
    *rotation = rotation.wrapping_add(1);
    let dmg = |t: &str| parts.iter().filter(|p| p.etype == t).map(|p| p.dmg256).sum::<i32>();
    let layer = (start..start + 4).map(|i| MAP[i % 4]).find(|t| dmg(t) > 0).and_then(elem_layer).unwrap_or(0);
    (if base == 0 { 0xD } else { base }) | layer
}

/// SOURCE `SUNITDMG_FillDamageValues` elemental rolls of a monster attacker (source damage 128, mastery 0): fire,
/// lightning, cold, magic when `max << 8 >= 8`: `SUNITDMG_RollDamageValueInRange(min << 8, max << 8)` (min, plus
/// `ITEMS_RollLimitedRandomNumber(max - min)` when max > min); then poison when max > 0, unshifted.
pub fn roll_melee_elems(seed: &mut D2Seed, elems: &[crate::map_monster_missile::OwnerElem]) -> Vec<ElemPart> {
    let mut out = Vec::new();
    for t in ["fire", "ltng", "cold", "mag", "pois"] {
        for e in elems.iter().filter(|e| e.etype == t) {
            let sh = if t == "pois" { 0 } else { 8 };
            let (lo, hi) = (e.min << sh, e.max << sh);
            if (t == "pois" && hi <= 0) || (t != "pois" && hi < 8) {
                continue;
            }
            let mut v = lo;
            if hi > lo {
                v += seed.roll_limited(hi - lo) as i32;
            }
            out.push(ElemPart { etype: t.to_string(), dmg256: v.max(0), len: e.len });
        }
    }
    out
}

/// Console text of the parts of a blow.
fn parts_text(phys: i32, parts: &[ElemPart]) -> String {
    if parts.is_empty() {
        return String::new();
    }
    let mut s = format!(": physical {:.2}", phys as f32 / 256.0);
    for p in parts {
        s += &match p.etype.as_str() {
            "pois" => format!(" + pois {}/256 per frame for {} frames", p.dmg256, p.len),
            "cold" if p.len > 0 => format!(" + cold {:.2} (chill {} frames UNRESOLVED)", p.dmg256 as f32 / 256.0, p.len),
            t if direct_elem(t) => format!(" + {t} {:.2}", p.dmg256 as f32 / 256.0),
            t => format!(" + {t} {} (UNRESOLVED, not applied)", p.dmg256),
        };
    }
    s
}

/// SOURCE `SUNITDMG_ApplyDamageBonuses` for a monster without a weapon (damage percent 0, source damage 128).
pub fn roll_melee256(seed: &mut D2Seed, min: i32, max: i32) -> i32 {
    roll_melee_pct256(seed, min, max, 0)
}

/// SOURCE `SUNITDMG_ApplyDamageBonuses` for a monster without a weapon with STAT_DAMAGEPERCENT `pct` (at least -90):
/// min and max (1/256, after the 1 / 2 floors) each grow by `CalculatePercentage(v, pct, 100)`, then min + a roll of
/// max - min when max > min.
pub fn roll_melee_pct256(seed: &mut D2Seed, min: i32, max: i32, pct: i32) -> i32 {
    let mut lo = min.max(1) << 8;
    let mut hi = max.max(2) << 8;
    if hi <= lo {
        hi = lo + 256;
    }
    let pct = pct.max(-90);
    lo += scale_percent(lo, pct, 100);
    hi += scale_percent(hi, pct, 100);
    let mut v = lo;
    if hi > lo {
        v += seed.roll_limited(hi - lo) as i32;
    }
    v.max(0)
}

/// SOURCE `D2GAME_MONSTER_ApplyCriticalDamage` roll: `attacker seed % 100 < Crit` (no roll for Crit 0).
pub fn roll_crit(seed: &mut D2Seed, crit: i32) -> bool {
    crit > 0 && ((seed.roll() as u32) % 100) < crit as u32
}

/// The character's life for the HUD globe (ui reads it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerLife {
    pub life256: i32,
    pub max256: i32,
}

/// One blow that hit the character (weaponcast reads these with [`take_player_hits`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerHit {
    pub seq: u64,
    pub attacker: UnitId,
    pub melee: bool,
    /// SOURCE damage after defence and resists (1/256 life).
    pub damage256: i32,
    pub physical256: i32,
    /// Life after the hit, HOST POLICY floor at 256 (1 life).
    pub life256: i32,
    pub max256: i32,
    /// SOURCE get-hit gate: the character enters the get-hit mode.
    pub recover: bool,
}

/// What a monster blow brings to the hit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blow {
    pub attacker: UnitId,
    pub monstats: String,
    pub melee: bool,
    pub attacker_level: i32,
    /// `IsHitSuccessful` stat value: 0 for melee, the missile TOHIT for a missile.
    pub stat_value: i32,
    /// The attacker's TOHIT stat for the mode.
    pub attacker_to_hit: i32,
    /// Melee: the mode MINDAMAGE / MAXDAMAGE (whole points). Missile: unused.
    pub min_max: [i32; 2],
    /// Missile: the damage already rolled by the missile (1/256, every type), None for melee.
    pub missile_roll256: Option<i32>,
    /// Missile: the elemental rolls (`missile_roll256` holds physical + the direct parts).
    pub elem256: Vec<ElemPart>,
    /// Melee: the mode's elemental stats (SOURCE monstats El columns), rolled after the physical damage.
    pub melee_elem: Vec<crate::map_monster_missile::OwnerElem>,
    /// Console notes on elemental columns not applied.
    pub elem_note: String,
    /// The roll happens (melee always; a missile only when its row has `ToHit`, else it always hits).
    pub roll_to_hit: bool,
    /// Console text for a blow without its own roll (where the to-hit happened).
    pub to_hit_note: &'static str,
    /// GETHIT flag of the result (melee: on a hit; missile: missiles.txt `GetHit`).
    pub get_hit: bool,
    /// monstats2 `HitClass` (melee) or missiles.txt `HitClass` (missile).
    pub base_hit_class: u32,
    /// Melee: STAT_DAMAGEPERCENT of the attacker (unique mod strong), applied by `SUNITDMG_ApplyDamageBonuses`.
    pub dmg_pct: i32,
    /// STAT_ITEM_TOHIT_PERCENT of the attacker (unique mod strong), the to-hit percent of `IsHitSuccessful`.
    pub to_hit_pct: i32,
    /// Unique mod 7 (curse): the Amplify Damage curse this attacker casts after a successful hit ([`AmpCurse`]).
    pub amp_curse: Option<AmpCurse>,
}

/// SOURCE `MONSTERUNIQUE_CastAmplifyDamage` / `MONSTERUNIQUE_CurseCallback_ApplyAmplifyDamage` (unique mod 7, the
/// successful-hit callback of a unique): skill level max(STAT_LEVEL / 5 + 1, 1); duration `auralencalc` ln34 =
/// Param3 + (level - 1) x Param4 frames; `aurastat1` damageresist = `aurastatcalc1` -par5; state amplifydamage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AmpCurse {
    pub skill_level: i32,
    pub frames: i32,
    pub damage_resist: i32,
}

/// The curse on the character: STAT_DAMAGERESIST until the unit frame `expire`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CurseState {
    pub damage_resist: i32,
    pub expire: u64,
    pub attacker: UnitId,
}

/// SOURCE `SUNITDMG_ApplyResistancesAndAbsorb` for the physical row (STAT_DAMAGERESIST, no reduction, no absorb on
/// the base character): a resist above 0 is capped at 50 for a player, below 0 at -100; damage x (100 - resist) / 100.
pub fn apply_damage_resist(phys256: i32, resist: i32) -> i32 {
    if phys256 <= 0 {
        return 0;
    }
    let r = if resist > 0 { resist.clamp(-100, 50) } else { resist.max(-100) };
    if r == 0 {
        return phys256;
    }
    scale_percent(phys256, 100 - r.min(100), 100)
}

/// The unique mods of one monster (monumod row ids), registered by the unit owner with [`set_unit_umods`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UMods {
    /// monumod row ids (superuniques `Mod1..Mod3`, or the rolled mods of a unique); 0 is skipped.
    pub mods: Vec<u8>,
    /// SOURCE `bUnique`: true for the unique or super unique itself, false for its minions (and champions).
    pub unique: bool,
    /// The unit's STAT_LEVEL when it differs from monstats `Level` (None: the monstats level).
    pub level: Option<i32>,
}

/// The damage side of the unique mods of one attacker (SOURCE classic `MonsterUnique.cpp`, Normal difficulty).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UModStats {
    /// STAT_DAMAGEPERCENT (strong).
    pub dmg_pct: i32,
    /// STAT_ITEM_TOHIT_PERCENT (strong).
    pub to_hit_pct: i32,
    /// Elemental stats added to the base stat list (fire / lightning / cold enchanted; cold with STAT_COLDLENGTH).
    pub elems: Vec<crate::map_monster_missile::OwnerElem>,
    /// spectralhit (27) on a unique: the min / max of the random element set at each attack (constants 28 / 31).
    pub spectral: Option<[i32; 2]>,
    /// curse (7) on a unique: the Amplify Damage cast after a successful hit (None without the skills.txt row).
    pub amp: Option<AmpCurse>,
    /// Mods without a character-side damage part here (console).
    pub notes: Vec<String>,
}

/// SOURCE classic unique mod stats with a character-side damage part, at Normal (HOST POLICY, as the rest of Seam A):
/// * 5 strong (`MONSTERUNIQUE_UMod5_Strong`): damage % = constants 15 (unique) / 14 (minion), to-hit % = 13 / 12, each
///   x difficultylevels `ChampionDamageBonus` / 100 (D2R also has `UniqueDamageBonus`: equal at Normal, which one D2R
///   reads for a unique is UNRESOLVED);
/// * 9 fire / 17 lightning / 18 cold enchanted (`UMod9` / `UMod17` / `UMod18`): min = monlvl DM x constants 28 (unique) /
///   16 (minion) / 100, max = DM x constants 31 / 19 / 100 (+ difficulty, Normal 0); cold adds STAT_COLDLENGTH
///   5 x level + 100 (level clamped 1 .. last monlvl row);
/// * 27 spectral hit (`MONSTERUNIQUE_ApplyElementalDamage`, mode start callback, uniques only): one of fire, lightning,
///   magic, cold, poison at random, DM x constants 28 / 31 / 100 (the Normal rows at every difficulty); cold and poison
///   length = the mode's length + 40.
/// The monster side of these mods (resistances of `UMod8`, velocity of 6 fast, names, life) is not the character's.
pub fn umod_stats(t: &Tables, u: &UMods, level: i32) -> UModStats {
    let c = |i: usize| t.umod_const.get(i).copied().unwrap_or(0);
    let bonus = |v: i32| t.champion_dmg_bonus.map_or(v, |b| v * b / 100);
    let lvl = level.clamp(1, (t.monlvl.len() as i32 - 1).max(1));
    let dm = t.monlvl.get(lvl as usize).map_or(0, |v| v.0);
    let mut s = UModStats::default();
    if t.umod_const.is_empty() && u.mods.iter().any(|&m| m != 0) {
        s.notes.push("monumod.txt not read: unique mods add nothing".into());
        return s;
    }
    for &m in u.mods.iter().filter(|&&m| m != 0) {
        match m {
            5 => {
                let (d, h) = if u.unique { (c(15), c(13)) } else { (c(14), c(12)) };
                s.dmg_pct += bonus(d);
                s.to_hit_pct += bonus(h);
            }
            9 | 17 | 18 => {
                let (lo, hi) = if u.unique { (c(28), c(31)) } else { (c(16), c(19)) };
                let etype = match m {
                    9 => "fire",
                    17 => "ltng",
                    _ => "cold",
                };
                let len = if m == 18 { 5 * lvl + 100 } else { 0 };
                s.elems.push(crate::map_monster_missile::OwnerElem { etype: etype.into(), min: dm * lo / 100, max: dm * hi / 100, len });
                let extra = match m {
                    9 => "death explosion (CastCorpseExplode) UNRESOLVED",
                    17 => "charged bolts when damaged (CastLightUniqueMissile) UNRESOLVED",
                    _ => "death nova (CastColdUniqueMissile) UNRESOLVED",
                };
                s.notes.push(format!("umod {m}: {extra}"));
            }
            27 => {
                if u.unique {
                    s.spectral = Some([dm * c(28) / 100, dm * c(31) / 100]);
                }
            }
            7 if u.unique => match t.skills.get("Amplify Damage") {
                Some(row) => {
                    let p = row.params;
                    let skill_level = (level / 5 + 1).max(1);
                    s.amp = Some(AmpCurse { skill_level, frames: p[2] + (skill_level - 1) * p[3], damage_resist: -p[4] });
                }
                None => s.notes.push("umod 7 curse: skills.txt row Amplify Damage not read, not applied".into()),
            },
            7 => {}
            other => s.notes.push(format!("umod {other}: no character damage part")),
        }
    }
    s
}

/// SOURCE totals of the mode stats (`SetStatIfListIsValid` on the mode list: monstats El columns, spectral hit) and the
/// base stats (`AddUnitStat`: enchanted): per element the spectral entry replaces the El entry of its type, then the
/// enchanted stats add (min, max and length). `roll` is the spectral element roll (attacker seed % 5).
pub fn merge_umod_elems(el: &[crate::map_monster_missile::OwnerElem], s: &UModStats, roll: Option<u32>) -> Vec<crate::map_monster_missile::OwnerElem> {
    use crate::map_monster_missile::OwnerElem;
    let mut out: Vec<OwnerElem> = el.to_vec();
    if let (Some([lo, hi]), Some(r)) = (s.spectral, roll) {
        let etype = ["fire", "ltng", "mag", "cold", "pois"][(r % 5) as usize];
        let old = out.iter().position(|e| e.etype == etype);
        let len = match etype {
            "cold" | "pois" => old.map_or(0, |i| out[i].len) + 40,
            _ => 0,
        };
        let e = OwnerElem { etype: etype.into(), min: lo, max: hi, len };
        match old {
            Some(i) => out[i] = e,
            None => out.push(e),
        }
    }
    for e in &s.elems {
        match out.iter_mut().find(|o| o.etype == e.etype) {
            Some(o) => {
                o.min += e.min;
                o.max += e.max;
                o.len += e.len;
            }
            None => out.push(e.clone()),
        }
    }
    out
}

/// Counters for the session report.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct HitStats {
    pub blows: u64,
    pub misses: u64,
    pub hits: u64,
    pub crits: u64,
    pub recovers: u64,
    pub damage256: i64,
    /// Amplify Damage curses cast on the character (unique mod 7).
    pub curses: u64,
    pub floored: u64,
    /// Blows with an elemental part that took life.
    pub elem_hits: u64,
    /// Blows whose poison started or refreshed the poison state; blows whose weaker poison was kept out; life taken
    /// by the poison state (1/256).
    pub poisons: u64,
    pub poisons_kept_out: u64,
    pub poison256: i64,
}

/// The character's poison state (SOURCE `SUNITDMG_ApplyPoisonDamage`: a STATE_POISON stat list with STAT_HPREGEN =
/// -damage per frame until the expire frame).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Poison {
    pub per_frame256: i32,
    pub expire: u64,
    pub attacker: UnitId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BoneArmor {
    pub generation: u64,
    pub remaining256: i32,
    pub maximum256: i32,
}

/// The character's side of Seam A.
pub struct PlayerHits {
    pub tables: HitTables,
    pub level: i32,
    pub max256: i32,
    pub life256: i32,
    mana: Option<ManaState>,
    /// classes (CL1.skill-37): the class whose charstats row made the pool (passive regen bonuses).
    mana_class: String,
    prayer_suppresses_regen: bool,
    bone_armor: Option<BoneArmor>,
    map_seed: u64,
    player_seed: D2Seed,
    attacker_seeds: BTreeMap<UnitId, D2Seed>,
    seq: u64,
    pub stats: HitStats,
    pub events: Vec<PlayerHit>,
    /// Unit event cursor of the melee pump.
    cursor: u64,
    /// `SUNITDMG_GetHitClass` rotation counter.
    hit_rotation: u32,
    /// The running poison and the last unit frame the state was advanced to.
    pub poison: Option<Poison>,
    /// The Amplify Damage curse on the character (unique mod 7).
    pub curse: Option<CurseState>,
    frame: u64,
}

impl PlayerHits {
    pub fn new(tables: HitTables, level: i32, map_seed: u64) -> Self {
        let max256 = tables.chars.max_life256(level);
        let mana = tables.mana_profiles.get(&tables.chars.class.to_ascii_lowercase()).map(|profile| profile.at_level(level));
        let mana_class = tables.chars.class.clone();
        Self {
            tables,
            level,
            max256,
            life256: max256,
            mana,
            mana_class,
            bone_armor: None,
            prayer_suppresses_regen: false,
            map_seed,
            player_seed: D2Seed::for_unit(map_seed ^ PLAYER_SEED_STREAM, 0),
            attacker_seeds: BTreeMap::new(),
            seq: 0,
            stats: HitStats::default(),
            events: Vec::new(),
            cursor: 0,
            hit_rotation: 0,
            poison: None,
            curse: None,
            frame: 0,
        }
    }

    /// The start line (HOST POLICY gear and level).
    pub fn start_line(&self) -> String {
        let c = &self.tables.chars;
        format!(
            "906 path player damage (Seam A): {} level {} (HOST POLICY {PLAYER_LEVEL_ENV}, default 1; base character stats, no gear or potions): charstats vit {} hpadd {} LifePerLevel {} -> max life {:.2}; dex {} -> defence {} (SOURCE UNITS_GetDefense); block 0 (no shield, SOURCE UNITS_GetBlockRate); SOURCE SUNITDMG_IsHitSuccessful / ApplyDamageBonuses / MONSTER crit / ShouldSkipHitRecovery; HOST POLICY life stops at 1 (no death), host seed streams, no run-mode automatic hit (player mode not passed), no life regen; {PLAYER_DAMAGE_ENV}=0 off; NOT approved by the user",
            c.class,
            self.level,
            c.vitality,
            c.hpadd,
            c.life_per_level,
            self.max256 as f32 / 256.0,
            c.dexterity,
            c.defense()
        )
    }

    pub fn life(&self) -> PlayerLife {
        PlayerLife { life256: self.life256, max256: self.max256 }
    }

    fn select_mana_class(&mut self, class: &str) {
        self.mana = self.tables.mana_profiles.get(&class.to_ascii_lowercase()).map(|profile| profile.at_level(self.level));
        self.mana_class = class.to_owned();
    }

    fn attacker_seed(&mut self, id: UnitId) -> &mut D2Seed {
        let s = self.map_seed ^ ATTACKER_SEED_STREAM;
        self.attacker_seeds.entry(id).or_insert_with(|| D2Seed::for_unit(s, id))
    }

    /// One monster blow: the to-hit roll, damage, critical strike and get-hit gate. Returns the event of a hit
    /// (None for a miss) and prints one console line either way.
    pub fn blow(&mut self, b: &Blow) -> Option<PlayerHit> {
        self.stats.blows += 1;
        let defense = class::defense(self.tables.chars.defense());
        let (level, crit_pct) = (self.level, self.tables.crit.get(&b.monstats.to_ascii_lowercase()).copied().unwrap_or(0));
        let kind = if b.melee { "melee" } else { "missile" };
        let seed = self.attacker_seed(b.attacker);
        // SOURCE IsHitSuccessful: attack rate = stat value + 5 x DEX (0) + TOHIT; percent 0.
        let attack_rate = b.stat_value + b.attacker_to_hit;
        let chance = chance_to_hit(attack_rate, b.to_hit_pct, defense, b.attacker_level, level);
        if b.roll_to_hit && !roll_to_hit(seed, chance) {
            self.stats.misses += 1;
            println!(
                "906 path player blow {kind} unit {} {}: MISS (SOURCE to-hit {chance} %: attack rate {attack_rate}, defence {defense}, levels {} vs {level})",
                b.attacker, b.monstats, b.attacker_level
            );
            return None;
        }
        // Damage: melee rolls the physical damage, then the mode's elemental stats on the attacker seed (SOURCE
        // `SUNITDMG_FillDamageValues`); a missile brings its roll (physical + direct parts) and its parts. Then the
        // SOURCE monster critical strike (`D2GAME_MONSTER_ApplyCriticalDamage`, attacker seed) doubles every part.
        let (mut phys, mut parts) = match b.missile_roll256 {
            Some(v) => ((v.max(0) - direct_sum(&b.elem256)).max(0), b.elem256.clone()),
            None => {
                let p = roll_melee_pct256(seed, b.min_max[0], b.min_max[1], b.dmg_pct);
                (p, roll_melee_elems(seed, &b.melee_elem))
            }
        };
        let crit = roll_crit(seed, crit_pct);
        if crit {
            phys *= 2;
            for p in &mut parts {
                p.dmg256 *= 2;
            }
            self.stats.crits += 1;
        }
        // The physical component spends Bone Armor at the absorb event, before resistance.
        if let Some(armor) = &mut self.bone_armor {
            let absorbed = phys.max(0).min(armor.remaining256);
            phys -= absorbed;
            armor.remaining256 -= absorbed;
            if armor.remaining256 == 0 {
                self.bone_armor = None;
            }
        }
        // SOURCE `SUNITDMG_ApplyResistancesAndAbsorb` (physical): STAT_DAMAGERESIST of a running curse.
        let resist = self.curse.filter(|c| c.expire > self.frame).map_or(0, |c| c.damage_resist);
        let cursed = resist != 0;
        if cursed {
            phys = apply_damage_resist(phys, resist);
        }
        #[cfg(feature = "map-viewer")]
        if crate::skill_identity::retail(105) || crate::skill_identity::retail(110) {
            crate::classfx::paladin_resistance::player_stats().apply(&mut parts);
        }
        let dmg = phys + direct_sum(&parts);
        if direct_sum(&parts) > 0 {
            self.stats.elem_hits += 1;
        }
        let (pois, pois_len) = parts.iter().filter(|p| p.etype == "pois").fold((0, 0), |a, p| (a.0 + p.dmg256.max(0), a.1.max(p.len)));
        let hit_class = hit_class(b.base_hit_class, crit, &parts, &mut self.hit_rotation);
        let before = self.life256;
        // HOST POLICY: life stops at 1 (WILLDIE never set; the get-hit gate runs).
        let after = (before - dmg).max(256.min(before));
        if before - dmg < 256 {
            self.stats.floored += 1;
        }
        self.life256 = after;
        // SOURCE `SUNITDMG_CalculateTotalDamage`: the total of the recovery test counts the poison part; an all-poison
        // blow skips the recovery (`SUNITDMG_ShouldSkipHitRecovery`, before any roll).
        let poison_only = pois > 0 && pois == dmg + pois;
        let recover = b.get_hit && !poison_only && !skip_hit_recovery(&mut self.player_seed, dmg + pois, self.max256, hit_class);
        let poison_note = if pois > 0 { format!("; poison {}", self.apply_poison(b.attacker, pois, pois_len)) } else { String::new() };
        self.stats.hits += 1;
        self.stats.damage256 += dmg as i64;
        if recover {
            self.stats.recovers += 1;
        }
        self.seq += 1;
        let ev = PlayerHit { seq: self.seq, attacker: b.attacker, melee: b.melee, damage256: dmg, physical256: phys, life256: after, max256: self.max256, recover };
        println!(
            "906 path player blow {kind} unit {} {}: HIT {:.2} life{} ({}, damage {}{}, hit class {hit_class:#x} divisor {}) life {:.2} -> {:.2} of {:.2}{}; get-hit {}{poison_note}",
            b.attacker,
            b.monstats,
            dmg as f32 / 256.0,
            if crit { " CRITICAL x2" } else { "" },
            if b.roll_to_hit { format!("SOURCE to-hit {chance} %") } else { b.to_hit_note.to_string() },
            format!(
                "{}{}{}",
                match b.missile_roll256 {
                    Some(_) => "missile roll".to_string(),
                    None => format!("{}..{}", b.min_max[0].max(1), b.min_max[1].max(2)),
                },
                parts_text(phys, &parts),
                b.elem_note
            ),
            if crit { format!(", Crit {crit_pct} %") } else { String::new() },
            recovery_divisor(hit_class),
            before as f32 / 256.0,
            after as f32 / 256.0,
            self.max256 as f32 / 256.0,
            if before - dmg < 256 { " (HOST POLICY floor at 1)" } else { "" },
            if !b.get_hit {
                "no (no GETHIT flag)"
            } else if recover {
                "yes (SOURCE ShouldSkipHitRecovery false)"
            } else if poison_only {
                "skipped (SOURCE ShouldSkipHitRecovery: all-poison blow)"
            } else {
                "skipped (SOURCE ShouldSkipHitRecovery)"
            }
        );
        // SOURCE successful-hit callback of a unique with mod 7: `(roll & 3) < 1` casts nothing (3 / 4 cast); the curse
        // replaces a running one (HOST: the newest duration counts). Attacker seed, after the damage.
        if let Some(a) = b.amp_curse {
            let seed = self.attacker_seed(b.attacker);
            if (seed.roll() as u8 & 3) >= 1 {
                self.curse = Some(CurseState { damage_resist: a.damage_resist, expire: self.frame + a.frames.max(0) as u64, attacker: b.attacker });
                self.stats.curses += 1;
                println!(
                    "906 path player curse Amplify Damage from unit {} {} (SOURCE unique mod 7 on a successful hit, 3 / 4 roll): skill level {}, damageresist {} for {} frames (to frame {})",
                    b.attacker,
                    b.monstats,
                    a.skill_level,
                    a.damage_resist,
                    a.frames,
                    self.frame + a.frames.max(0) as u64
                );
            }
        }
        if cursed {
            println!("906 path player blow unit {}: physical damage with damageresist {resist} (Amplify Damage)", b.attacker);
        }
        self.events.push(ev.clone());
        Some(ev)
    }

    /// SOURCE `SUNITDMG_ApplyPoisonDamage` (no state for a length or damage of 0): a running poison takes the new one
    /// (damage and expire frame `now + length`) only when its damage per frame is not above the new one; else a new
    /// state starts. HOST: `now` is the unit frame of the last [`Self::advance`] (the frame before for a missile
    /// end of this step). Returns the console word.
    pub fn apply_poison(&mut self, attacker: UnitId, dmg256: i32, len: i32) -> String {
        if len <= 0 || dmg256 <= 0 {
            return format!("{dmg256}/256 for {len} frames: no state (SOURCE: length or damage 0)");
        }
        let expire = self.frame + len as u64;
        match &mut self.poison {
            Some(p) if p.per_frame256 > dmg256 => {
                self.stats.poisons_kept_out += 1;
                format!("{dmg256}/256 per frame kept out (SOURCE: the running poison {}/256 is stronger)", p.per_frame256)
            }
            Some(p) => {
                *p = Poison { per_frame256: dmg256, expire, attacker };
                self.stats.poisons += 1;
                format!("refreshed: {dmg256}/256 per frame until frame {expire} (SOURCE ApplyPoisonDamage)")
            }
            None => {
                self.poison = Some(Poison { per_frame256: dmg256, expire, attacker });
                self.stats.poisons += 1;
                format!("started: {dmg256}/256 per frame until frame {expire} ({:.2} life in all; SOURCE ApplyPoisonDamage)", dmg256 as f32 * len as f32 / 256.0)
            }
        }
    }

    /// Runs the poison state up to unit frame `frame`: life - damage per frame for each frame before the expire frame
    /// (HYPOTHESIS: the character's regen takes STAT_HPREGEN per frame in 1/256 life, as the monster regen does; the
    /// player life regen routine is not read). Also advances base character mana recovery.
    pub fn advance(&mut self, frame: u64) {
        if frame <= self.frame {
            return;
        }
        let from = std::mem::replace(&mut self.frame, frame);
        if let Some(mana) = &mut self.mana && !self.prayer_suppresses_regen {
            // The active class's passive manarecoverybonus (Warmth) on the base rate.
            let per_frame256 = class::regen_per_frame256(&self.mana_class, mana.per_frame256);
            let recovery = (frame - from).saturating_mul(per_frame256.max(0) as u64);
            mana.restore(recovery.min(i32::MAX as u64) as i32);
        }
        let Some(p) = self.poison.clone() else { return };
        let n = frame.min(p.expire).saturating_sub(from) as i64;
        if n > 0 {
            let before = self.life256;
            let take = (p.per_frame256 as i64 * n).min(i32::MAX as i64) as i32;
            self.life256 = (before - take).max(256.min(before));
            self.stats.poison256 += (before - self.life256) as i64;
        }
        if frame >= p.expire {
            self.poison = None;
            println!(
                "906 path player poison of unit {} ended at frame {}: life {:.2} of {:.2} (poison took {:.2} life this session; HOST POLICY floor at 1)",
                p.attacker,
                p.expire,
                self.life256 as f32 / 256.0,
                self.max256 as f32 / 256.0,
                self.stats.poison256 as f32 / 256.0
            );
        }
    }

    /// The melee blows since the last call: every `PlayerAttacked { melee: true }` of `r` with the mode stats of its
    /// clip (`attack1` = A1, `attack2` = A2). The poison state runs to the registry frame first.
    pub fn pump_melee(&mut self, r: &mut UnitRegistry, monsters: &Tables) -> Vec<PlayerHit> {
        self.advance(r.frame);
        let mut out = Vec::new();
        for e in r.events_since(&mut self.cursor) {
            let UnitEventKind::PlayerAttacked { attacker, melee: true, clip, .. } = &e.kind else { continue };
            if !r.unit(*attacker).is_some_and(|u| u.live()) { continue; }
            let key = e.monstats.to_ascii_lowercase();
            let Some(m) = monsters.monsters.get(&key) else {
                println!("906 path player blow melee unit {attacker} {}: no monstats row, WITHHELD", e.monstats);
                continue;
            };
            let slot = usize::from(clip.eq_ignore_ascii_case("attack2"));
            let (min, max, th) = owner_stats(monsters, m, slot);
            // SOURCE MonsterMode El columns of the mode (HOST: the Pct roll on the attacker seed at the blow).
            let (mut melee_elem, mut notes) = crate::map_monster_missile::owner_elem(monsters, m, if slot == 1 { "A2" } else { "A1" }, self.attacker_seed(*attacker));
            // SOURCE unique mods of the attacker (registered by the unit owner): strong, enchanted, spectral hit.
            let (mut dmg_pct, mut to_hit_pct, mut amp_curse) = (0, 0, None);
            if let Some(u) = unit_umods(*attacker) {
                let s = umod_stats(monsters, &u, u.level.unwrap_or(m.level));
                // HOST POLICY: the spectral element is rolled at the blow on the attacker seed (SOURCE: at the mode start).
                let roll = s.spectral.map(|_| self.attacker_seed(*attacker).roll() as u32 % 5);
                melee_elem = merge_umod_elems(&melee_elem, &s, roll);
                (dmg_pct, to_hit_pct, amp_curse) = (s.dmg_pct, s.to_hit_pct, s.amp);
                let spectral = roll.map_or(String::new(), |r| format!(", spectral element {}", ["fire", "ltng", "mag", "cold", "pois"][r as usize]));
                let rest = if s.notes.is_empty() { String::new() } else { format!("; {}", s.notes.join("; ")) };
                notes.push(format!("umods {:?} (unique {}): damage {dmg_pct} %, to-hit {to_hit_pct} %{spectral}{rest}", u.mods, u.unique));
            }
            let curse = r.monster_curse(*attacker);
            let curse_pct = r.monster_curse_damage_pct(*attacker);
            let might_pct = r.unit(*attacker).map_or(0, |u| u.converted_might(r.frame));
            let b = Blow {
                attacker: *attacker,
                monstats: e.monstats.clone(),
                melee: true,
                attacker_level: m.level.max(1),
                stat_value: 0,
                attacker_to_hit: th,
                min_max: [min, max],
                missile_roll256: None,
                elem256: Vec::new(),
                melee_elem,
                elem_note: if notes.is_empty() { String::new() } else { format!("; El: {}", notes.join("; ")) },
                roll_to_hit: true,
                to_hit_note: "",
                get_hit: true,
                base_hit_class: self.tables.hit_class.get(&key).copied().unwrap_or(0),
                dmg_pct: dmg_pct + curse_pct + might_pct,
                to_hit_pct,
                amp_curse,
            };
            let before256 = self.life256;
            let hit = self.blow(&b);
            // SOURCE `SUNITDMG_ExecuteEvents` caps the stored physical damage at the defender's life before the hit.
            #[cfg(feature = "map-viewer")]
            let thorns_physical = hit.as_ref().map(|h| h.physical256.min(before256));
            if let Some(h) = hit {
                r.iron_maiden_melee(*attacker, h.physical256);
                if let Some(curse) = curse.filter(|_| class::sweep_on()) {
                    let event = curse.kind.name().to_ascii_lowercase();
                    println!("906 classes {event} blow {}", serde_json::json!({
                        "unit": attacker, "tick": r.frame, "source": "melee", "damage_pct": curse_pct,
                        "total_pct": b.dmg_pct, "base_min": min, "base_max": max,
                        "hp_before256": before256, "hp_after256": h.life256, "damage256": h.damage256,
                    }));
                }
                out.push(h);
            }
            // Thorns after the blow's own events (Iron Maiden), on a hit and on a miss.
            #[cfg(feature = "map-viewer")]
            if crate::skill_identity::retail(crate::classfx::paladin_thorns::ID) {
                crate::classfx::paladin_thorns::melee_attack(r, *attacker, thorns_physical);
            }
        }
        out
    }

    /// The SOURCE missile to-hit roll at the character contact (the Seam B `HitRolls`). Returns true without a roll
    /// for a row without `ToHit`.
    pub fn missile_to_hit(&mut self, attacker: UnitId, monstats: &str, missile: &str, attacker_level: i32, missile_to_hit: i32, attacker_to_hit: i32) -> bool {
        let row = self.tables.missiles.get(missile).cloned().unwrap_or_default();
        if !row.to_hit {
            return true;
        }
        let defense = class::defense(self.tables.chars.defense());
        let level = self.level;
        let attack_rate = missile_to_hit + attacker_to_hit;
        let chance = chance_to_hit(attack_rate, 0, defense, attacker_level, level);
        let hit = roll_to_hit(self.attacker_seed(attacker), chance);
        if !hit {
            self.stats.blows += 1;
            self.stats.misses += 1;
            println!(
                "906 path player blow missile unit {attacker} {monstats} {missile}: MISS, the missile flies on (SOURCE to-hit {chance} %: attack rate {attack_rate} = missile TOHIT {missile_to_hit} + TOHIT {attacker_to_hit}, defence {defense}, levels {attacker_level} vs {level})"
            );
        }
        hit
    }

    /// A Seam B missile that ended at the character after a successful to-hit roll (or a row without `ToHit`).
    /// `elem256` are the elemental rolls; `roll256` holds the physical roll + the direct parts.
    pub fn missile_end(&mut self, attacker: UnitId, monstats: &str, missile: &str, attacker_level: i32, roll256: i32, elem256: Vec<ElemPart>) -> Option<PlayerHit> {
        let row = self.tables.missiles.get(missile).cloned().unwrap_or_default();
        let b = Blow {
            attacker,
            monstats: monstats.to_string(),
            melee: false,
            attacker_level: attacker_level.max(1),
            stat_value: 0,
            attacker_to_hit: 0,
            min_max: [0, 0],
            missile_roll256: Some(roll256),
            elem256,
            melee_elem: Vec::new(),
            elem_note: String::new(),
            // The roll already happened at the contact (`missile_to_hit`).
            roll_to_hit: false,
            to_hit_note: if row.to_hit { "SOURCE to-hit rolled at the contact" } else { "no to-hit roll (missile row without ToHit)" },
            get_hit: row.get_hit,
            base_hit_class: row.hit_class,
            // The owner's unique mods of a SrcDamage missile are in the missile's roll already (map_monster_missile
            // launch). UNRESOLVED: STAT_ITEM_TOHIT_PERCENT of the owner on the missile to-hit, the umod missile callback 5.
            dmg_pct: 0,
            to_hit_pct: 0,
            amp_curse: None,
        };
        self.blow(&b)
    }
}

#[derive(Default)]
struct PlayerRuntime {
    player: Option<PlayerHits>,
    mana_class: Option<String>,
    unlimited_cast_mana: bool,
}

static PLAYER: Mutex<PlayerRuntime> = Mutex::new(PlayerRuntime {
    player: None,
    mana_class: None,
    unlimited_cast_mana: false,
});
static UMODS: Mutex<BTreeMap<UnitId, UMods>> = Mutex::new(BTreeMap::new());

/// The unit owner (monster: super uniques, uniques, minions) registers a unit's unique mods once at its spawn; the
/// Seam A melee blows of that unit apply them ([`umod_stats`]). An empty mod list removes the entry.
pub fn set_unit_umods(unit: UnitId, umods: UMods) {
    if let Ok(mut g) = UMODS.lock() {
        if umods.mods.iter().all(|&m| m == 0) {
            g.remove(&unit);
        } else {
            g.insert(unit, umods);
        }
    }
}

/// The registered unique mods of `unit`.
pub fn unit_umods(unit: UnitId) -> Option<UMods> {
    UMODS.lock().ok()?.get(&unit).cloned()
}
static TABLES: Mutex<Option<HitTables>> = Mutex::new(None);
static HITS: Mutex<Vec<PlayerHit>> = Mutex::new(Vec::new());

/// The cast start (Seam B `start_plans`) reads the tables once.
pub fn note_tables_from(read: &dyn Fn(&str) -> Result<Vec<u8>, String>) {
    if !on() {
        println!("906 path player damage (Seam A) OFF ({PLAYER_DAMAGE_ENV}=0): no life change, no PlayerHit events");
        return;
    }
    let t = (|| -> Result<HitTables, String> {
        HitTables::parse(
            &read("data/global/excel/charstats.txt")?,
            &read("data/global/excel/monstats.txt")?,
            &read("data/global/excel/monstats2.txt")?,
            &read("data/global/excel/missiles.txt")?,
            PLAYER_CLASS,
        )
    })();
    match t {
        Ok(t) => {
            if let Ok(mut g) = TABLES.lock() {
                *g = Some(t);
            }
        }
        Err(e) => println!("906 path player damage (Seam A) WITHHELD (tables: {e})"),
    }
}

/// Runs `f` on the character state, made on first use from the noted tables (None while they are missing or off).
pub fn with_player<R>(map_seed: u64, f: impl FnOnce(&mut PlayerHits) -> R) -> Option<R> {
    if !on() {
        return None;
    }
    let mut g = PLAYER.lock().ok()?;
    if g.player.is_none() {
        let t = TABLES.lock().ok()?.clone()?;
        let mut p = PlayerHits::new(t, player_level(), map_seed);
        if let Some(class) = &g.mana_class {
            p.select_mana_class(class);
        }
        println!("{}", p.start_line());
        g.player = Some(p);
    }
    g.player.as_mut().map(f)
}

/// Publishes new hit events for the readers (the AI step calls this after each pump).
pub fn publish_hits(v: Vec<PlayerHit>) {
    if v.is_empty() {
        return;
    }
    if let Ok(mut q) = HITS.lock() {
        q.extend(v);
        let n = q.len();
        if n > HIT_QUEUE_CAP {
            q.drain(..n - HIT_QUEUE_CAP);
        }
    }
}

/// The hits after `cursor` (start at 0; each reader keeps its own cursor). Empty with `D2R_PLAYER_DAMAGE=0`.
pub fn take_player_hits(cursor: &mut u64) -> Vec<PlayerHit> {
    let Ok(q) = HITS.lock() else { return Vec::new() };
    let v: Vec<PlayerHit> = q.iter().filter(|h| h.seq > *cursor).cloned().collect();
    if let Some(h) = v.last() {
        *cursor = h.seq;
    }
    v
}

/// Release Prayer's mana regeneration state on deselection.
#[cfg(feature = "map-viewer")]
pub(crate) fn end_prayer() {
    if let Some(p) = PLAYER.lock().unwrap_or_else(|e| e.into_inner()).player.as_mut() {
        p.prayer_suppresses_regen = false;
    }
}

#[cfg(feature = "map-viewer")]
pub(crate) fn prayer_pulse(frame: u64, cost: i32, heal: i32, heal_allies: impl FnOnce() -> bool) {
    let mut runtime = PLAYER.lock().unwrap_or_else(|e| e.into_inner());
    let unlimited = runtime.unlimited_cast_mana;
    let Some(p) = runtime.player.as_mut() else { return };
    p.advance(frame);
    p.prayer_suppresses_regen = false;
    let Some(mana) = p.mana.as_mut() else { return };
    if p.life256 <= 0 || !mana.can_afford_cast(cost, unlimited) { return; }
    let prior = p.life256;
    p.life256 = p.life256.saturating_add(heal).min(p.max256);
    if heal_allies() || prior != p.life256 {
        p.prayer_suppresses_regen = true;
        mana.spend_cast(cost, unlimited);
    }
    // The periodic skill executor also attempts the ordinary mana payment after SrvDo065.
    mana.spend_cast(cost, unlimited);
}

/// The character's life for the HUD globe; None while Seam A is off or has no tables.
pub fn player_life() -> Option<PlayerLife> {
    PLAYER.lock().ok()?.player.as_ref().map(PlayerHits::life)
}

/// The skill-test viewer activated a new preview character. Body transformations keep the same mana pool.
pub fn select_player_mana_class(class: &str) {
    let Ok(mut runtime) = PLAYER.lock() else { return };
    if runtime.mana_class.as_deref().is_some_and(|active| active.eq_ignore_ascii_case(class)) {
        return;
    }
    runtime.mana_class = Some(class.to_owned());
    if let Some(player) = runtime.player.as_mut() {
        player.select_mana_class(class);
    }
}

/// While set, the
/// local cast-mana preflight admits every cast and the local charges change nothing. The server decides (a refused
/// cast is its 0x5A, its mana is its 0x95). Set by the client host (`WorldScene::open`); the viewer never sets it.
static SERVER_OWNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_server_owned_resources(on: bool) {
    SERVER_OWNED.store(on, Ordering::Relaxed);
}

pub fn server_owned_resources() -> bool {
    SERVER_OWNED.load(Ordering::Relaxed)
}

/// With server-owned resources, print what the local pool would say about a
/// cast cost. It never gates: the connected client's casts are gated by the confirmed server mana (its 0x95).
static LOCAL_MANA_LOG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_local_mana_log(on: bool) {
    LOCAL_MANA_LOG.store(on, Ordering::Relaxed);
}

/// The log line of [`set_local_mana_log`] for a cost (None: log off or no local pool).
pub fn local_mana_line(amount256: i32) -> Option<String> {
    if !LOCAL_MANA_LOG.load(Ordering::Relaxed) {
        return None;
    }
    let runtime = PLAYER.lock().ok()?;
    let mana = runtime.player.as_ref()?.mana.as_ref()?;
    let local = mana.can_afford_cast(amount256, runtime.unlimited_cast_mana || test_unlimited_mana());
    Some(format!(
        "server mana gates this cast; local pool {}/{} would {} the cost {} (log only)",
        mana.value.current256 >> 8, mana.value.max256 >> 8, if local { "afford" } else { "refuse" }, amount256 >> 8
    ))
}

/// Configure cast costs for the current viewer session without changing its live resources.
pub fn set_unlimited_cast_mana(enabled: bool) {
    if let Ok(mut runtime) = PLAYER.lock() {
        runtime.unlimited_cast_mana = enabled;
    }
}

pub(crate) fn current_player_mana() -> Option<PlayerMana> {
    PLAYER.lock().ok()?.player.as_ref()?.mana.as_ref().map(|m| m.value)
}

/// Preflight the same installed cost charged at release. None means the active pool is unavailable.
pub fn can_afford_cast_mana(amount256: i32) -> Option<bool> {
    if server_owned_resources() {
        if let Some(line) = local_mana_line(amount256) {
            println!("906 mana {line}");
        }
        return Some(true);
    }
    let runtime = PLAYER.lock().ok()?;
    let mana = runtime.player.as_ref()?.mana.as_ref()?;
    Some(mana.can_afford_cast(amount256, runtime.unlimited_cast_mana || test_unlimited_mana()))
}

/// druid HOST POLICY for batch skill tests: `D2R_TEST_UNLIMITED_MANA=1` accepts every local cast cost
/// (the pool still shows the spend). Default off; never set in packages.
fn test_unlimited_mana() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_TEST_UNLIMITED_MANA").is_ok_and(|v| v.trim() == "1"))
}

/// Return the before and after values and whether the cast cost was accepted.
pub(crate) fn spend_player_mana(amount256: i32) -> Option<(PlayerMana, PlayerMana, bool)> {
    if server_owned_resources() {
        // The server charges; the local pool (if any) stays as published.
        let value = current_player_mana().unwrap_or(PlayerMana { current256: 0, max256: 0 });
        return Some((value, value, true));
    }
    let mut runtime = PLAYER.lock().ok()?;
    let unlimited = runtime.unlimited_cast_mana || test_unlimited_mana();
    let mana = runtime.player.as_mut()?.mana.as_mut()?;
    let before = mana.value;
    let accepted = mana.spend_cast(amount256, unlimited);
    Some((before, mana.value, accepted))
}

/// Pay the installed cast cost and publish a full pool in the same player transaction.
pub(crate) fn cast_bone_armor(maximum256: i32, cost256: i32) -> Result<BoneArmor, &'static str> {
    static GENERATION: AtomicU64 = AtomicU64::new(1);
    if maximum256 <= 0 || cost256 <= 0 {
        return Err("invalid installed Bone Armor capacity or cost");
    }
    let mut runtime = PLAYER.lock().map_err(|_| "player state unavailable")?;
    let unlimited = runtime.unlimited_cast_mana;
    let player = runtime.player.as_mut().ok_or("active player unavailable")?;
    let mana = player.mana.as_mut().ok_or("active player mana unavailable")?;
    if !mana.spend_cast(cost256, unlimited) {
        return Err("insufficient mana");
    }
    let armor = BoneArmor { generation: GENERATION.fetch_add(1, Ordering::Relaxed), remaining256: maximum256, maximum256 };
    player.bone_armor = Some(armor);
    Ok(armor)
}

pub(crate) fn bone_armor() -> Option<BoneArmor> {
    PLAYER.lock().ok()?.player.as_ref()?.bone_armor
}

pub(crate) fn clear_bone_armor() {
    if let Ok(mut runtime) = PLAYER.lock() {
        if let Some(player) = runtime.player.as_mut() {
            player.bone_armor = None;
        }
    }
}

pub(crate) fn restore_player_mana(amount256: i32) -> Option<(PlayerMana, PlayerMana)> {
    let mut runtime = PLAYER.lock().ok()?;
    let mana = runtime.player.as_mut()?.mana.as_mut()?;
    let before = mana.value;
    mana.restore(amount256);
    Some((before, mana.value))
}

/// Session report part.
pub fn report() -> serde_json::Value {
    #[cfg(feature = "map-viewer")]
    let paladin_resistance = (crate::skill_identity::retail(105) || crate::skill_identity::retail(110))
        .then(crate::classfx::paladin_resistance::player_stats);
    #[cfg(not(feature = "map-viewer"))]
    let paladin_resistance = None::<()>;
    let g = PLAYER.lock().ok();
    match g.as_ref().and_then(|g| g.player.as_ref()) {
        Some(p) => serde_json::json!({
            "on": true,
            "offSwitch": format!("{PLAYER_DAMAGE_ENV}=0"),
            "class": p.tables.chars.class,
            "level": p.level,
            "max256": p.max256,
            "life256": p.life256,
            "mana": p.mana.as_ref().map(|m| m.value),
            "mana_class": g.as_ref().and_then(|g| g.mana_class.as_deref()).unwrap_or(&p.tables.chars.class),
            "paladin_resistance": paladin_resistance,
            "stats": p.stats,
        }),
        None => serde_json::json!({ "on": on(), "offSwitch": format!("{PLAYER_DAMAGE_ENV}=0"), "state": "no tables or no blow yet" }),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    // Synthetic flights expect contact without a viewer to-hit roll. An installed catalogue
    // can supply both a live player and the tables that recreate it on first contact.
    // Serialize these fixtures and restore the viewer's state even if an assertion fails.
    pub(crate) fn isolated_player() -> impl Drop {
        static SERIAL: Mutex<()> = Mutex::new(());
        struct Restore {
            _serial: std::sync::MutexGuard<'static, ()>,
            runtime: PlayerRuntime,
            tables: Option<HitTables>,
        }
        impl Drop for Restore {
            fn drop(&mut self) {
                let mut runtime = PLAYER.lock().unwrap_or_else(|e| e.into_inner());
                *TABLES.lock().unwrap_or_else(|e| e.into_inner()) = self.tables.take();
                *runtime = std::mem::take(&mut self.runtime);
            }
        }
        let serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut runtime = PLAYER.lock().unwrap();
        Restore {
            _serial: serial,
            runtime: std::mem::take(&mut *runtime),
            tables: TABLES.lock().unwrap().take(),
        }
    }

    #[test]
    fn bone_armor_spends_only_accepted_physical_damage_before_resistance() {
        let mut tables = tables();
        tables.crit.insert("quillrat1".into(), 100);
        let mut player = PlayerHits::new(tables, 1, 22);
        player.bone_armor = Some(BoneArmor { generation: 1, remaining256: 20 * 256, maximum256: 20 * 256 });
        player.curse = Some(CurseState { damage_resist: -100, expire: 500, attacker: 1 });

        let mut melee = melee_blow(1);
        melee.attacker_to_hit = 0;
        melee.attacker_level = 1;
        melee.monstats = "zombie1".into();
        assert!(player.blow(&melee).is_none());
        assert_eq!(player.bone_armor.unwrap().remaining256, 20 * 256);

        melee.roll_to_hit = false;
        melee.min_max = [6, 6];
        let mut seed = *player.attacker_seed(melee.attacker);
        let remaining = 20 * 256 - roll_melee_pct256(&mut seed, 6, 6, 0);
        assert_eq!(player.blow(&melee).unwrap().damage256, 0);
        assert_eq!(player.bone_armor.unwrap().remaining256, remaining);

        let fire = || ElemPart { etype: "fire".into(), dmg256: 2 * 256, len: 0 };
        let hit = player.missile_end(2, "quillrat1", "spike1", 1, 2 * 256, vec![fire()]).unwrap();
        assert_eq!(hit.damage256, 4 * 256);
        assert_eq!(player.bone_armor.unwrap().remaining256, remaining);

        let hit = player.missile_end(2, "quillrat1", "spike1", 1, 12 * 256, vec![fire()]).unwrap();
        let physical = 2 * (20 * 256 - remaining);
        assert_eq!(hit.physical256, physical);
        assert_eq!(hit.damage256, physical + 4 * 256);
        assert_eq!(player.life256, player.max256 - physical - 8 * 256);
        assert!(player.bone_armor.is_none());
    }

    #[test]
    fn unlimited_cast_costs_allow_repeated_zero_mana_casts_without_changing_pool() {
        let mut mana = ManaProfile { energy: 25, per_level: 8, regen: 120 }.at_level(1);
        assert!(mana.spend_cast(mana.value.current256, false));
        let depleted = mana.value;
        assert_eq!(depleted.current256, 0);
        for cost in [20 << 8, 20 << 8, 1 << 8, 5 << 8, 15 << 8, 8 << 8] {
            assert!(!mana.can_afford_cast(cost, false));
            assert!(mana.can_afford_cast(cost, true));
            assert!(mana.spend_cast(cost, true));
            assert_eq!(mana.value, depleted);
        }
        assert!(!mana.spend_cast(-1, true));
        assert!(!mana.spend_cast(1, false));
        mana.restore(768);
        assert!(mana.spend_cast(256, true));
        assert_eq!(mana.value.current256, 512 + 256);
        assert!(mana.spend_cast(256, false));
        assert_eq!(mana.value.current256, 512);
    }

    #[test]
    fn active_mana_profile_spends_regenerates_and_caps() {
        let chars = b"class\tvit\thpadd\tint\tManaPerLevel\tManaRegen\nSorceress\t10\t30\t35\t8\t120\nDruid\t15\t40\t20\t8\t120\n";
        let tables = HitTables::parse(chars, b"", b"", b"", "Sorceress").unwrap();
        let mut player = PlayerHits::new(tables, 32, 42);
        let life = player.life();
        assert_eq!(player.mana.as_ref().unwrap().value.current256, 97 * 256);
        player.select_mana_class("Druid");
        let mana = player.mana.as_mut().unwrap();
        let max256 = 82 * 256;
        assert_eq!(mana.value, PlayerMana { current256: max256, max256 });
        assert!(mana.spend_cast(768, false));
        assert!(!mana.spend_cast(max256, false));
        assert_eq!(mana.value.current256, max256 - 768);
        player.advance(2);
        let mana = player.mana.as_mut().unwrap();
        assert_eq!(mana.value.current256, max256 - 768 + 12);
        mana.restore(841);
        assert_eq!(mana.value.current256, max256);
        assert_eq!(player.life(), life);
    }

    const CHARSTATS: &str = "class\tstr\tdex\tint\tvit\tstamina\thpadd\tLifePerLevel\tToHitFactor\tBlockFactor\nAmazon\t20\t25\t15\t20\t84\t30\t8\t5\t25\nSorceress\t10\t25\t35\t10\t74\t30\t4\t-15\t20\n";
    const MONSTATS2: &str = "Id\tHitClass\nquillrat1\t3\nzombie1\t12\n";
    const MISSILES: &str = "Missile\tHitClass\tToHit\tGetHit\tSoftHit\tKnockBack\nspike1\t10\t1\t1\t\t\n";

    fn tables() -> HitTables {
        let ms = "Id\tCrit\nquillrat1\t5\nzombie1\t0\n";
        HitTables::parse(CHARSTATS.as_bytes(), ms.as_bytes(), MONSTATS2.as_bytes(), MISSILES.as_bytes(), "Sorceress").unwrap()
    }

    #[test]
    fn sorceress_life_and_defence_from_charstats() {
        let t = tables();
        assert_eq!(t.chars.vitality + t.chars.hpadd, 40);
        // Level 1: (10 + 30) << 8 = 40 life; level 10 adds 9 x 4 quarter points = 9 life.
        assert_eq!(t.chars.max_life256(1), 40 * 256);
        assert_eq!(t.chars.max_life256(10), 49 * 256);
        assert_eq!(t.chars.defense(), 6);
        assert_eq!(t.hit_class["quillrat1"], 3);
        assert_eq!(t.missiles["spike1"], MissileHit { hit_class: 10, to_hit: true, get_hit: true, soft_hit: false, knock_back: 0 });
        assert!(HitTables::parse(CHARSTATS.as_bytes(), b"Id\n", b"Id\n", b"Missile\n", "Necromancer").is_err());
    }

    #[test]
    fn chance_to_hit_follows_the_source_formula() {
        // Equal levels: chance = factor = 100 x hit / (hit + def).
        assert_eq!(chance_to_hit(30, 0, 6, 1, 1), 83);
        // Level ratio: 2 x 1 x 83 / (10 + 1) = 15.
        assert_eq!(chance_to_hit(30, 0, 6, 1, 10), 15);
        // Clamped to 5..95.
        assert_eq!(chance_to_hit(1000, 0, 0, 5, 1), 95);
        assert_eq!(chance_to_hit(0, 0, 100, 1, 1), 5);
        // Negative defence moves to the hit side.
        assert_eq!(chance_to_hit(10, 0, -10, 1, 1), 95);
        // No hit and no defence: factor 100.
        assert_eq!(chance_to_hit(0, 0, 0, 1, 1), 95);
        // Percent bonus.
        assert_eq!(chance_to_hit(20, 50, 30, 1, 1), 50);
    }

    #[test]
    fn recovery_divisors_and_hit_classes() {
        assert_eq!([2, 6, 10, 11].map(recovery_divisor), [8; 4]);
        assert_eq!(recovery_divisor(5), 64);
        assert_eq!([4, 8].map(recovery_divisor), [32; 2]);
        assert_eq!([0, 1, 3, 12, 13, 0x13, 0x1A].map(recovery_divisor), [16; 7]);
        let hc = |base: u32, crit: bool, e: Option<(&str, i32)>| {
            let parts: Vec<ElemPart> = e.into_iter().map(|(t, v)| ElemPart { etype: t.into(), dmg256: v, len: 0 }).collect();
            hit_class(base, crit, &parts, &mut 0)
        };
        // A missile with Bow (10) keeps it without a crit; a crit adds layer 0x10 (default divisor).
        assert_eq!(hc(10, false, None), 10);
        assert_eq!(hc(10, true, None), 0x1A);
        assert_eq!(hc(0, false, None), 0xD);
        assert_eq!(hc(3, false, None), 3);
        // ShamanFire (shafire1, HitClass 0, fire): 0xD | 0x20, divisor 16; a crit keeps 0x10 and no element layer;
        // an element without damage adds no layer.
        assert_eq!(hc(0, false, Some(("fire", 300))), 0x2D);
        assert_eq!(recovery_divisor(0x2D), 16);
        assert_eq!(hc(0, true, Some(("fire", 300))), 0x10);
        assert_eq!(hc(0, false, Some(("fire", 0))), 0xD);
        assert_eq!([("cold", 1), ("ltng", 1), ("pois", 1), ("mag", 1)].map(|e| hc(2, false, Some(e))), [0x32, 0x42, 0x52, 2]);
        // Fire and cold: start 0 finds cold, start 1 fire, starts 2 and 3 wrap to cold, start 4 is 0 again.
        let two = [ElemPart { etype: "fire".into(), dmg256: 5, len: 0 }, ElemPart { etype: "cold".into(), dmg256: 5, len: 0 }];
        let mut rot = 0;
        assert_eq!([0; 5].map(|_| hit_class(0, false, &two, &mut rot)), [0x3D, 0x2D, 0x3D, 0x3D, 0x3D]);
        // A crit does not step the counter.
        let mut rot = 1;
        assert_eq!(hit_class(0, true, &two, &mut rot), 0x10);
        assert_eq!(rot, 1);
    }

    #[test]
    fn skip_recovery_rolls_only_when_reached() {
        let max = 40 * 256;
        let mut s = D2Seed { lo: 7, hi: 9 };
        let before = s;
        // Under 1 life or under max / 16: skipped without a roll.
        assert!(skip_hit_recovery(&mut s, 255, max, 3));
        assert!(skip_hit_recovery(&mut s, max / 16 - 1, max, 3));
        assert_eq!(s, before);
        // At least max / 4: never skipped, no roll.
        assert!(!skip_hit_recovery(&mut s, max / 4, max, 3));
        assert_eq!(s, before);
        // Between max / 16 and max / 8: roll 1 (bit 0 clear skips), then roll 2 (bits 0-1 clear skip).
        for lo in 0..64u32 {
            let start = D2Seed { lo, hi: 3 };
            let mut e = start;
            let r1 = e.roll();
            let expect = if r1 & 1 == 0 { true } else { e.roll() & 3 == 0 };
            let mut b = start;
            assert_eq!(skip_hit_recovery(&mut b, max / 16, max, 3), expect);
            assert_eq!(b, e, "rolls consumed");
            // Between max / 8 and max / 4: only roll 2.
            let mut e = start;
            let expect = e.roll() & 3 == 0;
            let mut b = start;
            assert_eq!(skip_hit_recovery(&mut b, max / 8, max, 3), expect);
            assert_eq!(b, e);
        }
    }

    #[test]
    fn melee_roll_matches_apply_damage_bonuses() {
        let mut s = D2Seed { lo: 1, hi: 2 };
        let mut r = s;
        // min 1, max 3: 256 + RollLimited(512).
        let v = roll_melee256(&mut s, 1, 3);
        assert_eq!(v, 256 + r.roll_limited(512) as i32);
        // max not above min: max = min + 256; min 0 counts as 1, max 0 as 2.
        let mut s = D2Seed { lo: 1, hi: 2 };
        let v = roll_melee256(&mut s, 0, 0);
        assert!((256..512).contains(&v), "{v}");
        let mut s = D2Seed { lo: 1, hi: 2 };
        let v = roll_melee256(&mut s, 5, 5);
        assert!((1280..1536).contains(&v), "{v}");
    }

    fn melee_blow(id: UnitId) -> Blow {
        Blow {
            attacker: id,
            monstats: "quillrat1".into(),
            melee: true,
            attacker_level: 1,
            stat_value: 0,
            attacker_to_hit: 40,
            min_max: [2, 4],
            missile_roll256: None,
            elem256: Vec::new(),
            melee_elem: Vec::new(),
            elem_note: String::new(),
            roll_to_hit: true,
            to_hit_note: "",
            get_hit: true,
            base_hit_class: 3,
            dmg_pct: 0,
            to_hit_pct: 0,
            amp_curse: None,
        }
    }

    #[test]
    fn battle_cry_melee_percent_changes_both_physical_roll_range_and_live_player_hp() {
        use crate::map_units::{MonsterCurse, MonsterCurseKind, UnitKind};
        let mut registry = UnitRegistry::new();
        let cow = registry.add_kind(UnitKind::hell_bovine());
        let id = registry.spawn(cow, [0.; 3], 0.);
        registry.apply_monster_curse(id, MonsterCurse { kind: MonsterCurseKind::BattleCry, rank: 20, began: 0, expire: 1, armor_pct: -88, damage_pct: -44 });
        let mut blow = melee_blow(id);
        blow.monstats = "zombie1".into(); // The fixture's zero-critical row isolates the physical range.
        blow.roll_to_hit = false;
        blow.min_max = [10, 11];
        let mut while_cursed = PlayerHits::new(tables(), 1, 42);
        let mut after_expiry = PlayerHits::new(tables(), 1, 42);
        blow.dmg_pct = registry.monster_curse_damage_pct(id);
        let debuffed = while_cursed.blow(&blow).unwrap();
        registry.apply_monster_curse(id, MonsterCurse { kind: MonsterCurseKind::Weaken,
            rank: 20, began: 0, expire: 1, armor_pct: 0, damage_pct: -52 });
        blow.dmg_pct = registry.monster_curse_damage_pct(id);
        let weakened = PlayerHits::new(tables(), 1, 42).blow(&blow).unwrap();
        registry.step_frames(0.08);
        blow.dmg_pct = registry.monster_curse_damage_pct(id);
        let normal = after_expiry.blow(&blow).unwrap();
        assert!((1434..1577).contains(&debuffed.damage256));
        assert!((1229..1352).contains(&weakened.damage256));
        assert!((2560..2816).contains(&normal.damage256));
        assert_eq!(debuffed.life256, debuffed.max256 - debuffed.damage256);
        assert_eq!(weakened.life256, weakened.max256 - weakened.damage256);
        assert_eq!(normal.life256, normal.max256 - normal.damage256);
    }

    /// Melee with the mode's elemental stats: fire takes life with the physical roll and a crit doubles both; poison
    /// starts the poison state instead of taking life at once.
    #[test]
    fn melee_elements_roll_after_the_physical_damage() {
        use crate::map_monster_missile::OwnerElem;
        let mut s = D2Seed::for_unit(9, 9);
        let fire = vec![OwnerElem { etype: "fire".into(), min: 2, max: 4, len: 0 }];
        for _ in 0..50 {
            let v = roll_melee_elems(&mut s, &fire);
            assert!(v.len() == 1 && (512..1024).contains(&v[0].dmg256), "{v:?}");
        }
        // max << 8 below 8 (0): no part; poison unshifted, kept with its length.
        assert!(roll_melee_elems(&mut s, &[OwnerElem { etype: "cold".into(), min: 0, max: 0, len: 50 }]).is_empty());
        let pois = roll_melee_elems(&mut s, &[OwnerElem { etype: "pois".into(), min: 330, max: 330, len: 60 }]);
        assert_eq!(pois, vec![ElemPart { etype: "pois".into(), dmg256: 330, len: 60 }]);
        let mut p = PlayerHits::new(tables(), 1, 11);
        let mut b = melee_blow(6);
        b.attacker_to_hit = 100_000;
        b.melee_elem = fire.clone();
        for _ in 0..100 {
            p.blow(&b);
            p.life256 = p.max256;
        }
        assert!(p.stats.hits > 80 && p.stats.elem_hits == p.stats.hits && p.stats.poisons == 0, "{:?}", p.stats);
        // physical 2..4 (512..1024) + fire 2..4: 1024..2048, x 2 for a crit.
        assert!(p.events.iter().all(|h| (1024..4096).contains(&h.damage256)), "{:?}", p.events);
        b.melee_elem = vec![OwnerElem { etype: "pois".into(), min: 330, max: 330, len: 60 }];
        let mut p = PlayerHits::new(tables(), 1, 12);
        for _ in 0..40 {
            p.blow(&b);
        }
        // SOURCE ApplyPoisonDamage: a crit doubles the poison (660), so later 330 blows are kept out while it runs.
        assert!(p.stats.poisons > 0 && p.stats.poisons + p.stats.poisons_kept_out == p.stats.hits && p.stats.elem_hits == 0, "{:?}", p.stats);
        assert!(p.events.iter().all(|h| h.damage256 < 2048), "physical only: {:?}", p.events);
    }

    /// monumod constants as installed (rows 0..33) and a Normal ChampionDamageBonus of 90.
    fn umod_tables() -> Tables {
        let consts = [20, 100, 75, 50, 200, 150, 100, 300, 200, 100, 75, 100, 50, 100, 75, 150, 0, 33, 33, 0, 50, 50, 33, 33, 33, 50, 50, 50, 66, 66, 66, 100, 100, 100];
        let mut t = crate::map_monster_missile::tests::tables();
        t.umod_const = consts.to_vec();
        t.champion_dmg_bonus = Some(90);
        // monlvl DM of levels 0..9 as installed (Normal, non-ladder).
        t.monlvl = vec![(1, 1), (2, 8), (3, 12), (3, 18), (4, 26), (4, 35), (5, 45), (5, 56), (6, 67), (7, 78)];
        t
    }

    /// SOURCE unique mods on a melee blow: Bishibosh (8 resist, 9 fire), Bonebreak (5 strong, 8), Coldcrow (18 cold),
    /// Corpsefire (27 spectral hit) and a minion of a fire enchanted unique.
    #[test]
    fn unique_mods_strong_enchanted_and_spectral_hit() {
        use crate::map_monster_missile::OwnerElem;
        let t = umod_tables();
        let u = |mods: &[u8], unique: bool| UMods { mods: mods.to_vec(), unique, level: None };
        // Strong unique: 150 x 90 / 100 = 135 % damage, 100 x 90 / 100 = 90 % to-hit; a minion 75 -> 67, 50 -> 45.
        let s = umod_stats(&t, &u(&[5, 8], true), 4);
        assert_eq!((s.dmg_pct, s.to_hit_pct, s.elems.len(), s.spectral), (135, 90, 0, None), "{s:?}");
        let s = umod_stats(&t, &u(&[5], false), 4);
        assert_eq!((s.dmg_pct, s.to_hit_pct), (67, 45));
        // Fire enchanted unique at level 4: DM 4 x 66 / 100 = 2, 4 x 100 / 100 = 4; its minion: constants 16 / 19 = 0.
        let s = umod_stats(&t, &u(&[8, 9], true), 4);
        assert_eq!(s.elems, vec![OwnerElem { etype: "fire".into(), min: 2, max: 4, len: 0 }]);
        assert_eq!(umod_stats(&t, &u(&[9], false), 4).elems, vec![OwnerElem { etype: "fire".into(), min: 0, max: 0, len: 0 }]);
        // Cold enchanted: cold length 5 x 6 + 100 = 130 at level 6 (DM 5: 3..5).
        let s = umod_stats(&t, &u(&[18], true), 6);
        assert_eq!(s.elems, vec![OwnerElem { etype: "cold".into(), min: 3, max: 5, len: 130 }]);
        // The enchanted stats add to the El stats of the same type; spectral replaces the El entry of its element.
        let el = vec![OwnerElem { etype: "cold".into(), min: 1, max: 2, len: 20 }];
        let m = merge_umod_elems(&el, &s, None);
        assert_eq!(m, vec![OwnerElem { etype: "cold".into(), min: 4, max: 7, len: 150 }]);
        let sp = umod_stats(&t, &u(&[27], true), 2);
        assert_eq!(sp.spectral, Some([1, 3]), "DM 3 x 66 / 100, 3 x 100 / 100");
        assert_eq!(merge_umod_elems(&el, &sp, Some(3)), vec![OwnerElem { etype: "cold".into(), min: 1, max: 3, len: 60 }]);
        assert_eq!(merge_umod_elems(&[], &sp, Some(4)), vec![OwnerElem { etype: "pois".into(), min: 1, max: 3, len: 40 }]);
        assert_eq!(umod_stats(&t, &u(&[27], false), 2).spectral, None, "minions have no spectral hit");
        // Damage percent on the physical roll: 2..4 points + 135 % = 1203..2406 (1/256).
        let mut seed = D2Seed::for_unit(3, 3);
        for _ in 0..50 {
            let v = roll_melee_pct256(&mut seed, 2, 4, 135);
            assert!((1203..2406).contains(&v), "{v}");
        }
        let v = roll_melee_pct256(&mut seed, 1, 1, -200);
        assert!((26..52).contains(&v), "floors 1 / 2 -> 256..512, at most -90 %: 26..52, got {v}");
        // To-hit percent raises the chance (attack rate 40 + 90 %, defence 6, levels 1 / 1): 86 -> 92.
        assert_eq!((chance_to_hit(40, 0, 6, 1, 1), chance_to_hit(40, 90, 6, 1, 1)), (86, 92));
        // A strong blow through the character state hits harder than a plain one on the same seeds.
        let (mut a, mut b) = (PlayerHits::new(tables(), 1, 11), PlayerHits::new(tables(), 1, 11));
        let mut plain = melee_blow(6);
        plain.attacker_to_hit = 100_000;
        let mut strong = plain.clone();
        strong.dmg_pct = 135;
        for _ in 0..40 {
            a.blow(&plain);
            b.blow(&strong);
            a.life256 = a.max256;
            b.life256 = b.max256;
        }
        assert!(b.stats.damage256 > 2 * a.stats.damage256, "{:?} {:?}", a.stats, b.stats);
        // The registry: an empty mod list removes the entry.
        set_unit_umods(77, u(&[17, 6], true));
        assert_eq!(unit_umods(77).map(|v| v.mods), Some(vec![17, 6]));
        set_unit_umods(77, u(&[], true));
        assert_eq!(unit_umods(77), None);
    }

    /// SOURCE unique mod 7 (Griswold, Pitspawn): Amplify Damage after a successful hit of the unique (3 / 4 roll), skill
    /// level STAT_LEVEL / 5 + 1, ln34 frames, damageresist -par5 doubling the physical damage.
    #[test]
    fn curse_amplify_damage_doubles_physical_damage() {
        const SKILLS: &str = "skill\t*Id\tParam1\tParam2\tParam3\tParam4\tParam5\nAmplify Damage\t66\t3\t1\t200\t75\t100\n";
        let t = umod_tables().with_skills(SKILLS.as_bytes());
        let u = |unique: bool| UMods { mods: vec![7], unique, level: None };
        let amp = umod_stats(&t, &u(true), 12).amp;
        assert_eq!(amp, Some(AmpCurse { skill_level: 3, frames: 350, damage_resist: -100 }));
        assert_eq!(umod_stats(&t, &u(true), 3).amp.map(|a| (a.skill_level, a.frames)), Some((1, 200)));
        assert_eq!(umod_stats(&t, &u(false), 12).amp, None, "minions do not curse");
        assert!(umod_stats(&umod_tables(), &u(true), 12).notes.iter().any(|n| n.contains("Amplify Damage not read")));
        // The physical row of SUNITDMG_ApplyResistancesAndAbsorb.
        assert_eq!((apply_damage_resist(1000, -100), apply_damage_resist(1000, -150), apply_damage_resist(1000, 60), apply_damage_resist(1000, 0)), (2000, 2000, 500, 1000));
        // The same blow on the same seeds: exactly twice the physical damage while the curse runs.
        let mut plain = melee_blow(6);
        plain.attacker_to_hit = 100_000;
        let (mut a, mut b) = (PlayerHits::new(tables(), 1, 11), PlayerHits::new(tables(), 1, 11));
        b.curse = Some(CurseState { damage_resist: -100, expire: 10, attacker: 7 });
        let (ha, hb) = (a.blow(&plain).unwrap(), b.blow(&plain).unwrap());
        assert_eq!(hb.damage256, 2 * ha.damage256, "{ha:?} {hb:?}");
        // An expired curse does nothing.
        b.curse = Some(CurseState { damage_resist: -100, expire: 0, attacker: 7 });
        let (ha, hb) = (a.blow(&plain).unwrap(), b.blow(&plain).unwrap());
        assert_eq!(hb.damage256, ha.damage256);
        // The cursing attacker casts it after its hits (3 / 4 roll) for 350 frames from the current frame.
        let mut cursing = plain.clone();
        cursing.amp_curse = amp;
        let mut c = PlayerHits::new(tables(), 1, 11);
        for _ in 0..12 {
            c.blow(&cursing);
            c.life256 = c.max256;
        }
        assert!(c.stats.curses >= 6 && c.stats.curses <= 12, "{:?}", c.stats);
        assert_eq!(c.curse.map(|s| (s.damage_resist, s.expire, s.attacker)), Some((-100, 350, 6)));
    }

    /// The installed monumod.txt constants and difficultylevels (`D2R_GAME_FILES`).
    #[test]
    fn installed_umod_constants() {
        let game = d2r_assets::gamefiles::require();
        let rd = |n: &str| {
            let rel = format!("data/global/excel/{n}");
            game.read_io(&rel).unwrap_or_else(|e| panic!("{rel}: {e}"))
        };
        let umod = rd("monumod.txt");
        let t = Tables::parse(&rd("missiles.txt"), &rd("monstats.txt"), &rd("monlvl.txt"), &rd("difficultylevels.txt"), &["spike1"]).unwrap().with_umods(&umod);
        assert_eq!(t.champion_dmg_bonus, Some(90));
        assert_eq!((t.umod_const[12], t.umod_const[13], t.umod_const[14], t.umod_const[15]), (50, 100, 75, 150));
        assert_eq!((t.umod_const[16], t.umod_const[19], t.umod_const[28], t.umod_const[31]), (0, 0, 66, 100));
        // Bishibosh: fallenshaman1 (monstats Level) with mods 8, 9 as a unique.
        let lvl = t.monsters["fallenshaman1"].level;
        let s = umod_stats(&t, &UMods { mods: vec![8, 9], unique: true, level: None }, lvl);
        println!("Bishibosh level {lvl}: {s:?}");
        assert_eq!(s.elems.len(), 1);
        assert_eq!(s.elems[0].etype, "fire");
    }

    #[test]
    fn blows_hit_or_miss_and_life_stops_at_one() {
        let mut p = PlayerHits::new(tables(), 1, 3129);
        assert_eq!(p.life(), PlayerLife { life256: 40 * 256, max256: 40 * 256 });
        let mut hits = 0;
        for _ in 0..200 {
            if let Some(h) = p.blow(&melee_blow(6)) {
                hits += 1;
                assert!(h.melee && h.damage256 >= 512 && h.damage256 < 2 * 1024, "{h:?}");
                assert!(h.life256 >= 256 && h.max256 == 40 * 256);
            }
        }
        // To-hit 40 vs defence 6 at level 1 vs 1: 86 %.
        assert_eq!(chance_to_hit(40, 0, 6, 1, 1), 86);
        assert!(hits > 150 && hits < 200, "{hits}");
        assert_eq!(p.stats.hits + p.stats.misses, 200);
        assert_eq!(p.life256, 256, "HOST POLICY floor at 1");
        assert!(p.stats.floored > 0);
        assert_eq!(p.events.len() as u64, p.stats.hits);
        assert!(p.events.windows(2).all(|w| w[1].seq == w[0].seq + 1));
        // Recovery: 2..4 life of 40 is at least max / 16 (2.5) mostly, so some blows recover and some skip.
        assert!(p.stats.recovers > 0 && p.stats.recovers < p.stats.hits, "{:?}", p.stats);
        // Crit 5 % doubles some blows.
        assert!(p.stats.crits > 0);
    }

    /// SOURCE poison state: started by a blow, life - damage per frame until the expire frame, a weaker poison kept
    /// out, an equal or stronger one refreshes; an all-poison blow skips the recovery.
    #[test]
    fn poison_state_runs_per_frame_until_it_expires() {
        let mut p = PlayerHits::new(tables(), 1, 21);
        p.advance(1000);
        assert_eq!(p.apply_poison(3, 0, 50).contains("no state"), true);
        assert!(p.poison.is_none());
        assert!(p.apply_poison(3, 100, 30).starts_with("started"));
        assert_eq!(p.poison, Some(Poison { per_frame256: 100, expire: 1030, attacker: 3 }));
        p.advance(1010);
        assert_eq!(p.life256, 40 * 256 - 1000);
        // Weaker: kept out; equal: refreshed (expire 1010 + 30).
        assert!(p.apply_poison(4, 50, 300).contains("kept out"));
        assert!(p.apply_poison(4, 100, 30).starts_with("refreshed"));
        assert_eq!(p.poison.as_ref().unwrap().expire, 1040);
        p.advance(1100);
        assert_eq!(p.life256, 40 * 256 - 1000 - 3000, "30 more frames, then the state ends");
        assert!(p.poison.is_none());
        assert_eq!((p.stats.poisons, p.stats.poisons_kept_out, p.stats.poison256), (2, 1, 4000));
        p.advance(1200);
        assert_eq!(p.life256, 40 * 256 - 4000);
        // A long strong poison stops at 1 life.
        p.apply_poison(3, 10_000, 100);
        p.advance(1300);
        assert_eq!(p.life256, 256);
        // An all-poison missile blow: no life at once, the state starts, no recovery.
        let mut p = PlayerHits::new(tables(), 1, 22);
        p.advance(50);
        let h = p.missile_end(4, "quillrat1", "spike1", 1, 0, vec![ElemPart { etype: "pois".into(), dmg256: 32, len: 400 }]).unwrap();
        assert!(h.damage256 == 0 && !h.recover && h.life256 == 40 * 256, "{h:?}");
        assert!(p.poison.as_ref().is_some_and(|q| q.per_frame256 == 32 || q.per_frame256 == 64), "a crit doubles: {:?}", p.poison);
    }

    #[test]
    fn missile_end_uses_the_missile_roll_and_get_hit_flag() {
        let mut p = PlayerHits::new(tables(), 1, 1);
        let h = p.missile_end(4, "quillrat1", "spike1", 1, 700, Vec::new()).unwrap();
        assert!(!h.melee);
        assert!(h.damage256 == 700 || h.damage256 == 1400, "{h:?}");
        assert_eq!(h.life256, 40 * 256 - h.damage256);
        // A row without GetHit never recovers.
        let mut t = tables();
        t.missiles.get_mut("spike1").unwrap().get_hit = false;
        let mut p = PlayerHits::new(t, 1, 1);
        assert!(!p.missile_end(4, "quillrat1", "spike1", 1, 5000, Vec::new()).unwrap().recover);
        // A fire missile: the whole roll (physical 0 + fire) is the damage.
        let mut p = PlayerHits::new(tables(), 1, 3);
        let h = p.missile_end(5, "quillrat1", "shafire1", 2, 600, vec![ElemPart { etype: "fire".into(), dmg256: 600, len: 0 }]).unwrap();
        assert!(h.damage256 == 600 || h.damage256 == 1200, "{h:?}");
        // An unknown row: no ToHit, so the contact always hits.
        assert!(p.missile_to_hit(4, "quillrat1", "nosuch", 1, 10, 10));
    }

    #[test]
    fn missile_to_hit_rolls_on_the_attacker_seed() {
        let mut p = PlayerHits::new(tables(), 1, 77);
        let mut n = 0;
        for _ in 0..400 {
            n += p.missile_to_hit(9, "quillrat1", "spike1", 1, 13, 13) as i32;
        }
        // Attack rate 26 vs defence 6, levels 1 vs 1: 81 %.
        assert_eq!(chance_to_hit(26, 0, 6, 1, 1), 81);
        assert!(n > 280 && n < 370, "{n}");
        assert_eq!(p.stats.misses as i32, 400 - n);
    }

    #[test]
    fn melee_pump_reads_player_attacked_with_the_mode_stats() {
        use crate::map_units::{UnitKind, UnitMode};
        // The Seam B fixture tables: quillrat1 Level 1, A1 51..101 TH 101, A2 15..25 TH 134; monlvl 1: TH 8, DM 2.
        let mt = crate::map_monster_missile::tests::tables();
        let mut r = UnitRegistry::new();
        let k = r.add_kind(UnitKind::blank("quillrat1", "quillrat1"));
        let id = r.spawn(k, [10.0, 0.0, 10.0], 0.0);
        let mut p = PlayerHits::new(tables(), 1, 5);
        let mut n = 0;
        for i in 0..40 {
            r.set_mode(id, if i % 2 == 0 { UnitMode::Attack1 } else { UnitMode::Attack2 });
            r.player_attacked(id, 0.0, true, [12.0, 0.0, 10.0]);
            let hits = p.pump_melee(&mut r, &mt);
            assert!(hits.len() <= 1);
            for h in hits {
                n += 1;
                assert!(h.melee && h.attacker == id);
                // A1 / A2 MIN..MAX x DM 2 / 100 rounds to 1..2 (raised to 1..2 at least), crit doubles: 1..4 life.
                assert!(h.damage256 >= 256 && h.damage256 <= 4 * 256, "{h:?}");
            }
            // No new event: nothing more.
            assert!(p.pump_melee(&mut r, &mt).is_empty());
        }
        assert_eq!(p.stats.blows, 40);
        assert_eq!(p.stats.hits as i32, n);
        assert!(n > 20, "{n}");
        // A ranged PlayerAttacked (melee false) is not a melee blow.
        r.player_attacked(id, 0.0, false, [12.0, 0.0, 10.0]);
        assert!(p.pump_melee(&mut r, &mt).is_empty());
        assert_eq!(p.stats.blows, 40);
    }

    #[test]
    fn hit_queue_cursor() {
        // A previous viewer may have published higher sequence numbers. Keep its queue intact.
        struct SavedHits(Vec<PlayerHit>);
        impl Drop for SavedHits {
            fn drop(&mut self) {
                *HITS.lock().unwrap_or_else(|e| e.into_inner()) = std::mem::take(&mut self.0);
            }
        }
        let _hits = SavedHits(std::mem::take(&mut *HITS.lock().unwrap()));
        publish_hits(vec![
            PlayerHit { seq: 1, attacker: 1, melee: true, damage256: 256, physical256: 256, life256: 100, max256: 200, recover: true },
            PlayerHit { seq: 2, attacker: 1, melee: false, damage256: 256, physical256: 0, life256: 100, max256: 200, recover: false },
        ]);
        let mut c = 0;
        let v = take_player_hits(&mut c);
        assert!(v.len() >= 2 && c >= 2);
        assert_eq!(v.iter().map(|h| h.seq).collect::<Vec<_>>(), [1, 2]);
        assert!(take_player_hits(&mut c).is_empty());
    }
}
