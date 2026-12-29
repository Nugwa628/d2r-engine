//! camera: the original gameplay camera's projection type and fixed view rotation (on foot).
//!
//! Provenance:
//! - SOURCE: the renderer camera carries a projection type: 0 = reversed infinite perspective
//!   (already ported, [`crate::map_viewer::perspective`]), 1 = orthographic off-centre over
//!   (-w/2, w/2, -h/2, h/2) with near 10 and far 10000 handed over in reversed order (reversed
//!   depth: near -> 1, far -> 0).
//! - SOURCE: the gameplay camera writes the type every frame from the video option registered
//!   under the name "Perspective": orthographic when the option is 0 (or not available),
//!   perspective otherwise. MEASURED: 4K captures fit an orthographic game camera.
//!   The observed Settings.json had "Perspective": 0.
//! - SOURCE (camera update, orthographic branch): w = (W/H) / (4/3) * L * fov(zoom) / fov(1),
//!   h = w * H / W, L = 70.7107 (mode 1, expansion) or 56.5685 (mode 0), fov(zoom) =
//!   2 atan(24 / (800 zoom)). Mode 1 at 16:9 and zoom 1: 94.281 x 53.033 HD units at any size.
//! - SOURCE: the view rotation is fixed (yaw 45 deg world, pitch exactly 30 deg)
//!   and the eye is focus + mode-1 offset, whose own pitch is 29.954 deg. So the focus sits
//!   0.7071 HD units ABOVE the screen centre (28.8 px at 2160 rows), it is not looked at.
//! - SOURCE (view-block writer): CB3[37] = projection depth row: .w = (P33 != 0) is the
//!   orthographic flag; perspective: (P32, P22, -, 0); orthographic: (P32/P22, (P32-1)/P22, -, 1),
//!   P22 taken in the original right-handed form. [`depth_row`] applies it to our left-handed
//!   matrices.
//! - AUTHORED: the env switches (D2R_CAMERA=0 = the earlier camera; D2R_PERSPECTIVE=1 =
//!   the original "Perspective" option on) and the wheel zoom under the orthographic projection
//!   (the viewer's authored foot zoom scales the orthographic volume by distance / 885.108, so the
//!   existing zoom keeps working; the game has no such zoom).
use crate::map_viewer::{FlyCamera, M4, ORIGINAL_MODE1_DISTANCE, ORIGINAL_MODE1_OFFSET};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

/// The original gameplay camera starts with quaternion (.0990458, -.8923991, .2391176, .3696438),
/// equivalent to 45 deg world yaw and 30 deg pitch. These are the right-handed
/// `nativeView` rotation rows for row vectors.
pub const GAMEPLAY_NATIVE_ROTATION: [f32; 9] = [
    0.707_106_83, -0.353_553_44, 0.612_372_46, 2.980_232_2e-8, 0.866_025_5, 0.5, -0.707_106_83, -0.353_553_38, 0.612_372_46,
];
/// Original projection scale: vertical FOV 2*atan(0.03) = 3.436715841 deg, 16:9.
pub const GAMEPLAY_P00: f32 = 18.750_002;
pub const GAMEPLAY_P11: f32 = 33.333_336;
/// Original projection near plane (`projectionNear`, projection row 3 z).
pub const GAMEPLAY_NEAR: f32 = 10.;

/// Camera ctor defaults (projection near / far); the orthographic branch reads both.
pub const ORTHO_NEAR: f32 = 10.;
pub const ORTHO_FAR: f32 = 10_000.;
/// Camera length scalars: mode 1 (expansion games) and mode 0 (Classic games).
pub const MODE1_LENGTH: f32 = 70.710_68;
pub const MODE0_LENGTH: f32 = 56.568_54;
/// The orthographic branch divides the screen aspect by this constant (4:3).
pub const ORTHO_ASPECT_BASE: f32 = 4. / 3.;
/// The fixed gameplay view rotation in viewer terms (FlyCamera yaw / pitch): forward =
/// -(sin45 cos30, sin30, cos45 cos30).
pub const GAMEPLAY_YAW_DEG: f32 = -135.;
pub const GAMEPLAY_PITCH_DEG: f32 = -30.;

fn env_flag(name: &str) -> Option<bool> {
    std::env::var(name).ok().map(|v| !matches!(v.trim(), "0" | "off" | "false" | ""))
}
/// D2R_CAMERA=0 restores the earlier camera (perspective, focus on the centre).
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_flag("D2R_CAMERA").unwrap_or(true))
}
/// Live value of the original video option "Perspective": 0 = not seeded yet, 1 = off, 2 = on.
static PERSPECTIVE: AtomicU8 = AtomicU8::new(0);
/// The original video option "Perspective" (default off, as measured). The start value comes from
/// D2R_PERSPECTIVE=1; [`set_perspective_option`] switches it while the viewer runs.
pub fn perspective_option() -> bool {
    let v = PERSPECTIVE.load(Ordering::Relaxed);
    if v != 0 {
        return v == 2;
    }
    let seed = if env_flag("D2R_PERSPECTIVE").unwrap_or(false) { 2 } else { 1 };
    // a set that raced the first read wins
    let _ = PERSPECTIVE.compare_exchange(0, seed, Ordering::Relaxed, Ordering::Relaxed);
    PERSPECTIVE.load(Ordering::Relaxed) == 2
}
/// Live setter for the options row (UI11, dlsskeys `live::set_perspective`). Takes effect on the
/// next frame: the on-foot projection, the demand footprint and every projection consumer (ASSAO CB3/CB4,
/// atmosphere, terrain depth view, reflections, particles) read the frame projection per frame, and both
/// modes share the reversed depth test and clear, so no GPU object is re-created. No effect while
/// D2R_CAMERA=0 (the former camera is perspective either way).
pub fn set_perspective_option(on: bool) {
    PERSPECTIVE.store(if on { 2 } else { 1 }, Ordering::Relaxed);
}
/// The on-foot gameplay camera uses the orthographic projection.
pub fn orthographic_on() -> bool {
    enabled() && !perspective_option()
}
/// One console line for the start log.
pub fn describe() -> String {
    if !enabled() {
        "camera off (D2R_CAMERA=0): perspective 3.44 deg, focus on the screen centre".into()
    } else if perspective_option() {
        "camera: original \"Perspective\" on (D2R_PERSPECTIVE=1): perspective 3.44 deg, fixed 30/45 rotation, focus 0.7071 above centre".into()
    } else {
        let e = ortho_extent(16., 9., MODE1_LENGTH, 1.);
        format!("camera: original \"Perspective\" off: orthographic {:.3} x {:.3} HD (16:9, mode 1), reversed depth {ORTHO_NEAR}/{ORTHO_FAR}, fixed 30/45 rotation, focus 0.7071 above centre (D2R_CAMERA=0 off, D2R_PERSPECTIVE=1 perspective)", e[0], e[1])
    }
}

