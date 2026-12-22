//! world step 5e (monster): the camera rig and the window demand of a world host, moved from the d2r-es
//! viewer's main.rs (Mode, Rig with its impl, the chase / on-foot / fly-entry poses, the hybrid arrival rank, the
//! free-fly near-ground footprint and turn sweep, horizon, ramp). Edits: paths and pub. Every number is the
//! viewer's (AUTHORED host policy where its comment says so; the on-foot framing is the original mode 1).
use super::scene::Scene;
use super::source::{Any, Source};
use crate::map_terrain as t;
use crate::map_viewer::{self as v, Class, DepthConvention, FlyCamera, FlyInput, FlyParams};
use crate::standard_rock_component::AuthoredFrame;

/// Camera mode: AUTHORED free fly, or the original gameplay framing (mode 1,
/// FOV 3.4367) over a ground focus moved with WASD at the original run speed.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Fly,
    Gameplay([f32; 3]),
}

#[derive(Clone, Copy)]
pub struct Rig {
    pub cam: FlyCamera,
    pub mode: Mode,
    pub params: FlyParams,
    pub view_distance: f32,
    pub prev_eye: [f32; 3],
    pub velocity: [f32; 2],
    /// Generated mode: production lead along the flight direction (s), see `classes`.
    pub generated_lead: Option<f32>,
    /// arrow `--play`: minimum footprint distance in free fly (the gameplay distance), so
    /// F-fly from the gameplay pose (eye ~890 HD from its focus) keeps the ground in view.
    pub fly_min_distance: f32,
    /// arrow play (AUTHORED, user request 2026-11-19): chase framing distance behind the
    /// player; None = the original mode-1 gameplay framing.
    pub chase: Option<f32>,
    /// Chase yaw (deg): the player's spawn facing, so the camera starts behind the player.
    pub chase_yaw: f32,
    /// Near plane (HD) of the free-fly projection (Mode::Fly only); the on-foot cameras
    /// keep v::ORIGINAL_NEAR.
    pub fly_near: f32,
    /// Ramp clock of the free-fly movement keys.
    pub flyfeel: super::flycam::FlyFeel,
    /// On-foot eye distance (HD) along the ORIGINAL mode-1 view direction;
    /// PageUp/PageDown change only this distance, Home resets it to v::ORIGINAL_MODE1_DISTANCE.
    pub foot_distance: f32,
    /// Smoothed free-fly yaw rate (deg/s) and the last yaw, for the turn sweep.
    pub yaw_rate: f32,
    pub prev_yaw: f32,
}

