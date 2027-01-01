//! The other player units of the connected world.
//!
//! The client's movement lane hands every other player unit of the frame to the world
//! ([`OtherPlayer`], `WorldFrameHost::set_other_players`): its class, its worn items, its interpolated
//! ground position and its pose. This module draws them like the local hero:
//!
//! - **Look**: the worn items (items.txt code, body location) go through the statstring component rule of the
//!   character select (`frontend_hero::gfx`: `worn_components`, `decode_appearance`) to the part
//!   variants, the held item units and the weapon family; `resolve_hero` gives the entity, the definition and
//!   the item sockets. One look is loaded once on a loader thread (no frame stall) and shared by every unit that
//!   shows it: one [`ActorSet`] behind an `Arc` (`PlayerActor::new_shared`), one
//!   [`ModelInstances`] per held item unit drawn with every instance, textures through the per-device view
//!   cache (`payload_views`).
//! - **Clips**: the generic plrmode states of the weapon family (`locomotion::family_clips`; a state
//!   without that family plays its `hth` clip, HYPOTHESIS), the locomotion rate rule of the local hero
//!   (`apply_hero_motion`), the death clip (DT) once, then the dead clip (DD) held. A corpse is a dead unit.
//! - **Units**: one actor per (unit id, generation); a new generation (a new 0x59 of the id) is a new actor. An id
//!   absent from the frame retires its actor. A corpse takes the facing of its player when it first draws
//!   (HYPOTHESIS: the original corpse facing is UNRESOLVED).
//!
//! The helm (slot 0) at the head socket, and skinned held items (the bow, the crossbow) posed per
//! look by the viewer's item rig (`equip::skinned_item`). The flail (two Barbarian table rows, the dual
//! families) stays WITHHELD. Off switch: `D2R_CLIENT_OTHERS=0`.
//!
//! - a unit's skinned held item draws from its own copy of the item set (`ModelInstances::copy`: own vertex
//!   buffers for its pose, the template's index buffers and the uploaded textures shared);
//! - the worn colours (`equip::tint`): a coloured held item or helm draws from a copy per colour with the
//!   key-112 program, the body armor's colour draws on the armor parts with key 104 (`BodyTint`);
//! - a look loads its locomotion and death clips first; the loader thread adds the action clips when its request
//!   queue is empty (`Look::actions_now`; `D2R_CLIENT_LATE_ACTIONS=0` loads them with the look).
//!   clientwip int merge: equip's late clips run on clientmove's second stage
//!   (`Loader::actions`, a second set over the same meshes and textures, the unit takes it while it plays
//!   no action); equip's in-place `ActorSet::add_clips` stays for its own tests.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use d2r_assets::source::{AssetSource, ExtractedFolder};
use serde_json::Value;

use crate::classes::{PLRMODE_TXT, hero_classes};
use crate::frontend_hero::gfx::{Items, decode_appearance, spec_from_appearance};
use crate::frontend_hero::{HeldItem, resolve_hero};
use crate::locomotion::{FamilyClips, Locomotion, family_clips};
use crate::map_actor::{AcceptedGroundLeg, ActorSet, GroundLegId, ModelInstances, PlayerActor, TerrainWindows, actor_world, owner_pose};
use crate::map_avatar::excel_rows;
use crate::map_environment::MapEnvironment;
use crate::map_standard::{StandardPipeline, StandardWindow};
use crate::map_terrain::BankRing;
use crate::standard_rock_component::AuthoredFrame;
use crate::world_frame::{OtherPlayer, OtherPlayerPose};

#[path = "others_equip.rs"]
mod equip; // Skill actions on a drawn unit
#[path = "others_whirlwind.rs"]
mod whirlwind;
mod world_trophy;
pub use equip::prepare_equip;
#[path = "others_cast.rs"]
mod cast; // Other players' casts (pose and read-only anchors)
#[path = "others_war_cry.rs"]
mod war_cry;
#[path = "others_fitted_body.rs"]
pub mod fitted_body;
#[path = "others_peer_overhead.rs"]
mod peer_overhead;
pub(super) use peer_overhead::PeerOverhead;
#[cfg(test)]
#[path = "others_peer_overhead_tests.rs"]
mod peer_overhead_tests;
pub use cast::{CastPlay, OtherCastAnchor};

pub const ENV: &str = "D2R_CLIENT_OTHERS";
const RING_BANKS: u32 = 128;

/// Whether other player units are drawn (default on).
pub fn on() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0")
}

/// Reuse the existing body `ActorSet` and live `PlayerActor`
/// (GPU buffers, hair, shadow caster, light state) when only held items or weapon-family clips change on the same
/// hero body (`D2R_FAST_WEAPON_SWAP=0` restores full actor recreation).
pub fn fast_weapon_swap_on() -> bool {
    std::env::var("D2R_FAST_WEAPON_SWAP").map_or(true, |v| v.trim() != "0")
}

/// A loaded look: the shared set, its clips and its held items.
pub struct Look {
    pub key: String,
    /// Body-only identity (`class + armor variants + helm`): two looks with the same `body_key` share
    /// identical body/hair/skin meshes and textures, differing only in held weapons and weapon-family clips.
    pub body_key: String,
    pub set: Arc<ActorSet>,
    pub states: Arc<Value>,
    pub clips: FamilyClips,
    pub items: Vec<HeldItem>,
    pub family: String,
    /// The class's run-stop states (`locomotion::stops`; None = withheld, noted).
    pub stops: Option<crate::locomotion::Stops>,
    /// The generic action clips and the class skills' clips of the family.
    pub actions: crate::equip::Actions,
    /// Whether `set` holds the action clips. A look is drawn as soon as its locomotion set loaded;
    /// the loader then adds the action clips (`Loader::actions`, same meshes and textures) and the units take
    /// the second look while they play no action.
    pub actions_ready: bool,
    /// The actions a look draws with until its action clips arrived (notes and modes,
    /// no clips; `actions_now`).
    pub early: crate::equip::Actions,
}

impl Look {
    /// The actions whose clips are loaded now.
    pub fn actions_now(&self) -> &crate::equip::Actions {
        if self.actions_ready { &self.actions } else { &self.early }
    }
    /// Whether the look's action clips are loaded (clientmove's second stage).
    pub fn actions_settled(&self) -> bool {
        self.actions_ready
    }
    fn row(&self, m: crate::locomotion::Locomotion) -> Option<&(crate::locomotion::Locomotion, String, String)> {
        self.clips.loco.iter().find(|r| r.0 == m)
    }
    fn neutral(&self) -> Option<&(crate::locomotion::Locomotion, String, String)> {
        self.row(crate::locomotion::Locomotion::Neutral).or_else(|| self.clips.loco.first())
    }
}

/// The request key of a unit's look (class and sorted worn list).
pub fn request_key(class: u8, worn: &[(String, String)]) -> String {
    let mut w: Vec<String> = worn.iter().map(|(c, l)| format!("{c}@{l}")).collect();
    w.sort();
    format!("{class} {}", w.join(","))
}

// Compare only the sorted hand slots from request_key. A pending armor
// or helm change does not prevent the resident weapon from playing its clip.
fn requested_hands(key: &str) -> impl Iterator<Item = &str> {
    let worn = key.split_once(' ').map_or("", |(_, worn)| worn);
    worn.split(',').filter(|item| item.ends_with("@rarm") || item.ends_with("@larm"))
}

/// What the loader thread returns for one request.
struct Loaded {
    request: String,
    look: Result<Arc<Look>, String>,
    /// Item units loaded for the first time (shared by every later look).
    models: Vec<(String, Result<ModelInstances, String>, usize)>,
    item_rigs: Vec<(String, Vec<crate::weaponcast::ItemRig>)>, // Skinned held items
    held_shadow_inputs: Vec<(String, Result<crate::held_casters::HeldInputs, String>)>, // Held item caster inputs
}

/// The loader's installed tables and caches (loader thread only).
struct Loader {
    source: ExtractedFolder,
    items: Items,
    classes: Vec<crate::classes::HeroClass>,
    plrmode: Vec<BTreeMap<String, String>>,
    /// appearance key -> look (two worn lists with one appearance share one look).
    looks: BTreeMap<String, Arc<Look>>,
    /// Body-only key -> base `ActorSet` so weapon-family changes reuse meshes/textures/hair/skin.
    body_sets: BTreeMap<String, Arc<ActorSet>>,
    units: BTreeSet<String>,
    skills: crate::equip::SkillModes,
    /// Clip names per installed animation bundle (None = unreadable), read once per bundle.
    bundles: BTreeMap<String, Option<BTreeSet<String>>>,
    item_rigs: Vec<(String, Vec<crate::weaponcast::ItemRig>)>, // Skinned held items to send
    held_shadow_inputs: Vec<(String, Result<crate::held_casters::HeldInputs, String>)>, // Held item caster inputs to send
    /// Action clips load after the look (clientmove's second stage); false loads both
    /// stages at once (`D2R_CLIENT_LATE_ACTIONS=0`).
    late: bool,
}

impl Loader {
    fn open(root: &Path) -> Result<Self, String> {
        let mut source = ExtractedFolder::new(root.join(".local/extracted")).map_err(|e| e.to_string())?;
        let items = Items::load(&mut source)?;
        let classes = hero_classes(&mut source)?;
        let plrmode = excel_rows(&mut source, PLRMODE_TXT).map_err(|e| e.to_string())?;
        let skills = crate::equip::SkillModes::from_rows(&excel_rows(&mut source, crate::map_avatar::SKILLS_TXT).map_err(|e| e.to_string())?);
        Ok(Self { source, items, classes, plrmode, looks: BTreeMap::new(), body_sets: BTreeMap::new(), units: BTreeSet::new(), skills, bundles: BTreeMap::new(), item_rigs: vec![], held_shadow_inputs: vec![], late: false })
    }

    /// The clip names of the animation bundle beside `skeleton` (`<dir>/animation/combined.animations`), cached.
    fn bundle_names(&mut self, skeleton: &str) -> Option<BTreeSet<String>> {
        let parent = d2r_assets::actor::skeleton_parent_dir(skeleton)?;
        let path = format!("{parent}/animation/combined.animations");
        if !self.bundles.contains_key(&path) {
            let names = self.source.read(&path).ok().and_then(|b| {
                let mut r = d2r_assets::gr2::Reader::new(b.bytes()).ok()?;
                d2r_animation::decode::animation_names(&mut r).ok()
            });
            self.bundles.insert(path.clone(), names.map(|n| n.into_iter().collect()));
        }
        self.bundles.get(&path).cloned().flatten()
    }

    /// Both stages at once (the batch and the tests): the locomotion look, then its action clips.
    fn load(&mut self, class: u8, worn: &[(String, String)]) -> (Result<Arc<Look>, String>, Vec<(String, Result<ModelInstances, String>, usize)>) {
        let (look, models) = self.load_loco(class, worn);
        let look = look.map(|l| match self.actions(&l) {
            Ok(full) => full,
            Err(e) => {
                eprintln!("world other player look {} actions WITHHELD ({e})", l.key);
                l
            }
        });
        (look, models)
    }

    /// The action clips of `look` added to its set (meshes, textures shared): the drawn look of the second stage.
    fn actions(&mut self, look: &Arc<Look>) -> Result<Arc<Look>, String> {
        if look.actions_ready {
            return Ok(look.clone());
        }
        if let Some(l) = self.looks.get(&look.key).filter(|l| l.actions_ready) {
            return Ok(l.clone());
        }
        let started = std::time::Instant::now();
        let optional = look.actions.clips();
        let optional: Vec<&str> = optional.iter().map(String::as_str).collect();
        let (set, missing) = look.set.with_clips(&mut self.source, &optional).map_err(|e| e.to_string())?;
        let mut actions = look.actions.clone();
        let noted = actions.notes.len();
        for m in missing.keys() {
            actions.drop_clip(m);
        }
        for n in &actions.notes[noted..] {
            eprintln!("world other player look {}: {n}", look.key);
        }
        println!("world other player look {}: action clips added in {:.2} s ({} action modes, {} skill clips)", look.key, started.elapsed().as_secs_f32(), actions.modes.len(), actions.skills.len());
        let full = Arc::new(Look { key: look.key.clone(), body_key: look.body_key.clone(), set: Arc::new(set), states: look.states.clone(), clips: look.clips.clone(), items: look.items.clone(), family: look.family.clone(), stops: look.stops.clone(), actions, actions_ready: true, early: look.early.clone() });
        self.looks.insert(full.key.clone(), full.clone());
        Ok(full)
    }

