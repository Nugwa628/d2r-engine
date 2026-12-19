//! Client do functions withheld by the table chain
//! (`plan` covers srvdofunc 0 / 22 only):
//! - Sacrifice (96, `cltdofunc 34`, `srvdofunc 64`): `cltmissilea = blood1` (`data/hd/missiles/blood_small_01.json`
//!   -> `vfx_BloodSmall.particles`) at the target on the Paladin A1 attack action frame.
//! - Fist of the Heavens (121, `cltdofunc 36`, `srvdofunc 80`): `srvoverlay = handofgod`
//!   (`data/hd/overlays/common/handofgod.json` -> `HandofGodMissile.particles`) sky strike at the target on the
//!   Paladin SC release frame (`fistoftheheavensdelay` `TravelSound = paladin_handofgod_bolt`), followed after
//!   `fistoftheheavensdelay` `Range` (10 frames = 0.40 s) by `fistoftheheavensbolt` (`holy_bolt_missile` ->
//!   `HolyBolt_missile_b.particles`, `Vel = 12`, `Range = 50`) aimed at living monsters within `aurarangecalc = 20`
//!   subtiles (40 HD) up to `calc4 = ln12` (`Param1 + (level - 1) * Param2`).
//!
//! Server owns hits, damage, healing, and mana; this module emits the original installed visual effects only.
//! Off switch: `D2R_PALADIN=0`.

use super::{int, json_of, tsv_rows, Read};
use crate::map_external_units::with_external_units;
use crate::map_particles::cast::{self, Creation, MissilePlan, Release, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
use crate::map_particles::castapi::castoverlay::overlay_program;
use crate::map_particles::castapi::diabclip::clip_plan;
use crate::map_particles::castapi::overlay_clock::overlay_clock;
use crate::map_particles::castapi::{unit_sub, CastInput, CastSkill, EffectMotion, EffectUnit, Fixed};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_units::UnitMode;
use std::sync::{Arc, OnceLock};

pub const SACRIFICE: u32 = 96;
pub const CHARGE: u32 = 107;
pub const VENGEANCE: u32 = 111;
pub const FIST_OF_THE_HEAVENS: u32 = 121;
const OFF_ENV: &str = "D2R_PALADIN";
const HAND_OF_GOD_JSON: &str = "data/hd/overlays/common/handofgod.json";
const BLOOD_SMALL_JSON: &str = "data/hd/missiles/blood_small_01.json";
const PALADIN_TIMELINES: &str = "data/hd/character/player/paladin/animation/combined.timelines";
const CHARGE_OVERLAY_JSON: &str = "data/hd/overlays/paladin/charge.json";
const CHARGE_SPEED_HD_PER_S: f32 = 45.0;
const CHARGE_MELEE_THRESHOLD_HD: f32 = 4.0;
const FOH_BOLT_MISSILE: &str = "fistoftheheavensbolt";
const FOH_DELAY_MISSILE: &str = "fistoftheheavensdelay";
/// Installed `skills.txt` row 121 `aurarangecalc` = 20 subtiles = 40 HD units.
const FOH_BOLT_RADIUS_HD: f32 = 40.0;
/// Exclude the struck primary target itself from the radial secondary bolts.
const FOH_PRIMARY_EXCLUSION_HD: f32 = 2.5;
/// Classic `blood1` visual splatter lifetime (18 frames at 25 Hz).
const BLOOD_LIFE_FRAMES: f32 = 18.0;

static SACRIFICE_FX: SacrificeFx = SacrificeFx;
static CHARGE_FX: ChargeFx = ChargeFx;
static VENGEANCE_FX: VengeanceFx = VengeanceFx;
static FOH_FX: FistOfTheHeavensFx = FistOfTheHeavensFx;

#[derive(Clone, Debug)]
struct FohConfig {
    delay_s: f32,
    param1: i32,
    param2: i32,
    bolt: MissilePlan,
}

static FOH_CONFIG: OnceLock<FohConfig> = OnceLock::new();

pub(crate) fn on() -> bool {
    std::env::var(OFF_ENV).map_or(true, |v| v.trim() != "0")
}

pub(crate) fn skill(id: u32) -> Option<&'static dyn CastSkill> {
    if !on() {
        return None;
    }
    match id {
        SACRIFICE => Some(&SACRIFICE_FX),
        CHARGE => Some(&CHARGE_FX),
        VENGEANCE => Some(&VENGEANCE_FX),
        FIST_OF_THE_HEAVENS => Some(&FOH_FX),
        _ => None,
    }
}