pub const CHASE_START: f32 = 30.;
pub const CHASE_MIN: f32 = 14.;
pub const CHASE_MAX: f32 = 400.;
pub const CHASE_PITCH_DEG: f32 = -40.;
/// Look-at height above the player's feet (HD units, about the chest).
pub const CHASE_TARGET_HEIGHT: f32 = 6.;
pub const CHASE_STEP: f32 = 1.2;
/// AUTHORED free-fly floor clearance in play mode (user request: no 12-unit blocker; the
/// camera only stays above the floor surface). The original near plane (10) still applies.
pub const PLAY_FLY_MARGIN: f32 = 1.;
/// AUTHORED free-fly near plane with --play (root/user 2026-11-19: zoom into the sorceress's
/// face; the original near plane 10 clipped her). Host projection only: every pass reads the
/// near plane from the frame's projection (P[14] of the reversed infinite projection).
/// 0.1 HD: the head (~1.2 HD tall) fills a 60 deg frame from ~1 HD, inside the earlier 1 HD near.
pub const FLY_NEAR: f32 = 0.1;
/// AUTHORED free-fly speed steps (user request: fly to the face): each wheel notch in free fly
/// multiplies the fly speed by FLY_SPEED_STEP (wheel in = slower), within FLY_SPEED_RANGE HD/s.
pub const FLY_SPEED_STEP: f32 = 1.5;
/// arrow plans: catalogue / GPU window bound when neither flag is given = the plan's stamped
/// windows (at least the --generated default), at most this many (a 96x56-tile Blood Moor has 24;
/// the int5 note gives ~0.55 GiB job memory per catalogued window).
/// arrow memory (AUTHORED host limit, release criterion): the whole plan stays catalogued (rows only)
/// and Source::release_store drops the store payloads of windows outside prepared/desired/wanted
/// (bank_template release_payloads). A cap of 16 instead (campwalk3101a) re-produced 28 of 30 windows,
/// p99 458 ms, commit peak 28.4 GiB. A plan with more stamped windows than `--plan-catalogue N`
/// streams with moving demand and retires windows behind the camera.
pub const PLAN_CATALOGUE_MAX: usize = 40;
/// A camera step longer than this in one frame is a travel (waypoint, portal, respawn),
/// not a flight: it gives no ground velocity. One window; `castspawn::TRAVEL_JUMP_HD` is the same length.
/// Run r29 barbDt: the waypoint jump of 1350 HD in one frame read as a flight at 65 000 HD/s, and the producer
/// swept its lookahead along it.
pub const TRAVEL_STEP_HD: f32 = 160.;
/// `moved`: the camera's ground step (x, z) of one frame.
pub fn travel_step(moved: [f32; 2]) -> bool {
    moved[0].hypot(moved[1]) > TRAVEL_STEP_HD
}
/// `D2R_PRODUCE_HERO_FIRST=0`: the standing demand is produced nearest to the footprint centre
/// first, as before (A/B).
fn hero_first() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PRODUCE_HERO_FIRST").map_or(true, |v| v.trim() != "0"))
}
/// AUTHORED: prepared/bound ring around the footprint for a plan that fits (half a window).
pub const PLAN_RING_HD: f32 = 80.;
pub const FLY_SPEED_RANGE: [f32; 2] = [0.25, 600.];
pub fn chase_pose(focus: [f32; 3], d: f32, yaw_deg: f32) -> FlyCamera {
    let (y, p) = (yaw_deg.to_radians(), CHASE_PITCH_DEG.to_radians());
    let f = [p.cos() * y.sin(), p.sin(), p.cos() * y.cos()];
    let t = [focus[0], focus[1] + CHASE_TARGET_HEIGHT, focus[2]];
    FlyCamera { eye: [t[0] - f[0] * d, t[1] - f[1] * d, t[2] - f[2] * d], yaw_deg, pitch_deg: CHASE_PITCH_DEG }
}
/// flyfix AUTHORED on-foot zoom range (HD eye distance along the original mode-1 view
/// direction; user zip -11: "zooming way out in wasd walk mode flips the camera view to behind the
/// character"). No original rule (D2R mode 1 has no zoom). Existing numbers only: zoom in down to
/// CHASE_MAX, zoom out two CHASE_STEP notches past the original distance; one PageUp/PageDown press
/// = one CHASE_STEP notch. The view direction (azimuth and pitch) never changes on foot.
pub const FOOT_ZOOM_RANGE: [f32; 2] = [CHASE_MAX, v::ORIGINAL_MODE1_DISTANCE * CHASE_STEP * CHASE_STEP];
/// The original mode-1 framing over `focus` with the eye at `distance` HD along the
/// original view direction (v::ORIGINAL_MODE1_DISTANCE = FlyCamera::original_pose).
pub fn foot_pose(focus: [f32; 3], distance: f32) -> FlyCamera {
    let mut c = FlyCamera::original_pose(focus);
    let s = distance / v::ORIGINAL_MODE1_DISTANCE;
    let o = v::ORIGINAL_MODE1_OFFSET;
    c.eye = [focus[0] + o[0] * s, focus[1] + o[1] * s, focus[2] + o[2] * s];
    c
}
/// flyfix (user zip -11: "when we switch to fly mode it starts right behind the sorc at a near
/// camera angle ... same cam position, just different perspective pov"): the free-fly entry pose =
/// the chase framing at CHASE_START HD, pitch CHASE_PITCH_DEG, looking at the player from the same
/// azimuth as the original mode-1 gameplay framing (existing AUTHORED chase numbers, none new).
pub fn fly_entry_pose(focus: [f32; 3]) -> FlyCamera {
    chase_pose(focus, CHASE_START, FlyCamera::original_pose(focus).yaw_deg)
}

fn live_aspect() -> f32 {
    let ext = super::sr::scene_ext();
    ext[0] as f32 / ext[1].max(1) as f32
}

