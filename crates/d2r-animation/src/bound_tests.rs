//! The bound sampler against the allocating reference it replaced (bitwise).
use super::*;

fn reference_sample_transforms(s: &Skeleton, a: &Animation, time: f32) -> Result<Vec<Transform>> {
    need(
        time.is_finite() && time >= 0. && time <= a.duration,
        "pose time inside the original clip",
    )?;
    let tracks: BTreeMap<&str, &Track> = a.tracks.iter().map(|t| (t.name.as_str(), t)).collect();
    s.bones
        .iter()
        .map(|b| {
            let mut l = b.local.clone();
            if let Some(t) = tracks.get(b.name.as_str()) {
                need(
                    t.position.dimension == 3 && t.orientation.dimension == 4 && t.scale.dimension == 9,
                    "pose curve channel mismatch",
                )?;
                l.translation.copy_from_slice(&sample_original(&t.position, time)?);
                l.rotation.copy_from_slice(&sample_original(&t.orientation, time)?);
                l.scale.copy_from_slice(&sample_original(&t.scale, time)?);
            }
            Ok(l)
        })
        .collect()
}

fn reference_sample_locals(s: &Skeleton, a: &Animation, time: f32) -> Result<Vec<Matrix>> {
    need(
        time.is_finite() && time >= 0. && time <= a.duration,
        "Sample outside original clip duration",
    )?;
    let mut tracks = BTreeMap::new();
    let mut repeated = BTreeSet::new();
    for t in &a.tracks {
        if tracks.insert(t.name.as_str(), t).is_some() {
            repeated.insert(t.name.as_str());
        }
    }
    need(
        !s.bones.iter().any(|b| repeated.contains(b.name.as_str())),
        "Duplicate source track name",
    )?;
    let mut names = BTreeSet::new();
    let mut out = Vec::with_capacity(s.bones.len());
    for b in &s.bones {
        need(
            !b.name.is_empty() && names.insert(b.name.as_str()),
            "Duplicate/empty bone name",
        )?;
        let mut local = b.local.clone();
        if let Some(t) = tracks.get(b.name.as_str()) {
            need(
                t.position.dimension == 3 && t.orientation.dimension == 4 && t.scale.dimension == 9,
                "Pose curve channel mismatch",
            )?;
            local.translation.copy_from_slice(&sample_original(&t.position, time)?);
            local.rotation.copy_from_slice(&sample_original(&t.orientation, time)?);
            local.scale.copy_from_slice(&sample_original(&t.scale, time)?);
        }
        out.push(compose(&local)?);
    }
    Ok(out)
}

fn reference_pose(s: &Skeleton, a: &Animation, time: f32) -> Result<Pose> {
    let local = reference_sample_locals(s, a, time)?;
    build_pose(
        &s.bones.iter().map(|b| b.parent).collect::<Vec<_>>(),
        &s.bones.iter().map(|b| b.inverse).collect::<Vec<_>>(),
        &local,
    )
}

struct Lcg(u32);
impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }
}

fn transform(rng: &mut Lcg) -> Transform {
    Transform {
        flags: 0,
        translation: [rng.next(), rng.next(), rng.next()],
        rotation: [0., 0., 0., 1.],
        scale: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
    }
}

fn skeleton(names: &[&str], parents: &[i32]) -> Skeleton {
    let mut rng = Lcg(7);
    Skeleton {
        name: "test".into(),
        bones: names
            .iter()
            .zip(parents)
            .map(|(n, &parent)| {
                let mut inverse = identity();
                inverse[12..15].copy_from_slice(&[-rng.next(), -rng.next(), -rng.next()]);
                Bone { name: (*n).into(), parent, local: transform(&mut rng), inverse }
            })
            .collect(),
    }
}

fn curve(rng: &mut Lcg, dimension: usize, keys: usize, identity: bool) -> Curve {
    let times: Vec<f32> = (0..keys).map(|k| k as f32 * 0.1).collect();
    let controls = (0..keys)
        .map(|_| {
            let mut c: Vec<f32> = (0..dimension).map(|_| rng.next() * 2. - 1.).collect();
            if dimension == 4 {
                c[3] += 2.;
            }
            if dimension == 9 {
                for (i, v) in c.iter_mut().enumerate() {
                    *v = if i % 4 == 0 { 1. + *v * 0.1 } else { *v * 0.1 };
                }
            }
            c
        })
        .collect();
    Curve { format: 0, degree: 2, dimension, identity, times, controls }
}

fn track(rng: &mut Lcg, name: &str, keys: usize, identity: bool) -> Track {
    Track {
        name: name.into(),
        position: curve(rng, 3, keys, identity),
        orientation: curve(rng, 4, keys, identity),
        scale: curve(rng, 9, keys, identity),
    }
}

