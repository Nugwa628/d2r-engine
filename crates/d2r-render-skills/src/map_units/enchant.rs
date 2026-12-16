//! CL1.skill-52 Enchant: the state a cast puts on the hero and the fire that state adds to the hero's weapon hits.
//!
//! Installed data (skills.txt row 52, states.txt `enchant`): `srvdofunc` 25, `aurastate` enchant,
//! `auralencalc` ln12, `aurastat1/2` firemindam / firemaxdam from `aurastatcalc1/2` enma / exma,
//! `aurastat3` item_tohit_percent (toht), Param3 "% Damage for Ranged Weapons", Param8 the Warmth synergy.
//! skillcalc.txt names enma / exma "Elemental Damage Min/Max with Elemental Mastery" (whole points).
//!
//! Stages (reconstruction from the public legacy code, D2MOO 2eef3a65; not compared with the D2R executable):
//! - Buff application (`SKILLS_SrvDo025_Enchant`, SkillSor.cpp): the caster evaluates `auralencalc` and the aura
//!   stat formulas. `SKILLS_GetMinElemDamage` / `SKILLS_GetMaxElemDamage(.., 1)` (D2Skills.cpp 2728-2825) build
//!   `(EMin + level bonus) << HitShift`, add the `EDmgSymPerCalc` synergy percent (the maximum always, the minimum
//!   when it exceeds 256 or `EMinLev1` is set), then add the CASTER's Fire Mastery on the raised value; enma / exma
//!   shift that to whole points (`>> 8`). The target is an aligned unit or else the caster. A recast replaces the
//!   state. The viewer applies it to the hero only (no pet / ally targeting).
//! - Synergy: installed `(skill('Warmth'.blvl))*par8`, Param8 9 = 9 % per HARD Warmth rank. `blvl` is skillcalc
//!   code 41, `SKILLS_GetSkillLevel(unit, skill, FALSE)` (SkillCalc.cpp): the caster's learned points without item
//!   or other `+skills` bonuses, evaluated with the caster (`SKILLS_EvaluateSkillFormula(pUnit, ..)`). Enchant's own
//!   level in enma / exma is the EFFECTIVE level (`nSkillLevel`, bonuses included). Any other formula withholds
//!   the synergy (0 %) instead of guessing.
//! - Weapon attack and hit resolution (`SUNITDMG_FillDamageValues`, SUnitDmg.cpp): the ATTACKER's own
//!   `passive_fire_mastery` raises `firemindam << 8` / `firemaxdam << 8` before the roll; a skill whose `SrcDam`
//!   is not 128 scales the fire by `SrcDam / 128`. Enchant has no weapon-type test there, so an unarmed or
//!   transformed attacker carries the fire as well (states.txt `itemtype weap` only selects the weapon tint).
//! - Ranged: D2R reduces the fire to Param3 percent on a hit delivered by a missile, and patch 2.6 made Fire
//!   Mastery apply to that ranged fire. The viewer applies the percentage to the mastery-adjusted range.
//!
//! HOST POLICY:
//! - Enchant's effective level is the damage tables' level (`D2R_SKILL_LEVEL`).
//! - PRACTICE RANK: Warmth's hard rank (`blvl`) is the classes practice Warmth rank, read through its public
//!   `classfx::warmth::rank()`: `D2R_WARMTH_RANK37`, a sweep token, else the host skill level; 0 when the
//!   Warmth row is not installed or `D2R_WARMTH37=0`. There is no saved character, item or `+skills` state, so
//!   no effective Warmth rank exists to confuse with it, and none is invented.
//! - The duration runs on the registry's 25 Hz clock from the cast release.
//! - Arrow hits (order 14, the bow-contact source): the classes Fire Arrow / Magic Arrow contact is the first
//!   hero missile weapon hit. The state is read at the CONTACT, not at the missile creation (HOST, the same policy as
//!   the arrow's bow damage: an Enchant that starts or ends while the arrow flies is not tracked).
//!
//! Attack rating (bow contact): `aurastat3` item_tohit_percent = `toht` = SOURCE `SKILLS_GetToHitFactor`
//! (D2Common D2Skills.cpp 2505): `ToHit + (level - 1) x LevToHit` (installed 20 + 9 per rank) when `ToHitCalc` is
//! empty; another formula is withheld (`to_hit_pct` None). `SUNITDMG_IsHitSuccessful` (SUnitDmg.cpp 2549) adds the
//! attacker's `STAT_ITEM_TOHIT_PERCENT` to a missile's to-hit percent (the skill's `ToHit` factor), so the arrow
//! contact adds [`UnitRegistry::enchant_to_hit_pct`] to its `to_hit_pct`. The other hero to-hit rolls (Poison
//! Dagger, transformed melee) do not read it yet: listed classes hooks.
//!
//! Fire (bow contact): SOURCE `MISSILE_CalculateDamageData` (D2Common Missile.cpp 817-822): a skill missile with
//! `SrcDam` adds the owner's firemindam / firemaxdam `<< 8` to the missile's fire range (`MISSILE_AddStatsToDamage`)
//! and scales it by `SrcDam / 128`; `MISSMODE_FillDamageParams` rolls that fire once. With the D2R ranged rule above,
//! [`UnitRegistry::enchant_missile_fire`] is that added range (attacker mastery, Param3, SrcDam): Fire Arrow
//! adds it to its skill fire range before its one fire roll, Magic Arrow rolls it as the hit's fire part.
use super::{SkillDamageRow, UnitRegistry, apply_ratio};

