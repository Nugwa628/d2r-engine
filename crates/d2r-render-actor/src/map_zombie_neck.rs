//! Join the original Zombie neck surfaces in skin space before building the preview draws.
use super::{SourceMesh, SourceVertex, need};
use crate::Result;
use crate::map_actor_shadow::CasterMesh;
use crate::map_skin::SkinMesh;
use glam::{DVec3, Mat4};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const ENTITY: &str = "data/hd/character/enemy/zombie1.json";
const HEADS: [(&str, &str); 3] = [
    ("head_lit1Shape", "death_head_litShape"),
    ("head_mediumShape", "death_head_med1Shape"),
    ("head_heavyShape", "death_head_hvyShape"),
];
const TORSOS: [&str; 3] = ["torso_litShape", "torso_mediumShape", "torso_heavyShape"];

fn pos(v: &SourceVertex) -> DVec3 {
    DVec3::from_array(v.position.map(f64::from))
}
fn edge(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

/// Weld coincident UV/normal splits for topology only. Each directed edge carries its
/// mean-value weight (sum of the two incident half-angle tangents over edge length).
struct Surface {
    welded: Vec<usize>,
    neighbors: Vec<BTreeMap<usize, f64>>,
    boundary: BTreeMap<usize, BTreeSet<usize>>,
}

impl Surface {
    fn new(mesh: &SourceMesh) -> Self {
        let mut positions = BTreeMap::new();
        let welded: Vec<_> = mesh
            .vertices
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let key = v.position.map(|x| if x == 0. { 0 } else { x.to_bits() });
                *positions.entry(key).or_insert(i)
            })
            .collect();
        let mut neighbors = vec![BTreeMap::new(); welded.len()];
        let mut counts = BTreeMap::new();
        for tri in mesh.indices.chunks_exact(3) {
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| welded[i as usize]);
            if a == b || b == c || c == a {
                continue;
            }
            for (v, i, j) in [(a, b, c), (b, c, a), (c, a, b)] {
                *counts.entry(edge(v, i)).or_insert(0usize) += 1;
                let x = pos(&mesh.vertices[i]) - pos(&mesh.vertices[v]);
                let y = pos(&mesh.vertices[j]) - pos(&mesh.vertices[v]);
                let denom = x.length() * y.length() + x.dot(y);
                if denom > 0. {
                    let tan_half = x.cross(y).length() / denom;
                    *neighbors[v].entry(i).or_default() += tan_half / x.length();
                    *neighbors[v].entry(j).or_default() += tan_half / y.length();
                }
            }
        }
        let mut boundary: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        for ((a, b), count) in counts {
            if count == 1 {
                boundary.entry(a).or_default().insert(b);
                boundary.entry(b).or_default().insert(a);
            }
        }
        Self {
            welded,
            neighbors,
            boundary,
        }
    }
}

fn rigid(v: &SourceVertex, joint: u32) -> bool {
    v.skin.iter().zip(v.weights).all(|(&bone, w)| w == 0. || bone == joint)
}

