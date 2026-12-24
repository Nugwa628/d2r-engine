//! Interactive streamed-map viewer core (owner 906): AUTHORED free-fly camera,
//! minimum-height clamp over the streamed original terrain, scripted input
//! replay and free-fly window demand. CPU only (no device), so every rule here
//! is covered by `cargo test -p d2r-render --lib map_viewer` without a GPU.
//!
//! Provenance labels:
//! - ORIGINAL: projection structure retained from the original gameplay camera
//!   (research 901 / camera-proof): left-handed row-vector view, P00/P11 aspect
//!   ratio 16:9 (18.75 / 33.333), near plane 10 HD units, mode-1 (expansion)
//!   eye direction and distance 885.108, vertical FOV 3.436716 deg at zoom 1,
//!   camera dt clamp 0.04 s.
//! - AUTHORED (free-fly deviation, not original game behaviour): the free-fly
//!   pose itself (eye anywhere, yaw/pitch from relative mouse motion), the
//!   free-fly vertical FOV, WASD/Space/Ctrl/E/Q/Shift movement, speeds, mouse
//!   sensitivity, the minimum-height margin and probe radius, the demand view
//!   distance and the scripted-input format. The game has no free camera.
//! - The floor is the streamed original terrain mesh itself (raw28 positions +
//!   u32 patch-list indices of the SourceBank terrain packet, i.e. the exact
//!   triangles the Terrain53 VS/HS/DS prefix draws at tessellation factor 1).
//!   Domain-shader displacement beyond the patch corners is UNRESOLVED/assumed
//!   absent (factor-1 patches emit their control points).
use serde_json::{Value, json};

pub type M4 = [f32; 16];

// ------------------------------------------------------------ ORIGINAL ------
/// Original vertical FOV at zoom 1: 2*atan(24/(2*zoom*400)) (research 901).
pub const ORIGINAL_VFOV_DEG: f32 = 3.436_716;
/// Original projection scale terms (camera-proof P00/P11, 16:9).
pub const ORIGINAL_P00: f32 = 18.750_002;
pub const ORIGINAL_P11: f32 = 33.333_336;
/// Original near plane (HD units).
pub const ORIGINAL_NEAR: f32 = 10.;
/// Mode-1 (expansion game) camera offset focus->eye and distance (research 901 2.1).
pub const ORIGINAL_MODE1_OFFSET: [f32; 3] = [542.265_87, 441.941_68, 542.265_87];
pub const ORIGINAL_MODE1_DISTANCE: f32 = 885.108_46;
/// Original camera update dt clamp.
pub const ORIGINAL_DT_CLAMP_S: f32 = 0.04;
/// Forward-depth far plane of the current host projection (layout29 host
/// stand-in, 10/10000). The original is reversed infinite-far; the
/// main-lineage domain pipelines still use forward depth (LessEqual, clear 1).
pub const HOST_FORWARD_FAR: f32 = 10_000.;

// ------------------------------------------------------------- AUTHORED -----
/// AUTHORED free-fly vertical FOV. The original 3.44 deg telephoto is only usable
/// from 885 units away; a free camera near the ground needs a normal lens.
pub const FREE_FLY_VFOV_DEG: f32 = 60.;
/// AUTHORED minimum camera height above the floor (HD units). Chosen so the
/// original near plane (10) never cuts the floor even when looking straight
/// down (margin > near), plus 2 units clearance: 12 HD units = 6 subtiles.
pub const MIN_HEIGHT_MARGIN: f32 = 12.;
/// AUTHORED floor probe radius: the floor is the maximum terrain height at the
/// camera and on a ring of this radius (8 directions), which covers the near
/// plane's half-diagonal at 60 deg (10*tan30*sqrt(1+(16/9)^2) = 11.8) on slopes.
pub const CLAMP_PROBE_RADIUS: f32 = 12.;
/// AUTHORED floor used where no streamed terrain is known (outside the window
/// catalogue or before preparation): the Blood Moor ground plane y=0 that the
/// original camera targets on flat ground (research 901 2.2).
pub const FALLBACK_FLOOR_Y: f32 = 0.;
/// AUTHORED movement speeds (HD units / s). The original run speed is 28.125.
pub const FLY_SPEED: f32 = 60.;
pub const FAST_MULTIPLIER: f32 = 5.;
/// AUTHORED mouse sensitivity (degrees per raw mouse count).
pub const MOUSE_DEG_PER_COUNT: f32 = 0.12;
pub const PITCH_LIMIT_DEG: f32 = 89.;
/// AUTHORED demand view distance: ground beyond this distance from the eye is
/// not demanded (rays above the horizon are clipped here).
pub const VIEW_DISTANCE: f32 = 320.;
/// Ground footprint margin for terrain relief (same as the 878 host).
pub const FOOTPRINT_MARGIN: f32 = 8.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepthConvention {
    /// Forward depth, finite far (main-lineage host pipelines).
    Forward,
    /// Reversed infinite far (original; 878d hub).
    ReversedInfinite,
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt().max(1e-12);
    [a[0] / l, a[1] / l, a[2] / l]
}

/// Left-handed row-vector look-to view (D3DXMatrixLookAtLH layout).
pub fn look_to_lh(eye: [f32; 3], forward: [f32; 3]) -> M4 {
    let z = norm(forward);
    let x = norm(cross([0., 1., 0.], z));
    let y = cross(z, x);
    [x[0], y[0], z[0], 0., x[1], y[1], z[1], 0., x[2], y[2], z[2], 0., -dot(x, eye), -dot(y, eye), -dot(z, eye), 1.]
}
/// light1124: row-vector look-to view in the original gameplay view basis
/// (`map_terrain::OriginalCamera::gameplay`: GAMEPLAY_NATIVE_ROTATION with its
/// z column negated, determinant -1): x = forward x up, y = x x forward,
/// z = forward. For the mode-1 pose this is the original view rotation (the
/// x column (0.7071, 0, -0.7071) at the original forward). [`look_to_lh`]
/// gives the mirrored basis (x negated): the image is mirrored left-right and
/// the SourceBank root 0 normal rows (transpose x view x reflectZ) give the
/// Standard draws view normals with negative z on camera-facing surfaces, which
/// the original ASSAO reads from o1 as full occlusion (near-black props, GPU
/// probe in wiki "Viewer mirrored view basis").
pub fn look_to_original(eye: [f32; 3], forward: [f32; 3]) -> M4 {
    let z = norm(forward);
    let x = norm(cross(z, [0., 1., 0.]));
    let y = cross(x, z);
    [x[0], y[0], z[0], 0., x[1], y[1], z[1], 0., x[2], y[2], z[2], 0., -dot(x, eye), -dot(y, eye), -dot(z, eye), 1.]
}
/// Row-vector LH perspective with an explicit aspect ratio (`width / height`) and original near plane.
pub fn perspective_with_aspect(vfov_deg: f32, aspect: f32, depth: DepthConvention) -> M4 {
    debug_assert!(aspect.is_finite() && aspect > 0.0);
    let safe_aspect = if aspect.is_finite() && aspect > 0.0 { aspect.max(1e-6) } else { ORIGINAL_P11 / ORIGINAL_P00 };
    let p11 = if (vfov_deg - ORIGINAL_VFOV_DEG).abs() < 1e-6 { ORIGINAL_P11 } else { 1. / (vfov_deg.to_radians() * 0.5).tan() };
    let p00 = p11 / safe_aspect;
    let n = ORIGINAL_NEAR;
    let (a, b) = match depth {
        DepthConvention::Forward => {
            let f = HOST_FORWARD_FAR;
            (f / (f - n), -n * f / (f - n))
        }
        DepthConvention::ReversedInfinite => (0., n),
    };
    [p00, 0., 0., 0., 0., p11, 0., 0., 0., 0., a, 1., 0., 0., b, 0.]
}
/// Row-vector LH perspective with the original 16:9 P00/P11 ratio and near plane.
pub fn perspective(vfov_deg: f32, depth: DepthConvention) -> M4 {
    perspective_with_aspect(vfov_deg, ORIGINAL_P11 / ORIGINAL_P00, depth)
}
pub fn mul(a: &M4, b: &M4) -> M4 {
    let mut o = [0.; 16];
    for r in 0..4 {
        for c in 0..4 {
            o[r * 4 + c] = (0..4).map(|k| a[r * 4 + k] * b[k * 4 + c]).sum();
        }
    }
    o
}
/// Row vector times matrix.
pub fn transform(p: [f32; 4], m: &M4) -> [f32; 4] {
    std::array::from_fn(|c| (0..4).map(|k| p[k] * m[k * 4 + c]).sum())
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FlyInput {
    pub forward: bool,
    pub back: bool,
    pub left: bool,
    pub right: bool,
    pub up: bool,
    pub down: bool,
    pub fast: bool,
    /// Raw relative mouse counts this frame (x right, y down; Win32 raw input).
    pub mouse: [f32; 2],
    /// arrow play layer: F held (fly toggle on the press edge).
    pub toggle_fly: bool,
    /// arrow play layer: walk target (world XZ) clicked this frame.
    pub click: Option<[f32; 2]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlyParams {
    pub speed: f32,
    pub fast_multiplier: f32,
    pub deg_per_count: f32,
    pub margin: f32,
    pub probe_radius: f32,
    pub vfov_deg: f32,
}
impl Default for FlyParams {
    fn default() -> Self {
        Self { speed: FLY_SPEED, fast_multiplier: FAST_MULTIPLIER, deg_per_count: MOUSE_DEG_PER_COUNT, margin: MIN_HEIGHT_MARGIN, probe_radius: CLAMP_PROBE_RADIUS, vfov_deg: FREE_FLY_VFOV_DEG }
    }
}
impl FlyParams {
    pub fn check(&self) -> Result<(), String> {
        if !(self.margin > ORIGINAL_NEAR) {
            return Err(format!("min-height margin {} must exceed the original near plane {ORIGINAL_NEAR}", self.margin));
        }
        if !(self.vfov_deg > 0. && self.vfov_deg < 170.) || !(self.speed > 0.) || !(self.fast_multiplier >= 1.) || !(self.probe_radius >= 0.) {
            return Err("invalid fly parameters".into());
        }
        Ok(())
    }
}

/// AUTHORED free-fly camera: eye position, yaw (0 = +z, +90 = +x) and pitch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlyCamera {
    pub eye: [f32; 3],
    pub yaw_deg: f32,
    pub pitch_deg: f32,
}

/// Result of one camera step (per frame), recorded for the clamp proof.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StepRecord {
    pub eye: [f32; 3],
    pub floor: f32,
    /// True when streamed terrain was known at the probe points.
    pub floor_known: bool,
    pub clamped: bool,
    pub moved: f32,
}