/// Gameplay vertical FOV in degrees at a zoom value (camera update).
pub fn fov_deg(zoom: f32) -> f32 {
    2. * (24. / (2. * 400. * zoom)).atan().to_degrees()
}
/// Orthographic volume (width, height) in HD units for a screen of `w` x `h` (any unit: only the
/// ratio counts), camera length `length` and zoom.
pub fn ortho_extent(w: f32, h: f32, length: f32, zoom: f32) -> [f32; 2] {
    let aspect = w / h;
    let width = aspect / ORTHO_ASPECT_BASE * length * fov_deg(zoom) / fov_deg(1.);
    [width, width / aspect]
}
/// Row-vector left-handed (view z forward) orthographic projection with reversed depth:
/// depth = (far - z) / (far - near), so z = near -> 1 and z = far -> 0; w = 1.
pub fn orthographic(extent: [f32; 2], near: f32, far: f32) -> M4 {
    let r = far - near;
    [2. / extent[0], 0., 0., 0., 0., 2. / extent[1], 0., 0., 0., 0., -1. / r, 0., 0., 0., far / r, 1.]
}
/// The original's CB3[37] for a left-handed row-vector projection `p` (see module docs).
pub fn depth_row(p: &M4) -> [f32; 4] {
    let (m22, m32) = (-p[10], p[14]); // P22 in the original right-handed form (view z negated)
    if p[15] != 0. {
        [m32 / m22, (m32 - 1.) / m22, 0., 1.]
    } else {
        let y = if m32 * m22 < 0. { -m22 } else { m22 };
        [m32, y, 0., 0.]
    }
}
/// True for an orthographic projection (w = 1).
pub fn is_orthographic(p: &M4) -> bool {
    p[15] != 0. && p[11] == 0.
}
/// The orthographic reversed-depth form this module builds (P22 < 0, P32 > 0, w = 1): the depth
/// test and clear are those of the reversed infinite perspective (GreaterEqual, clear 0).
pub fn is_reversed_orthographic(p: &M4) -> bool {
    is_orthographic(p) && p[10] < 0. && p[14] > 0. && p.iter().all(|v| v.is_finite())
}
/// CB3[37] of the orthographic gameplay camera (SOURCE: near 10 / far 10000, flag 1). Used where
/// the projection arrives through bank rows (f32 products too noisy for P32/P22).
pub const ORTHO_DEPTH_ROW: [f32; 4] = [ORTHO_FAR, ORTHO_NEAR, 0., 1.];
/// View-space depth of a device depth under the orthographic projection (`None` = background).
pub fn ortho_view_depth(p: &M4, d: f32) -> Option<f32> {
    (d > 0.).then(|| (d - p[14]) / p[10])
}
/// The on-foot perspective the viewer used before (P11 = 1/0.03, same aspect, near 10,
/// reversed infinite) for an orthographic projection; identity otherwise. No consumer uses it any more
/// (ASSAO CB4 and the shadow slice fit follow the original orthographic branches); kept for a consumer
/// whose orthographic constants turn out UNRESOLVED.
pub fn legacy_perspective(p: &M4) -> M4 {
    if !is_orthographic(p) {
        return *p;
    }
    let p11 = GAMEPLAY_P11;
    let mut q = [0.; 16];
    q[0] = p11 * p[0] / p[5];
    q[5] = p11;
    q[11] = 1.;
    q[14] = GAMEPLAY_NEAR;
    q
}
/// The on-foot pose: eye = focus + mode-1 offset scaled to `distance`, fixed rotation.
pub fn pose(focus: [f32; 3], distance: f32) -> FlyCamera {
    let s = distance / ORIGINAL_MODE1_DISTANCE;
    let o = ORIGINAL_MODE1_OFFSET;
    FlyCamera { eye: [focus[0] + o[0] * s, focus[1] + o[1] * s, focus[2] + o[2] * s], yaw_deg: GAMEPLAY_YAW_DEG, pitch_deg: GAMEPLAY_PITCH_DEG }
}
/// The on-foot projection for a render target `w` x `h` and the viewer's foot distance (the
/// authored wheel zoom scales the volume like it scales the perspective distance).
pub fn foot_projection(w: f32, h: f32, distance: f32) -> M4 {
    let e = ortho_extent(w, h, MODE1_LENGTH, 1.);
    let s = distance / ORIGINAL_MODE1_DISTANCE;
    orthographic([e[0] * s, e[1] * s], ORTHO_NEAR, ORTHO_FAR)
}
/// Reversed-infinite perspective projection for viewport `w` x `h` (`xScale = yScale / aspect`),
/// matching the retail camera's `Perspective` ON branch. At 16:9 and `ORIGINAL_VFOV_DEG` this gives
/// the exact `GAMEPLAY_P00` / `GAMEPLAY_P11` entries.
pub fn foot_perspective(w: f32, h: f32, vfov_deg: f32, near: f32) -> M4 {
    let p11 = if (vfov_deg - crate::map_viewer::ORIGINAL_VFOV_DEG).abs() < 1e-6 {
        GAMEPLAY_P11
    } else {
        1. / (vfov_deg.to_radians() * 0.5).tan()
    };
    let aspect = if w > 0. && h > 0. { w / h } else { 16. / 9. };
    let p00 = p11 / aspect;
    [p00, 0., 0., 0., 0., p11, 0., 0., 0., 0., 0., 1., 0., 0., near, 0.]
}
/// On-foot gameplay projection for viewport `w` x `h`, `distance`, `perspective` (`false` = orthographic,
/// `true` = reversed-infinite perspective), and `zoom` (`1.0` regular, `2.25` zoomed).
pub fn foot_projection_mode(w: f32, h: f32, distance: f32, perspective: bool, zoom: f32) -> M4 {
    let mut p = if perspective {
        foot_perspective(w, h, crate::map_viewer::ORIGINAL_VFOV_DEG, GAMEPLAY_NEAR)
    } else {
        foot_projection(w, h, distance)
    };
    let k = if perspective { zoom::perspective_scale(zoom) } else { 1. / zoom::ortho_scale(zoom) };
    p[0] *= k;
    p[5] *= k;
    p
}
/// Ground footprint (min x, min z, max x, max z) of an orthographic view: the boundary of the
/// view volume cast along the (parallel) view direction to the plane y = `ground`.
pub fn ortho_ground_footprint(cam: &FlyCamera, extent: [f32; 2], ground: f32) -> [f32; 4] {
    let f = cam.forward();
    let r = cam.right();
    let u = [f[1] * r[2] - f[2] * r[1], f[2] * r[0] - f[0] * r[2], f[0] * r[1] - f[1] * r[0]];
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for (sx, sy) in [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)] {
        let o = [0, 1, 2].map(|i| cam.eye[i] + r[i] * sx * extent[0] * 0.5 + u[i] * sy * extent[1] * 0.5);
        let t = if f[1] < -1e-6 { ((ground - o[1]) / f[1]).max(0.) } else { 0. };
        let g = [o[0] + f[0] * t, o[2] + f[2] * t];
        b = [b[0].min(g[0]), b[1].min(g[1]), b[2].max(g[0]), b[3].max(g[1])];
    }
    b
}

/// The original side-panel state the camera update reads every frame: 0 = no side panel, 1 / 2 = a side
/// panel open (state 1 moves the eye to screen-right, so the character is drawn left of the centre;
/// state 2 the mirror; which panel sets 1 or 2 is UI code, not read here).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PanelState {
    #[default]
    Closed,
    State1,
    State2,
}
/// The classic logical screen width the original divides by 4: 800 (mode 1, expansion) or 640 (mode 0).
/// SOURCE: the resolution-mode setter writes only 800 x 600 or 640 x 480.
pub const CLASSIC_WIDTH_MODE1: i32 = 800;
pub const CLASSIC_WIDTH_MODE0: i32 = 640;
/// HD units per classic pixel: sqrt(200) / 160 = 70.7107 / 800 (SOURCE static initialiser).
pub const HD_PER_CLASSIC_PIXEL: f32 = MODE1_LENGTH / 800.;
/// Side-panel eye pan in HD units along the fixed screen-right axis [`GAMEPLAY_RIGHT`] (EMULATED: the original
/// eye-offset function at panel states 0 / 1 / 2, classic widths 640 / 800 / 1024 / 3840 and two zoom fovs
/// matches +/- trunc(width / 4) * HD_PER_CLASSIC_PIXEL * fov(zoom) / fov(1) for states 1 / 2; the original
/// subtracts it along the quaternion's +X axis, which points screen-left). `zoom_scale` = fov(zoom) / fov(1)
/// for the original; the viewer passes its foot-distance scale (distance / 885.108), the same factor
/// [`foot_projection`] applies to the volume. Mode 1 at zoom 1: 17.678 HD, a quarter of the 4:3 volume width.
pub fn panel_shift_hd(state: PanelState, classic_width: i32, zoom_scale: f32) -> f32 {
    let q = (classic_width / 4) as f32; // integer divide toward zero, as the original
    let px = match state {
        PanelState::Closed => 0.,
        PanelState::State1 => q,
        PanelState::State2 => -q,
    };
    px * HD_PER_CLASSIC_PIXEL * zoom_scale
}
/// The fixed gameplay screen-right axis in world space: minus the original camera quaternion applied to +X
/// (STATIC: the original ray function puts screen x = +1 at -X * w / 2).
pub const GAMEPLAY_RIGHT: [f32; 3] = [std::f32::consts::FRAC_1_SQRT_2, 0., -std::f32::consts::FRAC_1_SQRT_2];
/// Eye delta for a side panel (SOURCE + EMULATED): the original adds the pan to the eye offset only; the
/// focus stays, and with the fixed view rotation the view pans. Add it to [`pose`]'s eye. Nothing in the
/// viewer calls it yet (no side panels); API for the UI lanes.
pub fn panel_eye_delta(state: PanelState, classic_width: i32, zoom_scale: f32) -> [f32; 3] {
    let d = panel_shift_hd(state, classic_width, zoom_scale);
    GAMEPLAY_RIGHT.map(|c| c * d)
}
/// The same pan in output pixels under the orthographic volume of a `w` x `h` target (mode 1, zoom scale
/// as in [`panel_shift_hd`] cancels against the volume): positive = the scene moves right on screen.
/// Mode 1 at 16:9: state 1 = -720 px at 3840 wide (-360 at 1920), state 2 = +720.
pub fn panel_shift_pixels(state: PanelState, w: f32, h: f32) -> f32 {
    let vol_w = ortho_extent(w, h, MODE1_LENGTH, 1.)[0];
    -panel_shift_hd(state, CLASSIC_WIDTH_MODE1, 1.) / vol_w * w
}

/// The original screen shake (camera event). SOURCE: one global shake (magnitude in classic pixels,
/// build-up / loop / fade in ms, start tick) and a 25 Hz updater that draws x / y offsets uniform in
/// [-amp, amp - 1] from the game's seed generator; the eye-offset function adds them to the eye while the
/// shake runs (EMULATED mapping, see [`shake::eye_delta`]). Nothing in the viewer starts one yet: API for
/// the boss lanes. `D2R_SHAKE=0` turns the eye delta off.
pub mod shake {
    use super::{env_flag, GAMEPLAY_RIGHT, HD_PER_CLASSIC_PIXEL};
    use std::sync::OnceLock;