/// The same complete ring occurs on both parts, with different packed position scales.
/// Require a one-to-one cycle with the same edges. Half the shortest incident edge
/// bounds correspondence by the actual local tessellation on both sides.
fn matched_ring(
    head: &SourceMesh,
    h: &Surface,
    torso: &SourceMesh,
    t: &Surface,
    head_joint: u32,
    neck_joint: u32,
) -> Option<BTreeMap<usize, usize>> {
    let lower: Vec<_> = t
        .boundary
        .iter()
        .filter(|(i, _)| {
            let v = &torso.vertices[**i];
            v.skin.iter().zip(v.weights).any(|(&j, w)| j == neck_joint && w > 0.)
        })
        .collect();
    let mut pairs = BTreeMap::new();
    for (&i, edges) in &h.boundary {
        if !rigid(&head.vertices[i], head_joint) || edges.len() != 2 {
            continue;
        }
        let p = pos(&head.vertices[i]);
        let (&j, other) = *lower.iter().min_by(|(a, _), (b, _)| {
            p.distance_squared(pos(&torso.vertices[**a]))
                .total_cmp(&p.distance_squared(pos(&torso.vertices[**b])))
        })?;
        let q = pos(&torso.vertices[j]);
        let diameter = 2. * p.distance(q);
        if other.len() == 2
            && edges.iter().all(|&k| p.distance(pos(&head.vertices[k])) > diameter)
            && other.iter().all(|&k| q.distance(pos(&torso.vertices[k])) > diameter)
        {
            pairs.insert(i, j);
        }
    }
    let distinct: BTreeSet<_> = pairs.values().collect();
    if pairs.len() != distinct.len()
        || !pairs.iter().all(|(i, j)| {
            h.boundary[i]
                .iter()
                .all(|k| pairs.get(k).is_some_and(|l| t.boundary[j].contains(l)))
        })
    {
        return None;
    }
    let start = *pairs.keys().next()?;
    let mut visited = BTreeSet::new();
    let mut boundary = vec![start];
    while let Some(i) = boundary.pop() {
        if visited.insert(i) {
            boundary.extend(h.boundary[&i].iter().copied());
        }
    }
    (visited.len() == pairs.len()).then_some(pairs)
}

#[derive(Clone, Debug)]
struct Binding {
    joints: [u32; 4],
    weights: [u8; 4],
    /// Copy the exact encoded torso edge position to both head layers.
    rim: Option<RimVertex>,
}

#[derive(Clone, Copy, Debug)]
struct RimVertex {
    position: [f32; 3],
    encoded: [u8; 8],
    weights: [f32; 4],
}

/// The original four-slot stream stores a normalized byte distribution.
fn quantized(weights: &[f64], palette: &[u32]) -> Binding {
    let mut influences: Vec<_> = palette
        .iter()
        .copied()
        .zip(weights.iter().copied())
        .filter(|(_, w)| *w > 0.)
        .collect();
    influences.sort_by(|a, b| b.1.total_cmp(&a.1));
    influences.truncate(4);
    let total: f64 = influences.iter().map(|p| p.1).sum();
    let mut binding = Binding {
        joints: [0; 4],
        weights: [0; 4],
        rim: None,
    };
    let mut fractions = Vec::new();
    for (i, (j, w)) in influences.into_iter().enumerate() {
        let value = 255. * w / total;
        binding.joints[i] = j;
        binding.weights[i] = value.floor() as u8;
        fractions.push((i, value.fract()));
    }
    fractions.sort_by(|a, b| b.1.total_cmp(&a.1));
    let remainder = 255 - binding.weights.iter().map(|&w| usize::from(w)).sum::<usize>();
    for &(i, _) in fractions.iter().take(remainder) {
        binding.weights[i] += 1;
    }
    binding
}

