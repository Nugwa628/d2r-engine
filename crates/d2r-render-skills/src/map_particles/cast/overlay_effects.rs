//! Installed preparations and cast lifecycle for the qualified S2C 0x11 rows.

use super::{CastFx, MissilePlan, Read, Release, STATE, bad, json_of, tsv_rows};
use crate::map_particles::Catalogue;
use crate::map_particles::castapi::monfx::warlock_demon;
use crate::map_particles::castapi::{EffectMotion, EffectUnit};
use crate::map_particles::castapi::castoverlay::{OVERLAY_TXT, overlay_program};
use crate::map_particles::castapi::diabclip::clip_plan;
use crate::map_particles::castapi::overlay_clock::overlay_clock;
use crate::prepared::packaging::{SimulationHost, EffectSimulation};
use crate::world_frame::unit_overlay::{
    OverlayAsset, MANA_SHRINE_PROGRAM, OPEN_WOUNDS_BLOOD_ID, REDEEMED_GHOST_ID, all_assets, mana_shrine_context_on, table_rows,
};
use d2r_particles::pvm::{EffectInstance, EffectProgram, InstanceConfig, SeedPolicy, UpdateContext};
use std::sync::Arc;

const BASE: u32 = 0x1100_0000;
/// item 8: seconds recorded per replay of a held shrine overlay (HOST POLICY, the object pack length).
const HOLD_S: f32 = 10.0;

fn connected_assets() -> impl Iterator<Item = &'static OverlayAsset> {
    all_assets().chain(warlock_demon::ground_asset())
}

fn held_asset(asset: &OverlayAsset) -> bool {
    table_rows::is_held(asset.id) || warlock_demon::ground_asset() == Some(asset)
}

/// The plan key of layer `layer` of row `id`: a definition with several programs has one plan per program.
fn key(id: u16, layer: usize) -> u32 { BASE + ((layer as u32) << 16) + u32::from(id) }

/// Most programs one overlay definition names.
const MAX_LAYERS: usize = 8;

/// One plan per program of a row that the active tables add.
fn table_plans(read: Read, asset: &OverlayAsset, overlays: &[crate::map_particles::shared_tsv::Row]) -> Result<Vec<MissilePlan>, String> {
    let row = overlays.iter().find(|r| r.get("overlay").is_some_and(|n| n.eq_ignore_ascii_case(asset.name))).ok_or("missing overlay row")?;
    let (definition, def) = crate::map_particles::entity_vfx::load_overlay_json(read, row.get("Character").map_or("", String::as_str), asset.name)?;
    let programs = crate::map_particles::castapi::castoverlay::overlay_programs(&def, &definition, None)?;
    if programs.len() > MAX_LAYERS {
        return Err(format!("{definition}: {} programs, at most {MAX_LAYERS} are drawn", programs.len()));
    }
    let life = if held_asset(asset) { HOLD_S } else { overlay_clock(read, asset.name)?.owner_seconds() };
    Ok(programs.into_iter().enumerate().map(|(layer, vfx)| {
        let mut plan = clip_plan(key(asset.id, layer), asset.name, &vfx.program, life);
        plan.entity = definition.clone();
        plan.offset = vfx.offset;
        plan.programs = vec![vfx];
        plan
    }).collect())
}