    /// The first stage: the look with its locomotion, death and dead clips (drawable; actions follow).
    fn load_loco(&mut self, class: u8, worn: &[(String, String)]) -> (Result<Arc<Look>, String>, Vec<(String, Result<ModelInstances, String>, usize)>) {
        let mut models = Vec::new();
        let started = std::time::Instant::now();
        let look = (|| -> Result<Arc<Look>, String> {
            let row = self.classes.get(usize::from(class)).ok_or_else(|| format!("installed class row {class} unavailable"))?.clone();
            let mut a = decode_worn_resilient(&self.items, &row.name, worn)?;
            let base_wclass = self.items.base_wclass
                .get(&row.name.to_ascii_lowercase())
                .cloned()
                .unwrap_or_else(|| "hth".to_string());
            let keys_for = |a: &crate::frontend_hero::gfx::Appearance| {
                let head_key = a.head.as_ref().filter(|_| crate::equip::helm_on());
                let body_key = format!("{} {:?} {:?}", row.name, a.variants, head_key);
                let trophy = world_trophy::confirmed(class, &self.items, worn, &a.held);
                let mut key = format!("{} {:?} {:?} {} {:?}", row.name, a.variants, a.held, a.family, head_key);
                // A confirmed attachment must not share a cached look or rig with a graphic alias.
                if trophy {
                    key.push_str(" trophy@6");
                }
                (body_key, trophy, key)
            };
            let (mut body_key, mut trophy, mut key) = keys_for(&a);
            if let Some(l) = self.looks.get(&key) {
                return Ok(l.clone());
            }
            let spec = spec_from_appearance(&row.name, &a);
            let mut hero = match resolve_hero(&mut self.source, &self.classes, &spec) {
                Ok(h) => h,
                Err(e) if !a.held.is_empty() || a.family != base_wclass => {
                    eprintln!("world other player look {key}: resolve_hero fallback to unarmed ({e})");
                    a.held.clear();
                    a.head = None;
                    a.family = base_wclass;
                    (body_key, trophy, key) = keys_for(&a);
                    if let Some(l) = self.looks.get(&key) {
                        return Ok(l.clone());
                    }
                    resolve_hero(&mut self.source, &self.classes, &spec_from_appearance(&row.name, &a))?
                }
                Err(e) => return Err(e),
            };
            let dress = if crate::equip::helm_on() { crate::equip::dress(&mut self.source, &mut hero, a.head.as_deref()) } else { vec![] };
            let machine = self.source.read(&hero.definition.state_machine).map_err(|e| format!("{}: {e}", hero.definition.state_machine))?;
            let states: Value = serde_json::from_slice(machine.bytes()).map_err(|e| e.to_string())?;
            let mut clips = family_clips(&states, &self.plrmode, &a.family);
            let hth = family_clips(&states, &self.plrmode, "hth");
            let mut actions = crate::equip::actions(&states, &self.plrmode, &self.skills, &row.code, &a.family);
            actions.notes.extend(dress);
            let entity = self.source.read(&hero.entity).map_err(|e| format!("{}: {e}", hero.entity))?.bytes().to_vec();
            let stops = crate::locomotion::stops(&states, &self.plrmode)
                .map(|s| s.with_traversal(&states, crate::locomotion::Traversal::of_entity_bytes(&entity)))
                .map_err(|e| clips.notes.push(format!("run stop withheld ({e})")))
                .ok();
            // A family clip the installed bundle lacks takes its hth clip before the set loads, so the
            // set (meshes, textures, clips) loads once; the retry below stays for an unreadable name list.
            if let Some(names) = self.bundle_names(&hero.definition.skeleton) {
                let wanted: Vec<String> = clips.loco.iter().map(|r| r.2.clone()).chain(clips.death.iter().chain(&clips.dead).map(|c| c.1.clone())).collect();
                for missing in wanted.iter().filter(|c| !names.contains(*c)) {
                    hth_replace(&mut clips, &hth, missing);
                }
            }
            // A family clip the state machine binds but the install lacks (Sorceress 1hs_dead) takes the hth clip of
            // the same mode (HYPOTHESIS; noted), then the load is retried.
            let set = loop {
                let mut list: Vec<&str> = clips.loco.iter().map(|r| r.2.as_str()).collect();
                list.extend(clips.death.iter().chain(&clips.dead).map(|c| c.1.as_str()));
                // The run-stop clips of this look's run (those the bundle holds).
                let wanted = stops.as_ref().map(|s| s.clips_for(&list)).unwrap_or_default();
                let stop_clips = crate::locomotion::bundle_clips(&mut self.source, &hero.definition.skeleton, wanted);
                list.extend(stop_clips.iter().map(String::as_str));
                list.sort();
                list.dedup();
                if list.is_empty() {
                    return Err(format!("{key}: no locomotion clip ({})", clips.notes.join("; ")));
                }
                // The action clips follow in the second stage (Loader::actions).
                // When this hero body (class + armor variants + helm) is already loaded, reuse its
                // meshes/textures/hair/skin via `with_clips` instead of reloading the whole hero from storage.
                let loaded: Result<ActorSet, String> = if fast_weapon_swap_on()
                    && let Some(base) = self.body_sets.get(&body_key)
                {
                    base.with_clips(&mut self.source, &list).map_err(|e| e.to_string()).and_then(|(s, missing)| {
                        if let Some((clip, _)) = missing.into_iter().next() {
                            Err(format!("Source animation not found: {clip}"))
                        } else {
                            Ok(s)
                        }
                    })
                } else {
                    ActorSet::load_selected(&mut self.source, &hero.entity, &entity, "others", &hero.definition, &list, 0)
                        .map_err(|e| e.to_string())
                };
                match loaded {
                    Ok(set) => break set,
                    Err(e) => {
                        let e = e.to_string();
                        const MISSING: &str = "Source animation not found: ";
                        let missing = e.find(MISSING).map(|at| e[at + MISSING.len()..].trim().to_string());
                        if !missing.is_some_and(|m| hth_replace(&mut clips, &hth, &m)) {
                            return Err(format!("{key}: {e}"));
                        }
                    }
                }
            };
            let set = Arc::new(set);
            self.body_sets.entry(body_key.clone()).or_insert_with(|| set.clone());
            for n in clips.notes.iter().chain(&actions.notes) {
                eprintln!("world other player look {key}: {n}");
            }
            for item in &mut hero.items {
                // Only items declaring PlayerAttachedItemAnimationComponent load per-look item rigs; bind-pose items (helms, grimoires) share one static unit.
                let unit_bytes = self.source.read(&item.unit).ok().map(|b| b.bytes().to_vec());
                let has_item_anim = unit_bytes.as_deref().is_none_or(crate::equip::has_player_item_animation);
                let skin = crate::equip::skin_key(&item.unit, &key);
                if item.slot != 0 && has_item_anim && !self.units.contains(&item.unit) && !self.units.contains(&skin) {
                    let rig = world_trophy::rig_slot(&mut self.source, &entity, item, trophy).and_then(|slot| {
                        crate::equip::skinned_item(&mut self.source, &item.unit, &item.models, &a.family, slot, u32::from(class))
                    });
                    match rig {
                        Ok(None) => {}
                        Ok(Some((m, rigs))) => {
                            self.units.insert(skin.clone());
                            models.push((skin.clone(), Ok(m), item.models.len()));
                            self.held_shadow_inputs.push((skin.clone(), crate::held_casters::read_inputs(&mut self.source, &item.unit, &item.models)));
                            self.item_rigs.push((skin, rigs));
                            continue;
                        }
                        Err(e) => {
                            self.units.insert(skin.clone());
                            models.push((skin, Err(e), item.models.len()));
                            continue;
                        }
                    }
                }
                if self.units.insert(item.unit.clone()) {
                    let paths: Vec<&str> = item.models.iter().map(String::as_str).collect();
                    let layer_owned = unit_bytes.as_deref().map(crate::equip::item_unit_layers).unwrap_or_default();
                    let layers: Vec<(&str, u32)> = layer_owned.iter().map(|(p, m)| (p.as_str(), *m)).collect();
                    let bind: &[&str] = if item.slot == 0 || !has_item_anim { &paths } else { &[] };
                    self.held_shadow_inputs.push((item.unit.clone(), crate::held_casters::read_inputs(&mut self.source, &item.unit, &item.models)));
                    models.push((item.unit.clone(), ModelInstances::load_layers_with_worn_masks(&mut self.source, &paths, bind, &crate::map_actor::Posed::new(), &layers, true).map_err(|e| e.to_string()), paths.len()));
                }
            }
            let mut list: Vec<&str> = clips.loco.iter().map(|r| r.2.as_str()).chain(clips.death.iter().chain(&clips.dead).map(|c| c.1.as_str())).collect();
            list.sort();
            list.dedup();
            println!("world other player look {key}: clips {list:?}");
            println!("world other player look {key}: locomotion loaded in {:.2} s", started.elapsed().as_secs_f32());
            // The look draws with no actions until the loader added their clips.
            let early = crate::equip::Actions { notes: actions.notes.clone(), mode_of: actions.mode_of.clone(), ..Default::default() };
            let look = Arc::new(Look { key: key.clone(), body_key, set, states: Arc::new(states), clips, items: hero.items, family: a.family, stops, actions, actions_ready: false, early });
            self.looks.insert(key, look.clone());
            Ok(look)
        })();
        (look, models)
    }
}


enum LookState {
    Loading,
    Ready(Arc<Look>),
    Withheld,
}

/// A written leg for the fitted local row in this sample's final actor slice.
/// The caller supplies this row only while ordinary local ground movement owns the pose.
pub struct LocalGroundDelivery<'a> {
    row: &'a OtherPlayer,
    leg: AcceptedGroundLeg,
}

impl<'a> LocalGroundDelivery<'a> {
    pub fn from_written(
        row: &'a OtherPlayer, player: u32, placement_epoch: u64, ground_assignment: u64,
        id: GroundLegId, predecessor: Option<GroundLegId>, reached: bool,
    ) -> Option<Self> {
        if row.id != player || row.generation != 0 || row.corpse_of.is_some()
            || !matches!(row.pose, OtherPlayerPose::Loco(_))
            || (id.player, id.placement_epoch, id.assignment) != (player, placement_epoch, ground_assignment)
        {
            return None;
        }
        // Check the full predecessor before reducing it to the actor's scoped serial.
        if let Some(prev) = predecessor {
            if prev.serial == id.serial || prev != (GroundLegId { serial: prev.serial, ..id }) {
                return None;
            }
        }
        Some(Self { row, leg: AcceptedGroundLeg { id, predecessor: predecessor.map(|p| p.serial), partial: !reached } })
    }
}

struct Unit {
    generation: u32,
    request: String,
    corpse_of: Option<u32>,
    actor: Option<(Arc<Look>, PlayerActor)>,
    /// The pose applied last (Death starts once).
    pose: Option<OtherPlayerPose>,
    ready: bool,
    /// The last cast started on the actor (skill, serial, clip, clip duration s).
    cast: Option<(u32, u32, String, f32)>,
    /// Whether the last cast pose started its clip, even if its actor was since replaced.
    cast_consumed: bool,
    local_war_cry: Option<war_cry::ReleaseMarker>,
    fitted_assignment: Option<u64>,
    spin: whirlwind::FittedSpin,
    /// The last Leap / Leap Attack sequence started on the actor (skill, action serial, land step start s).
    leap_land: Option<(u32, u64, f32)>,
    /// The lift of that sequence (action serial, take-off s, arc).
    leap_arc: Option<(u64, f32, crate::map_actor::leap_arc::LeapArc)>,
}

/// Every other player unit of the connected world (one actor per unit, one look per appearance).
pub struct Others {
    tx: Option<mpsc::Sender<(String, u8, Vec<(String, String)>)>>,
    rx: Option<mpsc::Receiver<Loaded>>,
    looks: BTreeMap<String, LookState>,
    units: BTreeMap<u32, Unit>,
    items: BTreeMap<String, (ModelInstances, usize)>,
    /// The CPU rigs of the skinned held items (key `equip::skin_key`).
    item_rigs: BTreeMap<String, Vec<crate::weaponcast::ItemRig>>,
    /// Held item caster inputs (key = item unit or skinned key), each staged draw key's unit key and
    /// its instances' staged root-0 rows of this frame, and the slice-0 caster buffers.
    held_inputs: BTreeMap<String, crate::held_casters::HeldInputs>,
    held_draws: BTreeMap<String, (String, Vec<Vec<u8>>)>,
    held_shadow_inputs: crate::held_casters::HeldCasters,
    ring: Option<BankRing>,
    ring_frame: u64,
    staged_units: Vec<u32>,
    peer_overheads: peer_overhead::PeerOverheads,
    pub next_spin_owner: Option<crate::world_frame::whirlwind::Assignment>,
    fitted_sample: Option<fitted_body::Body>,
    fitted_stage: Option<fitted_body::Body>,
    staged_items: Vec<String>,
    given: usize,
    /// Actors and item units staged in the last frame.
    pub drawn: [usize; 2],
    /// Worn colours, the item set copies (draw key -> set, models, last frame used) and the
    /// units' body armor colour draws.
    tint: crate::equip::tint::Tint,
    copies: BTreeMap<String, (ModelInstances, usize, u64)>,
    body: BTreeMap<u32, crate::equip::tint::BodyTints>,
    /// The avatar's unit id and its armor part colours (`stage_avatar`).
    avatar: Option<u32>,
    avatar_body: crate::equip::tint::BodyTints,
    /// Each look's first (locomotion) stage as adopted: clip count and texture payload address.
    /// The staged-load test compares the action stage against it (both stages can arrive within one `adopt`).
    first_stage: BTreeMap<String, (usize, usize)>,
    /// Each look's pick half extent (`bounds`), computed once per look.
    pick_half: BTreeMap<String, f32>,
    /// Device owner handed in at the first stage so the loader thread
    /// starts `caster_shared` and `fur_shared` as soon as a look finishes loading.
    warm: Arc<std::sync::OnceLock<(Arc<crate::precise_stage::PreciseOwner>, PathBuf)>>,
    root: PathBuf,
    #[cfg(feature = "map-viewer")]
    holy_shields: BTreeMap<u32, crate::classfx::holy_shield::visual::ShieldPart>,
}

