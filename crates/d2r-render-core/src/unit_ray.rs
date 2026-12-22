//! The original unit ground ray for the connected client's units.
//!
//! The server owns a unit's logical ground position (act subtiles; plan HD here). The original client draws the
//! unit where the ray through that point, along the camera's view direction, meets the floor: X and Z advance by
//! `612.37244 / 499.99994` HD per HD of height (d2r-map [`UNIT_GROUND_SHEAR`], the ray's two symmetric endpoints;
//! wiki "Connected Harrogath floor projection"). The shipped
//! gameplay camera looks along the same direction (forward `(-0.61237, -0.5, -0.61237)`), so a raised unit keeps the
//! screen position of its logical ground point: the 2D placement the server's collision describes.
//!
//! Before this, the client host drew every unit straight above its logical point at the planar floor height. On
//! Harrogath's arrival deck (Y 13.2) that put the Barbarian 16.2 HD back along both axes (about 240 px up at
//! 2800x1575): the user's marked screenshot, the hireling standing in the wall, and the stair-wall crossings.
//!
//! - [`feet`]: the drawn foot of a logical point at a unit-ray height; [`plan`]: the inverse of a drawn point.
//! - [`FloorMap::unit_height`](crate::map_viewer::FloorMap::unit_height) gives that height (the highest floor
//!   along the ray, i.e. the first floor the ray meets coming from the camera).
//! - The switch is per process. Only the client's world host turns it on ([`host`]); the ES viewer keeps its planar
//!   draw (its River of Flame stair support shears on its own). `D2R_UNIT_RAY=0` keeps the planar placement.

use std::sync::atomic::{AtomicBool, Ordering};

/// Horizontal displacement per HD of height along the original unit ground ray (both X and Z).
pub const SHEAR: f32 = d2r_map::generation::ground::UNIT_GROUND_SHEAR as f32;

static HOSTED: AtomicBool = AtomicBool::new(false);

/// The client world host takes the unit ray (once at open). Off: `D2R_UNIT_RAY=0`.
pub fn host() -> bool {
    let on = std::env::var("D2R_UNIT_RAY").map_or(true, |v| v != "0");
    HOSTED.store(on, Ordering::Relaxed);
    on
}

/// Headless batches only: switch the unit ray within one launch (the before/after frames of one scene).
pub fn set_batch(on: bool) {
    HOSTED.store(on, Ordering::Relaxed);
}

/// Whether this process draws units on the unit ray.
pub fn on() -> bool {
    HOSTED.load(Ordering::Relaxed)
}

/// The drawn foot of the logical point `[x, z]` whose unit-ray floor height is `y`.
pub fn feet([x, z]: [f32; 2], y: f32) -> [f32; 3] {
    if on() { shear([x, z], y) } else { [x, y, z] }
}

/// The logical point of a drawn floor point (the inverse of [`feet`]).
pub fn plan(p: [f32; 3]) -> [f32; 2] {
    if on() { unshear(p) } else { [p[0], p[2]] }
}

/// [`plan`] without the process switch: back along the unit ray to height 0.
pub fn unshear([x, y, z]: [f32; 3]) -> [f32; 2] {
    [x - SHEAR * y, z - SHEAR * y]
}

