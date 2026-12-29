//! Charged Bolt 38 wall contact and per-segment heading on the approved chargedbolt path (CL1.skill-38).
//!
//! Wall contact (SOURCE classic, HYPOTHESIS for D2R, the collide rule every table missile already uses):
//! - Missiles.cpp sets the move-test mask of the row's `CollideType` on the path (`PATH_SetMoveTestCollisionMask`),
//!   so the mode-10 waypoint path steps through the same Step.cpp walk as every missile: the cells newly entered by
//!   one update are tested with the Size footprint; a wall / missile-barrier bit inside the mask ends the walk at the
//!   centre of the last free cell. CollideType 3 = monster | player | missile barrier (0x184), so only the missile
//!   barrier 0x4 stops a bolt (walk-only cells and low stones are flown over, approved stone rule).
//! - MissMode.cpp `MISSMODE_HandleMissileCollision`: step, lifetime - 1 (expiry first: a barrier met on the last
//!   update is the range end), then the path collision flags & 5 remove the missile without the hit handler, before
//!   the unit test of that update. The bolt's last update is the stopped one; its unit ends there (TravelSound to
//!   the lifecycle end; no explosion row; client hit 10 has no target at a barrier and starts nothing, see
//!   `charged_bolt_hit`).
//! - The D2R step test is present in the same chain (the motion70 fixture answered the world collision acceptance
//!   with "free"); its live answer is the plan grid here.
//! - `D2R_CHARGED_BOLT_WALL38=0` keeps the bolts flying through barriers (the approved diagnostic had no collision).
//!
//! Heading: at every waypoint transition the path advance recomputes the Q12 direction toward the next waypoint
//! and, for a missile unit without flag 0x40, stores the wrapped heading on the path; the non-override unit matrix
//! turns that heading into the root rotation with local +Z along the Q12 travel (eight directions checked to 1e-6).
//! Charged Bolt segments are two-subtile steps along one of the eight directions, so the heading after `k` updates
//! is exactly the direction of the segment the bolt runs on next (point `index - 1` -> point `index`). Before the
//! first update the creator's common aim is kept (HYPOTHESIS: the zero first segment leaves the creator heading).
//! The entity root must select the heading branch (`doNotInheritRotation` false, CPU test on the installed entity).
//! `D2R_CHARGED_BOLT_HEADING38=0` restores the common aim of the approved scene.
//! The owner velocity follows the heading (direction x the update's step length), as the native step is the
//! recomputed direction x stored velocity.
use crate::map_particles::castapi::chargedbolt::{inner_positions, ChargedLane, ChargedMotion};
use crate::map_particles::castapi::EffectMotion;
use d2r_game::missile_collision::{mask, path_step, BlockCause, UnknownPolicy};
use d2r_game::walkability::CollisionGrid;
use std::sync::Arc;

pub(crate) const WALL_ENV: &str = "D2R_CHARGED_BOLT_WALL38";
pub(crate) const HEADING_ENV: &str = "D2R_CHARGED_BOLT_HEADING38";
/// sorc-skills2: `=1` logs the wall receipt of every cast outside the sweep (connected cast-script runs).
pub(crate) const WALL_TRACE_ENV: &str = "D2R_CHARGED_BOLT_WALL38_TRACE";

fn switch_on(name: &str) -> bool {
    std::env::var(name).map_or(true, |value| value.trim() != "0")
}

/// Wall contact is on: the lane is on and the switch is not 0.
pub(crate) fn walls_on() -> bool {
    super::on() && switch_on(WALL_ENV)
}

/// Per-segment heading is on.
pub(crate) fn heading_on() -> bool {
    super::on() && switch_on(HEADING_ENV)
}

/// One bolt stopped by the map.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WallStop {
    pub lane: usize,
    /// The stopped update (the bolt's last).
    pub update: usize,
    /// The cell the step tried to enter.
    pub cell: [i64; 2],
    pub mask: u16,
    pub cause: BlockCause,
    /// Q16 position after the stop (centre of the last free cell).
    pub pos: [i64; 2],
    /// Q16 position before the stopped update: the last visible segment runs `from` -> `pos`.
    pub from: [i64; 2],
}