impl Rig {
    pub fn vfov(&self) -> f32 {
        match self.mode {
            Mode::Gameplay(_) if self.chase.is_none() => v::ORIGINAL_VFOV_DEG,
            _ => self.params.vfov_deg,
        }
    }
    /// The on-foot camera over `focus`: chase framing or the original mode-1 framing.
    pub fn pose(&self, focus: [f32; 3]) -> FlyCamera {
        match self.chase {
            Some(d) => chase_pose(focus, d, self.chase_yaw),
            None => foot_pose(focus, self.foot_distance),
        }
    }
    /// Zoom (notches, + = in) of the on-foot camera. flyfix: a pure distance change along the
    /// current framing's own direction, clamped; it never switches between the chase framing and the
    /// original framing (before: past CHASE_MAX it flipped to the original framing and back).
    /// The chase framing exists only with `--camera chase` and stays within CHASE_MIN..CHASE_MAX.
    pub fn zoom(&mut self, notches: f32) {
        let k = CHASE_STEP.powf(-notches);
        match self.chase.as_mut() {
            Some(d) => *d = (*d * k).clamp(CHASE_MIN, CHASE_MAX),
            None => self.foot_distance = (self.foot_distance * k).clamp(FOOT_ZOOM_RANGE[0], FOOT_ZOOM_RANGE[1]),
        }
        self.repose();
    }
    /// The original game framing again (original distance; a `--camera
    /// chase` rig keeps its chase framing at CHASE_START).
    pub fn reset_view(&mut self) {
        self.foot_distance = v::ORIGINAL_MODE1_DISTANCE;
        if let Some(d) = self.chase.as_mut() {
            *d = CHASE_START;
        }
        self.repose();
    }
    pub fn repose(&mut self) {
        if let Mode::Gameplay(f) = self.mode {
            self.cam = self.pose(f);
            self.prev_eye = self.cam.eye;
        }
    }
    pub fn step(&mut self, input: &FlyInput, dt: f32, floor: &dyn Fn(f32, f32) -> Option<f32>) -> v::StepRecord {
        self.step_with_play_focus(input, dt, floor, false)
    }
    pub fn step_with_play_focus(&mut self, input: &FlyInput, dt: f32, floor: &dyn Fn(f32, f32) -> Option<f32>, resolved_play_focus: bool) -> v::StepRecord {
        let (chase, chase_yaw, foot_distance) = (self.chase, self.chase_yaw, self.foot_distance);
        let rec = match &mut self.mode {
            Mode::Fly => {
                // Speed by clearance, ramp, tap step, step cap (AUTHORED, orbfly.rs).
                let (p, d) = self.flyfeel.frame(input, dt, &self.params, &self.cam, floor);
                self.cam.step(input, d, &p, floor)
            }
            Mode::Gameplay(focus) => {
                // Ground-relative WASD (screen up = view direction on the ground).
                let (f, r) = (self.cam.forward(), self.cam.right());
                let fl = (f[0] * f[0] + f[2] * f[2]).sqrt().max(1e-6);
                let ax = |p: bool, n: bool| (p as i32 - n as i32) as f32;
                let (a, b) = (ax(input.forward, input.back), ax(input.right, input.left));
                let mut d = [f[0] / fl * a + r[0] * b, f[2] / fl * a + r[2] * b];
                let l = (d[0] * d[0] + d[1] * d[1]).sqrt();
                let s = t::RUN_HD_UNITS_PER_SECOND * if input.fast { self.params.fast_multiplier } else { 1. } * dt.clamp(0., v::ORIGINAL_DT_CLAMP_S);
                if l > 1e-6 {
                    d = [d[0] / l * s, d[1] / l * s];
                }
                focus[0] += d[0];
                focus[2] += d[1];
                if !resolved_play_focus {
                    focus[1] = floor(focus[0], focus[2]).unwrap_or(v::FALLBACK_FLOOR_Y);
                }
                self.cam = match chase {
                    Some(d) => chase_pose(*focus, d, chase_yaw),
                    None => foot_pose(*focus, foot_distance),
                };
                let (h, known) = v::probe_floor(self.cam.eye[0], self.cam.eye[2], self.params.probe_radius, floor);
                v::StepRecord { eye: self.cam.eye, floor: h, floor_known: known, clamped: false, moved: (d[0] * d[0] + d[1] * d[1]).sqrt() }
            }
        };
        let dt = dt.max(1e-4);
        let moved = [self.cam.eye[0] - self.prev_eye[0], self.cam.eye[2] - self.prev_eye[2]];
        self.velocity = if travel_step(moved) { [0., 0.] } else { [moved[0] / dt, moved[1] / dt] };
        self.prev_eye = self.cam.eye;
        self.yaw_rate = turn_rate_step(self.yaw_rate, self.prev_yaw, self.cam.yaw_deg, dt, self.mode == Mode::Fly);
        self.prev_yaw = self.cam.yaw_deg;
        self.zoom_depth();
        rec
    }
    /// The gameplay linear-depth range follows the on-foot zoom
    /// (original framing only; free fly and chase keep the fixed range). D2R_ZOOM_DEPTH_RANGE=0 off.
    pub fn zoom_depth(&self) {
        let d = (matches!(self.mode, Mode::Gameplay(_)) && self.chase.is_none()).then_some(self.foot_distance);
        let before = crate::zoom_depth::range();
        let (min, max) = crate::zoom_depth::set_eye_distance(d);
        if (min, max) != before {
            println!("906 zoomdepth linear-depth range ({min:.1}, {max:.1}) at eye distance {} (D2R_ZOOM_DEPTH_RANGE=0 = fixed 550..1060)", d.map_or("fixed (fly/chase)".to_string(), |d| format!("{d:.1}")));
        }
    }
    pub fn toggle_gameplay(&mut self, floor: &dyn Fn(f32, f32) -> Option<f32>) {
        self.mode = match self.mode {
            Mode::Fly => {
                // Focus = ground point on the view ray (or below the eye when looking up).
                let f = self.cam.forward();
                let e = self.cam.eye;
                let g = floor(e[0], e[2]).unwrap_or(v::FALLBACK_FLOOR_Y);
                let tt = if f[1] < -1e-3 { (g - e[1]) / f[1] } else { 0. };
                let fx = [e[0] + f[0] * tt.min(2000.), g, e[2] + f[2] * tt.min(2000.)];
                let focus = [fx[0], floor(fx[0], fx[2]).unwrap_or(v::FALLBACK_FLOOR_Y), fx[2]];
                self.cam = FlyCamera::original_pose(focus);
                Mode::Gameplay(focus)
            }
            Mode::Gameplay(_) => Mode::Fly,
        };
        self.prev_eye = self.cam.eye;
    }
    /// Near plane of the current projection: fly_near in free fly, the original 10 on foot.
    pub fn near(&self) -> f32 {
        if self.mode == Mode::Fly { self.fly_near } else { v::ORIGINAL_NEAR }
    }
    pub fn frame(&self, seconds: f32) -> AuthoredFrame {
        let ext = super::sr::scene_ext();
        // On foot: original "Perspective" off = orthographic, on = reversed-infinite perspective;
        // the game's Zoom command scales P00/P11 by 1/ortho_scale(z) or perspective_scale(z) (frame(0.) = queries: no step).
        let projection = if matches!(self.mode, Mode::Gameplay(_)) && self.chase.is_none() {
            use crate::camera::zoom;
            let z = if seconds > 0. { zoom::viewer::step(seconds) } else { zoom::viewer::zoom() };
            crate::camera::foot_projection_mode(ext[0] as f32, ext[1] as f32, self.foot_distance, !self.orthographic(), z)
        } else {
            let aspect = ext[0] as f32 / ext[1].max(1) as f32;
            let mut p = v::perspective_with_aspect(self.vfov(), aspect, DepthConvention::ReversedInfinite);
            // Reversed infinite far: (P22, P32) = (0, near), so the near plane is P[14] alone.
            debug_assert!(p[10] == 0. && p[14] == v::ORIGINAL_NEAR);
            p[14] = self.near();
            p
        };
        // The original screen shake moves the on-foot eye only (frame(0.) = projection / footprint queries)
        let mut cam = self.cam;
        if seconds > 0. && matches!(self.mode, Mode::Gameplay(_)) && self.chase.is_none() {
            let d = crate::camera::shake::viewer::step(seconds).0;
            cam.eye = [0, 1, 2].map(|i| cam.eye[i] + d[i]);
        }
        AuthoredFrame { width: ext[0], height: ext[1], seconds, view: cam.view(), projection } // Scene (render) size
    }
    /// camera: the on-foot original framing draws orthographic (original "Perspective" off).
    pub fn orthographic(&self) -> bool {
        matches!(self.mode, Mode::Gameplay(_)) && self.chase.is_none() && crate::camera::orthographic_on()
    }
    pub fn footprint(&self) -> [f32; 4] {
        let d = if let Mode::Gameplay(_) = self.mode { self.view_distance.max(2. * v::ORIGINAL_MODE1_DISTANCE) } else { self.view_distance.max(self.fly_min_distance) };
        let mut fp = v::ground_footprint_with_aspect(&self.cam, self.vfov(), live_aspect(), v::FALLBACK_FLOOR_Y, d);
        if self.orthographic() {
            // Union with the orthographic volume's ground footprint.
            let p = self.frame(0.).projection;
            let o = crate::camera::ortho_ground_footprint(&self.cam, [2. / p[0], 2. / p[5]], v::FALLBACK_FLOOR_Y);
            fp = [fp[0].min(o[0]), fp[1].min(o[1]), fp[2].max(o[2]), fp[3].max(o[3])];
        }
        if self.mode == Mode::Fly { fly_near_ground(fp, self.cam.eye) } else { fp }
    }
    pub fn classes(&self, src: &Source, horizon: f32) -> Vec<(usize, Class, u64)> {
        // orbfly B5 (AUTHORED host policy): Visible windows ranked by ground distance from the
        // fly eye (on foot: the player), nearest first (v::rank_visible_by_distance).
        let near = match self.mode {
            Mode::Gameplay(f) => [f[0], f[2]],
            Mode::Fly => [self.cam.eye[0], self.cam.eye[2]],
        };
        let (hybrid_player, hybrid_margin) = if let Some(g) = src.generated.as_ref().filter(|_| super::generated::hybrid_runtime().is_some()) {
            let player = src.anchor.filter(|_| matches!(self.mode, Mode::Gameplay(_)));
            let support = player.filter(|_| !src.first_frame);
            g.set_hybrid_player(support);
            let margin = player.and_then(|p| {
                let near = g.hybrid_launch_near(p);
                (near || !src.first_frame).then_some(if near {
                    HYBRID_START_MARGIN
                } else if g.hybrid_stopped() {
                    HYBRID_STOP_MARGIN
                } else {
                    HYBRID_TURN_MARGIN
                })
            });
            (support, margin)
        } else {
            (None, None)
        };
        let mut c = self.classes_by_footprint(src, horizon, hybrid_margin);
        if v::offscreen_rank_on() {
            // arrow B (root 22:37, AUTHORED host policy): the same draw test as the on-screen hole
            // metric; off-screen footprint corners rank below velocity lookahead (v::rank_visible_draw_first).
            let (f, fp) = (self.frame(0.), self.footprint());
            v::rank_visible_draw_first(&mut c, |i| src.tiles[i].bounds, near, &|b| v::hit(b, &fp) && v::window_in_frustum(b, &f.view, &f.projection));
        } else {
            v::rank_visible_by_distance(&mut c, |i| src.tiles[i].bounds, near);
        }
        if let Some(player) = hybrid_player {
            let support = super::generated::hybrid_support_bounds(player);
            for (bounds, id) in src.classify_tiles() {
                if !v::hit(&bounds, &support) { continue; }
                let rank = super::generated::hybrid_support_rank(bounds, player);
                if let Some(entry) = c.iter_mut().find(|(i, _, _)| *i == id) {
                    if v::demand_tier(entry.1, entry.2) != 0 {
                        *entry = (id, Class::Lookahead, rank);
                    }
                } else {
                    c.push((id, Class::Lookahead, rank));
                }
            }
            c.sort_by_key(|x| (v::demand_tier(x.1, x.2), x.2, x.0));
        }
        c
    }
    pub fn classes_by_footprint(&self, src: &Source, horizon: f32, hybrid_margin: Option<f32>) -> Vec<(usize, Class, u64)> {
        let speed = (self.velocity[0] * self.velocity[0] + self.velocity[1] * self.velocity[1]).sqrt();
        if let (Some(lead), true) = (self.generated_lead, src.generated.is_some()) {
            // Generated mode (AUTHORED, memory bound): no all-yaw disc and no ring. Classes =
            // visible + velocity lookahead within the preparation horizon; production demand =
            // the footprint swept along the ground velocity for `lead` seconds (stationary:
            // the footprint grown by 80 HD), ordered by the time until the sweep covers a
            // window. Windows behind the camera leave the demand and the catalogue.
            let fp = self.footprint();
            if let Some(turn_margin) = hybrid_margin {
                // A true on-screen prediction avoids spending upload slots on the
                // distant cells of the camera's much larger footprint rectangle.
                // Eight seconds covers the observed 381-frame terrain re-upload.
                let ahead = 8.;
                let d = self.velocity.map(|v| v * ahead);
                let area = [fp[0].min(fp[0] + d[0]) - turn_margin, fp[1].min(fp[1] + d[1]) - turn_margin,
                    fp[2].max(fp[2] + d[0]) + turn_margin, fp[3].max(fp[3] + d[1]) + turn_margin];
                let frame = self.frame(0.);
                let draw = |bounds: &[f32; 4]| v::hit(bounds, &fp) && v::window_in_frustum(bounds, &frame.view, &frame.projection);
                let arrival = |bounds: &[f32; 4]| hybrid_view_arrival(*bounds, self.velocity, ahead, turn_margin, &draw);
                src.request_area(area, Some((fp, self.velocity)), Some(super::generated::CameraDemand::HybridArrival(&arrival)));
                return src.classify_tiles().into_iter().filter_map(|(bounds, id)| {
                    let time = arrival(&bounds)?;
                    let class = if time == 0 { Class::Visible } else { Class::Lookahead };
                    Some((id, class, time))
                }).collect();
            }
            let (dx, dz) = (self.velocity[0] * lead, self.velocity[1] * lead);
            // prep P1: before the first presented frame a stationary start demands only its
            // footprint (the visible windows); a moving (anticipated) start keeps its sweep.
            let grow = if speed > 1. { 16. } else if src.first_frame { 0. } else { 80. };
            let mut area = [fp[0].min(fp[0] + dx) - grow, fp[1].min(fp[1] + dz) - grow, fp[2].max(fp[2] + dx) + grow, fp[3].max(fp[3] + dz) + grow];
            // In a free-fly turn the footprints the turn reaches
            // within TURN_LEAD_S are produced and classified Lookahead before they come on screen.
            let aspect = live_aspect();
            let sweep = if self.mode == Mode::Fly && !src.first_frame && turn_sweep_on() {
                turn_sweep(&self.cam, self.yaw_rate, &|c| {
                    fly_near_ground(
                        v::ground_footprint_with_aspect(c, self.vfov(), aspect, v::FALLBACK_FLOOR_Y, self.view_distance.max(self.fly_min_distance)),
                        c.eye,
                    )
                })
            } else {
                vec![]
            };
            for (b, _) in &sweep {
                area = [area[0].min(b[0]), area[1].min(b[1]), area[2].max(b[2]), area[3].max(b[3])];
            }
            // arrow B: the producer ranks off-screen footprint corners below the swept windows.
            let f = self.frame(0.);
            let onscreen = |b: &[f32; 4]| v::hit(b, &fp) && v::window_in_frustum(b, &f.view, &f.projection);
            // On foot the standing demand is produced on screen first, nearest to the hero first.
            let hero = match self.mode {
                Mode::Gameplay(f) if hero_first() => Some([f[0], f[2]]),
                _ => None,
            };
            let view = v::offscreen_rank_on().then(|| match hero {
                Some(p) => super::generated::CameraDemand::DrawNear(&onscreen, p),
                None => super::generated::CameraDemand::Draw(&onscreen),
            });
            src.request_area(area, Some((fp, self.velocity)), view);
            // With a plan that fits, the windows within PLAN_RING_HD of
            // the footprint stay prepared and bound (Ring), so the next window is ready before it comes
            // into view. Whole-plan residency was tried and rejected: 30 prepared windows = 17 GiB plus
            // 16 GiB catalogue content (commit 38 GiB) and the GPU uploads stalled.
            let ring = if src.plan_ring && !src.first_frame { src.ramp.map_or(PLAN_RING_HD, |(r, _)| r.min(PLAN_RING_HD)) } else { 0. };
            let tiles = src.classify_tiles();
            let mut c = v::classify(&tiles, fp, fp, self.velocity, horizon, ring);
            turn_lookahead(&mut c, &tiles, &sweep);
            // The ramp radius stays 0 until the demand
            // drains, and on a walk it does not drain (new Visible windows keep coming: first step at frame
            // 810 in 50warm2). An already produced window next to the footprint (seed window 64-0) was then
            // prepared and uploaded only once Visible: a 1.0 s on-screen hole. Windows within PLAN_RING_HD
            // that hold their store payload join the Ring now; nothing new is produced for them, so the
            // ramp still paces production. D2R_PRODUCED_RING=0: off.
            if src.plan_ring && !src.first_frame && ring < PLAN_RING_HD && !std::env::var("D2R_PRODUCED_RING").is_ok_and(|v| v == "0") {
                let produced = |i: usize| {
                    let k = &src.tiles[i].key;
                    src.rows.contains_key(k) && !src.released.contains(k)
                };
                let near: Vec<_> = v::classify(&tiles, fp, fp, [0., 0.], 0., PLAN_RING_HD).into_iter().filter(|x| x.1 == Class::Ring && produced(x.0) && !c.iter().any(|y| y.0 == x.0)).collect();
                c.extend(near);
                c.sort_by_key(|x| (x.1, x.2, x.0));
            }
            return c;
        }
        // All-yaw view disc, grown by what the camera can travel in the horizon at
        // fly speed: a turn or a change of direction finds its windows prepared.
        let reach = horizon * speed.max(self.params.speed);
        let look = if let Mode::Gameplay(_) = self.mode { self.footprint() } else { v::look_box(&self.cam, self.view_distance + reach) };
        let (fp, ring) = (self.footprint(), (horizon * speed).max(80.));
        // Generated mode: produce the windows this classification can reach (no-op when pinned).
        src.request_area([look[0].min(fp[0] - ring), look[1].min(fp[1] - ring), look[2].max(fp[2] + ring), look[3].max(fp[3] + ring)], Some((fp, self.velocity)), None);
        v::classify(&src.classify_tiles(), fp, look, self.velocity, horizon, ring)
    }
    pub fn focus(&self) -> [f32; 3] {
        match self.mode {
            Mode::Gameplay(f) => f,
            Mode::Fly => v::view_focus(&self.cam, v::FALLBACK_FLOOR_Y, self.view_distance),
        }
    }
}

