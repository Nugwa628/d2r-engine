use super::*;
use d2r_map::environment::{push_context, Context};

fn ctx(w: &[f64]) -> Vec<Context> {
    w.iter().enumerate().map(|(i, w)| Context { profile: format!("p{i}"), is_box: false, w_a: *w, w_b: *w }).collect()
}

/// A view from `eye` looking down 45 degrees towards +z (the viewer's LH basis, local +z forward).
fn look_down(eye: [f32; 3]) -> M4 {
    crate::map_viewer::look_to_original(eye, [0.0, -std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2])
}

#[test]
fn camera_focus_is_the_forward_ray_hit_with_the_ground() {
    let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3);
    // 45 degrees down from 400 above the ground: the ground point 400 ahead.
    let f = focus(&inverse(&look_down([10.0, 400.0, -300.0])).unwrap());
    assert!(near(f, [10.0, 0.0, 100.0]), "{f:?}");
    // Looking at a ground point from any eye above it returns that point.
    for (eye, at) in [([80.0f32, 355.0, -40.0], [80.0f32, 0.0, 80.0]), ([-500.0, 120.0, 900.0], [-420.0, 0.0, 960.0])] {
        let d = [at[0] - eye[0], at[1] - eye[1], at[2] - eye[2]];
        let f = focus(&inverse(&crate::map_viewer::look_to_original(eye, d)).unwrap());
        assert!(near(f, at), "{eye:?} -> {f:?}");
    }
    // A ray that does not point down (horizontal, or up): the origin (the source's fallback).
    assert_eq!(focus(&inverse(&translate([5.0, 400.0, 7.0])).unwrap()), [0.0; 3]);
    let up = crate::map_viewer::look_to_original([5.0, 400.0, 7.0], [0.0, 0.5, 1.0]);
    assert_eq!(focus(&inverse(&up).unwrap()), [0.0; 3]);
}

#[test]
fn dominant_is_the_largest_weight_a_first_on_ties() {
    assert_eq!(dominant(&[]), None);
    assert_eq!(dominant(&ctx(&[0.2, 0.5, 0.3])), Some(1));
    // Ties: the first entry stays (a later one replaces it only when strictly greater).
    assert_eq!(dominant(&ctx(&[0.5, 0.5])), Some(0));
    assert_eq!(dominant(&ctx(&[0.0, 0.0, 0.0])), Some(0));
    // Weight B is not read.
    let mut c = ctx(&[0.6, 0.4]);
    c[1].w_b = 0.9;
    assert_eq!(dominant(&c), Some(0));
}

#[test]
fn terror_zone_ash_starts_at_the_crossover_of_the_event_push() {
    // One time-of-day context at weight 1, then the event pushed at w (non-box push scales the others by 1 - w):
    // the event context dominates once w > 1 - w, i.e. above 0.5 (0.5 itself: the first context, on the tie).
    for (w, event) in [(0.0, false), (0.3, false), (0.5, false), (0.51, true), (1.0, true)] {
        let mut c = ctx(&[1.0]);
        push_context(&mut c, "act1_outdoors_desecrated", w, false);
        assert_eq!(dominant(&c) == Some(1), event, "w {w}");
    }
    // Two time-of-day contexts 0.6 / 0.4: the event wins once w > 0.6 (1 - w), i.e. above 0.375.
    for (w, event) in [(0.37, false), (0.38, true)] {
        let mut c = ctx(&[0.6, 0.4]);
        push_context(&mut c, "act1_outdoors_desecrated", w, false);
        assert_eq!(dominant(&c) == Some(2), event, "w {w}");
    }
    // A box push (weight A scaled too) in front of the event counts as an entry like any other.
    let mut c = ctx(&[1.0]);
    push_context(&mut c, "box", 0.7, true);
    push_context(&mut c, "act1_outdoors_desecrated", 0.6, false);
    assert_eq!(dominant(&c), Some(2));
}

