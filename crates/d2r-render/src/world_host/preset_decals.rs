//! receives_decals: preset `DecalDefinitionComponent` decals on resident world terrain.
//!
//! The decal entities of the resident pieces (`map_pieces::PieceScene::decals`) become runtime Decal
//! records (`d2r_particles::decal_ecs`, SOURCE constructor and pack). The packer uses the frame's
//! view as the record attachment (the same HYPOTHESIS as the
//! particle decal path, `map_lights::decal_attachment`) and appended to the frame's terrain decal records after
//! the particle decals. Texture ids come from the shared decal texture manager (`DecalTextures::request`, one
//! request per definition material, released when no resident decal uses it).
//!
//! HOST POLICY (the original per-frame candidate producer, the partition typegetter, is UNRESOLVED):
//! - candidates = decals whose world box (unit box [-0.5, 0.5]^3 under the entity world) is not entirely outside
//!   one side plane of the camera frustum or behind the camera;
//! - order = particle decals first, then candidates in piece order, entity order; at most 63 records per frame
//!   (t4 count bits 0..5); further candidates are withheld and counted;
//! - quality setting [`QUALITY_SETTING_HOST`] (top tier).
//! Off switch: `D2R_PRESET_DECALS=0` (no preset decal entities are collected or drawn).
use super::preset_table::Row;
use crate::map_lights as ml;
use d2r_map::generation::piece_decals::PieceDecal;
use d2r_particles::decal::Mat4;
use d2r_particles::decal_ecs::{DecalDefinition, EcsDecal, QUALITY_SETTING_HOST, pack_ecs, quality_threshold};

pub fn preset_decals_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PRESET_DECALS").map_or(true, |v| v.trim() != "0"))
}

/// Material key of one definition's texture request (paths and request flags).
pub type MaterialKey = (String, String, String, u8);

pub fn material_key(def: &DecalDefinition) -> MaterialKey {
    let (_, flags) = def.request();
    (def.diffuse_map.clone(), def.normal_map.clone(), def.orm_map.clone(), flags)
}

/// NDC x / y of a world point (row-vector `p * view * projection`; diagnostics only).
pub fn ndc(p: [f32; 3], view: &[f32; 16], projection: &[f32; 16]) -> [f32; 2] {
    let mul = |v: [f32; 4], m: &[f32; 16]| -> [f32; 4] { std::array::from_fn(|c| (0..4).map(|k| v[k] * m[k * 4 + c]).sum()) };
    let c = mul(mul([p[0], p[1], p[2], 1.0], view), projection);
    [c[0] / c[3], c[1] / c[3]]
}

pub fn world_f32(w: &[[f64; 4]; 4]) -> Mat4 {
    std::array::from_fn(|r| std::array::from_fn(|c| w[r][c] as f32))
}

pub type Corners = [[f32; 4]; 8];

pub fn corners(world: &Mat4) -> Corners {
    std::array::from_fn(|k| {
        let l = [if k & 1 == 0 { -0.5 } else { 0.5 }, if k & 2 == 0 { -0.5 } else { 0.5 }, if k & 4 == 0 { -0.5 } else { 0.5 }];
        std::array::from_fn(|c| l[0] * world[0][c] + l[1] * world[1][c] + l[2] * world[2][c] + world[3][c])
    })
}

/// Frustum candidate test against clip side planes and near plane (row-vector `p * view * projection`).
pub fn in_view(corners: &Corners, view: &[f32; 16], projection: &[f32; 16]) -> bool {
    let mul = |v: [f32; 4], m: &[f32; 16]| -> [f32; 4] { std::array::from_fn(|c| (0..4).map(|k| v[k] * m[k * 4 + c]).sum()) };
    let clip: Corners = std::array::from_fn(|k| mul(mul(corners[k], view), projection));
    let outside = |f: &dyn Fn(&[f32; 4]) -> bool| clip.iter().all(f);
    !(outside(&|c| c[3] <= 0.0)
        || outside(&|c| c[0] < -c[3])
        || outside(&|c| c[0] > c[3])
        || outside(&|c| c[1] < -c[3])
        || outside(&|c| c[1] > c[3]))
}