pub const HYBRID_TURN_MARGIN: f32 = 120.;
pub const HYBRID_START_MARGIN: f32 = 160.;
/// Standing still, the next walk may start in any direction. Two windows
/// past the view are previewed while the producers would otherwise idle.
pub const HYBRID_STOP_MARGIN: f32 = 320.;
/// Stop previews rank as distant lookahead: last in production order and
/// below every real demand for GPU residency.
pub const HYBRID_STOP_RANK: u64 = 60_000;

pub fn hybrid_view_arrival(bounds: [f32; 4], velocity: [f32; 2], horizon: f32, turn_margin: f32, draw: &dyn Fn(&[f32; 4]) -> bool) -> Option<u64> {
    let draw_from = |[dx, dz]: [f32; 2]| draw(&[bounds[0] - dx, bounds[1] - dz, bounds[2] - dx, bounds[3] - dz]);
    let moving = velocity[0].abs().max(velocity[1].abs()) > 1.;
    let steps = if moving { (horizon * 2.).ceil() as u64 } else { 0 };
    let arrival = (0..=steps).find_map(|step| {
        let t = step as f32 * 0.5;
        draw_from(velocity.map(|v| v * t)).then_some(step * 500)
    });
    if arrival == Some(0) { return arrival; }
    let stop = turn_margin >= HYBRID_STOP_MARGIN;
    let preview = [80., HYBRID_TURN_MARGIN, HYBRID_START_MARGIN, HYBRID_STOP_MARGIN].into_iter()
        .take_while(|m| *m <= turn_margin)
        .enumerate()
        .find(|&(_, m)| [[-m, 0.], [m, 0.], [0., -m], [0., m]].into_iter().any(draw_from))
        .map(|(step, m)| if stop && m > HYBRID_TURN_MARGIN {
            HYBRID_STOP_RANK + (step as u64 - 2) * 1500
        } else {
            3000 + step as u64 * 1500
        });
    // A bend may still be ahead along the current axis. Preview both sides
    // of that near point while the player is still moving towards it.
    let bend = if moving && turn_margin >= HYBRID_TURN_MARGIN {
        let [dx, dz] = velocity.map(|v| v * horizon.min(2.));
        let lateral = if velocity[0].abs() > velocity[1].abs() {
            [0., HYBRID_TURN_MARGIN]
        } else {
            [HYBRID_TURN_MARGIN, 0.]
        };
        [-1., 1.].into_iter().any(|side| draw_from([dx + side * lateral[0], dz + side * lateral[1]]))
            .then_some(5500)
    } else {
        None
    };
    arrival.into_iter().chain(preview).chain(bend).min()
}