/// - Sacrifice (96) / Vengeance (111): Paladin A1 melee attack action frame (`PAA1<STANCE>`).
/// - Charge (107): immediate onset (`Charge_Run` `<wclass>_skill2` `SpawnVFX @ 0.0s`).
/// - Fist of the Heavens (121): Paladin SC cast action frame (`PASC<STANCE>`).
pub(crate) fn release(skill: u32, clip: &str, clip_s: f32) -> Option<(Release, String)> {
    if !on() {
        return None;
    }
    match skill {
        SACRIFICE | VENGEANCE => super::timing::mode_action("pal", "A1", "_attack1", clip, clip_s),
        CHARGE => Some((
            Release { time: 0.0, bone: String::new(), offset: [0.0; 3] },
            format!("installed paladin combined.timelines {clip} Charge SpawnVFX @ 0.0s"),
        )),
        FIST_OF_THE_HEAVENS => super::timing::sc_action("pal", clip, clip_s),
        _ => None,
    }
}

struct SacrificeFx;

impl CastSkill for SacrificeFx {
    fn id(&self) -> u32 {
        SACRIFICE
    }

    fn sources(&self) -> &'static [&'static str] {
        &["installed skills.txt 96 Sacrifice cltmissilea=blood1 -> data/hd/missiles/blood_small_01.json"]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let def = json_of(read, BLOOD_SMALL_JSON)?;
        let (program, offset, _) = overlay_program(&def, BLOOD_SMALL_JSON)?;
        let life_s = BLOOD_LIFE_FRAMES / CLASSIC_HZ;
        let mut plan = clip_plan(SACRIFICE, "Sacrifice", &program, life_s);
        plan.missile = "blood1".into();
        plan.entity = "blood_small_01".into();
        plan.offset = offset;
        plan.range_frames = BLOOD_LIFE_FRAMES;
        Ok(plan)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        if !cast.target.into_iter().all(f32::is_finite) {
            return Some(Err("invalid Sacrifice target".into()));
        }
        let unit = EffectUnit {
            missile: None,
            program: plan.program.clone(),
            anchor: cast.target,
            delay_s: cast.release.time.max(0.),
            life_s: plan.range_s(),
            offset: plan.offset,
            track: None,
            missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
            motion: Arc::new(Fixed { dir: [0., 0., 1.] }),
            running_for_life: true,
            hide_at_end: false,
            light: false,
            label: "Sacrifice blood1".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: vec!["skills.txt 96 Sacrifice cltmissilea blood1 (presentation only; server owns hits)".into()],
            model_missile: false,
        };
        Some(Ok(vec![unit]))
    }
}

struct ChargeMotion {
    dir: [f32; 3],
    speed: f32,
    max_dist: f32,
}

impl EffectMotion for ChargeMotion {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let d = (self.speed * t.max(0.0)).min(self.max_dist);
        ([self.dir[0] * d, 0.0, self.dir[2] * d], self.dir)
    }

    fn speed_at(&self, t: f32) -> f32 {
        if self.speed * t.max(0.0) < self.max_dist { self.speed } else { 0.0 }
    }
}

