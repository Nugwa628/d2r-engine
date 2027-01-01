//! clientportal round 1319: the HD object mode clip (first users: doors) on both object hosts, the regular camp
//! path (`world_host::camp::fx::CampModels`) and the server path ([`super::ServerObjects`]).
//! Mounted by `actors` as `actors::door_anim` (`map-shadow`, the gate of both hosts' model sets).
//!
//! # Inputs
//!
//! - **Pose source:** `d2r_map::generation::object_anim` (rigid meshes on their one `BoneBindings` bone, the mode
//!   clips of the state machine, the clip clock HYPOTHESIS). One shared [`ObjectAnim`] per definition
//!   ([`anim`], immutable, shared by every instance and by both hosts).
//! - **Mode:** the live server mode by supplier key ([`set_mode`]), for every server object (doors, containers,
//!   wells: any definition whose mode clips move a bound mesh). d2r-client feeds it through
//!   `world_host::object_fx::set_mode`, one driver per object: doors from `portal_pick`
//!   (`door_state`: the 0x51 / 0x0E server mode and the client's own transition, Operating while the classic
//!   frames run, then Opened), other objects from the binding that tracks them (`door_pick`: containers and wells
//!   by 0x51 / 0x0E). An instance without a live mode shows Neutral (mode 0).
//! - **Which key draws where:** the server path draws unbound objects by their key. The regular path draws presets;
//!   a server object bound to a preset ([`set_bound`], from `PresetBinding::bound` each frame) gives that
//!   preset its mode.
//! - **Clock:** the host's monotonic clock ([`now`]); each instance restarts its clip when its mode changes.
//!
//! # Draw (no pass change)
//!
//! - [`Draw::Matrix`] models: the instance's part world is multiplied by the pose matrix; the shared vertex rows
//!   stay (most doors).
//! - Rows models (two leaves on two bones, skinned leaves, a rigid leaf beside a static mesh): per-instance posed
//!   rows through pose variants (`ModelInstances::add_variant`). Instances that show the same pose (the same
//!   held mode pose, or the same clip time) draw one variant, so a level of closed chests uses one copy and an
//!   opening chest its own while its clip runs. Variants share the texture views (same payload); each has its own
//!   vertex and index buffers. HOST POLICY: at most [`VARIANTS`] variants per model; beyond that an instance keeps
//!   the load rows (Neutral) and one console line says WITHHELD.
//! - `hideAllMeshWhenInOpenedMode`: both hosts draw no mesh of such a definition in Opened (2) and the blocked-open
//!   modes (4, 5) after its Operating clip (`object_pick::hides_all_mesh_in_mode`).
//!
//! # Hover highlight (default OFF, `D2R_DOOR_HIGHLIGHT=1`)
//!
//! HYPOTHESIS, sign unconfirmed until a retail capture: the hovered object's material brightness is the HD model
//! material composer's value adjustment with the general `highlightBrightnessAdjustment` of
//! `translation_settings.json` (installed -0.3, so darker), the same bank fields as the corpse highlight
//! (`crate::corpse::highlight_bank`, which uses the character value). The classic game draws a selected unit lighter
//! (redivivus, legacy code reconstruction), so the sign is open.
use crate::map_actor::ModelInstances;
use d2r_animation::Pose;
use d2r_map::generation::object_anim::{enabled, ModeClock, ObjectAnim, LABEL};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
pub use crate::object_pick::highlight::*;

/// Seconds a hover stays live after the client's last report (HOST POLICY: the client reports the hovered key every
/// frame it draws its label).
pub const HOVER_HOLD: f64 = 0.2;
pub const HIGHLIGHT_LABEL: &str = "hover highlight: model material value brighten by |highlightBrightnessAdjustment| (retail-confirmed; default ON, D2R_DOOR_HIGHLIGHT=0 off)";
/// Pose variants per rows model (HOST POLICY: distinct poses drawn at once; closed and opened containers share).
pub const VARIANTS: usize = 16;