pub const SKILL: &str = "Enchant";
pub const SKILL_ID: u32 = 52;
/// The installed `EDmgSymPerCalc` this consumer evaluates (spaces ignored); any other formula withholds the synergy.
pub const SYNERGY: &str = "(skill('Warmth'.blvl))*par8";

/// Warmth's hard rank (`skill('Warmth'.blvl)`) for the synergy and where the viewer took it from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct WarmthRank {
    pub blvl: i32,
    pub source: &'static str,
}

impl WarmthRank {
    pub const ZERO: Self = Self { blvl: 0, source: "none" };
}

#[cfg(test)]
thread_local! {
    static TEST_WARMTH: std::cell::Cell<WarmthRank> = const { std::cell::Cell::new(WarmthRank::ZERO) };
}

/// Unit tests set the practice Warmth rank per thread instead of the shared classes state.
#[cfg(test)]
pub(crate) fn set_test_warmth(rank: WarmthRank) {
    TEST_WARMTH.with(|w| w.set(rank));
}

/// PRACTICE RANK (HOST POLICY): the hard Warmth rank the synergy reads, from the classes Warmth owner's public
/// rank (the same rank its mana regeneration uses). The viewer has no bonus ranks, and this value is never raised
/// by one: it stands for `blvl` only.
pub fn warmth_rank() -> WarmthRank {
    #[cfg(test)]
    return TEST_WARMTH.with(|w| w.get());
    #[cfg(all(not(test), feature = "map-particles"))]
    {
        if !crate::skill_identity::retail(crate::classfx::warmth::ID) {
            return WarmthRank::ZERO;
        }
        let (blvl, source) = crate::classfx::warmth::rank();
        return WarmthRank { blvl: blvl.max(0), source };
    }
    #[cfg(all(not(test), not(feature = "map-particles")))]
    WarmthRank { blvl: 0, source: "no classes Warmth in this build" }
}

/// The installed synergy percent at `warmth`, or 0 when the row's formula is not [`SYNERGY`].
pub fn synergy_pct(row: &SkillDamageRow, warmth: WarmthRank) -> i32 {
    if row.e_dmg_sym.replace(' ', "") != SYNERGY {
        return 0;
    }
    warmth.blvl.max(0).saturating_mul(row.params[7])
}

/// SOURCE `SKILLS_GetToHitFactor` (D2Skills.cpp 2505), skillcalc `toht`: `ToHit + (level - 1) x LevToHit` with an
/// empty `ToHitCalc`, 0 below level 1. None: a `ToHitCalc` formula (not evaluated).
pub fn toht(row: &SkillDamageRow, level: i32) -> Option<i32> {
    if !row.to_hit_calc.trim().is_empty() {
        return None;
    }
    if level <= 0 {
        return Some(0);
    }
    Some(row.to_hit[0].saturating_add((level - 1).saturating_mul(row.to_hit[1])))
}

