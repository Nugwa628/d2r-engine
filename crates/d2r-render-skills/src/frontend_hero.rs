//! The heroes of the character create and character select screens, resolved from installed data.
//!
//! Inputs are the screens' own fields (`d2r-ui` `frontend::stage3d`): the class name, the per-part armor
//! variant and the held item units (create), or the class, armor and weapon family of a character (select).
//! Every value below comes from the installed files:
//! - entity and state machine: `data/hd/character/player/<class>.json` and its `state_machine_filename`;
//! - parts: the entity's `UnitPartComponent` part / variant pairs (torso, legs, rarm, larm, special1, special2;
//!   variants lit, med, hvy), selected per part;
//! - pose: character create plays the class state `CharSel_Unselected` (modeId 100, one `hth` binding; the Druid
//!   spells it `CHARSEL_UNSELECTED`), character select plays `FrontendNeutral` (the PlayerLoader `animation`), whose
//!   binding is chosen by the weapon family; the chosen create hero plays `CharSel_ToSelected` once (loopCount 1)
//!   and then loops `CharSel_Selected`. Leaving the selection plays `CharSel_FromSelected` once, then returns
//!   to `CharSel_Unselected`. Each clip comes from the state machine's `hth` binding.
//! - held items: the item unit's `ModelDefinitionComponent` models; slot 5 right hand `R_weapon_attach`, 6 left hand
//!   `L_weapon_attach`, 7 shield `shield_attach` (composit.txt components, as `weaponcast`); the attachment
//!   local is the item unit's `OverrideAttachmentTransformComponent` row of the player class when it has one, else
//!   the hero's `DefaultAttachmentTransformComponent` slot, else the socket itself (the `weaponcast` rule,
//!   approved for the Sorceress and used for every class here).

use crate::classes::{hero_classes, HeroClass};
use crate::map_cows::item_models;
use crate::weaponcast::{default_transforms, override_enabled, override_transform};
use d2r_assets::actor::{read_actor_definition_parts, ActorDefinition};
use d2r_assets::source::AssetSource;
use serde_json::Value;
use std::collections::BTreeMap;

/// The select hero of a realm character from its statstring components (D2MOO `INVENTORY_GetItemSaveGfxInfo`).
pub mod gfx;

/// The entity's armor part keys, in the order of the screens' fields (torso, legs, rightArm, leftArm, spec1, spec2).
pub const PART_KEYS: [&str; 6] = ["torso", "legs", "rarm", "larm", "special1", "special2"];
/// Character create pose state (matched without case).
pub const CREATE_STATE: &str = "CharSel_Unselected";
/// The chosen create hero: the one-shot state, then the loop state (matched without case).
pub const SELECTED_STATES: [&str; 2] = ["CharSel_ToSelected", "CharSel_Selected"];
/// The authored one-shot played by the class leaving the create selection.
pub const DESELECT_STATE: &str = "CharSel_FromSelected";
#[derive(Clone, Debug)]
pub struct CreateClips {
    pub graph: std::sync::Arc<crate::map_actor::StateGraph>,
    pub intro: String,
    pub selected: String,
    pub outro: String,
}
/// Character select pose state: the PlayerLoader `animation` field.
pub const SELECT_STATE: &str = "FrontendNeutral";

/// Which screen poses the hero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pose {
    /// Character create: `CharSel_Unselected`, `hth`.
    Create,
    /// Character select: `FrontendNeutral` with this weapon family (weapons.txt `wclass` token, `hth` bare-handed).
    Select { family: String },
}

/// What a screen asks for.
#[derive(Clone, Debug)]
pub struct HeroSpec {
    /// playerclass.txt `Player Class` (the layouts' `player/playerClass`).
    pub class: String,
    /// lit / med / hvy per [`PART_KEYS`].
    pub variants: [String; 6],
    /// Held item units by composit slot (5 right hand, 6 left hand, 7 shield).
    pub held: Vec<(u32, String)>,
    pub pose: Pose,
}

/// A held item placed on the hero.
#[derive(Clone, Debug)]
pub struct HeldItem {
    pub slot: u32,
    pub unit: String,
    pub socket: &'static str,
    /// Resolved physical models of the held item unit.
    pub models: Vec<String>,
    /// Row-vector attachment local (scale, then translation; the class override may rotate).
    pub local: [f32; 16],
    /// "class override", "slot default" or "socket".
    pub placement: &'static str,
}