pub(super) fn plans(read: Read) -> Vec<(u32, Result<MissilePlan, String>)> {
    // The overlay.txt height terms of these rows (`barbarian_warcries`).
    crate::classfx::barbarian_warcries::install_shared_heights(read);
    let rows = read(OVERLAY_TXT).map(|bytes| tsv_rows(&bytes));
    connected_assets().flat_map(|asset| {
        if table_rows::from_tables(asset.id) {
            return match rows.as_ref().map_err(Clone::clone).and_then(|rows| table_plans(read, asset, rows)) {
                Ok(plans) => plans.into_iter().map(|plan| (plan.skill, Ok(plan))).collect(),
                Err(e) => vec![(key(asset.id, 0), Err(e))],
            };
        }
        // item 8: a held shrine overlay ends by a hard kill when its state ends (its definition
        // sets `hardKillOnDestroy`); a one-shot row must not.
        let held = held_asset(asset);
        let plan = (|| {
            if asset.id == REDEEMED_GHOST_ID {
                let def = json_of(read, asset.definition)?;
                let (program, offset, hard_kill) = overlay_program(&def, asset.definition)?;
                if hard_kill || !offset.into_iter().all(f32::is_finite) {
                    return Err(format!("{}: unsupported redemption ghost definition", asset.definition));
                }
                let missiles = read(super::MISSILES_TXT).map(|b| tsv_rows(&b))?;
                let frames = missiles
                    .iter()
                    .find(|r| r.get("Missile").is_some_and(|m| m.eq_ignore_ascii_case(asset.name)))
                    .and_then(|r| r.get("Range").and_then(|v| v.trim().parse::<u32>().ok()))
                    .unwrap_or(18)
                    .max(1);
                let life = frames as f32 / crate::map_particles::diablo::CLASSIC_HZ;
                let mut plan = clip_plan(key(asset.id, 0), asset.name, &program, life);
                plan.entity = asset.definition.into();
                plan.offset = offset;
                return Ok(plan);
            }
            if asset.id == OPEN_WOUNDS_BLOOD_ID {
                let def = json_of(read, asset.definition)?;
                let (program, offset, _) = overlay_program(&def, asset.definition)?;
                if !offset.into_iter().all(f32::is_finite) {
                    return Err(format!("{}: unsupported open wounds blood definition", asset.definition));
                }
                // Replay period ~1.0s (25 frames) matching classic `STATES_CltActive85_OpenWounds` periodic blood spurts.
                let mut plan = clip_plan(key(asset.id, 0), asset.name, &program, 1.0);
                plan.entity = asset.definition.into();
                plan.offset = offset;
                return Ok(plan);
            }
            let rows = rows.as_ref().map_err(Clone::clone)?;
            let row = rows.iter().find(|r| r.get("overlay").is_some_and(|s| s == asset.name)).ok_or("missing overlay row")?;
            if row.get("*ID").and_then(|s| s.parse::<u16>().ok()) != Some(asset.id)
                || !row.get("version").is_some_and(|s| matches!(s.as_str(), "0" | "100"))
                || !row.get("Character").is_some_and(|class| asset.definition.split('/').nth(3).is_some_and(|dir| dir.eq_ignore_ascii_case(class)))
            {
                return Err(format!("{}: unsupported overlay row", asset.name));
            }
            let def = json_of(read, asset.definition)?;
            let (program, offset, hard_kill) = overlay_program(&def, asset.definition)?;
            if (hard_kill && !held) || !offset.into_iter().all(f32::is_finite) {
                return Err(format!("{}: unsupported one-shot definition", asset.definition));
            }
            // item 8: a held row records HOLD_S of its looping program (running throughout) and the host
            // restarts it at its end (HOST POLICY: the replay period; the classic loops its overlay until removed).
            let life = if held { HOLD_S } else { overlay_clock(read, asset.name)?.owner_seconds() };
            // The gleam's play length and overlay.txt LoopWaitTime for its replay host.
            if asset.id == crate::world_frame::unit_overlay::ITEM_GLEAM.id {
                let wait_ms: f32 = row.get("LoopWaitTime").and_then(|v| v.trim().parse().ok()).ok_or("itemgleam: no LoopWaitTime")?;
                crate::world_frame::unit_overlay::set_gleam_clock(life, wait_ms);
            }
            let mut plan = clip_plan(key(asset.id, 0), asset.name, &program, life);
            plan.entity = asset.definition.into();
            plan.offset = offset;
            Ok(plan)
        })();
        vec![(key(asset.id, 0), plan)]
    }).collect()
}

