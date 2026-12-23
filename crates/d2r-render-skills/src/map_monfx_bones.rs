//! monfx: bone worlds of drawn monster units for their clip effects.
//!
//! The monster stage (map_cows, monster's file, one hook) writes, for every staged unit of a kind with clip
//! effect bones, the world matrix of each wanted bone of the drawn pose (row-vector `bone model world x unit world`,
//! the same product as the torch sockets). The clip effects (`map_particles::castapi::monfx`) read them:
//! a `SpawnVFX` with `attachToEntity` true follows the bone, false keeps the bone world of its spawn frame.
//!
//! The bone names per monstats kind are registered by the effect side at cast start ([`set_wanted`]);
//! nothing is written for a kind without bones. Poses leave with their unit ([`retain`]).
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// monstats kind -> wanted bone names.
static WANTED: Mutex<BTreeMap<String, Vec<String>>> = Mutex::new(BTreeMap::new());
/// (monstats kind) -> resolved (bone name, skeleton index) (resolved on the first staged unit of the kind).
static RESOLVED: Mutex<BTreeMap<String, Arc<[(String, usize)]>>> = Mutex::new(BTreeMap::new());
/// (unit, bone) -> (world, stage frame).
static POSES: Mutex<BTreeMap<(u64, String), ([f32; 16], u64)>> = Mutex::new(BTreeMap::new());
/// (unit, bone) -> pose model matrix of the same drawn frame (orientation bones of the clip effects).
static MODELS: Mutex<BTreeMap<(u64, String), [f32; 16]>> = Mutex::new(BTreeMap::new());
/// unit -> unit world of its last drawn frame.
static UNITS: Mutex<BTreeMap<u64, [f32; 16]>> = Mutex::new(BTreeMap::new());
static FRAME: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Registers the clip effect bones of `monstats` (replaces earlier names).
pub fn set_wanted(monstats: &str, bones: Vec<String>) {
    if let Ok(mut m) = WANTED.lock() {
        m.insert(monstats.to_string(), bones);
    }
    if let Ok(mut m) = RESOLVED.lock() {
        m.remove(monstats);
    }
}

pub fn add_wanted_bones(monstats: &str, bones: &[String]) { let added = WANTED.lock().map(|mut m| { let v = m.entry(monstats.to_string()).or_default(); let n = v.len(); for b in bones { if !v.contains(b) { v.push(b.clone()); } } v.len() != n }).unwrap_or(false); if added { if let Ok(mut r) = RESOLVED.lock() { r.remove(monstats); } } } // Adds the kind's foot bones to its clip effect bones (idempotent)
/// druid: adds one bone to `monstats` (kept with the clip effect bones; no change when present). The Druid spirit
/// body effect follows bone `cog` of the drawn spirit.
pub fn add_wanted_bone(monstats: &str, bone: &str) {
    add_wanted_bones(monstats, &[bone.to_string()]);
}

/// True when `monstats` has clip effect bones (the stage then keeps the pose worlds of its units).
pub fn wants(monstats: &str) -> bool {
    WANTED.lock().map(|m| m.get(monstats).is_some_and(|v| !v.is_empty())).unwrap_or(false)
}

/// Stage hook: the wanted bone worlds of unit `id` of `monstats` (pose model worlds `pose`, unit world `unit_world`;
/// `index` resolves a bone name in the kind's skeleton). A bone missing from the skeleton is skipped.
pub fn put(id: u64, monstats: &str, index: &dyn Fn(&str) -> Option<usize>, pose: &[[f32; 16]], unit_world: &[f32; 16]) {
    let resolved = {
        let Ok(mut r) = RESOLVED.lock() else { return };
        match r.get(monstats) {
            Some(v) => v.clone(),
            None => {
                let names = WANTED.lock().ok().and_then(|m| m.get(monstats).cloned()).unwrap_or_default();
                let v: Arc<[(String, usize)]> = names.into_iter().filter_map(|n| index(&n).map(|i| (n, i))).collect();
                r.insert(monstats.to_string(), v.clone());
                v
            }
        }
    };
    if wants(monstats)
        && let Ok(mut u) = UNITS.lock()
    {
        u.insert(id, *unit_world);
    }
    if resolved.is_empty() {
        return;
    }
    let frame = FRAME.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if let (Ok(mut m), Ok(mut models)) = (POSES.lock(), MODELS.lock()) {
        for (name, i) in resolved.iter() {
            if let Some(b) = pose.get(*i) {
                m.insert((id, name.clone()), (d2r_animation::multiply(b, unit_world), frame));
                models.insert((id, name.clone()), *b);
            }
        }
    }
}

