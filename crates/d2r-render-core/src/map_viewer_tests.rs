use super::*;

fn approx(a: f32, b: f32, e: f32) -> bool {
    (a - b).abs() <= e
}
/// Synthetic floor: a ridge y = 30*sin(x/40) + 0.2*z, inside [0,400]^2 only.
fn ridge(x: f32, z: f32) -> Option<f32> {
    ((0. ..=400.).contains(&x) && (0. ..=400.).contains(&z)).then(|| 30. * (x / 40.).sin() + 0.2 * z)
}

#[test]
fn arrow_pitch_up_footprint_ends_at_the_content_top() {
    // light1124 vol-fix5 pose: looking up, the footprint is bounded by the content band, not by
    // the view distance; looking down it is unchanged by the clip.
    let up = FlyCamera { eye: [1000., 20., 1000.], yaw_deg: 0., pitch_deg: 40. };
    let f = ground_footprint(&up, 45., FALLBACK_FLOOR_Y, 4000.);
    assert!(f[3] - f[1] < 600. && f[2] - f[0] < 600., "{f:?}");
    let down = FlyCamera { eye: [1000., 200., 1000.], yaw_deg: 0., pitch_deg: -40. };
    let g = ground_footprint(&down, 45., FALLBACK_FLOOR_Y, 4000.);
    assert!(g[3] > 1000. && g[3] - g[1] > 100., "{g:?}");
}

#[test]
fn map_viewer_original_projection_terms_are_retained() {
    let p = perspective(ORIGINAL_VFOV_DEG, DepthConvention::Forward);
    assert_eq!((p[0], p[5]), (ORIGINAL_P00, ORIGINAL_P11));
    // 2*atan(1/P11) reproduces the original FOV.
    assert!(approx((2. * (1. / ORIGINAL_P11).atan()).to_degrees(), ORIGINAL_VFOV_DEG, 1e-4));
    // Free-fly keeps the 16:9 ratio and near plane; depth maps near->0, far->1 (forward).
    let f = perspective(FREE_FLY_VFOV_DEG, DepthConvention::Forward);
    assert!(approx(f[0] / f[5], ORIGINAL_P00 / ORIGINAL_P11, 1e-6));
    let z = |d: f32, m: &M4| {
        let c = transform([0., 0., d, 1.], m);
        c[2] / c[3]
    };
    assert!(approx(z(ORIGINAL_NEAR, &f), 0., 1e-5) && approx(z(HOST_FORWARD_FAR, &f), 1., 1e-4));
    let r = perspective(FREE_FLY_VFOV_DEG, DepthConvention::ReversedInfinite);
    assert!(approx(z(ORIGINAL_NEAR, &r), 1., 1e-6) && z(1e7, &r) < 1e-5);
}

#[test]
fn map_viewer_perspective_with_aspect_scales_p00_and_matches_16_9() {
    let aspects = [
        4.0_f32 / 3.0,
        16.0_f32 / 10.0,
        16.0_f32 / 9.0,
        2560.0_f32 / 1369.0,
        3440.0_f32 / 1440.0,
    ];
    for vfov in [ORIGINAL_VFOV_DEG, FREE_FLY_VFOV_DEG] {
        for depth in [DepthConvention::Forward, DepthConvention::ReversedInfinite] {
            let orig = perspective(vfov, depth);
            assert_eq!(perspective_with_aspect(vfov, ORIGINAL_P11 / ORIGINAL_P00, depth), orig);
            for aspect in aspects {
                let p = perspective_with_aspect(vfov, aspect, depth);
                assert_eq!(p[5], orig[5]);
                assert_eq!(p[10], orig[10]);
                assert_eq!(p[11], orig[11]);
                assert_eq!(p[14], orig[14]);
                assert!(approx(p[0] * aspect, p[5], 1e-4 * p[5].abs()), "vfov={vfov} aspect={aspect} p00={} p11={}", p[0], p[5]);
            }
        }
    }
}

#[test]
fn map_viewer_ground_footprint_with_aspect_scales_horizontally() {
    let cam = FlyCamera { eye: [0., 100., 0.], yaw_deg: 0., pitch_deg: -45. };
    let default_fp = ground_footprint(&cam, FREE_FLY_VFOV_DEG, FALLBACK_FLOOR_Y, 1000.);
    let aspect_16_9 = ORIGINAL_P11 / ORIGINAL_P00;
    assert_eq!(ground_footprint_with_aspect(&cam, FREE_FLY_VFOV_DEG, aspect_16_9, FALLBACK_FLOOR_Y, 1000.), default_fp);
    let width_of = |aspect: f32| {
        let fp = ground_footprint_with_aspect(&cam, FREE_FLY_VFOV_DEG, aspect, FALLBACK_FLOOR_Y, 1000.);
        fp[2] - fp[0]
    };
    let w_4_3 = width_of(1280.0 / 960.0);
    let w_16_10 = width_of(2560.0 / 1600.0);
    let w_16_9 = width_of(1920.0 / 1080.0);
    let w_max = width_of(2560.0 / 1369.0);
    let w_19_9 = width_of(3040.0 / 1440.0);
    let w_21_9 = width_of(3440.0 / 1440.0);
    assert!(w_4_3 < w_16_10, "4:3 ({w_4_3}) < 16:10 ({w_16_10})");
    assert!(w_16_10 < w_16_9, "16:10 ({w_16_10}) < 16:9 ({w_16_9})");
    assert!(w_16_9 < w_max, "16:9 ({w_16_9}) < 2560x1369 ({w_max})");
    assert!(w_max < w_19_9, "2560x1369 ({w_max}) < 19:9 ({w_19_9})");
    assert!(w_19_9 < w_21_9, "19:9 ({w_19_9}) < 21:9 ({w_21_9})");
}