/// The pose an instance shows: (mode of the clip that produced it, clip time bits while that clip runs; `None` once
/// it holds). Equal keys of one definition give equal poses.
type PoseKey = (u64, Option<u32>);

/// Gives each needed pose key a slot of `pool` (`pool[slot]` = the key the slot's rows hold). A slot that holds the
/// key keeps it; another key takes a slot no needed key holds, then a new slot up to `cap`. Returns per key
/// `Some((slot, rows to write))`, or `None` when the pool is full.
fn assign(pool: &mut Vec<Option<PoseKey>>, keys: &BTreeSet<PoseKey>, cap: usize) -> BTreeMap<PoseKey, Option<(usize, bool)>> {
    let mut out = BTreeMap::new();
    let mut taken = vec![false; pool.len()];
    for k in keys {
        if let Some(i) = pool.iter().position(|p| *p == Some(*k)) {
            taken[i] = true;
            out.insert(*k, Some((i, false)));
        }
    }
    let rest: Vec<PoseKey> = keys.iter().filter(|k| !out.contains_key(*k)).copied().collect();
    for k in &rest {
        let slot = match taken.iter().position(|t| !t) {
            Some(i) => Some(i),
            None if pool.len() < cap => {
                pool.push(None);
                taken.push(false);
                Some(pool.len() - 1)
            }
            None => None,
        };
        out.insert(
            *k,
            slot.map(|i| {
                taken[i] = true;
                pool[i] = Some(*k);
                (i, true)
            }),
        );
    }
    out
}

struct Live {
    modes: BTreeMap<u64, u8>,
    /// Regular-path preset index -> bound server key.
    bound: BTreeMap<usize, u64>,
    hover: Option<(u64, f64)>,
    /// Mode feeds per key (the seam test: one driver per object).
    fed: BTreeMap<u64, u64>,
}

static LIVE: Mutex<Live> = Mutex::new(Live { modes: BTreeMap::new(), bound: BTreeMap::new(), hover: None, fed: BTreeMap::new() });

fn live<R>(f: impl FnOnce(&mut Live) -> R) -> R {
    let mut g = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut g)
}

/// The host's monotonic clock (seconds since the first call).
pub fn now() -> f64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// The live mode of server object `key` (object_fx forwards every `set_mode`).
pub fn set_mode(key: u64, mode: u8) {
    live(|l| {
        l.modes.insert(key, mode);
        *l.fed.entry(key).or_default() += 1;
    });
}

/// How many mode feeds server object `key` received ([`set_mode`]); a client test checks one driver per object.
pub fn fed(key: u64) -> u64 {
    #[cfg(feature = "map-viewer")]
    if let Some(world) = crate::host_jobs::world_objects() { return world.inputs.mode(key).map_or(0, |row| row.1); }
    live(|l| l.fed.get(&key).copied().unwrap_or(0))
}

/// Server object `key` is gone.
pub fn forget(key: u64) {
    #[cfg(feature = "map-viewer")]
    if let Some(world) = crate::host_jobs::world_objects() { return world.forget(key); }
    live(|l| {
        l.modes.remove(&key);
        l.fed.remove(&key);
    });
}

pub fn door_mode(key: u64) -> Option<u8> {
    #[cfg(feature = "map-viewer")]
    if let Some(world) = crate::host_jobs::world_objects() { return world.inputs.mode(key).map(|row| row.0); }
    live(|l| l.modes.get(&key).copied())
}

/// client HOOK, each frame after `rebind`: the (server key, regular preset index) binding.
pub fn set_bound(bound: &[(u64, usize)]) {
    #[cfg(feature = "map-viewer")]
    if let Some(world) = crate::host_jobs::world_objects() { return world.set_bound(bound); }
    live(|l| l.bound = bound.iter().map(|&(k, p)| (p, k)).collect());
}

