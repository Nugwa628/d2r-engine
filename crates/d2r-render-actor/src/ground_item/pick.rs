use crate::map_actor::ActorMesh;
use crate::map_viewer::{M4, transform};
use d2r_map::caster_bounds::raw20_position;

pub fn nearest(meshes: &[ActorMesh], mvp: &M4, ndc: [f32; 2]) -> Option<f32> {
    let mut nearest = f32::INFINITY;
    for mesh in meshes.iter().filter(|m| !m.groups.is_empty()) {
        let points: Vec<_> = mesh
            .raw20
            .chunks_exact(20)
            .map(|row| {
                let [x, y, z] = raw20_position(row);
                let [x, y, z, w] = transform([x, y, z, 1.], mvp);
                [x - ndc[0] * w, y - ndc[1] * w, z, w]
            })
            .collect();
        for group in mesh.groups.iter() {
            let start = group.first_index as usize;
            for tri in mesh.indices[start..start + group.index_count as usize].chunks_exact(3) {
                let [a, b, c] = [0, 1, 2].map(|i| points[tri[i] as usize]);
                if a[0].min(b[0]).min(c[0]) > 0.
                    || a[0].max(b[0]).max(c[0]) < 0.
                    || a[1].min(b[1]).min(c[1]) > 0.
                    || a[1].max(b[1]).max(c[1]) < 0.
                {
                    continue;
                }
                let cross = |p: [f32; 4], q: [f32; 4]| f64::from(p[0]) * f64::from(q[1]) - f64::from(p[1]) * f64::from(q[0]);
                let weights = [cross(b, c), cross(c, a), cross(a, b)];
                if weights.iter().any(|v| *v < 0.) && weights.iter().any(|v| *v > 0.) {
                    continue;
                }
                let total: f64 = weights.iter().sum();
                if total == 0. {
                    continue;
                }
                let interpolate =
                    |i: usize| ((weights[0] * f64::from(a[i]) + weights[1] * f64::from(b[i]) + weights[2] * f64::from(c[i])) / total) as f32;
                let (z, w) = (interpolate(2), interpolate(3));
                if w > 0. && z >= 0. && z <= w {
                    nearest = nearest.min(w)
                }
            }
        }
    }
    nearest.is_finite().then_some(nearest)
}
