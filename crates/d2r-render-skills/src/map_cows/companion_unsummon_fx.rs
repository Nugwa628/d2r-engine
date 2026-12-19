//! A pet entering DT uses the monster death hit overlay selected by its last successful hit.
use crate::map_particles::cast::{CastFx, MissilePlan, Read, json_of, tsv_rows};
use crate::map_particles::castapi::{
    Fixed, EffectUnit, castoverlay::overlay_program, diabclip::clip_plan,
    units::IMPACT_LIFE_S,
};
use crate::map_units::Unit;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};

// Original client monster DT hit-effect selector. The low nibble must be nonzero.
const CLASSES: [(u8, u32); 10] = [
    (0x10, 54), (0x20, 81), (0x30, 36), (0x40, 1), (0x50, 274), (0x70, 147),
    (0x80, 21), (0x90, 113), (0xc0, 310), (0xd0, 312),
];

fn overlay(class: Option<u8>) -> Option<u32> {
    let class = class.filter(|value| value & 15 != 0)?;
    CLASSES.iter().find(|(layer, _)| class & 0xf0 == *layer).map(|(_, id)| *id)
}

#[derive(Clone)]
struct Effect {
    program: String,
    offset: [f32; 3],
    hard_kill: bool,
}

static EFFECTS: LazyLock<Mutex<BTreeMap<u32, Effect>>> = LazyLock::new(Default::default);
// The monstats `Id` of the hit unit selects the overlay.txt height term (empty: no lift).
static PENDING: Mutex<Vec<(u32, [f32; 3], f32, String)>> = Mutex::new(Vec::new());

pub(crate) fn plans(read: Read) -> Vec<(u32, Result<MissilePlan, String>)> {
    const BASE: u32 = 0x1160_b000;
    let rows = match read("data/global/excel/overlay.txt") {
        Ok(bytes) => tsv_rows(&bytes),
        Err(e) => return vec![(BASE, Err(e))],
    };
    crate::classfx::barbarian_warcries::install_shared_heights(read); // Overlay.txt height rule
    let mut effects = BTreeMap::new();
    let mut plans = Vec::new();
    for (_, id) in CLASSES {
        let key = BASE + id;
        let plan = (|| {
            let row = rows.iter().find(|row| row.get("*ID").and_then(|v| v.parse::<u32>().ok()) == Some(id))
                .ok_or_else(|| format!("missing hit overlay {id}"))?;
            let name = row.get("overlay").ok_or("missing overlay name")?.to_ascii_lowercase();
            let folder = row.get("Character").ok_or("missing overlay folder")?.to_ascii_lowercase();
            let path = format!("data/hd/overlays/{folder}/{name}.json");
            let (program, offset, hard_kill) = overlay_program(&json_of(read, &path)?, &path)?;
            let plan = clip_plan(key, &name, &program, IMPACT_LIFE_S);
            effects.insert(id, Effect { program, offset, hard_kill });
            Ok(plan)
        })();
        plans.push((key, plan));
    }
    *EFFECTS.lock().unwrap_or_else(|e| e.into_inner()) = effects;
    for aura in [crate::classfx::GolemAura::HolyFire, crate::classfx::GolemAura::IronThorns] {
        plans.push(super::holy_fire::fx::plan(read, aura));
    }
    plans.extend(super::mage_wrists::plans(read));
    plans.extend(super::fire_golem_fx::plans(read));
    plans
}

pub(crate) fn queue(victim: &Unit) {
    if let Some(id) = overlay(victim.last_hit_class) {
        PENDING.lock().unwrap_or_else(|e| e.into_inner()).push((id, victim.pos, victim.facing, victim.monstats.clone()));
    }
}

/// A server unit's hit overlay (connected client host, `UnitFeed::hits`): the same selector
/// and programs, at `pos` (HD) facing `facing` (radians). False when the class selects no overlay.
/// `monstats` (the unit's monstats `Id`) lifts the overlay by its overlay.txt height term.
pub fn queue_at(class: u8, pos: [f32; 3], facing: f32, monstats: &str) -> bool {
    let Some(id) = overlay(Some(class)) else { return false };
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).push((id, pos, facing, monstats.to_string()));
    true
}

/// The queued overlay ids (tests).
#[cfg(test)]
pub(crate) fn pending_ids() -> Vec<u32> {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|p| p.0).collect()
}

pub(crate) fn reset() {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

pub(crate) fn frame(s: &mut crate::map_particles::ParticleStreamer, root: &Path) {
    let pending = std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner()));
    if pending.is_empty() { return; }
    let effects = EFFECTS.lock().unwrap_or_else(|e| e.into_inner());
    for (id, pos, facing, monstats) in pending {
        let Some(effect) = effects.get(&id) else { continue; };
        // Overlay.txt Yoffset + Height term of the hit unit (D2R_OVERLAY_HEIGHT=0 off).
        let mut offset = effect.offset;
        offset[1] += crate::classfx::barbarian_warcries::monster_lift(&effect.program, &monstats);
        let unit = EffectUnit {
            missile: None,
            program: effect.program.clone(), anchor: pos, delay_s: 0.0, life_s: IMPACT_LIFE_S,
            offset, track: None, missile_frames: None,
            motion: Arc::new(Fixed { dir: [facing.cos(), 0.0, facing.sin()] }),
            running_for_life: false, hide_at_end: effect.hard_kill, light: false,
            label: format!("companion death hit overlay {id}"), host_ints: Vec::new(), seed: None,
            policies: Vec::new(), model_missile: false,
        };
        match CastFx::equipment_fx(root, &s.catalogue, unit) {
            Ok(fx) => {
                // One line per started overlay (the cast logs only when it finishes).
                println!("906 death_fx overlay {id} started at {pos:?} ({})", effect.program);
                s.casts.push(fx);
            }
            Err(e) => eprintln!("companion death overlay {id} at {pos:?}: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_monster_death_selector_requires_both_nibbles() {
        for (class, expected) in [
            (None, None), (Some(0x0d), None), (Some(0x20), None), (Some(0x23), Some(81)),
            (Some(0x2d), Some(81)), (Some(0x3d), Some(36)), (Some(0x4d), Some(1)),
            (Some(0x1c), Some(54)), (Some(0xad), None),
        ] {
            assert_eq!(overlay(class), expected);
        }
    }
}
