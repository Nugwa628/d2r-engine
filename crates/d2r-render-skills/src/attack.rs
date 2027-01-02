//! The connected local player's Attack.
//!
//! A left press on a hovered monster sends Attack (skills.txt id 0, `anim` A1). The Sorceress avatar of
//! `Avatars` lists only the 30 Sorceress rows, so Attack was "not presented": no swing was drawn, the host never
//! reported the player busy, and a held left press sent one Attack per client frame. The server (D2MOO `PlrMsg.cpp`,
//! public legacy code reconstruction) drops walk and run commands while the player is in attack mode, so the hero
//! could not walk away.
//!
//! - **Presentation.** The skill's mode is its skills.txt `anim` (D2MOO `D2Skills.cpp` `SKILLS_AddSkill`:
//!   `pSkill->dwSkillMode = pSkillsTxtRecord->nAnim`, legacy code reconstruction): Attack plays the generic plrmode A1
//!   state ("Attack1") of the hero's weapon family. [`register_avatar`] adds the A1 clip of every weapon family to
//!   the Sorceress avatar's load (a family without its own A1 clip takes the hth clip, HYPOTHESIS, one note), and
//!   [`avatar_clip`] names the clip of the family she holds. No A1 / A2 choice was found in the reconstructed
//!   sources (PlrModes.cpp, D2Skills.cpp, Units.cpp): A2 for a plain Attack is UNRESOLVED and not played.
//! - **Mode length.** A non-run player mode counts `dwFrames << 8` at the animation rate `rate x base / 100`
//!   (D2MOO `Units.cpp` `UNITS_SetAnimStartFrame` / `UNITS_UpdateAttackAnimRateAndVelocity`, legacy code
//!   reconstruction); `rate` is 100 + the attack rate bonus. [`mode_ticks`] gives the length at rate 100
//!   (no IAS, no weapon speed: HYPOTHESIS for any other build) from the installed AnimData record
//!   `<plrtype token><mode><family>` (`SOA1HTH`: 16 frames at 256 = 16 game frames = 0.64 s). The host uses it only
//!   while no clip is presented ([`ModeClock`]), so a skill without a clip still holds the cast gate for its mode.
//!
//! Off switch: `D2R_CLIENT_ATTACK=0` (no Attack clip, no mode clock: the old rule).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use serde_json::Value;

use crate::map_avatar::diablo_timing::{read_animdata, ANIMDATA};
use crate::weaponcast::WeaponClass;
pub use crate::spell_pose::*;

pub const ENV: &str = "D2R_CLIENT_ATTACK";
/// skills.txt id of Attack.
pub const ATTACK: u32 = 0;
/// skills.txt id of Throw (installed row 2: `anim` TH, `itypea1` thro, empty `charclass`; a throwing potion is thrown
/// with it).
pub const THROW: u32 = 2;
/// The plrmode code of Throw (installed skills.txt row 2 `anim`).
pub const THROW_MODE: &str = "TH";
/// The plrmode code of Attack (installed skills.txt row 0 `anim`).
pub const ATTACK_MODE: &str = "A1";
pub const PLRTYPE_TXT: &str = "data/global/excel/plrtype.txt";
pub const SKILLS_TXT: &str = "data/global/excel/skills.txt";

/// Attack presentation and the mode clock on (default) unless `D2R_CLIENT_ATTACK=0`.
pub fn on() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0")
}

/// (state label, clip) of the A1 state per weapon family token, registered by the avatar load.
static AVATAR_A1: Mutex<BTreeMap<String, (String, String)>> = Mutex::new(BTreeMap::new());
/// (state label, clip) of the TH state per weapon family token (e.g. a thrown Fulminating Potion), registered
/// by the avatar load.
static AVATAR_TH: Mutex<BTreeMap<String, (String, String)>> = Mutex::new(BTreeMap::new());

/// Avatar load (`map_avatar`, clientsorc HOOK): the A1 clip of every weapon family of the Sorceress state
/// machine `states`, kept to clips the bundle `bundle` decodes. Returns the clips to load and the notes.
pub fn register_avatar(source: &mut dyn d2r_assets::source::AssetSource, states: &Value, plrmode: &[BTreeMap<String, String>], bundle: &str) -> (Vec<String>, Vec<String>) {
    let mut notes = Vec::new();
    if !on() {
        notes.push(format!("attack off ({ENV}=0): Attack is not presented"));
        return (vec![], notes);
    }
    let Ok(bytes) = source.read(bundle) else {
        notes.push(format!("attack Attack clips WITHHELD (bundle {bundle} unreadable)"));
        return (vec![], notes);
    };
    let present = |c: &str| d2r_assets::gr2::Reader::new(bytes.bytes()).ok().and_then(|mut r| d2r_animation::decode::read_animation(&mut r, c).ok()).is_some_and(|a| a.duration.is_finite() && a.duration > 0.);
    let rows = a1_rows(states, plrmode, &present, &mut notes);
    // melee (a thrown Fulminating Potion needs both sound and clip): Throw
    // (skill 2, plrmode TH) is no Sorceress skills.txt row either, so its clip of the held family registers here too.
    let throw = mode_rows(states, plrmode, THROW_MODE, &present, &mut notes);
    let mut clips: Vec<String> = rows.values().chain(throw.values()).map(|(_, c)| c.clone()).collect();
    if let Some((_, names)) = unarmed_a1(states, plrmode) {
        for name in names {
            if !clips.contains(&name) && present(&name) { clips.push(name); }
        }
    }
    clips.sort();
    clips.dedup();
    notes.push(format!("attack Attack (A1) clips: {:?}", rows.iter().map(|(f, (_, c))| format!("{f} {c}")).collect::<Vec<_>>()));
    notes.push(format!("attack Throw (TH) clips: {:?}", throw.iter().map(|(f, (_, c))| format!("{f} {c}")).collect::<Vec<_>>()));
    if let Ok(mut g) = AVATAR_A1.lock() {
        *g = rows;
    }
    if let Ok(mut g) = AVATAR_TH.lock() {
        *g = throw;
    }
    (clips, notes)
}

/// Ordered unarmed Attack candidates. Keep the unique generic state requirement.
pub(crate) fn unarmed_a1(states: &Value, modes: &[BTreeMap<String, String>]) -> Option<(String, Vec<String>)> {
    let id = modes.iter().position(|row| row.get("Code").is_some_and(|c| c.trim() == ATTACK_MODE))?;
    let mut rows = states["states"].as_array()?.iter().filter(|s| {
        s["modeId"].as_u64() == Some(id as u64) && s["skillIndex"].as_i64().is_none_or(|i| i < 0)
            && s["stepIndex"].as_u64().unwrap_or(0) == 0
    });
    let row = rows.next()?;
    if rows.next().is_some() { return None; }
    let label = row["_name"].as_str().filter(|n| !n.is_empty()).or_else(|| row["name"].as_str()).unwrap_or_default();
    let clips: Vec<_> = row["animationBindings"]["hth"].as_array()?.iter().filter_map(Value::as_str)
        .filter(|s| !s.trim().is_empty()).map(str::to_owned).collect();
    (!clips.is_empty()).then(|| (label.to_owned(), clips))
}

/// The A1 rows of every weapon family whose clip `present` accepts (a missing family clip takes the hth row).
pub fn a1_rows(states: &Value, plrmode: &[BTreeMap<String, String>], present: &dyn Fn(&str) -> bool, notes: &mut Vec<String>) -> BTreeMap<String, (String, String)> {
    mode_rows(states, plrmode, ATTACK_MODE, present, notes)
}

/// The rows of plrmode `mode` (A1, TH) of every weapon family whose clip `present` accepts (a missing family clip
/// takes the hth row, HYPOTHESIS as for A1).
pub fn mode_rows(states: &Value, plrmode: &[BTreeMap<String, String>], mode: &str, present: &dyn Fn(&str) -> bool, notes: &mut Vec<String>) -> BTreeMap<String, (String, String)> {
    let mut rows = BTreeMap::new();
    let hth = crate::locomotion::family_clip(states, plrmode, mode, "hth").ok().filter(|(_, c, _)| present(c));
    for class in WeaponClass::ALL {
        let family = class.token();
        if mode == ATTACK_MODE && family == "hth" {
            if let Some((label, names)) = unarmed_a1(states, plrmode)
                && let Some(clip) = names.into_iter().find(|c| present(c))
            {
                rows.insert(family.to_owned(), (label, clip));
            } else {
                notes.push("attack hth A1 WITHHELD".into());
            }
            continue;
        }
        match crate::locomotion::family_clip(states, plrmode, mode, family) {
            Ok((label, clip, fallback)) if present(&clip) => {
                if fallback {
                    notes.push(format!("attack {family}: no {mode} clip of its own, hth {clip} (HYPOTHESIS)"));
                }
                rows.insert(family.to_string(), (label, clip));
            }
            other => match &hth {
                Some((label, clip, _)) => {
                    notes.push(format!("attack {family}: {mode} {other:?} not usable, hth {clip} (HYPOTHESIS)"));
                    rows.insert(family.to_string(), (label.clone(), clip.clone()));
                }
                None => notes.push(format!("attack {family}: {mode} WITHHELD ({other:?})")),
            },
        }
    }
    rows
}

/// The (state label, clip) of Attack for the weapon family `family` of the avatar.
pub fn avatar_clip(family: &str) -> Option<(String, String)> {
    AVATAR_A1.lock().ok().and_then(|g| g.get(family).cloned())
}

/// The (state label, clip) of plrmode `mode` (A1 or TH) for the weapon family `family` of the avatar.
pub fn avatar_mode_clip(mode: &str, family: &str) -> Option<(String, String)> {
    match mode {
        ATTACK_MODE => avatar_clip(family),
        THROW_MODE => AVATAR_TH.lock().ok().and_then(|g| g.get(family).cloned()),
        _ => None,
    }
}

/// The installed AnimData record name of a player mode: `<plrtype token><mode><FAMILY>` (`SOA1HTH`).
pub fn cof(token: &str, mode: &str, family: &str) -> String {
    format!("{}{}{}", token.to_ascii_uppercase(), mode.to_ascii_uppercase(), family.to_ascii_uppercase())
}

