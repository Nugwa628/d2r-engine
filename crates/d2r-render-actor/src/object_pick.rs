//! object_pick: hover inputs of HD object models drawn by
//! `map_actor::ModelInstances`, for a world host that draws server-supplied objects. The first user is the
//! class-267 stash (d2r-client `stash_pick`). Pick bounds come from the raw20 rows the host actually staged this
//! frame, so the hover follows the rendered object; nothing here invents a hit area.
//!
//! # Sources
//!
//! - **Definition:** the camp reading of an HD unit definition (viewer `camp_fx::hd_object`), ported:
//!   - root `UnitRootComponent.rotationOverride` (x, y, z, w; identity when absent), `doNotInheritRotation`,
//!     `doNotUseHDHeight` and `state_machine_filename`;
//!   - per entity, each `ModelDefinitionComponent.filename` with the entity's `TransformDefinitionComponent`
//!     position / orientation (zero / identity when absent) and whether the entity has a
//!     `PhysicsClothDefinitionComponent`.
//! - **Installed path:** the authored model path when installed, else its `_lod0.model` (camp rule; the authored
//!   torso paths are absent from the storage).
//! - **Geometry:** what `ModelInstances` draws:
//!   - static parts: the authored raw20 rows;
//!   - cloth parts: the bind pose;
//!   - skinned non-cloth parts: only with the CPU Neutral pose of `d2r_map::generation::object_pose`, else the
//!     load refuses them.
//!   - The rows do not change per frame, so the drawn geometry of an instance is its loaded rows under its staged
//!     world. There is no clip to sample for hover.
//! - **Which instances drew:** `ModelInstances::stage_terrain_with_directional_count` walks `worlds` in order:
//!   - it stops at the first instance without a donor window (returns early);
//!   - after the first full ring it skips the rest;
//!   - an error returns.
//!   - So the staged instances are exactly the first `drawn_last_frame` entries of the list passed to the last
//!     stage call ([`staged`]). An owner with any part outside that prefix is left out: partly drawn means
//!     unknown geometry.
//! - **Screen rectangle:** the corner projection of `map_cows::external_bounds` (row-vector `vp`, y down,
//!   `None` when a corner is behind the eye).
//! - **Exact hit:** the existing rigid-triangle test `ground_item::pick::nearest`, as the weapon refinement of
//!   `map_cows::corpse_pick` uses it.
//!
//! # Placement (HYPOTHESIS, as in camp; console label [`PLACEMENT`])
//!
//! - root = `actor_world(rotationOverride, heading 0, [x, ground y, z])`;
//! - part world = part transform × root.
//! - The object heading (`doNotInheritRotation` false selects the unit-heading branch) is UNRESOLVED.
//! - The ground height is the host's terrain (camp used y 0).
//! - The stash in the camp scene is drawn with this rule (GPU result 2026-11-19 05:30, wiki "Rogue Encampment
//!   objects and lights"). It has no human approval.
//!
//! # Class 267 (installed storage, read locally 2026-11-27 with the object_clips / gamefile_fetch tools)
//!
//! - `data/hd/objects/chests/bank.json`:
//!   - `rotationOverride` (0, 0.3826834, 0, 0.9238795), `doNotInheritRotation` false, `doNotUseHDHeight` false;
//!   - `state_machine_filename` "" and no animations;
//!   - skeleton `bank/skeleton/bank.skeleton` (not in the storage);
//!   - one part `bank/model/torso.model` with no TransformDefinitionComponent.
//! - Storage: `torso_lod0..4.model`, three textures, and `bank_state_machine.json`:
//!   - a Neutral state (modeId 0) bound to `bank_neutral.animation`;
//!   - the definition does not reference it, and the clip file is not installed.
//! - `torso_lod0.model`: one mesh `chest_bank1Shape`, render layer 1, **not skinned**, 0 bones, 4161 vertices,
//!   1 group (Albedo `chest_bank_ALB.texture`).
//! - So the stash is a static part, and its hover bounds need no animation input.
//!
//! # UNRESOLVED
//!
//! - Object heading and ground height (above).
//! - The live object mode (0x0E). A static single-mesh part does not change with mode; mode-mesh objects (render
//!   layers per mode) do.
//! - Original hover priority between objects and monsters (host policy in `stash_pick::pick_world`).
//!
//! # Regular objects first (preset binding, joined 2026-11-27)
//!
//! - The regular game path draws every type-2 preset object of the generated plan
//!   (`world_host::camp_fx::load_models` -> `CampModels`); the class-267 stash of a town plan is one of them.
//! - A server object the client is told about (0x51) that stands on such a preset object is **bound** to it
//!   ([`bind_presets`]): same objects.txt record, same subtile. Its hover bounds then come from the regular drawn
//!   instance ([`preset_bounds`], the same staged-prefix rule over `CampModels::worlds`), and the server object
//!   set (`actors`) does not draw it.
//! - Only an unbound server object is drawn by the server object set, so no object is hidden and none is drawn twice.
//! - A preset that two server objects claim binds neither (ambiguous: not pickable, the preset still draws).
//! - Sources and labels:
//!   - CPU check (installed objects.txt, local mirror, 2026-11-27): record 267 (compiled order without the `Expansion`
//!     row) has `*ID` 267, `Name` bank, so for the stash `PresetUnit::objects_record` and the server's object class
//!     are the same number. 14 other rows have an `*ID` different from their record index; which of the two a server
//!     class names for those rows is UNRESOLVED (no other class is bound today).
//!   - HYPOTHESIS: the server creates a preset object at its preset subtile (legacy code reconstruction, D2MOO room
//!     preset spawn), so a server object and its preset share the subtile. Not compared with a live 0x51.
//!   - Same HD frame: the host passes the server object's HD ground position in the scene's plan frame (the frame of
//!     `PresetUnit::hd`, `subtile * 2`), as for monsters; same subtile = both HD axes within 1 unit.

use crate::map_actor::{actor_world, ModelInstances};
use crate::map_viewer::{mul, transform, M4};
use d2r_map::caster_bounds::raw20_world_aabb;
use serde_json::Value;

/// Console label of the placement rule.
pub const PLACEMENT: &str = "HYPOTHESIS (camp rule): root = rotationOverride with object heading 0 at [x, host ground y, z], part world = part transform x root; object heading UNRESOLVED";

/// One model part of an HD object definition.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectPart {
    /// Entity name in the HD definition JSON (e.g. `entity_torso`, `entity_letters`).
    pub entity_name: String,
    /// `ModelDefinitionComponent.filename` as authored.
    pub model: String,
    /// The entity's `TransformDefinitionComponent` position (zero when absent).
    pub position: [f32; 3],
    /// Its orientation x, y, z, w (identity when absent).
    pub orientation: [f32; 4],
    /// Its scale x, y, z (unit `[1., 1., 1.]` when absent).
    pub scale: [f32; 3],
    /// The entity has a `PhysicsClothDefinitionComponent`.
    pub cloth: bool,
    /// Authored ModelDefinitionComponent visibility mask.
    pub visible_layers: Option<u32>,
    /// The entity has an `EntityAttachmentDefinitionComponent` (a weapon or shield held by the object).
    pub attachment: bool,
}

/// Authored `PointLightDefinitionComponent` carried by an HD object definition
/// (e.g. Horadric Malus `malus.json` power 5000 radius 10, `e_flag.json` power 100 radius 15).
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectPointLight {
    pub entity: String,
    pub position: [f32; 3],
    pub color: [f32; 3],
    pub power: f32,
    pub radius: f32,
    pub attenuation: f32,
    pub diffuse_contribution: f32,
    pub specular_contribution: f32,
}

/// The fields of an HD object definition that placement and hover read.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectDefinition {
    pub path: String,
    pub root_rotation: [f32; 4],
    /// The root entity's `TransformDefinitionComponent` position (zero when absent).
    pub root_position: [f32; 3],
    /// The root entity's `TransformDefinitionComponent` scale (unit `[1., 1., 1.]` when absent).
    pub root_scale: [f32; 3],
    pub do_not_inherit_rotation: Option<bool>,
    pub do_not_use_hd_height: Option<bool>,
    /// `UnitRootComponent.state_machine_filename`; `None` when empty or absent.
    pub state_machine: Option<String>,
    /// `UnitRootComponent.hideAllMeshWhenInOpenedMode` (e.g. static Act II desert doors, gates, Ancients Gateway).
    pub hide_all_mesh_when_opened: bool,
    pub parts: Vec<ObjectPart>,
    /// Authored `PointLightDefinitionComponent`s of this object definition.
    pub point_lights: Vec<ObjectPointLight>,
}

/// Emit authored `PointLightDefinitionComponent`s from live unbound `ServerObjects`
/// (e.g. Horadric Malus `rec=108` glow that extinguishes when taken in mode 2). Off: `D2R_SERVER_OBJ_LIGHTS=0`.
pub fn server_object_lights_on() -> bool {
    std::env::var("D2R_SERVER_OBJ_LIGHTS").map_or(true, |v| v.trim() != "0")
}

/// Apply `UnitRootComponent.hideAllMeshWhenInOpenedMode` on opened doors and objects, with or
/// without a moving `ObjectAnim` clip (see [`hides_all_mesh_in_mode`]). Off: `D2R_HIDE_OPENED_DOOR=0`.
pub fn hide_opened_door_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_HIDE_OPENED_DOOR").map_or(true, |v| v != "0"))
}

/// Whether a definition with `UnitRootComponent.hideAllMeshWhenInOpenedMode` = `flag` draws no mesh in the shown
/// object mode `mode`. The open-door modes are Opened (2) and the two blocked-open modes Special2 (4, a corpse in
/// the doorway) and Special3 (5, a unit in the doorway): a blocked door stays open. Operating (1) and the closing
/// mode (3) keep the mesh so the swing clip plays first. Retail captures: the Cloister door swings, then its
/// leaves vanish; the small catacombs door (one classic Operating frame) vanishes at once; a Blocked Door shows the
/// empty doorway.
/// `animated`: the definition has a moving mode clip. `D2R_HIDE_ANIMATED_OPEN=0` keeps the earlier rule
/// (only definitions without a moving clip, only Opened).
pub fn hides_all_mesh_in_mode(flag: bool, animated: bool, mode: u8) -> bool {
    if !flag || !hide_opened_door_on() {
        return false;
    }
    if !hide_animated_open_on() {
        return !animated && mode == 2;
    }
    matches!(mode, 2 | 4 | 5)
}

fn hide_animated_open_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_HIDE_ANIMATED_OPEN").map_or(true, |v| v != "0"))
}

/// Per-mode mesh render-layer masks resolved from `ModelDefinitionComponent.visibleLayers` plus
/// `SetSingleMeshLayerVisibility` events in `animation/combined.timelines` across Neutral / Operating / Opened
/// and the special modes 3..7 (`special0`..`special4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectModeLayers {
    pub neutral: u32,
    pub operating: u32,
    pub opened: u32,
    /// Modes 3..7 (`special0`..`special4` clips). A mode without its own timeline keeps the Neutral mask.
    pub special: [u32; 5],
}

impl ObjectModeLayers {
    pub const fn constant(mask: u32) -> Self {
        Self { neutral: mask, operating: mask, opened: mask, special: [mask; 5] }
    }
    pub const fn union_mask(&self) -> u32 {
        let s = &self.special;
        self.neutral | self.operating | self.opened | s[0] | s[1] | s[2] | s[3] | s[4]
    }
    pub const fn mask_for_mode(&self, mode: u8) -> u32 {
        match mode {
            1 => self.operating,
            2 => self.opened,
            3..=7 => self.special[mode as usize - 3],
            _ => self.neutral,
        }
    }
    pub const fn is_mode_varying(&self) -> bool {
        let s = &self.special;
        self.neutral != self.operating
            || self.neutral != self.opened
            || self.neutral != s[0]
            || self.neutral != s[1]
            || self.neutral != s[2]
            || self.neutral != s[3]
            || self.neutral != s[4]
    }
}

/// The special modes 3..7 take their `special0`..`special4` timelines (the Arreat Summit statues hide every
/// mesh in mode 4) and attachment parts take the events marked `applyToAttachments`.
/// Off: `D2R_OBJECT_SPECIAL_LAYERS=0` (modes 3..7 draw the Neutral mask, attachments keep their own mask).
pub fn object_special_layers_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_OBJECT_SPECIAL_LAYERS").map_or(true, |v| v != "0"))
}

/// Apply authored `TransformDefinitionComponent.scale` (root + part entities, 30 installed
/// object definitions including `snake_woman_shrine` 0.88, `ancients_altar` [0.85, 0.95, 0.85], doors, statues,
/// chests, and skeletons). Off: `D2R_OBJECT_SCALE=0`.
pub fn object_scale_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_OBJECT_SCALE").map_or(true, |v| v != "0"))
}

/// Apply `t=0`
/// `SetSingleMeshLayerVisibility` events from an object's Neutral `animation/combined.timelines`
/// onto `entity_torso.visibleLayers` (restoring `Shrine_skullsShape` layer 16 on `magic_shrines_caves_act_1`,
/// hanging banners on `horn_shrine` / `deer_shrine`, and hiding `stele_shrine` layer 8 in Neutral).
/// Off: `D2R_OBJECT_TIMELINE_LAYERS=0`.
pub fn object_timeline_layers_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_OBJECT_TIMELINE_LAYERS").map_or(true, |v| v != "0"))
}

