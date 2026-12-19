//! Ground and readiness of the client world's last completed terrain frame.
//!
//! The source floor map also contains prepared windows that have not been drawn.
//! Use the scene's terrain draw keys to select the original floor fields for the
//! completed frame. The camera and streaming still use the source floor map.

use std::sync::Arc;

use crate::map_viewer::{FloorMap, HeightField};

/// Whether a frame without a floor under the focus counts as resident once nothing is missing on screen.
pub(super) fn floorless_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_FLOORLESS_RESIDENT").map_or(true, |v| v.trim() != "0"))
}

/// How a presented frame without a floor under the focus is judged ([`TerrainFrame::floorless`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Floorless {
    /// The floor rule alone (`D2R_FLOORLESS_RESIDENT=0`).
    Off,
    /// The ground under the focus is still to come (`Source::ground_awaited`): its window is in production, or
    /// catalogued and not drawn yet. Never resident. Run r29 barbDt: the hero's window was catalogued in the frame
    /// that was judged, so it was neither missing on screen nor drawn, and the loading screen ended over black ground.
    Awaited,
    /// No ground comes there: the frame counts as resident.
    Resident,
}

#[derive(Default)]
pub(super) struct TerrainFrame {
    floors: Vec<Arc<HeightField>>,
    pub(super) associated_sample: Option<u64>,
    pub(super) visible_holes: Option<usize>,
    supports_focus: bool,
    resident: bool,
    floorless_ground: bool,
}

impl TerrainFrame {
    #[cfg(test)]
    pub(super) fn record(
        source: &FloorMap,
        drawn: &[String],
        focus_xz: [f32; 2],
        onscreen_missing: usize,
        presented: bool,
    ) -> Self {
        // The floor rule alone (D2R_FLOORLESS_RESIDENT=0); the floorless rule has its own test.
        Self::record_with_policy(source, drawn, focus_xz, onscreen_missing, presented, None, Floorless::Off)
    }

    pub(super) fn record_with_support(
        source: &FloorMap,
        drawn: &[String],
        focus_xz: [f32; 2],
        onscreen_missing: usize,
        presented: bool,
        authored_support: Option<Arc<HeightField>>,
        focus_awaited: bool,
    ) -> Self {
        let floorless = match (floorless_on(), focus_awaited) {
            (false, _) => Floorless::Off,
            (true, true) => Floorless::Awaited,
            (true, false) => Floorless::Resident,
        };
        Self::record_with_policy(source, drawn, focus_xz, onscreen_missing, presented, authored_support, floorless)
    }

    /// [`Self::record_with_support`] with the floorless rule given (`floorless`: [`Self::floorless`] applies).
    pub(super) fn record_with_policy(
        source: &FloorMap,
        drawn: &[String],
        focus_xz: [f32; 2],
        onscreen_missing: usize,
        presented: bool,
        authored_support: Option<Arc<HeightField>>,
        floorless: Floorless,
    ) -> Self {
        if !presented {
            return Self::default();
        }
        let mut frame = Self {
            associated_sample: None,
            floors: drawn.iter().filter_map(|key| source.fields.get(key).cloned()).collect(),
            visible_holes: Some(onscreen_missing),
            supports_focus: false,
            resident: false,
            floorless_ground: false,
        };
        frame.floors.extend(authored_support);
        frame.supports_focus = frame.ground(focus_xz[0], focus_xz[1]).is_some();
        frame.resident = onscreen_missing == 0 && frame.supports_focus;
        // The resident pieces' floor fixtures (bridge decks) join the cursor ray and the ground
        if !drawn.is_empty() || !frame.floors.is_empty() {
            frame.floors.extend(super::floor_physics::fields(source));
        }
        frame.floorless(source, drawn, focus_xz, onscreen_missing, floorless);
        frame
    }