    /// D2R_SHAKE=0 turns the shake off (the eye delta stays zero). The original also reads an option
    /// value before it starts a shake; which option is UNRESOLVED.
    pub fn enabled() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| env_flag("D2R_SHAKE").unwrap_or(true))
    }
    /// The original option "Camera Shake" (STATIC: the shake start reads the option registered under this
    /// name and skips the start while it is off; the updater does not read it, so a running shake finishes).
    /// Settings.json key, Options menu label key and description key of the game.
    pub const OPTION_SETTINGS_KEY: &str = "Camera Shake";
    pub const OPTION_LABEL_KEY: &str = "OptionsMenuCameraShake";
    pub const OPTION_DESCRIPTION_KEY: &str = "OptionsMenuCameraShakeDescription";
    static OPTION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
    /// Live value of "Camera Shake". Defaults to on, matching the observed Settings.json value of 1.
    /// The original option getter's default remains a HYPOTHESIS.
    pub fn option() -> bool {
        OPTION.load(std::sync::atomic::Ordering::Relaxed)
    }
    /// Live setter for the Options row (ui). Takes effect at the next shake start, as in the original.
    pub fn set_option(on: bool) {
        OPTION.store(on, std::sync::atomic::Ordering::Relaxed);
    }
    /// The updater period in ms (SOURCE: next update = now + 40).
    pub const UPDATE_MS: u32 = 40;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Shake {
        /// Peak amplitude in classic pixels.
        pub magnitude: i32,
        pub build_ms: u32,
        pub loop_ms: u32,
        pub fade_ms: u32,
    }
    impl Shake {
        pub const fn new(magnitude: i32, build_ms: u32, loop_ms: u32, fade_ms: u32) -> Self {
            Shake { magnitude, build_ms, loop_ms, fade_ms }
        }
        /// Skills with the shake client function (skills.txt Param1..Param4 = magnitude and the three
        /// durations in frames; SOURCE: the handler multiplies the frames by 40). Only Siege Beast Stomp
        /// uses it in the installed tables.
        pub const fn from_skill_params(p1: i32, p2: i32, p3: i32, p4: i32) -> Self {
            Shake::new(p1, (p2 * 40) as u32, (p3 * 40) as u32, (p4 * 40) as u32)
        }
        /// Andariel's death control missile (andycontrol0, client frame 90): magnitude 8, build-up = fade =
        /// trunc(CltParam2 / 3) s, loop = the rest (SOURCE). Installed CltParam2 7: 2000 / 3000 / 2000 ms.
        pub const fn andariel_death(clt_param2: i32) -> Self {
            let c = clt_param2 / 3;
            Shake::new(8, (c * 1000) as u32, ((clt_param2 - 2 * c) * 1000) as u32, (c * 1000) as u32)
        }
        /// Amplitude at `t_ms` after the start, as the original computes it (32-bit unsigned integer
        /// math); None once the shake has ended (t > build + loop + fade).
        pub fn amplitude(&self, t_ms: u32) -> Option<i32> {
            let (b, l, f) = (self.build_ms, self.loop_ms, self.fade_ms);
            if t_ms > b.wrapping_add(l).wrapping_add(f) {
                return None;
            }
            let m = self.magnitude as u32;
            Some(if t_ms < b {
                (m.wrapping_mul(t_ms) / b) as i32
            } else if t_ms < b.wrapping_add(l) {
                self.magnitude
            } else if f == 0 {
                // t == build + loop exactly with no fade (the original divides by the fade here)
                0
            } else {
                (m.wrapping_mul(f.wrapping_sub(t_ms).wrapping_add(l).wrapping_add(b)) / f) as i32
            })
        }
    }
    // Original shake events (SOURCE: the missiles.txt pCltDoFunc handlers, client frame = elapsed ms / 40;
    // Andariel's is [`Shake::andariel_death`]).
    /// durieldeathcontrol, client frame 325.
    pub const DURIEL_DEATH: Shake = Shake::new(20, 0, 6000, 0);
    /// "diablo appears" control missile, client frame 150.
    pub const DIABLO_APPEARS: Shake = Shake::new(25, 0, 4000, 0);
    /// horadricstaff (Tal Rasha's tomb opening), client frame 150.
    pub const HORADRIC_STAFF: Shake = Shake::new(25, 0, 4000, 0);
    /// hfcontrol (Hellforge); the frame condition is UNRESOLVED.
    pub const HELLFORGE: Shake = Shake::new(4, 80, 80, 400);
    /// Act 5 anya center; trigger frame UNRESOLVED.
    pub const ANYA_CENTER: Shake = Shake::new(3, 600, 4000, 3000);
    /// Act 5 worldstone shake; trigger frame UNRESOLVED.
    pub const WORLDSTONE: Shake = Shake::new(6, 2000, 3000, 2000);
    /// Siege Beast Stomp from the installed skills.txt Param1..4 (8, 5, 20, 15).
    pub const SIEGE_BEAST_STOMP: Shake = Shake::from_skill_params(8, 5, 20, 15);

    /// The game's seed generator (SOURCE: n = low * 0x6ac690c5 + high; low = n, high = n >> 32).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Seed {
        pub low: u32,
        pub high: u32,
    }
    impl Seed {
        pub fn next(&mut self) -> u32 {
            let n = self.low as u64 * 0x6ac6_90c5 + self.high as u64;
            self.low = n as u32;
            self.high = (n >> 32) as u32;
            self.low
        }
    }
    /// One updater draw: x then y, each (draw mod 2 amp) - amp.
    pub fn offsets(amp: i32, seed: &mut Seed) -> [i32; 2] {
        let m = amp.wrapping_mul(2);
        if m <= 0 {
            return [-amp, -amp];
        }
        let x = (seed.next() % m as u32) as i32 - amp;
        let y = (seed.next() % m as u32) as i32 - amp;
        [x, y]
    }
    /// The running shake the original keeps in globals: one at a time, a later start replaces it.
    #[derive(Clone, Copy, Debug, Default)]
    pub struct ShakeState {
        pub active: Option<(Shake, u32)>,
        next_ms: Option<u32>,
        /// Last drawn offsets in classic pixels (kept between updates and through amplitude-0 updates).
        pub offsets: [i32; 2],
    }
    impl ShakeState {
        /// Start (or replace) the shake at `now_ms`. A shake with loop 0 is not started (SOURCE).
        pub fn start(&mut self, shake: Shake, now_ms: u32) {
            if shake.loop_ms == 0 {
                return;
            }
            self.active = Some((shake, now_ms));
            self.next_ms = None;
        }
        /// The 25 Hz update: the offsets the eye-offset function reads this frame ([0, 0] when no shake
        /// runs).
        pub fn tick(&mut self, now_ms: u32, seed: &mut Seed) -> [i32; 2] {
            let Some((shake, start)) = self.active else { return [0, 0] };
            if self.next_ms.is_some_and(|n| now_ms < n) {
                return self.offsets;
            }
            self.next_ms = Some(now_ms.wrapping_add(UPDATE_MS));
            match shake.amplitude(now_ms.wrapping_sub(start)) {
                None => {
                    self.active = None;
                    self.offsets = [0, 0];
                }
                Some(0) => {}
                Some(a) => self.offsets = offsets(a, seed),
            }
            self.offsets
        }
    }
    /// Eye delta in HD units for shake offsets in classic pixels (EMULATED, zoom 1; the shake is not scaled
    /// by zoom): x moves the eye along -GAMEPLAY_RIGHT by x * 0.0884 (the scene moves right on screen for
    /// x > 0); y moves it back along the ground (away from the view direction) by y * 0.1768, which under
    /// the 30 deg pitch is y * 0.0884 across the screen (the scene moves up for y > 0). Zero while
    /// [`enabled`] is off.
    pub fn eye_delta(offsets: [i32; 2]) -> [f32; 3] {
        if !enabled() {
            return [0.; 3];
        }
        let x = offsets[0] as f32 * HD_PER_CLASSIC_PIXEL;
        let y = offsets[1] as f32 * 2. * HD_PER_CLASSIC_PIXEL;
        let back = [std::f32::consts::FRAC_1_SQRT_2, 0., std::f32::consts::FRAC_1_SQRT_2];
        [0, 1, 2].map(|i| -GAMEPLAY_RIGHT[i] * x + back[i] * y)
    }

    /// "Diablo appears" in the original (cleanup + section 10, SOURCE / STATIC): the server's quest event 12
    /// (all seals open, seal bosses dead) makes every client in the Chaos Sanctuary create missile 372 "diablo
    /// appears" at the local player; its client do-function 37 starts this shake at missile frame 150 =
    /// 6000 ms later, about 10 s before the Diablo unit is spawned. The viewer's avatar switch stands in for
    /// that event. By viewer policy the shake starts in the switch frame with no lead-in.
    /// Strength and length stay at the source values. `D2R_DIABLO_SHAKE_AT_SWITCH=0`
    /// restores the source 6000 ms lead-in.
    pub const DIABLO_APPEARS_USER_DELAY_MS: u32 = 0;
    /// The source lead-in: the shake's frame inside the "diablo appears" missile (frame 150 at 40 ms).
    pub const DIABLO_APPEARS_MISSILE_FRAME_MS: u32 = 150 * 40;
    /// The lead-in for a switch state: `true` = USER POLICY (at the switch), `false` = the source 6000 ms.
    pub fn diablo_appears_delay_for(at_switch: bool) -> u32 {
        if at_switch { DIABLO_APPEARS_USER_DELAY_MS } else { DIABLO_APPEARS_MISSILE_FRAME_MS }
    }
    /// The lead-in in use (`D2R_DIABLO_SHAKE_AT_SWITCH=0`: the source 6000 ms). Read once.
    pub fn diablo_appears_delay_ms() -> u32 {
        static AT_SWITCH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let at_switch = *AT_SWITCH.get_or_init(|| super::env_flag("D2R_DIABLO_SHAKE_AT_SWITCH").unwrap_or(true));
        diablo_appears_delay_for(at_switch)
    }

    /// Viewer glue: one shake on the on-foot camera, driven by the frame clock (seconds). A game event arms
    /// it with a delay; the camera's frame call reads the eye delta. HOST POLICY: the seed is fixed (the
    /// original draws from a unit's seed; which unit is UNRESOLVED), and a clock that jumps back (the
    /// headless script starts its clock after the load) restarts a pending delay. Nothing runs before
    /// [`world_shown`] (the load frames do not count).
    pub mod viewer {
        use super::{eye_delta, Seed, Shake, ShakeState};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Mutex;

        static SHOWN: AtomicBool = AtomicBool::new(false);
        /// The first world frame is shown: from the next frame clock reading on, armed shakes count down.
        pub fn world_shown() {
            SHOWN.store(true, Ordering::Relaxed);
        }

        #[derive(Clone, Copy, PartialEq, Eq)]
        enum ShakeSource {
            World,
            DiabloAvatar,
            Session(u64),
            TerrorEntry(u64),
        }

        impl ShakeSource {
            fn delta(self, offsets: [i32; 2]) -> [f32; 3] {
                if !matches!(self, Self::TerrorEntry(_)) {
                    return eye_delta(offsets);
                }
                if !super::enabled() {
                    return [0.; 3];
                }
                // On foot the camera axes are fixed. Horizontal forward is
                // (-1, 0, -1) / sqrt(2), independent of pitch and zoom.
                let right = super::GAMEPLAY_RIGHT;
                let forward = [right[2], 0., -right[0]];
                let x = offsets[0] as f32 * (200_f32.sqrt() / 160.);
                let y = offsets[1] as f32 * (-200_f32.sqrt() / 90.);
                [0, 1, 2].map(|i| right[i] * x + forward[i] * y)
            }
        }

        struct V {
            armed: Option<(Shake, u32, ShakeSource)>,
            start_ms: Option<u32>,
            last_ms: Option<u32>,
            state: ShakeState,
            source: ShakeSource,
            seed: Seed,
        }

        impl V {
            const fn new() -> Self {
                Self {
                    armed: None,
                    start_ms: None,
                    last_ms: None,
                    state: ShakeState { active: None, next_ms: None, offsets: [0, 0] },
                    source: ShakeSource::World,
                    seed: Seed { low: 0x1249, high: 0 },
                }
            }

            fn arm(&mut self, shake: Shake, delay_ms: u32, source: ShakeSource) {
                self.armed = Some((shake, delay_ms, source));
                self.start_ms = None;
            }

            fn cancel_diablo_intro(&mut self) -> (bool, bool) {
                self.cancel_source(ShakeSource::DiabloAvatar)
            }

            fn cancel_source(&mut self, target: ShakeSource) -> (bool, bool) {
                let pending = self.armed.is_some_and(|(_, _, source)| source == target);
                if pending {
                    self.armed = None;
                    self.start_ms = None;
                }
                let active = self.state.active.is_some() && self.source == target;
                if active {
                    self.state = ShakeState::default();
                }
                (pending, active)
            }

            fn tick(&mut self, now: u32, shake_on: bool) -> [i32; 2] {
                let back = self.last_ms.is_some_and(|l| now < l);
                self.last_ms = Some(now);
                if let Some((shake, delay, source)) = self.armed {
                    if back || self.start_ms.is_none() {
                        self.start_ms = Some(now.saturating_add(delay));
                    }
                    if let Some(start) = self.start_ms.filter(|&start| now >= start) {
                        self.armed = None;
                        if shake_on {
                            self.state.start(shake, start);
                            if shake.loop_ms != 0 {
                                self.source = source;
                            }
                            println!("906 camera shake start at {start} ms");
                        } else {
                            println!("906 camera shake at {start} ms skipped: option \"Camera Shake\" off");
                        }
                    }
                } else if back && self.state.active.is_some() {
                    self.state = ShakeState::default();
                }
                let was = self.state.active.is_some();
                let offsets = self.state.tick(now, &mut self.seed);
                if was && self.state.active.is_none() {
                    println!("906 camera shake end at {now} ms");
                }
                offsets
            }
        }

        static V: Mutex<V> = Mutex::new(V::new());

        fn log_on() -> bool {
            static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            *ON.get_or_init(|| super::super::env_flag("D2R_SHAKE_LOG").unwrap_or(false))
        }

        fn arm_from(shake: Shake, delay_ms: u32, source: ShakeSource) {
            if !super::enabled() {
                return;
            }
            V.lock().unwrap_or_else(|e| e.into_inner()).arm(shake, delay_ms, source);
            println!("906 camera shake armed: magnitude {} px, {} / {} / {} ms, in {delay_ms} ms", shake.magnitude, shake.build_ms, shake.loop_ms, shake.fade_ms);
        }

        /// Arm a world shake to start `delay_ms` after the next frame clock reading.
        pub fn arm(shake: Shake, delay_ms: u32) {
            arm_from(shake, delay_ms, ShakeSource::World);
        }

        /// Owns only the shakes requested by one connected game. The last pending
        /// and the active shake can belong to different sources at disconnect.
        #[derive(Default)]
        pub struct SessionShake(Option<SessionSource<'static>>);

        struct SessionSource<'a> {
            viewer: &'a Mutex<V>,
            source: ShakeSource,
        }

        impl<'a> SessionSource<'a> {
            fn new(viewer: &'a Mutex<V>) -> Self {
                Self::with_kind(viewer, ShakeSource::Session)
            }

            fn with_kind(viewer: &'a Mutex<V>, kind: fn(u64) -> ShakeSource) -> Self {
                use std::sync::atomic::AtomicU64;
                static NEXT: AtomicU64 = AtomicU64::new(1);
                Self { viewer, source: kind(NEXT.fetch_add(1, Ordering::Relaxed)) }
            }
        }

        impl Drop for SessionSource<'_> {
            fn drop(&mut self) {
                self.viewer.lock().unwrap_or_else(|e| e.into_inner()).cancel_source(self.source);
            }
        }

        impl SessionShake {
            /// Select the terror-zone conversion for this lease alone.
            pub fn terror_entry() -> Self {
                Self(Some(SessionSource::with_kind(&V, ShakeSource::TerrorEntry)))
            }

            pub fn arm(&mut self, shake: Shake) {
                if !super::enabled() || !super::option() {
                    return;
                }
                let owner = self.0.get_or_insert_with(|| SessionSource::new(&V));
                world_shown();
                arm_from(shake, 0, owner.source);
            }
        }

        pub fn arm_diablo_intro() {
            arm_from(super::DIABLO_APPEARS, super::diablo_appears_delay_ms(), ShakeSource::DiabloAvatar);
        }

        pub fn cancel_diablo_intro() {
            let (pending, active) = V.lock().unwrap_or_else(|e| e.into_inner()).cancel_diablo_intro();
            if pending || active {
                println!("906 camera Diablo avatar shake canceled: pending {pending}, active {active}");
            }
        }

        /// Advance to the frame clock `seconds` and return [eye delta in HD, offsets in classic px].
        pub fn step(seconds: f32) -> ([f32; 3], [i32; 2]) {
            if !SHOWN.load(Ordering::Relaxed) {
                return ([0.; 3], [0, 0]);
            }
            let now = (seconds.max(0.) * 1000.) as u32;
            let mut v = V.lock().unwrap_or_else(|e| e.into_inner());
            let offsets = v.tick(now, super::option());
            let delta = v.source.delta(offsets);
            if log_on() && (v.state.active.is_some() || offsets != [0, 0]) {
                println!("906 camera shake t {now} ms offsets {} {} eye {:.4} {:.4} {:.4}", offsets[0], offsets[1], delta[0], delta[1], delta[2]);
            }
            (delta, offsets)
        }

        #[cfg(test)]
        mod tests {
            use super::*;
            use super::super::{DIABLO_APPEARS, HORADRIC_STAFF};

            #[test]
            fn terror_entry_uses_camera_right_and_horizontal_forward() {
                let source = ShakeSource::TerrorEntry(1);
                if !super::super::enabled() {
                    assert_eq!(source.delta([1, 1]), [0.; 3]);
                    return;
                }
                // sqrt(200) / sqrt(2) = 10 on each ground axis.
                for (offsets, expected) in [
                    ([1, 0], [1. / 16., 0., -1. / 16.]),
                    ([0, 1], [1. / 9., 0., 1. / 9.]),
                    ([-3, 2], [-3. / 16. + 2. / 9., 0., 3. / 16. + 2. / 9.]),
                ] {
                    let actual = source.delta(offsets);
                    assert!((0..3).all(|i| (actual[i] - expected[i]).abs() < 1e-6));
                }
            }

            #[test]
            fn pending_terror_entry_does_not_change_another_sources_conversion() {
                let viewer = Mutex::new(V::new());
                let owner = SessionSource::with_kind(&viewer, ShakeSource::TerrorEntry);
                let mut v = viewer.lock().unwrap();
                for source in [ShakeSource::World, ShakeSource::DiabloAvatar, ShakeSource::Session(1)] {
                    v.arm(HORADRIC_STAFF, 0, source);
                    v.tick(100, true);
                    v.arm(Shake::new(3, 1000, 2000, 1000), 0, owner.source);
                    assert_eq!(v.source.delta([1, 1]), eye_delta([1, 1]));
                    v.tick(100, true);
                    assert!(v.source == owner.source);
                }
                drop(v);
                drop(owner);
                assert!(viewer.lock().unwrap().state.active.is_none());
            }

            #[test]
            fn session_drop_cancels_pending_and_active_without_resetting_other_sources() {
                let viewer = Mutex::new(V::new());
                let first = SessionSource::new(&viewer);
                let next = SessionSource::new(&viewer);
                {
                    let mut v = viewer.lock().unwrap();
                    v.arm(HORADRIC_STAFF, 0, first.source);
                    v.tick(100, true);
                    v.arm(HORADRIC_STAFF, 0, next.source);
                }
                drop(first);
                {
                    let mut v = viewer.lock().unwrap();
                    assert!(v.state.active.is_none());
                    assert_eq!(v.state.offsets, [0, 0]);
                    v.tick(101, true);
                    assert_eq!(v.state.active, Some((HORADRIC_STAFF, 101)));
                    v.arm(DIABLO_APPEARS, 20, ShakeSource::DiabloAvatar);
                }
                drop(next);
                {
                    let mut v = viewer.lock().unwrap();
                    assert!(v.state.active.is_none());
                    assert_eq!(v.cancel_diablo_intro(), (true, false));
                    v.arm(HORADRIC_STAFF, 0, ShakeSource::World);
                    v.tick(102, true);
                }
                let pending = SessionSource::new(&viewer);
                viewer.lock().unwrap().arm(HORADRIC_STAFF, 0, pending.source);
                drop(pending);
                let mut v = viewer.lock().unwrap();
                v.tick(120, true);
                assert_eq!(v.state.active, Some((HORADRIC_STAFF, 102)));
                assert!(v.armed.is_none());
            }

            #[test]
            fn late_session_drop_cannot_cancel_a_new_session_or_restart_a_disabled_shake() {
                let viewer = Mutex::new(V::new());
                let first = SessionSource::new(&viewer);
                let next = SessionSource::new(&viewer);
                {
                    let mut v = viewer.lock().unwrap();
                    v.arm(HORADRIC_STAFF, 0, first.source);
                    v.tick(100, true);
                    v.arm(HORADRIC_STAFF, 0, next.source);
                    v.tick(101, true);
                }
                drop(first);
                {
                    let mut v = viewer.lock().unwrap();
                    assert_eq!(v.state.active, Some((HORADRIC_STAFF, 101)));
                    v.arm(HORADRIC_STAFF, 0, next.source);
                }
                drop(next);
                let disabled = SessionSource::new(&viewer);
                let mut v = viewer.lock().unwrap();
                assert!(v.state.active.is_none() && v.armed.is_none());
                v.arm(HORADRIC_STAFF, 0, disabled.source);
                v.tick(103, false);
                v.tick(104, true);
                assert!(v.state.active.is_none() && v.armed.is_none());
            }

            #[test]
            fn diablo_intro_shake_cancels_only_the_avatar_source() {
                let mut viewer = V::new();

                // The staff has the exact same envelope. Its active shake survives canceling the
                // pending avatar shake, which cannot start at its old deadline.
                viewer.arm(HORADRIC_STAFF, 0, ShakeSource::World);
                let world_offsets = viewer.tick(100, true);
                viewer.arm(DIABLO_APPEARS, 6000, ShakeSource::DiabloAvatar);
                viewer.tick(120, true);
                assert_eq!(viewer.cancel_diablo_intro(), (true, false));
                assert_eq!(viewer.state.active, Some((HORADRIC_STAFF, 100)));
                assert_eq!(viewer.tick(130, true), world_offsets);
                assert_eq!(viewer.tick(6120, true), [0, 0]);

                // An armed world shake also survives canceling the currently running intro.
                viewer.arm(DIABLO_APPEARS, 0, ShakeSource::DiabloAvatar);
                viewer.tick(6200, true);
                assert_eq!(viewer.state.active, Some((DIABLO_APPEARS, 6200)));
                viewer.arm(HORADRIC_STAFF, 200, ShakeSource::World);
                assert_eq!(viewer.cancel_diablo_intro(), (false, true));
                assert_eq!(viewer.tick(6220, true), [0, 0]);
                viewer.tick(6420, true);
                assert_eq!(viewer.state.active, Some((HORADRIC_STAFF, 6420)));
                assert_eq!(viewer.cancel_diablo_intro(), (false, false));

                // Fast re-entry plays the full duration from its new start.
                viewer.arm(DIABLO_APPEARS, 0, ShakeSource::DiabloAvatar);
                viewer.tick(6440, true);
                viewer.tick(10400, true);
                assert_eq!(viewer.state.active, Some((DIABLO_APPEARS, 6440)));
                assert_eq!(viewer.tick(10480, true), [0, 0]);
                assert!(viewer.state.active.is_none());
            }
        }
    }
}