fn layer_plans(state: &super::State, id: u16) -> impl Iterator<Item = &MissilePlan> {
    (0..MAX_LAYERS).map_while(move |layer| state.plans.get(&key(id, layer))?.as_ref().ok())
}

/// The asset of row `id` once every program of its definition is there.
fn ready_asset(state: &super::State, catalogue: &Catalogue, id: u16) -> Option<&'static OverlayAsset> {
    let ready = |plan: &MissilePlan| if state.lazy.is_some() {
        state.has_effect_or_lazy(&plan.program)
    } else {
        catalogue.effects.contains_key(&plan.program) && state.effects.contains_key(&plan.program)
    };
    layer_plans(state, id).next()?;
    layer_plans(state, id).all(ready).then(|| connected_assets().find(|asset| asset.id == id))?
}

impl CastFx {
    pub fn unit_overlay_ready(catalogue: &Catalogue, id: u16) -> bool {
        STATE.lock().ok().is_some_and(|state| state.as_ref().and_then(|s| ready_asset(s, catalogue, id)).is_some())
    }

    /// `unit`: the owner's overlay height column (move: the row's overlay.txt `Yoffset` + height term lifts the
    /// effect; off `D2R_OVERLAY_HEIGHT=0`).
    pub fn overlay_effects(catalogue: &Catalogue, id: u16, origin: [f32; 3], motion: Arc<dyn EffectMotion>,
        unit: crate::classfx::barbarian_warcries::OverlayHeight) -> crate::Result<Self> {
        Self::overlay_layers(catalogue, id, origin, &|_| motion.clone(), unit)?.pop().ok_or_else(|| bad(format!("0x11 row {id} has no program")))
    }

    /// Every program of the row's definition; `motion` builds the owner motion of one program's entity scale.
    pub fn overlay_layers(catalogue: &Catalogue, id: u16, origin: [f32; 3], motion: &dyn Fn(f32) -> Arc<dyn EffectMotion>,
        unit: crate::classfx::barbarian_warcries::OverlayHeight) -> crate::Result<Vec<Self>> {
        let mut guard = STATE.lock().map_err(|_| bad("cast state poisoned"))?;
        let state = guard.as_mut().ok_or_else(|| bad("cast effects not loaded"))?;
        let asset = ready_asset(state, catalogue, id).ok_or_else(|| bad(format!("0x11 row {id} not prepared")))?;
        let plans: Vec<MissilePlan> = layer_plans(state, id).cloned().collect();
        plans.iter().enumerate().map(|(layer, plan)| Self::overlay_layer(state, plan, layer, asset, origin, motion, unit)).collect()
    }

