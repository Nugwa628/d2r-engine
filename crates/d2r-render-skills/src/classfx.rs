//! classes slice 3: the cast effects of every non-Sorceress class skill through cast's table chain.
//!
//! When hero classes are enabled, cast packs, binds and plays one plan
//! per active skill of every class other than the Sorceress (her list, the approved ports and the castapi
//! registry stay as they are). Nothing per skill is typed in: every field comes from the installed tables through the
//! functions cast already uses for the Sorceress (generic path, NEW WORK for these classes, human approval none):
//! - missile: [`cast::plan`] (srvdofunc 0 = classic default missile, 22 = ring; everything else names its
//!   missing item, e.g. `srvdofunc 1 not ported`);
//! - caster overlay: skills.txt `castoverlay` -> overlay.txt row -> `data/hd/overlays/<Character lower case>/<overlay>.json`
//!   (the castoverlay folder rule, HYPOTHESIS: the Character column names the HD folder, e.g. `Necro`) -> its one
//!   eligible program after matching any sourceSkill to the internal skill name, played to the cast clip end
//!   (cast `caster_fx`, the approved Sorceress caster overlay rule, PORT);
//! - a skill with a caster overlay and no missile plays the overlay alone (program-less plan, as casteronly);
//! - release point: the class's own `combined.timelines` (`data/hd/character/player/<class lower case>/animation/`,
//!   the classes path rule) through [`timelines`] (cast HOOK in place of the Sorceress timelines).
//!
//! - self-state skills (slice 3b): a row with `aurastate`, a cast animation, no `summon`, whose states.txt row names
//!   `overlay1` or `castoverlay` (warcries, armors, Quickness, Fade, Blade Shield, ...) plays the sorccold state
//!   chain: overlay1 on the caster for the auralencalc duration (via eval_skill_calc_env), castoverlay once at the start
//!   (`plan_of_buff` / `units_of_buff`, PORT of the Sorceress armor rule; overlays through the overlay.txt
//!   folder rule above). The skill answers through the castapi registry lookup ([`class_skill`], cast HOOK in
//!   `lookup_skill`). Hit overlays of these states are not drawn (listed).
//! - Clipless auras use the selected right-hand skill to start and end the caster's state overlays.
//!   `states.txt` can put the only HD program in a back layer, so all four overlay columns are read.
//! - Shared curses apply the state art to nearby enemy targets through `auratargetstate`.
//!
//! With hero classes disabled, cast skips the class plans and their pack key.
use crate::map_particles::cast::warlock_hex::{Enchantment, Hex};
use crate::map_particles::castapi::castoverlay::{overlay_programs_for_skill, OVERLAY_TXT};
use crate::map_particles::castapi::diabclip::clip_plan;
use crate::map_particles::cast::{self, int, json_of, tsv_rows, CasterPlan, MissilePlan, Read, SKILLS_TXT};
use crate::map_particles::castapi::state::{duration_frames, plan_of_buff, state_group, state_group_on, units_of_buff, BuffPlan, RECAST, STATES_TXT, StateGroup};
use crate::map_particles::castapi::{CastInput, CastSkill, CastTicker, EffectUnit};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

mod aura;
pub mod paladin_aura;
#[cfg(feature = "map-viewer")]
pub mod prayer;
#[cfg(feature = "map-viewer")]
pub mod sanctuary;
#[cfg(feature = "map-viewer")]
pub mod damage_aura;
#[cfg(feature = "map-viewer")]
pub mod paladin_might;
#[cfg(feature = "map-viewer")]
pub mod paladin_resistance;
#[cfg(feature = "map-viewer")]
pub mod paladin_thorns;
mod basic_shout;
mod bone_spirit;
pub mod bone_armor;
pub mod holy_shield;
pub(crate) mod bone_spear;
mod battle_cry;
mod battle_cry_presentation;
mod poison_nova;
pub mod poison_dagger;
pub mod jab;
mod weaken;
pub mod ring_presentation;
pub mod barbarian_warcries;
pub mod corpse_explosion;
pub mod poison_explosion;
pub mod war_cry_presentation;
pub mod war_cry_trace;
mod transformed_melee;
mod rabies_spread;
mod rabies_visual;
mod grim_ward; // Grim Ward totem, client do 41 (D2R_GRIM_WARD=0 off)
pub mod double_throw; // Double Throw thrown weapons, one per hand release (D2R_DOUBLE_THROW=0 off)
pub mod throw; // melee: Throw (2) potion flights and their range-end hit (D2R_THROW_POTION=0 off)
pub mod amazon; // Amazon Multiple Shot / Charged Strike / Poison + Plague Javelin client do ports (D2R_AMAZON=0 off)
pub mod assassin; // Assassin Fire Blast / Shock Web lobs and Blade Fury charge blades (D2R_ASSASSIN=0 off)
pub mod necro; // Necromancer connected Corpse/Poison Explosion, Poison Nova, Raise Skeleton/Mage/Revive corpse bursts (D2R_NECRO=0 off)
pub mod paladin; // Paladin connected Sacrifice (96) blood1 & Fist of the Heavens (121) sky strike + radial bolts (D2R_PALADIN=0 off)
pub mod warlock_fire; // Warlock fire skills: Blood Boil (380), Ring of Fire (394), Sigil: Rancor (396), Flame Wave (398), Apocalypse (401) (D2R_WARLOCK_FIRE=0 off)
pub mod warlock_blades; // Warlock blade skills: Echoing Strike (388), Blade Warp (390), Cleave (391), Mirrored Blades (392) (D2R_WARLOCK_BLADES=0 off)
pub mod warlock_eldritch; // Warlock Sigil, Chaos & Eldritch skills: Engorge (379), Sigil: Lethargy (393), Miasma Chains (399), Sigil: Death (400), Abyss (402) (D2R_WARLOCK_ELDRITCH=0 off)
mod charge_overlay; // Feral Rage / Maul charge overlays (states setfunc 16)
mod fire_claws_hit; // Fire Claws srvoverlay fire_hit on a successful hit
mod leech_overlay; // SUNITDMG steallife / stealmana overlays on the attacker (D2R_LEECH_OVERLAY=0 off)
pub mod s1_objfx; // Summon / wereform skill1 timeline object effects (D2R_S1_OBJFX=0 off)
pub mod summon_body; // Raven / Spirit Wolf / Fenris / Grizzly body effect entity (D2R_SUMMON_BODY_FX=0 off)
pub mod spirit_aura_overlay; // Oak Sage / Heart of Wolverine / Spirit of Barbs target state overlay2
mod target_state;
mod timing;
mod shock_wave;
mod volcano;
pub mod blessed_hammer;
pub(crate) mod fist_of_heavens;
pub(crate) mod holy_bolt;
pub mod fire_ball;
pub mod fire_bolt;
pub(crate) mod ice_bolt;
pub(crate) mod frost_nova;
pub(crate) mod ice_blast;
pub(crate) mod glacial_spike;
pub mod magic_arrow;
pub mod fire_arrow;
pub(crate) mod blaze;
pub mod fire_wall;
pub(crate) mod nova;
pub(crate) mod lightning;
pub mod chain_lightning;
pub mod teleport;
pub(crate) mod charged_bolt;
pub(crate) mod charged_bolt_path;
pub(crate) mod charged_bolt_hit;
pub(crate) mod frozen_armor;
pub(crate) mod shiver_armor;
pub(crate) mod inferno;
pub(crate) mod static_field;
pub(crate) mod inner_sight;
pub mod telekinesis;
pub mod warmth;
mod molten_boulder;
pub(crate) mod critical_strike;
pub(crate) mod teeth;
pub(crate) mod necro_curse;
pub(crate) mod bind_oath;
pub(crate) mod psychic_ward;
#[cfg(feature = "map-viewer")]
pub(crate) mod sigils;
mod life_tap;
use aura::AuraPlan;
use target_state::TargetStatePlan;

pub const PLAYERCLASS_TXT: &str = "data/global/excel/playerclass.txt";

/// Installed cast charge in 1/256 mana. The active player policy decides affordability.
pub fn cast_mana_cost256(row: &BTreeMap<String, String>, rank: i32) -> Result<i32, String> {
    let mut cost_row = row.clone();
    for field in ["lvlmana", "minmana"] {
        if row.get(field).is_none_or(|value| value.trim().is_empty()) {
            cost_row.insert(field.into(), "0".into());
        }
    }
    Ok(transformed_melee::ManaCost::parse(&cost_row)?.cost256(rank))
}

/// Class skill plans follow the same switch as the playable hero roster.
pub fn on() -> bool {
    crate::classes::on()
}

/// Whether skill `id` still carries its retail rows, so the hardcoded presentation of that id applies.
fn retail(id: u32) -> bool {
    d2r_assets::skill_identity::retail(id)
}

/// A start-class request enables the extended skill-test HUD and replay controls.
pub fn skill_test() -> bool {
    on() && std::env::var(crate::classes::START_ENV).is_ok_and(|v| !v.trim().is_empty())
}

pub fn sweep_on() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| skill_test() && std::env::var("D2R_SKILLTEST_SWEEP").is_ok_and(|value| value == "1"))
}

/// Sweep receipt of the admitted Fire Bolt trail lights (light1124 records), after the cast lights of a frame.
pub fn cast_light_receipt(sources: &crate::map_lights::MapLightSources, frame: u64) {
    if sweep_on() && fire_bolt::on() {
        fire_bolt::light_receipt(&sources.points, frame);
    }
}

/// Normal play and skill-test share the prepared class skill entry.
pub fn params() -> String {
    if on() {
        // The Amazon / Assassin ports change the prepared class plans (and their refusals), so they key the entry.
        format!(" classes aura curse cast-coverage shockwave rabies-overlay war-cry-travel warcry-recipient-overlays battle-cry poison-nova corpse-explosion volcano-children necro-teeth necro-curse-area necro-curse-events bone-spirit poison-dagger-contact poison-explosion corpse-explosion-size74 bone-armor bone-spear-mask19 smite-stun97 holy-shield-hsh117-standard molten-boulder229 molten-boulder229-fragments blessed-hammer112 sanctuary-area blessed-hammer-shell-color112 conversion druid-spirit-body grim-ward fist-of-heavens121b source-skill-overlays eldritch-blast-state221{}{}{}{}{}",
            if amazon::on() { " amazon-ports-c" } else { "" },
            if assassin::on() { if assassin::standard_on() { " assassin-ports-c assassin-standard-b" } else { " assassin-ports-c" } } else { "" },
            if assassin::blade_sentinel_fx_on() { " blade-sentinel-fx" } else { "" },
            if crate::map_particles::castapi::trap::on() { " trap-missiles" } else { "" },
            if necro::on() { " necro-connected" } else { "" })
            + if warlock_fire::on() { " warlock-fire-v1" } else { "" }
            + if warlock_blades::on() { " warlock-blades-v1" } else { "" }
            + if warlock_eldritch::on() { " warlock-eldritch-v1" } else { "" }
            + if war_cry_presentation::leap_dust_on() { " leap-dust-pack" } else { "" }
            + if crate::host_kind::cast_catalogue() { " psychic-ward-state206 hex-confirmed-states consume-state208 engorge-caster379" } else { "" }
    } else {
        String::new()
    }
}

pub const CLASSFX_POLICY: &str = "classes generic class cast: cast table chain (plan srvdofunc 0 / 22 missiles, castoverlay through overlay.txt Character folder HYPOTHESIS, release point from the class's own combined.timelines) for a non-Sorceress class skill; NEW WORK, human approval none";

/// One class's timelines per skill id (filled by [`class_plans`] at the viewer start).
static TIMELINES: Mutex<BTreeMap<u32, Arc<Value>>> = Mutex::new(BTreeMap::new());

const BIND_DEMON_OVERLAY: &str = "warlock_shadow_cast_2";
static BIND_DEMON_OPENING: Mutex<Option<[[f32; 3]; 2]>> = Mutex::new(None);

/// The companion channel calls this after admitting and charging a new Bind Demon opening.
pub(crate) fn bind_demon_opened(origin: [f32; 3], target: [f32; 3]) {
    if on() {
        *BIND_DEMON_OPENING.lock().unwrap_or_else(|p| p.into_inner()) = Some([origin, target]);
    }
}

pub(crate) fn bind_demon_overlay_pending() -> bool {
    BIND_DEMON_OPENING.lock().unwrap_or_else(|p| p.into_inner()).is_some()
}

pub(crate) fn take_bind_demon_opening() -> Option<[[f32; 3]; 2]> {
    BIND_DEMON_OPENING.lock().unwrap_or_else(|p| p.into_inner()).take()
}

fn bind_demon_plan(
    read: Read,
    skill: &BTreeMap<String, String>,
    overlays: &[BTreeMap<String, String>],
) -> Result<MissilePlan, String> {
    let overlay = skill.get("prgoverlay").filter(|name| name.as_str() == BIND_DEMON_OVERLAY)
        .ok_or("Bind Demon has no recognized opening overlay")?;
    let frames = overlays.iter().find(|row| row.get("overlay") == Some(overlay))
        .and_then(|row| int(row, "*Frames")).filter(|&frames| frames > 0)
        .ok_or("Bind Demon opening overlay has no source frame count")?;
    let caster = named_overlay(read, overlay, overlays)?;
    let mut plan = clip_plan(crate::classes::BIND_DEMON, "Bind Demon", "", 0.);
    plan.range_frames = frames as f32;
    plan.caster = Some(caster);
    Ok(plan)
}

/// One status line per class skill (what plays, or the missing item), filled with the timelines.
static STATUS: Mutex<BTreeMap<u32, String>> = Mutex::new(BTreeMap::new());

/// The skill-test status of a class skill ("missile x -> program; caster overlay y" or "WITHHELD (...)"); None for
/// Sorceress / Diablo skills and outside the skill-test mode.
pub fn status(skill: u32) -> Option<String> {
    STATUS.lock().ok()?.get(&skill).cloned()
}

/// Unhandled class hit callbacks cannot fall through to generic test damage.
pub fn unsupported_hit(skill: u32, handler: u16) -> bool {
    let retail = retail(skill);
    if retail && matches!(skill, holy_bolt::ID | fist_of_heavens::ID) && handler == holy_bolt::HIT {
        return !holy_bolt::installed();
    }
    if retail && skill == volcano::ID {
        // The client-only fire overlay shares the parent and pool collision type. Volcano needs
        // distinct source receivers before any of the three can use the generic damage path.
        return true;
    }
    if retail && skill == bone_spirit::ID {
        return true; // Do7/Hit10 has a bound-unit check in its own flight.
    }
    if retail && skill == molten_boulder::ID && matches!(handler, 47 | 48) {
        return true; // The Boulder ticker owns these contacts and the continuation.
    }
    handler != 0 && d2r_game::missile_unit_hit::known_srv_hit_return(handler, 1).is_none()
        && STATUS.lock().is_ok_and(|status| status.contains_key(&skill))
}

pub(crate) fn skip_generic_contacts(skill: u32, missile: &str) -> bool {
    retail(skill) && matches!((skill, missile),
        (molten_boulder::ID, molten_boulder::FRAGMENT) | (blessed_hammer::ID, blessed_hammer::MISSILE))
}

/// Hitend adapter for installed class missiles with the physical stun callback.
pub(crate) fn physical_stun_unit_hit(registry: &mut crate::map_units::UnitRegistry, unit: crate::map_units::UnitId, skill: &str, missile: &str) -> Option<bool> {
    if !on() {
        return None;
    }
    // CL1.skill-41: a player Inferno flame takes the table range with the installed Warmth synergy.
    if retail(inferno::ID)
        && let Some(dealt) = inferno::unit_hit(registry, unit, skill, missile)
    {
        return Some(dealt);
    }
    // CL1.skill-6: a Magic Arrow hit rolls its to-hit, the bow + skill physical and the dl12 magic part.
    if retail(magic_arrow::ID)
        && let Some(dealt) = magic_arrow::unit_hit(registry, unit, skill, missile)
    {
        return Some(dealt);
    }
    // CL1.skill-7: a Fire Arrow hit rolls its to-hit, the bow physical, the skill fire and the dl12 fire part.
    if retail(fire_arrow::ID)
        && let Some(dealt) = fire_arrow::unit_hit(registry, unit, skill, missile)
    {
        return Some(dealt);
    }
    let (id, missile_id, event) = match (skill, missile) {
        ("Shock Wave", "shockwave") => (shock_wave::ID, 511, "shock"),
        (basic_shout::SKILL, basic_shout::MISSILE) => (basic_shout::WAR_CRY, basic_shout::MISSILE_ID, "war cry"),
        _ => return None,
    };
    if !retail(id) {
        return None;
    }
    let Some(level) = registry.damage_tables().map(|tables| tables.level) else { return Some(false) };
    let payload = if id == shock_wave::ID { shock_wave::hit(level, skill, missile) } else { basic_shout::hit(level) };
    let Some((range256, stun_frames)) = payload else { return Some(false) };
    let applied = registry.stun(unit, stun_frames);
    let result = registry.damage_physical_table(unit, skill, Some(missile), range256);
    let accepted = result != crate::map_units::UnitHitResult::NoUnit;
    if sweep_on() {
        let mut receipt = serde_json::json!({
            "unit": unit, "skill": id, "missile": missile_id, "accepted": accepted,
            "damage_level": level, "cast_level": if id == shock_wave::ID { cast::SKILL_LEVEL } else { level },
            "range256": range256,
            "stun_frames": stun_frames, "stun_applied": applied, "stunned_until": registry.stunned_until(unit),
        });
        if id == basic_shout::WAR_CRY {
            receipt["registry_tick"] = registry.frame.into();
        }
        println!("906 classes {event} hit {receipt}");
    }
    Some(accepted)
}