/// The game's "Zoom" command (one key, a toggle), SOURCE:
/// - The command table entry 57 (name "Zoom", key setting "Cfgzoom") fires the camera's zoom event with 1 on
///   key down and 0 on key up. Down stores the press time (wall clock) and clears the "adjusted" flag. Up
///   toggles only for a tap: no stepped adjust during the press and held under 0.5 s. The toggle sets the
///   target to 0 when it is above 0, else to the remembered level (0.5 when that level is 0.05 or less).
/// - A second camera event adjusts in steps: t + 0.1 * delta clamped to 0 ..= 0.5 becomes the target and
///   the remembered level, and sets the flag. Which input fires it: UNRESOLVED (no key-table entry found).
/// - Every frame the camera update moves t toward the target by at most min(dt, 0.04 s). It eases
///   s = t / 0.5 with the cubic in/out (4 s^3 below 0.5, else 0.5 (2 s - 2)^3 + 1), sets
///   zoom = lerp(1, 2.25, ease) and writes only the camera FOV 2 atan(24 / (800 zoom)) plus the dirty flag.
///   So a full toggle takes 0.5 s of frame time. The eye, rotation, near 10 / far 10000 and the linear
///   depth range 550 / 1060 stay as they are.
/// - Perspective option on: P00 / P11 grow by exactly `zoom`. Off (orthographic, this host): the volume
///   shrinks by fov(zoom) / fov(1) (0.4445 at 2.25).
pub mod zoom {
    use super::fov_deg;