/// Read the authored `SpawnVFX` particle program and root offset from `Charge_Run` (`*_skill2`) in
/// installed `data/hd/character/player/paladin/animation/combined.timelines`.
fn paladin_charge_timeline_vfx(read: Read) -> Result<(String, [f32; 3], bool), String> {
    let timelines = json_of(read, PALADIN_TIMELINES)?;
    let map = timelines["timelines"]
        .as_object()
        .ok_or("paladin combined.timelines has no timelines object")?;
    for preferred in [true, false] {
        for (name, clip) in map {
            if preferred && !name.eq_ignore_ascii_case("1hs_skill2") {
                continue;
            }
            if !preferred && !name.to_ascii_lowercase().ends_with("_skill2") {
                continue;
            }
            for ev in clip["animationEvents"].as_array().into_iter().flatten() {
                if !ev["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("SpawnVFX")) {
                    continue;
                }
                let param = |key: &str| {
                    ev["eventParams"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|p| p["parameterName"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(key)))
                        .map(|p| &p["value"])
                };
                let Some(filename) = param("filename").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) else {
                    continue;
                };
                let offset = param("translationOffset")
                    .map_or([0.0; 3], |v| ["x", "y", "z"].map(|c| v[c].as_f64().unwrap_or(0.0) as f32));
                let hard_kill = param("hardKillOnTimeout").and_then(|v| v.as_bool()).unwrap_or(false);
                return Ok((filename.to_ascii_lowercase(), offset, hard_kill));
            }
        }
    }
    Err("paladin combined.timelines has no Charge_Run (*_skill2) SpawnVFX".into())
}

struct ChargeFx;

impl CastSkill for ChargeFx {
    fn id(&self) -> u32 {
        CHARGE
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed paladin/animation/combined.timelines <wclass>_skill2 SpawnVFX -> vfx_paladin_charge_skill2.particles",
            "installed data/hd/overlays/paladin/charge.json -> vfx_charge_overlay.particles",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let (program, offset, _hard_kill) = paladin_charge_timeline_vfx(read)?;
        let _ = read(&program)?;
        let rush_s = 16.0 / CLASSIC_HZ;
        let mut plan = clip_plan(CHARGE, "Charge", &program, rush_s);
        plan.missile = "paladin_charge_skill2".into();
        plan.entity = PALADIN_TIMELINES.into();
        plan.offset = offset;
        plan.range_frames = 16.0;
        if let Ok(def) = json_of(read, CHARGE_OVERLAY_JSON)
            && let Ok((ov_prog, ov_offset, _)) = overlay_program(&def, CHARGE_OVERLAY_JSON)
        {
            let ov_s = overlay_clock(read, "charge").map(|c| c.owner_seconds()).unwrap_or(14.0 / CLASSIC_HZ);
            let mut sub = clip_plan(CHARGE, "Charge", &ov_prog, ov_s);
            sub.missile = "charge".into();
            sub.entity = CHARGE_OVERLAY_JSON.into();
            sub.offset = ov_offset;
            sub.range_frames = (ov_s * CLASSIC_HZ).round().max(1.0);
            plan.subs.push(unit_sub(sub));
        }
        Ok(plan)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        if !cast.origin.into_iter().all(f32::is_finite) || !cast.target.into_iter().all(f32::is_finite) {
            return Some(Err("invalid Charge origin/target".into()));
        }
        let dx = cast.target[0] - cast.origin[0];
        let dz = cast.target[2] - cast.origin[2];
        let dist = dx.hypot(dz);
        let dir = if dist > 1e-4 { [dx / dist, 0.0, dz / dist] } else { cast.facing };
        let travel_s = if dist > CHARGE_MELEE_THRESHOLD_HD {
            (dist / CHARGE_SPEED_HD_PER_S).clamp(0.16, 1.2)
        } else {
            0.20
        };
        let motion: Arc<dyn EffectMotion> = if dist > CHARGE_MELEE_THRESHOLD_HD {
            Arc::new(ChargeMotion { dir, speed: CHARGE_SPEED_HD_PER_S, max_dist: dist })
        } else {
            Arc::new(Fixed { dir })
        };
        let mut units = vec![EffectUnit {
            missile: None,
            program: plan.program.clone(),
            anchor: cast.origin,
            delay_s: 0.0,
            life_s: travel_s,
            offset: plan.offset,
            track: None,
            missile_frames: None,
            motion,
            running_for_life: true,
            hide_at_end: false,
            light: false,
            label: "Charge rush".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: vec!["paladin combined.timelines Charge_Run (*_skill2) SpawnVFX (presentation only)".into()],
            model_missile: false,
        }];
        if let Some(sub) = plan.subs.first() {
            let impact_anchor = if dist > CHARGE_MELEE_THRESHOLD_HD { cast.target } else { cast.origin };
            let impact_delay = if dist > CHARGE_MELEE_THRESHOLD_HD { travel_s } else { 0.0 };
            units.push(EffectUnit {
                missile: None,
                program: sub.plan.program.clone(),
                anchor: impact_anchor,
                delay_s: impact_delay,
                life_s: sub.plan.range_s(),
                offset: sub.plan.offset,
                track: None,
                missile_frames: Some((sub.plan.range_frames, CLASSIC_HZ)),
                motion: Arc::new(Fixed { dir }),
                running_for_life: true,
                hide_at_end: false,
                light: false,
                label: "Charge overlay".into(),
                host_ints: Vec::new(),
                seed: Some(2),
                policies: Vec::new(),
                model_missile: false,
            });
        }
        Some(Ok(units))
    }
}

