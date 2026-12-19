//! Visual target states from the installed curse and caster-area handlers.

use super::*;
use crate::map_particles::castapi::{curse::CURSE_HIT_RUNNING_S, state::{FollowUnit, LEVEL}, unit_sub};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::map_units::{HD_PER_SUBTILE, units_in_radius};

pub(super) fn is_target_state_row(row: &BTreeMap<String, String>) -> bool {
    matches!(int(row, "srvdofunc"), Some(6 | 30))
}

#[derive(Clone, Copy)]
enum Center {
    Caster,
    CastPoint,
    SelectedUnit,
}

pub(super) struct TargetStatePlan {
    id: u32,
    name: String,
    state: String,
    frames: i32,
    duration_formula: String,
    radius_formula: String,
    params: [i32; 8],
    radius_hd: f32,
    center: Center,
    target_layer: CasterPlan,
    start_layer: Option<CasterPlan>,
    caster: Result<Option<CasterPlan>, String>,
    start_missing: Option<String>,
}

impl TargetStatePlan {
    pub(super) fn layers(&self) -> (&CasterPlan, Option<&CasterPlan>) {
        (&self.target_layer, self.start_layer.as_ref())
    }

    pub(super) fn read(read: Read, id: u32, skill: &BTreeMap<String, String>, states: &[BTreeMap<String, String>], overlays: &[BTreeMap<String, String>], caster: Result<Option<CasterPlan>, String>) -> Result<Self, String> {
        // The target registry contains hostile monsters. Admit the installed filter combinations
        // observed for these two handlers. Other target types have no equivalent in the preview.
        let center = match (int(skill, "srvdofunc"), int(skill, "aurafilter")) {
            (Some(30), Some(2 | 3)) => Center::CastPoint,
            (Some(61), Some(16514)) if id == 81 => Center::CastPoint,
            (Some(59), Some(2)) if id == 86 => Center::SelectedUnit,
            (Some(6), Some(34179 | 50563)) => Center::Caster,
            (handler, filter) => return Err(format!("handler {handler:?} / aurafilter {filter:?}: target eligibility unresolved")),
        };
        let state = skill.get("auratargetstate").map(|v| v.trim()).filter(|v| !v.is_empty()).ok_or("no auratargetstate")?;
        let state_row = states.iter().find(|r| r.get("state").is_some_and(|name| name.eq_ignore_ascii_case(state))).ok_or_else(|| format!("states.txt has no {state}"))?;
        let name = skill.get("skill").cloned().unwrap_or_default();
        let (frames, duration_formula) = duration_frames(skill)?;
        let radius_formula = skill.get("aurarangecalc").filter(|formula| !formula.trim().is_empty()).ok_or("no aurarangecalc")?;
        let params = std::array::from_fn(|index| int(skill, &format!("Param{}", index + 1)).unwrap_or(0));
        let radius = d2r_game::missile_unit_hit::eval_skill_calc(radius_formula, &params, LEVEL, &|_| None)?;
        if radius <= 0 || frames <= 0 {
            return Err(format!("curse radius {radius} subtiles or duration {frames} frames is nonpositive"));
        }
        let overlay = |key: &str| state_row.get(key).map(|v| v.trim()).filter(|v| !v.is_empty());
        let target_layer = named_overlay(read, overlay("overlay1").ok_or("target state has no overlay1")?, overlays)?;
        let (start_layer, start_missing) = match overlay("castoverlay").map(|o| named_overlay(read, o, overlays)).transpose() {
            Ok(o) => (o, None),
            Err(e) => (None, Some(e)),
        };
        Ok(Self { id, name, state: state.to_owned(), frames, duration_formula, radius_formula: radius_formula.to_owned(),
            params, radius_hd: radius as f32 * HD_PER_SUBTILE, center, target_layer, start_layer, start_missing, caster })
    }

    pub(super) fn summary(&self) -> String {
        let mut line = format!("target state {} -> {} within {:.1} HD for {} frames ({} at level {LEVEL})", self.state, self.target_layer.program, self.radius_hd, self.frames, self.duration_formula);
        if let Some(start) = &self.start_layer {
            line.push_str(&format!(" and start overlay {} -> {}", start.overlay, start.program));
        }
        if let Some(missing) = &self.start_missing {
            line.push_str(&format!(". Target start overlay unavailable ({missing})"));
        }
        if let Err(missing) = &self.caster {
            line.push_str(&format!(". Caster overlay unavailable ({missing})"));
        }
        let center = match self.center {
            Center::Caster => "around the caster",
            Center::CastPoint => "around the cast point",
            Center::SelectedUnit => "under the cast point",
        };
        line.push_str(&format!(". Nearby hostile units {center}, sampled at the press. Target stat changes, immunity and state replacement are unresolved"));
        line
    }

    pub(super) fn plan(&self) -> MissilePlan {
        let plan_of = |o: &CasterPlan, time: f32| {
            let mut plan = clip_plan(self.id, &self.name, &o.program, time);
            plan.entity = o.definition.clone();
            plan.offset = o.offset;
            plan
        };
        let mut plan = plan_of(&self.target_layer, self.frames as f32 / CLASSIC_HZ);
        if let Some(start) = self.start_layer.as_ref().filter(|s| !s.program.eq_ignore_ascii_case(&plan.program)) {
            plan.subs.push(unit_sub(plan_of(start, CURSE_HIT_RUNNING_S)));
        }
        match &self.caster {
            Ok(overlay) => plan.caster = overlay.clone(),
            Err(reason) => plan.caster_withheld = Some(reason.clone()),
        }
        plan
    }

