//! The bound, scratch-buffer pose paths against the allocating ones they replaced (bitwise), on synthetic clips.
use super::*;
use d2r_animation::{Animation, Curve, Track};
use d2r_assets::skeleton::{Bone, Skeleton, Transform};
use std::sync::Arc;

struct Lcg(u32);
impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }
}

const BONES: [&str; 7] = ["root", "pelvis", "spine", "head", "arm_l", "arm_r", "tail"];
const PARENTS: [i32; 7] = [-1, 0, 1, 2, 2, 2, 0];

fn skeleton() -> Skeleton {
    let mut rng = Lcg(5);
    let bones = BONES
        .iter()
        .zip(PARENTS)
        .map(|(name, parent)| {
            let mut inverse = d2r_animation::identity();
            inverse[12..15].copy_from_slice(&[-rng.next(), -rng.next(), -rng.next()]);
            Bone {
                name: (*name).into(),
                parent,
                local: Transform { flags: 0, translation: [rng.next(), rng.next(), rng.next()], rotation: [0., 0., 0., 1.], scale: [1., 0., 0., 0., 1., 0., 0., 0., 1.] },
                inverse,
            }
        })
        .collect();
    Skeleton { name: "synthetic".into(), bones }
}

fn curve(rng: &mut Lcg, dimension: usize, keys: usize) -> Curve {
    let controls = (0..keys)
        .map(|_| {
            (0..dimension)
                .map(|j| match dimension {
                    4 => if j == 3 { 2. + rng.next() } else { rng.next() - 0.5 },
                    9 => if j % 4 == 0 { 1. + rng.next() * 0.1 } else { rng.next() * 0.1 },
                    _ => rng.next() * 2. - 1.,
                })
                .collect()
        })
        .collect();
    Curve { format: 0, degree: 2, dimension, identity: false, times: (0..keys).map(|k| k as f32 * 0.1).collect(), controls }
}

fn clip(seed: u32, duration: f32, bones: &[&str]) -> (String, Animation) {
    let mut rng = Lcg(seed);
    let tracks = bones
        .iter()
        .map(|name| Track { name: (*name).into(), position: curve(&mut rng, 3, 8), orientation: curve(&mut rng, 4, 8), scale: curve(&mut rng, 9, 8) })
        .collect();
    (format!("clip{seed}"), Animation { name: format!("clip{seed}"), duration, time_step: 0.1, tracks })
}

fn clips() -> Vec<(String, Animation)> {
    vec![
        clip(1, 0.7, &BONES),
        clip(2, 0.5, &["root", "head", "arm_l", "unmatched"]),
        clip(3, 0.9, &["pelvis", "tail", "arm_r"]),
        clip(4, 0.4, &[]),
    ]
}

fn bindings() -> ClipBindings {
    ClipBindings::new(Arc::new(skeleton()), Arc::new(clips()))
}

/// The crossfade pose before the bound sampler: two allocating samples, a blend per bone, `build_pose`.
fn reference_crossfade(b: &ClipBindings, key: &PoseKey) -> Result<d2r_animation::Pose> {
    fn sample(skeleton: &Skeleton, animation: &Animation, time: f32) -> Result<Vec<Transform>> {
        need(time.is_finite() && time >= 0. && time <= animation.duration, "pose time inside the original clip")?;
        let tracks: std::collections::BTreeMap<&str, &Track> = animation.tracks.iter().map(|t| (t.name.as_str(), t)).collect();
        skeleton
            .bones
            .iter()
            .map(|bone| {
                let mut l = bone.local.clone();
                if let Some(t) = tracks.get(bone.name.as_str()) {
                    l.translation.copy_from_slice(&d2r_animation::sample_original(&t.position, time)?);
                    l.rotation.copy_from_slice(&d2r_animation::sample_original(&t.orientation, time)?);
                    l.scale.copy_from_slice(&d2r_animation::sample_original(&t.scale, time)?);
                }
                Ok(l)
            })
            .collect()
    }
    let (fc, ft, w_out) = key.from.as_ref().unwrap();
    let a = sample(&b.skeleton, find_clip(&b.clips, fc)?, *ft)?;
    let c = sample(&b.skeleton, find_clip(&b.clips, &key.clip)?, key.t)?;
    let local = a.iter().zip(&c).map(|(x, y)| d2r_animation::compose(&blend_transform(x, y, 1. - w_out))).collect::<std::result::Result<Vec<_>, _>>()?;
    let parents: Vec<i32> = b.skeleton.bones.iter().map(|bone| bone.parent).collect();
    let inverse: Vec<d2r_animation::Matrix> = b.skeleton.bones.iter().map(|bone| bone.inverse).collect();
    Ok(d2r_animation::build_pose(&parents, &inverse, &local)?)
}

fn same_matrices(a: &[d2r_animation::Matrix], b: &[d2r_animation::Matrix]) -> bool {
    a.len() == b.len() && a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| x.to_bits() == y.to_bits())
}

fn same_pose(a: &d2r_animation::Pose, b: &d2r_animation::Pose) -> bool {
    same_matrices(&a.local, &b.local) && same_matrices(&a.world, &b.world) && same_matrices(&a.skin, &b.skin)
}

fn fade_key(from: &str, from_t: f32, to: &str, t: f32, w_out: f32) -> PoseKey {
    PoseKey { clip: to.into(), t, from: Some((from.into(), from_t, w_out)), run_cast_layer: None, equipment_layer: None, xr: None }
}