/// Peer effects that wait for a target and join a playing action at its current clip time.
pub fn warlock_peer_needs_aim(skill: u32) -> bool {
    use warlock_blades::{BLADE_WARP, MIRRORED_BLADES};
    use warlock_eldritch::{ABYSS, MIASMA_CHAINS};
    matches!(skill, BLADE_WARP | MIRRORED_BLADES | MIASMA_CHAINS | ABYSS)
}

/// The Warlock's generic cast and Cleave both bind different clips per weapon family.
pub(crate) fn warlock_peer_needs_hands(skill: u32) -> bool {
    use warlock_blades::{CLEAVE, ECHOING_STRIKE};
    warlock_peer_needs_aim(skill) || matches!(skill, ECHOING_STRIKE | CLEAVE)
}

/// The timelines of the class that owns `skill`; None for the Sorceress and Diablo
/// (cast's own timelines apply).
pub fn timelines(skill: u32) -> Option<Arc<Value>> {
    TIMELINES.lock().ok()?.get(&skill).cloned()
}

/// The HD clip rate of a transformed melee strike cast by the actor
/// of `entity` (None = rate 1), and why.
pub fn transformed_action_rate(skill: u32, entity: &str, clip: &str, clip_s: f32) -> Option<(f32, String)> {
    if !retail(skill) {
        return None;
    }
    transformed_melee::action_rate(skill, entity, clip, clip_s)
}

/// A class state can use a legacy cast action when its installed HD clip names no release point.
pub fn state_action(skill: u32, clip: &str, clip_s: f32) -> Option<(cast::Release, String)> {
    let retail = retail(skill);
    if retail && skill == blessed_hammer::ID {
        return blessed_hammer::release(clip, clip_s);
    }
    if retail && skill == shock_wave::ID {
        return shock_wave::release(clip, clip_s);
    }
    if rabies_waits_for_carrier(skill) {
        return transformed_melee::rabies_release(clip, clip_s);
    }
    // The Whirlwind clip names no release point. SKILLS_SrvSt38_Whirlwind is the skill's
    // start function (redivivus SkillBar.cpp, legacy code reconstruction): the state and its overlay begin at the
    // action start. `D2R_BARB_STATE=0` restores the withhold.
    if retail && skill == 151 && clip.ends_with("_whirlwind") && crate::map_particles::castapi::state::barb_state::on() {
        return Some((cast::Release { time: 0.0, bone: String::new(), offset: [0.; 3] },
            format!("{clip}: SKILLS_SrvSt38_Whirlwind sets the state at the action start (redivivus SkillBar.cpp, legacy code reconstruction); no release point needed")));
    }
    // The Druid ports (registry and class skills) take the installed strike release on a form
    // clip, else the legacy AnimData action tag of the clip's mode (the Druid HD clips name no release point).
    if retail && (crate::map_particles::castapi::druid::registry_skill(skill).is_some() || (class_skill(skill).is_some() && transformed_melee::form_strike_release(skill, clip, clip_s).is_some())) {
        return transformed_melee::form_strike_release(skill, clip, clip_s)
            .or_else(|| sequence_step_release(skill, clip, clip_s))
            .or_else(|| timing::for_state(skill, clip, clip_s))
            .or_else(|| timing::druid_action(skill, clip, clip_s));
    }
    // move / ord29: Grim Ward (150, client do 41), Find Potion (131, client do 38), Find Item (142, client do 40)
    // run at the Barbarian SC action frame (`BASC<STANCE>`, tick 9).
    if retail && grim_ward::skill(skill).is_some() {
        return timing::sc_action("bar", clip, clip_s);
    }
    // Charged Strike's client do 19 runs at the A1 action frame (the Amazon melee clips name no release point).
    if retail {
        if let Some(r) = amazon::release(skill, clip, clip_s).or_else(|| paladin::release(skill, clip, clip_s)).or_else(|| warlock_blades::release(skill, clip, clip_s)) {
            return Some(r);
        }
    }
    class_skill(skill)?;
    timing::for_state(skill, clip, clip_s)
}

/// druid: an SQ skill (Arctic Blast 230: seqtrans SQ) whose cast clip `<pose>_<mode>` has no release point but a
/// `StartUnitSkillStep {skill, 1}` event: that event starts the `<pose>_sequence` clip, whose `AnimationReleasePoint`
/// (Arctic Blast: 0.0 s on R_weapon_attach) is then the release. Both events from the installed combined.timelines
/// (SOURCE); the release at the step time is the HD order of those two events (HYPOTHESIS: no classic sequence-table
/// frame is read).
fn sequence_step_release(skill: u32, clip: &str, clip_s: f32) -> Option<(cast::Release, String)> {
    let timelines = timelines(skill)?;
    let at = crate::map_avatar::unit_skill_step_at(&timelines, clip, skill, 1)?;
    let pose = clip.split('_').next()?;
    let preferred = format!("{pose}_sequence");
    let (sequence, inner) = match cast::clip_release(&timelines, &preferred) {
        Ok(inner) => (preferred, inner),
        Err(_) if pose != "hth" => ("hth_sequence".to_string(), cast::clip_release(&timelines, "hth_sequence").ok()?),
        Err(_) => return None,
    };
    let time = at + inner.time;
    (time <= clip_s).then(|| (cast::Release { time, bone: inner.bone.clone(), offset: inner.offset },
        format!("{clip} StartUnitSkillStep {{{skill}, 1}} at {at:.4} s starts {sequence}, AnimationReleasePoint {:.3} s on {} (combined.timelines); sequence-step release HYPOTHESIS", inner.time, inner.bone)))
}

/// A class ring is centered on the caster and can use the same source action timing as a state.
pub fn ring_action(skill: u32, clip: &str, clip_s: f32) -> Option<(cast::Release, String)> {
    timing::for_state(skill, clip, clip_s)
}

/// A class skill that plays here: (skill id, class code) of the rows [`class_plans`] admits.
pub fn class_skill_rows(skills: &[BTreeMap<String, String>]) -> Vec<(u32, String, String)> {
    skills
        .iter()
        .filter_map(|s| {
            let class = s.get("charclass").map(|c| c.trim()).filter(|c| !c.is_empty() && *c != "sor")?;
            if int(s, "passive") == Some(1) {
                return None;
            }
            let id = u32::try_from(int(s, "*Id")?).ok()?;
            Some((id, class.to_string(), s.get("skill").cloned().unwrap_or_default()))
        })
        .collect()
}

/// The caster overlay of a non-Sorceress skills.txt row: `Ok(None)` = the row names none.
pub fn class_caster(read: Read, s: &BTreeMap<String, String>, overlays: &[BTreeMap<String, String>]) -> Result<Option<CasterPlan>, String> {
    let Some(overlay) = s.get("castoverlay").map(|v| v.trim()).filter(|v| !v.is_empty()) else { return Ok(None) };
    let (mut plan, filtered_entity) = resolve_overlay(read, overlay, overlays, s.get("skill").map(String::as_str))?;
    // CasterPlan::bundle_key uses the overlay label alone. Different programs from the
    // same definition must not write the same pack. State packs already use the state name.
    if let Some(index) = filtered_entity {
        plan.overlay = format!("{overlay}-entity{index}");
    }
    Ok(Some(plan))
}

/// An overlay.txt overlay by name -> its HD definition (Character folder) -> its primary program.
pub fn named_overlay(read: Read, overlay: &str, overlays: &[BTreeMap<String, String>]) -> Result<CasterPlan, String> {
    resolve_overlay(read, overlay, overlays, None).map(|(plan, _)| plan)
}

pub(super) fn named_overlay_programs(
    read: Read,
    overlay: &str,
    overlays: &[BTreeMap<String, String>],
) -> Result<(String, Vec<crate::map_particles::entity_vfx::EntityVfx>), String> {
    let (definition, programs, _) = resolve_overlay_vfx(read, overlay, overlays, None)?;
    Ok((definition, programs))
}

fn resolve_overlay(
    read: Read,
    overlay: &str,
    overlays: &[BTreeMap<String, String>],
    source_skill: Option<&str>,
) -> Result<(CasterPlan, Option<usize>), String> {
    let (definition, mut programs, filtered_entity) = resolve_overlay_vfx(read, overlay, overlays, source_skill)?;
    let selected = programs.swap_remove(0);
    let plan = CasterPlan {
        overlay: overlay.to_string(),
        definition,
        program: selected.program,
        offset: selected.offset,
        hard_kill_on_destroy: selected.hard_kill,
    };
    Ok((plan, filtered_entity))
}

fn resolve_overlay_vfx(
    read: Read,
    overlay: &str,
    overlays: &[BTreeMap<String, String>],
    source_skill: Option<&str>,
) -> Result<(String, Vec<crate::map_particles::entity_vfx::EntityVfx>, Option<usize>), String> {
    let o = overlays.iter().find(|r| r.get("overlay").is_some_and(|n| n.eq_ignore_ascii_case(overlay))).ok_or(format!("castoverlay {overlay}: overlay.txt has no row"))?;
    let ch = o.get("Character").map(|c| c.trim()).filter(|c| !c.is_empty()).ok_or(format!("castoverlay {overlay}: overlay.txt row has no Character folder"))?;
    let (definition, def) = crate::map_particles::entity_vfx::load_overlay_json(read, ch, overlay)?;
    let (programs, filtered_entity) = overlay_programs_for_skill(&def, &definition, source_skill)?;
    for selected in &programs {
        crate::map_particles::castapi::state::note_hard_kill(&selected.program, selected.hard_kill);
    }
    Ok((definition, programs, filtered_entity))
}

/// A self-state skill row (slice 3b rule): `aurastate` set, a cast animation, no `summon`, and the state's
/// states.txt row names `overlay1` or `castoverlay`.
pub fn is_state_skill(s: &BTreeMap<String, String>, states: &[BTreeMap<String, String>]) -> bool {
    let has = |r: &BTreeMap<String, String>, k: &str| r.get(k).is_some_and(|v| !v.trim().is_empty());
    let Some(state) = s.get("aurastate").map(|v| v.trim()).filter(|v| !v.is_empty()) else { return false };
    if !has(s, "anim") || has(s, "summon") {
        return false;
    }
    states.iter().find(|r| r.get("state").is_some_and(|v| v.eq_ignore_ascii_case(state))).is_some_and(|r| has(r, "overlay1") || has(r, "castoverlay"))
}

/// The state chain of a class state skill (`buff_plan` with the overlay.txt folder rule; no hit overlays).
pub fn class_buff_plan(read: Read, id: u32, s: &BTreeMap<String, String>, states: &[BTreeMap<String, String>], overlays: &[BTreeMap<String, String>], caster: &Result<Option<CasterPlan>, String>) -> Result<BuffPlan, String> {
    buff_assets(read, id, s, states, overlays, caster, duration_frames(s)?)
}

fn buff_assets(
    read: Read,
    id: u32,
    s: &BTreeMap<String, String>,
    states: &[BTreeMap<String, String>],
    overlays: &[BTreeMap<String, String>],
    caster: &Result<Option<CasterPlan>, String>,
    (frames, formula): (i32, String),
) -> Result<BuffPlan, String> {
    let name = s.get("skill").cloned().unwrap_or_default();
    let state = s.get("aurastate").map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).ok_or(format!("{name}: no aurastate"))?;
    let st = states.iter().find(|r| r.get("state").is_some_and(|v| v.eq_ignore_ascii_case(&state))).ok_or(format!("states.txt has no row {state}"))?;
    let named = |col: &str| -> Result<Option<CasterPlan>, String> {
        match st.get(col).map(|v| v.trim()).filter(|v| !v.is_empty()) {
            Some(o) => resolve_overlay(read, o, overlays, Some(&name))
                .map(|(plan, _)| Some(plan))
                .map_err(|e| format!("states {col}: {e}")),
            None => Ok(None),
        }
    };
    let (overlay, state_cast) = (named("overlay1")?, named("castoverlay")?);
    if overlay.is_none() && state_cast.is_none() {
        return Err(format!("states.txt {state}: no overlay (nothing visible)"));
    }
    let mut not_drawn = Vec::new();
    for col in ["overlay2", "overlay3", "overlay4", "pgsvoverlay", "prgoverlay", "removerlay"] {
        if let Some(v) = st.get(col).filter(|v| !v.is_empty()) {
            not_drawn.push(format!("states {col} {v} (not ported)"));
        }
    }
    if let Some(e) = s.get("auraevent1").filter(|v| !v.is_empty()) {
        not_drawn.push(format!("skills auraevent1 {e} hit overlays (not ported for class skills)"));
    }
    let (caster, caster_withheld) = match caster {
        Ok(c) => (c.clone(), None),
        Err(e) => (None, Some(e.clone())),
    };
    Ok(BuffPlan { skill: id, name, state, overlay, state_cast, caster, caster_withheld, frames, formula, not_drawn, hit: None })
}

/// Druid Fissure & Vine programs whose `Diablo_Standard_Mesh` renderers draw their models
/// through the standard-body PBR route (else packed flat white).
pub(crate) const DRUID_STANDARD_PROGRAMS: [&str; 11] = [
    "data/hd/vfx/particles/missiles/expansion_eruption_crack/vfx_expansion_eruption_crack.particles",
    "data/hd/vfx/particles/missiles/expansion_pod_neutral_1/vfx_vine_beast_neutral1.particles",
    "data/hd/vfx/particles/missiles/expansion_pod_walk_1/vfx_vine_beast_walk1.particles",
    "data/hd/vfx/particles/missiles/expansion_pod_walk_2/vfx_vine_beast_walk2.particles",
    "data/hd/vfx/particles/missiles/expansion_pod_attack_1/vfx_vine_beast_attack1.particles",
    "data/hd/vfx/particles/missiles/expansion_pod_death_1/vfx_vine_beast_death.particles",
    "data/hd/vfx/particles/missiles/expansion_vines/vfx_expansion_vines_trail.particles",
    "data/hd/vfx/particles/missiles/expansion_vines_death/vfx_expansion_vines_death.particles",
    // druid-skills2 (CL1.skill-222/231/241): the pod fade-out programs carry the same vine_beast.model Standard
    // renderer (installed census druid_probe: packed, they drew the DirtShape and vine_beastShape parts with
    // white.texture, the white ground shapes of the connected cast run).
    "data/hd/vfx/particles/missiles/expansion_pod_neutral_fade_out/vfx_vine_beast_neutral_fadeout.particles",
    "data/hd/vfx/particles/missiles/expansion_pod_walk_1/vfx_vine_beast_walk1_fade.particles",
    "data/hd/vfx/particles/missiles/expansion_pod_walk_2/vfx_vine_beast_walk2_fade.particles",
];

/// Assassin, Necromancer & Druid port programs whose `Diablo_Standard_Mesh` renderers draw their models
/// through the standard-body PBR route (else packed flat white or omitted).
pub(crate) fn standard_routed(source: &str) -> bool {
    on()
        && ((assassin::on()
            && assassin::standard_on()
            && assassin::STANDARD_PROGRAMS.iter().any(|p| p.eq_ignore_ascii_case(source)))
            || (necro::on()
                && source.eq_ignore_ascii_case("data/hd/vfx/particles/missiles/corpse_explode_guts_poison/vfx_poison_explosion.particles"))
            || DRUID_STANDARD_PROGRAMS.iter().any(|p| p.eq_ignore_ascii_case(source)))
        || crate::map_particles::castapi::andariel::standard_routed(source) // Falling ceiling chunks
}

/// A skill whose plan an Amazon / Assassin port supplies (its table-chain refusal is void).
pub(crate) fn port(skill: u32) -> bool {
    on()
        && retail(skill)
        && (amazon::skill(skill).is_some()
            || assassin::skill(skill).is_some()
            || paladin::skill(skill).is_some()
            || warlock_fire::skill(skill).is_some()
            || warlock_blades::skill(skill).is_some()
            || warlock_eldritch::skill(skill).is_some()
            || matches!(skill, grim_ward::FIND_POTION | grim_ward::FIND_ITEM))
}

/// The retail class skills with a hardcoded presentation.
fn hardcoded_class_skill(skill: u32) -> Option<&'static dyn CastSkill> {
    if skill == shock_wave::ID {
        return Some(&shock_wave::SKILL);
    }
    if skill == teeth::ID {
        return Some(&teeth::SKILL);
    }
    if let Some(k) = grim_ward::skill(skill) {
        return Some(k);
    }
    if skill == double_throw::ID {
        return Some(&double_throw::SKILL);
    }
    if skill == throw::ID {
        return Some(&throw::SKILL);
    }
    if let Some(k) = amazon::skill(skill) {
        return Some(k);
    }
    if let Some(k) = assassin::skill(skill) {
        return Some(k);
    }
    if let Some(k) = necro::skill(skill) {
        return Some(k);
    }
    if let Some(k) = paladin::skill(skill) {
        return Some(k);
    }
    if let Some(k) = warlock_fire::skill(skill) {
        return Some(k);
    }
    if let Some(k) = warlock_blades::skill(skill) {
        return Some(k);
    }
    if let Some(k) = warlock_eldritch::skill(skill) {
        return Some(k);
    }
    if skill == molten_boulder::ID {
        return Some(&molten_boulder::SKILL);
    }
    if skill == blessed_hammer::ID {
        return Some(&blessed_hammer::SKILL);
    }
    if skill == fist_of_heavens::ID {
        return Some(&fist_of_heavens::SKILL);
    }
    if skill == bone_spirit::ID {
        return Some(&bone_spirit::SKILL);
    }
    if skill == bone_spear::ID {
        return Some(&bone_spear::SKILL);
    }
    if skill == rabies_visual::ID {
        return Some(&rabies_visual::SKILL);
    }
    // The charge overlay carrier (D2R_CHARGE_OVERLAY=0 off).
    if let Some(k) = spirit_aura_overlay::skill(skill) {
        return Some(k);
    }
    if let Some(k) = fire_claws_hit::skill(skill) {
        return Some(k);
    }
    if let Some(k) = charge_overlay::skill(skill) {
        return Some(k);
    }
    None
}