impl FlyCamera {
    /// The original gameplay framing (mode 1) over a ground focus point: the
    /// eye at focus + mode-1 offset, looking at the focus.
    pub fn original_pose(focus: [f32; 3]) -> Self {
        if crate::camera::enabled() {
            return crate::camera::pose(focus, ORIGINAL_MODE1_DISTANCE); // Fixed 30/45 rotation, focus 0.7071 above centre
        }
        let o = ORIGINAL_MODE1_OFFSET;
        let eye = [focus[0] + o[0], focus[1] + o[1], focus[2] + o[2]];
        let f = norm(sub(focus, eye));
        Self { eye, yaw_deg: f[0].atan2(f[2]).to_degrees(), pitch_deg: f[1].asin().to_degrees() }
    }
    pub fn forward(&self) -> [f32; 3] {
        let (y, p) = (self.yaw_deg.to_radians(), self.pitch_deg.to_radians());
        [p.cos() * y.sin(), p.sin(), p.cos() * y.cos()]
    }
    /// Horizontal screen-right vector in the original view basis
    /// ([`look_to_original`]): forward x up.
    pub fn right(&self) -> [f32; 3] {
        let y = self.yaw_deg.to_radians();
        [-y.cos(), 0., y.sin()]
    }
    pub fn view(&self) -> M4 {
        look_to_original(self.eye, self.forward())
    }
    /// One frame: mouse look, movement relative to the look direction, then the
    /// minimum-height clamp against `floor(x, z)` (None = unknown terrain).
    pub fn step(&mut self, input: &FlyInput, dt: f32, params: &FlyParams, floor: &dyn Fn(f32, f32) -> Option<f32>) -> StepRecord {
        let dt = dt.clamp(0., ORIGINAL_DT_CLAMP_S);
        self.yaw_deg -= input.mouse[0] * params.deg_per_count; // mouse right turns toward `right()`
        self.yaw_deg = (self.yaw_deg + 180.).rem_euclid(360.) - 180.;
        self.pitch_deg = (self.pitch_deg - input.mouse[1] * params.deg_per_count).clamp(-PITCH_LIMIT_DEG, PITCH_LIMIT_DEG);
        let (f, r) = (self.forward(), self.right());
        let axis = |p: bool, n: bool| (p as i32 - n as i32) as f32;
        let (fw, rt, up) = (axis(input.forward, input.back), axis(input.right, input.left), axis(input.up, input.down));
        let mut v = [f[0] * fw + r[0] * rt, f[1] * fw + r[1] * rt + up, f[2] * fw + r[2] * rt];
        let len = dot(v, v).sqrt();
        let speed = params.speed * if input.fast { params.fast_multiplier } else { 1. };
        if len > 1e-6 {
            v = [v[0] / len * speed * dt, v[1] / len * speed * dt, v[2] / len * speed * dt];
        } else {
            v = [0.; 3];
        }
        let before = self.eye;
        for i in 0..3 {
            self.eye[i] += v[i];
        }
        let (h, known) = probe_floor(self.eye[0], self.eye[2], params.probe_radius, floor);
        let min_y = h + params.margin;
        let clamped = self.eye[1] < min_y;
        if clamped {
            self.eye[1] = min_y;
        }
        let d = sub(self.eye, before);
        StepRecord { eye: self.eye, floor: h, floor_known: known, clamped, moved: dot(d, d).sqrt() }
    }
}

/// Maximum floor at the point and on 8 ring points; unknown samples use the
/// fallback ground plane.
pub fn probe_floor(x: f32, z: f32, radius: f32, floor: &dyn Fn(f32, f32) -> Option<f32>) -> (f32, bool) {
    let mut h = f32::NEG_INFINITY;
    let mut known = false;
    let mut pts = vec![(x, z)];
    if radius > 0. {
        for k in 0..8 {
            let a = k as f32 * std::f32::consts::FRAC_PI_4;
            pts.push((x + radius * a.cos(), z + radius * a.sin()));
        }
    }
    for (px, pz) in pts {
        match floor(px, pz) {
            Some(y) => {
                known = true;
                h = h.max(y);
            }
            None => h = h.max(FALLBACK_FLOOR_Y),
        }
    }
    (h, known)
}

