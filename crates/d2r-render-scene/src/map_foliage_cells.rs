//! Culling of a foliage window's draws: the window is split into cells of neighbouring plants, each recorded as its
//! own render bundles, and a cell outside the view of the window's own frame roots is not executed.
//!
//! The room for the wind follows from the vertex programs (STATIC, `vs_models_v` key 1 and `vs_models_shadows_v` key 1).
//! They add to the object-space position, before the world matrix:
//! - bend: `(0.1 sin(25 p) + cos(3 p) cos(5 p) cos(7 p) cos(p)) * 4.2 * CB10[55].w * CB10[57].y * (1 - v3.z)` along
//!   the normalised wind direction `CB10[55].xyz`;
//! - flutter: `[0, 1] * 0.35 * CB10[55].w * CB10[57].w * v3.x` on every axis;
//!
//! both times a factor saturated to [0, 1]. Stride-20 draws (key 0) do not move.
use crate::map_foliage as f;
use d2r_map::caster_bounds as cb;
use std::collections::HashMap;

type Result<T> = std::result::Result<T, String>;

const BEND: f32 = 4.2 * 1.1;
const FLUTTER: f32 = 0.35;
/// f32 rounding of world positions between this bound and the vertex program.
const ROUNDING: f32 = 0.01;
/// Fewest draws of a cell in a window that is split. Every draw records a bind group and a draw command at least, so
/// each bundle keeps the 96 commands from which the Vulkan backend records it natively; on DX12, where every bundle
/// owns a command allocator and a list, it bounds their number.
pub const MIN_CELL_DRAWS: usize = 48;

/// Off (whole windows are drawn): `D2R_FOLIAGE_CULL=0`.
pub fn cull_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_FOLIAGE_CULL").map_or(true, |v| v.trim() != "0"))
}

/// World box of some draws at rest, and how far the wind moves it per axis at a wind strength of 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwayBox {
    rest: [[f32; 3]; 2],
    bend: [f32; 3],
    flutter: [f32; 3],
}
impl SwayBox {
    fn union(self, o: Self) -> Self {
        let max = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|c| a[c].max(b[c]));
        Self {
            rest: [std::array::from_fn(|c| self.rest[0][c].min(o.rest[0][c])), max(self.rest[1], o.rest[1])],
            bend: max(self.bend, o.bend),
            flutter: max(self.flutter, o.flutter),
        }
    }
    /// The box that holds the draws at every wind time of `view`.
    fn swept(&self, view: &FrameView) -> [[f32; 3]; 2] {
        let reach: [f32; 3] = std::array::from_fn(|c| view.bend * self.bend[c] + view.flutter * self.flutter[c] + ROUNDING);
        [std::array::from_fn(|c| self.rest[0][c] - reach[c]), std::array::from_fn(|c| self.rest[1][c] + reach[c])]
    }
    pub fn visible(&self, view: &FrameView) -> bool {
        crate::map_viewer::box_in_clip(&self.swept(view), &view.clip)
    }
}

/// What a window's draws are culled with: the clip matrix and the wind of the frame roots they are drawn with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameView {
    clip: [f32; 16],
    bend: f32,
    flutter: f32,
}
impl FrameView {
    /// From grouped frame roots (group-major, `SETTER_ROOTS[1..]` order). `None` (nothing may be culled): no groups,
    /// groups with different clip matrices, or a value that is not finite.
    pub fn of_group_roots(roots: &[u8]) -> Option<Self> {
        let root = f::ROOT_BYTES as usize;
        let at = |r: usize| f::SETTER_ROOTS[1..].iter().position(|x| *x == r).map(|i| i * root);
        let (view, wind) = (at(3)?, at(10)?);
        let mut out: Option<Self> = None;
        for g in roots.chunks_exact((f::SETTER_ROOTS.len() - 1) * root) {
            let float = |at: usize| f32::from_le_bytes(g[at..at + 4].try_into().unwrap());
            let strength = float(wind + 55 * 16 + 12);
            let next = Self {
                clip: std::array::from_fn(|k| float(view + 21 * 16 + k * 4)),
                bend: (strength * float(wind + 57 * 16 + 4)).abs(),
                flutter: (strength * float(wind + 57 * 16 + 12)).abs(),
            };
            if !next.clip.iter().chain([&next.bend, &next.flutter]).all(|v| v.is_finite()) {
                return None;
            }
            out = Some(match out {
                None => next,
                Some(o) if o.clip == next.clip => Self { clip: o.clip, bend: o.bend.max(next.bend), flutter: o.flutter.max(next.flutter) },
                Some(_) => return None,
            });
        }
        out
    }
}

