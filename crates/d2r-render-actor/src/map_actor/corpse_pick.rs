//! Ray intersections with the drawn material groups of a posed monster.
use super::{ActorSet, SourceMesh, point};
use crate::map_viewer::{M4, transform};
use std::cell::RefCell;

/// Rollback switch for fast cursor picking (`D2R_FAST_CURSOR_HITS=0` disables).
pub fn fast_cursor_hits_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_FAST_CURSOR_HITS").map_or(true, |v| v.trim() != "0"))
}

/// Per-mesh bind-space bone AABBs `(bone_idx, center, half_extents)` for exact
/// division-free separating-axis culling in cursor ray picking.
pub(crate) struct PickMeshBounds {
    bones: Vec<(u32, [f32; 3], [f32; 3])>,
    weights_unit: bool,
}

type BoneProj = [[f32; 4]; 3];

thread_local! {
    static PICK_SCRATCH: RefCell<(Vec<BoneProj>, Vec<[f32; 3]>)> =
        const { RefCell::new((Vec::new(), Vec::new())) };
}

fn build_mesh_bounds(mesh: &SourceMesh) -> PickMeshBounds {
    if mesh.groups.is_empty() || mesh.vertices.is_empty() {
        return PickMeshBounds { bones: Vec::new(), weights_unit: true };
    }
    let mut bone_boxes: std::collections::BTreeMap<u32, ([f32; 3], [f32; 3])> = std::collections::BTreeMap::new();
    let mut weights_unit = true;
    let mut visited = vec![false; mesh.vertices.len()];
    for group in &mesh.groups {
        let first = group.first_index as usize;
        let end = (first + group.index_count as usize).min(mesh.indices.len());
        for &idx in &mesh.indices[first..end] {
            let vi = idx as usize;
            if vi >= mesh.vertices.len() || visited[vi] {
                continue;
            }
            visited[vi] = true;
            let v = &mesh.vertices[vi];
            let mut sum_w = 0.0f32;
            for (&bone, &w) in v.skin.iter().zip(&v.weights) {
                if w < 0.0 {
                    weights_unit = false;
                }
                if w != 0.0 {
                    sum_w += w;
                    let entry = bone_boxes
                        .entry(bone)
                        .or_insert(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));
                    for c in 0..3 {
                        entry.0[c] = entry.0[c].min(v.position[c]);
                        entry.1[c] = entry.1[c].max(v.position[c]);
                    }
                }
            }
            if (sum_w - 1.0).abs() > 1e-3 {
                weights_unit = false;
            }
        }
    }
    let bones = bone_boxes
        .into_iter()
        .map(|(bone, (lo, hi))| {
            let center = [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1]), 0.5 * (lo[2] + hi[2])];
            let half = [0.5 * (hi[0] - lo[0]), 0.5 * (hi[1] - lo[1]), 0.5 * (hi[2] - lo[2])];
            (bone, center, half)
        })
        .collect();
    PickMeshBounds { bones, weights_unit }
}

pub struct PickPose(pub Vec<Vec<[f32; 3]>>);

impl ActorSet {
    pub fn pick_pose(&self, clip: &str, seconds: f32) -> Option<PickPose> {
        let skin = self.pose_matrices(clip, seconds).ok()?.skin;
        Some(self.pick_skin(&skin))
    }

    fn pick_skin(&self, skin: &[d2r_animation::Matrix]) -> PickPose {
        let meshes = self
            .meshes
            .iter()
            .map(|mesh| {
                mesh.vertices
                    .iter()
                    .map(|v| {
                        let mut p = [0.; 3];
                        for (bone, w) in v.skin.into_iter().zip(v.weights) {
                            if w != 0. {
                                let q = point(&skin[bone as usize], v.position);
                                for i in 0..3 {
                                    p[i] += w * q[i];
                                }
                            }
                        }
                        p
                    })
                    .collect()
            })
            .collect();
        PickPose(meshes)
    }