/// Ground footprint [xmin, zmin, xmax, zmax] for an explicit aspect ratio (`width / height`).
pub fn ground_footprint_with_aspect(cam: &FlyCamera, vfov_deg: f32, aspect: f32, ground: f32, view_distance: f32) -> [f32; 4] {
    debug_assert!(aspect.is_finite() && aspect > 0.0);
    let safe_aspect = if aspect.is_finite() && aspect > 0.0 { aspect.max(1e-6) } else { ORIGINAL_P11 / ORIGINAL_P00 };
    let f = cam.forward();
    let r = cam.right();
    let u = cross(f, r);
    let ty = (vfov_deg.to_radians() * 0.5).tan();
    let tx = ty * safe_aspect;
    let mut b = [cam.eye[0], cam.eye[2], cam.eye[0], cam.eye[2]];
    let n = 8;
    for i in 0..=n {
        for j in 0..=n {
            if i != 0 && i != n && j != 0 && j != n {
                continue; // frustum boundary only
            }
            let sx = (i as f32 / n as f32) * 2. - 1.;
            let sy = (j as f32 / n as f32) * 2. - 1.;
            let d = norm([f[0] + r[0] * sx * tx + u[0] * sy * ty, f[1] + r[1] * sx * tx + u[1] * sy * ty, f[2] + r[2] * sx * tx + u[2] * sy * ty]);
            let mut t = view_distance;
            if d[1] < -1e-6 {
                t = t.min((ground - cam.eye[1]) / d[1]).max(0.);
            } else if d[1] > 1e-6 {
                // arrow B5 (light1124 pitch-up, AUTHORED): a ray above the horizon sees window
                // content only below the WINDOW_CONTENT_Y top plane; it no longer runs out to the
                // view distance (an upward view demanded 19-30 windows that show only sky).
                t = t.min(((WINDOW_CONTENT_Y[1] - cam.eye[1]) / d[1]).max(0.));
            }
            let g = [cam.eye[0] + d[0] * t, cam.eye[2] + d[2] * t];
            b = [b[0].min(g[0]), b[1].min(g[1]), b[2].max(g[0]), b[3].max(g[1])];
        }
        // arrow B5: a frustum column that straddles the horizon sees content (or ground) out
        // to the view distance along its horizontal ray, which the boundary samples above miss
        // once the upward rays end at the content top. Same reach as before the clip.
        let sx = (i as f32 / n as f32) * 2. - 1.;
        let den = u[1] * ty;
        if den.abs() > 1e-6 {
            let sy = -(f[1] + r[1] * sx * tx) / den;
            if sy.abs() <= 1. {
                let d = norm([f[0] + r[0] * sx * tx + u[0] * sy * ty, 0., f[2] + r[2] * sx * tx + u[2] * sy * ty]);
                let g = [cam.eye[0] + d[0] * view_distance, cam.eye[2] + d[2] * view_distance];
                b = [b[0].min(g[0]), b[1].min(g[1]), b[2].max(g[0]), b[3].max(g[1])];
            }
        }
    }
    [b[0] - FOOTPRINT_MARGIN, b[1] - FOOTPRINT_MARGIN, b[2] + FOOTPRINT_MARGIN, b[3] + FOOTPRINT_MARGIN]
}
/// Ground footprint [xmin, zmin, xmax, zmax] of the camera frustum at the original 16:9 aspect.
pub fn ground_footprint(cam: &FlyCamera, vfov_deg: f32, ground: f32, view_distance: f32) -> [f32; 4] {
    ground_footprint_with_aspect(cam, vfov_deg, ORIGINAL_P11 / ORIGINAL_P00, ground, view_distance)
}
/// AUTHORED draw culling: height band assumed for a window's content (terrain
/// at y=0 plus props/trees) when testing its box against the view frustum.
pub const WINDOW_CONTENT_Y: [f32; 2] = [-8., 96.];
/// True unless the window box [x0,z0,x1,z1] x WINDOW_CONTENT_Y lies entirely
/// outside one clip plane of `view * projection` (row vectors, D3D clip z>=0).
pub fn window_in_frustum(b: &[f32; 4], view: &M4, projection: &M4) -> bool {
    let vp = mul(view, projection);
    let c: Vec<[f32; 4]> = [b[0], b[2]]
        .iter()
        .flat_map(|&x| [b[1], b[3]].into_iter().flat_map(move |z| WINDOW_CONTENT_Y.map(|y| [x, y, z, 1.])))
        .map(|p| transform(p, &vp))
        .collect();
    let planes: [&dyn Fn(&[f32; 4]) -> bool; 5] = [&|q| q[0] < -q[3], &|q| q[0] > q[3], &|q| q[1] < -q[3], &|q| q[1] > q[3], &|q| q[2] < 0.];
    !planes.iter().any(|out| c.iter().all(|q| out(q)))
}
/// Conservative AABB-vs-clip-frustum test (all eight corners outside one plane culls; non-finite stays visible).
pub fn box_in_clip(b: &[[f32; 3]; 2], clip: &M4) -> bool {
    let mut out = [true; 6];
    for i in 0..8 {
        let p = [b[i & 1][0], b[(i >> 1) & 1][1], b[(i >> 2) & 1][2]];
        let c = transform([p[0], p[1], p[2], 1.], clip);
        if !c.iter().all(|v| v.is_finite()) {
            return true;
        }
        let w = c[3];
        let tests = [c[0] >= -w, c[0] <= w, c[1] >= -w, c[1] <= w, c[2] >= 0., c[2] <= w];
        for (o, t) in out.iter_mut().zip(tests) {
            *o &= !t;
        }
    }
    !out.iter().any(|o| *o)
}
pub fn hit(b: &[f32; 4], f: &[f32; 4]) -> bool {
    b[0] < f[2] && b[2] > f[0] && b[1] < f[3] && b[3] > f[1]
}
fn shift(f: &[f32; 4], dx: f32, dz: f32, grow: f32) -> [f32; 4] {
    [f[0] + dx - grow, f[1] + dz - grow, f[2] + dx + grow, f[3] + dz + grow]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub enum Class {
    Visible,
    Lookahead,
    Ring,
}
/// Free-fly demand: Visible (footprint), Lookahead (footprint swept along the
/// ground velocity for `horizon_s`, rank = ms to visible; then any window inside
/// `look`, the all-yaw view disc around the eye, rank 50000 + distance, so a turn
/// of the look direction finds its windows prepared) and Ring (footprint grown
/// by `ring`, rank 100000 + distance).
pub fn classify(tiles: &[([f32; 4], usize)], fp: [f32; 4], look: [f32; 4], velocity: [f32; 2], horizon_s: f32, ring: f32) -> Vec<(usize, Class, u64)> {
    let mut out = vec![];
    for &(b, id) in tiles {
        if hit(&b, &fp) {
            out.push((id, Class::Visible, 0));
            continue;
        }
        let steps = (horizon_s / 0.05).ceil() as u32;
        let speed2 = velocity[0] * velocity[0] + velocity[1] * velocity[1];
        let ttv = (speed2 > 1e-6).then(|| (1..=steps).map(|s| s as f32 * 0.05).find(|t| hit(&b, &shift(&fp, velocity[0] * t, velocity[1] * t, 0.)))).flatten();
        let dist = |f: &[f32; 4]| {
            let dx = (b[0] - f[2]).max(f[0] - b[2]).max(0.);
            let dz = (b[1] - f[3]).max(f[1] - b[3]).max(0.);
            (dx * dx + dz * dz).sqrt() as u64
        };
        if let Some(t) = ttv {
            out.push((id, Class::Lookahead, (t * 1000.) as u64));
        } else if hit(&b, &look) {
            out.push((id, Class::Lookahead, 50_000 + dist(&fp)));
        } else if hit(&b, &shift(&fp, 0., 0., ring)) {
            let dx = (b[0] - fp[2]).max(fp[0] - b[2]).max(0.);
            let dz = (b[1] - fp[3]).max(fp[1] - b[3]).max(0.);
            out.push((id, Class::Ring, 100_000 + (dx * dx + dz * dz).sqrt() as u64));
        }
    }
    out.sort_by_key(|x| (x.1, x.2, x.0));
    out
}
/// orbfly B5 (AUTHORED host policy): rank inside Visible = ground distance (HD) from `near`
/// (the fly eye, or the player on foot) to the window box; 0 for the window under it. Before,
/// every Visible window had rank 0 and Visible windows bound in window-id order, so under the
/// VRAM window cap far windows could hold the slots while near ones stayed black (user zip -8
/// screenshot). The class order is unchanged (Visible < Lookahead < Ring).
pub fn rank_visible_by_distance(classes: &mut [(usize, Class, u64)], bounds: impl Fn(usize) -> [f32; 4], near: [f32; 2]) {
    for c in classes.iter_mut().filter(|c| c.1 == Class::Visible) {
        let b = bounds(c.0);
        let dx = (b[0] - near[0]).max(near[0] - b[2]).max(0.);
        let dz = (b[1] - near[1]).max(near[1] - b[3]).max(0.);
        c.2 = (dx * dx + dz * dz).sqrt() as u64;
    }
    classes.sort_by_key(|x| (x.1, x.2, x.0));
}
/// arrow B (AUTHORED host policy): a Visible window (footprint AABB) that
/// fails the draw test (an off-screen corner of the ground trapezoid's bounding box) carries this
/// rank plus its capped ground distance. It then ranks below velocity lookahead (rank = ms until
/// visible, < 45 s) and above the all-yaw disc (50000 + distance) in the demand order, the upload
/// start/pump order, the producer queue and the room eviction. Measured cause (cold p2 on hooks
/// 4db191ab, 22:33): the producer made 160-64/144-80/160-80/160-48/160-32 (east corners, never on
/// screen) before 96-48 in the walk direction, which became a 1.49 s on-screen hole.
/// The class stays Visible, so the coverage metrics are unchanged. D2R_OFFSCREEN_RANK=0: off.
pub const OFFSCREEN_VISIBLE_RANK: u64 = 45_000;
pub fn offscreen_rank(distance: u64) -> u64 {
    OFFSCREEN_VISIBLE_RANK + distance.min(4_999)
}
pub fn offscreen_rank_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("D2R_OFFSCREEN_RANK").is_ok_and(|v| v.trim() == "0"))
}
/// arrow B: demand tier, lowest first: 0 on-screen Visible, 1 velocity lookahead, 2 off-screen
/// Visible (rank >= OFFSCREEN_VISIBLE_RANK), 3 all-yaw disc, 4 ring. Without off-screen ranks this
/// is the former class order.
pub fn demand_tier(c: Class, rank: u64) -> u8 {
    match c {
        Class::Visible if rank < OFFSCREEN_VISIBLE_RANK => 0,
        Class::Lookahead if rank < 50_000 => 1,
        Class::Visible => 2,
        Class::Lookahead => 3,
        Class::Ring => 4,
    }
}
/// arrow B: as rank_visible_by_distance, with the draw test: off-screen Visible windows get
/// offscreen_rank(distance), and the list is sorted by (demand tier, rank, id).
pub fn rank_visible_draw_first(classes: &mut [(usize, Class, u64)], bounds: impl Fn(usize) -> [f32; 4], near: [f32; 2], onscreen: &dyn Fn(&[f32; 4]) -> bool) {
    rank_visible_by_distance(classes, &bounds, near);
    for c in classes.iter_mut().filter(|c| c.1 == Class::Visible) {
        if !onscreen(&bounds(c.0)) {
            c.2 = offscreen_rank(c.2);
        }
    }
    classes.sort_by_key(|x| (demand_tier(x.1, x.2), x.2, x.0));
}
/// GPU residency priority: 0 unwanted, 1 ring, 2 all-yaw disc, 3 off-screen Visible (arrow B),
/// 4 velocity lookahead, 5 on-screen Visible.
pub fn residency_level(c: Option<(Class, u64)>) -> u8 {
    match c {
        Some((cl, r)) => 5 - demand_tier(cl, r),
        None => 0,
    }
}
/// orbfly B5, AUTHORED host policy: a Visible request takes the slot of a bound Visible window
/// only when that window is more than this much farther (HD; one 160 HD window edge), so two
/// windows at about the same distance do not trade the slot every frame.
pub const VISIBLE_YIELD_HD: u64 = 160;
/// Room eviction victim for a request of class/rank `need` among the bound windows
/// (key, class/rank if wanted, last wanted frame). As before: an unwanted, ring or disc window
/// (level <= 2) of strictly lower level, lowest level and least recently wanted first.
/// orbfly B5: a Visible request may also take the slot of a Visible window farther by more
/// than VISIBLE_YIELD_HD (farthest first); velocity lookahead (level 4) is never a victim.
/// arrow B: an off-screen Visible window (level 3) is a victim for an on-screen Visible or a
/// velocity lookahead request.
pub fn room_victim<'a>(bound: impl Iterator<Item = (&'a str, Option<(Class, u64)>, u64)>, need: (Class, u64)) -> Option<&'a str> {
    let need_level = residency_level(Some(need));
    bound
        .filter(|(_, c, _)| {
            let l = residency_level(*c);
            (l < need_level && l <= 3) || (need.0 == Class::Visible && matches!(c, Some((Class::Visible, r)) if *r > need.1.saturating_add(VISIBLE_YIELD_HD)))
        })
        .min_by_key(|(k, c, w)| {
            let l = residency_level(*c);
            let far = if matches!(c, Some((Class::Visible, _))) { u64::MAX - c.map_or(0, |c| c.1) } else { 0 };
            (l, far, *w, *k)
        })
        .map(|(k, _, _)| k)
}
/// AUTHORED all-yaw lookahead box: the eye's ground disc of the view distance
/// (plus margin), i.e. every footprint a pure look rotation can produce.
pub fn look_box(cam: &FlyCamera, view_distance: f32) -> [f32; 4] {
    let r = view_distance + FOOTPRINT_MARGIN;
    [cam.eye[0] - r, cam.eye[2] - r, cam.eye[0] + r, cam.eye[2] + r]
}
/// Camera focus for the environment, atmosphere, shadow fit and unit light: the
/// ground point of the view ray (at most `max_distance` away), else below the eye.
pub fn view_focus(cam: &FlyCamera, ground: f32, max_distance: f32) -> [f32; 3] {
    let f = cam.forward();
    let t = if f[1] < -1e-3 { ((ground - cam.eye[1]) / f[1]).clamp(0., max_distance) } else { 0. };
    [cam.eye[0] + f[0] * t, ground, cam.eye[2] + f[2] * t]
}
/// Area of the footprint (clipped to the view) not covered by any catalogue
/// window: ground an endless generator would have to supply.
pub fn uncovered_area(tiles: &[[f32; 4]], fp: [f32; 4]) -> f32 {
    // Sample on a 4-unit grid (exact enough for reporting).
    let step = 4.;
    let (mut n, mut miss) = (0u64, 0u64);
    let mut z = fp[1] + step * 0.5;
    while z < fp[3] {
        let mut x = fp[0] + step * 0.5;
        while x < fp[2] {
            n += 1;
            if !tiles.iter().any(|b| x >= b[0] && x < b[2] && z >= b[1] && z < b[3]) {
                miss += 1;
            }
            x += step;
        }
        z += step;
    }
    if n == 0 { 0. } else { miss as f32 * step * step }
}