/// The class state skills read at the last [`class_plans`] (skill id -> skill; leaked once per id: a bounded
/// set of table rows, the registry hands out `&'static`).
static STATES: Mutex<BTreeMap<u32, &'static ClassState>> = Mutex::new(BTreeMap::new());

/// The class state skill `skill` in the skill-test mode.
pub fn class_skill(skill: u32) -> Option<&'static dyn CastSkill> {
    if !on() {
        return None;
    }
    if retail(skill) {
        if let Some(k) = hardcoded_class_skill(skill) {
            return Some(k);
        }
    }
    let k: &'static ClassState = *STATES.lock().ok()?.get(&skill)?;
    Some(k)
}

pub fn rabies_waits_for_carrier(skill: u32) -> bool {
    retail(skill) && skill == rabies_visual::ID && on() && rabies_visual::ready()
}

pub(crate) fn rabies_ticker_pending() -> bool {
    rabies_visual::pending()
}

pub fn is_transformed_melee(skill: u32) -> bool {
    retail(skill) && transformed_melee::Skill::from_id(skill).is_some()
}

pub fn begin_transformed_melee(skill: u32, form: &str, clip: &str, clip_s: f32, caster: [f32; 3], target: [f32; 3]) {
    if let Some(skill) = transformed_melee::Skill::from_id(skill).filter(|_| retail(skill)) {
        transformed_melee::begin(skill, form, clip, clip_s, caster, target);
    }
}

pub fn interrupt_fury() {
    transformed_melee::interrupt_fury();
}

pub fn is_basic_shout(skill: u32) -> bool {
    retail(skill) && matches!(skill, basic_shout::WAR_CRY | battle_cry::ID)
}

pub fn is_class_ring(skill: u32) -> bool {
    is_basic_shout(skill) || (retail(skill) && skill == poison_nova::ID)
}

pub(crate) const BATTLE_CRY_HIT: u16 = battle_cry::HIT_FUNC;

pub(crate) fn battle_cry_contact(skill: u32, missile_id: i32) -> bool {
    retail(skill) && skill == battle_cry::ID && missile_id == battle_cry::MISSILE_ID && battle_cry::source().is_some()
}

pub(crate) fn uses_delayed_release(skill: u32) -> bool {
    on() && retail(skill) && match skill {
        battle_cry::ID => battle_cry::source().is_some(),
        poison_nova::ID => poison_nova::source().is_some(),
        bone_armor::ID => bone_armor::ready(),
        holy_shield::ID => true,
        poison_dagger::ID => true,
        74 | poison_explosion::ID => true,
        #[cfg(feature = "map-viewer")]
        78 | 88 => true,
        _ if weaken::contains(skill) => weaken::ready(skill),
        crate::classes::BIND_DEMON => true,
        _ => false,
    }
}

/// Delayed-release skills whose connected visual is driven strictly by server state/summon packets
/// (or a dedicated warcry ring) rather than `attach_other` cast presentation.
pub(crate) fn connected_server_only(skill: u32) -> bool {
    retail(skill) && matches!(
        skill,
        battle_cry::ID | bone_armor::ID | holy_shield::ID | poison_dagger::ID | 78 | 88 | crate::classes::BIND_DEMON
    )
}

pub fn class_ring_travel_from_release(skill: u32, missile: &str) -> bool {
    if !on() || !retail(skill) {
        return false;
    }
    matches!((skill, missile),
        (basic_shout::WAR_CRY, basic_shout::MISSILE) | (battle_cry::ID, battle_cry::MISSILE)
            | (poison_nova::ID, poison_nova::MISSILE) | (poison_explosion::ID, poison_explosion::CLOUD)
            | (molten_boulder::ID, molten_boulder::EMERGE) | (blessed_hammer::ID, blessed_hammer::MISSILE))
        // A Fire Bolt release refused for mana creates no firebolt; its TravelSound comes from the released unit only.
        || (fire_bolt::on() && skill == fire_bolt::ID && missile == fire_bolt::MISSILE)
        || (fire_ball::on() && skill == fire_ball::ID && missile == fire_ball::MISSILE)
        || (ice_bolt::on() && skill == ice_bolt::ID && missile == ice_bolt::MISSILE)
        || (frost_nova::on() && skill == frost_nova::ID && missile == frost_nova::MISSILE)
        || (ice_blast::on() && skill == ice_blast::ID && missile == ice_blast::MISSILE)
        || (glacial_spike::on() && skill == glacial_spike::ID && missile == glacial_spike::MISSILE)
        || (nova::on() && skill == nova::ID && missile == nova::MISSILE)
        || (lightning::on() && skill == lightning::ID && missile == lightning::MISSILE)
        || (charged_bolt::on() && skill == charged_bolt::ID && missile == charged_bolt::MISSILE)
        || (magic_arrow::on() && skill == magic_arrow::ID && missile == magic_arrow::MISSILE)
        || (fire_arrow::on() && skill == fire_arrow::ID && missile == fire_arrow::MISSILE)
}

pub(crate) fn action_projectile_class(skill: u32) -> Option<&'static str> {
    if !retail(skill) {
        return None;
    }
    match skill {
        // CL1.skill-8: Inner Sight's SrvDo006 and its rank charge wait for the Amazon SC release point.
        inner_sight::ID if inner_sight::on() => Some("ama"),
        teeth::ID => Some("nec"),
        molten_boulder::ID => Some("dru"),
        blessed_hammer::ID => Some("pal"),
        fire_bolt::ID if fire_bolt::on() => Some("sor"),
        fire_ball::ID if fire_ball::on() => Some("sor"),
        ice_bolt::ID if ice_bolt::on() => Some("sor"),
        frost_nova::ID if frost_nova::on() => Some("sor"),
        ice_blast::ID if ice_blast::on() => Some("sor"),
        glacial_spike::ID if glacial_spike::on() => Some("sor"),
        blaze::ID if blaze::on() => Some("sor"),
        fire_wall::ID if fire_wall::on() => Some("sor"),
        nova::ID if nova::on() => Some("sor"),
        lightning::ID if lightning::on() => Some("sor"),
        charged_bolt::ID if charged_bolt::on() => Some("sor"),
        chain_lightning::ID if chain_lightning::on() => Some("sor"),
        teleport::ID if teleport::on() => Some("sor"),
        frozen_armor::ID if frozen_armor::on() => Some("sor"),
        shiver_armor::ID if shiver_armor::on() => Some("sor"),
        static_field::ID if static_field::on() => Some("sor"),
        magic_arrow::ID if magic_arrow::on() => Some("ama"),
        fire_arrow::ID if fire_arrow::on() => Some("ama"),
        _ => None,
    }
}

pub fn action_projectile_cost(skill: u32) -> Result<i32, &'static str> {
    if !retail(skill) {
        return Err("missing action projectile mana cost");
    }
    match skill {
        inner_sight::ID => inner_sight::release_cost256(),
        teeth::ID => teeth::release_cost256(),
        molten_boulder::ID => molten_boulder::release_cost256(),
        blessed_hammer::ID => blessed_hammer::release_cost256(),
        fire_bolt::ID => fire_bolt::release_cost256(),
        fire_ball::ID => fire_ball::release_cost256(),
        ice_bolt::ID => ice_bolt::release_cost256(),
        frost_nova::ID => frost_nova::release_cost256(),
        ice_blast::ID => ice_blast::release_cost256(),
        glacial_spike::ID => glacial_spike::release_cost256(),
        blaze::ID => blaze::release_cost256(),
        fire_wall::ID => fire_wall::release_cost256(),
        nova::ID => nova::release_cost256(),
        lightning::ID => lightning::release_cost256(),
        charged_bolt::ID => charged_bolt::release_cost256(),
        chain_lightning::ID => chain_lightning::release_cost256(),
        teleport::ID => teleport::release_cost256(),
        frozen_armor::ID => frozen_armor::release_cost256(),
        shiver_armor::ID => shiver_armor::release_cost256(),
        static_field::ID => static_field::release_cost256(),
        magic_arrow::ID => magic_arrow::release_cost256(),
        fire_arrow::ID => fire_arrow::release_cost256(),
        _ => Err("missing action projectile mana cost"),
    }
}

/// Skills opting into the accepted actor action's live release marker.
pub(crate) fn uses_actor_release(skill: u32) -> bool {
    retail(skill) && skill == fire_ball::ID && fire_ball::on()
}

/// A table-chain action projectile's installed charge, paid once by its release-tick build (CL1.skill-36).
pub(crate) fn table_release_cost(skill: u32) -> Result<Option<i32>, &'static str> {
    if !retail(skill) {
        return Ok(None);
    }
    if skill == fire_bolt::ID && fire_bolt::on() {
        return fire_bolt::release_cost256().map(Some);
    }
    if skill == fire_ball::ID && fire_ball::on() {
        return fire_ball::release_cost256().map(Some);
    }
    if skill == ice_bolt::ID && ice_bolt::on() {
        return ice_bolt::release_cost256().map(Some);
    }
    if skill == frost_nova::ID && frost_nova::on() {
        return frost_nova::release_cost256().map(Some);
    }
    if skill == ice_blast::ID && ice_blast::on() {
        return ice_blast::release_cost256().map(Some);
    }
    if skill == glacial_spike::ID && glacial_spike::on() {
        return glacial_spike::release_cost256().map(Some);
    }
    if skill == nova::ID && nova::on() {
        return nova::release_cost256().map(Some);
    }
    if skill == lightning::ID && lightning::on() {
        return lightning::release_cost256().map(Some);
    }
    if skill == magic_arrow::ID && magic_arrow::on() {
        return magic_arrow::release_cost256().map(Some);
    }
    if skill == fire_arrow::ID && fire_arrow::on() {
        return fire_arrow::release_cost256().map(Some);
    }
    Ok(None)
}

/// A class skill's own (cold, freeze) lengths at its damage rank; None =
/// the shared level-1 table.
pub(crate) fn cold_lengths(skill: &str, row: &d2r_game::missile_collision::MissileRow) -> Option<(i32, i32)> {
    retail(ice_bolt::ID).then(|| ice_bolt::cold_lengths(skill, row)).flatten()
        .or_else(|| retail(frost_nova::ID).then(|| frost_nova::cold_lengths(skill, row)).flatten())
        .or_else(|| retail(ice_blast::ID).then(|| ice_blast::cold_lengths(skill, row)).flatten())
}

/// A class skill's own SrvHit13 area radius at its cast rank; None = the shared note.
pub(crate) fn area_radius(skill_id: u32) -> Option<std::result::Result<i32, String>> {
    retail(skill_id).then(|| glacial_spike::area_radius(skill_id)).flatten()
}

/// A class skill's own SrvHit13 freeze / cold length at its cast rank; None = the
/// shared note.
pub(crate) fn area_length(skill_id: u32) -> Option<crate::map_particles::hitend::AreaLength> {
    retail(skill_id).then(|| glacial_spike::area_length(skill_id)).flatten()
}

/// Whether the live pool covers a table-chain release charge (a refusal is receipted in sweeps).
pub(crate) fn table_release_affordable(skill: u32, cost256: i32) -> bool {
    let affordable = crate::map_player_hit::can_afford_cast_mana(cost256) == Some(true);
    if !affordable && sweep_on() {
        let now = crate::map_player_hit::current_player_mana().map(|mana| mana.current256);
        println!("906 classes table release mana refused {}", serde_json::json!({"skill": skill, "cost256": cost256, "mana256": now}));
    }
    affordable
}

/// Charge a table-chain release once after its missiles were built (receipted in sweeps).
pub(crate) fn table_release_pay(skill: u32, cost256: i32) -> bool {
    // CL1.skill-54: a Teleport release holds its cost for the jump (LEGACY: no charge when SrvDo027 returned 0).
    if retail(skill)
        && let Some(held) = teleport::hold(skill, cost256)
    {
        return held;
    }
    let Some((before, after, paid)) = crate::map_player_hit::spend_player_mana(cost256) else { return false };
    if sweep_on() {
        println!("906 classes table release paid {}", serde_json::json!({
            "skill": skill, "cost256": cost256, "paid": paid, "before256": before.current256, "after256": after.current256,
        }));
    }
    // CL1.skill-51: a paid Fire Wall release starts its skill delay (LEGACY ExecuteSkill SetDelay after the costs).
    if paid && retail(skill) && skill == fire_wall::ID {
        fire_wall::paid(cast::clock(f64::NAN));
    }
    paid
}

/// Whether this build of `skill` ends the running instances and tickers of its recast
/// and states.txt group. Every skill: at the press (`!part.release()`). Frozen Armor on this path: at the paid release
/// (SOURCE SKILLS_StartSkill: the mana check precedes SrvDo018, so a refused cast removes nothing).
pub(crate) fn ends_running_now(skill: u32, part: &crate::runcast::Part) -> bool {
    // CL1.skill-50: Shiver Armor is the same SrvDo018 defensive buff (the paid release ends the running armour).
    if retail(skill) && ((skill == frozen_armor::ID && frozen_armor::on()) || (skill == shiver_armor::ID && shiver_armor::on())) {
        return frozen_armor::ends_running_at(part);
    }
    !part.release()
}

pub(crate) fn action_projectile_ticker(skill: u32) -> bool {
    // CL1.skill-40: Frozen Armor's state, defence and hit watch start at the paid release tick.
    // CL1.skill-42: Static Field's one aura pass (the sorclight ticker) starts at the paid release tick.
    // CL1.skill-50: Shiver Armor's state, defence and hit watch start at the paid release tick, as Frozen Armor.
    retail(skill) && (skill == molten_boulder::ID || (skill == frozen_armor::ID && frozen_armor::on()) || (skill == shiver_armor::ID && shiver_armor::on()) || (skill == static_field::ID && static_field::on()))
}

pub fn shout_vocal(class: &str, skill: u32, sound: &str, delay: i64) -> bool {
    on() && retail(skill) && (war_cry_presentation::vocal_ready(class, skill, sound, delay)
        || battle_cry_presentation::vocal_ready(class, skill, sound, delay))
}

pub fn take_monster_curse_sounds() -> Vec<ring_presentation::StateSound> {
    ring_presentation::take_state_sounds()
}

/// Installed companion state sounds, queued once when each state starts.
#[cfg(feature = "map-viewer")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum GolemAura { HolyFire, IronThorns }

#[cfg(feature = "map-viewer")]
impl GolemAura {
    pub(crate) fn started(self, id: u64, at: [f32; 3]) {
        let (skill, sound) = match self {
            Self::HolyFire => (102, "paladin_aura_holyfire"),
            Self::IronThorns => (90, "paladin_aura_thorns"),
        };
        if retail(skill) {
            ring_presentation::queue_state_sound((skill, id, at, sound));
        }
    }
}

pub(crate) fn life_tap_healed(
    owner: crate::map_units::HeroCurseRecipient,
    at: [f32; 3],
) {
    if on() {
        life_tap::present(owner, at);
    }
}

pub fn is_weaken(skill: u32) -> bool {
    retail(skill) && skill == weaken::ID
}

pub fn is_stat_curse(skill: u32) -> bool {
    retail(skill) && weaken::contains(skill)
}

pub fn check_stat_curse_aim(skill: u32, origin: [f32; 3], target: [f32; 3]) -> Result<(), &'static str> {
    if !retail(skill) {
        return Ok(());
    }
    weaken::can_start(skill, origin, target)
}

pub const ATTRACT_SKILL: u32 = weaken::ATTRACT;

pub fn resolve_attract_aim(
    origin: [f32; 3],
    victim: crate::corpse::LivingHandle,
) -> Result<[f32; 3], &'static str> {
    weaken::aim_attract(origin, victim)
}

pub fn begin_stat_curse(
    skill: u32,
    clip: &str,
    clip_s: f32,
    origin: [f32; 3],
    target: [f32; 3],
    victim: Option<crate::corpse::LivingHandle>,
) {
    if retail(skill) {
        weaken::begin(skill, clip, clip_s, origin, target, victim);
    }
}

pub fn cancel_pending_shout() {
    basic_shout::cancel_pending();
    weaken::cancel();
    bone_armor::cancel();
    holy_shield::cancel();
    corpse_explosion::cancel_ce();
    poison_explosion::cancel();
    poison_dagger::cancel();
}

pub fn begin_basic_shout(skill: u32, clip: &str, clip_s: f32) {
    if retail(skill) {
        basic_shout::begin(skill, clip, clip_s);
    }
}

pub fn tick_basic_shout(caster: Option<[f32; 3]>, action: Option<&str>) {
    basic_shout::tick(caster);
    weaken::tick(caster, action);
    bone_armor::tick(caster, action);
}

pub fn tick_transformed_melee(form: &str, caster: Option<[f32; 3]>) {
    crate::map_particles::castapi::druid::set_form(form); // Form for the morph overlays
    transformed_melee::tick(form, caster);
    rabies_spread::tick();
}