    pub fn pick_depth(&self, pose: &PickPose, mvp: &M4, ndc: [f32; 2]) -> Option<f32> {
        let mut nearest = f32::INFINITY;
        for (mesh, positions) in self.meshes.iter().zip(&pose.0) {
            let points: Vec<_> = positions
                .iter()
                .map(|&[x, y, z]| {
                    let [cx, cy, _, w] = transform([x, y, z, 1.], mvp);
                    [cx - ndc[0] * w, cy - ndc[1] * w, w]
                })
                .collect();
            for group in &mesh.groups {
                let first = group.first_index as usize;
                for tri in mesh.indices[first..first + group.index_count as usize].chunks_exact(3) {
                    if let Some(w) = ray_depth(
                        points[tri[0] as usize],
                        points[tri[1] as usize],
                        points[tri[2] as usize],
                    ) {
                        nearest = nearest.min(w);
                    }
                }
            }
        }
        nearest.is_finite().then_some(nearest)
    }

    /// Zero-allocation, bone-AABB-culled ray pick directly from posed skin matrices.
    /// Algebraically matches `pick_depth(&pick_skin(skin), mvp, ndc)` while skipping all non-intersected meshes
    /// and early-returning on the first hit triangle when `any_hit` is true.
    pub fn pick_hit_fast(
        &self,
        skin: &[d2r_animation::Matrix],
        mvp: &M4,
        ndc: [f32; 2],
        any_hit: bool,
    ) -> Option<f32> {
        let bounds = self.pick_bounds.get_or_init(|| {
            std::sync::Arc::new(self.meshes.iter().map(build_mesh_bounds).collect())
        });
        pick_meshes_fast(&self.meshes, bounds, skin, mvp, ndc, any_hit)
    }
}

