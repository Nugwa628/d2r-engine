//! Player actions of the classic 2D view: which COF mode a skill plays, at which speed and for how long.
//!
//! - **Mode.** The skill's skills.txt `anim`, read by [`ModeTables`] (the tables the HD host uses): A1, A2, TH, KK,
//!   S1-S4 or SC. Attack (skill 0) is A1. A skill without `anim` (stances, passives) has no action pose.
//! - **Rate.** For sequences with shared timing, use the SQ speed and cast or sequence rate.
//!   Other actions keep their mode-specific rate and COF speed.
//! - **Length.** Every frame of the drawn COF's AnimData record once: `ceil(frames x 256 / step)` game ticks.
//!   [`ModeTables`] counts one tick less for an ordinary mode (the server may start the next action there); the picture
//!   keeps the last frame for that tick, so a repeated attack does not flash the standing pose.
//! - **Sequences** (`anim` SQ) play the rows of [`sequence_frames`]. D2R's own sequences (24 Cleave, 25 Mirrored
//!   Blades) are not in the classic tables, and some rows need a COF the held weapon lacks: the skill then plays its
//!   `seqtrans` mode, or, when that is SQ itself, A1 for an attack-rate skill and SC for any other.
//! - **Travel.** Whirlwind repeats its rows, and Charge its running rows, until the hero arrives.

use super::LegacyHeroMode as M;
use crate::attack::{cast_rate_pct, cof, ModeTables, ATTACK};
use crate::map_avatar::diablo_timing::read_animdata;
use crate::world_frame::CastRates;

/// AnimData speed of 25 frames per second.
const BASE_SPEED: u32 = 256;
const CLASSIC_HZ: f32 = 25.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rate {
    Cast,
    Attack,
    Base,
}

/// One resolved player action: the (mode, COF frame) rows it draws and its speed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyAction {
    pub skill: u32,
    rows: Vec<(M, u16)>,
    // A sequence can have fewer picture rows than clock rows (one-handed Jab).
    // Sampling clamps to the last available pose through the final display tick.
    clock_rows: u32,
    /// Rows per game tick, Q8.
    step: u32,
    /// The row a held channel (skills.txt `repeat` 1) waits on: `seqinput`.
    hold_row: Option<u32>,
    travels: bool,
    /// The first rows, which repeat while the hero is still on the way.
    travel_rows: Option<u32>,
}

