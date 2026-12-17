//! Character sheet resistances: the values the four resistance boxes show, converted from explicit stat TOTALS.
//!
//! Totals contract ([`ResistanceTotal`]):
//! - `resist` is the character's TOTAL of the resistance stat (base + items + skills + states: `STATLIST_UnitGetStatValue`
//!   in the legacy code reconstruction), `max_bonus` the total of its maximum-resistance stat. Rows of
//!   `itemstatcost.txt` (installed, host 3.3.93847): fire 39 / 40, lightning 41 / 42, cold 43 / 44, poison 45 / 46.
//! - `None` = the product does not know that total. A base value is not a total: the player attribute messages
//!   0x1D / 0x1E / 0x1F carry the base value (legacy code reconstruction, D2Common #10513), so a caller holding only
//!   those has `None`. Nothing here adds item bonuses: a total already holds them.
//!
//! Rule (legacy code reconstruction, D2MOO 2eef3a65 `SUnitDmg.cpp`, resistance step of the player damage path):
//! 1. `r = resist + penalty`. Expansion game: `difficultylevels.txt` `ResistPenalty`; classic game: the legacy code
//!    hard-codes -20 (Nightmare) / -50 (Hell), which the installed `ResistPenaltyNonExpansion` column holds (STATIC,
//!    host 3.3.93847: 0 / -20 / -50), so the column is read.
//! 2. `r > 0`: `min(r, min(75 + max_bonus, 95))`. Otherwise `max(r, floor)`: the legacy code hard-codes -100, the
//!    installed `ResistFloor` column holds -100 for every difficulty (STATIC), so the column is read.
//! - The attacker's pierce (`passive_*_pierce`) is applied there too; it belongs to the attacker and is not shown.
//! - Public documentation ([Arreat Summit, Resistances](https://classic.battle.net/diablo2exp/basics/resistances.shtml)):
//!   default maximum 75%, items raise it "as high as 95%", "The absolute minimum resistance is -100%".
//! - Public pre-release screenshot (BlizzConline 2021, PureDiablo "The advanced stats screen"): the sheet shows Fire 80
//!   and Cold / Lightning / Poison 75 for a geared level 72 Sorceress, which fits capped values.
//!
//! HYPOTHESIS: the sheet shows this effective value (penalty, cap and floor applied). D2R parity of the classic rule is
//! a hypothesis. UNRESOLVED: value colours (maxed, negative, item-boosted).
//! - `r <= 0` never reads the cap, so an unknown `max_bonus` still gives a value there; `r > 0` needs it.
//! - The game's Expansion flag (`pGame->bExpansion`) chooses the penalty column; a character only joins games of its
//!   own kind, so the character's flag is the same.

/// Installed table read by [`ResistanceRules::load`].
pub const DIFFICULTY_LEVELS: &str = "data/global/excel/difficultylevels.txt";
/// Default maximum (legacy code reconstruction; public documentation).
pub const BASE_MAX: i32 = 75;
/// Absolute maximum (legacy code reconstruction; public documentation).
pub const ABSOLUTE_MAX: i32 = 95;

/// A resistance box, in the order of [`super::CharacterSheet::resistances`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Element {
    Fire,
    Cold,
    Lightning,
    Poison,
}

impl Element {
    pub const ALL: [Element; 4] = [Element::Fire, Element::Cold, Element::Lightning, Element::Poison];

    /// `itemstatcost.txt` rows (installed): the resistance and its maximum-resistance stat.
    pub fn stat_ids(self) -> (u16, u16) {
        match self {
            Element::Fire => (39, 40),
            Element::Lightning => (41, 42),
            Element::Cold => (43, 44),
            Element::Poison => (45, 46),
        }
    }
}

/// Ceiling of Physical Resistance (stat 36 has no maximum stat).
pub const PHYSICAL_MAX: i32 = 50;
/// Floor of every sheet resistance.
pub const FLOOR: i32 = -100;

/// The colour class of a Physical or Magic Resistance row; the layout has one value box per class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Capped,
    Negative,
}

/// One Physical or Magic Resistance row: the value the game applies and the ceiling it is held to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DamageRow {
    pub value: i32,
    pub cap: i32,
}

impl DamageRow {
    fn clamp(raw: i32, cap: i32) -> Self {
        Self { value: raw.clamp(FLOOR, cap), cap }
    }

    /// Gold at the cap, red below zero, otherwise white (the elemental rows' rule).
    pub fn tone(self) -> Tone {
        if self.value >= self.cap {
            Tone::Capped
        } else if self.value < 0 {
            Tone::Negative
        } else {
            Tone::Normal
        }
    }

    /// Physical Resistance from the total of stat 36; no difficulty penalty. `None` while that total is unknown.
    pub fn physical(damage_resist: Option<i32>) -> Option<Self> {
        Some(Self::clamp(damage_resist?, PHYSICAL_MAX))
    }

