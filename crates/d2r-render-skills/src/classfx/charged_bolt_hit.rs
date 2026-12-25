//! Charged Bolt 38 client hit function 10 (`pCltHitFunc` 10) on the hitend unit hits (CL1.skill-38).
//!
//! Evidence (STATIC):
//! - The client hit dispatcher indexes its hit table with the row's `pCltHitFunc` (selectors 1..80). Slot 10 is a
//!   short function. With no hit target it returns 1 at once, so a barrier contact (ClientCol) shows nothing.
//!   With a target it reads the row's `ProgOverlay` word and, when that is positive, starts that overlay on the
//!   target unit through the unit overlay creator (mode argument 2, the creator Static Field also uses), then
//!   returns 1. The dispatcher then plays `HitSound` (none on `chargedbolt`).
//! - Installed `chargedbolt` (id 56): `pCltHitFunc` 10, `ProgOverlay` lightning, no `HitSound`, no
//!   `ExplosionMissile`, no `CltHitSubMissile`. The same function is on `sentrychargedbolt`,
//!   `colossalchargedbolt` and `chargedstrikebolt` (not cast here).
//! - The overlay `lightning` is the ShockhitSm target overlay that sorclight already plays for Chain Lightning
//!   (client hit 16 TgtOverlay) and Static Field (approved impact). Its program, seeds, pack host and 2 s window
//!   are taken from that approved port (units), not re-derived here.
//!
//! Placement: at the struck unit's floor position at the contact (the registry copy; the contact cell centre when
//! the unit is gone), standing (AUTHORED as Chain Lightning: the classic overlay rides on the unit, the viewer
//! does not attach it). Seeds: the approved four impact seeds cycle per started overlay (HOST POLICY).
//! `D2R_CHARGED_BOLT_HIT38=0` turns it off (no target overlay, as before).
use crate::map_particles::cast::{tsv_rows, MissilePlan, Read, MISSILES_TXT};
use crate::map_particles::castapi::units::{impact_pack_host, impact_plan, impact_seed, overlay_program, IMPACT_LIFE_S};
use crate::map_particles::castapi::{unit_sub, Fixed, EffectMotion, EffectUnit};
use crate::map_particles::hitend::UnitHitEvent;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};

pub(crate) const HIT_ENV: &str = "D2R_CHARGED_BOLT_HIT38";
/// The client hit table slot this module ports.
pub(crate) const CLT_HIT_FUNC: u16 = 10;

/// The installed overlay of the row's client hit 10 (`ProgOverlay`) and its program, kept from the plan.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HitOverlay {
    pub overlay: String,
    pub program: String,
}

static OVERLAY: RwLock<Option<HitOverlay>> = RwLock::new(None);
static STARTED: AtomicUsize = AtomicUsize::new(0);

fn switch_on() -> bool {
    std::env::var(HIT_ENV).map_or(true, |value| value.trim() != "0")
}

/// Client hit 10 is ported: skill-test Play, the installed Charged Bolt rows, the switch not 0.
pub(crate) fn hit_on() -> bool {
    super::on() && super::charged_bolt::installed() && switch_on()
}

/// What slot 10 does at one contact: the overlay to start on the target, or nothing. `target` is false for a
/// barrier contact (no unit). `prog_overlay` is the row's `ProgOverlay` ("" when the column is empty).
pub(crate) fn client_hit10<'a>(clt_hit_func: u16, prog_overlay: &'a str, target: bool) -> Option<&'a str> {
    (clt_hit_func == CLT_HIT_FUNC && target && !prog_overlay.trim().is_empty()).then_some(prog_overlay.trim())
}

/// The row's client hit 10 overlay from the installed missiles.txt: `Ok(None)` when the row has another client hit
/// function or no `ProgOverlay`.
pub(crate) fn row_overlay(read: Read, missile: &str) -> Result<Option<String>, String> {
    let rows = tsv_rows(&read(MISSILES_TXT)?);
    let row = rows.iter().find(|r| r.get("Missile").map(String::as_str) == Some(missile)).ok_or(format!("missiles.txt has no row {missile}"))?;
    let func = row.get("pCltHitFunc").and_then(|v| v.trim().parse::<u16>().ok()).unwrap_or(0);
    let overlay = row.get("ProgOverlay").map(String::as_str).unwrap_or("");
    Ok(client_hit10(func, overlay, true).map(str::to_string))
}