/// One timeline mesh-layer visibility event (`SetSingleMeshLayerVisibility` or `SetMeshLayerVisibility`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerVisOp {
    SetSingle(u32, bool),
    SetMask(u32),
}

/// The `SetSingleMeshLayerVisibility` and `SetMeshLayerVisibility` events of one timeline that reach a part
/// (`attachment`: `SetSingleMeshLayerVisibility` events marked `applyToAttachments`, else `applyToSelf` plus
/// `SetMeshLayerVisibility` full-mask writes), sorted by time.
fn timeline_vis_events(timeline: &Value, only_t0: bool, attachment: bool) -> Vec<(f64, LayerVisOp)> {
    let mut evs: Vec<(f64, LayerVisOp)> = Vec::new();
    for ev in timeline.get("animationEvents").and_then(Value::as_array).into_iter().flatten() {
        let Some(kind) = ev.get("type").and_then(Value::as_str) else { continue };
        let ts = ev.get("eventTimestamp").and_then(Value::as_f64).unwrap_or(0.0);
        if only_t0 && ts > 1e-4 {
            continue;
        }
        match kind {
            "SetSingleMeshLayerVisibility" => {
                let mut layer: Option<u32> = None;
                let mut visible: Option<bool> = None;
                let mut apply_self = true;
                let mut apply_attachments = false;
                for param in ev.get("eventParams").and_then(Value::as_array).into_iter().flatten() {
                    match param.get("parameterName").and_then(Value::as_str) {
                        Some("meshRenderLayer") => {
                            layer = param.get("value").and_then(Value::as_u64).and_then(|x| u32::try_from(x).ok());
                        }
                        Some("visible") => {
                            visible = param.get("value").and_then(Value::as_bool);
                        }
                        Some("applyToSelf") => {
                            if let Some(b) = param.get("value").and_then(Value::as_bool) {
                                apply_self = b;
                            }
                        }
                        Some("applyToAttachments") => {
                            if let Some(b) = param.get("value").and_then(Value::as_bool) {
                                apply_attachments = b;
                            }
                        }
                        _ => {}
                    }
                }
                let applies = if attachment { apply_attachments } else { apply_self };
                if applies && let (Some(bit), Some(vis)) = (layer, visible) {
                    evs.push((ts, LayerVisOp::SetSingle(bit, vis)));
                }
            }
            "SetMeshLayerVisibility" if !attachment => {
                for param in ev.get("eventParams").and_then(Value::as_array).into_iter().flatten() {
                    if param.get("parameterName").and_then(Value::as_str) == Some("visibleLayers")
                        && let Some(mask) = param.get("value").and_then(Value::as_u64).and_then(|x| u32::try_from(x).ok())
                    {
                        evs.push((ts, LayerVisOp::SetMask(mask)));
                    }
                }
            }
            _ => {}
        }
    }
    evs.sort_by(|a, b| a.0.total_cmp(&b.0));
    evs
}

fn apply_vis(mut mask: u32, evs: &[(f64, LayerVisOp)], until: f64) -> u32 {
    for &(t, op) in evs {
        if t > until {
            break;
        }
        match op {
            LayerVisOp::SetSingle(bit, true) => mask |= bit,
            LayerVisOp::SetSingle(bit, false) => mask &= !bit,
            LayerVisOp::SetMask(full) => mask = full,
        }
    }
    mask
}

fn apply_timeline_vis_events(timeline: &Value, mask: u32, only_t0: bool, attachment: bool) -> u32 {
    apply_vis(mask, &timeline_vis_events(timeline, only_t0, attachment), f64::INFINITY)
}

/// ancients-fx 1211: a part without an attachment component other than the torso takes the timeline layer events
/// (`applyToSelf`) on its own authored `visibleLayers`, as the torso does, and a part authored `visibleLayers` 0 is
/// kept when a mode's events show one of its layers (the Arreat Summit statues: `entity_statue_flesh` /
/// `entity_flesh` 0, shown by `special0` layer 2048; `entity_statue_gold` / `entity_gold` 0, shown by `operating`
/// / `opened` layer 4096). Off: `D2R_OBJECT_PART_LAYERS=0` (such parts keep their constant authored mask and
/// parts authored 0 are dropped, as before).
pub fn object_part_layers_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_OBJECT_PART_LAYERS").map_or(true, |v| v != "0"))
}

/// ancients-fx 1211: in the special modes 3..7 the layer events apply at their timestamps on the mode clock (seconds
/// since the mode started; an event after the clip end applies once the clock passes it), instead of the mode's
/// final mask from its first frame. The statues' `special0` (1.233 s): gold 4096 off at 0, flesh 2048 on at
/// 0.1 / 0.2 s, stone 1024 off at 0.6 s (larry, moe). Off: `D2R_OBJECT_TIMED_LAYERS=0`.
pub fn object_timed_layers_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_OBJECT_TIMED_LAYERS").map_or(true, |v| v != "0"))
}

/// ancients-fx 1211: the timed layer masks of the special modes 3..7 of one part ([`object_timed_layers_on`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpecialTimedLayers {
    /// Mask at the start of each special mode (the chain of [`part_mode_timeline_layers`]).
    pub start: [u32; 5],
    /// The mode's events (time, layer visibility op), sorted; empty: the mode keeps `start`.
    pub events: [Vec<(f64, LayerVisOp)>; 5],
}

impl SpecialTimedLayers {
    /// The mask of `mode` (3..7) `since` seconds after the mode started; `None` for other modes.
    pub fn mask_at(&self, mode: u8, since: f32) -> Option<u32> {
        let i = usize::from(mode).checked_sub(3).filter(|i| *i < 5)?;
        Some(apply_vis(self.start[i], &self.events[i], f64::from(since) + 1e-4))
    }
    /// Whether any special mode has events after its start (a static mask would show their end at once).
    pub fn is_timed(&self) -> bool {
        self.events.iter().any(|e| e.iter().any(|(t, _)| *t > 1e-4))
    }
}

/// Resolves Neutral, Operating, and Opened `SetSingleMeshLayerVisibility` (`applyToSelf != false`) layer masks
/// from the object's `animation/combined.timelines` onto `base_mask`.
///
/// Mode transitions in D2R follow Neutral -> Operating -> Opened: Operating starts from the Neutral mask, and
/// Opened starts from the Operating mask (preserving Operating switches on objects like `magic_shrines_caves_act_1`,
/// `shrine_magic_sewer_2`, `desert_shrine_00`, `stone_gamma`, `obelisk_1`, `gid_b_inn_decoy`, `goo_pile`, and
/// `slime_door_1` that toggle layers in Operating and leave Opened empty) before applying any Opened events.
pub fn mode_timeline_layers(
    def_path: &str,
    state_machine: Option<&str>,
    base_mask: u32,
    read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> ObjectModeLayers {
    part_mode_timeline_layers(def_path, state_machine, base_mask, false, read)
}

/// [`mode_timeline_layers`] for one part: `attachment` parts (an `EntityAttachmentDefinitionComponent`)
/// take the events marked `applyToAttachments` instead of `applyToSelf`.
///
/// The special modes 3..7 start from the Neutral mask and each present `special<n>` timeline continues from the
/// previous present one, the order in which the legacy server sends them (the statues: 3, then 4).
pub fn part_mode_timeline_layers(
    def_path: &str,
    state_machine: Option<&str>,
    base_mask: u32,
    attachment: bool,
    read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> ObjectModeLayers {
    if !object_timeline_layers_on() || (attachment && !object_special_layers_on()) {
        return ObjectModeLayers::constant(base_mask);
    }
    let norm = def_path.replace('\\', "/");
    let timelines_path = if let Some(sm) = state_machine.filter(|s| !s.is_empty()) {
        let sm_norm = sm.replace('\\', "/");
        match sm_norm.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/animation/combined.timelines"),
            None => return ObjectModeLayers::constant(base_mask),
        }
    } else {
        let stem = norm.trim_end_matches(".json");
        format!("{stem}/animation/combined.timelines")
    };
    let Ok(bytes) = read(&timelines_path) else { return ObjectModeLayers::constant(base_mask) };
    let Ok(v) = serde_json::from_slice::<Value>(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)) else {
        return ObjectModeLayers::constant(base_mask);
    };
    let Some(timelines) = v.get("timelines").and_then(Value::as_object) else {
        return ObjectModeLayers::constant(base_mask);
    };
    let stem = norm.rsplit('/').next().unwrap_or(&norm).trim_end_matches(".json").to_ascii_lowercase();
    let find_tl = |suffix: &str| {
        let exact = format!("{stem}_{suffix}");
        let end = format!("_{suffix}");
        timelines
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&exact))
            .or_else(|| timelines.iter().find(|(k, _)| k.to_ascii_lowercase().ends_with(&end)))
            .map(|(_, tv)| tv)
    };
    let neutral = find_tl("neutral").map_or(base_mask, |tv| apply_timeline_vis_events(tv, base_mask, true, attachment));
    let operating = find_tl("operating").map_or(neutral, |tv| apply_timeline_vis_events(tv, neutral, false, attachment));
    let opened = find_tl("opened").map_or(operating, |tv| apply_timeline_vis_events(tv, operating, false, attachment));
    let mut special = [neutral; 5];
    if object_special_layers_on() {
        let mut from = neutral;
        for (n, slot) in special.iter_mut().enumerate() {
            if let Some(tv) = find_tl(&format!("special{n}")) {
                from = apply_timeline_vis_events(tv, from, false, attachment);
                *slot = from;
            }
        }
    }
    ObjectModeLayers { neutral, operating, opened, special }
}

/// ancients-fx 1211: [`part_mode_timeline_layers`]'s special-mode chain with each mode's events kept
/// ([`SpecialTimedLayers`]). `None` when the switches are off, the timelines are absent, or no special mode has
/// events after its start.
pub fn part_special_timed_layers(
    def_path: &str,
    state_machine: Option<&str>,
    base_mask: u32,
    attachment: bool,
    read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> Option<SpecialTimedLayers> {
    if !object_timed_layers_on() || !object_timeline_layers_on() || !object_special_layers_on() {
        return None;
    }
    let (stem, timelines) = object_timelines(def_path, state_machine, read)?;
    let find_tl = |suffix: &str| find_timeline(&timelines, &stem, suffix);
    let neutral = find_tl("neutral").map_or(base_mask, |tv| apply_timeline_vis_events(tv, base_mask, true, attachment));
    let mut out = SpecialTimedLayers::default();
    let mut from = neutral;
    for n in 0..5 {
        out.start[n] = from;
        if let Some(tv) = find_tl(&format!("special{n}")) {
            out.events[n] = timeline_vis_events(tv, false, attachment);
            from = apply_vis(from, &out.events[n], f64::INFINITY);
        }
    }
    out.is_timed().then_some(out)
}

/// ancients-fx 1211: whether a special mode (3..7) timeline of the definition has layer events (the scope of
/// [`object_part_layers_on`]: the Arreat Summit statues `curly` / `larry` / `moe` and `colossal_statue_1..3`).
/// The other installed definitions whose non-torso parts the `applyToSelf` events would change (Neutral / Operating
/// only: `ancients_altar` and `colossal_altar` letters, `obelisk_1`, `desert_shrine_04`, `magic_shrines_caves_act_1`,
/// `shrine_magic_sewer_2`) keep their constant authored mask: not GPU-checked (UNRESOLVED follow-up).
pub fn has_special_layer_events(def_path: &str, state_machine: Option<&str>, read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> bool {
    let Some((stem, timelines)) = object_timelines(def_path, state_machine, read) else { return false };
    (0..5).any(|n| {
        find_timeline(&timelines, &stem, &format!("special{n}"))
            .is_some_and(|tv| !timeline_vis_events(tv, false, false).is_empty() || !timeline_vis_events(tv, false, true).is_empty())
    })
}

/// The `timelines` object of an object definition's `animation/combined.timelines` and the definition stem
/// (the path rule of [`part_mode_timeline_layers`]).
fn object_timelines(def_path: &str, state_machine: Option<&str>, read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> Option<(String, serde_json::Map<String, Value>)> {
    let norm = def_path.replace('\\', "/");
    let timelines_path = if let Some(sm) = state_machine.filter(|s| !s.is_empty()) {
        let sm_norm = sm.replace('\\', "/");
        let (dir, _) = sm_norm.rsplit_once('/')?;
        format!("{dir}/animation/combined.timelines")
    } else {
        format!("{}/animation/combined.timelines", norm.trim_end_matches(".json"))
    };
    let bytes = read(&timelines_path).ok()?;
    let v = serde_json::from_slice::<Value>(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).ok()?;
    let timelines = v.get("timelines")?.as_object()?.clone();
    let stem = norm.rsplit('/').next().unwrap_or(&norm).trim_end_matches(".json").to_ascii_lowercase();
    Some((stem, timelines))
}

fn find_timeline<'a>(timelines: &'a serde_json::Map<String, Value>, stem: &str, suffix: &str) -> Option<&'a Value> {
    let exact = format!("{stem}_{suffix}");
    let end = format!("_{suffix}");
    timelines
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(&exact))
        .or_else(|| timelines.iter().find(|(k, _)| k.to_ascii_lowercase().ends_with(&end)))
        .map(|(_, tv)| tv)
}