/// One frame's preset decal outcome (trace).
#[derive(Default, Debug, serde::Serialize)]
pub struct PresetFrame {
    pub resident: usize,
    pub rejected_quality: usize,
    pub culled: usize,
    pub appended: usize,
    pub withheld: usize,
    /// (entity, id, record row, world translation, NDC of the translation: diagnostics for picking views).
    pub accepted: Vec<(String, u64, usize, [f32; 3], [f32; 2])>,
    /// The world AABB of each accepted decal's unit box (local +-0.5 through the
    /// entity world, the record's L = identity scale), parallel to `accepted` (the receiver/decal-box intersection trace of `D2R_MODEL_DECALS_TRACE`).
    #[serde(rename = "boxes")]
    pub boxes: Vec<[[f32; 3]; 2]>,
    /// render-followups 1210 (trace): each accepted decal's entity world, parallel to `accepted` (the exact
    /// receiver surface test [`surface`]).
    #[serde(skip)]
    pub worlds: Vec<Mat4>,
    pub reused: bool,
}

impl PresetFrame {
    pub fn counts(&self) -> Self {
        Self {
            resident: self.resident,
            rejected_quality: self.rejected_quality,
            culled: self.culled,
            appended: self.appended,
            withheld: self.withheld,
            ..Default::default()
        }
    }
}

pub fn pack_frame<'a>(
    decals: impl Iterator<Item = (&'a PieceDecal, &'a Row)>,
    view: &[f32; 16],
    projection: &[f32; 16],
    mut construct: impl FnMut(&PieceDecal, usize) -> EcsDecal,
    mut push: impl FnMut([u8; 112]) -> Option<usize>,
    trace: bool,
) -> PresetFrame {
    let threshold = quality_threshold(QUALITY_SETTING_HOST);
    let attachment = ml::decal_attachment(view);
    let mut out = PresetFrame::default();
    static DUMPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let dump = trace && std::env::var("D2R_PRESET_DECALS_DUMP").is_ok_and(|v| v.trim() == "1") && !DUMPED.swap(true, std::sync::atomic::Ordering::Relaxed);
    for (d, row) in decals {
        out.resident += 1;
        if dump {
            let world = world_f32(&d.world);
            println!("PRESET resident {} {} {} [{:.1}, {:.2}, {:.1}]", d.source, d.entity, d.id, world[3][0], world[3][1], world[3][2]);
        }
        if !in_view(&row.corners, view, projection) {
            out.culled += 1;
            continue;
        }
        let world = world_f32(&d.world);
        let decal = construct(d, row.def as usize);
        if !decal.admitted(threshold) {
            out.rejected_quality += 1;
            continue;
        }
        let record = pack_ecs(&decal, &world, &attachment);
        if ml::decal_corners(&record).is_err() {
            out.culled += 1;
            continue;
        }
        match push(record) {
            Some(row) => {
                out.appended += 1;
                if trace {
                    let at = [world[3][0], world[3][1], world[3][2]];
                    out.accepted.push((d.entity.clone(), d.id, row, at, ndc(at, view, projection)));
                    out.boxes.push(aabb(&world_box(&world)));
                    out.worlds.push(world);
                }
            }
            None => out.withheld += 1,
        }
    }
    out
}

/// The world AABB of a decal record's eight corners.
pub fn aabb(corners: &[[f32; 3]; 8]) -> [[f32; 3]; 2] {
    let mut b = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
    for c in corners {
        for a in 0..3 {
            b[0][a] = b[0][a].min(c[a]);
            b[1][a] = b[1][a].max(c[a]);
        }
    }
    b
}
/// The eight world corners of a decal's unit box (local +-0.5, row-vector world).
pub fn world_box(world: &Mat4) -> [[f32; 3]; 8] {
    std::array::from_fn(|k| {
        let l = [if k & 1 == 0 { -0.5 } else { 0.5 }, if k & 2 == 0 { -0.5 } else { 0.5 }, if k & 4 == 0 { -0.5 } else { 0.5 }];
        std::array::from_fn(|c| l[0] * world[0][c] + l[1] * world[1][c] + l[2] * world[2][c] + world[3][c])
    })
}
/// Whether two world AABBs overlap (touching counts).
pub fn overlaps(a: &[[f32; 3]; 2], b: &[[f32; 3]; 2]) -> bool {
    (0..3).all(|i| a[0][i] <= b[1][i] && b[0][i] <= a[1][i])
}