    /// loadperf (root 2026-12-05 item 2; Act IV waypoint runs S4/S6: every window bound, none missing on screen,
    /// no floor under the hero, so the open thread primed for its full 30 s and the loading screen stayed up): a frame
    /// that draws windows and misses none on screen counts as resident even without a floor under the focus, unless
    /// the ground there is still to come ([`Floorless::Awaited`]). A health line names the floorless point.
    /// AUTHORED host policy; `D2R_FLOORLESS_RESIDENT=0` off.
    fn floorless(&mut self, source: &FloorMap, drawn: &[String], focus_xz: [f32; 2], onscreen_missing: usize, on: Floorless) {
        if self.resident || onscreen_missing != 0 || drawn.is_empty() {
            return;
        }
        // The fixtures (raised floors, decks) joined after the support test: they are ground too.
        let with_fixtures = self.ground(focus_xz[0], focus_xz[1]);
        static NOTED: std::sync::Mutex<Option<[i32; 2]>> = std::sync::Mutex::new(None);
        static NOTES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let at = focus_xz.map(|v| v.round() as i32);
        if NOTED.lock().map(|mut n| n.replace(at) != Some(at)).unwrap_or(false)
            && NOTES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 24
        {
            println!("world health floorless: no drawn terrain floor under the focus [{:.0}, {:.0}] with every on-screen window bound ({} drawn); fixture ground {with_fixtures:?}; {} (D2R_FLOORLESS_RESIDENT=0 off)",
                focus_xz[0], focus_xz[1], drawn.len(), match on {
                    Floorless::Resident => "counted resident",
                    Floorless::Awaited => "not resident, the ground there is still to come",
                    Floorless::Off => "not resident",
                });
        }
        if on == Floorless::Resident {
            self.resident = true;
            self.floorless_ground = with_fixtures.is_none() && source.fields.is_empty() && self.floors.is_empty();
        }
    }

    pub(super) fn ground(&self, x: f32, z: f32) -> Option<f32> {
        self.floors.iter().filter_map(|floor| floor.sample(x, z)).reduce(f32::max)
    }

    /// Use every floor in the completed frame, including streamed physics fixtures.
    /// Two distinct top fields or triangles at the same height leave attribution open.
    pub(super) fn body_support(&self, [x, _, z]: [f32; 3]) -> Option<(&Arc<HeightField>, u32, [f32; 3])> {
        if !self.resident || !x.is_finite() || !z.is_finite() { return None; }
        let height = self.ground(x, z)?;
        let mut top = self.floors.iter().filter(|f| f.sample(x, z) == Some(height));
        let floor = top.next()?;
        if top.any(|other| !Arc::ptr_eq(floor, other)) { return None; }
        Some((floor, floor.unique_triangle_at_height(x, z, height)?, [x, height, z]))
    }

    /// A unit's floor height at the logical point `(x, z)`: where its unit ray meets these floors
    /// (planar [`Self::ground`] when the unit ray is off).
    pub(super) fn unit_ground(&self, x: f32, z: f32) -> Option<f32> {
        if !crate::unit_ray::on() {
            return self.ground(x, z);
        }
        self.floors.iter().filter_map(|floor| floor.unit_ray_height(x, z, crate::unit_ray::SHEAR)).reduce(f32::max)
    }

    /// The logical ground point under a cursor ray: the first floor hit, taken back along the unit ray
    /// ([`crate::unit_ray::plan`], drharro; the hit's own X/Z when the unit ray is off).
    pub(super) fn ray_ground(&self, near: [f32; 3], ray: [f32; 3]) -> Option<[f32; 2]> {
        if !self.resident() {
            return None;
        }
        let t = self.floors.iter().filter_map(|floor| floor.ray_floor_t(near, ray)).min_by(f32::total_cmp)?;
        Some(crate::unit_ray::plan(std::array::from_fn(|i| near[i] + t * ray[i])))
    }