/// Apply `AnimateMaterialProperty` timeline tracks on world objects (such as Arreat Summit
/// Ancients statues' `stoneShape` and `goldShape` secondary alpha-threshold fades).
/// Off: `D2R_OBJECT_MATERIAL_FADE=0`.
pub fn object_material_fade_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_OBJECT_MATERIAL_FADE").map_or(true, |v| v != "0"))
}

/// One `AnimateMaterialProperty` keyframe read from an object's `combined.timelines`.
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialPropertyKey {
    pub sub_mesh: String,
    pub group_index: u32,
    pub property: u32,
    pub at: f32,
    pub duration: f32,
    pub start: f32,
    pub end: f32,
    pub easing: u32,
}

/// Per-mode `AnimateMaterialProperty` tracks of an object definition (modes 0..8:
/// Neutral, Operating, Opened, Special0..Special4).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObjectMaterialTracks {
    modes: [Vec<MaterialPropertyKey>; 8],
}

impl ObjectMaterialTracks {
    /// Parses supported `AnimateMaterialProperty` tracks (property 0 = SecondaryAlphaThreshold,
    /// property 2 = EmissiveIntensity) from an object's `timelines` map.
    pub fn from_timelines(stem: &str, timelines: &serde_json::Map<String, Value>) -> Option<Self> {
        let suffixes = ["neutral", "operating", "opened", "special0", "special1", "special2", "special3", "special4"];
        let mut out = Self::default();
        let mut any = false;
        for (mode_idx, suffix) in suffixes.iter().enumerate() {
            let Some(tv) = find_timeline(timelines, stem, suffix) else { continue };
            let mut keys = timeline_material_events(tv);
            if !keys.is_empty() {
                keys.sort_by(|a, b| a.at.total_cmp(&b.at));
                out.modes[mode_idx] = keys;
                any = true;
            }
        }
        any.then_some(out)
    }

    /// Evaluates every animated material property for `mode` at `seconds` since the mode started.
    pub fn sample(&self, mode: u8, seconds: f32) -> Vec<highlight::MaterialOverride> {
        let Some(keys) = self.modes.get(usize::from(mode)) else { return Vec::new() };
        if keys.is_empty() || !seconds.is_finite() {
            return Vec::new();
        }
        let t = seconds.max(0.0);
        let mut targets: Vec<(&str, u32, u32)> = Vec::new();
        for k in keys {
            let id = (k.sub_mesh.as_str(), k.group_index, k.property);
            if !targets.contains(&id) {
                targets.push(id);
            }
        }
        let mut out = Vec::with_capacity(targets.len());
        for (sub_mesh, group_index, property) in targets {
            let mut first: Option<&MaterialPropertyKey> = None;
            let mut active: Option<&MaterialPropertyKey> = None;
            for k in keys {
                if k.sub_mesh == sub_mesh && k.group_index == group_index && k.property == property {
                    if first.is_none() {
                        first = Some(k);
                    }
                    if k.at <= t {
                        active = Some(k);
                    }
                }
            }
            let value = match active {
                Some(k) if k.duration <= 0.0 => k.end,
                Some(k) => d2r_assets::warlock_effects::eval_animation(k.start, k.end, k.easing, t - k.at, k.duration),
                None => match first {
                    Some(k) => k.start,
                    None => continue,
                },
            };
            if value.is_finite() {
                out.push(highlight::MaterialOverride {
                    sub_mesh: sub_mesh.to_owned(),
                    group_index,
                    property,
                    value,
                });
            }
        }
        out
    }
}

fn timeline_material_events(timeline: &Value) -> Vec<MaterialPropertyKey> {
    let mut out = Vec::new();
    for ev in timeline.get("animationEvents").and_then(Value::as_array).into_iter().flatten() {
        if ev.get("type").and_then(Value::as_str) != Some("AnimateMaterialProperty") {
            continue;
        }
        let Some(params) = ev.get("eventParams").and_then(Value::as_array) else { continue };
        let param = |name: &str| params.iter().find(|p| p.get("parameterName").and_then(Value::as_str) == Some(name)).and_then(|p| p.get("value"));
        let f = |v: Option<&Value>| v.and_then(Value::as_f64).map(|x| x as f32).filter(|x| x.is_finite());
        let u = |v: Option<&Value>| v.and_then(Value::as_u64).and_then(|x| u32::try_from(x).ok());
        let (Some(sub_mesh), Some(group_index), Some(property), Some(start), Some(end), Some(at), Some(duration)) = (
            param("subMeshName").and_then(Value::as_str),
            u(param("materialGroupIndex")),
            u(param("materialProperty")),
            f(param("startValue")),
            f(param("endValue")),
            f(ev.get("eventTimestamp")),
            f(ev.get("duration")),
        ) else {
            continue;
        };
        // Property 0 = SecondaryAlphaThreshold (CB4.y), property 2 = EmissiveIntensity (CB4.w).
        if !matches!(property, 0 | 2) {
            continue;
        }
        let easing = u(param("easingFunction")).unwrap_or(0);
        out.push(MaterialPropertyKey {
            sub_mesh: sub_mesh.to_owned(),
            group_index,
            property,
            at,
            duration,
            start,
            end,
            easing,
        });
    }
    out
}