/// A sweep of crossfades over every clip pair, including a clip crossfaded into itself and the weight extremes.
fn keys() -> Vec<PoseKey> {
    let names = ["clip1", "clip2", "clip3", "clip4"];
    let mut keys = Vec::new();
    for (i, from) in names.iter().enumerate() {
        for (j, to) in names.iter().enumerate() {
            let k = (i * 4 + j) as f32;
            keys.push(fade_key(from, 0.05 + 0.02 * k % 0.4, to, 0.01 * (k + 1.) % 0.4, [0.02, 0.25, 0.5, 0.75, 1.][(i + j) % 5]));
        }
    }
    keys
}

#[test]
fn bound_plain_pose_matches_pose_original() {
    let b = bindings();
    for (name, animation) in b.clips.iter() {
        for k in 0..=12 {
            let t = animation.duration * k as f32 / 12.;
            let want = d2r_animation::pose_original(&b.skeleton, animation, t).unwrap();
            assert!(same_pose(&pose_parts(&b, name, t).unwrap(), &want), "{name} t {t}");
            assert!(same_pose(&pose_key_parts(&b, &PoseKey::plain(name, t)).unwrap(), &want), "{name} key t {t}");
        }
    }
    assert!(pose_parts(&b, "clip1", 5.).is_err() && pose_parts(&b, "missing", 0.).is_err());
}

#[test]
fn crossfade_pose_matches_the_allocating_blend_bitwise() {
    let b = bindings();
    for key in keys() {
        let want = reference_crossfade(&b, &key).unwrap();
        assert!(same_pose(&pose_key_parts(&b, &key).unwrap(), &want), "{key:?}");
        // The scratch buffers of the thread carry nothing from the key before.
        assert!(same_pose(&pose_key_parts(&b, &key).unwrap(), &want), "repeat {key:?}");
    }
    assert!(pose_key_parts(&b, &fade_key("clip1", 5., "clip2", 0.1, 0.5)).is_err(), "outgoing time outside its clip");
    assert!(pose_key_parts(&b, &fade_key("clip1", 0.1, "clip2", 5., 0.5)).is_err(), "incoming time outside its clip");
    assert!(pose_key_parts(&b, &fade_key("nope", 0.1, "clip2", 0.1, 0.5)).is_err());
}

#[test]
fn crossfades_posed_on_many_threads_equal_the_serial_poses() {
    let b = Arc::new(bindings());
    let keys = Arc::new(keys());
    let serial: Vec<_> = keys.iter().map(|k| reference_crossfade(&b, k).unwrap()).collect();
    let serial = Arc::new(serial);
    let handles: Vec<_> = (0..8)
        .map(|w| {
            let (b, keys, serial) = (b.clone(), keys.clone(), serial.clone());
            std::thread::spawn(move || {
                // Each worker takes its own interleaved share, repeatedly, mixing plain and crossfade poses.
                for round in 0..20 {
                    for (i, key) in keys.iter().enumerate().skip(w).step_by(8) {
                        assert!(same_pose(&pose_key_parts(&b, key).unwrap(), &serial[i]), "worker {w} round {round} key {i}");
                        let plain = pose_parts(&b, &key.clip, key.t).unwrap();
                        assert!(same_pose(&plain, &d2r_animation::pose_original(&b.skeleton, b.clip(&key.clip).unwrap().0, key.t).unwrap()));
                    }
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
}

#[test]
fn pose_key_identity_is_bitwise() {
    let a = fade_key("clip1", 0.1, "clip2", 0.2, 0.5);
    assert!(a.same_pose(&a.clone()));
    for other in [
        fade_key("clip3", 0.1, "clip2", 0.2, 0.5),
        fade_key("clip1", 0.1000001, "clip2", 0.2, 0.5),
        fade_key("clip1", 0.1, "clip4", 0.2, 0.5),
        fade_key("clip1", 0.1, "clip2", 0.2000001, 0.5),
        fade_key("clip1", 0.1, "clip2", 0.2, 0.5000001),
        PoseKey::plain("clip2", 0.2),
    ] {
        assert!(!a.same_pose(&other) && !other.same_pose(&a), "{other:?}");
    }
    assert!(!PoseKey::plain("clip2", 0.0).same_pose(&PoseKey::plain("clip2", -0.0)), "bitwise, as the skin key");
}

#[test]
fn binding_cache_follows_the_skeleton_and_clip_list_allocations() {
    let (skeleton, list) = (Arc::new(skeleton()), Arc::new(clips()));
    let cache = BindingCache::default();
    let first = cache.get(&skeleton, &list);
    assert!(Arc::ptr_eq(&first, &cache.get(&skeleton, &list)), "built once");
    assert!(Arc::ptr_eq(&first, &cache.clone().get(&skeleton, &list)), "a clone shares it");
    // A grown clip list (add_clips / with_clips) is another allocation: the tables are rebuilt for it.
    let mut longer = (*list).clone();
    longer.push(clip(9, 0.3, &["root"]));
    let longer = Arc::new(longer);
    let second = cache.get(&skeleton, &longer);
    assert!(!Arc::ptr_eq(&first, &second) && second.bound.len() == 5);
    assert!(pose_parts(&second, "clip9", 0.1).is_ok() && pose_parts(&first, "clip9", 0.1).is_err());
    assert!(Arc::ptr_eq(&second, &cache.get(&skeleton, &longer)));
    // The old list asks again: its tables are rebuilt, not the longer ones served.
    let again = cache.get(&skeleton, &list);
    assert!(again.bound.len() == 4 && Arc::ptr_eq(&again.clips, &list));
}