/// flyfix AUTHORED (user zip -11 "the map keeps clipping in fly mode", row B5): in free fly the
/// windows around the camera's own ground point always join the Visible footprint, within
/// PLAN_RING_HD (existing number: half a window) of the eye, whatever the pitch.
pub fn fly_near_ground(fp: [f32; 4], eye: [f32; 3]) -> [f32; 4] {
    let r = PLAN_RING_HD;
    [fp[0].min(eye[0] - r), fp[1].min(eye[2] - r), fp[2].max(eye[0] + r), fp[3].max(eye[2] + r)]
}

/// turnring (AUTHORED host limits, root 02:41: windows coming on screen in a fast free-fly turn
/// stayed unbound up to ~1 s, a black band; production + add take 0.3-1.3 s per window). The turn
/// sweep looks this far ahead along the smoothed yaw rate, in TURN_STEP_S steps, at most
/// TURN_SWEEP_MAX_DEG of yaw; slower turns than TURN_MIN_RATE_DEG_S have no sweep.
pub const TURN_LEAD_S: f32 = 0.75;
pub const TURN_STEP_S: f32 = 0.125;
pub const TURN_SWEEP_MAX_DEG: f32 = 120.;
pub const TURN_MIN_RATE_DEG_S: f32 = 10.;
/// D2R_TURN_SWEEP=0: no turn sweep (the former fly demand).
pub fn turn_sweep_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_TURN_SWEEP").map_or(true, |v| v != "0");
        println!("906 turnring turn sweep {} (AUTHORED: lead {TURN_LEAD_S} s in {TURN_STEP_S} s steps, at most {TURN_SWEEP_MAX_DEG} deg, from {TURN_MIN_RATE_DEG_S} deg/s; D2R_TURN_SWEEP=0 off)", if on { "ON" } else { "OFF" });
        on
    })
}
/// Smoothing of the measured yaw rate per frame (exponential, AUTHORED).
pub const TURN_RATE_SMOOTH: f32 = 0.3;
/// The smoothed yaw rate after a step: wrapped yaw delta / dt, exponentially smoothed; 0 off fly.
pub fn turn_rate_step(rate: f32, prev_yaw: f32, yaw: f32, dt: f32, fly: bool) -> f32 {
    if !fly {
        return 0.;
    }
    let d = (yaw - prev_yaw + 540.).rem_euclid(360.) - 180.;
    rate + TURN_RATE_SMOOTH * (d / dt.max(1e-4) - rate)
}
/// The footprints (box, seconds ahead) of the camera turned along `rate` (deg/s) within
/// TURN_LEAD_S; empty below TURN_MIN_RATE_DEG_S.
pub fn turn_sweep(cam: &FlyCamera, rate: f32, footprint: &dyn Fn(&FlyCamera) -> [f32; 4]) -> Vec<([f32; 4], f32)> {
    if rate.abs() < TURN_MIN_RATE_DEG_S {
        return vec![];
    }
    let steps = (TURN_LEAD_S / TURN_STEP_S).round() as u32;
    (1..=steps)
        .map(|s| s as f32 * TURN_STEP_S)
        .map(|t| (t, (rate * t).clamp(-TURN_SWEEP_MAX_DEG, TURN_SWEEP_MAX_DEG)))
        .map(|(t, dy)| (footprint(&FlyCamera { yaw_deg: cam.yaw_deg + dy, ..*cam }), t))
        .collect()
}
/// Windows a turn footprint reaches join the demand as Lookahead, rank = ms until the sweep covers
/// them (as the velocity lookahead); Visible windows and earlier Lookahead ranks stay.
pub fn turn_lookahead(c: &mut Vec<(usize, Class, u64)>, tiles: &[([f32; 4], usize)], sweep: &[([f32; 4], f32)]) {
    if sweep.is_empty() {
        return;
    }
    for &(b, id) in tiles {
        let Some(t) = sweep.iter().find(|(f, _)| v::hit(&b, f)).map(|(_, t)| *t) else { continue };
        let rank = (t * 1000.) as u64;
        match c.iter_mut().find(|x| x.0 == id) {
            Some(x) if x.1 == Class::Visible || (x.1 == Class::Lookahead && x.2 <= rank) => {}
            Some(x) => *x = (id, Class::Lookahead, rank),
            None => c.push((id, Class::Lookahead, rank)),
        }
    }
    c.sort_by_key(|x| (x.1, x.2, x.0));
}