fn bindings(
    head: &SourceMesh,
    torso: &SourceMesh,
    head_joint: u32,
    neck_joint: u32,
    head_origin: DVec3,
    neck_origin: DVec3,
) -> Result<Option<Vec<Option<Binding>>>> {
    let h = Surface::new(head);
    let t = Surface::new(torso);
    let Some(ring) = matched_ring(head, &h, torso, &t, head_joint, neck_joint) else {
        return Ok(None);
    };
    let Some(rows) = &torso.raw28 else {
        return Ok(None);
    };
    let mut palette = Vec::new();
    for v in head.vertices.iter().chain(ring.values().map(|&i| &torso.vertices[i])) {
        for (j, w) in v.skin.into_iter().zip(v.weights) {
            if w > 0. && !palette.contains(&j) {
                palette.push(j);
            }
        }
    }
    // Solve only on the connected neck skin between the matched edge and the head
    // bind pivot. The skull, jaw-weighted vertices and disconnected facial parts
    // provide fixed source boundary conditions. No pose or screen-space parameter.
    let axis = head_origin - neck_origin;
    let mut fringe: Vec<_> = ring.keys().copied().collect();
    let mut free = BTreeSet::new();
    while let Some(i) = fringe.pop() {
        for &j in h.neighbors[i].keys() {
            let vertex = &head.vertices[j];
            if !ring.contains_key(&j)
                && rigid(vertex, head_joint)
                && (pos(vertex) - head_origin).dot(axis) < 0.
                && free.insert(j)
            {
                fringe.push(j);
            }
        }
    }
    let n = palette.len();
    let mut field = vec![0.; n * head.vertices.len()];
    let copy_weights = |row: &mut [f64], vertex: &SourceVertex| {
        row.fill(0.);
        for (bone, w) in vertex.skin.into_iter().zip(vertex.weights) {
            if w > 0. {
                row[palette.iter().position(|&b| b == bone).unwrap()] += f64::from(w);
            }
        }
    };
    for (row, vertex) in field.chunks_exact_mut(n).zip(&head.vertices) {
        copy_weights(row, vertex);
    }
    let mut edits = vec![None; head.vertices.len()];
    for (&i, &j) in &ring {
        let vertex = &torso.vertices[j];
        let raw = &rows[28 * j..28 * j + 28];
        let row = &mut field[n * i..n * i + n];
        copy_weights(row, vertex);
        edits[i] = Some(Binding {
            joints: vertex.skin,
            weights: raw[8..12].try_into().unwrap(),
            rim: Some(RimVertex {
                position: vertex.position,
                encoded: raw[..8].try_into().unwrap(),
                weights: vertex.weights,
            }),
        });
    }
    let neighbors: Vec<_> = free
        .iter()
        .map(|&i| {
            let sum: f64 = h.neighbors[i].values().sum();
            (i, h.neighbors[i].iter().map(|(&j, w)| (j, w / sum)).collect::<Vec<_>>())
        })
        .collect();
    // Gauss-Seidel on this small, strictly boundary-constrained surface patch.
    let mut converged = false;
    for _ in 0..4096 {
        let mut delta = 0f64;
        for (i, adjacent) in &neighbors {
            for k in 0..n {
                let value: f64 = adjacent.iter().map(|(j, w)| w * field[n * j + k]).sum();
                delta = delta.max((value - field[n * i + k]).abs());
                field[n * i + k] = value;
            }
        }
        if delta < 1e-9 {
            converged = true;
            break;
        }
    }
    need(converged, "Zombie neck skin interpolation converged")?;
    for i in free {
        edits[i] = Some(quantized(&field[n * i..n * i + n], &palette));
    }
    Ok(Some(h.welded.iter().map(|&i| edits[i].clone()).collect()))
}

fn packed(rows: &mut [u8], palette: &mut Vec<u32>, edits: &[Option<Binding>]) -> Result<()> {
    need(rows.len() == 28 * edits.len(), "Zombie original neck vertex count")?;
    for (row, edit) in rows.chunks_exact_mut(28).zip(edits) {
        let Some(e) = edit else {
            continue;
        };
        if let Some(rim) = e.rim {
            row[..8].copy_from_slice(&rim.encoded);
        }
        row[8..12].copy_from_slice(&e.weights);
        for k in 0..4 {
            if e.weights[k] == 0 {
                row[12 + k] = 0;
                continue;
            }
            let j = e.joints[k];
            let index = palette.iter().position(|&joint| joint == j).unwrap_or_else(|| {
                palette.push(j);
                palette.len() - 1
            });
            row[12 + k] = u8::try_from(index).map_err(|_| super::bad("Zombie neck joint palette"))?;
        }
    }
    Ok(())
}

