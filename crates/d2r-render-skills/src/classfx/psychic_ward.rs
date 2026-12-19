//! Connected Psychic Ward. An ordinary cast can play its caster overlay. Only the
//! confirmed holder of state 206 gets the persistent layer, until the state goes away.

use super::{
    BuffPlan, CastInput, CasterPlan, MissilePlan, Read, EffectUnit, buff_assets,
    int,
};
use crate::map_particles::cast::CastReport;
use crate::map_particles::castapi::{
    Fixed,
    state::{EndMode, end_mode, hard_kill_of},
};
use std::{collections::BTreeMap, sync::Arc};

pub(crate) const ID: u32 = 387;
// Deliberately distinct from the ordinary skill and caster labels used by
// name-based viewer recasts and group replacement.
const HOLD: &str = "Psychic Ward (state 206)";

pub(super) fn assets(
    read: Read,
    row: &BTreeMap<String, String>,
    states: &[BTreeMap<String, String>],
    overlays: &[BTreeMap<String, String>],
    caster: &Result<Option<CasterPlan>, String>,
) -> Result<BuffPlan, String> {
    if int(row, "*Id") != Some(ID as i32)
        || row.get("skill").map(String::as_str) != Some("Psychic Ward")
        || row.get("charclass").map(String::as_str) != Some("war")
        || int(row, "srvdofunc") != Some(18)
        || row.get("aurastate").map(String::as_str) != Some("psychicward")
        || !row.get("auralencalc").is_some_and(|s| s.trim().is_empty())
    {
        return Err("unsupported Psychic Ward skill or duration".into());
    }
    let state = states
        .iter()
        .find(|r| r.get("state") == row.get("aurastate"))
        .filter(|r| int(r, "*ID") == Some(206) && r.get("overlay1") == row.get("aurastate"))
        .ok_or("missing Psychic Ward state 206 overlay")?;
    overlays
        .iter()
        .find(|r| r.get("overlay") == state.get("overlay1"))
        .filter(|r| {
            int(r, "*ID") == Some(297) && r.get("Character").map(String::as_str) == Some("warlock")
        })
        .ok_or("missing Psychic Ward overlay 297")?;

    // The shared Still pack has no timer. Absorb values and stun length
    // are not the duration of this state.
    let buff = buff_assets(read, ID, row, states, overlays, caster, (0, String::new()))?;
    if buff.overlay.is_none() || buff.state_cast.is_some() {
        return Err("unsupported Psychic Ward state layers".into());
    }
    Ok(buff)
}

/// One confirmed application. The frame owner supplies the drawn player's
/// root and attaches the resulting overlay via other, never Follow.
pub(crate) fn unit(plan: &MissilePlan, cast: &CastInput) -> Result<EffectUnit, String> {
    if plan.skill != ID || plan.missile != "psychicward_overlay" || plan.range_frames != 0.0 {
        return Err("expected the connected Psychic Ward plan".into());
    }
    if !cast.origin.iter().all(|v| v.is_finite()) {
        return Err("Psychic Ward holder has no finite root".into());
    }
    Ok(EffectUnit {
        missile: None,
        program: plan.program.clone(),
        anchor: cast.origin,
        delay_s: 0.0,
        life_s: f32::INFINITY,
        offset: plan.offset,
        track: None,
        missile_frames: None,
        motion: Arc::new(Fixed { dir: cast.facing }),
        running_for_life: true,
        hide_at_end: hard_kill_of(&plan.program)
            .ok_or("unknown Psychic Ward destruction policy")?,
        light: true,
        label: HOLD.into(),
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: false,
    })
}