fn pick_meshes_fast(
    meshes: &[SourceMesh],
    bounds: &[PickMeshBounds],
    skin: &[d2r_animation::Matrix],
    mvp: &M4,
    ndc: [f32; 2],
    any_hit: bool,
) -> Option<f32> {
        let rx = [
            mvp[0] - ndc[0] * mvp[3],
            mvp[4] - ndc[0] * mvp[7],
            mvp[8] - ndc[0] * mvp[11],
            mvp[12] - ndc[0] * mvp[15],
        ];
        let ry = [
            mvp[1] - ndc[1] * mvp[3],
            mvp[5] - ndc[1] * mvp[7],
            mvp[9] - ndc[1] * mvp[11],
            mvp[13] - ndc[1] * mvp[15],
        ];
        let rw = [mvp[3], mvp[7], mvp[11], mvp[15]];

        PICK_SCRATCH.with(|cell| {
            let mut scratch = cell.borrow_mut();
            let (bone_proj, points) = &mut *scratch;
            bone_proj.clear();
            bone_proj.reserve(skin.len());
            for s in skin {
                let row = |r: [f32; 4]| -> [f32; 4] {
                    [
                        s[0] * r[0] + s[1] * r[1] + s[2] * r[2],
                        s[4] * r[0] + s[5] * r[1] + s[6] * r[2],
                        s[8] * r[0] + s[9] * r[1] + s[10] * r[2],
                        s[12] * r[0] + s[13] * r[1] + s[14] * r[2] + r[3],
                    ]
                };
                bone_proj.push([row(rx), row(ry), row(rw)]);
            }

            let mut nearest = f32::INFINITY;
            for (mesh, mb) in meshes.iter().zip(bounds.iter()) {
                if mesh.groups.is_empty() || mb.bones.is_empty() {
                    continue;
                }
                if mb.weights_unit {
                    let (mut min_sx, mut max_sx) = (f32::INFINITY, f32::NEG_INFINITY);
                    let (mut min_sy, mut max_sy) = (f32::INFINITY, f32::NEG_INFINITY);
                    let mut max_cw = f32::NEG_INFINITY;
                    let mut bounds_ok = true;
                    for &(b, center, half) in &mb.bones {
                        let Some([px, py, pw]) = bone_proj.get(b as usize).copied() else {
                            bounds_ok = false;
                            break;
                        };
                        let cx = center[0] * px[0] + center[1] * px[1] + center[2] * px[2] + px[3];
                        let ex = half[0] * px[0].abs() + half[1] * px[1].abs() + half[2] * px[2].abs();
                        min_sx = min_sx.min(cx - ex);
                        max_sx = max_sx.max(cx + ex);

                        let cy = center[0] * py[0] + center[1] * py[1] + center[2] * py[2] + py[3];
                        let ey = half[0] * py[0].abs() + half[1] * py[1].abs() + half[2] * py[2].abs();
                        min_sy = min_sy.min(cy - ey);
                        max_sy = max_sy.max(cy + ey);

                        let cw = center[0] * pw[0] + center[1] * pw[1] + center[2] * pw[2] + pw[3];
                        let ew = half[0] * pw[0].abs() + half[1] * pw[1].abs() + half[2] * pw[2].abs();
                        max_cw = max_cw.max(cw + ew);
                    }
                    // Convex-hull separating-axis test in shifted clip space (sx = cx - ndc.x * w, sy = cy - ndc.y * w).
                    // Exact for unit non-negative LBS weights even when straddling the near plane (w == 0).
                    const EPS: f32 = 1e-4;
                    if bounds_ok
                        && (min_sx > EPS || max_sx < -EPS || min_sy > EPS || max_sy < -EPS || max_cw <= 0.0)
                    {
                        continue;
                    }
                }

                points.clear();
                points.reserve(mesh.vertices.len());
                if mb.weights_unit {
                    for v in &mesh.vertices {
                        let [vx, vy, vz] = v.position;
                        let mut p = [0.0f32; 3];
                        for k in 0..4 {
                            let w = v.weights[k];
                            if w != 0.0 {
                                let bp = &bone_proj[v.skin[k] as usize];
                                p[0] += w * (vx * bp[0][0] + vy * bp[0][1] + vz * bp[0][2] + bp[0][3]);
                                p[1] += w * (vx * bp[1][0] + vy * bp[1][1] + vz * bp[1][2] + bp[1][3]);
                                p[2] += w * (vx * bp[2][0] + vy * bp[2][1] + vz * bp[2][2] + bp[2][3]);
                            }
                        }
                        points.push(p);
                    }
                } else {
                    for v in &mesh.vertices {
                        let mut pos = [0.0f32; 3];
                        for (bone, w) in v.skin.into_iter().zip(v.weights) {
                            if w != 0.0 {
                                let q = point(&skin[bone as usize], v.position);
                                pos[0] += w * q[0];
                                pos[1] += w * q[1];
                                pos[2] += w * q[2];
                            }
                        }
                        let [cx, cy, _, w] = transform([pos[0], pos[1], pos[2], 1.0], mvp);
                        points.push([cx - ndc[0] * w, cy - ndc[1] * w, w]);
                    }
                }

                for group in &mesh.groups {
                    let first = group.first_index as usize;
                    for tri in mesh.indices[first..first + group.index_count as usize].chunks_exact(3) {
                        let a = points[tri[0] as usize];
                        let b = points[tri[1] as usize];
                        let c = points[tri[2] as usize];
                        if (a[0] > 0.0 && b[0] > 0.0 && c[0] > 0.0)
                            || (a[0] < 0.0 && b[0] < 0.0 && c[0] < 0.0)
                            || (a[1] > 0.0 && b[1] > 0.0 && c[1] > 0.0)
                            || (a[1] < 0.0 && b[1] < 0.0 && c[1] < 0.0)
                        {
                            continue;
                        }
                        if let Some(w) = ray_depth(a, b, c) {
                            if any_hit {
                                return Some(w);
                            }
                            nearest = nearest.min(w);
                        }
                    }
                }
            }
            nearest.is_finite().then_some(nearest)
        })
}