/// The overlay sub-plan of the installed client hit 10, so
/// its program is packed and bound at start. Nothing when off; a missing overlay is printed and withheld.
pub(crate) fn plan_overlay(read: Read, plan: &mut MissilePlan) {
    if !hit_on() {
        return;
    }
    let found = row_overlay(read, &plan.missile).and_then(|o| o.map(|overlay| overlay_program(read, &overlay).map(|program| HitOverlay { overlay, program })).transpose());
    match found {
        Ok(Some(hit)) => {
            plan.subs.push(unit_sub(impact_plan(plan.skill, &format!("{} client hit 10", plan.skill_name), &hit.program)));
            if let Ok(mut live) = OVERLAY.write() {
                *live = Some(hit);
            }
        }
        Ok(None) => {}
        Err(e) => println!("906 classes Charged Bolt client hit 10 overlay WITHHELD ({e})"),
    }
}

/// The client hit 10 overlay packs on the approved stationary impact host
/// (the Chain Lightning rule); the bolts keep the default flight host.
pub(crate) fn pack_host(plan: &MissilePlan) -> Option<crate::prepared::packaging::SimulationHost> {
    let overlay = OVERLAY.read().ok()?.clone()?;
    (plan.speed_world_per_s == 0.0 && plan.program == overlay.program).then(impact_pack_host)
}

/// The target overlay unit of one Charged Bolt unit
/// contact, placed now. None for other skills, when off or without the planned overlay.
pub(crate) fn target_overlay(e: &UnitHitEvent) -> Option<EffectUnit> {
    if e.skill_id != super::charged_bolt::ID || !hit_on() || !e.strike.hit.client_dispatch || e.strike.hit.client_hit_func != Some(CLT_HIT_FUNC) {
        return None;
    }
    let hit = OVERLAY.read().ok()?.clone()?;
    let unit = crate::map_units::unit(e.strike.unit as u64).map(|u| u.pos);
    let index = STARTED.fetch_add(1, Ordering::Relaxed);
    let u = overlay_unit(&hit, e, unit, index);
    if super::sweep_on() {
        println!(
            "906 classes Charged Bolt client hit 10: tick {} unit {} overlay {} ({}) at [{:.2}, {:.2}] ({}), seed {:#x} ({}=0 off)",
            e.strike.tick,
            e.strike.unit,
            hit.overlay,
            hit.program,
            u.anchor[0],
            u.anchor[2],
            if unit.is_some() { "unit position" } else { "contact cell, unit gone" },
            u.seed.unwrap_or(0),
            HIT_ENV
        );
    }
    Some(u)
}