struct VengeanceFx;

impl CastSkill for VengeanceFx {
    fn id(&self) -> u32 {
        VENGEANCE
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 111 Vengeance (srvdofunc 2 tri-elemental melee strike)",
            "installed overlay.txt fire_hit, ice_explode & lightning -> data/hd/overlays/common/{fire_hit,ice_explode,lightning}.json",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let overlays = tsv_rows(&read(crate::map_particles::castapi::castoverlay::OVERLAY_TXT)?);
        let fire = super::named_overlay(read, "fire_hit", &overlays)?;
        let fire_s = overlay_clock(read, "fire_hit").map(|c| c.owner_seconds()).unwrap_or(14.0 / CLASSIC_HZ);
        let mut plan = clip_plan(VENGEANCE, "Vengeance", &fire.program, fire_s);
        plan.missile = "fire_hit".into();
        plan.entity = fire.definition.clone();
        plan.offset = fire.offset;
        plan.range_frames = (fire_s * CLASSIC_HZ).round().max(1.0);
        for extra in ["ice_explode", "lightning"] {
            if let Ok(ov) = super::named_overlay(read, extra, &overlays) {
                let ov_s = overlay_clock(read, extra).map(|c| c.owner_seconds()).unwrap_or(14.0 / CLASSIC_HZ);
                let mut sub = clip_plan(VENGEANCE, "Vengeance", &ov.program, ov_s);
                sub.missile = extra.into();
                sub.entity = ov.definition.clone();
                sub.offset = ov.offset;
                sub.range_frames = (ov_s * CLASSIC_HZ).round().max(1.0);
                plan.subs.push(unit_sub(sub));
            }
        }
        Ok(plan)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        if !cast.target.into_iter().all(f32::is_finite) {
            return Some(Err("invalid Vengeance target".into()));
        }
        let release_s = cast.release.time.max(0.0);
        let mut units = vec![EffectUnit {
            missile: None,
            program: plan.program.clone(),
            anchor: cast.target,
            delay_s: release_s,
            life_s: plan.range_s(),
            offset: plan.offset,
            track: None,
            missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
            motion: Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }),
            running_for_life: true,
            hide_at_end: false,
            light: true,
            label: "Vengeance fire_hit".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: vec!["skills.txt 111 Vengeance elemental hit overlay (presentation only; server owns hits)".into()],
            model_missile: false,
        }];
        for (idx, sub) in plan.subs.iter().enumerate() {
            units.push(EffectUnit {
                missile: None,
                program: sub.plan.program.clone(),
                anchor: cast.target,
                delay_s: release_s,
                life_s: sub.plan.range_s(),
                offset: sub.plan.offset,
                track: None,
                missile_frames: Some((sub.plan.range_frames, CLASSIC_HZ)),
                motion: Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }),
                running_for_life: true,
                hide_at_end: false,
                light: false,
                label: format!("Vengeance {}", sub.plan.missile),
                host_ints: Vec::new(),
                seed: Some(2 + idx as u32),
                policies: Vec::new(),
                model_missile: false,
            });
        }
        Some(Ok(units))
    }
}

