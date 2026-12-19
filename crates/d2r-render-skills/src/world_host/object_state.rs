//! The object FX world state of a client game (`WorldObjects`, its confirmed
//! inputs and parsed definitions), the HD object definition parser and the live-retry rule of server object
//! effects, moved unchanged from `object_fx` so that renderer modules below the world host (`host_jobs`,
//! `object_pick::door_anim`, `map_particles::native_particles`) use them. `object_fx` re-exports this module.
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Placement id flag (camp uses 0xC000...; `object_effects` bit 63 alone).
pub const DYN_ID: u64 = 0xB000_0000_0000_0000;

/// Detect static object programs (such as all 14 wells/fountains) that invoke `dxformdt_l2w`
/// without declaring any `probe_host_functions`. Under `EffectInstance::new_probe_host`, `DxformdtL2W` returns
/// `[0.0; 3]` (`funcs.rs`), which is exact for stationary world objects and avoids the `887b dxformdt_l2w`
/// tick-time refusal.
pub fn program_uses_dxformdt_l2w(program: &d2r_particles::pvm::EffectProgram) -> bool {
    program.layers.iter().any(|l| {
        l.scopes()
            .into_iter()
            .any(|p| p.functions.iter().any(|f| f.symbol.contains("dxformdt_l2w")))
    })
}

/// Construct a server-object `EffectInstance`, explicitly opting into `ProbeHost` when the program
/// calls either `probe_host_functions` or `dxformdt_l2w`.
pub fn new_probe_host_object(
    program: std::sync::Arc<d2r_particles::pvm::EffectProgram>,
    mut cfg: d2r_particles::pvm::InstanceConfig,
) -> Result<d2r_particles::pvm::EffectInstance, d2r_particles::pvm::runtime::RuntimeError> {
    if !program.reference_stubs.is_empty() {
        cfg.allow_reference_stubs = true;
    }
    if program.probe_host_functions.is_empty() && !program_uses_dxformdt_l2w(&program) {
        d2r_particles::pvm::EffectInstance::new(program, cfg)
    } else {
        let host = d2r_particles::pvm::probe_host::ProbeHost {
            mask107_history: true,
            equal_birth: true,
            source_orientation: false,
            no_scene_hit: false,
            native_axis_selector0: false,
            source_identities: false,
            rows: None,
        };
        d2r_particles::pvm::EffectInstance::new_probe_host(program, cfg, host)
    }
}

/// `D2R_OBJECT_HOST=0` keeps the default host only (the two `xform_w2l` shrines and the
/// `view.axisSide` sewer shrine stay WITHHELD, as in round 1319c).
pub fn object_host_enabled() -> bool {
    std::env::var("D2R_OBJECT_HOST").map_or(true, |v| v != "0")
}

/// Round 1319h, native_particles HOOK: the live simulation of a server object effect (placement id flag [`DYN_ID`]) that
/// `EffectInstance::new` refused for a probe host function or the verified reference stub — or a stationary
/// server object effect calling `dxformdt_l2w` (which only fails at tick time under the default host) — starts under
/// [`new_probe_host_object`], as its pack did. Other instances and other errors pass through unchanged.
/// `D2R_OBJECT_HOST=0` keeps the refusal.
pub fn live_retry(
    made: Result<d2r_particles::pvm::EffectInstance, d2r_particles::pvm::runtime::RuntimeError>,
    program: &std::sync::Arc<d2r_particles::pvm::EffectProgram>,
    cfg: d2r_particles::pvm::InstanceConfig,
    entity_id: u64,
) -> Result<d2r_particles::pvm::EffectInstance, d2r_particles::pvm::runtime::RuntimeError> {
    let is_dyn = entity_id & DYN_ID == DYN_ID;
    if is_dyn && object_host_enabled() && program_uses_dxformdt_l2w(program) {
        return new_probe_host_object(program.clone(), cfg);
    }
    match made {
        Err(e) if is_dyn && object_host_enabled() && (e.0.contains("new_host") || e.0.contains("need allow_reference_stubs") || e.0.contains("dxformdt_l2w")) => {
            new_probe_host_object(program.clone(), cfg)
        }
        other => other,
    }
}