/// Reads an object definition's `AnimateMaterialProperty` tracks from `animation/combined.timelines`,
/// or `None` when disabled or when the timelines declare no supported material property events.
pub fn object_material_tracks(
    def_path: &str,
    state_machine: Option<&str>,
    read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> Option<ObjectMaterialTracks> {
    if !object_material_fade_on() {
        return None;
    }
    let (stem, timelines) = object_timelines(def_path, state_machine, read)?;
    ObjectMaterialTracks::from_timelines(&stem, &timelines)
}

/// Applies `t = 0` `SetSingleMeshLayerVisibility` (`applyToSelf != false`) events from the object's
/// Neutral timeline in `animation/combined.timelines` onto `base_mask`.
pub fn neutral_timeline_layer_mask(
    def_path: &str,
    state_machine: Option<&str>,
    base_mask: u32,
    read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> u32 {
    mode_timeline_layers(def_path, state_machine, base_mask, read).neutral
}

impl ObjectDefinition {
    /// Reads `json` (a UTF-8 BOM is allowed). A definition without a model part is an error: nothing would be drawn.
    pub fn parse(path: &str, json: &[u8]) -> Result<Self, String> {
        let bytes = json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(json);
        let def: Value = serde_json::from_slice(bytes).map_err(|e| format!("{path}: {e}"))?;
        let mut out = Self {
            path: path.to_owned(),
            root_rotation: [0., 0., 0., 1.],
            root_position: [0.; 3],
            root_scale: [1., 1., 1.],
            do_not_inherit_rotation: None,
            do_not_use_hd_height: None,
            state_machine: None,
            hide_all_mesh_when_opened: false,
            parts: Vec::new(),
            point_lights: Vec::new(),
        };
        let num = |v: &Value, d: f32| v.as_f64().map_or(d, |x| x as f32);
        for e in def["entities"].as_array().into_iter().flatten() {
            let entity_name = e["name"].as_str().unwrap_or("").to_owned();
            let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
            let tr = comps.iter().find(|c| c["type"] == "TransformDefinitionComponent");
            let position = tr.map_or([0.; 3], |c| ["x", "y", "z"].map(|a| num(&c["position"][a], 0.)));
            let orientation = tr.filter(|c| c["orientation"].is_object()).map_or([0., 0., 0., 1.], |c| [("x", 0.), ("y", 0.), ("z", 0.), ("w", 1.)].map(|(a, d)| num(&c["orientation"][a], d)));
            let scale = tr.filter(|c| c["scale"].is_object()).map_or([1., 1., 1.], |c| ["x", "y", "z"].map(|a| num(&c["scale"][a], 1.)));
            let cloth = comps.iter().any(|c| c["type"] == "PhysicsClothDefinitionComponent");
            let attachment = comps.iter().any(|c| c["type"] == "EntityAttachmentDefinitionComponent");
            for c in &comps {
                match c["type"].as_str() {
                    Some("UnitRootComponent") => {
                        if c["rotationOverride"].is_object() {
                            let r = &c["rotationOverride"];
                            out.root_rotation = [num(&r["x"], 0.), num(&r["y"], 0.), num(&r["z"], 0.), num(&r["w"], 1.)];
                        }
                        out.root_position = position;
                        out.root_scale = scale;
                        out.do_not_inherit_rotation = c["doNotInheritRotation"].as_bool();
                        out.do_not_use_hd_height = c["doNotUseHDHeight"].as_bool();
                        out.state_machine = c["state_machine_filename"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                        out.hide_all_mesh_when_opened = c["hideAllMeshWhenInOpenedMode"].as_bool().unwrap_or(false);
                    }
                    Some("ModelDefinitionComponent") => {
                        if let Some(f) = c["filename"].as_str() {
                            let visible_layers = c["visibleLayers"].as_u64().and_then(|mask| u32::try_from(mask).ok());
                            out.parts.push(ObjectPart { entity_name: entity_name.clone(), model: f.to_owned(), position, orientation, scale, cloth, visible_layers, attachment });
                        }
                    }
                    Some("PointLightDefinitionComponent") => {
                        let power = num(&c["power"], 0.);
                        let radius = num(&c["radius"], 0.);
                        if power > 0. && radius > 0. && power.is_finite() && radius.is_finite() {
                            let color = ["x", "y", "z"].map(|a| num(&c["color"][a], 0.));
                            out.point_lights.push(ObjectPointLight {
                                entity: entity_name.clone(),
                                position,
                                color,
                                power,
                                radius,
                                attenuation: num(&c["attenuation"], 0.),
                                diffuse_contribution: num(&c["diffuseContribution"], 1.),
                                specular_contribution: num(&c["specularContribution"], 1.),
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
        if out.parts.is_empty() {
            return Err(format!("{path}: no model part"));
        }
        Ok(out)
    }

    /// The installed path of each part: the authored path, else its `_lod0.model`; `None` when neither is installed.
    pub fn installed_models(&self, installed: &dyn Fn(&str) -> bool) -> Vec<Option<String>> {
        self.parts
            .iter()
            .map(|p| {
                let lod0 = format!("{}_lod0.model", p.model.trim_end_matches(".model"));
                [p.model.clone(), lod0].into_iter().find(|f| installed(f))
            })
            .collect()
    }
}

/// Root world of an object instance at HD ground `ground_hd` (x, z) and host ground height `ground_y` ([`PLACEMENT`]).
pub fn root_world(def: &ObjectDefinition, ground_hd: [f32; 2], ground_y: f32) -> Result<[f32; 16], String> {
    if !(ground_hd.iter().all(|v| v.is_finite()) && ground_y.is_finite()) {
        return Err("object position is not finite".into());
    }
    let base = actor_world(applied_root_rotation_rule(&def.path, def.do_not_inherit_rotation, def.root_rotation), 0., [ground_hd[0], ground_y, ground_hd[1]]).map_err(|e| e.to_string())?;
    let scale = if object_scale_on() { def.root_scale } else { [1., 1., 1.] };
    if def.root_position == [0.; 3] && scale == [1., 1., 1.] {
        return Ok(base);
    }
    let local = d2r_animation::Transform {
        flags: 7,
        translation: def.root_position,
        rotation: [0., 0., 0., 1.],
        scale: [scale[0], 0., 0., 0., scale[1], 0., 0., 0., scale[2]],
    };
    d2r_animation::compose(&local).map(|m| d2r_animation::multiply(&m, &base)).map_err(|e| format!("{}: root transform: {e}", def.path))
}

/// Systemic D2R `UnitRootComponent` root-rotation rule (wiki Technical/Unit root rotation and missile heading,
/// `map_actor.rs:826-830`; audited across all 264 installed `data/hd/objects/*.json` definitions):
/// - `doNotInheritRotation == Some(true)` applies the stored `rotationOverride` (only `braziers/hell_brazier_2.json`);
/// - `doNotInheritRotation == Some(false)` (the other 263 object definitions, including Bank, shrines, chests, doors,
///   braziers, waypoints) uses the unit heading branch -> identity `[0, 0, 0, 1]` at heading 0.
///
/// Off: `D2R_OBJECT_ROOT_RULE=0` restores the legacy stored `rotationOverride` (honoring `D2R_BANK_FACING`,
/// `D2R_SHRINE_FACING`, `D2R_WAYPOINT_FACING`, and `D2R_TP_FACING`).
pub fn object_root_rule_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("D2R_OBJECT_ROOT_RULE").map_or(true, |v| v != "0"))
}

/// A waypoint definition, `data/hd/objects/waypoint_portals/<key>.json` whose key names a waypoint.
pub fn waypoint_definition(path: &str) -> bool {
    let p = path.replace('\\', "/").to_ascii_lowercase();
    p.contains("objects/waypoint_portals/") && p.rsplit('/').next().is_some_and(|f| f.contains("waypoint") && f.ends_with(".json"))
}

pub fn applied_root_rotation_rule(path: &str, do_not_inherit_rotation: Option<bool>, stored: [f32; 4]) -> [f32; 4] {
    if object_root_rule_on() {
        return if do_not_inherit_rotation == Some(true) { stored } else { [0., 0., 0., 1.] };
    }
    let norm = path.replace('\\', "/").to_ascii_lowercase();
    let bank = norm.ends_with("objects/chests/bank.json");
    let shrine = norm.contains("objects/shrines_other/")
        || norm.contains("objects/shrines_healthmana/")
        || norm.ends_with("objects/env_stone/forest_altar.json");
    let tp = norm.ends_with("objects/vfx_only/town_portal.json");
    let bank_off = std::env::var_os("D2R_BANK_FACING").is_some_and(|v| v == "0");
    let shrine_off = std::env::var_os("D2R_SHRINE_FACING").is_some_and(|v| v == "0");
    let wp_off = std::env::var_os("D2R_WAYPOINT_FACING").is_some_and(|v| v == "0");
    let tp_off = std::env::var_os("D2R_TP_FACING").is_some_and(|v| v == "0");
    if (bank && !bank_off) || (shrine && !shrine_off) || (waypoint_definition(path) && !wp_off) || (tp && !tp_off) {
        [0., 0., 0., 1.]
    } else {
        stored
    }
}

/// Legacy wrapper for callers without parsed `doNotInheritRotation` (defaults to `Some(false)`, i.e. heading branch).
pub fn applied_root_rotation(path: &str, stored: [f32; 4]) -> [f32; 4] {
    applied_root_rotation_rule(path, Some(false), stored)
}

/// Each part's world under `root`, in part order (part transform × root).
pub fn part_worlds(def: &ObjectDefinition, root: &[f32; 16]) -> Result<Vec<[f32; 16]>, String> {
    let apply_scale = object_scale_on();
    def.parts
        .iter()
        .map(|p| {
            let s = if apply_scale { p.scale } else { [1., 1., 1.] };
            let local = d2r_animation::Transform {
                flags: 7,
                translation: p.position,
                rotation: p.orientation,
                scale: [s[0], 0., 0., 0., s[1], 0., 0., 0., s[2]],
            };
            d2r_animation::compose(&local).map(|m| d2r_animation::multiply(&m, root)).map_err(|e| format!("{}: part transform: {e}", p.model))
        })
        .collect()
}

/// World AABB of raw20 vertex streams under `world`; `None` without a finite vertex.
pub fn raw20_streams_aabb<'a>(streams: impl IntoIterator<Item = &'a [u8]>, world: &[f32; 16]) -> Option<[[f32; 3]; 2]> {
    let mut b = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
    for s in streams {
        let Ok(m) = raw20_world_aabb(s, world) else { continue };
        for c in 0..3 {
            b[0][c] = b[0][c].min(m[0][c]);
            b[1][c] = b[1][c].max(m[1][c]);
        }
    }
    b.iter().flatten().all(|v| v.is_finite()).then_some(b)
}

/// Pixel rectangle `[x, y, w, h]` (y down) of a world AABB under the row-vector `vp`. `None` when a corner is behind
/// the eye, or the rectangle is empty or not finite.
pub fn screen_rect(vp: &M4, aabb: [[f32; 3]; 2], size: [f32; 2]) -> Option<[f32; 4]> {
    let (mut min, mut max) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for i in 0..8 {
        let p: [f32; 3] = std::array::from_fn(|a| aabb[(i >> a) & 1][a]);
        let [x, y, _, w] = transform([p[0], p[1], p[2], 1.], vp);
        if !(w > 0.) {
            return None;
        }
        let px = [(x / w + 1.) * 0.5 * size[0], (1. - y / w) * 0.5 * size[1]];
        for a in 0..2 {
            min[a] = min[a].min(px[a]);
            max[a] = max[a].max(px[a]);
        }
    }
    let r = [min[0], min[1], max[0] - min[0], max[1] - min[1]];
    (r.iter().all(|v| v.is_finite()) && r[2] > 0. && r[3] > 0.).then_some(r)
}

/// What the host drew for one object instance this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawnObject<K> {
    pub key: K,
    /// World AABB of every staged part's drawn rows.
    pub world_aabb: [[f32; 3]; 2],
    /// Its pixel rectangle `[x, y, w, h]`, y down.
    pub screen: [f32; 4],
}

/// Number of leading `worlds` entries the last stage call staged (module rule).
pub fn staged(models: &ModelInstances, worlds_len: usize) -> usize {
    models.drawn_last_frame.min(worlds_len)
}

/// Owners whose parts all lie in the staged prefix, each with its part indices, in first-appearance order.
pub fn fully_staged<K: Copy + Eq + std::hash::Hash>(owners: &[K], staged: usize) -> Vec<(K, Vec<usize>)> {
    let mut out: Vec<(K, Vec<usize>)> = Vec::new();
    if staged_group_fast_on() {
        // loadperf Report 89: the same grouping (first-appearance order, ascending part indices) through an
        // owner index instead of a scan of the groups for every part (worlds x owners on large camp lists).
        let mut at: std::collections::HashMap<K, usize> = std::collections::HashMap::with_capacity(owners.len().min(4096));
        for (i, k) in owners.iter().enumerate() {
            match at.entry(*k) {
                std::collections::hash_map::Entry::Occupied(e) => out[*e.get()].1.push(i),
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(out.len());
                    out.push((*k, vec![i]));
                }
            }
        }
        out.retain(|(_, parts)| parts.iter().all(|&i| i < staged));
        return out;
    }
    for (i, k) in owners.iter().enumerate() {
        match out.iter_mut().find(|(o, _)| o == k) {
            Some((_, parts)) => parts.push(i),
            None => out.push((*k, vec![i])),
        }
    }
    out.retain(|(_, parts)| parts.iter().all(|&i| i < staged));
    out
}

/// The per-entry staged-set rule is on unless `D2R_OBJECT_STAGED_SET=0`
/// (rollback to the staged-prefix rule).
pub fn staged_set_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_OBJECT_STAGED_SET").map_or(true, |v| v.trim() != "0"))
}

/// Owners from per-entry stage states ([`ModelInstances::entry_states`]).
/// - An owner counts when every part was staged or intentionally hidden (layer mask 0), and at least one staged.
/// - Its returned parts are the staged ones.
/// - A hidden entry (per-mode `SetSingleMeshLayerVisibility`, hide-on-open) no longer shifts later owners out of a
///   staged prefix, and no longer makes its own owner unpickable.
pub fn staged_owner_parts<K: Copy + PartialEq>(owners: &[K], states: &[u8]) -> Vec<(K, Vec<usize>)> {
    use crate::map_actor::{ENTRY_HIDDEN, ENTRY_STAGED};
    let mut out: Vec<(K, Vec<usize>)> = Vec::new();
    for (i, k) in owners.iter().enumerate() {
        match out.iter_mut().find(|(o, _)| o == k) {
            Some((_, parts)) => parts.push(i),
            None => out.push((*k, vec![i])),
        }
    }
    let state = |i: usize| states.get(i).copied().unwrap_or(0);
    out.retain(|(_, parts)| parts.iter().all(|&i| matches!(state(i), ENTRY_STAGED | ENTRY_HIDDEN)) && parts.iter().any(|&i| state(i) == ENTRY_STAGED));
    for (_, parts) in &mut out {
        parts.retain(|&i| state(i) == ENTRY_STAGED);
    }
    out
}

/// The owners and parts the drawn-bounds and hit rules use: the per-entry staged set when the last stage call
/// recorded one for this exact list, else the staged-prefix rule.
pub fn drawn_owner_parts<K: Copy + Eq + std::hash::Hash>(models: &ModelInstances, worlds_len: usize, owners: &[K]) -> Vec<(K, Vec<usize>)> {
    if staged_set_on() && models.entry_states.len() == worlds_len {
        staged_owner_parts(owners, &models.entry_states)
    } else {
        fully_staged(owners, staged(models, worlds_len))
    }
}

/// loadperf Report 89: [`fully_staged`] groups the owners through a hash index (same groups, same order).
/// Off: `D2R_STAGED_GROUP_FAST=0` (the scan of the groups for every part).
pub const STAGED_GROUP_FAST_ENV: &str = "D2R_STAGED_GROUP_FAST";
pub fn staged_group_fast_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(STAGED_GROUP_FAST_ENV).map_or(true, |v| v.trim() != "0"))
}

/// The drawn bounds of every fully staged owner.
/// - `worlds`: the exact list given to the last `ModelInstances::stage*` call.
/// - `owners[i]`: the instance key of `worlds[i]`.
/// - A length mismatch gives nothing.
pub fn drawn_objects<K: Copy + Eq + std::hash::Hash>(models: &ModelInstances, worlds: &[(usize, [f32; 16])], owners: &[K], vp: &M4, size: [f32; 2]) -> Vec<DrawnObject<K>> {
    drawn_objects_where(models, worlds, owners, vp, size, |_| true)
}

/// loadperf Report 89: cache exact bit-for-bit world-space vertex AABBs in
/// `drawn_objects_where` keyed by `(instance_id, model_index, raw20_gen, world_bits)` so
/// static town objects do not walk tens of thousands of raw20 vertices on the CPU every frame
/// (`post_objects_ms`). Off: `D2R_OBJECT_BOUNDS_CACHE=0`.
pub const OBJECT_BOUNDS_CACHE_ENV: &str = "D2R_OBJECT_BOUNDS_CACHE";
pub fn object_bounds_cache_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(OBJECT_BOUNDS_CACHE_ENV).map_or(true, |v| v.trim() != "0"))
}

fn world_bits(w: &[f32; 16]) -> [u32; 16] {
    std::array::from_fn(|i| w[i].to_bits())
}

fn cached_part_aabb(models: &ModelInstances, mi: usize, world: &[f32; 16], exact: bool) -> Option<[[f32; 3]; 2]> {
    if !exact && let Some((joints, others)) = models.gpu_box(mi, world) {
        let Some(others) = others else {
            return joints.iter().flatten().all(|v| v.is_finite()).then_some(joints);
        };
        let rest = cached_rows_aabb(models, mi, others, world, || raw20_streams_aabb(models.unposed_rows(mi), world));
        return Some(rest.map_or(joints, |r| {
            std::array::from_fn(|i| std::array::from_fn(|c| if i == 0 { joints[0][c].min(r[0][c]) } else { joints[1][c].max(r[1][c]) }))
        }));
    }
    if !object_bounds_cache_on() {
        let posed = models.posed_meshes(mi);
        let meshes = posed.as_deref().unwrap_or_else(|| models.drawable_meshes(mi));
        let rows = meshes.iter().filter(|m| !m.groups.is_empty()).map(|m| m.raw20.as_slice());
        return raw20_streams_aabb(rows, world);
    }
    let (_, _, gen_id) = models.aabb_cache_key(mi);
    cached_rows_aabb(models, mi, gen_id, world, || {
        let posed = models.posed_meshes(mi);
        let meshes = posed.as_deref().unwrap_or_else(|| models.drawable_meshes(mi));
        raw20_streams_aabb(meshes.iter().filter(|m| !m.groups.is_empty()).map(|m| m.raw20.as_slice()), world)
    })
}

fn cached_rows_aabb(
    models: &ModelInstances,
    mi: usize,
    gen_id: u64,
    world: &[f32; 16],
    compute: impl FnOnce() -> Option<[[f32; 3]; 2]>,
) -> Option<[[f32; 3]; 2]> {
    type Key = (u64, usize, u64, [u32; 16]);
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<Key, Option<[[f32; 3]; 2]>>>> =
        std::sync::OnceLock::new();
    let (inst_id, idx, _) = models.aabb_cache_key(mi);
    let key: Key = (inst_id, idx, gen_id, world_bits(world));
    let map = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::with_capacity(256)));
    if let Some(&hit) = map.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
        return hit;
    }
    let computed = compute();
    let mut g = map.lock().unwrap_or_else(|p| p.into_inner());
    if g.len() >= 2048 {
        g.clear();
    }
    g.insert(key, computed);
    computed
}

pub fn drawn_objects_where<K: Copy + Eq + std::hash::Hash>(models: &ModelInstances, worlds: &[(usize, [f32; 16])], owners: &[K], vp: &M4, size: [f32; 2], keep: impl Fn(K) -> bool) -> Vec<DrawnObject<K>> {
    drawn_objects_inner(models, worlds, owners, vp, size, keep, false)
}

// Exact screen rectangle for a GPU-posed object; None if already exact, Some(None) if off-screen.
pub fn exact_object<K: Copy + Eq + std::hash::Hash>(models: &ModelInstances, worlds: &[(usize, [f32; 16])], owners: &[K], key: K, vp: &M4, size: [f32; 2]) -> Option<Option<[f32; 4]>> {
    let larger = owners.iter().zip(worlds).any(|(k, (mi, _))| *k == key && models.posed_by_gpu(*mi));
    larger.then(|| drawn_objects_inner(models, worlds, owners, vp, size, |k| k == key, true).first().map(|d| d.screen))
}

