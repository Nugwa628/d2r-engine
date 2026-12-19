//! Connects the original installed particle programs of
//! Raise Skeleton (70), Corpse Explosion (74), Raise Skeletal Mage (80), Poison Explosion (83),
//! Poison Nova (92), and Revive (95) to the connected client's cast path (`attach_other`).
//!
//! Standalone viewer behavior is unchanged: 74, 83, and 92 keep `uses_delayed_release == true`
//! when `caster.other.is_none()`. In connected mode, the server owns corpse consumption, summons,
//! mana, and damage; this module emits the original client-side visual effects at the cast release time.

use super::{corpse_explosion, poison_explosion, poison_nova, Read};
use crate::map_particles::cast::{self, MissilePlan, MISSILES_JSON, MISSILES_TXT};
use crate::map_particles::castapi::{CastInput, CastSkill, Fixed, LifeEvent, EffectUnit, push_life};
use crate::map_particles::diablo::CLASSIC_HZ;
use std::sync::Arc;

pub const RAISE_SKELETON: u32 = 70;
pub const CORPSE_EXPLOSION: u32 = 74;
pub const RAISE_MAGE: u32 = 80;
pub const POISON_EXPLOSION: u32 = 83;
pub const POISON_NOVA: u32 = 92;
pub const REVIVE: u32 = 95;

pub(crate) fn on() -> bool {
    std::env::var("D2R_NECRO").map_or(true, |v| v.trim() != "0")
}

pub(crate) fn skill(id: u32) -> Option<&'static dyn CastSkill> {
    if !on() {
        return None;
    }
    match id {
        RAISE_SKELETON => Some(&RAISE_SKELETON_FX),
        CORPSE_EXPLOSION => Some(&CORPSE_EXPLOSION_FX),
        RAISE_MAGE => Some(&RAISE_MAGE_FX),
        POISON_EXPLOSION => Some(&POISON_EXPLOSION_FX),
        POISON_NOVA => Some(&POISON_NOVA_FX),
        REVIVE => Some(&REVIVE_FX),
        _ => None,
    }
}

static RAISE_SKELETON_FX: CorpseSummonFx = CorpseSummonFx { id: RAISE_SKELETON, name: "Raise Skeleton", missile: "corpseexplosion" };
static RAISE_MAGE_FX: CorpseSummonFx = CorpseSummonFx { id: RAISE_MAGE, name: "Raise Skeletal Mage", missile: "corpseexplosion" };
static REVIVE_FX: CorpseSummonFx = CorpseSummonFx { id: REVIVE, name: "Revive", missile: "revivemedium" };
static CORPSE_EXPLOSION_FX: CorpseExplosionConnected = CorpseExplosionConnected;
static POISON_EXPLOSION_FX: PoisonExplosionConnected = PoisonExplosionConnected;
static POISON_NOVA_FX: PoisonNovaConnected = PoisonNovaConnected;

struct CorpseSummonFx {
    id: u32,
    name: &'static str,
    missile: &'static str,
}

impl CastSkill for CorpseSummonFx {
    fn id(&self) -> u32 {
        self.id
    }
    fn sources(&self) -> &'static [&'static str] {
        &["skills.txt cltmissilea (corpseexplosion / revivemedium) at targeted corpse"]
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let map = cast::json_of(read, MISSILES_JSON)?;
        let rows = cast::tsv_rows(&read(MISSILES_TXT)?);
        cast::explosion_plan(read, &map, &rows, self.missile, self.id, self.name)
    }
    fn spawn(&self, plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        if matches!(self.id, RAISE_SKELETON | RAISE_MAGE)
            && let Ok(units) = corpse_explosion::connected_guts_unit(cast.target, cast.release.time)
        {
            return Some(Ok(units));
        }
        let (anchor, _) = corpse_explosion::snap_dead_corpse(cast.target);
        let unit = EffectUnit {
            missile: None,
            program: plan.program.clone(),
            anchor,
            delay_s: cast.release.time.max(0.),
            life_s: plan.range_s(),
            offset: plan.offset,
            track: None,
            missile_frames: Some((plan.range_frames, CLASSIC_HZ)),
            motion: Arc::new(Fixed { dir: [0., 0., 1.] }),
            running_for_life: true,
            hide_at_end: false,
            light: true,
            label: self.missile.into(),
            host_ints: Vec::new(),
            seed: None,
            policies: Vec::new(),
            model_missile: false,
        };
        Some(Ok(vec![unit]))
    }
}

struct CorpseExplosionConnected;

impl CastSkill for CorpseExplosionConnected {
    fn id(&self) -> u32 {
        CORPSE_EXPLOSION
    }
    fn sources(&self) -> &'static [&'static str] {
        &["installed Corpse Explosion 74 (corpseexplosion + explodingarrowexp)"]
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = cast::tsv_rows(&read(cast::SKILLS_TXT)?);
        let row = skills.iter().find(|r| cast::int(r, "*Id") == Some(CORPSE_EXPLOSION as i32))
            .ok_or("Corpse Explosion skill row missing")?;
        corpse_explosion::plan(read, row, false)
    }
    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        let res = corpse_explosion::connected_units(cast.target, cast.release.time);
        if let Ok(units) = &res
            && let Some(flash) = units.iter().find(|u| u.label == "explodingarrowexp")
        {
            push_life(LifeEvent {
                skill: CORPSE_EXPLOSION,
                missile: flash.label.clone(),
                program: flash.program.clone(),
                after_cast_s: flash.delay_s,
                life_s: flash.life_s,
                world: flash.anchor,
                live_end: false,
            });
        }
        Some(res)
    }
}