impl LegacyAction {
    /// Resolves the action of `skill` for the drawn class `token` holding weapon class `family`. `has_cof` answers whether
    /// the character COF of (mode code, weapon class) is installed. None: the skill has no action pose.
    pub fn resolve(
        tables: &ModeTables,
        token: &str,
        family: &str,
        skill: u32,
        rates: CastRates,
        has_cof: &dyn Fn(&str, &str) -> bool,
    ) -> Option<Self> {
        let anim = match tables.anim.get(&skill) {
            Some(a) => a.trim(),
            None if skill == ATTACK => "A1",
            None => return None,
        };
        let uses_attack_rate = tables.use_attack_rate.contains(&skill);
        let speed_of = |mode: M, wc: &str| {
            read_animdata(&tables.animdata, &cof(token, mode.code(), wc)).ok().filter(|r| r.frames > 0 && r.speed > 0)
        };
        let step = |speed: u32, rate: Rate| {
            let pct = match rate {
                Rate::Cast => cast_rate_pct(rates.fcr),
                Rate::Attack => rates.attack.attack_pct(),
                Rate::Base => 100,
            };
            (speed * pct / 100).max(1)
        };

        let mode = if anim == "SQ" {
            let (trans, seqnum) = tables.seq.get(&skill).map_or(("SQ", 0), |(t, n)| (t.as_str(), n.unwrap_or(0)));
            let trans_mode = action_mode(trans);
            if let Some(rows) = sequence_frames(seqnum, family)
                && rows.iter().all(|(m, _)| has_cof(m.code(), family))
            {
                let shared_clock = if trans == "SC" {
                    crate::attack::cast_sequence_rows(seqnum).map(|(count, _)| (count, cast_rate_pct(rates.fcr)))
                } else {
                    crate::attack::sequence_rows(seqnum, family)
                        .map(|(count, _)| (count, crate::attack::sequence_rate_pct(rates.attack, uses_attack_rate)))
                };
                let (clock_rows, sequence_step) = if let Some((count, pct)) = shared_clock {
                    let speed = tables.sequence_speed(token, family);
                    (count, (u64::from(speed) * u64::from(pct) / 100).clamp(1, i16::MAX as u64) as u32)
                } else {
                    let speed = trans_mode.and_then(|m| speed_of(m, family)).map_or(BASE_SPEED, |r| r.speed);
                    let rate = trans_mode.map_or(if uses_attack_rate { Rate::Attack } else { Rate::Base }, |m| mode_rate(m, uses_attack_rate));
                    (rows.len() as u32, step(speed, rate))
                };
                let hold_row = tables.seq_hold.get(&skill).copied().filter(|&row| row < rows.len() as u32);
                let travel_rows = match seqnum {
                    4 => Some(rows.iter().take_while(|(m, _)| *m == M::Run).count() as u32),
                    10 => Some(rows.len() as u32),
                    _ => None,
                };
                let travels = matches!(seqnum, 4 | 10 | 13 | 14);
                return Some(Self { skill, rows, clock_rows, step: sequence_step, hold_row, travels, travel_rows });
            }
            trans_mode.unwrap_or(if uses_attack_rate { M::Attack } else { M::Cast })
        } else {
            action_mode(anim)?
        };

        // A mode without a COF for this weapon takes the bare-hand COF, then another action; never the standing pose.
        let (drawn, wc) = [mode, M::Attack, M::Cast]
            .into_iter()
            .flat_map(|m| [(m, family), (m, "hth")])
            .find(|&(m, wc)| has_cof(m.code(), wc))?;
        let record = speed_of(drawn, wc)?;
        Some(Self {
            skill,
            clock_rows: record.frames.min(u32::from(u16::MAX)),
            rows: (0..record.frames.min(u32::from(u16::MAX)) as u16).map(|f| (drawn, f)).collect(),
            step: step(record.speed, mode_rate(mode, uses_attack_rate)),
            hold_row: None,
            travels: false,
            travel_rows: None,
        })
    }

    /// The first drawn mode.
    pub fn mode(&self) -> M {
        self.rows[0].0
    }

    pub fn rows(&self) -> &[(M, u16)] {
        &self.rows
    }

    pub fn duration_s(&self) -> f32 {
        (self.clock_rows * BASE_SPEED).div_ceil(self.step) as f32 / CLASSIC_HZ
    }

    /// The (mode, frame) drawn `elapsed_s` after the start; None once the action is over.
    pub fn sample(&self, elapsed_s: f32) -> Option<(M, u16)> {
        let elapsed_s = elapsed_s.max(0.0);
        if elapsed_s >= self.duration_s() {
            return None;
        }
        let row = (elapsed_s * CLASSIC_HZ * self.step as f32 / BASE_SPEED as f32 + 1e-4) as usize;
        Some(self.rows[row.min(self.rows.len() - 1)])
    }

    fn row_s(&self, row: u32) -> f32 {
        row as f32 * BASE_SPEED as f32 / self.step as f32 / CLASSIC_HZ
    }

    /// The time at which a held channel waits, if this skill is one.
    pub fn hold_s(&self) -> Option<f32> {
        self.hold_row.map(|row| self.row_s(row))
    }

    /// The length of the first part that repeats while the hero is still on the way (Charge, Whirlwind).
    pub fn travel_s(&self) -> Option<f32> {
        self.travel_rows.map(|rows| self.row_s(rows))
    }

