//! River-only authored light visibility. A point light is exactly zero outside its source radius.
//! Reject only a radius AABB wholly outside one homogeneous view clip plane.
//! This preserves contributions while keeping off-screen source records out of the finite grid.

fn river_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_RIVER_LIGHTS").as_deref() != Ok("0"))
}

fn in_river() -> bool {
    crate::world_host::generated::plan_area().is_some_and(|(act, level)| act == 3 && matches!(level, 107 | 108))
}

pub fn enabled() -> bool {
    river_on() && in_river()
}

/// View-frustum point-light culling and camera-axis proximity sorting across ALL Acts I–V
/// zones (Nihlathak's Temple has 32–39 point lights/room, Kurast Dungeons 20–58/room, Worldstone Keep 19/room),
/// so off-screen rooms never crowd out on-screen lights past `MAX_POINTS = 64`.
/// Off: `D2R_VISIBLE_LIGHTS=0` (reverts to Act IV `107 | 108` only via [`enabled`]).
pub fn visible_cull_enabled() -> bool {
    static ALL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ALL.get_or_init(|| std::env::var("D2R_VISIBLE_LIGHTS").map_or(true, |v| v.trim() != "0")) {
        return enabled();
    }
    river_on() || !in_river()
}

/// Squared view-space distance from `position` to the camera look axis (the hero sits on the look axis in
/// gameplay framing; matches `spot_lights::insert_world`), for prioritizing the closest visible lights.
pub fn view_axis_dist_sq(position: [f32; 3], view: &[f32; 16]) -> f32 {
    let px = position[0] * view[0] + position[1] * view[4] + position[2] * view[8] + view[12];
    let py = position[0] * view[1] + position[1] * view[5] + position[2] * view[9] + view[13];
    if px.is_finite() && py.is_finite() {
        px * px + py * py
    } else {
        f32::INFINITY
    }
}

pub fn affects_view(position: [f32; 3], radius: f32, clip: &[f32; 16]) -> bool {
    if !radius.is_finite() || radius <= 0.0 || !position.iter().all(|v| v.is_finite()) {
        return false;
    }
    let corners: [[f32; 4]; 8] = std::array::from_fn(|i| {
        let point: [f32; 3] = std::array::from_fn(|axis| {
            position[axis] + if i & (1 << axis) == 0 { -radius } else { radius }
        });
        std::array::from_fn(|column| {
            point[0] * clip[column] + point[1] * clip[4 + column]
                + point[2] * clip[8 + column] + clip[12 + column]
        })
    });
    // D3D clip volume, including the reversed-depth 0 <= z <= w planes.
    !(corners.iter().all(|p| p[0] < -p[3])
        || corners.iter().all(|p| p[0] > p[3])
        || corners.iter().all(|p| p[1] < -p[3])
        || corners.iter().all(|p| p[1] > p[3])
        || corners.iter().all(|p| p[2] < 0.0)
        || corners.iter().all(|p| p[2] > p[3]))
}

pub fn is_brazier_program(path: &str) -> bool {
    matches!(path,
        "data/hd/vfx/particles/objects/braziers/hell_brazier_1/vfx_hellbrazier1_neutral.particles"
        | "data/hd/vfx/particles/objects/braziers/hell_brazier_2/vfx_hellbrazier2_neutral.particles")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn influence_culling_keeps_intersecting_bounds_and_rejects_disjoint_bounds() {
        let identity = d2r_animation::identity();
        assert!(affects_view([0.0, 0.0, 0.5], 0.1, &identity));
        assert!(affects_view([1.1, 0.0, 0.5], 0.2, &identity));
        assert!(!affects_view([2.0, 0.0, 0.5], 0.1, &identity));
        assert!(!affects_view([0.0, 0.0, -0.5], 0.1, &identity));
        assert!(!affects_view([0.0, 0.0, 1.5], 0.1, &identity));
        assert!(affects_view([0.0, 0.0, 0.0], 2.0, &identity));
        assert!(!affects_view([0.0, 0.0, 0.5], 0.0, &identity));
        assert!(!affects_view([f32::NAN, 0.0, 0.5], 1.0, &identity));
        assert!(!affects_view([0.0, 0.0, 0.5], f32::NAN, &identity));
        assert!(!affects_view([0.0, 0.0, 0.5], f32::INFINITY, &identity));
    }

    #[test]
    fn visible_cull_and_view_axis_sort_prioritize_closest_lights() {
        let identity = d2r_animation::identity();
        assert!(visible_cull_enabled(), "generalized Acts I-V frustum culling default ON");
        let near = view_axis_dist_sq([1.0, 2.0, 5.0], &identity);
        let far = view_axis_dist_sq([10.0, 12.0, 5.0], &identity);
        assert!(near < far, "near={near} far={far}");
        assert_eq!(near, 5.0);
        assert_eq!(far, 244.0);
    }
}