#[test]
fn map_viewer_original_pose_matches_mode1_framing() {
    let focus = [2450., 0., 300.];
    let c = FlyCamera::original_pose(focus);
    let d = sub(c.eye, focus);
    assert!(approx(dot(d, d).sqrt(), ORIGINAL_MODE1_DISTANCE, 0.01));
    // Eye direction (0.612655, 0.499308, 0.612655) (research 901).
    let e = norm(d);
    assert!(approx(e[0], 0.612_655, 1e-5) && approx(e[1], 0.499_308, 1e-5) && approx(e[2], 0.612_655, 1e-5));
    // The view maps the focus to the screen centre in front of the camera.
    let v = c.view();
    let q = transform([focus[0], focus[1], focus[2], 1.], &v);
    let y = if crate::camera::enabled() { 0.7071 } else { 0. }; // Fixed rotation, the focus sits 0.7071 above the centre
    assert!(approx(q[0], 0., 1e-2) && approx(q[1], y, 1e-2) && approx(q[2], ORIGINAL_MODE1_DISTANCE, 0.05));
}

#[test]
fn map_viewer_view_basis_is_original_with_right_on_screen_right() {
    let c = FlyCamera { eye: [10., 20., 30.], yaw_deg: 37., pitch_deg: -21. };
    let v = c.view();
    let r = c.right();
    let p = transform([c.eye[0] + r[0], c.eye[1] + r[1], c.eye[2] + r[2], 1.], &v);
    assert!(p[0] > 0.99 && approx(p[1], 0., 1e-4) && approx(p[2], 0., 1e-4));
    let up = transform([c.eye[0], c.eye[1] + 1., c.eye[2], 1.], &v);
    assert!(up[1] > 0.9, "world up projects to screen up when pitched -21 deg");
    let fw = c.forward();
    let f = transform([c.eye[0] + fw[0], c.eye[1] + fw[1], c.eye[2] + fw[2], 1.], &v);
    assert!(approx(f[2], 1., 1e-5));
}

#[test]
fn map_viewer_wasd_moves_relative_to_look_direction() {
    let params = FlyParams::default();
    let none = |_: f32, _: f32| None;
    let dt = 1. / 60.;
    let mut c = FlyCamera { eye: [0., 500., 0.], yaw_deg: 90., pitch_deg: 0. };
    c.step(&FlyInput { forward: true, ..Default::default() }, dt, &params, &none);
    assert!(approx(c.eye[0], params.speed * dt, 1e-4) && approx(c.eye[2], 0., 1e-4), "W along +x when yaw 90");
    let mut c = FlyCamera { eye: [0., 500., 0.], yaw_deg: 0., pitch_deg: -30. };
    c.step(&FlyInput { forward: true, ..Default::default() }, dt, &params, &none);
    assert!(c.eye[1] < 500. && c.eye[2] > 0., "W follows the pitched look direction");
    let mut c = FlyCamera { eye: [0., 500., 0.], yaw_deg: 0., pitch_deg: 0. };
    c.step(&FlyInput { right: true, fast: true, ..Default::default() }, dt, &params, &none);
    assert!(approx(c.eye[0], -params.speed * params.fast_multiplier * dt, 1e-3), "D strafes screen right (-x at yaw 0 in the original basis), Shift multiplies");
    let mut c = FlyCamera { eye: [0., 500., 0.], yaw_deg: 0., pitch_deg: 0. };
    c.step(&FlyInput { up: true, ..Default::default() }, dt, &params, &none);
    assert!(approx(c.eye[1], 500. + params.speed * dt, 1e-3));
    c.step(&FlyInput { down: true, ..Default::default() }, dt, &params, &none);
    assert!(approx(c.eye[1], 500., 1e-3));
    // Diagonal input is normalized; dt is clamped to the original 0.04 s.
    let mut c = FlyCamera { eye: [0., 500., 0.], yaw_deg: 0., pitch_deg: 0. };
    let r = c.step(&FlyInput { forward: true, right: true, ..Default::default() }, 1.0, &params, &none);
    assert!(approx(r.moved, params.speed * ORIGINAL_DT_CLAMP_S, 1e-3));
}

#[test]
fn map_viewer_mouse_look_is_relative_and_pitch_limited() {
    let params = FlyParams::default();
    let none = |_: f32, _: f32| None;
    let mut c = FlyCamera { eye: [0., 500., 0.], yaw_deg: 0., pitch_deg: 0. };
    c.step(&FlyInput { mouse: [100., 0.], ..Default::default() }, 0., &params, &none);
    assert!(approx(c.yaw_deg, -100. * params.deg_per_count, 1e-4), "mouse right turns toward screen right");
    c.step(&FlyInput { mouse: [0., -50.], ..Default::default() }, 0., &params, &none);
    assert!(approx(c.pitch_deg, 50. * params.deg_per_count, 1e-4), "mouse up looks up");
    c.step(&FlyInput { mouse: [0., -1e6], ..Default::default() }, 0., &params, &none);
    assert_eq!(c.pitch_deg, PITCH_LIMIT_DEG);
    c.step(&FlyInput { mouse: [3000. / params.deg_per_count, 0.], ..Default::default() }, 0., &params, &none);
    assert!((-180. ..180.).contains(&c.yaw_deg));
}