impl HeldItem {
    /// Physical view of a model component in declaration order. An explicit
    /// view must match exactly, even when another view has the same stem.
    pub fn component_view(&self, index: usize, declared: &str) -> Option<&str> {
        use crate::map_cows::item_view_stem;
        let view = self.models.get(index)?.as_str();
        let stem = item_view_stem(view)?;
        if item_view_stem(declared).is_some() {
            return (view == declared).then_some(view);
        }
        (stem == declared.strip_suffix(".model")?).then_some(view)
    }
}

/// A resolved front-end hero.
#[derive(Clone, Debug)]
pub struct FrontendHero {
    pub class: HeroClass,
    /// playerclass.txt row index (the item override rows' key).
    pub class_id: u32,
    pub entity: String,
    pub variants: BTreeMap<String, String>,
    pub definition: ActorDefinition,
    /// The pose state's `_name` and its clip.
    pub state: String,
    pub clip: String,
    pub loop_count: i64,
    /// Weapon family (`"hth"` on Create, decoded `family` on Select) for skinned item rigs.
    pub family: String,
    /// The hero's parsed state machine JSON (shared across slots for skinned item posing).
    pub states: std::sync::Arc<Value>,
    /// The matched pose state's `stateId` (`FrontendNeutral` / `CharSel_Unselected`).
    pub state_id: Option<i64>,
    /// The 11 statstring item color transform bytes (`0xFF` = none).
    pub colors: [u8; gfx::COMPONENTS],
    /// Both create selection edges and the selected loop from this hero's machine.
    pub selected: Option<CreateClips>,
    pub items: Vec<HeldItem>,
}

/// The composit slot's socket bone.
pub fn slot_socket(slot: u32) -> Result<&'static str, String> {
    match slot {
        5 => Ok("R_weapon_attach"),
        6 => Ok("L_weapon_attach"),
        7 => Ok("shield_attach"),
        s => Err(format!("slot {s} is not a hand or shield slot")),
    }
}

/// The pose state of `states` (state `_name`, case-blind) and its clip for `family`: (name, clip, loopCount).
pub fn pose_clip(states: &Value, pose: &Pose) -> Result<(String, String, i64), String> {
    let (name, family) = match pose {
        Pose::Create => (CREATE_STATE, "hth"),
        Pose::Select { family } => (SELECT_STATE, family.as_str()),
    };
    state_clip(states, name, family)
}

/// The chosen create pose's clips: (`CharSel_ToSelected` clip, `CharSel_Selected` clip), `hth`.
pub fn selected_clips(states: &Value) -> Result<(String, String), String> {
    let (_, intro, _) = state_clip(states, SELECTED_STATES[0], "hth")?;
    let (_, looped, _) = state_clip(states, SELECTED_STATES[1], "hth")?;
    Ok((intro, looped))
}

fn create_clips(states: &Value) -> Result<CreateClips, String> {
    let (intro, selected) = selected_clips(states)?;
    let (state, outro, count) = state_clip(states, DESELECT_STATE, "hth")?;
    if count != 1 { return Err(format!("{state} has loopCount {count}, expected one shot")); }
    let graph = std::sync::Arc::new(crate::map_actor::StateGraph::parse(states));
    Ok(CreateClips { intro, selected, outro, graph })
}