pub(super) fn stitch(
    meshes: &mut [SourceMesh],
    casters: &mut [CasterMesh],
    skin: &mut [SkinMesh],
    skeleton: &d2r_animation::Skeleton,
) -> Result<usize> {
    let joint = |name| skeleton.bones.iter().position(|b| b.name == name);
    let (Some(hj), Some(nj)) = (joint("head_bind_jnt"), joint("neck_bind_jnt")) else {
        return Ok(0);
    };
    let pivot = |i: usize| {
        Mat4::from_cols_array(&skeleton.bones[i].inverse)
            .inverse()
            .w_axis
            .truncate()
            .as_dvec3()
    };
    let head_pivot = pivot(hj);
    let neck_pivot = pivot(nj);
    let fallback_torso = meshes.iter().position(|m| TORSOS.contains(&m.name.as_str()));
    let Some(fallback_torso) = fallback_torso else {
        return Ok(0);
    };
    // ord33 (BE12.zombie-neutral): stitch EVERY loaded (head, death-twin, torso) variant pair (`lit`/`med`/`hvy`)
    // so both single-variant Bestiary previews AND multi-variant selectable connected Zombies keep a <0.001 neck seam.
    let mut total_count = 0usize;
    let mut targets: Vec<(usize, Vec<Option<Binding>>)> = Vec::new();
    for (&(head_name, twin_name), &torso_name) in HEADS.iter().zip(TORSOS.iter()) {
        let Some(head_idx) = meshes.iter().position(|m| m.name == head_name) else {
            continue;
        };
        let torso_idx = meshes.iter().position(|m| m.name == torso_name).unwrap_or(fallback_torso);
        let head = &meshes[head_idx];
        let torso = &meshes[torso_idx];
        let Some(edits) = bindings(head, torso, hj as u32, nj as u32, head_pivot, neck_pivot)? else {
            continue;
        };
        total_count += edits.iter().flatten().count();
        // Both original visible head draws share UVs and weights, with independently
        // quantized positions and a different vertex order. Transfer by source UV,
        // breaking ties with actual bind-space distance, including unaffected islands.
        if let Some(twin_idx) = meshes.iter().position(|m| m.name == twin_name) {
            let mut by_uv: BTreeMap<_, Vec<_>> = BTreeMap::new();
            for (i, v) in head.vertices.iter().enumerate() {
                by_uv.entry(v.uv).or_default().push(i);
            }
            let twin = &meshes[twin_idx];
            if let Some(matched) = twin
                .vertices
                .iter()
                .map(|v| {
                    let i = by_uv.get(&v.uv)?.iter().min_by(|&&i, &&j| {
                        let p = pos(v);
                        p.distance_squared(pos(&head.vertices[i]))
                            .total_cmp(&p.distance_squared(pos(&head.vertices[j])))
                    })?;
                    Some(edits[*i].clone())
                })
                .collect::<Option<Vec<_>>>()
            {
                targets.push((twin_idx, matched));
            }
        }
        targets.push((head_idx, edits));
    }
    for (idx, edits) in targets {
        let m = &mut meshes[idx];
        if let Some(raw) = &mut m.raw28 {
            packed(raw, &mut m.palette, &edits)?;
        }
        for c in casters.iter_mut().filter(|c| c.name == m.name) {
            packed(&mut c.raw28, &mut c.palette, &edits)?;
        }
        for s in skin.iter_mut().filter(|s| s.body_mesh == idx) {
            packed(&mut s.raw28, &mut s.palette, &edits)?;
        }
        for (v, e) in m.vertices.iter_mut().zip(edits) {
            let Some(e) = e else {
                continue;
            };
            v.skin = e.joints;
            if let Some(rim) = e.rim {
                v.position = rim.position;
                v.weights = rim.weights;
            } else {
                v.weights = e.weights.map(|w| f32::from(w) / 255.);
            }
        }
    }
    Ok(total_count)
}

#[cfg(test)]
mod tests {
    use super::super::{ActorSet, PreviewAnimation, exponent_scale, snorm16};
    use super::*;
    use d2r_assets::{
        actor::read_actor_definition_parts,
        source::{AssetSource, ExtractedFolder},
    };