    /// Magic Resistance from stats 37 and 38 (ceiling `min(95, 75 + stat 38)`), no difficulty penalty; `None` if either is unknown.
    pub fn magic(magic_resist: Option<i32>, max_magic_resist: Option<i32>) -> Option<Self> {
        let cap = BASE_MAX.saturating_add(max_magic_resist?).min(ABSOLUTE_MAX);
        Some(Self::clamp(magic_resist?, cap))
    }
}

/// Explicit totals of one element (module note); `None` = unknown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResistanceTotal {
    pub resist: Option<i32>,
    pub max_bonus: Option<i32>,
}

/// One `difficultylevels.txt` row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DifficultyRule {
    /// `ResistPenalty` (Expansion games)
    pub penalty: i32,
    /// `ResistPenaltyNonExpansion` (classic games)
    pub penalty_classic: i32,
    /// `ResistFloor`
    pub floor: i32,
}

/// The rows by difficulty index (0 Normal, 1 Nightmare, 2 Hell: table order).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResistanceRules {
    pub difficulties: Vec<DifficultyRule>,
}

impl ResistanceRules {
    pub fn load(read: impl Fn(&str) -> Result<Vec<u8>, String>) -> Result<Self, String> {
        Self::parse(&String::from_utf8_lossy(&read(DIFFICULTY_LEVELS)?))
    }

    pub fn parse(txt: &str) -> Result<Self, String> {
        let mut lines = txt.trim_start_matches('\u{feff}').lines();
        let header: Vec<&str> = lines.next().unwrap_or("").split('\t').map(str::trim).collect();
        let col = |name: &str| header.iter().position(|h| *h == name).ok_or_else(|| format!("difficultylevels.txt has no `{name}` column"));
        let (pen, classic, floor) = (col("ResistPenalty")?, col("ResistPenaltyNonExpansion")?, col("ResistFloor")?);
        let mut difficulties = Vec::new();
        for (i, line) in lines.filter(|l| !l.trim().is_empty()).enumerate() {
            let r: Vec<&str> = line.split('\t').map(str::trim).collect();
            let num = |c: usize, name: &str| {
                r.get(c).and_then(|v| v.parse::<i32>().ok()).ok_or_else(|| format!("difficultylevels.txt row {i}: `{name}` is not a number"))
            };
            difficulties.push(DifficultyRule {
                penalty: num(pen, "ResistPenalty")?,
                penalty_classic: num(classic, "ResistPenaltyNonExpansion")?,
                floor: num(floor, "ResistFloor")?,
            });
        }
        if difficulties.is_empty() {
            return Err("difficultylevels.txt has no rows".into());
        }
        Ok(ResistanceRules { difficulties })
    }

    /// The value a resistance box shows; `None` when a total, the difficulty row or (for `r > 0`) the maximum is
    /// unknown.
    pub fn displayed(&self, difficulty: usize, expansion: bool, total: ResistanceTotal) -> Option<i32> {
        let d = self.difficulties.get(difficulty)?;
        let r = total.resist?.saturating_add(if expansion { d.penalty } else { d.penalty_classic });
        if r > 0 {
            Some(r.min(self.cap(total)?))
        } else {
            Some(r.max(d.floor))
        }
    }

    /// Effective resistance cap (`min(75 + max_bonus, 95)`); `None` when `max_bonus` is unknown.
    pub fn cap(&self, total: ResistanceTotal) -> Option<i32> {
        Some(BASE_MAX.saturating_add(total.max_bonus?).min(ABSOLUTE_MAX))
    }

    /// Effective resistance caps for all four elements (`Element::ALL` order).
    pub fn caps(&self, totals: [ResistanceTotal; 4]) -> [Option<i32>; 4] {
        totals.map(|t| self.cap(t))
    }