/// One VFX entity of an HD object definition: (entity name, program, authored local position).
#[derive(Clone, Debug, PartialEq)]
pub struct Vfx {
    pub entity: String,
    pub filename: String,
    pub local: [f64; 3],
    pub hard_kill: bool,
}

/// The root `rotationOverride` (x y z w; identity when absent) and the VFX entities of a definition.
pub fn definition_vfx(def: &Value) -> ([f64; 4], Vec<Vfx>) {
        let mut q = [0., 0., 0., 1.];
        let mut do_not_inherit = None;
        let mut has_real_model = false;
        let mut out = Vec::new();
        for e in def["entities"].as_array().into_iter().flatten() {
            let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
            let pos = comps.iter().find(|c| c["type"] == "TransformDefinitionComponent").map_or([0.; 3], |c| [0, 1, 2].map(|i| c["position"][["x", "y", "z"][i]].as_f64().unwrap_or(0.)));
            for c in &comps {
                match c["type"].as_str() {
                    Some("UnitRootComponent") => {
                        if c["rotationOverride"].is_object() {
                            let r = &c["rotationOverride"];
                            q = [r["x"].as_f64().unwrap_or(0.), r["y"].as_f64().unwrap_or(0.), r["z"].as_f64().unwrap_or(0.), r["w"].as_f64().unwrap_or(1.)];
                        }
                        do_not_inherit = c["doNotInheritRotation"].as_bool();
                    }
                    Some("ModelDefinitionComponent") => {
                        if let Some(f) = c["filename"].as_str() {
                            if !f.replace('\\', "/").to_ascii_lowercase().contains("/vfx_only/") {
                                has_real_model = true;
                            }
                        }
                    }
                    Some("VfxDefinitionComponent") => {
                        if let Some(f) = c["filename"].as_str() {
                            out.push(Vfx { entity: e["name"].as_str().unwrap_or("").into(), filename: f.into(), local: pos, hard_kill: c["hardKillOnDestroy"].as_bool().unwrap_or(false) });
                        }
                    }
                    _ => {}
                }
            }
        }
        // Preserve stored `rotationOverride` on:
        // - `doNotInheritRotation != Some(false)` (absent or true, e.g. `hell_brazier_2.json`), AND
        // - `vfx_only` definitions without real 3D `.model` parts (e.g. `town_portal.json`, `portal_permanent.json`,
        //   `cain_portal.json`, `permanent_portal_2.json`): their portal oval mesh is authored facing local +Z and
        //   relies on `UnitRootComponent.rotationOverride` (+45 deg Y) to face the isometric camera.
        // For definitions with real 3D `.model` parts and `doNotInheritRotation == Some(false)` (shrines, Bank,
        // braziers, wells), cancel to identity so their VFX aligns with the 3D model root in `object_pick`.
        // A portal definition (its VFX is
        // a `vfx_town_portal_*` program: town_portal, portal_permanent, permanent_portal_2, cain_portal, guild_portal,
        // the two last portals) takes the same identity root as the real-model objects, the GPU A/B reading
        // (identity root = the narrow upright oval of the retail captures; stored +45 deg = wide open toward the
        // camera). `D2R_PORTAL_ROOT_RULE=0`: the stored +45 deg.
        let portal = portal_root_rule_on() && out.iter().any(|v| is_portal_vfx(&v.filename));
        // The other effect-only definitions (29 installed under
        // `data/hd/objects/vfx_only/`: fires, flames, hellfire, smoke, fog, steam, flies, bubbles, ripples, the blood
        // pool, the fissure, the arcane runes, the vile doggie show) store the same root as the portals
        // (`doNotInheritRotation: false`, `rotationOverride` +45 deg Y) and have no real model. The stored-rotation rule
        // (`object_pick::applied_root_rotation`) reads only `doNotInheritRotation`, so they take the same identity
        // root as the portals and the real-model objects; the Batch 21 exception rested on the portal oval alone, which
        // the A/B overturned. 1209: SOURCE, `doNotInheritRotation: false` selects the original
        // heading branch (yaw = pi/4 - heading*pi/32), which does not read `rotationOverride`; the object heading input
        // stays UNRESOLVED, the identity root is the engine's empirical rule (Bank approved). The camera-facing part of
        // these effects comes from the host view (`map_particles::native_particles::object_view`), not from this root.
        // `D2R_EFFECT_ROOT_RULE=0`: the stored +45 deg for them.
        let effect = effect_root_rule_on() && !has_real_model && !out.is_empty();
        let q = if (has_real_model || portal || effect) && do_not_inherit == Some(false) && crate::object_pick::object_root_rule_on() {
            [0., 0., 0., 1.]
        } else {
            q
        };
        (q, out)
}