    /// The hero moves during this action (Charge, Whirlwind, Leap, Leap Attack): movement does not end it.
    pub fn travels(&self) -> bool {
        self.travels
    }
}

fn action_mode(code: &str) -> Option<M> {
    Some(match code.trim() {
        "A1" => M::Attack,
        "A2" => M::Attack2,
        "TH" => M::Throw,
        "KK" => M::Kick,
        "S1" => M::Special1,
        "S2" => M::Special2,
        "S3" => M::Special3,
        "S4" => M::Special4,
        "SC" => M::Cast,
        _ => return None,
    })
}

fn mode_rate(mode: M, uses_attack_rate: bool) -> Rate {
    match mode {
        M::Cast => Rate::Cast,
        M::Attack | M::Attack2 | M::Throw | M::Kick => Rate::Attack,
        _ if uses_attack_rate => Rate::Attack,
        _ => Rate::Base,
    }
}

/// The (mode, frame) rows of player sequence `seqnum` for a COF weapon class. None: no such row table.
///
/// SOURCE: D2MOO `SequenceTbls.cpp` (legacy code reconstruction of 1.10f to 1.14d, commit 2eef3a65),
/// `gPlayerWeaponsSequenceTable`. The empty last row of sequences 9 and 17 is left out.
pub(super) fn sequence_frames(seqnum: u8, family: &str) -> Option<Vec<(M, u16)>> {
    let f = family.to_ascii_lowercase();
    let f = f.as_str();
    type Runs = &'static [(M, &'static [u16])];
    const HTH13: Runs = &[(M::Attack, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12])];
    const HTH14: Runs = &[(M::Attack, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13])];
    const LEAP: (M, &[u16]) = (M::Special1, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
    let runs: Runs = match (seqnum, f) {
        // Jab, Strafe, Impale, Fend: bare hands.
        (1 | 7 | 8 | 9, "hth") => HTH13,
        // Sacrifice, Chastise, Defiance: bare hands.
        (2 | 3 | 5, "hth") => HTH14,
        // Jab.
        (1, "1ht") => &[(M::Attack, &[5, 6, 8, 9, 10, 11, 13]), (M::Attack2, &[6, 8, 9]), (M::Attack, &[10, 11, 13]), (M::Attack2, &[6, 8, 9, 10, 13])],
        (1, "2ht") => &[(M::Attack, &[2, 7, 9, 10, 12, 13, 15]), (M::Attack2, &[4, 6, 9, 10]), (M::Attack, &[12, 13, 15]), (M::Attack2, &[4, 6, 9, 10, 11, 13, 15])],
        // Sacrifice.
        (2, "1hs") => &[(M::Attack2, &[0, 2, 4, 7, 8, 10, 13])],
        (2, "2hs") => &[(M::Attack, &[0, 2, 4, 6, 8, 10, 13, 15])],
        // Chastise.
        (3, "1hs") => &[(M::Special1, &[3, 4, 5, 6, 7, 8, 10]), (M::Attack2, &[1, 2, 4, 6, 7, 8, 10, 11, 13])],
        // Charge.
        (4, "hth" | "1ht" | "2ht" | "1hs" | "2hs" | "stf") => &[(M::Run, &[0, 1, 2, 3, 4, 5, 6, 7]), (M::Attack, &[1, 4, 5, 6, 8, 10, 12])],
        // Defiance.
        (5, "1hs") => &[(M::Attack2, &[5, 6, 7, 8, 10, 12])],
        // Inferno.
        (6, _) => &[(M::Cast, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 9, 10, 11, 12, 13])],
        // Strafe.
        (7, "bow") => &[(M::Attack, &[0, 1, 2, 3, 4, 6, 7, 8, 9, 10, 11, 12, 13])],
        (7, "xbw") => &[(M::Attack, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19])],
        // Impale.
        (8, "1ht") => &[(M::Attack, &[0, 1, 1, 1, 2, 2, 2, 3, 3, 4, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14])],
        (8, "2ht") => &[(M::Attack, &[0, 1, 1, 1, 2, 2, 2, 3, 3, 4, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17])],
        // Fend.
        (9, "1ht") => &[
            (M::Attack, &[0, 1, 2, 3, 4, 5, 6]), (M::Attack2, &[6]), (M::Attack, &[8]), (M::Attack2, &[8]), (M::Attack, &[9]),
            (M::Attack2, &[9]), (M::Attack, &[12]), (M::Attack2, &[12]), (M::Attack, &[13, 14]),
        ],
        (9, "2ht") => &[
            (M::Attack, &[0, 1, 2]), (M::Attack2, &[2]), (M::Attack, &[6]), (M::Attack2, &[6]), (M::Attack, &[9]), (M::Attack2, &[9]),
            (M::Attack, &[12]), (M::Attack2, &[10]), (M::Attack, &[14]), (M::Attack2, &[14]), (M::Attack, &[15, 16, 17]),
        ],
        // Whirlwind.
        (10, "bow" | "xbw") => return None,
        (10, _) => &[(M::Attack, &[0, 1, 2, 3, 3, 4, 5, 6])],
        // Double Swing, Frenzy.
        (11, _) => &[(M::Attack, &[1, 2, 4, 6, 7, 9, 11, 13, 14]), (M::Special3, &[2, 4, 5, 6, 8, 9, 10, 11])],
        // Lightning, Chain Lightning.
        (12, _) => &[(M::Cast, &[0, 1, 3, 4, 5, 7, 8, 9, 9, 9, 9, 10, 9, 9, 9, 10, 11, 12, 13])],
        // Leap.
        (13, _) => &[LEAP],
        // Leap Attack.
        (14, "bow" | "xbw") => return None,
        (14, "1ht" | "1hs") => &[LEAP, (M::Attack, &[6, 7, 8, 9, 10, 11, 12, 13, 14, 15])],
        (14, "2ht" | "stf") => &[LEAP, (M::Attack, &[6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18])],
        (14, "2hs") => &[LEAP, (M::Attack, &[6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17])],
        (14, _) => &[LEAP, (M::Attack, &[5, 6, 7, 8, 9, 10, 11])],
        // Double Throw.
        (15, _) => &[(M::Throw, &[2, 3, 4, 6, 7, 8]), (M::Special3, &[2, 4, 5, 7, 8, 10])],
        // Dragon Claw and the claw charge-ups.
        (16, "hth" | "ht1") => &[(M::Attack2, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11])],
        (16, "ht2") => &[(M::Attack2, &[0, 1, 2, 3, 4, 5, 6]), (M::Special4, &[3, 4, 5, 6, 7, 8, 9, 10, 11])],
        // Projection.
        (17 | 19, "1js" | "1jt" | "1ss" | "1st") => return None,
        (17, _) => &[(M::Cast, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 14, 15, 16, 17, 18])],
        // Arctic Blast.
        (18, _) => &[(M::Special1, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 9, 10, 11, 12, 13])],
        // Dragon Talon.
        (19, _) => &[(M::Kick, &[0, 1, 2, 3, 4, 5, 2, 3, 4, 5, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11])],
        // Dragon Breath.
        (20, "stf" | "1js" | "1jt" | "1ss" | "1st") => return None,
        (20, _) => &[(M::Special1, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 12, 13, 13, 14])],
        // Dragon Flight.
        (21, _) => &[(M::Cast, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]), (M::Kick, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12])],
        // Unmorph.
        (22, _) => &[(M::Special1, &[15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0])],
        // Blade Fury.
        (23, _) => &[(M::Cast, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 9, 9, 10, 11, 12, 13, 14, 15, 16])],
        _ => return None,
    };
    Some(runs.iter().flat_map(|&(m, frames)| frames.iter().map(move |&f| (m, f))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attack::AttackRates;
    use d2r_legacy::anim_data::{AnimDataRecord, AnimDataTable, ANIM_DATA_FLAGS_LEN};

    /// Cells copied from Median XL 2012's skills.txt.
    const SKILLS: &str = "*Id\tanim\tseqtrans\tseqnum\tseqinput\tUseAttackRate\trepeat
0\tA1\tA1\t\t\t1\t
1\tKK\tKK\t\t\t\t
2\tTH\tTH\t\t\t1\t
4\tS4\tS4\t\t\t1\t
5\tS3\tS3\t\t\t1\t
36\tSC\tSC\t\t\t\t
97\tS1\tS1\t\t\t1\t
309\tSQ\tSQ\t6\t10\t\t1
320\tA2\tA2\t\t\t1\t
326\tSQ\tA1\t16\t\t1\t
352\tSQ\tA1\t11\t\t1\t
356\t\t\t\t\t\t
382\tSQ\tSQ\t6\t10\t\t
391\tSQ\tSQ\t24\t\t1\t
392\tSQ\tSQ\t25\t\t1\t
462\tSQ\tSQ\t18\t10\t\t1
478\tSQ\tA1\t14\t\t\t
";
    /// (COF, frames, speed) of the installed animdata.d2.
    const ANIMS: &[(&str, u32, u32)] = &[
        ("AMSC1HT", 20, 320), ("AMA22HT", 18, 256), ("AMTH1HT", 16, 256), ("AMA1BOW", 14, 256),
        ("BAA11SS", 16, 384), ("BAS31SS", 12, 384), ("BAS41SS", 16, 256), ("BAA11HS", 16, 256), ("BASC1HS", 14, 224),
        ("AIA2HT2", 12, 384), ("AIS4HT2", 12, 208), ("AIA1HT2", 11, 384), ("AIA2HT1", 12, 384), ("AIKKHT1", 13, 256),
        ("AIA11HS", 15, 256), ("AIA21HS", 15, 256),
        ("NEA11HS", 19, 288), ("NES11HS", 16, 256), ("NESC1HS", 16, 256), ("NESCHTH", 16, 256),
        ("DZS1STF", 15, 208), ("DZSCSTF", 15, 384), ("PAS11HS", 12, 256), ("SOA1STF", 18, 256), ("SOSCSTF", 14, 416),
    ];

    fn tables() -> ModeTables {
        let mut anims = AnimDataTable::new();
        for &(name, frames_per_dir, anim_speed) in ANIMS {
            anims.insert(AnimDataRecord { cof_name: name.into(), frames_per_dir, anim_speed, frame_flags: [0; ANIM_DATA_FLAGS_LEN] });
        }
        ModeTables::parse(anims.to_bytes(), b"Player Class\tToken\nAmazon\tAM\n", SKILLS.as_bytes())
    }

    fn run(token: &str, family: &str, skill: u32, fcr: u32, attack_rate_pct: u32) -> Option<LegacyAction> {
        let has = |mode: &str, wc: &str| {
            let name = cof(token, mode, wc);
            ANIMS.iter().any(|a| a.0 == name)
        };
        let attack = AttackRates { attack: attack_rate_pct as i32, ..Default::default() };
        LegacyAction::resolve(&tables(), token, family, skill, CastRates { fcr, attack }, &has)
    }

    fn mode(token: &str, family: &str, skill: u32) -> M {
        run(token, family, skill, 0, 100).unwrap_or_else(|| panic!("{token} {family} skill {skill}: no action")).mode()
    }

    #[test]
    fn every_skill_plays_its_own_mode() {
        assert_eq!(mode("so", "stf", 0), M::Attack, "Attack");
        assert_eq!(mode("so", "stf", 36), M::Cast);
        assert_eq!(mode("am", "2ht", 320), M::Attack2);
        assert_eq!(mode("am", "1ht", 2), M::Throw);
        assert_eq!(mode("ai", "ht1", 1), M::Kick);
        assert_eq!(mode("pa", "1hs", 97), M::Special1);
        assert_eq!(mode("ba", "1ss", 5), M::Special3);
        assert_eq!(mode("ba", "1ss", 4), M::Special4);
        assert_eq!(run("ba", "1hs", 356, 0, 100), None, "a stance has no action");
        assert_eq!(run("ba", "1hs", 9999, 0, 100), None, "an unknown skill has no action");
    }

    #[test]
    fn the_action_lasts_its_frames_at_the_right_rate() {
        // A staff swing of the Sorceress: 18 frames at 25 per second, and no faster with cast rate.
        let swing = run("so", "stf", 0, 200, 100).unwrap();
        assert_eq!(swing.duration_s(), 18. / 25.);
        assert_eq!(swing.sample(0.), Some((M::Attack, 0)));
        assert_eq!(swing.sample(0.36), Some((M::Attack, 9)), "still swinging at the old 360 ms cut");
        assert_eq!(swing.sample(0.70), Some((M::Attack, 17)));
        assert_eq!(swing.sample(0.73), None);
        assert_eq!(run("so", "stf", 0, 0, 150).unwrap().duration_s(), 12. / 25.);
        // SC: 14 frames at speed 416; faster with cast rate only.
        let cast = |fcr, rate| run("so", "stf", 36, fcr, rate).unwrap().duration_s();
        assert_eq!(cast(0, 100), 9. / 25.);
        assert_eq!(cast(0, 175), cast(0, 100));
        assert!(cast(200, 100) < cast(0, 100));
        // Kick has the attack rate without `UseAttackRate`.
        assert!(run("ai", "ht1", 1, 0, 150).unwrap().duration_s() < run("ai", "ht1", 1, 0, 100).unwrap().duration_s());
    }

    #[test]
    fn median_sequences_play_their_rows_or_a_named_stand_in() {
        let modes = |a: &LegacyAction| {
            let mut m: Vec<M> = a.rows().iter().map(|r| r.0).collect();
            m.dedup();
            m
        };
        let check = |token, family, skill, want: &[M], rows: usize| {
            let a = run(token, family, skill, 0, 100).unwrap();
            assert_eq!((modes(&a).as_slice(), a.rows().len()), (want, rows), "skill {skill}");
            a
        };
        check("ai", "ht2", 326, &[M::Attack2, M::Special4], 16); // Batstrike
        check("ba", "1ss", 352, &[M::Attack, M::Special3], 17); // Blood Hatred
        assert!(check("ne", "1hs", 478, &[M::Special1, M::Attack], 25).travels()); // Angel of Death
        let enfilade = check("am", "1ht", 309, &[M::Cast], 15);
        check("ne", "hth", 382, &[M::Cast], 15); // Bind Demon
        let gale = check("dz", "stf", 462, &[M::Special1], 15);
        check("ne", "1hs", 391, &[M::Attack], 19); // Cleave
        check("ne", "1hs", 392, &[M::Attack], 19); // Mirrored Blades
        // Held channels wait on row 10; Bind Demon has no `repeat`.
        for a in [enfilade, gale] {
            assert_eq!(a.duration_s(), 15. / 25.);
            assert_eq!(a.hold_s(), Some(0.4));
            assert_eq!(a.sample(0.4).unwrap().1, 9);
        }
        assert_eq!(run("ne", "hth", 382, 0, 100).unwrap().hold_s(), None);
        // A claw sequence with a sword, or a two-weapon sequence with one: the `seqtrans` mode.
        check("ai", "1hs", 326, &[M::Attack], 15);
        check("ba", "1hs", 352, &[M::Attack], 16);
    }

    #[test]
    fn a_sequence_uses_whichever_of_seqtrans_and_seqnum_it_has() {
        let mut anims = AnimDataTable::new();
        for &(name, frames_per_dir, anim_speed) in ANIMS {
            anims.insert(AnimDataRecord { cof_name: name.into(), frames_per_dir, anim_speed, frame_flags: [0; ANIM_DATA_FLAGS_LEN] });
        }
        let skills = b"*Id\tanim\tseqtrans\tseqnum\n500\tSQ\t\t16\n501\tSQ\tA1\t\n";
        let tables = ModeTables::parse(anims.to_bytes(), b"Player Class\tToken\nAmazon\tAM\n", skills);
        let play = |skill| LegacyAction::resolve(&tables, "ai", "ht2", skill, CastRates { fcr: 0, attack: AttackRates::default() }, &|_, _| true).unwrap();
        assert_eq!((play(500).mode(), play(500).rows().len()), (M::Attack2, 16), "rows without a transition mode");
        assert_eq!(play(501).mode(), M::Attack, "a transition mode without rows");
    }

    #[test]
    fn a_missing_action_cof_never_stands_still() {
        // No Necromancer kick is listed: the swing of the same weapon, at the attack rate.
        let a = run("ne", "1hs", 1, 0, 100).unwrap();
        assert_eq!((a.mode(), a.rows().len()), (M::Attack, 19));
        // Only the bare-hand cast exists for this family.
        assert_eq!(mode("ne", "xbw", 0), M::Cast);
    }

    #[test]
    fn legacy_sequence_uses_shared_speed_and_raw_rates() {
        let mut t = tables();
        let rates = |attack| CastRates { fcr: 0, attack: AttackRates { attack, other_anim: 50 } };
        let duration = |tables: &ModeTables, attack| {
            LegacyAction::resolve(tables, "ai", "ht2", 260, rates(attack), &|_, _| true).unwrap().duration_s()
        };
        // No SQ record. The A1 speed of 208 must not set the clock.
        assert_eq!(duration(&t, 100), 23. / 25.);
        assert_eq!(duration(&t, 200), 10. / 25.);
        t.use_attack_rate.remove(&260);
        assert_eq!(duration(&t, 200), 32. / 25.);
    }

    #[test]
    fn jab_keeps_the_last_pose_until_the_shared_sequence_ends() {
        let mut t = tables();
        t.anim.insert(10, "SQ".into());
        t.seq.insert(10, ("A1".into(), Some(1)));
        for (family, poses, ticks) in [("1ht", 18, 21u32), ("2ht", 21, 21), ("hth", 13, 13)] {
            let rates = CastRates { fcr: 0, attack: AttackRates::default() };
            let action = LegacyAction::resolve(&t, "am", family, 10, rates, &|_, _| true).unwrap();
            let timing = t.sequence_timing(0, 10, family, rates.attack).unwrap();
            assert_eq!(action.rows().len(), poses);
            assert_eq!(timing.cycle_ticks + 1, ticks);
            assert_eq!(action.duration_s(), ticks as f32 / CLASSIC_HZ);
            assert_eq!(action.sample(timing.cycle_ticks as f32 / CLASSIC_HZ), action.rows().last().copied());
            assert_eq!(action.sample(action.duration_s()), None);
        }
    }

    #[test]
    fn sequence_rows_agree_with_the_shared_timing_rows() {
        let families = ["hth", "1ht", "2ht", "1hs", "2hs", "bow", "xbw", "stf", "ht1", "ht2"];
        for seqnum in [8, 11, 15, 16, 21, 23] {
            for family in families {
                if let (Some((rows, _)), Some(frames)) = (crate::attack::sequence_rows(seqnum, family), sequence_frames(seqnum, family)) {
                    assert_eq!(frames.len() as u32, rows, "sequence {seqnum} {family}");
                }
            }
        }
        assert_eq!(sequence_frames(12, "stf").unwrap().len() as u32, crate::attack::cast_sequence_rows(12).unwrap().0);
    }
}