/// The last drawn world of `bone` of unit `id`.
pub fn bone_world(id: u64, bone: &str) -> Option<[f32; 16]> {
    POSES.lock().ok()?.get(&(id, bone.to_string())).map(|p| p.0)
}

/// The pose model matrix of `bone` of unit `id` (same frame as [`bone_world`]).
pub fn bone_model(id: u64, bone: &str) -> Option<[f32; 16]> {
    MODELS.lock().ok()?.get(&(id, bone.to_string())).copied()
}

/// The unit world of the last drawn frame of unit `id`.
pub fn unit_world(id: u64) -> Option<[f32; 16]> {
    UNITS.lock().ok()?.get(&id).copied()
}

/// Drops the poses of units `keep` rejects.
pub fn retain(keep: &dyn Fn(u64) -> bool) {
    if let Ok(mut m) = POSES.lock() {
        m.retain(|(u, _), _| keep(*u));
    }
    if let Ok(mut m) = MODELS.lock() {
        m.retain(|(u, _), _| keep(*u));
    }
    if let Ok(mut m) = UNITS.lock() {
        m.retain(|u, _| keep(*u));
    }
}

/// ancients-fx 1211: renderer id flag of a server object posted as a clip unit (object supplier keys stay below
/// 2^61 here; a larger key is not posted). Below the external (62) and friendly (63) bits.
pub const OBJECT_BIT: u64 = 1 << 61;
/// Seconds an object clip unit stays listed after its last post (HOST POLICY: the object stage posts every frame).
pub const OBJECT_HOLD_S: f64 = 0.3;

/// object definition (lower case) -> clip kind key (registered by the effect side with the clip plans).
static OBJECT_KINDS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());
/// renderer id -> (clip unit, post time).
static OBJECT_CLIPS: Mutex<BTreeMap<u64, (crate::map_units::UnitClip, f64)>> = Mutex::new(BTreeMap::new());

/// ancients-fx 1211: object definition `definition` plays the clip effects of kind `kind` (monfx object kinds).
pub fn set_object_kind(definition: &str, kind: &str) {
    if let Ok(mut m) = OBJECT_KINDS.lock() {
        m.insert(definition.replace('\\', "/").to_ascii_lowercase(), kind.to_string());
    }
}

/// The clip kind of object definition `definition` (None: the definition plays no clip effects).
pub fn object_kind(definition: &str) -> Option<String> {
    OBJECT_KINDS.lock().ok()?.get(&definition.replace('\\', "/").to_ascii_lowercase()).cloned()
}

/// The renderer id of server object `key` as a clip unit.
pub fn object_unit(key: u64) -> Option<u64> {
    (key < OBJECT_BIT).then_some(key | OBJECT_BIT)
}

/// Event clock of an object mode timeline: `since` seconds after the mode started, `loop_count` from the state machine
/// (0 loops, n plays n times and holds at the end: the clip clock HYPOTHESIS of object_anim, without its
/// still-pose rule, which holds the pose, not the timeline).
pub fn object_clip_t(since: f32, dur: f32, loop_count: u64) -> f32 {
    let (s, d) = (since.max(0.0), dur.max(0.0));
    if d <= 1e-6 {
        return 0.0;
    }
    if loop_count == 0 {
        return s % d;
    }
    if s >= d * loop_count as f32 { d } else { s % d }
}

