//! curse (monfx part 5): the "curse" unique-monster mod
//! (monumod 7: Griswold, Pitspawn Fouldog) drawn on the character it curses.
//!
//! # SOURCE rules (D2MOO 2eef3a65, MIT, `MonsterUnique.cpp`, `Skills.cpp`; fetched to `.local/research/d2moo/`)
//! - umod 7 has one callback, table column 3 = a successful hit of the monster
//!   (`MONSTERUNIQUE_ExecuteUModSuccessfulHitCallbacks` -> `MONSTERUNIQUE_CastAmplifyDamage`).
//! - `CastAmplifyDamage`: nothing unless `bUnique`; a roll `(rand & 3) < 1` also skips (3 in 4 hits curse).
//!   Skill level = max(monster level / 5 + 1, 1); range = Amplify Damage `aurarangecalc` clamped to 1..40; every
//!   hostile unit in range of the monster's target gets the curse (`SKILLS_ApplyCurseAroundTarget`, flags 3).
//! - The curse (`MONSTERUNIQUE_CurseCallback_ApplyAmplifyDamage`): skills.txt Amplify Damage `auratargetstate`
//!   (amplifydamage) for `auralencalc` frames, stat `aurastat1` (damageresist) = `aurastatcalc1`.
//! - Drawn (states.txt row of the state, the state chain): `overlay1` (curseamplifydamage) on the unit while the
//!   state lasts, `castoverlay` (curse_hit) once when it is applied; overlay.txt `Character` folder -> data/hd/overlays
//!   OverlayDefinition program (castoverlay rule).
//!
//! # Host policies and open items
//! - HOST POLICY successful hit: a monster `PlayerAttacked` event (the attack clip reached its hit frame with the
//!   character in reach; monster rolls no to-hit and deals no damage).
//! - HOST POLICY roll: a deterministic hash of (unit, attack count) stands in for the unit seed.
//! - HOST POLICY monster level: monstats `Level` (normal difficulty) of the attacker's row; the area / superunique
//!   level bonus is not applied (UNRESOLVED).
//! - Target: the character only (the viewer has no other hostile units of the monster); range not needed.
//! - HOST POLICY refresh: a curse while the drawn overlay still runs plays curse_hit only; the running overlay keeps
//!   its end (the state refresh is not drawn, UNRESOLVED).
//! - AUTHORED: curse_hit is running for 0.4 s, then to its own end.
//! - Visuals only: the damageresist stat, the curse sound (states.txt onsound) and the curse resistance are NOT ported.
//! - Off: `D2R_MONFX_CURSE=0`. HOST TEST: `D2R_MONFX_ENCHANT_TEST=7` gives every unit the umod (enchant).
//!
//! New work: no approval fixture covers a monster curse. Human approval: none.
use std::collections::BTreeMap;
use std::sync::Arc;

use super::super::cast::{json_of, tsv_rows, MissilePlan, Read, SKILLS_TXT};
use super::castoverlay::{overlay_program, OVERLAY_TXT};
use super::EffectUnit;

pub const OFF_ENV_CURSE: &str = "D2R_MONFX_CURSE";
/// monumod.txt id of "curse" (SOURCE).
pub const UMOD_CURSE: u8 = 7;
/// The skill the umod casts (SOURCE `SKILL_AMPLIFYDAMAGE`).
pub const CURSE_SKILL: &str = "Amplify Damage";
pub const STATES_TXT: &str = "data/global/excel/states.txt";
/// Plan keys: base + overlay.txt *ID.
pub const CURSE_KEY_BASE: u32 = 0x1160_f000;
/// AUTHORED: the running time of the state cast overlay (s).
pub const CURSE_HIT_RUNNING_S: f32 = 0.4;
pub const CURSE_POLICY: &str = "monfx curse: D2MOO umod 7 successful-hit callback CastAmplifyDamage (unique only, (rand & 3) < 1 skips, level max(mlvl / 5 + 1, 1), Amplify Damage auratargetstate for auralencalc frames: SOURCE); states.txt overlay1 on the character for the duration, castoverlay once (state chain); successful hit = monster PlayerAttacked, roll = (unit, attack count) hash, mlvl = monstats Level normal, refresh plays the hit overlay only (HOST POLICY); curse_hit running 0.4 s (AUTHORED); stat / sound / resistance NOT ported; new work, human approval none; D2R_MONFX_CURSE=0 off";