/// Walk each update of `lane` through the classic missile step on `grid` (`test_mask`, footprint `size`). A stop
/// before the last update ends the bolt there: the stopped position becomes its last and the lifetime the stopped
/// update. A stop on the last update is the range end (expiry first) and only moves the last position.
pub(crate) fn wall_stop(lane: &mut ChargedLane, grid: &CollisionGrid, size: u8, test_mask: u16) -> Option<WallStop> {
    let life = (lane.lifetime_ticks as usize).min(lane.positions.len().saturating_sub(1));
    for k in 1..=life {
        let (from, to) = (lane.positions[k - 1], lane.positions[k]);
        let step = path_step(grid, from, [to[0] - from[0], to[1] - from[1]], size, test_mask, UnknownPolicy::Block);
        let Some(blocked) = step.blocked else { continue };
        lane.positions[k] = step.pos;
        lane.positions.truncate(k + 1);
        if k == life {
            return None;
        }
        lane.lifetime_ticks = k as u32;
        return Some(WallStop { lane: lane.lane, update: k, cell: blocked.cell, mask: blocked.mask, cause: blocked.cause, pos: step.pos, from });
    }
    None
}

/// Stop the cast's bolts on the plan grid. Nothing without the grid, with
/// collision off or with the switch at 0. Returns the stops (one receipt line per cast while the sweep runs).
pub(crate) fn wall_stops(lanes: &mut [ChargedLane], size: u8) -> Vec<WallStop> {
    if !walls_on() {
        return Vec::new();
    }
    let Some(grid) = crate::map_particles::castapi::collision() else { return Vec::new() };
    let test_mask = super::charged_bolt::move_test_mask().unwrap_or_else(|| d2r_game::missile_collision::move_test_mask(3));
    let stops: Vec<WallStop> = lanes.iter_mut().filter_map(|lane| wall_stop(lane, &grid, size, test_mask)).collect();
    if super::sweep_on() {
        println!("{}", wall_receipt(lanes.len(), &stops, test_mask));
    } else if std::env::var(WALL_TRACE_ENV).is_ok_and(|v| v.trim() == "1") {
        // sorc-skills2 (CL1.skill-38): the same receipt in a connected run, for the cast-script wall check.
        eprintln!("{}", wall_receipt(lanes.len(), &stops, test_mask));
    }
    stops
}

fn wall_receipt(bolts: usize, stops: &[WallStop], test_mask: u16) -> String {
    let cells = |q: [i64; 2]| format!("[{:.2}, {:.2}]", q[0] as f64 / 65536.0, q[1] as f64 / 65536.0);
    let rows: Vec<String> = stops
        .iter()
        .map(|s| format!("lane {} update {} cell [{}, {}] mask {:#x} {:?} last segment {} -> {}", s.lane, s.update, s.cell[0], s.cell[1], s.mask, s.cause, cells(s.from), cells(s.pos)))
        .collect();
    format!(
        "906 classes Charged Bolt walls: {} of {bolts} bolt(s) stopped by the map (move-test mask {test_mask:#x}, stop bits {:#x}; {WALL_ENV}=0 off){}{}",
        stops.len(),
        mask::STOP,
        if rows.is_empty() { "" } else { ": " },
        rows.join("; ")
    )
}

/// Floor direction (viewer world, cell x -> x, y -> z) of the segment the bolt runs on after each of
/// 0 ..= lifetime updates; None before the first update (the creator heading) and after the last waypoint.
pub(crate) fn segment_headings(lane: &ChargedLane, stored_vel: i64) -> Vec<Option<[f32; 3]>> {
    let points = &lane.path.points;
    inner_positions(lane.origin_cell, points, stored_vel, lane.lifetime_ticks as usize)
        .into_iter()
        .enumerate()
        .map(|(k, (_, index))| {
            if k == 0 || index == 0 || index >= points.len() {
                return None;
            }
            let (a, b) = (points[index - 1], points[index]);
            let d = [(b[0] - a[0]) as f32, (b[1] - a[1]) as f32];
            let n = (d[0] * d[0] + d[1] * d[1]).sqrt();
            (n > 0.0).then(|| [d[0] / n, 0.0, d[1] / n])
        })
        .collect()
}