/// SOURCE `SKILLS_GetMinElemDamage` / `SKILLS_GetMaxElemDamage` synergy step on the shifted range (before mastery):
/// the maximum always, the minimum only above 256 or with `EMinLev1` set.
pub fn synergy_range256(base: [i32; 2], e_min_lev1: i32, bonus_pct: i32) -> [i32; 2] {
    let [mut min, mut max] = base;
    if bonus_pct != 0 {
        if min > 256 || e_min_lev1 != 0 {
            min += apply_ratio(min, bonus_pct, 100);
        }
        max += apply_ratio(max, bonus_pct, 100);
    }
    [min, max]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Note {
    Cast { release_frames: u64 },
    Reset,
}

#[cfg(not(test))]
static NOTES: std::sync::Mutex<Vec<Note>> = std::sync::Mutex::new(Vec::new());
#[cfg(test)]
thread_local! {
    static NOTES: std::cell::RefCell<Vec<Note>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn push(note: Note) {
    #[cfg(not(test))]
    NOTES.lock().unwrap_or_else(|e| e.into_inner()).push(note);
    #[cfg(test)]
    NOTES.with(|n| n.borrow_mut().push(note));
}

fn take() -> Vec<Note> {
    #[cfg(not(test))]
    return std::mem::take(&mut *NOTES.lock().unwrap_or_else(|e| e.into_inner()));
    #[cfg(test)]
    return NOTES.with(|n| std::mem::take(&mut *n.borrow_mut()));
}

/// The hero's Enchant cast was started; its server function runs `release_s` later (the cast release).
pub fn note_cast(release_s: f32) {
    push(Note::Cast { release_frames: (release_s.max(0.0) * 25.0).round() as u64 });
}

/// The reset key ended every running state.
pub fn note_reset() {
    push(Note::Reset);
}

/// The Enchant state on the hero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct EnchantBuff {
    /// Enchant's effective level (`D2R_SKILL_LEVEL`).
    pub level: i32,
    /// firemindam / firemaxdam in whole points: enma / exma with the Warmth synergy and the caster's Fire Mastery.
    pub fire: [i32; 2],
    /// The caster's hard Warmth rank at the cast and its practice source.
    pub warmth: WarmthRank,
    /// The Warmth synergy percent included in `fire` (0 when withheld or at rank 0).
    pub synergy_pct: i32,
    /// The caster's Fire Mastery percent included in `fire`.
    pub caster_mastery: i32,
    /// Param3: the percent of the fire a missile hit carries.
    pub ranged_pct: i32,
    /// `aurastat3` item_tohit_percent (`toht` at Enchant's level); None: `ToHitCalc` is a formula (withheld).
    pub to_hit_pct: Option<i32>,
    /// Registry frames: the state is on from `start` until before `until`.
    pub start: u64,
    pub until: u64,
}

impl EnchantBuff {
    pub fn active(&self, frame: u64) -> bool {
        self.start <= frame && frame < self.until
    }
}

/// The fire one weapon hit adds and where it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct EnchantHit {
    /// 1/256 hp after the attacker's mastery, the ranged percentage and `SrcDam`.
    pub fire256: [i32; 2],
    pub attacker_mastery: i32,
    pub ranged: bool,
    pub src_damage: i32,
}

impl UnitRegistry {
    /// enma / exma before the whole-point shift (1/256): the effective-level range, the Warmth synergy at the hard
    /// rank `warmth`, then the caster's Fire Mastery, with the synergy percent. Also the skill hover's value.
    /// None: no installed fire row or no level.
    pub(crate) fn enchant_range256(&self, warmth: WarmthRank) -> Option<([i32; 2], i32)> {
        if !crate::skill_identity::retail(SKILL_ID) {
            return None;
        }
        let tables = self.damage_tables()?;
        let row = tables.skill(SKILL).filter(|r| r.etype.eq_ignore_ascii_case("fire"))?;
        if tables.level <= 0 {
            return None;
        }
        let synergy = synergy_pct(row, warmth);
        let raised = synergy_range256(row.elem_range256(tables.level), row.e_min_lev[0], synergy);
        Some((self.masteries_for(SKILL).damage_range(2, raised), synergy))
    }

    /// `srvdofunc` 25 on the hero, `release_frames` after now, at the practice Warmth rank. A recast replaces
    /// the earlier state.
    pub fn apply_enchant(&mut self, release_frames: u64) -> Option<EnchantBuff> {
        self.apply_enchant_with(release_frames, warmth_rank())
    }

