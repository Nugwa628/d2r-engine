//! Connected demon skills. Cast art is separate from effects on a confirmed
//! state holder. Blood Oath is passive and has no visible state layer.

use super::{
    BuffPlan, CastInput, CasterPlan, MissilePlan, Read, EffectUnit, buff_assets,
    clip_plan, int,
};
use crate::map_particles::cast::CastReport;
use crate::map_particles::castapi::{
    Fixed,
    state::{EndMode, end_mode, hard_kill_of},
};
use std::{collections::BTreeMap, sync::Arc};

pub(crate) const ENGORGE: u32 = 379;
pub(crate) const CONSUME: u32 = 381;
const HOLD: &str = "Consume (state 208)";
type Row = BTreeMap<String, String>;

fn matches_skill(row: &Row, id: u32, name: &str, state: &str, target: &str) -> bool {
    int(row, "*Id") == Some(id as i32)
        && row.get("skill").map(String::as_str) == Some(name)
        && row.get("charclass").map(String::as_str) == Some("war")
        && row.get("pettype").map(String::as_str) == Some("demon")
        && row.get("aurastate").map(String::as_str) == Some(state)
        && int(row, "requirespettype") == Some(1)
        && int(row, target) == Some(1)
}

/// Engorge consumes a corpse and buffs owned demons. Its installed state
/// program has no layers. Keep the separate skill cast overlay and leave the
/// non-rendering pet state out of the particle pack.
pub(super) fn engorge(
    row: &Row,
    caster: &Result<Option<CasterPlan>, String>,
) -> Result<MissilePlan, String> {
    if !matches_skill(row, ENGORGE, "Engorge", "engorge", "TargetCorpse") {
        return Err("unsupported Engorge targeting".into());
    }
    let overlay = caster
        .as_ref()
        .map_err(Clone::clone)?
        .as_ref()
        .ok_or("missing Engorge caster overlay")?;
    let mut plan = clip_plan(ENGORGE, "Engorge", "", 1.0);
    plan.missile = format!("caster-{}", overlay.overlay.to_ascii_lowercase());
    plan.caster = Some(overlay.clone());
    Ok(plan)
}

/// Prepare the original player layer without a local clock. The sacrificed
/// monster and the owner's active state have independent lifetimes.
pub(super) fn consume_assets(
    read: Read,
    row: &Row,
    states: &[Row],
    overlays: &[Row],
    caster: &Result<Option<CasterPlan>, String>,
) -> Result<BuffPlan, String> {
    if !matches_skill(row, CONSUME, "Consume", "consume", "TargetPet")
        || row.get("auralencalc").map(String::as_str) != Some("ln12")
    {
        return Err("unsupported Consume targeting or duration".into());
    }
    let state = states
        .iter()
        .find(|r| r.get("state") == row.get("aurastate"))
        .filter(|r| {
            int(r, "*ID") == Some(208)
                && int(r, "nosend") != Some(1)
                && r.get("overlay1").map(String::as_str) == Some("warlockconsume")
        })
        .ok_or("missing Consume state 208")?;
    overlays
        .iter()
        .find(|r| r.get("overlay") == state.get("overlay1"))
        .filter(|r| int(r, "*ID") == Some(306) && r.get("Character").map(String::as_str) == Some("warlock"))
        .ok_or("missing Consume overlay 306")?;
    let buff = buff_assets(read, CONSUME, row, states, overlays, caster, (0, String::new()))?;
    if buff.overlay.is_none() || buff.state_cast.is_some() {
        return Err("unsupported Consume state layers".into());
    }
    Ok(buff)
}

/// The frame owner supplies and tracks the exact drawn player's root.
/// No viewer avatar lookup or cast release delay belongs on a state receipt.
pub(crate) fn consume_unit(plan: &MissilePlan, cast: &CastInput) -> Result<EffectUnit, String> {
    if plan.skill != CONSUME
        || plan.missile != "consume_overlay"
        || plan.range_frames != 0.0
        || !cast.origin.iter().all(|v| v.is_finite())
    {
        return Err("expected the connected Consume plan and a finite player root".into());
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
        hide_at_end: hard_kill_of(&plan.program).ok_or("unknown Consume destruction policy")?,
        light: true,
        label: HOLD.into(),
        host_ints: Vec::new(),
        seed: None,
        policies: Vec::new(),
        model_missile: false,
    })
}