/// The approved motion with the heading of the current segment.
pub(crate) struct SegmentMotion {
    inner: ChargedMotion,
    headings: Vec<Option<[f32; 3]>>,
}

impl SegmentMotion {
    pub(crate) fn heading_after(&self, k: usize) -> [f32; 3] {
        // After the last waypoint the direction is zeroed natively; the carrier keeps the last heading.
        self.headings[..=k.min(self.headings.len() - 1)].iter().rev().flatten().next().copied().unwrap_or(self.inner.aim)
    }
}

impl EffectMotion for SegmentMotion {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        let t = t.max(0.0);
        let k = crate::map_particles::castapi::chargedbolt::updates_at(t, self.inner.lane.lifetime_ticks);
        (self.inner.lane.sample(t).0, self.heading_after(k))
    }
    fn speed_at(&self, t: f32) -> f32 {
        self.inner.speed_at(t)
    }
    /// The classic per-update unit test on the committed updates.
    fn unit_steps(&self) -> Option<crate::map_particles::hitend::UnitSteps> {
        Some(unit_steps(&self.inner.lane))
    }
}

/// The bolt's committed Q16 updates (after `wall_stop`), its
/// lifetime in updates (the stopped update after a wall stop) and the local-owner lead of `updates_at`
/// (outer + 1 updates from the first outer call on).
pub(crate) fn unit_steps(lane: &ChargedLane) -> crate::map_particles::hitend::UnitSteps {
    crate::map_particles::hitend::UnitSteps { positions: lane.positions.clone().into(), life: lane.lifetime_ticks, lead: 1 }
}

/// Sweep receipt of lane 0: the aim, the first headings and the turns over its updates.
fn heading_receipt(inner: &ChargedMotion, headings: &[Option<[f32; 3]>]) -> String {
    let life = (inner.lane.lifetime_ticks as usize).min(headings.len() - 1);
    let mut held = inner.aim;
    let mut seq = Vec::new();
    for h in headings[..=life].iter() {
        if let Some(h) = h {
            held = *h;
        }
        if seq.last() != Some(&held) {
            seq.push(held);
        }
    }
    let fmt = |v: &[f32; 3]| format!("[{:.3}, {:.3}]", v[0], v[2]);
    format!(
        "906 classes Charged Bolt heading lane 0: aim {} then {} heading change(s) over {life} updates, first {} ({}=0 keeps the aim)",
        fmt(&inner.aim),
        seq.len().saturating_sub(1),
        seq.iter().skip(1).take(6).map(fmt).collect::<Vec<_>>().join(" "),
        HEADING_ENV
    )
}