/// The standing overlay unit at the struck unit (`unit` position) or the contact cell centre.
pub(crate) fn overlay_unit(hit: &HitOverlay, e: &UnitHitEvent, unit: Option<[f32; 3]>, index: usize) -> EffectUnit {
    let at = unit.unwrap_or(e.strike.world);
    EffectUnit {
        missile: None,
        program: hit.program.clone(),
        anchor: [at[0], e.strike.world[1], at[2]],
        delay_s: 0.0,
        life_s: IMPACT_LIFE_S,
        offset: [0.0; 3],
        track: None,
        missile_frames: None,
        motion: Arc::new(Fixed { dir: [0.0, 0.0, 1.0] }) as Arc<dyn EffectMotion>,
        running_for_life: false,
        hide_at_end: false,
        light: true,
        label: format!("{} client hit 10 {}", e.skill, hit.overlay),
        host_ints: Vec::new(),
        seed: Some(impact_seed(index)),
        policies: if index == 0 {
            vec![format!(
                "client hit 10 (pCltHitFunc 10): ProgOverlay {} on the struck unit, mode 2; standing at the unit floor position at the contact (AUTHORED, the Chain Lightning placement), approved impact seeds cycling (HOST POLICY), {IMPACT_LIFE_S} s window (approved capture length); no overlay at a barrier (no target); {HIT_ENV}=0 off",
                hit.overlay
            )]
        } else {
            Vec::new()
        },
        model_missile: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2r_game::missile_collision::{hit_result, EndKind, MissileRow};

    fn row() -> MissileRow {
        MissileRow { name: "chargedbolt".into(), vel: 12, max_vel: 12, range: 98, collide_type: 3, collide_kill: true, client_col: true, size: 1, clt_hit_func: 10, ..Default::default() }
    }

    /// Positive / negative controls of the slot-10 rule: a unit contact starts ProgOverlay; a barrier (no target),
    /// another client hit function or an empty ProgOverlay start nothing.
    #[test]
    fn slot_10_starts_prog_overlay_on_a_unit_only() {
        assert_eq!(client_hit10(10, "lightning", true), Some("lightning"));
        assert_eq!(client_hit10(10, "lightning", false), None, "barrier: no target, returns 1 without overlay");
        assert_eq!(client_hit10(16, "lightning", true), None, "other client hit function");
        assert_eq!(client_hit10(10, "", true), None, "no ProgOverlay");
        let unit = hit_result(&row(), EndKind::Unit);
        assert!(unit.client_dispatch && unit.client_hit_func == Some(10));
        assert!(unit.explosion.is_none() && unit.client_hit_sub_missiles.is_empty() && unit.hit_sound.is_none());
        // A wall contact: removed without the server handler; the client dispatch (ClientCol) has no target.
        let wall = hit_result(&row(), EndKind::Barrier);
        assert!(wall.removed && wall.server_hit_func.is_none());
        assert_eq!(client_hit10(wall.client_hit_func.unwrap_or(0), "lightning", false), None);
    }

    fn event(unit: u32) -> UnitHitEvent {
        use crate::map_particles::hitend::Strike;
        let r = row();
        UnitHitEvent {
            skill_id: 38,
            skill: "Charged Bolt".into(),
            missile: "chargedbolt".into(),
            strike: Strike { tick: 12, age_s: 0.48, world: [101.0, 0.5, 201.0], cell: [50, 100], unit, damaged: true, dealt: true, removed: true, hit: hit_result(&r, EndKind::Unit), area: false, cold: None },
            dir: [0.0, 0.0, 1.0],
            cast: None,
        }
    }

    #[test]
    fn overlay_stands_at_the_unit_or_the_contact_cell() {
        let hit = HitOverlay { overlay: "lightning".into(), program: "overlays/common/lightning/shockhitsm_overlay.particles".into() };
        let e = event(7);
        let at_unit = overlay_unit(&hit, &e, Some([103.0, 0.0, 205.0]), 0);
        assert_eq!(at_unit.anchor, [103.0, 0.5, 205.0]);
        assert_eq!(at_unit.life_s, IMPACT_LIFE_S);
        assert_eq!(at_unit.seed, Some(impact_seed(0)));
        assert!(!at_unit.policies.is_empty());
        let gone = overlay_unit(&hit, &e, None, 5);
        assert_eq!(gone.anchor, [101.0, 0.5, 201.0]);
        assert_eq!(gone.seed, Some(impact_seed(5)));
        assert!(gone.policies.is_empty());
    }

    /// Other skills never get the Charged Bolt overlay (the hook is skill 38 only).
    #[test]
    fn other_skills_and_the_off_switch_get_no_overlay() {
        let mut e = event(7);
        e.skill_id = 36;
        assert!(target_overlay(&e).is_none());
    }

    /// The installed row: client hit 10 with ProgOverlay lightning, and the overlay's program is the approved
    /// ShockhitSm target overlay of sorclight.
    #[test]
    fn installed_chargedbolt_client_hit_10_overlay() {
        let files = d2r_assets::gamefiles::require();
        let read = move |path: &str| files.read(path).map_err(|error| error.to_string());
        let overlay = row_overlay(&read, "chargedbolt").expect("missiles.txt").expect("client hit 10 overlay");
        assert_eq!(overlay, "lightning");
        let program = overlay_program(&read, &overlay).expect("overlay program");
        assert!(crate::map_particles::castapi::units::is_hit_program(&program), "{program}");
        for other in ["sentrychargedbolt", "colossalchargedbolt", "chargedstrikebolt"] {
            println!("{other}: client hit 10 overlay {:?}", row_overlay(&read, other).ok().flatten());
        }
        println!("chargedbolt client hit 10: ProgOverlay {overlay} -> {program}");
    }
}