#[test]
fn map_viewer_min_height_clamp_holds_on_every_frame_of_the_dive() {
    let params = FlyParams::default();
    params.check().unwrap();
    let s = dive_script([200., 300., 200.], &params);
    let mut c = s.start;
    let floor = |x: f32, z: f32| ridge(x, z);
    let (mut n, mut clamped) = (0u64, 0u64);
    while let Some(i) = s.input(n) {
        let r = c.step(i, 1. / 60., &params, &floor);
        // Every frame: eye >= max floor over the probe disc + margin, and >= the floor at the eye.
        assert!(r.eye[1] >= r.floor + params.margin - 1e-3, "frame {n}: {r:?}");
        let here = ridge(r.eye[0], r.eye[2]).unwrap_or(FALLBACK_FLOOR_Y);
        assert!(r.eye[1] - here >= params.margin - 1e-3, "frame {n}");
        clamped += r.clamped as u64;
        n += 1;
    }
    assert!(clamped > 100, "the dive must actually drive into the floor ({clamped} clamped frames)");
}

#[test]
fn map_viewer_margin_must_exceed_original_near_plane() {
    assert!(FlyParams { margin: ORIGINAL_NEAR, ..Default::default() }.check().is_err());
    assert!(FlyParams::default().check().is_ok());
    assert!(MIN_HEIGHT_MARGIN > ORIGINAL_NEAR);
}

#[test]
fn map_viewer_unknown_terrain_falls_back_to_ground_plane() {
    let params = FlyParams::default();
    let mut c = FlyCamera { eye: [-100., 5., -100.], yaw_deg: 0., pitch_deg: 0. };
    let r = c.step(&FlyInput::default(), 1. / 60., &params, &|x, z| ridge(x, z));
    assert!(!r.floor_known && r.clamped && approx(r.eye[1], FALLBACK_FLOOR_Y + params.margin, 1e-5));
}

#[test]
fn map_viewer_height_field_samples_raw28_triangles() {
    // Two triangles covering [0,10]^2: plane y = x + 2z, as raw28 (xyzw + 12 pad bytes).
    let pts = [[0f32, 0., 0.], [10., 10., 0.], [10., 30., 10.], [0., 20., 10.]];
    let mut vb = vec![];
    for p in pts {
        for v in [p[0], p[1], p[2], 1.] {
            vb.extend_from_slice(&v.to_le_bytes());
        }
        vb.extend_from_slice(&[0u8; 12]);
    }
    let mut ib = vec![];
    for i in [0u32, 1, 2, 0, 2, 3] {
        ib.extend_from_slice(&i.to_le_bytes());
    }
    let h = HeightField::from_raw28(&vb, &ib).unwrap();
    assert_eq!(h.triangle_count(), 2);
    for (x, z) in [(1., 1.), (9., 2.), (5., 5.), (2., 8.), (0., 10.)] {
        assert!(approx(h.sample(x, z).unwrap(), x + 2. * z, 1e-3), "({x},{z})");
    }
    assert!(h.sample(11., 5.).is_none());
    assert_eq!(h.y_range, [0., 30.]);
    let mut m = FloorMap::default();
    m.fields.insert("a".into(), std::sync::Arc::new(h));
    assert!(approx(m.sample(5., 5.).unwrap(), 15., 1e-3));
}

#[test]
fn map_viewer_footprint_and_demand_follow_the_camera() {
    let tiles: Vec<([f32; 4], usize)> = (0..4).map(|i| ([i as f32 * 160., 0., i as f32 * 160. + 160., 160.], i)).collect();
    // Looking straight down from 40 units: tiny footprint around the eye.
    let c = FlyCamera { eye: [80., 40., 80.], yaw_deg: 90., pitch_deg: -89. };
    let fp = ground_footprint(&c, FREE_FLY_VFOV_DEG, 0., VIEW_DISTANCE);
    assert!(fp[0] < 80. && fp[2] > 80. && fp[2] - fp[0] < 120.);
    let none = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    let d = classify(&tiles, fp, none, [60., 0.], 3., 30.);
    assert_eq!(d[0], (0, Class::Visible, 0));
    assert!(d.iter().any(|x| x.0 == 1 && x.1 == Class::Lookahead && x.2 < 50_000), "{d:?}");
    // Look-direction lookahead: hovering (no velocity), windows a turn can reveal are demanded.
    let d = classify(&tiles, fp, look_box(&c, 200.), [0., 0.], 3., 0.);
    assert!(d.iter().any(|x| x.0 == 1 && x.1 == Class::Lookahead && x.2 >= 50_000), "{d:?}");
    assert!(!d.iter().any(|x| x.0 == 3), "window beyond the view disc is not demanded: {d:?}");
    let vf = view_focus(&FlyCamera { eye: [0., 100., 0.], yaw_deg: 0., pitch_deg: -45. }, 0., 1000.);
    assert!(approx(vf[2], 100., 1e-3) && vf[1] == 0.);
    // Looking at the horizon: footprint reaches the view distance ahead (+x).
    let c = FlyCamera { eye: [80., 40., 80.], yaw_deg: 90., pitch_deg: 0. };
    let fp = ground_footprint(&c, FREE_FLY_VFOV_DEG, 0., VIEW_DISTANCE);
    assert!(fp[2] > 80. + VIEW_DISTANCE * 0.8 && fp[0] >= 80. - FOOTPRINT_MARGIN - 1., "{fp:?}");
    assert!(uncovered_area(&tiles.iter().map(|t| t.0).collect::<Vec<_>>(), [0., 0., 640., 160.]) == 0.);
    assert!(uncovered_area(&[[0., 0., 160., 160.]], [0., 0., 320., 160.]) > 0.);
}