// ------------------------------------------------------------ floor ---------
/// One window's floor: the original terrain triangles bucketed on a flat CSR grid.
pub struct HeightField {
    pub bounds: [f32; 4],
    pub y_range: [f32; 2],
    tris: Box<[[[f32; 3]; 3]]>,
    cell: f32,
    nx: usize,
    nz: usize,
    bucket_offsets: Box<[u32]>,
    bucket_tris: Box<[u32]>,
}
impl HeightField {
    #[inline]
    fn bucket(&self, idx: usize) -> &[u32] {
        let start = self.bucket_offsets[idx] as usize;
        let end = self.bucket_offsets[idx + 1] as usize;
        &self.bucket_tris[start..end]
    }
    /// From raw28 vertices (position xyzw at byte 0) and u32 patch-list indices.
    pub fn from_raw28(vertices: &[u8], indices: &[u8]) -> Result<Self, String> {
        if vertices.len() % 28 != 0 || indices.len() % 12 != 0 || indices.is_empty() {
            return Err("raw28 vertices / u32 triangle indices expected".into());
        }
        let f = |b: &[u8], at: usize| f32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let pos: Vec<[f32; 3]> = vertices.chunks_exact(28).map(|v| [f(v, 0), f(v, 4), f(v, 8)]).collect();
        let idx: Vec<u32> = indices.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
        let mut tris = Vec::with_capacity(idx.len() / 3);
        for t in idx.chunks_exact(3) {
            let g = |i: u32| pos.get(i as usize).copied().ok_or("terrain index out of range");
            tris.push([g(t[0])?, g(t[1])?, g(t[2])?]);
        }
        Self::from_triangles(tris)
    }
    pub fn from_triangles(tris: Vec<[[f32; 3]; 3]>) -> Result<Self, String> {
        let mut b = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
        let mut yr = [f32::INFINITY, f32::NEG_INFINITY];
        for t in &tris {
            for p in t {
                if !p.iter().all(|v| v.is_finite()) {
                    return Err("non-finite terrain position".into());
                }
                b = [b[0].min(p[0]), b[1].min(p[2]), b[2].max(p[0]), b[3].max(p[2])];
                yr = [yr[0].min(p[1]), yr[1].max(p[1])];
            }
        }
        if tris.is_empty() {
            return Err("empty terrain".into());
        }
        let cell = 4f32;
        let nx = (((b[2] - b[0]) / cell).ceil() as usize).max(1);
        let nz = (((b[3] - b[1]) / cell).ceil() as usize).max(1);
        let grid_len = nx * nz;
        let mut counts = vec![0u32; grid_len];
        let cx_of = |x: f32| (((x - b[0]) / cell).floor().max(0.) as usize).min(nx - 1);
        let cz_of = |z: f32| (((z - b[1]) / cell).floor().max(0.) as usize).min(nz - 1);
        for t in &tris {
            let x0 = t.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
            let x1 = t.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
            let z0 = t.iter().map(|p| p[2]).fold(f32::INFINITY, f32::min);
            let z1 = t.iter().map(|p| p[2]).fold(f32::NEG_INFINITY, f32::max);
            for zz in cz_of(z0)..=cz_of(z1) {
                for xx in cx_of(x0)..=cx_of(x1) {
                    counts[zz * nx + xx] += 1;
                }
            }
        }
        let mut bucket_offsets = Vec::with_capacity(grid_len + 1);
        let mut total = 0u32;
        bucket_offsets.push(0);
        for &c in &counts {
            total = total.checked_add(c).ok_or("height field bucket overflow")?;
            bucket_offsets.push(total);
        }
        let mut cursor = bucket_offsets[..grid_len].to_vec();
        let mut bucket_tris = vec![0u32; total as usize];
        for (i, t) in tris.iter().enumerate() {
            let x0 = t.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
            let x1 = t.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
            let z0 = t.iter().map(|p| p[2]).fold(f32::INFINITY, f32::min);
            let z1 = t.iter().map(|p| p[2]).fold(f32::NEG_INFINITY, f32::max);
            for zz in cz_of(z0)..=cz_of(z1) {
                for xx in cx_of(x0)..=cx_of(x1) {
                    let cell_idx = zz * nx + xx;
                    let slot = cursor[cell_idx] as usize;
                    bucket_tris[slot] = i as u32;
                    cursor[cell_idx] += 1;
                }
            }
        }
        Ok(Self {
            bounds: b,
            y_range: yr,
            tris: tris.into_boxed_slice(),
            cell,
            nx,
            nz,
            bucket_offsets: bucket_offsets.into_boxed_slice(),
            bucket_tris: bucket_tris.into_boxed_slice(),
        })
    }
    /// Highest terrain surface at (x, z) (barycentric on every covering triangle).
    pub fn sample(&self, x: f32, z: f32) -> Option<f32> {
        let b = self.bounds;
        if x < b[0] || x > b[2] || z < b[1] || z > b[3] {
            return None;
        }
        let cx = (((x - b[0]) / self.cell) as usize).min(self.nx - 1);
        let cz = (((z - b[1]) / self.cell) as usize).min(self.nz - 1);
        let mut best: Option<f32> = None;
        for &i in self.bucket(cz * self.nx + cx) {
            let [a, bb, c] = self.tris[i as usize];
            let d = (bb[2] - c[2]) * (a[0] - c[0]) + (c[0] - bb[0]) * (a[2] - c[2]);
            if d.abs() < 1e-9 {
                continue; // vertical/degenerate in plan view
            }
            let l0 = ((bb[2] - c[2]) * (x - c[0]) + (c[0] - bb[0]) * (z - c[2])) / d;
            let l1 = ((c[2] - a[2]) * (x - c[0]) + (a[0] - c[0]) * (z - c[2])) / d;
            let l2 = 1. - l0 - l1;
            let e = -1e-4;
            if l0 >= e && l1 >= e && l2 >= e {
                let y = l0 * a[1] + l1 * bb[1] + l2 * c[1];
                best = Some(best.map_or(y, |v: f32| v.max(y)));
            }
        }
        best
    }
    /// The highest height `t` at which the ray `(x + shear t, t, z + shear t)` meets a
    /// triangle, i.e. the first floor the original unit ground ray meets coming from the camera. Each candidate triangle
    /// is sheared into the logical plane (`p - shear p.y` on X and Z) and tested at `(x, z)`, like d2r-map's
    /// `unit_floor_physics` field; the candidates come from the buckets along the ray's diagonal path.
    pub fn unit_ray_height(&self, x: f32, z: f32, shear: f32) -> Option<f32> {
        if shear <= 0. {
            return self.sample(x, z);
        }
        let b = self.bounds;
        // The ray's world X/Z is (x + u, z + u), u = shear t, t over the field's height range.
        let u_start = (shear * self.y_range[0]).max(b[0] - x).max(b[1] - z);
        let u_end = (shear * self.y_range[1]).min(b[2] - x).min(b[3] - z);
        if !(u_start <= u_end) {
            return None;
        }
        let cell_of = |v: f32, lo: f32, n: usize| (((v - lo) / self.cell).floor().max(0.) as usize).min(n - 1);
        let (mut cx, mut cz) = (cell_of(x + u_start, b[0], self.nx), cell_of(z + u_start, b[1], self.nz));
        let (last_x, last_z) = (cell_of(x + u_end, b[0], self.nx), cell_of(z + u_end, b[1], self.nz));
        let mut best: Option<f32> = None;
        let e = -1e-4;
        loop {
            for &i in self.bucket(cz * self.nx + cx) {
                let [a, bb, c] = self.tris[i as usize].map(|p| [p[0] - shear * p[1], p[1], p[2] - shear * p[1]]);
                let d = (bb[2] - c[2]) * (a[0] - c[0]) + (c[0] - bb[0]) * (a[2] - c[2]);
                if d.abs() < 1e-9 {
                    continue; // degenerate in the logical plane
                }
                let l0 = ((bb[2] - c[2]) * (x - c[0]) + (c[0] - bb[0]) * (z - c[2])) / d;
                let l1 = ((c[2] - a[2]) * (x - c[0]) + (a[0] - c[0]) * (z - c[2])) / d;
                let l2 = 1. - l0 - l1;
                if l0 >= e && l1 >= e && l2 >= e {
                    let y = l0 * a[1] + l1 * bb[1] + l2 * c[1];
                    best = Some(best.map_or(y, |v: f32| v.max(y)));
                }
            }
            if cx >= last_x && cz >= last_z {
                break;
            }
            // Next cell along the diagonal: whichever boundary (X or Z) the ray crosses first, both at a corner.
            let ux = b[0] + (cx + 1) as f32 * self.cell - x;
            let uz = b[1] + (cz + 1) as f32 * self.cell - z;
            let step_x = cx < last_x && (ux <= uz || cz >= last_z);
            let step_z = cz < last_z && (uz <= ux || cx >= last_x);
            if step_x {
                cx += 1;
            }
            if step_z {
                cz += 1;
            }
            if !step_x && !step_z {
                break;
            }
        }
        best
    }
    /// Attribute an already sampled height only when exactly one covering triangle produced it.
    pub fn unique_triangle_at_height(&self, x: f32, z: f32, height: f32) -> Option<u32> {
        let b = self.bounds;
        if x < b[0] || x > b[2] || z < b[1] || z > b[3] {
            return None;
        }
        let cx = (((x - b[0]) / self.cell) as usize).min(self.nx - 1);
        let cz = (((z - b[1]) / self.cell) as usize).min(self.nz - 1);
        let mut triangle = None;
        for &i in self.bucket(cz * self.nx + cx) {
            let [a, bb, c] = self.tris[i as usize];
            let d = (bb[2] - c[2]) * (a[0] - c[0]) + (c[0] - bb[0]) * (a[2] - c[2]);
            if d.abs() < 1e-9 {
                continue; // vertical/degenerate in plan view
            }
            let l0 = ((bb[2] - c[2]) * (x - c[0]) + (c[0] - bb[0]) * (z - c[2])) / d;
            let l1 = ((c[2] - a[2]) * (x - c[0]) + (a[0] - c[0]) * (z - c[2])) / d;
            let l2 = 1. - l0 - l1;
            let e = -1e-4;
            if l0 >= e && l1 >= e && l2 >= e {
                let y = l0 * a[1] + l1 * bb[1] + l2 * c[1];
                if y == height {
                    if triangle.is_some() { return None; }
                    triangle = Some(i);
                }
            }
        }
        triangle
    }
    /// Time to the first floor triangle along the view ray.
    pub fn ray_floor_t(&self, near: [f32; 3], ray: [f32; 3]) -> Option<f32> {
        self.ray_floor_t_where(near, ray, |_| true)
    }