fn drawn_objects_inner<K: Copy + Eq + std::hash::Hash>(models: &ModelInstances, worlds: &[(usize, [f32; 16])], owners: &[K], vp: &M4, size: [f32; 2], keep: impl Fn(K) -> bool, exact: bool) -> Vec<DrawnObject<K>> {
    if owners.len() != worlds.len() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (key, parts) in drawn_owner_parts(models, worlds.len(), owners).into_iter().filter(|(k, _)| keep(*k)) {
        let mut aabb = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
        let mut ok = true;
        for i in parts {
            let (mi, world) = &worlds[i];
            match cached_part_aabb(models, *mi, world, exact) {
                Some(b) => {
                    for c in 0..3 {
                        aabb[0][c] = aabb[0][c].min(b[0][c]);
                        aabb[1][c] = aabb[1][c].max(b[1][c]);
                    }
                }
                None => ok = false,
            }
        }
        if let (true, Some(screen)) = (ok, screen_rect(vp, aabb, size)) {
            out.push(DrawnObject { key, world_aabb: aabb, screen });
        }
    }
    out
}

/// Clip-space depth `w` of the nearest drawn triangle of `key` under pixel `pixel`, if any. It uses the same
/// staged-prefix and owner rules as [`drawn_objects`], so only a fully drawn instance can be hit.
pub fn object_hit<K: Copy + Eq + std::hash::Hash>(models: &ModelInstances, worlds: &[(usize, [f32; 16])], owners: &[K], key: K, vp: &M4, size: [f32; 2], pixel: [i32; 2]) -> Option<f32> {
    if owners.len() != worlds.len() {
        return None;
    }
    let ndc = [2. * (pixel[0] as f32 + 0.5) / size[0] - 1., 1. - 2. * (pixel[1] as f32 + 0.5) / size[1]];
    if ndc.iter().any(|v| !(v.abs() <= 1.)) {
        return None;
    }
    let (_, parts) = drawn_owner_parts(models, worlds.len(), owners).into_iter().find(|(k, _)| *k == key)?;
    parts
        .into_iter()
        .filter_map(|i| {
            let (mi, world) = &worlds[i];
            let posed = models.posed_meshes(*mi);
            crate::ground_item::pick::nearest(posed.as_deref().unwrap_or_else(|| models.drawable_meshes(*mi)), &mul(world, vp), ndc)
        })
        .min_by(f32::total_cmp)
}

/// One preset object of the regular path: its index in the plan's preset units, objects.txt record and plan HD
/// position (`PresetUnit::hd`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresetObject {
    pub index: usize,
    pub record: i32,
    pub hd: [i32; 2],
}

/// The type-2 preset units with an objects record that the regular path placed.
/// - `Some(placed)`: `placed[i]` is the preset unit index of each placed part (`CampModels::owners`). A
///   preset whose definition or models were withheld has no placed part, so it is not offered and a server object
///   on it stays drawn by the server object set.
/// - `None`: the host has the regular path's plan units but not its placed-part owners (before the `owners`
///   hook). Every type-2 preset with a record is offered, so a server object on a preset is never drawn twice; it
///   has no hover box until the owners land, and one on a withheld preset is not drawn at all (interim limit).
pub fn preset_objects(units: &[d2r_map::placement::PresetUnit], placed: Option<&[usize]>) -> Vec<PresetObject> {
    units
        .iter()
        .enumerate()
        .filter(|(index, u)| u.unit_type == 2 && placed.is_none_or(|p| p.contains(index)))
        .filter_map(|(index, u)| Some(PresetObject { index, record: u.objects_record?, hd: u.hd }))
        .collect()
}

/// A server object the host was told about: supplier key, objects.txt record (the server's object class) and its HD
/// ground position in the plan frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ServerObject {
    pub key: u64,
    pub record: i32,
    pub hd: [f32; 2],
}

/// The result of [`bind_presets`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PresetBinding {
    /// (server key, preset unit index): drawn by the regular path, bounds from it.
    pub bound: Vec<(u64, usize)>,
    /// No preset under it: the server object set draws it.
    pub unbound: Vec<u64>,
    /// Claimed the same preset as another server object: neither drawn by the set nor pickable.
    pub ambiguous: Vec<u64>,
}

pub fn same_preset(preset: &PresetObject, object: &ServerObject) -> bool {
    preset.record == object.record
        && (preset.hd[0] as f32 - object.hd[0]).abs() < 1.
        && (preset.hd[1] as f32 - object.hd[1]).abs() < 1.
}

/// Binds each server object to the regular preset object with the same record on the same subtile (module note).
pub fn bind_presets(presets: &[PresetObject], server: &[ServerObject]) -> PresetBinding {
    let claims: Vec<Option<usize>> = server.iter().map(|o| presets.iter().find(|p| same_preset(p, o)).map(|p| p.index)).collect();
    let mut out = PresetBinding::default();
    for (o, claim) in server.iter().zip(&claims) {
        match claim {
            None => out.unbound.push(o.key),
            Some(i) if claims.iter().filter(|c| **c == Some(*i)).count() > 1 => out.ambiguous.push(o.key),
            Some(i) => out.bound.push((o.key, *i)),
        }
    }
    out
}

pub fn projected_root(root: &M4, vp: &M4, extent: [f32; 2]) -> Option<[f32; 2]> {
    if !extent.into_iter().all(|edge| edge.is_finite() && edge > 0.) {
        return None;
    }
    let [x, y, _, w] = transform([root[12], root[13], root[14], 1.], vp);
    if !w.is_finite() || w <= 0. {
        return None;
    }
    let pixel = [
        (x / w + 1.) * 0.5 * extent[0],
        (1. - y / w) * 0.5 * extent[1],
    ];
    pixel.into_iter().all(f32::is_finite).then_some(pixel)
}

/// Screen boxes of the bound server objects, from the regular path's drawn instances.
/// - `worlds`: `CampModels::worlds`, the exact list its last stage call took;
/// - `owners[i]`: the preset unit index of `worlds[i]` (`CampModels::owners`);
/// - only a fully staged preset instance gives a box ([`drawn_objects`]).
/// - clientload: only the bound presets' vertices are walked (each frame, every regular camp preset was walked
///   before and the unbound ones thrown away: 0.9 ms of the client's frame thread at camp). `D2R_OBJECT_BOUNDS_ALL=1`
///   walks every preset as before (same boxes).
pub fn preset_bounds(models: &ModelInstances, worlds: &[(usize, [f32; 16])], owners: &[usize], bound: &[(u64, usize)], vp: &M4, size: [f32; 2]) -> Vec<(u64, [f32; 4])> {
    static ALL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let all = *ALL.get_or_init(|| std::env::var_os("D2R_OBJECT_BOUNDS_ALL").is_some_and(|v| v == "1"));
    let drawn = if all {
        drawn_objects(models, worlds, owners, vp, size)
    } else {
        drawn_objects_where(models, worlds, owners, vp, size, |preset| bound.iter().any(|&(_, b)| b == preset))
    };
    let pick = |drawn: &[DrawnObject<usize>]| -> Vec<(u64, [f32; 4])> {
        bound.iter().filter_map(|&(key, preset)| Some((key, drawn.iter().find(|d| d.key == preset)?.screen))).collect()
    };
    let out = pick(&drawn);
    if !all && check() {
        // `D2R_OBJECT_BOUNDS_CHECK=1` (proof runs): the walk over every preset gives the same boxes.
        let full = pick(&drawn_objects(models, worlds, owners, vp, size));
        check_count(full == out, out.len());
    }
    out
}

fn check() -> bool {
    static C: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *C.get_or_init(|| std::env::var_os("D2R_OBJECT_BOUNDS_CHECK").is_some_and(|v| v == "1"))
}

/// Counts the checked frames; prints every 600 frames and at each mismatch.
fn check_count(same: bool, boxes: usize) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static FRAMES: AtomicU64 = AtomicU64::new(0);
    static BAD: AtomicU64 = AtomicU64::new(0);
    let n = FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
    let bad = if same { BAD.load(Ordering::Relaxed) } else { BAD.fetch_add(1, Ordering::Relaxed) + 1 };
    if !same || n % 600 == 0 {
        eprintln!("object bounds check: {n} frames, {bad} mismatches ({boxes} boxes this frame)");
    }
}

pub mod highlight;

#[cfg(test)]
mod tests {
    //! Authored fixtures: a definition with the installed bank fields, a two-part definition, raw20 rows, and an
    //! identity view-projection. No installed file, GPU or capture.
    use super::*;

    #[test]
    fn hides_all_mesh_in_open_and_blocked_modes() {
        for animated in [false, true] {
            let hidden: Vec<u8> = (0..=6).filter(|&m| hides_all_mesh_in_mode(true, animated, m)).collect();
            assert_eq!(hidden, vec![2, 4, 5], "Opened, corpse-blocked and unit-blocked hide; Operating and closing draw");
            assert!((0..=6).all(|m| !hides_all_mesh_in_mode(false, animated, m)), "a definition without the flag always draws");
        }
    }

    const BANK_FIELDS: &[u8] = br#"{"type":"UnitDefinition","name":"bank","entities":[{"name":"entity_root","components":[{"type":"UnitRootComponent","state_machine_filename":"","doNotInheritRotation":false,"rotationOverride":{"x":0.0,"y":0.3826834,"z":0.0,"w":0.9238795},"doNotUseHDHeight":false},{"type":"SkeletonDefinitionComponent","filename":"data/hd/objects/chests/bank/skeleton/bank.skeleton"}]},{"name":"entity_torso","components":[{"type":"UnitPartComponent","part":"torso","variant":"lit"},{"type":"ModelDefinitionComponent","filename":"data/hd/objects/chests/bank/model/torso.model"}]}]}"#;