/// The unit motion of one bolt.
pub(crate) fn motion(lane: ChargedLane, anchor: [f32; 3], target: [f32; 3], stored_vel: i64) -> Arc<dyn EffectMotion> {
    let inner = ChargedMotion::new(lane, anchor, target);
    if !heading_on() {
        return Arc::new(inner);
    }
    let headings = segment_headings(&inner.lane, stored_vel);
    if super::sweep_on() && inner.lane.lane == 0 {
        println!("{}", heading_receipt(&inner, &headings));
    }
    Arc::new(SegmentMotion { inner, headings })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_particles::castapi::chargedbolt::{lanes, charged_bolt_velocity, ChargedPlan, PROGRAM};
    use d2r_game::missile_collision::move_test_mask;

    fn plan(count: usize) -> ChargedPlan {
        ChargedPlan { skill_name: "Charged Bolt".into(), level: 20, count, missile: "chargedbolt".into(), vel: 12, stored_vel: charged_bolt_velocity(12), range_frames: 98, lifetime_ticks: 77, light: Some(3), entity: "charged_bolt".into(), program: PROGRAM.into(), offset: [0.0, -0.25, 0.0] }
    }

    fn grid(w: u32, h: u32, flags: &[([i64; 2], u16)]) -> CollisionGrid {
        let n = (w * h) as usize;
        let mut g = CollisionGrid { width: w, height: h, flags: vec![0; n], known: vec![1; n], sha256: String::new() };
        for (c, f) in flags {
            g.flags[(c[1] * w as i64 + c[0]) as usize] = *f;
        }
        g
    }

    /// A barrier column ahead stops every bolt that reaches it at the update it enters, on the last free cell
    /// centre; walk-only cells (0x1, 0x8) are flown over; the open-ground lanes are unchanged (spread control).
    #[test]
    fn barrier_column_stops_bolts_walk_cells_do_not() {
        let p = plan(22);
        let (origin, target) = ([21.0, 0.0, 101.0], [81.0, 0.0, 101.0]);
        let open: Vec<_> = lanes(&p, origin, target);
        let m = move_test_mask(3);
        assert_eq!(m, 0x184);
        // Column x = 20 (world 40..42) over the whole height: missile barrier.
        let barrier: Vec<_> = (0..200).map(|y| ([20i64, y], 0x4u16 | 0x1)).collect();
        let g = grid(200, 200, &barrier);
        let mut walled = open.clone();
        let stops: Vec<_> = walled.iter_mut().filter_map(|l| wall_stop(l, &g, 1, m)).collect();
        assert_eq!(stops.len(), 22, "every bolt advances past x = 20 within 77 updates");
        for (s, l) in stops.iter().zip(&walled) {
            assert_eq!(s.cell[0], 20);
            assert_eq!(s.cause, BlockCause::Flags);
            assert_eq!(l.lifetime_ticks as usize, s.update);
            assert_eq!(l.positions.len(), s.update + 1);
            // Last free cell centre, the cell before the column.
            assert_eq!(s.pos[0], 19 * 65536 + 32768);
            // Every earlier position equals the open-ground lane (payment and spread untouched before the wall).
            let o = &open[s.lane];
            assert_eq!(&l.positions[..s.update], &o.positions[..s.update]);
            assert!(o.positions[s.update][0] >> 16 >= 20);
        }
        // Walk-only flags: no stop, no change.
        let walk: Vec<_> = (0..200).map(|y| ([20i64, y], 0x1u16 | 0x8)).collect();
        let g = grid(200, 200, &walk);
        let mut flown = open.clone();
        assert!(flown.iter_mut().all(|l| wall_stop(l, &g, 1, m).is_none()));
        assert_eq!(flown.iter().map(|l| &l.positions).collect::<Vec<_>>(), open.iter().map(|l| &l.positions).collect::<Vec<_>>());
        // An open grid changes nothing.
        let g = grid(200, 200, &[]);
        let mut same = open.clone();
        assert!(same.iter_mut().all(|l| wall_stop(l, &g, 1, m).is_none()));
        assert!(same.iter().zip(&open).all(|(a, b)| a.positions == b.positions && a.lifetime_ticks == b.lifetime_ticks));
    }

    /// A barrier met on the last update is the range end: the lifetime stays, only the last position moves.
    #[test]
    fn barrier_on_the_last_update_is_the_range_end() {
        let p = plan(1);
        let open = lanes(&p, [21.0, 0.0, 101.0], [81.0, 0.0, 101.0]).remove(0);
        let last = open.positions[77];
        let cell = [last[0] >> 16, last[1] >> 16];
        let entered_last = cell != [open.positions[76][0] >> 16, open.positions[76][1] >> 16];
        let g = grid(200, 200, &[(cell, 0x4)]);
        let mut l = open.clone();
        let stop = wall_stop(&mut l, &g, 1, 0x184);
        if entered_last && (1..77).all(|k| [open.positions[k][0] >> 16, open.positions[k][1] >> 16] != cell) {
            assert!(stop.is_none());
            assert_eq!(l.lifetime_ticks, 77);
            assert_ne!(l.positions[77], last);
        }
    }

    /// Off the grid blocks (the classic "no room" case).
    #[test]
    fn leaving_the_grid_stops_a_bolt() {
        let p = plan(3);
        let mut lanes = lanes(&p, [5.0, 0.0, 101.0], [-55.0, 0.0, 101.0]);
        let g = grid(200, 200, &[]);
        for l in lanes.iter_mut() {
            let s = wall_stop(l, &g, 1, 0x184).expect("bolt leaves at x < 0");
            assert_eq!(s.cause, BlockCause::OutsideGrid);
            assert_eq!(s.cell[0], -1);
        }
    }

    /// The installed bolt entity's root selects the unit-heading branch (`doNotInheritRotation` false), so the
    /// per-segment heading reaches the root rotation; the stored `rotationOverride` is not applied.
    #[test]
    fn installed_entity_root_takes_the_unit_heading() {
        let files = d2r_assets::gamefiles::require();
        let read = move |path: &str| files.read(path).map_err(|error| error.to_string());
        let p = crate::map_particles::castapi::chargedbolt::plan(&read, 20).unwrap();
        let path = format!("data/hd/missiles/{}.json", p.entity);
        let def: serde_json::Value = serde_json::from_slice(&read(&path).unwrap()).unwrap();
        let roots: Vec<&serde_json::Value> = def["entities"].as_array().into_iter().flatten()
            .flat_map(|e| e["components"].as_array().into_iter().flatten())
            .filter(|c| c["type"] == "UnitRootComponent")
            .collect();
        assert_eq!(roots.len(), 1, "{path}: one UnitRootComponent");
        assert_eq!(roots[0]["doNotInheritRotation"].as_bool().unwrap_or(false), false, "{path}: {}", roots[0]);
        println!("Charged Bolt entity {path}: UnitRoot doNotInheritRotation {} (unit-heading branch), rotationOverride {}", roots[0]["doNotInheritRotation"], roots[0]["rotationOverride"]);
    }

    /// The heading after `k` updates is the direction of the segment run next; the aim before the first update;
    /// each one is one of the eight unit directions; its sign matches the next real step of the bolt.
    #[test]
    fn segment_heading_follows_each_waypoint() {
        let p = plan(22);
        let (origin, target) = ([21.0, 0.0, 101.0], [81.0, 0.0, 121.0]);
        let lanes = lanes(&p, origin, target);
        let anchor = crate::map_particles::castapi::chargedbolt::cell_centre_world(lanes[0].origin_cell, 0.0);
        let diag = std::f32::consts::FRAC_1_SQRT_2;
        let mut turns = 0;
        for lane in lanes {
            let headings = segment_headings(&lane, p.stored_vel);
            assert_eq!(headings.len(), 78);
            assert!(headings[0].is_none());
            let positions = lane.positions.clone();
            let m = SegmentMotion { inner: ChargedMotion::new(lane, anchor, target), headings };
            assert_eq!(m.path(0.0).1, m.inner.aim);
            let mut last = None;
            for k in 1..77 {
                let h = m.heading_after(k);
                assert!(h.iter().all(|c| [0.0, 1.0, -1.0, diag, -diag].iter().any(|v| (c - v).abs() < 1e-6)), "{h:?}");
                let step = [positions[k + 1][0] - positions[k][0], positions[k + 1][1] - positions[k][1]];
                assert_eq!([step[0].signum() as f32, step[1].signum() as f32], [h[0].signum() * (h[0] != 0.0) as i32 as f32, h[2].signum() * (h[2] != 0.0) as i32 as f32], "update {k}");
                if last.is_some_and(|l| l != h) {
                    turns += 1;
                }
                last = Some(h);
            }
        }
        assert!(turns > 22, "the heading turns along the bolts: {turns}");
    }

    #[test]
    fn motion_uses_segment_headings_without_retail_skill38_installed() {
        let p = plan(6);
        let (origin, target) = ([21.0, 0.0, 101.0], [81.0, 0.0, 121.0]);
        let anchor = crate::map_particles::castapi::chargedbolt::cell_centre_world(crate::map_particles::castapi::chargedbolt::world_cell(origin), 0.0);
        let turns: usize = lanes(&p, origin, target)
            .into_iter()
            .map(|lane| {
                let m = motion(lane, anchor, target, p.stored_vel);
                let initial = m.path(0.0).1;
                (1..=40).filter(|&k| m.path(k as f32 / 25.0).1 != initial).count()
            })
            .sum();
        assert!(turns > 0, "generic charged-bolt paths turn per segment even when skill 38 is not installed");
    }
}