#[test]
fn map_viewer_scripts_round_trip_and_cover_two_thousand_units() {
    let params = FlyParams::default();
    for fast in [false, true] {
    let s = laps_script([2320., 240., 2800., 400.], 60., 2, fast, &params);
    let back = Script::from_json(&s.to_json()).unwrap();
    assert_eq!(back.segments, s.segments);
    assert_eq!(back.start, s.start);
    let d = script_distance(&s, &params);
    assert!(d >= 2000., "two fast laps fly {d} units");
    // The loop closes near its start (turns by raw mouse counts).
    let mut c = s.start;
    let mut n = 0;
    while let Some(i) = s.input(n) {
        c.step(i, 1. / 60., &FlyParams { margin: f32::NEG_INFINITY, ..params }, &|_, _| Some(f32::NEG_INFINITY));
        n += 1;
    }
    assert!(approx(c.eye[0], s.start.eye[0], 25.) && approx(c.eye[2], s.start.eye[2], 25.), "end {:?} start {:?}", c.eye, s.start.eye);
    // light1124: the laps stay inside the rectangle (corners turn toward -z first).
    let (mut c, mut n, rect) = (s.start, 0, [2320f32, 240., 2800., 400.]);
    while let Some(i) = s.input(n) {
        c.step(i, 1. / 60., &FlyParams { margin: f32::NEG_INFINITY, ..params }, &|_, _| Some(f32::NEG_INFINITY));
        assert!(c.eye[0] > rect[0] - 25. && c.eye[0] < rect[2] + 25. && c.eye[2] > rect[1] - 25. && c.eye[2] < rect[3] + 25., "frame {n} eye {:?} leaves the lap rectangle", c.eye);
        n += 1;
    }
    }
    assert!(Script::from_json(&json!({"start":{"original_focus":[0,0,0]},"segments":[{"frames":1,"keys":"w+bogus"}]})).is_err());
}

#[test]
fn map_viewer_frustum_culls_windows_behind_and_beside() {
    let c = FlyCamera { eye: [80., 40., 80.], yaw_deg: 90., pitch_deg: 0. }; // looking +x
    let (v, p) = (c.view(), perspective(FREE_FLY_VFOV_DEG, DepthConvention::Forward));
    assert!(window_in_frustum(&[0., 0., 160., 160.], &v, &p), "window containing the eye");
    assert!(window_in_frustum(&[160., 0., 320., 160.], &v, &p), "window ahead");
    assert!(!window_in_frustum(&[-320., 0., -160., 160.], &v, &p), "window behind");
    assert!(!window_in_frustum(&[160., 2000., 320., 2160.], &v, &p), "window far to the side");
}

/// light1124: the mode-1 pose view equals the original gameplay view rotation
/// (map_terrain GAMEPLAY_NATIVE_ROTATION, z column negated, det -1); the
/// mode-1 offset direction differs from the rotation's forward by < 5e-4.
#[cfg(feature = "map-traversal")]
#[test]
fn map_viewer_original_pose_uses_the_original_view_basis() {
    let c = FlyCamera::original_pose([100., 0., 200.]);
    let v = c.view();
    let r = crate::camera::GAMEPLAY_NATIVE_ROTATION;
    for row in 0..3 {
        for col in 0..3 {
            let want = r[row * 3 + col] * if col == 2 { -1. } else { 1. };
            assert!(approx(v[row * 4 + col], want, 1e-3), "view[{row}][{col}] {} vs original {want}", v[row * 4 + col]);
        }
    }
    let det = v[0] * (v[5] * v[10] - v[6] * v[9]) - v[1] * (v[4] * v[10] - v[6] * v[8]) + v[2] * (v[4] * v[9] - v[5] * v[8]);
    assert!(approx(det, -1., 1e-4), "original basis determinant {det}");
}