    /// The command's label in the game's Controls list and its key-setting name.
    pub const ACTION_LABEL: &str = "Zoom";
    pub const ACTION_KEY: &str = "Cfgzoom";
    /// HOST POLICY: the viewer binds the command to J. The game's default for command 57 is F,
    /// also observed in a key file. F is the viewer's free-fly key. J is free in the viewer,
    /// in ui's key table and in the game's defaults, and is not an F-row key.
    pub const VK_VIEWER: usize = 0x4A;
    /// The game's default key of the command (F), for ui's Controls row when the viewer frees it.
    pub const VK_GAME_DEFAULT: usize = 0x46;
    pub const ZOOM_FROM: f32 = 1.;
    pub const ZOOM_TO: f32 = 2.25;
    /// t runs over 0 ..= TRANSITION_S (also the default remembered level).
    pub const TRANSITION_S: f32 = 0.5;
    pub const MAX_DT_S: f32 = 0.04;
    pub const TAP_S: f64 = 0.5;
    pub const ADJUST_STEP: f32 = 0.1;
    pub const LEVEL_MIN: f32 = 0.05;

    /// The camera's zoom fields (reset: t = target = 0, level = 0.5).
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct ZoomState {
        pub t: f32,
        pub target: f32,
        pub level: f32,
        pub adjusted: bool,
        pub press_s: Option<f64>,
    }
    impl Default for ZoomState {
        fn default() -> Self {
            Self { t: 0., target: 0., level: TRANSITION_S, adjusted: false, press_s: None }
        }
    }
    /// The original ease of s = t / 0.5.
    pub fn ease(s: f32) -> f32 {
        if s < 0.5 {
            4. * s * s * s
        } else {
            let k = 2. * s - 2.;
            0.5 * k * k * k + 1.
        }
    }
    impl ZoomState {
        /// Key down at wall time `now_s`.
        pub fn press(&mut self, now_s: f64) {
            self.adjusted = false;
            self.press_s = Some(now_s);
        }
        /// Key up at wall time `now_s`: toggles on a tap. Returns true when it toggled.
        pub fn release(&mut self, now_s: f64) -> bool {
            let Some(p) = self.press_s.take() else { return false };
            if self.adjusted || now_s - p >= TAP_S {
                return false;
            }
            self.target = if self.target > 0. { 0. } else if self.level > LEVEL_MIN { self.level } else { TRANSITION_S };
            true
        }
        /// The stepped adjust (delta in input steps, + = in).
        pub fn adjust(&mut self, delta: f32) {
            self.adjusted = true;
            let v = (self.t + delta * ADJUST_STEP).clamp(0., TRANSITION_S);
            self.target = v;
            self.level = v;
        }
        /// One camera update with frame time `dt_s`; returns the zoom value.
        pub fn step(&mut self, dt_s: f32) -> f32 {
            let d = self.target - self.t;
            self.t += d.signum() * d.abs().min(dt_s.clamp(0., MAX_DT_S));
            self.zoom()
        }
        pub fn zoom(&self) -> f32 {
            let e = ease(self.t / TRANSITION_S);
            e * ZOOM_TO + (1. - e) * ZOOM_FROM
        }
    }
    /// Volume factor under the orthographic projection: fov(zoom) / fov(1).
    pub fn ortho_scale(zoom: f32) -> f32 {
        fov_deg(zoom) / fov_deg(1.)
    }
    /// Factor on P00 / P11 under the perspective projection: tan(fov(1) / 2) / tan(fov(zoom) / 2) = zoom.
    pub fn perspective_scale(zoom: f32) -> f32 {
        (fov_deg(1.) * 0.5).to_radians().tan() / (fov_deg(zoom) * 0.5).to_radians().tan()
    }

