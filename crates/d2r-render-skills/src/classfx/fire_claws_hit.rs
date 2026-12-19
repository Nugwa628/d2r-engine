//! Fire Claws 239 hit art (druid, CL1.skill-239): the skills.txt `srvoverlay` (fire_hit) on the struck target.
//!
//! Source: D2MOO `SKILLS_SrvDo002_..._FireClaws` (Skills.cpp, legacy code reconstruction): with a valid
//! `wSrvOverlay` and a damage record whose result flags have DAMAGERESULTFLAG_SUCCESSFULHIT, the server calls
//! `UNITS_SetOverlay(pTarget, wSrvOverlay, 0)`; the client draws that overlay on the target. The installed row has
//! srvdofunc 2, srvoverlay fire_hit; overlay.txt fire_hit is Character common -> data/hd/overlays/common/fire_hit.json.
//! Its life is the classic overlay clock ([`overlay_clock`]: *Frames from celheaders.dcx, AnimRate). The hit itself
//! comes from the skill-test strike port ([`super::transformed_melee`]); in the connected client the server's overlay
//! message would start it (not wired here). `D2R_FIRE_CLAWS_HIT=0` turns it off. D2R parity: HYPOTHESIS.
use super::ring_presentation::{self, Presentation};
use super::{clip_plan, named_overlay, CasterPlan, MissilePlan, Read};
use crate::map_particles::cast::{tsv_rows, SKILLS_TXT};
use crate::map_particles::castapi::overlay_clock::overlay_clock;
use crate::map_particles::castapi::state::FollowUnit;
use crate::map_particles::castapi::{CastInput, CastSkill, EffectUnit};
use crate::map_units::Unit;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub(super) const ID: u32 = 239;
pub const OFF_ENV: &str = "D2R_FIRE_CLAWS_HIT";
static HIT: Mutex<Option<(CasterPlan, f32)>> = Mutex::new(None);

pub(super) struct FireClawsHit;
pub(super) static SKILL: FireClawsHit = FireClawsHit;

fn off() -> bool {
    std::env::var(OFF_ENV).is_ok_and(|v| v.trim() == "0")
}

pub(super) fn skill(skill: u32) -> Option<&'static dyn CastSkill> {
    (skill == ID && !off()).then_some(&SKILL as &dyn CastSkill)
}

/// The fire_hit overlay and its life from the installed row (`srvdofunc` 2 with `srvoverlay`).
pub(super) fn load(read: Read, row: &BTreeMap<String, String>, overlays: &[BTreeMap<String, String>], install: bool) -> Result<MissilePlan, String> {
    let result = (|| {
        if row.get("srvdofunc").map(|v| v.trim()) != Some("2") {
            return Err("Fire Claws srvdofunc is not 2".to_string());
        }
        let name = row.get("srvoverlay").map(|v| v.trim()).filter(|v| !v.is_empty()).ok_or("Fire Claws has no srvoverlay")?;
        let overlay = named_overlay(read, name, overlays)?;
        let life_s = overlay_clock(read, name)?.owner_seconds();
        let mut plan = clip_plan(ID, "Fire Claws", &overlay.program, life_s);
        plan.entity = overlay.definition.clone();
        plan.offset = overlay.offset;
        Ok((plan, overlay, life_s))
    })();
    if install {
        *HIT.lock().unwrap_or_else(|e| e.into_inner()) = result.as_ref().ok().map(|(_, o, l)| (o.clone(), *l));
    }
    result.map(|(plan, _, _)| plan)
}

/// One successful Fire Claws hit on `target` (SrvDo002 SUCCESSFULHIT): the overlay follows the target's life.
pub(super) fn on_hit(target: &Unit, clock: u64) {
    if off() {
        return;
    }
    let Some((overlay, life_s)) = HIT.lock().ok().and_then(|g| g.clone()) else { return };
    let unit = EffectUnit {
        missile: None,
        program: overlay.program.clone(),
        anchor: target.pos,
        delay_s: 0.,
        life_s,
        offset: overlay.offset,
        track: None,
        missile_frames: None,
        motion: Arc::new(FollowUnit::for_life(target)),
        running_for_life: true,
        hide_at_end: overlay.hard_kill_on_destroy,
        light: true,
        label: overlay.overlay.clone(),
        host_ints: Vec::new(),
        seed: None,
        policies: vec!["SrvDo002 srvoverlay on a successful hit (D2MOO, legacy code reconstruction); classic overlay clock life".into()],
        model_missile: false,
    };
    ring_presentation::enqueue(Presentation { skill: ID, name: "Fire Claws", missile: None, event: "fireclawshit", clock, target: Some(target.id), units: vec![unit] });
}

impl CastSkill for FireClawsHit {
    fn id(&self) -> u32 {
        ID
    }
    fn sources(&self) -> &'static [&'static str] {
        &["skills.txt 239 srvdofunc 2, srvoverlay fire_hit", "D2MOO SKILLS_SrvDo002 UNITS_SetOverlay on SUCCESSFULHIT", "overlay.txt fire_hit (common) + celheaders.dcx clock"]
    }
    fn off_switch(&self) -> Option<(&'static str, &'static str)> {
        Some((OFF_ENV, "turned off by D2R_FIRE_CLAWS_HIT=0"))
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = tsv_rows(&read(SKILLS_TXT)?);
        let overlays = tsv_rows(&read(super::OVERLAY_TXT)?);
        let row = skills.iter().find(|r| r.get("*Id").map(|v| v.trim()) == Some("239")).ok_or("skills.txt has no row 239")?;
        load(read, row, &overlays, false)
    }
    fn spawn(&self, _plan: &MissilePlan, _cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        // The cast draws nothing; the overlay starts at the hit (on_hit).
        Some(Ok(Vec::new()))
    }
    fn units_later(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fire_claws_hit_overlay_from_the_installed_row() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        let plan = SKILL.plan(&read).unwrap();
        println!("FIRECLAWS {} {} life {} s offset {:?}", plan.entity, plan.program, plan.range_s(), plan.offset);
        assert_eq!(plan.entity, "data/hd/overlays/common/fire_hit.json");
        assert!(plan.program.ends_with(".particles"));
        assert!(plan.range_s() > 0.0);
    }
}