/// orbfly B5: a 6x6 plan of 160 HD windows, all in the footprint (fly view above the
/// horizon in --play). Visible windows are ranked by ground distance from the eye, nearest first,
/// not by window id.
fn plan6() -> Vec<([f32; 4], usize)> {
    (0..36).map(|i| { let (x, z) = ((i % 6) as f32 * 160., (i / 6) as f32 * 160.); ([x, z, x + 160., z + 160.], i) }).collect()
}
#[test]
fn orbfly_visible_rank_is_ground_distance_from_the_eye() {
    let tiles = plan6();
    let none = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    let mut c = classify(&tiles, [-1., -1., 961., 961.], none, [0., 0.], 3., 0.);
    assert!(c.iter().all(|x| x.1 == Class::Visible && x.2 == 0), "before: every Visible rank 0, id order");
    let eye = [900., 900.]; // inside window 35 (the highest id)
    rank_visible_by_distance(&mut c, |i| tiles[i].0, eye);
    assert_eq!(c[0], (35, Class::Visible, 0), "the window under the eye first");
    assert!(c.windows(2).all(|w| w[0].2 <= w[1].2), "nearest first: {c:?}");
    assert_eq!(c.last().unwrap().0, 0, "the farthest window (id 0) last");
    assert_eq!(c.iter().find(|x| x.0 == 34).unwrap().2, 100, "window 34 ends at x 800, the eye is at x 900");
}
#[test]
fn orbfly_visible_rank_keeps_class_order() {
    let tiles = plan6();
    let mut c = vec![(0, Class::Lookahead, 10), (35, Class::Visible, 0), (1, Class::Visible, 0), (2, Class::Ring, 100_000)];
    rank_visible_by_distance(&mut c, |i| tiles[i].0, [0., 0.]);
    assert_eq!(c.iter().map(|x| x.1).collect::<Vec<_>>(), vec![Class::Visible, Class::Visible, Class::Lookahead, Class::Ring]);
    assert_eq!((c[0].0, c[1].0), (1, 35), "nearer Visible first");
    assert_eq!(c[2], (0, Class::Lookahead, 10), "non-Visible ranks unchanged");
}
#[test]
fn orbfly_room_victim_policy() {
    let vis = |r: u64| Some((Class::Visible, r));
    // Former rule kept: an unwanted window goes first, then ring, then the disc.
    let b = vec![("far", vis(900), 5), ("ring", Some((Class::Ring, 100_100)), 5), ("gone", None, 1)];
    assert_eq!(room_victim(b.iter().map(|x| (x.0, x.1, x.2)), (Class::Visible, 0)), Some("gone"));
    let b = vec![("far", vis(900), 5), ("ring", Some((Class::Ring, 100_100)), 5)];
    assert_eq!(room_victim(b.iter().map(|x| (x.0, x.1, x.2)), (Class::Visible, 0)), Some("ring"));
    // New: a near Visible request takes the farthest Visible slot.
    let b = vec![("v400", vis(400), 5), ("v900", vis(900), 5), ("v700", vis(700), 5)];
    assert_eq!(room_victim(b.iter().map(|x| (x.0, x.1, x.2)), (Class::Visible, 0)), Some("v900"));
    // Hysteresis: no trade within VISIBLE_YIELD_HD.
    assert_eq!(room_victim(b.iter().map(|x| (x.0, x.1, x.2)), (Class::Visible, 900 - VISIBLE_YIELD_HD)), None);
    assert_eq!(room_victim(b.iter().map(|x| (x.0, x.1, x.2)), (Class::Visible, 899 - VISIBLE_YIELD_HD)), Some("v900"));
    // Velocity lookahead is never a victim; a Lookahead request never evicts a Visible window.
    let b = vec![("look", Some((Class::Lookahead, 10)), 0), ("v900", vis(900), 5)];
    assert_eq!(room_victim(b.iter().map(|x| (x.0, x.1, x.2)), (Class::Visible, 0)), Some("v900"));
    assert_eq!(room_victim(b.iter().map(|x| (x.0, x.1, x.2)), (Class::Lookahead, 5)), None);
}
/// arrow B (root 22:37): off-screen footprint corners (Visible, failing the draw test) rank below
/// velocity lookahead and above the all-yaw disc in the demand/upload order and the room eviction.
#[test]
fn arrow_offscreen_visible_ranks_below_velocity_lookahead() {
    let tiles = plan6();
    // Window 0 (x 0-160) on screen, window 5 (x 800-960) an off-screen corner; 1 velocity lookahead,
    // 2 the disc, 3 ring.
    let mut c = vec![(5, Class::Visible, 0), (0, Class::Visible, 0), (1, Class::Lookahead, 1_200), (2, Class::Lookahead, 50_300), (3, Class::Ring, 100_000)];
    rank_visible_draw_first(&mut c, |i| tiles[i].0, [0., 0.], &|b| b[0] < 400.);
    assert_eq!(c.iter().map(|x| x.0).collect::<Vec<_>>(), vec![0, 1, 5, 2, 3], "on screen, velocity, corner, disc, ring: {c:?}");
    assert_eq!(c[2], (5, Class::Visible, offscreen_rank(800)), "the corner keeps class Visible (coverage metrics)");
    assert_eq!([0, 1, 2, 3, 4], [demand_tier(Class::Visible, 0), demand_tier(Class::Lookahead, 1_200), demand_tier(Class::Visible, offscreen_rank(800)), demand_tier(Class::Lookahead, 50_300), demand_tier(Class::Ring, 100_000)]);
    // Room: a velocity lookahead request takes a corner's slot (cold p2: 96-64 waited for one);
    // an on-screen Visible request takes the corner before a farther on-screen window.
    let corner = Some((Class::Visible, offscreen_rank(300)));
    let b = vec![("corner", corner, 9), ("look", Some((Class::Lookahead, 10)), 0), ("v900", Some((Class::Visible, 900)), 5)];
    assert_eq!(room_victim(b.iter().map(|x| (x.0, x.1, x.2)), (Class::Lookahead, 5)), Some("corner"));
    assert_eq!(room_victim(b.iter().map(|x| (x.0, x.1, x.2)), (Class::Visible, 0)), Some("corner"));
    // A corner request never evicts velocity lookahead or an on-screen window; the disc it may.
    let b = vec![("look", Some((Class::Lookahead, 10)), 0), ("v100", Some((Class::Visible, 100)), 5)];
    assert_eq!(room_victim(b.iter().map(|x| (x.0, x.1, x.2)), (Class::Visible, offscreen_rank(0))), None);
    let b = vec![("disc", Some((Class::Lookahead, 50_100)), 0)];
    assert_eq!(room_victim(b.iter().map(|x| (x.0, x.1, x.2)), (Class::Visible, offscreen_rank(0))), Some("disc"));
}
/// The bind loop under a cap of 17 (5080 VRAM guard) with the whole 6x6 plan Visible: starting from
/// the former id-order residency (ids 0..16 bound, the eye over id 35), the room eviction by
/// distance converges to the 17 nearest windows and then stops trading.
#[test]
fn orbfly_cap_binds_the_nearest_visible_windows() {
    let tiles = plan6();
    let none = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    let mut c = classify(&tiles, [-1., -1., 961., 961.], none, [0., 0.], 3., 0.);
    rank_visible_by_distance(&mut c, |i| tiles[i].0, [900., 900.]);
    let cap = 17;
    let mut bound: std::collections::BTreeSet<usize> = (0..cap).collect();
    let class_of: std::collections::BTreeMap<usize, (Class, u64)> = c.iter().map(|x| (x.0, (x.1, x.2))).collect();
    let names: Vec<String> = (0..36).map(|i| i.to_string()).collect();
    let mut trades = 0;
    for _frame in 0..3 {
        let before = trades;
        for x in &c {
            if bound.contains(&x.0) {
                continue;
            }
            if bound.len() >= cap {
                let it = bound.iter().map(|b| (names[*b].as_str(), class_of.get(b).copied(), 0u64));
                let Some(v) = room_victim(it, (x.1, x.2)) else { continue };
                bound.remove(&v.parse::<usize>().unwrap());
                trades += 1;
            }
            bound.insert(x.0);
        }
        if _frame > 0 {
            assert_eq!(trades, before, "no trades after convergence");
        }
    }
    let worst_bound = bound.iter().map(|b| class_of[b].1).max().unwrap();
    let best_unbound = c.iter().filter(|x| !bound.contains(&x.0)).map(|x| x.2).min().unwrap();
    assert!(worst_bound <= best_unbound + VISIBLE_YIELD_HD, "bound {worst_bound} vs unbound {best_unbound}");
    assert!(bound.contains(&35) && bound.contains(&34) && bound.contains(&29), "the windows at the eye are bound: {bound:?}");
}