    /// Time to the first floor triangle along the view ray whose hit point satisfies `keep`.
    pub fn ray_floor_t_where(&self, near: [f32; 3], ray: [f32; 3], keep: impl FnMut([f32; 3]) -> bool) -> Option<f32> {
        self.ray_floor_hit_where(near, ray, keep).map(|(t, _)| t)
    }

    /// Retain the winning triangle for callers comparing two rays into the same field.
    pub fn ray_floor_hit(&self, near: [f32; 3], ray: [f32; 3]) -> Option<(f32, usize)> {
        self.ray_floor_hit_where(near, ray, |_| true)
    }

    fn ray_floor_hit_where(&self, near: [f32; 3], ray: [f32; 3], keep: impl FnMut([f32; 3]) -> bool) -> Option<(f32, usize)> {
        static GRID_ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let grid_on = *GRID_ON.get_or_init(|| {
            std::env::var("D2R_RAY_FLOOR_GRID").map_or(true, |v| v.trim() != "0")
                && std::env::var("D2R_FAST_RAY_FLOOR").map_or(true, |v| v.trim() != "0")
        });
        if grid_on {
            self.ray_floor_hit_grid_where(near, ray, keep)
        } else {
            self.ray_floor_hit_brute_where(near, ray, keep)
        }
    }

