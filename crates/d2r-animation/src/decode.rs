//! Curve interpretation over the single assets-owned GR2 graph reader.
use crate::{Animation, Curve, Error, Result, Track, need};
use d2r_assets::gr2::{Field, Node, Reader};

fn asset<T>(r: d2r_assets::Result<T>) -> Result<T> {
    r.map_err(|e| Error::Asset(e.to_string()))
}
fn find(r: &mut Reader, n: Node, name: &str) -> Result<Field> {
    asset(r.find(n, name))
}
fn number(r: &mut Reader, n: Node, name: &str) -> Result<f32> {
    let f = find(r, n, name)?;
    asset(r.number(f, 0))
}
fn object(r: &mut Reader, n: Node, name: &str) -> Result<Node> {
    let f = find(r, n, name)?;
    asset(r.object(f))
}
fn array(r: &mut Reader, n: Node, name: &str) -> Result<Vec<Node>> {
    let f = find(r, n, name)?;
    asset(r.array(f))
}
fn string(r: &mut Reader, n: Node, name: &str) -> Result<String> {
    let f = find(r, n, name)?;
    asset(r.string(f))
}
fn numeric(r: &mut Reader, n: Node, name: &str) -> Result<Vec<f32>> {
    let f = find(r, n, name)?;
    if f.member.kind == 3 {
        let mut out = Vec::new();
        for n in asset(r.array(f))? {
            let members = asset(r.members(n))?;
            need(
                members.len() == 1,
                "Curve numeric array has non-scalar entries",
            )?;
            out.push(number(r, n, &members[0].name)?);
        }
        Ok(out)
    } else {
        (0..f.member.array.max(1))
            .map(|i| asset(r.number(f.clone(), i)))
            .collect()
    }
}