/// render-followups 1210 (diagnostic, `D2R_MODEL_DECALS_TRACE`): how a receiver draw's world triangles meet one
/// decal's unit box, in the decal's local space (world point times the inverse of the entity world; the record's L
/// is the identity and the view cancels, so this is the space of the SOURCE decal loop's |local| <= 0.5 test).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct SurfaceHit {
    /// Triangles tested.
    pub tris: usize,
    /// Triangles that intersect the box (some surface lies inside it; separating-axis test).
    pub inside: usize,
    /// Triangles whose projection on the local x / z plane meets the box footprint [-0.5, 0.5]^2.
    pub footprint: usize,
    /// Local y range over the footprint triangles' vertices (None without footprint triangles).
    pub footprint_y: Option<[f32; 2]>,
    /// Smallest local |y| gap between a footprint triangle and the box's y slab (0 = reaches into it).
    pub nearest_gap_y: Option<f32>,
}

/// The inverse of an affine row-vector matrix (rows 0..2 linear part, row 3 translation); None when singular.
pub fn affine_inverse(m: &Mat4) -> Option<[[f64; 3]; 4]> {
    let a: [[f64; 3]; 3] = std::array::from_fn(|r| std::array::from_fn(|c| m[r][c] as f64));
    let det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1]) - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
        + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    let cof = |r: usize, c: usize| -> f64 {
        let (r0, r1) = ((r + 1) % 3, (r + 2) % 3);
        let (c0, c1) = ((c + 1) % 3, (c + 2) % 3);
        a[r0][c0] * a[r1][c1] - a[r0][c1] * a[r1][c0]
    };
    // inverse = adjugate / det; adjugate[i][j] = cofactor[j][i]
    let inv: [[f64; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| cof(j, i) / det));
    let t = [m[3][0] as f64, m[3][1] as f64, m[3][2] as f64];
    let ti: [f64; 3] = std::array::from_fn(|c| -(t[0] * inv[0][c] + t[1] * inv[1][c] + t[2] * inv[2][c]));
    Some([inv[0], inv[1], inv[2], ti])
}