impl super::PlayerActor {
    pub fn under_pointer(&self, vp: &M4, pixel: [i32; 2], size: [f32; 2]) -> bool {
        let Some(key) = self.pose_key_now().ok() else {
            return false;
        };
        let Ok(pose) = self.set().pose_matrices_key(&key) else {
            return false;
        };
        let Ok(world) = super::actor_world(self.set().root_rotation, self.yaw(), self.at()) else {
            return false;
        };
        let ndc = [
            2. * (pixel[0] as f32 + 0.5) / size[0] - 1.,
            1. - 2. * (pixel[1] as f32 + 0.5) / size[1],
        ];
        let mvp = crate::map_viewer::mul(&world, vp);
        if fast_cursor_hits_on() {
            self.set().pick_hit_fast(&pose.skin, &mvp, ndc, true).is_some()
        } else {
            self.set()
                .pick_depth(&self.set().pick_skin(&pose.skin), &mvp, ndc)
                .is_some()
        }
    }
}

// Subtracting the pointer's NDC times w above places its ray on x = y = 0.
// Barycentrics in that plane interpolate clip w at the intersection.
// Guard against f32 catastrophic cancellation on tiny
// collapsed submeshes (such as Charsi's neutral-pose `Sword_meshShape`, 6,502 triangles scaled to ~0.02 HD inside
// her hip): reject triangles whose shifted 2D AABB does not straddle (0, 0) and evaluate the cross products in f64.
fn ray_depth(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> Option<f32> {
    if a[0].min(b[0]).min(c[0]) > 0.
        || a[0].max(b[0]).max(c[0]) < 0.
        || a[1].min(b[1]).min(c[1]) > 0.
        || a[1].max(b[1]).max(c[1]) < 0.
    {
        return None;
    }
    let cross = |p: [f32; 3], q: [f32; 3]| f64::from(p[0]) * f64::from(q[1]) - f64::from(q[0]) * f64::from(p[1]);
    let (wa, wb, wc) = (cross(b, c), cross(c, a), cross(a, b));
    if wa.min(wb).min(wc) < 0. && wa.max(wb).max(wc) > 0. {
        return None;
    }
    let sum = wa + wb + wc;
    if sum == 0. {
        return None;
    }
    let w = ((wa * f64::from(a[2]) + wb * f64::from(b[2]) + wc * f64::from(c[2])) / sum) as f32;
    (w > 0. && w.is_finite()).then_some(w)
}

#[test]
fn corpse_triangle_depth_and_ground_in_projected_bounds() {
    let [a, b, c] = [[-1., -1., 2.], [1., -1., 4.], [-1., 1., 6.]];
    assert_eq!(ray_depth(a, b, c), Some(5.));
    assert_eq!(ray_depth(a, c, b), Some(5.));
    let shift = |mut p: [f32; 3]| {
        p[0] -= 0.5;
        p[1] -= 0.5;
        p
    };
    assert_eq!(ray_depth(shift(a), shift(b), shift(c)), None);
    assert_eq!(ray_depth(a, a, a), None);
    // Regression for Charsi's collapsed Sword_meshShape (1e-7 NDC triangles far from the cursor):
    // f32 cross products previously produced false hits when all three vertices lay on the same side of (0, 0).
    let tiny_a = [0.15_f32, 0.45_f32, 1.0];
    let tiny_b = [0.15_f32 + 1e-7, 0.45_f32 + 3e-7, 1.0];
    let tiny_c = [0.15_f32 - 1e-7, 0.45_f32 - 2e-7, 1.0];
    assert_eq!(ray_depth(tiny_a, tiny_b, tiny_c), None);
}

#[test]
fn fast_cursor_pick_matches_legacy_depth_and_hits() {
    use super::{ActorGroup, SourceVertex};
    // Build a synthetic two-mesh, two-bone skinned actor with non-trivial bone transforms and perspective VP.
    let v = |position: [f32; 3], skin: [u32; 4], weights: [f32; 4]| SourceVertex {
        position,
        normal: [0., 1., 0.],
        normal_w: 0,
        tangent: [1., 0., 0.],
        tangent_w: 0,
        uv: [0; 4],
        skin,
        weights,
    };
    let mesh0 = SourceMesh {
        name: "torso".into(),
        render_layer: 0,
        vertices: vec![
            v([-1.0, -1.0, 0.0], [0, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
            v([1.0, -1.0, 0.0], [0, 1, 0, 0], [0.5, 0.5, 0.0, 0.0]),
            v([0.0, 1.5, 0.2], [1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
        ],
        indices: vec![0, 1, 2].into(),
        groups: vec![ActorGroup {
            first_index: 0,
            index_count: 3,
            material_name: String::new(),
            maps: Default::default(),
            block: [0; 4],
            threshold: None,
        }],
        raw28: None,
        palette: Vec::new(),
        base_layers: 0,
    };
    let mesh1 = SourceMesh {
        name: "shield".into(),
        render_layer: 0,
        vertices: vec![
            v([2.0, -0.5, -0.3], [1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
            v([3.2, -0.5, -0.3], [1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
            v([2.6, 0.9, -0.1], [1, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
        ],
        indices: vec![0, 1, 2].into(),
        groups: vec![ActorGroup {
            first_index: 0,
            index_count: 3,
            material_name: String::new(),
            maps: Default::default(),
            block: [0; 4],
            threshold: None,
        }],
        raw28: None,
        palette: Vec::new(),
        base_layers: 0,
    };
    let meshes = vec![mesh0, mesh1];
    let bounds: Vec<_> = meshes.iter().map(build_mesh_bounds).collect();
    let skin = vec![
        [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.],
        [0.866, 0.5, 0., 0., -0.5, 0.866, 0., 0., 0., 0., 1., 0., 0.3, 0.4, 0.2, 1.],
    ];
    let legacy_pick = |mvp: &M4, ndc: [f32; 2]| -> Option<f32> {
        let mut nearest = f32::INFINITY;
        for mesh in &meshes {
            let points: Vec<_> = mesh
                .vertices
                .iter()
                .map(|v| {
                    let mut p = [0.; 3];
                    for (bone, w) in v.skin.into_iter().zip(v.weights) {
                        if w != 0. {
                            let q = point(&skin[bone as usize], v.position);
                            for i in 0..3 {
                                p[i] += w * q[i];
                            }
                        }
                    }
                    let [cx, cy, _, w] = transform([p[0], p[1], p[2], 1.], mvp);
                    [cx - ndc[0] * w, cy - ndc[1] * w, w]
                })
                .collect();
            for group in &mesh.groups {
                let first = group.first_index as usize;
                for tri in mesh.indices[first..first + group.index_count as usize].chunks_exact(3) {
                    if let Some(w) = ray_depth(points[tri[0] as usize], points[tri[1] as usize], points[tri[2] as usize]) {
                        nearest = nearest.min(w);
                    }
                }
            }
        }
        nearest.is_finite().then_some(nearest)
    };
    // Simple perspective-like MVP putting z=0 at w=5.
    let mvp: M4 = [
        0.9, 0.1, 0.0, 0.05,
        -0.1, 0.9, 0.0, -0.02,
        0.0, 0.0, 1.0, 0.2,
        0.2, -0.1, 0.0, 5.0,
    ];
    let mut hits = 0usize;
    let mut misses = 0usize;
    for yi in -12..=12 {
        for xi in -12..=12 {
            let ndc = [xi as f32 * 0.08, yi as f32 * 0.08];
            let legacy = legacy_pick(&mvp, ndc);
            let fast_exact = pick_meshes_fast(&meshes, &bounds, &skin, &mvp, ndc, false);
            let fast_any = pick_meshes_fast(&meshes, &bounds, &skin, &mvp, ndc, true);
            assert_eq!(legacy.is_some(), fast_exact.is_some(), "exact parity mismatch at {ndc:?}");
            assert_eq!(legacy.is_some(), fast_any.is_some(), "any_hit parity mismatch at {ndc:?}");
            if let (Some(a), Some(b)) = (legacy, fast_exact) {
                assert!((a - b).abs() < 1e-4, "depth mismatch at {ndc:?}: legacy={a} fast={b}");
                hits += 1;
            } else {
                misses += 1;
            }
        }
    }
    assert!(hits > 10 && misses > 100, "test grid must cover both hits ({hits}) and misses ({misses})");
}