/// Preparation horizon (s) of the window demand: p95 window preparation + p95 scene upload (0.5 s before the
/// scene exists) + the host margin, within 2..8 s (viewer main.rs `horizon`, unchanged).
pub fn horizon(src: &Source, scene: Option<&Scene>, margin: f32) -> f32 {
    (src.p95_prep() + scene.map_or(0.5, |s| s.upload_p95()) + margin).clamp(2.0, 8.0)
}

/// arrow ramp: one step of the plan ring ramp (viewer main.rs `ramp`, unchanged).
pub fn ramp(src: &mut Source, scene: &Scene, rig: &Rig, classes: &[(usize, Class, u64)], frame: u64) {
    if src.ramp.is_none() {
        return;
    }
    let drained = src.generated.as_ref().map_or(true, |g| g.queue_len() == (0, 0)) && scene.unready(src, classes).is_empty();
    src.ramp_step(frame, rig.footprint(), drained);
}

/// The generated source's plan settings (after its seed windows are admitted); `gpu_windows` is the GPU window count
/// the log line shows (viewer main.rs `setup_generated_source`; its one `Args` read is this parameter).
pub fn setup_generated_source(s: &mut Source, gpu_windows: usize, plan_stamped: &[d2r_map::generation::stream_source::WindowKey], plan_cap: usize, seed: &[d2r_map::generation::stream_source::WindowKey]) -> Result<(), Any> {
    s.plan_ring = !plan_stamped.is_empty();
    // prep P1: the start view only until the first presented frame (D2R_FIRST_FRAME_DEMAND=plan
    // keeps the previous whole-plan demand from frame 1, for comparison).
    s.first_frame = std::env::var("D2R_FIRST_FRAME_DEMAND").map_or(true, |v| v != "plan");
    if !plan_stamped.is_empty() && plan_stamped.len() <= plan_cap {
        let b = plan_stamped.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, k| [b[0].min(k.x as f32 * 10.), b[1].min(k.z as f32 * 10.), b[2].max((k.x + 16) as f32 * 10.), b[3].max((k.z + 16) as f32 * 10.)]);
        s.plan_area = Some(b);
    }
    let start = if seed.is_empty() { s.tiles.iter().map(|t| t.key.clone()).collect::<Vec<_>>().join(" ") } else { seed.iter().map(|k| k.to_string()).collect::<Vec<_>>().join(" ") };
    println!("906 plan streaming: {} stamped windows, catalogue {plan_cap}, gpu windows {}, whole plan demanded: {}{} (start windows {start})", plan_stamped.len(), gpu_windows, s.plan_area.is_some(), if s.first_frame { " after the first presented frame (start view only before it)" } else { "" });
    if s.tiles.is_empty() {
        return Err("--generated: the seed produced no window (start catalogue empty)".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ExtentRestore([u32; 2]);
    impl Drop for ExtentRestore {
        fn drop(&mut self) {
            super::super::extent::publish_extent(self.0);
            super::super::extent::publish_scene_extent([0, 0]);
        }
    }

    fn test_rig(mode: Mode, chase: Option<f32>) -> Rig {
        let cam = match (mode, chase) {
            (Mode::Fly, _) => FlyCamera { eye: [0., 80., -120.], yaw_deg: 0., pitch_deg: -35. },
            (Mode::Gameplay(f), Some(d)) => chase_pose(f, d, 0.),
            (Mode::Gameplay(f), None) => foot_pose(f, v::ORIGINAL_MODE1_DISTANCE),
        };
        Rig {
            cam,
            mode,
            params: FlyParams::default(),
            view_distance: 400.,
            prev_eye: cam.eye,
            velocity: [0., 0.],
            generated_lead: None,
            fly_min_distance: 400.,
            chase,
            chase_yaw: 0.,
            fly_near: FLY_NEAR,
            flyfeel: Default::default(),
            foot_distance: v::ORIGINAL_MODE1_DISTANCE,
            yaw_rate: 0.,
            prev_yaw: cam.yaw_deg,
        }
    }

    #[test]
    fn fly_and_chase_projection_and_footprint_follow_live_aspect() {
        let _restore = ExtentRestore(super::super::extent::ext());
        super::super::extent::publish_scene_extent([0, 0]);
        let fly = test_rig(Mode::Fly, None);
        let chase = test_rig(Mode::Gameplay([0., 0., 0.]), Some(CHASE_START));
        let extents = [[1280, 960], [2560, 1600], [1920, 1080], [2560, 1369], [3440, 1440]];

        let mut prev_fly_w = 0.0f32;
        let mut prev_chase_w = 0.0f32;
        for ext in extents {
            super::super::extent::publish_extent(ext);
            let aspect = ext[0] as f32 / ext[1] as f32;
            for rig in [&fly, &chase] {
                let frame = rig.frame(0.);
                assert_eq!([frame.width, frame.height], ext);
                let p = frame.projection;
                assert!((p[0] * aspect - p[5]).abs() < 1e-4, "{ext:?}: p00={} p11={} aspect={aspect}", p[0], p[5]);
                assert_eq!(p[10], 0.);
                assert_eq!(p[14], rig.near());
            }
            let fly_fp = fly.footprint();
            let chase_fp = chase.footprint();
            let fly_w = fly_fp[2] - fly_fp[0];
            let chase_w = chase_fp[2] - chase_fp[0];
            assert!(fly_w > prev_fly_w, "fly footprint width did not grow for {ext:?}: {fly_w} <= {prev_fly_w}");
            assert!(chase_w > prev_chase_w, "chase footprint width did not grow for {ext:?}: {chase_w} <= {prev_chase_w}");
            prev_fly_w = fly_w;
            prev_chase_w = chase_w;
        }
    }
}