/// `lookup(mode, family)`, else `hth`, else the same pair per fallback mode: (value, fallback mode, hth taken).
fn with_fallbacks<T>(mode: &str, family: &str, fallbacks: &[&'static str], lookup: impl Fn(&str, &str) -> Result<T, String>) -> Result<(T, Option<&'static str>, bool), String> {
    let in_family = |m: &str| match lookup(m, family) {
        Ok(v) => Ok((v, false)),
        Err(e) if family != "hth" => lookup(m, "hth").map(|v| (v, true)).map_err(|h| format!("{e}; {h}")),
        Err(e) => Err(e),
    };
    match in_family(mode) {
        Ok((v, hth)) => Ok((v, None, hth)),
        Err(e) => fallbacks.iter().find_map(|&m| in_family(m).ok().map(|(v, hth)| (v, Some(m), hth))).ok_or(e),
    }
}

/// The source-line suffix of a [`with_fallbacks`] hit.
fn fallback_note(mode: &str, family: &str, fallback: Option<&str>, hth: bool) -> String {
    let mut note = fallback.map_or_else(String::new, |fb| format!(" (no {mode} record, fallback {fb}, HYPOTHESIS)"));
    if hth {
        note += &format!(" (no {family} record, HYPOTHESIS)");
    }
    note
}

/// Game frames of a non-run player mode at rate 100 (module note): `ceil(frames x 256 / speed)`.
pub fn mode_ticks(animdata: &[u8], token: &str, mode: &str, family: &str) -> Result<(u32, String), String> {
    let cof = cof(token, mode, family);
    let r = read_animdata(animdata, &cof)?;
    if r.speed == 0 || r.frames == 0 {
        return Err(format!("{cof}: {} frames at speed {}", r.frames, r.speed));
    }
    Ok(((r.frames * 256).div_ceil(r.speed), cof))
}

pub(crate) fn tsv(bytes: &[u8]) -> Vec<BTreeMap<String, String>> {
    let text = String::from_utf8_lossy(bytes);
    let mut lines = text.lines();
    let Some(head) = lines.next() else { return vec![] };
    let head: Vec<&str> = head.split('\t').collect();
    lines.map(|l| head.iter().zip(l.split('\t')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect()).collect()
}

/// AnimData speed of a sequence without its own `<token>SQ<family>` record (the server's default record).
pub const SEQUENCE_DEFAULT_SPEED: u32 = 256;
/// Subtracted from the attack rate of a `UseAttackRate` sequence.
pub const SEQUENCE_ATTACK_RATE_PENALTY: i32 = 30;

/// The AnimData record that sets a player sequence's speed, whatever its `seqtrans` draws.
pub fn sequence_cof(token: &str, family: &str) -> String {
    cof(token, "SQ", family)
}

/// A unit's animation rates, unclamped: the server subtracts the sequence penalty before clamping to 15..=175.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttackRates {
    /// attackrate (stat 68) + diminished IAS - weapon speed.
    pub attack: i32,
    /// `other_animrate` (stat 69), 100 when unmodified.
    pub other_anim: i32,
}

impl Default for AttackRates {
    fn default() -> Self {
        Self { attack: 100, other_anim: 100 }
    }
}

impl AttackRates {
    /// The attack mode rate percent.
    pub fn attack_pct(self) -> u32 {
        self.attack.clamp(15, 175).unsigned_abs()
    }
}

/// Non-cast sequence rate percent: `UseAttackRate` follows the attack rate - 30, else stat 69.
pub fn sequence_rate_pct(rates: AttackRates, use_attack_rate: bool) -> u32 {
    let rate = if use_attack_rate { rates.attack.saturating_sub(SEQUENCE_ATTACK_RATE_PENALTY) } else { rates.other_anim };
    rate.clamp(15, 175).unsigned_abs()
}

/// The installed inputs of the mode clock: AnimData, the plrtype tokens by classic class id (the playerclass order
/// without the "Expansion" row) and the skills.txt `anim` of every row.
#[derive(Clone, Debug, Default)]
pub struct ModeTables {
    pub animdata: std::sync::Arc<Vec<u8>>,
    pub tokens: Vec<String>,
    pub anim: BTreeMap<u32, String>,
    /// skills.txt `seqtrans` of every SQ (sequence) skill, and its `seqnum` when it is a number.
    pub seq: BTreeMap<u32, (String, Option<u8>)>,
    /// skills.txt `UseAttackRate` = 1.
    pub use_attack_rate: BTreeSet<u32>,
    /// skills.txt `seqinput` of every held channel (`repeat` = 1): the sequence row it waits on while held.
    pub seq_hold: BTreeMap<u32, u32>,
}

impl ModeTables {
    pub fn parse(animdata: Vec<u8>, plrtype: &[u8], skills: &[u8]) -> Self {
        let tokens = tsv(plrtype).into_iter().filter_map(|r| r.get("Token").filter(|t| t.len() == 2).cloned()).collect();
        let rows = tsv(skills);
        let anim = rows.iter().filter_map(|r| Some((r.get("*Id")?.parse().ok()?, r.get("anim").filter(|a| !a.is_empty())?.clone()))).collect();
        let seq = rows
            .iter()
            .filter(|r| r.get("anim").is_some_and(|a| a.trim() == "SQ"))
            .filter_map(|r| Some((r.get("*Id")?.parse().ok()?, (r.get("seqtrans")?.trim().to_owned(), r.get("seqnum").and_then(|n| n.trim().parse().ok())))))
            .collect();
        let id = |r: &BTreeMap<String, String>| r.get("*Id")?.parse::<u32>().ok();
        let set = |r: &BTreeMap<String, String>, column: &str| r.get(column).is_some_and(|v| v == "1");
        let use_attack_rate = rows.iter().filter(|r| set(r, "UseAttackRate")).filter_map(id).collect();
        let seq_hold = rows
            .iter()
            .filter(|r| set(r, "repeat"))
            .filter_map(|r| Some((id(r)?, r.get("seqinput")?.parse().ok().filter(|&row| row > 0)?)))
            .collect();
        Self { animdata: std::sync::Arc::new(animdata), tokens, anim, seq, use_attack_rate, seq_hold }
    }

    /// From the install (`<root>/.local/extracted`), through the same asset source the avatar load uses: the active
    /// game-file session (CASC) when the client has one, else the extracted folder. A plain file read missed the tables
    /// on the live client root (no extracted folder there; live check 2026-11-30).
    pub fn load(extracted: &std::path::Path) -> Result<Self, String> {
        use d2r_assets::source::AssetSource;
        let mut src = d2r_assets::source::ExtractedFolder::new(extracted.to_path_buf()).map_err(|e| e.to_string())?;
        let mut read = |rel: &str| src.read(rel).map(|b| b.bytes().to_vec()).map_err(|e| format!("{rel}: {e}"));
        Self::read(&mut read)
    }

    pub fn read(mut read: impl FnMut(&str) -> Result<Vec<u8>, String>) -> Result<Self, String> {
        let animdata = read(ANIMDATA)?;
        let (plrtype, skills) = (read(PLRTYPE_TXT)?, read(SKILLS_TXT)?);
        Ok(Self::parse(animdata, &plrtype, &skills))
    }

    /// Ordinary SC action and recovery timings from the classic animation record.
    /// Presentation uses the base rate while the character's FCR is unknown.
    pub fn spell_timing(&self, class: u8, skill: u32, family: &str, fcr: Option<u32>) -> Option<SpellTiming> {
        let token = self.tokens.get(usize::from(class))?;
        if self.anim.get(&skill).is_some_and(|mode| mode.as_str() == "SQ") {
            return self.cast_sequence_timing(token, skill, family, fcr);
        }
        let mode = self.anim.get(&skill).filter(|mode| mode.as_str() == "SC")?;
        let cof = cof(token, mode, family);
        let record = read_animdata(&self.animdata, &cof).ok()?;
        // D2MOO Units.cpp: effective FCR scales the Q8 step. The non-sequence
        // cycle end predicate tests whether the next step reaches the end.
        let fcr_value = u64::from(fcr.unwrap_or_default());
        let effective = (120 * fcr_value) / (120 + fcr_value);
        let rate = (100 + effective).min(175);
        let step = (u64::from(record.speed) * rate / 100).min(i16::MAX as u64) as u32;
        if step == 0 {
            return None;
        }
        // D2 `animdata.d2` SC action markers use tag 1 (attack/cast on Sorc/Necro/Barb/Druid/Sin),
        // tag 2 (missile on Paladin `PASC*` and Amazon `AMSC*`), or tag 4 (skill).
        let (action, _) = record.events.into_iter().find(|&(frame, tag)| matches!(tag, 1 | 2 | 4) && frame > 0 && frame < record.frames)?;
        let action_tick = action.checked_mul(256)?.div_ceil(step);
        let cycle_ticks = record.frames.checked_mul(256)?.div_ceil(step).checked_sub(1)?;
        if action_tick > cycle_ticks {
            return None;
        }
        let fcr = fcr.map_or_else(|| "FCR unknown, using base rate".into(), |fcr| format!("{fcr}% FCR"));
        Some(SpellTiming {
            action_ticks: action_tick,
            cycle_ticks,
            action_s: action_tick as f32 / CLASSIC_HZ,
            cycle_s: cycle_ticks as f32 / CLASSIC_HZ,
            source: format!("AnimData {cof} SC at {fcr}, rate {rate}%, step {step}"),
            hd_rate: Some(step as f32 / record.speed as f32),
        })
    }

    /// AnimData speed of `token`'s sequence in `family` ([`SEQUENCE_DEFAULT_SPEED`] without a record).
    pub fn sequence_speed(&self, token: &str, family: &str) -> u32 {
        read_animdata(&self.animdata, &sequence_cof(token, family)).map_or(SEQUENCE_DEFAULT_SPEED, |r| r.speed)
    }

    /// A sequence skill whose `seqtrans` is SC (Lightning 49, Chain Lightning 53: seqnum 12) runs its
    /// sequence points at the cast rate over its sequence speed ([`Self::sequence_speed`]).
    ///
    /// SOURCE (D2MOO, legacy code reconstruction of 1.14d, commit 2eef3a65): `SequenceTbls.cpp` lists the player
    /// sequence 12 with 19 points and its event at point 7 (pose map 0,1,3,4,5,7,8,9,9,9,9,10,9,9,9,10,11,12,13 of the
    /// SC frames); a sequence mode steps by the Q8 increment speed x cast rate / 100 and ends it when the counter reaches `points << 8`, so the cycle is
    /// `ceil(points x 256 / step)` game frames, without the `- 1` of an ordinary mode. This reproduces the public
    /// Lightning / Chain Lightning breakpoint table of the Sorceress (0:19, 7:18, 15:17, 23:16, 35:15, 52:14, 78:13,
    /// 117:12, 194:11; public documentation, Almar's Guides and Icy Veins). Other `seqtrans` values (Inferno,
    /// Arctic Blast: SQ) are held channels and stay untimed.
    fn cast_sequence_timing(&self, token: &str, skill: u32, family: &str, fcr: Option<u32>) -> Option<SpellTiming> {
        let (trans, seqnum) = self.seq.get(&skill)?;
        if trans != "SC" {
            return None;
        }
        let seqnum = (*seqnum)?;
        let (points, event) = cast_sequence_rows(seqnum)?;
        let speed = self.sequence_speed(token, family);
        let rate = u64::from(cast_rate_pct(fcr.unwrap_or_default()));
        let step = (u64::from(speed) * rate / 100).min(i16::MAX as u64) as u32;
        if step == 0 {
            return None;
        }
        let action_ticks = event.checked_mul(256)?.div_ceil(step);
        let cycle_ticks = points.checked_mul(256)?.div_ceil(step);
        if action_ticks == 0 || action_ticks >= cycle_ticks {
            return None;
        }
        let fcr = fcr.map_or_else(|| "FCR unknown, using base rate".into(), |fcr| format!("{fcr}% FCR"));
        Some(SpellTiming {
            action_ticks,
            cycle_ticks,
            action_s: action_ticks as f32 / CLASSIC_HZ,
            cycle_s: cycle_ticks as f32 / CLASSIC_HZ,
            source: format!("sequence {seqnum} ({points} points, event {event}) speed {speed} of {} at {fcr}, rate {rate}%, step {step}", sequence_cof(token, family)),
            hd_rate: Some(step as f32 / speed as f32),
        })
    }

    /// ord26 addendum: ordinary SC timing across ALL caster skills & weapon families; falls back to `hth`
    /// when the held weapon family has no dedicated `SC` AnimData row (matching `mode_s`).
    pub fn spell_timing_with_fallback(&self, class: u8, skill: u32, family: &str, fcr: Option<u32>) -> Option<SpellTiming> {
        self.spell_timing(class, skill, family, fcr)
            .or_else(|| (!family.eq_ignore_ascii_case("hth")).then(|| self.spell_timing(class, skill, "hth", fcr)).flatten())
    }

    /// The mode length of `skill` cast by classic class `class` with weapon family `family`: (seconds, source line).
    /// A missing record takes HTH, then [`crate::equip::fallback_modes`] (HYPOTHESIS, named in the line).
    pub fn mode_s(&self, class: u8, skill: u32, family: &str) -> Result<(f32, String), String> {
        let token = self.tokens.get(usize::from(class)).ok_or(format!("class {class}: no plrtype token"))?;
        let mut mode = self.anim.get(&skill).map(String::as_str).ok_or(format!("skill {skill}: no skills.txt anim"))?;
        // A sequence has no record of its own: its timed rows, else the record of its `seqtrans` mode.
        if mode.eq_ignore_ascii_case("SQ") {
            let timed = |f: &str| self.cast_sequence_timing(token, skill, f, None).or_else(|| self.sequence_timing(class, skill, f, AttackRates::default()));
            if let Some(t) = timed(family) {
                return Ok((t.cycle_s, t.source));
            }
            if family != "hth" && let Some(t) = timed("hth") {
                return Ok((t.cycle_s, format!("{} (no {family} sequence, HYPOTHESIS)", t.source)));
            }
            mode = self.sequence_record_mode(skill);
        }
        let fallbacks = crate::equip::fallback_modes(mode, self.use_attack_rate.contains(&skill));
        let ((ticks, cof), fallback, hth) = with_fallbacks(mode, family, fallbacks, |m, f| mode_ticks(&self.animdata, token, m, f))?;
        let s = ticks as f32 / CLASSIC_HZ;
        let note = fallback_note(mode, family, fallback, hth);
        Ok((s, format!("AnimData {cof}{note}: {ticks} game frames at rate 100 ({s:.3} s)")))
    }

    /// The record mode of an untimed sequence: its `seqtrans`, else A1 with `UseAttackRate`, else SC.
    fn sequence_record_mode(&self, skill: u32) -> &str {
        let trans = self.seq.get(&skill).map_or("", |(trans, _)| trans.as_str());
        crate::equip::sequence_action_mode(trans, self.use_attack_rate.contains(&skill))
    }

    /// Classic 25 Hz animation cycle length in game ticks for
    /// ANY skill (both `SC` spells scaled by FCR and `A1`/`A2`/`TH`/bow/skill animations scaled by IAS).
    pub fn action_cycle_ticks(
        &self,
        class: u8,
        skill: u32,
        family: &str,
        fcr: Option<u32>,
        ias: Option<i32>,
        exact_end_tick: bool,
    ) -> Option<u32> {
        if let Some(timing) = self
            .spell_timing(class, skill, family, fcr)
            .or_else(|| (family != "hth").then(|| self.spell_timing(class, skill, "hth", fcr)).flatten())
        {
            return Some(if exact_end_tick { timing.cycle_ticks + 1 } else { timing.cycle_ticks });
        }
        let token = self.tokens.get(usize::from(class))?;
        let mut mode = self.anim.get(&skill).map(String::as_str).unwrap_or("A1");
        let rates = {
            let ias_pos = ias.unwrap_or(0).max(0) as u64;
            let eias = (120 * ias_pos) / (120 + ias_pos);
            AttackRates { attack: 100 + eias as i32, other_anim: local_attack_rate().map_or(100, |r| r.other_anim) }
        };
        let ias_rate = u64::from(rates.attack_pct());
        if mode.eq_ignore_ascii_case("SQ") {
            let timed = |f: &str| self.sequence_timing(class, skill, f, rates);
            if let Some(t) = timed(family).or_else(|| (family != "hth").then(|| timed("hth")).flatten()) {
                return Some(if exact_end_tick { t.cycle_ticks + 1 } else { t.cycle_ticks });
            }
            mode = self.sequence_record_mode(skill);
        }
        let fallbacks = crate::equip::fallback_modes(mode, self.use_attack_rate.contains(&skill));
        let (record, fallback, _) = with_fallbacks(mode, family, fallbacks, |m, f| read_animdata(&self.animdata, &cof(token, m, f))).ok()?;
        let resolved_mode = fallback.unwrap_or(mode);
        let rate = if resolved_mode.eq_ignore_ascii_case("SC") {
            u64::from(cast_rate_pct(fcr.unwrap_or_default()))
        } else {
            ias_rate
        };
        let step = (u64::from(record.speed) * rate / 100).clamp(1, i16::MAX as u64) as u32;
        let ticks = record.frames.checked_mul(256)?.div_ceil(step).max(1);
        Some(if exact_end_tick { ticks } else { ticks.saturating_sub(1).max(1) })
    }
}

/// melee: Attack (skill 0) plays its HD A1 clip over the classic
/// attack mode length. On (default) unless `D2R_ATTACK_SCALE=0`; off leaves the clip unscaled (the restart fix,
/// `D2R_ATTACK_RESTART`, stays the fallback either way).
pub fn attack_scale_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_ATTACK_SCALE").map_or(true, |v| v.trim() != "0"))
}

