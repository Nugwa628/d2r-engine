//! The original Rabies target overlay. The installed missiles have no HD entity.
use super::*;
use crate::map_particles::cast::{EffectOverlay, MISSILES_JSON};
use crate::map_particles::castapi::{
    state::FollowUnit, CastTicker, EffectMotion, TickCtx, TickOut,
};
use crate::map_particles::diablo::CLASSIC_HZ;
use crate::prepared::packaging::SimulationHost;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub(super) const ID: u32 = 238;
pub(super) static SKILL: RabiesVisual = RabiesVisual;
static PLAN: Mutex<Option<MissilePlan>> = Mutex::new(None);
static PENDING: AtomicUsize = AtomicUsize::new(0);

pub(super) fn load(
    read: Read,
    skill: &BTreeMap<String, String>,
    states: &[BTreeMap<String, String>],
    overlays: &[BTreeMap<String, String>],
    install: bool,
) -> Result<MissilePlan, String> {
    if install {
        // The classic overlay.txt height term of the carrier (`barbarian_warcries`).
        barbarian_warcries::install_shared_heights(read);
    }
    let result = (|| {
        let state = skill.get("auratargetstate").filter(|state| state.as_str() == "rabies")
            .ok_or("Rabies target state missing")?;
        let row = states.iter().find(|row| row.get("state") == Some(state) && int(row, "*ID") == Some(112))
            .ok_or("Rabies state 112 missing")?;
        let overlay = row.get("overlay1").filter(|overlay| overlay.as_str() == "rabiesplague")
            .ok_or("Rabies state has no installed plague overlay")?;
        let definition = named_overlay(read, overlay, overlays)?;
        if !definition.hard_kill_on_destroy {
            return Err("Rabies plague overlay has an unsupported soft stop".into());
        }
        let map = json_of(read, MISSILES_JSON)?;
        if ["rabiesplague", "rabiescontagion"].into_iter().any(|key| map[key].as_str() != Some("null")) {
            return Err("Rabies missile presentation differs from the installed null bindings".into());
        }
        let frames = int(skill, "ELen").filter(|&frames| frames > 0).ok_or("Rabies has no baseline duration")?;
        let mut plan = clip_plan(ID, "Rabies", &definition.program, frames as f32 / CLASSIC_HZ);
        plan.entity = definition.definition;
        plan.offset = definition.offset;
        Ok(plan)
    })();
    if install {
        let mut plan = PLAN.lock().map_err(|_| "Rabies visual plan lock poisoned")?;
        *plan = result.as_ref().ok().cloned();
    }
    result
}

pub(super) fn ready() -> bool {
    PLAN.lock().is_ok_and(|plan| plan.is_some())
}

pub(super) fn pending() -> bool {
    PENDING.load(Ordering::Relaxed) != 0
}

pub(super) struct RabiesVisual;

impl CastSkill for RabiesVisual {
    fn id(&self) -> u32 {
        ID
    }

    fn sources(&self) -> &'static [&'static str] {
        &["states.txt rabies overlay1 -> installed common/rabiesplague OverlayDefinition",
          "missiles.json rabiesplague and rabiescontagion have null HD entities"]
    }

    fn plan(&self, _read: Read) -> Result<MissilePlan, String> {
        PLAN.lock().ok().and_then(|plan| plan.clone()).ok_or_else(|| "Rabies overlay not loaded".into())
    }

    fn pack_host(&self, _plan: &MissilePlan) -> Option<SimulationHost> {
        let sim = d2r_particles::pvm::InstanceConfig {
            seed: d2r_particles::pvm::SeedPolicy::Reference,
            slot_rule: d2r_particles::pvm::SlotRule::ReferenceAddsSlot,
            allow_reference_stubs: true,
            ..Default::default()
        };
        Some(SimulationHost(Arc::new(EffectOverlay { sim })))
    }

    fn spawn(&self, _plan: &MissilePlan, _cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some(Ok(Vec::new()))
    }

    fn ticker(&self, _plan: &MissilePlan, _cast: &CastInput) -> Option<Box<dyn CastTicker>> {
        PENDING.fetch_add(1, Ordering::Relaxed);
        Some(Box::new(CarrierTicker))
    }
}

struct CarrierTicker;

impl Drop for CarrierTicker {
    fn drop(&mut self) {
        // The renderer also drops the ticker when a cast is cancelled or the class changes.
        PENDING.fetch_sub(1, Ordering::Relaxed);
    }
}