fn clip(seed: u32, names: &[&str]) -> Animation {
    let mut rng = Lcg(seed);
    let tracks = names
        .iter()
        .enumerate()
        .map(|(i, n)| track(&mut rng, n, if i == 0 { 1 } else { 6 + i }, i == 1))
        .collect();
    Animation { name: format!("clip{seed}"), duration: 0.9, time_step: 0.1, tracks }
}

const BONES: [&str; 6] = ["root", "spine", "head", "arm_l", "arm_r", "tail"];
const PARENTS: [i32; 6] = [-1, 0, 1, 1, 1, 0];

fn same(a: &[Matrix], b: &[Matrix]) -> bool {
    a.len() == b.len() && a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| x.to_bits() == y.to_bits())
}

fn same_pose(a: &Pose, b: &Pose) -> bool {
    same(&a.local, &b.local) && same(&a.world, &b.world) && same(&a.skin, &b.skin)
}

fn same_transforms(a: &[Transform], b: &[Transform]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            let bits = |t: &Transform| t.translation.iter().chain(&t.rotation).chain(&t.scale).map(|v| v.to_bits()).collect::<Vec<_>>();
            x.flags == y.flags && bits(x) == bits(y)
        })
}

#[test]
fn bound_pose_is_bitwise_the_reference_pose_with_partial_and_extra_tracks() {
    let s = skeleton(&BONES, &PARENTS);
    // Partial (no arm_r, tail), extra tracks no bone binds, one identity track (spine), one constant track (root).
    let a = clip(11, &["root", "spine", "head", "arm_l", "unbound_a", "unbound_b"]);
    let bound = BoundClip::bind(&s, &a);
    let mut pose = Pose::default();
    for k in 0..=36 {
        let t = a.duration * k as f32 / 36.;
        bound.pose_into(&s, &a, t, &mut pose).unwrap();
        assert!(same_pose(&pose, &reference_pose(&s, &a, t).unwrap()), "t {t}");
        assert!(same_pose(&pose, &pose_original(&s, &a, t).unwrap()), "pose_original t {t}");
        assert!(same(&pose.local, &sample_locals(&s, &a, t).unwrap()));
    }
}

#[test]
fn sample_original_into_is_bitwise_sample_original() {
    let mut rng = Lcg(3);
    for (dimension, keys, identity) in [(3, 1, false), (4, 1, false), (9, 1, false), (3, 7, false), (4, 7, false), (9, 7, false), (3, 4, true), (4, 4, true), (9, 4, true)] {
        let c = curve(&mut rng, dimension, keys, identity);
        let mut buffer = [f32::NAN; 9];
        for k in 0..=30 {
            let t = 0.05 * k as f32;
            sample_original_into(&c, t, &mut buffer).unwrap();
            let expected = sample_original(&c, t).unwrap();
            assert_eq!(expected.len(), dimension);
            assert!(buffer[..dimension].iter().zip(&expected).all(|(a, b)| a.to_bits() == b.to_bits()));
        }
    }
}

#[test]
fn scratch_reuse_across_clips_and_frames_keeps_parity() {
    let s = skeleton(&BONES, &PARENTS);
    let clips = [
        clip(21, &["root", "spine", "head", "arm_l", "arm_r", "tail"]),
        clip(22, &["head"]),
        clip(23, &["tail", "arm_r", "extra"]),
        clip(24, &[]),
    ];
    let bound: Vec<BoundClip> = clips.iter().map(|c| BoundClip::bind(&s, c)).collect();
    let (mut pose, mut locals, mut from, mut to) = (Pose::default(), Vec::new(), Vec::new(), Vec::new());
    for frame in 0..40usize {
        let i = (frame * 7) % clips.len();
        let j = (frame * 3 + 1) % clips.len();
        let t = clips[i].duration * ((frame % 9) as f32 / 8.);
        bound[i].pose_into(&s, &clips[i], t, &mut pose).unwrap();
        assert!(same_pose(&pose, &reference_pose(&s, &clips[i], t).unwrap()), "pose frame {frame}");
        bound[j].sample_locals_into(&s, &clips[j], t, &mut locals).unwrap();
        assert!(same(&locals, &reference_sample_locals(&s, &clips[j], t).unwrap()), "locals frame {frame}");
        bound[i].sample_transforms_into(&s, &clips[i], t, &mut from).unwrap();
        bound[j].sample_transforms_into(&s, &clips[j], t, &mut to).unwrap();
        assert!(same_transforms(&from, &reference_sample_transforms(&s, &clips[i], t).unwrap()), "from frame {frame}");
        assert!(same_transforms(&to, &reference_sample_transforms(&s, &clips[j], t).unwrap()), "to frame {frame}");
    }
}

