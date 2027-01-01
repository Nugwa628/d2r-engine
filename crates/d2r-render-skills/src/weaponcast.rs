//! The Sorceress keeps her equipment visible while casting. Supported combinations include
//! one-handed weapons with or without a shield and two-handed weapons.
//!
//! Ported rules (wiki Technical/Weapon state and skill animation matching, Weapons/Sorceress running attacks
//! and weapon casts, Weapons/Initial automatic source selector, Weapons/Sorceress equipment rendering):
//! - Weapon class of an item (SOURCE table, approved preview rule): weapons.txt `wclass`; an item with
//!   `2handed` = 1 is held in two hands by the Sorceress and uses `2handedwclass` (Two-Handed Sword: wclass
//!   1hs, 2handedwclass 2hs; the human-approved 173 preview plays 2hs_* for it). The D2R native dispatcher is
//!   UNRESOLVED; the Barbarian one-hand use of 1or2handed items is not modelled (Sorceress only).
//! - Body clip of a state for a class (SOURCE): `animationBindings[<class>]` of the installed Sorceress state
//!   machine (hth, 1hs, 1ht, stf, 2hs, 2ht, bow, xbw). [`clip_for`] is the seam other lanes call.
//! - Every skill clip, Inferno step sequence and release point follows the class: the existing resolvers
//!   (`map_avatar::skill_clip` / `skill_sequence`, `cast::clip_release`) run unchanged over a state
//!   machine view in which the class's bindings stand in the `hth` slot ([`view_as_hth`]). Source facts
//!   this changes: the hth cast releases at L_weapon_attach, every weapon family's cast at R_weapon_attach
//!   (combined.timelines, 0.3333 s); StartUnitSkillStep differs per family (stf 0.1667 s, 2hs 0.40 s);
//!   Inferno's loop binds 2hs_inferno_loop for 2hs.
//! - Item model (SOURCE): items.json code -> asset, the item unit's ModelDefinitionComponent model
//!   (map_cows::item_models). Weapons `data/hd/items/weapon/<asset>.json`, shields
//!   `data/hd/items/armor/<asset>.json`.
//! - Socket (SOURCE): weapons.txt / armor.txt `component` (composit.txt 5 RightHand, 6 LeftHand, 7 Shield):
//!   5 -> R_weapon_attach, 6 -> L_weapon_attach, 7 -> shield_attach (equipment-worker wand + buckler).
//! - Placement (approved): world = DefaultAttachmentTransform[slot] (sorceress.json; scale, then translation)
//!   x socket bone world (the drawn pose) x actor world, the 173 consumer order (slot 5 matched and was
//!   accepted in preview) and the cows' rule. Slot 7 (shield: scale 0.8, z +0.05) uses the same rule but was
//!   among the traced controls: HYPOTHESIS. The item unit's own root rotation is not applied (as the cows).
//!
//! - Item shadow (SOURCE programs and gate): slice-0 caster over the item's buffers, the item unit's
//!   shadowMask ([`Held::record_shadow`]).
//! - Shield layer source (SOURCE, [`ShieldLayer`]): layer -> state 45 -> `1hs_additive_shield` for hth / 1hs /
//!   1ht, and every clip's `ChangeEquipmentLayerWeight` events.
//!
//! - Attachment local: the item unit's Sorceress OverrideAttachmentTransformComponent row replaces the
//!   slot default ([`attachment_local`]; original consumer slice, CPU controls). Off:
//!   `D2R_WEAPONCAST_OVERRIDE=0`.
//! - Shield additive layer ON ([`EquipmentLayer`], [`apply_layer`]): per bone
//!   `base o lerp(identity, frame0^-1 o layer, w)` with Granny's Multiply / BuildInverse / LinearBlend; default
//!   weight, events and blend rates SOURCE, reference = the layer clip's frame 0 (LIVE READ, Paladin). Off:
//!   `D2R_WEAPONCAST_LAYER=0`. HYPOTHESIS: the end-pose hold of the 1/30 s clip, the event end moment, the
//!   events acting after the frame's weight / clock step.
//!
//! AUTHORED / UNRESOLVED (receipt `open`): a set switch is
//! an instant cut that keeps the idle/run phase and waits until a playing cast ends (AUTHORED); the items are
//! drawn with the unit light bank and their own bank ring, not in the DLSS velocity draws;
//! bows / crossbows are articulated ([`ItemRig`]): the item state of the body state's stateId (SOURCE), the
//! item clock = the body clip clock (HYPOTHESIS), CPU-skinned each frame into the item's bound buffers through
//! `ModelInstances::write_model_vertices`; at a body state change the item clip crossfades by the item state
//! machine's own `crossfadeSeconds` of that (from, to) pair (values SOURCE, table choice SOURCE by a static read, missing pair 0.2 s; off:
//! `D2R_WEAPONCAST_ITEMFADE=0`), a weapon switch cuts (HYPOTHESIS); the walk and get-hit clips resolve through
//! [`clip_for`] but the host plays idle / run only.
//!
//! Switches: `D2R_WEAPONCAST=0` off (today's hth, no item, key G inert); `D2R_WEAPONCAST_SET=<set
//! name or index>` start set; `D2R_WEAPONCAST_SCRIPT=<play s>:<set>[,...]` headless set switches.
//! Key G cycles the sets (the test keyboard has no F row).
use crate::map_actor::{actor_world, ModelInstances, TerrainWindows, SORCERESS_ENTITY};
use crate::map_avatar::{excel_rows, sequence_name, skill_clip, skill_fade_state, skill_sequence, sorceress_sequences_on, AvatarId, Avatars};
use crate::map_standard::{StandardPipeline, StandardWindow};
use crate::map_terrain::BankRing;
use crate::{Error, Result};
use d2r_assets::source::AssetSource;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

mod hero_equipment;
mod mirrored_blades;
#[cfg(test)]
mod held_glass_tests;
mod equip_held; // The avatar's held item and helm colours
pub use equip_held::HeldColours;
pub use hero_equipment::{hero_equipment_ready, ready_main_hand, request_hero_equipment, HeroEquipment, MountedWeaponStats};
pub use crate::equipment_layer::*;

pub const ENV: &str = "D2R_WEAPONCAST";
pub const SET_ENV: &str = "D2R_WEAPONCAST_SET";
pub const SCRIPT_ENV: &str = "D2R_WEAPONCAST_SCRIPT";
/// Key G (virtual key 0x47): next equipment set.
pub const VK_G: usize = 0x47;
pub const WEAPONS_TXT: &str = "data/global/excel/weapons.txt";
pub const ARMOR_TXT: &str = "data/global/excel/armor.txt";
pub const ITEMS_JSON: &str = "data/hd/items/items.json";
pub const SORCERESS_ANIMATIONS: &str = "data/hd/character/player/sorceress/animation/combined.animations";
/// Frames in flight of the items' own bank ring (the scene rings use 3).
const RING_FRAMES: u32 = 3;
/// Bank windows per frame: right hand + shield, each item may have more than one model.
const RING_WINDOWS: u32 = 8;

fn bad(s: impl ToString) -> Error {
    Error::Invalid(s.to_string())
}

/// ON unless `D2R_WEAPONCAST=0`.
pub fn enabled() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0")
}

/// The Sorceress weapon classes (state machine binding keys of a single-weapon unit).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WeaponClass {
    Hth,
    OneHs,
    OneHt,
    Stf,
    TwoHs,
    TwoHt,
    Bow,
    Xbw,
}
impl WeaponClass {
    pub const ALL: [Self; 8] = [Self::Hth, Self::OneHs, Self::OneHt, Self::Stf, Self::TwoHs, Self::TwoHt, Self::Bow, Self::Xbw];
    pub fn token(self) -> &'static str {
        match self {
            Self::Hth => "hth",
            Self::OneHs => "1hs",
            Self::OneHt => "1ht",
            Self::Stf => "stf",
            Self::TwoHs => "2hs",
            Self::TwoHt => "2ht",
            Self::Bow => "bow",
            Self::Xbw => "xbw",
        }
    }
    pub fn from_token(t: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.token() == t.trim())
    }
    fn index(self) -> u8 {
        Self::ALL.iter().position(|c| *c == self).unwrap_or(0) as u8
    }
}

/// The class the Sorceress holds now (Hth until a set is applied, and always with the feature off).
static CLASS: AtomicU8 = AtomicU8::new(0);
/// Test lock for the process-wide [`CLASS`]: every test that applies a set or a class (here and in other
/// lanes' modules, e.g. runcast) holds it, so parallel test threads do not race on the global.
#[cfg(test)]
pub static CLASS_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// Take [`CLASS_TEST_LOCK`] (a panicked holder does not poison the next test).
#[cfg(test)]
pub fn class_test_lock() -> std::sync::MutexGuard<'static, ()> {
    CLASS_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}
pub fn weapon_class() -> WeaponClass {
    WeaponClass::ALL[CLASS.load(Ordering::Relaxed) as usize % 8]
}

/// Installed inputs the class switch needs, registered once at avatar load ([`preload_clips`]).
struct Registry {
    states: Value,
    timelines: Value,
    /// skills.txt rows of charclass `sor`.
    skills: Vec<BTreeMap<String, String>>,
    /// Clips the Sorceress actor set holds (decoded once at load).
    loaded: Vec<String>,
}
static REGISTRY: Mutex<Option<Arc<Registry>>> = Mutex::new(None);
fn registry() -> Option<Arc<Registry>> {
    REGISTRY.lock().ok().and_then(|r| r.clone())
}

/// The first clip bound to `class` in state `mode` (`name` or `_name`) of a state machine; a name shared
/// by several states selects the generic one (skillIndex < 0). None = no binding (UNRESOLVED).
pub fn clip_in(states: &Value, class: WeaponClass, mode: &str) -> Option<String> {
    let list = states["states"].as_array()?;
    let hits: Vec<&Value> = list.iter().filter(|s| s["name"] == mode || s["_name"] == mode).collect();
    let s = match hits.as_slice() {
        [s] => *s,
        _ => {
            let g: Vec<&&Value> = hits.iter().filter(|s| s["skillIndex"].as_i64().is_none_or(|i| i < 0)).collect();
            match g.as_slice() {
                [s] => **s,
                _ => return None,
            }
        }
    };
    s["animationBindings"][class.token()].as_array().filter(|c| !c.is_empty()).and_then(|c| c[0].as_str()).filter(|c| !c.is_empty()).map(String::from)
}

/// The seam (runcast and every clip user): the body clip of state `mode` ("Neutral", "Walk", "Run",
/// "Hit", "Cast", "State_Cast", "SKILL_INFERNO_LOOP", ...) for `class`, from the installed Sorceress state
/// machine registered at avatar load. Before that (or with no single binding) None; never an hth substitute.
pub fn clip_for(class: WeaponClass, mode: &str) -> Option<String> {
    clip_in(&registry()?.states, class, mode)
}

/// The state machine seen with `class`'s bindings in the `hth` slot (a state without a single binding for
/// the class has no `hth` entry), so the hth resolvers of map_avatar resolve the class's clips.
pub fn view_as_hth(states: &Value, class: WeaponClass) -> Value {
    let mut v = states.clone();
    if let Some(list) = v["states"].as_array_mut() {
        for s in list {
            let b = s["animationBindings"][class.token()].clone();
            if let Some(m) = s["animationBindings"].as_object_mut() {
                m.clear();
                if b.as_array().is_some_and(|c| !c.is_empty()) {
                    m.insert("hth".into(), b);
                }
            }
        }
    }
    v
}

/// Every clip a class switch can need (idle, run, the active skills' clips and sequence steps of every
/// class), filtered to the clips the installed bundle decodes. Registers the inputs for [`clip_for`] and
/// [`apply_class`]. Feature off: nothing (the actor keeps today's clip list). map_avatar hook.
pub fn preload_clips(source: &mut dyn AssetSource, states: &Value, timelines: &Value, skills: &[BTreeMap<String, String>]) -> Vec<String> {
    if !enabled() {
        println!("906 weaponcast OFF ({ENV}=0): the Sorceress keeps hth, no item drawn");
        return vec![];
    }
    let sor: Vec<BTreeMap<String, String>> = skills.iter().filter(|r| r.get("charclass").map(String::as_str) == Some("sor")).cloned().collect();
    let mut want = Vec::new();
    for class in WeaponClass::ALL {
        want.extend(class_clips(states, timelines, &sor, class));
    }
    // The shield equipment layer's clips (layer state bindings; SOURCE), for the layer on the pose.
    match source.read(SORCERESS_ENTITY).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice::<Value>(b.bytes()).map_err(|e| e.to_string())).and_then(|ent| ShieldLayer::from_source(&ent, states, timelines)) {
        Ok(l) => want.extend(l.clips.into_values()),
        Err(e) => println!("906 weaponcast shield layer source UNRESOLVED ({e}); no layer clip preloaded"),
    }
    want.sort();
    want.dedup();
    let bundle = match source.read(SORCERESS_ANIMATIONS) {
        Ok(b) => b,
        Err(e) => {
            println!("906 weaponcast WITHHELD (clip bundle {SORCERESS_ANIMATIONS}: {e}); the Sorceress keeps hth");
            return vec![];
        }
    };
    let (mut loaded, mut missing) = (Vec::new(), Vec::new());
    for c in want {
        match d2r_assets::gr2::Reader::new(bundle.bytes()).map_err(|e| e.to_string()).and_then(|mut r| d2r_animation::decode::read_animation(&mut r, &c).map_err(|e| e.to_string())) {
            Ok(a) if a.duration.is_finite() && a.duration > 0. => loaded.push(c),
            _ => missing.push(c),
        }
    }
    println!("906 weaponcast: {} weapon-class clips preloaded (8 classes: idle, run, skill clips, sequence steps){}", loaded.len(), if missing.is_empty() { String::new() } else { format!("; not in the bundle (UNRESOLVED for their class): {}", missing.join(", ")) });
    if let Ok(mut r) = REGISTRY.lock() {
        *r = Some(Arc::new(Registry { states: states.clone(), timelines: timelines.clone(), skills: sor, loaded: loaded.clone() }));
    }
    loaded
}

/// Clips of one class: Neutral, Run, Hit, the action modes, every active Sorceress skill clip and its
/// sequence steps.
fn class_clips(states: &Value, timelines: &Value, sor: &[BTreeMap<String, String>], class: WeaponClass) -> Vec<String> {
    let view = view_as_hth(states, class);
    // The action modes too: a skill of another class plays its mode's generic state.
    let generic = ["State_Neutral", "State_Run", "State_Hit", "State_Cast", "State_Attack1", "State_Attack2", "State_Throw", "State_Kick", "State_Skill1", "State_Skill2", "State_Skill3", "State_Skill4"];
    let mut out: Vec<String> = generic.iter().filter_map(|m| clip_in(states, class, m)).collect();
    for r in sor {
        if r.get("passive").is_some_and(|v| v.trim() == "1") {
            continue;
        }
        let (Some(id), mode) = (r.get("*Id").and_then(|v| v.trim().parse::<u32>().ok()), r.get("anim").cloned().unwrap_or_default()) else { continue };
        let Ok((_, clip)) = skill_clip(&view, id, &mode) else { continue };
        if mode == "SQ" && sorceress_sequences_on() {
            if let Ok(Some((steps, _))) = skill_sequence(&view, timelines, r, id, &clip) {
                out.extend(steps.into_iter().map(|s| s.clip));
            }
        }
        out.push(clip);
    }
    out
}

/// Switch the Sorceress to `class`: idle / run, every active skill's clip (state, fade state) and the
/// sequence steps (Inferno) of that class. Returns one line per skill whose clip is UNRESOLVED for it.
pub fn apply_class(avatars: &mut Avatars, class: WeaponClass) -> Result<Vec<String>> {
    let reg = registry().ok_or_else(|| bad("weaponcast inputs not registered (feature off or bundle missing)"))?;
    let has = |c: &str| reg.loaded.iter().any(|l| l == c);
    let idle = clip_in(&reg.states, class, "State_Neutral").filter(|c| has(c)).ok_or_else(|| bad(format!("{}: no loaded Neutral clip", class.token())))?;
    let run = clip_in(&reg.states, class, "State_Run").filter(|c| has(c)).ok_or_else(|| bad(format!("{}: no loaded Run clip", class.token())))?;
    let view = view_as_hth(&reg.states, class);
    let (skills, actor) = avatars.sorceress_mut();
    actor.set_locomotion_clips(&idle, &run)?;
    let mut notes = vec![];
    for e in skills.iter_mut().filter(|e| !e.passive) {
        let clip = match skill_clip(&view, e.id, &e.mode) {
            Ok(c) if has(&c.1) => c,
            Ok(c) => {
                notes.push(format!("{} ({}): {} not in the bundle, cast clip UNRESOLVED", e.name, e.id, c.1));
                e.clip = None;
                continue;
            }
            Err(err) => {
                notes.push(format!("{} ({}): {err}", e.name, e.id));
                e.clip = None;
                continue;
            }
        };
        e.fade_state = Some(skill_fade_state(&view, e.id, &clip.0));
        if e.sequence.is_some() {
            let row = reg.skills.iter().find(|r| r.get("*Id").and_then(|v| v.trim().parse::<u32>().ok()) == Some(e.id));
            match row.map(|r| skill_sequence(&view, &reg.timelines, r, e.id, &clip.1)) {
                Some(Ok(Some((steps, _)))) if steps.iter().all(|s| has(&s.clip)) => {
                    actor.define_sequence(&sequence_name(e.id), &steps)?;
                    e.sequence = Some(steps);
                }
                other => {
                    // The actor keeps the previous class's steps under the name: the cast plays the class's step 0 alone.
                    notes.push(format!("{} ({}): sequence of {} UNRESOLVED ({:?}): step 0 only", e.name, e.id, class.token(), other.map(|o| o.map(|s| s.map(|(st, _)| st.len())))));
                    e.sequence = None;
                }
            }
        }
        e.clip = Some(clip);
    }
    CLASS.store(class.index(), Ordering::Relaxed);
    Ok(notes)
}

/// One equipment set of the cycle: right-hand item code and shield code (installed codes).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Set {
    pub name: &'static str,
    pub right: Option<&'static str>,
    pub shield: Option<&'static str>,
}
/// The cycle (key G). Items are the wiki's Sorceress examples (Weapons/Sorceress equipment rendering, the
/// Sorceress page reel, the 173 reel): one-hand swing, one-hand + shield, orb, one-hand thrust, staff,
/// two-hand swing, two-hand thrust, polearm (stf), short bow and crossbow (articulated items, [`ItemRig`]).
pub const SETS: [Set; 14] = [
    Set { name: "none", right: None, shield: None },
    Set { name: "short_sword", right: Some("ssd"), shield: None },
    Set { name: "short_sword_buckler", right: Some("ssd"), shield: Some("buc") },
    Set { name: "wand_buckler", right: Some("wnd"), shield: Some("buc") },
    Set { name: "eagle_orb", right: Some("ob1"), shield: None },
    Set { name: "javelin", right: Some("jav"), shield: None },
    Set { name: "short_staff", right: Some("sst"), shield: None },
    Set { name: "two_handed_sword", right: Some("2hs"), shield: None },
    Set { name: "spear", right: Some("spr"), shield: None },
    Set { name: "scythe", right: Some("scy"), shield: None },
    Set { name: "short_bow", right: Some("sbw"), shield: None },
    Set { name: "crossbow", right: Some("mxb"), shield: None },
    // The 1h + shield cases the game allows for hth (shield only) and 1ht.
    Set { name: "buckler", right: None, shield: Some("buc") },
    Set { name: "javelin_buckler", right: Some("jav"), shield: Some("buc") },
];
/// A set by name or index.
pub fn set_index(s: &str) -> Option<usize> {
    let s = s.trim();
    s.parse::<usize>().ok().filter(|i| *i < SETS.len()).or_else(|| SETS.iter().position(|x| x.name.eq_ignore_ascii_case(s)))
}

/// An item resolved from the installed tables.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemRow {
    pub code: String,
    pub name: String,
    /// Weapon class (None for a shield).
    pub class: Option<WeaponClass>,
    /// composit.txt component: 5 RightHand, 6 LeftHand, 7 Shield (= DefaultAttachmentTransform slot).
    pub component: u32,
    pub socket: &'static str,
    /// items.json asset and the item unit definition.
    pub asset: String,
    pub unit: String,
}

/// Resolve `code` from weapons.txt / armor.txt rows and items.json.
pub fn item_row(weapons: &[BTreeMap<String, String>], armor: &[BTreeMap<String, String>], items: &Value, code: &str) -> std::result::Result<ItemRow, String> {
    let find = |rows: &[BTreeMap<String, String>]| rows.iter().find(|r| r.get("code").map(|c| c.trim()) == Some(code)).cloned();
    let (row, weapon) = match (find(weapons), find(armor)) {
        (Some(r), _) => (r, true),
        (None, Some(r)) => (r, false),
        _ => return Err(format!("item {code}: not in weapons.txt or armor.txt")),
    };
    let get = |k: &str| row.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
    let class = if weapon {
        let token = if get("2handed") == "1" { get("2handedwclass") } else { get("wclass") };
        Some(WeaponClass::from_token(&token).ok_or(format!("item {code}: weapon class '{token}' is not a Sorceress single-weapon class"))?)
    } else {
        None
    };
    let component: u32 = get("component").parse().map_err(|_| format!("item {code}: component '{}'", get("component")))?;
    let socket = match component {
        5 => "R_weapon_attach",
        6 => "L_weapon_attach",
        7 => "shield_attach",
        0 => "helmet", // The helm (composit slot 0) at the head socket bone (`equip::HEAD_SOCKET`)
        c => return Err(format!("item {code}: component {c} is not a hand or shield slot")),
    };
    let asset = items.as_array().into_iter().flatten().find_map(|e| e.get(code)).and_then(|v| v["asset"].as_str()).ok_or(format!("item {code}: no items.json asset"))?.to_string();
    let unit = format!("data/hd/items/{}/{asset}.json", if weapon { "weapon" } else { "armor" });
    Ok(ItemRow { code: code.into(), name: get("name"), class, component, socket, asset, unit })
}

