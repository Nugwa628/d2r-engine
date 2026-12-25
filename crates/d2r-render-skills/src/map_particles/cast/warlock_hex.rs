//! Source-specific Hex enchantment bursts. The cast pose owns the separate caster effect.
//! A confirmed state application owns only the burst, with the connected one-shot clock.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::{CastFx, CasterPlan, MissilePlan, Read, State, int};
use crate::map_particles::castapi::{Fixed, EffectUnit, overlay_clock::overlay_clock, state::BuffPlan};

/// The only supported player-state to skill pairs. Check the installed join during planning.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Hex {
    state: u16,
    skill: u32,
}

impl Hex {
    const ALL: [Self; 3] = [
        Self { state: 198, skill: 385 },
        Self { state: 200, skill: 386 },
        Self { state: 202, skill: 389 },
    ];

    pub fn from_state(state: u16) -> Option<Self> {
        Self::ALL.into_iter().find(|h| h.state == state && crate::skill_identity::retail(h.skill))
    }

    pub fn from_skill(skill: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|h| h.skill == skill && crate::skill_identity::retail(h.skill))
    }

    pub fn state(self) -> u16 {
        self.state
    }

    pub fn skill(self) -> u32 {
        self.skill
    }

    fn label(self) -> String {
        format!("Hex enchantment state {}", self.state)
    }

    pub(super) fn retire(self, player: u32, owner: Option<u32>, report: &mut super::CastReport) -> bool {
        use crate::map_particles::castapi::state::{EndMode, end_mode};
        if owner != Some(player) || report.class_skill != Some(self.skill)
            || report.finished || report.ended_by_cast || report.skill != self.label()
        {
            return false;
        }
        match end_mode(&report.program) {
            EndMode::SoftStop => report.ended_by_cast = true,
            EndMode::Cut => report.finished = true,
        }
        true
    }
}

/// Prepared alongside the class plan. Do not read tables on the frame thread or
/// use the duration of a gameplay buff as the lifetime of a one-shot overlay.
#[derive(Clone, Debug)]
pub(crate) struct Enchantment {
    hex: Hex,
    overlay: CasterPlan,
    seconds: f32,
}

impl Enchantment {
    pub(crate) fn read(
        read: Read,
        buff: &BuffPlan,
        states: &[BTreeMap<String, String>],
    ) -> Result<Self, String> {
        let hex = Hex::from_skill(buff.skill).ok_or("unsupported Hex skill")?;
        let mut rows = states
            .iter()
            .filter(|row| int(row, "*ID") == Some(i32::from(hex.state)));
        let row = rows.next().ok_or("missing Hex state")?;
        let overlay = buff.state_cast.as_ref().ok_or("missing Hex enchantment")?;
        if rows.next().is_some()
            || !row.get("state").is_some_and(|s| s.eq_ignore_ascii_case(&buff.state))
            || row.get("castoverlay") != Some(&overlay.overlay)
            || buff.overlay.is_some()
            || overlay.hard_kill_on_destroy
            || overlay.program.is_empty()
            || !overlay.offset.iter().all(|v| v.is_finite())
        {
            return Err(format!("unsupported Hex state {} for skill {}", hex.state, hex.skill));
        }
        let seconds = overlay_clock(read, &overlay.overlay)?.owner_seconds();
        Ok(Self {
            hex,
            overlay: overlay.clone(),
            seconds,
        })
    }