/// melee: every attack-rate skill (A1, A2, TH, KK) takes the classic attack cycle, not only Attack.
/// On unless `D2R_ATTACK_SKILLS=0`.
pub fn attack_skills_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_ATTACK_SKILLS").map_or(true, |v| v.trim() != "0"))
}

/// The local hero's rates, noted by the client (`cast_sounds::hero_anim_context_for_class`).
static LOCAL_ATTACK_RATE: std::sync::RwLock<Option<AttackRates>> = std::sync::RwLock::new(None);

/// Client hook: the local hero's rates (None: unknown, nothing is scaled).
pub fn note_local_attack_rate(rates: Option<AttackRates>) {
    *LOCAL_ATTACK_RATE.write().unwrap_or_else(|p| p.into_inner()) = rates;
}

/// The noted local rates (None before the client knows them).
pub fn local_attack_rate() -> Option<AttackRates> {
    *LOCAL_ATTACK_RATE.read().unwrap_or_else(|p| p.into_inner())
}

/// The installed mode tables, shared with the other player path once the host loaded them
/// (`client::cast` publishes them; one `Arc`, never reloaded per unit).
static SHARED_MODES: std::sync::RwLock<Option<std::sync::Arc<ModeTables>>> = std::sync::RwLock::new(None);

/// Host hook: publish the loaded mode tables for other players' casts ([`other_timing`]).
pub fn share_mode_tables(tables: std::sync::Arc<ModeTables>) {
    *SHARED_MODES.write().unwrap_or_else(|p| p.into_inner()) = Some(tables);
}

/// The shared mode tables (None until the host loaded them).
pub fn shared_mode_tables() -> Option<std::sync::Arc<ModeTables>> {
    SHARED_MODES.read().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Another player's rates are applied (default) unless `D2R_OTHER_RATES=0` (the clip then plays
/// at its own rate, as before).
pub fn other_rates_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_OTHER_RATES").map_or(true, |v| v.trim() != "0"))
}

/// The classic timing of another player's cast of `skill` (class `class`, weapon family `family`) at
/// the unit's derived `rates`: the cast rate law for SC skills and SC sequences ([`ModeTables::spell_timing_with_fallback`]),
/// else the attack rate law for A1 / A2 / TH / KK skills and their sequences
/// ([`ModeTables::skill_attack_timing_at`]), under the same switches as the local hero
/// (`D2R_ATTACK_SCALE`, `D2R_ATTACK_SKILLS`). None: no timing (the clip plays at its own rate).
pub fn other_timing(tables: &ModeTables, class: u8, skill: u32, family: &str, rates: crate::world_frame::CastRates) -> Option<SpellTiming> {
    tables.spell_timing_with_fallback(class, skill, family, Some(rates.fcr)).or_else(|| {
        (attack_scale_on() && ((crate::skill_identity::retail(skill) && skill == ATTACK) || attack_skills_on()))
            .then(|| tables.skill_attack_timing_at(class, skill, family, rates.attack))
            .flatten()
    })
}

impl ModeTables {
    /// melee: the classic attack mode of Attack (skill 0, skills.txt `anim` A1) for class `class` holding weapon
    /// family `family` at attack rate `rate_pct` (already clamped 15..=175 by the caller's classic rate law).
    ///
    /// SOURCE (D2MOO `D2Common/src/Units/Units.cpp`, legacy code reconstruction): `UNITS_UpdateAttackAnimRateAndVelocity`
    /// sets the step to `rate x AnimData speed / 100`; the mode ends at `UNITS_IsAtEndOfFrameCycle` (the next step
    /// reaches `frames << 8`), so the cycle is `ceil(frames x 256 / step) - 1` game frames, as for SC
    /// ([`Self::spell_timing`]). The action tick is the first AnimData event (tag 1 attack, 2 missile, 4 skill).
    /// A family without its own `<token>A1<family>` record takes HTH; without that too: None, the clip stays unscaled.
    pub fn attack_timing(&self, class: u8, skill: u32, family: &str, rate_pct: u32) -> Option<SpellTiming> {
        if !crate::skill_identity::retail(skill) || skill != ATTACK {
            return None;
        }
        let mode = self.anim.get(&skill).map_or(ATTACK_MODE, String::as_str);
        if !matches!(mode, "A1" | "A2") {
            return None;
        }
        self.mode_timing(class, mode, family, rate_pct)
    }

    /// The classic cycle of a player attack-rate mode `mode` (A1, A2, TH, KK) of `family` at `rate_pct`: the law of
    /// [`Self::attack_timing`]. SOURCE (D2MOO `Units.cpp` `gaPlayerModesAnimModulators`, legacy code
    /// reconstruction of 1.14d): the player modes A1, A2, TH and KK use the attack rate
    /// (`UNITS_UpdateAttackAnimRateAndVelocity`).
    /// melee: the classic attack cycle of skill `skill` when its skills.txt
    /// `anim` uses the attack rate (A1, A2, TH, KK: D2MOO `gaPlayerModesAnimModulators` bCanUseAttackRate), for `class`
    /// holding the COF weapon class `family` at the noted local attack rate. None: scaling off, the rate unknown, a mode
    /// outside those four and S1..S4 with `UseAttackRate` (SC casts keep FCR, SQ their own rows), or no AnimData record.
    /// `D2R_ATTACK_SKILLS=0`: only Attack (skill 0) scales, as before.
    pub fn skill_attack_timing(&self, class: u8, skill: u32, family: &str) -> Option<SpellTiming> {
        if !attack_scale_on() || (!(crate::skill_identity::retail(skill) && skill == ATTACK) && !attack_skills_on()) {
            return None;
        }
        self.skill_attack_timing_at(class, skill, family, local_attack_rate()?)
    }

    /// [`Self::skill_attack_timing`] at given rates (no switch, no noted rate).
    pub fn skill_attack_timing_at(&self, class: u8, skill: u32, family: &str, rates: AttackRates) -> Option<SpellTiming> {
        let mode = if crate::skill_identity::retail(skill) && skill == ATTACK { ATTACK_MODE } else { self.anim.get(&skill)?.trim() };
        let use_attack_rate = self.use_attack_rate.contains(&skill);
        if mode == "SQ" {
            if let Some(t) = self
                .sequence_timing(class, skill, family, rates)
                .or_else(|| (family != "hth").then(|| self.sequence_timing(class, skill, "hth", rates)).flatten())
            {
                return Some(t);
            }
            if !use_attack_rate {
                return None;
            }
            let record_mode = self.sequence_record_mode(skill);
            if !matches!(record_mode, "A1" | "A2" | "TH" | "KK" | "S1" | "S2" | "S3" | "S4") {
                return None;
            }
            let fallbacks = crate::equip::fallback_modes(record_mode, true);
            return self.record_timing(class, record_mode, fallbacks, family, rates.attack_pct());
        }
        let attack_mode = matches!(mode, "A1" | "A2" | "TH" | "KK")
            || (matches!(mode, "S1" | "S2" | "S3" | "S4") && use_attack_rate);
        if !attack_mode {
            return None;
        }
        let fallbacks = crate::equip::fallback_modes(mode, use_attack_rate);
        self.record_timing(class, mode, fallbacks, family, rates.attack_pct())
    }