    pub(super) fn units(&self, cast: &CastInput) -> Vec<EffectUnit> {
        self.units_for(cast, self.radius_hd, self.frames)
    }

    pub(super) fn ranked_units(&self, cast: &CastInput, rank: i32) -> Vec<EffectUnit> {
        let eval = |formula| d2r_game::missile_unit_hit::eval_skill_calc(formula, &self.params, rank, &|_| None);
        match (eval(&self.radius_formula), eval(&self.duration_formula)) {
            (Ok(radius), Ok(frames)) if radius > 0 && frames > 0 => {
                self.units_for(cast, radius as f32 * HD_PER_SUBTILE, frames)
            }
            _ => Vec::new(),
        }
    }

    fn units_for(&self, cast: &CastInput, radius: f32, frames: i32) -> Vec<EffectUnit> {
        let center = match self.center {
            Center::Caster => cast.origin,
            Center::CastPoint | Center::SelectedUnit => cast.target,
        };
        let mut targets = units_in_radius(center, radius);
        if matches!(self.center, Center::SelectedUnit) {
            let distance = |position: [f32; 3]| (position[0] - center[0]).hypot(position[2] - center[2]);
            targets.retain(|target| distance(target.pos) <= target.radius_hd);
            targets.sort_by(|a, b| distance(a.pos).total_cmp(&distance(b.pos)).then(a.id.cmp(&b.id)));
            targets.truncate(1);
        }
        if sweep_on() {
            println!("906 classes target state skill {}: {} targets {} for {} frames program {}", self.id, self.state, targets.len(), frames, self.target_layer.program);
        }
        self.units_on(cast, targets, frames, radius)
    }

    /// The target overlay (and start overlay) on each of `targets` for `frames`; CL1.skill-8: Inner Sight passes the
    /// units that took its state at the cast rank.
    pub(super) fn units_on(&self, cast: &CastInput, targets: Vec<crate::map_units::Unit>, frames: i32, radius: f32) -> Vec<EffectUnit> {
        let mut units = Vec::new();
        for target in targets {
            let motion = Arc::new(FollowUnit::new(target.id, target.pos, target.facing));
            let mut unit = |o: &CasterPlan, life_s: f32, hide_at_end: bool| {
                units.push(EffectUnit {
                    missile: None,
                    program: o.program.clone(), anchor: target.pos, delay_s: cast.release.time.max(0.0), life_s,
                    offset: o.offset, track: None, missile_frames: None, motion: motion.clone(), running_for_life: true,
                    hide_at_end, light: false, label: self.name.clone(), host_ints: Vec::new(), seed: None,
                    policies: vec![format!("{} on target {}", self.summary(), target.id)],
                    model_missile: false,
                });
            };
            unit(&self.target_layer, frames as f32 / CLASSIC_HZ, self.target_layer.hard_kill_on_destroy);
            if let Some(start) = &self.start_layer {
                unit(start, CURSE_HIT_RUNNING_S, false);
            }
        }
        if units.is_empty() {
            println!("906 classes {}: no live target within {:.1} HD of the state center", self.name, radius);
        }
        units
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_state_reads_radius_duration_and_handler_center() {
        let row = |entries: &[(&str, &str)]| entries.iter().map(|&(k, v)| (k.to_string(), v.to_string())).collect();
        let mut skill = row(&[("skill", "Test State"), ("srvdofunc", "30"), ("aurafilter", "3"), ("aurarangecalc", "ln12"), ("auralencalc", "ln34"), ("auratargetstate", "curse"), ("Param1", "7"), ("Param2", "2"), ("Param3", "50"), ("Param4", "5")]);
        let states = [row(&[("state", "curse"), ("overlay1", "target")])];
        let overlays = [row(&[("overlay", "target"), ("Character", "Test")])];
        let read = |path: &str| {
            assert_eq!(path, "data/hd/overlays/test/target.json");
            Ok(br#"{"entities":[{"components":[{"type":"VfxDefinitionComponent","filename":"data/hd/vfx/test.particles"}]}]}"#.to_vec())
        };
        assert!(is_target_state_row(&skill));
        let preview = TargetStatePlan::read(&read, 1, &skill, &states, &overlays, Ok(None)).unwrap();
        assert_eq!(preview.plan().program, "data/hd/vfx/test.particles");
        assert_eq!(preview.frames, 50);
        assert_eq!(preview.radius_hd, 7.0 * HD_PER_SUBTILE);
        assert!(matches!(preview.center, Center::CastPoint));
        skill.insert("srvdofunc".into(), "6".into());
        skill.insert("aurafilter".into(), "34179".into());
        skill.insert("aurarangecalc".into(), "ln56".into());
        skill.insert("Param5".into(), "15".into());
        skill.insert("Param6".into(), "1".into());
        let preview = TargetStatePlan::read(&read, 1, &skill, &states, &overlays, Ok(None)).unwrap();
        assert!(matches!(preview.center, Center::Caster));
        assert_eq!(preview.radius_hd, 15.0 * HD_PER_SUBTILE);
    }
}