    fn row(p: [i16; 3]) -> [u8; 20] {
        let mut r = [0u8; 20];
        for (i, v) in p.iter().chain(&[0i16]).enumerate() {
            r[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
        }
        r
    }

    #[test]
    fn bank_definition_paths_and_root_world() {
        let def = ObjectDefinition::parse("data/hd/objects/chests/bank.json", BANK_FIELDS).unwrap();
        assert_eq!((def.state_machine.as_deref(), def.do_not_inherit_rotation, def.do_not_use_hd_height), (None, Some(false), Some(false)));
        assert_eq!(def.parts, [ObjectPart { entity_name: "entity_torso".into(), model: "data/hd/objects/chests/bank/model/torso.model".into(), position: [0.; 3], orientation: [0., 0., 0., 1.], scale: [1., 1., 1.], cloth: false, visible_layers: None, attachment: false }]);
        let installed = |p: &str| p.ends_with("torso_lod0.model");
        assert_eq!(def.installed_models(&installed), [Some("data/hd/objects/chests/bank/model/torso_lod0.model".to_owned())]);
        assert_eq!(def.installed_models(&|_: &str| false), [None]);
        let root = root_world(&def, [200., 400.], 3.).unwrap();
        assert_eq!([root[12], root[13], root[14]], [200., 3., 400.]);
        // The Bank's mesh axes stay on the world axes (user-approved retail match).
        assert_eq!([root[0], root[1], root[2]], [1., 0., 0.], "bank +X (the lock side) faces screen down-right");
        assert_eq!([root[8], root[9], root[10]], [0., 0., 1.], "bank +Z (the handle end) faces screen down-left");
        assert_eq!(def.root_rotation, [0., 0.3826834, 0., 0.9238795], "the stored override is +45 deg about +Y");
        assert_eq!(applied_root_rotation_rule("data\\hd\\objects\\chests\\Bank.json", Some(false), def.root_rotation), [0., 0., 0., 1.]);
        assert_eq!(applied_root_rotation_rule("data/hd/objects/chests/chest_l.json", Some(false), def.root_rotation), [0., 0., 0., 1.]);
        assert_eq!(applied_root_rotation_rule("data/hd/objects/waypoint_portals/waypoint_outside_act_1.json", Some(false), def.root_rotation), [0., 0., 0., 1.]);
        assert_eq!(applied_root_rotation_rule("data/hd/objects/vfx_only/town_portal.json", Some(false), def.root_rotation), [0., 0., 0., 1.]);
        assert_eq!(applied_root_rotation_rule("data/hd/objects/braziers/hell_brazier_2.json", Some(true), def.root_rotation), def.root_rotation);
        assert!(waypoint_definition("data/hd/objects/waypoint_portals/waypoint_outside_act_1.json"));
        assert!(!waypoint_definition("data/hd/objects/waypoint_portals/teleport_pad_1.json"));
        let parts = part_worlds(&def, &root).unwrap();
        assert_eq!(parts, [root], "no part transform: part world = root");
        assert!(root_world(&def, [f32::NAN, 0.], 0.).is_err());
        assert!(ObjectDefinition::parse("p", br#"{"entities":[]}"#).is_err());
        let two: &[u8] = br#"{"entities":[{"components":[{"type":"UnitRootComponent","state_machine_filename":"a/sm.json"}]},{"components":[{"type":"TransformDefinitionComponent","position":{"x":1.0,"y":2.0,"z":3.0}},{"type":"PhysicsClothDefinitionComponent"},{"type":"ModelDefinitionComponent","filename":"c.model"}]}]}"#;
        let d = ObjectDefinition::parse("p", &[b"\xef\xbb\xbf".as_slice(), two].concat()).unwrap();
        assert_eq!((d.state_machine.as_deref(), d.root_rotation, d.parts[0].position, d.parts[0].cloth), (Some("a/sm.json"), [0., 0., 0., 1.], [1., 2., 3.], true));
        let w = part_worlds(&d, &root_world(&d, [10., 20.], 0.).unwrap()).unwrap();
        assert_eq!([w[0][12], w[0][13], w[0][14]], [11., 2., 23.]);
    }

    #[test]
    fn drawn_rows_bounds_screen_rect_and_staged_owners() {
        let mut stream = Vec::new();
        for p in [[-32767i16, 0, 0], [32767, 16384, 0], [0, 0, -32767]] {
            stream.extend_from_slice(&row(p));
        }
        let identity: M4 = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        let mut moved = identity;
        moved[12] = 10.;
        let b = raw20_streams_aabb([stream.as_slice()], &moved).unwrap();
        assert!((b[0][0] - 9.).abs() < 1e-4 && (b[1][0] - 11.).abs() < 1e-4 && (b[1][1] - 0.5).abs() < 1e-3 && (b[0][2] + 1.).abs() < 1e-4);
        assert_eq!(raw20_streams_aabb([&[] as &[u8]], &identity), None, "no rows: unknown");
        let r = screen_rect(&identity, [[-0.5, -0.5, 0.], [0.5, 0.5, 0.]], [200., 100.]).unwrap();
        assert_eq!(r, [50., 25., 100., 50.]);
        let mut behind = identity;
        behind[15] = -1.;
        assert_eq!(screen_rect(&behind, [[-0.5, -0.5, 0.], [0.5, 0.5, 0.]], [200., 100.]), None);
        assert_eq!(screen_rect(&identity, [[0.; 3], [0.; 3]], [200., 100.]), None, "empty");
        // Owners 7 (two parts) and 9: only an owner whose every part lies in the staged prefix is drawn.
        assert_eq!(fully_staged(&[7u32, 7, 9], 2), [(7, vec![0, 1])]);
        assert_eq!(fully_staged(&[7u32, 9, 7], 2), [(9, vec![1])], "7 has a part outside the staged prefix");
        assert_eq!(fully_staged(&[7u32, 7, 9], 3).len(), 2);
        // loadperf Report 89: interleaved owners keep first-appearance order and ascending parts.
        assert_eq!(fully_staged(&[3u64, 5, 3, 8, 5, 3], 6), [(3, vec![0, 2, 5]), (5, vec![1, 4]), (8, vec![3])]);
        assert_eq!(fully_staged(&[3u64, 5, 3, 8, 5, 3], 5), [(5, vec![1, 4]), (8, vec![3])]);
    }

    #[test]
    fn hidden_entries_do_not_shift_later_owners_out_of_the_pick_set() {
        use crate::map_actor::{ENTRY_HIDDEN as H, ENTRY_STAGED as S};
        // Chest 7 has a hidden open-state part; the prefix rule (2 staged) dropped barrel 9 and shrine 11.
        let owners = [7u32, 7, 9, 11];
        assert_eq!(fully_staged(&owners, 3), [(7, vec![0, 1]), (9, vec![2])]);
        assert_eq!(staged_owner_parts(&owners, &[S, H, S, S]), [(7, vec![0]), (9, vec![2]), (11, vec![3])]);
        // A wholly hidden owner and a ring-full (0) part are not pickable; others stay.
        assert_eq!(staged_owner_parts(&owners, &[H, H, 0, S]), [(11, vec![3])]);
        assert!(staged_owner_parts(&owners, &[S, S]).iter().all(|(k, _)| *k == 7), "missing states count as not staged");
    }

    #[test]
    fn server_objects_bind_to_the_regular_preset_or_are_drawn_by_the_set() {
        use d2r_map::placement::PresetUnit;
        let unit = |unit_type: i32, record: Option<i32>, subtile: [i32; 2]| PresetUnit { piece: 0, unit_type, id: 0, ds1_subtile: subtile, subtile, hd: [subtile[0] * 2, subtile[1] * 2], objects_record: record, name: None, class: None };
        // A town plan in the installed shape: a preset monster, the stash (record 267) and another object.
        let units = [unit(1, None, [10, 10]), unit(2, Some(267), [100, 50]), unit(2, Some(119), [100, 50]), unit(2, None, [3, 3]), unit(2, Some(267), [400, 50])];
        // Placed parts: preset 1 (one part), preset 2 (two parts); preset 4 was withheld by the regular path.
        let presets = preset_objects(&units, Some(&[1, 2, 2]));
        assert_eq!(presets, [PresetObject { index: 1, record: 267, hd: [200, 100] }, PresetObject { index: 2, record: 119, hd: [200, 100] }]);
        // Before the owners hook: every recorded type-2 preset, the withheld one included (no double draw).
        assert_eq!(preset_objects(&units, None).iter().map(|p| p.index).collect::<Vec<_>>(), [1, 2, 4]);
        let on_withheld = ServerObject { key: 13, record: 267, hd: [800., 100.] };
        assert_eq!(bind_presets(&presets, &[on_withheld]).unbound, [13], "a withheld preset does not hide the server object");
        let stash = ServerObject { key: (1 << 32) | 9, record: 267, hd: [200.4, 99.7] };
        let elsewhere = ServerObject { key: (1 << 32) | 10, record: 267, hd: [300., 100.] };
        let next_subtile = ServerObject { key: (1 << 32) | 11, record: 267, hd: [202., 100.] };
        let b = bind_presets(&presets, &[stash, elsewhere, next_subtile]);
        assert_eq!(b.bound, [(stash.key, 1)], "same record, same subtile: the regular instance");
        assert_eq!(b.unbound, [elsewhere.key, next_subtile.key], "no preset under them: the set draws them");
        assert!(b.ambiguous.is_empty());
        let twice = bind_presets(&presets, &[stash, ServerObject { key: 12, ..stash }]);
        assert_eq!((twice.bound.len(), twice.ambiguous), (0, vec![stash.key, 12]), "a preset claimed twice binds neither");
        assert_eq!(bind_presets(&presets, &[ServerObject { record: 268, ..stash }]).unbound, [stash.key], "another record");
    }

    /// The original town object the client host covers first: the Rogue Encampment stash. Installed data, read when
    /// `D2R_GAMEFILES` is set (ignored otherwise). Local read 2026-11-27: each Act 1 town DS1 (`towne1`, `townn1`,
    /// `towns1`, `townw1`) has one type-2 preset with objpreset Act 1 id 102 = `Bank` = objects.txt record 267;
    /// objects.json key 267 = `bank` (`chests`); `bank.json` names `torso.model`, installed as `torso_lod0.model`.
    #[test]
    #[ignore]
    fn installed_town_stash_definition_is_drawable() {
        let gf = d2r_assets::gamefiles::require();
        let path = "data/hd/objects/chests/bank.json";
        let def = ObjectDefinition::parse(path, &gf.read(path).unwrap()).unwrap();
        assert_eq!(def.parts.len(), 1);
        assert!(def.state_machine.is_none(), "static: no state machine");
        let installed = def.installed_models(&|p| gf.read(p).is_ok());
        assert_eq!(installed, [Some("data/hd/objects/chests/bank/model/torso_lod0.model".to_owned())]);
    }

    #[test]
    fn authored_root_and_part_scale_apply_systemically() {
        let snake_shrine = br#"{"entities":[{"name":"entity_root","components":[{"type":"UnitRootComponent","doNotInheritRotation":false}]},{"name":"entity_torso","components":[{"type":"ModelDefinitionComponent","filename":"torso.model"},{"type":"TransformDefinitionComponent","position":{"x":0.0,"y":0.0,"z":0.0},"orientation":{"x":0.0,"y":0.0,"z":0.0,"w":1.0},"scale":{"x":0.88,"y":0.88,"z":0.88}}]}]}"#;
        let def = ObjectDefinition::parse("data/hd/objects/shrines_other/snake_woman_shrine.json", snake_shrine).unwrap();
        assert_eq!(def.parts[0].scale, [0.88, 0.88, 0.88]);
        let root = root_world(&def, [10., 20.], 1.).unwrap();
        let parts = part_worlds(&def, &root).unwrap();
        assert!((parts[0][0] - 0.88).abs() < 1e-5 && (parts[0][5] - 0.88).abs() < 1e-5 && (parts[0][10] - 0.88).abs() < 1e-5);

        let root_scaled = br#"{"entities":[{"name":"entity_root","components":[{"type":"UnitRootComponent","doNotInheritRotation":false},{"type":"TransformDefinitionComponent","position":{"x":0.0,"y":0.0,"z":0.0},"orientation":{"x":0.0,"y":0.0,"z":0.0,"w":1.0},"scale":{"x":0.644,"y":0.644,"z":0.644}}]},{"name":"entity_torso","components":[{"type":"ModelDefinitionComponent","filename":"torso.model"}]}]}"#;
        let def2 = ObjectDefinition::parse("data/hd/objects/env_skeletons/outer_hell_skeleton.json", root_scaled).unwrap();
        assert_eq!(def2.root_scale, [0.644, 0.644, 0.644]);
        let root2 = root_world(&def2, [5., 6.], 2.).unwrap();
        let parts2 = part_worlds(&def2, &root2).unwrap();
        assert!((parts2[0][0] - 0.644).abs() < 1e-5 && (parts2[0][5] - 0.644).abs() < 1e-5 && (parts2[0][10] - 0.644).abs() < 1e-5);
        assert_eq!([parts2[0][12], parts2[0][13], parts2[0][14]], [5., 2., 6.]);
    }

    #[test]
    fn neutral_timeline_layer_mask_enables_shrine_skulls_and_banners() {
        let gf = d2r_assets::gamefiles::require();
        let mut read = |p: &str| gf.read(p).map_err(|e| e.0);
        // Cave magic shrine: Neutral timeline turns on layer 16 (`Shrine_skullsShape`).
        let cave_mask = neutral_timeline_layer_mask(
            "data/hd/objects/shrines_other/magic_shrines_caves_act_1.json",
            Some("data/hd/objects/shrines_other/magic_shrines_caves_act_1/magic_shrines_caves_act_1_state_machine.json"),
            1,
            &mut read,
        );
        assert_eq!(cave_mask, 1 | 16, "magic_shrines_caves_act_1 must enable layer 16 (Shrine_skullsShape)");
        // Wilderness horn shrine: Neutral timeline turns on layer 16 (hanging banner).
        let horn_mask = neutral_timeline_layer_mask(
            "data/hd/objects/shrines_other/horn_shrine.json",
            Some("data/hd/objects/shrines_other/horn_shrine/horn_shrine_state_machine.json"),
            1,
            &mut read,
        );
        assert_eq!(horn_mask, 1 | 16, "horn_shrine must enable layer 16 (banner)");
        // Stele shrine: Neutral timeline explicitly hides layer 8.
        let stele_mask = neutral_timeline_layer_mask(
            "data/hd/objects/shrines_other/stele_shrine.json",
            Some("data/hd/objects/shrines_other/stele_shrine/stele_shrine_state_machine.json"),
            1 | 8,
            &mut read,
        );
        assert_eq!(stele_mask, 1, "stele_shrine Neutral timeline must keep layer 8 hidden");
    }

    #[test]
    fn mode_timeline_layers_and_hide_open_unit() {
        // 1. Weapon rack: Neutral enables L16 (weapon), Opened hides L16 (empty rack).
        let rack_tl = br#"{"timelines":{
            "weapon_rack_1_neutral":{"animationEvents":[{"type":"SetSingleMeshLayerVisibility","eventTimestamp":0.0,"eventParams":[{"parameterName":"meshRenderLayer","value":16},{"parameterName":"visible","value":true}]}]},
            "weapon_rack_1_opened":{"animationEvents":[{"type":"SetSingleMeshLayerVisibility","eventTimestamp":0.0,"eventParams":[{"parameterName":"meshRenderLayer","value":16},{"parameterName":"visible","value":false}]}]}
        }}"#;
        let rack = mode_timeline_layers(
            "data/hd/objects/armor_weapons/weapon_rack_1.json",
            Some("data/hd/objects/armor_weapons/weapon_rack_1/weapon_rack_1_state_machine.json"),
            1,
            &mut |_| Ok(rack_tl.to_vec()),
        );
        assert_eq!((rack.neutral, rack.operating, rack.opened, rack.union_mask()), (1 | 16, 1 | 16, 1, 1 | 16));
        assert!(rack.is_mode_varying());

        // 2. Operating-only switch (e.g. magic_shrines_caves_act_1 / stone_gamma): Opened inherits Operating mask.
        let stone_tl = br#"{"timelines":{
            "stone_gamma_neutral":{"animationEvents":[
                {"type":"SetSingleMeshLayerVisibility","eventTimestamp":0.0,"eventParams":[{"parameterName":"meshRenderLayer","value":16},{"parameterName":"visible","value":true}]},
                {"type":"SetSingleMeshLayerVisibility","eventTimestamp":0.0,"eventParams":[{"parameterName":"meshRenderLayer","value":8},{"parameterName":"visible","value":false}]}
            ]},
            "stone_gamma_operating":{"animationEvents":[
                {"type":"SetSingleMeshLayerVisibility","eventTimestamp":0.0,"eventParams":[{"parameterName":"meshRenderLayer","value":16},{"parameterName":"visible","value":false}]},
                {"type":"SetSingleMeshLayerVisibility","eventTimestamp":0.0,"eventParams":[{"parameterName":"meshRenderLayer","value":8},{"parameterName":"visible","value":true}]}
            ]}
        }}"#;
        let stone = mode_timeline_layers(
            "data/hd/objects/env_stone/stone_gamma.json",
            None,
            1,
            &mut |_| Ok(stone_tl.to_vec()),
        );
        assert_eq!((stone.neutral, stone.operating, stone.opened, stone.union_mask()), (1 | 16, 1 | 8, 1 | 8, 1 | 8 | 16));

