//! Engine mode -> clip bindings of an enemy kind, read from its state machine (`UnitRootComponent.state_machine_filename`).
//!
//! A state's `modeId` is the monmode row; its `animationBindings` (weapon class, else `hth`) name an `AnimationItem`
//! whose `<dir>/animation/<clip>.animation` file is the clip `<clip>` of `<dir>/animation/combined.animations`.
//! Retail kinds bind every mode to the clip of the same name in the bundle the name convention reads
//! (`clip_names_for_entity`), so they keep the convention. A stand-in whose state machine remaps a mode
//! (`GetHit -> neutral`, `Run -> walk`, `Block -> gethit`) loads the bound clips under the engine mode names.

use d2r_animation::Animation;
use serde_json::Value;

use super::npc_animation::{self, ClipArchives};
use crate::map_external_units::mode_from_monmode;
use crate::map_units::UnitMode;

/// The bundle the name convention picked for a kind and the clip names it holds.
pub(super) struct Convention {
    pub(super) bundle: String,
    pub(super) names: Vec<String>,
}

/// One engine mode bound by a state: the bound clip name, the archive and the key inside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Binding {
    pub(super) mode: UnitMode,
    pub(super) bind: String,
    pub(super) archive: String,
    pub(super) key: String,
}

/// The clips of a kind loaded through its state machine: (engine mode clip name, clip) and the modes that left the convention.
pub(super) struct Bound {
    pub(super) clips: Vec<(String, Animation)>,
    pub(super) remapped: Vec<&'static str>,
}

/// The component list of every entity of an entity json.
fn components(def: &Value) -> impl Iterator<Item = &Value> {
    def["entities"].as_array().into_iter().flatten().flat_map(|e| e["components"].as_array().into_iter().flatten())
}

/// The `filename` of the first component of type `ty`.
pub(super) fn component_filename<'a>(def: &'a Value, ty: &str) -> Option<&'a str> {
    components(def).find(|c| c["type"] == ty).and_then(|c| c["filename"].as_str())
}

/// The kind's state machine: `UnitRootComponent.state_machine_filename`, else a `StateMachineDefinitionComponent` filename.
pub(super) fn state_machine_path(entity: &[u8], variant: &str) -> Option<String> {
    let root = d2r_assets::actor::read_actor_definition(entity, variant).ok().map(|d| d.state_machine).filter(|s| !s.is_empty());
    root.or_else(|| {
        let def = serde_json::from_slice::<Value>(entity).ok()?;
        let unit_root = components(&def).find(|c| c["type"] == "UnitRootComponent").and_then(|c| c["state_machine_filename"].as_str()).filter(|s| !s.is_empty());
        unit_root.or_else(|| component_filename(&def, "StateMachineDefinitionComponent")).map(str::to_owned)
    })
}

/// Every engine mode a state machine can bind (monmode order); the hireling Jab sequence has its own loader.
fn modes() -> impl Iterator<Item = (u8, UnitMode)> {
    (0..16u8).filter_map(|row| Some((row, mode_from_monmode(row)?))).filter(|(_, mode)| *mode != UnitMode::HirelingJab)
}

/// The mode bindings of `state` (weapon class `stance`, else `hth`). A mode without a state, binding or declared clip is absent.
pub(super) fn resolve(state: &Value, stance: Option<&str>) -> Vec<Binding> {
    modes()
        .filter_map(|(row, mode)| {
            let (bind, archive, key) = npc_animation::mode_clip(state, row, stance).ok()?;
            Some(Binding { mode, bind: bind.to_owned(), archive, key: key.to_owned() })
        })
        .collect()
}

/// The binding is the clip the convention already plays for its mode.
fn is_convention(binding: &Binding, convention: &Convention) -> bool {
    binding.archive.eq_ignore_ascii_case(&convention.bundle)
        && binding.key == binding.mode.clip()
        && convention.names.iter().any(|name| name == binding.mode.clip())
}

/// The binding may leave the convention: it is not the mode's own clip, and its target is not known to be absent from the convention bundle.
fn is_candidate(binding: &Binding, convention: Option<&Convention>) -> bool {
    match convention {
        None => true,
        Some(c) => !is_convention(binding, c) && !(binding.archive.eq_ignore_ascii_case(&c.bundle) && !c.names.iter().any(|name| *name == binding.key)),
    }
}

/// Whether any binding may leave the convention (a kind whose bindings equal it keeps its clip set untouched).
pub(super) fn diverges(bindings: &[Binding], convention: Option<&Convention>) -> bool {
    bindings.iter().any(|b| is_candidate(b, convention))
}