    pub fn mode_timing(&self, class: u8, mode: &str, family: &str, rate_pct: u32) -> Option<SpellTiming> {
        if !matches!(mode, "A1" | "A2" | "TH" | "KK") {
            return None;
        }
        let fallbacks = crate::equip::fallback_modes(mode, true);
        self.record_timing(class, mode, fallbacks, family, rate_pct)
    }

    /// The attack-rate law over the AnimData record of `mode`, resolved by [`with_fallbacks`].
    /// Returns `None` when the effective resolved fallback mode is `SC` (cast-rate, not attack-rate).
    fn record_timing(&self, class: u8, mode: &str, fallbacks: &[&'static str], family: &str, rate_pct: u32) -> Option<SpellTiming> {
        let token = self.tokens.get(usize::from(class))?;
        let lookup = |m: &str, f: &str| {
            let cof = cof(token, m, f);
            read_animdata(&self.animdata, &cof).map(|r| (r, cof))
        };
        let ((record, cof), fallback, hth) = with_fallbacks(mode, family, fallbacks, lookup).ok()?;
        if fallback.unwrap_or(mode).eq_ignore_ascii_case("SC") {
            return None;
        }
        let event = record.events.iter().find(|&&(frame, tag)| matches!(tag, 1 | 2 | 4) && frame > 0 && frame < record.frames).map(|&(frame, _)| frame);
        let note = fallback_note(mode, family, fallback, hth);
        rate_timing(record.frames, event, record.speed, rate_pct, format!("AnimData {cof}{note} {} frames speed {}", record.frames, record.speed))
    }
    /// Server-law sequence timing (Warlock weapon rows step A1 at the full rate); `D2R_SEQ_SKILLS=0` turns it off.
    pub fn sequence_timing(&self, class: u8, skill: u32, family: &str, rates: AttackRates) -> Option<SpellTiming> {
        if std::env::var("D2R_SEQ_SKILLS").is_ok_and(|v| v.trim() == "0") {
            return None;
        }
        let (trans, seqnum) = self.seq.get(&skill)?;
        if trans == "SC" {
            return None;
        }
        let seqnum = (*seqnum)?;
        let token = self.tokens.get(usize::from(class))?;
        if let Some((rows, event)) = weapon_sequence_rows(seqnum, family) {
            let cof = cof(token, ATTACK_MODE, family);
            let speed = read_animdata(&self.animdata, &cof).map_or(SEQUENCE_DEFAULT_SPEED, |r| r.speed);
            return rate_timing(rows, Some(event), speed, rates.attack_pct(), format!("weapon sequence {seqnum} {rows} rows, speed {speed} of {cof}"));
        }
        let (rows, event) = sequence_rows(seqnum, family)?;
        let speed = self.sequence_speed(token, family);
        let rate = sequence_rate_pct(rates, self.use_attack_rate.contains(&skill));
        rate_timing(rows, event, speed, rate, format!("sequence {seqnum} {rows} rows, speed {speed} of {}", sequence_cof(token, family)))
    }
}

/// (rows, action row) of the Warlock weapon sequences 24 (Cleave) and 25 (Mirrored Blades).
pub fn weapon_sequence_rows(seqnum: u8, family: &str) -> Option<(u32, u32)> {
    let f = family.to_ascii_lowercase();
    match seqnum {
        24 => Some(match f.as_str() {
            "1ht" | "1hs" => (16, 9),
            "2ht" => (20, 10),
            "2hs" => (18, 10),
            "stf" => (22, 10),
            _ => (19, 12),
        }),
        25 => Some(match f.as_str() {
            "1ht" | "1hs" | "1js" | "1jt" | "1ss" | "1st" => (16, 10),
            "2ht" => (21, 11),
            "2hs" => (19, 12),
            "bow" | "xbw" => (18, 11),
            "stf" => (17, 8),
            _ => (17, 12),
        }),
        _ => None,
    }
}

/// The classic attack-rate law: step = speed * rate / 100 (Q8), cycle = ceil(frames * 256 / step) - 1 ticks,
/// action = ceil(event * 256 / step) ticks.
fn rate_timing(frames: u32, event: Option<u32>, speed: u32, rate_pct: u32, what: String) -> Option<SpellTiming> {
    let rate = u64::from(rate_pct.clamp(15, 175));
    let step = (u64::from(speed) * rate / 100).min(i16::MAX as u64) as u32;
    if step == 0 || frames == 0 {
        return None;
    }
    let cycle_ticks = frames.checked_mul(256)?.div_ceil(step).checked_sub(1)?;
    let action_ticks = event.filter(|&e| e > 0 && e < frames).map_or(0, |e| (e * 256).div_ceil(step));
    if cycle_ticks == 0 || action_ticks >= cycle_ticks {
        return None;
    }
    Some(SpellTiming {
        action_ticks,
        cycle_ticks,
        action_s: action_ticks as f32 / CLASSIC_HZ,
        cycle_s: cycle_ticks as f32 / CLASSIC_HZ,
        source: format!("{what} at attack rate {rate}%"),
        hd_rate: None,
    })
}

/// (points, event point) of a cast-rate player sequence (`seqtrans` SC). SOURCE: D2MOO
/// `SequenceTbls.cpp` (legacy code reconstruction), sequence 12 (Lightning, Chain Lightning): 19 points, event at 7.
pub fn cast_sequence_rows(seqnum: u8) -> Option<(u32, u32)> {
    match seqnum {
        12 => Some((19, 7)),
        _ => None,
    }
}

/// Row count and first event row of a player sequence table for a COF weapon class (retail data read;
/// weapon index HTH 0, 1HT 1, 2HT 2, 1HS 3, 2HS 4, BOW 5, XBW 6, STF 7, HT1 12,
/// HT2 13). Only the attack-rate sequences outside movement are listed. A mixed dual class (1JS, 1ST) takes a row only
/// where every weapon index has the same table.
pub fn sequence_rows(seqnum: u8, family: &str) -> Option<(u32, Option<u32>)> {
    let f = family.to_ascii_lowercase();
    let index: Option<u8> = match f.as_str() {
        "hth" => Some(0),
        "1ht" | "1jt" => Some(1),
        "2ht" => Some(2),
        "1hs" | "1ss" => Some(3),
        "2hs" => Some(4),
        "bow" => Some(5),
        "xbw" => Some(6),
        "stf" => Some(7),
        "ht1" => Some(12),
        "ht2" => Some(13),
        _ => None,
    };
    match seqnum {
        // Double Swing, Frenzy: 17 rows on every weapon, events 4 and 9.
        11 => Some((17, Some(4))),
        // Double Throw: 12 rows on every weapon, events 5 and 9.
        15 => Some((12, Some(5))),
        // Dragon Flight: 23 rows on every weapon (Cast 0-9, then Kick), events 9 and 14.
        21 => Some((23, Some(9))),
        // Blade Fury: 19 rows on every weapon, event 12.
        23 => Some((19, Some(12))),
        // Jab: HTH 13, 1HT 21, 2HT 21 (event rows not on the page).
        1 => match index? {
            0 => Some((13, None)),
            1 | 2 => Some((21, None)),
            _ => None,
        },
        // Impale: HTH the Jab rows, 1HT 21 (event 13), 2HT 24 (event 15).
        8 => match index? {
            0 => Some((13, None)),
            1 => Some((21, Some(13))),
            2 => Some((24, Some(15))),
            _ => None,
        },
        // Claw strikes (Fists of Fire, Claws of Thunder, Blades of Ice, Dragon Claw): HTH and HT1 12 rows (event 6),
        // HT2 16 rows (events 6 and 10).
        16 => match index? {
            0 | 12 => Some((12, Some(6))),
            13 => Some((16, Some(6))),
            _ => None,
        },
        _ => None,
    }
}



/// The host's mode clock for a cast that no clip presents: the player stays busy for the classic mode length.
#[derive(Clone, Debug, Default)]
pub struct ModeClock {
    left_s: f32,
}

impl ModeClock {
    pub fn start(&mut self, seconds: f32) {
        self.left_s = self.left_s.max(seconds);
    }
    pub fn step(&mut self, dt: f32) {
        self.left_s = (self.left_s - dt.max(0.)).max(0.);
    }
    pub fn busy(&self) -> bool {
        self.left_s > 0.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(name: &str, frames: u32, speed: u32) -> Vec<u8> {
        let mut r = vec![0u8; 160];
        r[..name.len()].copy_from_slice(name.as_bytes());
        r[8..12].copy_from_slice(&frames.to_le_bytes());
        r[12..16].copy_from_slice(&speed.to_le_bytes());
        r
    }

    fn animdata(recs: &[(&str, u32, u32)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend((recs.len() as u32).to_le_bytes());
        for (n, f, s) in recs {
            out.extend(record(n, *f, *s));
        }
        for _ in 1..256 {
            out.extend(0u32.to_le_bytes());
        }
        out
    }

    const PLRTYPE: &str = "Name\tToken\nAmazon\tAM\nSorceress\tSO\nNecromancer\tNE\nPaladin\tPA\nBarbarian\tBA\nExpansion\t\nDruid\tDZ\nAssassin\tAI\n";
    const SKILLS: &str = "skill\t*Id\tanim\nAttack\t0\tA1\nKick\t1\tKK\nFire Bolt\t36\tSC\n";

    /// The mode clock of an unpresented Attack: AnimData frames x 256 / speed game frames; a family without its own
    /// record takes HTH; the class token follows the playerclass order without the "Expansion" row.
    #[test]
    fn a_sequence_record_mode_is_an_action_mode() {
        let t = ModeTables::parse(vec![], b"Token\n", b"*Id\tanim\tseqtrans\tUseAttackRate\n1\tSQ\tA1\t\n2\tSQ\tSQ\t1\n3\tSQ\tNU\t\n4\tSQ\txx\t1\n");
        assert_eq!([1, 2, 3, 4].map(|id| t.sequence_record_mode(id)), ["A1", "A1", "SC", "A1"]);
    }

    #[test]
    fn attack_mode_length_from_animdata() {
        let t = ModeTables::parse(animdata(&[("SOA1HTH", 16, 256), ("SOA11HS", 20, 256), ("AIA1HTH", 13, 208)]), PLRTYPE.as_bytes(), SKILLS.as_bytes());
        assert_eq!(t.tokens, ["AM", "SO", "NE", "PA", "BA", "DZ", "AI"]);
        assert_eq!(t.mode_s(1, 0, "hth").unwrap().0, 16.0 / 25.0);
        assert_eq!(t.mode_s(1, 0, "1hs").unwrap().0, 20.0 / 25.0);
        let (s, line) = t.mode_s(1, 0, "stf").unwrap();
        assert_eq!(s, 16.0 / 25.0);
        assert!(line.contains("no stf record"), "{line}");
        assert_eq!(t.mode_s(6, 0, "hth").unwrap().0, 16.0 / 25.0, "13 x 256 / 208 = 16 game frames (ceil)");
        assert_eq!(t.mode_s(1, 1, "hth").unwrap().0, 16.0 / 25.0, "no SOKKHTH or SOSCHTH record: A1");
        assert!(t.mode_s(1, 99, "hth").is_err());
    }


    #[test]
    fn ordinary_spell_timing_uses_action_and_recovery_breakpoints() {
        let mut binary = animdata(&[("SOSCHTH", 14, 256), ("SOA1HTH", 16, 256)]);
        binary[4 + 16 + 7] = 1;
        let tables = ModeTables::parse(binary, PLRTYPE.as_bytes(), SKILLS.as_bytes());
        for (fcr, action, cycle) in [(0, 7, 13), (63, 5, 9), (104, 5, 9), (105, 5, 8), (200, 4, 7)] {
            let timing = tables.spell_timing(1, 36, "hth", Some(fcr)).unwrap();
            assert_eq!((timing.action_s, timing.cycle_s), (action as f32 / 25.0, cycle as f32 / 25.0), "{fcr}% FCR");
            assert!(timing.source.contains("SOSCHTH"));
        }
        let unknown = tables.spell_timing(1, 36, "hth", None).unwrap();
        assert_eq!((unknown.action_s, unknown.cycle_s), (7.0 / 25.0, 13.0 / 25.0));
        assert!(unknown.source.contains("FCR unknown"));
        assert!(tables.spell_timing(1, 36, "stf", Some(105)).is_none());
        assert!(tables.spell_timing(1, 0, "hth", Some(105)).is_none());
        assert!(tables.spell_timing(1, 99, "hth", Some(105)).is_none());
        // Sorceress (14/256, tag 1) and Paladin (16/256, tag 2).
        let skills_tp = "skill\t*Id\tanim\nFire Bolt\t36\tSC\nTeleport\t54\tSC\n";
        let mut tp_bin = animdata(&[("SOSC1HS", 14, 256), ("PASCHTH", 16, 256)]);
        tp_bin[4 + 16 + 7] = 1; // SOSC1HS action frame 7, tag 1
        tp_bin[4 + 160 + 16 + 9] = 2; // PASCHTH action frame 9, tag 2
        let tp_tables = ModeTables::parse(tp_bin, PLRTYPE.as_bytes(), skills_tp.as_bytes());
        for (fcr, action, cycle) in [(0, 7, 13), (63, 5, 9), (105, 5, 8), (115, 5, 8), (200, 4, 7)] {
            let t = tp_tables.spell_timing(1, 54, "1hs", Some(fcr)).unwrap();
            assert_eq!((t.action_ticks, t.cycle_ticks), (action, cycle), "SO Teleport {fcr}% FCR");
        }
        for (fcr, action, cycle) in [(0, 9, 15), (75, 7, 10), (125, 6, 9)] {
            let t = tp_tables.spell_timing(3, 54, "hth", Some(fcr)).unwrap();
            assert_eq!((t.action_ticks, t.cycle_ticks), (action, cycle), "PA Teleport {fcr}% FCR");
        }
        // ord26 addendum: 10% FCR = 12 frames (480 ms) matching the 60 fps Ice Blast retail recording,
        // and fallback resolves missing weapon families (e.g. stf/1hs) to HTH.
        let t10 = tables.spell_timing_with_fallback(1, 36, "stf", Some(10)).unwrap();
        assert_eq!((t10.action_ticks, t10.cycle_ticks), (7, 12), "10% FCR Sorceress SC = 12 frames (480 ms)");
        let t105 = tables.spell_timing_with_fallback(1, 36, "1hs", Some(105)).unwrap();
        assert_eq!((t105.action_ticks, t105.cycle_ticks), (5, 8), "105% FCR Sorceress SC = 8 frames (320 ms)");
    }

    #[test]
    fn systemic_caster_sc_timing_across_classes() {
        let mut binary = animdata(&[
            ("SOSCHTH", 14, 256), // Sorceress: 13/12/9/8/7 frames (0/9/63/105/200 FCR)
            ("NESCHTH", 16, 256), // Necromancer: 15/14/10/9 frames (0/9/75/125 FCR)
            ("PASCHTH", 16, 256), // Paladin: 15/14/10/9 frames (0/9/75/125 FCR)
            ("DZSCHTH", 15, 208), // Druid: 18/11 frames (0/99 FCR)
        ]);
        // Set action flag (tag 1) at frame 7 on all 4 records.
        for i in 0..4 {
            binary[4 + i * 160 + 16 + 7] = 1;
        }
        let skills = "skill\t*Id\tanim\nIce Blast\t45\tSC\nGlacial Spike\t55\tSC\nBone Spear\t84\tSC\nBlessed Hammer\t112\tSC\nTornado\t245\tSC\n";
        let tables = ModeTables::parse(binary, PLRTYPE.as_bytes(), skills.as_bytes());
        // Sorceress Ice Blast (45) & Glacial Spike (55) at 10% FCR -> 12 frames (480 ms); 105% FCR -> 8 frames (320 ms)
        assert_eq!(tables.spell_timing_with_fallback(1, 45, "1hs", Some(10)).unwrap().cycle_ticks, 12);
        assert_eq!(tables.spell_timing_with_fallback(1, 45, "1hs", Some(105)).unwrap().cycle_ticks, 8);
        assert_eq!(tables.spell_timing_with_fallback(1, 55, "stf", Some(105)).unwrap().cycle_ticks, 8);
        // Necromancer Bone Spear (84) at 125% FCR -> 9 frames (360 ms)
        assert_eq!(tables.spell_timing_with_fallback(2, 84, "1hs", Some(125)).unwrap().cycle_ticks, 9);
        // Paladin Blessed Hammer (112) at 125% FCR -> 9 frames (360 ms)
        assert_eq!(tables.spell_timing_with_fallback(3, 112, "1hs", Some(125)).unwrap().cycle_ticks, 9);
        // Druid Tornado (245) at 99% FCR -> 11 frames (440 ms)
        assert_eq!(tables.spell_timing_with_fallback(5, 245, "1hs", Some(99)).unwrap().cycle_ticks, 11);
    }

    /// (retail Ice Blast at 10% FCR):
    /// - Sorceress Ice Blast (45) and Glacial Spike (55) @ 10% FCR take exact 12 ticks (480 ms) when
    ///   `exact_end_tick = false`, matching the 60 FPS retail recording (0.50 s -> 0.98 s -> 1.46 s -> 1.94 s).
    /// - `action_cycle_ticks` falls back to `"hth"` when a class/weapon family lacks a dedicated SC record.
    #[test]
    fn all_caster_fcr_cadence_matches_retail_ice_blast_and_fallbacks() {
        let skills = "skill\t*Id\tanim\nIce Blast\t45\tSC\nGlacial Spike\t55\tSC\nBlessed Hammer\t112\tSC\n";
        let mut bin = animdata(&[("SOSCHTH", 14, 256), ("PASCHTH", 16, 256)]);
        bin[4 + 16 + 7] = 1; // SOSCHTH action frame 7, tag 1
        bin[4 + 160 + 16 + 9] = 2; // PASCHTH action frame 9, tag 2
        let tables = ModeTables::parse(bin, PLRTYPE.as_bytes(), skills.as_bytes());

        // Retail Ice Blast: Sorceress @ 10% FCR -> 12 ticks = 480 ms (NOT 13 ticks = 520 ms!).
        assert_eq!(tables.action_cycle_ticks(1, 45, "hth", Some(10), None, false), Some(12));
        assert_eq!(tables.action_cycle_ticks(1, 55, "stf", Some(10), None, false), Some(12), "stf falls back to hth");
        for (fcr, expected_ticks) in [(0, 13), (9, 12), (10, 12), (20, 11), (37, 10), (63, 9), (105, 8), (200, 7)] {
            assert_eq!(
                tables.action_cycle_ticks(1, 45, "1hs", Some(fcr), None, false),
                Some(expected_ticks),
                "SO Ice Blast {fcr}% FCR (1hs->hth fallback)"
            );
        }
        // Paladin Blessed Hammer @ 75% / 125% FCR via 1hs -> hth fallback.
        assert_eq!(tables.action_cycle_ticks(3, 112, "1hs", Some(0), None, false), Some(15));
        assert_eq!(tables.action_cycle_ticks(3, 112, "1hs", Some(75), None, false), Some(10));
        assert_eq!(tables.action_cycle_ticks(3, 112, "1hs", Some(125), None, false), Some(9));
    }

    /// ord28 Priority 3: real-CASC cross-class FCR `AnimData` SC cadence verification across ALL 7 hero classes
    /// (Amazon, Sorceress, Necromancer, Paladin, Barbarian, Druid, Assassin) from installed `animdata.d2`,
    /// `plrtype.txt`, and `skills.txt`.
    #[test]
    #[ignore = "requires installed D2R game files"]
    fn installed_cross_class_fcr_sc_cadence() {
        let game = d2r_assets::gamefiles::require();
        let tables = ModeTables::read(|p| game.read(p).map_err(|e| e.to_string())).expect("ModeTables");
        // (class, name, skill_id, family, [(fcr, expected_cycle_ticks)])
        let cases: &[(u8, &str, u32, &str, &[(u32, u32)])] = &[
            (0, "Amazon Inner Sight", 8, "bow", &[(0, 19), (7, 18), (68, 13), (99, 12), (152, 11)]),
            (1, "Sorceress Ice Blast", 45, "1hs", &[(0, 13), (10, 12), (63, 9), (105, 8), (200, 7)]),
            (1, "Sorceress Fire Ball", 47, "stf", &[(0, 13), (10, 12), (63, 9), (105, 8), (200, 7)]),
            (1, "Sorceress Teleport", 54, "1hs", &[(0, 13), (63, 9), (105, 8), (200, 7)]),
            (2, "Necromancer Bone Spear", 84, "1hs", &[(0, 15), (9, 14), (75, 10), (125, 9)]),
            (3, "Paladin Holy Bolt", 101, "1hs", &[(0, 15), (9, 14), (75, 10), (125, 9)]),
            (3, "Paladin Blessed Hammer", 112, "1hs", &[(0, 15), (9, 14), (75, 10), (125, 9)]),
            (4, "Barbarian War Cry", 154, "1hs", &[(0, 13), (10, 12), (63, 9), (105, 8), (200, 7)]),
            (5, "Druid Tornado", 245, "1hs", &[(0, 18), (99, 11), (163, 10)]),
            (6, "Assassin Mind Blast", 273, "1hs", &[(0, 16), (65, 11), (102, 10), (174, 9)]),
        ];
        for &(class, label, skill, family, bps) in cases {
            for &(fcr, expected) in bps {
                let t = tables.spell_timing_with_fallback(class, skill, family, Some(fcr))
                    .unwrap_or_else(|| panic!("{label} (class {class}, skill {skill}, family {family}) at {fcr}% FCR returned None"));
                assert_eq!(t.cycle_ticks, expected, "{label} at {fcr}% FCR ({})", t.source);
                assert!(t.action_ticks > 0 && t.action_ticks < t.cycle_ticks, "{label} action={} cycle={}", t.action_ticks, t.cycle_ticks);
            }
        }
    }

    /// Expand a public breakpoint table (FCR, cycle frames) into every breakpoint and the value one below it.
    fn breakpoint_cases(table: &[(u32, u32)]) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        for (k, &(fcr, frames)) in table.iter().enumerate() {
            out.push((fcr, frames));
            if k > 0 {
                out.push((fcr - 1, table[k - 1].1));
            }
        }
        out.push((table.last().unwrap().0 + 100, table.last().unwrap().1));
        out
    }

    /// Public 1.14d / D2R faster cast rate breakpoint tables (public documentation: Almar's Guides "Faster Cast Rate",
    /// Icy Veins "Diablo 2 Resurrected Breakpoints"; frames at 25 game frames per second).
    pub(crate) const PUBLIC_FCR: &[(u8, &str, &[(u32, u32)])] = &[
        (0, "Amazon", &[(0, 19), (7, 18), (14, 17), (22, 16), (32, 15), (48, 14), (68, 13), (99, 12), (152, 11)]),
        (1, "Sorceress", &[(0, 13), (9, 12), (20, 11), (37, 10), (63, 9), (105, 8), (200, 7)]),
        (2, "Necromancer", &[(0, 15), (9, 14), (18, 13), (30, 12), (48, 11), (75, 10), (125, 9)]),
        (3, "Paladin", &[(0, 15), (9, 14), (18, 13), (30, 12), (48, 11), (75, 10), (125, 9)]),
        (4, "Barbarian", &[(0, 13), (9, 12), (20, 11), (37, 10), (63, 9), (105, 8), (200, 7)]),
        (5, "Druid", &[(0, 18), (4, 17), (10, 16), (19, 15), (30, 14), (46, 13), (68, 12), (99, 11), (163, 10)]),
        (6, "Assassin", &[(0, 16), (8, 15), (16, 14), (27, 13), (42, 12), (65, 11), (102, 10), (174, 9)]),
    ];
    /// Public Sorceress Lightning / Chain Lightning table (same sources).
    pub(crate) const PUBLIC_LIGHTNING: &[(u32, u32)] = &[(0, 19), (7, 18), (15, 17), (23, 16), (35, 15), (52, 14), (78, 13), (117, 12), (194, 11)];

    /// Lightning and Chain Lightning (SQ, seqtrans SC, seqnum 12) run 19 sequence points at the SC
    /// speed with the event at point 7 and no `- 1`; the HD rate is the live step over the base speed.
    #[test]
    fn lightning_sequence_follows_the_public_table() {
        let mut bin = animdata(&[("SOSCHTH", 14, 256), ("SOSC1HS", 14, 256)]);
        bin[4 + 16 + 7] = 1;
        bin[4 + 160 + 16 + 7] = 1;
        let skills = "skill\t*Id\tanim\tseqtrans\tseqnum\nTeleport\t54\tSC\t\t\nLightning\t49\tSQ\tSC\t12\nChain Lightning\t53\tSQ\tSC\t12\nInferno\t41\tSQ\tSQ\t6\n";
        let tables = ModeTables::parse(bin, PLRTYPE.as_bytes(), skills.as_bytes());
        for skill in [49, 53] {
            for (fcr, frames) in breakpoint_cases(PUBLIC_LIGHTNING) {
                let t = tables.spell_timing_with_fallback(1, skill, "1hs", Some(fcr)).unwrap();
                assert_eq!(t.cycle_ticks, frames, "skill {skill} at {fcr}% FCR ({})", t.source);
                let step = 256 * cast_rate_pct(fcr) / 100;
                assert_eq!(t.action_ticks, (7 * 256u32).div_ceil(step), "skill {skill} action at {fcr}% FCR");
                assert_eq!(t.hd_rate, Some(step as f32 / 256.0));
                assert!(t.source.contains("sequence 12"), "{}", t.source);
            }
        }
        // 0 FCR: action 7 ticks (0.280 s), cycle 19 (0.760 s); 70 FCR (a Spirit + HotO build): action 5, cycle 14.
        let t = tables.spell_timing(1, 53, "hth", Some(0)).unwrap();
        assert_eq!((t.action_ticks, t.cycle_ticks), (7, 19));
        let t = tables.spell_timing(1, 53, "hth", Some(70)).unwrap();
        assert_eq!((t.action_ticks, t.cycle_ticks), (5, 14));
        assert!(tables.spell_timing(1, 41, "hth", Some(70)).is_none(), "Inferno is a held SQ channel: untimed");
        // An SC spell keeps the ordinary law and carries its forwarded rate.
        for (fcr, frames) in breakpoint_cases(PUBLIC_FCR[1].2) {
            let t = tables.spell_timing(1, 54, "1hs", Some(fcr)).unwrap();
            assert_eq!(t.cycle_ticks, frames, "Teleport at {fcr}% FCR");
            assert_eq!(t.hd_rate, Some((256 * cast_rate_pct(fcr) / 100) as f32 / 256.0));
        }
        // Attack-rate timings carry no forwarded rate (the release-mapped pose stays theirs).
        let a = rate_timing(16, Some(8), 256, 120, "test".into()).unwrap();
        assert_eq!(a.hd_rate, None);
    }

    /// Every class's public FCR table, each breakpoint and one below it, from the installed AnimData,
    /// plus the Lightning / Chain Lightning table. Prints the installed SC records (frames, speed, action frame).
    #[test]
    #[ignore = "requires installed D2R game files"]
    fn installed_public_fcr_breakpoints_every_class() {
        let game = d2r_assets::gamefiles::require();
        let tables = ModeTables::read(|p| game.read(p).map_err(|e| e.to_string())).expect("ModeTables");
        // One SC skill per class (skills.txt `anim` SC).
        let skill_of = [8u32, 54, 66, 101, 138, 225, 273];
        let mut failures = Vec::new();
        for &(class, label, table) in PUBLIC_FCR {
            let skill = skill_of[usize::from(class)];
            assert_eq!(tables.anim.get(&skill).map(String::as_str), Some("SC"), "{label} skill {skill}");
            let token = &tables.tokens[usize::from(class)];
            let rec = read_animdata(&tables.animdata, &cof(token, "SC", "hth")).expect("SC hth record");
            println!("cast-rate installed {}SCHTH: {} frames, speed {}, events {:?}", token, rec.frames, rec.speed, rec.events);
            for (fcr, frames) in breakpoint_cases(table) {
                let t = tables.spell_timing(class, skill, "hth", Some(fcr)).expect("timing");
                if t.cycle_ticks != frames {
                    failures.push(format!("{label} {fcr}% FCR: {} frames, public {frames} ({})", t.cycle_ticks, t.source));
                }
                assert!(t.action_ticks > 0 && t.action_ticks < t.cycle_ticks, "{label} {fcr}: {t:?}");
            }
        }
        for skill in [49u32, 53] {
            assert_eq!(tables.seq.get(&skill), Some(&("SC".to_string(), Some(12))), "installed skills.txt seqtrans/seqnum of {skill}");
            for (fcr, frames) in breakpoint_cases(PUBLIC_LIGHTNING) {
                for family in ["hth", "1hs", "stf"] {
                    let t = tables.spell_timing_with_fallback(1, skill, family, Some(fcr)).expect("sequence timing");
                    if t.cycle_ticks != frames {
                        failures.push(format!("skill {skill} {family} {fcr}% FCR: {} frames, public {frames} ({})", t.cycle_ticks, t.source));
                    }
                }
            }
        }
        for family in ["hth", "1hs", "1ht", "stf", "2hs", "bow"] {
            if let Some(t) = tables.spell_timing(1, 54, family, Some(0)) {
                println!("cast-rate installed Sorceress Teleport {family} at 0 FCR: {t:?}");
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// Another player's cast or attack takes the local hero's laws at the unit's derived rates: an SC
    /// skill and an SC sequence the cast rate law at the unit's FCR (every public class table), an attack-rate skill
    /// the attack rate law at its attack rate percent, and a faster rate never lengthens the cycle.
    #[test]
    #[ignore = "requires installed D2R game files"]
    fn installed_other_player_timing_follows_rates() {
        use crate::world_frame::CastRates;
        let game = d2r_assets::gamefiles::require();
        let tables = ModeTables::read(|p| game.read(p).map_err(|e| e.to_string())).expect("ModeTables");
        let skill_of = [8u32, 54, 66, 101, 138, 225, 273];
        let mut failures = Vec::new();
        for &(class, label, table) in PUBLIC_FCR {
            let skill = skill_of[usize::from(class)];
            for (fcr, frames) in breakpoint_cases(table) {
                let rates = CastRates { fcr, attack: at(100) };
                let t = other_timing(&tables, class, skill, "hth", rates).expect("cast timing");
                if t.cycle_ticks != frames || t.hd_rate.is_none() {
                    failures.push(format!("{label} {fcr}% FCR: {} frames, public {frames} ({})", t.cycle_ticks, t.source));
                }
            }
        }
        for (fcr, frames) in breakpoint_cases(PUBLIC_LIGHTNING) {
            let t = other_timing(&tables, 1, 53, "1hs", CastRates { fcr, attack: at(100) }).expect("Chain Lightning");
            if t.cycle_ticks != frames {
                failures.push(format!("Chain Lightning {fcr}% FCR: {} frames, public {frames}", t.cycle_ticks));
            }
        }
        // Attack (0) and the A1 skills Sacrifice (96) and Zeal (106) of a sword Paladin at rising attack rates.
        for skill in [ATTACK, 96, 106] {
            let mut last = u32::MAX;
            for rate in [15, 60, 100, 120, 150, 175] {
                let rates = CastRates { fcr: 200, attack: at(rate) };
                let t = other_timing(&tables, 3, skill, "1hs", rates).expect("attack timing");
                let local = tables.skill_attack_timing_at(3, skill, "1hs", at(rate)).expect("local law");
                if (t.action_ticks, t.cycle_ticks, &t.source) != (local.action_ticks, local.cycle_ticks, &local.source) || t.hd_rate.is_some() {
                    failures.push(format!("skill {skill} at {rate}%: {t:?} differs from the local law {local:?}"));
                }
                assert!(t.cycle_ticks <= last, "skill {skill} at {rate}%: cycle {} after {last}", t.cycle_ticks);
                last = t.cycle_ticks;
            }
        }
        // A family without its own SC record falls back to hth, as for the local hero.
        let bow = other_timing(&tables, 0, 8, "bow", CastRates { fcr: 0, attack: at(100) }).map(|t| (t.cycle_ticks, t.source));
        assert_eq!(bow, tables.spell_timing_with_fallback(0, 8, "bow", Some(0)).map(|t| (t.cycle_ticks, t.source)));
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn the_mode_clock_holds_for_its_length() {
        let mut c = ModeClock::default();
        assert!(!c.busy());
        c.start(0.64);
        let mut frames = 0;
        while c.busy() {
            c.step(0.01);
            frames += 1;
        }
        assert!((63..=65).contains(&frames), "{frames}");
    }

    /// A1 of every family: its own clip, else the hth clip (a note); no hth clip either: withheld.
    #[test]
    fn a1_clips_of_every_family() {
        let plrmode: Vec<BTreeMap<String, String>> = ["DT", "NU", "WL", "GH", "A1"].iter().map(|c| BTreeMap::from([("Code".to_string(), c.to_string())])).collect();
        let states = serde_json::json!({"states": [
            {"_name": "Attack1", "modeId": 4, "skillIndex": -1, "stepIndex": 0, "animationBindings": {"hth": ["hth_attack1"], "1hs": ["1hs_attack1"], "bow": ["bow_attack1"]}}
        ]});
        let mut notes = Vec::new();
        let rows = a1_rows(&states, &plrmode, &|c: &str| c != "bow_attack1", &mut notes);
        assert_eq!(rows["hth"].1, "hth_attack1");
        assert_eq!(rows["1hs"], ("Attack1".to_string(), "1hs_attack1".to_string()));
        assert_eq!(rows["stf"].1, "hth_attack1");
        assert_eq!(rows["bow"].1, "hth_attack1", "not in the bundle: hth");
        assert_eq!(rows.len(), 8);
        assert!(notes.iter().any(|n| n.contains("bow")), "{notes:?}");
    }

    /// melee: the classic attack cycle law (step = rate x speed / 100, cycle = ceil(frames x 256 / step) - 1,
    /// action = ceil(event frame x 256 / step)); no record of the family: None; only Attack.
    #[test]
    fn attack_timing_follows_the_classic_rate_law() {
        let mut bin = animdata(&[("SOA1STF", 20, 256), ("BAA1HTH", 16, 208)]);
        bin[4 + 16 + 11] = 1; // SOA1STF attack event at frame 11
        bin[4 + 160 + 16 + 8] = 1; // BAA1HTH attack event at frame 8
        let tables = ModeTables::parse(bin, PLRTYPE.as_bytes(), SKILLS.as_bytes());
        // rate 100: 20 x 256 / 256 = 20 -> 19 ticks (0.76 s), action 11.
        let t = tables.attack_timing(1, 0, "stf", 100).unwrap();
        assert_eq!((t.action_ticks, t.cycle_ticks), (11, 19));
        assert!((t.cycle_s - 0.76).abs() < 1e-6);
        // rate 110 (weapon speed -10): step 281 -> ceil(5120 / 281) = 19 -> 18 ticks; action ceil(2816 / 281) = 11.
        let t = tables.attack_timing(1, 0, "stf", 110).unwrap();
        assert_eq!((t.action_ticks, t.cycle_ticks), (11, 18));
        // rate 175 (cap): step 448 -> ceil(5120 / 448) = 12 -> 11 ticks; the caller's rate is clamped too.
        assert_eq!(tables.attack_timing(1, 0, "stf", 175).unwrap().cycle_ticks, 11);
        assert_eq!(tables.attack_timing(1, 0, "stf", 400).unwrap().cycle_ticks, 11);
        // Barbarian speed 208 at rate 100: step 208 -> ceil(4096 / 208) = 20 -> 19 ticks.
        assert_eq!(tables.attack_timing(4, 0, "hth", 100).unwrap().cycle_ticks, 19);
        assert!(tables.attack_timing(1, 0, "1hs", 100).is_none(), "no SOA1 1HS record: unscaled");
        assert!(tables.attack_timing(1, 36, "stf", 100).is_none(), "only Attack");
    }

    /// melee: every attack-rate skill (A1, A2, TH, KK) follows the same law under its own mode;
    /// SC casts and modes without a record stay unscaled.
    #[test]
    fn skill_attack_timing_follows_the_skill_mode() {
        const ROWS: &str = "skill	*Id	anim
Attack	0	A1
Kick	1	KK
Throw	2	TH
Fire Bolt	36	SC
Bash	126	A1
Double Swing	133	SQ
";
        let mut bin = animdata(&[("BAA12HS", 18, 256), ("BAKK1HS", 12, 256), ("SOTH1HT", 20, 256)]);
        bin[4 + 16 + 8] = 1; // BAA12HS attack event at frame 8
        bin[4 + 160 + 16 + 6] = 1; // BAKK1HS attack event at frame 6
        bin[4 + 320 + 16 + 10] = 1; // SOTH1HT attack event at frame 10
        let t = ModeTables::parse(bin, PLRTYPE.as_bytes(), ROWS.as_bytes());
        // Bash (A1) with a two-handed sword at rate 100: 18 frames -> 17 ticks, action 8; the same as Attack.
        let bash = t.skill_attack_timing_at(4, 126, "2hs", at(100)).unwrap();
        assert_eq!((bash.action_ticks, bash.cycle_ticks), (8, 17));
        assert_eq!(t.skill_attack_timing_at(4, 0, "2hs", at(100)).unwrap().cycle_ticks, 17);
        // Kick (KK) at rate 150: step 384 -> ceil(3072 / 384) = 8 -> 7 ticks, action ceil(1536 / 384) = 4.
        let kick = t.skill_attack_timing_at(4, 1, "1hs", at(150)).unwrap();
        assert_eq!((kick.action_ticks, kick.cycle_ticks), (4, 7));
        // Throw (TH) of the Sorceress with a potion (1ht): 20 frames -> 19 ticks, action 10.
        let throw = t.skill_attack_timing_at(1, 2, "1ht", at(100)).unwrap();
        assert_eq!((throw.action_ticks, throw.cycle_ticks), (10, 19));
        assert!(t.skill_attack_timing_at(1, 36, "1ht", at(100)).is_none(), "SC keeps the FCR law");
        assert!(t.skill_attack_timing_at(4, 133, "2hs", at(100)).is_none(), "SQ without seqtrans / seqnum columns: not timed");
        assert!(t.skill_attack_timing_at(4, 126, "bow", at(100)).is_none(), "no BAA1BOW record: unscaled");
    }

    /// SQ: rows at the `SQ` record speed; only `UseAttackRate` follows the attack rate, at rate - 30.
    #[test]
    fn sequence_skills_run_their_rows_at_the_sequence_speed() {
        const ROWS: &str = "skill	*Id	anim	seqtrans	seqnum	UseAttackRate
Inferno	41	SQ	SC	6
Frenzy	147	SQ	A1	11	1
Whirlwind	151	SQ	A1	10
Double Throw	140	SQ	TH	15
Fists of Fire	259	SQ	A1	16
Jab	10	SQ	A1	1
";
        let t = ModeTables::parse(animdata(&[("BAA11SS", 14, 384), ("AMSQ2HT", 18, 208)]), PLRTYPE.as_bytes(), ROWS.as_bytes());
        assert_eq!(t.seq.get(&147), Some(&("A1".to_owned(), Some(11))));
        // Frenzy with two swords at attack rate 130: 17 rows -> 16 ticks, action on row 4.
        let f = t.skill_attack_timing_at(4, 147, "1ss", at(130)).unwrap();
        assert_eq!((f.action_ticks, f.cycle_ticks), (4, 16));
        assert!(f.source.contains("sequence 11 17 rows"), "{}", f.source);
        // At 180: step 384 -> ceil(4352 / 384) = 12 -> 11 ticks, action ceil(1024 / 384) = 3.
        let fast = t.skill_attack_timing_at(4, 147, "1ss", at(180)).unwrap();
        assert_eq!((fast.action_ticks, fast.cycle_ticks), (3, 11));
        // Jab with a spear (its SQ record speed 208, no UseAttackRate): 21 rows, step 208 -> ceil(5376 / 208) = 26 -> 25 ticks, no event row.
        let jab = t.skill_attack_timing_at(0, 10, "2ht", at(150)).unwrap();
        assert_eq!((jab.action_ticks, jab.cycle_ticks), (0, 25));
        assert!(t.sequence_timing(0, 10, "bow", at(100)).is_none(), "Jab has no bow table");
        assert!(t.skill_attack_timing_at(1, 41, "stf", at(100)).is_none(), "Inferno: seqtrans SC keeps the cast law");
        assert!(t.skill_attack_timing_at(4, 151, "1ss", at(100)).is_none(), "Whirlwind: movement-driven");
        assert_eq!(sequence_rows(16, "ht2"), Some((16, Some(6))));
        assert_eq!(sequence_rows(16, "1hs"), None);
        assert_eq!(sequence_rows(15, "1js"), Some((12, Some(5))), "uniform table: any weapon");
        // Double Throw without an SQ record: the default speed 256, 12 rows -> 11 ticks.
        assert_eq!(t.skill_attack_timing_at(4, 140, "1jt", at(100)).map(|x| (x.action_ticks, x.cycle_ticks)), Some((5, 11)));
    }

    /// Claw sequence 16 ends after the server's strikes and, at the exact end tick, with the server's swing.
    #[test]
    fn claw_sequence_does_not_repeat_before_the_server_strikes() {
        let skills = "skill\t*Id\tanim\tseqtrans\tseqnum\tUseAttackRate\nClawSequence\t259\tSQ\tA1\t16\t1\n";
        let t = ModeTables::parse(animdata(&[("AIA1HT1", 13, 384), ("AIA1HT2", 13, 384)]), PLRTYPE.as_bytes(), skills.as_bytes());
        // (attack rate, family, server first strike, last strike, swing end)
        let server = [
            (70, "ht1", 16, 16, 31), (100, "ht1", 9, 9, 18), (130, "ht1", 6, 6, 12), (175, "ht1", 5, 5, 9),
            (70, "ht2", 16, 26, 41), (100, "ht2", 9, 15, 23), (130, "ht2", 6, 10, 16), (175, "ht2", 5, 7, 12),
        ];
        let got: Vec<_> = server.iter().map(|&(rate, family, ..)| {
            let x = t.skill_attack_timing_at(6, 259, family, at(rate)).unwrap();
            (rate, family, x.action_ticks, x.cycle_ticks)
        }).collect();
        let want: Vec<_> = server.iter().map(|&(rate, family, first, _, end)| (rate, family, first, end - 1)).collect();
        assert_eq!(got, want, "(rate, family, action tick, cycle ticks)");
        for ((rate, family, _, cycle), (.., last, _)) in got.into_iter().zip(server) {
            assert!(cycle >= last, "{family} at {rate}: repeat tick {cycle}, last strike {last}");
        }
    }

    fn at(attack: i32) -> AttackRates {
        AttackRates { attack, ..Default::default() }
    }

    #[test]
    fn sequence_penalty_comes_off_the_unclamped_attack_rate() {
        assert_eq!(sequence_rate_pct(at(200), true), 170);
        assert_eq!(sequence_rate_pct(at(230), true), 175);
        assert_eq!(at(200).attack_pct(), 175);
        let skills = "skill\t*Id\tanim\tseqtrans\tseqnum\tUseAttackRate\nClawSequence\t259\tSQ\tA1\t16\t1\nSwing\t300\tA1\t\t\t1\n";
        let t = ModeTables::parse(animdata(&[("AIA1HT1", 13, 256)]), PLRTYPE.as_bytes(), skills.as_bytes());
        let cycle = |skill, rate| t.skill_attack_timing_at(6, skill, "ht1", at(rate)).unwrap().cycle_ticks;
        // 12 rows at step 435 (170%) -> 8 - 1; the clamped-first 145% would give 9 - 1.
        assert_eq!(cycle(259, 200), 7);
        assert_eq!(cycle(300, 200), cycle(300, 175), "a plain attack stays clamped at 175");
    }

    #[test]
    fn sequences_without_use_attack_rate_follow_other_animrate() {
        let skills = "skill\t*Id\tanim\tseqtrans\tseqnum\tUseAttackRate\nPlain\t260\tSQ\tA1\t16\t\n";
        let t = ModeTables::parse(animdata(&[]), PLRTYPE.as_bytes(), skills.as_bytes());
        let cycle = |rates| t.skill_attack_timing_at(6, 260, "ht1", rates).unwrap().cycle_ticks;
        assert_eq!(cycle(AttackRates::default()), 11);
        assert_eq!(cycle(AttackRates { attack: 175, other_anim: 50 }), 23);
        assert_eq!(sequence_rate_pct(AttackRates { attack: 100, other_anim: 0 }, false), 15);
    }

    #[test]
    fn sequence_speed_comes_from_the_sq_record_and_warlock_rows_from_a1() {
        let skills = "skill\t*Id\tanim\tseqtrans\tseqnum\tUseAttackRate\nClaws\t259\tSQ\tA1\t16\t1\nPlain\t260\tSQ\tA1\t16\t\nCleave\t400\tSQ\tA1\t24\t1\nMirror\t401\tSQ\tA1\t25\t\n";
        let t = ModeTables::parse(animdata(&[("AISQHT1", 12, 128), ("AIA1HT1", 13, 384), ("DZA11HS", 16, 208)]), PLRTYPE.as_bytes(), skills.as_bytes());
        let timed = |class, skill, family, rate| t.skill_attack_timing_at(class, skill, family, at(rate)).map(|x| (x.action_ticks, x.cycle_ticks));
        assert_eq!(timed(6, 259, "ht1", 130), Some((12, 23)), "SQ record speed 128");
        for rate in [70, 100, 175] {
            assert_eq!(timed(6, 260, "ht1", rate), Some((12, 23)), "no UseAttackRate: rate {rate} ignored");
            assert_eq!(timed(6, 260, "hth", rate), Some((6, 11)), "no SQ record: 256");
        }
        assert_eq!(sequence_rate_pct(at(20), true), 15);
        assert_eq!(sequence_rate_pct(at(175), true), 145);
        // Warlock: the A1 speed (208 here) at the full rate, with or without UseAttackRate.
        for skill in [400, 401] {
            let action = if skill == 400 { (9u32 * 256).div_ceil(208) } else { (10u32 * 256).div_ceil(208) };
            assert_eq!(timed(5, skill, "1hs", 100), Some((action, (16u32 * 256).div_ceil(208) - 1)), "{skill}");
        }
        assert_eq!(timed(5, 400, "stf", 100), Some((10, 21)), "22 rows, no A1 record: 256");
    }

    /// Installed `skills.txt` (`D2R_GAME_FILES`): every SQ skill's `seqtrans` / `seqnum` and its timing at rate 100
    /// for the class's usual weapon class.
    #[test]
    fn installed_sequence_skills() {
        let game = d2r_assets::gamefiles::require();
        let t = ModeTables::read(|p| game.read(p).map_err(|e| e.to_string())).expect("ModeTables");
        for (skill, (trans, seqnum)) in &t.seq {
            let timed: Vec<_> = [(0u8, "2ht"), (0, "1ht"), (4, "1ss"), (4, "2hs"), (4, "1jt"), (6, "ht2"), (6, "ht1"), (6, "hth")]
                .iter()
                .filter_map(|&(class, fam)| t.skill_attack_timing_at(class, *skill, fam, at(100)).map(|x| format!("class {class} {fam} {}/{} ({})", x.action_ticks, x.cycle_ticks, x.source)))
                .collect();
            println!("seq installed skill {skill}: seqtrans {trans} seqnum {seqnum:?}: {timed:?}");
        }
        assert_eq!(t.seq.get(&147).map(|(a, n)| (a.as_str(), *n)), Some(("A1", Some(11))), "Frenzy");
        let frenzy = t.skill_attack_timing_at(4, 147, "1ss", at(100)).expect("Frenzy 1ss timed");
        assert_eq!(frenzy.cycle_ticks, 24, "UseAttackRate: rate 100 - 30: {}", frenzy.source);
    }

    /// Installed tables (the game files): the Sorceress Attack lengths of every family at rate 100.
    #[test]
    fn installed_attack_lengths() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        let t = ModeTables::read(read).unwrap();
        for class in 0..7u8 {
            for f in WeaponClass::ALL {
                println!("attack class {class} {}: {:?}", f.token(), t.mode_s(class, ATTACK, f.token()).map(|r| r.1));
            }
        }
        assert_eq!(t.mode_s(1, ATTACK, "hth").unwrap().0, 16.0 / 25.0, "SOA1HTH 16 frames at 256");
    }

    const SEQUENCE_SKILLS: &str = "skill\t*Id\tanim\tseqtrans\tseqnum\nInnate Sequence\t65\tSQ\tA1\t16\nUnknown Rows\t66\tSQ\tA1\t99\nHeld Channel\t230\tSQ\tSQ\t\nCast Sequence\t49\tSQ\tSC\t12\n";

    /// A sequence skill (anim SQ) has no AnimData record of its own: its length comes from its `seqtrans` record.
    #[test]
    fn sequence_mode_length_follows_its_sequence_rows() {
        let t = ModeTables::parse(
            animdata(&[("AIA1HTH", 13, 256), ("AIA1HT1", 13, 256), ("AIA1HT2", 13, 256), ("SOSCHTH", 14, 256)]),
            PLRTYPE.as_bytes(),
            SEQUENCE_SKILLS.as_bytes(),
        );
        for (family, ticks) in [("hth", 11), ("ht1", 11), ("ht2", 15)] {
            let (s, line) = t.mode_s(6, 65, family).unwrap_or_else(|e| panic!("{family}: {e}"));
            assert_eq!(s, ticks as f32 / 25.0, "{family}: {line}");
        }
        let (s, line) = t.mode_s(6, 65, "stf").unwrap();
        assert_eq!(s, 11.0 / 25.0, "a family without a record takes hth: {line}");
        let (s, line) = t.mode_s(6, 66, "hth").unwrap();
        assert_eq!(s, 13.0 / 25.0, "an unlisted sequence plays its seqtrans record: {line}");
        assert_eq!(t.mode_s(1, 49, "hth").unwrap().0, 19.0 / 25.0, "a cast sequence runs its points at the cast rate");
        assert!(t.mode_s(6, 230, "hth").is_err(), "a held channel has no length");
    }

    const FALLBACK_SKILLS: &str = "skill\t*Id\tanim\tseqtrans\tseqnum\tUseAttackRate\n\
        Swing Sequence\t80\tSQ\tSQ\t\t1\nCast Channel\t81\tSQ\tSQ\t\t\nSecond Swing\t82\tA2\t\t\t1\n\
        Thrown\t83\tTH\t\t\t\nThird Special\t84\tS3\t\t\t1\nPlain Special\t85\tS3\t\t\t\nRows\t86\tSQ\tA1\t11\t1\n\
        Thrown Attack\t87\tTH\t\t\t1\n";

    fn fallback_tables() -> ModeTables {
        let mut bin = animdata(&[
            ("BAA1HTH", 16, 256), ("BASCHTH", 14, 256), ("DZA1HTH", 19, 256), ("DZSCHTH", 15, 256),
            ("DZA1BOW", 20, 256), ("AIA1HTH", 13, 256), ("AISCHTH", 18, 256),
        ]);
        for i in 0..7 {
            bin[4 + i * 160 + 16 + 6] = 1;
        }
        ModeTables::parse(bin, PLRTYPE.as_bytes(), FALLBACK_SKILLS.as_bytes())
    }

    #[test]
    fn mode_length_falls_back_to_another_mode() {
        let t = fallback_tables();
        let ticks = |class, skill, family| t.mode_s(class, skill, family).map(|r| (r.0 * 25.0).round() as u32);
        assert_eq!(ticks(4, 80, "hth"), Ok(16), "SQ with UseAttackRate plays A1");
        assert_eq!(ticks(4, 81, "hth"), Ok(14), "SQ without it plays SC");
        assert_eq!(ticks(4, 82, "hth"), Ok(16), "no BAA2HTH");
        assert_eq!(ticks(4, 82, "bow"), Ok(16), "no BAA2BOW");
        assert_eq!(ticks(5, 82, "hth"), Ok(19), "no DZA2HTH");
        assert_eq!(ticks(5, 82, "bow"), Ok(20), "no DZA2BOW: A1 of the family");
        assert_eq!(ticks(6, 83, "hth"), Ok(18), "no AITHHTH: SC first without UseAttackRate");
        assert_eq!(ticks(4, 84, "hth"), Ok(16), "no BAS3HTH: A1 first with UseAttackRate");
        assert_eq!(ticks(4, 85, "hth"), Ok(14), "no BAS3HTH: SC first");
        let line = t.mode_s(4, 82, "bow").unwrap().1;
        assert!(line.contains("fallback A1") && line.contains("no bow record"), "{line}");
    }

    #[test]
    fn attack_rate_timing_falls_back_to_hth_and_a1() {
        let t = fallback_tables();
        let cycle = |x: Option<SpellTiming>| x.map(|x| x.cycle_ticks);
        assert_eq!(cycle(t.mode_timing(4, "A1", "bow", 100)), Some(15), "no BAA1BOW: hth");
        assert_eq!(cycle(t.mode_timing(4, "A2", "xbw", 100)), Some(15), "no BAA2: A1 hth");
        assert_eq!(cycle(t.mode_timing(5, "A2", "bow", 100)), Some(19), "no DZA2: A1 of the family");
        assert!(t.mode_timing(4, "S3", "hth", 100).is_none(), "S3 is timed per skill only");
        assert_eq!(cycle(t.mode_timing(6, "TH", "hth", 100)), Some(12), "no AITHHTH: falls back to AIA1HTH");
        assert_eq!(cycle(t.mode_timing(6, "KK", "hth", 100)), Some(12), "no AIKKHTH: falls back to AIA1HTH");
        assert!(t.skill_attack_timing_at(6, 83, "hth", at(100)).is_none(), "missing TH without UseAttackRate resolves to SC, not A1");
        assert_eq!(cycle(t.skill_attack_timing_at(6, 87, "hth", at(100))), Some(12), "missing TH with UseAttackRate falls back to A1");
        assert_eq!(cycle(t.skill_attack_timing_at(4, 80, "hth", at(100))), Some(15), "untimed attack-rate SQ falls back to A1");
        assert!(t.skill_attack_timing_at(4, 81, "hth", at(100)).is_none(), "SQ without UseAttackRate falls back to SC (not attack-rate)");
        assert_eq!(cycle(t.skill_attack_timing_at(4, 86, "bow", at(100))), Some(24), "UseAttackRate rows at rate - 30, default speed");
        let s3 = t.skill_attack_timing_at(4, 84, "hth", at(100)).unwrap();
        assert_eq!((s3.action_ticks, s3.cycle_ticks), (6, 15));
        assert!(s3.source.contains("fallback A1"), "{}", s3.source);
        assert!(t.skill_attack_timing_at(4, 85, "hth", at(100)).is_none(), "S3 without UseAttackRate");
    }

    #[test]
    fn action_cycle_resolves_sequences_and_missing_records() {
        let t = fallback_tables();
        let cycle = |class, skill, family| t.action_cycle_ticks(class, skill, family, None, None, false);
        assert_eq!(cycle(4, 80, "hth"), Some(15), "SQ with UseAttackRate: A1");
        assert_eq!(cycle(4, 81, "hth"), Some(13), "SQ without it: SC");
        assert_eq!(t.action_cycle_ticks(4, 81, "hth", None, Some(100), false), Some(13), "SC fallback ignores IAS");
        assert!(t.action_cycle_ticks(4, 81, "hth", Some(105), None, false).unwrap() < 13, "SC fallback scales with FCR");
        assert_eq!(cycle(4, 86, "hth"), Some(24), "attack-rate sequence rows");
        assert_eq!(t.action_cycle_ticks(4, 86, "hth", None, Some(100), true), Some(14), "rows at IAS");
        assert_eq!(cycle(4, 82, "bow"), Some(15), "no BAA2: A1");
        assert_eq!(cycle(4, 84, "hth"), Some(15), "no BAS3HTH: A1");
        assert_eq!(cycle(4, 85, "hth"), Some(13), "no BAS3HTH: SC");
        assert_eq!(t.action_cycle_ticks(4, 85, "hth", None, Some(100), false), Some(13), "S3 -> SC fallback ignores IAS");
        assert!(t.action_cycle_ticks(4, 85, "hth", Some(105), None, false).unwrap() < 13, "S3 -> SC fallback scales with FCR");
    }

    #[test]
    fn a_sequence_without_a_seqnum_keeps_its_seqtrans() {
        let skills = "skill\t*Id\tanim\tseqtrans\tseqnum\nBlank Rows\t67\tSQ\tA1\t\nBad Rows\t68\tSQ\tA1\tx\nBlank Cast\t69\tSQ\tSC\t\nNo Transition\t70\tSQ\t\t16\n";
        let t = ModeTables::parse(animdata(&[("AIA1HTH", 13, 256), ("SOSCHTH", 14, 256)]), PLRTYPE.as_bytes(), skills.as_bytes());
        for skill in [67, 68] {
            assert_eq!(t.mode_s(6, skill, "hth").map(|r| r.0), Ok(13.0 / 25.0), "{skill}");
        }
        assert_eq!(t.mode_s(1, 69, "hth").map(|r| r.0), Ok(14.0 / 25.0), "the SC record");
        assert_eq!(t.mode_s(6, 70, "hth").map(|r| r.0), Ok(11.0 / 25.0), "rows need no transition mode");
    }
}