/// The Sorceress shield equipment layer as the source declares it. Ported: the unit's
/// EquipmentAnimationLayersComponent (layer -> layer state), the layer state's class bindings and mode, and
/// every body clip's `ChangeEquipmentLayerWeight` events of that layer. UNRESOLVED (no native contract in the
/// evidence; not applied to the pose): the layer's weight while no event is active, how the blend times shape
/// the weight, how the additive clip is sampled (it holds two poses 0.033 s apart, frame 0 = `1hs_neutral`, only
/// the nine left-arm bones move) and where in the pose order it is added.
#[derive(Clone, Debug)]
pub struct ShieldLayer {
    pub layer: String,
    pub state: String,
    pub state_id: i64,
    pub mode_id: i64,
    pub use_blend_override: bool,
    /// Layer clip per weapon class token (state `animationBindings`).
    pub clips: BTreeMap<String, String>,
    /// Events per body clip.
    pub events: BTreeMap<String, Vec<LayerEvent>>,
}
impl ShieldLayer {
    pub fn from_source(entity: &Value, states: &Value, timelines: &Value) -> std::result::Result<Self, String> {
        let mut setups = vec![];
        for e in entity["entities"].as_array().into_iter().flatten() {
            for c in e["components"].as_array().into_iter().flatten() {
                if c["type"] == "EquipmentAnimationLayersComponent" {
                    setups.extend(c["equipmentLayers"].as_array().into_iter().flatten()
                        .filter(|layer| layer["layerName"] == "ShieldEquipLayer").cloned());
                }
            }
        }
        let [s] = setups.as_slice() else { return Err(format!("{} equipment layers (one expected)", setups.len())) };
        let layer = s["layerName"].as_str().ok_or("layerName")?.to_string();
        let state = s["animationStateName"].as_str().ok_or("animationStateName")?.to_string();
        let st = states["states"].as_array().into_iter().flatten().find(|x| x["_name"] == state.as_str()).ok_or(format!("layer state {state}"))?;
        let clips = st["animationBindings"].as_object().ok_or("layer bindings")?.iter().filter_map(|(k, v)| Some((k.clone(), v[0].as_str()?.to_string()))).collect();
        let mut events: BTreeMap<String, Vec<LayerEvent>> = BTreeMap::new();
        for (clip, t) in timelines["timelines"].as_object().ok_or("timelines")? {
            for e in t["animationEvents"].as_array().into_iter().flatten().filter(|e| e["type"] == "ChangeEquipmentLayerWeight") {
                let p = |n: &str| e["eventParams"].as_array().into_iter().flatten().find(|p| p["parameterName"] == n).map(|p| &p["value"]);
                if p("layerName").and_then(Value::as_str) != Some(layer.as_str()) {
                    continue;
                }
                let f = |n: &str| p(n).and_then(Value::as_f64).map(|v| v as f32).ok_or(format!("{clip}: event {n}"));
                let d = e["duration"].as_f64().ok_or(format!("{clip}: event duration"))? as f32;
                events.entry(clip.clone()).or_default().push(LayerEvent {
                    time: e["eventTimestamp"].as_f64().ok_or(format!("{clip}: event time"))? as f32,
                    duration: (d >= 0.).then_some(d),
                    weight: f("weight")?,
                    blend_in: f("blendInTime")?,
                    blend_out: f("blendOutTime")?,
                });
            }
        }
        Ok(Self { layer, state, state_id: st["stateId"].as_i64().unwrap_or(-1), mode_id: st["modeId"].as_i64().unwrap_or(-1), use_blend_override: s["useBlendOverride"].as_bool().unwrap_or(false), clips, events })
    }
    /// The event of `clip` active at clip time `t` (SOURCE interval [time, time + duration), duration -1 = to the
    /// clip end). None = no event: the layer weight is then UNRESOLVED.
    pub fn event_at(&self, clip: &str, t: f32) -> Option<&LayerEvent> {
        self.events.get(clip)?.iter().rev().find(|e| t >= e.time && e.duration.is_none_or(|d| t < e.time + d))
    }
}

/// Off switch of the shield equipment layer on the pose (`D2R_WEAPONCAST_LAYER=0`; ON by default).
pub const LAYER_ENV: &str = "D2R_WEAPONCAST_LAYER";
pub fn layer_enabled() -> bool {
    enabled() && std::env::var(LAYER_ENV).map_or(true, |v| v.trim() != "0")
}

/// The item's `EnableEquipmentAnimationLayerComponent`: (equipmentLayerName, defaultEnabledWeight) (SOURCE
/// fields). The town pair names `TWN_ShieldEquipLayer`, which the Sorceress has no setup for; it is not used
/// (the live read had weight 1.0 in town).
pub fn layer_enable(unit: &[u8]) -> std::result::Result<Option<(String, f32)>, String> {
    let def: Value = serde_json::from_slice(unit).map_err(|e| e.to_string())?;
    for e in def["entities"].as_array().into_iter().flatten() {
        if let Some(c) = e["components"].as_array().into_iter().flatten().find(|c| c["type"] == "EnableEquipmentAnimationLayerComponent") {
            let name = c["equipmentLayerName"].as_str().ok_or("equipmentLayerName")?.to_string();
            let w = c["defaultEnabledWeight"].as_f64().ok_or("defaultEnabledWeight")? as f32;
            return Ok(Some((name, w)));
        }
    }
    Ok(None)
}

/// DefaultAttachmentTransform slots of a unit definition as row-vector matrices (scale, then translation).
/// A nonzero rotation is refused (convention UNRESOLVED).
pub fn default_transforms(entity: &[u8]) -> std::result::Result<BTreeMap<u32, [f32; 16]>, String> {
    attach_transforms(entity, "DefaultAttachmentTransformComponent", "defaultTransforms", None)
}
/// OverrideAttachmentTransformComponent `playerClassTransforms` row of `class` of an item unit (row-vector matrix
/// as [`default_transforms`]). The Paladin buckler row includes a rotation as well as scale and translation.
pub fn override_transform(unit: &[u8], class: u32) -> std::result::Result<Option<[f32; 16]>, String> {
    Ok(attach_transforms(unit, "OverrideAttachmentTransformComponent", "playerClassTransforms", Some(class))?.remove(&class))
}
/// The Sorceress playerClass key (SOURCE: the item units' Sorceress rows; the original consumer control's class 1).
pub const SORCERESS_CLASS: u32 = 1;
/// Off switch of the item's player-class attachment override (`D2R_WEAPONCAST_OVERRIDE=0`: the slot default
/// for every item).
pub const OVERRIDE_ENV: &str = "D2R_WEAPONCAST_OVERRIDE";
pub fn override_enabled() -> bool {
    std::env::var(OVERRIDE_ENV).map_or(true, |v| v.trim() != "0")
}
/// The attachment local of a held item: the item unit's override row for the Sorceress class when it has one,
/// else the Sorceress slot default. The selected transform REPLACES the default (they are not multiplied): the
/// original attachment consumer slice, executed on the CPU with four controls (class override, default slot,
/// missing class, non-player), chooses the player-class override first.
pub fn attachment_local(defaults: &BTreeMap<u32, [f32; 16]>, unit: &[u8], slot: u32) -> std::result::Result<([f32; 16], &'static str), String> {
    attachment_for_class(defaults, unit, slot, SORCERESS_CLASS)
}

fn attachment_for_class(defaults: &BTreeMap<u32, [f32; 16]>, unit: &[u8], slot: u32, player_class: u32) -> std::result::Result<([f32; 16], &'static str), String> {
    if override_enabled() {
        if let Some(m) = override_transform(unit, player_class)? {
            return Ok((m, "class override"));
        }
    }
    Ok(defaults.get(&slot).map_or((d2r_animation::identity(), "socket"), |m| (*m, "slot default")))
}
fn attach_transforms(entity: &[u8], component: &str, field: &str, only: Option<u32>) -> std::result::Result<BTreeMap<u32, [f32; 16]>, String> {
    let def: Value = serde_json::from_slice(entity).map_err(|e| e.to_string())?;
    let mut out = BTreeMap::new();
    for e in def["entities"].as_array().into_iter().flatten() {
        for c in e["components"].as_array().into_iter().flatten().filter(|c| c["type"] == component) {
            for (k, t) in c[field].as_object().into_iter().flatten() {
                let slot: u32 = k.parse().map_err(|_| format!("attachment transform key {k}"))?;
                if only.is_some_and(|o| o != slot) {
                    continue;
                }
                let v = |f: &str, a: &str| t[f][a].as_f64().map(|x| x as f32).ok_or(format!("slot {k}: {f}.{a}"));
                let (rx, ry, rz) = (v("rotation", "x")?, v("rotation", "y")?, v("rotation", "z")?);
                let (sx, sy, sz) = (v("scale", "x")?, v("scale", "y")?, v("scale", "z")?);
                let (tx, ty, tz) = (v("translation", "x")?, v("translation", "y")?, v("translation", "z")?);
                let transform = Tf {
                    flags: 7, translation: [tx, ty, tz],
                    rotation: d2r_map::generation::variation_source::euler_orientation([rx, ry, rz]),
                    scale: [sx, 0., 0., 0., sy, 0., 0., 0., sz],
                };
                out.insert(slot, d2r_animation::compose(&transform).map_err(|e| e.to_string())?);
            }
        }
    }
    Ok(out)
}

/// A loaded held item: its models (one shared set, loaded once) and placement.
struct HeldItem {
    row: ItemRow,
    unit: Arc<[u8]>,
    rig_player: u32,
    other_rigs: BTreeMap<u32, Vec<ItemRig>>,
    socket: usize,
    has_draws: bool,
    local: [f32; 16],
    models: ModelInstances,
    paths: Vec<String>,
    /// Item unit ModelDefinitionComponent `shadowMask` per model path (SOURCE field).
    shadow_masks: BTreeMap<String, u32>,
    /// `IsDoubleSided` per (model path, mesh name, first index) (SOURCE material field).
    double_sided: BTreeMap<(String, String, u32), bool>,
    /// root0 (object rows) of this frame's staged item bank, for the shadow caster.
    roots: Vec<Vec<u8>>,
    casters: Vec<ItemCaster>,
    /// Articulated models (bow, crossbow), re-posed on the CPU each frame.
    rigs: Vec<ItemRig>,
    /// The unit's EnableEquipmentAnimationLayerComponent (layer name, defaultEnabledWeight), SOURCE.
    layer_enable: Option<(String, f32)>,
}

/// One drawn skinned mesh of an articulated item (bow, crossbow): its authored rows and bone streams.
struct RigMesh {
    name: String,
    raw: d2r_map::generation::model_import::RawBlock,
    prepared: Vec<d2r_map::generation::object_pose::PreparedSkinVertex>,
    weights: Vec<([u32; 4], [f32; 4])>,
    palette: Vec<u32>,
    vertex_scale: f32,
}

/// loadperf Report 70: rollback gate for fast held-item staging (cross-item shared bank per
/// tint/mode, pre-decoded zero-alloc flail skinning, pose-key skip on exact repeat, indexed VB writes).
/// `D2R_WEAPON_FAST_STAGE=0` restores the previous per-item path.
pub(crate) fn weapon_fast_stage_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_WEAPON_FAST_STAGE").map_or(true, |v| v.trim() != "0"))
}

/// loadperf Report 70: exact pose + GPU bind key for skipping redundant articulated-item re-skinning
/// and `queue.write_buffer` uploads when clip, time, fade, and bound VB identity are unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ItemPoseKey {
    pub clip: String,
    pub t_bits: u32,
    pub from: Option<(String, u32, u32)>,
    pub bind_state: (u64, u64),
}

impl ItemPoseKey {
    pub(crate) fn new(clip: &str, t: f32, from: Option<&(String, f32, f32)>, bind_state: (u64, u64)) -> Self {
        Self {
            clip: clip.to_owned(),
            t_bits: t.to_bits(),
            from: from.map(|(fc, ft, fw)| (fc.clone(), ft.to_bits(), fw.to_bits())),
            bind_state,
        }
    }
}

/// loadperf Report 70: cross-item shared `Frame` key so held items sharing the exact same
/// tint CB2 bytes and ethereal visibility mode share one 43 KiB donor bank in `Held::ring`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WeaponSharedKey<'a> {
    pub tint: Option<&'a [u8]>,
    pub mode: Option<u8>,
}

/// An articulated held item (SOURCE): its skeleton, its skinned meshes, its Sorceress item state machine
/// (the unit's `PlayerAttachedItemAnimationStateMachineComponent` row of playerClass 1) and the item clips
/// it binds, read by name from `combined.animations` in the clip files' directory (the AUTHORED path rule of
/// `object_pose::bundle_path`; the `.animation` files are not in the installed storage).
pub struct ItemRig {
    pub model: String,
    pub state_machine: String,
    skeleton: Arc<d2r_assets::skeleton::Skeleton>,
    meshes: Arc<[RigMesh]>,
    /// Item clip and its state's loopCount per item stateId (SOURCE `animationBindings[class][0]`).
    pub by_state: BTreeMap<i64, (String, i64)>,
    state_names: BTreeMap<String, i64>,
    mirrored_steps: mirrored_blades::Steps,
    clips: BTreeMap<String, d2r_animation::Animation>,
    /// Body clip -> item clip of the last frame (one console line per new pair).
    logged: std::collections::BTreeSet<(String, String)>,
    /// The item state machine's own `crossfadeSeconds` per (from, to) stateId (SOURCE).
    pub transitions: BTreeMap<(i64, i64), f32>,
    /// Body state, item clip, item time and loop flag drawn last frame (None after a weapon switch).
    last: Option<(i64, String, f32, bool)>,
    /// The running item crossfade.
    fade: Option<ItemFade>,
    /// loadperf Report 70: reusable skinning scratch buffers + last uploaded pose key + cached VB indices.
    last_pose_key: Option<ItemPoseKey>,
    resolved_meshes: Option<(u64, usize, Vec<crate::map_actor::MeshSlot>)>,
    skins_scratch: Vec<[f32; 16]>,
    posed_scratch: Vec<([f32; 3], [f32; 3], [f32; 3])>,
    rows_scratch: Vec<Vec<u8>>,
}
/// A running item clip crossfade: the outgoing item clip keeps its own clock (a looping clip loops, a
/// one-shot holds its end), as the body's actorblend fade.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemFade {
    pub clip: String,
    pub t: f32,
    pub loops: bool,
    pub elapsed: f32,
    pub seconds: f32,
}
/// Off switch of the item clip crossfade (`D2R_WEAPONCAST_ITEMFADE=0`: the item clip cuts).
pub const ITEMFADE_ENV: &str = "D2R_WEAPONCAST_ITEMFADE";
/// The crossfade the original transition getter returns for a (from, to) pair missing from a graph's
/// table (a read-only constant; SOURCE, not live-verified).
pub const ITEM_DEFAULT_CROSSFADE: f32 = 0.2;
pub fn itemfade_enabled() -> bool {
    std::env::var(ITEMFADE_ENV).map_or(true, |v| v != "0")
}

/// Off switch of the player get-hit (`D2R_PLAYER_GETHIT=0`: no get-hit clip).
pub const GETHIT_ENV: &str = "D2R_PLAYER_GETHIT";
/// The body state of the get-hit (installed Sorceress state machine: `State_Hit`, `_name` Hit, stateId 4,
/// modeId 4, loopCount 1; SOURCE).
pub const GETHIT_STATE: &str = "State_Hit";
pub fn gethit_enabled() -> bool {
    std::env::var(GETHIT_ENV).map_or(true, |v| v.trim() != "0")
}
/// One blow that reached the character. The current source is monster's `PlayerAttacked`
/// (an attack clip at its hit frame with the character in reach). The agreed replacement is
/// the Seam A hit event from path.
#[derive(Clone, Debug, PartialEq)]
pub struct Blow {
    pub attacker: u64,
    pub monstats: String,
    pub melee: bool,
}
/// The get-hit answer to one blow: `<class>_gethit` (the class's `State_Hit` binding) played as an action of
/// the Sorceress with state Hit (body crossfade by the installed table; item clips follow by their own state).
/// Ok = (clip, duration s). HOST POLICY (the game's gates are not ported, UNRESOLVED):
/// - every blow counts as a hit that triggers hit recovery: no damage exists yet, so the original damage gate
///   (classic reference: damage against max life) cannot apply;
/// - a playing action (stand cast, run + cast, a get-hit) is not interrupted: the blow is skipped;
/// - the clip plays at its original duration: no faster-hit-recovery frame table, no frame count.
/// While it plays the host holds movement and casts (`Avatars::busy`), as for a cast.
pub fn gethit(avatars: &mut Avatars, blow: &Blow) -> std::result::Result<(String, f32), String> {
    let _ = blow;
    if avatars.active() != AvatarId::Sorceress || avatars.active_actor().set().entity != SORCERESS_ENTITY {
        return Err("the active avatar is not the Sorceress (not this lane)".into());
    }
    if let Some(c) = avatars.actor(AvatarId::Sorceress).action() {
        return Err(format!("HOST POLICY: action {c} plays and is not interrupted"));
    }
    let class = weapon_class();
    let clip = clip_for(class, GETHIT_STATE).ok_or_else(|| format!("no {GETHIT_STATE} clip for class {} (UNRESOLVED)", class.token()))?;
    let actor = avatars.sorceress_mut().1;
    let d = actor.play_action_as(&clip, Some(GETHIT_STATE)).map_err(|e| format!("{clip} not loaded ({e:?})"))?;
    Ok((clip, d))
}
/// The blows in a batch of unit events (every `PlayerAttacked`, melee or not).
pub fn blows_of(events: &[crate::map_units::UnitEvent]) -> Vec<Blow> {
    events
        .iter()
        .filter_map(|e| match &e.kind {
            crate::map_units::UnitEventKind::PlayerAttacked { attacker, melee, .. } => Some(Blow { attacker: *attacker, monstats: e.monstats.clone(), melee: *melee }),
            _ => None,
        })
        .collect()
}

/// Detect whether `raw` `Position.w` (`exp2(13 * w)`) already encodes
/// `vertex_scale` so `skin_rows` does not double-multiply vertex positions before skinning.
fn raw_skin_scale(
    raw: &d2r_map::generation::model_import::RawBlock,
    vertices: &[d2r_assets::model::Vertex],
    vertex_scale: f32,
) -> f32 {
    if (vertex_scale - 1.0).abs() < 1e-5 {
        return 1.0;
    }
    let Some(po) = raw.fields.iter().find(|f| f.name == "Position" && f.kind == 17 && f.array == 4).map(|f| f.offset as usize) else {
        return vertex_scale;
    };
    let stride = raw.stride as usize;
    let snorm16 = |b: &[u8], i: usize| (i16::from_le_bytes([b[i * 2], b[i * 2 + 1]]) as f32 / 32767.0).max(-1.0);
    let (mut err_one, mut err_scaled) = (0.0f32, 0.0f32);
    for (i, v) in vertices.iter().enumerate().take(16) {
        if (i + 1) * stride > raw.bytes.len() {
            break;
        }
        let row = &raw.bytes[i * stride..(i + 1) * stride];
        let p = &row[po..po + 8];
        let k = (13.0 * snorm16(p, 3)).exp2();
        for c in 0..3 {
            let dec = snorm16(p, c) * k;
            err_one = err_one.max((dec - v.position[c]).abs());
            err_scaled = err_scaled.max((dec * vertex_scale - v.position[c]).abs());
        }
    }
    if err_one < err_scaled { 1.0 } else { vertex_scale }
}

impl ItemRig {
    /// Read the rig of the item unit `unit` (bytes of `unit_path`) for weapon class `class`. None when no model
    /// of the unit holds a skinned mesh (a rigid item).
    pub fn load(src: &mut dyn AssetSource, unit_path: &str, unit: &[u8], model: &str, class: WeaponClass, slot: u32) -> std::result::Result<Option<Self>, String> {
        Self::load_for_player(src, unit_path, unit, model, class, slot, SORCERESS_CLASS)
    }
    pub(crate) fn load_for_player(src: &mut dyn AssetSource, unit_path: &str, unit: &[u8], model: &str, class: WeaponClass, slot: u32, player_class: u32) -> std::result::Result<Option<Self>, String> { // Pub(crate) for skinned items of the other player path
        fn e<E: std::fmt::Display>(x: E) -> String {
            x.to_string()
        }
        let model_bytes = src.read(model).map_err(e)?;
        let m = d2r_assets::model::read_model(&mut d2r_assets::gr2::Reader::new(model_bytes.bytes()).map_err(e)?).map_err(e)?;
        if !m.meshes.iter().any(|x| x.skinned) {
            return Ok(None);
        }
        let state_machine = Self::player_state_machine(unit_path, unit, slot, player_class)?;
        Self::load_state_machine(src, unit, model, class, &state_machine, &m).map(Some)
    }

    fn player_state_machine(unit_path: &str, unit: &[u8], slot: u32, player_class: u32) -> std::result::Result<String, String> {
        let root: Value = serde_json::from_slice(unit).map_err(|x| x.to_string())?;
        let class_rows: Vec<&Value> = root["entities"].as_array().into_iter().flatten().flat_map(|x| x["components"].as_array().into_iter().flatten()).flat_map(|c| c["stateMachineTable"].as_array().into_iter().flatten()).filter(|r| r["playerClass"] == player_class).collect();
        // The row of (playerClass, attachLocation = the composit slot, attachLocationParam 0).
        // The native player table match keys these three fields; the Barbarian flail has a right-hand (5) and a left-hand (6) row, the Warlock rows
        // at location 13 carry params 1..4.
        let rows: Vec<&&Value> = class_rows.iter().filter(|r| r["attachLocation"].as_u64() == Some(slot as u64) && r["attachLocationParam"].as_u64().unwrap_or(0) == 0).collect();
        let [row] = rows.as_slice() else {
            return Err(match class_rows.as_slice() {
                [one] => format!("{unit_path}: item state machine attachLocation {} != weapons.txt component {slot}", one["attachLocation"]),
                all => format!("{unit_path}: {} item state machines for playerClass {player_class} at attachLocation {slot} ({} rows of the class)", rows.len(), all.len()),
            });
        };
        let state_machine = row["stateMachineFilename"].as_str().ok_or("stateMachineFilename")?;
        Ok(state_machine.to_owned())
    }