    /// Evidence for a completed Walk pick. The authored platform can share a height
    /// with the combined physics field or be occluded by a closer terrain surface.
    pub(super) fn walk_surface_evidence(
        &self, near: [f32; 3], ray: [f32; 3], platform: Option<&Arc<HeightField>>,
    ) -> Option<serde_json::Value> {
        if !self.resident() { return None; }
        let hits: Vec<_> = self.floors.iter()
            .filter_map(|field| Some((field, field.ray_floor_t(near, ray)?)))
            .collect();
        let first = hits.iter().map(|(_, t)| *t).min_by(f32::total_cmp)?;
        let mut winners = Vec::new();
        for &(field, t) in &hits {
            if t == first && !winners.iter().any(|other| Arc::ptr_eq(field, other)) {
                winners.push(Arc::clone(field));
            }
        }
        let platform_present = platform.is_some_and(|p| self.floors.iter().any(|f| Arc::ptr_eq(f, p)));
        let platform_first = platform.is_some_and(|p| winners.iter().any(|f| Arc::ptr_eq(f, p)));
        let hit: [f32; 3] = std::array::from_fn(|i| near[i] + first * ray[i]);
        Some(serde_json::json!({
            "hit_plan_xyz": hit, "distinct_nearest_fields": winners.len(),
            "platform_in_completed_floors": platform_present, "platform_among_nearest": platform_first
        }))
    }

    pub(super) fn may_present(&self, priming: bool) -> bool {
        self.resident || (!priming && self.supports_focus)
    }

    pub(super) fn resident(&self) -> bool {
        self.resident
    }

    pub(super) fn floorless_ground(&self) -> bool {
        self.floorless_ground
    }

    pub(super) fn has_no_floors(&self) -> bool {
        self.floors.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insert_floor(map: &mut FloorMap, key: &str, x: f32, y: f32) {
        let triangles = vec![[[x, y, 0.], [x + 10., y, 0.], [x, y, 10.]]];
        map.fields.insert(key.to_owned(), Arc::new(HeightField::from_triangles(triangles).unwrap()));
    }

    #[test]
    fn client_terrain_readiness_follows_the_presented_focus_floor() {
        let mut source = FloorMap::default();
        insert_floor(&mut source, "drawn", 0., 4.);
        insert_floor(&mut source, "prepared", 0., 9.);
        insert_floor(&mut source, "other", 20., 6.);
        let focus = [2., 2.];
        assert_eq!(source.sample(focus[0], focus[1]), Some(9.));

        let drawn = ["drawn".to_owned(), "late-floor".to_owned()];
        let frame = TerrainFrame::record(&source, &drawn, focus, 0, true);
        assert!(frame.resident());
        assert_eq!(frame.ground(2., 2.), Some(4.));
        assert_eq!(frame.ground(22., 2.), None);
        // An oblique ray hits the drawn floor at y=4, even though a higher
        // prepared triangle spans the same spot in the source floor map.
        assert_eq!(frame.ray_ground([2., 10., 2.], [0.5, -1., 0.]), Some([5., 2.]));
        assert_eq!(frame.ray_ground([22., 10., 2.], [0., -1., 0.]), None);

        assert!(frame.may_present(true));
        let pending = TerrainFrame::record(&source, &drawn, focus, 1, true);
        assert!(!pending.resident());
        assert!(!pending.may_present(true));
        assert!(pending.may_present(false));
        assert!(pending.ray_ground([2., 10., 2.], [0., -1., 0.]).is_none());

        let missing_focus = TerrainFrame::record(&source, &drawn, [22., 2.], 1, true);
        assert!(!missing_focus.may_present(false));
        let unsubmitted = TerrainFrame::record(&source, &drawn, focus, 0, false);
        assert!(!unsubmitted.may_present(false));
        assert_eq!(pending.ground(2., 2.), Some(4.));

        let uncovered = TerrainFrame::record(&source, &["other".to_owned()], focus, 0, true);
        assert!(!uncovered.resident());
        assert_eq!(uncovered.ground(2., 2.), None);
        assert_eq!(uncovered.ground(22., 2.), Some(6.));

        let empty = TerrainFrame::record(&source, &[], focus, 0, true);
        let unpresented = TerrainFrame::record(&source, &drawn, focus, 0, false);
        for frame in [TerrainFrame::default(), empty, unpresented] {
            assert!(!frame.resident());
            assert_eq!(frame.ground(2., 2.), None);
        }

        insert_floor(&mut source, "late-floor", 0., 7.);
        let ready = TerrainFrame::record(&source, &drawn, focus, 0, true);
        assert!(ready.resident());
        assert_eq!(ready.ground(2., 2.), Some(7.));
    }
}

#[cfg(test)]
mod entry_tests {
    use super::*;