    /// Viewer glue: one zoom state for the on-foot camera. Key down / up use the wall clock (the original
    /// reads a performance counter), the animation uses the frame clock (seconds). A clock that jumps back
    /// gives a zero step. Off: D2R_ZOOM=0 (the command does nothing).
    pub mod viewer {
        use super::ZoomState;
        use std::sync::Mutex;
        use std::time::Instant;

        struct V {
            state: ZoomState,
            last_s: Option<f32>,
            origin: Option<Instant>,
            override_zoom: Option<f32>,
        }
        static V: Mutex<V> = Mutex::new(V { state: ZoomState { t: 0., target: 0., level: super::TRANSITION_S, adjusted: false, press_s: None }, last_s: None, origin: None, override_zoom: None });

        pub fn enabled() -> bool {
            static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            *ON.get_or_init(|| super::super::env_flag("D2R_ZOOM").unwrap_or(true))
        }
        fn now(v: &mut V) -> f64 {
            v.origin.get_or_insert_with(Instant::now).elapsed().as_secs_f64()
        }
        /// The "Zoom" key went down.
        pub fn press() {
            if !enabled() {
                return;
            }
            let mut v = V.lock().unwrap_or_else(|e| e.into_inner());
            let n = now(&mut v);
            v.state.press(n);
        }
        /// The "Zoom" key went up.
        pub fn release() {
            let mut v = V.lock().unwrap_or_else(|e| e.into_inner());
            let n = now(&mut v);
            if v.state.release(n) {
                println!("906 camera Zoom toggled: target zoom {:.2} ({} s ease from zoom {:.3})", if v.state.target > 0. { super::ZOOM_TO } else { super::ZOOM_FROM }, super::TRANSITION_S, v.state.zoom());
            }
        }
        /// Advance to the frame clock `seconds`; returns the zoom value.
        pub fn step(seconds: f32) -> f32 {
            let mut v = V.lock().unwrap_or_else(|e| e.into_inner());
            let dt = v.last_s.map_or(0., |l| (seconds - l).max(0.));
            v.last_s = Some(seconds);
            let z = v.state.step(dt);
            v.override_zoom.unwrap_or(z)
        }
        pub fn zoom() -> f32 {
            let v = V.lock().unwrap_or_else(|e| e.into_inner());
            v.override_zoom.unwrap_or_else(|| v.state.zoom())
        }
        pub fn set_override(zoom: Option<f32>) {
            V.lock().unwrap_or_else(|e| e.into_inner()).override_zoom = zoom.filter(|z| z.is_finite() && *z > 0.0);
        }
        pub fn reset() {
            let mut v = V.lock().unwrap_or_else(|e| e.into_inner());
            v.state = ZoomState::default();
            v.last_s = None;
            v.override_zoom = None;
        }
        /// Tests: press / release at explicit wall times.
        pub fn press_at(now_s: f64) {
            V.lock().unwrap_or_else(|e| e.into_inner()).state.press(now_s);
        }
        pub fn release_at(now_s: f64) -> bool {
            V.lock().unwrap_or_else(|e| e.into_inner()).state.release(now_s)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_viewer::{ORIGINAL_P11, look_to_original, mul, perspective, transform, DepthConvention};

    fn close(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }
    #[test]
    fn camera_perspective_option_switches_live() {
        let start = perspective_option();
        set_perspective_option(true);
        assert!(perspective_option() && !orthographic_on());
        set_perspective_option(false);
        assert!(!perspective_option());
        assert_eq!(orthographic_on(), enabled());
        set_perspective_option(start);
        assert_eq!(perspective_option(), start);
    }
    #[test]
    fn camera_ortho_extent_is_94_281_by_53_033_at_16_9_any_size() {
        for (w, h) in [(3840., 2160.), (1920., 1080.), (16., 9.)] {
            let e = ortho_extent(w, h, MODE1_LENGTH, 1.);
            assert!(close(e[0], 94.281, 1e-3) && close(e[1], 53.033, 1e-3), "{e:?}");
        }
        let e0 = ortho_extent(16., 9., MODE0_LENGTH, 1.);
        assert!(close(e0[1], 42.426, 1e-3), "mode 0 {e0:?}");
        // the same image scale at the focus as the mode-1 perspective within 0.14 %
        let persp_h = 2. * ORIGINAL_MODE1_DISTANCE / ORIGINAL_P11;
        assert!(close(ortho_extent(16., 9., MODE1_LENGTH, 1.)[1] / persp_h, 0.998_62, 1e-4));
    }
    #[test]
    fn camera_orthographic_reversed_depth_and_depth_row() {
        let p = orthographic([94.281, 53.033], ORTHO_NEAR, ORTHO_FAR);
        let d = |z: f32| transform([0., 0., z, 1.], &p);
        assert!(close(d(10.)[2], 1., 1e-6) && close(d(10_000.)[2], 0., 1e-6) && d(500.)[3] == 1.);
        let r0 = depth_row(&p); // f32 like the original writer: (P32 - 1) / P22 = 9.999994
        assert!(close(r0[0], 10_000., 0.01) && close(r0[1], 10., 1e-4) && r0[2] == 0. && r0[3] == 1., "{r0:?}");
        assert!(is_orthographic(&p));
        let q = perspective(crate::map_viewer::ORIGINAL_VFOV_DEG, DepthConvention::ReversedInfinite);
        assert_eq!(depth_row(&q), [10., 0., 0., 0.]);
        assert!(!is_orthographic(&q));
        // the original linearize rule recovers view z from the orthographic depth
        let r = depth_row(&p);
        for z in [10., 885.108, 4000.] {
            let dd = d(z)[2];
            assert!(close(dd * (r[1] - r[0]) + r[0], z, 0.02), "z {z}");
        }
    }
    /// The original eye offset with a side panel (EMULATED, classic width 800, gameplay
    /// quaternion, zoom 1): state 0 (542.2659, 441.9417, 542.2659), state 1 (554.7659, 441.9417, 529.7659),
    /// state 2 (529.7659, 441.9417, 554.7659); width 640: -/+14.1421; transient zoom fov 1.5278: -/+7.8586.
    #[test]
    fn camera_panel_shift_matches_the_reference() {
        let o = ORIGINAL_MODE1_OFFSET;
        for (st, want) in [(PanelState::Closed, [542.2659, 441.9417, 542.2659]), (PanelState::State1, [554.7659, 441.9417, 529.7659]), (PanelState::State2, [529.7659, 441.9417, 554.7659])] {
            let d = panel_eye_delta(st, CLASSIC_WIDTH_MODE1, 1.);
            for c in 0..3 {
                assert!(close(o[c] + d[c], want[c], 2e-3), "{st:?} {c}: {} vs {}", o[c] + d[c], want[c]);
            }
        }
        assert!(close(panel_shift_hd(PanelState::State1, CLASSIC_WIDTH_MODE1, 1.), 17.677_67, 1e-4));
        assert!(close(panel_shift_hd(PanelState::State2, CLASSIC_WIDTH_MODE0, 1.), -14.142_136, 1e-4));
        assert!(close(panel_shift_hd(PanelState::State1, 1022, 1.), 255. * HD_PER_CLASSIC_PIXEL, 1e-4));
        let z = 1.5278 / 3.436_716;
        assert!(close(panel_shift_hd(PanelState::State2, CLASSIC_WIDTH_MODE1, z), -7.858_62, 1e-3));
        assert_eq!(panel_eye_delta(PanelState::Closed, CLASSIC_WIDTH_MODE1, 1.), [0.; 3]);
    }
    /// Shake waveform (SOURCE integer math): Andariel's death from CltParam2 7, Diablo appears (no ramps).
    #[test]
    fn camera_shake_amplitude_follows_the_original_ramps() {
        use shake::*;
        let a = Shake::andariel_death(7);
        assert_eq!(a, Shake::new(8, 2000, 3000, 2000));
        let at = |t| a.amplitude(t);
        assert_eq!(
            [at(0), at(1000), at(1999), at(2000), at(4999), at(5000), at(6000), at(7000), at(7001)],
            [Some(0), Some(4), Some(7), Some(8), Some(8), Some(8), Some(4), Some(0), None]
        );
        let d = DIABLO_APPEARS;
        assert_eq!([d.amplitude(0), d.amplitude(3999), d.amplitude(4000), d.amplitude(4001)], [Some(25), Some(25), Some(0), None]);
        assert_eq!(SIEGE_BEAST_STOMP, Shake::new(8, 200, 800, 600));
    }
    /// Offsets stay in [-amp, amp - 1], use the game's seed step, and update every 40 ms only.
    #[test]
    fn camera_shake_offsets_and_cadence() {
        use shake::*;
        let mut s = Seed { low: 1, high: 0 };
        assert_eq!(s.next(), 0x6ac6_90c5);
        let n = 0x6ac6_90c5u64 * 0x6ac6_90c5;
        assert_eq!(s.next(), n as u32);
        assert_eq!(s.high, (n >> 32) as u32);
        let mut seed = Seed { low: 0x1234_5678, high: 9 };
        for amp in [1, 3, 8, 20, 25] {
            for _ in 0..200 {
                let [x, y] = offsets(amp, &mut seed);
                assert!((-amp..amp).contains(&x) && (-amp..amp).contains(&y), "{amp}: {x} {y}");
            }
        }
        let mut st = ShakeState::default();
        assert_eq!(st.tick(0, &mut seed), [0, 0]);
        st.start(Shake::andariel_death(7), 1000);
        let o1 = st.tick(3000, &mut seed);
        assert_eq!(st.tick(3039, &mut seed), o1);
        let mut changed = false;
        for k in 1..20 {
            changed |= st.tick(3000 + 40 * k, &mut seed) != o1;
        }
        assert!(changed);
        assert_eq!(st.tick(8041, &mut seed), [0, 0]);
        assert!(st.active.is_none());
        st.start(Shake::new(5, 100, 0, 100), 0);
        assert!(st.active.is_none(), "loop 0 is not started");
    }
    /// Shake eye delta = the emulated original eye offsets (x 1 / y 1 / x -7 y 3 classic pixels), and the
    /// screen motion under the orthographic 4K volume.
    #[test]
    fn camera_shake_eye_delta_matches_the_reference() {
        if !shake::enabled() {
            return;
        }
        for (o, want) in [([1, 0], [-0.0625, 0., 0.0625]), ([0, 1], [0.125, 0., 0.125]), ([-7, 3], [0.8125, 0., -0.0625])] {
            let d = shake::eye_delta(o);
            assert!((0..3).all(|i| close(d[i], want[i], 1e-5)), "{o:?}: {d:?}");
        }
        let focus = [707., 0., 419.];
        let p = foot_projection(3840., 2160., ORIGINAL_MODE1_DISTANCE);
        let at = |o: [i32; 2]| {
            let mut c = pose(focus, ORIGINAL_MODE1_DISTANCE);
            let d = shake::eye_delta(o);
            c.eye = [0, 1, 2].map(|i| c.eye[i] + d[i]);
            let clip = transform([focus[0], focus[1], focus[2], 1.], &mul(&look_to_original(c.eye, c.forward()), &p));
            [clip[0] / clip[3] * 1920., clip[1] / clip[3] * 1080.]
        };
        let (c0, cx, cy) = (at([0, 0]), at([10, 0]), at([0, 10]));
        let px = 10. * HD_PER_CLASSIC_PIXEL / ortho_extent(3840., 2160., MODE1_LENGTH, 1.)[0] * 3840.;
        assert!(close(cx[0] - c0[0], px, 0.05) && close(cx[1], c0[1], 0.05), "{c0:?} {cx:?}");
        assert!(close(cy[1] - c0[1], px, 0.05) && close(cy[0], c0[0], 0.05), "{c0:?} {cy:?}");
    }
    /// The Diablo switch starts "Diablo appears" immediately by default. Disabling that policy restores
    /// the source lead-in (missile frame 150 = 6000 ms). Strength and length stay the same either way.
    #[test]
    fn camera_diablo_shake_starts_at_the_switch() {
        assert_eq!(shake::DIABLO_APPEARS_USER_DELAY_MS, 0);
        assert_eq!(shake::DIABLO_APPEARS_MISSILE_FRAME_MS, 6000);
        assert_eq!(shake::diablo_appears_delay_for(true), 0);
        assert_eq!(shake::diablo_appears_delay_for(false), 6000);
        let d = shake::DIABLO_APPEARS;
        assert_eq!((d.magnitude, d.build_ms, d.loop_ms, d.fade_ms), (25, 0, 4000, 0));
        assert_eq!(d.amplitude(0), Some(25)); // full strength in its first update (no build-up)
    }
    /// Viewer glue: an armed shake starts after its delay on the frame clock, a backward clock jump restarts
    /// the pending delay, and the shake ends after build + loop + fade.
    #[test]
    fn camera_shake_viewer_arms_and_runs_on_the_frame_clock() {
        if !shake::enabled() {
            return;
        }
        use shake::viewer::{arm, step, world_shown};
        // the delay mechanics with a 6000 ms delay (the missile frame); the Diablo switch itself arms with 0
        arm(shake::DIABLO_APPEARS, shake::DIABLO_APPEARS_MISSILE_FRAME_MS);
        for k in 1..2000 {
            assert_eq!(step(k as f32 / 60.).1, [0, 0]); // load frames do not count
        }
        world_shown();
        assert_eq!(step(10.).1, [0, 0]); // pending from 10 s
        assert_eq!(step(0.5).1, [0, 0]); // clock restarted: pending from 0.5 s
        assert_eq!(step(6.4).1, [0, 0]);
        let mut moved = false;
        for k in 0..100 {
            let (d, o) = step(6.5 + k as f32 / 60.);
            assert!(o.iter().all(|c| (-25..25).contains(c)));
            moved |= o != [0, 0] && d != [0.; 3];
        }
        assert!(moved);
        assert_eq!(step(10.6).1, [0, 0]);
        assert_eq!(step(10.7).1, [0, 0]);
        // "Camera Shake" off: the start is skipped; turned off while a shake runs: it finishes
        shake::set_option(false);
        arm(shake::DIABLO_APPEARS, 100);
        for k in 0..60 {
            assert_eq!(step(11. + k as f32 / 60.).1, [0, 0]);
        }
        shake::set_option(true);
        arm(shake::DIABLO_APPEARS, 100);
        assert_eq!(step(13.).1, [0, 0]);
        assert!((0..12).any(|k| step(13.1 + k as f32 / 60.).1 != [0, 0])); // started at 13.1 s
        shake::set_option(false);
        let mut running = false;
        for k in 1..60 {
            running |= step(13.3 + k as f32 / 60.).1 != [0, 0];
        }
        shake::set_option(true);
        assert!(running);
    }
    /// Under the orthographic 16:9 volume the pan moves the focus by 720 px at 4K: state 1 draws the
    /// character left of the centre, state 2 right; the vertical position stays.
    #[test]
    fn camera_panel_shift_pans_the_orthographic_view_by_720_px_at_4k() {
        let focus = [707., 0., 419.];
        let p = foot_projection(3840., 2160., ORIGINAL_MODE1_DISTANCE);
        let screen = |st: PanelState| {
            let mut c = pose(focus, ORIGINAL_MODE1_DISTANCE);
            let d = panel_eye_delta(st, CLASSIC_WIDTH_MODE1, 1.);
            c.eye = [0, 1, 2].map(|i| c.eye[i] + d[i]);
            let clip = transform([focus[0], focus[1], focus[2], 1.], &mul(&look_to_original(c.eye, c.forward()), &p));
            [clip[0] / clip[3] * 1920., clip[1] / clip[3] * 1080.]
        };
        let (c0, c1, c2) = (screen(PanelState::Closed), screen(PanelState::State1), screen(PanelState::State2));
        assert!(close(c1[0] - c0[0], -720., 0.5) && close(c2[0] - c0[0], 720., 0.5), "{c0:?} {c1:?} {c2:?}");
        assert!(close(c1[1], c0[1], 0.05) && close(c2[1], c0[1], 0.05));
        assert!(close(panel_shift_pixels(PanelState::State1, 3840., 2160.), -720., 0.05));
        assert!(close(panel_shift_pixels(PanelState::State2, 1920., 1080.), 360., 0.05));
        // the eye pan is along the camera's own right axis
        let r = pose(focus, ORIGINAL_MODE1_DISTANCE).right();
        assert!((0..3).all(|i| close(r[i], GAMEPLAY_RIGHT[i], 1e-5)), "{r:?}");
    }
    #[test]
    fn camera_focus_sits_0_7071_above_the_screen_centre() {
        let focus = [707., 0., 419.];
        let c = pose(focus, ORIGINAL_MODE1_DISTANCE);
        let view = look_to_original(c.eye, c.forward());
        let vp = mul(&view, &foot_projection(3840., 2160., ORIGINAL_MODE1_DISTANCE));
        let v = transform([focus[0], focus[1], focus[2], 1.], &view);
        assert!(close(v[1], 0.7071, 2e-3) && close(v[0], 0., 1e-3), "view {v:?}");
        let clip = transform([focus[0], focus[1], focus[2], 1.], &vp);
        let px_above = clip[1] / clip[3] * 1080.;
        assert!(close(px_above, 28.8, 0.2), "{px_above}");
        let f = c.forward();
        assert!(close(f[1], -0.5, 1e-6) && close(f[0], f[2], 1e-6) && f[0] < 0.);
    }
    #[test]
    fn camera_ortho_footprint_contains_the_focus_and_spans_the_volume() {
        let focus = [707., 0., 419.];
        let c = pose(focus, ORIGINAL_MODE1_DISTANCE);
        let fp = ortho_ground_footprint(&c, [94.281, 53.033], 0.);
        assert!(fp[0] < focus[0] && fp[2] > focus[0] && fp[1] < focus[2] && fp[3] > focus[2], "{fp:?}");
        // the ground diamond of a 94.3 x 106.1 (53.0 / sin 30) rectangle rotated 45 deg
        let span = ((94.281f32 / 2f32.sqrt()) + (106.066 / 2f32.sqrt())) * 1.0;
        assert!(close(fp[2] - fp[0], span, 0.1) && close(fp[3] - fp[1], span, 0.1), "{fp:?} {span}");
    }
    /// The game's Zoom toggle: a tap eases 1 -> 2.25 over 0.5 s of frame time (cubic in/out, steps capped at
    /// 0.04 s), a second tap goes back; a long hold or an adjust during the press does not toggle; the
    /// stepped adjust sets the remembered level the next tap returns to.
    #[test]
    fn camera_zoom_toggle_follows_the_original_command() {
        use zoom::*;
        assert_eq!(ease(0.), 0.);
        assert!(close(ease(0.25), 0.0625, 1e-6) && close(ease(0.5), 0.5, 1e-6) && close(ease(0.75), 0.9375, 1e-6) && close(ease(1.), 1., 1e-6));
        let mut z = ZoomState::default();
        assert_eq!(z.step(1. / 60.), 1.);
        z.press(10.);
        assert!(z.release(10.2));
        assert_eq!(z.target, 0.5);
        // 60 fps: 30 frames reach the end; a 1 s hitch counts as 0.04 s
        let mut prev = 1.;
        for k in 0..30 {
            let v = z.step(1. / 60.);
            assert!(v > prev, "frame {k}: {v}");
            prev = v;
        }
        assert!(close(prev, 2.25, 1e-4), "{prev}");
        assert!(close(z.step(1.), 2.25, 1e-6));
        let mut h = ZoomState { target: 0.5, ..Default::default() };
        h.step(1.);
        assert!(close(h.t, 0.04, 1e-6), "{}", h.t);
        // midpoint of the ease = zoom 1.625
        let m = ZoomState { t: 0.25, ..Default::default() };
        assert!(close(m.zoom(), 1.625, 1e-6));
        // second tap back; long hold does nothing
        z.press(11.);
        assert!(!z.release(11.5));
        assert_eq!(z.target, 0.5);
        z.press(12.);
        assert!(z.release(12.1));
        assert_eq!(z.target, 0.);
        for _ in 0..30 {
            z.step(1. / 60.);
        }
        assert!(close(z.zoom(), 1., 1e-5));
        // adjust during the press: no toggle; the adjusted level is remembered
        z.press(13.);
        z.adjust(2.);
        assert!(close(z.target, 0.2, 1e-6) && close(z.level, 0.2, 1e-6));
        assert!(!z.release(13.1));
        for _ in 0..30 {
            z.step(1. / 60.);
        }
        z.press(14.);
        assert!(z.release(14.1));
        assert_eq!(z.target, 0.);
        z.press(15.);
        assert!(z.release(15.1));
        assert!(close(z.target, 0.2, 1e-6), "the tap returns to the remembered level");
        z.level = 0.05;
        z.target = 0.;
        z.press(16.);
        assert!(z.release(16.1));
        assert_eq!(z.target, 0.5, "level 0.05 or less: full zoom");
        // projections: perspective P11 x zoom exactly, orthographic volume x fov ratio
        assert!(close(perspective_scale(2.25), 2.25, 1e-4) && close(perspective_scale(1.), 1., 1e-6));
        assert!(close(ortho_scale(2.25), 1.527_797 / 3.436_716, 1e-5), "{}", ortho_scale(2.25));
        // viewer glue: frame clock steps, backward clock = zero step
        viewer::step(100.);
        viewer::press_at(1.);
        assert!(viewer::release_at(1.1));
        viewer::step(100.25);
        let mid = viewer::zoom();
        assert!(mid > 1. && mid < 2.25, "{mid}");
        assert!(close(viewer::step(50.), mid, 1e-6));
        for k in 1..40 {
            viewer::step(50. + k as f32 / 60.);
        }
        assert!(close(viewer::zoom(), 2.25, 1e-4));
    }

    #[test]
    fn perspective_mode_and_zoom_matrix_match_retail_framing_and_foreshortening() {
        use crate::map_viewer::{mul, transform};

        let (w, h) = (1920., 1080.);
        let cam = pose([0., 0., 0.], ORIGINAL_MODE1_DISTANCE);
        let view = cam.view();

        let p_ortho_reg = foot_projection_mode(w, h, ORIGINAL_MODE1_DISTANCE, false, 1.0);
        let p_ortho_zoom = foot_projection_mode(w, h, ORIGINAL_MODE1_DISTANCE, false, zoom::ZOOM_TO);
        let p_persp_reg = foot_projection_mode(w, h, ORIGINAL_MODE1_DISTANCE, true, 1.0);
        let p_persp_zoom = foot_projection_mode(w, h, ORIGINAL_MODE1_DISTANCE, true, zoom::ZOOM_TO);

        // Orthographic vs perspective depth-row flags and matrix entries.
        assert!(is_reversed_orthographic(&p_ortho_reg) && is_reversed_orthographic(&p_ortho_zoom));
        assert!(!is_orthographic(&p_persp_reg) && !is_orthographic(&p_persp_zoom));
        assert_eq!(depth_row(&p_persp_reg), [GAMEPLAY_NEAR, 0., 0., 0.]);
        assert_eq!(depth_row(&p_persp_zoom), [GAMEPLAY_NEAR, 0., 0., 0.]);
        assert!((depth_row(&p_ortho_reg)[3] - 1.).abs() < 1e-6);
        assert!((p_persp_reg[0] - GAMEPLAY_P00).abs() < 1e-4 && (p_persp_reg[5] - GAMEPLAY_P11).abs() < 1e-4);
        assert!((p_persp_zoom[5] - GAMEPLAY_P11 * zoom::ZOOM_TO).abs() < 1e-3);
        assert!((p_ortho_zoom[5] / p_ortho_reg[5] - 1. / zoom::ortho_scale(zoom::ZOOM_TO)).abs() < 1e-5);

        // Non-16:9 aspect ratio preserves vertical scale and adapts horizontal scale.
        let ultrawide = foot_projection_mode(2560., 1080., ORIGINAL_MODE1_DISTANCE, true, 1.0);
        assert!((ultrawide[5] - GAMEPLAY_P11).abs() < 1e-5);
        assert!((ultrawide[0] - GAMEPLAY_P11 / (2560. / 1080.)).abs() < 1e-4);

        let project_px = |proj: &M4, world: [f32; 3]| -> [f32; 2] {
            let vp = mul(&view, proj);
            let c = transform([world[0], world[1], world[2], 1.], &vp);
            let (nx, ny) = (c[0] / c[3], c[1] / c[3]);
            [(nx + 1.) * 0.5 * w, (1. - ny) * 0.5 * h]
        };

        // Focus stays ~14.4 px above screen centre in both modes at 1080p zoom 1.
        let focus_o = project_px(&p_ortho_reg, [0., 0., 0.]);
        let focus_p = project_px(&p_persp_reg, [0., 0., 0.]);
        assert!((focus_o[0] - 960.).abs() < 0.05 && (focus_p[0] - 960.).abs() < 0.05);
        assert!((focus_o[1] - (540. - 14.4)).abs() < 0.05 && (focus_p[1] - (540. - 14.4)).abs() < 0.1);

        // Retail Perspective ON foreshortening:
        // Far-left ground (x < 960, negative x+z along view forward) shrinks toward center (+dx, +dy).
        // Near-left ground (x < 960, positive x+z toward camera) expands outward from center (-dx, +dy).
        let far_left = [-35., 0., -25.];
        let near_left = [10., 0., 28.];
        let fo = project_px(&p_ortho_reg, far_left);
        let fp = project_px(&p_persp_reg, far_left);
        assert!(fo[0] < 960. && fp[0] > fo[0] && fp[1] > fo[1], "far-left shifts inward/downward: ortho={fo:?} persp={fp:?}");

        let no = project_px(&p_ortho_reg, near_left);
        let np = project_px(&p_persp_reg, near_left);
        assert!(no[0] < 960. && np[0] < no[0] && np[1] > no[1], "near-left shifts outward/downward: ortho={no:?} persp={np:?}");

        // Zoomed mode preserves the same perspective sign at reduced magnitude (2.25x narrower span).
        let far_zoom = [-14., 0., -10.];
        let fzo = project_px(&p_ortho_zoom, far_zoom);
        let fzp = project_px(&p_persp_zoom, far_zoom);
        assert!(fzo[0] < 960. && fzp[0] > fzo[0] && fzp[1] > fzo[1], "zoomed far shifts inward/downward: ortho={fzo:?} persp={fzp:?}");
    }
}