    /// An attachment's own state machine, assigned by its owner's UnitAttachmentComponent.
    pub fn load_attached(src: &mut dyn AssetSource, unit: &[u8], model: &str, class: WeaponClass, state_machine: &str) -> std::result::Result<Self, String> {
        let asset = src.read(model).map_err(|e| e.to_string())?;
        let mut reader = d2r_assets::gr2::Reader::new(asset.bytes()).map_err(|e| e.to_string())?;
        let meshes = d2r_assets::model::read_model(&mut reader).map_err(|e| e.to_string())?;
        Self::load_state_machine(src, unit, model, class, state_machine, &meshes)
    }

    fn load_state_machine(src: &mut dyn AssetSource, unit: &[u8], model: &str, class: WeaponClass, state_machine: &str, m: &d2r_assets::model::Model) -> std::result::Result<Self, String> {
        fn e<E: std::fmt::Display>(x: E) -> String {
            x.to_string()
        }
        let def = d2r_assets::actor::read_actor_definition(unit, "").map_err(e)?;
        let sk = d2r_assets::skeleton::read_skeleton(&mut d2r_assets::gr2::Reader::new(src.read(&def.skeleton).map_err(e)?.bytes()).map_err(e)?).map_err(e)?;
        let mut meshes = vec![];
        for x in m.meshes.iter().filter(|x| x.skinned && x.render_layer & def.models.iter().map(|c| c.visible_layers).fold(0, |a, b| a | b) != 0) {
            let raw = d2r_map::generation::object_pose::raw_block(&x.raw_vertices)?;
            // In D2R's `.model` streams (e.g. `flail_lod0.model`,
            // `VertexScale = 3.5572104`), `Position.w` ALREADY stores the exponent `exp2(13 * w) == VertexScale`,
            // so `snorm16(p, 0..3) * exp2(13 * snorm16(p, 3))` is ALREADY in model units (`v.position`).
            // Passing `x.vertex_scale` again into `skin_rows` double-multiplied the bind positions before skinning,
            // detaching the flail chain ~2 units below the handle tip! Detect whether `raw`'s exponent already
            // yields `v.position`; if so, use `1.0` so `skin_rows` does not double-scale.
            let skin_scale = raw_skin_scale(&raw, &x.vertices, x.vertex_scale);
            let prepared = d2r_map::generation::object_pose::prepare_skin_vertices(&raw, skin_scale)?;
            meshes.push(RigMesh {
                name: x.name.clone(),
                raw,
                prepared,
                weights: x.vertices.iter().map(|v| (v.joints, v.weights)).collect(),
                palette: d2r_assets::actor::bone_palette(x, &sk).map_err(e)?,
                vertex_scale: skin_scale,
            });
        }
        Self::from_graph(src, model, Arc::new(sk), meshes.into(), class, state_machine)
    }

    fn from_graph(src: &mut dyn AssetSource, model: &str, skeleton: Arc<d2r_assets::skeleton::Skeleton>, meshes: Arc<[RigMesh]>, class: WeaponClass, state_machine: &str) -> std::result::Result<Self, String> {
        let mut bundles = BTreeMap::new();
        let sm: Value = serde_json::from_slice(src.read(state_machine).map_err(|e| e.to_string())?.bytes()).map_err(|x| format!("{state_machine}: {x}"))?;
        let mut by_state = BTreeMap::new();
        let mut state_names = BTreeMap::new();
        let mut clips = BTreeMap::new();
        let mut transitions = BTreeMap::new();
        for group in sm["transitions"].as_array().into_iter().flatten() {
            let Some(from) = group["from"].as_i64() else { continue };
            for t in group["settings"].as_array().into_iter().flatten() {
                if let (Some(to), Some(x)) = (t["to"].as_i64(), t["crossfadeSeconds"].as_f64()) {
                    transitions.insert((from, to), x as f32);
                }
            }
        }
        for st in sm["states"].as_array().into_iter().flatten() {
            let Some(clip) = st["animationBindings"][class.token()][0].as_str() else { continue };
            let Some(id) = st["stateId"].as_i64() else { continue };
            if !clips.contains_key(clip) {
                let Some(file) = sm["animations"].as_array().into_iter().flatten().find(|a| a["name"] == clip).and_then(|a| a["filename"].as_str()) else {
                    continue;
                };
                let bundle = d2r_map::generation::object_pose::bundle_path(file);
                if !bundles.contains_key(&bundle) {
                    let Ok(b) = src.read(&bundle) else { continue };
                    bundles.insert(bundle.clone(), b);
                }
                let bytes = &bundles[&bundle];
                let mut reader = d2r_assets::gr2::Reader::new(bytes.bytes()).map_err(|e| e.to_string())?;
                // A state can give an animation a local alias while its archive keeps the source filename.
                let file_clip = file.rsplit('/').next().and_then(|name| name.strip_suffix(".animation"));
                let source_clip = if let Some(name) = file_clip.filter(|&name| name != clip)
                    && !d2r_animation::decode::animation_names(&mut reader).map_err(|e| e.to_string())?
                        .iter().any(|name| name == clip)
                {
                    name
                } else {
                    clip
                };
                // `flail_amazon_state_machine.json` references `1hs_skill2_flail` which
                // is absent from `amazon/animation/weapon/combined.animations`. Skip individual missing clips instead
                // of withholding the entire weapon rig!
                let Ok(a) = d2r_animation::decode::read_animation(&mut reader, source_clip) else {
                    eprintln!("906 weaponcast {state_machine}: clip {source_clip} absent from {bundle}, skipping state {id}");
                    continue;
                };
                clips.insert(clip.to_string(), a);
            }
            if let Some(name) = st["_name"].as_str() { state_names.insert(name.to_owned(), id); }
            by_state.insert(id, (clip.to_string(), st["loopCount"].as_i64().unwrap_or(0)));
        }
        if by_state.is_empty() {
            return Err(format!("{state_machine}: no {} item clip", class.token()));
        }
        Ok(Self {
            model: model.to_string(),
            state_machine: state_machine.to_owned(),
            skeleton,
            meshes,
            by_state,
            state_names,
            mirrored_steps: mirrored_blades::Steps::read(&sm, class),
            clips,
            logged: Default::default(),
            transitions,
            last: None,
            fade: None,
            last_pose_key: None,
            resolved_meshes: None,
            skins_scratch: Vec::new(),
            posed_scratch: Vec::new(),
            rows_scratch: Vec::new(),
        })
    }
    /// Item clip and item time for the body's playing clip `body_clip` at `t` (class `class`). The item state
    /// is the one with the body state's stateId (SOURCE: one item state per body state). Several body states
    /// binding the same clip with different item clips take the lowest stateId (listed). Item time = the body
    /// clip clock (HYPOTHESIS), looped by the item clip duration for loopCount 0, else held at its end.
    pub fn item_clip(&self, body_states: &Value, class: WeaponClass, body_clip: &str, t: f32) -> Option<(String, f32, bool)> {
        // Mirror-only graphs reuse low item IDs for their skill states and require an explicit body state.
        if self.mirrored_steps.attachment {
            return None;
        }
        let ids: Vec<i64> = body_states["states"].as_array()?.iter().filter(|s| s["animationBindings"][class.token()][0] == body_clip).filter_map(|s| s["stateId"].as_i64()).collect();
        let hits: Vec<&(String, i64)> = ids.iter().filter_map(|i| self.by_state.get(i)).collect();
        let (clip, loops) = hits.first()?;
        let ambiguous = hits.iter().any(|(c, _)| c != clip);
        self.sample_item_clip(clip, *loops, t).map(|(name, time)| (name, time, ambiguous))
    }

    fn sample_item_clip(&self, clip: &str, loops: i64, t: f32) -> Option<(String, f32)> {
        let d = self.clips.get(clip)?.duration.max(1e-6);
        let ti = if loops == 0 { t.rem_euclid(d) } else { t.clamp(0., d) };
        Some((clip.to_owned(), ti))
    }
    // Hero and item graphs may number the same state differently (Amazon Strafe).
    pub(crate) fn active_item_clip(&self, states: &Value, class: WeaponClass, state: Option<i64>, clip: &str, t: f32) -> Option<(String, f32, bool, Option<i64>)> { // Pub(crate) for skinned items of the other player path
        let body = state.and_then(|id| states["states"].as_array()?.iter().find(|s| {
            s["stateId"] == id && (s["skillIndex"] == mirrored_blades::SKILL || s["animationBindings"][class.token()][0] == clip)
        }));
        let item_state = match body {
            Some(s) if s["skillIndex"] == mirrored_blades::SKILL => {
                // A missing binding cannot fall through to a coincidentally numbered item state.
                Some(self.mirrored_steps.resolve(s, class, clip)?)
            }
            _ if self.mirrored_steps.attachment => return None,
            _ => body.and_then(|s| self.state_names.get(s["_name"].as_str()?)),
        };
        if let Some(id) = item_state {
            let (name, loops) = self.by_state.get(id)?;
            let (name, time) = self.sample_item_clip(name, *loops, t)?;
            return Some((name, time, false, Some(*id)));
        }
        self.item_clip(states, class, clip, t).map(|(name, time, ambiguous)| (name, time, ambiguous, state))
    }
    /// The item clock of `clip` one step `dt` later on the outgoing side of a fade (loop or hold at the end).
    fn fade_time(&self, clip: &str, t: f32, loops: bool, dt: f32) -> f32 {
        let d = self.clips.get(clip).map_or(0., |a| a.duration);
        if d <= 0. {
            0.
        } else if loops {
            (t + dt).rem_euclid(d)
        } else {
            (t + dt).min((d - 1e-4).max(0.))
        }
    }
    /// Forget the last drawn item state (weapon switch: the new item's state machine has no previous
    /// state, so its first frame cuts: HYPOTHESIS).
    pub fn reset_fade(&mut self) {
        self.last = None;
        self.fade = None;
        self.last_pose_key = None;
    }
    /// One frame of the item crossfade. `body_state` is the body state drawn now, (`clip`, `t`, `loops`)
    /// the item clip it selects. A running fade advances by `dt` and ends at its seconds. When the body state
    /// changes from the last frame's, a fade starts with the ITEM state machine's `crossfadeSeconds` of that
    /// (from, to) pair (values SOURCE; the item's own table: SOURCE by a static read: the
    /// owner's state request recurses into each child controller, which switches on its own graph); a pair missing
    /// from the table fades over the getter's default `ITEM_DEFAULT_CROSSFADE` (static read), 0 s is a cut.
    /// A fade still running is replaced (as the body's). Returns the outgoing (clip, t, weight)
    /// to blend from, with the body's weight curve `fade_weight` (AUTHORED, approved for the body).
    pub fn step_fade(&mut self, body_state: Option<i64>, clip: &str, t: f32, loops: bool, dt: f32, enabled: bool) -> Option<(String, f32, f32)> {
        let dt = dt.max(0.);
        let mut fade = self.fade.take().and_then(|f| {
            let elapsed = f.elapsed + dt;
            (elapsed < f.seconds).then(|| ItemFade { t: self.fade_time(&f.clip, f.t, f.loops, dt), elapsed, ..f })
        });
        if let (Some((ls, lc, lt, ll)), Some(s)) = (self.last.as_ref(), body_state) {
            if *ls != s {
                fade = Some(self.transitions.get(&(*ls, s)).copied().unwrap_or(ITEM_DEFAULT_CROSSFADE)).filter(|x| *x > 0.).map(|seconds| ItemFade { clip: lc.clone(), t: self.fade_time(lc, *lt, *ll, dt), loops: *ll, elapsed: 0., seconds });
            }
        }
        if !enabled {
            fade = None;
        }
        self.last = body_state.map(|s| (s, clip.to_string(), t, loops));
        self.fade = fade;
        self.fade.as_ref().map(|f| (f.clip.clone(), f.t, crate::map_actor::fade_weight(f.elapsed / f.seconds))).filter(|(_, _, w)| *w > 0.)
    }
    /// The running item fade (tests, console).
    pub fn fade_now(&self) -> Option<&ItemFade> {
        self.fade.as_ref()
    }
    /// Loop flag of the item clip `clip` (its state's loopCount 0 = loops).
    pub fn clip_loops(&self, clip: &str) -> bool {
        self.by_state.values().find(|(c, _)| c == clip).map_or(true, |(_, l)| *l == 0)
    }
    /// Item pose of `clip` at `t`, blended from the outgoing (clip, t, weight) of a fade: per bone the body's
    /// `blend_transform` toward the incoming pose by 1 - weight, as the body's crossfade.
    pub fn pose(&self, clip: &str, t: f32, from: Option<&(String, f32, f32)>) -> std::result::Result<d2r_animation::Pose, String> {
        let a = self.clips.get(clip).ok_or(format!("item clip {clip} not loaded"))?;
        let Some((fc, ft, w_out)) = from else {
            return d2r_animation::pose_original(&self.skeleton, a, t).map_err(|x| x.to_string());
        };
        let fa = self.clips.get(fc).ok_or(format!("item clip {fc} not loaded"))?;
        let b = sample_local_transforms(&self.skeleton, a, t)?;
        let o = sample_local_transforms(&self.skeleton, fa, ft.clamp(0., fa.duration))?;
        let local = o.iter().zip(&b).map(|(x, y)| d2r_animation::compose(&crate::map_actor::blend_transform(x, y, 1. - w_out))).collect::<std::result::Result<Vec<_>, _>>().map_err(|x| x.to_string())?;
        let parents: Vec<i32> = self.skeleton.bones.iter().map(|b| b.parent).collect();
        let inverse: Vec<d2r_animation::Matrix> = self.skeleton.bones.iter().map(|b| b.inverse).collect();
        d2r_animation::build_pose(&parents, &inverse, &local).map_err(|x| x.to_string())
    }
    /// raw20 rows of every drawn skinned mesh posed by `clip` at `t` (original sampler; palette = inverse world
    /// bind x posed world, the original 4-weight linear blend, `object_pose::skin_rows`).
    pub fn rows(&self, clip: &str, t: f32) -> std::result::Result<Vec<(String, Vec<u8>)>, String> {
        self.rows_of(&self.pose(clip, t, None)?)
    }
    /// `snorm16(p, 0..3) * exp2(13 * snorm16(p, 3))` in GR2 raw vertices ALREADY encodes `vertex_scale`
    /// (`map_actor.rs:1004-1008`). Passing `m.vertex_scale` to `object_pose::skin_rows` multiplied positions
    /// by `vertex_scale` a second time before skinning and divided afterwards, shrinking bone translations by
    /// `1 / vertex_scale` and detaching articulated parts (e.g. flail chain/ball offset ~1.0 unit from the handle tip
    /// on `vertex_scale = 3.5572`). `D2R_ITEM_SKIN_SCALE_FIX=0` restores legacy `m.vertex_scale`.
    pub(crate) fn item_skin_scale_fix_on() -> bool {
        std::env::var("D2R_ITEM_SKIN_SCALE_FIX").map_or(true, |v| v.trim() != "0")
    }
    /// raw20 rows of every drawn skinned mesh for `pose`.
    pub fn rows_of(&self, pose: &d2r_animation::Pose) -> std::result::Result<Vec<(String, Vec<u8>)>, String> {
        let scale_fix = Self::item_skin_scale_fix_on();
        let mut out = vec![];
        for m in self.meshes.iter() {
            let skins: Vec<[f32; 16]> = m.palette.iter().map(|&j| pose.skin[j as usize]).collect();
            let scale = if scale_fix { 1.0 } else { m.vertex_scale };
            let r = d2r_map::generation::object_pose::skin_rows(&m.raw, &m.weights, &skins, scale).map_err(|x| format!("{}: {x}", m.name))?;
            out.push((m.name.clone(), r.bytes));
        }
        Ok(out)
    }
    /// loadperf Report 70: pose, zero-alloc skin over pre-decoded bind vertices, and write bound
    /// vertex buffers by cached mesh index; skips work completely when `(clip, t, from, bind_state)`
    /// matches the previous upload.
    pub(crate) fn pose_and_write_fast(
        &mut self,
        queue: &wgpu::Queue,
        models: &ModelInstances,
        clip: &str,
        t: f32,
        from: Option<&(String, f32, f32)>,
    ) -> Result<usize> {
        let need_resolve = self.resolved_meshes.as_ref().is_none_or(|(inst, _, _)| *inst != models.instance_id);
        if need_resolve {
            let names: Vec<&str> = self.meshes.iter().map(|m| m.name.as_str()).collect();
            let (model_idx, mesh_indices) = models.resolve_vertex_indices(&self.model, &names)?;
            self.resolved_meshes = Some((models.instance_id, model_idx, mesh_indices));
            self.last_pose_key = None;
        }
        let (_, model_idx, ref mesh_indices) = *self.resolved_meshes.as_ref().unwrap();
        let Some(bind_state) = models.bind_state(model_idx) else {
            self.last_pose_key = None;
            return Ok(0);
        };
        let pose_key = ItemPoseKey::new(clip, t, from, bind_state);
        if self.last_pose_key.as_ref() == Some(&pose_key) {
            return Ok(mesh_indices.len());
        }
        let pose = self.pose(clip, t, from).map_err(bad)?;
        if self.rows_scratch.len() < self.meshes.len() {
            self.rows_scratch.resize_with(self.meshes.len(), Vec::new);
        }
        for (i, m) in self.meshes.iter().enumerate() {
            self.skins_scratch.clear();
            self.skins_scratch.extend(m.palette.iter().map(|&j| pose.skin[j as usize]));
            d2r_map::generation::object_pose::skin_prepared_into(
                &m.prepared,
                &m.weights,
                &self.skins_scratch,
                m.vertex_scale,
                &mut self.posed_scratch,
                &mut self.rows_scratch[i],
            )
            .map_err(|x| bad(format!("{}: {x}", m.name)))?;
        }
        let n = models.write_vertices_indexed(queue, model_idx, mesh_indices, &self.rows_scratch[..self.meshes.len()])?;
        if n > 0 {
            self.last_pose_key = Some(pose_key);
        }
        Ok(n)
    }
    /// The load-time pose (first item state's clip at 0) for `ModelInstances::load_layers`.
    pub(crate) fn posed(&self, model_index: &[(String, usize)]) -> std::result::Result<crate::map_actor::Posed, String> { // Pub(crate) for skinned items of the other player path
        let (clip, _) = self.by_state.values().next().ok_or("no item clip")?;
        let rows = self.rows(clip, 0.)?;
        let mut out = crate::map_actor::Posed::new();
        for (name, r) in rows {
            let (_, i) = model_index.iter().find(|(n, _)| *n == name).ok_or(format!("{name}: mesh index"))?;
            out.insert((self.model.clone(), *i), r);
        }
        Ok(out)
    }
}

/// The item's own slice-0 caster object rows (one 1536-byte root0) and its static bind groups
/// (one per shadow view slot), over the item's shared vertex / index buffers.
struct ItemCaster {
    roots0: wgpu::Buffer,
    groups: [wgpu::BindGroup; 3],
    last_root0: Vec<u8>,
}

/// Shadow masks of the default hero-held model views.
pub fn item_shadow_masks(unit: &[u8]) -> std::result::Result<BTreeMap<String, u32>, String> {
    item_shadow_masks_for(unit, &crate::map_cows::item_models(unit)?)
}

/// Preserve component order and key each mask to the same physical asset used
/// by the draw. A different item, missing component or extra path is invalid.
pub(crate) fn item_shadow_masks_for(unit: &[u8], paths: &[String]) -> std::result::Result<BTreeMap<String, u32>, String> {
    let def: Value = serde_json::from_slice(unit).map_err(|e| e.to_string())?;
    let mut paths = paths.iter();
    let mut out = BTreeMap::new();
    for e in def["entities"].as_array().into_iter().flatten() {
        for c in e["components"].as_array().into_iter().flatten() {
            if c["type"] == "ModelDefinitionComponent" {
                let f = c["filename"].as_str().ok_or("model filename")?;
                let m = c["shadowMask"].as_u64().ok_or(format!("{f}: no shadowMask"))?;
                let path = paths.next().ok_or_else(|| format!("{f}: missing model view"))?;
                if path != f && !crate::map_cows::item_view_stem(path).is_some_and(|stem| Some(stem) == f.strip_suffix(".model")) {
                    return Err(format!("{f}: unexpected model view {path}"));
                }
                out.insert(path.clone(), m as u32);
            }
        }
    }
    if paths.next().is_some() {
        return Err("more model paths than item components".into());
    }
    Ok(out)
}