/// loadperf Report 71A: `HeightField::ray_floor_hit_grid` must match brute-force
/// `ray_floor_hit_brute` across steep isometric rays, oblique DDA rays (>36 cells),
/// cell-boundary/edge hits, vertical-wall exclusions, exact-t ties, and misses.
#[test]
fn ray_floor_grid_matches_brute_force() {
    // Build a 40x40 undulating terrain mesh (3,200 triangles) + elevated bridge + vertical walls.
    let mut tris = Vec::new();
    let grid = 20usize;
    let step = 2.5f32; // spans 50 x 50 world units -> 13 x 13 cells (cell = 4.0)
    let h = |ix: usize, iz: usize| -> f32 {
        ((ix as f32 * 0.4).sin() * 1.8 + (iz as f32 * 0.35).cos() * 1.4) + if ix > 8 && ix < 14 && iz > 8 && iz < 14 { 3.2 } else { 0.0 }
    };
    for iz in 0..grid {
        for ix in 0..grid {
            let x0 = ix as f32 * step;
            let z0 = iz as f32 * step;
            let x1 = x0 + step;
            let z1 = z0 + step;
            let p00 = [x0, h(ix, iz), z0];
            let p10 = [x1, h(ix + 1, iz), z0];
            let p01 = [x0, h(ix, iz + 1), z1];
            let p11 = [x1, h(ix + 1, iz + 1), z1];
            tris.push([p00, p10, p11]);
            tris.push([p00, p11, p01]);
        }
    }
    // Add duplicate coincident triangles to test exact-t index tie-breaking.
    let tie_tri = [[12.0, 2.5, 12.0], [16.0, 2.5, 12.0], [12.0, 2.5, 16.0]];
    tris.push(tie_tri);
    tris.push(tie_tri);
    // Add a vertical wall triangle (must be excluded by both paths).
    tris.push([[20.0, 0.0, 20.0], [20.0, 10.0, 20.0], [24.0, 0.0, 20.0]]);

    let hf = HeightField::from_triangles(tris).unwrap();

    let mut hits = 0usize;
    let mut misses = 0usize;
    let mut tested = 0usize;
    // 1. Steep isometric rays, cell-boundary rays, tie-region rays, misses
    for ix in 0..16 {
        for iz in 0..16 {
            let near = [-5.0 + ix as f32 * 4.0, 28.0, -5.0 + iz as f32 * 4.0];
            let ray = [0.22, -0.92, 0.25];
            let brute = hf.ray_floor_hit_brute(near, ray);
            let grid_res = hf.ray_floor_hit_grid(near, ray);
            assert_eq!(grid_res, brute, "isometric ray mismatch at near={near:?} ray={ray:?}");
            tested += 1;
            if brute.is_some() { hits += 1; } else { misses += 1; }
        }
    }
    // 2. Shallow oblique rays spanning >36 cells (exercises 2D DDA path in all 4 diagonal quadrants)
    let oblique_rays = [
        ([0.5, 8.0, 0.5], [1.0, -0.14, 0.95]),
        ([49.5, 8.0, 49.5], [-1.0, -0.14, -0.95]),
        ([0.5, 8.0, 49.5], [0.95, -0.14, -1.0]),
        ([49.5, 8.0, 0.5], [-0.95, -0.14, 1.0]),
        ([-2.0, 6.0, 12.0], [1.0, -0.10, 0.02]),
        ([12.0, 6.0, -2.0], [0.02, -0.10, 1.0]),
        ([13.0, 10.0, 13.0], [0.0, -1.0, 0.0]), // exact tie on tie_tri
        ([100.0, 10.0, 100.0], [0.0, -1.0, 0.0]), // clean miss
        ([10.0, 10.0, 10.0], [0.2, 0.5, 0.2]), // upward ray miss
        ([10.0, 2.0, 10.0], [1.0, 0.0, 0.0]), // horizontal ray fallback
    ];
    for &(near, ray) in &oblique_rays {
        let brute = hf.ray_floor_hit_brute(near, ray);
        let grid_res = hf.ray_floor_hit_grid(near, ray);
        assert_eq!(grid_res, brute, "oblique/edge ray mismatch at near={near:?} ray={ray:?}");
        tested += 1;
        if brute.is_some() { hits += 1; } else { misses += 1; }
    }
    assert!(tested >= 260 && hits > 150 && misses > 10, "coverage: tested={tested} hits={hits} misses={misses}");
}