fn local(inv: &[[f64; 3]; 4], p: [f32; 3]) -> [f64; 3] {
    std::array::from_fn(|c| p[0] as f64 * inv[0][c] + p[1] as f64 * inv[1][c] + p[2] as f64 * inv[2][c] + inv[3][c])
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Whether triangle `t` (local space) intersects the box [-0.5, 0.5]^3 (touching counts): the 13 separating axes
/// of the triangle/box test (box faces, triangle normal, edge cross products).
pub fn tri_box(t: &[[f64; 3]; 3]) -> bool {
    const H: f64 = 0.5;
    let sep = |axis: [f64; 3]| -> bool {
        if axis.iter().all(|x| x.abs() < 1e-12) {
            return false;
        }
        let p: [f64; 3] = std::array::from_fn(|i| dot3(t[i], axis));
        let r = H * (axis[0].abs() + axis[1].abs() + axis[2].abs());
        p.iter().cloned().fold(f64::INFINITY, f64::min) > r || p.iter().cloned().fold(f64::NEG_INFINITY, f64::max) < -r
    };
    let e = [sub3(t[1], t[0]), sub3(t[2], t[1]), sub3(t[0], t[2])];
    let units = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    !(units.iter().any(|&u| sep(u)) || sep(cross3(e[0], e[1])) || units.iter().any(|&u| e.iter().any(|&ed| sep(cross3(u, ed)))))
}

/// Whether triangle `t`'s projection on the local x / z plane meets the square [-0.5, 0.5]^2 (2D separating axes).
pub fn tri_footprint(t: &[[f64; 3]; 3]) -> bool {
    let q: [[f64; 2]; 3] = std::array::from_fn(|i| [t[i][0], t[i][2]]);
    let sep = |ax: [f64; 2]| -> bool {
        if ax[0].abs() < 1e-12 && ax[1].abs() < 1e-12 {
            return false;
        }
        let p: [f64; 3] = std::array::from_fn(|i| q[i][0] * ax[0] + q[i][1] * ax[1]);
        let r = 0.5 * (ax[0].abs() + ax[1].abs());
        p.iter().cloned().fold(f64::INFINITY, f64::min) > r || p.iter().cloned().fold(f64::NEG_INFINITY, f64::max) < -r
    };
    let edge_normals = (0..3).map(|i| {
        let (a, b) = (q[i], q[(i + 1) % 3]);
        [-(b[1] - a[1]), b[0] - a[0]]
    });
    !(sep([1., 0.]) || sep([0., 1.]) || edge_normals.into_iter().any(sep))
}

/// The world triangles of Standard draw `i` of a window: its packet mesh (raw20 u32 triangle list, checked by
/// `check_standard_source`) under the draw's root-0 world, the inputs of `map_shadows::caster_bounds`.
pub fn draw_triangles(source: &d2r_map::renderer_prep::RendererPrepared, facts: &crate::map_standard::StandardSourceFacts, i: usize) -> Result<Vec<[[f32; 3]; 3]>, String> {
    use d2r_map::caster_bounds::{RAW20_STRIDE, raw20_position, root0_world};
    source.check().map_err(|e| e.to_string())?;
    let packet = source.packet(0).map_err(|e| e.to_string())?;
    let m = facts.models.get(i).ok_or("draw index")?;
    let mesh = packet.models().get(m.mesh.wrapping_sub(1)).ok_or("packet mesh")?;
    let read = |v: &d2r_map::renderer_prep::ByteView| -> Result<Vec<u8>, String> {
        let mut b = vec![0; v.len() as usize];
        v.read_exact_at(0, &mut b).map_err(|e| e.to_string())?;
        Ok(b)
    };
    let (verts, idx) = (read(mesh.vertices())?, read(mesh.indices())?);
    let w = root0_world(&m.root0)?;
    let world = |k: u32| -> Option<[f32; 3]> {
        let v = verts.get(k as usize * RAW20_STRIDE..(k as usize + 1) * RAW20_STRIDE)?;
        let p = raw20_position(v);
        Some(std::array::from_fn(|c| p[0] * w[c] + p[1] * w[4 + c] + p[2] * w[8 + c] + w[12 + c]))
    };
    idx.chunks_exact(12).map(|t| -> Result<[[f32; 3]; 3], String> {
        let k = |j: usize| u32::from_le_bytes(t[j * 4..j * 4 + 4].try_into().unwrap());
        Ok([world(k(0)).ok_or("index range")?, world(k(1)).ok_or("index range")?, world(k(2)).ok_or("index range")?])
    }).collect()
}

/// Tests every triangle of `tris` (world space) against the unit box of the decal entity `world`.
pub fn surface(world: &Mat4, tris: impl IntoIterator<Item = [[f32; 3]; 3]>) -> Option<SurfaceHit> {
    let inv = affine_inverse(world)?;
    let mut h = SurfaceHit::default();
    for t in tris {
        h.tris += 1;
        let l: [[f64; 3]; 3] = std::array::from_fn(|i| local(&inv, t[i]));
        if tri_box(&l) {
            h.inside += 1;
        }
        if tri_footprint(&l) {
            h.footprint += 1;
            let (lo, hi) = (l.iter().map(|v| v[1]).fold(f64::INFINITY, f64::min), l.iter().map(|v| v[1]).fold(f64::NEG_INFINITY, f64::max));
            let r = h.footprint_y.get_or_insert([lo as f32, hi as f32]);
            r[0] = r[0].min(lo as f32);
            r[1] = r[1].max(hi as f32);
            let gap = (lo - 0.5).max(-0.5 - hi).max(0.0) as f32;
            h.nearest_gap_y = Some(h.nearest_gap_y.map_or(gap, |g| g.min(gap)));
        }
    }
    Some(h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn surface_test_finds_triangles_inside_and_the_vertical_gap() {
        // A decal box 4 x 2 x 4 at (10, 5, 10), rotated 90 degrees about y (x -> -z).
        let world: Mat4 = [[0., 0., -4., 0.], [0., 2., 0., 0.], [4., 0., 0., 0.], [10., 5., 10., 1.]];
        let inv = affine_inverse(&world).unwrap();
        for p in [[10f32, 5., 10.], [12., 6., 8.], [7., 3.5, 13.]] {
            let l = local(&inv, p);
            let back: [f64; 3] = std::array::from_fn(|c| l[0] * world[0][c] as f64 + l[1] * world[1][c] as f64 + l[2] * world[2][c] as f64 + world[3][c] as f64);
            assert!((0..3).all(|c| (back[c] - p[c] as f64).abs() < 1e-5), "inverse round trip {p:?}");
        }
        let floor = |y: f32| vec![[[0f32, y, 0.], [20., y, 0.], [0., y, 20.]], [[20f32, y, 0.], [20., y, 20.], [0., y, 20.]]];
        // A floor at y 5.5 (local y 0.25) lies inside; one at y 7 (local 1.0) misses it by 0.5 box heights.
        let inside = surface(&world, floor(5.5)).unwrap();
        assert_eq!((inside.tris, inside.inside, inside.footprint), (2, 2, 2));
        assert_eq!(inside.nearest_gap_y, Some(0.0));
        let above = surface(&world, floor(7.0)).unwrap();
        assert_eq!((above.inside, above.footprint), (0, 2));
        assert!((above.nearest_gap_y.unwrap() - 0.5).abs() < 1e-5, "{above:?}");
        assert!((above.footprint_y.unwrap()[0] - 1.0).abs() < 1e-5);
        // A wall beside the box: no footprint, nothing inside.
        let wall = surface(&world, [[[20f32, 0., 0.], [20., 10., 0.], [20., 0., 20.]]]).unwrap();
        assert_eq!((wall.inside, wall.footprint, wall.footprint_y), (0, 0, None));
        // A sliver crossing the box diagonally through a corner region (edge-axis case) and a big triangle containing it.
        assert!(tri_box(&[[-2., 0., -2.], [2., 0., -2.], [0., 0., 3.]]), "box inside a big triangle");
        assert!(!tri_box(&[[0.9, 0.9, -5.], [0.9, 0.9, 5.], [5., 5., 0.]]), "beyond an edge diagonal");
        assert!(affine_inverse(&[[0.; 4], [0., 1., 0., 0.], [0., 0., 1., 0.], [0., 0., 0., 1.]]).is_none(), "singular");
    }

    fn ident() -> [f32; 16] {
        std::array::from_fn(|i| if i % 5 == 0 { 1.0 } else { 0.0 })
    }

    fn decal(x: f64) -> PieceDecal {
        PieceDecal {
            preset: true,
            window: (0, 0),
            entity: format!("d{x}"),
            id: x as u64,
            source: "lutn".into(),
            definition: Arc::new(serde_json::json!({"diffuseMap":"a/x_ALB.texture","ormMap":"a/x_ORM.texture","normalMap":"a/x_NRM.texture",
                "applyToAlbedo":true,"applyToNormal":true,"applyToOcclusion":true,"applyToRoughness":true,"applyToMetalness":true,"heightFade":0.1})),
            visibility_tier: None,
            world: [[0.2, 0., 0., 0.], [0., 0.2, 0., 0.], [0., 0., 0.2, 0.], [x, 0., 0.5, 1.]],
        }
    }

    #[test]
    fn frustum_candidates_and_cap() {
        let box_corners = |x: f64| corners(&world_f32(&decal(x).world));
        assert!(in_view(&box_corners(0.), &ident(), &ident()));
        assert!(in_view(&box_corners(1.05), &ident(), &ident()), "box overlaps the edge");
        assert!(!in_view(&box_corners(2.), &ident(), &ident()));
        let list: Vec<_> = [0., 0.5, 3., -0.5].into_iter().map(decal).collect();
        let table: Vec<_> = list.iter().map(|d| Row { corners: corners(&world_f32(&d.world)), def: 0 }).collect();
        let mut rows = Vec::new();
        let mut requests = 0;
        let f = pack_frame(list.iter().zip(&table), &ident(), &ident(), |d, _| {
                requests += 1;
                EcsDecal::construct(&DecalDefinition::from_json(&d.definition), [0, 1, 2, 3, 4, 5, 6, 0xffff], d.visibility_tier)
            },
            |r| (rows.len() < 2).then(|| { rows.push(r); rows.len() - 1 }), true);
        assert_eq!((f.resident, f.culled, f.appended, f.withheld, f.rejected_quality), (4, 1, 2, 1, 0));
        assert_eq!(requests, 3);
        assert_eq!(f.accepted.iter().map(|a| a.2).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(u16::from_le_bytes([rows[0][0x3e], rows[0][0x3f]]), 0x3e);
    }
}