    #[inline]
    fn ray_tri_hit(near: [f32; 3], ray: [f32; 3], [a, b, c]: [[f32; 3]; 3]) -> Option<f32> {
        let ab = sub(b, a);
        let ac = sub(c, a);
        if cross(ab, ac)[1].abs() < 1e-9 {
            return None; // The floor sampler also excludes vertical surfaces.
        }
        let p = cross(ray, ac);
        let det = dot(ab, p);
        if det.abs() < 1e-9 {
            return None;
        }
        let s = sub(near, a);
        let u = dot(s, p) / det;
        let q = cross(s, ab);
        let v = dot(ray, q) / det;
        let t = dot(ac, q) / det;
        (u >= -1e-6 && v >= -1e-6 && u + v <= 1.0 + 1e-6 && t >= 0.0).then_some(t)
    }

    fn ray_floor_hit_brute(&self, near: [f32; 3], ray: [f32; 3]) -> Option<(f32, usize)> {
        self.ray_floor_hit_brute_where(near, ray, |_| true)
    }

    fn ray_floor_hit_brute_where(&self, near: [f32; 3], ray: [f32; 3], mut keep: impl FnMut([f32; 3]) -> bool) -> Option<(f32, usize)> {
        let [top, bottom] = [(self.y_range[1] - near[1]) / ray[1], (self.y_range[0] - near[1]) / ray[1]];
        let top = top.max(0.0);
        if !(bottom >= top) {
            return None;
        }
        let (ax, bx) = (near[0] + ray[0] * top, near[0] + ray[0] * bottom);
        let (az, bz) = (near[2] + ray[2] * top, near[2] + ray[2] * bottom);
        let (x_lo, x_hi) = (ax.min(bx), ax.max(bx));
        let (z_lo, z_hi) = (az.min(bz), az.max(bz));
        if x_hi < self.bounds[0] || x_lo > self.bounds[2] || z_hi < self.bounds[1] || z_lo > self.bounds[3] {
            return None;
        }
        let mut best: Option<(f32, usize)> = None;
        for (i, &tri) in self.tris.iter().enumerate() {
            if let Some(t) = Self::ray_tri_hit(near, ray, tri) {
                let is_better = match best {
                    None => true,
                    Some((bt, bi)) => match t.total_cmp(&bt) {
                        std::cmp::Ordering::Less => true,
                        std::cmp::Ordering::Equal => i < bi,
                        std::cmp::Ordering::Greater => false,
                    },
                };
                if is_better {
                    let p: [f32; 3] = std::array::from_fn(|k| near[k] + t * ray[k]);
                    if keep(p) {
                        best = Some((t, i));
                    }
                }
            }
        }
        best
    }

    fn ray_floor_hit_grid(&self, near: [f32; 3], ray: [f32; 3]) -> Option<(f32, usize)> {
        self.ray_floor_hit_grid_where(near, ray, |_| true)
    }

    /// loadperf (`D2R_RAY_FLOOR_GRID`) + (`D2R_FAST_RAY_FLOOR`): exact 2D-grid-accelerated
    /// floor raycast using `self.buckets` instead of scanning all `self.tris` (~32k triangles per window).
    fn ray_floor_hit_grid_where(&self, near: [f32; 3], ray: [f32; 3], mut keep: impl FnMut([f32; 3]) -> bool) -> Option<(f32, usize)> {
        if ray[1].abs() < 1e-12 {
            return self.ray_floor_hit_brute_where(near, ray, keep);
        }
        let [top_raw, bottom] = [(self.y_range[1] - near[1]) / ray[1], (self.y_range[0] - near[1]) / ray[1]];
        let top = top_raw.max(0.0);
        if !top.is_finite() || !bottom.is_finite() {
            return self.ray_floor_hit_brute_where(near, ray, keep);
        }
        if bottom < top {
            return None;
        }
        let mut t0 = top;
        let mut t1 = bottom;
        for (axis, min, max) in [(0, self.bounds[0], self.bounds[2]), (2, self.bounds[1], self.bounds[3])] {
            let a = near[axis] + ray[axis] * top;
            let b = near[axis] + ray[axis] * bottom;
            if a.max(b) < min || a.min(b) > max {
                return None;
            }
            let d = ray[axis];
            if d.abs() >= 1e-12 {
                let ta = (min - near[axis]) / d;
                let tb = (max - near[axis]) / d;
                t0 = t0.max(ta.min(tb));
                t1 = t1.min(ta.max(tb));
            }
        }
        if t1 < t0 {
            return None;
        }
        let eps = 1e-2_f32;
        let xa = near[0] + ray[0] * t0;
        let xb = near[0] + ray[0] * t1;
        let za = near[2] + ray[2] * t0;
        let zb = near[2] + ray[2] * t1;
        let cell_of = |v: f32, lo: f32, n: usize| (((v - lo) / self.cell).floor().max(0.0) as usize).min(n - 1);
        let cx0 = cell_of(xa.min(xb) - eps, self.bounds[0], self.nx);
        let cx1 = cell_of(xa.max(xb) + eps, self.bounds[0], self.nx);
        let cz0 = cell_of(za.min(zb) - eps, self.bounds[1], self.nz);
        let cz1 = cell_of(za.max(zb) + eps, self.bounds[1], self.nz);
        let mut best: Option<(f32, usize)> = None;
        let mut test_cell = |cx: usize, cz: usize| {
            for &idx in self.bucket(cz * self.nx + cx) {
                let i = idx as usize;
                if let Some(t) = Self::ray_tri_hit(near, ray, self.tris[i]) {
                    let is_better = match best {
                        None => true,
                        Some((bt, bi)) => match t.total_cmp(&bt) {
                            std::cmp::Ordering::Less => true,
                            std::cmp::Ordering::Equal => i < bi,
                            std::cmp::Ordering::Greater => false,
                        },
                    };
                    if is_better {
                        let p: [f32; 3] = std::array::from_fn(|k| near[k] + t * ray[k]);
                        if keep(p) {
                            best = Some((t, i));
                        }
                    }
                }
            }
        };
        let box_cells = (cx1 - cx0 + 1) * (cz1 - cz0 + 1);
        if box_cells <= 36 {
            for cz in cz0..=cz1 {
                for cx in cx0..=cx1 {
                    test_cell(cx, cz);
                }
            }
            return best;
        }
        // Oblique ray spanning > 36 cells: supercover 2D DDA over [t0, t1] with 1-cell border pad.
        let mut cx = cell_of(xa, self.bounds[0], self.nx) as isize;
        let mut cz = cell_of(za, self.bounds[1], self.nz) as isize;
        let end_x = cell_of(xb, self.bounds[0], self.nx) as isize;
        let end_z = cell_of(zb, self.bounds[1], self.nz) as isize;
        let step_x: isize = if ray[0] > 0.0 { 1 } else if ray[0] < 0.0 { -1 } else { 0 };
        let step_z: isize = if ray[2] > 0.0 { 1 } else if ray[2] < 0.0 { -1 } else { 0 };
        let mut t_max_x = if step_x > 0 {
            (self.bounds[0] + (cx + 1) as f32 * self.cell - near[0]) / ray[0]
        } else if step_x < 0 {
            (self.bounds[0] + cx as f32 * self.cell - near[0]) / ray[0]
        } else {
            f32::INFINITY
        };
        let mut t_max_z = if step_z > 0 {
            (self.bounds[1] + (cz + 1) as f32 * self.cell - near[2]) / ray[2]
        } else if step_z < 0 {
            (self.bounds[1] + cz as f32 * self.cell - near[2]) / ray[2]
        } else {
            f32::INFINITY
        };
        let t_delta_x = if step_x != 0 { (self.cell / ray[0]).abs() } else { f32::INFINITY };
        let t_delta_z = if step_z != 0 { (self.cell / ray[2]).abs() } else { f32::INFINITY };
        let max_steps = (cx1 - cx0 + 1) + (cz1 - cz0 + 1) + 4;
        for _ in 0..max_steps {
            // Visit cell + 1-cell pad along edges to preserve 1e-6 barycentric boundary tolerance.
            for dz in -1..=1_isize {
                let nz_i = cz + dz;
                if nz_i < cz0 as isize || nz_i > cz1 as isize {
                    continue;
                }
                for dx in -1..=1_isize {
                    let nx_i = cx + dx;
                    if nx_i < cx0 as isize || nx_i > cx1 as isize {
                        continue;
                    }
                    test_cell(nx_i as usize, nz_i as usize);
                }
            }
            if cx == end_x && cz == end_z {
                break;
            }
            if t_max_x < t_max_z {
                t_max_x += t_delta_x;
                cx += step_x;
            } else if t_max_z < t_max_x {
                t_max_z += t_delta_z;
                cz += step_z;
            } else {
                t_max_x += t_delta_x;
                t_max_z += t_delta_z;
                cx += step_x;
                cz += step_z;
            }
            if cx < cx0 as isize || cx > cx1 as isize || cz < cz0 as isize || cz > cz1 as isize {
                break;
            }
        }
        best
    }

