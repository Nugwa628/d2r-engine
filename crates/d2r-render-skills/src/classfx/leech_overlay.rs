//! Leech overlays on the attacker (druid): the blue / red rings at the werewolf's and werebear's head on a hit in
//! the retail captures (Feral Rage, Fire Claws, Hunger, Rabies, Maul blue; Fury red).
//!
//! Source: D2MOO `SUNITDMG` damage application (source/D2Game/src/UNIT/SUnitDmg.cpp, 2d43228, legacy code
//! reconstruction): for a player attacker and a damage record with physical damage > 0,
//! * life leech and mana leech: `ITEMS_RollLimitedRandomNumber(&pAttacker->pSeed, 2)` 0 -> overlay 151, else 152;
//! * life leech only: overlay 151; mana leech only: overlay 152;
//!
//! all through `UNITS_SetOverlay(pAttacker, n, 0)`. overlay.txt 151 is `steallife` and 152 `stealmana` (Character
//! common). Their HD programs are `vfx_steallife` (polar disc, `T_FX_RedPink_Gradient`) and `vfx_stealmana`
//! (polar disc, `T_FX_BlueMana_Gradient`). The leech percentages are the attacker's stats (items, Feral Rage /
//! Hunger life steal, Hunger mana steal); the skill test only has the skill leech of Feral Rage and Hunger (no item
//! stats), so its other skills draw no ring. HOST POLICY: the attacker seed is a lane-local `D2Seed` (player
//! unit 0, map seed 0); the player's real seed stream is not modelled. Life: the classic overlay clock. Follows the
//! avatar root (state Follow, HYPOTHESIS). D2R parity: HYPOTHESIS. Off switch: `D2R_LEECH_OVERLAY=0`.
use super::ring_presentation::{self, Presentation};
use super::{clip_plan, named_overlay, CasterPlan, MissilePlan, Read};
use crate::map_particles::buff::avatar_root;
use crate::map_particles::castapi::overlay_clock::overlay_clock;
use crate::map_particles::castapi::state::Follow;
use crate::map_particles::castapi::EffectUnit;
use crate::map_units::D2Seed;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const OFF_ENV: &str = "D2R_LEECH_OVERLAY";
/// Pack keys of the two overlay plans (not skills.txt rows).
pub const STEAL_LIFE_KEY: u32 = 0x1300_0151;
pub const STEAL_MANA_KEY: u32 = 0x1300_0152;
const NAMES: [(u32, &str); 2] = [(STEAL_LIFE_KEY, "steallife"), (STEAL_MANA_KEY, "stealmana")];
static OVERLAYS: Mutex<[Option<(CasterPlan, f32)>; 2]> = Mutex::new([None, None]);
static SEED: Mutex<Option<D2Seed>> = Mutex::new(None);

fn off() -> bool {
    std::env::var(OFF_ENV).is_ok_and(|v| v.trim() == "0")
}

/// The steallife / stealmana plans from overlay.txt and their HD definitions (none when off).
pub(super) fn plans(read: Read, overlays: &[BTreeMap<String, String>], install: bool) -> Vec<(u32, Result<MissilePlan, String>)> {
    if off() {
        return Vec::new();
    }
    NAMES.iter().enumerate().map(|(slot, &(key, name))| {
        let loaded = (|| {
            let overlay = named_overlay(read, name, overlays)?;
            let life_s = overlay_clock(read, name)?.owner_seconds();
            let mut plan = clip_plan(key, name, &overlay.program, life_s);
            plan.entity = overlay.definition.clone();
            plan.offset = overlay.offset;
            Ok::<_, String>((plan, overlay, life_s))
        })();
        if install {
            OVERLAYS.lock().unwrap_or_else(|e| e.into_inner())[slot] = loaded.as_ref().ok().map(|(_, o, l)| (o.clone(), *l));
        }
        (key, loaded.map(|(plan, _, _)| plan))
    }).collect()
}

/// The overlay slot SUNITDMG picks (0 steallife, 1 stealmana) for a player hit with physical damage.
pub(super) fn pick(life_leech: i32, mana_leech: i32, roll2: impl FnOnce() -> u32) -> Option<usize> {
    match (life_leech > 0, mana_leech > 0) {
        (true, true) => Some(if roll2() == 0 { 0 } else { 1 }),
        (true, false) => Some(0),
        (false, true) => Some(1),
        (false, false) => None,
    }
}

/// One player hit with physical damage > 0 and the attacker's leech percentages.
pub(super) fn on_hit(caster: [f32; 3], life_leech: i32, mana_leech: i32, clock: u64) -> Option<&'static str> {
    if off() {
        return None;
    }
    let slot = pick(life_leech, mana_leech, || {
        let mut seed = SEED.lock().unwrap_or_else(|e| e.into_inner());
        seed.get_or_insert_with(|| D2Seed::for_unit(0, 0)).roll_limited(2)
    })?;
    let (overlay, life_s) = OVERLAYS.lock().ok().and_then(|g| g[slot].clone())?;
    let unit = EffectUnit {
        missile: None,
        program: overlay.program.clone(),
        anchor: caster,
        delay_s: 0.,
        life_s,
        offset: overlay.offset,
        track: None,
        missile_frames: None,
        motion: Arc::new(Follow::new(caster, 0.0, avatar_root())),
        running_for_life: true,
        hide_at_end: overlay.hard_kill_on_destroy,
        light: false,
        label: overlay.overlay.clone(),
        host_ints: Vec::new(),
        seed: None,
        policies: vec!["SUNITDMG leech overlay on the attacker (D2MOO SUnitDmg.cpp, legacy code reconstruction); classic overlay clock life; follows the avatar root (HYPOTHESIS)".into()],
        model_missile: false,
    };
    let name = NAMES[slot].1;
    ring_presentation::enqueue(Presentation { skill: NAMES[slot].0, name, missile: None, event: name, clock, target: None, units: vec![unit] });
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leech_overlay_pick_follows_sunitdmg() {
        assert_eq!(pick(0, 0, || unreachable!()), None);
        assert_eq!(pick(5, 0, || unreachable!()), Some(0));
        assert_eq!(pick(0, 5, || unreachable!()), Some(1));
        assert_eq!(pick(5, 5, || 0), Some(0));
        assert_eq!(pick(5, 5, || 1), Some(1));
    }

    #[test]
    fn leech_overlays_from_the_installed_tables() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read_io(rel).map_err(|e| format!("{rel}: {e}"));
        let bytes = read(super::super::OVERLAY_TXT).unwrap();
        let overlays = crate::map_particles::cast::tsv_rows(&bytes);
        for (key, plan) in plans(&read, &overlays, false) {
            let plan = plan.unwrap();
            println!("LEECH {key:#x} {} {} life {} s", plan.entity, plan.program, plan.range_s());
            assert!(plan.program.ends_with(if key == STEAL_LIFE_KEY { "vfx_steallife.particles" } else { "vfx_stealmana.particles" }));
            assert!(plan.range_s() > 0.0);
        }
    }
}