#[test]
fn build_pose_into_reuses_a_pose_with_the_build_pose_result() {
    let s = skeleton(&BONES, &PARENTS);
    let a = clip(31, &BONES);
    let mut pose = Pose::default();
    for t in [0.0, 0.3, 0.9] {
        pose.local = reference_sample_locals(&s, &a, t).unwrap();
        pose.build_from_locals(&s).unwrap();
        let parents: Vec<i32> = s.bones.iter().map(|b| b.parent).collect();
        let inverse: Vec<Matrix> = s.bones.iter().map(|b| b.inverse).collect();
        assert!(same_pose(&pose, &build_pose(&parents, &inverse, &pose.local).unwrap()));
    }
    pose.local.pop();
    assert!(pose.build_from_locals(&s).is_err(), "local count differs from the bones");
    assert!(pose.world.is_empty() && pose.skin.is_empty());
}

#[test]
fn bound_errors_match_the_reference() {
    let s = skeleton(&BONES, &PARENTS);
    let a = clip(41, &["root", "head"]);
    let bound = BoundClip::bind(&s, &a);
    let mut out = Vec::new();
    for t in [-0.1, a.duration + 0.1, f32::NAN, f32::INFINITY] {
        assert!(bound.sample_locals_into(&s, &a, t, &mut out).is_err());
        assert!(reference_sample_locals(&s, &a, t).is_err());
        assert!(bound.sample_transforms_into(&s, &a, t, &mut Vec::new()).is_err());
        assert!(reference_sample_transforms(&s, &a, t).is_err());
    }
    // A repeated track name that a bone binds is ambiguous (strict) but last-wins for the crossfade sampler.
    let mut dup = clip(42, &["root", "head", "head"]);
    dup.tracks[2].position.controls[0] = vec![5., 6., 7.];
    let bound = BoundClip::bind(&s, &dup);
    assert!(bound.sample_locals_into(&s, &dup, 0.3, &mut out).is_err());
    assert!(reference_sample_locals(&s, &dup, 0.3).is_err());
    let (mut got, want) = (Vec::new(), reference_sample_transforms(&s, &dup, 0.3).unwrap());
    bound.sample_transforms_into(&s, &dup, 0.3, &mut got).unwrap();
    assert!(same_transforms(&got, &want));
    // A repeated name no bone binds is harmless.
    let stray = clip(43, &["root", "stray", "stray"]);
    let bound = BoundClip::bind(&s, &stray);
    bound.sample_locals_into(&s, &stray, 0.3, &mut out).unwrap();
    assert!(same(&out, &reference_sample_locals(&s, &stray, 0.3).unwrap()));
    // Empty and repeated bone names are strict errors only.
    for names in [["root", "", "head"], ["root", "head", "head"]] {
        let bad = skeleton(&names, &[-1, 0, 1]);
        let a = clip(44, &["root", "head"]);
        let bound = BoundClip::bind(&bad, &a);
        assert!(bound.sample_locals_into(&bad, &a, 0.3, &mut out).is_err());
        assert!(reference_sample_locals(&bad, &a, 0.3).is_err());
        let (mut got, want) = (Vec::new(), reference_sample_transforms(&bad, &a, 0.3).unwrap());
        bound.sample_transforms_into(&bad, &a, 0.3, &mut got).unwrap();
        assert!(same_transforms(&got, &want));
    }
    // A malformed channel fails like the reference.
    let mut channel = clip(45, &["root", "head"]);
    channel.tracks[1].position.dimension = 4;
    let bound = BoundClip::bind(&s, &channel);
    assert!(bound.sample_locals_into(&s, &channel, 0.3, &mut out).is_err());
    assert!(reference_sample_locals(&s, &channel, 0.3).is_err());
}

#[test]
fn a_binding_of_another_pair_is_refused() {
    let s = skeleton(&BONES, &PARENTS);
    let a = clip(51, &["root", "head"]);
    let bound = BoundClip::bind(&s, &a);
    let other = clip(52, &["root", "head", "tail"]);
    let smaller = skeleton(&BONES[..4], &PARENTS[..4]);
    let mut out = Vec::new();
    assert!(bound.sample_locals_into(&s, &other, 0.3, &mut out).is_err());
    assert!(bound.sample_locals_into(&smaller, &a, 0.3, &mut out).is_err());
}

#[test]
fn build_from_locals_clears_world_and_skin_on_a_late_error() {
    let mut pose = Pose::default();
    // A bone whose parent does not precede it fails after bone 0 was already built.
    let s = skeleton(&BONES[..3], &[-1, 0, 2]);
    pose.local = vec![identity(); 3];
    assert!(pose.build_from_locals(&s).is_err());
    assert!(pose.world.is_empty() && pose.skin.is_empty(), "late parent error");
    // Finite locals whose products overflow fail in the closing finite check.
    let s = skeleton(&BONES[..3], &[-1, 0, 1]);
    let mut big = identity();
    big[0] = 3e38;
    pose.local = vec![big; 3];
    assert!(pose.build_from_locals(&s).is_err());
    assert!(pose.world.is_empty() && pose.skin.is_empty(), "closing finite error");
    // The same pose object still builds a valid pose afterwards.
    pose.local = vec![identity(); 3];
    pose.build_from_locals(&s).unwrap();
    assert!(pose.world.len() == 3 && pose.skin.len() == 3);
}