/// [`feet`] without the process switch.
pub fn shear([x, z]: [f32; 2], y: f32) -> [f32; 3] {
    let d = SHEAR * y;
    [x + d, y, z + d]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_viewer::{FloorMap, HeightField};
    use std::sync::Arc;

    fn deck(y: f32, x0: f32, z0: f32, size: f32) -> Arc<HeightField> {
        let (x1, z1) = (x0 + size, z0 + size);
        Arc::new(HeightField::from_triangles(vec![[[x0, y, z0], [x1, y, z0], [x0, y, z1]], [[x1, y, z0], [x1, y, z1], [x0, y, z1]]]).unwrap())
    }

    /// The shear is the original endpoint ratio and the camera direction (camera forward -0.612372 / -0.5).
    #[test]
    fn shear_matches_the_camera_direction() {
        assert!((SHEAR - 0.612_372_4 / 0.5).abs() < 1e-5, "{SHEAR}");
        let [x, y, z] = shear([10., 20.], 13.217218);
        assert!((x - 10. - 16.1877).abs() < 1e-3 && (z - 20. - 16.1877).abs() < 1e-3 && y == 13.217218);
    }

    /// Harrogath's arrival: a deck at Y 13.217218. The logical point under the deck's sheared footprint stands on the
    /// deck 16.19 HD further along both axes; beside it the unit stands on the ground; the inverse returns the point.
    #[test]
    fn a_raised_deck_takes_the_unit_along_the_ray() {
        let mut floor = FloorMap::default();
        floor.fields.insert("ground".into(), deck(0., -200., -200., 600.));
        floor.fields.insert("physics:0".into(), deck(13.217218, 100., 100., 60.));
        // Logical (90, 90): the ray reaches X/Z 106.19 at the deck height, inside the deck.
        let y = floor.unit_ray_height(90., 90.).unwrap();
        assert!((y - 13.217218).abs() < 1e-4, "{y}");
        // The planar query at the logical point misses the deck (it starts at 100).
        assert_eq!(floor.sample(90., 90.), Some(0.));
        let f = shear([90., 90.], y);
        assert!((f[0] - 106.1877).abs() < 1e-3 && (f[2] - 106.1877).abs() < 1e-3);
        let back = [f[0] - SHEAR * f[1], f[2] - SHEAR * f[1]];
        assert!((back[0] - 90.).abs() < 1e-3 && (back[1] - 90.).abs() < 1e-3);
        // Far from the deck: the ground.
        assert_eq!(floor.unit_ray_height(-100., -100.), Some(0.));
        // Logical (160, 160): planar on the deck (inside 100..160), but the ray passes beyond its far edge.
        assert_eq!(floor.unit_ray_height(150., 150.), Some(0.));
        assert_eq!(floor.sample(150., 150.), Some(13.217218));
    }

    /// drharro round 2: the original ray tests floor physics only. Where it meets the collision deck
    /// (Y 13.217218), a higher visual floor model over the same spot (Y 13.3418, the Harrogath arrival) is not used;
    /// away from the collision the visual fields still answer.
    #[test]
    fn collision_floor_wins_over_a_visual_floor_model() {
        let mut floor = FloorMap::default();
        floor.fields.insert("ground".into(), deck(0., -200., -200., 600.));
        floor.fields.insert("model:deck".into(), deck(13.3418, 95., 95., 70.));
        floor.fields.insert("harrogath-arrival-platform".into(), deck(13.217218, 100., 100., 60.));
        let y = floor.unit_ray_height(90., 90.).unwrap();
        assert!((y - 13.217218).abs() < 1e-4, "{y}");
        // Only the visual model under the ray (its 95..100 rim): the visual height.
        let y = floor.unit_ray_height(80., 80.).unwrap();
        assert!((y - 13.3418).abs() < 1e-4, "{y}");
        assert_eq!(floor.unit_ray_height(-100., -100.), Some(0.));
        assert!(FloorMap::is_collision_field("physics:7") && !FloorMap::is_collision_field("0_0"));
    }

    /// The cursor: a camera ray (the shipped gameplay forward) hitting the deck at Y 13.2 goes back to the logical point
    /// where the same ray crosses height 0, so the clicked subtile is the one whose unit stands under the cursor.
    #[test]
    fn a_cursor_hit_goes_back_to_its_logical_point() {
        let dir = [-0.612_372_4_f32, -0.5, -0.612_372_4];
        let near = [500., 400., 600.];
        let hit = |y: f32| -> [f32; 3] {
            let t = (y - near[1]) / dir[1];
            std::array::from_fn(|i| near[i] + t * dir[i])
        };
        let ground = hit(0.);
        let deck = hit(13.217218);
        let back = unshear(deck);
        assert!((back[0] - ground[0]).abs() < 1e-3 && (back[1] - ground[2]).abs() < 1e-3, "{back:?} vs {ground:?}");
        // And the unit drawn there stands at the deck hit.
        let f = shear(back, 13.217218);
        assert!((0..3).all(|i| (f[i] - deck[i]).abs() < 1e-3));
    }

    /// A slope: the height the ray meets solves y = f(x + s y, z + s y).
    #[test]
    fn a_slope_is_met_where_the_ray_crosses_it() {
        // y = 0.25 * x over x in [0, 100].
        let f = Arc::new(HeightField::from_triangles(vec![[[0., 0., 0.], [100., 25., 0.], [0., 0., 100.]], [[100., 25., 0.], [100., 25., 100.], [0., 0., 100.]]]).unwrap());
        let mut floor = FloorMap::default();
        floor.fields.insert("slope".into(), f);
        let y = floor.unit_ray_height(40., 40.).unwrap();
        // y = 0.25 (40 + s y) -> y = 10 / (1 - 0.25 s)
        let want = 10. / (1. - 0.25 * SHEAR);
        assert!((y - want).abs() < 1e-3, "{y} vs {want}");
    }

    fn rect_tris(y: f32, x0: f32, z0: f32, x1: f32, z1: f32) -> [[[f32; 3]; 3]; 2] {
        [
            [[x0, y, z0], [x1, y, z0], [x0, y, z1]],
            [[x1, y, z0], [x1, y, z1], [x0, y, z1]],
        ]
    }

    fn ring(y: f32, outer: (f32, f32, f32, f32), hole: (f32, f32, f32, f32)) -> Arc<HeightField> {
        let (ox0, oz0, ox1, oz1) = outer;
        let (hx0, hz0, hx1, hz1) = hole;
        let mut tris = Vec::with_capacity(8);
        tris.extend(rect_tris(y, ox0, oz0, ox1, hz0));
        tris.extend(rect_tris(y, ox0, hz1, ox1, oz1));
        tris.extend(rect_tris(y, ox0, hz0, hx0, hz1));
        tris.extend(rect_tris(y, hx1, hz0, ox1, hz1));
        Arc::new(HeightField::from_triangles(tris).unwrap())
    }

    #[test]
    fn is_floor_model_field_identifies_prefix() {
        assert!(FloorMap::is_floor_model_field("floormodel:0"));
        assert!(!FloorMap::is_floor_model_field("physics:0"));
        assert!(!FloorMap::is_floor_model_field("0_0"));
        assert!(!FloorMap::is_floor_model_field("harrogath-arrival-platform"));
    }

    #[test]
    fn floor_model_fills_cutout_hole_and_yields_outside() {
        let mut floor = FloorMap::default();
        floor.fields.insert("physics:0".into(), ring(2.0, (0., 0., 100., 100.), (30., 30., 70., 70.)));
        floor.fields.insert("0_0".into(), ring(1.0, (0., 0., 140., 140.), (30., 30., 70., 70.)));
        floor.fields.insert("floormodel:0".into(), deck(0.5, 25., 25., 50.));

        assert!((floor.unit_ray_height(45., 45.).unwrap() - 0.5).abs() < 1e-4);
        assert!((floor.sample(45., 45.).unwrap() - 0.5).abs() < 1e-4);

        floor.fields.insert("floormodel:1".into(), deck(0.8, 40., 40., 20.));
        assert!((floor.unit_ray_height(45., 45.).unwrap() - 0.8).abs() < 1e-4);
        assert!((floor.sample(45., 45.).unwrap() - 0.8).abs() < 1e-4);

        assert!((floor.unit_ray_height(10., 10.).unwrap() - 2.0).abs() < 1e-4);
        assert!((floor.sample(10., 10.).unwrap() - 2.0).abs() < 1e-4);

        assert!((floor.unit_ray_height(115., 115.).unwrap() - 1.0).abs() < 1e-4);
        assert!((floor.sample(115., 115.).unwrap() - 1.0).abs() < 1e-4);

        assert_eq!(floor.unit_ray_height(-500., -500.), None);
        assert_eq!(floor.sample(-500., -500.), None);
    }

    #[test]
    fn floor_model_is_strictly_subordinate_even_when_higher() {
        let mut floor = FloorMap::default();
        floor.fields.insert("physics:0".into(), deck(2.0, 0., 0., 40.));
        floor.fields.insert("0_0".into(), deck(1.0, 0., 0., 100.));
        floor.fields.insert("floormodel:0".into(), deck(8.0, -50., -50., 200.));

        // Over collision + visual terrain: Tier-1 collision wins over higher Tier-3 floor model.
        assert!((floor.unit_ray_height(10., 10.).unwrap() - 2.0).abs() < 1e-4);
        assert!((floor.sample(10., 10.).unwrap() - 2.0).abs() < 1e-4);

        // Over visual terrain only: Tier-2 terrain wins over higher Tier-3 floor model.
        assert!((floor.unit_ray_height(60., 60.).unwrap() - 1.0).abs() < 1e-4);
        assert!((floor.sample(60., 60.).unwrap() - 1.0).abs() < 1e-4);

        // Over collision only (no visual terrain): Tier-1 collision still wins over higher Tier-3.
        let mut col_only = FloorMap::default();
        col_only.fields.insert("physics:0".into(), deck(2.0, 0., 0., 40.));
        col_only.fields.insert("floormodel:0".into(), deck(8.0, 0., 0., 40.));
        assert!((col_only.unit_ray_height(10., 10.).unwrap() - 2.0).abs() < 1e-4);
        assert!((col_only.sample(10., 10.).unwrap() - 2.0).abs() < 1e-4);

        // Uncovered void outside all 3 tiers returns None.
        assert_eq!(floor.unit_ray_height(-500., -500.), None);
        assert_eq!(floor.sample(-500., -500.), None);
    }

    #[test]
    fn split_heights_falls_back_to_floor_model_only_without_visual_terrain() {
        let mut floor = FloorMap::default();
        floor.fields.insert("physics:0".into(), ring(2.0, (0., 0., 100., 100.), (30., 30., 70., 70.)));
        floor.fields.insert("0_0".into(), ring(1.0, (0., 0., 140., 140.), (30., 30., 70., 70.)));
        floor.fields.insert("floormodel:0".into(), deck(8.0, 0., 0., 140.));

        let (col, vis, keys) = floor.split_heights(45., 45.);
        assert_eq!(col, None);
        assert!((vis.unwrap() - 8.0).abs() < 1e-4);
        assert_eq!(keys, vec!["floormodel:0=8.000".to_string()]);

        let (col, vis, keys) = floor.split_heights(115., 115.);
        assert_eq!(col, None);
        assert!((vis.unwrap() - 1.0).abs() < 1e-4);
        assert_eq!(keys, vec!["0_0=1.000".to_string(), "floormodel:0=8.000".to_string()]);

        let (col, vis, keys) = floor.split_heights(10., 10.);
        assert!((col.unwrap() - 2.0).abs() < 1e-4);
        assert!((vis.unwrap() - 1.0).abs() < 1e-4);
        assert_eq!(
            keys,
            vec!["0_0=1.000".to_string(), "floormodel:0=8.000".to_string(), "physics:0=2.000".to_string()]
        );

        assert_eq!(floor.split_heights(-500., -500.), (None, None, Vec::new()));
    }

    #[test]
    fn has_primary_floors_excludes_floor_model_fields() {
        let mut floor = FloorMap::default();
        assert!(!floor.has_primary_floors());

        floor.fields.insert("floormodel:0".into(), deck(0.5, 0., 0., 10.));
        assert!(!floor.has_primary_floors());

        floor.fields.insert("0_0".into(), deck(1.0, 0., 0., 10.));
        assert!(floor.has_primary_floors());

        floor.fields.remove("0_0");
        assert!(!floor.has_primary_floors());

        floor.fields.insert("physics:0".into(), deck(2.0, 0., 0., 10.));
        assert!(floor.has_primary_floors());
    }

    #[test]
    fn ray_floor_t_where_skips_rejected_closer_hit() {
        let hf = HeightField::from_triangles(vec![
            [[0., 2., 0.], [10., 2., 0.], [5., 2., 10.]],
            [[10., 0., 0.], [20., 0., 0.], [15., 0., 10.]],
        ])
        .unwrap();
        let near = [0., 3., 2.];
        let ray = [5., -1., 0.];

        let t_first = hf.ray_floor_t(near, ray).unwrap();
        assert!((t_first - 1.0).abs() < 1e-4, "{t_first}");
        assert!(((near[1] + t_first * ray[1]) - 2.0).abs() < 1e-4);

        let t_filtered = hf.ray_floor_t_where(near, ray, |p| p[0] >= 10.0).unwrap();
        assert!((t_filtered - 3.0).abs() < 1e-4, "{t_filtered}");
        assert!(((near[1] + t_filtered * ray[1]) - 0.0).abs() < 1e-4);

        assert_eq!(hf.ray_floor_t_where(near, ray, |p| p[0] >= 25.0), None);

        let dda_hf = HeightField::from_triangles(vec![
            [[0., 2., 0.], [40., 2., 0.], [20., 2., 40.]],
            [[60., 0., 60.], [100., 0., 60.], [80., 0., 100.]],
        ])
        .unwrap();
        let dda_near = [-10., 3., -10.];
        let dda_ray = [30., -1., 30.];

        let t_dda_first = dda_hf.ray_floor_t(dda_near, dda_ray).unwrap();
        assert!((t_dda_first - 1.0).abs() < 1e-4, "{t_dda_first}");
        assert!(((dda_near[1] + t_dda_first * dda_ray[1]) - 2.0).abs() < 1e-4);

        let t_dda_filtered = dda_hf.ray_floor_t_where(dda_near, dda_ray, |p| p[0] >= 50.0).unwrap();
        assert!((t_dda_filtered - 3.0).abs() < 1e-4, "{t_dda_filtered}");
        assert!(((dda_near[1] + t_dda_filtered * dda_ray[1]) - 0.0).abs() < 1e-4);
    }
}