    fn unit(&self, plan: &MissilePlan, origin: [f32; 3]) -> Result<EffectUnit, String> {
        if plan.skill != self.hex.skill
            || plan.program != self.overlay.program
            || plan.entity != self.overlay.definition
            || plan.offset != self.overlay.offset
            || !origin.iter().all(|v| v.is_finite())
        {
            return Err("unavailable Hex owner or mismatched enchantment plan".into());
        }
        Ok(EffectUnit {
            missile: None,
            program: self.overlay.program.clone(),
            anchor: origin,
            delay_s: 0.,
            life_s: self.seconds,
            offset: self.overlay.offset,
            track: None,
            missile_frames: None,
            motion: Arc::new(Fixed { dir: [0., 0., 1.] }),
            running_for_life: true,
            hide_at_end: false,
            light: true,
            label: self.hex.label(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            model_missile: false,
        })
    }

    /// The caller has admitted an exact assigned player and owns delivery and retirement.
    /// Use the same drawn-player follow path as other confirmed Warlock effects.
    pub(super) fn effect(&self, state: &mut State, player: u32) -> Result<CastFx, String> {
        let origin = super::player_caster::other_root_pos(player).ok_or("missing Hex owner")?;
        let plan = state
            .plans
            .get(&self.hex.skill)
            .ok_or("missing Hex plan")?
            .as_ref()
            .map_err(Clone::clone)?;
        let unit = self.unit(plan, origin)?;
        let release = super::Release {
            time: 0.,
            bone: String::new(),
            offset: [0.; 3],
        };
        let mut fx = CastFx::fx_of_unit(state, unit, &release, None, 0, 1).map_err(|e| e.to_string())?;
        fx.overlay = true;
        fx.motion = None;
        fx.other = Some(player);
        Ok(fx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classfx::{class_buff_plan, class_caster};
    use crate::map_particles::cast::{
        SKILLS_TXT, caster_spec, json_of, new_instance, pack_specs, prepared_program_key, clip_release,
        report_keys, reuse_bind_demon_overlay, tsv_rows, unique_programs,
    };
    use crate::map_particles::castapi::state::{OVERLAY_TXT, STATES_TXT, plan_of_buff};
    use d2r_particles::pvm::{EffectProgram, InstanceConfig, SeedPolicy, SlotRule};
    use serde_json::json;
    use std::collections::BTreeSet;

    fn read(path: &str) -> Result<Vec<u8>, String> {
        d2r_assets::gamefiles::require().read(path).map_err(|e| e.to_string())
    }

    fn assert_emits(program: &str, seconds: f32) {
        let original = EffectProgram::bind(&read(program).unwrap()).unwrap();
        let mut instance = new_instance(
            Arc::new(original),
            InstanceConfig {
                seed: SeedPolicy::Native { root_word: 7 },
                slot_rule: SlotRule::Native,
                effect_id: 1,
                native_axes: true,
                ..Default::default()
            },
        )
        .unwrap();
        for _ in 0..(seconds * 60.).ceil() as usize {
            instance.set_owner_pose([0.; 3], [0., 0., 0., 1.]);
            instance.set_effect_running(true);
            instance.tick_frame(1. / 60.).unwrap();
        }
        assert!(
            instance.spawned_totals.iter().any(|&count| count > 0),
            "{program}: no births while running"
        );
    }

    #[test]
    fn native_hex_retirement_leaves_the_caster_and_other_owners_alone() {
        use crate::map_particles::cast::CastReport;
        for hex in Hex::ALL {
            let fresh = || CastReport {
                class_skill: Some(hex.skill),
                skill: hex.label(),
                ..Default::default()
            };
            let mut active = fresh();
            let mut caster = CastReport { skill: "test caster".into(), ..fresh() };
            assert!(!hex.retire(8, Some(9), &mut active));
            assert!(!hex.retire(8, None, &mut active));
            assert!(!hex.retire(8, Some(8), &mut caster));
            for other in Hex::ALL.into_iter().filter(|h| *h != hex) {
                assert!(!other.retire(8, Some(8), &mut active));
            }
            assert!(hex.retire(8, Some(8), &mut active));
            assert!(active.finished || active.ended_by_cast);
            assert!(!hex.retire(8, Some(8), &mut active));
            assert!(!caster.finished && !caster.ended_by_cast);
        }
    }

    #[test]
    fn native_hex_state_and_skill_domains_are_exact() {
        for state in 0..=u16::from(u8::MAX) {
            let expected = match state {
                198 => Some(385),
                200 => Some(386),
                202 => Some(389),
                _ => None,
            };
            assert_eq!(Hex::from_state(state).map(Hex::skill), expected);
            if let Some(skill) = expected {
                assert_eq!(Hex::from_skill(skill).map(Hex::state), Some(state));
            }
        }
        for other in [0, 198, 200, 202, 384, 387, 388, 390, u32::MAX] {
            assert_eq!(Hex::from_skill(other), None);
        }
    }

    #[test]
    fn native_hex_installed_caster_only_uses_distinct_pack_sources_and_emits() {
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let overlays = tsv_rows(&read(OVERLAY_TXT).unwrap());
        let timeline = json_of(&read, "data/hd/character/player/warlock/animation/combined.timelines").unwrap();
        let clip = "1hs_cast";
        let seconds = timeline["timelines"][clip]["duration"].as_f64().unwrap() as f32;
        assert!(clip_release(&timeline, clip).unwrap().time < seconds);
        let mut keys = BTreeSet::new();
        let mut sources = BTreeSet::new();
        for hex in Hex::ALL {
            let row = skills.iter().find(|r| int(r, "*Id") == Some(hex.skill as i32)).unwrap();
            assert_eq!(row["charclass"], "war");
            let caster = class_caster(&read, row, &overlays).unwrap().unwrap();
            let spec = caster_spec(&caster);
            assert_eq!(spec.source, caster.program);
            assert!(keys.insert(spec.key.clone()));
            assert!(sources.insert(spec.source.to_ascii_lowercase()));
            let report = [json!({"caster": caster.overlay, "key": spec.key, "source": spec.source})];
            assert_eq!(
                prepared_program_key(&report, &caster.program),
                Some(spec.key.as_str())
            );
            assert_emits(&spec.source, seconds);
        }
    }

    #[test]
    fn native_hex_installed_enchantments_without_caster_use_only_the_confirmed_burst() {
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let states = tsv_rows(&read(STATES_TXT).unwrap());
        let overlays = tsv_rows(&read(OVERLAY_TXT).unwrap());
        let mut plans = Vec::new();
        let mut report = Vec::new();
        let mut keys = BTreeMap::new();
        for hex in Hex::ALL {
            let row = skills.iter().find(|r| int(r, "*Id") == Some(hex.skill as i32)).unwrap();
            let withheld = Err("caster unavailable".into());
            let buff = class_buff_plan(&read, hex.skill, row, &states, &overlays, &withheld).unwrap();
            let burst = Enchantment::read(&read, &buff, &states).unwrap();
            assert_eq!(burst.hex, hex);
            let mut plan = plan_of_buff(&buff);
            assert!(plan.caster.is_none());
            let at = [11., 2., 14.];
            let unit = burst.unit(&plan, at).unwrap();
            assert_eq!(unit.anchor, at);
            assert_eq!(unit.delay_s, 0.);
            assert_eq!(unit.missile_frames, None);
            assert!(unit.running_for_life && !unit.hide_at_end);
            assert!(unit.life_s > 0. && unit.life_s < buff.duration_s());
            assert_eq!(unit.program, plan.program);
            assert_emits(&unit.program, unit.life_s);
            assert!(burst.unit(&plan, [f32::NAN; 3]).is_err());
            let mut wrong = buff.clone();
            wrong.skill = if hex.skill == 385 { 386 } else { 385 };
            assert!(Enchantment::read(&read, &wrong, &states).is_err());
            plan.skill = wrong.skill;
            assert!(burst.unit(&plan, at).is_err());
            plan.skill = hex.skill;
            assert!(keys.insert(plan.program.clone(), String::new()).is_none());
            report.push(json!({"source": plan.program, "key": plan.bundle_key()}));
            plans.push(plan);
        }
        let unique = unique_programs(&plans);
        assert_eq!(unique.len(), 3);
        assert_eq!(unique.len(), plans.len());
        assert!(unique.iter().copied().zip(&plans).all(|(a, b)| std::ptr::eq(a, b)));
        let specs = pack_specs(&plans);
        assert_eq!(specs.len(), plans.len());
        report.reverse();
        report_keys(&report, &mut keys);
        let mut seen = BTreeSet::new();
        for (plan, spec) in plans.iter().zip(specs) {
            assert_eq!(keys[&plan.program], spec.key);
            assert_eq!(spec.source, plan.program);
            assert!(seen.insert(spec.key));
            let stale = [json!({"skill": plan.skill, "refused": "unresolved"})];
            assert!(!reuse_bind_demon_overlay(&stale, plan));
            assert_eq!(prepared_program_key(&stale, &plan.program), None);
        }
    }
}