/// Bucket-accelerated `HeightField::ray_floor_hit` must match a full linear scan
/// bit-for-bit across multi-elevation triangles, misses, vertical walls, and cell-boundary grazes.
#[test]
fn ray_floor_hit_bucketed_matches_linear_exact() {
    let mut tris = Vec::new();
    // 10x10 multi-elevation grid (200 floor tris) + an overlapping elevated bridge + vertical walls.
    for z in 0..10 {
        for x in 0..10 {
            let (x0, x1) = (x as f32 * 4.0, (x + 1) as f32 * 4.0);
            let (z0, z1) = (z as f32 * 4.0, (z + 1) as f32 * 4.0);
            let y00 = ((x + z) % 3) as f32 * 0.5;
            let y10 = ((x + 1 + z) % 3) as f32 * 0.5;
            let y01 = ((x + z + 1) % 3) as f32 * 0.5;
            let y11 = ((x + z + 2) % 3) as f32 * 0.5;
            tris.push([[x0, y00, z0], [x1, y10, z0], [x1, y11, z1]]);
            tris.push([[x0, y00, z0], [x1, y11, z1], [x0, y01, z1]]);
        }
    }
    // Elevated bridge over cells (3..6, 3..6) at y = 5.0
    tris.push([[12.0, 5.0, 12.0], [24.0, 5.0, 12.0], [24.0, 5.0, 24.0]]);
    tris.push([[12.0, 5.0, 12.0], [24.0, 5.0, 24.0], [12.0, 5.0, 24.0]]);
    // Vertical wall (must be skipped by both)
    tris.push([[16.0, 0.0, 16.0], [16.0, 10.0, 16.0], [20.0, 0.0, 16.0]]);

    let hf = HeightField::from_triangles(tris.clone()).unwrap();
    let linear = |near: [f32; 3], ray: [f32; 3]| -> Option<(f32, usize)> {
        tris.iter().enumerate().filter_map(|(i, &[a, b, c])| {
            let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let cr = [ab[1]*ac[2] - ab[2]*ac[1], ab[2]*ac[0] - ab[0]*ac[2], ab[0]*ac[1] - ab[1]*ac[0]];
            if cr[1].abs() < 1e-9 { return None; }
            let p = [ray[1]*ac[2] - ray[2]*ac[1], ray[2]*ac[0] - ray[0]*ac[2], ray[0]*ac[1] - ray[1]*ac[0]];
            let det = ab[0]*p[0] + ab[1]*p[1] + ab[2]*p[2];
            if det.abs() < 1e-9 { return None; }
            let s = [near[0] - a[0], near[1] - a[1], near[2] - a[2]];
            let u = (s[0]*p[0] + s[1]*p[1] + s[2]*p[2]) / det;
            let q = [s[1]*ab[2] - s[2]*ab[1], s[2]*ab[0] - s[0]*ab[2], s[0]*ab[1] - s[1]*ab[0]];
            let v = (ray[0]*q[0] + ray[1]*q[1] + ray[2]*q[2]) / det;
            let t = (ac[0]*q[0] + ac[1]*q[1] + ac[2]*q[2]) / det;
            (u >= -1e-6 && v >= -1e-6 && u + v <= 1.0 + 1e-6 && t >= 0.0).then_some((t, i))
        }).min_by(|a, b| a.0.total_cmp(&b.0))
    };

    let mut hits = 0usize;
    let mut misses = 0usize;
    for iz in -2..12 {
        for ix in -2..12 {
            let near = [ix as f32 * 4.0 + 1.37 - 12.0, 25.0, iz as f32 * 4.0 + 2.11 - 12.0];
            let ray = [0.48, -1.0, 0.48];
            let got = hf.ray_floor_hit(near, ray);
            let want = linear(near, ray);
            assert_eq!(got, want, "mismatch at near={near:?}");
            if got.is_some() { hits += 1; } else { misses += 1; }
        }
    }
    assert!(hits > 80 && misses > 20, "test must cover both hits ({hits}) and misses ({misses})");
}