pub fn curse_on() -> bool {
    std::env::var(OFF_ENV_CURSE).map_or(true, |v| v != "0")
}

/// One overlay of the curse state.
#[derive(Clone, Debug, PartialEq)]
pub struct CurseOverlay {
    pub overlay: String,
    pub overlay_id: u32,
    pub program: String,
    pub offset: [f32; 3],
    pub hard_kill_on_destroy: bool,
}

/// The curse from the installed tables.
#[derive(Clone, Debug, PartialEq)]
pub struct Curse {
    pub skill_id: i32,
    pub state: String,
    /// states.txt overlay1 (for the duration).
    pub overlay: CurseOverlay,
    /// states.txt castoverlay (once).
    pub hit: Option<CurseOverlay>,
    /// Evaluated `auralencalc` formula and row inputs.
    pub len_calc: super::state::SkillDurationCalc,
    /// monstats id -> Level (normal).
    pub levels: BTreeMap<String, i32>,
}
impl Curse {
    /// SOURCE skill level of a monster of level `mlvl`.
    pub fn skill_level(mlvl: i32) -> i32 {
        (mlvl / 5 + 1).max(1)
    }
    /// The curse duration (25 Hz frames) at skill level `lvl`.
    pub fn frames(&self, lvl: i32) -> i32 {
        self.len_calc.eval_frames(lvl).unwrap_or(0)
    }
}

/// SOURCE `CastAmplifyDamage` gate: the unit is unique, carries umod 7, and the roll does not skip.
pub fn curses_on_hit(umods: &[u8], unique: bool, roll: u32) -> bool {
    unique && umods.contains(&UMOD_CURSE) && (roll & 3) >= 1
}

/// HOST POLICY roll of the `n`th attack of `unit` (splitmix64 finaliser).
pub fn roll(unit: u64, n: u64) -> u32 {
    let mut z = unit.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ n.wrapping_add(0xD1B5_4A32_D192_ED03);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (z ^ (z >> 31)) as u32
}

fn overlay_row(read: Read, overlays: &[BTreeMap<String, String>], name: &str) -> Result<CurseOverlay, String> {
    let o = overlays.iter().find(|r| r.get("overlay").is_some_and(|n| n.eq_ignore_ascii_case(name))).ok_or(format!("overlay.txt has no {name}"))?;
    let ch = o.get("Character").filter(|c| !c.is_empty()).ok_or(format!("overlay {name} has no Character folder"))?;
    let definition = format!("data/hd/overlays/{}/{}.json", ch.to_ascii_lowercase(), name.to_ascii_lowercase());
    let (program, offset, hard_kill_on_destroy) = json_of(read, &definition).and_then(|d| overlay_program(&d, &definition))?;
    Ok(CurseOverlay { overlay: name.to_ascii_lowercase(), overlay_id: o.get("*ID").and_then(|v| v.parse().ok()).unwrap_or(0), program, offset, hard_kill_on_destroy })
}

/// The curse chain from skills.txt, states.txt, overlay.txt, the HD overlays and monstats.txt.
pub fn load_curse(read: Read) -> Result<Curse, String> {
    let skills = tsv_rows(&read(SKILLS_TXT)?);
    let s = skills.iter().find(|r| r.get("skill").map(String::as_str) == Some(CURSE_SKILL)).ok_or(format!("skills.txt has no {CURSE_SKILL}"))?;
    let skill_id = s.get("*Id").and_then(|v| v.parse().ok()).ok_or("Amplify Damage has no *Id")?;
    let state = s.get("auratargetstate").filter(|v| !v.is_empty()).ok_or("Amplify Damage has no auratargetstate")?.to_ascii_lowercase();
    let len_calc = super::state::SkillDurationCalc::from_skill_row(s);
    len_calc.eval_frames(1)?;
    let states = tsv_rows(&read(STATES_TXT)?);
    let st = states.iter().find(|r| r.get("state").is_some_and(|n| n.eq_ignore_ascii_case(&state))).ok_or(format!("states.txt has no {state}"))?;
    let overlays = tsv_rows(&read(OVERLAY_TXT)?);
    let o1 = st.get("overlay1").filter(|v| !v.is_empty()).ok_or(format!("state {state} has no overlay1"))?;
    let overlay = overlay_row(read, &overlays, o1)?;
    let hit = match st.get("castoverlay").filter(|v| !v.is_empty()) {
        Some(c) => Some(overlay_row(read, &overlays, c)?),
        None => None,
    };
    let monstats = tsv_rows(&read(super::superunique::MONSTATS_TXT)?);
    let levels = monstats.iter().filter_map(|r| Some((r.get("Id")?.to_ascii_lowercase(), r.get("Level")?.parse().ok()?))).collect();
    Ok(Curse { skill_id, state, overlay, hit, len_calc, levels })
}