    #[test]
    fn first_entry_support_still_requires_the_completed_frame_without_holes() {
        let mut source = FloorMap::default();
        let base = Arc::new(HeightField::from_triangles(vec![[[0., 4., 0.], [10., 4., 0.], [0., 4., 10.]]]).unwrap());
        source.fields.insert("drawn".into(), base);
        let support = Arc::new(HeightField::from_triangles(vec![[[20., 13., 0.], [30., 13., 0.], [20., 13., 10.]]]).unwrap());
        source.fields.insert("prepared-platform".into(), support.clone());
        let keys = ["drawn".to_owned()];
        let focus = [22., 2.];
        assert!(!TerrainFrame::record(&source, &keys, focus, 0, true).resident());
        let record = |presented, missing, at| {
            TerrainFrame::record_with_policy(&source, &keys, at, missing, presented, Some(support.clone()), Floorless::Off)
        };
        let complete = record(true, 0, focus);
        assert!(complete.resident());
        assert_eq!(complete.ground(focus[0], focus[1]), Some(13.));
        assert!(!record(false, 0, focus).resident());
        assert!(!record(true, 1, focus).may_present(true));
        assert!(!record(true, 0, [40., 2.]).resident());
    }
}

#[cfg(test)]
mod floorless_tests {
    use super::*;

    /// Every on-screen window bound, none missing, no floor under the focus: resident with the rule on,
    /// not resident with it off; a missing on-screen window or no drawn window keeps it not resident.
    #[test]
    fn floorless_focus_counts_resident_once_nothing_is_missing() {
        let mut source = FloorMap::default();
        let f = Arc::new(HeightField::from_triangles(vec![[[0., 4., 0.], [10., 4., 0.], [0., 4., 10.]]]).unwrap());
        source.fields.insert("drawn".into(), f);
        let keys = ["drawn".to_owned()];
        let off_floor = [40., 2.];
        let rec = |missing, drawn: &[String], on| TerrainFrame::record_with_policy(&source, drawn, off_floor, missing, true, None, on);
        use Floorless::{Awaited, Off, Resident};
        assert!(rec(0, &keys, Resident).resident());
        assert!(!rec(0, &keys, Off).resident());
        assert!(!rec(1, &keys, Resident).resident());
        assert!(!rec(0, &[], Resident).resident());
        // The ground under the focus is still to come (its window is in production or not drawn yet): not resident.
        assert!(!rec(0, &keys, Awaited).resident());
        // No floor is invented: the ground and the cursor ray stay empty there.
        let off_floor_on_floored_map = rec(0, &keys, Resident);
        assert_eq!(off_floor_on_floored_map.ground(off_floor[0], off_floor[1]), None);
        assert!(!off_floor_on_floored_map.floorless_ground());
        assert!(!TerrainFrame::record_with_policy(&source, &keys, [2., 2.], 0, true, None, Resident).floorless_ground());

        let empty = FloorMap::default();
        let rec_empty = |missing, drawn: &[String], on| TerrainFrame::record_with_policy(&empty, drawn, off_floor, missing, true, None, on);
        let floorless_frame = rec_empty(0, &keys, Resident);
        assert!(floorless_frame.resident());
        assert!(floorless_frame.floorless_ground());
        assert_eq!(floorless_frame.ground(off_floor[0], off_floor[1]), None);
        assert!(!rec_empty(0, &keys, Off).floorless_ground());
        assert!(!rec_empty(1, &keys, Resident).floorless_ground());
        assert!(!rec_empty(0, &[], Resident).floorless_ground());
        assert!(!rec_empty(0, &keys, Awaited).floorless_ground());

        let mut physics_only = FloorMap::default();
        let fixture = Arc::new(HeightField::from_triangles(vec![[[35., 6., 0.], [45., 6., 0.], [35., 6., 10.]]]).unwrap());
        physics_only.fields.insert("physics:0".into(), fixture);
        let on_fixture = TerrainFrame::record_with_policy(&physics_only, &keys, off_floor, 0, true, None, Resident);
        assert!(on_fixture.resident());
        assert_eq!(on_fixture.ground(off_floor[0], off_floor[1]), Some(6.));
        assert!(!on_fixture.floorless_ground());
    }
}