/// The server key bound to regular preset `preset`.
pub fn bound_key(preset: usize) -> Option<u64> {
    #[cfg(feature = "map-viewer")]
    if let Some(world) = crate::host_jobs::world_objects() { return world.bound_key(preset); }
    live(|l| l.bound.get(&preset).copied())
}

/// Server object `key` is hovered this frame.
pub fn hover(key: u64) {
    let now = now();
    live(|l| l.hover = Some((key, now)));
}





fn hovered(key: u64, now: f64) -> bool {
    #[cfg(feature = "map-viewer")]
    if let Some(world) = crate::host_jobs::world_objects() { return world.inputs.hovered(key, now, HOVER_HOLD); }
    live(|l| l.hover.is_some_and(|(k, at)| k == key && now - at <= HOVER_HOLD))
}











/// The regular presets bound to the server object hovered now, empty unless [`highlight_flags`] could light
/// anything (highlight on, scalar loaded, a hover within [`HOVER_HOLD`]). One lock round per frame instead of one per preset.
pub fn hovered_presets() -> Vec<usize> {
    if !(highlight_on() && SCALAR.get().is_some_and(|r| r.is_ok())) {
        return Vec::new();
    }
    let now = now();
    #[cfg(feature = "map-viewer")]
    if let Some(world) = crate::host_jobs::world_objects() {
        return world.inputs.hovered_key(now, HOVER_HOLD).map_or_else(Vec::new, |key| world.presets_bound_to(key));
    }
    live(|l| live_hovered_presets(l, now))
}

fn live_hovered_presets(l: &Live, now: f64) -> Vec<usize> {
    l.hover.filter(|&(_, at)| now - at <= HOVER_HOLD).map_or_else(Vec::new, |(key, _)| presets_of(&l.bound, key))
}

pub(crate) fn presets_of(bound: &BTreeMap<usize, u64>, key: u64) -> Vec<usize> {
    bound.iter().filter(|&(_, &k)| k == key).map(|(&preset, _)| preset).collect()
}

/// The highlight flag of each entry's server key (objects without a clip; [`Doors::apply`] gives the flags of
/// the animated ones). All false unless [`highlight_on`] and the scalar loaded.
pub fn highlight_flags(keys: impl Iterator<Item = Option<u64>>) -> Vec<bool> {
    let on = highlight_on() && SCALAR.get().is_some_and(|r| r.is_ok());
    let now = now();
    keys.map(|k| on && k.is_some_and(|k| hovered(k, now))).collect()
}

static ANIMS: Mutex<BTreeMap<String, Option<Arc<ObjectAnim>>>> = Mutex::new(BTreeMap::new());