impl Others {
    /// Starts the loader thread over the installed data of `root`.
    pub fn new(root: PathBuf) -> Self {
        let (tx, requests) = mpsc::channel::<(String, u8, Vec<(String, String)>)>();
        let (done, rx) = mpsc::channel::<Loaded>();
        let root_path = root.clone();
        let tint = crate::equip::tint::Tint::new(root.clone());
        let warm: Arc<std::sync::OnceLock<(Arc<crate::precise_stage::PreciseOwner>, PathBuf)>> = Arc::new(std::sync::OnceLock::new());
        let warm_bg = warm.clone();
        let spawned = crate::host_jobs::Builder::new().name("others looks".into()).spawn(move || {
            let mut loader = match Loader::open(&root) {
                Ok(mut l) => {
                    l.late = std::env::var("D2R_CLIENT_LATE_ACTIONS").map_or(true, |v| v.trim() != "0");
                    Some(l)
                }
                Err(e) => {
                    eprintln!("world other players WITHHELD (installed tables: {e})");
                    None
                }
            };
            // Every waiting request gets its locomotion look first; the action clips of the drawn
            // looks follow one at a time while no request waits.
            let mut upgrades: std::collections::VecDeque<(String, Arc<Look>)> = std::collections::VecDeque::new();
            loop {
                let next = if upgrades.is_empty() {
                    match requests.recv() {
                        Ok(r) => Some(r),
                        Err(_) => break,
                    }
                } else {
                    match requests.try_recv() {
                        Ok(r) => Some(r),
                        Err(mpsc::TryRecvError::Empty) => None,
                        Err(mpsc::TryRecvError::Disconnected) => break,
                    }
                };
                let sent = match next {
                    Some((request, class, worn)) => {
                        let (look, models) = match loader.as_mut() {
                            Some(l) if l.late => l.load_loco(class, &worn),
                            Some(l) => l.load(class, &worn), // D2R_CLIENT_LATE_ACTIONS=0, both stages at once
                            None => (Err("installed tables unavailable".to_string()), vec![]),
                        };
                        if let Ok(l) = &look {
                            if !l.actions_ready {
                                upgrades.push_back((request.clone(), l.clone()));
                            }
                            // Warm shared caster, skin and hair pipelines off the frame thread as
                            // soon as a look loads (covers all 6 non-Sorceress connected heroes and peer players).
                            if crate::fur_shared::hair_cache_on()
                                && let Some((owner, wroot)) = warm_bg.get()
                            {
                                crate::caster_shared::start(owner, wroot, l.set.shaders.clone().into_iter().collect(), "others look");
                                crate::fur_shared::start(owner, wroot, crate::fur_shared::Inputs::of(&l.set).into_iter().collect(), "others look");
                            }
                        }
                        let item_rigs = loader.as_mut().map(|l| std::mem::take(&mut l.item_rigs)).unwrap_or_default();
                        let held_shadow_inputs = loader.as_mut().map(|l| std::mem::take(&mut l.held_shadow_inputs)).unwrap_or_default();
                        done.send(Loaded { request, look, models, item_rigs, held_shadow_inputs })
                    }
                    None => {
                        let (Some((request, look)), Some(l)) = (upgrades.pop_front(), loader.as_mut()) else { continue };
                        match l.actions(&look) {
                            Ok(full) => done.send(Loaded { request, look: Ok(full), models: vec![], item_rigs: vec![], held_shadow_inputs: vec![] }),
                            Err(e) => {
                                eprintln!("world other player look {} actions WITHHELD ({e})", look.key);
                                Ok(())
                            }
                        }
                    }
                };
                if sent.is_err() {
                    break;
                }
            }
        });
        let (tx, rx) = match spawned {
            Ok(_) => (Some(tx), Some(rx)),
            Err(e) => {
                eprintln!("world other players WITHHELD (loader thread: {e})");
                (None, None)
            }
        };
        Self { tx, rx, looks: BTreeMap::new(), units: BTreeMap::new(), items: BTreeMap::new(), item_rigs: BTreeMap::new(), held_inputs: BTreeMap::new(), held_draws: BTreeMap::new(), held_shadow_inputs: Default::default(), first_stage: BTreeMap::new(), pick_half: BTreeMap::new(), ring: None, ring_frame: 0, next_spin_owner: None, fitted_sample: None, fitted_stage: None, staged_units: vec![], peer_overheads: Default::default(), staged_items: vec![], given: 0, drawn: [0; 2],
            tint, copies: BTreeMap::new(), body: BTreeMap::new(), avatar: None, avatar_body: Default::default(), warm, root: root_path,
            #[cfg(feature = "map-viewer")]
            holy_shields: BTreeMap::new() }
    }

    /// Hands the scene's device owner to the look loader so newly loaded looks start shared caster,
    /// skin and hair warm-ups off the frame thread (`D2R_HAIR_CACHE=0`: off). Any already-ready look starts now.
    pub fn supply_warm(&mut self, owner: &Arc<crate::precise_stage::PreciseOwner>, root: &Path) {
        if !crate::fur_shared::hair_cache_on() {
            return;
        }
        if self.warm.set((owner.clone(), root.to_path_buf())).is_ok() {
            let mut casters = Vec::new();
            let mut hairs = Vec::new();
            for state in self.looks.values() {
                if let LookState::Ready(l) = state {
                    if let Some(s) = &l.set.shaders {
                        casters.push(s.clone());
                    }
                    if let Some(i) = crate::fur_shared::Inputs::of(&l.set) {
                        hairs.push(i);
                    }
                }
            }
            if !casters.is_empty() {
                crate::caster_shared::start(owner, root, casters, "others ready looks");
            }
            if !hairs.is_empty() {
                crate::fur_shared::start(owner, root, hairs, "others ready looks");
            }
        }
    }

    /// (players given, actors staged) of the last frame.
    pub fn counts(&self) -> [usize; 2] {
        [self.given, self.drawn[0]]
    }

    /// Whether every given player's look finished loading (drawn or withheld).
    pub fn settled(&self) -> bool {
        self.units.values().all(|u| !matches!(self.looks.get(&u.request), Some(LookState::Loading) | None))
    }

    pub fn look_withheld(&self, class: u8, worn: &[(String, String)]) -> bool {
        matches!(self.looks.get(&request_key(class, worn)), Some(LookState::Withheld))
    }

    /// Sends the look of (class, worn) to the loader once; its request key.
    fn request(&mut self, class: u8, worn: &[(String, String)]) -> String {
        let request = request_key(class, worn);
        if !self.looks.contains_key(&request) {
            match self.tx.as_ref().map(|tx| tx.send((request.clone(), class, worn.to_vec()))) {
                Some(Ok(())) => self.looks.insert(request.clone(), LookState::Loading),
                _ => self.looks.insert(request.clone(), LookState::Withheld),
            };
        }
        request
    }

    /// Requests a look before any player shows it, so the loader thread works while the world opens (the batch
    /// requests its looks before `WorldScene::open` and installs this tracker afterwards).
    pub fn prewarm(&mut self, class: u8, worn: &[(String, String)]) {
        self.request(class, worn);
    }

    /// Whether every requested look finished loading (adopts the finished ones first).
    pub fn looks_settled(&mut self) -> bool {
        self.adopt();
        !self.looks.values().any(|s| matches!(s, LookState::Loading))
    }

    /// Drops the parts one at a time and names each first (the batch's exit diagnosis).
    pub fn teardown(self, mark: &mut dyn FnMut(&str)) {
        let Self { tx, rx, looks, units, items, ring, .. } = self;
        mark("others loader channels");
        drop((tx, rx));
        for (id, u) in units {
            mark(&format!("others actor {id}"));
            drop(u);
        }
        mark("others item models");
        drop(items);
        mark("others ring");
        drop(ring);
        mark("others looks");
        drop(looks);
        mark("others dropped");
    }

    fn adopt(&mut self) {
        let Some(rx) = self.rx.as_ref() else { return };
        while let Ok(l) = rx.try_recv() {
            self.item_rigs.extend(l.item_rigs);
            for (unit, inputs) in l.held_shadow_inputs {
                match inputs {
                    Ok(i) => { self.held_inputs.insert(unit, i); }
                    Err(e) => println!("906 others pf held item {unit}: no slice-0 caster ({e})"),
                }
            }
            for (unit, models, n) in l.models {
                match models {
                    Ok(m) => {
                        self.items.insert(unit, (m, n));
                    }
                    // A skinned held item without an item rig of the class (the flail's rows, an unknown family) is
                    // WITHHELD (equip HOOK note): the player draws without it.
                    Err(e) => println!("world other player held item {unit} WITHHELD ({e})"),
                }
            }
            // Only drop a late second-stage upgrade if the request was explicitly
            // Withheld. A fresh request that hit Loader's look cache (e.g. equipping/removing arrows `aqv` or
            // swapping back to a previously-loaded weapon set) returns an already-upgraded `actions_ready == true`
            // look while `self.looks[request]` is still `Loading`; dropping it left the request stuck in `Loading`
            // forever and kept the old weapon slot rendered.
            if l.look.as_ref().is_ok_and(|n| n.actions_ready) && matches!(self.looks.get(&l.request), Some(LookState::Withheld)) {
                continue; // The second stage of a look that was withheld meanwhile
            }
            if let Some(look) = l.look.as_ref().ok().filter(|n| !n.actions_ready) {
                // The first stage, recorded where it is adopted
                self.first_stage.insert(l.request.clone(), (look.set.clip_count(), Arc::as_ptr(&look.set.textures) as usize));
            }
            let state = match l.look {
                Ok(look) => LookState::Ready(look),
                Err(e) => {
                    eprintln!("world other player look {} WITHHELD ({e})", l.request);
                    LookState::Withheld
                }
            };
            self.looks.insert(l.request, state);
        }
    }

    /// This frame's other players (plan HD): adopt finished looks, request new ones, place and pose the actors.
    pub fn sample(&mut self, players: &[OtherPlayer], floor: &dyn Fn(f32, f32) -> Option<f32>, dt: f32) {
        self.sample_with_local_ground(players, floor, dt, None);
    }

    /// Also used on invalidations between samples or when the host skips the fitted tracker.
    pub fn clear_local_ground(&mut self, player: u32) {
        if let Some((_, actor)) = self.units.get_mut(&player).and_then(|u| u.actor.as_mut()) {
            actor.clear_ground_loop();
        }
    }

    pub(super) fn sample_with_local_ground(
        &mut self, players: &[OtherPlayer], floor: &dyn Fn(f32, f32) -> Option<f32>, dt: f32,
        local: Option<LocalGroundDelivery<'_>>,
    ) {
        self.sample_with_fitted_body(players, floor, dt, local, None);
    }