#[test]
fn profile_field_is_read_from_the_visual_data_component() {
    let profile = |field: &str| format!(r#"{{"type":"VisualDataDefinition","entities":[{{"name":"light","components":[{{"type":"DirectionalLightDefinitionComponent"}}]}},{{"name":"vis_data","components":[{{"type":"VisualDataComponent","exposureValue":1.0{field}}}]}}]}}"#);
    let ash = profile(r#","screenspaceVfx":"data/hd/vfx/particles/env/vis/VFX_act4_mesa_vis_ash.particles""#);
    assert_eq!(screenspace_vfx(ash.as_bytes()).as_deref(), Some(PROGRAMS[0].0));
    assert_eq!(screenspace_vfx(profile(r#","screenspaceVfx":"""#).as_bytes()), None);
    assert_eq!(screenspace_vfx(profile("").as_bytes()), None);
    assert_eq!(screenspace_vfx(b"not json"), None);
}

/// Host test (installed game files; `D2R_GAME_FILES=<lane cache>`, `D2R_VIS_CACHE=<lane-private prepared dir>`):
/// packs the ash program, then runs the streamer with the native simulation while the eye moves. The instance
/// starts at the first request at the camera focus, follows it (owner pose = focus - anchor), draws, is never despawned by `sync`
/// with no resident window, and is removed at once when the request ends.
#[test]
#[ignore = "installed game files (D2R_GAME_FILES, D2R_VIS_CACHE)"]
fn ash_follows_the_eye_and_ends_with_its_profile() {
    d2r_assets::gamefiles::require();
    let dir = std::path::PathBuf::from(std::env::var("D2R_VIS_CACHE").expect("D2R_VIS_CACHE"));
    let cache = prepared::Cache::open(&dir, prepared::Mode::On).unwrap();
    let repo = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let t = std::time::Instant::now();
    let entry = cache.ensure(&VisScreen, prepared::source_or(vec![repo.join(".local/extracted")]).as_ref()).unwrap();
    eprintln!("vis entry {} in {:.1} s: {}", entry.dir.display(), t.elapsed().as_secs_f64(), String::from_utf8_lossy(&entry.read("vis-report.json").unwrap()));
    // The catalogue as the viewer builds it (the prepared dir from the environment of the test).
    // SAFETY: an ignored test run alone (`--test-threads 1`); no other thread reads the environment meanwhile.
    unsafe { std::env::set_var("D2R_PREPARED_DIR", &dir) };
    let mut cat = Catalogue { effects: BTreeMap::new() };
    for l in extend_catalogue(&mut cat, &repo) {
        eprintln!("{l}");
    }
    let key = PROGRAMS[0].0;
    assert!(cat.effects.contains_key(key), "the ash program is in the catalogue");
    let stars_key = PROGRAMS[1].0;
    assert!(cat.effects.contains_key(stars_key), "Batch 12: stars.particles (1130stars) must pack and load cleanly");
    let mut s = ParticleStreamer::new(std::sync::Arc::new(cat), BTreeMap::new()).unwrap();
    s.attach_native(super::super::native_particles::NativeConfig::new(&repo)).unwrap();
    let mut screen = Screen::default();
    // Row-vector D3D perspective (fov 0.8 rad, 16:9, near 1, far 5000).
    let (n, fz, ys) = (1.0f32, 5000.0f32, 1.0 / (0.4f32).tan());
    let projection: M4 = [ys * 9. / 16., 0., 0., 0., 0., ys, 0., 0., 0., 0., fz / (fz - n), 1., 0., 0., -n * fz / (fz - n), 0.];
    let mut st = super::super::ParticleFrameStats::default();
    let mut drawn = 0usize;
    let mut serial = None;
    for f in 0..240u32 {
        let now = f as f64 / 60.0;
        // The eye walks +x at 300 HD units per second, 400 above the ground, looking down at 45 degrees: the camera
        // focus (the anchor) is the ground point 400 ahead, (300 now, 0, 100).
        let eye = [300.0 * now as f32, 400.0, -300.0];
        let view = look_down(eye);
        for l in screen.frame(&mut s, Some(key), &view, now) {
            eprintln!("{l}");
        }
        s.sync(&BTreeSet::new(), now, &mut st);
        let draws = s.select(now, &view, &projection, &mut st);
        let (k, sr) = screen.playing().expect("playing");
        assert_eq!(k, key);
        serial = Some(sr);
        drawn += draws.iter().filter(|d| d.instance == sr).count();
        let w = s.instances[&sr].world;
        assert!(w[12].abs() < 1e-3 && w[13].abs() < 1e-3 && (w[14] - 100.0).abs() < 1e-3, "the instance world stays the anchor (the first camera focus); the owner pose carries the motion: {w:?}");
    }
    eprintln!("vis ash draws over 240 frames: {drawn}; native report {:?}", s.native_report().errors);
    assert!(drawn > 0, "the ash draws while it plays");
    for l in screen.frame(&mut s, None, &look_down([0.0, 400.0, -300.0]), 4.0) {
        eprintln!("{l}");
    }
    let sr = serial.unwrap();
    assert!(screen.playing().is_none() && !s.instances.contains_key(&sr) && !s.native.as_ref().unwrap().sims.contains_key(&sr), "removed at once when its profile no longer dominates");
}

/// Verify `stars.particles` (`1130stars`) simulates live via `source_scene_view` with
/// the optical-forward view reflection and places its 8 starfield quads IN FRONT OF the gameplay camera (NDC z in 0..1)
/// covering the screen center rather than behind the camera!
#[test]
#[ignore = "installed game files (D2R_GAME_FILES, D2R_VIS_CACHE)"]
fn stars_quads_project_in_front_of_camera() {
    d2r_assets::gamefiles::require();
    let dir = std::path::PathBuf::from(std::env::var("D2R_VIS_CACHE").expect("D2R_VIS_CACHE"));
    let cache = prepared::Cache::open(&dir, prepared::Mode::On).unwrap();
    let repo = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    cache.ensure(&VisScreen, prepared::source_or(vec![repo.join(".local/extracted")]).as_ref()).unwrap();
    unsafe { std::env::set_var("D2R_PREPARED_DIR", &dir) };
    let mut cat = Catalogue { effects: BTreeMap::new() };
    let _ = extend_catalogue(&mut cat, &repo);
    let key = PROGRAMS[1].0;
    let mut s = ParticleStreamer::new(std::sync::Arc::new(cat), BTreeMap::new()).unwrap();
    s.attach_native(super::super::native_particles::NativeConfig::new(&repo)).unwrap();
    let mut screen = Screen::default();
    let (n, fz, ys) = (1.0f32, 5000.0f32, 1.0 / (0.4f32).tan());
    let projection: M4 = [ys * 9. / 16., 0., 0., 0., 0., ys, 0., 0., 0., 0., fz / (fz - n), 1., 0., 0., -n * fz / (fz - n), 0.];
    let eye = [1438.3f32, 441.9, 1438.3];
    let view = look_down(eye);
    let mut st = super::super::ParticleFrameStats::default();
    let mut draws = Vec::new();
    for f in 0..120u32 {
        let now = f as f64 / 60.0;
        let _ = screen.frame(&mut s, Some(key), &view, now);
        s.sync(&BTreeSet::new(), now, &mut st);
        draws = s.select(now, &view, &projection, &mut st);
    }
    let (_, sr) = screen.playing().expect("stars playing");
    let w = s.instances[&sr].world;
    let vp = super::super::mat(&view, &projection);
    let mvp = super::super::mat(&w, &vp);
    let mut in_front = 0usize;
    for d in draws.iter().filter(|d| d.instance == sr) {
        if let Some(fr) = &d.data {
            let f32_at = |o: usize| f32::from_le_bytes(fr.sample[o..o + 4].try_into().unwrap());
            let p = [f32_at(0), f32_at(4), f32_at(8)];
            let sz = [f32_at(16), f32_at(20)];
            let col = [f32_at(112), f32_at(116), f32_at(120), f32_at(124)];
            let exp = f32_at(48 + 156);
            let c: [f32; 4] = std::array::from_fn(|j| p[0] * mvp[j] + p[1] * mvp[4 + j] + p[2] * mvp[8 + j] + mvp[12 + j]);
            let ndc = [c[0] / c[3], c[1] / c[3], c[2] / c[3]];
            let has_sa = fr.side.contains_key("screen-aligned.d12");
            let has_soft = s.catalogue.effects[key].records[d.record].files.contains_key("source-soft11.d12");
            eprintln!("stars rec={} local={p:?} sz={sz:?} col={col:?} exp={exp:.2} sa={has_sa} soft={has_soft} clip_w={:.2} ndc={ndc:?}", d.record, c[3]);
            if c[3] > 0.0 && ndc[2] >= 0.0 && ndc[2] <= 1.0 && sz[0] > 10.0 && sz[1] > 10.0 {
                in_front += 1;
            }
        }
    }
    eprintln!("stars draws={} in_front={} errors={:?}", draws.len(), in_front, s.native_report().errors);
    assert!(in_front > 0, "stars quads must project in front of the camera with authentic Size2D (> 10 HD)");
    assert!(s.native_report().errors.is_empty());
}

/// Host test (same environment as above): the colour inputs of the ash draws. The packed program's records carry
/// `Color.Color` per particle (sample bytes 112..128) and `Exposure.ExposureMultiplier` (bytes 204..208). Prints the
/// colours over 600 frames with the eye moving. Each live ember RGB must occur in the corresponding capture,
/// and grey flakes must stay grey. Direct templates draw every slot of one source renderer.
#[test]
#[ignore = "installed game files (D2R_GAME_FILES, D2R_VIS_CACHE)"]
fn ash_draws_carry_the_source_colours() {
    d2r_assets::gamefiles::require();
    let dir = std::path::PathBuf::from(std::env::var("D2R_VIS_CACHE").expect("D2R_VIS_CACHE"));
    let cache = prepared::Cache::open(&dir, prepared::Mode::On).unwrap();
    let repo = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let entry = cache.ensure(&VisScreen, prepared::source_or(vec![repo.join(".local/extracted")]).as_ref()).unwrap();
    // SAFETY: an ignored test run alone (`--test-threads 1`); no other thread reads the environment meanwhile.
    unsafe { std::env::set_var("D2R_PREPARED_DIR", &dir) };
    let mut cat = Catalogue { effects: BTreeMap::new() };
    for l in extend_catalogue(&mut cat, &repo) {
        eprintln!("{l}");
    }
    let key = PROGRAMS[0].0;
    let effect = cat.effects[key].clone();
    let f32_at = |b: &[u8], at: usize| f32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let rgb = |b: &[u8]| [f32_at(b, 112), f32_at(b, 116), f32_at(b, 120)].map(|x| (x * 1000.0).round() as i32);
    // Direct templates have empty stores. Match the prepared particle slots to the template that
    // draws them by source layer and renderer. The prepared path keeps its per-slot comparison.
    let (capture, targets) = if let Some(direct) = &effect.direct_pvm {
        let bundle = entry.dir.join("bundles").join(format!("fx-{}", PROGRAMS[0].1));
        let capture = ParticleEffect::load(key, &bundle, &entry.dir).unwrap();
        let mut templates = BTreeMap::new();
        for (i, t) in direct.templates.iter().enumerate() {
            let id = (t.convert.layer, t.convert.renderer);
            assert!(templates.insert(id, i).is_none(), "multiple ash templates for {id:?}");
        }
        let configs = super::super::native_particles::native_configs(&direct.program, &capture).unwrap();
        let targets: Vec<_> = configs.iter().map(|c| templates[&(c.layer, c.renderer)]).collect();
        (capture, targets)
    } else {
        (effect.clone(), (0..effect.records.len()).collect())
    };
    let mut recorded: Vec<BTreeSet<[i32; 3]>> = vec![BTreeSet::new(); effect.records.len()];
    assert_eq!(capture.records.len(), targets.len());
    for (r, i) in capture.records.iter().zip(targets) {
        assert_eq!(r.additive, effect.records[i].additive, "ash capture part {} vs record {i}", r.part);
        for f in 0..r.store.frames() {
            let fr = r.store.frame(f).unwrap();
            if fr.sample[304..308] != [0; 4] {
                recorded[i].insert(rgb(&fr.sample));
            }
        }
    }
    let mut s = ParticleStreamer::new(std::sync::Arc::new(cat), BTreeMap::new()).unwrap();
    s.attach_native(super::super::native_particles::NativeConfig::new(&repo)).unwrap();
    let mut screen = Screen::default();
    let (n, fz, ys) = (1.0f32, 5000.0f32, 1.0 / (0.4f32).tan());
    let projection: M4 = [ys * 9. / 16., 0., 0., 0., 0., ys, 0., 0., 0., 0., fz / (fz - n), 1., 0., 0., -n * fz / (fz - n), 0.];
    let mut st = super::super::ParticleFrameStats::default();
    // Per record: (live draws, recorded draws, live colours, live exposure min/max, live alpha max).
    let mut live: Vec<(usize, usize, BTreeSet<[i32; 3]>, f32, f32, f32)> = vec![(0, 0, BTreeSet::new(), f32::MAX, f32::MIN, f32::MIN); effect.records.len()];
    for f in 0..600u32 {
        let now = f as f64 / 60.0;
        let eye = [300.0 * now as f32, 400.0, -300.0];
        let view = look_down(eye);
        for l in screen.frame(&mut s, Some(key), &view, now) {
            eprintln!("{l}");
        }
        s.sync(&BTreeSet::new(), now, &mut st);
        let (_, sr) = screen.playing().expect("playing");
        for d in s.select(now, &view, &projection, &mut st).into_iter().filter(|d| d.instance == sr) {
            let e = &mut live[d.record];
            let sample = match &d.data {
                Some(fr) => {
                    e.0 += 1;
                    fr.sample
                }
                None => {
                    e.1 += 1;
                    effect.records[d.record].store.frame(d.frame).unwrap().sample
                }
            };
            if sample[304..308] == [0; 4] {
                continue;
            }
            e.2.insert(rgb(&sample));
            let x = f32_at(&sample, 48 + 156);
            e.3 = e.3.min(x);
            e.4 = e.4.max(x);
            e.5 = e.5.max(f32_at(&sample, 124));
        }
    }
    let mut foreign = Vec::new();
    for (i, r) in effect.records.iter().enumerate() {
        let (ld, rd, cols, emin, emax, amax) = &live[i];
        assert!(!recorded[i].is_empty(), "no enabled ash capture samples for record {i}");
        if effect.direct_pvm.is_some() {
            assert!(*ld > 0 && !cols.is_empty(), "no live ash samples for template {i}");
        }
        let show = |c: &BTreeSet<[i32; 3]>| {
            let v: Vec<_> = c.iter().take(4).collect();
            format!("{} distinct, e.g. {v:?}", c.len())
        };
        eprintln!(
            "record {i} part {} additive {}: recorded {}; drawn live {ld} recorded {rd}: {}; exposure {emin}..{emax}; alpha max {amax}",
            r.part,
            r.additive,
            show(&recorded[i]),
            show(cols)
        );
        foreign.extend(cols.iter().filter(|c| !recorded[i].contains(*c)).map(|c| (i, *c)));
    }
    eprintln!("live colours not in the recorded frames of their record: {} {:?}", foreign.len(), foreign.iter().take(12).collect::<Vec<_>>());
    let errors = s.native_report().errors;
    eprintln!("native report {errors:?}");
    assert!(errors.is_empty());
    assert!(live.iter().any(|e| e.0 > 0), "the ash draws live");
    // Grey records: r = g = b in every recorded frame. A live grey value outside the recorded set is still grey.
    let bad: Vec<_> = foreign.iter().filter(|(i, c)| !(recorded[*i].iter().all(|x| x[0] == x[1] && x[1] == x[2]) && c[0] == c[1] && c[1] == c[2])).collect();
    assert!(bad.is_empty(), "live colours with a hue no recorded frame of the record has: {bad:?}");
}

/// Host measurement (same environment as above): the projected sizes of the
/// ash draws at the gameplay camera. The camera is the h2b hold's (focus (482, 0, 282), eye at the original mode-1
/// offset, the viewer's original perspective, 1920x1080); the ash plays 600 frames anchored at that focus. Each live
/// draw goes through the export path (`export_frame_at`); its transform rows are projected with the record's
/// template: the 6-vertex capsule of packaging (`capsule_part`, rows [Axis0 | side | up | P]) for the mode-4
/// records, the unit quad (corners +-0.5 on rows 0 and 1) for the others. Per record: the drawn count, the bounding
/// box width / height in pixels and the longest projected extent (min / median / max), the source Size (sample
/// bytes 16..20) and |Axis0|. The texture mask and alpha make the visible mark smaller than the box.
#[test]
#[ignore = "installed game files (D2R_GAME_FILES, D2R_VIS_CACHE)"]
fn ash_projected_sizes_at_the_gameplay_camera() {
    use crate::map_viewer as v;
    d2r_assets::gamefiles::require();
    let dir = std::path::PathBuf::from(std::env::var("D2R_VIS_CACHE").expect("D2R_VIS_CACHE"));
    let cache = prepared::Cache::open(&dir, prepared::Mode::On).unwrap();
    let repo = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    cache.ensure(&VisScreen, prepared::source_or(vec![repo.join(".local/extracted")]).as_ref()).unwrap();
    // SAFETY: an ignored test run alone (`--test-threads 1`); no other thread reads the environment meanwhile.
    unsafe { std::env::set_var("D2R_PREPARED_DIR", &dir) };
    let mut cat = Catalogue { effects: BTreeMap::new() };
    for l in extend_catalogue(&mut cat, &repo) {
        eprintln!("{l}");
    }
    let key = PROGRAMS[0].0;
    let effect = cat.effects[key].clone();
    let mut s = ParticleStreamer::new(std::sync::Arc::new(cat), BTreeMap::new()).unwrap();
    s.attach_native(super::super::native_particles::NativeConfig::new(&repo)).unwrap();
    let mut screen = Screen::default();
    let (w, h) = (1920.0f32, 1080.0f32);
    let focus = [482.0f32, 0.0, 282.0];
    let o = v::ORIGINAL_MODE1_OFFSET;
    let eye = [focus[0] + o[0], focus[1] + o[1], focus[2] + o[2]];
    let view = v::look_to_original(eye, [focus[0] - eye[0], focus[1] - eye[1], focus[2] - eye[2]]);
    let projection = v::perspective(v::ORIGINAL_VFOV_DEG, v::DepthConvention::ReversedInfinite);
    let vp = v::mul(&view, &projection);
    let px = |p: [f32; 3]| -> [f32; 2] {
        let c: [f32; 4] = std::array::from_fn(|j| p[0] * vp[j] + p[1] * vp[4 + j] + p[2] * vp[8 + j] + vp[12 + j]);
        [(c[0] / c[3] * 0.5 + 0.5) * w, (0.5 - c[1] / c[3] * 0.5) * h]
    };
    // A reference: one HD unit on the ground at the focus, in pixels.
    let (a0, a1) = (px(focus), px([focus[0] + 1.0, 0.0, focus[2]]));
    let unit = ((a1[0] - a0[0]).powi(2) + (a1[1] - a0[1]).powi(2)).sqrt();
    eprintln!("gameplay camera: eye {eye:?} focus {focus:?}; focus at pixel {a0:?}; 1 HD unit (x) on the ground at the focus = {unit:.2} px (1920x1080)");
    let capsule = crate::prepared::packaging::capsule_part();
    let caps: Vec<[f32; 3]> = capsule[0].positions.chunks(3).map(|c| [c[0], c[1], c[2]]).collect();
    let quad = [[-0.5f32, -0.5, 0.0], [0.5, -0.5, 0.0], [0.5, 0.5, 0.0], [-0.5, 0.5, 0.0]];
    let f32_at = |b: &[u8], at: usize| f32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    // Per record: (box w, box h, longest extent, Size, |Axis0|, horizontal distance from the focus).
    let mut per: Vec<Vec<[f32; 6]>> = vec![Vec::new(); effect.records.len()];
    // Ember draws: (alpha = Color.a, exposure, longest px, world height of P, projected width 2 |side| px, centre x, y).
    let mut ember_ax: Vec<[f32; 7]> = Vec::new();
    let mut kinds: Vec<&str> = vec![""; effect.records.len()];
    let mut st = super::super::ParticleFrameStats::default();
    for f in 0..600u32 {
        let now = f as f64 / 60.0;
        let _ = screen.frame(&mut s, Some(key), &view, now);
        s.sync(&BTreeSet::new(), now, &mut st);
        let (_, sr) = screen.playing().expect("playing");
        let world = s.instances[&sr].world;
        for d in s.select(now, &view, &projection, &mut st).into_iter().filter(|d| d.instance == sr) {
            let rec = &effect.records[d.record];
            let fr = match &d.data {
                Some(fr) => fr.as_ref().clone(),
                None => rec.store.frame(d.frame).unwrap(),
            };
            if fr.sample[304..308] == [0; 4] {
                continue;
            }
            let stream = match super::super::export_frame_at(rec, &fr, &world, &view, &projection, [1920, 1080]) {
                Ok((_, stream)) => stream,
                Err(crate::Error::ZeroAreaQuad(_)) => continue,
                Err(e) => panic!("ash export record {} frame {f}: {e}", d.record),
            };
            let tr: [f32; 16] = std::array::from_fn(|j| f32_at(&stream[..], j * 4));
            // Match export_camera: mode is static, but the live frame supplies the axes.
            let mode = super::super::record_mode(&rec.files).unwrap();
            let is_capsule = mode == Some(4);
            if is_capsule {
                let axis = fr.side.get("axis-camera.d12").expect("mode 4 ash frame requires Axis0");
                assert_eq!(&stream[..12], &axis[..], "capsule Axis0 record {} frame {f}", d.record);
            }
            kinds[d.record] = match (is_capsule, mode, fr.side.contains_key("screen-aligned.d12")) {
                (true, _, _) => "capsule (mode 4)",
                (false, Some(1), _) => "quad (mode 1)",
                (false, _, true) => "quad (screen-aligned)",
                _ if fr.side.contains_key("source-plane5.d12") => "quad (mode 5)",
                (false, Some(_), _) => "quad (axial mode)",
                _ => "quad (sample rotation)",
            };
            let tpl: &[[f32; 3]] = if is_capsule { &caps } else { &quad };
            let pts: Vec<[f32; 2]> = tpl
                .iter()
                .map(|t| {
                    let l: [f32; 3] = std::array::from_fn(|j| t[0] * tr[j] + t[1] * tr[4 + j] + t[2] * tr[8 + j] + tr[12 + j]);
                    let wpos: [f32; 3] = std::array::from_fn(|j| l[0] * world[j] + l[1] * world[4 + j] + l[2] * world[8 + j] + world[12 + j]);
                    px(wpos)
                })
                .collect();
            let (mut x0, mut x1, mut y0, mut y1, mut long) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN, 0f32);
            for p in &pts {
                (x0, x1, y0, y1) = (x0.min(p[0]), x1.max(p[0]), y0.min(p[1]), y1.max(p[1]));
                for q in &pts {
                    long = long.max(((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt());
                }
            }
            let a = if is_capsule { (tr[0] * tr[0] + tr[1] * tr[1] + tr[2] * tr[2]).sqrt() } else { 0.0 };
            let pw: [f32; 3] = std::array::from_fn(|j| tr[12] * world[j] + tr[13] * world[4 + j] + tr[14] * world[8 + j] + world[12 + j]);
            let dist = ((pw[0] - focus[0]).powi(2) + (pw[2] - focus[2]).powi(2)).sqrt();
            per[d.record].push([x1 - x0, y1 - y0, long, f32_at(&fr.sample, 16), a, dist]);
            let centre = px(pw);
            if is_capsule && (0.0..w).contains(&centre[0]) && (0.0..h).contains(&centre[1]) {
                let side: [f32; 3] = std::array::from_fn(|j| tr[4] * world[j] + tr[5] * world[4 + j] + tr[6] * world[8 + j]);
                let (s0, s1) = (px(std::array::from_fn(|j| pw[j] - side[j])), px(std::array::from_fn(|j| pw[j] + side[j])));
                let width = ((s1[0] - s0[0]).powi(2) + (s1[1] - s0[1]).powi(2)).sqrt();
                ember_ax.push([f32_at(&fr.sample, 124), f32_at(&fr.sample, 48 + 156), long, pw[1], width, centre[0], centre[1]]);
            }
        }
    }
    let stat = |v: &mut Vec<f32>| -> String {
        if v.is_empty() {
            return "-".into();
        }
        v.sort_by(|a, b| a.total_cmp(b));
        format!("{:.2} / {:.2} / {:.2}", v[0], v[v.len() / 2], v[v.len() - 1])
    };
    let mut embers = 0usize;
    let mut all: BTreeMap<&str, Vec<[f32; 6]>> = BTreeMap::new();
    for (i, rows) in per.iter().enumerate() {
        if rows.is_empty() {
            continue;
        }
        let rec = &effect.records[i];
        if kinds[i].starts_with("capsule") {
            embers += rows.len();
        }
        all.entry(kinds[i]).or_default().extend(rows.iter().copied());
        let mut c: Vec<Vec<f32>> = (0..6).map(|k| rows.iter().map(|r| r[k]).collect()).collect();
        eprintln!(
            "record {i} part {} additive {} {}: drawn {}; box w px {}; box h px {}; longest px {}; Size {}; |Axis0| {}; horizontal distance from the focus {} (min / median / max)",
            rec.part,
            rec.additive,
            kinds[i],
            rows.len(),
            stat(&mut c[0]),
            stat(&mut c[1]),
            stat(&mut c[2]),
            stat(&mut c[3]),
            stat(&mut c[4]),
            stat(&mut c[5])
        );
    }
    for (k, rows) in &all {
        let mut c: Vec<Vec<f32>> = (0..6).map(|j| rows.iter().map(|r| r[j]).collect()).collect();
        eprintln!("ALL {k}: drawn {}; box w px {}; box h px {}; longest px {}; Size {}; |Axis0| {}", rows.len(), stat(&mut c[0]), stat(&mut c[1]), stat(&mut c[2]), stat(&mut c[3]), stat(&mut c[4]));
    }
    {
        let mut al: Vec<f32> = ember_ax.iter().map(|e| e[0]).collect();
        let mut ae: Vec<f32> = ember_ax.iter().map(|e| e[0] * e[1]).collect();
        let mut lo: Vec<f32> = ember_ax.iter().map(|e| e[2]).collect();
        eprintln!("embers ON SCREEN (centre inside 1920x1080): {:.2} per frame; alpha {}; alpha x exposure {}; longest px {}", ember_ax.len() as f64 / 600.0, stat(&mut al), stat(&mut ae), stat(&mut lo));
        for t in [0.05f32, 0.1, 0.2, 0.3] {
            let n = ember_ax.iter().filter(|e| e[0] >= t).count();
            eprintln!("embers on screen with alpha >= {t}: {:.2} per frame", n as f64 / 600.0);
        }
        // b15 coverage: the ember mask is White (layers 5 and 7, AlphaMask.Mask), so the alpha after the mask is the
        // sample alpha. Heights of P above the anchor plane (y = 0) and projected widths of the alpha >= 0.2 embers;
        // the count inside a capture-sized window (980x677 at 3840x2160 = 490x338.5 here) around the focus pixel.
        let lit: Vec<&[f32; 7]> = ember_ax.iter().filter(|e| e[0] >= 0.2).collect();
        let mut hy: Vec<f32> = lit.iter().map(|e| e[3]).collect();
        let mut wd: Vec<f32> = lit.iter().map(|e| e[4]).collect();
        eprintln!("embers alpha >= 0.2: height of P {}; projected width 2|side| px (1920x1080) {}", stat(&mut hy), stat(&mut wd));
        for (lo, hi) in [(f32::MIN, 0.0f32), (0.0, 0.25), (0.25, 0.5), (0.5, 1.0), (1.0, 2.0), (2.0, f32::MAX)] {
            let n = lit.iter().filter(|e| e[3] >= lo && e[3] < hi).count();
            eprintln!("embers alpha >= 0.2 with height in [{lo}, {hi}): {:.2} per frame", n as f64 / 600.0);
        }
        let (fx, fy) = (a0[0], a0[1]);
        let inside = |e: &&[f32; 7]| (e[5] - fx).abs() <= 245.0 && (e[6] - fy).abs() <= 169.25;
        for t in [0.05f32, 0.2, 0.3] {
            let n = ember_ax.iter().filter(|e| e[0] >= t).filter(inside).count();
            eprintln!("embers with alpha >= {t} inside the capture-sized window around the focus: {:.3} per frame", n as f64 / 600.0);
        }
    }
    eprintln!("draws per frame (all records): {:.2}", all.values().map(|r| r.len()).sum::<usize>() as f64 / 600.0);
    let errors = s.native_report().errors;
    eprintln!("native report {errors:?}");
    assert!(errors.is_empty());
    assert!(embers > 0, "ember (capsule) draws at the gameplay camera");
}