/// The held equipment of the viewer's Sorceress: set cycle, item models (each loaded once on first use and
/// kept), own bank ring.
pub struct Held {
    /// Dt of the last tick (the item crossfade clock in `stage`).
    last_dt: f32,
    /// Last logged item fade (code, from clip, to clip).
    fade_logged: Option<(String, String, String)>,
    /// Cursor of monster's unit events (the get-hit source) and the get-hit counts (receipt).
    unit_cursor: u64,
    pub gethits: u64,
    pub gethit_skipped: u64,
    root: std::path::PathBuf,
    weapons: Vec<BTreeMap<String, String>>,
    armor: Vec<BTreeMap<String, String>>,
    items: Value,
    defaults: BTreeMap<u32, [f32; 16]>,
    loaded: BTreeMap<String, std::result::Result<HeldItem, String>>,
    hero: hero_equipment::ActiveHero,
    /// The applied set and the set waiting for the cast to end.
    current: usize,
    pending: Option<usize>,
    script: Vec<(f64, usize)>,
    clock: f64,
    ring: Option<BankRing>,
    frame: u64,
    /// Items staged this frame (only these are recorded).
    staged: Vec<String>,
    notes: Vec<String>,
    pub drawn_last_frame: usize,
    pub not_drawn: u64,
    /// Item shadow draws recorded last frame.
    pub shadow_last_frame: usize,
    /// Items whose first shadow frame (or the reason for none) was printed.
    shadow_logged: std::collections::BTreeSet<String>,
    /// The Sorceress body layer setup (built at the first set switch; Err = UNRESOLVED, one line).
    shield_layer: Option<std::result::Result<(ShieldLayer, Arc<BTreeMap<String, Vec<LayerEvent>>>), String>>,
    /// Last printed layer (target, rate) bits: one line per weight change of the drawn layer.
    layer_logged: Option<(u32, u32)>,
    /// The connected hero's worn right-hand weapon and shield (set index [`WORN_SET`]).
    hands: (Option<String>, Option<String>),
    /// The worn helm (drawn with the worn set; `set_helm`).
    helm: Option<String>,
    /// The held items' and helm's colours (`set_colours`).
    tint: equip_held::HeldTint,
    /// loadperf Report 83: persistent scratch buffers reused across frames in `stage`.
    sb_scratch: Vec<u8>,
    base_tail_scratch: Vec<u8>,
    base_bank_scratch: Vec<u8>,
    shared_frames: Vec<(Option<Vec<u8>>, Option<u8>, crate::shared_bank::Frame)>,
    placements_scratch: Vec<[f32; 16]>,
    worlds_scratch: Vec<(usize, [f32; 16])>,
}

/// The set index of the worn hands ([`Held::set_hands`]), after the cycle's sets.
pub const WORN_SET: usize = SETS.len();

impl Held {
    /// Tables and the start set (`D2R_WEAPONCAST_SET`, default `none`); None with the feature off or an
    /// unreadable table (one line).
    pub fn load_env(root: &std::path::Path) -> Option<Self> {
        if !enabled() {
            return None;
        }
        match Self::load(root) {
            Ok(h) => {
                println!("906 weaponcast: {}", h.receipt());
                Some(h)
            }
            Err(e) => {
                println!("906 weaponcast WITHHELD ({e}); the Sorceress keeps hth, no item drawn");
                None
            }
        }
    }
    pub fn load(root: &std::path::Path) -> Result<Self> {
        let mut src = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted"))?;
        let weapons = excel_rows(&mut src, WEAPONS_TXT)?;
        let armor = excel_rows(&mut src, ARMOR_TXT)?;
        let items: Value = serde_json::from_slice(src.read(ITEMS_JSON)?.bytes()).map_err(bad)?;
        let defaults = default_transforms(src.read(SORCERESS_ENTITY)?.bytes()).map_err(bad)?;
        let start = match std::env::var(SET_ENV) {
            Ok(v) => set_index(&v).ok_or_else(|| bad(format!("{SET_ENV}={v}: not a set name or index")))?,
            Err(_) => 0,
        };
        let script = std::env::var(SCRIPT_ENV).map(|l| l.split(',').filter_map(|i| i.split_once(':')).filter_map(|(t, s)| Some((t.trim().parse::<f64>().ok()?, set_index(s)?))).collect()).unwrap_or_default();
        let hero = hero_equipment::ActiveHero::new(&mut src);
        Ok(Self { hero, root: root.to_path_buf(), weapons, armor, items, defaults, loaded: BTreeMap::new(), current: 0, pending: (start != 0).then_some(start), script, clock: 0., ring: None, frame: 0, staged: vec![], notes: vec![], drawn_last_frame: 0, not_drawn: 0, shadow_last_frame: 0, shadow_logged: Default::default(), shield_layer: None, layer_logged: None, last_dt: 0., fade_logged: None, unit_cursor: 0, gethits: 0, gethit_skipped: 0, hands: (None, None), helm: None, tint: Default::default(), sb_scratch: Vec::new(), base_tail_scratch: Vec::new(), base_bank_scratch: Vec::new(), shared_frames: Vec::new(), placements_scratch: Vec::new(), worlds_scratch: Vec::new() })
    }
    /// The set `i` as (name, right-hand code, shield code): a cycle set, or the worn hands.
    pub fn set_at(&self, i: usize) -> (String, Option<String>, Option<String>) {
        match SETS.get(i) {
            Some(s) => (s.name.to_string(), s.right.map(str::to_string), s.shield.map(str::to_string)),
            None => ("worn".to_string(), self.hands.0.clone(), self.hands.1.clone()),
        }
    }
    /// The connected hero's worn right-hand weapon and shield (items.txt codes) replace the drawn set
    /// once no cast plays (as a key G switch); true when this requested a switch.
    pub fn set_hands(&mut self, right: Option<String>, shield: Option<String>) -> bool {
        let hands = (right, shield);
        let target = self.pending.unwrap_or(self.current);
        if target == WORN_SET && self.hands == hands {
            return false;
        }
        println!("906 weaponcast worn hands requested: right {:?} shield {:?} (equip)", hands.0, hands.1);
        self.hands = hands;
        self.pending = Some(WORN_SET);
        true
    }
    /// The worn helm drawn on the avatar (None: bare head). It changes no clip, so it applies at once;
    /// the caller swaps the head layers (the dressed body set) in the same frame.
    pub fn set_helm(&mut self, code: Option<String>) -> bool {
        if self.helm == code {
            return false;
        }
        println!("906 weaponcast worn helm: {code:?} (equip)");
        self.helm = code;
        // equip round 4: load the helm item here (the set switch loads only the hands); a load error prints WITHHELD.
        if let Some(c) = self.helm.clone() {
            let _ = self.item(&c);
        }
        true
    }
    /// Key G: the next set (applied when no cast plays).
    pub fn cycle(&mut self) {
        if self.hero.entity != SORCERESS_ENTITY && self.hero.is_player() { return; }
        let next = (self.pending.unwrap_or(self.current) + 1) % SETS.len();
        self.pending = Some(next);
        println!("906 weaponcast key G: set {} {} requested", next, SETS[next].name);
    }
    fn item(&mut self, code: &str) -> std::result::Result<&HeldItem, String> {
        if !self.loaded.contains_key(code) {
            let t0 = std::time::Instant::now();
            let r = self.load_item(code);
            match &r {
                Ok(i) => println!("906 weaponcast item {code} {} ({}): {} -> {:?} at {} slot {} in {:.0} ms", i.row.name, i.row.class.map_or("shield", |c| c.token()), i.row.unit, i.paths, i.row.socket, i.row.component, t0.elapsed().as_secs_f64() * 1e3),
                Err(e) => println!("906 weaponcast item {code} WITHHELD ({e})"),
            }
            self.loaded.insert(code.to_string(), r);
        }
        self.restore_manual_item(code)?;
        self.loaded[code].as_ref().map_err(|e| e.clone())
    }
    fn load_item(&self, code: &str) -> std::result::Result<HeldItem, String> {
        self.load_item_for(code, SORCERESS_CLASS, &self.defaults)
    }

    fn load_item_for(&self, code: &str, player_class: u32, defaults: &BTreeMap<u32, [f32; 16]>) -> std::result::Result<HeldItem, String> {
        let row = item_row(&self.weapons, &self.armor, &self.items, code)?;
        let mut src = d2r_assets::source::ExtractedFolder::new(self.root.join(".local/extracted")).map_err(|e| e.to_string())?;
        let unit = src.read(&row.unit).map_err(|e| format!("{}: {e}", row.unit))?;
        let (local, placement) = attachment_for_class(defaults, unit.bytes(), row.component, player_class)?;
        println!("906 weaponcast item {code} placement: {placement} (scale {:.3} {:.3} {:.3}, translation {:.3} {:.3} {:.3})", local[0], local[5], local[10], local[12], local[13], local[14]);
        let paths = crate::map_cows::item_models(unit.bytes())?;
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        let mut rigs = vec![];
        let mut posed = crate::map_actor::Posed::new();
        let mut layers = vec![];
        for p in &paths {
            let Some(class) = row.class else { break };
            if let Some(rig) = ItemRig::load_for_player(&mut src, &row.unit, unit.bytes(), p, class, row.component, player_class)? {
                let asset = src.read(p).map_err(|e| format!("{p}: {e}"))?;
                let model = d2r_assets::model::read_model(&mut d2r_assets::gr2::Reader::new(asset.bytes()).map_err(|e| format!("{p}: {e}"))?).map_err(|e| format!("{p}: {e}"))?;
                let index: Vec<(String, usize)> = model.meshes.iter().enumerate().map(|(i, m)| (m.name.clone(), i)).collect();
                posed.extend(rig.posed(&index)?);
                let def = d2r_assets::actor::read_actor_definition(unit.bytes(), "").map_err(|e| e.to_string())?;
                layers.push((p.clone(), def.models.iter().map(|c| c.visible_layers).fold(0, |a, b| a | b)));
                rigs.push(rig);
            }
        }
        let lref: Vec<(&str, u32)> = layers.iter().map(|(p, m)| (p.as_str(), *m)).collect();
        let cloth: &[&str] = if row.component == 0 { &refs } else { &[] }; // The skinned helm mesh at its bind pose
        let models = ModelInstances::load_layers_with_worn_masks(&mut src, &refs, cloth, &posed, &lref, self.pending.unwrap_or(self.current) == WORN_SET).map_err(|e| format!("{}: {e:?}", row.unit))?;
        let shadow_masks = item_shadow_masks_for(unit.bytes(), &paths)?;
        let layer_enable = layer_enable(unit.bytes())?;
        let mut double_sided = BTreeMap::new();
        for p in &paths {
            let asset = src.read(p).map_err(|e| format!("{p}: {e}"))?;
            let model = d2r_assets::model::read_model(&mut d2r_assets::gr2::Reader::new(asset.bytes()).map_err(|e| format!("{p}: {e}"))?).map_err(|e| format!("{p}: {e}"))?;
            for m in &model.meshes {
                for g in &m.groups {
                    let d = crate::map_actor_shadow::material_double_sided(asset.bytes(), &m.name, None, g.material).map_err(|e| format!("{p} {}: {e:?}", m.name))?;
                    double_sided.insert((p.clone(), m.name.clone(), g.first_index), d);
                }
            }
        }
        Ok(HeldItem { row, unit: unit.shared_bytes(), rig_player: player_class, other_rigs: BTreeMap::new(), socket: usize::MAX, has_draws: false, local, models, paths, shadow_masks, double_sided, roots: vec![], casters: vec![], rigs, layer_enable })
    }
    /// Per tick before the avatar's `set_player`: the scripted switches, then the pending set once no cast
    /// plays (Sorceress only; the switch is kept while Diablo is driven).
    pub fn tick(&mut self, avatars: &mut Avatars, dt: f32) {
        if let Some(l) = avatars.actor(AvatarId::Sorceress).equipment_layer.as_ref() {
            let k = (l.target.to_bits(), l.rate.to_bits());
            if self.layer_logged != Some(k) {
                println!("906 weaponcast layer at play {:.3} s: weight {:.3} -> target {} at {} /s (clip {}, layer t {:.4})", self.clock, l.current, l.target, l.rate, l.clip, l.t);
                self.layer_logged = Some(k);
            }
        }
        self.last_dt = dt.max(0.);
        if gethit_enabled() {
            let blows = blows_of(&crate::map_units::take_unit_events(&mut self.unit_cursor));
            self.on_blows(avatars, &blows);
        }
        let t1 = self.clock + dt.max(0.) as f64;
        for (t, s) in self.script.clone() {
            if t > self.clock && t <= t1 {
                println!("906 weaponcast script {t} s: set {s} {}", SETS[s].name);
                self.pending = Some(s);
            }
        }
        self.clock = t1;
        self.sync_hero(avatars);
        if avatars.active_actor().set().entity != SORCERESS_ENTITY {
            return;
        }
        let Some(next) = self.pending else { return };
        if avatars.active() != AvatarId::Sorceress || avatars.busy() {
            return;
        }
        let (set_name, right, shield) = self.set_at(next); // A cycle set or the worn hands
        let mut class = WeaponClass::Hth;
        let mut why = vec![];
        let mut enable = None;
        // The set stays pending while its items load: the worn set's hands load with their colour masks
        // (`load_item_for` reads the pending set).
        for code in [right.as_deref(), shield.as_deref()].into_iter().flatten() {
            match self.item(code) {
                Ok(i) => {
                    class = i.row.class.unwrap_or(class);
                    enable = enable.or_else(|| i.layer_enable.clone());
                }
                Err(e) => why.push(format!("{code}: {e}")),
            }
        }
        self.pending = None;
        match apply_class(avatars, class) {
            Ok(notes) => {
                self.current = next;
                for rig in self.loaded.values_mut().filter_map(|i| i.as_mut().ok()).flat_map(|i| i.rigs.iter_mut()) {
                    rig.reset_fade();
                }
                self.apply_layer_of_set(avatars, class, enable);
                for n in crate::equip::avatar_family(avatars.sorceress_mut().1, class.token()) {
                    println!("906 weaponcast set {next} {set_name}: {n}"); // Walk / run / neutral of the class
                }
                let (idle, run) = avatars.actor(AvatarId::Sorceress).clips();
                println!("906 weaponcast set {next} {}: class {} idle {idle} run {run}; Fire Bolt clip {}{}{}", set_name, class.token(), avatars.skills(AvatarId::Sorceress).iter().find(|s| s.id == 36).and_then(|s| s.clip.as_ref()).map_or("UNRESOLVED", |c| c.1.as_str()), if notes.is_empty() { String::new() } else { format!("; UNRESOLVED: {}", notes.join("; ")) }, if why.is_empty() { String::new() } else { format!("; items WITHHELD: {}", why.join("; ")) });
                self.notes = notes;
            }
            Err(e) => println!("906 weaponcast set {next} {set_name} WITHHELD ({e}); set {} stays", self.current),
        }
    }
    /// The get-hit answer to this tick's blows (one console line each; [`gethit`]).
    pub fn on_blows(&mut self, avatars: &mut Avatars, blows: &[Blow]) {
        for b in blows {
            match gethit(avatars, b) {
                Ok((clip, d)) => {
                    self.gethits += 1;
                    println!("906 weaponcast get-hit at play {:.3} s: {} {} blow (unit {}) -> {clip} ({d:.4} s, state {GETHIT_STATE}; HOST POLICY: every blow, no damage gate, no hit recovery frames)", self.clock, b.monstats, if b.melee { "melee" } else { "ranged" }, b.attacker);
                }
                Err(e) => {
                    self.gethit_skipped += 1;
                    println!("906 weaponcast get-hit at play {:.3} s: {} blow (unit {}) skipped: {e}", self.clock, b.monstats, b.attacker);
                }
            }
        }
    }
    /// The equipment layer of the applied set on the Sorceress actor: an item with an
    /// EnableEquipmentAnimationLayerComponent naming the body's layer adds it at its defaultEnabledWeight (an
    /// existing layer keeps its clock and gets current = target = the weight; SOURCE apply); no such item =
    /// no layer. `D2R_WEAPONCAST_LAYER=0`: never a layer.
    fn apply_layer_of_set(&mut self, avatars: &mut Avatars, class: WeaponClass, enable: Option<(String, f32)>) {
        let actor = avatars.sorceress_mut().1;
        let Some((name, weight)) = enable.filter(|_| layer_enabled()) else {
            actor.equipment_layer = None;
            return;
        };
        if self.shield_layer.is_none() {
            let r = (|| -> std::result::Result<_, String> {
                let reg = registry().ok_or("weaponcast inputs not registered")?;
                let mut src = d2r_assets::source::ExtractedFolder::new(self.root.join(".local/extracted")).map_err(|e| e.to_string())?;
                let ent: Value = serde_json::from_slice(src.read(SORCERESS_ENTITY).map_err(|e| e.to_string())?.bytes()).map_err(|e| e.to_string())?;
                let l = ShieldLayer::from_source(&ent, &reg.states, &reg.timelines)?;
                let ev = Arc::new(l.events.clone());
                Ok((l, ev))
            })();
            if let Err(e) = &r {
                println!("906 weaponcast shield layer UNRESOLVED ({e}); not applied");
            }
            self.shield_layer = Some(r);
        }
        let Some(Ok((l, ev))) = &self.shield_layer else {
            actor.equipment_layer = None;
            return;
        };
        if name != l.layer {
            println!("906 weaponcast item layer {name}: not the Sorceress layer {}; no layer", l.layer);
            actor.equipment_layer = None;
            return;
        }
        let Some(clip) = l.clips.get(class.token()) else {
            println!("906 weaponcast shield layer: no {} binding for class {} (UNRESOLVED); no layer", l.state, class.token());
            actor.equipment_layer = None;
            return;
        };
        let duration = match actor.set().duration(clip) {
            Ok(d) => d,
            Err(e) => {
                println!("906 weaponcast shield layer clip {clip} not loaded ({e:?}); no layer");
                actor.equipment_layer = None;
                return;
            }
        };
        let t = actor.equipment_layer.as_ref().map_or(0., |x| x.t);
        let mut layer = EquipmentLayer::new(clip, duration, weight, ev.clone());
        layer.t = t;
        println!("906 weaponcast shield layer {} -> {} clip {clip} ({duration:.4} s) weight {weight} (item defaultEnabledWeight); {} body clips with events", l.layer, l.state, l.events.len());
        actor.equipment_layer = Some(layer);
    }
    /// HUD row (key G marked).
    pub fn hud_line(&self) -> String {
        if !self.hero.entity.is_empty() && self.hero.entity != SORCERESS_ENTITY && self.hero.is_player() {
            let names: Vec<_> = self.hero.mounts.keys().filter_map(|code| self.loaded.get(code)?.as_ref().ok())
                .map(|item| item.row.name.as_str()).collect();
            return if names.is_empty() { "EQUIPMENT none".to_owned() } else { format!("EQUIPMENT {}", names.join(" + ")) };
        }
        let s = self.set_at(self.current).0;
        let pending = self.pending.map_or(String::new(), |p| format!("  NEXT {} (after the cast)", self.set_at(p).0.replace('_', " ")));
        format!("WEAPON {{G}} {} {}/{}  CLASS {}{pending}", s.replace('_', " "), self.current, SETS.len(), weapon_class().token())
    }
    #[cfg(test)]
    pub(crate) fn holy_shield_render_test(&self) -> Option<([f32; 3], [f32; 4])> {
        let pose = self.hero.holy_shield.pose()?;
        assert_eq!(self.hero.visible_mounts().collect::<Vec<_>>(), ["ssd"]);
        Some(pose)
    }
    #[cfg(test)]
    pub(crate) fn presented_codes_test(&self) -> Vec<&str> {
        self.hero.visible_mounts().collect()
    }
    pub fn holy_shield_frame(&mut self, avatars: &Avatars, stream: &mut crate::map_particles::ParticleStreamer) {
        let actor = avatars.active_actor();
        let eligible = avatars.active() == AvatarId::Sorceress
            && actor.set().entity == crate::classfx::holy_shield::visual::ENTITY
            && self.hero.matches(&actor.set().entity) && self.hero.mounts.contains_key("buc");
        self.hero.holy_shield.update(eligible.then_some(actor), stream, &self.root);
    }

    pub fn holy_shield_core(&mut self, stream: &mut crate::map_particles::ParticleStreamer, view: &[f32;16], now: f64) {
        self.hero.holy_shield.core_pose(stream, &self.root, view, now);
    }
    #[cfg(test)]
    pub(crate) fn holy_shield_core_world(&self) -> Option<[f32;16]> { self.hero.holy_shield.core_world }