/// Load the kind's clips through its state machine at `state_path`. `Ok(None)`: no binding leaves the convention (or none that
/// decodes), so the convention clip set stands. Otherwise every engine mode gets its bound clip, else its convention
/// clip (`mode.clip()` of the convention bundle), else no clip.
pub(super) fn load(
    read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    state_path: &str,
    stance: Option<&str>,
    convention: Option<&Convention>,
) -> Result<Option<Bound>, String> {
    let state = npc_animation::read_state(read, state_path)?;
    let bindings = resolve(&state, stance);
    if !diverges(&bindings, convention) {
        return Ok(None);
    }
    let mut archives = ClipArchives::default();
    let mut decoded: Vec<(String, String, Animation)> = Vec::new();
    let mut clips = Vec::new();
    let mut remapped = Vec::new();
    for (_, mode) in modes() {
        let name = mode.clip();
        let bound = bindings.iter().find(|b| b.mode == mode).filter(|b| is_candidate(b, convention)).and_then(|b| {
            if let Some((_, _, anim)) = decoded.iter().find(|(a, k, _)| *a == b.archive && *k == b.key) {
                return Some(anim.clone());
            }
            let anim = archives.decode(read, &b.archive, &b.key, false).ok()?;
            decoded.push((b.archive.clone(), b.key.clone(), anim.clone()));
            Some(anim)
        });
        if let Some(anim) = bound {
            clips.push((name.to_owned(), anim));
            remapped.push(name);
        } else if let Some(c) = convention.filter(|c| c.names.iter().any(|n| n == name))
            && let Ok(anim) = archives.decode(read, &c.bundle, name, false)
        {
            clips.push((name.to_owned(), anim));
        }
    }
    Ok((!remapped.is_empty()).then_some(Bound { clips, remapped }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn row(name: &str, mode_id: u8, bindings: Value) -> Value {
        serde_json::json!({"type": "AnimationState", "name": format!("State_{name}"), "modeId": mode_id, "skillIndex": -1, "stepIndex": 0, "animationBindings": bindings})
    }

    fn item(name: &str, dir: &str, file: &str) -> Value {
        serde_json::json!({"type": "AnimationItem", "name": name, "filename": format!("data/hd/character/enemy/{dir}/animation/{file}.animation")})
    }

    /// Retail shape: every mode is bound to the same-named clip of the kind's own bundle.
    fn retail_state() -> Value {
        let rows: Vec<Value> = modes().map(|(id, mode)| row(mode.clip(), id, serde_json::json!({"hth": [mode.clip()]}))).collect();
        let items: Vec<Value> = modes().map(|(_, mode)| item(mode.clip(), "bat1", mode.clip())).collect();
        serde_json::json!({"states": rows, "animations": items})
    }

    /// Stand-in fill shape: missing modes are remapped onto the clips the base unit ships.
    fn stand_in_state() -> Value {
        let mut state = retail_state();
        let states = state["states"].as_array_mut().unwrap();
        for r in states.iter_mut() {
            match r["modeId"].as_u64().unwrap() {
                3 => r["animationBindings"] = serde_json::json!({"hth": ["neutral"]}),
                6 => r["animationBindings"] = serde_json::json!({"hth": ["gethit"], "1hs": ["attack1"]}),
                15 => r["animationBindings"] = serde_json::json!({"hth": ["walk"]}),
                _ => {}
            }
        }
        state
    }

    fn convention(names: &[&str]) -> Convention {
        Convention {
            bundle: "data/hd/character/enemy/bat1/animation/combined.animations".into(),
            names: names.iter().map(|n| (*n).to_owned()).collect(),
        }
    }

    fn all_names() -> Vec<&'static str> {
        modes().map(|(_, mode)| mode.clip()).collect()
    }

    fn by_mode(bindings: &[Binding], mode: UnitMode) -> Option<&Binding> {
        bindings.iter().find(|b| b.mode == mode)
    }

    #[test]
    fn retail_bindings_equal_the_convention() {
        let state = retail_state();
        let bindings = resolve(&state, None);
        assert_eq!(bindings.len(), 14, "every engine mode but the hireling Jab: {bindings:?}");
        assert!(bindings.iter().all(|b| b.key == b.mode.clip() && b.bind == b.mode.clip()));
        let conv = convention(&all_names());
        assert!(!diverges(&bindings, Some(&conv)), "same clip set: the convention stands");
        // A bound mode whose clip the convention bundle lacks is no remap either (nothing to load).
        let short = convention(&["neutral", "walk"]);
        assert!(!diverges(&bindings, Some(&short)));
        let read = |path: &str| -> Result<Vec<u8>, String> {
            if path == "sm.json" { Ok(serde_json::to_vec(&state).unwrap()) } else { panic!("retail parity read no archive: {path}") }
        };
        assert!(load(&read, "sm.json", None, Some(&conv)).unwrap().is_none());
    }

    #[test]
    fn stand_in_fill_remaps_missing_modes() {
        let state = stand_in_state();
        let bindings = resolve(&state, None);
        let target = |mode| by_mode(&bindings, mode).map(|b| (b.bind.as_str(), b.key.as_str()));
        assert_eq!(target(UnitMode::GetHit), Some(("neutral", "neutral")));
        assert_eq!(target(UnitMode::Run), Some(("walk", "walk")));
        assert_eq!(target(UnitMode::Block), Some(("gethit", "gethit")));
        assert_eq!(target(UnitMode::Attack1), Some(("attack1", "attack1")), "an unremapped mode keeps its clip");
        // The bundle has no run/block clip: GetHit -> neutral and Run -> walk leave it; Block -> gethit targets a clip it lacks.
        let conv = convention(&["neutral", "walk", "attack1", "attack2", "death", "dead", "knockback"]);
        assert!(diverges(&bindings, Some(&conv)));
        let candidates = |conv: &Convention| bindings.iter().filter(|b| is_candidate(b, Some(conv))).map(|b| b.mode).collect::<Vec<_>>();
        assert_eq!(candidates(&conv), [UnitMode::GetHit, UnitMode::Run]);
        let with_gethit = convention(&["neutral", "walk", "attack1", "attack2", "gethit", "death", "dead", "knockback"]);
        assert_eq!(candidates(&with_gethit), [UnitMode::GetHit, UnitMode::Block, UnitMode::Run]);
    }

    #[test]
    fn weapon_class_binding_beats_hth() {
        let state = stand_in_state();
        let by_stance = resolve(&state, Some("1hs"));
        assert_eq!(by_mode(&by_stance, UnitMode::Block).map(|b| b.key.as_str()), Some("attack1"));
        let fallback = resolve(&state, Some("2hs"));
        assert_eq!(by_mode(&fallback, UnitMode::Block).map(|b| b.key.as_str()), Some("gethit"), "a class without a binding takes hth");
    }

    #[test]
    fn unbound_mode_and_missing_declaration_are_left_out() {
        let mut state = stand_in_state();
        state["states"].as_array_mut().unwrap().retain(|r| r["modeId"] != 13);
        state["animations"].as_array_mut().unwrap().retain(|i| i["name"] != "walk");
        let bindings = resolve(&state, None);
        assert!(by_mode(&bindings, UnitMode::Knockback).is_none(), "no state for the mode");
        assert!(by_mode(&bindings, UnitMode::Walk).is_none(), "no declared clip");
        assert!(by_mode(&bindings, UnitMode::Run).is_none(), "its binding names the undeclared walk clip");
        assert!(by_mode(&bindings, UnitMode::Neutral).is_some());
    }

    #[test]
    fn skill_states_are_not_mode_states() {
        let mut state = retail_state();
        state["states"].as_array_mut().unwrap().insert(0, serde_json::json!({"name": "State_Skill", "modeId": 4, "skillIndex": 7, "stepIndex": 0, "animationBindings": {"hth": ["walk"]}}));
        let bindings = resolve(&state, None);
        assert_eq!(by_mode(&bindings, UnitMode::Attack1).map(|b| b.key.as_str()), Some("attack1"));
    }

    #[test]
    fn another_archive_is_a_candidate_and_unreadable_archives_keep_the_convention() {
        let mut state = retail_state();
        state["animations"].as_array_mut().unwrap().iter_mut().find(|i| i["name"] == "gethit").unwrap()["filename"] = "data/hd/character/enemy/base1/animation/hit.animation".into();
        let bindings = resolve(&state, None);
        let conv = convention(&all_names());
        let candidates: Vec<_> = bindings.iter().filter(|b| is_candidate(b, Some(&conv))).map(|b| (b.mode, b.archive.as_str())).collect();
        assert_eq!(candidates, [(UnitMode::GetHit, "data/hd/character/enemy/base1/animation/combined.animations")]);
        let reads = RefCell::new(Vec::new());
        let read = |path: &str| -> Result<Vec<u8>, String> {
            reads.borrow_mut().push(path.to_owned());
            if path == "sm.json" { Ok(serde_json::to_vec(&state).unwrap()) } else { Err(format!("missing {path}")) }
        };
        assert!(load(&read, "sm.json", None, Some(&conv)).unwrap().is_none(), "no decodable remap: the convention stands");
        assert!(reads.borrow().iter().any(|p| p.contains("base1")), "{:?}", reads.borrow());
    }

    #[test]
    fn no_state_machine_falls_back_to_the_convention() {
        let read = |path: &str| -> Result<Vec<u8>, String> { Err(format!("missing {path}")) };
        assert!(matches!(load(&read, "gone.json", None, None), Err(e) if e.contains("gone.json")));
        let entity = br#"{"entities":[{"components":[{"type":"SkeletonDefinitionComponent","filename":"data/hd/character/enemy/bat1/skeleton/bat1.skeleton"}]}]}"#;
        assert_eq!(state_machine_path(entity, "lit"), None);
    }

    #[test]
    fn state_machine_path_prefers_the_unit_root() {
        let both = br#"{"entities":[{"components":[
            {"type":"UnitRootComponent","state_machine_filename":"a/root_sm.json"},
            {"type":"StateMachineDefinitionComponent","filename":"b/other_sm.json"},
            {"type":"SkeletonDefinitionComponent","filename":"a/skeleton/a.skeleton"}]}]}"#;
        assert_eq!(state_machine_path(both, "lit").as_deref(), Some("a/root_sm.json"));
        let component_only = br#"{"entities":[{"components":[
            {"type":"UnitRootComponent","state_machine_filename":""},
            {"type":"StateMachineDefinitionComponent","filename":"b/other_sm.json"}]}]}"#;
        assert_eq!(state_machine_path(component_only, "lit").as_deref(), Some("b/other_sm.json"));
    }
}