pub fn read_curve(r: &mut Reader, c: Node, dimension: usize) -> Result<Curve> {
    let d = object(r, c, "CurveData")?;
    let fields = asset(r.members(d))?;
    need(!fields.is_empty(), "Empty original curve")?;
    let hdr = object(r, d, &fields[0].name)?;
    let format = number(r, hdr, "Format")? as u32;
    let degree = number(r, hdr, "Degree")? as u32;
    need(degree <= 3, "Unsupported source curve degree")?;
    need(
        matches!(dimension, 3 | 4 | 9),
        "Unsupported curve channel dimension",
    )?;
    let mut out = Curve {
        format,
        degree,
        dimension,
        identity: false,
        times: Vec::new(),
        controls: Vec::new(),
    };
    if format == 2 {
        // An identity curve stores no data: some exporters write a 4 for the 9-wide scale/shear channel.
        need(
            matches!(number(r, d, "Dimension")? as usize, 0 | 3 | 4 | 9),
            "Identity curve dimension invalid",
        )?;
        out.identity = true;
        return Ok(out);
    }
    if matches!(format, 3 | 4 | 5) {
        let control = numeric(r, d, "Controls")?;
        need(
            control.len() == dimension,
            "Constant curve dimension mismatch",
        )?;
        out.times.push(0.);
        out.controls.push(control);
        return Ok(out);
    }
    if format == 1 {
        out.times = numeric(r, d, "Knots")?;
        let controls = numeric(r, d, "Controls")?;
        need(
            !out.times.is_empty() && controls.len() == out.times.len() * dimension,
            "Malformed float curve dimensions",
        )?;
        out.controls = controls
            .chunks_exact(dimension)
            .map(|c| c.to_vec())
            .collect();
    } else if matches!(format, 6 | 7 | 12 | 13 | 14 | 15) {
        let general = matches!(format, 6 | 7);
        let uniform = matches!(format, 12 | 14);
        need(
            general || dimension == 9,
            "Diagonal matrix curve in wrong channel",
        )?;
        let data = numeric(r, d, "KnotsControls")?;
        let stored = if general {
            dimension
        } else if uniform {
            1
        } else {
            3
        };
        need(
            !data.is_empty() && data.len() % (stored + 1) == 0,
            "Invalid quantized curve length",
        )?;
        let count = data.len() / (stored + 1);
        let inverse = f32::from_bits((number(r, d, "OneOverKnotScaleTrunc")? as u32) << 16);
        need(
            inverse.is_finite() && inverse > 0.,
            "Invalid source knot scale",
        )?;
        let (scales, offsets) = if general {
            let all = numeric(r, d, "ControlScaleOffsets")?;
            need(
                all.len() == dimension * 2,
                "Invalid generic scale/offset dimensions",
            )?;
            (all[..dimension].to_vec(), all[dimension..].to_vec())
        } else if uniform {
            (
                vec![number(r, d, "ControlScale")?],
                vec![number(r, d, "ControlOffset")?],
            )
        } else {
            let s = numeric(r, d, "ControlScales")?;
            let o = numeric(r, d, "ControlOffsets")?;
            need(
                s.len() == 3 && o.len() == 3,
                "Invalid diagonal matrix scales",
            )?;
            (s, o)
        };
        for i in 0..count {
            out.times.push(data[i] / inverse);
            let mut control = vec![0.; dimension];
            for j in 0..stored {
                let v = data[count + i * stored + j] * scales[j] + offsets[j];
                if general {
                    control[j] = v;
                } else if uniform {
                    control[0] = v;
                    control[4] = v;
                    control[8] = v;
                } else {
                    control[j * 4] = v;
                }
            }
            out.controls.push(control);
        }
    } else {
        let quat = matches!(format, 8 | 9);
        let diagonal = matches!(format, 16..=18);
        let point = matches!(format, 10 | 11) || diagonal;
        need(
            quat || point,
            &format!("Unsupported source curve format {format}"),
        )?;
        need(
            (quat && dimension == 4) || (point && dimension == 3),
            "Source curve channel mismatch",
        )?;
        let packed = numeric(r, d, "KnotsControls")?;
        let stride = if diagonal { 2 } else { 4 };
        need(
            !packed.is_empty() && packed.len() % stride == 0,
            "Malformed packed curve length",
        )?;
        let count = packed.len() / stride;
        let inverse = if format == 16 {
            // D3I1K32fC32f stores float knot times directly (Diablo death position tracks).
            1.
        } else if quat {
            number(r, d, "OneOverKnotScale")?
        } else {
            f32::from_bits((number(r, d, "OneOverKnotScaleTrunc")? as u32) << 16)
        };
        need(
            inverse.is_finite() && inverse > 0.,
            "Invalid source knot scale",
        )?;
        let (scales, offsets) = if point {
            let s = numeric(r, d, "ControlScales")?;
            let o = numeric(r, d, "ControlOffsets")?;
            need(
                s.len() == 3 && o.len() == 3,
                "Invalid position quantization",
            )?;
            (s, o)
        } else {
            (vec![], vec![])
        };
        // Exact source literals; no quaternion cache or matrix interpretation.
        let qs = [
            1.4142135_f32,
            0.70710677,
            0.35355338,
            0.35355338,
            0.35355338,
            0.17677669,
            0.17677669,
            0.17677669,
            -1.4142135,
            -0.70710677,
            -0.35355338,
            -0.35355338,
            -0.35355338,
            -0.17677669,
            -0.17677669,
            -0.17677669,
        ];
        let qo = [
            -0.70710677_f32,
            -0.35355338,
            -0.53033006,
            -0.17677669,
            0.17677669,
            -0.17677669,
            -0.088388346,
            0.,
            0.70710677,
            0.35355338,
            0.53033006,
            0.17677669,
            -0.17677669,
            0.17677669,
            0.088388346,
            -0.,
        ];
        let selector = if quat {
            number(r, d, "ScaleOffsetTableEntries")? as u32
        } else {
            0
        };
        let sign = if format == 8 { 32768 } else { 128 };
        let mask = sign - 1;
        let unit = if format == 8 {
            0.000030518509_f32
        } else {
            0.0078740157
        };
        for i in 0..count {
            out.times.push(packed[i] / inverse);
            let mut control = vec![0.; dimension];
            if point {
                for j in 0..3 {
                    control[j] = packed
                        [count + i * (if diagonal { 1 } else { 3 }) + if diagonal { 0 } else { j }]
                        * scales[j]
                        + offsets[j];
                }
            } else {
                let words = [
                    packed[count + i * 3] as u32,
                    packed[count + i * 3 + 1] as u32,
                    packed[count + i * 3 + 2] as u32,
                ];
                let omitted = if words[1] & sign != 0 { 2 } else { 0 }
                    | if words[2] & sign != 0 { 1 } else { 0 };
                let mut sum = 0.;
                for (j, word) in words.iter().enumerate() {
                    let component = (omitted + 1 + j) & 3;
                    let table = ((selector >> (4 * component)) & 15) as usize;
                    let v = (word & mask) as f32 * (qs[table] * unit) + qo[table];
                    control[component] = v;
                    sum += v * v;
                }
                need(sum <= 1.00001, "Invalid packed quaternion length")?;
                control[omitted] =
                    (1. - sum).max(0.).sqrt() * if words[0] & sign != 0 { -1. } else { 1. };
            }
            out.controls.push(control);
        }
    }
    need(
        out.times.len() == out.controls.len()
            && out.times.iter().all(|v| v.is_finite())
            && out.times.windows(2).all(|v| v[0] <= v[1]),
        "Source curve unordered/nonfinite knots",
    )?;
    need(
        out.controls.iter().flatten().all(|v| v.is_finite()),
        "Nonfinite decoded curve control",
    )?;
    Ok(out)
}