    /// Stage the held items of this frame at the Sorceress pose (call after the player's stage, before the
    /// host's flush; own ring). Nothing while Diablo is driven or with set `none`.
    #[allow(clippy::too_many_arguments)]
    pub fn stage(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pipeline: &StandardPipeline, bank: &dyn Fn(&[u8]) -> Result<Vec<u8>>, windows: &BTreeMap<String, StandardWindow>, terrain: &TerrainWindows, avatars: &Avatars, ethereal: Option<(&crate::equip::ethereal::Ethereal, u32)>) {
        self.drawn_last_frame = 0;
        self.staged.clear();
        let actor = avatars.active_actor();
        let manual = actor.set().entity == SORCERESS_ENTITY;
        self.hero.drawn = false;
        if avatars.active() != AvatarId::Sorceress || self.hero.entity != actor.set().entity || (!manual && !self.hero.matches(&actor.set().entity)) {
            self.hero.publish(false);
            return;
        }
        let zero_alloc = crate::map_actor::equip_actor::actor_tint_weapon_fast_on();
        let mut codes_buf: [&str; 3] = [""; 3];
        let mut codes_owned: Vec<&str> = Vec::new();
        let (_set_right_owned, _set_shield_owned, _helm_owned);
        let codes: &[&str] = if manual && zero_alloc {
            let (right, shield) = match SETS.get(self.current) {
                Some(s) => (s.right, s.shield),
                None => (self.hands.0.as_deref(), self.hands.1.as_deref()),
            };
            let helm = self.helm.as_deref();
            let mut n = 0usize;
            for c in [right, shield, helm].into_iter().flatten() {
                codes_buf[n] = c;
                n += 1;
            }
            &codes_buf[..n]
        } else if manual {
            let (_, right, shield) = self.set_at(self.current);
            let helm = self.helm.clone();
            _set_right_owned = right;
            _set_shield_owned = shield;
            _helm_owned = helm;
            codes_owned.extend([_set_right_owned.as_deref(), _set_shield_owned.as_deref(), _helm_owned.as_deref()].into_iter().flatten());
            &codes_owned
        } else {
            codes_owned.extend(self.hero.visible_mounts());
            &codes_owned
        };
        if codes.is_empty() {
            self.hero.drawn = !manual && self.hero.prepared;
            return;
        }
        let fade = ethereal.filter(|(rows, _)| manual && self.current == WORN_SET && rows.is_ready())
            .map(|(rows, id)| (rows, rows.avatar_modes(id)));
        if self.ring.is_none() {
            match BankRing::new(device, RING_FRAMES, RING_WINDOWS) {
                Ok(r) => self.ring = Some(r),
                Err(e) => {
                    if self.not_drawn == 0 {
                        println!("906 weaponcast items: own bank ring not created ({e:?}); not drawn");
                    }
                    self.not_drawn += 1;
                    return;
                }
            }
        }
        let Some(mut ring) = self.ring.take() else { return };
        self.frame += 1;
        ring.begin_frame(self.frame);
        let r = (|| -> Result<(String, bool)> {
            let key = actor.pose_key_now()?;
            let computed_pose;
            let pose = match actor.cached_pose(&key) {
                Some(p) => p,
                None => {
                    computed_pose = actor.set().pose_matrices_key(&key)?;
                    &computed_pose
                }
            };
            let world = actor_world(actor.set().root_rotation, actor.yaw(), actor.at())?;
            // Share one donor `env.bank_unit` base across all held items (`fla`/`uit`/`uap`)
            // on the same donor terrain window per frame, avoiding redundant 43 KiB setter passes (`D2R_HELD_BANK_SHARE=0` off).
            static HELD_BANK_SHARE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            let share_bank = *HELD_BANK_SHARE.get_or_init(|| {
                std::env::var("D2R_HELD_BANK_SHARE").map_or(true, |v| v.trim() != "0")
            });
            let weapon_fast = weapon_fast_stage_on();
            let mut sb_scratch_local = if zero_alloc { std::mem::take(&mut self.sb_scratch) } else { Vec::new() };
            let mut shared_frames_local = if zero_alloc {
                let mut sf = std::mem::take(&mut self.shared_frames);
                for (_, _, f) in &mut sf {
                    f.clear_keep_cap();
                }
                sf
            } else {
                Vec::new()
            };
            let mut placements_local = if zero_alloc { std::mem::take(&mut self.placements_scratch) } else { Vec::new() };
            let mut worlds_local = if zero_alloc { std::mem::take(&mut self.worlds_scratch) } else { Vec::new() };
            let base_tail_local = if zero_alloc { std::mem::take(&mut self.base_tail_scratch) } else { Vec::new() };
            let base_bank_local = if zero_alloc { std::mem::take(&mut self.base_bank_scratch) } else { Vec::new() };
            let base_cache = std::cell::RefCell::new((false, base_tail_local, base_bank_local));
            let res = (|| -> Result<(String, bool)> {
            for code in codes {
                let Some(Ok(item)) = self.loaded.get_mut(*code) else { continue };
                let manual_mount;
                let mounts = if manual {
                    if item.socket == usize::MAX {
                        item.socket = actor.set().bone_index(item.row.socket).ok_or_else(|| bad(format!("missing socket {}", item.row.socket)))?;
                    }
                    manual_mount = [hero_equipment::Mount { socket: item.socket, local: item.local }];
                    &manual_mount[..]
                } else {
                    self.hero.mounts[*code].as_slice()
                };
                placements_local.clear();
                for mount in mounts {
                    let socket = pose.world.get(mount.socket).ok_or_else(|| bad("socket bone of the pose"))?;
                    placements_local.push(d2r_animation::multiply(&d2r_animation::multiply(&mount.local, socket), &world));
                }
                worlds_local.clear();
                for w in &placements_local {
                    for m in 0..item.paths.len() {
                        worlds_local.push((m, *w));
                    }
                }
                let fade = fade.as_ref().and_then(|(rows, modes)| Some((*rows, *modes.get(*code)?)));
                let binding = self.tint.for_item(code, item, device, pipeline, fade);
                if weapon_fast {
                    let key = WeaponSharedKey { tint: binding.tint, mode: binding.mode };
                    let frame_idx = match shared_frames_local
                        .iter()
                        .position(|(t, m, _)| t.as_deref() == key.tint && *m == key.mode)
                    {
                        Some(i) => i,
                        None => {
                            shared_frames_local.push((
                                key.tint.map(|s| s.to_vec()),
                                key.mode,
                                crate::shared_bank::Frame::default(),
                            ));
                            shared_frames_local.len() - 1
                        }
                    };
                    let keep = |b: &[u8]| -> Result<Vec<u8>> {
                        let mut r = if share_bank && b.len() >= crate::shared_bank::ROOT {
                            let tail = &b[crate::shared_bank::ROOT..];
                            let cached = {
                                let guard = base_cache.borrow();
                                if guard.0 && guard.1.as_slice() == tail {
                                    let w: [f32; 16] = std::array::from_fn(|i| {
                                        f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap())
                                    });
                                    let mut r0 = [0u8; crate::shared_bank::ROOT];
                                    if crate::shared_bank::unit_root0_into(b, &w, &guard.2, &mut r0).is_ok() {
                                        Some(crate::shared_bank::full(&guard.2, &r0))
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                }
                            };
                            match cached {
                                Some(reused) => reused,
                                None => {
                                    let computed = bank(b)?;
                                    let mut guard = base_cache.borrow_mut();
                                    guard.0 = true;
                                    guard.1.clear();
                                    guard.1.extend_from_slice(tail);
                                    guard.2.clear();
                                    guard.2.extend_from_slice(&computed);
                                    computed
                                }
                            }
                        } else {
                            bank(b)?
                        };
                        equip_held::write_bank(&mut r, binding.tint, binding.mode)?;
                        Ok(r)
                    };
                    let paths_len = item.paths.len();
                    item.models.stage_terrain_with_shared(
                        device,
                        queue,
                        binding.pipeline,
                        &mut ring,
                        &keep,
                        windows,
                        terrain,
                        &worlds_local,
                        1,
                        &mut shared_frames_local[frame_idx].2,
                        &mut sb_scratch_local,
                        false,
                        Some((&mut item.roots, paths_len)),
                    )?;
                } else {
                    let roots = std::cell::RefCell::new(Vec::new());
                    let keep = |b: &[u8]| -> Result<Vec<u8>> {
                        let mut r = if share_bank && b.len() >= crate::shared_bank::ROOT {
                            let tail = &b[crate::shared_bank::ROOT..];
                            let cached = {
                                let guard = base_cache.borrow();
                                if guard.0 && guard.1.as_slice() == tail {
                                    let w: [f32; 16] = std::array::from_fn(|i| {
                                        f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap())
                                    });
                                    crate::shared_bank::unit_root0(b, &w, &guard.2)
                                        .ok()
                                        .map(|r0| crate::shared_bank::full(&guard.2, &r0))
                                } else {
                                    None
                                }
                            };
                            match cached {
                                Some(reused) => reused,
                                None => {
                                    let computed = bank(b)?;
                                    let mut guard = base_cache.borrow_mut();
                                    guard.0 = true;
                                    guard.1.clear();
                                    guard.1.extend_from_slice(tail);
                                    guard.2.clear();
                                    guard.2.extend_from_slice(&computed);
                                    computed
                                }
                            }
                        } else {
                            bank(b)?
                        };
                        equip_held::write_bank(&mut r, binding.tint, binding.mode)?;
                        let mut roots = roots.borrow_mut();
                        if roots.is_empty() {
                            roots.push(r[..1536].to_vec());
                            for other in placements_local.iter().skip(1) {
                                roots.push(crate::shared_bank::unit_root0(b, other, &r)?);
                            }
                        }
                        Ok(r)
                    };
                    item.models.stage_terrain(device, queue, binding.pipeline, &mut ring, &keep, windows, terrain, &worlds_local)?;
                    item.roots = roots.into_inner();
                }
                if item.models.drawn_last_frame != worlds_local.len() { continue; }
                if !item.has_draws {
                    item.has_draws = item.models.caster_draws().iter().any(|draw| draw.5 > 0);
                    if !item.has_draws { continue; }
                }
                // Articulated item: the item state of the body state, posed on the CPU, written into its bound
                // buffers (drawn and shadowed from them).
                if !item.rigs.is_empty() {
                    let reg = if manual { registry() } else { None };
                    let states = reg.as_ref().map(|r| &r.states).or_else(|| self.hero.states()).ok_or_else(|| bad("missing equipped body state machine"))?;
                    let class = item.row.class.unwrap_or(WeaponClass::Hth);
                    let body_state = actor.state_now();
                    let (dt, fade_on) = (self.last_dt, itemfade_enabled());
                    for rig in &mut item.rigs {
                        let Some((clip, t, ambiguous, item_state)) = rig.active_item_clip(states, class, body_state, &key.clip, key.t) else {
                            if rig.logged.insert((key.clip.clone(), String::new())) {
                                println!("906 weaponcast item {code}: body clip {} has no item state; item pose held", key.clip);
                            }
                            if !manual { return Err(bad(format!("item {code} lacks an item clip for {}", key.clip))); }
                            continue;
                        };
                        let loops = rig.clip_loops(&clip);
                        let from = rig.step_fade(item_state, &clip, t, loops, dt, fade_on);
                        if let (Some((fc, _, _)), Some(f)) = (from.as_ref(), rig.fade_now()) {
                            let k = (code.to_string(), fc.clone(), clip.clone());
                            if self.fade_logged.as_ref() != Some(&k) {
                                println!("906 weaponcast item {code}: crossfade {fc} -> {clip} over {:.3} s (item state machine crossfadeSeconds of the body's state change, SOURCE value; item table: static read; {ITEMFADE_ENV}=0 off)", f.seconds);
                                self.fade_logged = Some(k);
                            }
                        }
                        let n = if weapon_fast {
                            rig.pose_and_write_fast(queue, &item.models, &clip, t, from.as_ref())?
                        } else {
                            let rows = rig.pose(&clip, t, from.as_ref()).and_then(|p| rig.rows_of(&p)).map_err(bad)?;
                            let refs: Vec<(&str, &[u8])> = rows.iter().map(|(n, r)| (n.as_str(), r.as_slice())).collect();
                            item.models.write_model_vertices(queue, &rig.model, &refs)?
                        };
                        if !manual && n == 0 { return Err(bad(format!("item {code} clip {clip} wrote no bound meshes"))); }
                        if rig.logged.insert((key.clip.clone(), clip.clone())) {
                            println!("906 weaponcast item {code}: body {} -> item {clip} at {t:.3} s ({n} skinned meshes re-posed; item graph {}; item clock = body clip clock HYPOTHESIS{})", key.clip, rig.state_machine, if ambiguous { "; body states binding this clip select different item clips: lowest stateId taken" } else { "" });
                        }
                    }
                }
                self.drawn_last_frame += item.models.drawn_last_frame;
                self.staged.push(code.to_string());
            }
            Ok((key.clip, key.run_cast_layer.is_some()))
            })();
            if zero_alloc {
                self.sb_scratch = sb_scratch_local;
                self.shared_frames = shared_frames_local;
                self.placements_scratch = placements_local;
                self.worlds_scratch = worlds_local;
                let (_, bt, bb) = base_cache.into_inner();
                self.base_tail_scratch = bt;
                self.base_bank_scratch = bb;
            }
            res
        })();
        self.hero.drawn = !manual && r.is_ok() && self.staged.len() == codes.len();
        if self.hero.drawn {
            if let Some((core, world)) = self.hero.holy_shield.core_models()
                && let Err(e) = core.stage_terrain(device, queue, pipeline, &mut ring, bank, windows, terrain, &[(0, world)]) {
                self.hero.holy_shield.core_world = None;
                println!("906 Holy Shield Standard core stage WITHHELD ({e})");
            }
            if let Ok((clip, moving_cast)) = &r {
                self.hero.note_pose(clip, *moving_cast, self.drawn_last_frame);
            }
        } else if !manual {
            self.staged.clear();
            self.drawn_last_frame = 0;
            self.hero.publish(false);
        }
        if let Err(e) = r {
            if self.not_drawn < 4 {
                println!("906 weaponcast items not drawn this frame ({e:?})");
            }
            self.not_drawn += 1;
        }
        if !(zero_alloc && self.drawn_last_frame == 0 && !self.hero.drawn) {
            ring.flush(queue);
        }
        self.ring = Some(ring);
    }
    /// Draw the staged items in the Standard props pass (after the player's record).
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        for code in &self.staged {
            if self.tint.is_ethereal(code) {
                continue; // the shared ethereal pass records this weighted binding
            }
            if let Some(Ok(i)) = self.loaded.get(code) {
                i.models.record(pass);
            }
        }
        if self.hero.drawn {
            self.hero.holy_shield.record_core(pass);
            self.hero.publish(true);
        }
    }
    /// Slice-0 shadow draws of the staged items, inside the host's open slice-0 caster pass (after the
    /// player's `record_shadow`; `pipe.write_view` of `slot` done). Original rigid caster programs
    /// (`CasterPipeline`: vs_models_shadows_v perm0 + ps_models_shadows_p), the item's own root0 = the
    /// object rows of its staged bank, the item's shared buffers. Gate: the item unit's shadowMask
    /// ([`crate::map_shadows::casts_into_slice`]); cull NONE for `IsDoubleSided`, FRONT for a mirrored
    /// world. The cull-back caster pipeline is bound again afterwards. Returns the draws recorded.
    /// `D2R_WEAPONCAST_SHADOW=0` records none.
    pub fn record_shadow(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass<'_>, pipe: &crate::map_shadows::CasterPipeline, slot: u32) -> usize {
        let fast_post = crate::map_smaa::post_fast_on();
        let shadow_off = if fast_post {
            static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            *OFF.get_or_init(|| std::env::var("D2R_WEAPONCAST_SHADOW").is_ok_and(|v| v == "0"))
        } else {
            std::env::var("D2R_WEAPONCAST_SHADOW").is_ok_and(|v| v == "0")
        };
        if shadow_off {
            return 0;
        }
        let mut n = 0;
        let mut variant = 0;
        let pipelines = [&pipe.pipeline, &pipe.pipeline_cull_none, &pipe.pipeline_mirrored];
        for code in &self.staged {
            if self.tint.is_ethereal(code) {
                continue; // the existing fade path has no caster row
            }
            let Some(Ok(i)) = self.loaded.get_mut(code) else { continue };
            if i.roots.is_empty() {
                if self.shadow_logged.insert(code.clone()) {
                    println!("906 weaponcast item shadow {code}: no staged bank root0 this frame; not drawn");
                }
                continue;
            }
            let before = n;
            for (instance, root0) in i.roots.iter().enumerate() {
                if i.casters.len() == instance {
                    let roots0 = device.create_buffer(&wgpu::BufferDescriptor { label: Some("1191 held item caster root0 (object rows)"), size: 1536, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
                    let groups = std::array::from_fn(|s| {
                        device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("1191 held item caster"),
                            layout: &pipe.layouts[0],
                            entries: &[
                                wgpu::BindGroupEntry { binding: 0, resource: roots0.as_entire_binding() },
                                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &pipe.view_cb, offset: s as u64 * 1536, size: wgpu::BufferSize::new(1536) }) },
                            ],
                        })
                    });
                    i.casters.push(ItemCaster { roots0, groups, last_root0: Vec::new() });
                }
                let c = &mut i.casters[instance];
                if !fast_post || c.last_root0.as_slice() != root0.as_slice() {
                    queue.write_buffer(&c.roots0, 0, root0);
                    if fast_post {
                        c.last_root0.clear();
                        c.last_root0.extend_from_slice(root0);
                    }
                }
                let mirrored = crate::map_standard::mirror_selector(&crate::map_standard::root0_world(root0));
                for (path, mesh, vb, ib, first, count) in i.models.caster_draws() {
                    if !i.shadow_masks.get(path).is_some_and(|m| crate::map_shadows::casts_into_slice(0, *m)) {
                        continue;
                    }
                    let two = if fast_post && i.double_sided.is_empty() {
                        false
                    } else {
                        i.double_sided.get(&(path.to_string(), mesh.to_string(), first)).copied().unwrap_or(false)
                    };
                    let v = crate::map_shadows::caster_pipeline_index(if two { crate::map_shadows::CasterCull::None } else { crate::map_shadows::CasterCull::Back }, mirrored);
                    if v != variant {
                        variant = v;
                        pass.set_pipeline(pipelines[v]);
                    }
                    pass.set_bind_group(0, &c.groups[slot as usize % 3], &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(first..first + count, 0, 0..1);
                    n += 1;
                }
            }
            if self.shadow_logged.insert(code.clone()) {
                println!("906 weaponcast item shadow {code}: {} slice-0 caster draws (shadowMask {:?}, IsDoubleSided {:?}; original caster programs, root0 = the staged item bank)", n - before, i.shadow_masks.values().collect::<Vec<_>>(), i.double_sided.values().collect::<Vec<_>>());
            }
        }
        if variant != 0 {
            pass.set_pipeline(&pipe.pipeline);
        }
        self.shadow_last_frame = n;
        n
    }
    pub fn receipt(&self) -> Value {
        json!({"set": self.set_at(self.current).0, "pending": self.pending.map(|p| self.set_at(p).0), // equip HOOK "class": weapon_class().token(),
            "sets": SETS.iter().map(|s| json!({"name": s.name, "right": s.right, "shield": s.shield})).collect::<Vec<_>>(),
            "items": self.loaded.iter().map(|(k, v)| (k.clone(), match v { Ok(i) => json!({"row": format!("{:?}", i.row).replacen("ItemRow {", "ItemRow {", 1), "models": i.paths, "local": i.local, "instances": i.models.receipt()}), Err(e) => json!({"withheld": e}) })).collect::<BTreeMap<_, _>>(),
            "defaults": self.defaults.iter().map(|(k, m)| (k.to_string(), json!(m))).collect::<BTreeMap<_, _>>(),
            "unresolvedSkills": self.notes, "drawnLastFrame": self.drawn_last_frame, "shadowLastFrame": self.shadow_last_frame, "notDrawn": self.not_drawn,
            "rule": "class = weapons.txt wclass, 2handed items 2handedwclass (SOURCE table, approved 173 rule); body clip = state animationBindings[class] (SOURCE); world = DefaultAttachmentTransform[component] x socket bone world x actor world (173 consumer order, approved for slot 5)",
            "open": ["shield additive layer ON (D2R_WEAPONCAST_LAYER=0 off): formula, default weight, blend and pose order SOURCE (static read), reference = layer clip frame 0 (LIVE READ, Paladin); HYPOTHESIS: end-pose hold of the 1/30 s clip, the event end moment, events after the frame's weight / clock step", "attachment local: the item's Sorceress class override replaces the slot default (original consumer slice, CPU controls; D2R_WEAPONCAST_OVERRIDE=0 off); slot 7 default (items without an override): HYPOTHESIS", "set switch: instant cut keeping the idle/run phase, after a playing cast (AUTHORED)", "items not in the DLSS velocity draws", "item shadow: own caster with the item unit shadowMask (the native propagation of an attached item's mask is UNRESOLVED; D2R_WEAPONCAST_SHADOW=0 off)", "bow / crossbow: item state = body stateId (SOURCE), item clock = body clip clock (HYPOTHESIS), item clip crossfades at a body state change by the ITEM state machine's crossfadeSeconds (values and table choice SOURCE by a static read, a missing pair 0.2 s; not live-verified; D2R_WEAPONCAST_ITEMFADE=0 off), cut at a weapon switch (HYPOTHESIS), the item root / translate tracks are applied inside the attached frame (UNRESOLVED)", "item root rotation not applied (as the cows)", "item light: the Standard unit-light bank, as the cows' rigid models (HOST POLICY)", "walk: clip_for resolves it, the host plays idle / run only", "get-hit (D2R_PLAYER_GETHIT=0 off): <class>_gethit (State_Hit, SOURCE binding) on every PlayerAttacked blow while no action plays, original clip duration; HOST POLICY: no damage gate, no interruption of a playing action, no hit recovery frames (the game gates are UNRESOLVED); source switches to path Seam A hit event when it lands"], "gethits": self.gethits, "gethit_skipped": self.gethit_skipped})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATES: &str = "data/hd/character/player/sorceress/sorceress_state_machine.json";

    // With GameFiles active, Held's nested ExtractedFolder loads use this same session.
    fn installed_root() -> &'static std::path::Path {
        d2r_assets::gamefiles::require().mirror()
    }
    pub(super) fn source() -> d2r_assets::source::ExtractedFolder {
        d2r_assets::source::ExtractedFolder::new(installed_root()).expect("installed game files")
    }
    fn json(src: &mut d2r_assets::source::ExtractedFolder, p: &str) -> Value {
        serde_json::from_slice(src.read(p).unwrap().bytes()).unwrap()
    }

    #[test]
    fn held_views_keep_explicit_and_animated_models_and_match_shadow_components() {
        let model = |path: &str, mask: u32| serde_json::json!({
            "type": "ModelDefinitionComponent", "filename": path, "shadowMask": mask
        });
        let unit = |components: Vec<Value>| serde_json::to_vec(&serde_json::json!({
            "entities": [{ "components": components }]
        })).unwrap();
        let base = "data/hd/items/weapon/sword/short_sword/short_sword.model";
        let fixed = "data/hd/items/weapon/sword/short_sword/short_sword_lod2.model";
        let original = "data/hd/items/weapon/sword/short_sword/short_sword_lod0.model";
        let explicit = unit(vec![model(fixed, 3)]);
        assert_eq!(crate::map_cows::item_models(&explicit).unwrap(), [fixed]);
        assert_eq!(item_shadow_masks(&explicit).unwrap().get(fixed), Some(&3));
        assert!(item_shadow_masks_for(&explicit, &[original.to_owned()]).is_err());
        let ordinary = unit(vec![model(base, 3)]);
        assert_eq!(crate::map_cows::item_models_lod0(&ordinary).unwrap(), [original]);
        let animated = unit(vec![model(base, 3), serde_json::json!({"type": "PlayerAttachedItemAnimationComponent"})]);
        assert_eq!(crate::map_cows::item_models(&animated).unwrap(), [original]);
        let two = unit(vec![model(base, 3), model("b.model", 2)]);
        let paths = crate::map_cows::item_models(&two).unwrap();
        assert_eq!(paths, [original, "b_lod0.model"]);
        let masks = item_shadow_masks_for(&two, &paths).unwrap();
        assert_eq!(masks.get(original), Some(&3));
        assert_eq!(masks.get("b_lod0.model"), Some(&2));
        assert!(item_shadow_masks_for(&two, &paths[..1]).is_err());
        assert!(item_shadow_masks_for(&ordinary, &paths).is_err());
        assert!(item_shadow_masks_for(&ordinary, &paths[1..]).is_err());
    }

    #[test]
    fn view_moves_class_bindings_into_hth() {
        let sm = serde_json::json!({"states": [
            {"name": "State_Cast", "_name": "Cast", "skillIndex": -1, "animationBindings": {"hth": ["hth_cast"], "stf": ["stf_cast"]}},
            {"name": "State_Attack1", "_name": "Attack1", "skillIndex": -1, "animationBindings": {"1hs": ["1hs_attack1", "1hs_attack1_v2"]}},
            {"name": "AnimationState001", "_name": "SKILL_X", "skillIndex": 230, "animationBindings": {"hth": ["hth_cast"], "1hs": ["1hs_cast"]}}]});
        let v = view_as_hth(&sm, WeaponClass::Stf);
        assert_eq!(v["states"][0]["animationBindings"], serde_json::json!({"hth": ["stf_cast"]}));
        assert_eq!(v["states"][2]["animationBindings"], serde_json::json!({}), "no stf binding: no hth entry (never the hth clip)");
        assert_eq!(clip_in(&sm, WeaponClass::Stf, "Cast").as_deref(), Some("stf_cast"));
        assert_eq!(clip_in(&sm, WeaponClass::Stf, "State_Cast").as_deref(), Some("stf_cast"));
        assert_eq!(clip_in(&sm, WeaponClass::OneHs, "State_Attack1").as_deref(), Some("1hs_attack1"));
        assert_eq!(clip_in(&sm, WeaponClass::Bow, "Cast"), None);
        assert_eq!(set_index("short_staff"), Some(6));
        assert_eq!(set_index("2"), Some(2));
        assert_eq!(set_index("bow"), None);
        for c in WeaponClass::ALL {
            assert_eq!(WeaponClass::from_token(c.token()), Some(c));
        }
    }

    /// Installed tables: class, slot, socket and asset of every set item (+ the withheld bow / crossbow rows),
    /// and the Sorceress default attachment transforms of slots 5 / 6 / 7.
    #[test]
    #[ignore = "reads installed item tables, units and Sorceress attachment transforms (D2R_GAME_FILES)"]
    fn installed_items_resolve() {
        let mut src = source();
        let h = Held::load(installed_root()).unwrap();
        let want = [
            ("ssd", Some("1hs"), 5, "R_weapon_attach"),
            ("buc", None, 7, "shield_attach"),
            ("wnd", Some("1hs"), 5, "R_weapon_attach"),
            ("ob1", Some("1hs"), 5, "R_weapon_attach"),
            ("jav", Some("1ht"), 5, "R_weapon_attach"),
            ("sst", Some("stf"), 5, "R_weapon_attach"),
            ("2hs", Some("2hs"), 5, "R_weapon_attach"),
            ("spr", Some("2ht"), 5, "R_weapon_attach"),
            ("scy", Some("stf"), 5, "R_weapon_attach"),
            ("sbw", Some("bow"), 6, "L_weapon_attach"),
            ("mxb", Some("xbw"), 5, "R_weapon_attach"),
        ];
        for (code, class, comp, socket) in want {
            let r = item_row(&h.weapons, &h.armor, &h.items, code).unwrap();
            println!("{code}: {r:?}");
            assert_eq!((r.class.map(|c| c.token()), r.component, r.socket), (class, comp, socket), "{code}");
            assert!(src.read(&r.unit).is_ok(), "{code} unit {}", r.unit);
        }
        for s in SETS {
            for code in [s.right, s.shield].into_iter().flatten() {
                item_row(&h.weapons, &h.armor, &h.items, code).unwrap();
            }
        }
        let d = &h.defaults;
        assert_eq!(d[&5], [0.8, 0., 0., 0., 0., 0.8, 0., 0., 0., 0., 0.8, 0., 0., -0.05, 0., 1.], "the 173 consumer output of slot 5");
        assert_eq!(d[&6], d[&5]);
        assert_eq!(d[&7], [0.8, 0., 0., 0., 0., 0.8, 0., 0., 0., 0., 0.8, 0., 0., 0., 0.05, 1.]);
        let _ = json(&mut src, STATES);
    }

    /// Installed bow and crossbow rigs and their animated item clips.
    #[test]
    #[ignore = "loads installed bow and crossbow rigs and animations (D2R_GAME_FILES)"]
    fn installed_bow_rigs() {
        let mut src = source();
        let h = Held::load(installed_root()).unwrap();
        let sm = json(&mut src, STATES);
        for (code, class, slot, want) in [
            ("sbw", WeaponClass::Bow, 6, [("bow_neutral", "bow_neutral_short_bow"), ("bow_run", "bow_run_short_bow"), ("bow_cast", "bow_neutral_short_bow"), ("bow_walk", "bow_neutral_short_bow")]),
            ("mxb", WeaponClass::Xbw, 5, [("xbw_neutral", "xbw_neutral_crossbow"), ("xbw_run", "xbw_neutral_crossbow"), ("xbw_cast", "xbw_neutral_crossbow"), ("xbw_walk", "xbw_neutral_crossbow")]),
        ] {
            let item = h.load_item(code).unwrap_or_else(|e| panic!("{code}: {e}"));
            assert_eq!((item.row.class, item.row.component), (Some(class), slot), "{code}");
            let [rig] = item.rigs.as_slice() else { panic!("{code}: {} rigs", item.rigs.len()) };
            assert!(rig.state_machine.ends_with("_sorceress_state_machine.json"), "{}", rig.state_machine);
            for (body, item_clip) in want {
                let (c, t, amb) = rig.item_clip(&sm, class, body, 0.25).unwrap_or_else(|| panic!("{code} {body}"));
                assert_eq!(c, item_clip, "{code} {body}");
                assert!(!amb && (t - 0.25).abs() < 1e-6, "{code} {body}");
                let rows = rig.rows(&c, t).unwrap();
                assert!(!rows.is_empty() && rows.iter().all(|(n, r)| r.len() == rig.meshes.iter().find(|m| m.name == *n).unwrap().raw.count as usize * 20));
            }
            // Loop by the item clip duration (loopCount 0).
            let d = rig.clips[&want[0].1.to_string()].duration;
            let (_, t, _) = rig.item_clip(&sm, class, want[0].0, d + 0.1).unwrap();
            assert!((t - 0.1).abs() < 1e-4, "{code} loop {t}");
            // The pose moves the string / bend bones: two times give different rows.
            let (a, b) = (rig.rows(want[0].1, 0.).unwrap(), rig.rows(want[0].1, d * 0.5).unwrap());
            println!("{code}: {} skinned meshes {:?}, item states {}, clip {} {d} s, rows differ over the clip {}", rig.meshes.len(), rig.meshes.iter().map(|m| (&m.name, m.raw.count)).collect::<Vec<_>>(), rig.by_state.len(), want[0].1, a != b);
            let _ = item.models.receipt();
        }
    }

    /// The bow's item clip crossfade: the ITEM state machine's crossfadeSeconds of the body's state change
    /// (not the body's own value), the outgoing item clock, the weight curve, the blended pose at both ends, the off
    /// switch and the cut after a weapon switch.
    #[test]
    #[ignore = "reads installed bow and Sorceress state machines and clips (D2R_GAME_FILES)"]
    fn installed_bow_item_crossfade() {
        let mut src = source();
        let h = Held::load(installed_root()).unwrap();
        let body = crate::map_actor::StateGraph::parse(&json(&mut src, STATES));
        let mut item = h.load_item("sbw").unwrap();
        let rig = &mut item.rigs[0];
        // SOURCE values: Neutral (1) -> Cast (10) is 0.2 s in the item table, 0.1 s in the body's.
        assert_eq!((rig.transitions.get(&(1, 10)).copied(), body.crossfade(1, 10)), (Some(0.2), Some(0.1)));
        let s13 = rig.transitions[&(1, 3)];
        assert!(s13 > 0., "item Neutral -> Run {s13}");
        let (n, r, dt) = ("bow_neutral_short_bow", "bow_run_short_bow", 1. / 60.);
        assert_eq!(rig.step_fade(Some(1), n, 0.5, true, dt, true), None, "no fade without a state change");
        let f = rig.step_fade(Some(3), r, 0., true, dt, true).expect("fade at Neutral -> Run");
        assert_eq!((f.0.as_str(), f.2), (n, 1.0), "outgoing weight 1 on the first frame");
        assert!((f.1 - (0.5 + dt)).abs() < 1e-5, "outgoing item clock advances {}", f.1);
        assert_eq!(rig.fade_now().unwrap().seconds, s13);
        let half = (s13 / 2. / dt).round() as usize;
        let mut last = None;
        for i in 1..=half {
            last = rig.step_fade(Some(3), r, i as f32 * dt, true, dt, true);
        }
        let w = last.as_ref().unwrap().2;
        assert!((w - 0.5).abs() < 0.06, "half-way weight {w}");
        for i in 0..half + 2 {
            last = rig.step_fade(Some(3), r, (half + 1 + i) as f32 * dt, true, dt, true);
        }
        assert_eq!(last, None, "fade over after {s13} s");
        // The blended pose: weight 1 = the outgoing pose, weight ~0 = the incoming pose.
        let world = |p: &d2r_animation::Pose| p.world.clone();
        let (pn, pr) = (world(&rig.pose(n, 0.5, None).unwrap()), world(&rig.pose(r, 0.1, None).unwrap()));
        let p1 = world(&rig.pose(r, 0.1, Some(&(n.to_string(), 0.5, 1.0))).unwrap());
        let p0 = world(&rig.pose(r, 0.1, Some(&(n.to_string(), 0.5, 1e-7))).unwrap());
        assert!(pn.iter().zip(&p1).all(|(a, b)| close16(a, b, 1e-4)), "weight 1 = outgoing pose");
        assert!(pr.iter().zip(&p0).all(|(a, b)| close16(a, b, 1e-4)), "weight 0 = incoming pose");
        let mid = world(&rig.pose(r, 0.1, Some(&(n.to_string(), 0.5, 0.5))).unwrap());
        let moved = |a: &Vec<[f32; 16]>, b: &Vec<[f32; 16]>| a.iter().zip(b).map(|(x, y)| x.iter().zip(y).map(|(u, v)| (u - v).abs()).fold(0f32, f32::max)).fold(0f32, f32::max);
        println!("bow item fade: Neutral->Run {s13} s, Neutral->Cast item 0.2 vs body 0.1; neutral vs run pose {:.4}, mid vs run {:.4}", moved(&pn, &pr), moved(&mid, &pr));
        // Off switch: the state change cuts.
        assert_eq!(rig.step_fade(Some(1), n, 0., true, dt, false), None);
        // Weapon switch: no previous item state, the first frame cuts (HYPOTHESIS).
        rig.reset_fade();
        assert_eq!(rig.step_fade(Some(3), r, 0., true, dt, true), None);
        assert_eq!(rig.step_fade(Some(1), n, 0., true, dt, true).map(|f| f.0), Some(r.to_string()));
        // A pair missing from the item table fades over the getter's default (static read).
        assert!(!rig.transitions.contains_key(&(1, 9999)));
        rig.reset_fade();
        rig.step_fade(Some(1), n, 0., true, dt, true);
        assert!(rig.step_fade(Some(9999), r, 0., true, dt, true).is_some());
        assert_eq!(rig.fade_now().unwrap().seconds, ITEM_DEFAULT_CROSSFADE);
    }

    /// Compare a normal right-hand model against the installed class selector.
    /// Use a fresh process for each tier. The process-wide quality cache is immutable.
    #[test]
    #[ignore = "requires installed data, run in a fresh process for each character detail"]
    fn installed_held_short_sword_follows_character_detail_with_shadow_keys() {
        let mut src = source();
        let held = Held::load(installed_root()).unwrap();
        let row = item_row(&held.weapons, &held.armor, &held.items, "ssd").unwrap();
        assert_eq!(row.component, 5);
        assert_eq!(row.unit, "data/hd/items/weapon/sword/short_sword.json");
        let unit = src.read(&row.unit).unwrap().bytes().to_vec();
        let def: Value = serde_json::from_slice(&unit).unwrap();
        let parts: Vec<_> = def["entities"].as_array().unwrap().iter()
            .flat_map(|e| e["components"].as_array().into_iter().flatten())
            .filter(|c| c["type"] == "ModelDefinitionComponent")
            .collect();
        assert_eq!(parts.len(), 1);
        let logical = parts[0]["filename"].as_str().unwrap();
        assert_eq!(logical, "data/hd/items/weapon/sword/short_sword/short_sword.model");
        assert_eq!(parts[0]["visibleLayers"].as_u64(), Some(1));
        assert_eq!(parts[0]["shadowMask"].as_u64(), Some(3));

        let requested = d2r_map::model_detail::settings().character_lod();
        let wanted = d2r_assets::actor::diagnostic_lod_path(logical, u32::from(requested)).unwrap();
        let selected = d2r_map::model_detail::selected(logical);
        assert_eq!(selected.as_ref(), (requested != 0).then_some(&wanted), "ordinary model selector");
        let expected = vec![wanted.clone()];
        let item = held.load_item("ssd").unwrap();
        let paths = crate::map_cows::item_models(&unit).unwrap();
        let inputs = crate::held_casters::read_inputs(&mut src, &row.unit, &paths).unwrap();
        assert_eq!(item.paths, paths);
        assert_eq!(item.shadow_masks, inputs.masks);
        assert_eq!(item.double_sided, inputs.double_sided);
        assert!(!inputs.double_sided.is_empty());
        for path in &paths {
            assert_eq!(inputs.masks.get(path), Some(&3), "current item mask for {path}");
        }
        // Exercise the alternate geometry and real material lookup before comparing paths.
        // Changing geometry alone would fall through the mask lookup in both caster paths.
        let candidate = crate::held_casters::read_inputs(&mut src, &row.unit, &expected).unwrap();
        let asset = src.read(&wanted).unwrap();
        let model = d2r_assets::model::read_model(&mut d2r_assets::gr2::Reader::new(asset.bytes()).unwrap()).unwrap();
        assert!(!model.meshes.is_empty());
        assert!(!candidate.double_sided.is_empty());
        for mesh in &model.meshes {
            eprintln!("mesh={} vertices={} indices={} skin={}", mesh.name, mesh.vertices.len(), mesh.indices.len(), mesh.skinned);
            for group in &mesh.groups {
                assert!(candidate.double_sided.contains_key(&(wanted.clone(), mesh.name.clone(), group.first_index)));
            }
        }
        eprintln!("wanted={wanted} held={paths:?} masks={:?} candidate_mask={:?}",
            inputs.masks, candidate.masks.get(&wanted));
        assert_eq!((paths, candidate.masks.get(&wanted).copied()), (expected, Some(3)),
            "the held geometry and shadow mask must both follow the selected ordinary model");
    }

    #[test]
    #[ignore = "loads installed item models and shadow materials (D2R_GAME_FILES)"]
    fn installed_item_models_load() {
        let mut src = source();
        let h = Held::load(installed_root()).unwrap();
        for code in ["ssd", "buc", "wnd", "ob1", "jav", "sst", "2hs", "spr", "scy"] {
            let r = item_row(&h.weapons, &h.armor, &h.items, code).unwrap();
            let unit = src.read(&r.unit).unwrap_or_else(|e| panic!("{code} {}: {e}", r.unit));
            let paths = crate::map_cows::item_models(unit.bytes()).unwrap();
            let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
            let m = ModelInstances::load(&mut src, &refs).unwrap_or_else(|e| panic!("{code}: {e:?}"));
            let _ = m;
            // The shadow caster inputs: one shadowMask per model path, and the IsDoubleSided of every group.
            let masks = item_shadow_masks(unit.bytes()).unwrap();
            assert_eq!(masks.keys().cloned().collect::<Vec<_>>(), { let mut p = paths.clone(); p.sort(); p }, "{code}");
            let item = h.load_item(code).unwrap();
            assert!(!item.double_sided.is_empty(), "{code}");
            println!("{code} {} -> {paths:?}: loaded; shadowMask {masks:?} (slice 0: {}); IsDoubleSided {:?}", r.unit, masks.values().all(|m| crate::map_shadows::casts_into_slice(0, *m)), item.double_sided);
        }
    }

    /// Installed shield layer source: one layer, state 45 (mode 100) bound for hth / 1hs / 1ht to
    /// `1hs_additive_shield`, and the event schedule of the cast / run / turn / skill2 clips; idle has none.
    #[test]
    #[ignore = "reads the installed Sorceress shield layer and event timelines (D2R_GAME_FILES)"]
    fn installed_shield_layer_source() {
        let mut src = source();
        let ent = json(&mut src, SORCERESS_ENTITY);
        let sm = json(&mut src, STATES);
        let tl = json(&mut src, crate::map_avatar::SORCERESS_TIMELINES);
        let l = ShieldLayer::from_source(&ent, &sm, &tl).unwrap();
        println!("{l:#?}");
        assert_eq!((l.layer.as_str(), l.state.as_str(), l.state_id, l.mode_id, l.use_blend_override), ("ShieldEquipLayer", "ShieldAdditiveLayer", 45, 100, false));
        assert_eq!(l.clips.keys().map(String::as_str).collect::<Vec<_>>(), ["1hs", "1ht", "hth"]);
        assert!(l.clips.values().all(|c| c == "1hs_additive_shield"));
        for f in ["hth", "1hs", "1ht"] {
            let cast = LayerEvent { time: 0., duration: Some(0.5), weight: 0., blend_in: 0.1, blend_out: 0.1 };
            assert_eq!(l.events[&format!("{f}_cast")], [cast.clone()], "{f}_cast");
            assert_eq!(l.event_at(&format!("{f}_cast"), 0.25), Some(&cast));
            assert_eq!(l.event_at(&format!("{f}_cast"), 0.6), None, "{f}_cast after 0.5 s: no event");
            let run = &l.events[&format!("{f}_run")][0];
            assert_eq!((run.duration, run.weight, run.blend_in, run.blend_out), (None, 0., 0.25, 0.25), "{f}_run");
            assert!(!l.events.contains_key(&format!("{f}_neutral")), "{f}_neutral: no event");
        }
        assert_eq!(l.events.len(), 22, "clips with a layer event");
        // The layer clip: two poses 0.033 s apart, frame 0 = 1hs_neutral; only left-arm tracks move.
        let b = src.read(SORCERESS_ANIMATIONS).unwrap();
        let rd = |n: &str| d2r_animation::decode::read_animation(&mut d2r_assets::gr2::Reader::new(b.bytes()).unwrap(), n).unwrap();
        let sh = rd("1hs_additive_shield");
        assert!((sh.duration - 1. / 30.).abs() < 1e-5, "{}", sh.duration);
        let ne = rd("1hs_neutral");
        let mut moving: Vec<&str> = sh.tracks.iter().filter(|t| t.orientation.times.len() > 1).map(|t| t.name.as_str()).collect();
        moving.sort();
        assert_eq!(moving, ["L_Clavicle", "L_ForeArm", "L_UpperArm", "L_Wrist", "L_elbow_helper", "L_forearm_02", "L_forearm_03", "L_forearm_04", "L_forearm_05"]);
        for t in &sh.tracks {
            let n = ne.tracks.iter().find(|x| x.name == t.name).unwrap();
            let (a, b) = (d2r_animation::sample_original(&t.orientation, 0.).unwrap(), d2r_animation::sample_original(&n.orientation, 0.).unwrap());
            let dot: f32 = a.iter().zip(&b).map(|(x, y)| x * y).sum();
            assert!(dot.abs() > 0.9999, "{}: frame 0 = 1hs_neutral frame 0 (dot {dot})", t.name);
        }
    }

    /// Probe (prints only): the bow / crossbow item units, rigs, models and where their item clips live.
    #[test]
    #[ignore = "dumps installed bow and crossbow unit and rig details (D2R_GAME_FILES)"]
    fn probe_bow_items() {
        let mut src = source();
        let h = Held::load(installed_root()).unwrap();
        for code in ["sbw", "mxb"] {
            let r = item_row(&h.weapons, &h.armor, &h.items, code).unwrap();
            println!("== {code}: {r:?}");
            let unit = src.read(&r.unit).unwrap();
            let v: Value = serde_json::from_slice(unit.bytes()).unwrap();
            for e in v["entities"].as_array().into_iter().flatten() {
                for c in e["components"].as_array().into_iter().flatten() {
                    let mut c2 = c.clone();
                    if let Some(o) = c2.as_object_mut() { o.retain(|k, _| k != "name"); }
                    let s = c2.to_string();
                    println!("  entity {} component {}", e["name"], &s[..s.len().min(400)]);
                }
            }
            for e in v["entities"].as_array().into_iter().flatten() {
                for c in e["components"].as_array().into_iter().flatten() {
                    for row in c["stateMachineTable"].as_array().into_iter().flatten() {
                        println!("  table class {} slot {} {}", row["playerClass"], row["attachLocation"], row["stateMachineFilename"]);
                        if row["playerClass"] != 1 { continue; }
                        let f = row["stateMachineFilename"].as_str().unwrap();
                        let sm: Value = serde_json::from_slice(src.read(f).unwrap().bytes()).unwrap();
                        println!("  sm animations {}", sm["animations"]);
                        for st in sm["states"].as_array().into_iter().flatten() {
                            let st2 = { let mut x = st.clone(); if let Some(o) = x.as_object_mut() { o.retain(|k, _| k != "name"); } x.to_string() };
                            println!("  sm state {}", &st2[..st2.len().min(300)]);
                        }
                        for a in sm["animations"].as_array().into_iter().flatten() {
                            let f = a.as_str().or(a["filename"].as_str()).unwrap_or_default().to_string();
                            match src.read(&f) {
                                Ok(b) => {
                                    let n = f.rsplit('/').next().unwrap().trim_end_matches(".animation");
                                    match d2r_assets::gr2::Reader::new(b.bytes()).map_err(|e| e.to_string()).and_then(|mut r| d2r_animation::decode::read_animation(&mut r, n).map_err(|e| format!("{e:?}"))) {
                                        Ok(a) => println!("  file {f}: {n} duration {} step {} tracks {:?}", a.duration, a.time_step, a.tracks.iter().map(|t| t.name.as_str()).collect::<Vec<_>>()),
                                        Err(e) => println!("  file {f}: {} bytes, decode {e}", b.bytes().len()),
                                    }
                                }
                                Err(e) => println!("  file {f}: {e}"),
                            }
                        }
                    }
                }
            }
            match d2r_assets::actor::read_actor_definition(unit.bytes(), "") {
                Ok(d) => {
                    println!("  definition skeleton {} state_machine {} models {:?}", d.skeleton, d.state_machine, d.models.iter().map(|m| (&m.logical_filename, m.visible_layers)).collect::<Vec<_>>());
                    let parent = d2r_assets::actor::skeleton_parent_dir(&d.skeleton).unwrap_or_default().to_string();
                    for b in [format!("{parent}/animation/combined.animations"), SORCERESS_ANIMATIONS.to_string(), "data/hd/character/player/sorceress/animation/weapon/combined.animations".to_string()] {
                        match src.read(&b) {
                            Ok(bytes) => {
                                for clip in ["bow_neutral_short_bow", "bow_run_short_bow", "bow_attack1_short_bow", "bow_townneutral_short_bow", "xbw_neutral_crossbow", "xbw_attack1_crossbow"] {
                                    if let Ok(a) = d2r_animation::decode::read_animation(&mut d2r_assets::gr2::Reader::new(bytes.bytes()).unwrap(), clip) {
                                        println!("  {b}: {clip} duration {} tracks {:?}", a.duration, a.tracks.iter().map(|t| t.name.as_str()).collect::<Vec<_>>());
                                    }
                                }
                            }
                            Err(e) => println!("  {b}: {e}"),
                        }
                    }
                    let sk = src.read(&d.skeleton).unwrap();
                    let sk = d2r_assets::skeleton::read_skeleton(&mut d2r_assets::gr2::Reader::new(sk.bytes()).unwrap()).unwrap();
                    println!("  skeleton bones {:?}", sk.bones.iter().map(|b| b.name.as_str()).collect::<Vec<_>>());
                }
                Err(e) => println!("  definition: {e}"),
            }
        }
    }

    /// Probe (prints only): what the shield layer clip stores, track by track, next to 1hs_neutral at t = 0.
    #[test]
    #[ignore = "prints installed shield and neutral animation tracks (D2R_GAME_FILES)"]
    fn probe_additive_shield_clip() {
        let mut src = source();
        let b = src.read(SORCERESS_ANIMATIONS).unwrap();
        let rd = |n: &str| d2r_animation::decode::read_animation(&mut d2r_assets::gr2::Reader::new(b.bytes()).unwrap(), n).unwrap();
        let (sh, ne) = (rd("1hs_additive_shield"), rd("1hs_neutral"));
        println!("1hs_additive_shield duration {} step {} tracks {}; 1hs_neutral tracks {}", sh.duration, sh.time_step, sh.tracks.len(), ne.tracks.len());
        for t in &sh.tracks {
            let q = d2r_animation::sample_original(&t.orientation, 0.).unwrap();
            let p = d2r_animation::sample_original(&t.position, 0.).unwrap();
            let qe = d2r_animation::sample_original(&t.orientation, sh.duration).unwrap();
            let n = ne.tracks.iter().find(|x| x.name == t.name);
            let nq = n.map(|n| d2r_animation::sample_original(&n.orientation, 0.).unwrap());
            println!("{:28} q0 {:?} qend {:?} p0 {:?} knots {} ident {} | neutral q0 {:?}", t.name, q.iter().map(|v| (v * 1000.).round() / 1000.).collect::<Vec<_>>(), qe.iter().map(|v| (v * 1000.).round() / 1000.).collect::<Vec<_>>(), p.iter().map(|v| (v * 1000.).round() / 1000.).collect::<Vec<_>>(), t.orientation.times.len(), t.orientation.identity, nq.map(|q| q.iter().map(|v| (v * 1000.).round() / 1000.).collect::<Vec<_>>()));
        }
    }

    /// Probe (prints only): the additive reference is the skeleton REST local pose.
    /// Compare, per bone, the Sorceress skeleton's rest local transform with frame 0 of `1hs_neutral` and of
    /// `1hs_additive_shield`: rotation angle (deg, |dot| so q and -q are equal) and translation distance.
    #[test]
    #[ignore = "compares installed shield tracks with the skeleton rest pose (D2R_GAME_FILES)"]
    fn probe_shield_reference_rest_pose() {
        let mut src = source();
        let e = src.read(crate::map_actor::SORCERESS_ENTITY).unwrap();
        let d = d2r_assets::actor::read_actor_definition(e.bytes(), "lit").unwrap();
        let sk = d2r_assets::skeleton::read_skeleton(&mut d2r_assets::gr2::Reader::new(src.read(&d.skeleton).unwrap().bytes()).unwrap()).unwrap();
        let b = src.read(SORCERESS_ANIMATIONS).unwrap();
        let rd = |n: &str| d2r_animation::decode::read_animation(&mut d2r_assets::gr2::Reader::new(b.bytes()).unwrap(), n).unwrap();
        let (sh, ne) = (rd("1hs_additive_shield"), rd("1hs_neutral"));
        let ang = |a: &[f32], b: &[f32]| {
            let n = |q: &[f32]| q.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-12);
            let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>() / (n(a) * n(b));
            2. * dot.abs().min(1.).acos().to_degrees()
        };
        let dist = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>().sqrt();
        println!("skeleton {} bones {}; 1hs_neutral tracks {}; 1hs_additive_shield tracks {}", d.skeleton, sk.bones.len(), ne.tracks.len(), sh.tracks.len());
        let (mut max_n, mut max_s, mut count) = ((0f32, String::new()), (0f32, String::new()), 0);
        for bone in &sk.bones {
            let (Some(n), Some(s)) = (ne.tracks.iter().find(|x| x.name == bone.name), sh.tracks.iter().find(|x| x.name == bone.name)) else { continue };
            count += 1;
            let rq = &bone.local.rotation;
            let rp = &bone.local.translation;
            let (nq, np) = (d2r_animation::sample_original(&n.orientation, 0.).unwrap(), d2r_animation::sample_original(&n.position, 0.).unwrap());
            let (sq, sp) = (d2r_animation::sample_original(&s.orientation, 0.).unwrap(), d2r_animation::sample_original(&s.position, 0.).unwrap());
            let (an, as_) = (ang(rq, &nq), ang(rq, &sq));
            if an > max_n.0 {
                max_n = (an, bone.name.clone());
            }
            if as_ > max_s.0 {
                max_s = (as_, bone.name.clone());
            }
            println!("{:28} rest vs neutral0: {:7.3} deg {:7.4} | rest vs shield0: {:7.3} deg {:7.4} | rest q {:?} neutral q {:?} | flags {}", bone.name, an, dist(rp, &np), as_, dist(rp, &sp), rq.iter().map(|v| (v * 1000.).round() / 1000.).collect::<Vec<_>>(), nq.iter().map(|v| (v * 1000.).round() / 1000.).collect::<Vec<_>>(), bone.local.flags);
        }
        println!("{count} bones with both tracks; max rest-vs-neutral0 {:.3} deg ({}); max rest-vs-shield0 {:.3} deg ({})", max_n.0, max_n.1, max_s.0, max_s.1);
    }

    /// Probe (writes a JSON for the read-only live memory comparison): per class with a
    /// ShieldEquipLayer, each skeleton bone's REST local transform (exact f32) and frame 0 of the class's
    /// ShieldAdditiveLayer clip (1hs binding), in skeleton order. Output path: env D2R_PROBE_OUT.
    #[test]
    #[ignore = "exports installed shield reference candidates to JSON (D2R_GAME_FILES)"]
    fn probe_export_layer_reference_candidates() {
        let mut src = source();
        let mut out = serde_json::Map::new();
        for class in ["sorceress", "paladin"] {
            let entity = format!("data/hd/character/player/{class}.json");
            let e = src.read(&entity).unwrap();
            let d = d2r_assets::actor::read_actor_definition(e.bytes(), "lit").unwrap();
            let sk = d2r_assets::skeleton::read_skeleton(&mut d2r_assets::gr2::Reader::new(src.read(&d.skeleton).unwrap().bytes()).unwrap()).unwrap();
            let sm: Value = serde_json::from_slice(src.read(&d.state_machine).unwrap().bytes()).unwrap();
            let st = sm["states"].as_array().unwrap().iter().find(|s| s["_name"] == "ShieldAdditiveLayer" || s["name"] == "ShieldAdditiveLayer").expect("ShieldAdditiveLayer state");
            let clip = st["animationBindings"]["1hs"][0].as_str().unwrap().to_string();
            let file = sm["animations"].as_array().unwrap().iter().find(|a| a["name"] == clip.as_str() || a["_name"] == clip.as_str()).and_then(|a| a["filename"].as_str()).unwrap().to_string();
            let bundle = d2r_map::generation::object_pose::bundle_path(&file);
            let b = src.read(&bundle).unwrap();
            let a = d2r_animation::decode::read_animation(&mut d2r_assets::gr2::Reader::new(b.bytes()).unwrap(), &clip).unwrap();
            let bones: Vec<Value> = sk
                .bones
                .iter()
                .map(|bone| {
                    let t = a.tracks.iter().find(|x| x.name == bone.name);
                    let q0 = t.map(|t| d2r_animation::sample_original(&t.orientation, 0.).unwrap().to_vec());
                    let p0 = t.map(|t| d2r_animation::sample_original(&t.position, 0.).unwrap().to_vec());
                    json!({"name": bone.name, "parent": bone.parent, "rest": {"flags": bone.local.flags, "t": bone.local.translation, "q": bone.local.rotation, "s": bone.local.scale}, "clip0": {"q": q0, "t": p0}})
                })
                .collect();
            println!("{class}: skeleton {} ({} bones), state machine {}, clip {clip} from {bundle}", d.skeleton, sk.bones.len(), d.state_machine);
            out.insert(class.into(), json!({"skeleton": d.skeleton, "state_machine": d.state_machine, "clip": clip, "bundle": bundle, "bones": bones}));
        }
        let path = std::env::var("D2R_PROBE_OUT").unwrap_or_else(|_| "layer_reference_candidates.json".into());
        std::fs::write(&path, serde_json::to_vec_pretty(&Value::Object(out)).unwrap()).unwrap();
        println!("wrote {path}");
    }

    /// Installed state machine: idle / walk / run / get-hit / cast of every class; Inferno's 2hs loop; the
    /// release point of each class's cast clip (hth at L_weapon_attach, every weapon at R_weapon_attach).
    #[test]
    #[ignore = "reads installed Sorceress skill bindings and release events (D2R_GAME_FILES)"]
    fn installed_clip_for_and_release() {
        let mut src = source();
        let sm = json(&mut src, STATES);
        let tl = json(&mut src, crate::map_avatar::SORCERESS_TIMELINES);
        for c in WeaponClass::ALL {
            let t = c.token();
            for (mode, want) in [
                ("Neutral", format!("{t}_neutral")),
                ("Walk", format!("{t}_walk")),
                ("Run", format!("{t}_run")),
                ("Hit", format!("{t}_gethit")),
                ("Cast", format!("{t}_cast")),
                ("SKILL_INFERNO_START", format!("{t}_cast")),
                ("SKILL_LIGHTNING", format!("{t}_cast")),
            ] {
                assert_eq!(clip_in(&sm, c, mode).as_deref(), Some(want.as_str()), "{t} {mode}");
            }
            let lp = clip_in(&sm, c, "SKILL_INFERNO_LOOP").unwrap();
            assert_eq!(lp, if c == WeaponClass::TwoHs { "2hs_inferno_loop".to_string() } else { format!("{t}_skill2") });
            let r = crate::map_particles::cast::clip_release(&tl, &format!("{t}_cast")).unwrap();
            println!("{t}_cast release {:?}; Inferno loop {lp}", r);
            assert!((r.time - 0.333333343).abs() < 1e-6, "{t}");
            assert_eq!(r.bone, if c == WeaponClass::Hth { "L_weapon_attach" } else { "R_weapon_attach" }, "{t}");
        }
    }

    /// Installed avatars: every class switch remaps idle / run, Fire Bolt (36), Telekinesis (43) and the Inferno
    /// steps (41), and Hth restores today's clips and sequences.
    #[test]
    #[ignore = "loads installed avatars and remaps Sorceress skill clips (D2R_GAME_FILES)"]
    fn installed_avatar_class_switch() {
        let _class = class_test_lock();
        let mut src = source();
        let mut a = Avatars::load(&mut src).unwrap();
        let snap = |a: &mut Avatars| {
            let (sk, act) = a.sorceress_mut();
            let (i, r) = act.clips();
            (format!("{i}/{r}"), sk.iter().map(|s| format!("{} {:?} {:?}", s.id, s.clip, s.sequence)).collect::<Vec<_>>())
        };
        let before = snap(&mut a);
        for c in WeaponClass::ALL.into_iter().chain([WeaponClass::Hth]) {
            let t = c.token();
            let notes = apply_class(&mut a, c).unwrap();
            println!("{t}: notes {notes:?}");
            assert_eq!(weapon_class(), c);
            let (sk, act) = a.sorceress_mut();
            assert_eq!(act.clips(), (format!("{t}_neutral").as_str(), format!("{t}_run").as_str()));
            for id in [36, 43] {
                let e = sk.iter().find(|s| s.id == id).unwrap();
                assert!(format!("{:?}", e.clip).contains(&format!("\"{t}_cast\"")), "{t} skill {id}: {:?}", e.clip);
            }
            let inf = sk.iter().find(|s| s.id == 41).unwrap();
            let seq = format!("{:?}", inf.sequence);
            println!("{t}: Inferno {seq}");
            assert!(seq.contains(&format!("\"{t}_cast\"")), "{t}: {seq}");
            let lp = if c == WeaponClass::TwoHs { "2hs_inferno_loop".to_string() } else { format!("{t}_skill2") };
            assert!(seq.contains(&format!("\"{lp}\"")), "{t}: {seq}");
        }
        assert_eq!(before, snap(&mut a), "Hth restores today's clips and sequences");
    }

    /// Probe (prints only, checks item clip cuts): the item state machines of the bow / crossbow units
    /// (Sorceress row): top-level keys, every state's blend fields, and every transition group / item with its
    /// crossfade; the body state machine's transition keys for comparison.
    #[test]
    #[ignore = "prints installed bow and crossbow transition tables (D2R_GAME_FILES)"]
    fn probe_item_state_transitions() {
        let mut src = source();
        let h = Held::load(installed_root()).unwrap();
        let body = json(&mut src, STATES);
        println!("body keys {:?}", body.as_object().unwrap().keys().collect::<Vec<_>>());
        let bt = &body["transitions"];
        println!("body transitions[0] {}", serde_json::to_string(&bt[0]).unwrap().chars().take(600).collect::<String>());
        let mut bh: BTreeMap<String, usize> = BTreeMap::new();
        for t in bt.as_array().into_iter().flatten() { for x in t["settings"].as_array().into_iter().flatten() { *bh.entry(format!("{}", x["crossfadeSeconds"])).or_default() += 1; } }
        println!("body crossfade histogram {bh:?}");
        for code in ["sbw", "mxb", "buc", "2hs"] {
            let row = item_row(&h.weapons, &h.armor, &h.items, code).unwrap();
            let unit = json(&mut src, &row.unit);
            let rows: Vec<Value> = unit["entities"].as_array().into_iter().flatten().flat_map(|x| x["components"].as_array().into_iter().flatten()).flat_map(|c| c["stateMachineTable"].as_array().into_iter().flatten()).filter(|r| r["playerClass"] == 1).cloned().collect();
            println!("{code} {}: {} Sorceress item state machines", row.unit, rows.len());
            for r in rows {
                let f = r["stateMachineFilename"].as_str().unwrap().to_string();
                let sm = json(&mut src, &f);
                println!("  {f}: keys {:?}", sm.as_object().unwrap().keys().collect::<Vec<_>>());
                for st in sm["states"].as_array().into_iter().flatten() {
                    let mut o = st.as_object().unwrap().clone();
                    o.remove("animationBindings");
                    println!("    state {}", serde_json::to_string(&o).unwrap().chars().take(400).collect::<String>());
                }
                let table = |m: &Value| -> BTreeMap<(i64, i64), f64> {
                    m["transitions"].as_array().into_iter().flatten().flat_map(|t| {
                        let from = t["from"].as_i64().unwrap_or(-1);
                        t["settings"].as_array().into_iter().flatten().map(move |x| ((from, x["to"].as_i64().unwrap_or(-1)), x["crossfadeSeconds"].as_f64().unwrap_or(f64::NAN)))
                    }).collect()
                };
                let (ib, bb) = (table(&sm), table(&body));
                let same = ib.iter().filter(|(k, v)| bb.get(k) == Some(v)).count();
                let diff: Vec<_> = ib.iter().filter(|(k, v)| bb.get(k).is_some_and(|b| b != *v)).map(|(k, v)| (k, *v, bb[k])).collect();
                let only_item: Vec<_> = ib.keys().filter(|k| !bb.contains_key(k)).collect();
                let only_body = bb.keys().filter(|k| !ib.contains_key(k)).count();
                println!("    transitions: item {} pairs, body {} pairs, same crossfade {same}, differ {diff:?}, item only {only_item:?}, body only {only_body}", ib.len(), bb.len());
                let mut hist: BTreeMap<String, usize> = BTreeMap::new();
                for v in ib.values() { *hist.entry(format!("{v}")).or_default() += 1; }
                println!("    item crossfade histogram {hist:?}");
                let ids = |m: &Value| -> Vec<(i64, i64, String)> { m["states"].as_array().into_iter().flatten().map(|x| (x["stateId"].as_i64().unwrap_or(-1), x["modeId"].as_i64().unwrap_or(-1), x["_name"].as_str().unwrap_or("").to_string())).collect() };
                println!("    states equal to body (id, mode, name): {}", ids(&sm) == ids(&body));
                let binds = |m: &Value| -> usize { m["states"].as_array().into_iter().flatten().map(|x| x["animationBindings"].as_array().map_or(0, |a| a.len())).sum() };
                println!("    bindings item {} body {}", binds(&sm), binds(&body));
                if let Some(st) = sm["states"].as_array().and_then(|a| a.iter().find(|x| x["_name"] == "Neutral")) {
                    println!("    item Neutral bindings {}", serde_json::to_string(&st["animationBindings"]).unwrap().chars().take(1500).collect::<String>());
                }
                for k in sm.as_object().unwrap().keys().filter(|k| !["states", "animations", "transitions"].contains(&k.as_str())) {
                    println!("    {k}: {}", serde_json::to_string(&sm[k]).unwrap().chars().take(600).collect::<String>());
                }
            }
        }
    }

    fn close16(a: &[f32; 16], b: &[f32; 16], eps: f32) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() <= eps)
    }
    fn rnd_tf(next: &mut impl FnMut() -> f32) -> d2r_animation::Transform {
        let mut q = [next(), next(), next(), next()];
        let n = q.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-3);
        q = q.map(|v| v / n);
        let mut s = [1., 0., 0., 0., 1., 0., 0., 0., 1.];
        for v in &mut s {
            *v += 0.3 * next();
        }
        d2r_animation::Transform { flags: 7, translation: [next(), next(), next()], rotation: q, scale: s }
    }
    /// The Granny transform ops against the composed matrices (row vectors, as `compose`): Multiply(a, b) =
    /// b then a, BuildInverse x a = identity, LinearBlend(identity, d, w) at 0 and 1, with shear and both
    /// quaternion hemispheres.
    #[test]
    fn granny_ops_match_matrices() {
        let mut seed = 12345u32;
        let mut next = move || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 * 2. - 1.
        };
        let c = |t: &d2r_animation::Transform| d2r_animation::compose(t).unwrap();
        let id = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        for i in 0..300 {
            let (a, mut b) = (rnd_tf(&mut next), rnd_tf(&mut next));
            if i % 2 == 1 {
                b.rotation = b.rotation.map(|v| -v);
            }
            let m = c(&granny_multiply(&a, &b));
            assert!(close16(&m, &d2r_animation::multiply(&c(&b), &c(&a)), 2e-4), "multiply {i}: {m:?}");
            let inv = granny_inverse(&a).unwrap();
            assert!(close16(&d2r_animation::multiply(&c(&inv), &c(&a)), &id, 2e-4), "inverse {i}");
            assert!(close16(&c(&granny_multiply(&a, &inv)), &id, 2e-4), "a o a^-1 {i}");
            assert!(close16(&c(&granny_blend_identity(&b, 1.)), &c(&b), 2e-4), "blend 1 {i}");
            assert!(close16(&c(&granny_blend_identity(&b, 0.)), &id, 1e-6), "blend 0 {i}");
            let h = granny_blend_identity(&b, 0.5);
            assert!(h.rotation[3] >= 0. && (h.rotation.iter().map(|v| v * v).sum::<f32>() - 1.).abs() < 1e-5, "blend hemisphere / normalised {i}");
        }
    }
    /// The layer weight schedule: default from the item, an event's blend in / out (linear, rate 1/blend),
    /// instant at blend 0, clock gated at 0.001, end pose clamp in the key.
    #[test]
    fn layer_weight_schedule() {
        let ev = |time, duration, weight, blend_in, blend_out| LayerEvent { time, duration, weight, blend_in, blend_out };
        let mut events = BTreeMap::new();
        events.insert("cast".to_string(), vec![ev(0., Some(0.5), 0., 0.1, 0.1)]);
        events.insert("run".to_string(), vec![ev(0., None, 0., 0.25, 0.25)]);
        events.insert("snap".to_string(), vec![ev(0.2, Some(0.1), 0., 0., 0.)]);
        let mut l = EquipmentLayer::new("lay", 1. / 30., 1., Arc::new(events));
        assert_eq!(l.key(), Some(("lay".to_string(), 0., 1.)));
        l.step("idle", 0.1, 0.05);
        assert_eq!((l.current, l.t), (1., 0.05));
        assert_eq!(l.key().unwrap().1, 1. / 30., "end pose hold (HYPOTHESIS): key time clamped to the clip");
        // run: event start (target 0, rate 4/s); the next frames ramp linearly.
        l.step("run", 0., 0.05);
        assert_eq!((l.target, l.rate, l.current), (0., 4., 1.));
        l.step("run", 0.05, 0.05);
        assert!((l.current - 0.8).abs() < 1e-6, "{}", l.current);
        for k in 0..5 {
            l.step("run", 0.1 + 0.05 * k as f32, 0.05);
        }
        assert_eq!(l.current, 0., "clamped at the target");
        assert_eq!(l.key(), None, "inactive at 0");
        let t = l.t;
        l.step("run", 0.4, 0.05);
        assert_eq!(l.t, t, "no clock step while inactive");
        // back to idle: event end (target default 1, rate 1/0.25).
        l.step("idle", 0., 0.05);
        assert_eq!((l.target, l.rate), (1., 4.));
        l.step("idle", 0.05, 0.1);
        assert!((l.current - 0.4).abs() < 1e-6, "{}", l.current);
        // blend 0: instant both ways.
        let mut l = EquipmentLayer::new("lay", 1. / 30., 1., l.events.clone());
        l.step("snap", 0.25, 0.01);
        assert_eq!(l.current, 0.);
        l.step("snap", 0.35, 0.01);
        assert_eq!(l.current, 1.);
    }
    fn sample_bones(sk: &d2r_assets::skeleton::Skeleton, a: &d2r_animation::Animation, t: f32) -> Vec<d2r_animation::Transform> {
        sk.bones
            .iter()
            .map(|b| {
                let mut l = b.local.clone();
                if let Some(tr) = a.tracks.iter().find(|x| x.name == b.name) {
                    l.translation.copy_from_slice(&d2r_animation::sample_original(&tr.position, t).unwrap());
                    l.rotation.copy_from_slice(&d2r_animation::sample_original(&tr.orientation, t).unwrap());
                    l.scale.copy_from_slice(&d2r_animation::sample_original(&tr.scale, t).unwrap());
                }
                l
            })
            .collect()
    }
    /// Installed Sorceress: `1hs_neutral` at 0 plus the layer (frame 0 reference, end pose, weight 1) gives the
    /// layer end pose on the nine moving left-arm bones and leaves every other bone unchanged; weight 0.5 is in
    /// between; weight 0.001 adds nothing.
    #[test]
    #[ignore = "samples installed shield and neutral poses (D2R_GAME_FILES)"]
    fn installed_shield_layer_on_neutral() {
        let mut src = source();
        let e = src.read(SORCERESS_ENTITY).unwrap();
        let d = d2r_assets::actor::read_actor_definition(e.bytes(), "lit").unwrap();
        let sk = d2r_assets::skeleton::read_skeleton(&mut d2r_assets::gr2::Reader::new(src.read(&d.skeleton).unwrap().bytes()).unwrap()).unwrap();
        let b = src.read(SORCERESS_ANIMATIONS).unwrap();
        let rd = |n: &str| d2r_animation::decode::read_animation(&mut d2r_assets::gr2::Reader::new(b.bytes()).unwrap(), n).unwrap();
        let (sh, ne) = (rd("1hs_additive_shield"), rd("1hs_neutral"));
        let moving = ["L_Clavicle", "L_ForeArm", "L_UpperArm", "L_Wrist", "L_elbow_helper", "L_forearm_02", "L_forearm_03", "L_forearm_04", "L_forearm_05"];
        let c = |t: &d2r_animation::Transform| d2r_animation::compose(t).unwrap();
        let (base, f0, end) = (sample_bones(&sk, &ne, 0.), sample_bones(&sk, &sh, 0.), sample_bones(&sk, &sh, sh.duration));
        let mut full = base.clone();
        apply_layer(&mut full, &f0, &end, 1.).unwrap();
        let mut half = base.clone();
        apply_layer(&mut half, &f0, &end, 0.5).unwrap();
        let mut none = base.clone();
        apply_layer(&mut none, &f0, &end, LAYER_ACTIVE).unwrap();
        let mut max_move = 0f32;
        for (i, bone) in sk.bones.iter().enumerate() {
            assert_eq!(format!("{:?}", none[i]), format!("{:?}", base[i]), "{}: weight 0.001 adds nothing", bone.name);
            let (cf, cb, ce, ch) = (c(&full[i]), c(&base[i]), c(&end[i]), c(&half[i]));
            let dev = cf.iter().zip(&cb).map(|(x, y)| (x - y).abs()).fold(0., f32::max);
            if moving.contains(&bone.name.as_str()) {
                assert!(close16(&cf, &ce, 2e-3), "{}: layer end pose", bone.name);
                max_move = max_move.max(dev);
                let mid = ch.iter().zip(cb.iter().zip(&ce)).all(|(h, (b, e))| *h >= b.min(*e) - 2e-3 && *h <= b.max(*e) + 2e-3);
                assert!(mid, "{}: weight 0.5 between", bone.name);
            } else {
                assert!(dev < 2e-4, "{}: unchanged ({dev})", bone.name);
            }
        }
        println!("largest local matrix change on the left arm at weight 1: {max_move}");
        assert!(max_move > 0.05, "the shield arm moves");
    }

    fn fixture_unit_cursor(units: &mut crate::map_units::UnitRegistry) -> u64 {
        let mut cursor = 0;
        let _ = units.events_since(&mut cursor);
        cursor
    }

    fn held_for_ticks() -> Held {
        let mut h = Held::load(installed_root()).unwrap();
        // Earlier tests can leave attacks in the shared ring. Subscribe once, before this fixture's first tick.
        h.unit_cursor = crate::map_units::with_units(fixture_unit_cursor);
        h
    }

    #[test]
    fn fixture_cursor_skips_old_attacks_and_delivers_new_once() {
        use crate::map_units::{UnitKind, UnitRegistry};
        let mut units = UnitRegistry::new();
        let kind = units.add_kind(UnitKind::hell_bovine());
        let attacker = units.spawn(kind, [0.; 3], 0.);
        units.player_attacked(attacker, 0., true, [0.; 3]);
        let mut cursor = fixture_unit_cursor(&mut units);
        let mut other = 0;
        assert_eq!(blows_of(&units.events_since(&mut other)), [Blow { attacker, monstats: "hellbovine".into(), melee: true }]);
        units.player_attacked(attacker, 0., false, [0.; 3]);
        let blows = blows_of(&units.events_since(&mut cursor));
        assert_eq!(blows, [Blow { attacker, monstats: "hellbovine".into(), melee: false }]);
        assert!(units.events_since(&mut cursor).is_empty());
    }

    /// Installed end to end: the short sword + buckler set gives the Sorceress actor the layer at the buckler's
    /// defaultEnabledWeight 1.0; the drawn pose key carries it; the left arm world differs from the pose
    /// without it, the right arm does not; running ramps it to 0 over 0.25 s (the run clip event) and the
    /// key loses it; D2R_WEAPONCAST_LAYER is read at the switch.
    #[test]
    #[ignore = "ticks installed avatars with the short sword and buckler (D2R_GAME_FILES)"]
    fn installed_shield_layer_end_to_end() {
        let _class = class_test_lock();
        let mut src = source();
        let mut a = Avatars::load(&mut src).unwrap();
        let mut h = held_for_ticks();
        h.pending = Some(set_index("short_sword_buckler").unwrap());
        h.tick(&mut a, 0.);
        let buc = h.loaded["buc"].as_ref().unwrap();
        assert_eq!([buc.local[0], buc.local[5], buc.local[10], buc.local[12], buc.local[13], buc.local[14]], [0.9, 0.9, 0.9, 0.1, 0., -0.05], "buckler: the Sorceress class override replaces the slot 7 default");
        let l = a.actor(AvatarId::Sorceress).equipment_layer.clone().expect("layer on the actor");
        assert_eq!((l.clip.as_str(), l.default, l.current), ("1hs_additive_shield", 1., 1.));
        let dt = 1. / 60.;
        for _ in 0..10 {
            a.set_player([0.; 3], false, dt);
        }
        let act = a.actor(AvatarId::Sorceress);
        let k = act.pose_key_now().unwrap();
        println!("idle key {k:?}");
        let (lc, lt, lw) = k.equipment_layer.clone().expect("layer in the key");
        assert_eq!((lc.as_str(), lw), ("1hs_additive_shield", 1.));
        assert!((lt - 1. / 30.).abs() < 1e-5, "{lt}");
        let with = act.set().pose_matrices_key(&k).unwrap();
        let without = act.set().pose_matrices_key(&crate::map_actor::PoseKey { equipment_layer: None, ..k.clone() }).unwrap();
        let world = |p: &d2r_animation::Pose, n: &str| p.world[act.set().bone_index(n).unwrap()];
        let dev = |n: &str| world(&with, n).iter().zip(&world(&without, n)).map(|(x, y)| (x - y).abs()).fold(0., f32::max);
        println!("world change: L_Wrist {} shield_attach {} R_Wrist {}", dev("L_Wrist"), dev("shield_attach"), dev("R_Wrist"));
        assert!(dev("L_Wrist") > 0.01 && dev("shield_attach") > 0.01);
        assert!(dev("R_Wrist") < 1e-4);
        let mut ws = vec![];
        for _ in 0..30 {
            a.set_player([0.; 3], true, dt);
            ws.push(a.actor(AvatarId::Sorceress).equipment_layer.as_ref().unwrap().current);
        }
        println!("run weights {ws:?}");
        assert_eq!(ws[0], 1.);
        assert!((ws[1] - (1. - 4. * dt)).abs() < 1e-5, "{}", ws[1]);
        assert_eq!(*ws.last().unwrap(), 0.);
        assert_eq!(a.actor(AvatarId::Sorceress).pose_key_now().unwrap().equipment_layer, None);
        h.pending = Some(set_index("short_sword").unwrap());
        h.tick(&mut a, 0.);
        assert!(a.actor(AvatarId::Sorceress).equipment_layer.is_none(), "no shield: no layer");
    }
    /// Installed end to end: every 1h class with the buckler (hth = shield only, 1hs = short
    /// sword / wand, 1ht = javelin). Each set has the class, the buckler's class override, the layer at weight 1
    /// at idle (shield_attach moved), a stand cast on the class's cast clip with the cast event lowering the layer
    /// to 0 (0..0.5 s, 0.1 s blends) and back to 1 after it, and a run + cast (runcast) with both layers.
    #[test]
    #[ignore = "ticks installed avatars through shield sets and casting clips (D2R_GAME_FILES)"]
    fn installed_one_hand_shield_sets() {
        let _class = class_test_lock();
        let mut src = source();
        let mut a = Avatars::load(&mut src).unwrap();
        let mut h = held_for_ticks();
        let dt = 1. / 60.;
        let mut z = 0f32;
        for (set, t) in [("buckler", "hth"), ("short_sword_buckler", "1hs"), ("wand_buckler", "1hs"), ("javelin_buckler", "1ht")] {
            h.pending = Some(set_index(set).unwrap());
            h.tick(&mut a, 0.);
            assert_eq!(weapon_class().token(), t, "{set}");
            let buc = h.loaded["buc"].as_ref().unwrap();
            assert_eq!([buc.local[0], buc.local[12], buc.local[14]], [0.9, 0.1, -0.05], "{set}: buckler class override");
            let l = a.actor(AvatarId::Sorceress).equipment_layer.clone().expect("layer on the actor");
            assert_eq!((l.clip.as_str(), l.current), ("1hs_additive_shield", 1.), "{set}");
            for _ in 0..10 {
                a.set_player([0., 0., z], false, dt);
            }
            let act = a.actor(AvatarId::Sorceress);
            let k = act.pose_key_now().unwrap();
            assert_eq!((k.clip.as_str(), k.equipment_layer.as_ref().map(|l| l.2)), (format!("{t}_neutral").as_str(), Some(1.)), "{set}: idle");
            let with = act.set().pose_matrices_key(&k).unwrap();
            let without = act.set().pose_matrices_key(&crate::map_actor::PoseKey { equipment_layer: None, ..k.clone() }).unwrap();
            let bone = act.set().bone_index("shield_attach").unwrap();
            let moved = with.world[bone].iter().zip(&without.world[bone]).map(|(x, y)| (x - y).abs()).fold(0., f32::max);
            assert!(moved > 0.01, "{set}: shield_attach moved {moved}");
            // Stand cast: the class's cast clip; the cast event lowers the layer over 0.1 s and raises it after 0.5 s.
            let _ = a.cast(36, [0., 0., z], [0., 0., z + 30.]);
            let mut ws = vec![];
            for i in 0..60 {
                a.set_player([0., 0., z], false, dt);
                let act = a.actor(AvatarId::Sorceress);
                if i == 2 {
                    assert_eq!(act.pose_key_now().unwrap().clip, format!("{t}_cast"), "{set}: stand cast clip");
                }
                ws.push(act.equipment_layer.as_ref().unwrap().current);
            }
            assert_eq!(ws[12], 0., "{set}: lowered by 0.2 s {ws:?}");
            assert_eq!(ws[59], 1., "{set}: raised again by 1 s {ws:?}");
            assert!(!a.busy(), "{set}: cast finished");
            // Run + cast: runcast's mix as the base pose, the equipment layer on top.
            let speed = a.speed_hd_per_s(true);
            for _ in 0..30 {
                z += speed * dt;
                a.set_player([0., 0., z], true, dt);
            }
            let _ = a.cast(36, [0., 0., z], [30., 0., z]);
            assert!(a.runcast_running(), "{set}: run + cast while running");
            z += speed * dt;
            a.set_player([0., 0., z], true, dt);
            let act = a.actor(AvatarId::Sorceress);
            let k = act.pose_key_now().unwrap();
            assert_eq!((k.clip.clone(), k.run_cast_layer.as_ref().map(|l| l.run.clone())), (format!("{t}_cast"), Some(format!("{t}_run"))), "{set}: run + cast pair");
            act.set().pose_matrices_key(&k).unwrap();
            for _ in 0..120 {
                a.set_player([0., 0., z], false, dt);
            }
            assert!(!a.busy(), "{set}: run + cast finished");
            println!("{set}: class {t}; shield_attach idle layer change {moved:.4}; stand cast weights 0.1 s {:.3} 0.2 s {:.3} 0.6 s {:.3} 1 s {:.3}; run + cast {t}_cast over {t}_run", ws[5], ws[12], ws[36], ws[59]);
        }
    }

    /// A blow starts `<class>_gethit` for every set (all 14), holds casts and the set switch
    /// while it plays, is skipped during a cast and during a get-hit, and returns to the class idle.
    #[test]
    #[ignore = "ticks installed avatars through hit reactions for every item set (D2R_GAME_FILES)"]
    fn installed_player_gethit() {
        let _class = class_test_lock();
        let mut src = source();
        let mut a = Avatars::load(&mut src).unwrap();
        let mut h = held_for_ticks();
        let dt = 1. / 60.;
        let blow = Blow { attacker: 7, monstats: "zombie1".into(), melee: true };
        let mut z = 0f32;
        for set in SETS {
            h.pending = Some(set_index(set.name).unwrap());
            h.tick(&mut a, 0.);
            let t = weapon_class().token();
            for _ in 0..30 {
                a.set_player([0., 0., z], false, dt);
            }
            let n = h.gethits;
            h.on_blows(&mut a, &[blow.clone()]);
            assert_eq!(h.gethits, n + 1, "{}: started", set.name);
            let act = a.actor(AvatarId::Sorceress);
            assert_eq!(act.action(), Some(format!("{t}_gethit").as_str()), "{}", set.name);
            let fade = act.fade_now().map(|(c, _, s)| (c.to_string(), s));
            assert!(a.busy(), "{}: busy", set.name);
            assert!(matches!(a.cast(36, [0., 0., z], [0., 0., z + 30.]), crate::map_avatar::CastOutcome::Withheld { .. }), "{}: cast held", set.name);
            let skipped = h.gethit_skipped;
            h.on_blows(&mut a, &[blow.clone()]);
            assert_eq!(h.gethit_skipped, skipped + 1, "{}: a blow during the get-hit is skipped", set.name);
            let d = a.actor(AvatarId::Sorceress).set().duration(&format!("{t}_gethit")).unwrap();
            let mut frames = 0;
            for i in 0..240 {
                a.set_player([0., 0., z], false, dt);
                if i == 2 {
                    assert_eq!(a.actor(AvatarId::Sorceress).pose_key_now().unwrap().clip, format!("{t}_gethit"), "{}: drawn", set.name);
                }
                if !a.busy() {
                    frames = i + 1;
                    break;
                }
            }
            assert!(frames > 0, "{}: get-hit ended", set.name);
            for _ in 0..30 {
                a.set_player([0., 0., z], false, dt);
            }
            assert_eq!(a.actor(AvatarId::Sorceress).pose_key_now().unwrap().clip, format!("{t}_neutral"), "{}: back to idle", set.name);
            // A blow during a stand cast is skipped (HOST POLICY: not interrupted).
            let _ = a.cast(36, [0., 0., z], [0., 0., z + 30.]); // no effect registered in a unit test: the clip plays
            assert_eq!(a.actor(AvatarId::Sorceress).action(), Some(format!("{t}_cast").as_str()), "{}: cast clip", set.name);
            let skipped = h.gethit_skipped;
            h.on_blows(&mut a, &[blow.clone()]);
            assert_eq!(h.gethit_skipped, skipped + 1, "{}: skipped during the cast", set.name);
            for _ in 0..120 {
                a.set_player([0., 0., z], false, dt);
            }
            assert!(!a.busy(), "{}: cast finished", set.name);
            // A blow while running starts the get-hit too (the host then holds movement).
            let speed = a.speed_hd_per_s(true);
            for _ in 0..30 {
                z += speed * dt;
                a.set_player([0., 0., z], true, dt);
            }
            h.on_blows(&mut a, &[blow.clone()]);
            assert!(a.holds_movement(), "{}: running blow holds movement", set.name);
            a.set_player([0., 0., z], false, dt);
            assert_eq!(a.actor(AvatarId::Sorceress).pose_key_now().unwrap().clip, format!("{t}_gethit"), "{}: running get-hit drawn", set.name);
            for _ in 0..240 {
                a.set_player([0., 0., z], false, dt);
            }
            assert!(!a.busy(), "{}: running get-hit ended", set.name);
            println!("{}: class {t}: {t}_gethit {d:.4} s, held {frames} frames at 60 fps; body fade in {fade:?}", set.name);
        }
    }

    #[test]
    fn item_rig_pose_key_skip_and_invalidation() {
        let base = ItemPoseKey::new("1hs_neutral", 0.25, None, (1, 1));
        assert_eq!(base, ItemPoseKey::new("1hs_neutral", 0.25, None, (1, 1)));
        assert_ne!(base, ItemPoseKey::new("1hs_neutral", 0.2501, None, (1, 1)));
        assert_ne!(base, ItemPoseKey::new("1hs_run", 0.25, None, (1, 1)));
        assert_ne!(base, ItemPoseKey::new("1hs_neutral", 0.25, Some(&("1hs_run".into(), 0.1, 0.5)), (1, 1)));
        // Device rebind or copy changes instance_id / bind_epoch and forces re-upload.
        assert_ne!(base, ItemPoseKey::new("1hs_neutral", 0.25, None, (1, 2)));
        assert_ne!(base, ItemPoseKey::new("1hs_neutral", 0.25, None, (2, 1)));
    }

    #[test]
    fn weapon_shared_bank_key_distinguishes_tint_and_mode() {
        let green = [0x11u8; 32];
        let blue = [0x22u8; 32];
        let k_plain_a = WeaponSharedKey { tint: None, mode: None };
        let k_plain_b = WeaponSharedKey { tint: None, mode: None };
        let k_green = WeaponSharedKey { tint: Some(&green), mode: None };
        let k_blue = WeaponSharedKey { tint: Some(&blue), mode: None };
        let k_eth = WeaponSharedKey { tint: None, mode: Some(1) };
        let k_green_eth = WeaponSharedKey { tint: Some(&green), mode: Some(1) };
        assert_eq!(k_plain_a, k_plain_b);
        assert_ne!(k_plain_a, k_green);
        assert_ne!(k_green, k_blue);
        assert_ne!(k_plain_a, k_eth);
        assert_ne!(k_green, k_green_eth);
    }
}