/// Before removal or a fresh application, retire only this player's active
/// state layer. On true, stop following the owner so a tail cannot follow a
/// later player assigned the same ID. No live root or new plan is required.
pub(crate) fn retire(player: u32, owner: Option<u32>, report: &mut CastReport) -> bool {
    if owner != Some(player)
        || report.class_skill != Some(ID)
        || report.skill != HOLD
        || report.finished
        || report.ended_by_cast
    {
        return false;
    }
    match end_mode(&report.program) {
        EndMode::SoftStop => report.ended_by_cast = true,
        EndMode::Cut => report.finished = true,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::{
        CastSkill, ClassState, ClassStatePlan, OVERLAY_TXT, SKILLS_TXT,
        STATES_TXT, class_caster, plan_of_buff, tsv_rows,
    };
    use super::*;
    use crate::map_particles::cast::druid_context;
    use crate::map_particles::castapi::state::soft_stop_on;
    use std::sync::Mutex;

    #[test]
    fn confirmed_warlock_ward_installed_cast_and_hold_are_independent() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let states = tsv_rows(&read(STATES_TXT).unwrap());
        let overlays = tsv_rows(&read(OVERLAY_TXT).unwrap());
        let row = skills.iter().find(|r| int(r, "*Id") == Some(387)).unwrap();
        let caster = class_caster(&read, row, &overlays);
        let buff = assets(&read, row, &states, &overlays, &caster).unwrap();
        let pack = plan_of_buff(&buff);
        let state = ClassState {
            id: ID,
            plan: Mutex::new(ClassStatePlan::PsychicWard(buff)),
        };
        let cast = druid_context([1., 2., 3.]);
        assert!(state.spawn(&pack, &cast).unwrap().unwrap().is_empty());
        assert!(state.replaces_running().is_none());
        assert!(state.ends_other_running().is_empty());
        assert_eq!(state.plan(&read).unwrap().bundle_key(), pack.bundle_key());
        assert_ne!(pack.caster.as_ref().unwrap().program, pack.program);
        assert!(pack.subs.is_empty());
        assert_eq!(pack.entity, "data/hd/overlays/warlock/psychicward.json");
        d2r_particles::pvm::EffectProgram::bind(&read(&pack.program).unwrap()).unwrap();

        let hold = unit(&pack, &cast).unwrap();
        assert_eq!(hold.anchor, cast.origin);
        assert_eq!(hold.delay_s, 0.);
        assert_eq!(hold.life_s, f32::INFINITY);
        assert!(hold.running_for_life && !hold.hide_at_end && hold.missile_frames.is_none());
        assert!(unit(&pack, &druid_context([f32::NAN; 3])).is_err());
        let mut report = CastReport {
            class_skill: Some(ID),
            skill: hold.label,
            program: hold.program,
            ..Default::default()
        };
        assert!(retire(8, Some(8), &mut report));
        assert_eq!(report.ended_by_cast, soft_stop_on());
        assert_eq!(report.finished, !soft_stop_on());

        let mut changed = row.clone();
        changed.insert("auralencalc".into(), "ln12".into());
        assert!(assets(&read, &changed, &states, &overlays, &caster).is_err());
        assert!(assets(&read, row, &[], &overlays, &caster).is_err());
        assert!(assets(&read, row, &states, &[], &caster).is_err());
    }

    #[test]
    fn confirmed_warlock_ward_renewal_retires_only_the_previous_holders_layer() {
        let fresh = || CastReport {
            class_skill: Some(ID),
            skill: HOLD.into(),
            ..Default::default()
        };
        let mut previous = fresh();
        let mut peer = fresh();
        let mut caster = CastReport {
            skill: "Psychic Ward caster".into(),
            ..fresh()
        };
        let mut blast = CastReport {
            class_skill: Some(384),
            ..fresh()
        };
        assert!(!retire(8, None, &mut previous));
        assert!(!retire(8, Some(9), &mut peer));
        assert!(!retire(8, Some(8), &mut caster));
        assert!(!retire(8, Some(8), &mut blast));
        assert!(retire(8, Some(8), &mut previous));
        assert!(!retire(8, Some(8), &mut previous));
        let mut renewed = fresh();
        assert!(retire(8, Some(8), &mut renewed));
        assert!(retire(9, Some(9), &mut peer));
        assert!(!caster.finished && !caster.ended_by_cast);
        assert!(!blast.finished && !blast.ended_by_cast);
    }
}