    pub fn triangle(&self, index: usize) -> &[[f32; 3]; 3] {
        &self.tris[index]
    }

    pub fn triangle_count(&self) -> usize {
        self.tris.len()
    }
}

/// Floor over every window whose terrain is known (prepared), keyed by window.
#[derive(Default)]
pub struct FloorMap {
    pub fields: std::collections::BTreeMap<String, std::sync::Arc<HeightField>>,
}
impl FloorMap {
    /// Planar floor height at `(x, z)`: highest collision or visual terrain hit, falling back to
    /// [`Self::is_floor_model_field`] only where neither covers `(x, z)`.
    pub fn sample(&self, x: f32, z: f32) -> Option<f32> {
        let hit = |floor_model: bool| {
            self.fields
                .iter()
                .filter(|(k, _)| Self::is_floor_model_field(k) == floor_model)
                .filter_map(|(_, f)| f.sample(x, z))
                .reduce(f32::max)
        };
        hit(false).or_else(|| hit(true))
    }
    /// The height where the original unit ground ray through the logical point (x, z) meets the
    /// highest floor ([`HeightField::unit_ray_height`], [`crate::unit_ray`]).
    ///
    /// Resolved in 3-tier precedence (highest hit within the first matching tier wins):
    /// 1. Collision fields ([`Self::is_collision_field`]: `physics:` piece fields and the
    ///    Harrogath arrival platform fixture) — the original ray tests floor-category physics
    ///    bodies only.
    /// 2. Visual terrain fields (neither collision nor [`Self::is_floor_model_field`]), standing
    ///    in for terrain collision, which the host does not read (HOST APPROXIMATION).
    /// 3. Floor-model fallback fields ([`Self::is_floor_model_field`]: `floormodel:` static
    ///    meshes) filling gaps where neither collision nor visual terrain covers the ground.
    pub fn unit_ray_height(&self, x: f32, z: f32) -> Option<f32> {
        let hit = |pred: fn(&str) -> bool| {
            self.fields
                .iter()
                .filter(|(k, _)| pred(k))
                .filter_map(|(_, f)| f.unit_ray_height(x, z, crate::unit_ray::SHEAR))
                .reduce(f32::max)
        };
        hit(Self::is_collision_field)
            .or_else(|| hit(|k| !Self::is_collision_field(k) && !Self::is_floor_model_field(k)))
            .or_else(|| hit(Self::is_floor_model_field))
    }
    /// The unit-ray height of the collision fields and of the visual fields at (x, z) separately
    /// (visual terrain before `floormodel:` fallback), with the keys of every field that hit.
    pub fn split_heights(&self, x: f32, z: f32) -> (Option<f32>, Option<f32>, Vec<String>) {
        let mut keys = Vec::new();
        let (mut collision, mut visual_terrain, mut floor_model) = (None::<f32>, None::<f32>, None::<f32>);
        for (k, f) in &self.fields {
            let Some(h) = f.unit_ray_height(x, z, crate::unit_ray::SHEAR) else { continue };
            keys.push(format!("{k}={h:.3}"));
            let slot = if Self::is_collision_field(k) {
                &mut collision
            } else if Self::is_floor_model_field(k) {
                &mut floor_model
            } else {
                &mut visual_terrain
            };
            *slot = Some(slot.map_or(h, |v| v.max(h)));
        }
        (collision, visual_terrain.or(floor_model), keys)
    }
    /// Fields built from original floor collision (`floor_physics` piece fields and the Harrogath
    /// arrival platform's static floor fixture, `entry_floor`), not from drawn visual terrain or
    /// `floormodel:` floor meshes.
    pub fn is_collision_field(key: &str) -> bool {
        key.starts_with("physics:") || key == "harrogath-arrival-platform"
    }
    /// Fields built from walkable `floorModel: true` static meshes filling gaps where
    /// neither collision (`physics:`) nor visual terrain covers the ground (e.g. cottage floorboards).
    pub fn is_floor_model_field(key: &str) -> bool {
        key.starts_with("floormodel:")
    }
    /// Whether the map holds any primary (collision or visual terrain) floor field, excluding Tier-3 `floormodel:` gap fields.
    pub fn has_primary_floors(&self) -> bool {
        self.fields.keys().any(|k| !Self::is_floor_model_field(k))
    }
    /// A unit's floor height at its logical point: the unit ray where the process hosts it
    /// ([`crate::unit_ray::on`]), else the planar [`Self::sample`]. Draw at
    /// [`crate::unit_ray::feet`]`([x, z], height)`.
    pub fn unit_height(&self, x: f32, z: f32) -> Option<f32> {
        if crate::unit_ray::on() { self.unit_ray_height(x, z) } else { self.sample(x, z) }
    }
}