/// ancients-fx 1211, object stage hook: server object `key` of clip kind `kind` shows timeline `clip` (`t` seconds
/// in, `dur` long) with bone model worlds `pose` (`index` resolves a bone name) on part world `torso_world` (the
/// part that carries the skeleton). Posts the wanted bone worlds ([`put`]) and lists the unit for
/// [`object_clips`] until [`OBJECT_HOLD_S`] after `now`.
#[allow(clippy::too_many_arguments)]
pub fn post_object(key: u64, kind: &str, clip: &str, t: f32, dur: f32, looped: bool, pose: &[[f32; 16]], index: &dyn Fn(&str) -> Option<usize>, torso_world: &[f32; 16], now: f64) {
    let Some(id) = object_unit(key) else { return };
    if wants(kind) {
        put(id, kind, index, pose, torso_world);
    }
    put_entity(id, torso_world);
    let unit = crate::map_units::UnitClip {
        id,
        monstats: kind.to_string(),
        hd_dir: String::new(),
        clip: clip.to_string(),
        t,
        dur,
        looped,
        world: [torso_world[12], torso_world[13], torso_world[14]],
    };
    if let Ok(mut m) = OBJECT_CLIPS.lock() {
        m.insert(id, (unit, now));
    }
}

/// ancients-fx 1211: the bone name an object timeline event without `boneName` takes: the entity itself (its part world).
pub const ENTITY_BONE: &str = "__entity";

/// The entity "bone" ([`ENTITY_BONE`]) and the unit world of object unit `id`: its part world.
fn put_entity(id: u64, world: &[f32; 16]) {
    const ID: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
    let frame = FRAME.load(std::sync::atomic::Ordering::Relaxed);
    if let (Ok(mut m), Ok(mut models)) = (POSES.lock(), MODELS.lock()) {
        m.insert((id, ENTITY_BONE.to_string()), (*world, frame));
        models.insert((id, ENTITY_BONE.to_string()), ID);
    }
    if let Ok(mut u) = UNITS.lock() {
        u.insert(id, *world);
    }
}

/// The object clip units posted within [`OBJECT_HOLD_S`] of `now` (older ones are dropped).
pub fn object_clips(now: f64) -> Vec<crate::map_units::UnitClip> {
    let Ok(mut m) = OBJECT_CLIPS.lock() else { return Vec::new() };
    m.retain(|_, (_, at)| now - *at <= OBJECT_HOLD_S);
    m.values().map(|(u, _)| u.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn translate(x: f32, y: f32, z: f32) -> [f32; 16] {
        [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, y, z, 1.0]
    }

    /// Wanted bones resolve once per kind; the world is bone x unit world (row vectors); unknown bones are skipped.
    #[test]
    fn bone_worlds_of_wanted_bones() {
        set_wanted("monfx-test-kind", vec!["hand".into(), "nope".into()]);
        assert!(wants("monfx-test-kind") && !wants("monfx-other-kind"));
        let pose = vec![translate(0.0, 0.0, 0.0), translate(1.0, 2.0, 3.0)];
        let index = |n: &str| (n == "hand").then_some(1);
        put(42_0001, "monfx-test-kind", &index, &pose, &translate(10.0, 0.0, 20.0));
        let w = bone_world(42_0001, "hand").expect("hand");
        assert_eq!([w[12], w[13], w[14]], [11.0, 2.0, 23.0]);
        assert_eq!(bone_model(42_0001, "hand"), Some(translate(1.0, 2.0, 3.0)));
        assert_eq!(unit_world(42_0001), Some(translate(10.0, 0.0, 20.0)));
        assert!(bone_world(42_0001, "nope").is_none());
        retain(&|u| u != 42_0001);
        assert!(bone_world(42_0001, "hand").is_none());
        assert!(bone_model(42_0001, "hand").is_none() && unit_world(42_0001).is_none());
    }
}