/// Resolve `EntityAttachmentDefinitionComponent` bone offsets on server object VFX entities
/// (for example `snake_woman_shrine` brazier joints `L_brazier_smoke_jnt` / `R_brazier_smoke_jnt`).
/// Off: `D2R_OBJECT_FX_BONE_ATTACH=0`.
pub fn bone_attach_on() -> bool {
    std::env::var_os("D2R_OBJECT_FX_BONE_ATTACH").is_none_or(|v| v != "0")
}

/// Compose an entity's bone-local `TransformDefinitionComponent` with its target bone's bind-pose
/// world transform (row-vector convention: `entity_local * bone_world`) and return the resulting
/// object-local translation. When `inherit_only_position` is true, only the bone's translation is
/// inherited (the entity's local offset is not rotated by the bone).
pub fn compose_bone_attached_local(entity_local: &[f32; 16], bone_world: &[f32; 16]) -> [f64; 3] {
    let attached = d2r_animation::multiply(entity_local, bone_world);
    [f64::from(attached[12]), f64::from(attached[13]), f64::from(attached[14])]
}

pub fn compose_bone_attached_local_with(
    entity_local: &[f32; 16],
    bone_world: &[f32; 16],
    inherit_only_position: bool,
) -> [f64; 3] {
    if inherit_only_position {
        [
            f64::from(entity_local[12]) + f64::from(bone_world[12]),
            f64::from(entity_local[13]) + f64::from(bone_world[13]),
            f64::from(entity_local[14]) + f64::from(bone_world[14]),
        ]
    } else {
        compose_bone_attached_local(entity_local, bone_world)
    }
}

fn entity_local_matrix(tr: Option<&Value>) -> [f32; 16] {
    let Some(t) = tr else {
        return d2r_animation::identity();
    };
    let f = |k: &str, a: &str, d: f64| t[k][a].as_f64().unwrap_or(d) as f32;
    let s = [f("scale", "x", 1.), f("scale", "y", 1.), f("scale", "z", 1.)];
    let local = d2r_animation::Transform {
        flags: 0,
        translation: [f("position", "x", 0.), f("position", "y", 0.), f("position", "z", 0.)],
        rotation: [f("orientation", "x", 0.), f("orientation", "y", 0.), f("orientation", "z", 0.), f("orientation", "w", 1.)],
        scale: [s[0], 0., 0., 0., s[1], 0., 0., 0., s[2]],
    };
    d2r_animation::compose(&local).unwrap_or_else(|_| d2r_animation::identity())
}