        // 3. hideAllMeshWhenInOpenedMode parsed on static Act II desert doors.
        let door_json = br#"{"entities":[
            {"components":[{"type":"UnitRootComponent","hideAllMeshWhenInOpenedMode":true}]},
            {"components":[{"type":"ModelDefinitionComponent","filename":"data/hd/objects/doors/desert_wooden_door_left/model/torso.model","visibleLayers":1}]}
        ]}"#;
        let def = ObjectDefinition::parse("data/hd/objects/doors/desert_wooden_door_left.json", door_json).unwrap();
        assert!(def.hide_all_mesh_when_opened);
    }

    #[test]
    #[ignore = "scans all 250 installed CASC object .particles and real object timelines"]
    fn installed_casc_object_defaults_and_mode_layers() {
        let gf = d2r_assets::gamefiles::require();
        let mut read = |p: &str| gf.read(p).map(|b| b.to_vec()).map_err(|e| e.to_string());

        // 1. Verify ZERO non-zero CParticleAttributeDeclaration float/int/bool defaults are silently dropped to [0;4]
        // across all 250 installed object .particles files (including all 56 __a_LightPosition shrine bindings).
        let all_vfx: Vec<String> = gf
            .paths()
            .filter(|p| p.starts_with("data/hd/vfx/particles/objects/") && p.ends_with(".particles"))
            .map(str::to_owned)
            .collect();
        assert!(all_vfx.len() >= 200, "expected >= 200 object .particles, found {}", all_vfx.len());
        let mut zeroed = Vec::new();
        for vp in &all_vfx {
            let Ok(bytes) = gf.read(vp) else { continue };
            let Ok(prog) = d2r_particles::pvm::EffectProgram::bind(&bytes) else { continue };
            let model = prog.model();
            for o in &model.objects {
                if o.kind != "CParticleAttributeDeclaration" {
                    continue;
                }
                let aname = format!("__a_{}", o.string("ExportedName"));
                let ety = o
                    .field("ExportedType")
                    .filter(|f| f.bytes.len() >= 4)
                    .map(|f| u32::from_le_bytes(f.bytes[..4].try_into().unwrap()))
                    .unwrap_or(0);
                if !(1..=4).contains(&ety) && !(25..=28).contains(&ety) && !(31..=34).contains(&ety) {
                    continue;
                }
                for f in &o.fields {
                    if !f.name.starts_with("DefaultValue") || f.bytes.iter().all(|&b| b == 0) {
                        continue;
                    }
                    for (li, lp) in prog.layers.iter().enumerate() {
                        if let Some((_, bound_v)) = lp.attribute_defaults.iter().find(|(k, _)| k == &aname) {
                            if *bound_v == [0; 4] {
                                zeroed.push(format!("{vp} L{li} {aname} ty={ety} {}", f.name));
                            }
                        }
                    }
                }
            }
        }
        assert!(zeroed.is_empty(), "non-zero CParticleAttributeDeclaration defaults dropped to zero: {zeroed:?}");

        // 2. Verify real CASC per-mode timeline layer masks on racks, Cairn Stones, Frozen Anya, cocoons & shrines.
        let check = |def_path: &str, base: u32, exp_n: u32, exp_o: u32, read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>| {
            let def = ObjectDefinition::parse(def_path, &read(def_path).unwrap()).unwrap();
            let ml = mode_timeline_layers(def_path, def.state_machine.as_deref(), base, read);
            assert_eq!((ml.neutral, ml.opened), (exp_n, exp_o), "{def_path}: got {ml:?}");
        };
        check("data/hd/objects/armor_weapons/weapon_rack_1.json", 1, 1 | 16, 1, &mut read);
        check("data/hd/objects/armor_weapons/armor_stand_1.json", 1, 1 | 16, 1, &mut read);
        check("data/hd/objects/armor_weapons/malus.json", 1, 1 | 16, 1, &mut read);
        check("data/hd/objects/env_stone/stone_alpha.json", 1, 1 | 16, 1 | 8, &mut read);
        check("data/hd/objects/env_stone/stone_gamma.json", 1, 1 | 16, 1 | 8, &mut read);
        check("data/hd/objects/characters/anya_yet_again.json", 9, 9, 1, &mut read);
        check("data/hd/objects/env_organic/cocoon_1.json", 9, 9, 8 | 16, &mut read);
        check("data/hd/objects/shrines_other/magic_shrines_caves_act_1.json", 1, 1 | 16, 1, &mut read);
        check("data/hd/objects/shrines_other/shrine_magic_sewer_2.json", 1, 1 | 8, 1, &mut read);

        // 3. Verify static Act II desert door parses hideAllMeshWhenInOpenedMode=true.
        let door = ObjectDefinition::parse(
            "data/hd/objects/doors/desert_wooden_door_left.json",
            &read("data/hd/objects/doors/desert_wooden_door_left.json").unwrap(),
        )
        .unwrap();
        assert!(door.hide_all_mesh_when_opened);
        // Animated doors that swing and then vanish (retail Cloister / cathedral captures) carry the flag too; doors
        // that stay visible when open do not.
        for (path, hides) in [
            ("data/hd/objects/doors/door_cathedral_double.json", true),
            ("data/hd/objects/doors/door_wooden_left.json", true),
            ("data/hd/objects/doors/door_monastery_double_right.json", true),
            ("data/hd/objects/doors/tomb_door_right.json", false),
            ("data/hd/objects/doors/slime_door_1.json", false),
        ] {
            let def = ObjectDefinition::parse(path, &read(path).unwrap()).unwrap();
            assert_eq!(def.hide_all_mesh_when_opened, hides, "{path}");
        }

        // 4. Batch 27: Horadric Malus (`malus.json`) extracts its authored PointLightDefinitionComponent
        // (power 5000, radius 10), and Colossal Altar (`colossal_altar.json`) tags `entity_torso` by name.
        let malus = ObjectDefinition::parse(
            "data/hd/objects/armor_weapons/malus.json",
            &read("data/hd/objects/armor_weapons/malus.json").unwrap(),
        )
        .unwrap();
        assert_eq!(malus.point_lights.len(), 1, "malus.json point light");
        assert!((malus.point_lights[0].power - 5000.0).abs() < 1e-2);
        assert!((malus.point_lights[0].radius - 10.0).abs() < 1e-2);
        let altar = ObjectDefinition::parse(
            "data/hd/objects/env_pillars/colossal_altar.json",
            &read("data/hd/objects/env_pillars/colossal_altar.json").unwrap(),
        )
        .unwrap();
        let torso_idx = altar.parts.iter().position(|p| p.entity_name.eq_ignore_ascii_case("entity_torso"));
        assert!(torso_idx.is_some_and(|i| i > 0), "colossal_altar entity_torso follows auxiliary parts: {:?}", altar.parts);
    }

    #[test]
    fn server_object_point_lights_and_torso_entity_name() {
        let json = br#"{
            "entities": [
                {"name": "entity_root", "components": [{"type": "UnitRootComponent", "doNotInheritRotation": false}]},
                {"name": "entity_letters", "components": [{"type": "ModelDefinitionComponent", "filename": "letters.model", "visibleLayers": 8}]},
                {"name": "entity_torso", "components": [{"type": "ModelDefinitionComponent", "filename": "torso.model", "visibleLayers": 1}]},
                {"name": "entity_light", "components": [
                    {"type": "TransformDefinitionComponent", "position": {"x": 0.0, "y": 4.0, "z": 0.0}},
                    {"type": "PointLightDefinitionComponent", "color": {"x": 1.0, "y": 0.17, "z": 0.0}, "power": 5000.0, "radius": 10.0, "attenuation": 0.0, "diffuseContribution": 1.0, "specularContribution": 1.0}
                ]}
            ]
        }"#;
        let def = ObjectDefinition::parse("data/hd/objects/armor_weapons/malus.json", json).unwrap();
        assert_eq!(def.parts.len(), 2);
        assert_eq!(def.parts[0].entity_name, "entity_letters");
        assert_eq!(def.parts[1].entity_name, "entity_torso");
        assert_eq!(def.point_lights.len(), 1);
        assert_eq!(def.point_lights[0].position, [0.0, 4.0, 0.0]);
        assert_eq!(def.point_lights[0].power, 5000.0);
        assert_eq!(def.point_lights[0].radius, 10.0);
        assert!(server_object_lights_on());
    }

    #[test]
    fn object_bounds_cache_gate_and_bits() {
        assert_eq!(OBJECT_BOUNDS_CACHE_ENV, "D2R_OBJECT_BOUNDS_CACHE");
        assert!(object_bounds_cache_on());
        let id = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 10., 20., 30., 1.];
        let mut id2 = id;
        id2[12] = 10.5;
        assert_eq!(world_bits(&id), world_bits(&id));
        assert_ne!(world_bits(&id), world_bits(&id2));
    }

    fn vis_event(t: f64, layer: u32, visible: bool, attachments: bool) -> String {
        format!(
            r#"{{"type":"SetSingleMeshLayerVisibility","eventTimestamp":{t},"eventParams":[{{"parameterName":"meshRenderLayer","value":{layer}}},{{"parameterName":"visible","value":{visible}}},{{"parameterName":"applyToSelf","value":true}},{{"parameterName":"applyToAttachments","value":{attachments}}}]}}"#
        )
    }

    #[test]
    fn special_modes_take_their_timelines_and_attachments_their_events() {
        // A statue: Neutral shows the stone (1024) and layer 1, special0 swaps stone for flesh (2048) and drops the
        // held weapon at its end, special1 hides everything on the statue and its attachments.
        let tl = format!(
            r#"{{"timelines":{{
                "statue_neutral":{{"animationEvents":[{},{},{}]}},
                "statue_operating":{{"animationEvents":[{},{}]}},
                "statue_special0":{{"animationEvents":[{},{},{}]}},
                "statue_special1":{{"animationEvents":[{},{},{}]}}
            }}}}"#,
            vis_event(0.0, 2048, false, false),
            vis_event(0.0, 1024, true, false),
            vis_event(0.0, 1, true, false),
            vis_event(0.0, 1024, false, false),
            vis_event(0.2, 4096, true, false),
            vis_event(0.1, 2048, true, false),
            vis_event(0.6, 1024, false, false),
            vis_event(0.733, 1, false, true),
            vis_event(0.0, 1, false, true),
            vis_event(0.0, 1024, false, true),
            vis_event(0.0, 2048, false, false),
        );
        let mut read = |_: &str| Ok(tl.as_bytes().to_vec());
        let torso = part_mode_timeline_layers("data/hd/objects/characters/statue.json", None, 1024, false, &mut read);
        assert_eq!((torso.neutral, torso.operating, torso.opened), (1025, 4097, 4097));
        assert_eq!(torso.special, [2048, 0, 1025, 1025, 1025], "modes 3 and 4, then the Neutral mask");
        assert_eq!(torso.mask_for_mode(4), 0);
        assert_eq!(torso.mask_for_mode(8), 1025);
        assert!(torso.is_mode_varying());
        let sword = part_mode_timeline_layers("data/hd/objects/characters/statue.json", None, 1, true, &mut read);
        assert_eq!((sword.neutral, sword.operating, sword.opened, sword.special), (1, 1, 1, [0, 0, 1, 1, 1]));
        assert_eq!(sword.union_mask(), 1);
        // The self events of the old entry point are unchanged.
        assert_eq!(mode_timeline_layers("data/hd/objects/characters/statue.json", None, 1024, &mut read), torso);
        // A held entity is flagged.
        let def = ObjectDefinition::parse(
            "data/hd/objects/characters/statue.json",
            br#"{"entities":[
                {"name":"entity_torso","components":[{"type":"ModelDefinitionComponent","filename":"torso.model","visibleLayers":1024}]},
                {"name":"entity_sword","components":[{"type":"EntityAttachmentDefinitionComponent"},{"type":"ModelDefinitionComponent","filename":"sword.model","visibleLayers":1}]}
            ]}"#,
        )
        .unwrap();
        assert_eq!(def.parts.iter().map(|p| p.attachment).collect::<Vec<_>>(), [false, true]);
    }

    #[test]
    #[ignore = "reads the installed game files (D2R_GAME_FILES)"]
    fn installed_summit_statues_hide_every_drawn_part_in_mode_4() {
        let gf = d2r_assets::gamefiles::require();
        let mut read = |p: &str| gf.read(p).map(|b| b.to_vec()).map_err(|e| e.to_string());
        for name in ["curly", "larry", "moe"] {
            let path = format!("data/hd/objects/characters/{name}.json");
            let bytes = read(&path).unwrap();
            let def = ObjectDefinition::parse(&path, &bytes).unwrap();
            let mut checked = 0;
            for part in def.parts.iter().filter(|p| p.visible_layers.is_some_and(|m| m != 0)) {
                let torso = part.entity_name.eq_ignore_ascii_case("entity_torso");
                if !torso && !part.attachment {
                    continue;
                }
                let ml = part_mode_timeline_layers(&path, def.state_machine.as_deref(), part.visible_layers.unwrap(), part.attachment, &mut read);
                println!("{name} {} attachment {}: {ml:?}", part.entity_name, part.attachment);
                assert_ne!(ml.neutral, 0, "{name} {}: drawn in Neutral", part.entity_name);
                assert_eq!(ml.mask_for_mode(4), 0, "{name} {}: special1 hides it", part.entity_name);
                if !part.attachment {
                    assert_eq!(ml.mask_for_mode(3) & 1024, if name == "curly" { 1024 } else { 0 }, "{name}: special0 stone layer");
                    assert_ne!(ml.mask_for_mode(3) & 2048, 0, "{name}: special0 shows layer 2048");
                }
                checked += 1;
            }
            assert!(checked >= 2, "{name}: torso and at least one held part");
        }
    }

    #[test]
    fn statue_parts_follow_their_special_timelines_on_the_mode_clock() {
        // larry-like special0: gold off at 0, flesh on at 0.2, stone off at 0.6, layer 1 off at 0.733 (self and
        // attachments); special1 hides stone, flesh and layer 1; operating shows gold at 0.2.
        let tl = format!(
            r#"{{"timelines":{{
                "statue_neutral":{{"animationEvents":[{},{},{},{}]}},
                "statue_operating":{{"animationEvents":[{},{}]}},
                "statue_special0":{{"animationEvents":[{},{},{},{}]}},
                "statue_special1":{{"animationEvents":[{},{},{}]}}
            }}}}"#,
            vis_event(0.0, 2048, false, false),
            vis_event(0.0, 4096, false, false),
            vis_event(0.0, 1, true, false),
            vis_event(0.0, 1024, true, false),
            vis_event(0.0, 1024, false, false),
            vis_event(0.2, 4096, true, false),
            vis_event(0.6, 1024, false, false),
            vis_event(0.0, 4096, false, false),
            vis_event(0.2, 2048, true, false),
            vis_event(0.733, 1, false, true),
            vis_event(0.0, 1, false, true),
            vis_event(0.0, 1024, false, true),
            vis_event(0.0, 2048, false, false),
        );
        let path = "data/hd/objects/characters/statue.json";
        let mut read = |_: &str| Ok(tl.as_bytes().to_vec());
        assert!(has_special_layer_events(path, None, &mut read));
        // The flesh part (authored 0) is shown by special0 only; the gold part (authored 0) by operating / opened.
        let flesh = part_mode_timeline_layers(path, None, 0, false, &mut read);
        assert_eq!((flesh.neutral, flesh.special[0], flesh.special[1]), (1025, 2048, 0));
        assert_eq!(flesh.operating & 4096, 4096);
        assert_ne!(flesh.union_mask() & 2048, 0, "kept: a mode shows layer 2048");
        // The timed special0 mask: stone and layer 1 until 0.2 s, then stone + flesh, then flesh alone from 0.6 s.
        let timed = part_special_timed_layers(path, None, 1024, false, &mut read).expect("timed special0");
        assert_eq!(timed.start[0], 1025);
        assert_eq!(timed.mask_at(3, 0.0), Some(1025));
        assert_eq!(timed.mask_at(3, 0.25), Some(1025 | 2048));
        assert_eq!(timed.mask_at(3, 0.65), Some(1 | 2048));
        assert_eq!(timed.mask_at(3, 0.8), Some(2048));
        assert_eq!(timed.mask_at(3, 5.0), Some(part_mode_timeline_layers(path, None, 1024, false, &mut read).special[0]), "the end is the static mask");
        assert_eq!(timed.start[1], 2048, "special1 continues from special0's end");
        assert_eq!(timed.mask_at(4, 0.0), Some(0));
        assert_eq!(timed.mask_at(2, 0.0), None, "only the special modes are timed");
        // Held weapons (attachments) drop at 0.733 s.
        let sword = part_special_timed_layers(path, None, 1, true, &mut read).expect("timed attachment");
        assert_eq!((sword.mask_at(3, 0.7), sword.mask_at(3, 0.75)), (Some(1), Some(0)));
        // A definition without special timelines keeps the old rule.
        let plain = r#"{"timelines":{"door_neutral":{"animationEvents":[]},"door_operating":{"animationEvents":[]}}}"#;
        let mut read_plain = |_: &str| Ok(plain.as_bytes().to_vec());
        assert!(!has_special_layer_events("data/hd/objects/doors/door.json", None, &mut read_plain));
        assert_eq!(part_special_timed_layers("data/hd/objects/doors/door.json", None, 1, false, &mut read_plain), None);
    }

    #[test]
    #[ignore = "reads the installed game files (D2R_GAME_FILES)"]
    fn installed_summit_statues_reveal_flesh_in_mode_3_and_gold_in_mode_1() {
        let gf = d2r_assets::gamefiles::require();
        let mut read = |p: &str| gf.read(p).map(|b| b.to_vec()).map_err(|e| e.to_string());
        for name in ["curly", "larry", "moe"] {
            let path = format!("data/hd/objects/characters/{name}.json");
            let bytes = read(&path).unwrap();
            let def = ObjectDefinition::parse(&path, &bytes).unwrap();
            assert!(has_special_layer_events(&path, def.state_machine.as_deref(), &mut read), "{name}: special timelines");
            for part in &def.parts {
                let base = part.visible_layers.unwrap_or(u32::MAX);
                let ml = part_mode_timeline_layers(&path, def.state_machine.as_deref(), base, part.attachment, &mut read);
                let timed = part_special_timed_layers(&path, def.state_machine.as_deref(), base, part.attachment, &mut read);
                println!("{name} {} {} authored {:?} attachment {}: {ml:?}; timed {timed:?}", part.entity_name, part.model, part.visible_layers, part.attachment);
                // Every model's meshes and their render layers (the masks select them).
                if let Ok(b) = read(&part.model.replace(".model", "_lod0.model")).or_else(|_| read(&part.model)) {
                    if let Ok(m) = d2r_assets::gr2::Reader::new(&b).map_err(|e| e.to_string()).and_then(|mut r| d2r_assets::model::read_model(&mut r).map_err(|e| e.to_string())) {
                        for mesh in &m.meshes {
                            println!("    mesh {} layer {} vertices {}", mesh.name, mesh.render_layer, mesh.vertices.len());
                        }
                    }
                }
                if !part.attachment && part.entity_name.to_ascii_lowercase().contains("flesh") && !part.entity_name.to_ascii_lowercase().contains("alt") {
                    assert_ne!(ml.mask_for_mode(3) & 2048, 0, "{name} {}: mode 3 shows the flesh layer", part.entity_name);
                    assert_eq!(ml.neutral & 2048, 0, "{name} {}: Neutral hides it", part.entity_name);
                }
                if !part.attachment && part.entity_name.to_ascii_lowercase().contains("gold") {
                    assert_ne!(ml.mask_for_mode(1) & 4096, 0, "{name} {}: Operating shows the gold layer", part.entity_name);
                }
            }
        }
    }

    #[test]
    fn statue_material_tracks_evaluate_stone_and_gold_fades() {
        let json = r#"{
            "timelines": {
                "curly_neutral": {
                    "animationEvents": [
                        {"type":"AnimateMaterialProperty","eventTimestamp":0.0,"duration":-1.0,"eventParams":[
                            {"parameterName":"subMeshName","value":"statue_stoneShape"},
                            {"parameterName":"materialGroupIndex","value":0},
                            {"parameterName":"materialProperty","value":0},
                            {"parameterName":"startValue","value":0.0},
                            {"parameterName":"endValue","value":0.0},
                            {"parameterName":"easingFunction","value":0}
                        ]}
                    ]
                },
                "curly_special0": {
                    "animationEvents": [
                        {"type":"AnimateMaterialProperty","eventTimestamp":0.1,"duration":0.5,"eventParams":[
                            {"parameterName":"subMeshName","value":"statue_stoneShape"},
                            {"parameterName":"materialGroupIndex","value":0},
                            {"parameterName":"materialProperty","value":0},
                            {"parameterName":"startValue","value":0.0},
                            {"parameterName":"endValue","value":1.0},
                            {"parameterName":"easingFunction","value":3}
                        ]}
                    ]
                },
                "curly_operating": {
                    "animationEvents": [
                        {"type":"AnimateMaterialProperty","eventTimestamp":0.2,"duration":1.2,"eventParams":[
                            {"parameterName":"subMeshName","value":"statue_goldShape"},
                            {"parameterName":"materialGroupIndex","value":0},
                            {"parameterName":"materialProperty","value":0},
                            {"parameterName":"startValue","value":1.0},
                            {"parameterName":"endValue","value":0.0},
                            {"parameterName":"easingFunction","value":2}
                        ]},
                        {"type":"AnimateMaterialProperty","eventTimestamp":0.0,"duration":0.1,"eventParams":[
                            {"parameterName":"subMeshName","value":"statue_goldShape"},
                            {"parameterName":"materialGroupIndex","value":0},
                            {"parameterName":"materialProperty","value":0},
                            {"parameterName":"startValue","value":1.0},
                            {"parameterName":"endValue","value":1.0},
                            {"parameterName":"easingFunction","value":0}
                        ]}
                    ]
                }
            }
        }"#;
        let mut read = |_: &str| Ok(json.as_bytes().to_vec());
        let tracks = object_material_tracks("data/hd/objects/characters/curly.json", None, &mut read).expect("tracks");
        // Neutral holds stone at 0.0
        let n = tracks.sample(0, 5.0);
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].sub_mesh, "statue_stoneShape");
        assert_eq!(n[0].value, 0.0);
        // Mode 3 awakening: before start (0.05) = 0.0, midpoint (0.35) = 0.5 (cubic ease-in-out), after end (0.8) = 1.0
        assert_eq!(tracks.sample(3, 0.05)[0].value, 0.0);
        assert!((tracks.sample(3, 0.35)[0].value - 0.5).abs() < 1e-5);
        assert_eq!(tracks.sample(3, 0.8)[0].value, 1.0);
        // Mode 1 operating: holds gold dissolved at 1.0 until 0.2, then fades to 0.0 over 1.2s with cubic ease-out (2)
        assert_eq!(tracks.sample(1, 0.05)[0].value, 1.0);
        assert_eq!(tracks.sample(1, 0.15)[0].value, 1.0);
        assert!((tracks.sample(1, 0.8)[0].value - 0.125).abs() < 1e-5);
        assert_eq!(tracks.sample(1, 2.0)[0].value, 0.0);
        // Mode 2 opened has no overrides
        assert!(tracks.sample(2, 0.0).is_empty());
    }

    #[test]
    fn set_mesh_layer_visibility_applies_in_opened_and_operating_timelines() {
        let slime = r#"{
            "timelines": {
                "slime_door_1_neutral": {
                    "animationEvents": [
                        {"type":"SetSingleMeshLayerVisibility","eventTimestamp":0.0,"eventParams":[
                            {"parameterName":"meshRenderLayer","value":8},
                            {"parameterName":"visible","value":true},
                            {"parameterName":"applyToSelf","value":true}
                        ]},
                        {"type":"SetSingleMeshLayerVisibility","eventTimestamp":0.0,"eventParams":[
                            {"parameterName":"meshRenderLayer","value":16},
                            {"parameterName":"visible","value":false},
                            {"parameterName":"applyToSelf","value":true}
                        ]}
                    ]
                },
                "slime_door_1_operating": {
                    "animationEvents": [
                        {"type":"SetSingleMeshLayerVisibility","eventTimestamp":0.0,"eventParams":[
                            {"parameterName":"meshRenderLayer","value":8},
                            {"parameterName":"visible","value":false},
                            {"parameterName":"applyToSelf","value":true}
                        ]}
                    ]
                },
                "slime_door_1_opened": {
                    "animationEvents": [
                        {"type":"SetMeshLayerVisibility","eventTimestamp":0.0,"eventParams":[
                            {"parameterName":"visibleLayers","value":16}
                        ]}
                    ]
                }
            }
        }"#;
        let mut read = |_: &str| Ok(slime.as_bytes().to_vec());
        let layers = mode_timeline_layers("data/hd/objects/doors/slime_door_1.json", None, 1, &mut read);
        assert_eq!(layers.neutral, 1 | 8);
        assert_eq!(layers.operating, 1);
        assert_eq!(layers.opened, 16);
        let attach = part_mode_timeline_layers("data/hd/objects/doors/slime_door_1.json", None, 1, true, &mut read);
        assert_eq!(attach.opened, 1, "SetMeshLayerVisibility applies to self, not attachments");
    }
}