/// Object-space box of a mesh and its largest bend and flutter weights.
struct MeshSway {
    rest: [[f32; 3]; 2],
    bend: f32,
    flutter: f32,
}
fn mesh_sway(vertices: &[u8], foliage20: bool) -> Result<MeshSway> {
    let stride = if foliage20 { 20 } else { 24 };
    if vertices.len() % stride != 0 {
        return Err("foliage vertices".into());
    }
    let mut m = MeshSway { rest: [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]], bend: 0., flutter: 0. };
    for v in vertices.chunks_exact(stride) {
        let p = cb::raw20_position(v);
        for c in 0..3 {
            m.rest[0][c] = m.rest[0][c].min(p[c]);
            m.rest[1][c] = m.rest[1][c].max(p[c]);
        }
        if !foliage20 {
            // v3, unorm8x4 at byte 16: x = flutter, z = stiffness.
            m.flutter = m.flutter.max(f32::from(v[16]) / 255.);
            m.bend = m.bend.max(1. - f32::from(v[18]) / 255.);
        }
    }
    Ok(m)
}
/// The mesh under a draw's world matrix (row vectors).
fn placed(m: &MeshSway, world: &[f32; 16]) -> SwayBox {
    let (l, _, t) = cb::split_world_linear(world);
    let center: [f32; 3] = std::array::from_fn(|i| (m.rest[0][i] + m.rest[1][i]) * 0.5);
    let half: [f32; 3] = std::array::from_fn(|i| (m.rest[1][i] - m.rest[0][i]) * 0.5);
    let column = |c: usize| [l[c], l[3 + c], l[6 + c]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let at: [f32; 3] = std::array::from_fn(|c| dot(center, column(c)) + t[c]);
    let ext: [f32; 3] = std::array::from_fn(|c| dot(half, column(c).map(f32::abs)));
    SwayBox {
        rest: [std::array::from_fn(|c| at[c] - ext[c]), std::array::from_fn(|c| at[c] + ext[c])],
        // Any wind direction: a unit vector times the matrix is at most the length of its column.
        bend: std::array::from_fn(|c| BEND * m.bend * dot(column(c), column(c)).sqrt()),
        flutter: std::array::from_fn(|c| FLUTTER * m.flutter * column(c).map(f32::abs).iter().sum::<f32>()),
    }
}

/// The cells of a window: per cell its box and its draws (indices into `draws`, ascending).
pub fn cells(draws: &[f::Draw]) -> Result<Vec<(SwayBox, Vec<usize>)>> {
    let mut meshes: HashMap<([u8; 32], bool), MeshSway> = HashMap::new();
    let mut boxes = Vec::with_capacity(draws.len());
    let mut roots = Vec::with_capacity(draws.len());
    for d in draws {
        let key = (d.geometry_sha256, d.foliage20);
        if !meshes.contains_key(&key) {
            let mut v = vec![0u8; d.vertices.len() as usize];
            d.vertices.read_exact_at(0, &mut v).map_err(|e| e.to_string())?;
            meshes.insert(key, mesh_sway(&v, d.foliage20)?);
        }
        let world = cb::root0_world(&d.world)?;
        boxes.push(placed(&meshes[&key], &world));
        roots.push([world[12], world[14]]);
    }
    let mut groups = vec![];
    split((0..draws.len()).collect(), &roots, &mut groups);
    Ok(groups.into_iter().filter_map(|g| Some((g.iter().map(|&i| boxes[i]).reduce(SwayBox::union)?, g))).collect())
}
/// Halves the draws along the longer side of their area while both halves keep [`MIN_CELL_DRAWS`]. Draws with the same
/// root (the parts of one plant) stay together, in their order.
fn split(mut members: Vec<usize>, roots: &[[f32; 2]], out: &mut Vec<Vec<usize>>) {
    if members.len() >= 2 * MIN_CELL_DRAWS {
        let side = |a: usize| {
            let (lo, hi) = members.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), &i| (lo.min(roots[i][a]), hi.max(roots[i][a])));
            hi - lo
        };
        let long = usize::from(side(1) > side(0));
        for axis in [long, 1 - long] {
            members.sort_by(|&a, &b| roots[a][axis].total_cmp(&roots[b][axis]));
            let half = members.len() / 2;
            let cut = (MIN_CELL_DRAWS..=members.len() - MIN_CELL_DRAWS)
                .filter(|&i| roots[members[i - 1]][axis] < roots[members[i]][axis])
                .min_by_key(|&i| i.abs_diff(half));
            if let Some(cut) = cut {
                let rest = members.split_off(cut);
                split(members, roots, out);
                split(rest, roots, out);
                return;
            }
        }
    }
    members.sort_unstable();
    out.push(members);
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDENTITY: [f32; 16] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];

    fn group_roots(clip: [f32; 16], wind: f32) -> Vec<u8> {
        let mut b = vec![0u8; (f::SETTER_ROOTS.len() - 1) * f::ROOT_BYTES as usize];
        let mut put = |at: usize, v: f32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        clip.iter().enumerate().for_each(|(k, v)| put(21 * 16 + k * 4, *v));
        put(1536 + 55 * 16 + 12, wind);
        [1., 1., 1.3, 1.3].iter().enumerate().for_each(|(k, v)| put(1536 + 57 * 16 + k * 4, *v));
        b
    }
    /// A raw24 vertex at `p` (each |p| <= 1) with sway weights v3.x and v3.z.
    fn vertex24(p: [f32; 3], flutter: u8, stiff: u8) -> [u8; 24] {
        let mut v = [0u8; 24];
        for (i, x) in p.iter().enumerate() {
            v[i * 2..i * 2 + 2].copy_from_slice(&((x * 32767.) as i16).to_le_bytes());
        }
        (v[16], v[18]) = (flutter, stiff);
        v
    }
    /// The displacement of the vertex program at noise + time phases `p` (bend) and `q` (flutter), its last factor at 1.
    fn displaced(p: [f32; 3], w: [f32; 2], wind: [f32; 4], phase: [f32; 2], world: &[f32; 16]) -> [f32; 3] {
        let s = phase[0];
        let osc = 0.1 * (25. * s).sin() + (3. * s).cos() * (5. * s).cos() * (7. * s).cos() * s.cos();
        let len = (wind[0] * wind[0] + wind[1] * wind[1] + wind[2] * wind[2]).sqrt();
        let o: [f32; 3] = std::array::from_fn(|i| {
            let tri = ((((phase[1] * [0.3, 0.6, 0.9][i]).fract() * 2. - 1.).abs() * 2. - 1.) + 1.) * 0.5;
            p[i] + osc * 4.2 * wind[3] * wind[i] / len * (1. - w[1]) + tri * tri * (3. - 2. * tri) * 0.35 * wind[3] * 1.3 * w[0]
        });
        std::array::from_fn(|c| o[0] * world[c] + o[1] * world[4 + c] + o[2] * world[8 + c] + world[12 + c])
    }

    #[test]
    fn the_swept_box_holds_every_sway_of_the_vertex_program() {
        let world = [0.9, 0.3, -1.2, 0., -0.4, 1.7, 0.2, 0., 1.1, 0.1, 0.8, 0., 2400., -18., 900., 1.];
        let points = [([-0.5, 0., 0.25], 255u8, 0u8), ([0.5, 1., -0.75], 90, 140), ([0.1, 0.4, 0.], 0, 255)];
        let bytes: Vec<u8> = points.iter().flat_map(|&(p, a, b)| vertex24(p, a, b)).collect();
        let b = placed(&mesh_sway(&bytes, false).unwrap(), &world);
        for (dir, strength) in [([1., 0., 0.], 0.5), ([-0.4, 0.2, 0.9], 2.5)] {
            let view = FrameView::of_group_roots(&group_roots(IDENTITY, strength)).unwrap();
            let [lo, hi] = b.swept(&view);
            let mut widest = 0f32;
            for step in 0..4000 {
                let phase = [step as f32 * 0.0137, step as f32 * 0.031];
                for (p, x, z) in points {
                    let at = displaced(p, [f32::from(x) / 255., f32::from(z) / 255.], [dir[0], dir[1], dir[2], strength], phase, &world);
                    assert!((0..3).all(|c| lo[c] <= at[c] && at[c] <= hi[c]), "{at:?} outside {lo:?} {hi:?}");
                    widest = widest.max(at[2] - b.rest[1][2]).max(b.rest[0][2] - at[2]);
                }
            }
            assert!(widest > 0.2 * strength, "the sample does sway ({widest})");
        }
        // A guessed constant margin does not follow the wind; stride-20 draws stay at rest.
        let still: Vec<u8> = bytes.chunks_exact(24).flat_map(|v| v[..20].to_vec()).collect();
        let s = placed(&mesh_sway(&still, true).unwrap(), &world);
        assert_eq!((s.bend, s.flutter), ([0.; 3], [0.; 3]));
    }

    #[test]
    fn a_plant_that_only_sways_into_the_view_is_drawn() {
        let bytes: Vec<u8> = [vertex24([0., 0., 0.4], 0, 0), vertex24([0.5, 0.5, 0.6], 0, 0)].concat();
        let mut world = IDENTITY;
        world[12] = 2.;
        let b = placed(&mesh_sway(&bytes, false).unwrap(), &world);
        let seen = |wind: f32| b.visible(&FrameView::of_group_roots(&group_roots(IDENTITY, wind)).unwrap());
        assert!(!seen(0.));
        assert!(!seen(0.15), "reach 0.69 ends before the edge at 1.0");
        assert!(seen(0.25), "reach 1.16 crosses the edge at 1.0");
    }

    #[test]
    fn roots_without_one_finite_view_cull_nothing() {
        let a = group_roots(IDENTITY, 0.5);
        let mut other = IDENTITY;
        other[12] = 1.;
        assert!(FrameView::of_group_roots(&[]).is_none());
        assert!(FrameView::of_group_roots(&[a.clone(), group_roots(other, 0.5)].concat()).is_none());
        assert!(FrameView::of_group_roots(&group_roots(IDENTITY, f32::NAN)).is_none());
        let windier = FrameView::of_group_roots(&[a, group_roots(IDENTITY, -2.)].concat()).unwrap();
        assert_eq!(windier.bend, 2.);
    }

    #[test]
    fn cells_partition_the_draws_and_keep_plants_whole() {
        // 300 plants of two draws on a 20 x 15 grid, the second draws after all first ones.
        let plant = |i: usize| [(i % 20) as f32 * 7., (i / 20) as f32 * 9.];
        let roots: Vec<[f32; 2]> = (0..600).map(|i| plant(i % 300)).collect();
        let mut out = vec![];
        split((0..600).collect(), &roots, &mut out);
        assert!(out.len() >= 6 && out.iter().all(|c| c.len() >= MIN_CELL_DRAWS), "{:?}", out.iter().map(Vec::len).collect::<Vec<_>>());
        assert!(out.iter().all(|c| c.is_sorted() && c.iter().all(|&i| c.contains(&((i + 300) % 600)))));
        let mut all: Vec<usize> = out.into_iter().flatten().collect();
        all.sort_unstable();
        assert_eq!(all, (0..600).collect::<Vec<_>>());
        // One spot cannot be split; a small window is one cell.
        let mut same = vec![];
        split((0..200).collect(), &[[5., 5.]; 200], &mut same);
        split((0..95).collect(), &roots, &mut same);
        assert_eq!(same.iter().map(Vec::len).collect::<Vec<_>>(), [200, 95]);
    }
}