/// cast pack list and start (through enchant): one program-only plan per curse overlay.
pub fn curse_plans(c: &Curse) -> Vec<(u32, MissilePlan)> {
    let mut out = Vec::new();
    for o in std::iter::once(&c.overlay).chain(c.hit.as_ref()) {
        let key = CURSE_KEY_BASE + o.overlay_id;
        if !out.iter().any(|(k, _): &(u32, MissilePlan)| *k == key) {
            out.push((key, super::diabclip::clip_plan(key, &format!("monfx curse overlay {}", o.overlay), &o.program, 1.0)));
        }
    }
    out
}

/// The units of one curse on the character at avatar root `root`: overlay1 for `life_s` (None = still running:
/// curse_hit only) and curse_hit once.
pub fn curse_units(c: &Curse, root: super::super::buff::AvatarRoot, life_s: Option<f32>, label: &str) -> Vec<EffectUnit> {
    let unit = |o: &CurseOverlay, life: f32, hide: bool, name: String| EffectUnit {
        missile: None,
        program: o.program.clone(),
        anchor: root.at,
        delay_s: 0.0,
        life_s: life,
        offset: o.offset,
        track: None,
        missile_frames: None,
        motion: Arc::new(super::state::Follow::new(root.at, root.yaw, Some(root))),
        running_for_life: true,
        hide_at_end: hide,
        light: false,
        label: name,
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: false,
    };
    let mut out = Vec::new();
    if let Some(life) = life_s {
        out.push(unit(&c.overlay, life, c.overlay.hard_kill_on_destroy, format!("{label} curse {}", c.overlay.overlay)));
    }
    if let Some(h) = c.hit.as_ref() {
        out.push(unit(h, CURSE_HIT_RUNNING_S, false, format!("{label} curse {}", h.overlay)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_unique_umod_and_roll() {
        assert!(curses_on_hit(&[7, 22], true, 1));
        assert!(curses_on_hit(&[7], true, 6));
        assert!(!curses_on_hit(&[7], true, 4), "(rand & 3) < 1 skips");
        assert!(!curses_on_hit(&[7], false, 1), "unique only");
        assert!(!curses_on_hit(&[9, 22], true, 1));
        let hits = (0..4000).filter(|n| curses_on_hit(&[7], true, roll(3, *n))).count();
        assert!((2800..3200).contains(&hits), "about 3 in 4: {hits}");
    }

    #[test]
    fn level_and_duration() {
        assert_eq!(Curse::skill_level(0), 1);
        assert_eq!(Curse::skill_level(14), 3);
        let mut params = [0; 8];
        params[2] = 200;
        params[3] = 75;
        let c = Curse {
            skill_id: 66,
            state: "amplifydamage".into(),
            overlay: CurseOverlay { overlay: "a".into(), overlay_id: 1, program: "p".into(), offset: [0.0; 3], hard_kill_on_destroy: false },
            hit: None,
            len_calc: super::super::state::SkillDurationCalc { formula: "ln34".into(), params, emin: 0, emax: 0, emin_lev: [0; 5], emax_lev: [0; 5], hit_shift: 8 },
            levels: BTreeMap::new(),
        };
        assert_eq!(c.frames(1), 200);
        assert_eq!(c.frames(3), 350);
    }

    #[test]
    fn load_curse_evaluates_constant_quoted_and_calc_auralencalc() {
        let load_with = |auralencalc: &str, p1: &str, p2: &str, p3: &str, p4: &str| {
            let skills = format!(
                "skill\t*Id\tauratargetstate\tauralencalc\tParam1\tParam2\tParam3\tParam4\n\
                 {CURSE_SKILL}\t66\tamplifydamage\t{auralencalc}\t{p1}\t{p2}\t{p3}\t{p4}\n"
            );
            let states = "state\toverlay1\tcastoverlay\namplifydamage\tcurse_ov\tcurse_hit\n";
            let overlays = "overlay\t*ID\tCharacter\ncurse_ov\t10\tcommon\ncurse_hit\t11\tcommon\n";
            let monstats = "Id\tLevel\ngriswold\t14\n";
            let ov_json = r#"{"entities":[{"components":[{"type":"VfxDefinitionComponent","filename":"data/hd/vfx/particles/overlays/curse_ov.particles"}]}]}"#;
            let hit_json = r#"{"entities":[{"components":[{"type":"VfxDefinitionComponent","filename":"data/hd/vfx/particles/overlays/curse_hit.particles"}]}]}"#;
            let read = |rel: &str| match rel {
                r if r == SKILLS_TXT => Ok(skills.as_bytes().to_vec()),
                r if r == STATES_TXT => Ok(states.as_bytes().to_vec()),
                r if r == OVERLAY_TXT => Ok(overlays.as_bytes().to_vec()),
                r if r == super::super::superunique::MONSTATS_TXT => Ok(monstats.as_bytes().to_vec()),
                "data/hd/overlays/common/curse_ov.json" => Ok(ov_json.as_bytes().to_vec()),
                "data/hd/overlays/common/curse_hit.json" => Ok(hit_json.as_bytes().to_vec()),
                other => Err(format!("unexpected file {other}")),
            };
            load_curse(&read)
        };

        let constant = load_with("200", "", "", "", "").unwrap();
        assert_eq!(constant.frames(1), 200);
        assert_eq!(constant.frames(5), 200);
        assert_eq!(constant.levels.get("griswold"), Some(&14));

        let quoted = load_with("\"200\"", "", "", "", "").unwrap();
        assert_eq!(quoted.frames(1), 200);
        assert_eq!(quoted.frames(3), 200);

        let spaced = load_with("  200  ", "", "", "", "").unwrap();
        assert_eq!(spaced.frames(1), 200);

        let quoted_spaced = load_with(" \" 200 \" ", "", "", "", "").unwrap();
        assert_eq!(quoted_spaced.frames(1), 200);

        let linear = load_with("ln34", "", "", "200", "75").unwrap();
        assert_eq!(linear.frames(1), 200);
        assert_eq!(linear.frames(3), 350);

        let diminishing = load_with("dm12", "50", "500", "", "").unwrap();
        assert_eq!(diminishing.frames(1), 117);
        assert_eq!(diminishing.frames(5), 275);

        let param_ref = load_with("par3", "", "", "180", "").unwrap();
        assert_eq!(param_ref.frames(1), 180);

        for invalid in ["", "   ", "\"\"", "0", "-25", "\"\"200\"\"", "\"200", "unknown_tok"] {
            assert!(load_with(invalid, "", "", "", "").is_err(), "{invalid:?} should be rejected");
        }
        assert!(load_with("par1 - par2", "10", "50", "", "").is_err());
    }

    /// Installed tables: Amplify Damage 66 -> amplifydamage -> curseamplifydamage (overlay1) / curse_hit (castoverlay),
    /// both HD overlays bind one program; Griswold has a monstats Level.
    #[test]
    #[ignore = "reads the installed tables (D2R_ROOT)"]
    fn installed_curse_chain() {
        use std::path::{Path, PathBuf};
        let repo = std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let read = |rel: &str| d2r_assets::gamefiles::read_under(&repo.join(super::super::super::cast::EXTRACTED), rel).map_err(|e| format!("{rel}: {e}"));
        let c = load_curse(&read).unwrap();
        println!("{c:?}");
        assert_eq!(c.skill_id, 66);
        assert_eq!(c.state, "amplifydamage");
        assert_eq!(c.overlay.overlay, "curseamplifydamage");
        assert_eq!(c.hit.as_ref().map(|h| h.overlay.as_str()), Some("curse_hit"));
        assert_eq!(c.frames(1), 200);
        assert_eq!(c.frames(3), 350);
        assert!(c.levels.contains_key("griswold"), "griswold monstats Level");
        assert_eq!(curse_plans(&c).len(), 2);
    }
}