pub fn clear_transformed_melee() {
    transformed_melee::clear_charges();
    rabies_spread::clear();
    basic_shout::clear();
    weaken::clear();
    bone_armor::clear();
    holy_shield::clear();
    corpse_explosion::cancel_ce();
    poison_explosion::clear();
    poison_dagger::cancel();
}

/// One class state skill on the castapi seams (units from `units_of_buff`).
pub struct ClassState {
    pub id: u32,
    plan: Mutex<ClassStatePlan>,
}

pub(crate) const ELDRITCH_BLAST: u32 = 384;

// The shared Still pack has no missile clock. Its zero range is never a runtime lifetime.
// Keep the installed row, never a player's rank, alongside the bound state overlay.
struct EldritchBlast {
    assets: BuffPlan,
    row: BTreeMap<String, String>,
}

impl EldritchBlast {
    fn read(
        read: Read,
        row: &BTreeMap<String, String>,
        states: &[BTreeMap<String, String>],
        overlays: &[BTreeMap<String, String>],
    ) -> Result<Self, String> {
        let id = ELDRITCH_BLAST;
        if int(row, "*Id") != Some(id as i32)
            || row.get("charclass").map(String::as_str) != Some("war")
            || row.get("aurastate").map(String::as_str) != Some("eldritchblastperiodic")
            || !states.iter().any(|st| int(st, "*ID") == Some(221) && st.get("state") == row.get("aurastate"))
        {
            return Err("Eldritch Blast state 221 unavailable".into());
        }
        // State application establishes neither a cast clip nor a nova or hit.
        let assets = buff_assets(read, id, row, states, overlays, &Ok(None), (0, String::new()))?;
        if assets.overlay.is_none() || assets.state_cast.is_some() {
            return Err("unsupported Eldritch Blast state layers".into());
        }
        Ok(Self { assets, row: row.clone() })
    }

    fn applied(&self, rank: Option<u8>) -> Result<BuffPlan, String> {
        use crate::map_particles::castapi::state::duration_frames_with_ward;
        let (frames, formula) = duration_frames_with_ward(&self.row, rank)?;
        Ok(BuffPlan { frames, formula, ..self.assets.clone() })
    }
}

pub(crate) fn applied_eldritch_blast(rank: Option<u8>) -> Result<BuffPlan, String> {
    let entry = STATES.lock().ok().and_then(|g| g.get(&ELDRITCH_BLAST).copied())
        .ok_or("Eldritch Blast assets unavailable")?;
    let plan = entry.plan.lock().map_err(|_| "Eldritch Blast plan unavailable")?;
    let ClassStatePlan::EldritchBlast(blast) = &*plan else {
        return Err("Eldritch Blast requires a confirmed state plan".into());
    };
    blast.applied(rank)
}

pub(crate) fn confirmed_hex(hex: Hex) -> Result<Enchantment, String> {
    let entry = STATES.lock().ok().and_then(|g| g.get(&hex.skill()).copied())
        .ok_or("Hex assets unavailable")?;
    let plan = entry.plan.lock().map_err(|_| "Hex plan unavailable")?;
    match &*plan {
        ClassStatePlan::Hex(_, enchantment) => Ok(enchantment.clone()),
        _ => Err("expected connected Hex plan".into()),
    }
}

enum ClassStatePlan {
    EldritchBlast(EldritchBlast),
    Hex(BuffPlan, Enchantment),
    PsychicWard(BuffPlan),
    Consume(BuffPlan),
    Buff(BuffPlan, Option<StateGroup>),
    Aura(AuraPlan),
    TargetState(TargetStatePlan),
    Volcano(volcano::Volcano),
    ClientCurse(Arc<necro_curse::CurseFx>, Option<TargetStatePlan>),
}

/// The sorccold state pack settings: reference seed and slot rule, reference stubs, no missile clock, always
/// running (`Still`). The class auras and states pack on it, and so do the golem aura plans that pack the same
/// aura programs (CL1.skill-103: `map_cows::companions::golem_aura_pack_host`).
pub(crate) fn state_pack_host() -> crate::prepared::packaging::SimulationHost {
    let sim = d2r_particles::pvm::InstanceConfig { seed: d2r_particles::pvm::SeedPolicy::Reference, slot_rule: d2r_particles::pvm::SlotRule::ReferenceAddsSlot, allow_reference_stubs: true, ..Default::default() };
    crate::prepared::packaging::SimulationHost(Arc::new(crate::map_particles::castapi::blizzard::Still { sim }))
}

pub fn is_aura(id: u32) -> bool {
    let state = STATES.lock().ok().and_then(|g| g.get(&id).copied());
    state.and_then(|state| state.plan.lock().ok()).is_some_and(|p| matches!(*p, ClassStatePlan::Aura(_)))
}

/// Update the right-slot aura and return the skill to start when the selection changed.
pub fn select_aura(id: Option<u32>) -> Option<u32> {
    let entry = aura::select(id);
    #[cfg(feature = "map-viewer")]
    if let Some(id) = entry && retail(id) && matches!(id, paladin_might::MIGHT | 105 | 110) {
        crate::map_cows::companions::might::selected();
    }
    entry
}

pub fn selected_aura() -> u32 {
    aura::selected()
}

/// The right skill of one frame (map-viewer classes `tick`, the
/// hero's right skill bar pick). A pick that is not a ready aura ends the running aura: `aura::select` stores Attack 0
/// and the cast dispatcher ends the aura overlay. D2MOO `D2GAME_AssignSkill` does the same on every right-skill
/// assignment and clears STATE_NOMANAREGEN (LEGACY CODE RECONSTRUCTION; D2R parity HYPOTHESIS). Prayer, the Sanctuary
/// pulse and the damage auras follow the Paladin's selection. Returns the aura to start, only on entry into a different
/// aura: the caller queues it with `Avatars::start_aura`, whose cast carries the states.txt activation cue
/// (sound), so leaving and re-selecting an aura plays the cue again. Reads the units clock: callers must not hold
/// the units registry lock.
#[cfg(feature = "map-viewer")]
pub fn assign_right_skill(selected: Option<u32>, paladin: bool) -> Option<u32> {
    let entry = select_aura(selected);
    let aura = aura::selected();
    let retail = retail(aura);
    prayer::select(paladin && retail && aura == prayer::ID);
    sanctuary::pulse::select(paladin && retail && aura == sanctuary::ID);
    damage_aura::select((paladin && retail).then_some(aura));
    entry
}

fn concentration_damage(aura: u32, rank: i32) -> i32 {
    if !retail(aura) || aura != crate::classfx::aura::CONCENTRATION {
        return 0;
    }
    let state = STATES.lock().ok().and_then(|states| states.get(&aura).copied());
    match state.and_then(|state| state.plan.lock().ok()).as_deref() {
        Some(ClassStatePlan::Aura(plan)) => plan.concentration_damage(rank),
        _ => 0,
    }
}

/// Original states.txt onset for the caster's installed Paladin aura.
pub fn paladin_aura_sound(id: u32) -> Option<String> {
    let state = STATES.lock().ok()?.get(&id).copied()?;
    match &*state.plan.lock().ok()? {
        ClassStatePlan::Aura(plan) => plan.onset.clone(),
        _ => None,
    }
}

impl CastSkill for ClassState {
    fn id(&self) -> u32 {
        self.id
    }
    fn sources(&self) -> &'static [&'static str] {
        &["classes generic class states: skills.txt aurastate or auratargetstate, states.txt overlay layers, sorccold state chain"]
    }
    fn plan(&self, _read: Read) -> Result<MissilePlan, String> {
        let plan = self.plan.lock().map_err(|_| format!("skill {} plan unavailable", self.id))?;
        Ok(match &*plan {
            ClassStatePlan::EldritchBlast(blast) => plan_of_buff(&blast.assets),
            ClassStatePlan::Hex(buff, _) | ClassStatePlan::PsychicWard(buff)
            | ClassStatePlan::Consume(buff) | ClassStatePlan::Buff(buff, _) => plan_of_buff(buff),
            ClassStatePlan::Aura(a) => a.plan(),
            ClassStatePlan::TargetState(target) => target.plan(),
            ClassStatePlan::Volcano(volcano) => volcano.plan.clone(),
            ClassStatePlan::ClientCurse(client, target) => client.plan(target.as_ref().map(TargetStatePlan::plan)),
        })
    }
    fn pack_host(&self, plan: &MissilePlan) -> Option<crate::prepared::packaging::SimulationHost> {
        match &*self.plan.lock().ok()? {
            ClassStatePlan::Volcano(_) => return None, // Keep the authored clock on the stationary emitter.
            ClassStatePlan::ClientCurse(client, _) if client.owns_program(plan) || weaken::contains(self.id) => {
                return client.pack_area(plan);
            }
            _ => {}
        }
        Some(state_pack_host())
    }
    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some(self.plan.lock().map_err(|_| format!("skill {} plan unavailable", self.id)).and_then(|p| match &*p {
            ClassStatePlan::EldritchBlast(_) => Err("Eldritch Blast requires confirmed state 221".into()),
            // The cast framework still plays the skill's separate caster overlay.
            ClassStatePlan::Hex(..) | ClassStatePlan::PsychicWard(_)
            | ClassStatePlan::Consume(_) => Ok(Vec::new()),
            ClassStatePlan::Buff(buff, _) => {
                let units = units_of_buff(buff, cast, crate::map_particles::buff::avatar_root());
                if sweep_on() {
                    println!("906 classes self state skill {}: {} for {} frames, {} overlay units, program {}", self.id, buff.state, buff.frames, units.len(), buff.overlay.as_ref().map_or("-", |overlay| overlay.program.as_str()));
                }
                Ok(units)
            }
            ClassStatePlan::Aura(a) => Ok(a.units(cast)),
            // CL1.skill-8: the paid release puts Inner Sight's state (armorclass -edmn) and overlay at the cast rank.
            ClassStatePlan::TargetState(target) if retail(self.id) && self.id == inner_sight::ID && inner_sight::on() => inner_sight::units(target, cast),
            ClassStatePlan::TargetState(target) => Ok(target.units(cast)),
            ClassStatePlan::Volcano(volcano) => volcano.units(cast),
            ClassStatePlan::ClientCurse(client, target) => {
                let rank = necro_curse::active_rank()
                    .or_else(|| war_cry_presentation::local_level(self.id).map(i32::from))
                    .unwrap_or(1);
                let mut units = client.units(cast, rank)?;
                if let Some(target) = target {
                    units.extend(target.ranked_units(cast, rank));
                }
                Ok(units)
            }
        }))
    }
    fn ticker(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Box<dyn CastTicker>> {
        let plan = self.plan.lock().ok()?;
        match &*plan {
            ClassStatePlan::Volcano(volcano) => volcano.ticker(cast),
            _ => None,
        }
    }
    fn replaces_running(&self) -> Option<&'static str> {
        self.plan.lock().ok().and_then(|p| {
            matches!(*p, ClassStatePlan::Buff(..) | ClassStatePlan::Aura(_)).then_some(RECAST)
        })
    }
    fn ends_other_running(&self) -> Vec<u32> {
        if !state_group_on() {
            return Vec::new();
        }
        match self.plan.lock().as_deref() {
            Ok(ClassStatePlan::Buff(_, Some(group))) => group.others.iter().map(|(id, _, _)| *id).collect(),
            _ => Vec::new(),
        }
    }
}

fn register_state(id: u32, plan: ClassStatePlan) {
    let Ok(mut g) = STATES.lock() else { return };
    match g.get(&id) {
        Some(k) => {
            if let Ok(mut p) = k.plan.lock() {
                *p = plan;
            }
        }
        None => {
            g.insert(id, Box::leak(Box::new(ClassState { id, plan: Mutex::new(plan) })));
        }
    }
}