fn state_clip(states: &Value, name: &str, family: &str) -> Result<(String, String, i64), String> {
    let list = states["states"].as_array().ok_or("state machine has no states")?;
    let found: Vec<&Value> = list.iter().filter(|s| s["_name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))).collect();
    let [s] = found.as_slice() else { return Err(format!("{} states named {name}", found.len())) };
    let clip = s["animationBindings"][family].as_array().and_then(|c| c.first()).and_then(Value::as_str)
        .ok_or_else(|| format!("state {name} has no {family} binding"))?;
    let label = s["_name"].as_str().unwrap_or(name).to_string();
    Ok((label, clip.to_string(), s["loopCount"].as_i64().unwrap_or(0)))
}

/// The attachment local of `unit` in `slot` for `class_id` (the `weaponcast` order: class override, slot
/// default, socket). `D2R_WEAPONCAST_OVERRIDE=0` turns the override off as there.
pub fn attachment(defaults: &BTreeMap<u32, [f32; 16]>, unit: &[u8], slot: u32, class_id: u32) -> Result<([f32; 16], &'static str), String> {
    if override_enabled() {
        if let Some(m) = override_transform(unit, class_id)? {
            return Ok((m, "class override"));
        }
    }
    Ok(defaults.get(&slot).map_or((d2r_animation::identity(), "socket"), |m| (*m, "slot default")))
}

fn read_bytes(source: &mut dyn AssetSource, path: &str) -> Result<Vec<u8>, String> {
    Ok(source.read(path).map_err(|e| format!("{path}: {e}"))?.bytes().to_vec())
}

/// Resolve one hero. `classes` is [`hero_classes`] of the same install.
pub fn resolve_hero(source: &mut dyn AssetSource, classes: &[HeroClass], spec: &HeroSpec) -> Result<FrontendHero, String> {
    let (class_id, class) = classes.iter().enumerate().find(|(_, c)| c.name.eq_ignore_ascii_case(&spec.class))
        .ok_or_else(|| format!("class {} is not in playerclass.txt", spec.class))?;
    let entity = class.entity();
    let entity_bytes = read_bytes(source, &entity)?;
    let variants: BTreeMap<String, String> = PART_KEYS.iter().zip(&spec.variants).map(|(k, v)| (k.to_string(), v.clone())).collect();
    let definition = read_actor_definition_parts(&entity_bytes, &variants).map_err(|e| format!("{entity}: {e}"))?;
    for part in PART_KEYS {
        if !definition.models.iter().any(|m| m.part == part) {
            return Err(format!("{entity}: no {part} {} model", variants[part]));
        }
    }
    let states: Value = serde_json::from_slice(&read_bytes(source, &definition.state_machine)?).map_err(|e| format!("{}: {e}", definition.state_machine))?;
    let (state, clip, loop_count) = pose_clip(&states, &spec.pose).map_err(|e| format!("{}: {e}", class.name))?;
    let state_id = states["states"].as_array().and_then(|list| {
        list.iter()
            .find(|s| s["_name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(&state)))
            .and_then(|s| s["stateId"].as_i64())
    });
    let family = match &spec.pose {
        Pose::Create => "hth".to_string(),
        Pose::Select { family } => family.clone(),
    };
    let selected = match spec.pose {
        Pose::Create => Some(create_clips(&states).map_err(|e| format!("{}: {e}", class.name))?),
        Pose::Select { .. } => None,
    };
    let defaults = default_transforms(&entity_bytes)?;
    let mut items = Vec::with_capacity(spec.held.len());
    for (slot, unit) in &spec.held {
        let socket = slot_socket(*slot)?;
        let bytes = read_bytes(source, unit)?;
        let models = item_models(&bytes).map_err(|e| format!("{unit}: {e}"))?;
        let (local, placement) = attachment(&defaults, &bytes, *slot, class_id as u32).map_err(|e| format!("{unit}: {e}"))?;
        items.push(HeldItem { slot: *slot, unit: unit.clone(), socket, models, local, placement });
    }
    Ok(FrontendHero {
        class: class.clone(),
        class_id: class_id as u32,
        entity,
        variants,
        definition,
        state,
        clip,
        loop_count,
        family,
        states: std::sync::Arc::new(states),
        state_id,
        colors: [0xFF; gfx::COMPONENTS],
        selected,
        items,
    })
}

/// Resolve every hero of a screen, reading the class table once.
pub fn resolve_heroes(source: &mut dyn AssetSource, specs: &[HeroSpec]) -> Result<Vec<FrontendHero>, String> {
    let classes = hero_classes(source)?;
    specs.iter().map(|s| resolve_hero(source, &classes, s)).collect()
}

/// The spec of a hero the realm screens parsed (`d2r-ui` `frontend::stage3d`): its class, part variants
/// and held items (right hand slot 5, left hand 6, shield 7).
#[cfg(feature = "map-viewer")]
pub fn spec_from_stage(hero: &d2r_ui::frontend::stage3d::Hero, pose: Pose) -> Result<HeroSpec, String> {
    use d2r_ui::frontend::stage3d::CLASSES;
    let class = CLASSES.get(usize::from(hero.class)).ok_or_else(|| format!("realm class {}", hero.class))?;
    let parts = hero.part_variants();
    let mut variants: [String; 6] = Default::default();
    for (i, key) in PART_KEYS.iter().enumerate() {
        variants[i] = parts.iter().find(|(p, _)| p == key).map(|(_, v)| v.to_string()).ok_or_else(|| format!("stage part {key}"))?;
    }
    let held = [(5, &hero.right_hand), (6, &hero.left_hand), (7, &hero.shield)].into_iter()
        .filter_map(|(slot, unit)| unit.clone().map(|u| (slot, u))).collect();
    Ok(HeroSpec { class: class.to_string(), variants, held, pose })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pose_states_by_screen() {
        let states = json!({"states": [
            {"_name": "CHARSEL_UNSELECTED", "loopCount": 0, "animationBindings": {"hth": ["hth_fe_neutral_unselected"]}},
            {"_name": "FrontendNeutral", "loopCount": 0, "animationBindings": {"hth": ["hth_townneutral"], "1hs": ["1hs_townneutral"]}},
        ]});
        assert_eq!(pose_clip(&states, &Pose::Create).unwrap(), ("CHARSEL_UNSELECTED".into(), "hth_fe_neutral_unselected".into(), 0));
        assert_eq!(pose_clip(&states, &Pose::Select { family: "1hs".into() }).unwrap().1, "1hs_townneutral");
        assert!(pose_clip(&states, &Pose::Select { family: "bow".into() }).is_err());
        assert_eq!(slot_socket(7).unwrap(), "shield_attach");
        assert!(slot_socket(1).is_err());
    }

    /// The character create heroes as the installed `charactercreatepanelhd` names them (eight classes with the Warlock).
    #[test]
    #[ignore = "requires installed D2R assets"]
    fn installed_create_heroes() {
        let _ = d2r_assets::gamefiles::init_from_env();
        let mut src = d2r_assets::source::ExtractedFolder::new(std::path::PathBuf::from(std::env::var("D2R_EXTRACTED").expect("D2R_EXTRACTED"))).unwrap();
        let v = |s: &str| -> [String; 6] { std::array::from_fn(|i| match s.as_bytes()[i] { b'L' => "lit", b'M' => "med", _ => "hvy" }.to_string()) };
        let w = "data/hd/items/";
        let specs = [
            ("Amazon", "LLHHHH", vec![(5, format!("{w}weapon/javelin/javelin.json")), (7, format!("{w}armor/shield/large_shield.json"))]),
            ("Sorceress", "LLLLLL", vec![(5, format!("{w}weapon/staff/_monsters/fe_sorceress_staff.json"))]),
            ("Necromancer", "HHHHHH", vec![]),
            ("Paladin", "HHHHHH", vec![(5, format!("{w}weapon/sword/blacktongue.json")), (7, format!("{w}armor/shield/kite_shield.json"))]),
            ("Barbarian", "LLLLLL", vec![(6, format!("{w}weapon/axe/_monsters/monster_battle_axe_01.json")), (5, format!("{w}misc/whetstone/fe_axe_whetstone.json"))]),
            ("Druid", "LLLLLL", vec![]),
            ("Assassin", "LHLLLL", vec![]),
            ("Warlock", "LLLLLL", vec![(5, format!("{w}armor/grimoires/fe_grimoire.json"))]),
        ];
        let specs: Vec<HeroSpec> = specs.into_iter().map(|(c, a, held)| HeroSpec { class: c.into(), variants: v(a), held, pose: Pose::Create }).collect();
        let heroes = resolve_heroes(&mut src, &specs).unwrap();
        for h in &heroes {
            println!("1300 hero {} id {} {} parts {:?} models {} clip {} ({})", h.class.name, h.class_id, h.entity, h.variants.values().collect::<Vec<_>>(), h.definition.models.len(), h.clip, h.state);
            for i in &h.items {
                println!("1300   slot {} {} {} {} models {:?}", i.slot, i.socket, i.placement, i.unit, i.models);
            }
            assert!(h.state.eq_ignore_ascii_case(CREATE_STATE));
            let clips = h.selected.as_ref().expect("create heroes have both selection edges");
            assert!(!clips.outro.is_empty() && clips.intro != clips.outro && clips.selected != clips.outro);
            assert!(!clips.intro.is_empty() && !clips.selected.is_empty() && clips.intro != clips.selected);
        }
        assert_eq!(heroes.len(), 8);
        let select: Vec<HeroSpec> = specs.iter().map(|s| HeroSpec { held: vec![], pose: Pose::Select { family: "hth".into() }, ..s.clone() }).collect();
        for h in resolve_heroes(&mut src, &select).unwrap() {
            println!("1300 select {} {} ({})", h.class.name, h.clip, h.state);
        }
    }
}