/// The shared animation of `definition` (loaded once for both hosts; `None`: not animated, switched off or not
/// readable, with one console line).
pub fn anim(definition: &str, def: &Value, read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> Option<Arc<ObjectAnim>> {
    if !enabled() {
        return None;
    }
    let mut cache = ANIMS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(a) = cache.get(definition) {
        return a.clone();
    }
    let a = match ObjectAnim::load(definition, def, read) {
        Ok(Some(a)) => {
            let modes: Vec<String> = a.clips.iter().map(|(m, c)| format!("{m}={} {:.3}s x{}", c.clip, c.anim.duration, c.loop_count)).collect();
            println!("door {definition}: animated ({}); {LABEL}; D2R_DOOR_ANIM=0 = static", modes.join(", "));
            Some(Arc::new(a))
        }
        Ok(None) => None,
        Err(e) => {
            println!("door {definition}: mode clips WITHHELD ({e}); drawn static");
            None
        }
    };
    cache.insert(definition.to_string(), a.clone());
    a
}

/// Round 1319l (snake woman shrine, GPU portals_h3: model not drawn): `object_pose::neutral_pose` fails for the
/// whole object when one part model is not installed (`snake_woman_shrine.json` lists `model/special1.model`; only
/// `torso_lod0.model` is installed, and objects withholds the missing part), so the installed skinned torso got no
/// posed rows and `ModelInstances::load_layers` refused it as a static mesh. The Neutral pose now runs on the
/// definition without the model components whose file (or `_lod0` file) is not installed. Returns that definition and
/// the skipped files. `D2R_POSE_INSTALLED=0`: the whole definition, as before.
pub fn installed_models_on() -> bool {
    std::env::var("D2R_POSE_INSTALLED").map_or(true, |v| v.trim() != "0")
}
pub fn installed_models(def: &Value, read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>) -> (Value, Vec<String>) {
    let mut v = def.clone();
    let mut skipped = Vec::new();
    for e in v["entities"].as_array_mut().into_iter().flatten() {
        let Some(comps) = e["components"].as_array_mut() else { continue };
        comps.retain(|c| {
            let (true, Some(file)) = (c["type"] == "ModelDefinitionComponent", c["filename"].as_str()) else { return true };
            let lod0 = format!("{}_lod0.model", file.trim_end_matches(".model"));
            let ok = read(file).is_ok() || read(&lod0).is_ok();
            if !ok {
                skipped.push(file.to_string());
            }
            ok
        });
    }
    (v, skipped)
}

/// One entry of a host's stage list that may move: its instance id (stable while it is placed), the server key whose
/// mode it shows, the shared animation and the entry's loaded model path.
pub struct Entry<'a> {
    pub instance: u64,
    pub key: Option<u64>,
    pub anim: &'a ObjectAnim,
    pub model: &'a str,
}

struct Inst {
    clock: ModeClock,
    /// (mode, clip time bits while the clip runs) last observed.
    at: Option<PoseKey>,
    /// The key of `pose` (a mode without a clip keeps the last pose and its key).
    pose_key: Option<PoseKey>,
    pose: Option<Arc<Pose>>,
}

/// Per-host clip state ([`Self::apply`] each frame before the stage call).
#[derive(Default)]
pub struct Doors {
    insts: BTreeMap<u64, Inst>,
    /// Base model index -> (the pose key each variant slot holds, the variant's model index).
    variants: BTreeMap<usize, (Vec<Option<PoseKey>>, Vec<usize>)>,
    held: BTreeMap<usize, Vec<(String, Vec<[u32; 16]>)>>,
    scratch: d2r_map::generation::object_pose::SkinScratch,
    said: BTreeSet<String>,
    /// Base model indices whose `write_variant` permanently failed (static mesh mismatch).
    failed_models: BTreeSet<usize>,
}