    /// The four boxes ([`Element::ALL`] order); all unknown without the difficulty or the Expansion flag.
    pub fn sheet(&self, difficulty: Option<usize>, expansion: Option<bool>, totals: [ResistanceTotal; 4]) -> [Option<i32>; 4] {
        match (difficulty, expansion) {
            (Some(d), Some(x)) => totals.map(|t| self.displayed(d, x, t)),
            _ => [None; 4],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::{Files, GameReader};

    /// Authored values (not the installed ones), so the test shows which column feeds which case.
    const FIXTURE: &str = "Name\tResistPenalty\tOther\tResistPenaltyNonExpansion\tResistFloor\r\n\
                           A\t-5\t1\t-1\t-90\r\n\
                           B\t-60\t1\t-30\t-80\r\n";

    fn total(resist: i32, max_bonus: i32) -> ResistanceTotal {
        ResistanceTotal { resist: Some(resist), max_bonus: Some(max_bonus) }
    }

    #[test]
    fn columns_are_read_by_name() {
        let r = ResistanceRules::parse(FIXTURE).unwrap();
        assert_eq!(r.difficulties, [
            DifficultyRule { penalty: -5, penalty_classic: -1, floor: -90 },
            DifficultyRule { penalty: -60, penalty_classic: -30, floor: -80 }
        ]);
        assert!(ResistanceRules::parse("Name\tResistPenalty\n").unwrap_err().contains("ResistPenaltyNonExpansion"));
        assert!(ResistanceRules::parse("ResistPenalty\tResistPenaltyNonExpansion\tResistFloor\nx\t0\t0\n").is_err());
        assert!(ResistanceRules::parse("ResistPenalty\tResistPenaltyNonExpansion\tResistFloor\n").is_err());
    }

    #[test]
    fn penalty_cap_and_floor() {
        let r = ResistanceRules::parse(FIXTURE).unwrap();
        // penalty by game kind
        assert_eq!(r.displayed(1, true, total(70, 0)), Some(10));
        assert_eq!(r.displayed(1, false, total(70, 0)), Some(40));
        // cap 75 + max bonus, at most 95
        assert_eq!(r.displayed(0, true, total(200, 0)), Some(75));
        assert_eq!(r.displayed(0, true, total(200, 5)), Some(80));
        assert_eq!(r.displayed(0, true, total(200, 40)), Some(95));
        assert_eq!(r.displayed(0, true, total(60, 5)), Some(55));
        // signed values down to the floor
        assert_eq!(r.displayed(1, true, total(20, 0)), Some(-40));
        assert_eq!(r.displayed(1, true, total(-100, 0)), Some(-80));
        assert_eq!(r.displayed(0, true, total(5, 0)), Some(0));
        assert_eq!(r.displayed(0, true, total(i32::MIN, 0)), Some(-90));
        assert_eq!(r.displayed(0, true, total(i32::MAX, i32::MAX)), Some(95));
        // a negative maximum bonus lowers the cap of a positive value only
        assert_eq!(r.displayed(0, true, total(50, -40)), Some(35));
        assert_eq!(r.displayed(1, true, total(50, -100)), Some(-10));
    }

    #[test]
    fn physical_and_magic_rows_follow_the_sheet_rules() {
        let row = |value, cap| Some(DamageRow { value, cap });
        assert_eq!(DamageRow::physical(Some(20)), row(20, 50));
        assert_eq!(DamageRow::physical(Some(80)), row(50, 50), "no max stat: the ceiling is 50");
        assert_eq!(DamageRow::physical(Some(-250)), row(-100, 50));
        assert_eq!(DamageRow::physical(None), None);
        assert_eq!(DamageRow::magic(Some(30), Some(0)), row(30, 75));
        assert_eq!(DamageRow::magic(Some(90), Some(10)), row(85, 85));
        assert_eq!(DamageRow::magic(Some(99), Some(40)), row(95, 95), "held to 95");
        assert_eq!(DamageRow::magic(Some(10), Some(i32::MAX)), row(10, 95), "no wrap");
        assert_eq!(DamageRow::magic(Some(-300), Some(0)), row(-100, 75));
        assert_eq!(DamageRow::magic(Some(30), None), None);
        assert_eq!(DamageRow::magic(None, Some(0)), None);
        assert_eq!([DamageRow::physical(Some(50)), DamageRow::physical(Some(-1)), DamageRow::physical(Some(0))].map(|r| r.unwrap().tone()), [Tone::Capped, Tone::Negative, Tone::Normal]);
    }

    #[test]
    fn unknown_totals_stay_unknown() {
        let r = ResistanceRules::parse(FIXTURE).unwrap();
        assert_eq!(r.displayed(0, true, ResistanceTotal { resist: None, max_bonus: Some(0) }), None);
        assert_eq!(r.displayed(0, true, ResistanceTotal { resist: Some(30), max_bonus: None }), None, "r > 0 needs the cap");
        assert_eq!(r.displayed(1, true, ResistanceTotal { resist: Some(30), max_bonus: None }), Some(-30), "r <= 0 never reads it");
        assert_eq!(r.displayed(2, true, total(0, 0)), None, "no such difficulty");
        let t = [total(80, 0), ResistanceTotal::default(), total(0, 0), total(100, 5)];
        assert_eq!(r.sheet(Some(0), Some(true), t), [Some(75), None, Some(-5), Some(80)]);
        assert_eq!(r.sheet(None, Some(true), t), [None; 4]);
        assert_eq!(r.sheet(Some(0), None, t), [None; 4]);
        assert_eq!(Element::ALL.map(|e| e.stat_ids().0), [39, 43, 41, 45]);
    }

    /// Installed table (GameFiles or CASC, `D2R_GAME`); skipped without game files. Expected: host 3.3.93847.
    #[test]
    fn installed_difficulty_rules() {
        let reader = GameReader::new().expect("the installed game files");
        let r = ResistanceRules::load(|p| reader.read(p)).unwrap();
        assert_eq!(r.difficulties.iter().map(|d| (d.penalty, d.penalty_classic, d.floor)).collect::<Vec<_>>(), [(0, 0, -100), (-40, -20, -100), (-100, -50, -100)]);
        // a naked Hell character in an Expansion game, and the same totals in a classic game
        assert_eq!(r.sheet(Some(2), Some(true), [total(0, 0); 4]), [Some(-100); 4]);
        assert_eq!(r.sheet(Some(2), Some(false), [total(0, 0); 4]), [Some(-50); 4]);
    }
}