    fn point(bytes: &[u8], i: usize) -> DVec3 {
        let row = &bytes[20 * i..20 * i + 20];
        let scale = exponent_scale(i16::from_le_bytes([row[6], row[7]]));
        DVec3::from_array(std::array::from_fn(|k| f64::from(snorm16(row, k) * scale)))
    }

    #[test]
    #[ignore = "installed Zombie LOD0 parts, original poses and shader streams"]
    fn installed_zombie_neck_rim_stays_joined_in_bestiary_poses() {
        let game = d2r_assets::gamefiles::require();
        let mut src = ExtractedFolder::new(game.mirror()).unwrap();
        let entity = src.read(ENTITY).unwrap();
        let bundle = "data/hd/character/enemy/zombie1/animation/combined.animations";
        let clips = ["neutral", "walk", "run", "walk2", "run2", "gethit", "death", "dead"];
        // The Bestiary loads the light parts. The preview material reader rejects the heavy
        // cloth flags before any neck stitching, so the installed check covers light and medium.
        for ((name, twin), code) in HEADS.into_iter().zip(["lit", "med"]) {
            let mut parts: BTreeMap<_, _> = ["head", "torso", "legs", "rarm", "larm", "special1", "special2"]
                .into_iter()
                .map(|p| (p.to_string(), code.to_string()))
                .collect();
            parts.insert("special3".into(), "bld".into());
            let def = read_actor_definition_parts(entity.bytes(), &parts).unwrap();
            let raw = ActorSet::load_with_animation(
                &mut src,
                ENTITY,
                entity.bytes(),
                code,
                &def,
                0,
                PreviewAnimation::Archive(bundle, &clips),
                crate::map_actor::ActorMaterials::Ordinary,
                &[],
            )
            .unwrap()
            .0;
            let fixed = ActorSet::load_preview(
                &mut src,
                ENTITY,
                entity.bytes(),
                code,
                &def,
                0,
                PreviewAnimation::Archive(bundle, &clips),
            )
            .unwrap();
            let index = |n: &str| raw.meshes.iter().position(|m| m.name == n).unwrap();
            let hi = index(name);
            let di = index(twin);
            let ti = raw
                .meshes
                .iter()
                .position(|m| TORSOS.contains(&m.name.as_str()))
                .unwrap();
            let hj = raw.bone_index("head_bind_jnt").unwrap() as u32;
            let nj = raw.bone_index("neck_bind_jnt").unwrap() as u32;
            let pivot = |joint: u32| {
                Mat4::from_cols_array(&raw.skeleton.bones[joint as usize].inverse)
                    .inverse()
                    .w_axis
                    .truncate()
                    .as_dvec3()
            };
            let skull = pivot(hj);
            let neck_axis = (skull - pivot(nj)).normalize();
            let lower = &raw.meshes[ti];
            let mut pairs = Vec::new();
            let mut changed = BTreeSet::new();
            for (i, (a, b)) in raw.meshes.iter().zip(fixed.meshes.iter()).enumerate() {
                assert_eq!(a.name, b.name);
                assert_eq!(a.indices, b.indices);
                assert_eq!(a.vertices.len(), b.vertices.len());
                assert_eq!(
                    a.groups
                        .iter()
                        .map(|g| (g.first_index, g.index_count))
                        .collect::<Vec<_>>(),
                    b.groups
                        .iter()
                        .map(|g| (g.first_index, g.index_count))
                        .collect::<Vec<_>>()
                );
                if i != hi && i != di {
                    assert_eq!(a.raw28, b.raw28, "{code} {}", a.name);
                    continue;
                }
                let original = a.raw28.as_ref().unwrap();
                let corrected = b.raw28.as_ref().unwrap();
                let caster = fixed.casters.iter().find(|m| m.name == b.name).unwrap();
                let skin = fixed.skin.iter().find(|m| m.body_mesh == i).unwrap();
                assert_eq!(*b.indices, skin.indices);
                assert_eq!(*b.indices, caster.indices);
                assert_eq!(*corrected, skin.raw28);
                assert_eq!(*corrected, caster.raw28);
                assert_eq!(b.palette, skin.palette);
                assert_eq!(b.palette, caster.palette);
                for (v, (before, after)) in original.chunks_exact(28).zip(corrected.chunks_exact(28)).enumerate() {
                    assert_eq!(before[16..], after[16..], "source normals, tangents and UVs");
                    if before != after {
                        assert!(rigid(&a.vertices[v], hj), "{code}: edited jaw skin");
                        assert!(
                            (pos(&a.vertices[v]) - skull).dot(neck_axis) < 0.001,
                            "{code}: edited skull"
                        );
                        if i == hi {
                            changed.insert(v);
                        }
                    }
                }
                let ring = matched_ring(a, &Surface::new(a), lower, &Surface::new(lower), hj, nj).unwrap();
                assert_eq!(ring.len(), 24, "whole installed neck circle: {code} {}", a.name);
                pairs.extend(ring.into_iter().map(|(v, w)| (i, v, w)));
            }
            assert!(changed.len() > 24 && changed.len() < raw.meshes[hi].vertices.len() / 8);
            let upper = &raw.meshes[hi];
            let affected: Vec<_> = upper
                .indices
                .chunks_exact(3)
                .filter(|t| t.iter().any(|v| changed.contains(&(*v as usize))))
                .collect();
            for clip in clips {
                let mut raw_gap = 0f64;
                let mut final_gap = 0f64;
                let mut stretch = 0f64;
                let mut reversed = 0usize;
                let mut worst = 0usize;
                let anim = &raw.clips.iter().find(|(n, _)| n == clip).unwrap().1;
                let frames = (anim.duration / anim.time_step).round() as usize;
                for f in 0..=frames {
                    let time = (anim.time_step * f as f32).min(anim.duration);
                    let a = raw.skin(clip, time).unwrap().0;
                    let b = fixed.skin(clip, time).unwrap().0;
                    for &(m, v, w) in &pairs {
                        let delta = point(&a[m], v).distance(point(&a[ti], w));
                        if delta > raw_gap {
                            raw_gap = delta;
                            worst = f;
                        }
                        final_gap = final_gap.max(point(&b[m], v).distance(point(&b[ti], w)));
                    }
                    for (m, (before, after)) in a.iter().zip(&b).enumerate() {
                        if m != hi && m != di {
                            assert_eq!(before, after, "{code} {clip} unchanged body, cloth and limbs");
                        }
                    }
                    for t in &affected {
                        let normal = |r: &[Vec<u8>]| {
                            let p = |i: usize| point(&r[hi], t[i] as usize);
                            (p(1) - p(0)).cross(p(2) - p(0))
                        };
                        let (old, new) = (normal(&a), normal(&b));
                        reversed += usize::from(old.length() > 1e-7 && old.dot(new) <= 0.);
                        for (v, w) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                            let length =
                                |r: &[Vec<u8>]| point(&r[hi], v as usize).distance(point(&r[hi], w as usize));
                            let original = length(&a);
                            if original > 0.01 {
                                stretch = stretch.max(length(&b) / original);
                            }
                        }
                    }
                }
                println!(
                    "{code} {clip}: {} samples, raw gap {raw_gap:.5} at {worst}, joined {final_gap:.6}, neck edge ratio {stretch:.3}, reversed triangle samples {reversed}",
                    frames + 1
                );
                assert!(final_gap < 0.001, "{code} {clip}: full rim {final_gap}");
                if code == "lit" && matches!(clip, "neutral" | "walk" | "run" | "walk2" | "run2") {
                    assert_eq!(reversed, 0, "{code} {clip}: folded neck skin");
                }
                if code == "lit" && clip == "run" {
                    assert!(raw_gap > 0.25 && stretch < 3.);
                }
            }
        }
    }
}