    fn overlay_layer(state: &mut super::State, plan: &MissilePlan, layer: usize, asset: &OverlayAsset, origin: [f32; 3],
        motion: &dyn Fn(f32) -> Arc<dyn EffectMotion>, unit: crate::classfx::barbarian_warcries::OverlayHeight) -> crate::Result<Self> {
        let (id, vfx) = (asset.id, plan.programs.first());
        let mut offset = plan.offset;
        let lift = crate::classfx::barbarian_warcries::shared_heights().map_or(0., |h| h.lift(&plan.program, unit));
        offset[1] += lift;
        if matches!(unit, crate::classfx::barbarian_warcries::OverlayHeight::Other) {
            static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
            if let Ok(mut said) = SAID.lock() && !said.contains(&plan.program) {
                eprintln!("overlay_effects object owner {} (row {}): shared lift {lift:+.2} HD, plan offset y {:+.2}", plan.program, asset.name, plan.offset[1]);
                said.push(plan.program.clone());
            }
        }
        let held = held_asset(asset);
        // Held shrine overlays loop continuously until
        // hard_kill; passing plan.range_s() (10 s) made cast call set_effect_running(false) every 10 s,
        // fading the shrine/hero icon out and restarting it.
        let live_life = if held { f32::INFINITY } else { plan.range_s() };
        let unit = EffectUnit {
            missile: None,
            program: plan.program.clone(), anchor: origin, delay_s: 0., life_s: live_life, offset,
            track: None, missile_frames: None, motion: motion(vfx.map_or(1., |vfx| vfx.scale)), running_for_life: true,
            hide_at_end: !held && vfx.is_some_and(|vfx| vfx.hard_kill),
            light: true, label: asset.name.into(), host_ints: Vec::new(), seed: None, policies: Vec::new(), model_missile: false,
        };
        let mana_context = plan.program.replace('\\', "/").eq_ignore_ascii_case(MANA_SHRINE_PROGRAM) && mana_shrine_context_on();
        let release = Release { time: 0., bone: String::new(), offset: [0.; 3] };
        let mut fx = Self::fx_of_unit(state, unit, &release, None, 0, 1)?;
        if mana_context {
            fx.then(|fx| {
                fx.inst.set_update_context(UpdateContext::Update);
                Ok(())
            })?;
        }
        // Keep this attachment on its explicit owner and use the visual-only overlay clock.
        fx.overlay = true;
        fx.equipment = true;
        // Bind Paladin aura overlay rows to their aura skill so `paladin_aura::particle_view`
        // (optical-forward ground placement) and `owner_attached_layers` (smooth render-frame rebasing)
        // apply on other players, summons, and Conviction-debuffed monsters just as on `confirmed_aura`.
        if let Some(aura_skill) = paladin_aura_skill_of_overlay(id) {
            fx.report.class_skill = Some(aura_skill);
            fx.report.aura = Some(aura_skill);
        }
        // S2C 0x11 one-shot overlays whose `overlay.txt` `StartSound` row is not emitted by `unit_overlays`.
        if let Some((skill, missile, sound)) = overlay_hit_sound(id).filter(|_| layer == 0) {
            crate::map_particles::castapi::push_hit(crate::map_particles::castapi::HitEvent {
                skill: skill.into(),
                missile: missile.into(),
                after_cast_s: 0.0,
                world: origin,
                hit_sound: Some(sound.into()),
                wall: false,
            });
        }
        Ok(fx)
    }
}

/// Installed `overlay.txt` `StartSound` cues for one-shot S2C 0x11 overlays routed through `castapi::HitEvent`:
/// - `energyshieldhit0..7` (*ID 87..=94): `sorceress_energyshield_hit_1` (sounds.txt 2405)
/// - `hex_purge_explosion` (*ID 314): `Warlock_Skill_Hex_Purge_Layer` (sounds.txt 6826)
/// - `psychicward_hit0..7` (*ID 316..=323): `Warlock_Skill_Psychic_Ward_03` (sounds.txt 11787)
fn overlay_hit_sound(id: u16) -> Option<(&'static str, &'static str, &'static str)> {
    match id {
        87..=94 => Some(("Energy Shield", "energyshield", "sorceress_energyshield_hit_1")),
        314 => Some(("Hex Purge", "hex_purge_explosion", "Warlock_Skill_Hex_Purge_Layer")),
        316..=323 => Some(("Psychic Ward", "psychicward", "Warlock_Skill_Psychic_Ward_03")),
        _ => None,
    }
}

/// Paladin aura skill ID for an installed `overlay.txt` Paladin aura row in `HOLDS`.
fn paladin_aura_skill_of_overlay(id: u16) -> Option<u32> {
    match id {
        3 => Some(100),   // Resist Fire
        5 => Some(105),   // Resist Cold
        7 => Some(110),   // Resist Lightning
        9 => Some(125),   // Salvation
        12 => Some(98),   // Might
        14 => Some(99),   // Prayer
        15 => Some(102),  // Holy Fire
        19 => Some(103),  // Thorns
        23 => Some(104),  // Defiance
        100 => Some(108), // Blessed Aim
        101 => Some(115), // Vigor
        104 => Some(113), // Concentration
        105 => Some(114), // Holy Freeze
        107 => Some(109), // Cleansing
        108 => Some(118), // Holy Shock
        112 => Some(119), // Sanctuary
        114 => Some(120), // Meditation
        116 => Some(122), // Fanaticism
        119 => Some(124), // Redemption
        120 => Some(123), // Conviction
        _ => None,
    }
}