struct FistOfTheHeavensFx;

impl CastSkill for FistOfTheHeavensFx {
    fn id(&self) -> u32 {
        FIST_OF_THE_HEAVENS
    }

    fn sources(&self) -> &'static [&'static str] {
        &[
            "installed skills.txt 121 Fist of the Heavens (srvoverlay=handofgod, cltmissilea=fistoftheheavensdelay)",
            "installed missiles.txt 233 fistoftheheavensdelay (Range=10, TravelSound=paladin_handofgod_bolt) & 234 fistoftheheavensbolt",
            "redivivus SkillsPal.cpp / MISSILE_SrvHitFn22_FistOfTheHeavensDelay (legacy code reconstruction)",
        ]
    }

    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let skill_row = skills
            .iter()
            .find(|r| int(r, "*Id") == Some(FIST_OF_THE_HEAVENS as i32))
            .ok_or("Fist of the Heavens skills.txt row missing")?;
        let param1 = int(skill_row, "Param1").unwrap_or(6);
        let param2 = int(skill_row, "Param2").unwrap_or(1);

        let missiles = tsv_rows(&read(MISSILES_TXT)?);
        let delay_row = missiles
            .iter()
            .find(|r| r.get("Missile").is_some_and(|m| m.eq_ignore_ascii_case(FOH_DELAY_MISSILE)))
            .ok_or("fistoftheheavensdelay row missing")?;
        let delay_frames = int(delay_row, "Range").unwrap_or(10).max(1) as u32;
        let bolt_row = missiles
            .iter()
            .find(|r| r.get("Missile").is_some_and(|m| m.eq_ignore_ascii_case(FOH_BOLT_MISSILE)))
            .ok_or("fistoftheheavensbolt row missing")?;

        let map = json_of(read, MISSILES_JSON)?;
        let bolt_plan = cast::missile_unit_plan(read, &map, bolt_row, FIST_OF_THE_HEAVENS, "Fist of the Heavens", Creation::Single, 0)?;

        let hand_def = json_of(read, HAND_OF_GOD_JSON)?;
        let (hand_prog, hand_offset, _) = overlay_program(&hand_def, HAND_OF_GOD_JSON)?;
        let hand_life_s = overlay_clock(read, "handofgod")
            .map(|c| c.owner_seconds())
            .unwrap_or(18.0 / CLASSIC_HZ);

        let _ = FOH_CONFIG.set(FohConfig {
            delay_s: delay_frames as f32 / CLASSIC_HZ,
            param1,
            param2,
            bolt: bolt_plan.clone(),
        });

        let mut plan = clip_plan(FIST_OF_THE_HEAVENS, "Fist of the Heavens", &hand_prog, hand_life_s);
        // Keeping missile = "fistoftheheavensdelay" routes sound to missiles.txt row 233 TravelSound (paladin_handofgod_bolt).
        plan.missile = FOH_DELAY_MISSILE.into();
        plan.entity = "handofgod".into();
        plan.offset = hand_offset;
        plan.range_frames = (hand_life_s * CLASSIC_HZ).round().max(1.0);
        plan.subs.push(unit_sub(bolt_plan));
        Ok(plan)
    }

    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        if !cast.target.into_iter().all(f32::is_finite) {
            return Some(Err("invalid Fist of the Heavens target".into()));
        }
        let release_s = cast.release.time.max(0.);
        let mut units = Vec::new();

        // 1. Primary sky bolt strike (`handofgod` -> HandofGodMissile.particles) at the target.
        units.push(EffectUnit {
            missile: None,
            program: plan.program.clone(),
            anchor: cast.target,
            delay_s: release_s,
            life_s: plan.range_s(),
            offset: plan.offset,
            track: None,
            missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
            motion: Arc::new(Fixed { dir: [0., 0., 1.] }),
            running_for_life: true,
            hide_at_end: false,
            light: true,
            label: "Fist of the Heavens sky bolt".into(),
            host_ints: Vec::new(),
            seed: None,
            policies: vec!["skills.txt 121 srvoverlay handofgod at target (presentation only; server owns hits)".into()],
            model_missile: false,
        });

        // 2. Secondary radial `fistoftheheavensbolt` missiles after `fistoftheheavensdelay` Range (10 frames).
        if let Some(cfg) = FOH_CONFIG.get() {
            let level = i32::from(super::war_cry_presentation::local_level(FIST_OF_THE_HEAVENS).unwrap_or(1).max(1));
            let max_bolts = (cfg.param1 + (level - 1) * cfg.param2).clamp(1, 24) as usize;

            let mut targets: Vec<(f32, [f32; 3])> = with_external_units(|store| {
                store
                    .iter()
                    .filter_map(|(_, u)| {
                        if matches!(u.mode, UnitMode::Death | UnitMode::Dead) {
                            return None;
                        }
                        if matches!(
                            u.monstats.as_str(),
                            "act2hire" | "roguehire" | "ironwolf" | "act5hire1" | "act5hire2"
                                | "valkyrie" | "dopplezon" | "shadowwarrior" | "shadowmaster"
                                | "necroskeleton" | "necromage" | "claygolem" | "bloodgolem"
                                | "irongolem" | "firegolem" | "druidhawk" | "oaksage"
                                | "spiritwolf" | "heartofwolverine" | "fenris" | "spiritofbarbs"
                                | "druidbear" | "vinecreature" | "cycleoflife" | "plaguepoppy"
                        ) {
                            return None;
                        }
                        let dx = u.pos[0] - cast.target[0];
                        let dz = u.pos[2] - cast.target[2];
                        let d = dx.hypot(dz);
                        (d >= FOH_PRIMARY_EXCLUSION_HD && d <= FOH_BOLT_RADIUS_HD).then_some((d, [dx / d, 0., dz / d]))
                    })
                    .collect()
            });
            targets.sort_by(|a, b| a.0.total_cmp(&b.0));
            targets.truncate(max_bolts);

            for (_, dir) in targets {
                units.push(EffectUnit::missile(&cfg.bolt, cast, cast.target, dir, cfg.delay_s));
            }
        }

        Some(Ok(units))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// real-CASC 4-class VFX, 20 Paladin Auras, FCR AnimData cadence (`PASC*`, `AMSC*`, `BASC*`, `AISC*`),
    /// and OverlayClock verification sweep across Paladin, Amazon, Barbarian, and Assassin.
    #[test]
    fn four_class_vfx_auras_fcr_and_overlay_clock_parity() {
        let casc = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let casc = std::sync::Mutex::new(casc);
        let read = |p: &str| casc.lock().unwrap().read_raw(p).map_err(|e| e.0);
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let plans = crate::classfx::class_plans(&read, false);
        let plan_map: std::collections::BTreeMap<u32, &Result<MissilePlan, String>> =
            plans.iter().map(|(id, r)| (*id, r)).collect();

        // 1. Priority 1: All 20 Paladin Auras have valid VFX plans + owner-attached layers.
        let pal_auras: Vec<u32> = skills
            .iter()
            .filter(|r| r.get("charclass").map(String::as_str) == Some("pal") && r.get("aura").map(String::as_str) == Some("1"))
            .filter_map(|r| int(r, "*Id").map(|v| v as u32))
            .collect();
        assert_eq!(pal_auras.len(), 20, "expected all 20 Paladin auras");
        for &aura_id in &pal_auras {
            let p = plan_map.get(&aura_id)
                .unwrap_or_else(|| panic!("missing class plan for Paladin aura {aura_id}"))
                .as_ref()
                .unwrap_or_else(|e| panic!("Paladin aura {aura_id} plan error: {e}"));
            let all_progs: Vec<&str> = std::iter::once(p.program.as_str())
                .chain(p.subs.iter().map(|s| s.plan.program.as_str()))
                .filter(|s| !s.is_empty())
                .collect();
            assert!(!all_progs.is_empty(), "Paladin aura {aura_id} has no particle program");
            assert!(
                all_progs.iter().any(|prog| !crate::classfx::paladin_aura::owner_attached_layers(aura_id, prog).is_empty()),
                "Paladin aura {aura_id} missing owner_attached_layers for {all_progs:?}"
            );
        }

        // Paladin combat skills: Sacrifice (96), Holy Bolt (101), Charge (107), Vengeance (111),
        // Blessed Hammer (112), Holy Shield (117), Fist of the Heavens (121).
        for id in [96u32, 101, 107, 111, 112, 117, 121] {
            assert!(
                plan_map.get(&id).is_some_and(|r| r.is_ok()),
                "Paladin skill {id} plan failed: {:?}",
                plan_map.get(&id)
            );
        }
        let veng = plan_map[&VENGEANCE].as_ref().unwrap();
        assert!(
            !veng.program.is_empty() && veng.subs.len() == 2,
            "Vengeance (111) must resolve fire_hit + ice_explode + lightning"
        );
        let foh = plan_map[&FIST_OF_THE_HEAVENS].as_ref().unwrap();
        assert!(foh.subs.iter().any(|s| s.plan.missile == FOH_BOLT_MISSILE), "FotH (121) must include fistoftheheavensbolt");

        // 2. Priority 2: Amazon Bow/Javelin/Spear + AMSC* skills.
        for id in [6u32, 7, 8, 11, 12, 14, 15, 16, 17, 20, 21, 22, 24, 25, 26, 27, 31, 34, 35] {
            assert!(
                plan_map.get(&id).is_some_and(|r| r.is_ok()),
                "Amazon skill {id} plan failed: {:?}",
                plan_map.get(&id)
            );
        }
        let fury = plan_map[&35].as_ref().unwrap();
        assert!(fury.subs.iter().any(|s| s.plan.missile == "furylightning"), "Lightning Fury (35) missing furylightning sub");
        let immo = plan_map[&27].as_ref().unwrap();
        assert!(immo.subs.iter().any(|s| s.plan.missile == "immolationfire"), "Immolation Arrow (27) missing immolationfire sub");
        let freeze = plan_map[&31].as_ref().unwrap();
        assert!(freeze.subs.iter().any(|s| s.plan.missile == "freezingarrowexp1"), "Freezing Arrow (31) missing freezingarrowexp1 sub");

        // Verify all 4 Amazon AMSC* skills resolve release timing after timing::load.
        crate::classfx::timing::load(&read, &skills);
        for ama_sc in [
            crate::classfx::amazon::INNER_SIGHT,
            crate::classfx::amazon::SLOW_MISSILES,
            crate::classfx::amazon::DECOY,
            crate::classfx::amazon::VALKYRIE,
        ] {
            for clip in ["bow_cast", "1ht_cast", "hth_cast"] {
                assert!(
                    crate::classfx::amazon::release(ama_sc, clip, 2.0).is_some(),
                    "Amazon SC skill {ama_sc} missing AMSC release for {clip}"
                );
            }
        }

        // 3. Priority 3: Barbarian (Find Potion 131, Find Item 142, Grim Ward 150, Shout 138, BO 149, BC 155, Leap dust)
        // and Assassin (Fire Blast 251, Psychic Hammer 253, Shock Web 256, BoS 258, Blade Fury 266, Fade 267,
        // Dragon Tail 270, Mind Blast 273, Dragon Flight 275, Blade Shield 277, Phoenix Strike 280).
        for id in [131u32, 138, 142, 149, 150, 155, 251, 253, 256, 258, 266, 267, 270, 273, 275, 277, 280] {
            assert!(
                plan_map.get(&id).is_some_and(|r| r.is_ok()),
                "Barbarian/Assassin skill {id} plan failed: {:?}",
                plan_map.get(&id)
            );
        }
        assert!(overlay_clock(&read, "dust").unwrap().owner_seconds() > 0.0, "Leap landing dust OverlayClock");

        // 4. Verify OverlayClock for every non-empty castoverlay across all 4 classes.
        let mut checked_overlays = std::collections::BTreeSet::new();
        for r in &skills {
            if !matches!(r.get("charclass").map(String::as_str), Some("pal" | "ama" | "bar" | "ass")) {
                continue;
            }
            if let Some(cov) = r.get("castoverlay").map(|s| s.trim()).filter(|s| !s.is_empty()) {
                if checked_overlays.insert(cov.to_owned()) {
                    let clk = overlay_clock(&read, cov)
                        .unwrap_or_else(|e| panic!("overlay_clock({cov}) failed: {e}"));
                    assert!(clk.owner_seconds() > 0.0, "overlay_clock({cov}) returned 0s");
                }
            }
        }

        // 5. Verify AnimData FCR breakpoints for Paladin (PASC*), Amazon (AMSC*), Barbarian (BASC*), Assassin (AISC*).
        let tables = crate::attack::ModeTables::read(&read).expect("ModeTables");
        for &(class, skill, stance, slow_fcr, fast_fcr, expected_fast, label) in &[
            (3u8, 101u32, "1hs", 0u32, 125u32, 9u32, "Paladin Holy Bolt (PASC1HS)"),
            (3, 112, "1hs", 0, 125, 9, "Paladin Blessed Hammer (PASC1HS)"),
            (3, 117, "1hs", 0, 125, 9, "Paladin Holy Shield (PASC1HS)"),
            (3, 121, "1hs", 0, 125, 9, "Paladin Fist of the Heavens (PASC1HS)"),
            (0, 8, "bow", 0, 152, 11, "Amazon Inner Sight (AMSCBOW)"),
            (0, 17, "bow", 0, 152, 11, "Amazon Slow Missiles (AMSCBOW)"),
            (0, 28, "bow", 0, 152, 11, "Amazon Decoy (AMSCBOW)"),
            (0, 32, "bow", 0, 152, 11, "Amazon Valkyrie (AMSCBOW)"),
            (4, 138, "1hs", 0, 105, 8, "Barbarian Shout (BASC1HS)"),
            (4, 149, "1hs", 0, 105, 8, "Barbarian Battle Orders (BASC1HS)"),
            (4, 155, "1hs", 0, 105, 8, "Barbarian Battle Command (BASC1HS)"),
            (4, 131, "1hs", 0, 105, 8, "Barbarian Find Potion (BASC1HS)"),
            (4, 142, "1hs", 0, 105, 8, "Barbarian Find Item (BASC1HS)"),
            (4, 150, "1hs", 0, 105, 8, "Barbarian Grim Ward (BASC1HS)"),
            (6, 258, "1hs", 0, 102, 10, "Assassin Burst of Speed (AISC1HS)"),
            (6, 264, "1hs", 0, 102, 10, "Assassin Cloak of Shadows (AISC1HS)"),
            (6, 267, "1hs", 0, 102, 10, "Assassin Fade (AISC1HS)"),
            (6, 273, "1hs", 0, 102, 10, "Assassin Mind Blast (AISC1HS)"),
            (6, 277, "1hs", 0, 102, 10, "Assassin Blade Shield (AISC1HS)"),
            (6, 278, "1hs", 0, 102, 10, "Assassin Venom (AISC1HS)"),
        ] {
            let t0 = tables.spell_timing_with_fallback(class, skill, stance, Some(slow_fcr))
                .unwrap_or_else(|| panic!("{label} FCR {slow_fcr} missing"));
            let t1 = tables.spell_timing_with_fallback(class, skill, stance, Some(fast_fcr))
                .unwrap_or_else(|| panic!("{label} FCR {fast_fcr} missing"));
            assert_eq!(t1.cycle_ticks, expected_fast, "{label}: FCR {fast_fcr} expected {expected_fast}t");
            assert!(
                t1.cycle_ticks < t0.cycle_ticks,
                "{label}: FCR {fast_fcr} ({}t) must be faster than FCR {slow_fcr} ({}t)",
                t1.cycle_ticks, t0.cycle_ticks
            );
        }
    }
}