// ------------------------------------------------------- scripted input -----
/// One scripted segment: held keys and per-frame mouse counts for `frames`.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub frames: u32,
    pub input: FlyInput,
    pub label: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Script {
    pub name: String,
    pub fps: u32,
    pub start: FlyCamera,
    pub segments: Vec<Segment>,
}
fn keys_input(keys: &str, mouse: [f32; 2]) -> Result<FlyInput, String> {
    let mut i = FlyInput { mouse, ..Default::default() };
    for k in keys.split([',', '+', ' ']).filter(|s| !s.is_empty()) {
        match k.to_ascii_lowercase().as_str() {
            "w" => i.forward = true,
            "s" => i.back = true,
            "a" => i.left = true,
            "d" => i.right = true,
            "space" | "e" | "up" => i.up = true,
            "ctrl" | "q" | "down" => i.down = true,
            "shift" | "fast" => i.fast = true,
            "f" | "fly" => i.toggle_fly = true,
            o => return Err(format!("unknown scripted key {o}")),
        }
    }
    Ok(i)
}
impl Script {
    pub fn total_frames(&self) -> u64 {
        self.segments.iter().map(|s| s.frames as u64).sum()
    }
    /// Input of frame `n` (0-based); None after the end.
    pub fn input(&self, mut n: u64) -> Option<&FlyInput> {
        for s in &self.segments {
            if n < s.frames as u64 {
                return Some(&s.input);
            }
            n -= s.frames as u64;
        }
        None
    }
    /// JSON form: {"name","fps","start":{"eye":[..],"yaw_deg","pitch_deg"} | {"original_focus":[x,y,z]},
    /// "segments":[{"frames":N,"keys":"w+shift","mouse":[dx,dy],"label":".."}]}.
    pub fn from_json(v: &Value) -> Result<Self, String> {
        let f = |v: &Value| v.as_f64().map(|x| x as f32).ok_or_else(|| "number expected".to_string());
        let start = &v["start"];
        let start = if let Some(fo) = start.get("original_focus") {
            FlyCamera::original_pose([f(&fo[0])?, f(&fo[1])?, f(&fo[2])?])
        } else {
            FlyCamera { eye: [f(&start["eye"][0])?, f(&start["eye"][1])?, f(&start["eye"][2])?], yaw_deg: f(&start["yaw_deg"])?, pitch_deg: f(&start["pitch_deg"])? }
        };
        let mut segments = vec![];
        for s in v["segments"].as_array().ok_or("segments")? {
            let mouse = if s["mouse"].is_null() { [0., 0.] } else { [f(&s["mouse"][0])?, f(&s["mouse"][1])?] };
            let mut input = keys_input(s["keys"].as_str().unwrap_or(""), mouse)?;
            if !s["click"].is_null() {
                input.click = Some([f(&s["click"][0])?, f(&s["click"][1])?]);
            }
            segments.push(Segment {
                frames: s["frames"].as_u64().ok_or("frames")? as u32,
                input,
                label: s["label"].as_str().unwrap_or("").to_string(),
            });
        }
        Ok(Self { name: v["name"].as_str().unwrap_or("script").into(), fps: v["fps"].as_u64().unwrap_or(60) as u32, start, segments })
    }
    pub fn to_json(&self) -> Value {
        let keys = |i: &FlyInput| {
            let mut k = vec![];
            for (on, n) in [(i.forward, "w"), (i.back, "s"), (i.left, "a"), (i.right, "d"), (i.up, "space"), (i.down, "ctrl"), (i.fast, "shift")] {
                if on {
                    k.push(n);
                }
            }
            k.join("+")
        };
        json!({"name":self.name,"fps":self.fps,
            "start":{"eye":self.start.eye,"yaw_deg":self.start.yaw_deg,"pitch_deg":self.start.pitch_deg},
            "segments":self.segments.iter().map(|s| json!({"frames":s.frames,"keys":keys(&s.input),"mouse":s.input.mouse,"label":s.label})).collect::<Vec<_>>()})
    }
}
fn seg(frames: u32, keys: &str, mouse: [f32; 2], label: &str) -> Segment {
    Segment { frames, input: keys_input(keys, mouse).expect("built-in keys"), label: label.into() }
}
/// Built-in clamp proof: start above `eye` in the original mode-1 view
/// orientation (yaw -135, pitch -29.96), pitch down, dive at fast speed
/// straight into the terrain, skim the floor with strafes and turns while still
/// pushing down, pitch up through level while descending, and climb out.
/// Horizontal excursion after landing stays within ~150 units.
pub fn dive_script(eye: [f32; 3], params: &FlyParams) -> Script {
    let c = 1. / params.deg_per_count; // counts per degree
    let o = FlyCamera::original_pose([0.; 3]);
    Script {
        name: "dive".into(),
        fps: 60,
        start: FlyCamera { eye, ..o },
        segments: vec![
            seg(30, "", [0., 0.], "settle in the original mode-1 orientation"),
            seg(60, "", [0., (50. / 60.) * c], "pitch further down to -80 deg (mouse down)"),
            seg(240, "w+ctrl+shift", [0., 0.], "dive forward+down at fast speed into the terrain"),
            seg(120, "w+ctrl", [1.5 * c, 0.], "forward + down while turning right"),
            seg(60, "a+ctrl", [0., 0.], "strafe left pushing down"),
            seg(60, "d+ctrl+shift", [0., 0.], "fast strafe right pushing down"),
            seg(60, "s+ctrl", [-1. * c, 0.], "back pushing down, turning left"),
            seg(120, "ctrl", [0., -(80. / 120.) * c], "push down while pitching up to level"),
            seg(120, "w+ctrl", [0., 0.], "level flight pushing down"),
            seg(90, "space+shift", [0., 0.], "climb out"),
        ],
    }
}
/// Built-in streaming proof: `laps` loops of a rectangle at height `y`, pitched
/// slightly down, turning 90 deg at each corner with mouse counts (rounded
/// corners while moving). Path length >= `min_distance` is guaranteed by the
/// lap count chosen by the caller.
pub fn laps_script(rect: [f32; 4], y: f32, laps: u32, fast: bool, params: &FlyParams) -> Script {
    let c = 1. / params.deg_per_count;
    let speed = params.speed * if fast { params.fast_multiplier } else { 1. };
    let keys = if fast { "w+shift" } else { "w" };
    let legs = [rect[2] - rect[0], rect[3] - rect[1]];
    // A 90-degree turn over n frames at speed v sweeps a quarter circle of
    // radius v*(n/60)/(pi/2); straight legs lose that radius at both ends, so
    // n is capped to keep 2*radius within the shorter leg.
    let fit = (legs[0].min(legs[1]) * 0.5 * std::f32::consts::FRAC_PI_2 / speed * 60.).floor() as u32;
    let turn_frames = fit.clamp(4, 30);
    let per = 90. * c / turn_frames as f32;
    let radius = speed * (turn_frames as f32 / 60.) / std::f32::consts::FRAC_PI_2;
    let mut segments = vec![seg(30, "", [0., 0.], "settle")];
    for lap in 0..laps {
        for k in 0..4 {
            let len = (legs[k % 2] - 2. * radius).max(0.);
            segments.push(seg((len / speed * 60.).round() as u32, keys, [0., 0.], &format!("lap {lap} leg {k}")));
            segments.push(seg(turn_frames, keys, [-per, 0.], &format!("lap {lap} corner {k}")));
        }
    }
    // Level flight (pitch 0: W along the look direction keeps the height).
    // Start on the zmax edge at xmin+radius heading +x (yaw 90); each corner turns
    // +yaw (mouse left in the original basis, light1124) and heads -z, so the
    // rectangle is run xmax side, zmin edge, xmin side.
    Script { name: "laps".into(), fps: 60, start: FlyCamera { eye: [rect[0] + radius, y, rect[3]], yaw_deg: 90., pitch_deg: 0. }, segments }
}
/// Ground path length of a script replayed with no floor (clamp off); used to
/// size the streaming proof before running it.
pub fn script_distance(s: &Script, params: &FlyParams) -> f32 {
    let mut cam = s.start;
    let mut d = 0.;
    let dt = 1. / s.fps as f32;
    let mut n = 0;
    while let Some(i) = s.input(n) {
        let r = cam.step(i, dt, &FlyParams { margin: f32::NEG_INFINITY, ..*params }, &|_, _| Some(f32::NEG_INFINITY));
        d += r.moved;
        n += 1;
    }
    d
}

#[cfg(test)]
#[path = "map_viewer_tests.rs"]
mod tests;