/// Detach the tail from the player on true. The cast layer and other players
/// may share a skill number but must survive this particular removal.
pub(crate) fn retire(player: u32, owner: Option<u32>, report: &mut CastReport) -> bool {
    if owner != Some(player)
        || report.class_skill != Some(CONSUME)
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
        OVERLAY_TXT, SKILLS_TXT, STATES_TXT, class_caster, class_skill_rows,
        plan_of_buff, tsv_rows,
    };
    use super::*;
    use crate::map_particles::cast::druid_context;
    use crate::map_particles::castapi::state::soft_stop_on;
    use d2r_particles::pvm::{EffectProgram, asset::Model};

    #[test]
    fn confirmed_warlock_bindoath_installed_passive_and_corpse_cast() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let states = tsv_rows(&read(STATES_TXT).unwrap());
        let overlays = tsv_rows(&read(OVERLAY_TXT).unwrap());
        let oath = skills.iter().find(|r| int(r, "*Id") == Some(378)).unwrap();
        assert_eq!(int(oath, "passive"), Some(1));
        assert_eq!(oath["passivestate"], "bloodoath");
        let hidden = states
            .iter()
            .find(|r| r["state"] == oath["passivestate"])
            .unwrap();
        assert_eq!((int(hidden, "*ID"), int(hidden, "nosend")), (Some(195), Some(1)));
        assert!(hidden["overlay1"].is_empty());
        assert!(!class_skill_rows(&skills).iter().any(|r| r.0 == 378));

        let row = skills.iter().find(|r| int(r, "*Id") == Some(379)).unwrap();
        let caster = class_caster(&read, row, &overlays);
        let plan = engorge(row, &caster).unwrap();
        assert!(plan.program.is_empty() && plan.subs.is_empty());
        let cast = plan.caster.unwrap();
        assert_eq!(cast.overlay, "warlock_shadow_cast_2");
        EffectProgram::bind(&read(&cast.program).unwrap()).unwrap();
        assert!(engorge(oath, &caster).is_err());
        assert!(engorge(row, &Ok(None)).is_err());

        let pet = states.iter().find(|r| r["state"] == row["aurastate"]).unwrap();
        assert_eq!(int(pet, "*ID"), Some(211));
        assert_eq!(pet["overlay1"], "engorgestate");
        assert_eq!(row["auralencalc"], "ln56");
        assert_eq!((int(row, "Param5"), int(row, "Param6")), (Some(125), Some(75)));
        let old = buff_assets(
            &read,
            ENGORGE,
            row,
            &states,
            &overlays,
            &caster,
            (0, String::new()),
        )
        .unwrap();
        let layer = old.overlay.unwrap();
        assert_eq!(layer.definition, "data/hd/overlays/warlock/engorgestate.json");
        let bytes = read(&layer.program).unwrap();
        let model = Model::read(&bytes).unwrap();
        assert!(model.objects.iter().any(|o| o.kind == "CParticleEffect"));
        assert!(!model.objects.iter().any(|o| o.kind == "CLayerCompileCache"));
        assert!(EffectProgram::bind(&bytes).is_err());
    }

    #[test]
    fn confirmed_warlock_bindoath_consume_uses_only_the_confirmed_player_root() {
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let states = tsv_rows(&read(STATES_TXT).unwrap());
        let overlays = tsv_rows(&read(OVERLAY_TXT).unwrap());
        let row = skills.iter().find(|r| int(r, "*Id") == Some(381)).unwrap();
        assert_eq!((int(row, "Param1"), int(row, "Param2")), (Some(1000), Some(500)));
        let caster = class_caster(&read, row, &overlays);
        let buff = consume_assets(&read, row, &states, &overlays, &caster).unwrap();
        let mut plan = plan_of_buff(&buff);
        assert_eq!(plan.entity, "data/hd/overlays/warlock/warlockconsume.json");
        assert_ne!(plan.caster.as_ref().unwrap().program, plan.program);
        EffectProgram::bind(&read(&plan.program).unwrap()).unwrap();
        let cast = druid_context([1., 2., 3.]);
        let unit = consume_unit(&plan, &cast).unwrap();
        assert_eq!(unit.anchor, cast.origin);
        assert_eq!((unit.delay_s, unit.life_s), (0., f32::INFINITY));
        assert!(unit.missile_frames.is_none() && unit.running_for_life && !unit.hide_at_end);
        assert!(consume_unit(&plan, &druid_context([f32::NAN; 3])).is_err());
        let mut report = CastReport {
            class_skill: Some(CONSUME),
            skill: unit.label,
            program: unit.program,
            ..Default::default()
        };
        assert!(retire(8, Some(8), &mut report));
        assert_eq!(report.ended_by_cast, soft_stop_on());
        assert_eq!(report.finished, !soft_stop_on());
        assert!(!retire(8, Some(8), &mut report));
        plan.range_frames = 1000.;
        assert!(consume_unit(&plan, &cast).is_err());
        plan.range_frames = 0.;
        plan.skill = ENGORGE;
        assert!(consume_unit(&plan, &cast).is_err());
        let mut wrong = row.clone();
        wrong.insert("TargetPet".into(), String::new());
        assert!(consume_assets(&read, &wrong, &states, &overlays, &caster).is_err());
        assert!(consume_assets(&read, row, &[], &overlays, &caster).is_err());
        assert!(consume_assets(&read, row, &states, &[], &caster).is_err());
    }

    #[test]
    fn confirmed_warlock_bindoath_retirement_is_player_and_layer_specific() {
        let mut report = CastReport {
            class_skill: Some(CONSUME),
            skill: HOLD.into(),
            ..Default::default()
        };
        assert!(!retire(7, Some(8), &mut report));
        assert!(!retire(7, None, &mut report));
        report.skill = "Consume caster".into();
        assert!(!retire(7, Some(7), &mut report));
        report.skill = HOLD.into();
        report.class_skill = Some(ENGORGE);
        assert!(!retire(7, Some(7), &mut report));
        assert!(!report.finished && !report.ended_by_cast);
        report.class_skill = Some(CONSUME);
        assert!(retire(7, Some(7), &mut report));
        assert!(!retire(7, Some(7), &mut report));
    }
}