    /// [`Self::apply_enchant`] at the hard Warmth rank `warmth`.
    pub fn apply_enchant_with(&mut self, release_frames: u64, warmth: WarmthRank) -> Option<EnchantBuff> {
        if !crate::skill_identity::retail(SKILL_ID) {
            return None;
        }
        let tables = self.damage_tables()?;
        let row = tables.skill(SKILL).filter(|r| r.etype.eq_ignore_ascii_case("fire"))?;
        let level = tables.level;
        if level <= 0 {
            return None;
        }
        // auralencalc ln12: Param1 + (level - 1) * Param2 frames.
        let len = row.params[0].saturating_add((level - 1).saturating_mul(row.params[1]));
        if len <= 0 {
            return None;
        }
        let ranged_pct = row.params[2];
        let (range256, synergy_pct) = self.enchant_range256(warmth)?;
        let fire = range256.map(|v| v >> 8);
        let masteries = self.masteries_for(SKILL);
        let start = self.frame + release_frames;
        let buff = EnchantBuff {
            level,
            fire,
            warmth,
            synergy_pct,
            caster_mastery: masteries.fire_percent(),
            ranged_pct,
            to_hit_pct: toht(row, level),
            start,
            until: start + len as u64,
        };
        self.enchant = Some(buff);
        Some(buff)
    }

    pub fn enchant(&self) -> Option<EnchantBuff> {
        self.enchant
    }

    pub(super) fn take_enchant_notes(&mut self) {
        for note in take() {
            match note {
                Note::Cast { release_frames } => match self.apply_enchant(release_frames) {
                    Some(buff) => println!("906 enchant buff {}", serde_json::json!({
                        "frame": self.frame, "buff": buff,
                        "rule": "enma/exma: effective-level range, + blvl(Warmth) x Param8 % synergy (PRACTICE RANK warmth.source), + caster Fire Mastery, >> 8; ln12 frames; recast replaces",
                    })),
                    None => println!("906 enchant buff WITHHELD: no installed Enchant fire row or skill level"),
                },
                Note::Reset => {
                    if self.enchant.take().is_some() {
                        println!("906 enchant buff cleared by reset at frame {}", self.frame);
                    }
                }
            }
        }
    }

    /// Hit stage of a hero weapon hit: the Enchant fire it adds, or None (no active state, a companion attacker,
    /// or a skill without weapon damage). `missile` = the hit was delivered by a missile (ranged weapon).
    pub(super) fn enchant_hit(&self, skill: &str, missile: Option<&str>) -> Option<EnchantHit> {
        if self.companion_attacker.is_some() {
            return None;
        }
        let buff = self.enchant.filter(|b| b.active(self.frame))?;
        let src_damage = self.damage_tables()?.skill(skill)?.src_damage;
        let max256 = buff.fire[1] << 8;
        if src_damage <= 0 || max256 < 8 {
            return None;
        }
        // The attacker's own passive_fire_mastery: the practice character's Fire Mastery for the hero.
        let attacker = self.sorceress_masteries;
        let mut fire256 = attacker.damage_range(2, [buff.fire[0] << 8, max256]);
        if missile.is_some() {
            fire256 = fire256.map(|v| apply_ratio(v, buff.ranged_pct, 100));
        }
        if src_damage != 128 {
            fire256 = fire256.map(|v| apply_ratio(v, src_damage, 128));
        }
        Some(EnchantHit { fire256, attacker_mastery: attacker.fire_percent(), ranged: missile.is_some(), src_damage })
    }

    /// Bow-contact source point (classes arrow contact, `SUNITDMG_IsHitSuccessful`): the hero's
    /// `item_tohit_percent` from an active Enchant state, added to the missile's to-hit percent. 0 without an active
    /// state, for a companion attacker, or with a withheld `ToHitCalc`.
    pub(crate) fn enchant_to_hit_pct(&self) -> i32 {
        if self.companion_attacker.is_some() {
            return 0;
        }
        self.enchant.filter(|b| b.active(self.frame)).and_then(|b| b.to_hit_pct).unwrap_or(0)
    }

    /// Bow-contact source point (`MISSILE_AddStatsToDamage(owner, 8)`, then `MISSILE_CalculateFinalDamage`): the
    /// Enchant fire range in 1/256 hp (attacker mastery, Param3 ranged percent, `SrcDam`) that a hero arrow adds to its
    /// missile's fire range before the single fire roll. None: no active state, a companion attacker, or no `SrcDam`.
    pub(crate) fn enchant_missile_fire(&self, skill: &str, missile: &str) -> Option<[i32; 2]> {
        self.enchant_hit(skill, Some(missile)).map(|hit| hit.fire256)
    }
}