#[test]
#[ignore = "installed data only, isolated process for global plan dimensions"]
fn installed_den150_floor_layers() {
    use d2r_map::generation::{
        collision::{CollisionReader, CollisionTables, piece_collision},
        floors::{FloorReader, piece_floors},
        ground::{GroundShared, planar_floor_physics},
        seed_pairing::UserSeed,
        seed_world::{PlanOptions, SeedGenerator},
        window_packets::{PRESET_ANCHOR, RingOutputs},
        window_producer::{self as wp, EngineConfig, PieceProvider, ProducerInputs, WindowEngine},
        world::{self, WorldConfig},
    };
    use std::sync::Arc;
    struct NoCompute;
    impl wp::TerrainCompute for NoCompute {
        fn compute(&self, _: &[u8]) -> wp::Result<RingOutputs> {
            panic!("geometry sampling must not dispatch terrain compute")
        }
        fn label(&self) -> String {
            "geometry only".into()
        }
    }
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            world::clear_plan_tiles();
        }
    }
    assert!(!d2r_assets::gamefiles::mirror_enabled());
    d2r_assets::gamefiles::require();
    let root = std::path::PathBuf::from(std::env::var_os("D2R_ROOT").expect("engine checkout"));
    let inputs = ProducerInputs::from_window_sources(&root, WorldConfig::default(), Arc::new(NoCompute)).unwrap();
    let opts = PlanOptions { variation: wp::variation_factory(inputs.source.clone()) };
    let mut generator = SeedGenerator::open(&root).unwrap();
    let seed = generator.act1_level_plan(UserSeed::CommandLine(0x1311_0001), 0, 8, &opts).unwrap();
    println!("{}", seed.facts_json());
    assert_eq!(seed.facts.drlg_seed, 0xA6DB_935F);
    assert_eq!(seed.level.origin_tiles, [1500, 1000]);
    let inputs = inputs.with_plan(seed.plan).unwrap();
    let PieceProvider::Plan(plan) = &inputs.pieces else { panic!("expected plan") };
    world::clear_plan_tiles();
    let _reset = Reset;
    world::set_plan_tiles(plan.tiles).unwrap();
    let mut src = (inputs.source)().unwrap();
    let tables = inputs.floors.clone();
    let engine = WindowEngine::new(inputs, EngineConfig::default());
    let piece = engine.piece(0).unwrap();
    let hood = engine.neighbourhood(0).unwrap();
    let scene = hood.scene.as_ref().unwrap();
    let fields = [[32, 32], [16, 32], [32, 16], [16, 16]].map(|key| {
        let t = scene.try_terrain(key).unwrap();
        println!("window={key:?} triangles={}", t.indices.len() / 3);
        (!t.indices.is_empty()).then(|| {
            HeightField::from_raw28(bytemuck::cast_slice(&t.vertices), bytemuck::cast_slice(&t.indices)).unwrap()
        })
    });
    let visual = |x, z| fields.iter().flatten().filter_map(|f| f.sample(x, z)).reduce(f32::max);
    let mut hits = 0;
    for z in 160..240 {
        for x in 160..240 {
            hits += usize::from(visual((2 * x) as f32, (2 * z) as f32).is_some());
        }
    }
    println!("window 32-32 subtile hits={hits}/6400");
    let assembly = piece.record.assembly.as_deref().unwrap();
    let phys = planar_floor_physics(assembly, &GroundShared::new(PRESET_ANCHOR), &mut *src).unwrap();
    println!("fixture triangles={} unsupported={}", phys.triangles.len(), phys.unsupported_fixtures);
    let fixture = (!phys.triangles.is_empty()).then(|| HeightField::from_triangles(phys.triangles).unwrap());
    let layout = &piece.record.layout;
    let floors = piece_floors(layout, 0, world::ORIGIN_TILE, &tables, &mut FloorReader::new(&mut *src)).unwrap();
    let libs = CollisionTables::load(&mut *src).unwrap();
    let raw = piece_collision(layout, 0, &floors, &libs, &mut CollisionReader::new(&mut *src)).unwrap();
    let gate = engine.piece_gate(0).unwrap();
    println!("unresolved={} gaps={:?}", piece.floor_unresolved, raw.gaps);
    for (name, dx, dz) in [
        ("anchor", 0, 0), ("water-focus", 0, 4), ("dungeon-focus", -3, 3),
        ("health", -4, -3), ("mana", 4, -3), ("monster-a", 4, -1), ("monster-b", 5, 1),
    ] {
        let x = 7680 + dx - 1500 * 5;
        let z = 5180 + dz - 1000 * 5;
        let tile = [x / 5, z / 5];
        let (u, v) = ((2 * x) as f32, (2 * z) as f32);
        let (col, row) = (x - gate.origin[0], z - gate.origin[1]);
        assert!((0..i64::from(gate.width)).contains(&col) && (0..i64::from(gate.height)).contains(&row));
        let i = (row * i64::from(gate.width) + col) as usize;
        let records: Vec<_> = raw.records.iter().filter(|r| r.tile == tile).collect();
        println!("{name} HD=({u},{v}) tile={tile:?} visual={:?} fixture={:?} known={} flags={:#x} mask={:?} records={records:?}",
            visual(u, v), fixture.as_ref().and_then(|f| f.sample(u, v)), gate.known[i], gate.flags[i], piece.floors.get(&tile));
    }
    assert!(fields.iter().any(Option::is_some), "no terrain triangles in any visible window");
}