struct PoisonExplosionConnected;

impl CastSkill for PoisonExplosionConnected {
    fn id(&self) -> u32 {
        POISON_EXPLOSION
    }
    fn sources(&self) -> &'static [&'static str] {
        &["installed Poison Explosion 83 (poisoncorpseexplosion + 8 poisonexplosioncloud + poisonpuff)"]
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = cast::tsv_rows(&read(cast::SKILLS_TXT)?);
        let row = skills.iter().find(|r| cast::int(r, "*Id") == Some(POISON_EXPLOSION as i32))
            .ok_or("Poison Explosion skill row missing")?;
        poison_explosion::plan(read, row, false)
    }
    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        let res = poison_explosion::connected_units(cast.target, cast.release.time);
        if let Ok(units) = &res
            && let Some(cloud) = units.iter().find(|u| u.label == "poisonexplosioncloud")
        {
            push_life(LifeEvent {
                skill: POISON_EXPLOSION,
                missile: cloud.label.clone(),
                program: cloud.program.clone(),
                after_cast_s: cloud.delay_s,
                life_s: cloud.life_s,
                world: cloud.anchor,
                live_end: false,
            });
        }
        Some(res)
    }
}

struct PoisonNovaConnected;

impl CastSkill for PoisonNovaConnected {
    fn id(&self) -> u32 {
        POISON_NOVA
    }
    fn sources(&self) -> &'static [&'static str] {
        &["installed Poison Nova 92 (64-ray poisonnova ring)"]
    }
    fn plan(&self, read: Read) -> Result<MissilePlan, String> {
        let skills = cast::tsv_rows(&read(cast::SKILLS_TXT)?);
        let row = skills.iter().find(|r| cast::int(r, "*Id") == Some(POISON_NOVA as i32))
            .ok_or("Poison Nova skill row missing")?;
        poison_nova::load(read, row, false)
    }
    fn spawn(&self, _plan: &MissilePlan, cast: &CastInput) -> Option<Result<Vec<EffectUnit>, String>> {
        Some(poison_nova::connected_units(cast.origin, cast.release.time, cast.grid.as_deref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// strict real-CASC regression gate verifying all 90 Sorceress (`36..65`), Necromancer (`66..95`),
    /// and Druid (`221..250`) skills resolve their `castoverlay` clocks and VFX plans with zero unexpected errors.
    #[test]
    fn three_class_vfx_fcr_overlay_parity() {
        let casc = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let casc = std::sync::Mutex::new(casc);
        let read = |p: &str| casc.lock().unwrap().read_raw(p).map_err(|e| e.0);
        let skills = cast::tsv_rows(&read(cast::SKILLS_TXT).unwrap());
        let plans = crate::classfx::class_plans(&read, false);
        let plan_map: std::collections::BTreeMap<u32, &Result<MissilePlan, String>> =
            plans.iter().map(|(id, r)| (*id, r)).collect();

        // Summon skills handled via `companions.rs` / `companion_bind.rs` and melee attacks with no castoverlay:
        const EXPECTED_NO_PLAN: &[u32] = &[75, 85, 90, 94, 221, 222, 227, 231, 237, 241, 242, 247, 248];
        let mut checked = 0usize;
        let mut errors = Vec::new();

        for r in &skills {
            let cls = r.get("charclass").map(String::as_str).unwrap_or("");
            if !matches!(cls, "sor" | "nec" | "dru") { continue; }
            if r.get("passive").map(String::as_str) == Some("1") { continue; }
            let Some(id) = cast::int(r, "*Id").map(|v| v as u32) else { continue };
            let name = r.get("skill").map(String::as_str).unwrap_or("?");
            checked += 1;
            let cov = r.get("castoverlay").map(|s| s.trim()).unwrap_or("");
            if !cov.is_empty() {
                if let Err(e) = crate::map_particles::castapi::overlay_clock::overlay_clock(&read, cov) {
                    errors.push(format!("OV_CLOCK_ERR [{cls} {id} {name}] cov={cov:?}: {e}"));
                }
            }
            if cls == "sor" {
                if let Err(e) = cast::plan(&read, id) {
                    if let Some(k) = crate::map_particles::castapi::lookup_skill(id) {
                        if let Err(ke) = k.plan(&read) {
                            errors.push(format!("SOR_API_ERR [{id} {name}]: {ke}"));
                        }
                    } else {
                        errors.push(format!("SOR_PLAN_ERR [{id} {name}]: {e}"));
                    }
                }
            } else {
                match plan_map.get(&id) {
                    Some(Ok(_)) => {}
                    Some(Err(e)) if !EXPECTED_NO_PLAN.contains(&id) => {
                        errors.push(format!("PLAN_ERR [{cls} {id} {name}]: {e}"));
                    }
                    Some(Err(_)) => {}
                    None => errors.push(format!("PLAN_NONE [{cls} {id} {name}]")),
                }
            }
        }
        assert!(errors.is_empty(), "ord30 3-class VFX/overlay parity failures: {errors:#?}");
        println!("ORD30_RENDER_3CLASS_OK: checked {checked} active Sorc/Necro/Druid skills with 0 unexpected errors");
    }
}