/// Like [`definition_vfx`], additionally resolving any `EntityAttachmentDefinitionComponent`
/// `targetbone` against the definition's `SkeletonDefinitionComponent` bind pose.
pub fn resolve_definition_vfx_with<F>(def: &Value, mut read_skeleton: F) -> ([f64; 4], Vec<Vfx>)
where
    F: FnMut(&str) -> Option<Vec<u8>>,
{
    let (q, mut out) = definition_vfx(def);
    if !bone_attach_on() || out.is_empty() {
        return (q, out);
    }
    let skeleton_path = def["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|e| e["components"].as_array().into_iter().flatten())
        .find(|c| c["type"] == "SkeletonDefinitionComponent")
        .and_then(|c| c["filename"].as_str())
        .filter(|s| !s.is_empty());
    let Some(skeleton_path) = skeleton_path else {
        return (q, out);
    };
    let torso_scale = if crate::object_pick::object_scale_on() {
        def["entities"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|e| e["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case("entity_torso")))
            .and_then(|e| {
                e["components"]
                    .as_array()?
                    .iter()
                    .find(|c| c["type"] == "TransformDefinitionComponent")
            })
            .map(|t| {
                let f = |a: &str| t["scale"][a].as_f64().unwrap_or(1.0);
                [f("x"), f("y"), f("z")]
            })
            .unwrap_or([1.0, 1.0, 1.0])
    } else {
        [1.0, 1.0, 1.0]
    };
    let mut skeleton_bytes: Option<Option<Vec<u8>>> = None;
    let mut vfx_idx = 0usize;
    for e in def["entities"].as_array().into_iter().flatten() {
        let comps: Vec<&Value> = e["components"].as_array().into_iter().flatten().collect();
        let target_bone = comps
            .iter()
            .find(|c| c["type"] == "EntityAttachmentDefinitionComponent")
            .and_then(|c| c["targetbone"].as_str())
            .filter(|s| !s.is_empty());
        let tr = comps.iter().find(|c| c["type"] == "TransformDefinitionComponent").copied();
        for c in &comps {
            if c["type"].as_str() == Some("VfxDefinitionComponent") && c["filename"].as_str().is_some() {
                if let (Some(bone), Some(item)) = (target_bone, out.get_mut(vfx_idx)) {
                    let bytes = skeleton_bytes.get_or_insert_with(|| read_skeleton(skeleton_path));
                    if let Some(skel) = bytes.as_deref()
                        && let Ok(bone_world) = crate::map_cows::bind_bone_world(skel, bone)
                    {
                        let local = entity_local_matrix(tr);
                        let inherit_only_pos = tr
                            .and_then(|t| t["inheritOnlyPosition"].as_bool())
                            .unwrap_or(false);
                        let attached = compose_bone_attached_local_with(&local, &bone_world, inherit_only_pos);
                        item.local = [
                            attached[0] * torso_scale[0],
                            attached[1] * torso_scale[1],
                            attached[2] * torso_scale[2],
                        ];
                    }
                }
                vfx_idx += 1;
            }
        }
    }
    (q, out)
}

/// Resolve an HD object definition's root rotation and VFX placements, including any skeleton
/// bone attachments read from installed game files under `root`.
pub fn resolve_definition_vfx(root: &Path, def: &Value) -> ([f64; 4], Vec<Vfx>) {
    let extracted = root.join(".local/extracted");
    resolve_definition_vfx_with(def, |path| d2r_assets::gamefiles::read_under(&extracted, path).ok())
}

pub fn is_portal_vfx(filename: &str) -> bool {
    let f = filename.replace('\\', "/").to_ascii_lowercase();
    f.contains("/vfx_only/town_portal/vfx_town_portal_")
}

/// Portal definitions take the identity root ([`definition_vfx`]). Off: `D2R_PORTAL_ROOT_RULE=0`.
pub fn portal_root_rule_on() -> bool {
    std::env::var_os("D2R_PORTAL_ROOT_RULE").is_none_or(|v| v != "0")
}

/// The other effect-only definitions take the identity root too ([`definition_vfx`]). Off:
/// `D2R_EFFECT_ROOT_RULE=0`.
pub fn effect_root_rule_on() -> bool {
    std::env::var_os("D2R_EFFECT_ROOT_RULE").is_none_or(|v| v != "0")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Supplied {
    pub definition: String,
    pub ground_hd: [f32; 2],
}

pub type LightOnlyProgram = (
    std::sync::Arc<d2r_particles::pvm::EffectProgram>,
    Vec<d2r_particles::pvm::capture::LayerPlan>,
    Vec<crate::map_particle_lights::LightRenderer>,
);

pub struct LightOnlyObject {
    pub filename: String,
    pub world: crate::map_particles::M4,
    pub owner_q: [f32; 4],
    pub mode: u32,
    pub effect_id: i32,
    pub sim: Option<(d2r_particles::pvm::EffectInstance, f64)>,
}

#[derive(Default)]
pub struct State {
    pub root: Option<PathBuf>,
    pub supplied: BTreeMap<u64, Supplied>,
    /// Spawned instances per object: (serial, state written).
    pub spawned: BTreeMap<u64, (Supplied, Vec<u64>, u32)>,
    pub spawned_chronicle_portals: std::collections::BTreeSet<u64>,
    pub defs: BTreeMap<String, Result<std::sync::Arc<Definition>, String>>,
    pub modes: BTreeMap<u64, u8>,
    /// item 8: shrine codes (legacy publisher, [`set_shrine`]).
    pub shrines: BTreeMap<u64, u8>,
    /// item 8: spawned shrine type overlays per object: (definition, serials).
    pub icons: BTreeMap<u64, (String, Vec<u64>)>,
    /// Overlay.txt `Yoffset + Height1` by overlay row (lowercase), read once ([`object_overlay_lift_hd`]).
    pub overlay_terms: Option<Result<BTreeMap<String, i32>, String>>,
    /// Cached shrine `entity_torso` local XZ offset (rotated by applied root rotation)
    /// so floating shrine icons sit dead-center over shrines whose `entity_torso` is shifted (e.g. `stele_shrine`,
    /// `desert_shrine_00`, `desert_shrine_02`). Off: `D2R_SHRINE_ICON_TORSO_OFFSET=0`.
    pub torso_offsets: BTreeMap<String, [f32; 2]>,
    pub said: std::collections::BTreeSet<String>,
    /// Live shrine type overlays per object: (definition, cast serial) ([`live_icons`]).
    pub live_icons: BTreeMap<u64, (String, u64)>,
    /// Objects whose effects wait for a floor height under them, since when ([`frame`]).
    pub waiting: BTreeMap<u64, std::time::Instant>,
    /// Bound light-only server object programs (keyed by normalized path).
    pub light_only_programs: BTreeMap<String, Option<std::sync::Arc<LightOnlyProgram>>>,
    /// Live light-only VFX placements per server object key (e.g. Cairn Stones `vfx_glow_light.particles`).
    pub light_only_sims: BTreeMap<u64, Vec<LightOnlyObject>>,
    /// Active Cairn Stones portal-opening lightning storm (`S2C 0x89` event 1, `missiles.txt` 288).
    pub cairn_storm: Option<CairnStorm>,
    /// Active scripted quest one-shot VFX bursts (`S2C 0x89` quest events).
    pub quest_bursts: Vec<QuestBurst>,
    /// Latest local hero ground position in plan-local HD coordinates (for player-anchored quest bursts).
    pub hero_ground_hd: Option<[f32; 2]>,
}

#[derive(Clone, Copy, Debug)]
pub struct QuestBurstItem {
    pub file: &'static str,
    pub local: [f64; 3],
}

pub struct QuestBurst {
    pub tag: &'static str,
    pub anchor_substr: &'static str,
    pub anchor_pos: Option<[f32; 2]>,
    pub use_hero_anchor: bool,
    pub items: &'static [QuestBurstItem],
    pub delay_s: f64,
    pub duration_s: f64,
    pub armed_at: Option<f64>,
    pub started: Option<f64>,
    pub serials: Vec<u64>,
    pub key_seed: u64,
}

pub struct CairnStorm {
    pub started: Option<f64>,
    pub next_bolt: f64,
    pub next_pillar: f64,
    pub warmed: bool,
    pub seq: u32,
    pub live_bolts: Vec<(u64, f64)>,
}

/// Confirmed inputs for one client game/act. A snapshot and its publishers share this
/// allocation. Receiver generations never look up the latest session by numeric object key.
#[derive(Debug, Default)]
pub struct Inputs {
    pub(crate) modes: Mutex<InputRows>,
}

#[derive(Debug, Default)]
pub(crate) struct InputRows {
    pub(crate) modes: BTreeMap<u64, (u8, u64)>,
    /// item 8: the shrines.txt code of each shrine object (0x51 interact type).
    pub(crate) shrines: BTreeMap<u64, u8>,
    chronicle_portals: std::collections::BTreeSet<u64>,
    chronicle_footsteps: std::sync::Arc<std::collections::BTreeSet<u32>>,
    pub(crate) hover: Option<(u64, f64)>,
    pub(crate) ended: bool,
}

impl Inputs {
    pub fn set_mode(&self, key: u64, mode: u8) {
        let mut rows = self.modes.lock().unwrap_or_else(|e| e.into_inner());
        if !rows.ended {
            let item = rows.modes.entry(key).or_default();
            item.0 = mode;
            item.1 += 1;
        }
    }
    /// item 8: the shrines.txt code of shrine object `key` (0x51 interact type).
    pub fn set_shrine(&self, key: u64, code: u8) {
        let mut rows = self.modes.lock().unwrap_or_else(|e| e.into_inner());
        if !rows.ended {
            rows.shrines.insert(key, code);
        }
    }
    pub fn shrine(&self, key: u64) -> Option<u8> {
        self.modes.lock().unwrap_or_else(|e| e.into_inner()).shrines.get(&key).copied()
    }
    pub fn set_chronicle_portal(&self, key: u64, enabled: bool) {
        let mut rows = self.modes.lock().unwrap_or_else(|e| e.into_inner());
        if rows.ended {
            return;
        }
        if enabled {
            rows.chronicle_portals.insert(key);
        } else {
            rows.chronicle_portals.remove(&key);
        }
    }
    pub fn chronicle_portal(&self, key: u64) -> bool {
        self.modes.lock().unwrap_or_else(|e| e.into_inner()).chronicle_portals.contains(&key)
    }
    pub fn set_chronicle_footsteps(&self, owners: impl Iterator<Item = u32>) {
        let owners = owners.collect::<std::collections::BTreeSet<_>>();
        let mut rows = self.modes.lock().unwrap_or_else(|e| e.into_inner());
        if !rows.ended && *rows.chronicle_footsteps != owners {
            rows.chronicle_footsteps = std::sync::Arc::new(owners);
        }
    }
    /// One immutable snapshot per frame, with no input lock held during particle updates.
    pub fn chronicle_footsteps(&self) -> std::sync::Arc<std::collections::BTreeSet<u32>> {
        self.modes.lock().unwrap_or_else(|e| e.into_inner()).chronicle_footsteps.clone()
    }
    pub fn hover(&self, key: u64, at: f64) {
        let mut rows = self.modes.lock().unwrap_or_else(|e| e.into_inner());
        if !rows.ended { rows.hover = Some((key, at)); }
    }
    pub fn end(&self) {
        let mut rows = self.modes.lock().unwrap_or_else(|e| e.into_inner());
        *rows = InputRows { ended: true, ..Default::default() };
    }
    pub(crate) fn check(&self) -> Result<(), String> {
        let rows = self.modes.lock().map_err(|_| "object input mutex poisoned")?;
        if rows.ended { Err("object input generation ended".into()) } else { Ok(()) }
    }
    pub fn live(&self) -> bool {
        !self.modes.lock().unwrap_or_else(|e| e.into_inner()).ended
    }
    pub fn mode(&self, key: u64) -> Option<(u8, u64)> {
        self.modes.lock().unwrap_or_else(|e| e.into_inner()).modes.get(&key).copied()
    }
    /// Snapshot `(key, mode, rev)` of tracked server objects for drop-origin detection.
    pub fn mode_snapshot(&self) -> Vec<(u64, u8, u64)> {
        self.modes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .modes
            .iter()
            .map(|(&k, &(m, r))| (k, m, r))
            .collect()
    }
    pub(crate) fn hovered(&self, key: u64, now: f64, hold: f64) -> bool {
        self.modes.lock().unwrap_or_else(|e| e.into_inner()).hover.is_some_and(|(k, t)| k == key && now - t <= hold)
    }
    /// The hovered server key while its last report is within `hold` seconds of `now`.
    pub(crate) fn hovered_key(&self, now: f64, hold: f64) -> Option<u64> {
        self.modes.lock().unwrap_or_else(|e| e.into_inner()).hover.filter(|&(_, t)| now - t <= hold).map(|(k, _)| k)
    }
    pub(crate) fn forget(&self, key: u64) {
        let mut rows = self.modes.lock().unwrap_or_else(|e| e.into_inner());
        rows.modes.remove(&key);
        rows.chronicle_portals.remove(&key);
        rows.shrines.remove(&key);
    }
}

pub(crate) type Definition = ([f64; 4], Vec<Vfx>);

/// Pure parsed placement data, retained by the app. Each new world reads its source
/// before reusing a result. A changed file at the same path requires a new parse.
#[derive(Default)]
pub struct Definitions {
    pub(crate) entries: Mutex<BTreeMap<(PathBuf, String), (Vec<u8>, std::sync::Arc<Definition>)>>,
}

impl Definitions {
    pub fn resolve(&self, root: &Path, path: &str, bytes: Vec<u8>) -> Result<std::sync::Arc<Definition>, String> {
        let key = (root.to_path_buf(), path.to_owned());
        let mut entries = self.entries.lock().map_err(|_| "object definition cache poisoned")?;
        if let Some((original, parsed)) = entries.get(&key) && original == &bytes {
            return Ok(parsed.clone());
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        let parsed = std::sync::Arc::new(resolve_definition_vfx(root, &value));
        entries.insert(key, (bytes, parsed.clone()));
        Ok(parsed)
    }
}

/// A host owns the placement/streamer serials and preset bindings. The preceding
/// host can retire while the client is already publishing the following act.
pub struct WorldObjects {
    pub inputs: std::sync::Arc<Inputs>,
    pub definitions: std::sync::Arc<Definitions>,
    pub(crate) state: Mutex<Option<State>>,
    pub(crate) bound: Mutex<BTreeMap<usize, u64>>,
}

impl WorldObjects {
    pub(crate) fn new(inputs: std::sync::Arc<Inputs>, definitions: std::sync::Arc<Definitions>) -> Result<Self, String> {
        inputs.check()?;
        Ok(Self { inputs, definitions, state: Mutex::new(Some(State::default())), bound: Mutex::default() })
    }
    pub fn visit<R: Default>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let mut slot = self.state.lock().unwrap_or_else(|e| e.into_inner());
        slot.as_mut().map(f).unwrap_or_default()
    }
    pub(crate) fn set_bound(&self, pairs: &[(u64, usize)]) {
        self.visit(|_| *self.bound.lock().unwrap_or_else(|e| e.into_inner()) =
            pairs.iter().map(|&(key, preset)| (preset, key)).collect());
    }
    pub(crate) fn forget(&self, key: u64) {
        // The renderer retains the spawned variant until it retires the corresponding serials.
        self.visit(|_| self.inputs.forget(key));
    }
    pub(crate) fn presets_bound_to(&self, key: u64) -> Vec<usize> {
        crate::object_pick::actors::door_anim::presets_of(&self.bound.lock().unwrap_or_else(|e| e.into_inner()), key)
    }
    pub(crate) fn bound_key(&self, preset: usize) -> Option<u64> {
        self.bound.lock().unwrap_or_else(|e| e.into_inner()).get(&preset).copied()
    }
    pub(crate) fn retire(&self) -> Result<(), String> {
        // Use the writer's lock order. Release all scene data even on a poisoned mutex.
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.take();
        self.bound.lock().unwrap_or_else(|e| e.into_inner()).clear();
        if self.state.is_poisoned() || self.bound.is_poisoned() || self.inputs.modes.is_poisoned() || self.definitions.entries.is_poisoned() {
            Err("object FX retirement found a poisoned state mutex".into())
        } else { Ok(()) }
    }
}

#[test]
fn object_hover_expires_from_last_report_on_host_time() {
    use crate::object_pick::actors::door_anim::HOVER_HOLD;

    let inputs = Inputs::default();
    let lit = |key, now| inputs.hovered(key, now, HOVER_HOLD);
    assert!(!lit(7, 0.0));
    inputs.hover(7, 0.0);
    // Stopping reports removes the title immediately. The highlight has a host-time grace period.
    assert!(lit(7, 0.200));
    assert!(!lit(7, 0.201));

    inputs.hover(7, 1.0);
    inputs.hover(7, 1.125);
    assert!(lit(7, 1.250));
    assert!(!lit(7, 1.326));

    inputs.hover(7, 2.0);
    inputs.hover(8, 2.010);
    assert!(!lit(7, 2.011));
    assert!(lit(8, 2.011));
    inputs.end();
    inputs.hover(8, 2.012);
    assert!(!lit(8, 2.013));
}

#[test]
fn chronicle_footsteps_snapshot_follows_confirmed_owners_and_session() {
    let inputs = Inputs::default();
    assert!(inputs.chronicle_footsteps().is_empty());
    inputs.set_chronicle_footsteps([7, 8].into_iter());
    let frame = inputs.chronicle_footsteps();
    inputs.set_chronicle_footsteps([8, 7, 8].into_iter());
    assert!(std::sync::Arc::ptr_eq(&frame, &inputs.chronicle_footsteps()));
    inputs.set_chronicle_footsteps([8, 9].into_iter());
    assert_eq!(*frame, [7, 8].into());
    assert_eq!(*inputs.chronicle_footsteps(), [8, 9].into());
    inputs.end();
    inputs.set_chronicle_footsteps([7].into_iter());
    assert!(inputs.chronicle_footsteps().is_empty());
    assert_eq!(*frame, [7, 8].into());
}

#[test]
fn chronicle_portal_inputs_follow_object_and_session_lifetimes() {
    let inputs = std::sync::Arc::new(Inputs::default());
    let world = WorldObjects::new(inputs.clone(), Default::default()).unwrap();
    assert!(!inputs.chronicle_portal(7));
    assert!(world.visit(|s| s.spawned_chronicle_portals.is_empty()));
    inputs.set_chronicle_portal(7, true);
    inputs.set_chronicle_portal(8, true);
    assert!(inputs.chronicle_portal(7));
    inputs.set_chronicle_portal(7, false);
    assert!(!inputs.chronicle_portal(7));
    inputs.set_chronicle_portal(7, true);
    world.visit(|s| s.spawned_chronicle_portals.insert(7));
    world.forget(7);
    assert!(!inputs.chronicle_portal(7));
    assert!(world.visit(|s| s.spawned_chronicle_portals.contains(&7)));
    assert!(inputs.chronicle_portal(8));
    inputs.end();
    inputs.set_chronicle_portal(8, true);
    assert!(!inputs.chronicle_portal(8));
}

#[test]
fn compose_bone_attached_local_applies_entity_offset_in_bone_frame() {
    // 90 deg yaw about +Y rotates local +X to -Z (row-vector convention), then adds bone translation.
    let bone_world = d2r_animation::compose(&d2r_animation::Transform {
        flags: 7,
        translation: [2.0, 9.0, -1.5],
        rotation: [0.0, std::f32::consts::FRAC_1_SQRT_2, 0.0, std::f32::consts::FRAC_1_SQRT_2],
        scale: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
    })
    .unwrap();
    let entity_local = d2r_animation::compose(&d2r_animation::Transform {
        flags: 7,
        translation: [1.0, -0.5, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
    })
    .unwrap();
    let out = compose_bone_attached_local(&entity_local, &bone_world);
    assert!((out[0] - 2.0).abs() < 1e-4, "x={}", out[0]);
    assert!((out[1] - 8.5).abs() < 1e-4, "y={}", out[1]);
    assert!((out[2] - -2.5).abs() < 1e-4, "z={}", out[2]);
    let pos_only = compose_bone_attached_local_with(&entity_local, &bone_world, true);
    assert!((pos_only[0] - 3.0).abs() < 1e-4, "x={}", pos_only[0]);
    assert!((pos_only[1] - 8.5).abs() < 1e-4, "y={}", pos_only[1]);
    assert!((pos_only[2] - -1.5).abs() < 1e-4, "z={}", pos_only[2]);
}

#[test]
fn resolve_definition_vfx_preserves_unattached_entities_when_no_skeleton() {
    let def = serde_json::json!({
        "entities": [
            {"name": "entity_root", "components": [{"type": "UnitRootComponent", "doNotInheritRotation": false}]},
            {"name": "entity_vfx", "components": [
                {"type": "VfxDefinitionComponent", "filename": "data/hd/vfx/particles/test.particles"},
                {"type": "TransformDefinitionComponent", "position": {"x": 2.9, "y": 2.7, "z": -2.3}}
            ]}
        ]
    });
    let (_, vfx) = resolve_definition_vfx_with(&def, |_| None);
    assert_eq!(vfx.len(), 1);
    assert!((vfx[0].local[0] - 2.9).abs() < 1e-6);
    assert!((vfx[0].local[1] - 2.7).abs() < 1e-6);
    assert!((vfx[0].local[2] - -2.3).abs() < 1e-6);
}