#[cfg(all(test, feature = "map-particles"))]
mod installed_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "map-particles")]
    use crate::map_units::UnitHitResult;
    use crate::map_units::{D2Seed, DamageTables, SkillDamageRow};

    pub(crate) fn enchant_row() -> SkillDamageRow {
        SkillDamageRow {
            sorceress: true,
            skill: SKILL.into(),
            etype: "fire".into(),
            e_min: 16,
            e_min_lev: [3, 7, 11, 15, 19],
            e_max: 20,
            e_max_lev: [5, 9, 13, 17, 21],
            hit_shift: 7,
            params: [3600, 600, 33, 0, 0, 0, 0, 9],
            e_dmg_sym: SYNERGY.into(),
            to_hit: [20, 9],
            ..Default::default()
        }
    }

    fn row(name: &str, src_damage: i32) -> SkillDamageRow {
        SkillDamageRow { skill: name.into(), src_damage, ..Default::default() }
    }

    fn fire_mastery() -> SkillDamageRow {
        SkillDamageRow { sorceress: true, mastery_max: 20, skill: "Fire Mastery".into(), params: [30, 7, 0, 0, 0, 0, 0, 0], ..Default::default() }
    }

    fn registry(level: i32, fire_rank: u8) -> UnitRegistry {
        let mut r = UnitRegistry::new();
        let skills = vec![enchant_row(), fire_mastery(), row("Attack", 128), row("Multiple Shot", 96), row("Rabies", 0)];
        r.set_damage_tables(Some(DamageTables { level, skills, ..Default::default() }), D2Seed::default());
        r.set_sorceress_mastery_ranks([fire_rank, 0, 0]);
        r
    }

    #[test]
    fn buff_stage_uses_the_caster_mastery_and_whole_points() {
        let mut r = registry(1, 0);
        let b = r.apply_enchant(0).unwrap();
        assert_eq!((b.fire, b.caster_mastery, b.ranged_pct, b.until), ([8, 10], 0, 33, 3600));
        let mut r = registry(1, 4);
        let b = r.apply_enchant(0).unwrap();
        // 2048 + 51% = 3092 -> 12, 2560 + 51% = 3865 -> 15.
        assert_eq!((b.fire, b.caster_mastery), ([12, 15], 51));
        let b = registry(20, 0).apply_enchant(0).unwrap();
        assert_eq!(b.until, 3600 + 19 * 600);
    }

    fn warmth(blvl: i32) -> WarmthRank {
        WarmthRank { blvl, source: "test practice rank" }
    }

    #[test]
    fn warmth_rank_zero_keeps_the_unsynergized_buff() {
        for (fire_rank, fire) in [(0, [8, 10]), (4, [12, 15])] {
            let b = registry(1, fire_rank).apply_enchant_with(0, warmth(0)).unwrap();
            assert_eq!((b.fire, b.synergy_pct, b.warmth.blvl), (fire, 0, 0));
        }
    }

    #[test]
    fn warmth_synergy_comes_before_the_caster_mastery() {
        // Hard Warmth 1: +9 % on 2048 / 2560 (EMinLev1 3 is set, so the minimum takes it) = 2232 / 2790.
        let b = registry(1, 0).apply_enchant_with(0, warmth(1)).unwrap();
        assert_eq!((b.fire, b.synergy_pct), ([8, 10], 9));
        // ... then +51 % Fire Mastery on the raised value: 3370 / 4212 -> 13 / 16 (mastery first would give 12 / 15).
        let b = registry(1, 4).apply_enchant_with(0, warmth(1)).unwrap();
        assert_eq!((b.fire, b.synergy_pct, b.caster_mastery), ([13, 16], 9, 51));
        // Hard Warmth 20: +180 % = 5734 / 7168 -> 22 / 28; with +51 %: 8658 / 10823 -> 33 / 42.
        assert_eq!(registry(1, 0).apply_enchant_with(0, warmth(20)).unwrap().fire, [22, 28]);
        let mut r = registry(1, 4);
        let b = r.apply_enchant_with(0, warmth(20)).unwrap();
        assert_eq!((b.fire, b.synergy_pct, b.warmth.source), ([33, 42], 180, "test practice rank"));
        // The hit stage reads the stored stat only: the attacker's mastery again on 33 / 42 whole points.
        assert_eq!(r.enchant_hit("Attack", None).unwrap().fire256, [8448 + 4308, 10752 + 5483]);
        assert_eq!(r.enchant_range256(warmth(20)).unwrap(), ([8658, 10823], 180));
    }

    #[test]
    fn warmth_synergy_rules() {
        // The minimum takes the synergy above 256 or with EMinLev1 set; the maximum always.
        assert_eq!(synergy_range256([256, 512], 0, 50), [256, 768]);
        assert_eq!(synergy_range256([256, 512], 1, 50), [384, 768]);
        assert_eq!(synergy_range256([257, 512], 0, 0), [257, 512]);
        // Another formula is not evaluated, and negative ranks count as 0.
        let mut row = enchant_row();
        assert_eq!(synergy_pct(&row, warmth(-3)), 0);
        row.e_dmg_sym = "(skill('Warmth'.lvl))*par8".into();
        assert_eq!(synergy_pct(&row, warmth(5)), 0);
        row.e_dmg_sym = " (skill('Warmth'.blvl)) * par8 ".into();
        assert_eq!(synergy_pct(&row, warmth(5)), 45);
    }

    #[test]
    fn notes_take_the_practice_rank() {
        let mut r = registry(1, 4);
        set_test_warmth(warmth(20));
        note_cast(0.0);
        r.take_enchant_notes();
        set_test_warmth(WarmthRank::ZERO);
        assert_eq!(r.enchant().unwrap().fire, [33, 42]);
    }

    #[test]
    fn hit_stage_adds_attacker_mastery_ranged_percent_and_src_damage() {
        let mut r = registry(1, 0);
        assert!(r.enchant_hit("Attack", None).is_none(), "no state yet");
        r.apply_enchant(0);
        assert_eq!(r.enchant_hit("Attack", None).unwrap().fire256, [2048, 2560]);
        assert_eq!(r.enchant_hit("Attack", Some("arrow")).unwrap().fire256, [675, 844]);
        assert_eq!(r.enchant_hit("Multiple Shot", Some("multipleshotarrow")).unwrap().fire256, [506, 633]);
        assert!(r.enchant_hit("Rabies", None).is_none(), "no SrcDam: not a weapon-damage hit");
        assert!(r.enchant_hit("Fire Bolt", None).is_none(), "spell without a row SrcDam");

        let mut r = registry(1, 4);
        r.apply_enchant(0);
        let melee = r.enchant_hit("Attack", None).unwrap();
        // Buff 12..15 whole -> 3072..3840, +51% at the hit.
        assert_eq!((melee.fire256, melee.attacker_mastery), ([4638, 5798], 51));
        // 2.6: the ranged fire carries the mastery as well.
        assert_eq!(r.enchant_hit("Attack", Some("arrow")).unwrap().fire256, [1530, 1913]);
    }

    #[test]
    fn companion_hits_are_not_the_heros_state() {
        let mut r = registry(1, 0);
        r.apply_enchant(0);
        r.companion_attacker = Some(7);
        assert!(r.enchant_hit("Attack", None).is_none());
        assert_eq!(r.enchant_to_hit_pct(), 0);
        assert!(r.enchant_missile_fire("Fire Arrow", "firearrow").is_none());
    }

    #[test]
    fn bow_contact_takes_the_attack_rating_and_the_ranged_fire() {
        // Authored rows: Enchant ToHit 20 / LevToHit 9 (the installed values), the two arrows with SrcDam 128.
        let mut r = registry(1, 0);
        let mut tables = r.damage_tables().unwrap().clone();
        tables.skills.extend([row("Fire Arrow", 128), row("Magic Arrow", 128)]);
        r.set_damage_tables(Some(tables), D2Seed::default());
        assert_eq!((r.enchant_to_hit_pct(), r.enchant_missile_fire("Fire Arrow", "firearrow")), (0, None), "no state");
        let b = r.apply_enchant(0).unwrap();
        assert_eq!(b.to_hit_pct, Some(20));
        assert_eq!(r.enchant_to_hit_pct(), 20);
        // The arrow carries Param3 33 % of 2048..2560, the same range as any ranged weapon hit.
        assert_eq!(r.enchant_missile_fire("Fire Arrow", "firearrow"), Some([675, 844]));
        assert_eq!(r.enchant_missile_fire("Magic Arrow", "magicarrow"), Some([675, 844]));
        // A hero to-hit roll with it: the arrow's 10 % plus 20 % (chance_to_hit adds the percent to the rate).
        use crate::map_player_hit::chance_to_hit;
        assert!(chance_to_hit(90, 10 + r.enchant_to_hit_pct(), 30, 1, 1) > chance_to_hit(90, 10, 30, 1, 1));
        // Rank 20: 20 + 19 x 9 = 191 %.
        let mut tables = r.damage_tables().unwrap().clone();
        tables.level = 20;
        r.set_damage_tables(Some(tables), D2Seed::default());
        assert_eq!(r.apply_enchant(0).unwrap().to_hit_pct, Some(191));
        assert_eq!(r.enchant_to_hit_pct(), 191);
        // Expired: nothing.
        r.step_frames((3600.0 + 19.0 * 600.0) / 25.0);
        assert_eq!((r.enchant_to_hit_pct(), r.enchant_missile_fire("Fire Arrow", "firearrow")), (0, None));
    }

    #[cfg(feature = "map-particles")]
    #[test]
    fn arrow_deliveries_carry_the_enchant_fire_part() {
        use crate::map_units::{UnitKind, apply_resist};
        let mut r = registry(1, 0);
        let mut kind = UnitKind::hell_bovine();
        kind.hp_range = [50000; 2];
        let kind = r.add_kind(kind);
        let id = r.spawn(kind, [0.; 3], 0.);
        r.unit_mut(id).unwrap().resist_add = [0, 50, 50, 0, 0, 0];
        r.apply_enchant(0);
        // Magic Arrow: physical, the SrvDmg01 magic part and the rolled Enchant fire in one hit, each with its own resist.
        let before = r.unit(id).unwrap().hp256;
        r.damage_physical_magic_fire(id, "Magic Arrow", Some("magicarrow"), 1000, 400, 700);
        assert_eq!(before - r.unit(id).unwrap().hp256, 1000 + apply_resist(400, 50) + apply_resist(700, 50));
        // The earlier entry is the same hit without a fire part.
        let before = r.unit(id).unwrap().hp256;
        r.damage_physical_magic(id, "Magic Arrow", Some("magicarrow"), 1000, 400);
        assert_eq!(before - r.unit(id).unwrap().hp256, 1000 + apply_resist(400, 50));
        assert_eq!(r.damage_physical_magic_fire(id, "Magic Arrow", Some("magicarrow"), 0, 0, -1), UnitHitResult::NoUnit);
    }

    #[test]
    fn toht_reads_the_linear_columns_and_withholds_a_formula() {
        let mut row = enchant_row();
        assert_eq!([0, 1, 2, 20].map(|level| toht(&row, level)), [Some(0), Some(20), Some(29), Some(191)]);
        row.to_hit_calc = "lvl*5".into();
        assert_eq!(toht(&row, 1), None);
        let mut r = registry(1, 0);
        let mut tables = r.damage_tables().unwrap().clone();
        tables.skills[0].to_hit_calc = "lvl*5".into();
        r.set_damage_tables(Some(tables), D2Seed::default());
        assert_eq!(r.apply_enchant(0).unwrap().to_hit_pct, None);
        assert_eq!(r.enchant_to_hit_pct(), 0, "a withheld formula adds nothing");
        assert!(r.enchant_hit("Attack", None).is_some(), "the fire stays");
    }

    #[test]
    fn release_duration_recast_and_reset() {
        let mut r = registry(1, 0);
        note_cast(0.4);
        r.take_enchant_notes();
        let b = r.enchant().unwrap();
        assert_eq!((b.start, b.until), (10, 3610));
        assert!(r.enchant_hit("Attack", None).is_none(), "before the release");
        r.step_frames(10.0 / 25.0);
        assert!(r.enchant_hit("Attack", None).is_some());
        r.step_frames(3599.0 / 25.0);
        assert_eq!(r.frame, 3609);
        assert!(r.enchant_hit("Attack", None).is_some());
        // Recast at frame 3609 replaces the state, the release counted from now.
        note_cast(0.0);
        r.step_frames(0.0);
        assert_eq!(r.enchant().unwrap().until, 3609 + 3600);
        r.step_frames(3600.0 / 25.0);
        assert!(r.enchant_hit("Attack", None).is_none(), "expired");
        note_cast(0.0);
        note_reset();
        r.step_frames(0.0);
        assert!(r.enchant().is_none());
    }
}