pub fn read_animation(r: &mut Reader, name: &str) -> Result<Animation> {
    let root = r.root();
    for a in array(r, root, "Animations")? {
        if string(r, a, "Name")? != name {
            continue;
        }
        let mut out = Animation {
            name: name.into(),
            duration: number(r, a, "Duration")?,
            time_step: number(r, a, "TimeStep")?,
            tracks: Vec::new(),
        };
        need(
            out.duration > 0. && out.time_step > 0.,
            "Invalid animation timing",
        )?;
        for g in array(r, a, "TrackGroups")? {
            // Installed body and part groups can repeat a name even within one group (for example
            // Korlic's root joint6). Decode both tracks. Only the pose binder knows which names
            // belong to the target skeleton and can detect an ambiguous bone binding.
            for t in array(r, g, "TransformTracks")? {
                let name = string(r, t, "Name")?;
                let q = object(r, t, "OrientationCurve")?;
                let p = object(r, t, "PositionCurve")?;
                let s = object(r, t, "ScaleShearCurve")?;
                out.tracks.push(Track {
                    name,
                    orientation: read_curve(r, q, 4)?,
                    position: read_curve(r, p, 3)?,
                    scale: read_curve(r, s, 9)?,
                });
            }
        }
        return Ok(out);
    }
    Err(Error::Invalid(format!(
        "Source animation not found: {name}"
    )))
}
pub fn animation_names(r: &mut Reader) -> Result<Vec<String>> {
    let root = r.root();
    array(r, root, "Animations")?
        .into_iter()
        .map(|a| string(r, a, "Name"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn bundles_under(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                bundles_under(&path, out);
            } else if path.file_name().is_some_and(|n| n == "combined.animations") {
                out.push(path);
            }
        }
    }

    /// Decodes and samples every clip of every enemy bundle under `D2R_MOD_DIR` (skipped when unset).
    #[test]
    fn mod_enemy_bundles_decode_and_sample() {
        let Ok(root) = std::env::var("D2R_MOD_DIR") else {
            println!("D2R_MOD_DIR unset; skipped");
            return;
        };
        let mut bundles = Vec::new();
        bundles_under(&std::path::Path::new(&root).join("data/hd/character/enemy"), &mut bundles);
        let (mut clips, mut curves, mut degrees) = (0, 0, BTreeSet::new());
        let mut failures = Vec::new();
        for path in &bundles {
            let bytes = std::fs::read(path).unwrap();
            for name in animation_names(&mut Reader::new(&bytes).unwrap()).unwrap() {
                let clip = match read_animation(&mut Reader::new(&bytes).unwrap(), &name) {
                    Ok(clip) => clip,
                    Err(e) => {
                        failures.push(format!("{}: {name}: decode: {e}", path.display()));
                        continue;
                    }
                };
                clips += 1;
                for t in &clip.tracks {
                    for c in [&t.orientation, &t.position, &t.scale] {
                        curves += 1;
                        degrees.insert((c.format, c.degree, c.identity));
                        for time in [0., clip.duration * 0.5, clip.duration] {
                            match crate::sample_original(c, time) {
                                Ok(v) => assert_eq!(v.len(), c.dimension),
                                Err(e) => failures.push(format!("{}: {name} {} at {time}: {e}", path.display(), t.name)),
                            }
                        }
                    }
                }
            }
        }
        println!("{} bundles, {clips} clips, {curves} curves, (format, degree, identity) = {degrees:?}", bundles.len());
        assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.iter().take(20).cloned().collect::<Vec<_>>().join("\n"));
    }

    #[test]
    fn installed_diablo_animations_and_float_position_tracks() {
        let game = d2r_assets::gamefiles::require();
        let path = "data/hd/character/enemy/diablo/animation/combined.animations";
        let bytes = game.read(path).expect("read the installed Diablo animation bundle");
        let names = animation_names(&mut Reader::new(&bytes).unwrap()).unwrap();
        let mut death = None;
        for name in &names {
            let clip = read_animation(&mut Reader::new(&bytes).unwrap(), name)
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            if name == "death" {
                death = Some(clip);
            }
        }
        let death = death.expect("Diablo death clip");
        let mut reader = Reader::new(&bytes).unwrap();
        let root = reader.root();
        let source_death = array(&mut reader, root, "Animations").unwrap().into_iter()
            .find(|&anim| string(&mut reader, anim, "Name").unwrap() == "death").unwrap();
        let mut checked = BTreeSet::new();
        for group in array(&mut reader, source_death, "TrackGroups").unwrap() {
            for track in array(&mut reader, group, "TransformTracks").unwrap() {
                let name = string(&mut reader, track, "Name").unwrap();
                if !matches!(name.as_str(), "R_SpiritRing_spirit_ring3" | "R_SpiritRing_spirit_ring4") {
                    continue;
                }
                let position = object(&mut reader, track, "PositionCurve").unwrap();
                let data = object(&mut reader, position, "CurveData").unwrap();
                let header = object(&mut reader, data, "CurveDataHeader_D3I1K32fC32f").unwrap();
                assert_eq!(number(&mut reader, header, "Format").unwrap(), 16.);
                let values = numeric(&mut reader, data, "KnotsControls").unwrap();
                let (times, scalars) = values.split_at(values.len() / 2);
                let scales = numeric(&mut reader, data, "ControlScales").unwrap();
                let offsets = numeric(&mut reader, data, "ControlOffsets").unwrap();
                let curve = &death.tracks.iter().find(|t| t.name == name).unwrap().position;
                assert_eq!((curve.format, curve.degree, curve.dimension), (16, 2, 3));
                assert_eq!(curve.times, times, "{name}: original float knots");
                for (&scalar, control) in scalars.iter().zip(&curve.controls) {
                    let expected: Vec<_> = scales.iter().zip(&offsets).map(|(scale, offset)| scalar * scale + offset).collect();
                    assert_eq!(*control, expected, "{name}: scalar control expansion");
                }
                let mid = curve.times[curve.times.len() / 2];
                assert_eq!(crate::sample_original(curve, mid).unwrap().len(), 3);
                println!("{name}: {} original float knots and expanded controls", times.len());
                checked.insert(name);
            }
        }
        assert_eq!(checked.len(), 2);
        println!("Installed Diablo: decoded all {} animation clips", names.len());
    }

    #[test]
    fn installed_unbound_duplicate_tracks_keep_original_poses() {
        let game = d2r_assets::gamefiles::require();
        let cases = [
            ("ancientbarb3", "joint6"),
            ("bonefetish1", "shield_attach"),
            ("colossal3", "joint6"),
            ("fingermage1", "chest_helper"),
            ("scarab1", "head_lit"),
            ("slinger5", "rarm_hvy_lod2"),
        ];
        let mut failures = Vec::new();
        for (asset, repeated) in cases {
            let entity = game.read(&format!("data/hd/character/enemy/{asset}.json")).unwrap();
            let definition = d2r_assets::actor::read_actor_definition(&entity, "lit").unwrap();
            let bytes = game.read(&definition.skeleton).unwrap();
            let skeleton = d2r_assets::skeleton::read_skeleton(&mut Reader::new(&bytes).unwrap()).unwrap();
            assert!(!skeleton.bones.iter().any(|bone| bone.name == repeated), "{asset}: source track must be unbound");
            let (parent, _) = definition.skeleton.rsplit_once("/skeleton/").unwrap();
            let bundle = game.read(&format!("{parent}/animation/combined.animations")).unwrap();
            let names = animation_names(&mut Reader::new(&bundle).unwrap()).unwrap();
            let mut preserved = false;
            for name in &names {
                let clip = match read_animation(&mut Reader::new(&bundle).unwrap(), name) {
                    Ok(clip) => clip,
                    Err(error) => {
                        failures.push(format!("{asset} {name}: {error}"));
                        continue;
                    }
                };
                preserved |= clip.tracks.iter().filter(|track| track.name == repeated).count() > 1;
                for time in [0., clip.duration * 0.5] {
                    if let Err(error) = crate::pose_original(&skeleton, &clip, time) {
                        failures.push(format!("{asset} {name} at {time}: {error}"));
                    }
                }
                if asset == "ancientbarb3" && name == "neutral" {
                    let mut ambiguous = clip;
                    let bound = ambiguous.tracks.iter().find(|track| skeleton.bones.iter().any(|bone| bone.name == track.name)).unwrap().clone();
                    ambiguous.tracks.push(bound);
                    let err = crate::sample_locals(&skeleton, &ambiguous, 0.).unwrap_err();
                    assert_eq!(err.to_string(), "Duplicate source track name");
                }
            }
            assert!(preserved, "{asset}: original repeated track {repeated} must be kept");
            println!("{asset}: {} source clips checked, both {repeated} tracks kept", names.len());
        }
        assert!(failures.is_empty(), "Installed clip or pose failures:\n{}", failures.join("\n"));
    }

    /// verifies Diablo GR2 curve format 16 (`D3I1K32fC32f`) and checks EVERY unique monster
    /// animation bundle referenced by `monsters.json` directly against installed CASC (`CascSource::locate()`).
    #[test]
    fn diablo_format16_and_all_monster_curves_decode() {
        use d2r_assets::source::AssetSource;
        let mut casc = d2r_assets::casc::CascSource::locate().unwrap_or_else(|e| panic!("the installed game: {}", e.0));
        // 1. Diablo curve format 16 (D3I1K32fC32f): decode AND pose all 20 clips on diablo.skeleton.
        let diablo_skel_bytes = casc.read("data/hd/character/enemy/diablo/skeleton/diablo.skeleton").expect("diablo skeleton");
        let diablo_skel = d2r_assets::skeleton::read_skeleton(&mut Reader::new(diablo_skel_bytes.bytes()).unwrap()).unwrap();
        let diablo_anim_bytes = casc.read("data/hd/character/enemy/diablo/animation/combined.animations").expect("diablo animations");
        let diablo_names = animation_names(&mut Reader::new(diablo_anim_bytes.bytes()).unwrap()).unwrap();
        assert_eq!(diablo_names.len(), 20, "Diablo should have 20 installed clips");
        let mut fmt16_tracks = 0usize;
        for name in &diablo_names {
            let clip = read_animation(&mut Reader::new(diablo_anim_bytes.bytes()).unwrap(), name)
                .unwrap_or_else(|e| panic!("diablo clip {name}: {e}"));
            for track in &clip.tracks {
                if track.position.format == 16 || track.orientation.format == 16 || track.scale.format == 16 {
                    fmt16_tracks += 1;
                }
            }
            let pose0 = crate::pose_original(&diablo_skel, &clip, 0.).unwrap_or_else(|e| panic!("diablo pose {name}@0: {e}"));
            let pose_mid = crate::pose_original(&diablo_skel, &clip, clip.duration * 0.5).unwrap_or_else(|e| panic!("diablo pose {name}@mid: {e}"));
            assert_eq!(pose0.skin.len(), diablo_skel.bones.len());
            assert_eq!(pose_mid.skin.len(), diablo_skel.bones.len());
        }
        assert!(fmt16_tracks >= 2, "expected Diablo format-16 (D3I1K32fC32f) tracks, got {fmt16_tracks}");
        println!("ORD24 Diablo: all {} clips decoded and posed cleanly ({fmt16_tracks} format-16 tracks)", diablo_names.len());

        // 2. Check Assassin shadow disguise skeleton compatibility with player/assassin/animation/combined.animations.
        if let Ok(ass_anim) = casc.read("data/hd/character/player/assassin/animation/combined.animations") {
            let ass_names = animation_names(&mut Reader::new(ass_anim.bytes()).unwrap()).unwrap();
            assert!(ass_names.iter().any(|n| n == "hth_neutral"));
            assert!(ass_names.iter().any(|n| n == "hth_attack1"));
            for shadow in ["shadowwarrior", "shadowmaster"] {
                let sb = casc.read(&format!("data/hd/character/enemy/{shadow}/skeleton/{shadow}.skeleton")).unwrap();
                let skel = d2r_assets::skeleton::read_skeleton(&mut Reader::new(sb.bytes()).unwrap()).unwrap();
                let sample_clip = read_animation(&mut Reader::new(ass_anim.bytes()).unwrap(), "hth_neutral").unwrap();
                let pose = crate::pose_original(&skel, &sample_clip, sample_clip.duration * 0.5).unwrap();
                assert_eq!(pose.skin.len(), skel.bones.len());
                let matched = sample_clip.tracks.iter().filter(|t| skel.bones.iter().any(|b| b.name == t.name)).count();
                assert_eq!(matched, skel.bones.len(), "{shadow} should bind all skeleton bones to assassin clips");
            }
        }
        // 3. Sweep all unique monster bundles from monsters.json for any unsupported GR2 curve format or decode error.
        let monsters_bytes = casc.read("data/hd/character/monsters.json").expect("monsters.json");
        let map: std::collections::BTreeMap<String, String> = serde_json::from_slice(monsters_bytes.bytes()).unwrap();
        let dirs: BTreeSet<String> = map.into_values().map(|v| v.to_ascii_lowercase()).collect();
        let mut bundles = 0usize;
        let mut clips_total = 0usize;
        let mut formats = BTreeSet::new();
        let mut degrees = BTreeSet::new();
        let mut decode_errors = Vec::new();
        for dir in &dirs {
            let path = if let Ok(b) = casc.read(&format!("data/hd/character/enemy/{dir}/animation/combined.animations")) {
                Some((format!("enemy/{dir}"), b))
            } else if let Ok(b) = casc.read(&format!("data/hd/character/npc/{dir}/animation/combined.animations")) {
                Some((format!("npc/{dir}"), b))
            } else {
                None
            };
            let Some((label, bytes)) = path else { continue };
            bundles += 1;
            let mut r = Reader::new(bytes.bytes()).unwrap();
            let names = animation_names(&mut r).unwrap();
            for clip_name in names {
                match read_animation(&mut r, &clip_name) {
                    Ok(clip) => {
                        clips_total += 1;
                        for tr in &clip.tracks {
                            for c in [&tr.orientation, &tr.position, &tr.scale] {
                                formats.insert(c.format);
                                degrees.insert(c.degree);
                            }
                        }
                    }
                    Err(e) => decode_errors.push(format!("{label} [{clip_name}]: {e}")),
                }
            }
        }
        println!("ORD24 ALL MONSTER BUNDLES: bundles={bundles} clips={clips_total} formats={formats:?} degrees={degrees:?} errors={}", decode_errors.len());
        assert!(decode_errors.is_empty(), "Monster animation decode failures:\n{}", decode_errors.join("\n"));
    }
}