/// One plan per active skill of every non-Sorceress class, keyed by skill id.
/// `print` (the viewer start) also fills the release-point timelines and prints one line per skill.
pub fn class_plans(read: Read, print: bool) -> Vec<(u32, Result<MissilePlan, String>)> {
    if !on() {
        return Vec::new();
    }
    let t_cp0 = std::time::Instant::now();
    // One read per table/asset for the whole list (plan reads skills.txt / missiles.txt per skill;
    // loadperf build 57: cache Err too so missing optional files do not re-query storage).
    let memo = Mutex::new(std::collections::HashMap::<String, Result<Vec<u8>, String>>::new());
    let mread = |rel: &str| -> Result<Vec<u8>, String> {
        if let Some(res) = memo.lock().ok().and_then(|m| m.get(rel).cloned()) {
            return res;
        }
        let res = read(rel);
        if let Ok(mut m) = memo.lock() {
            m.insert(rel.to_string(), res.clone());
        }
        res
    };
    let r: Read = &mread;
    let skills = match r(SKILLS_TXT) {
        Ok(b) => tsv_rows(&b),
        Err(e) => {
            if print {
                println!("906 classes class casts WITHHELD ({e})");
            }
            return Vec::new();
        }
    };
    #[cfg(feature = "map-viewer")]
    if print {
        if retail(105) || retail(110) {
            let resistance_rows: Vec<_> = skills
                .iter()
                .filter(|row| {
                    int(row, "*Id")
                        .and_then(|id| u32::try_from(id).ok())
                        .is_some_and(|id| matches!(id, 105 | 110) && retail(id))
                })
                .cloned()
                .collect();
            paladin_resistance::install(&resistance_rows);
        }
        if retail(paladin_thorns::ID) {
            paladin_thorns::install(&skills); // CL1.skill-103
        }
    }
    let overlays = r(OVERLAY_TXT).map(|b| tsv_rows(&b)).unwrap_or_default();
    let states = r(STATES_TXT).map(|b| tsv_rows(&b)).unwrap_or_default();
    let retail_row = |id: u32| skills.iter().find(|s| int(s, "*Id") == Some(id as i32)).filter(|_| retail(id));
    // CL1.skill-36: the Sorceress Fire Bolt keeps its cast plan; only its release action and charge are installed here.
    if let Some(row) = retail_row(fire_bolt::ID) {
        let installed = fire_bolt::install(r, row, print);
        if print {
            println!("906 classes Fire Bolt (36, sor): {}", match installed {
                Ok(()) if fire_bolt::on() => "installed SC release action, mana charged once at the release (D2R_FIRE_BOLT_ACTION36=0 off)".to_string(),
                Ok(()) => "release action off (D2R_FIRE_BOLT_ACTION36=0): built at the press, no charge".to_string(),
                Err(error) => format!("release action WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-6: Magic Arrow keeps its cast plan; its A1 release action, rank charge and hit damage are installed here.
    if let Some(row) = retail_row(magic_arrow::ID) {
        let installed = magic_arrow::install(r, row, print);
        if print {
            println!("906 classes Magic Arrow (6, ama): {}", match installed {
                Ok(()) if magic_arrow::on() => "installed A1 release action, rank mana charged once at the release, to-hit roll, bow SrcDam + skill physical with the dl12 magic part (D2R_MAGIC_ARROW6=0 off)".to_string(),
                Ok(()) => "release action off (D2R_MAGIC_ARROW6=0): built at the press, no charge, 1 damage AUTHORED".to_string(),
                Err(error) => format!("release action WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-7: Fire Arrow keeps its cast plan; its A1 release action, rank charge and bow hit damage are installed here.
    if let Some(row) = retail_row(fire_arrow::ID) {
        let installed = fire_arrow::install(r, row, print);
        if print {
            println!("906 classes Fire Arrow (7, ama): {}", match installed {
                Ok(()) if fire_arrow::on() => "installed A1 release action, rank mana charged once at the release, to-hit roll, bow SrcDam physical with the dl12 fire part + the skill fire range (D2R_FIRE_ARROW7=0 off; ammo check not run, no quiver tracked)".to_string(),
                Ok(()) => "release action off (D2R_FIRE_ARROW7=0): built at the press, no charge, table fire only".to_string(),
                Err(error) => format!("release action WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-47 (FROM-fireball47): Fire Ball takes the same release action and installed rank charge.
    if let Some(row) = retail_row(fire_ball::ID) {
        let installed = fire_ball::install(r, row, print);
        if print {
            println!("906 classes Fire Ball (47, sor): {}", match installed {
                Ok(()) if fire_ball::on() => "installed SC release action, rank mana charged once at the release (viewer instant; original payment instant UNVERIFIED; D2R_FIRE_BALL_ACTION47=0 off)".to_string(),
                Ok(()) => "release action off (D2R_FIRE_BALL_ACTION47=0): built at the press, no charge".to_string(),
                Err(error) => format!("release action WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-39: Ice Bolt takes the same release action and installed charge; its chill length follows the rank.
    if let Some(row) = retail_row(ice_bolt::ID) {
        let installed = ice_bolt::install(r, row, print);
        if print {
            println!("906 classes Ice Bolt (39, sor): {}", match installed {
                Ok(()) if ice_bolt::on() => format!("installed SC release action, mana charged once at the release (viewer instant; original payment instant UNVERIFIED; {}=0 off); chill length at the skill rank ({}=0 keeps level 1)", ice_bolt::OFF_ENV, ice_bolt::COLD_RANK_ENV),
                Ok(()) => format!("release action off ({}=0): built at the press, no charge; chill length at the skill rank ({}=0 keeps level 1)", ice_bolt::OFF_ENV, ice_bolt::COLD_RANK_ENV),
                Err(error) => format!("release action and rank chill length WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-44: Frost Nova's ring waits for the same release action (LEGACY SrvDo022) and pays its rank charge
    // there (no start function); its chill length follows the rank.
    if let Some(row) = retail_row(frost_nova::ID) {
        let installed = frost_nova::install(r, row, print);
        if print {
            println!("906 classes Frost Nova (44, sor): {}", match installed {
                Ok(()) if frost_nova::on() => format!("{} ({}=0 off)", frost_nova::receipt(), frost_nova::OFF_ENV),
                Ok(()) => format!("release action off ({}=0): ring built at the press, no charge; {}", frost_nova::OFF_ENV, frost_nova::receipt()),
                Err(error) => format!("release action and rank chill length WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-45: Ice Blast's default missile waits for the same release action (LEGACY default creation at the do
    // frame) and pays its rank charge there (no start function); its freeze length follows the rank.
    if let Some(row) = retail_row(ice_blast::ID) {
        let installed = ice_blast::install(r, row, print);
        if print {
            println!("906 classes Ice Blast (45, sor): {}", match installed {
                Ok(()) if ice_blast::on() => format!("{} ({}=0 off)", ice_blast::receipt(), ice_blast::OFF_ENV),
                Ok(()) => format!("release action off ({}=0): missile built at the press, no charge; {}", ice_blast::OFF_ENV, ice_blast::receipt()),
                Err(error) => format!("release action and rank freeze length WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-55: Glacial Spike's default missile waits for the same release action (LEGACY default creation at the
    // do frame) and pays its rank charge there (no start function); its SrvHit13 radius and freeze length follow the rank.
    if let Some(row) = retail_row(glacial_spike::ID) {
        let installed = glacial_spike::install(r, row, print);
        if print {
            println!("906 classes Glacial Spike (55, sor): {}", match installed {
                Ok(()) if glacial_spike::on() => format!("{} ({}=0 off)", glacial_spike::receipt(), glacial_spike::OFF_ENV),
                Ok(()) => format!("release action off ({}=0): missile built at the press, no charge; {}", glacial_spike::OFF_ENV, glacial_spike::receipt()),
                Err(error) => format!("release action and rank area freeze WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-46: Blaze (sorcfire castapi port) waits for the same release action (LEGACY SrvDo023 at the do
    // frame), pays its rank charge there and takes one state per caster at the rank (trail, flame life, velocity).
    if let Some(row) = retail_row(blaze::ID) {
        let installed = blaze::install(r, row, print);
        if print {
            println!("906 classes Blaze (46, sor): {}", match installed {
                Ok(()) if blaze::on() => format!("{} ({}=0 off)", blaze::receipt(), blaze::OFF_ENV),
                Ok(()) => format!("release action off ({}=0): the sorcfire port as it was (level 1, no charge); {}", blaze::OFF_ENV, blaze::receipt()),
                Err(error) => format!("release action, rank state and flame life WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-48: Nova's ring waits for the same release action (LEGACY SrvDo022) and pays its rank charge there (no
    // start function); its lightning damage and radial contacts already take the installed rows at the rank.
    if let Some(row) = retail_row(nova::ID) {
        let installed = nova::install(r, row, print);
        if print {
            println!("906 classes Nova (48, sor): {}", match installed {
                Ok(()) if nova::on() => format!("{} ({}=0 off)", nova::receipt(), nova::OFF_ENV),
                Ok(()) => format!("release action off ({}=0): ring built at the press, no charge; {}", nova::OFF_ENV, nova::receipt()),
                Err(error) => format!("release action and rank charge WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-49: Lightning's default bolt waits for the same release action (LEGACY default creation at the do
    // frame) and pays its rank charge there (no start function); its beam damage and contacts already take the
    // installed rows at the rank.
    if let Some(row) = retail_row(lightning::ID) {
        let installed = lightning::install(r, row, print);
        if print {
            println!("906 classes Lightning (49, sor): {}", match installed {
                Ok(()) if lightning::on() => format!("{} ({}=0 off)", lightning::receipt(), lightning::OFF_ENV),
                Ok(()) => format!("release action off ({}=0): bolt built at the press, no charge; {}", lightning::OFF_ENV, lightning::receipt()),
                Err(error) => format!("release action and rank charge WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-51: Fire Wall's wall (sorcfire castapi port) waits for the same release action (LEGACY SrvDo024 at
    // the do frame), pays its rank charge there (no start function, none at a town target), takes the maker Range at
    // the rank and starts the localdelay skill delay.
    if let Some(row) = retail_row(fire_wall::ID) {
        let installed = fire_wall::install(r, row, print);
        if print {
            println!("906 classes Fire Wall (51, sor): {}", match installed {
                Ok(()) if fire_wall::on() => format!("{} ({}=0 off)", fire_wall::receipt(), fire_wall::OFF_ENV),
                Ok(()) => format!("release action off ({}=0): the sorcfire port as it was (press build, level 1, no charge, no delay); {}", fire_wall::OFF_ENV, fire_wall::receipt()),
                Err(error) => format!("release action, rank charge, maker length and skill delay WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-53: Chain Lightning's chain (sorclight castapi port) waits for the same release action (LEGACY
    // SrvDo026 at the do frame), pays its rank charge there (no start function) and takes the calc1 jump budget at the
    // rank; target order, contacts and table damage stay the port's.
    if let Some(row) = retail_row(chain_lightning::ID) {
        let installed = chain_lightning::install(r, row, print);
        if print {
            println!("906 classes Chain Lightning (53, sor): {}", match installed {
                Ok(()) if chain_lightning::on() => format!("{} ({}=0 off)", chain_lightning::receipt(), chain_lightning::OFF_ENV),
                Ok(()) => format!("release action off ({}=0): the sorclight port as it was (press start, level-1 budget, no charge); {}", chain_lightning::OFF_ENV, chain_lightning::receipt()),
                Err(error) => format!("release action, rank charge and rank jump budget WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-54: Teleport's move (casteronly + teleport_rules) waits for the same release action (LEGACY SrvDo027
    // at the do frame), checks its rank charge there and pays it only for a placed jump; town presses are refused.
    if let Some(row) = retail_row(teleport::ID) {
        let installed = teleport::install(row, print);
        if print {
            println!("906 classes Teleport (54, sor): {}", match installed {
                Ok(()) if teleport::on() => format!("{} ({}=0 off)", teleport::receipt(), teleport::OFF_ENV),
                Ok(()) => format!("release action off ({}=0): the press-time move as it was (no charge); {}", teleport::OFF_ENV, teleport::receipt()),
                Err(error) => format!("release action, placed-jump charge and town admission WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-38: Charged Bolt (approved castapi port) takes the same release action and installed rank charge;
    // its bolt count follows the rank through the chargedbolt plan HOOK.
    if let Some(row) = retail_row(charged_bolt::ID) {
        let installed = charged_bolt::install(r, row, print);
        if print {
            println!("906 classes Charged Bolt (38, sor): {}", match installed {
                Ok(()) if charged_bolt::on() => format!("installed SC release action, rank mana charged once at the release (viewer instant; original payment instant UNVERIFIED; {}=0 off); {}", charged_bolt::OFF_ENV, charged_bolt::receipt()),
                Ok(()) => format!("release action off ({}=0): built at the press, no charge; {}", charged_bolt::OFF_ENV, charged_bolt::receipt()),
                Err(error) => format!("release action WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-8: Inner Sight keeps its target-state plan (overlay); its SC release action, rank charge, rank length
    // and radius and the target defence reduction are installed here.
    if let Some(row) = retail_row(inner_sight::ID) {
        let installed = inner_sight::install(r, row, print);
        if print {
            println!("906 classes Inner Sight (8, ama): {}", match installed {
                Ok(()) if inner_sight::on() => format!("installed SC release action, rank mana charged once at the release, SrvDo006 state on eligible hostiles within the rank radius: armorclass -edmn before the Battle Cry percent, rank length overlay ({}=0 off); {}", inner_sight::OFF_ENV, inner_sight::receipt()),
                Ok(()) => format!("off ({}=0): level 1 overlay at the press, no charge, no defence change", inner_sight::OFF_ENV),
                Err(error) => format!("release action WITHHELD ({error})"),
            });
        }
    }
    // CL1.skill-40: Frozen Armor takes the same release action and installed charge; its state length, defence percent
    // and attacker freeze follow the rank (sorccold state chain HOOKs, Seam A defence HOOK).
    if let Some(row) = retail_row(frozen_armor::ID) {
        let installed = frozen_armor::install(r, row, print);
        if print {
            println!("906 classes Frozen Armor (40, sor): {}", match installed {
                Ok(()) if frozen_armor::on() => format!("installed SC release action, mana charged once at the release (viewer instant; original payment instant UNVERIFIED; {}=0 off); {}", frozen_armor::OFF_ENV, frozen_armor::receipt()),
                Ok(()) => format!("off ({}=0): sorccold level 1 state built at the press, no charge, no defence", frozen_armor::OFF_ENV),
                Err(error) => format!("release action, rank and defence WITHHELD ({error}): sorccold level 1 state"),
            });
        }
    }
    // CL1.skill-50: Shiver Armor takes the same release action and installed charge; its state length, defence percent
    // and attackedinmelee cold length follow the rank (the Frozen Armor sorccold HOOKs dispatch to it).
    if let Some(row) = retail_row(shiver_armor::ID) {
        let installed = shiver_armor::install(r, row, print);
        if print {
            println!("906 classes Shiver Armor (50, sor): {}", match installed {
                Ok(()) if shiver_armor::on() => format!("{} ({}=0 off)", shiver_armor::receipt(), shiver_armor::OFF_ENV),
                Ok(()) => format!("off ({}=0): sorccold level 1 state built at the press, no charge, no defence", shiver_armor::OFF_ENV),
                Err(error) => format!("release action, rank and defence WITHHELD ({error}): sorccold level 1 state"),
            });
        }
    }
    // CL1.skill-41: Inferno's requests (startmana unless the state holds, the charge at the press and per held game
    // frame, empty-mana pause and retry), get-hit interrupt, state window, rank range and Warmth synergy damage.
    if let Some(row) = retail_row(inferno::ID) {
        let installed = inferno::install(row, print);
        if print {
            println!("906 classes Inferno (41, sor): {}", match installed {
                Ok(()) if inferno::on() => format!("installed channel mana and interrupt on the sorcfire held channel ({}=0 off); {}", inferno::OFF_ENV, inferno::receipt()),
                Ok(()) => format!("off ({}=0): sorcfire channel at level 1, no gate, no charge", inferno::OFF_ENV),
                Err(error) => format!("channel mana, interrupt and rank WITHHELD ({error}): sorcfire channel"),
            });
        }
    }
    // CL1.skill-42: Static Field takes the same release action and installed charge; its radius follows the rank and
    // its floor the selected difficulty (sorclight ticker HOOKs).
    if let Some(row) = retail_row(static_field::ID) {
        let installed = static_field::install(r, row, print);
        if print {
            println!("906 classes Static Field (42, sor): {}", match installed {
                Ok(()) if static_field::on() => format!("installed SC release action, mana charged once at the release (viewer instant; original payment instant UNVERIFIED; {}=0 off); one aura pass at the paid release tick; {}", static_field::OFF_ENV, static_field::receipt()),
                Ok(()) => format!("off ({}=0): sorclight path built at the press, no charge, level 1 radius, sorclight floor", static_field::OFF_ENV),
                Err(error) => format!("release action, rank radius and difficulty floor WITHHELD ({error}): sorclight path"),
            });
        }
    }
    // CL1.skill-43: Telekinesis starts on the pressed hostile (LEGACY SrvSt12 range, hostility, town) and pays its
    // installed charge when the press is accepted; the sorclight hit, roll and knockback land on that unit.
    if let Some(row) = retail_row(telekinesis::ID) {
        let installed = telekinesis::install(row, print);
        if print {
            println!("906 classes Telekinesis (43, sor): {}", match installed {
                Ok(()) if telekinesis::on() => format!("installed start on the pressed hostile ({}=0 off); {}", telekinesis::OFF_ENV, telekinesis::receipt()),
                Ok(()) => format!("off ({}=0): sorclight cursor pick at the release, no charge, no town rule", telekinesis::OFF_ENV),
                Err(error) => format!("start rule and charge WITHHELD ({error}): sorclight cursor pick"),
            });
        }
    }
    // CL1.skill-10: Amazon Jab runs its three SrvDo007 hits with the mounted spear on the classic sequence points (jab::tick).
    if let Some(row) = retail_row(jab::ID) {
        let installed = jab::install(r, row, print);
        if print {
            println!("906 classes Jab (10, ama): {}", match installed {
                Ok(()) if jab::on() => format!("installed {}", jab::receipt()),
                Ok(()) => format!("off ({}=0): the jab clip only, no hit", jab::OFF_ENV),
                Err(error) => format!("hits WITHHELD ({error}): the jab clip only"),
            });
        }
    }
    // CL1.skill-37: the Sorceress Warmth passive feeds manarecoverybonus into the live pool's classic frame regen.
    if let Some(row) = retail_row(warmth::ID) {
        let installed = warmth::install(row, print);
        if print {
            println!("906 classes Warmth (37, sor): {}", match installed {
                Ok(()) if warmth::on() => {
                    let (rank, from) = warmth::rank();
                    format!("installed passive manarecoverybonus {} % at rank {rank} ({from}) on the Sorceress pool's classic EVENTS_ManaRegen frame rate ({}=<0..60>; {}=0 off)", warmth::bonus_pct(rank), warmth::RANK_ENV, warmth::OFF_ENV)
                }
                Ok(()) => format!("passive off ({}=0): base regeneration only", warmth::OFF_ENV),
                Err(error) => format!("passive WITHHELD ({error}): base regeneration only"),
            });
        }
    }
    // CL1.skill-9: the Amazon Critical Strike passive rolls on the Magic Arrow / Fire Arrow hits (magic_arrow::roll_arrow).
    if let Some(row) = retail_row(critical_strike::ID) {
        let installed = critical_strike::install(row, print);
        if print {
            println!("906 classes Critical Strike (9, ama): {}", match installed {
                Ok(()) if critical_strike::on() => format!("installed passive {}", critical_strike::receipt()),
                Ok(()) => format!("passive off ({}=0): no critical roll on the arrows", critical_strike::OFF_ENV),
                Err(error) => format!("passive WITHHELD ({error}): no critical roll on the arrows"),
            });
        }
    }
    let t_cp_inst_ms = t_cp0.elapsed().as_secs_f64() * 1e3;
    let t_cp1 = std::time::Instant::now();
    let mut out = Vec::new();
    let mut lines: Vec<(u32, String)> = Vec::new();
    let mut war_cry_travel = None;
    let mut warcry_rings = Vec::new(); // The other warcries' client rings
    // Regular Attack (skill 0, common skill with empty charclass) launches arrow/bolt models on bow/xbow attacks.
    if let Some(k) = amazon::skill(amazon::ATTACK).filter(|_| retail(amazon::ATTACK)) {
        let plan = k.plan(r);
        let status = match &plan {
            Ok(plan) => format!("regular bow/crossbow attack model missile ({})", plan.missile),
            Err(error) => format!("WITHHELD ({error})"),
        };
        lines.push((amazon::ATTACK, format!("Attack (0, common): {status}")));
        out.push((amazon::ATTACK, plan));
    }
    for (id, class, name) in class_skill_rows(&skills) {
        // D2R_CAST_CLASSES, the runtime build leaves other classes out (one entry per row).
        if let Some(reason) = crate::map_particles::castclasses::skip(&class) {
            out.push((id, Err(reason)));
            continue;
        }
        let Some(row) = skills.iter().find(|s| int(s, "*Id") == Some(id as i32)) else { continue };
        let hard = retail(id);
        // The Druid castapi ports keep their registry plan (their D2R_*1300=0 returns the class path).
        if hard && class == "dru" {
            if let Some(k) = crate::map_particles::castapi::druid::registry_skill(id).or_else(|| spirit_aura_overlay::skill(id)) {
                let plan = k.plan(r);
                lines.push((id, format!("{name} ({id}, {class}): {}", match &plan {
                    Ok(p) => format!("druid port {} -> {} ({} subs)", p.missile, p.program, p.subs.len()),
                    Err(e) => format!("WITHHELD (druid port: {e})"),
                })));
                out.push((id, plan));
                continue;
            }
        }
        #[cfg(feature = "map-viewer")]
        if hard && id == 97 && class == "pal" {
            let plan = paladin_might::stun_overlay::plan(r, &states, &overlays, print);
            lines.push((id, format!("Smite (97, pal): {}", match &plan {
                Ok(p) => p.program.clone(), Err(e) => format!("stun overlay unavailable ({e})"),
            })));
            out.push((paladin_might::stun_overlay::PACK_KEY, plan));
            out.push((id, Err("Smite requires a mounted shield and a living target".into())));
            continue;
        }
        #[cfg(feature = "map-viewer")]
        if hard && id == 116 && class == "pal" {
            let plan = paladin_might::stun_overlay::conversion_plan(r, &states, &overlays, print);
            lines.push((id, format!("{name} (116, pal): equipped melee, timed allied target; overlay {:?}", plan.as_ref().map(|p| &p.program))));
            out.push((paladin_might::stun_overlay::CONVERSION_KEY, plan));
            out.push((id, Err("Conversion requires an equipped melee weapon and a living hostile".into())));
            continue;
        }
        if hard && class == "nec" && matches!(id, 78 | 88) {
            lines.push((id, format!("{name} ({id}, {class}): stationary Bone Wall actor at the source action")));
            out.push((id, Ok(clip_plan(id, &name, "", 0.))));
            continue;
        }
        if hard && id == poison_explosion::ID && class == "nec" {
            let plan = poison_explosion::plan(r, row, print);
            lines.push((id, format!("{name} ({id}, {class}): {}", match &plan {
                Ok(_) => "corpse action, eight poison cloud missiles and client smoke puffs".into(),
                Err(error) => format!("WITHHELD ({error})"),
            })));
            out.push((id, plan));
            continue;
        }
        if hard && id == holy_shield::ID && class == "pal" {
            #[cfg(feature = "map-viewer")]
            out.push((holy_shield::visual::PACK_KEY, holy_shield::visual::plan(r, print)));
            let plan = holy_shield::load(r, row, &states, print);
            lines.push((id, format!("{name} ({id}, {class}): {}", match &plan {
                Ok(_) => "equipped shield enchantment at the Paladin SC marker".into(),
                Err(error) => format!("WITHHELD ({error})"),
            })));
            out.push((id, plan));
            continue;
        }
        if hard && id == bone_armor::ID && class == "nec" {
            let plan = bone_armor::load(r, row, &states, &overlays, print);
            let status = match &plan {
                Ok(plan) if !plan.program.is_empty() => format!("physical absorb pool with {}", plan.program),
                Ok(_) => "physical absorb pool, front overlay unavailable".into(),
                Err(error) => format!("WITHHELD ({error})"),
            };
            lines.push((id, format!("{name} ({id}, {class}): {status}")));
            out.push((id, plan));
            continue;
        }
        if hard && id == 74 && class == "nec" {
            let plan = corpse_explosion::plan(r, row, print);
            lines.push((id, format!("{name} ({id}, {class}): {}", match &plan {
                Ok(plan) => format!("armed death handle, primary {}, {} supplemental layers", plan.program, plan.subs.len()),
                Err(error) => format!("WITHHELD ({error})"),
            })));
            out.push((id, plan));
            continue;
        }
        if hard && id == bone_spear::ID && class == "nec" {
            let plan = bone_spear::plan(r);
            let status = match &plan {
                Ok(plan) => format!("installed straight flight {} using the moving source owner", plan.program),
                Err(error) => format!("WITHHELD ({error})"),
            };
            lines.push((id, format!("{name} ({id}, {class}): {status}")));
            out.push((id, plan));
            continue;
        }
        if hard && id == bone_spirit::ID && class == "nec" {
            let plan = bone_spirit::load(r, print);
            let status = match &plan {
                Ok(plan) => format!("original guided travel {} with targeted live contact and terminal effect; ground replacement pending", plan.program),
                Err(error) => format!("WITHHELD ({error})"),
            };
            lines.push((id, format!("{name} ({id}, {class}): {status}")));
            out.push((id, plan));
            continue;
        }
        if hard && id == grim_ward::ID && class == "bar" {
            // Client do 41 (Grim Ward totem port); the table chain would withhold srvdofunc 75
            let plan = grim_ward::SKILL.plan(r);
            let status = match &plan {
                Ok(plan) => format!("client do 41 totem {} -> {} (+ {} chained units)", plan.missile, plan.program, plan.subs.len()),
                Err(error) => format!("WITHHELD ({error})"),
            };
            lines.push((id, format!("{name} ({id}, {class}): {status}")));
            out.push((id, plan));
            continue;
        }
        if hard && id == double_throw::ID && class == "bar" {
            // One thrown weapon per hand release; the table chain would withhold srvdofunc 74
            let plan = double_throw::SKILL.plan(r);
            let status = match &plan {
                Ok(plan) => format!("thrown weapon per hand release {} -> {} (+ {} other thrown missiles)", plan.missile, plan.program, plan.subs.len()),
                Err(error) => format!("WITHHELD ({error})"),
            };
            lines.push((id, format!("{name} ({id}, {class}): {status}")));
            out.push((id, plan));
            continue;
        }
        // The client do ports; the table chain would withhold their srvdofunc.
        let port = match class.as_str() {
            _ if !hard => None,
            "ama" => amazon::skill(id),
            "ass" => assassin::skill(id),
            "nec" if matches!(id, necro::RAISE_SKELETON | necro::RAISE_MAGE | necro::REVIVE) => necro::skill(id),
            "pal" => paladin::skill(id),
            "war" => warlock_fire::skill(id)
                .or_else(|| warlock_blades::skill(id))
                .or_else(|| warlock_eldritch::skill(id)),
            "bar" if matches!(id, grim_ward::FIND_POTION | grim_ward::FIND_ITEM) => grim_ward::skill(id),
            _ => None,
        };
        if let Some(k) = port {
            let plan = k.plan(r);
            let status = match &plan {
                Ok(plan) => format!("move client do port {} -> {} (+ {} sub missiles)", plan.missile, plan.program, plan.subs.len()),
                Err(error) => format!("WITHHELD ({error})"),
            };
            lines.push((id, format!("{name} ({id}, {class}): {status}")));
            out.push((id, plan));
            continue;
        }
        if hard && id == teeth::ID && class == "nec" {
            let plan = teeth::load(r, row, print);
            let status = match &plan {
                Ok(plan) => format!("rank-dependent SrvDo008 fan {} -> {}", plan.missile, plan.program),
                Err(error) => format!("WITHHELD ({error})"),
            };
            lines.push((id, format!("{name} ({id}, {class}): {status}")));
            out.push((id, plan));
            continue;
        }
        if hard && id == ELDRITCH_BLAST && class == "war" {
            let plan = EldritchBlast::read(r, row, &states, &overlays).map(|blast| {
                let top = plan_of_buff(&blast.assets);
                register_state(id, ClassStatePlan::EldritchBlast(blast));
                top
            });
            let status = match &plan {
                Ok(p) => format!("confirmed state 221 only, lifetime at application -> {}", p.program),
                Err(error) => format!("WITHHELD ({error})"),
            };
            lines.push((id, format!("{name} ({id}, {class}): {status}")));
            out.push((id, plan));
            continue;
        }
        if hard && id == crate::classes::BIND_DEMON && class == "war" {
            let plan = bind_demon_plan(r, row, &overlays);
            let status = match &plan {
                Ok(_) => format!("original opening prgoverlay {BIND_DEMON_OVERLAY}"),
                Err(error) => format!("opening overlay WITHHELD ({error})"),
            };
            lines.push((id, format!("{name} ({id}, {class}): {status}")));
            out.push((id, plan));
            continue;
        }
        if hard && id == shock_wave::ID && class == "dru" {
            let plan = shock_wave::load(r, row, print);
            lines.push((id, format!("{name} ({id}, {class}): {}", match &plan {
                Ok(plan) => format!("SrvDo008 missile fan {} -> {}", plan.missile, plan.program),
                Err(error) => format!("WITHHELD ({error})"),
            })));
            out.push((id, plan));
            continue;
        }
        if hard && class == "dru" {
            if let Some(skill) = transformed_melee::Skill::from_id(id) {
                let plan = transformed_melee::load(skill, r, row, &skills, &states, print);
                if id == rabies_visual::ID && plan.is_ok() {
                    let visual = rabies_visual::load(r, row, &states, &overlays, print);
                    let summary = match &visual {
                        Ok(p) => format!("{} Carrier state overlay {}. Both HD missile bindings are null.", skill.summary(), p.program),
                        Err(error) => format!("{} State overlay WITHHELD ({error})", skill.summary()),
                    };
                    lines.push((id, format!("{name} ({id}, {class}): {summary}")));
                    out.push((id, visual));
                    continue;
                }
                // Feral Rage / Maul charge overlays, Fire Claws hit overlay (their off switches restore the Err).
                let art = if plan.is_err() {
                    None
                } else if id == fire_claws_hit::ID && fire_claws_hit::skill(id).is_some() {
                    Some(fire_claws_hit::load(r, row, &overlays, print))
                } else {
                    charge_overlay::skill(id).map(|k| k.plan(r))
                };
                lines.push((id, format!("{name} ({id}, {class}): {}{}", match &plan {
                    Ok(()) => skill.summary().into(),
                    Err(error) => format!("gameplay WITHHELD ({error})"),
                }, match &art {
                    Some(Ok(p)) => format!(" druid art {} ({} subs)", p.program, p.subs.len()),
                    Some(Err(e)) => format!(" druid art WITHHELD ({e})"),
                    None => String::new(),
                })));
                out.push((id, art.unwrap_or_else(|| Err(format!("{name} has no bound particle program")))));
                if id == charge_overlay::FERAL_RAGE {
                    out.extend(leech_overlay::plans(r, &overlays, print));
                    out.extend(summon_body::plans(r, print));
                    out.extend(s1_objfx::plans(r, print));
                    out.extend(assassin::blade_sentinel_plan(r, print));
                }
                continue;
            }
        }
        if aura::is_aura_row(row) {
            #[cfg(feature = "map-viewer")]
            if print && hard && id == prayer::ID && class == "pal" {
                prayer::install(r, row);
            }
            #[cfg(feature = "map-viewer")]
            if hard && id == sanctuary::ID && class == "pal" {
                let part = sanctuary::plan(r, row, &states, print);
                if print {
                    println!("906 Sanctuary client area: {:?}", part.as_ref().map(|p| (&p.missile, &p.program, p.range_frames)));
                }
                out.push((sanctuary::PACK_KEY, part));
            }
            #[cfg(feature = "map-viewer")]
            if hard && id == 98 && class == "pal" {
                paladin_might::install(r, row, &skills, print);
            }
            #[cfg(feature = "map-viewer")]
            if print && hard && damage_aura::handles(id) && class == "pal" {
                damage_aura::install(r, row);
            }
            let plan = AuraPlan::read(r, id, &name, row, &states, &overlays).map(|aura| {
                let plan = aura.plan();
                lines.push((id, format!("{name} ({id}, {class}): {}", aura.summary())));
                register_state(id, ClassStatePlan::Aura(aura));
                plan
            });
            if let Err(e) = &plan {
                lines.push((id, format!("{name} ({id}, {class}): WITHHELD (aura: {e})")));
            }
            out.push((id, plan));
            continue;
        }
        let caster = class_caster(r, row, &overlays);
        if hard && class == "war" && crate::host_kind::cast_catalogue()
            && matches!(id, bind_oath::ENGORGE | bind_oath::CONSUME)
        {
            // Engorge has no drawable pet layer. Consume waits for the owner's
            // state receipt. Neither spell gets a timed self buff on cast.
            let plan = if id == bind_oath::ENGORGE {
                bind_oath::engorge(row, &caster)
            } else {
                bind_oath::consume_assets(r, row, &states, &overlays, &caster).map(|buff| {
                    let top = plan_of_buff(&buff);
                    register_state(id, ClassStatePlan::Consume(buff));
                    top
                })
            };
            let status = match &plan {
                Ok(p) if id == bind_oath::CONSUME => format!("confirmed state 208 until removal -> {}", p.program),
                Ok(p) => p.missile.clone(),
                Err(error) => format!("WITHHELD ({error})"),
            };
            lines.push((id, format!("{name} ({id}, {class}): {status}")));
            out.push((id, plan));
            continue;
        }
        if let Some(hex) = Hex::from_skill(id).filter(|_| hard)
            && class == "war" && crate::host_kind::cast_catalogue()
        {
            let plan = buff_assets(r, id, row, &states, &overlays, &caster, (0, String::new()))
                .and_then(|buff| {
                    let enchantment = Enchantment::read(r, &buff, &states)?;
                    let top = plan_of_buff(&buff);
                    register_state(id, ClassStatePlan::Hex(buff, enchantment));
                    Ok(top)
                });
            let status = match &plan {
                Ok(p) => format!("confirmed state {} burst -> {}", hex.state(), p.program),
                Err(error) => format!("WITHHELD ({error})"),
            };
            lines.push((id, format!("{name} ({id}, {class}): {status}")));
            out.push((id, plan));
            continue;
        }
        if hard && id == psychic_ward::ID && class == "war" && crate::host_kind::cast_catalogue() {
            let plan = psychic_ward::assets(r, row, &states, &overlays, &caster).map(|buff| {
                let top = plan_of_buff(&buff);
                register_state(id, ClassStatePlan::PsychicWard(buff));
                top
            });
            let status = match &plan {
                Ok(p) => format!("confirmed state 206 until removal -> {}", p.program),
                Err(error) => format!("WITHHELD ({error})"),
            };
            lines.push((id, format!("{name} ({id}, {class}): {status}")));
            out.push((id, plan));
            continue;
        }
        let holy_bolt_status = if hard && id == holy_bolt::ID && class == "pal" {
            match holy_bolt::install(r, row, print) {
                Ok(()) => "; installed SC action and piercing magic contacts on undead and demons".to_string(),
                Err(error) => format!("; Holy Bolt action and unit contacts WITHHELD ({error})"),
            }
        } else {
            String::new()
        };
        if hard && id == fist_of_heavens::ID && class == "pal" {
            let plan = fist_of_heavens::load(r, row, print);
            let status = match &plan {
                Ok(plan) => format!("SrvDo080 target strike handofgod and SrvHit22 burst {} -> {}", plan.missile, plan.program),
                Err(error) => format!("WITHHELD ({error})"),
            };
            lines.push((id, format!("{name} ({id}, {class}): {status}")));
            out.push((id, plan));
            continue;
        }
        if hard && id == blessed_hammer::ID && class == "pal" {
            let plan = blessed_hammer::load(r, row, print);
            let status = match &plan {
                Ok(plan) => format!("installed SC action, type-14 spiral and magic contacts for {}", plan.program),
                Err(error) => format!("WITHHELD ({error})"),
            };
            lines.push((id, format!("{name} ({id}, {class}): {status}")));
            out.push((id, plan));
            continue;
        }
        if hard && id == molten_boulder::ID && class == "dru" {
            match molten_boulder::load(r, row, print) {
                Ok(mut plan) => {
                    match &caster {
                        Ok(caster) => plan.caster = caster.clone(),
                        Err(error) => plan.caster_withheld = Some(error.clone()),
                    }
                    lines.push((id, format!("{name} ({id}, {class}): installed emerge, rolling projectile and ground fire")));
                    out.push((id, Ok(plan)));
                    continue;
                }
                Err(error) if print => println!("906 classes Molten Boulder flight WITHHELD ({error})"),
                Err(_) => {}
            }
        }
        if hard && id == volcano::ID && class == "dru" {
            match volcano::Volcano::read(r, row) {
                Ok(mut volcano) => {
                    match &caster {
                        Ok(caster) => volcano.plan.caster = caster.clone(),
                        Err(error) => volcano.plan.caster_withheld = Some(error.clone()),
                    }
                    lines.push((id, format!("{name} ({id}, {class}): {}", volcano.summary())));
                    out.push((id, Ok(volcano.plan.clone())));
                    register_state(id, ClassStatePlan::Volcano(volcano));
                    continue;
                }
                Err(error) if print => println!("906 classes Volcano parent WITHHELD ({error})"),
                Err(_) => {}
            }
        }
        if hard && id == poison_dagger::ID && class == "nec" {
            let plan = poison_dagger::load(r, row, &states, &overlays, print).map(|plan| {
                lines.push((id, format!("{name} ({id}, {class}): installed mounted dagger, original attack and poison contact")));
                plan
            });
            if let Err(error) = &plan {
                lines.push((id, format!("{name} ({id}, {class}): WITHHELD ({error})")));
            }
            out.push((id, plan));
            continue;
        }
        if hard && id == basic_shout::WAR_CRY {
            war_cry_travel = Some(war_cry_presentation::load(r, row, print));
        }
        if hard && class == "bar" && war_cry_presentation::rings_on() && war_cry_presentation::RING_SKILLS.iter()
            .chain(war_cry_presentation::LANDING_RINGS.iter()).any(|&(ring, _, _)| ring == id) {
            let plan = war_cry_presentation::load_ring(r, row, id, print);
            lines.push((id, format!("{name} ({id}, {class}): barb local warcry ring {}", match &plan {
                Ok(plan) => format!("-> {} (Range {} frames)", plan.program, plan.range_frames),
                Err(error) => format!("WITHHELD ({error})"),
            })));
            warcry_rings.push((0x1262_c000 + id, plan));
        }
        if hard && class == "bar" && id == war_cry_presentation::LEAP && war_cry_presentation::leap_dust_on() {
            let plan = war_cry_presentation::load_leap_dust(r, &overlays, print);
            lines.push((id, format!("{name} ({id}, {class}): barb landing overlay dust {}", match &plan {
                Ok(plan) => format!("-> {} for {:.3} s (classic overlay clock; BAJumpLandPuff01)", plan.program, plan.range_s()),
                Err(error) => format!("WITHHELD ({error})"),
            })));
            warcry_rings.push((0x1262_c000 + id, plan));
        }
        if hard && id == poison_nova::ID {
            let plan = poison_nova::load(r, row, print);
            lines.push((id, format!("{name} ({id}, {class}): {}", match &plan {
                Ok(plan) => format!("SrvDo22 live poison ring, travel {}", plan.program),
                Err(error) => format!("WITHHELD ({error})"),
            })));
            out.push((id, plan));
            continue;
        }
        if hard && id == battle_cry::ID {
            let plan = states.iter().find(|state| battle_cry::text(state, "state") == battle_cry::MISSILE)
                .ok_or_else(|| "Battle Cry state row missing".to_string())
                .and_then(|state| {
                    if print {
                        battle_cry::load(r, row, state)?;
                    }
                    battle_cry_presentation::load(r, row, state, &overlays, print)
                });
            lines.push((id, format!("{name} ({id}, {class}): {}", match &plan {
                Ok(plan) => format!("SrvHit21 live target curse, travel {}", plan.program),
                Err(error) => format!("Battle Cry presentation WITHHELD ({error})"),
            })));
            out.push((id, plan));
            continue;
        }
        let shout = (print && hard && id == basic_shout::WAR_CRY).then(|| basic_shout::load(r, row));
        if hard && class == "nec" && necro_curse::IDS.contains(&id) {
            let client = necro_curse::CurseFx::read(r, id, &name, row);
            let target = TargetStatePlan::read(r, id, row, &states, &overlays, caster);
            let plan = if weaken::contains(id) {
                target.and_then(|target| {
                    let mut plan = client.as_ref().map_or_else(|_| target.plan(), |client| client.plan(Some(target.plan())));
                    let text = if client.is_ok() { " with original cast missile and area waves" } else { "" };
                    let client = client.ok().map(Arc::new);
                    weaken::load(r, row, &states, &target, client.clone(), print)?;
                    if let Some(client) = client {
                        register_state(id, ClassStatePlan::ClientCurse(client, Some(target)));
                    }
                    let recovery = if id == weaken::LIFE_TAP {
                        match life_tap::load(r, row, &overlays, print) {
                            Ok(layer) => {
                                plan.subs.push(layer);
                                " and healed-attacker overlay".into()
                            }
                            Err(error) => format!(". Recovery overlay WITHHELD ({error})"),
                        }
                    } else {
                        String::new()
                    };
                    lines.push((id, format!("{name} ({id}, {class}): installed live curse{text}{recovery}")));
                    Ok(plan)
                })
            } else {
                match (client, target) {
                    (Ok(client), target) => {
                        let status = target.as_ref().map_or_else(|e| format!("target overlay WITHHELD ({e})"), TargetStatePlan::summary);
                        let target = target.ok();
                        let plan = client.plan(target.as_ref().map(TargetStatePlan::plan));
                        register_state(id, ClassStatePlan::ClientCurse(Arc::new(client), target));
                        lines.push((id, format!("{name} ({id}, {class}): original cast missile and rank-scaled area waves; {status}")));
                        Ok(plan)
                    }
                    (Err(e), Ok(target)) => {
                        let plan = target.plan();
                        lines.push((id, format!("{name} ({id}, {class}): {}; area WITHHELD ({e})", target.summary())));
                        register_state(id, ClassStatePlan::TargetState(target));
                        Ok(plan)
                    }
                    (Err(client), Err(target)) => Err(format!("curse client: {client}; target: {target}")),
                }
            };
            if let Err(e) = &plan {
                lines.push((id, format!("{name} ({id}, {class}): WITHHELD ({e})")));
            }
            out.push((id, plan));
            continue;
        }
        if target_state::is_target_state_row(row) {
            let plan = TargetStatePlan::read(r, id, row, &states, &overlays, caster.clone()).map(|target| {
                let plan = target.plan();
                lines.push((id, format!("{name} ({id}, {class}): {}", target.summary())));
                register_state(id, ClassStatePlan::TargetState(target));
                plan
            });
            if hard || plan.is_ok() {
                if let Err(e) = &plan {
                    lines.push((id, format!("{name} ({id}, {class}): WITHHELD (target state: {e})")));
                }
                out.push((id, plan.map(|p| if hard { p } else { with_missiles(r, id, p) })));
                continue;
            }
        }
        if is_state_skill(row, &states) {
            let plan = class_buff_plan(r, id, row, &states, &overlays, &caster).map(|b| {
                let top = plan_of_buff(&b);
                let ov = |o: &Option<CasterPlan>| o.as_ref().map_or("none".to_string(), |o| format!("{} -> {}", o.overlay, o.program));
                lines.push((id, format!("{name} ({id}, {class}): state {} for {} s ({}): overlay1 {} castoverlay {}{}", b.state, b.duration_s(), b.formula, ov(&b.overlay), ov(&b.state_cast), b.caster.as_ref().map_or(String::new(), |c| format!("; caster overlay {} -> {}", c.overlay, c.program)))));
                register_state(id, ClassStatePlan::Buff(b, state_group(&skills, &states, row)));
                top
            });
            if hard || plan.is_ok() {
                if let Err(e) = &plan {
                    lines.push((id, format!("{name} ({id}, {class}): WITHHELD (state skill: {e})")));
                }
                out.push((id, plan.map(|p| if hard { p } else { with_missiles(r, id, p) })));
                continue;
            }
        }
        let plan = match resolve_class_plan(r, id, &name, hard, &caster) {
            Ok(ClassPlanSource::Missile(p)) => {
                let target = format_missile_target(&p);
                lines.push((id, format!("{name} ({id}, {class}): missile {} -> {target}{}{holy_bolt_status}", p.missile, p.caster.as_ref().map_or_else(|| p.caster_withheld.as_ref().map_or(String::new(), |w| format!("; caster overlay WITHHELD ({w})")), |c| format!("; caster overlay {} -> {}", c.overlay, c.program)))));
                Ok(p)
            }
            Ok(ClassPlanSource::CasterOnly { plan: p, missile_err: missile }) => {
                let c = p.caster.as_ref().expect("caster-only plan carries its caster overlay");
                let status = match &shout {
                    Some(Ok(())) => match &war_cry_travel {
                        Some(Ok(plan)) => format!("; SrvDo068 live physical stun ring -> {}", plan.program),
                        Some(Err(error)) => format!("; SrvDo068 live physical stun ring; travel WITHHELD ({error})"),
                        None => "; SrvDo068 live physical stun ring".to_owned(),
                    },
                    Some(Err(error)) => format!("; gameplay WITHHELD ({error})"),
                    None => format!(" alone (missile: {missile})"),
                };
                lines.push((id, format!("{name} ({id}, {class}): caster overlay {} -> {}{status}", c.overlay, c.program)));
                Ok(p)
            }
            Err(e) => Err(e),
        };
        if let Err(e) = &plan {
            lines.push((id, format!("{name} ({id}, {class}): WITHHELD ({e})")));
        }
        out.push((id, plan));
    }
    let t_cp_loop_ms = t_cp1.elapsed().as_secs_f64() * 1e3;
    let t_cp2 = std::time::Instant::now();
    if print {
        timing::load(r, &skills);
        let timelines = class_timelines(r, &skills);
        if let Ok(mut g) = TIMELINES.lock() {
            *g = timelines;
        }
        let t_cp_tl_ms = t_cp2.elapsed().as_secs_f64() * 1e3;
        println!("906 classes split (ms): installers {t_cp_inst_ms:.0}, skill loop {t_cp_loop_ms:.0}, timing+timelines {t_cp_tl_ms:.0}");
        println!("906 classes class casts: {} skills, {} with a plan; {CLASSFX_POLICY}", out.len(), out.iter().filter(|(_, p)| p.is_ok()).count());
        // Per class: active skills with an effect plan of all active skills (the root's "N of M skills play" count).
        let mut per: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for ((_, p), (_, class, _)) in out.iter().zip(class_skill_rows(&skills)) {
            let e = per.entry(class).or_default();
            e.0 += usize::from(p.is_ok());
            e.1 += 1;
        }
        println!("906 classes class casts per class (effect plan / active skills): {}", per.iter().map(|(c, (n, m))| format!("{c} {n}/{m}")).collect::<Vec<_>>().join(", "));
        for (_, l) in &lines {
            println!("906 classes class cast {l}");
        }
        if let Ok(mut g) = STATUS.lock() {
            *g = lines.into_iter().collect();
        }
    }
    // The optional moving layer gets an independent entry. Its bind cannot withhold the accepted caster overlay.
    if let Some(travel) = war_cry_travel {
        out.push((war_cry_presentation::PACK_KEY, travel));
    }
    out.extend(warcry_rings);
    // melee: Throw (2) has no charclass, so the class loop above never plans it: its potion flights and
    // their range-end hit programs (classfx::throw).
    if retail(throw::ID) {
        let throw = throw::SKILL.plan(r);
        if print {
            println!("906 classes class cast Throw (2): {}", match &throw {
                Ok(p) => format!("potion flight {} -> {} (+ {} potion / hit programs)", p.missile, p.program, p.subs.len()),
                Err(error) => format!("WITHHELD ({error})"),
            });
        }
        out.push((throw::ID, throw));
    }
    out.extend(barbarian_warcries::pack_plans(r, &skills, &states, &overlays));
    out.extend(crate::map_particles::castapi::trap::pack_plans(r));
    out.extend(crate::map_particles::castapi::andariel::pack_plans(r)); // Andariel death control programs
    out.extend(crate::map_particles::castapi::suicide::pack_plans(r)); // Suicide minion explosion programs
    out
}

enum ClassPlanSource {
    Missile(MissilePlan),
    CasterOnly { plan: MissilePlan, missile_err: String },
}

/// The plan of a mod's state skill with the missiles the skill launches too, so both are packed.
fn with_missiles(r: Read, id: u32, state: MissilePlan) -> MissilePlan {
    let missiles = crate::map_particles::castapi::resolve_pack_plan(r, id).ok();
    crate::map_particles::castapi::joined_plans(std::iter::once(state).chain(missiles)).expect("the state plan is present")
}

fn format_missile_target(p: &MissilePlan) -> String {
    if !p.program.is_empty() {
        p.program.clone()
    } else if p.model_missile {
        format!("data/hd/missiles/{}.json (model)", p.entity)
    } else if !p.subs.is_empty() {
        format!("carrier ({} sub-programs)", p.subs.len())
    } else {
        format!("data/hd/missiles/{}.json (carrier)", p.entity)
    }
}

fn resolve_class_plan(
    r: Read,
    id: u32,
    name: &str,
    hard: bool,
    caster: &Result<Option<CasterPlan>, String>,
) -> Result<ClassPlanSource, String> {
    let resolved = if hard {
        cast::plan(r, id)
    } else {
        crate::map_particles::castapi::resolve_pack_plan(r, id)
    };
    match resolved {
        Ok(mut p) => {
            match caster {
                Ok(c) => (p.caster, p.caster_withheld) = (c.clone(), None),
                Err(e) if p.caster.is_none() => (p.caster, p.caster_withheld) = (None, Some(e.clone())),
                Err(_) => {}
            }
            Ok(ClassPlanSource::Missile(p))
        }
        Err(missile) => match caster {
            Ok(Some(c)) => {
                let mut p = clip_plan(id, name, "", 1.0);
                p.missile = format!("caster-{}", c.overlay.to_ascii_lowercase());
                p.caster = Some(c.clone());
                Ok(ClassPlanSource::CasterOnly { plan: p, missile_err: missile })
            }
            Ok(None) => Err(format!("missile: {missile}; no castoverlay")),
            Err(e) => Err(format!("missile: {missile}; caster overlay: {e}")),
        },
    }
}

/// skill id -> its class's `combined.timelines` (classes without a readable file are left out: the cast then names
/// cast's Sorceress timelines miss as its release error).
fn class_timelines(read: Read, skills: &[BTreeMap<String, String>]) -> BTreeMap<u32, Arc<Value>> {
    let classes = read(PLAYERCLASS_TXT).map(|b| tsv_rows(&b)).unwrap_or_default();
    let mut by_code: BTreeMap<String, Option<Arc<Value>>> = BTreeMap::new();
    for c in &classes {
        let (Some(name), Some(code)) = (c.get("Player Class").map(|v| v.trim()), c.get("Code").map(|v| v.trim())) else { continue };
        if name.is_empty() || code.is_empty() || code == "sor" {
            continue;
        }
        let path = format!("data/hd/character/player/{}/animation/combined.timelines", name.to_lowercase());
        let t = json_of(read, &path).map_err(|e| println!("906 classes {name} release points WITHHELD ({e})")).ok().map(Arc::new);
        by_code.insert(code.to_string(), t);
    }
    class_skill_rows(skills).into_iter().filter_map(|(id, class, _)| Some((id, by_code.get(&class)?.clone()?))).collect()
}

// Use a private plan instance so parallel tests never replace the live catalogue.
#[cfg(test)]
mod connected_damage_tests;
#[cfg(test)]
mod skill_effect_audit;
#[cfg(test)]
pub(crate) fn installed_consume_state(read: Read) -> ClassState {
    let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
    let states = tsv_rows(&read(STATES_TXT).unwrap());
    let overlays = tsv_rows(&read(OVERLAY_TXT).unwrap());
    let row = skills.iter().find(|r| int(r, "*Id") == Some(381)).unwrap();
    let caster = class_caster(read, row, &overlays);
    let buff = bind_oath::consume_assets(read, row, &states, &overlays, &caster).unwrap();
    ClassState { id: bind_oath::CONSUME, plan: Mutex::new(ClassStatePlan::Consume(buff)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(kv: &[(&str, &str)]) -> BTreeMap<String, String> {
        kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn class_rows_leave_out_sorceress_passives_and_monsters() {
        let skills = vec![
            row(&[("*Id", "0"), ("skill", "Attack"), ("charclass", "")]),
            row(&[("*Id", "36"), ("skill", "Fire Bolt"), ("charclass", "sor")]),
            row(&[("*Id", "6"), ("skill", "Magic Arrow"), ("charclass", "ama")]),
            row(&[("*Id", "8"), ("skill", "Inner Sight"), ("charclass", "ama"), ("passive", "")]),
            row(&[("*Id", "9"), ("skill", "Critical Strike"), ("charclass", "ama"), ("passive", "1")]),
        ];
        let r = class_skill_rows(&skills);
        assert_eq!(r.iter().map(|(id, c, _)| (*id, c.as_str())).collect::<Vec<_>>(), vec![(6, "ama"), (8, "ama")]);
    }

    #[test]
    fn state_skill_rule_needs_aurastate_anim_overlay_and_no_summon() {
        let states = vec![row(&[("state", "shout"), ("overlay1", "shout"), ("castoverlay", "shoutstart")]), row(&[("state", "holyshield"), ("overlay1", "")])];
        assert!(is_state_skill(&row(&[("aurastate", "shout"), ("anim", "SC")]), &states));
        assert!(!is_state_skill(&row(&[("aurastate", "shout"), ("anim", "")]), &states), "aura: no cast animation");
        assert!(!is_state_skill(&row(&[("aurastate", "shout"), ("anim", "SC"), ("summon", "irongolem")]), &states), "summon");
        assert!(!is_state_skill(&row(&[("aurastate", "holyshield"), ("anim", "SC")]), &states), "no overlay");
        assert!(!is_state_skill(&row(&[("anim", "SC")]), &states));
    }

    #[test]
    fn confirmed_warlock_consume_cast_keeps_the_caster_without_starting_or_replacing_the_hold() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let state = installed_consume_state(&read);
        let plan = state.plan(&read).unwrap();
        assert_eq!(plan.skill, 381);
        assert_eq!(plan.missile, "consume_overlay");
        assert_eq!(plan.range_frames, 0.);
        let caster = plan.caster.as_ref().unwrap();
        assert_eq!(caster.overlay, "warlock_shadow_cast_2");
        assert_ne!(caster.program, plan.program);
        assert!(state.pack_host(&plan).is_some());
        let cast = cast::druid_context([1., 2., 3.]);
        assert!(state.spawn(&plan, &cast).unwrap().unwrap().is_empty());
        assert!(state.replaces_running().is_none());
        assert!(state.ends_other_running().is_empty());
    }

    #[test]
    fn confirmed_warlock_hex_cast_never_spawns_or_replaces_the_enchantment() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let states = tsv_rows(&read(STATES_TXT).unwrap());
        let overlays = tsv_rows(&read(OVERLAY_TXT).unwrap());
        for id in [385, 386, 389] {
            let row = skills.iter().find(|r| int(r, "*Id") == Some(id as i32)).unwrap();
            let caster = class_caster(&read, row, &overlays);
            let buff = buff_assets(&read, id, row, &states, &overlays, &caster, (0, String::new())).unwrap();
            let burst = Enchantment::read(&read, &buff, &states).unwrap();
            let state = ClassState { id, plan: Mutex::new(ClassStatePlan::Hex(buff, burst)) };
            let plan = state.plan(&read).unwrap();
            let cast = cast::druid_context([1., 2., 3.]);
            assert_eq!(plan.range_frames, 0.);
            assert_eq!(plan.caster, caster.unwrap());
            assert_ne!(plan.caster.as_ref().unwrap().program, plan.program);
            assert!(state.spawn(&plan, &cast).unwrap().unwrap().is_empty());
            assert!(state.replaces_running().is_none());
            assert!(state.ends_other_running().is_empty());
        }
    }

    #[test]
    fn confirmed_warlock_installed_blast_is_ranked_per_application_only() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let states = tsv_rows(&read(STATES_TXT).unwrap());
        let overlays = tsv_rows(&read(OVERLAY_TXT).unwrap());
        let row = skills.iter().find(|r| int(r, "*Id") == Some(384)).unwrap();
        let blast = EldritchBlast::read(&read, row, &states, &overlays).unwrap();
        let pack = plan_of_buff(&blast.assets);
        assert!(pack.caster.is_none() && pack.subs.is_empty());
        assert_eq!(pack.missile, "eldritchblastperiodic_overlay");
        d2r_particles::pvm::EffectProgram::bind(&read(&pack.program).unwrap()).unwrap();
        let cast = cast::druid_context([1., 2., 3.]);
        for (rank, frames) in [(20, 2000), (0, 1000), (1, 1050)] {
            let applied = blast.applied(Some(rank)).unwrap();
            let top = plan_of_buff(&applied);
            assert_eq!(top.range_frames, frames as f32);
            assert_eq!(top.bundle_key(), pack.bundle_key());
            let units = units_of_buff(&applied, &cast, None);
            assert_eq!(units.len(), 1);
            assert_eq!(units[0].life_s, frames as f32 / 25.);
            assert_eq!(units[0].delay_s, 0.);
            assert!(blast.applied(None).is_err());
            assert_eq!(blast.assets.frames, 0);
        }
        let state = ClassState { id: 384, plan: Mutex::new(ClassStatePlan::EldritchBlast(blast)) };
        assert!(state.spawn(&pack, &cast).unwrap().is_err());
        assert!(state.replaces_running().is_none());
    }

    #[test]
    fn source_skill_overlay_installed_hex_caster_and_state_programs() {
        use std::collections::BTreeSet;

        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let states = tsv_rows(&read(STATES_TXT).unwrap());
        let overlays = tsv_rows(&read(OVERLAY_TXT).unwrap());
        let mut programs = BTreeSet::new();
        let mut keys = BTreeSet::new();
        for id in [385, 386, 389] {
            let skill = skills.iter().find(|r| int(r, "*Id") == Some(id as i32)).unwrap();
            assert!(is_state_skill(skill, &states));
            let caster = class_caster(&read, skill, &overlays);
            let buff = class_buff_plan(&read, id, skill, &states, &overlays, &caster).unwrap();
            let top = plan_of_buff(&buff);
            let cast = top.caster.as_ref().expect("skills.txt castoverlay");
            let state = buff.state_cast.as_ref().expect("states.txt castoverlay");
            assert_eq!(top.program, state.program);
            assert!(keys.insert(cast.bundle_key()));
            assert!(keys.insert(top.bundle_key()));
            for plan in [cast, state] {
                // Invert the lookup independently of entity order and any filename conventions.
                let def = json_of(&read, &plan.definition).unwrap();
                let entities = def["entities"].as_array().unwrap();
                let owners: Vec<_> = entities.iter().filter_map(|entity| {
                    let components = entity["components"].as_array().unwrap();
                    let owns = components.iter().any(|c| {
                        c["type"] == "VfxDefinitionComponent" && c["filename"] == plan.program.as_str()
                    });
                    if !owns {
                        return None;
                    }
                    let filter = components.iter().find(|c| c["type"] == "UnitSourceSkillFilterComponent")?;
                    filter["sourceSkill"].as_str()
                }).collect();
                assert_eq!(owners, [skill["skill"].as_str()], "skill {id}, {}", plan.definition);
                assert!(programs.insert(plan.program.to_ascii_lowercase()));
                let bytes = read(&plan.program).unwrap();
                d2r_particles::pvm::EffectProgram::bind(&bytes).unwrap();
            }

            let mut unknown = skill.clone();
            unknown.insert("skill".into(), "unmatched test source".into());
            let missing = class_caster(&read, &unknown, &overlays);
            assert!(missing.is_err());
            assert!(class_buff_plan(&read, id, &unknown, &states, &overlays, &missing).is_err());
        }
    }

    #[test]
    fn caster_folder_comes_from_the_overlay_character_column() {
        let def = serde_json::json!({"entities": [{"components": [{"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/particles/overlays/necro/x.particles", "hardKillOnDestroy": true}]}]});
        let read = |rel: &str| -> Result<Vec<u8>, String> {
            if rel == "data/hd/overlays/necro/bonecast.json" {
                Ok(serde_json::to_vec(&def).unwrap())
            } else {
                Err(format!("{rel} absent"))
            }
        };
        let overlays = vec![row(&[("overlay", "BoneCast"), ("Character", "Necro")])];
        let s = row(&[("castoverlay", "bonecast"), ("charclass", "nec")]);
        let c = class_caster(&read, &s, &overlays).unwrap().unwrap();
        assert_eq!(c.bundle_key(), "1137castbonecast");
        assert_eq!((c.program.as_str(), c.hard_kill_on_destroy, c.definition.as_str()), ("data/hd/vfx/particles/overlays/necro/x.particles", true, "data/hd/overlays/necro/bonecast.json"));
        assert!(class_caster(&read, &row(&[("castoverlay", "nothere")]), &overlays).unwrap_err().contains("no row"));
        assert_eq!(class_caster(&read, &row(&[("castoverlay", "")]), &overlays), Ok(None));
    }

    #[test]
    fn resolve_overlay_supports_norm_key_fallback_multi_vfx_and_errors() {
        let multi = serde_json::json!({"entities": [
            {"name": "main", "components": [
                {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/test/classfx_multi_main.particles", "hardKillOnDestroy": false},
                {"type": "TransformDefinitionComponent", "position": {"x": 1, "y": 2, "z": 3}}
            ]},
            {"name": "light", "components": [
                {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/test/classfx_multi_light.particles", "hardKillOnDestroy": true}
            ]}
        ]});
        let single = serde_json::json!({"entities": [
            {"name": "root", "components": [
                {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/test/classfx_fire_cast_2.particles", "hardKillOnDestroy": false}
            ]}
        ]});
        let read = |rel: &str| -> Result<Vec<u8>, String> {
            match rel {
                "data/hd/overlays/sorceress/castfx_2.json" => Ok(serde_json::to_vec(&multi).unwrap()),
                "data/hd/overlays/sorceress/fire_cast_2.json" => Ok(serde_json::to_vec(&single).unwrap()),
                "data/hd/overlays/sorceress/empty.json" => Ok(br#"{"entities":[]}"#.to_vec()),
                _ => Err(format!("{rel} absent")),
            }
        };
        let overlays = vec![
            row(&[("overlay", "castfx2"), ("Character", "Sorceress")]),
            row(&[("overlay", "fire_cast_2"), ("Character", "Sorceress")]),
            row(&[("overlay", "empty"), ("Character", "Sorceress")]),
            row(&[("overlay", "missing2"), ("Character", "Sorceress")]),
        ];
        let (def_path, programs, filtered) = resolve_overlay_vfx(&read, "castfx2", &overlays, None).unwrap();
        assert_eq!(def_path, "data/hd/overlays/sorceress/castfx_2.json");
        assert_eq!(filtered, None);
        assert_eq!(programs.len(), 2);
        assert_eq!(programs[0].program, "data/hd/vfx/test/classfx_multi_main.particles");
        assert_eq!(programs[1].program, "data/hd/vfx/test/classfx_multi_light.particles");
        assert_eq!(crate::map_particles::castapi::state::hard_kill_of("data/hd/vfx/test/classfx_multi_main.particles"), Some(false));
        assert_eq!(crate::map_particles::castapi::state::hard_kill_of("data/hd/vfx/test/classfx_multi_light.particles"), Some(true));

        let caster = class_caster(&read, &row(&[("castoverlay", "castfx2")]), &overlays).unwrap().unwrap();
        assert_eq!(caster.definition, "data/hd/overlays/sorceress/castfx_2.json");
        assert_eq!(caster.program, "data/hd/vfx/test/classfx_multi_main.particles");
        assert_eq!(caster.offset, [1.0, 2.0, 3.0]);
        assert!(!caster.hard_kill_on_destroy);

        let lit = named_overlay(&read, "fire_cast_2", &overlays).unwrap();
        assert_eq!(lit.definition, "data/hd/overlays/sorceress/fire_cast_2.json");
        assert_eq!(lit.program, "data/hd/vfx/test/classfx_fire_cast_2.particles");

        assert!(named_overlay(&read, "empty", &overlays).unwrap_err().contains("no program"));
        assert!(named_overlay(&read, "missing2", &overlays).unwrap_err().contains("missing2.json absent"));
    }

    #[test]
    #[ignore = "changes process-global skill, unit or player state that parallel tests read; run alone with --include-ignored --exact"]
    fn installed_bind_demon_opening_reuses_the_warlock_caster_program() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let overlays = tsv_rows(&read(OVERLAY_TXT).unwrap());
        let row = |id| skills.iter().find(|row| int(row, "*Id") == Some(id)).unwrap();
        let skill = crate::classes::BIND_DEMON;
        let bind = row(skill as i32);
        let plan = bind_demon_plan(&read, bind, &overlays).unwrap();
        assert!(plan.program.is_empty() && plan.subs.is_empty());
        assert_eq!(plan.range_frames, 15.);
        assert!(class_caster(&read, bind, &overlays).unwrap().is_none());
        assert_eq!(plan.caster, class_caster(&read, row(376), &overlays).unwrap());
        let caster = plan.caster.as_ref().unwrap();
        assert_eq!(caster.definition, "data/hd/overlays/warlock/warlock_shadow_cast_2.json");
        assert!(caster.program.ends_with("/ShadowCastOverlay_Red.particles"));
        assert!(!caster.hard_kill_on_destroy);
        assert!(uses_delayed_release(skill));

        let aim = [[1., 2., 3.], [4., 5., 6.]];
        assert!(!bind_demon_overlay_pending());
        bind_demon_opened(aim[0], aim[1]);
        assert!(bind_demon_overlay_pending());
        assert_eq!(take_bind_demon_opening(), Some(aim));
        assert_eq!(take_bind_demon_opening(), None);

        use d2r_particles::pvm::{EffectProgram, InstanceConfig, SeedPolicy, SlotRule};
        let program = Arc::new(EffectProgram::bind(&read(&caster.program).unwrap()).unwrap());
        let config = InstanceConfig {
            seed: SeedPolicy::Native { root_word: 7 },
            slot_rule: SlotRule::Native,
            effect_id: 1,
            native_axes: true,
            ..Default::default()
        };
        let mut instance = cast::new_instance(program, config).unwrap();
        for frame in 0..120 {
            let age = frame as f32 / 60.;
            instance.set_owner_pose([age, 0., 0.], [0., 0., 0., 1.]);
            instance.set_effect_running(age < plan.range_s());
            instance.tick_frame(1. / 60.).unwrap();
        }
        assert!(instance.spawned_totals.iter().any(|&count| count > 0));
        println!("Bind Demon original opening allocated particles by layer {:?}", instance.spawned_totals);
    }

    #[test]
    fn non_retail_class_plan_routes_through_generic_and_falls_back_to_castoverlay() {
        let skills_txt = concat!(
            "skill\t*Id\tcharclass\tsrvdofunc\tlob\tsrvmissile\tcltmissile\tcastoverlay\tsummon\n",
            "test_client_bolt\t910\tama\t\t\t\ttestbolt\ttestcast\t\n",
            "test_lob_bolt\t911\tama\t\t1\ttestbolt\t\t\t\n",
            "test_summon_only\t912\tnec\t\t\t\t\ttestcast\ttestminion\n",
            "test_bare_melee\t913\tbar\t\t\t\t\t\t\n",
        );
        let missiles_txt = "Missile\tVel\tVelLev\tRange\tpSrvDoFunc\ntestbolt\t16\t0\t30\t1\n";
        let missiles_json = serde_json::json!({"testbolt": "test_bolt"}).to_string();
        let bolt_def = serde_json::json!({
            "entities": [{"name": "root", "components": [{"type": "VfxDefinitionComponent", "filename": "fx/test_bolt.particles"}]}]
        }).to_string();
        let cast_def = serde_json::json!({
            "entities": [{"components": [{"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/particles/overlays/common/test_cast.particles"}]}]
        }).to_string();
        let overlays_txt = "overlay\tCharacter\ntestcast\tCommon\n";
        let files: BTreeMap<&str, Vec<u8>> = BTreeMap::from([
            (SKILLS_TXT, skills_txt.as_bytes().to_vec()),
            (crate::map_particles::cast::MISSILES_TXT, missiles_txt.as_bytes().to_vec()),
            (crate::map_particles::cast::MISSILES_JSON, missiles_json.into_bytes()),
            ("data/hd/missiles/test_bolt.json", bolt_def.into_bytes()),
            (OVERLAY_TXT, overlays_txt.as_bytes().to_vec()),
            ("data/hd/overlays/common/testcast.json", cast_def.into_bytes()),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or_else(|| format!("{rel} absent"));
        let skills = tsv_rows(skills_txt.as_bytes());
        let overlays = tsv_rows(overlays_txt.as_bytes());

        // Non-retail skill with only cltmissile resolves via generic presenter and keeps its class castoverlay.
        let caster_910 = class_caster(&read, &skills[0], &overlays);
        assert!(matches!(resolve_class_plan(&read, 910, "test_client_bolt", true, &caster_910), Ok(ClassPlanSource::CasterOnly { .. })));
        match resolve_class_plan(&read, 910, "test_client_bolt", false, &caster_910).unwrap() {
            ClassPlanSource::Missile(p) => {
                assert_eq!(p.missile, "testbolt");
                assert_eq!(p.program, "fx/test_bolt.particles");
                assert_eq!(p.caster.as_ref().unwrap().overlay, "testcast");
            }
            ClassPlanSource::CasterOnly { .. } => panic!("expected generic missile plan for non-retail cltmissile skill"),
        }

        // Non-retail lob skill resolves via generic presenter where legacy cast::plan refuses lob.
        assert!(resolve_class_plan(&read, 911, "test_lob_bolt", true, &Ok(None)).is_err());
        match resolve_class_plan(&read, 911, "test_lob_bolt", false, &Ok(None)).unwrap() {
            ClassPlanSource::Missile(p) => {
                assert_eq!(p.missile, "testbolt");
                assert_eq!(p.program, "fx/test_bolt.particles");
            }
            ClassPlanSource::CasterOnly { .. } => panic!("expected generic lob plan"),
        }

        // Non-retail missileless summon/buff/melee skill falls back cleanly to its castoverlay.
        let caster_912 = class_caster(&read, &skills[2], &overlays);
        match resolve_class_plan(&read, 912, "test_summon_only", false, &caster_912).unwrap() {
            ClassPlanSource::CasterOnly { plan, .. } => {
                assert!(plan.program.is_empty());
                assert_eq!(plan.missile, "caster-testcast");
                assert_eq!(plan.caster.as_ref().unwrap().program, "data/hd/vfx/particles/overlays/common/test_cast.particles");
            }
            ClassPlanSource::Missile(_) => panic!("expected caster-only fallback for missileless skill"),
        }

        // Non-retail skill with neither missile nor castoverlay stays withheld.
        let err = resolve_class_plan(&read, 913, "test_bare_melee", false, &Ok(None)).err().expect("expected bare melee to stay withheld");
        assert!(err.contains("no castoverlay"), "{err}");
    }

    #[test]
    fn a_mod_state_skill_packs_the_missiles_it_launches_too() {
        let entity = |program: &str| serde_json::json!({"entities": [{"name": "root", "components": [{"type": "VfxDefinitionComponent", "filename": program}]}]}).to_string();
        let files: BTreeMap<&str, String> = BTreeMap::from([
            (SKILLS_TXT, "skill\t*Id\tcharclass\tskilldesc\tanim\taurastate\tauralencalc\tcltmissile\ntest_state_bolt\t910\tama\tdesc\tSC\tteststate\t50\ttestbolt\n".into()),
            (STATES_TXT, "state\toverlay1\nteststate\ttestaura\n".into()),
            (OVERLAY_TXT, "overlay\tCharacter\ntestaura\tCommon\n".into()),
            (crate::map_particles::cast::MISSILES_TXT, "Missile\tVel\tVelLev\tRange\ntestbolt\t16\t0\t30\n".into()),
            (crate::map_particles::cast::MISSILES_JSON, serde_json::json!({"testbolt": "test_bolt"}).to_string()),
            ("data/hd/missiles/test_bolt.json", entity("fx/test_bolt.particles")),
            ("data/hd/overlays/common/testaura.json", entity("fx/test_aura.particles")),
        ]);
        let read = |rel: &str| files.get(rel).map(|v| v.clone().into_bytes()).ok_or_else(|| format!("{rel} absent"));
        let rows = |table: &str| tsv_rows(&read(table).unwrap());
        let (skills, states, overlays) = (rows(SKILLS_TXT), rows(STATES_TXT), rows(OVERLAY_TXT));
        let state = plan_of_buff(&class_buff_plan(&read, 910, &skills[0], &states, &overlays, &Ok(None)).unwrap());
        let plan = with_missiles(&read, 910, state);
        let programs: Vec<&str> = plan.all().iter().map(|p| p.program.as_str()).filter(|p| !p.is_empty()).collect();
        assert_eq!(programs, ["fx/test_aura.particles", "fx/test_bolt.particles"]);
    }

    #[test]
    fn format_missile_target_describes_particle_model_and_carrier_plans() {
        let base = MissilePlan {
            skill: 910,
            skill_name: "test".into(),
            creation: crate::map_particles::cast::Creation::Single,
            missile: "test_missile".into(),
            vel: 16,
            subtiles_per_frame: 0.75,
            speed_world_per_s: 10.0,
            range_frames: 25.0,
            accel: 0,
            light: None,
            explosion: None,
            always_explode: false,
            entity: "test_entity".into(),
            programs: Vec::new(),
            program: "fx/test.particles".into(),
            offset: [0.0; 3],
            track_transition: None,
            subs: Vec::new(),
            caster: None,
            caster_withheld: None,
            model_missile: false,
        };
        assert_eq!(format_missile_target(&base), "fx/test.particles");

        let mut model = base.clone();
        model.program.clear();
        model.model_missile = true;
        assert_eq!(format_missile_target(&model), "data/hd/missiles/test_entity.json (model)");

        let mut carrier_subs = base.clone();
        carrier_subs.program.clear();
        carrier_subs.subs.push(crate::map_particles::cast::SubPlan {
            role: crate::map_particles::cast::SubRole::Unit,
            plan: base.clone(),
        });
        assert_eq!(format_missile_target(&carrier_subs), "carrier (1 sub-programs)");

        let mut carrier_empty = base;
        carrier_empty.program.clear();
        assert_eq!(format_missile_target(&carrier_empty), "data/hd/missiles/test_entity.json (carrier)");
    }
}