    pub fn sample_with_fitted_body(
        &mut self, players: &[OtherPlayer], floor: &dyn Fn(f32, f32) -> Option<f32>, dt: f32,
        local: Option<LocalGroundDelivery<'_>>, fitted: Option<fitted_body::Selection<'_>>,
    ) {
        self.peer_overheads.reset();
        let spin_owner = self.next_spin_owner.take();
        self.fitted_sample = None;
        self.fitted_stage = None;
        let fitted = fitted.filter(|selection| selection.belongs_to(players));
        self.adopt();
        self.given = players.len();
        // A duplicate unit id aliases one actor slot. Neither row may claim it.
        let local = local.filter(|d| players.iter().filter(|p| p.id == d.row.id).count() == 1);
        let ids: BTreeSet<u32> = players.iter().map(|p| p.id).collect();
        self.units.retain(|id, _| ids.contains(id));
        self.body.retain(|id, _| ids.contains(id));
        // Facing of the drawn players before this frame's moves (a new corpse takes its player's).
        let yaws: BTreeMap<u32, f32> = self.units.iter().filter_map(|(id, u)| u.actor.as_ref().map(|(_, a)| (*id, a.yaw()))).collect();
        for p in players {
            let request = self.request(p.class, &p.worn);
            let unit = self.units.entry(p.id).or_insert_with(|| Unit { generation: p.generation, request: request.clone(), corpse_of: p.corpse_of, actor: None, pose: None, ready: false, cast: None, cast_consumed: false, local_war_cry: None, fitted_assignment: None, spin: Default::default(), leap_land: None, leap_arc: None });
            // A changed look (an item swap) keeps the drawn actor until the new look finished loading.
            let swap = !matches!(self.looks.get(&request), Some(LookState::Loading)) || unit.actor.is_none();
            if unit.generation != p.generation {
                *unit = Unit { generation: p.generation, request: request.clone(), corpse_of: p.corpse_of, actor: None, pose: None, ready: false, cast: None, cast_consumed: false, local_war_cry: None, fitted_assignment: None, spin: Default::default(), leap_land: None, leap_arc: None };
            } else if unit.request != request && swap {
                // A look change drops the actor's clip and anchor, but must not replay a peer's
                // stationary cast. Allow a previously withheld cast to try the new family.
                let consumed = unit.pose.filter(|p| unit.cast_consumed && matches!(p, OtherPlayerPose::Cast { .. }));
                // When the hero body (class + armor variants + helm) is
                // unchanged and the new look shares the same body meshes/textures, update the existing actor's clips
                // and held items in place instead of rebuilding PlayerActor (hair, shadow caster, light, GPU views).
                let swapped_in_place = fast_weapon_swap_on()
                    && matches!(self.looks.get(&request), Some(LookState::Ready(next))
                        if unit.actor.as_ref().is_some_and(|(have, _)| {
                            have.body_key == next.body_key && Arc::ptr_eq(&have.set.textures, &next.set.textures)
                        }))
                    && if let (Some(LookState::Ready(next)), Some((have, actor))) = (self.looks.get(&request), unit.actor.as_mut()) {
                        if swap_actor_same_body(actor, next) {
                            *have = next.clone();
                            unit.request = request.clone();
                            unit.corpse_of = p.corpse_of;
                            unit.pose = consumed;
                            unit.cast = None;
                            unit.local_war_cry = None;
                            unit.fitted_assignment = None;
                            unit.revoke_spin();
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                if !swapped_in_place {
                    *unit = Unit { generation: p.generation, request: request.clone(), corpse_of: p.corpse_of, actor: None, pose: consumed, ready: false, cast: None, cast_consumed: consumed.is_some(), local_war_cry: None, fitted_assignment: None, spin: Default::default(), leap_land: None, leap_arc: None };
                }
            }
            let spin_owner = spin_owner.filter(|s| s.player == p.id && unit.request == request);
            if unit.spin.resident.is_some_and(|r| Some(r.owner) != spin_owner) {
                unit.revoke_spin();
            }
            let mut leg = local.as_ref().filter(|d| {
                std::ptr::eq(d.row, p) && unit.ready && unit.actor.is_some()
                    && unit.request == request && unit.corpse_of.is_none()
            }).map(|d| d.leg);
            unit.ready = false;
            let Some(y) = floor(p.ground_hd[0], p.ground_hd[1]) else {
                unit.revoke_spin();
                unit.local_war_cry = None;
                if let Some((_, actor)) = &mut unit.actor {
                    actor.clear_ground_loop();
                }
                continue;
            };
            let at = crate::unit_ray::feet(p.ground_hd, y); // Unit ray
            if unit.actor.is_none() {
                let Some(LookState::Ready(look)) = self.looks.get(&request) else { continue };
                match new_actor(look, at) {
                    Ok(mut a) => {
                        if let Some(yaw) = unit.corpse_of.and_then(|o| yaws.get(&o)).or_else(|| yaws.get(&p.id)) {
                            a.place(at, *yaw); // A new look keeps the unit's facing
                        }
                        unit.actor = Some((look.clone(), a));
                    }
                    Err(e) => {
                        eprintln!("world other player {} look {} WITHHELD ({e})", p.id, look.key);
                        self.looks.insert(request.clone(), LookState::Withheld);
                        continue;
                    }
                }
            }
            // The look's action clips arrived (a second set over the same meshes and textures): the unit
            // takes it while it walks, runs or stands and plays no action, so no clip is cut.
            if let (Some((have, actor)), Some(LookState::Ready(full))) = (unit.actor.as_mut(), self.looks.get(&request)) {
                // A stationary Warlock peer can hold its cast pose through the whole load.
                // Retry a withheld or new serial, preserving a cast consumed before a swap.
                let pending_cast = !have.actions_ready && p.class == 7 && p.generation != 0 && p.corpse_of.is_none()
                    && matches!(p.pose, OtherPlayerPose::Cast { .. })
                    && (!unit.cast_consumed || cast::starts(p.pose, unit.pose));
                if full.actions_ready && !Arc::ptr_eq(have, full) && have.key == full.key
                    && (matches!(p.pose, OtherPlayerPose::Loco(_)) || pending_cast) && actor.action().is_none()
                {
                    if fast_weapon_swap_on()
                        && Arc::ptr_eq(&have.set.textures, &full.set.textures)
                        && swap_actor_same_body(actor, full)
                    {
                        *have = full.clone();
                        unit.revoke_spin();
                        leg = None;
                        unit.fitted_assignment = None;
                        unit.local_war_cry = None;
                        unit.pose = None;
                    } else {
                        let yaw = actor.yaw();
                        if let Ok(mut a) = new_actor(full, at) {
                            a.place(at, yaw);
                            unit.revoke_spin();
                            unit.actor = Some((full.clone(), a));
                            leg = None;
                            unit.fitted_assignment = None;
                            unit.local_war_cry = None;
                            unit.pose = None;
                            self.body.remove(&p.id); // The body colour draws restage on the new actor
                        }
                    }
                }
            }
            let Some((look, actor)) = unit.actor.as_mut() else { continue };
            actor.set_heading64(crate::heading64::on()); // The 64-step facing
            // Keep drawing the resident actor while its replacement loads. Apply only
            // the stand for a new peer cast so the old family cannot consume its serial.
            let pose = match p.pose {
                OtherPlayerPose::Cast { skill, stand, .. }
                    if p.class == 7 && p.generation != 0 && p.corpse_of.is_none()
                        && unit.request != request && crate::classfx::warlock_peer_needs_hands(skill)
                        && cast::starts(p.pose, unit.pose)
                        && requested_hands(&unit.request).ne(requested_hands(&request)) => OtherPlayerPose::Loco(stand),
                pose => pose,
            };
            let gait = pose_actor(look, actor, pose, unit.pose);
            let moving = gait.is_some_and(Locomotion::moving);
            // A new cast serial starts the skill's clip once (one log line).
            if cast::starts(pose, unit.pose) {
                if let OtherPlayerPose::Cast { skill, serial, target_hd, rates, .. } = pose {
                    match cast::start(look, actor, skill, target_hd, p.class, rates) {
                        Ok((clip, d, line)) => {
                            println!("world other player {} cast serial {serial}: {line}", p.id);
                            unit.cast = Some((skill, serial, clip, d));
                        }
                        Err(e) => {
                            println!("world other player {} cast serial {serial} WITHHELD ({e})", p.id);
                            unit.cast = None;
                        }
                    }
                    unit.cast_consumed = unit.cast.is_some();
                }
            }
            unit.pose = Some(pose);
            if p.corpse_of.is_some() || !matches!(p.pose, OtherPlayerPose::Loco(_)) {
                unit.local_war_cry = None;
            }
            let marker = unit.local_war_cry.as_ref().map(war_cry::ReleaseMarker::marker);
            let ground = gait.zip(leg).filter(|_| actor.action().is_none());
            unit.spin.sampled(dt);
            let reached = actor.set_player_with_ground_leg(at, moving, dt, marker, ground);
            if run_phase_trace_on() {
                run_phase_trace(p.id, moving, ground.is_some(), dt, actor.pose_key_now().ok().map(|k| k.t), actor.action().is_some());
            }
            // The leap's vertical arc raises the drawn body while it flies (X/Z stay on the ground ray).
            if let Some((serial, takeoff, arc)) = unit.leap_arc {
                match (actor.action_serial() == Some(serial), actor.action_time()) {
                    (true, Some(t)) => actor.lift(arc.height_hd(t - takeoff)),
                    _ => unit.leap_arc = None,
                }
            }
            war_cry::ReleaseMarker::sampled(&mut unit.local_war_cry, actor.action_serial(), reached);
            unit.ready = true;
            if let Some(owner) = spin_owner.filter(|_| at.iter().all(|v| v.is_finite()) && actor.at() == at) {
                unit.spin.witness(owner);
            } else {
                unit.spin.revoke(actor);
            }
            if let Some(selected) = &fitted
                && unit.request == request && unit.corpse_of.is_none()
                && let Some(body) = selected.placed(p, at, actor.at(), &mut unit.fitted_assignment)
            {
                self.fitted_sample = Some(body);
            }
        }
    }

    /// Stages the ready actors and their held items (own bank ring), after the host's player actors.
    #[allow(clippy::too_many_arguments)]
    pub fn stage(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pipeline: &StandardPipeline, env: &MapEnvironment, f: &AuthoredFrame,
        windows: &BTreeMap<String, StandardWindow>, terrain: &TerrainWindows, hair: (&crate::precise_stage::PreciseOwner, &Path)) -> Result<(), String>
    {
        self.stage_with_fitted_body(device, queue, pipeline, env, f, windows, terrain, hair, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stage_with_fitted_body(
        &mut self, device: &wgpu::Device, queue: &wgpu::Queue, pipeline: &StandardPipeline,
        env: &MapEnvironment, f: &AuthoredFrame, windows: &BTreeMap<String, StandardWindow>,
        terrain: &TerrainWindows, hair: (&crate::precise_stage::PreciseOwner, &Path),
        scope: Option<fitted_body::Scope>,
    ) -> Result<(), String> {
        let sampled = self.fitted_sample.take().filter(|body| Some(body.scope) == scope);
        self.fitted_stage = None;
        self.staged_units.clear();
        self.staged_items.clear();
        self.drawn = [0; 2];
        // Solo fast path when no remote player units exist and tint pipelines are already ready
        // (skips per-frame peer_overheads projection + tint.ready polling; preserves full remote-player
        // & shapeshift staging the moment any peer exists; D2R_ACTOR_FAST_STAGE=0 off).
        if solo_fast_path(self.units.is_empty(), self.tint.is_ready()) {
            return Ok(());
        }
        let peer_camera = self.peer_overheads.begin_stage(&f.view, &f.projection);
        self.tint.ready(device, pipeline);
        if !self.units.values().any(|u| u.ready) {
            return Ok(());
        }
        let mut ring = match self.ring.take() {
            Some(r) => r,
            None => BankRing::new(device, 3, RING_BANKS).map_err(|e| e.to_string())?,
        };
        self.ring_frame += 1;
        ring.begin_frame(self.ring_frame);
        let body_bank = |b: &[u8]| crate::map_player::player_bank(env, b, f);
        let unit_bank = |b: &[u8]| env.bank_unit(b, f, crate::map_standard::STANDARD_UNIT_LIGHT);
        let mut errors = vec![];
        let mut worlds: BTreeMap<String, Vec<(usize, [f32; 16])>> = BTreeMap::new();
        let frame = self.ring_frame;
        let Self { units, items, staged_units, staged_items, item_rigs, tint, copies, body, peer_overheads, pick_half, held_draws,
            #[cfg(feature = "map-viewer")]
            holy_shields, .. } = self; // Tint
        let mut skin_rows: BTreeMap<String, Vec<(String, Vec<(String, Vec<u8>)>)>> = BTreeMap::new();
        let mut held_units: BTreeMap<String, String> = BTreeMap::new(); // Draw key -> unit key
        held_draws.clear();
        for (id, unit) in units.iter_mut().filter(|(_, u)| u.ready) {
            let Some((look, actor)) = unit.actor.as_mut() else { continue };
            let selected = sampled.filter(|body| body.bound(*id, unit.fitted_assignment));
            let bank_root = std::cell::Cell::new(None);
            let observed_bank = |source: &[u8]| {
                let bank = body_bank(source)?;
                let world = crate::map_standard::root0_world(&bank);
                bank_root.set(Some([world[12], world[13], world[14]]));
                Ok(bank)
            };
            let bank: &dyn Fn(&[u8]) -> crate::Result<Vec<u8>> =
                if selected.is_some() { &observed_bank } else { &body_bank };
            // Another player's unit init writes shadowMask 4 as the local
            // player's: its caster binds the RF6 slice-1 programs (recorded by `record_slice1`).
            #[cfg(feature = "map-shadow")]
            if crate::map_actor_shadow::unit_casters::on() {
                actor.configure_river_shadow(false);
            }
            match actor.stage_owned_terrain(device, queue, pipeline, &mut ring, bank, windows, terrain, Some(hair)) {
                Ok(()) => staged_units.push(*id),
                Err(e) => {
                    errors.push(format!("player {id}: {e}"));
                    continue;
                }
            }
            if let Some(camera) = &peer_camera {
                peer_overheads.capture(camera, (*id, unit.generation), unit.corpse_of, actor.staged_on_frame(),
                    actor.at(), || self::pick_half(pick_half, &unit.request, actor));
            }
            // The unit's worn colours; the body armor's on its armor parts (key 104).
            let sel = if tint.is_ready() { tint.selectors(*id).clone() } else { BTreeMap::new() };
            // equip HOOK + Batch 16A whole-unit chill/freeze/poison skin tint:
            if let Err(e) = body.entry(*id).or_default().stage(*id, actor, true, device, queue, tint, &ring, &body_bank, &sel) {
                errors.push(format!("player {id} body colour: {e}"));
            } else if let Some(body) = selected {
                self.fitted_stage = body.staged(bank_root.get(), actor.at(), actor.staged_on_frame());
            }
            if look.items.is_empty() {
                continue;
            }
            let held = (|| -> Result<(), String> {
                let key = actor.pose_key_now().map_err(|e| e.to_string())?;
                let computed_pose;
                let pose = match actor.cached_pose(&key) {
                    Some(p) => p,
                    None => {
                        computed_pose = actor.set().pose_matrices_key(&key).map_err(|e| e.to_string())?;
                        &computed_pose
                    }
                };
                let world = actor_world(actor.set().root_rotation, actor.yaw(), actor.at()).map_err(|e| e.to_string())?;
                let hide_shield = {
                    #[cfg(feature = "map-viewer")]
                    { holy_shields.get(id).is_some_and(|hs| hs.is_attached()) }
                    #[cfg(not(feature = "map-viewer"))]
                    { false }
                };
                for item in &look.items {
                    if hide_shield && (item.slot == 7 || item.socket == "shield_attach") {
                        continue;
                    }
                    // A skinned held item is its look's own unit, posed by the body state.
                    let skin = crate::equip::skin_key(&item.unit, &look.key);
                    let unit_key = if items.contains_key(&skin) { skin } else { item.unit.clone() };
                    let Some(n) = items.get(&unit_key).map(|i| i.1) else { continue };
                    // A skinned item draws from the unit's own copy (its pose), a coloured
                    // item from a copy per colour (key 112); the template keeps the shared geometry.
                    let skinned = item_rigs.contains_key(&unit_key);
                    let colour = sel.get(&item.slot).map(|s| (s.0, s.1)).filter(|c| items.get(&unit_key).is_some_and(|(m, _)| m.worn_masks_ready) && tint.cb2(*c).is_some());
                    let draw = crate::equip::tint::draw_key(&unit_key, skinned.then_some(*id), colour);
                    // An ethereal weapon or shield draws from its own copy (`#e<alpha>`) in the fade rows.
                    let ethereal = if tint.ethereal.is_ready() { tint.ethereal.slots(*id).get(&item.slot).copied() } else { None };
                    let draw = match ethereal { Some(a) => crate::equip::ethereal::ethereal_key(&draw, a), None => draw };
                    if draw != unit_key {
                        if !copies.contains_key(&draw) {
                            let Some(t) = items.get_mut(&unit_key) else { continue };
                            copies.insert(draw.clone(), (t.0.copy(device, skinned), t.1, frame));
                        }
                        if let Some(c) = copies.get_mut(&draw) {
                            c.2 = frame;
                        }
                    }
                    if let Some(rigs) = item_rigs.get(&unit_key) {
                        let rows = crate::equip::skinned_rows(rigs, &look.states, &look.family, actor.state_now(), &key.clip, key.t)?;
                        skin_rows.insert(draw.clone(), rows);
                    }
                    let bone = actor.set().bone_index(item.socket).ok_or_else(|| format!("no socket {}", item.socket))?;
                    let socket = pose.world.get(bone).ok_or("socket bone outside the pose")?;
                    let w = d2r_animation::multiply(&d2r_animation::multiply(&item.local, socket), &world);
                    held_units.insert(draw.clone(), unit_key.clone());
                    worlds.entry(draw).or_default().extend((0..n).map(|m| (m, w)));
                }
                Ok(())
            })();
            if let Err(e) = held {
                errors.push(format!("player {id} held items: {e}"));
            }
        }
        for (unit, w) in &worlds {
            // A coloured copy stages with key 112 and the colour rows in its bank.
            let colour = crate::equip::tint::key_colour(unit);
            let cb2 = colour.and_then(|c| tint.cb2(c).cloned());
            let pipe = match (colour, tint.item_pipeline()) {
                (None, _) => pipeline,
                (Some(_), Some(p)) if cb2.is_some() => p,
                (Some(_), _) => continue,
            };
            // An ethereal copy binds with its request's weighted fade row and its visibility in CB2[19].z.
            let eth = crate::equip::ethereal::split_ethereal(unit).1.map(crate::equip::ethereal::visibility);
            let pipe = match (eth, tint.ethereal.rows(colour.is_some())) { (Some(_), Some(r)) => &*r.weighted, (Some(_), None) => continue, (None, _) => pipe };
            let tinted = |b: &[u8]| -> crate::Result<Vec<u8>> {
                let mut x = unit_bank(b)?;
                if let Some(c) = &cb2 {
                    crate::equip::tint::apply_tint_root16(&mut x, c).map_err(crate::Error::Invalid)?;
                }
                if let Some(v) = eth {
                    crate::equip::ethereal::apply_visibility(&mut x, v).map_err(crate::Error::Invalid)?;
                }
                Ok(x)
            };
            // The same staging (`stage_terrain`'s defaults) capturing each placement's root-0 row for the
            // slice-0 held item casters (one per placement: the stride is the item's model count).
            let stride = items.get(unit).map(|i| i.1).or_else(|| copies.get(unit).map(|c| c.1)).unwrap_or(1).max(1);
            let mut roots = Vec::new();
            let models = match items.get_mut(unit) {
                Some((m, _)) => m,
                None => match copies.get_mut(unit) {
                    Some((m, ..)) => m,
                    None => continue,
                },
            };
            let mut shared = crate::shared_bank::Frame::default();
            let mut scratch = Vec::new();
            let staged = models.stage_terrain_with_shared(device, queue, pipe, &mut ring, &tinted, windows, terrain, w, 1, &mut shared, &mut scratch, true, Some((&mut roots, stride)));
            if let Some(u) = held_units.get(unit) {
                held_draws.insert(unit.clone(), (u.clone(), roots));
            }
            // The skinned item's pose of this frame, written into its bound vertex buffers.
            let staged = staged.map_err(|e| e.to_string()).and_then(|()| crate::equip::write_skin(models, queue, skin_rows.get(unit)));
            match staged {
                Ok(()) if models.drawn_last_frame == w.len() => staged_items.push(unit.clone()),
                Ok(()) => errors.push(format!("{unit}: {} of {} instances staged", models.drawn_last_frame, w.len())),
                Err(e) => errors.push(format!("{unit}: {e}")),
            }
        }
        #[cfg(feature = "map-viewer")]
        for (&id, hs) in holy_shields.iter_mut() {
            if !staged_units.contains(&id) {
                continue;
            }
            if let Some((core, world)) = hs.core_models()
                && let Err(e) = core.stage_terrain(device, queue, pipeline, &mut ring, &unit_bank, windows, terrain, &[(0, world)])
            {
                hs.core_world = None;
                errors.push(format!("player {id} Holy Shield core: {e}"));
            }
        }
        // Copies no unit drew for 600 frames are dropped (their GPU buffers with them).
        copies.retain(|_, c| frame.saturating_sub(c.2) < 600);
        ring.flush(queue);
        self.ring = Some(ring);
        self.drawn = [self.staged_units.len(), self.staged_items.len()];
        if errors.is_empty() {
            Ok(())
        } else {
            self.fitted_stage = None;
            Err(errors.join("; "))
        }
    }

    /// Draws what [`Self::stage`] staged.
    pub fn record(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.record_with_fitted_body(pass, None);
    }

    pub fn record_with_fitted_body(
        &self, pass: &mut wgpu::RenderPass<'_>, segment: Option<&fitted_body::ColourSegment>,
    ) -> Option<fitted_body::Recorded> {
        let mut recorded = None;
        for id in &self.staged_units {
            let Some(unit) = self.units.get(id) else { continue };
            let Some((_, a)) = &unit.actor else { continue };
            // The armor parts with their items' colours.
            match self.body.get(id) {
                Some(b) => b.record(a, pass),
                None => a.record(pass),
            }
            if let (Some(segment), Some(body)) = (segment, self.fitted_stage)
                && unit.ready && body.bound(*id, unit.fitted_assignment)
            {
                recorded = body.recorded(segment, a.at(), a.staged_on_frame());
            }
        }
        for unit in &self.staged_items {
            if crate::equip::ethereal::split_ethereal(unit).1.is_some() {
                continue; // An ethereal copy draws in `encode_ethereal`
            }
            if let Some(models) = self.items.get(unit).map(|m| &m.0).or_else(|| self.copies.get(unit).map(|c| &c.0)) { // Copies
                models.record(pass);
            }
        }
        #[cfg(feature = "map-viewer")]
        for id in &self.staged_units {
            if let Some(hs) = self.holy_shields.get(id) {
                hs.record_core(pass);
            }
        }
        recorded
    }

    /// Update server-confirmed Holy Shield (`hsh`) shield replacements for every drawn Paladin unit.
    #[cfg(feature = "map-viewer")]
    pub fn update_holy_shields(&mut self, stream: &mut crate::map_particles::ParticleStreamer) {
        let mut active_ids = BTreeSet::new();
        for (&id, unit) in &self.units {
            if !unit.ready || unit.corpse_of.is_some() {
                continue;
            }
            let Some((look, actor)) = unit.actor.as_ref() else { continue };
            let is_paladin = actor.set().entity == crate::classfx::holy_shield::visual::ENTITY;
            let has_shield = look.items.iter().any(|item| item.slot == 7 || item.socket == "shield_attach");
            let confirmed = is_paladin
                && has_shield
                && crate::skill_identity::retail(crate::classfx::holy_shield::ID)
                && crate::classfx::holy_shield::is_confirmed(id);
            if confirmed {
                active_ids.insert(id);
                let part = self.holy_shields.entry(id).or_default();
                part.update_for(true, Some(actor), stream, &self.root);
            } else if let Some(part) = self.holy_shields.get_mut(&id) {
                part.update_for(false, None, stream, &self.root);
            }
        }
        let stale: Vec<u32> = self.holy_shields.keys().copied().filter(|id| !active_ids.contains(id)).collect();
        for id in stale {
            if let Some(mut part) = self.holy_shields.remove(&id) {
                part.update_for(false, None, stream, &self.root);
            }
        }
    }

    /// Step the luminous Holy Shield Standard core model pose for every attached Paladin unit.
    #[cfg(feature = "map-viewer")]
    pub fn holy_shield_cores(&mut self, stream: &mut crate::map_particles::ParticleStreamer, view: &[f32; 16], now: f64) {
        for hs in self.holy_shields.values_mut() {
            hs.core_pose(stream, &self.root, view, now);
        }
    }

    /// The staged other players' slice-1 casters into the open slice-1 pass,
    /// each with a frame fitted from the same focus, view and projection as the local player's (the fit is a pure
    /// function of these, so every caster writes the one slice-1 texture with the same clip). Returns the draw count.
    #[cfg(feature = "map-shadow")]
    #[allow(clippy::too_many_arguments)]
    pub fn record_slice1(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass<'_>,
        targets: &crate::map_shadows::ShadowTargets, frame: u64, focus: [f32; 3], view: &crate::map_shadows::M4,
        projection: &crate::map_shadows::M4, enabled: bool, restore: &wgpu::RenderPipeline) -> usize {
        if !crate::map_actor_shadow::unit_casters::on() {
            return 0;
        }
        let mut n = 0;
        let refuse_corpse = crate::map_actor_shadow::unit_casters::admit_on()
            && crate::map_actor_shadow::unit_casters::corpse_rule_on();
        for id in &self.staged_units {
            let Some(unit) = self.units.get_mut(id) else { continue };
            if refuse_corpse && unit.corpse_of.is_some() {
                continue;
            }
            let Some((_, a)) = unit.actor.as_mut() else { continue };
            let secondary = match a.fresh_secondary_resync_after_stage(device, targets, frame, focus, view, projection, enabled) {
                Ok(Some(f)) => f,
                Ok(None) => continue,
                Err(e) => {
                    println!("906 others pf player {id}: slice-1 frame refused ({e})");
                    continue;
                }
            };
            match a.record_fresh_secondary(queue, pass, &secondary, restore) {
                Ok(d) => n += d,
                Err(e) => println!("906 others pf player {id}: slice-1 caster not recorded ({e})"),
            }
        }
        n
    }

    /// The staged other players' held items into the open slice-0
    /// pass, each with its unit's own `shadowMask` (3 on the item presets: slice 0), as the hero's held items
    /// (`held_casters`). An ethereal copy has no caster row. `D2R_HELD_SLICE0=0`: none. Returns the draws.
    #[cfg(feature = "map-shadow")]
    pub fn record_held_slice0(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass<'_>,
        pipe: &crate::map_shadows::CasterPipeline, slot: u32) -> usize {
        if !crate::held_casters::held_slice0_on() {
            return 0;
        }
        let mut n = 0;
        for draw in &self.staged_items {
            if crate::equip::ethereal::split_ethereal(draw).1.is_some() {
                continue;
            }
            let Some((unit, roots)) = self.held_draws.get(draw) else { continue };
            let Some(inputs) = self.held_inputs.get(unit) else { continue };
            let Some(models) = self.items.get(draw).map(|m| &m.0).or_else(|| self.copies.get(draw).map(|c| &c.0)) else { continue };
            n += self.held_shadow_inputs.record(device, queue, pass, pipe, slot, draw, models, roots, inputs);
        }
        let (items, copies) = (&self.items, &self.copies);
        self.held_shadow_inputs.retain(|k| items.contains_key(k) || copies.contains_key(k));
        self.held_shadow_inputs.last_frame = n;
        n
    }

    pub fn actors(&self) -> impl Iterator<Item = (u32, &PlayerActor)> + '_ { self.units.iter().filter(|(_, u)| u.ready).filter_map(|(id, u)| u.actor.as_ref().map(|(_, a)| (*id, a))) } // The actors sampled this frame
    /// Screen boxes `(unit id, [x, y, w, h])` in output pixels (y down) of the drawn other
    /// player units (corpses included), for the client's player pick. HOST POLICY: the monster pick box rule
    /// (`Cows::external_bounds`): the cube around the unit's ground point with half extent
    /// `half_extent(bind radius)` of its look. `vp` is the frame's row-vector view x projection. A unit whose box
    /// crosses behind the eye is left out.
    pub fn bounds(&mut self, vp: &crate::map_viewer::M4, size: [f32; 2]) -> Vec<(u32, [f32; 4])> {
        let mut out = Vec::new();
        for (&id, u) in &self.units {
            let Some((_, actor)) = u.actor.as_ref().filter(|_| u.ready) else { continue };
            let half = pick_half(&mut self.pick_half, &u.request, actor);
            if !(half.is_finite() && half > 0.) {
                continue;
            }
            if let Some(rect) = screen_box(vp, actor.at(), half, size) {
                out.push((id, rect));
            }
        }
        out
    }

    pub fn staged_actor_for_settlement(&self, id: u32) -> Option<&PlayerActor> {
        let actor = self.actor(id)?;
        (self.staged_units.contains(&id) && actor.staged_on_frame()).then_some(actor)
    }

    /// Batch measurement: the drawn actor of `id` (read only).
    pub fn actor(&self, id: u32) -> Option<&PlayerActor> {
        self.units.get(&id).and_then(|u| u.actor.as_ref()).map(|(_, a)| a)
    }

    /// Arm after sampling, before the scene stage, with the confirmed local ID and output extent.
    pub fn begin_peer_overheads(&mut self, frame: u64, local: u32, extent: [u32; 2]) {
        self.peer_overheads.arm(frame, local, extent);
    }

    /// Query after the successful scene frame using the chat recipient's assignment generation.
    pub fn peer_overhead(&self, frame: u64, id: u32, generation: u32) -> Option<PeerOverhead> {
        self.peer_overheads.get(frame, id, generation)
    }

    pub fn unit_overlay_pose(&self, id: u32, generation: u32) -> Option<crate::world_frame::unit_overlay::OverlayPose> {
        let unit = self.units.get(&id).filter(|unit| unit.ready && unit.generation == generation)?;
        let (_, actor) = unit.actor.as_ref()?;
        crate::world_frame::unit_overlay::OverlayPose::new(actor.at(), actor.yaw(), false)
    }

    /// Batch measurement: whether two drawn units share one model set (one copy per model).
    pub fn shares_set(&self, a: u32, b: u32) -> Option<bool> {
        let (x, y) = (self.units.get(&a)?.actor.as_ref()?, self.units.get(&b)?.actor.as_ref()?);
        Some(Arc::ptr_eq(&x.0.set, &y.0.set))
    }
}

fn pick_half(cache: &mut BTreeMap<String, f32>, request: &str, actor: &PlayerActor) -> f32 {
    if let Some(&half) = cache.get(request) {
        return half;
    }
    let half = crate::map_cows::view::half_extent(crate::map_actor::gpuskin::bind_radius(actor.set()), [1.; 3]);
    cache.insert(request.to_owned(), half);
    half
}

/// The pixel rectangle of the cube `centre +- half` under `vp` (the monster bounds' rule,
/// `map_cows::external_bounds`); None when a corner is behind the eye.
pub fn screen_box(vp: &crate::map_viewer::M4, centre: [f32; 3], half: f32, size: [f32; 2]) -> Option<[f32; 4]> {
    let mut min = [f32::INFINITY; 2];
    let mut max = [f32::NEG_INFINITY; 2];
    for i in 0..8 {
        let p: [f32; 3] = std::array::from_fn(|a| centre[a] + if (i >> a) & 1 == 1 { half } else { -half });
        let [x, y, _, w] = crate::map_viewer::transform([p[0], p[1], p[2], 1.], vp);
        if w <= 0. {
            return None;
        }
        let px = [(x / w + 1.) * 0.5 * size[0], (1. - y / w) * 0.5 * size[1]];
        for a in 0..2 {
            min[a] = min[a].min(px[a]);
            max[a] = max[a].max(px[a]);
        }
    }
    Some([min[0], min[1], max[0] - min[0], max[1] - min[1]])
}

/// Loads the looks of `players` (class, worn) on the CPU only, as the loader thread does (game file mirror and
/// decoders warm before a GPU hold): one line per look.
pub fn prepare(root: &Path, players: &[(u8, Vec<(String, String)>)]) -> Result<Vec<String>, String> {
    let mut l = Loader::open(root)?;
    let mut out = Vec::new();
    for (class, worn) in players {
        let (look, models) = l.load(*class, worn);
        let look = look?;
        let withheld: Vec<String> = models.iter().filter_map(|(u, m, _)| m.as_ref().err().map(|e| format!("{u}: {e}"))).collect();
        out.push(format!("{} family {} clips {:?} death {:?} dead {:?} items {} withheld {withheld:?} notes {:?}", look.key, look.family,
            look.clips.loco.iter().map(|r| r.2.as_str()).collect::<Vec<_>>(), look.clips.death.as_ref().map(|c| &c.1), look.clips.dead.as_ref().map(|c| &c.1), look.items.len(), look.clips.notes));
    }
    Ok(out)
}

fn swap_actor_same_body(actor: &mut PlayerActor, look: &Look) -> bool {
    let Some((_, neutral_state, neutral)) = look.neutral() else { return false };
    let run_state = look.row(crate::locomotion::Locomotion::Run).map_or(neutral_state.as_str(), |r| r.1.as_str());
    let notes = actor.swap_clips_same_body(
        look.set.clone(),
        neutral,
        &look.states,
        neutral_state,
        run_state,
        &look.clips.loco,
        look.stops.as_ref(),
    );
    for n in notes {
        eprintln!("world other player look {}: {n}", look.key);
    }
    true
}

fn new_actor(look: &Look, at: [f32; 3]) -> Result<PlayerActor, String> {
    let (_, neutral_state, neutral) = look.neutral().ok_or("no neutral clip")?;
    let mut actor = PlayerActor::new_shared(look.set.clone(), neutral, neutral).map_err(|e| e.to_string())?;
    let run_state = look.row(crate::locomotion::Locomotion::Run).map_or(neutral_state.as_str(), |r| r.1.as_str());
    actor.set_class_graph(&look.states, neutral_state, run_state);
    let mut notes = actor.enable_locomotion(&look.clips.loco);
    notes.extend(look.stops.as_ref().map(|s| actor.enable_stops(s)).unwrap_or_default());
    for n in notes {
        eprintln!("world other player look {}: {n}", look.key);
    }
    actor.jump_to(at);
    Ok(actor)
}

/// Applies the pose and returns its successfully resolved ordinary gait, including standing.
fn pose_actor(look: &Look, actor: &mut PlayerActor, pose: OtherPlayerPose, last: Option<OtherPlayerPose>) -> Option<Locomotion> {
    match pose {
        OtherPlayerPose::Loco(m) => {
            if matches!(last, Some(OtherPlayerPose::Death | OtherPlayerPose::Dead)) {
                // A revived unit (resurrect): the standing loop again.
                if let Some((_, _, c)) = look.neutral() {
                    let _ = actor.set_locomotion_clips(c, c);
                }
            }
            (crate::locomotion::on() && actor.apply_hero_motion(m)).then_some(m.mode)
        }
        OtherPlayerPose::Death | OtherPlayerPose::Dead => {
            let first = !matches!(last, Some(OtherPlayerPose::Death | OtherPlayerPose::Dead));
            if first {
                if let Some((_, dead)) = &look.clips.dead {
                    let _ = actor.set_locomotion_clips(dead, dead);
                }
                if pose == OtherPlayerPose::Death {
                    if let Some((_, death)) = &look.clips.death {
                        let _ = actor.play_action(death);
                    }
                }
            }
            None
        }
        // The cast clip itself starts in `sample` (`cast::start`); the unit stands meanwhile.
        OtherPlayerPose::Cast { stand, .. } => {
            if matches!(last, Some(OtherPlayerPose::Death | OtherPlayerPose::Dead)) {
                if let Some((_, _, c)) = look.neutral() {
                    let _ = actor.set_locomotion_clips(c, c);
                }
            }
            if crate::locomotion::on() {
                actor.apply_hero_motion(stand);
            }
            None
        }
    }
}

/// Replaces the family clip `missing` by the hth clip of the same mode (locomotion, death or dead); false when it is
/// not a family clip or hth has none (or is the same clip).
fn hth_replace(clips: &mut FamilyClips, hth: &FamilyClips, missing: &str) -> bool {
    let mut done = false;
    for (mode, _, clip) in clips.loco.iter_mut().filter(|r| r.2 == missing) {
        if let Some((_, _, h)) = hth.loco.iter().find(|r| r.0 == *mode).filter(|r| r.2 != missing) {
            *clip = h.clone();
            done = true;
        }
    }
    for (mine, theirs) in [(&mut clips.death, &hth.death), (&mut clips.dead, &hth.dead)] {
        if let (Some((_, clip)), Some((_, h))) = (mine.as_mut(), theirs.as_ref()) {
            if clip == missing && h != missing {
                *clip = h.clone();
                done = true;
            }
        }
    }
    if done {
        clips.notes.push(format!("{missing}: bound but not installed, hth clip of the same mode (HYPOTHESIS)"));
    }
    done
}

fn decode_worn_resilient(
    items: &Items,
    class_name: &str,
    worn: &[(String, String)],
) -> Result<crate::frontend_hero::gfx::Appearance, String> {
    let mut known = Vec::new();
    for (code, loc) in worn {
        match items.row(code) {
            Ok(_) => known.push((code.clone(), loc.clone())),
            Err(e) => eprintln!("world other player item {code} at {loc} not drawn ({e})"),
        }
    }
    let try_decode = |list: &[(String, String)]| -> Result<crate::frontend_hero::gfx::Appearance, String> {
        let comps = items.worn_components(list)?;
        let mut a = decode_appearance(items, class_name, &comps)?;
        crate::equip::own_units(items, list, &mut a);
        Ok(a)
    };
    if let Ok(a) = try_decode(&known) {
        return Ok(a);
    }
    let mut kept = Vec::with_capacity(known.len());
    for pair in &known {
        match try_decode(std::slice::from_ref(pair)) {
            Ok(_) => kept.push(pair.clone()),
            Err(e) => eprintln!("world other player item {} at {} not drawn ({e})", pair.0, pair.1),
        }
    }
    match try_decode(&kept) {
        Ok(a) => Ok(a),
        Err(e) => {
            eprintln!("world other player {class_name} appearance fallback to unarmed ({e})");
            decode_appearance(items, class_name, &[0xFF; crate::frontend_hero::gfx::COMPONENTS])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "installed Warlock locomotion and action clips, serial CPU batch"]
    fn installed_pending_mirrored_cast_follows_the_current_pose_on_return() {
        let root = PathBuf::from(std::env::var_os("D2R_ROOT").expect("D2R_ROOT"));
        d2r_assets::gamefiles::init_from_env().expect("installed game data");
        let mut loader = Loader::open(&root).unwrap();
        let flail = vec![("fla".into(), "rarm".into())];
        let bow = vec![("sbw".into(), "rarm".into())];
        let full = loader.load(7, &flail).0.unwrap();
        assert!(full.actions_ready);
        let mut actors = Others::new(root);
        actors.looks.insert(request_key(7, &flail), LookState::Ready(full));
        actors.looks.insert(request_key(7, &bow), LookState::Loading);
        let stand = crate::locomotion::HeroMotion { mode: Locomotion::Neutral, rate: 1. };
        let cast = |serial| OtherPlayerPose::Cast {
            skill: 392, serial, level: Some(15), target_hd: Some([28., 24.]), rates: None, stand,
        };
        let mut peer = OtherPlayer {
            id: 9, generation: 1, class: 7, ground_hd: [20., 24.], worn: flail.clone(),
            corpse_of: None, pose: OtherPlayerPose::Loco(stand),
        };
        let sample = |actors: &mut Others, p: &OtherPlayer| {
            actors.sample(std::slice::from_ref(p), &|_, _| Some(3.), 0.);
            let played = actors.cast_anchor(p.id).unwrap().cast.map(|c| (c.serial, c.clip));
            (played, actors.actor(p.id).unwrap().action_stamp())
        };
        assert_eq!(sample(&mut actors, &peer), (None, None));
        // A cancelled cast cannot be recovered by returning to the resident weapon.
        peer.worn = bow.clone();
        peer.pose = cast(1);
        assert_eq!(sample(&mut actors, &peer), (None, None));
        peer.pose = OtherPlayerPose::Loco(stand);
        assert_eq!(sample(&mut actors, &peer), (None, None));
        peer.worn = flail.clone();
        assert_eq!(sample(&mut actors, &peer), (None, None));
        // The current serial alone can start when the resident look matches again.
        peer.worn = bow.clone();
        for serial in [2, 3, 3] {
            peer.pose = cast(serial);
            assert_eq!(sample(&mut actors, &peer), (None, None));
        }
        peer.worn = flail.clone();
        let playing = sample(&mut actors, &peer);
        assert_eq!(playing.0, Some((3, "1hs_MirroredBlades_A1".to_string())));
        assert!(playing.1.is_some());
        // A consumed serial must not restart. A pending successor leaves it playing.
        peer.worn = bow.clone();
        assert_eq!(sample(&mut actors, &peer), playing);
        peer.worn = flail;
        assert_eq!(sample(&mut actors, &peer), playing);
        peer.worn = bow;
        peer.pose = cast(4);
        assert_eq!(sample(&mut actors, &peer), playing);
        // Only a helmet is pending now. The resident flail is the correct weapon.
        peer.worn = vec![("cap".into(), "head".into()), ("fla".into(), "rarm".into())];
        actors.looks.insert(request_key(7, &peer.worn), LookState::Loading);
        let same_hands = sample(&mut actors, &peer);
        assert_eq!(same_hands.0, Some((4, "1hs_MirroredBlades_A1".to_string())));
        assert_eq!(sample(&mut actors, &peer), same_hands);
    }

    #[test]
    #[ignore = "installed Warlock locomotion and action clips, serial CPU batch"]
    fn installed_local_echo_waits_for_both_hands_and_action_clips() {
        let root = PathBuf::from(std::env::var_os("D2R_ROOT").expect("D2R_ROOT"));
        d2r_assets::gamefiles::init_from_env().expect("installed game data");
        let mut loader = Loader::open(&root).unwrap();
        let dagger = vec![("7dg".into(), "rarm".into()), ("waf".into(), "larm".into())];
        let flail = vec![("fla".into(), "rarm".into()), ("uit".into(), "larm".into())];
        let first = loader.load(7, &dagger).0.unwrap();
        let early = loader.load_loco(7, &flail).0.unwrap();
        let full = loader.actions(&early).unwrap();
        assert!(first.actions_ready && !early.actions_ready && full.actions_ready);
        let mut actors = Others::new(root);
        let key = request_key(7, &flail);
        actors.looks.insert(request_key(7, &dagger), LookState::Ready(first));
        actors.looks.insert(key.clone(), LookState::Loading);
        let stand = crate::locomotion::HeroMotion { mode: Locomotion::Neutral, rate: 1. };
        let mut hero = OtherPlayer {
            id: 1, generation: 0, class: 7, ground_hd: [20., 24.], worn: dagger.clone(),
            corpse_of: None, pose: OtherPlayerPose::Loco(stand),
        };
        let sample = |actors: &mut Others, p: &OtherPlayer| {
            actors.sample(std::slice::from_ref(p), &|_, _| Some(3.), 0.);
        };
        let dispatch = |actors: &mut Others, p: &OtherPlayer| {
            if !actors.local_action_hands_ready(p.id, p.class, &p.worn) {
                return None;
            }
            actors.action_timed(p.id, 388, Some([28., 3., 24.]), None).unwrap();
            actors.actor(p.id).unwrap().action().map(str::to_owned)
        };
        sample(&mut actors, &hero);
        assert!(actors.local_action_hands_ready(hero.id, hero.class, &dagger));
        let mut cosmetic = dagger.clone();
        cosmetic.push(("cap".into(), "head".into()));
        assert!(actors.local_action_hands_ready(hero.id, hero.class, &cosmetic));
        hero.worn = flail;
        sample(&mut actors, &hero);
        assert_eq!(actors.look(hero.id).unwrap().1, "1ht");
        assert_eq!(dispatch(&mut actors, &hero), None, "old hands must not consume the local cast");
        assert!(actors.actor(hero.id).unwrap().action().is_none());
        actors.looks.insert(key.clone(), LookState::Ready(early));
        sample(&mut actors, &hero);
        assert_eq!(actors.look(hero.id).unwrap().1, "1hs");
        assert_eq!(dispatch(&mut actors, &hero), None, "locomotion alone is insufficient");
        actors.looks.insert(key, LookState::Ready(full));
        sample(&mut actors, &hero);
        assert_eq!(dispatch(&mut actors, &hero).as_deref(), Some("1hs_cast"));
        let stamp = actors.actor(hero.id).unwrap().action_stamp();
        sample(&mut actors, &hero);
        assert_eq!(actors.actor(hero.id).unwrap().action_stamp(), stamp);
        hero.worn = dagger;
        assert!(!actors.local_action_hands_ready(hero.id, hero.class, &hero.worn));
        sample(&mut actors, &hero);
        assert_eq!(dispatch(&mut actors, &hero).as_deref(), Some("1ht_cast"));
    }

    #[test]
    #[ignore = "installed Warlock locomotion and action clips, serial CPU batch"]
    fn installed_adjacent_peer_casts_follow_the_requested_weapon() {
        let root = PathBuf::from(std::env::var_os("D2R_ROOT").expect("D2R_ROOT"));
        d2r_assets::gamefiles::init_from_env().expect("installed game data");
        let mut loader = Loader::open(&root).unwrap();
        let flail = vec![("fla".into(), "rarm".into())];
        let dagger = vec![("dgr".into(), "rarm".into())];
        let old = loader.load(7, &flail).0.unwrap();
        let new = loader.load(7, &dagger).0.unwrap();
        assert!(old.actions_ready && new.actions_ready);

        let mut failures = Vec::new();
        for skill in [388, 390, 391, 399, 402] {
            let (from, to) = if skill == 391 {
                ("1hs_skill4_A1", "1ht_skill4_A1")
            } else {
                ("1hs_cast", "1ht_cast")
            };
            assert_eq!(old.actions.for_skill(skill).unwrap().1, from);
            assert_eq!(new.actions.for_skill(skill).unwrap().1, to);
            let mut actors = Others::new(root.clone());
            let key = request_key(7, &dagger);
            actors
                .looks
                .insert(request_key(7, &flail), LookState::Ready(old.clone()));
            actors.looks.insert(key.clone(), LookState::Loading);
            let stand = crate::locomotion::HeroMotion {
                mode: Locomotion::Neutral,
                rate: 1.,
            };
            let mut peer = OtherPlayer {
                id: 9,
                generation: 1,
                class: 7,
                ground_hd: [20., 24.],
                worn: flail.clone(),
                corpse_of: None,
                pose: OtherPlayerPose::Loco(stand),
            };
            let sample = |actors: &mut Others, p: &OtherPlayer| {
                actors.sample(std::slice::from_ref(p), &|_, _| Some(3.), 0.);
                actors.cast_anchor(p.id).unwrap().cast
            };
            assert!(sample(&mut actors, &peer).is_none());
            assert_eq!(actors.look(peer.id).unwrap().1, "1hs");
            // The old actor can still draw, but the new cast belongs to the dagger.
            peer.worn = dagger.clone();
            peer.pose = OtherPlayerPose::Cast {
                skill,
                serial: 1,
                level: Some(15),
                target_hd: Some([28., 24.]),
                rates: None,
                stand,
            };
            let pending = sample(&mut actors, &peer);
            actors.looks.insert(key, LookState::Ready(new.clone()));
            let ready = sample(&mut actors, &peer);

            assert_eq!(actors.look(peer.id).unwrap().1, "1ht");
            let stamp = actors.actor(peer.id).unwrap().action_stamp();
            let repeated = sample(&mut actors, &peer);
            if pending.is_some()
                || !ready
                    .as_ref()
                    .is_some_and(|p| p.serial == 1 && p.skill == skill && p.clip == to)
                || ready != repeated
                || actors.actor(peer.id).unwrap().action_stamp() != stamp
            {
                failures.push((skill, pending, ready, repeated));
            }
        }
        assert!(
            failures.is_empty(),
            "pending, ready and replay casts by skill: {failures:?}"
        );
    }

    #[test]
    #[ignore = "installed Warlock locomotion and action clips, serial CPU batch"]
    fn installed_new_mirrored_cast_waits_for_the_requested_weapon() {
        let root = PathBuf::from(std::env::var_os("D2R_ROOT").expect("D2R_ROOT"));
        d2r_assets::gamefiles::init_from_env().expect("installed game data");
        let mut loader = Loader::open(&root).unwrap();
        let flail = vec![("fla".into(), "rarm".into())];
        let bow = vec![("sbw".into(), "rarm".into())];
        let old = loader.load(7, &flail).0.unwrap();
        let new = loader.load(7, &bow).0.unwrap();
        assert!(old.actions_ready && new.actions_ready);
        assert_eq!(old.actions.for_skill(392).unwrap().1, "1hs_MirroredBlades_A1");
        assert_eq!(new.actions.for_skill(392).unwrap().1, "bow_skill3_A1");
        let mut actors = Others::new(root);
        let key = request_key(7, &bow);
        actors.looks.insert(request_key(7, &flail), LookState::Ready(old));
        actors.looks.insert(key.clone(), LookState::Loading);
        let stand = crate::locomotion::HeroMotion { mode: Locomotion::Neutral, rate: 1. };
        let mut peer = OtherPlayer {
            id: 9, generation: 1, class: 7, ground_hd: [20., 24.], worn: flail,
            corpse_of: None, pose: OtherPlayerPose::Loco(stand),
        };
        let sample = |actors: &mut Others, p: &OtherPlayer| {
            actors.sample(std::slice::from_ref(p), &|_, _| Some(3.), 0.);
            actors.cast_anchor(p.id).unwrap().cast
        };
        assert!(sample(&mut actors, &peer).is_none());
        assert_eq!(actors.look(peer.id).unwrap().1, "1hs");
        // The old actor can still draw, but the new cast belongs to the bow.
        peer.worn = bow;
        peer.pose = OtherPlayerPose::Cast {
            skill: 392, serial: 1, level: Some(15), target_hd: Some([28., 24.]), rates: None, stand,
        };
        let pending = sample(&mut actors, &peer);
        actors.looks.insert(key, LookState::Ready(new));
        let ready = sample(&mut actors, &peer);
        assert_eq!(pending, None, "new cast consumed by the previous weapon, ready={ready:?}");
        let played = ready.expect("cast must survive the pending weapon change");
        assert_eq!((played.serial, played.clip.as_str()), (1, "bow_skill3_A1"));
        let stamp = actors.actor(peer.id).unwrap().action_stamp();
        assert_eq!(sample(&mut actors, &peer), Some(played));
        assert_eq!(actors.actor(peer.id).unwrap().action_stamp(), stamp);
    }

    #[test]
    #[ignore = "installed Warlock locomotion and action clips, serial CPU batch"]
    fn installed_peer_swap_retries_only_the_withheld_cast() {
        let root = PathBuf::from(std::env::var_os("D2R_ROOT").expect("D2R_ROOT"));
        d2r_assets::gamefiles::init_from_env().expect("installed game data");
        let mut loader = Loader::open(&root).unwrap();
        let flail = vec![("fla".into(), "rarm".into())];
        let bow = vec![("sbw".into(), "rarm".into())];
        let first = loader.load_loco(7, &flail).0.unwrap();
        assert!(!first.actions_ready);
        let full = loader.load(7, &bow).0.unwrap();
        assert!(full.actions_ready);
        let old = request_key(7, &flail);
        let new = request_key(7, &bow);
        let mut actors = Others::new(root);
        actors.looks.insert(old.clone(), LookState::Ready(first.clone()));
        actors.looks.insert(new.clone(), LookState::Loading);
        let floor = |_: f32, _: f32| Some(3.);
        let mut p = OtherPlayer {
            id: 9, generation: 1, class: 7, ground_hd: [20., 24.], worn: flail.clone(), corpse_of: None,
            pose: OtherPlayerPose::Cast {
                level: None,
                skill: 392, serial: 1, target_hd: Some([28., 24.]), rates: None,
                stand: crate::locomotion::HeroMotion { mode: Locomotion::Neutral, rate: 1. },
            },
        };
        let sample = |a: &mut Others, p: &OtherPlayer| {
            a.sample(std::slice::from_ref(p), &floor, 0.);
            a.cast_anchor(p.id).unwrap().cast
        };
        // Present only real first-stage clips until the new family is ready.
        assert!(sample(&mut actors, &p).is_none());
        p.worn = bow;
        assert!(sample(&mut actors, &p).is_none());
        actors.looks.insert(new, LookState::Ready(full));
        let played = sample(&mut actors, &p).unwrap();
        assert_eq!((played.serial, played.clip.as_str()), (1, "bow_skill3_A1"));
        // Pending replacement keeps the playing actor. The eventual swap drops its anchor.
        actors.looks.insert(old.clone(), LookState::Loading);
        p.worn = flail;
        assert_eq!(sample(&mut actors, &p).as_ref(), Some(&played));
        // The replacement arrives in two stages. Neither may replay the bow serial.
        actors.looks.insert(old.clone(), LookState::Ready(first.clone()));
        assert!(sample(&mut actors, &p).is_none());
        actors.looks.insert(old, LookState::Ready(loader.actions(&first).unwrap()));
        assert!(sample(&mut actors, &p).is_none());
        assert_eq!(actors.look(p.id).unwrap().1, "1hs");
        if let OtherPlayerPose::Cast { serial, .. } = &mut p.pose {
            *serial = 2;
        }
        assert_eq!(sample(&mut actors, &p).unwrap().serial, 2);
    }

    #[test]
    #[ignore = "installed Warlock locomotion and action clips, serial CPU batch"]
    fn installed_stationary_peer_uses_ready_actions_without_a_weapon_change() {
        let root = PathBuf::from(std::env::var_os("D2R_ROOT").expect("D2R_ROOT"));
        d2r_assets::gamefiles::init_from_env().expect("installed game data");
        let mut loader = Loader::open(&root).unwrap();
        let worn = vec![("sbw".into(), "rarm".into())];
        let first = loader.load_loco(7, &worn).0.unwrap();
        assert!(!first.actions_ready);
        let full = loader.actions(&first).unwrap();
        let key = request_key(7, &worn);
        let mut actors = Others::new(root);
        actors.looks.insert(key.clone(), LookState::Ready(first));
        let floor = |_: f32, _: f32| Some(3.);
        let stand = crate::locomotion::HeroMotion { mode: Locomotion::Neutral, rate: 1. };
        let cast = |serial, level| OtherPlayerPose::Cast {
            skill: 392, serial, level: Some(level), target_hd: Some([28., 24.]), rates: None, stand,
        };
        let peer = |id| OtherPlayer {
            id, generation: 1, class: 7, ground_hd: [20., 24.], worn: worn.clone(),
            corpse_of: None, pose: cast(1, 5),
        };
        let mut rows = [peer(9), peer(10), peer(11), peer(12)];
        actors.sample(&rows, &floor, 0.016);
        for p in &rows {
            assert!(actors.cast_anchor(p.id).unwrap().cast.is_none());
        }
        // Keep one stationary cast, cancel another, replace one assignment and
        // supersede the last cast before the original look's actions are ready.
        rows[1].pose = OtherPlayerPose::Loco(stand);
        rows[2].generation += 1;
        rows[2].pose = OtherPlayerPose::Loco(stand);
        rows[3].pose = cast(2, 15);
        actors.looks.insert(key, LookState::Ready(full));
        actors.sample(&rows, &floor, 0.016);
        for id in [10, 11] {
            assert!(actors.cast_anchor(id).unwrap().cast.is_none());
        }
        let current = |a: &Others, id| {
            let play = a.cast_anchor(id).unwrap().cast.expect("ready unchanged look must play the current cast");
            assert_eq!(play.clip, "bow_skill3_A1");
            (play.serial, a.actor(id).unwrap().action_serial().unwrap())
        };
        let started = [9, 12].map(|id| current(&actors, id));
        assert_eq!([started[0].0, started[1].0], [1, 2]);
        actors.sample(&rows, &floor, 0.016);
        assert_eq!([9, 12].map(|id| current(&actors, id)), started);
        rows[2].pose = cast(2, 1);
        actors.sample(&rows, &floor, 0.016);
        assert_eq!(current(&actors, 11).0, 2);
    }

    #[test]
    fn request_keys_ignore_the_worn_order() {
        let a = request_key(1, &[("cap".into(), "head".into()), ("ssd".into(), "rarm".into())]);
        let b = request_key(1, &[("ssd".into(), "rarm".into()), ("cap".into(), "head".into())]);
        assert_eq!(a, b);
        assert_ne!(a, request_key(2, &[("cap".into(), "head".into()), ("ssd".into(), "rarm".into())]));
    }

    /// One launch: every class bare, a Sorceress with a sword and shield and a second request with the same
    /// appearance (one shared set), loaded through the loader as the world does.
    #[test]
    #[ignore = "requires the original installed hero assets"]
    fn installed_other_player_looks_load_and_share() {
        let root = std::env::var_os("D2R_ROOT").map_or_else(|| ".".into(), PathBuf::from);
        d2r_assets::gamefiles::init_from_env().expect("installed game data");
        let mut l = Loader::open(&root).unwrap();
        for class in 0..8u8 {
            let (look, _) = l.load(class, &[]);
            let look = look.unwrap_or_else(|e| panic!("class {class}: {e}"));
            assert!(look.neutral().is_some() && look.clips.dead.is_some() && look.clips.death.is_some(), "class {class}: {:?}", look.clips.notes);
            println!("others class {class} {} family {} loco {:?} death {:?} dead {:?}", look.key, look.family, look.clips.loco.iter().map(|r| &r.2).collect::<Vec<_>>(), look.clips.death, look.clips.dead);
            new_actor(&look, [0.; 3]).unwrap();
        }
        let worn = [("ssd".to_string(), "rarm".to_string()), ("buc".to_string(), "larm".to_string()), ("qui".to_string(), "tors".to_string())];
        let (a, models) = l.load(1, &worn);
        let a = a.unwrap();
        println!("others armed {} family {} items {:?} models {} notes {:?}", a.key, a.family, a.items.iter().map(|i| &i.unit).collect::<Vec<_>>(), models.len(), a.clips.notes);
        assert_ne!(a.family, "hth");
        assert_eq!(a.items.len(), 2);
        let (b, again) = l.load(1, &[worn[1].clone(), worn[0].clone(), worn[2].clone()]);
        assert!(Arc::ptr_eq(&a, &b.unwrap()) && again.is_empty());
    }

    /// The batch path without a device: looks requested before the world opens load on the tracker's thread, and
    /// the staged teardown names every part and returns at once (the loader thread is detached and ends when its
    /// channel closes).
    #[test]
    #[ignore = "needs the installed game data (D2R_ROOT, D2R_GAME_FILES)"]
    fn installed_prewarm_loads_before_the_world_and_teardown_is_staged() {
        let root = std::env::var_os("D2R_ROOT").map_or_else(|| ".".into(), PathBuf::from);
        d2r_assets::gamefiles::init_from_env().expect("installed game data");
        let mut o = Others::new(root);
        let worn = [("ssd".to_string(), "rarm".to_string()), ("lrg".to_string(), "larm".to_string())];
        o.prewarm(3, &worn);
        o.prewarm(0, &[]);
        o.prewarm(3, &[worn[1].clone(), worn[0].clone()]);
        assert_eq!(o.looks.len(), 2, "one request per look");
        let t = std::time::Instant::now();
        while !o.looks_settled() {
            assert!(t.elapsed().as_secs() < 120, "looks not loaded in 120 s");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(o.looks.values().all(|s| matches!(s, LookState::Ready(_))));
        assert_eq!(o.items.len(), 2, "the short sword and the large shield units");
        println!("others prewarm: 2 looks loaded in {:.1} s (locomotion)", t.elapsed().as_secs_f32());
        // The second stage: the same looks with their action clips, over the same meshes and textures. It is compared
        // against the first stage as adopted (`first_stage`): on a loaded host the action stage can already be in
        // when the loop above ends, since `looks_settled` adopts.
        let full = |o: &Others| o.looks.values().all(|s| matches!(s, LookState::Ready(l) if l.actions_ready));
        while !full(&o) {
            o.adopt();
            assert!(t.elapsed().as_secs() < 600, "action clips not added in 600 s");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(o.first_stage.len(), 2, "both first stages adopted");
        for (request, s) in &o.looks {
            let LookState::Ready(l) = s else { unreachable!() };
            let (clips, textures) = o.first_stage[request];
            assert_eq!(Arc::as_ptr(&l.set.textures) as usize, textures, "{}: one texture payload for both stages", l.key);
            assert!(l.set.clip_count() > clips, "{}: action clips added", l.key);
            println!("others prewarm: {} clips {clips} -> {} (action modes {}, skill clips {})", l.key, l.set.clip_count(), l.actions.modes.len(), l.actions.skills.len());
        }
        println!("others prewarm: action clips added by {:.1} s", t.elapsed().as_secs_f32());
        let mut marks = Vec::new();
        let t = std::time::Instant::now();
        o.teardown(&mut |m| marks.push(m.to_string()));
        assert!(t.elapsed().as_secs_f32() < 2., "teardown {:.1} s", t.elapsed().as_secs_f32());
        assert_eq!(marks.first().map(String::as_str), Some("others loader channels"));
        assert_eq!(marks.last().map(String::as_str), Some("others dropped"));
        println!("others teardown {:.3} s: {marks:?}", t.elapsed().as_secs_f32());
    }

    #[test]
    fn others_solo_fast_path_preserves_remote_peer_check() {
        assert!(solo_fast_path_for(true, true, true), "solo + tint ready + switch on -> fast path");
        assert!(!solo_fast_path_for(false, true, true), "remote peer present -> full peer/shapeshift path");
        assert!(!solo_fast_path_for(true, false, true), "tint not yet ready -> must poll tint.ready");
        assert!(!solo_fast_path_for(false, false, true), "remote peer + tint not ready -> full path");
        assert!(!solo_fast_path_for(true, true, false), "rollback D2R_ACTOR_FAST_STAGE=0 -> full path");
    }

    #[test]
    fn decode_worn_resilient_drops_broken_item_and_falls_back_bare() {
        let types = "ItemType\tCode\tEquiv1\tEquiv2\n\
            Weapon\tweap\t\t\nSword\tswor\tweap\t\nArmor\tarmo\t\t\n\
            Body\ttors\tarmo\t\nShield\tshld\tarmo\t\nShieldItem\tshie\tshld\t\n\
            Helm\thelm\tarmo\t\nCirclet\tcirc\thelm\t\n";
        let weapons = "name\ttype\tcode\talternategfx\t1or2handed\t2handed\twclass\t2handedwclass\n\
            Unmapped\tswor\tbad\t\t0\t0\t1hs\t1hs\n\
            OneHand\tswor\tssd\t\t0\t0\t1hs\t\n";
        let armor = "name\tcode\talternategfx\ttype\trArm\tlArm\tTorso\tLegs\trSPad\tlSPad\t2handed\n\
            Plate\tplt\t\ttors\t2\t2\t2\t2\t2\t2\t0\n\
            OddShield\tbuc\t\tshie\t0\t0\t0\t0\t0\t0\t1\n";
        let misc = "name\tcode\talternategfx\ttype\n";
        let charstats = "class\tbaseWClass\nPaladin\thth\n";
        let json = br#"[{"ssd":{"asset":"sword/short_sword"}},{"buc":{"asset":"shield/buckler"}}]"#;
        let items = Items::from_texts(types, [weapons, armor, misc], charstats, json).unwrap();

        let worn = vec![("bad".into(), "rarm".into()), ("plt".into(), "tors".into())];
        let a = decode_worn_resilient(&items, "Paladin", &worn).unwrap();
        assert_eq!(a.variants, ["hvy"; 6].map(String::from));
        assert!(a.held.is_empty());
        assert_eq!(a.family, "hth");

        let combo = vec![("ssd".into(), "rarm".into()), ("buc".into(), "larm".into()), ("plt".into(), "tors".into())];
        let bare = decode_worn_resilient(&items, "Paladin", &combo).unwrap();
        assert_eq!(bare.variants, ["lit"; 6].map(String::from));
        assert!(bare.held.is_empty());
        assert_eq!(bare.family, "hth");
    }

    #[test]
    fn decode_worn_resilient_mounts_warlock_grim_and_qgrm_beside_1h_and_2h_melee() {
        let types = "ItemType\tCode\tEquiv1\tEquiv2\n\
            Weapon\tweap\t\t\nMelee\tmele\tweap\t\nKnife\tknif\tmele\t\n\
            Sword\tswor\tmele\t\nSpear\tspea\tmele\t\nStaff\tstaf\tmele\t\n\
            Armor\tarmo\t\t\nShield\tshld\tarmo\t\nGrimoire\tgrim\tshld\twarl\n\
            SacredGrimoire\tqgrm\tgrim\tct1a\n";
        let weapons = "name\ttype\tcode\talternategfx\t1or2handed\t2handed\twclass\t2handedwclass\tcomponent\n\
            Dagger\tknif\tdgr\tdgr\t0\t0\t1ht\t1ht\t5\n\
            TwoHandSword\tswor\t2hs\tclm\t1\t1\t1hs\t2hs\t5\n\
            Spear\tspea\tspr\tspr\t0\t1\t2ht\t2ht\t5\n\
            ShortStaff\tstaf\tsst\tbst\t0\t1\tstf\tstf\t5\n";
        let armor = "name\tcode\talternategfx\ttype\tcomponent\n\
            OccultTome\tv11\twa1\tgrim\t10\n\
            AbyssalSacred\t@v5\twa5\tqgrm\t10\n";
        let misc = "name\tcode\talternategfx\ttype\n";
        let charstats = "class\tbaseWClass\nWarlock\thth\n";
        let json = br#"[
            {"dgr":{"asset":"knife/dagger"}},
            {"2hs":{"asset":"sword/two_handed_sword"}},
            {"spr":{"asset":"spear/spear"}},
            {"sst":{"asset":"staff/short_staff"}},
            {"v11":{"asset":"grimoires/oldbook"}},
            {"@v5":{"asset":"grimoires/grimoire"}}
        ]"#;
        let items = Items::from_texts(types, [weapons, armor, misc], charstats, json).unwrap();

        for (main, off, main_loc, off_loc, fam, main_unit, off_unit) in [
            ("dgr", "v11", "rarm", "larm", "1ht", "data/hd/items/weapon/knife/dagger.json", "data/hd/items/armor/grimoires/oldbook.json"),
            ("dgr", "@v5", "rarm", "larm", "1ht", "data/hd/items/weapon/knife/dagger.json", "data/hd/items/armor/grimoires/grimoire.json"),
            ("2hs", "v11", "rarm", "larm", "2hs", "data/hd/items/weapon/sword/two_handed_sword.json", "data/hd/items/armor/grimoires/oldbook.json"),
            ("2hs", "@v5", "rarm", "larm", "2hs", "data/hd/items/weapon/sword/two_handed_sword.json", "data/hd/items/armor/grimoires/grimoire.json"),
            ("2hs", "@v5", "larm", "rarm", "2hs", "data/hd/items/weapon/sword/two_handed_sword.json", "data/hd/items/armor/grimoires/grimoire.json"),
            ("spr", "@v5", "rarm", "larm", "2ht", "data/hd/items/weapon/spear/spear.json", "data/hd/items/armor/grimoires/grimoire.json"),
            ("sst", "@v5", "rarm", "larm", "stf", "data/hd/items/weapon/staff/short_staff.json", "data/hd/items/armor/grimoires/grimoire.json"),
        ] {
            let worn = vec![(main.into(), main_loc.into()), (off.into(), off_loc.into())];
            let a = decode_worn_resilient(&items, "Warlock", &worn).unwrap();
            assert_eq!(a.family, fam, "{main}@{main_loc} + {off}@{off_loc}");
            assert_eq!(a.held, vec![(5, main_unit.into()), (7, off_unit.into())]);
        }

        let unequipped = decode_worn_resilient(&items, "Warlock", &[("2hs".into(), "rarm".into())]).unwrap();
        assert_eq!(unequipped.family, "2hs");
        assert_eq!(unequipped.held, vec![(5, "data/hd/items/weapon/sword/two_handed_sword.json".into())]);
    }

    #[test]
    fn world_grimoire_uses_bind_pose_and_authored_visible_layers() {
        let grimoire_json = serde_json::json!({
            "entities": [
                {"components": [{"type": "SkeletonDefinitionComponent", "filename": "data/hd/items/dropped_items/skeleton/dropped_items_grimoire.skeleton"}]},
                {"components": [{"type": "ModelDefinitionComponent", "filename": "data/hd/items/armor/grimoires/grimoire/grimoire.model", "visibleLayers": 8}]}
            ]
        });
        let bytes = serde_json::to_vec(&grimoire_json).unwrap();
        assert!(!crate::equip::has_player_item_animation(&bytes));
        assert_eq!(
            crate::equip::item_unit_layers(&bytes),
            vec![("data/hd/items/armor/grimoires/grimoire/grimoire_lod0.model".into(), 8)]
        );
        let bow_json = serde_json::json!({
            "entities": [
                {"components": [{"type": "PlayerAttachedItemAnimationComponent", "stateMachineTable": []}]}
            ]
        });
        assert!(crate::equip::has_player_item_animation(&serde_json::to_vec(&bow_json).unwrap()));
    }
}

/// Predicate for skipping peer overhead/tint polling in `stage_with_fitted_body`
/// when solo (no remote player units) and tint pipelines are already ready.
fn solo_fast_path(units_empty: bool, tint_ready: bool) -> bool {
    solo_fast_path_for(units_empty, tint_ready, crate::map_actor::actor_fast_stage_on())
}
fn solo_fast_path_for(units_empty: bool, tint_ready: bool, enabled: bool) -> bool {
    enabled && units_empty && tint_ready
}

/// Opt-in native witness of the drawn run clip phase.
/// With `D2R_RUN_PHASE_TRACE=1` every flip of a drawn player between moving and standing prints one line with
/// the standing gap, the clip time after the flip and whether an accepted ground leg was supplied. A held route whose
/// legs join keeps the run phase; a resume at clip time 0 after a short gap is the
/// reset the user reported. Off by default; drawing is unchanged either way.
pub fn run_phase_trace_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_RUN_PHASE_TRACE").is_ok_and(|v| v.trim() == "1"))
}

pub fn run_phase_trace(id: u32, moving: bool, leg: bool, dt: f32, clip_t: Option<f32>, action: bool) {
    use std::collections::BTreeMap;
    use std::sync::Mutex;
    // id -> (moving, seconds in the current state, clip time at the end of the last moving stretch)
    static STATE: Mutex<BTreeMap<u32, (bool, f32, Option<f32>)>> = Mutex::new(BTreeMap::new());
    let Ok(mut state) = STATE.lock() else { return };
    let entry = state.entry(id).or_insert((moving, 0., None));
    if entry.0 == moving {
        entry.1 += dt;
        if moving {
            entry.2 = clip_t;
        }
        return;
    }
    let held_for = entry.1;
    let before = entry.2;
    println!(
        "run_phase: player {id} {} after {held_for:.3}s clip_t {} (last run clip_t {}) leg {leg} action {action}",
        if moving { "RESUME run" } else { "STAND" },
        clip_t.map_or("-".into(), |t| format!("{t:.3}")),
        before.map_or("-".into(), |t| format!("{t:.3}")),
    );
    *entry = (moving, 0., if moving { clip_t } else { before });
}