impl CastTicker for CarrierTicker {
    fn frame(&mut self, _frame: u32, ctx: &TickCtx) -> TickOut {
        let (targets, active) = rabies_spread::claim_overlays();
        let born = cast::clock(0.0);
        let mut units = Vec::with_capacity(targets.len());
        for target in targets {
            if sweep_on() {
                println!("906 classes rabies overlay mount {}", serde_json::json!({
                    "unit": target.unit, "deadline": target.deadline, "remaining": target.remaining,
                    "anchor": target.pos, "offset": ctx.plan.offset, "program": ctx.plan.program,
                }));
            }
            let motion = Attached {
                follow: FollowUnit::new(target.unit, target.pos, target.facing),
                deadline: target.deadline,
                born,
                ended: AtomicBool::new(false),
                moved: AtomicBool::new(false),
            };
            units.push(EffectUnit {
                missile: None,
                program: ctx.plan.program.clone(),
                anchor: target.pos,
                delay_s: 0.,
                life_s: target.remaining as f32 / CLASSIC_HZ,
                // Overlay.txt Yoffset + the carrier's OverlayHeight column; off: `D2R_OVERLAY_HEIGHT=0`.
                offset: {
                    let mut offset = ctx.plan.offset;
                    offset[1] += barbarian_warcries::monster_lift(&ctx.plan.program, &target.monstats);
                    offset
                },
                track: None,
                missile_frames: None,
                motion: Arc::new(motion),
                running_for_life: true,
                hide_at_end: true,
                light: false,
                label: format!("Rabies carrier {}", target.unit),
                host_ints: Vec::new(),
                seed: None,
                policies: vec!["Installed Rabies overlay1 on the living carrier's root with its HD entity offset. Hard removal when the carrier dies or its original deadline expires. The installed carrier and contagion missile rows have no HD entity.".into()],
                model_missile: false,
            });
        }
        TickOut { units, done: !active && ctx.t_s > ctx.cast.clip_s }
    }
}

struct Attached {
    follow: FollowUnit,
    deadline: u64,
    born: f64,
    ended: AtomicBool,
    moved: AtomicBool,
}

impl EffectMotion for Attached {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let path = self.follow.path(t);
        if sweep_on() && path.0.iter().any(|v| v.abs() > 0.01)
            && !self.moved.swap(true, Ordering::Relaxed)
        {
            println!("906 classes rabies overlay follow {}", serde_json::json!({
                "unit": self.follow.id, "deadline": self.deadline, "delta": path.0,
            }));
        }
        path
    }

    fn speed_at(&self, t: f32) -> f32 {
        self.follow.speed_at(t)
    }

    fn rotation_at(&self, t: f32) -> Option<[f32; 4]> {
        self.follow.rotation_at(t)
    }

    fn live_range_s(&self) -> Option<f32> {
        if let Some(remaining) = rabies_spread::overlay_left(self.follow.id, self.deadline) {
            // The visual clock can run faster than the registry. Only the carrier decides when to cut.
            let age = (cast::clock(self.born) - self.born).max(0.0) as f32;
            return Some(age + remaining as f32 / CLASSIC_HZ);
        }
        if sweep_on() && !self.ended.swap(true, Ordering::Relaxed) {
            println!("906 classes rabies overlay retire {}", serde_json::json!({
                "unit": self.follow.id, "deadline": self.deadline,
            }));
        }
        Some(0.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_rabies_overlay_uses_the_state_and_null_missile_bindings() {
        assert!(!rabies_waits_for_carrier(243));
        assert!(!rabies_waits_for_carrier(66));
        let game = d2r_assets::gamefiles::require();
        let read = |path: &str| game.read(path).map_err(|error| error.to_string());
        let skills = tsv_rows(&read(SKILLS_TXT).unwrap());
        let states = tsv_rows(&read(STATES_TXT).unwrap());
        let overlays = tsv_rows(&read(OVERLAY_TXT).unwrap());
        let row = skills.iter().find(|row| int(row, "*Id") == Some(ID as i32)).unwrap();
        let plan = load(&read, row, &states, &overlays, false).unwrap();
        assert_eq!(plan.entity, "data/hd/overlays/common/rabiesplague.json");
        assert_eq!(plan.program, "data/hd/vfx/particles/overlays/common/rabiesplague/vfx_rabiesplague.particles");
        assert_eq!(plan.offset, [0.; 3]);
        assert!(plan.caster.is_none() && plan.subs.is_empty());
    }
}