pub(super) fn pack_host(plan: &MissilePlan, sim: &InstanceConfig) -> Option<SimulationHost> {
    connected_assets().any(|asset| plan.skill & !(((MAX_LAYERS as u32) - 1) << 16) == key(asset.id, 0)).then(|| {
        if crate::map_particles::castapi::units::is_hit_program(&plan.program) {
            return crate::map_particles::castapi::units::impact_pack_host();
        }
        let sim = InstanceConfig { missile_frames: None, ..sim.clone() };
        let update_context = plan.program.replace('\\', "/").eq_ignore_ascii_case(MANA_SHRINE_PROGRAM) && mana_shrine_context_on();
        SimulationHost(Arc::new(OneShotOverlay { sim, life_s: plan.range_s(), update_context }))
    })
}

#[derive(Clone, Debug)]
struct OneShotOverlay { sim: InstanceConfig, life_s: f32, update_context: bool }

impl EffectSimulation for OneShotOverlay {
    fn instance(&self, program: Arc<EffectProgram>) -> Result<EffectInstance, String> {
        let mut inst = super::new_instance(program, self.sim.clone()).map_err(|e| e.0)?;
        if self.update_context {
            inst.set_update_context(UpdateContext::Update);
        }
        Ok(inst)
    }

    fn before_frame(&self, inst: &mut EffectInstance, frame: usize) {
        inst.set_owner_pose([0.; 3], [0., 0., 0., 1.]);
        inst.set_effect_running((frame as f32 / 60.) < self.life_s);
    }

    fn label(&self) -> String { format!("connected 0x11 owner clock {:.3}s, sim {:?}", self.life_s, self.sim) }

    fn complete_label(&self) -> bool {
        true // `life_s` and `sim` are both in `label()`
    }

    fn reseeded(&self, root_word: u32) -> Option<SimulationHost> {
        let sim = InstanceConfig { seed: SeedPolicy::Native { root_word }, ..self.sim.clone() };
        Some(SimulationHost(Arc::new(Self { sim, life_s: self.life_s, update_context: self.update_context })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warlock_overlay_hit_sounds_match_tables() {
        for id in 87..=94 {
            assert_eq!(
                overlay_hit_sound(id),
                Some(("Energy Shield", "energyshield", "sorceress_energyshield_hit_1"))
            );
        }
        assert_eq!(
            overlay_hit_sound(314),
            Some(("Hex Purge", "hex_purge_explosion", "Warlock_Skill_Hex_Purge_Layer"))
        );
        for id in 316..=323 {
            assert_eq!(
                overlay_hit_sound(id),
                Some(("Psychic Ward", "psychicward", "Warlock_Skill_Psychic_Ward_03"))
            );
        }
        for id in [296u16, 301, 302, 308, 310, 312] {
            assert_eq!(overlay_hit_sound(id), None, "overlay {id} has no StartSound");
        }
    }

    #[test]
    fn installed_unit_overlay_plans_all_resolve() {
        let game = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        let game = std::sync::Mutex::new(game);
        let read = |rel: &str| game.lock().unwrap().read_raw(rel).map_err(|e| e.0);
        let built = plans(&read);
        let mut errs = Vec::new();
        for (k, r) in &built {
            if let Err(e) = r {
                errs.push(format!("0x{k:08x}: {e}"));
            }
        }
        assert!(errs.is_empty(), "refused overlay_effects plans: {errs:#?}");
        assert_eq!(built.len(), connected_assets().count());
    }
}