fn palettes(meshes: &[d2r_map::generation::object_pose::SkinMesh<'_>]) -> Vec<(String, Vec<[u32; 16]>)> {
    meshes
        .iter()
        .map(|m| (m.name.to_owned(), m.skins.iter().map(|s| s.map(f32::to_bits)).collect()))
        .collect()
}

fn same_palettes(held: &[(String, Vec<[u32; 16]>)], meshes: &[d2r_map::generation::object_pose::SkinMesh<'_>]) -> bool {
    held.len() == meshes.len()
        && held.iter().zip(meshes).all(|((n, h), m)| {
            n == m.name && h.len() == m.skins.len() && h.iter().zip(&m.skins).all(|(a, b)| *a == b.map(f32::to_bits))
        })
}

fn write_rows(
    queue: &wgpu::Queue,
    models: &mut ModelInstances,
    index: usize,
    anim: &ObjectAnim,
    model: &str,
    pose: &Pose,
    held: &mut BTreeMap<usize, Vec<(String, Vec<[u32; 16]>)>>,
    scratch: &mut d2r_map::generation::object_pose::SkinScratch,
) -> Result<Vec<String>, String> {
    let Some(meshes) = anim.skin_meshes(model, pose)? else {
        held.remove(&index);
        let r = anim.rows(model, pose)?;
        let rows: Vec<(&str, &[u8])> = r.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
        return models.write_variant_drawn(queue, index, &rows, true).map_err(|x| x.to_string());
    };
    let mut drawn = Vec::with_capacity(meshes.len());
    let mut absent = Vec::new();
    for m in meshes {
        let has_standard = models.drawable_meshes(index).iter().any(|x| x.name == m.name);
        if has_standard {
            drawn.push(m);
        } else {
            absent.push(m.name.to_owned());
        }
    }
    if held.get(&index).is_some_and(|h| same_palettes(h, &drawn)) {
        return Ok(absent);
    }
    if models.pose_on_gpu(index, &drawn) {
        held.insert(index, palettes(&drawn));
        return Ok(absent);
    }
    held.remove(&index);
    let posed = crate::map_actor::gpu_pose::pose_rows(&drawn, scratch).map_err(|e| format!("{model} {e}"))?;
    let rows: Vec<(&str, &[u8])> = drawn.iter().zip(&posed).map(|(m, b)| (m.name, b.as_slice())).collect();
    let written = models.write_variant_drawn(queue, index, &rows, true).map_err(|x| x.to_string());
    scratch.recycle(posed);
    let skipped = written?;
    held.insert(index, palettes(&drawn));
    absent.extend(skipped);
    Ok(absent)
}

fn say(said: &mut BTreeSet<String>, line: String) -> Option<String> {
    said.insert(line.clone()).then_some(line)
}

impl Doors {
    /// ancients-fx 1211: instance `instance`'s mode clock (mode, seconds since that mode started at `now`) and its last
    /// pose (None before the first [`Self::apply`] of the instance or without a clip pose yet).
    pub fn clock(&self, instance: u64, now: f64) -> Option<(u64, f32, Option<Arc<Pose>>)> {
        let i = self.insts.get(&instance)?;
        Some((i.clock.mode, i.clock.elapsed(now), i.pose.clone()))
    }

    /// Poses this frame's moving entries before the stage call: `worlds[j]` (model index, part world) gets the
    /// instance matrix of a matrix model, or the model index of the pose variant that holds its rows. Returns the
    /// highlight flag of every entry (for [`with_highlight`]) and new console lines.
    pub fn apply(&mut self, queue: &wgpu::Queue, models: &mut ModelInstances, worlds: &mut [(usize, [f32; 16])], entries: &[Option<Entry<'_>>], now: f64) -> (Vec<bool>, Vec<String>) {
        self.apply_culled(queue, models, worlds, entries, now, true)
    }

    /// [`Self::apply`] with optional `retain_insts` (false when called on an XZ-culled visible
    /// subset of fixed preset instances so off-screen clocks stay warm across view changes).
    pub fn apply_culled(
        &mut self,
        queue: &wgpu::Queue,
        models: &mut ModelInstances,
        worlds: &mut [(usize, [f32; 16])],
        entries: &[Option<Entry<'_>>],
        now: f64,
        retain_insts: bool,
    ) -> (Vec<bool>, Vec<String>) {
        let fast = door_anim_fast_on();
        let Self { insts, variants, held, scratch, said, failed_models } = self;
        let mut lines = vec![];
        let mut flags = vec![false; worlds.len()];
        let highlight = highlight_on() && SCALAR.get().is_some_and(|r| r.is_ok());
        let mut seen = BTreeSet::new();
        // Deduplicate per-frame skeleton evaluation across instances sharing (anim ptr, mode, clip_t_bits).
        let mut frame_poses: BTreeMap<(usize, u64, Option<u32>), Option<Arc<Pose>>> = BTreeMap::new();
        // Rows entries: (entry index, base model index, pose key, instance).
        let mut rows_entries: Vec<(usize, usize, PoseKey, u64)> = vec![];
        for (j, e) in entries.iter().enumerate() {
            let (Some(e), Some(w)) = (e, worlds.get_mut(j)) else { continue };
            if highlight {
                flags[j] = e.key.is_some_and(|k| hovered(k, now));
            }
            let needs_rows = e.anim.needs_rows(e.model);
            let base_opt = if needs_rows { models.index(e.model) } else { None };
            if fast && base_opt.is_some_and(|b| failed_models.contains(&b)) {
                seen.insert(e.instance);
                continue;
            }
            let mode = u64::from(e.key.and_then(door_mode).unwrap_or(0));
            if seen.insert(e.instance) {
                let inst = insts.entry(e.instance).or_insert_with(|| Inst { clock: ModeClock::observe(None, mode, now), at: None, pose_key: None, pose: None });
                inst.clock = ModeClock::observe(Some(inst.clock), mode, now);
                let since = inst.clock.elapsed(now);
                let t = e.anim.clip_time(mode, since).map(|(_, t)| t);
                let at = (mode, e.anim.running(mode, since).then(|| t.unwrap_or(0.).to_bits()));
                if inst.at != Some(at) {
                    inst.at = Some(at);
                    let dedup_key = (e.anim as *const ObjectAnim as usize, mode, at.1);
                    if fast && let Some(cached) = frame_poses.get(&dedup_key) {
                        if let Some(p) = cached {
                            inst.pose = Some(Arc::clone(p));
                            inst.pose_key = Some(at);
                        }
                    } else {
                        match e.anim.pose(mode, since) {
                            Ok(Some(p)) => {
                                let p = Arc::new(p);
                                if fast {
                                    frame_poses.insert(dedup_key, Some(Arc::clone(&p)));
                                }
                                inst.pose = Some(p);
                                inst.pose_key = Some(at);
                            }
                            // No clip for the mode: the last pose holds.
                            Ok(None) => {
                                if fast {
                                    frame_poses.insert(dedup_key, None);
                                }
                            }
                            Err(err) => lines.extend(say(said, format!("door {} mode {mode}: pose WITHHELD ({err}); last pose held", e.anim.definition))),
                        }
                    }
                }
            }
            let inst = &insts[&e.instance];
            let (Some(pose), Some(key)) = (inst.pose.as_ref(), inst.pose_key) else { continue };
            if !needs_rows {
                if let Some(m) = e.anim.rigid_matrix(e.model, pose) {
                    w.1 = d2r_animation::multiply(&m, &w.1);
                }
                continue;
            }
            match base_opt {
                Some(base) => rows_entries.push((j, base, key, e.instance)),
                None => lines.extend(say(said, format!("door {}: posed rows WITHHELD (model not loaded)", e.model))),
            }
        }
        // Pose variants per base model: one per distinct pose drawn this frame.
        let mut by_base: BTreeMap<usize, BTreeMap<PoseKey, (usize, u64)>> = BTreeMap::new();
        for &(j, base, key, instance) in &rows_entries {
            by_base.entry(base).or_default().entry(key).or_insert((j, instance));
        }
        let mut slot_of: BTreeMap<(usize, PoseKey), usize> = BTreeMap::new();
        for (base, keys) in &by_base {
            if fast && failed_models.contains(base) {
                continue;
            }
            let (pool, indices) = variants.entry(*base).or_default();
            let wanted: BTreeSet<PoseKey> = keys.keys().copied().collect();
            for (key, got) in assign(pool, &wanted, VARIANTS) {
                let Some((slot, write)) = got else {
                    lines.extend(say(said, format!("door model {base}: posed rows WITHHELD (more than {VARIANTS} distinct poses at once; load rows kept)")));
                    continue;
                };
                while indices.len() <= slot {
                    match models.add_variant(*base) {
                        Ok(i) => indices.push(i),
                        Err(err) => {
                            lines.extend(say(said, format!("door model {base}: pose variant WITHHELD ({err})")));
                            break;
                        }
                    }
                }
                let Some(&index) = indices.get(slot) else {
                    pool[slot] = None;
                    continue;
                };
                if write {
                    let (j, instance) = keys[&key];
                    let (Some(e), Some(inst)) = (entries[j].as_ref(), insts.get(&instance)) else { continue };
                    let Some(pose) = inst.pose.as_ref() else { continue };
                    let written = if fast && skip_withheld_meshes_on() {
                        write_rows(queue, models, index, e.anim, e.model, pose, held, scratch)
                    } else {
                        held.remove(&index);
                        let rows_res = if fast { e.anim.rows_fast(e.model, pose) } else { e.anim.rows(e.model, pose) };
                        rows_res.and_then(|r| {
                            let rows: Vec<(&str, &[u8])> = r.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
                            models.write_variant_drawn(queue, index, &rows, skip_withheld_meshes_on()).map_err(|x| x.to_string())
                        })
                    };
                    if let Ok(skipped) = &written
                        && !skipped.is_empty()
                    {
                        lines.extend(say(said, format!("door {}: posed without the withheld meshes {skipped:?} (they draw nothing; D2R_DOOR_SKIP_WITHHELD=0 off)", e.model)));
                    }
                    if let Err(err) = written {
                        lines.extend(say(said, format!("door {}: posed rows WITHHELD ({err})", e.model)));
                        pool[slot] = None;
                        if fast {
                            failed_models.insert(*base);
                        }
                        continue;
                    }
                }
                slot_of.insert((*base, key), index);
            }
        }
        for (j, base, key, _) in rows_entries {
            if let (Some(&index), Some(w)) = (slot_of.get(&(base, key)), worlds.get_mut(j)) {
                w.0 = index;
            }
        }
        if retain_insts || !fast {
            insts.retain(|k, _| seen.contains(k));
        }
        (flags, lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variant_keeps_rows_only_for_identical_palettes() {
        let mesh = |name: &'static str, x: f32| d2r_map::generation::object_pose::SkinMesh {
            name,
            verts: &[],
            weights: &[],
            skins: vec![[1.; 16], [x; 16]],
            source: None,
        };
        let kept = palettes(&[mesh("a", 0.), mesh("b", 2.)]);
        assert!(same_palettes(&kept, &[mesh("a", 0.), mesh("b", 2.)]));
        assert!(!same_palettes(&kept, &[mesh("a", -0.), mesh("b", 2.)]));
        assert!(!same_palettes(&kept, &[mesh("a", 0.)]));
    }

    /// CPU (installed game): the Neutral pose of the round 1319h host shrines on the installed part models.
    #[test]
    #[ignore]
    fn installed_shrine_pose() {
        let gf = d2r_assets::gamefiles::require();
        let mut read = |p: &str| gf.read(p).map(|b| b.to_vec()).map_err(|e| e.to_string());
        for name in ["snake_woman_shrine", "shrine_magic_sewer_2", "holy_shrine_act_1"] {
            let path = format!("data/hd/objects/shrines_other/{name}.json");
            let bytes = read(&path).unwrap();
            let def: Value = serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).unwrap();
            let before = d2r_map::generation::object_pose::neutral_pose(&def, &mut read);
            let (v, skipped) = installed_models(&def, &mut read);
            let after = d2r_map::generation::object_pose::neutral_pose(&v, &mut read);
            let count = |r: &Result<Vec<d2r_map::generation::object_pose::ObjectPose>, String>| match r {
                Ok(p) => format!("{} posed models, {} meshes", p.len(), p.iter().map(|x| x.meshes.len()).sum::<usize>()),
                Err(e) => format!("Err({e})"),
            };
            println!("pose_l {name}: skipped {skipped:?}; whole definition: {}; installed models: {}", count(&before), count(&after));
            if name == "snake_woman_shrine" {
                assert!(after.as_ref().is_ok_and(|p| p.iter().any(|x| !x.meshes.is_empty())), "{name}: {}", count(&after));
            }
        }
    }

    #[test]
    fn hover_lights_only_the_presets_bound_to_the_live_hovered_key() {
        let mut live = Live { modes: BTreeMap::new(), bound: [(3, 7), (5, 9), (8, 7)].into_iter().collect(), hover: None, fed: BTreeMap::new() };
        assert!(live_hovered_presets(&live, 1.0).is_empty(), "no hover lights nothing");
        live.hover = Some((7, 1.0));
        assert_eq!(live_hovered_presets(&live, 1.0 + HOVER_HOLD), vec![3, 8]);
        live.hover = Some((9, 1.0));
        assert_eq!(live_hovered_presets(&live, 1.1), vec![5]);
        assert!(live_hovered_presets(&live, 1.0 + HOVER_HOLD + 0.01).is_empty(), "an expired hover lights nothing");
        live.hover = Some((1, 1.0));
        assert!(live_hovered_presets(&live, 1.0).is_empty(), "an unbound key lights nothing");
    }

    #[test]
    fn door_pose_variants_are_shared_by_pose() {
        let (neutral, opened, running) = ((0u64, None), (2u64, None), (1u64, Some(0.25f32.to_bits())));
        let mut pool = vec![];
        // A level of closed chests and one opened: two variants, both written.
        let a = assign(&mut pool, &[neutral, opened].into_iter().collect(), 3);
        assert_eq!(pool.len(), 2);
        assert!(a.values().all(|s| s.is_some_and(|(_, w)| w)));
        let slot_n = a[&neutral].unwrap().0;
        // Next frame: the same poses keep their slots without a write; a chest starts opening: a third slot.
        let b = assign(&mut pool, &[neutral, opened, running].into_iter().collect(), 3);
        assert_eq!(b[&neutral], Some((slot_n, false)));
        assert_eq!(b[&opened].map(|s| s.1), Some(false));
        assert_eq!(b[&running].map(|s| s.1), Some(true));
        // Later clip time, the opened chest gone from view: a free slot is reused, no new slot.
        let later = (1u64, Some(0.5f32.to_bits()));
        let c = assign(&mut pool, &[neutral, later].into_iter().collect(), 3);
        assert_eq!(pool.len(), 3);
        assert_eq!(c[&neutral], Some((slot_n, false)));
        assert_eq!(c[&later].map(|s| s.1), Some(true));
        // Full pool: a fourth distinct pose at once is refused (load rows kept).
        let d = assign(&mut pool, &[neutral, opened, running, later].into_iter().collect(), 3);
        assert_eq!(d.values().filter(|s| s.is_none()).count(), 1);
    }

    #[test]
    fn door_live_feeds_and_highlight_bank() {
        set_mode(0x7001, 2);
        assert_eq!(door_mode(0x7001), Some(2));
        forget(0x7001);
        assert_eq!(door_mode(0x7001), None);
        set_bound(&[(0x7002, 5)]);
        assert_eq!(bound_key(5), Some(0x7002));
        set_bound(&[]);
        assert_eq!(bound_key(5), None);
        let v: Value = serde_json::json!({"a": {"highlightBrightnessAdjustmentCharacters": 0.5, "highlightBrightnessAdjustment": -0.3}});
        assert_eq!(highlight_scalar_in(&v), Some(-0.3));
        let mut b = vec![0u8; 17 * 1536];
        highlight_bank(&mut b, -0.3);
        let cb = &b[16 * 1536..];
        assert_eq!(f32::from_le_bytes(cb[304..308].try_into().unwrap()), -0.3);
        assert_eq!(u32::from_le_bytes(cb[316..320].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(cb[320..324].try_into().unwrap()), 8);
        // Highlight flags apply only inside the stage call.
        assert!(with_highlight(vec![false, true], || highlighted(0).is_none()));
        assert!(highlighted(1).is_none());
    }
}
