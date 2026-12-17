use super::*;

const SML: &str = "data/hd/vfx/particles/env/ui/vfx_mouse_over_light_sml.particles";

#[test]
fn roomtile_path_and_parse() {
    assert_eq!(roomtile_path("Act 1 Wilderness to Cave Floor R"), "data/hd/roomtiles/act_1_wilderness_to_cave_floor_r.json");
    let v: Value = serde_json::from_str(
        r#"{"type":"UnitDefinition","name":"t","entities":[
            {"name":"entity_root","components":[{"type":"UnitRootComponent","rotationOverride":{"x":0.0,"y":0.3826834,"z":0.0,"w":0.9238795},"doNotInheritRotation":false}]},
            {"name":"entity_vfx1","components":[{"type":"VfxDefinitionComponent","filename":"data/hd/vfx/particles/env/UI/vfx_mouse_over_light_sml.particles"},
                {"type":"TransformDefinitionComponent","position":{"x":3.0,"y":-2.0,"z":-4.0}}]},
            {"name":"sfx","components":[{"type":"AudioEmitterComponent","audioId":"x"}]}]}"#,
    )
    .unwrap();
    let d = parse_roomtile("data/hd/roomtiles/t.json", &v);
    assert_eq!(d.vfx, vec![RoomTileVfx { entity: "entity_vfx1".into(), filename: SML.into(), local: [3., -2., -4.] }]);
    assert_eq!(d.do_not_inherit_rotation, Some(false));
    // The room-tile root takes the stored rotation: local (3, -2, -4) turns to (-0.707, -2, -4.950).
    let q = d.root_q_with(true);
    assert!((q[1] - 0.3826834).abs() < 1e-6 && (q[3] - 0.9238795).abs() < 1e-6, "{q:?}");
    if stored_rotation_on() {
        let p = d.placements([850., 600.], 1.5)[0];
        let want = [850. - 0.70710677, -0.5, 600. - 4.9497476];
        assert!(p.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-4), "{p:?}");
    }
    if crate::object_pick::object_root_rule_on() {
        assert_eq!(d.root_q_with(false), [0., 0., 0., 1.]);
    }
    let r = rotate([0., 0.3826834, 0., 0.9238795], [1., 0., 0.]);
    assert!((r[0] - 0.70710677).abs() < 1e-5 && (r[2] + 0.70710677).abs() < 1e-5, "{r:?}");
}

/// The file evidence for the stored root rotation: the left/right twins of a warp (the same row name ending in
/// " L" / " R", or numbered twins with mirrored LvlWarp offsets) mirror their light offsets across the subtile
/// diagonal (world x <-> z) under the stored 45 degree rotation, and not under identity.
#[test]
fn roomtile_twins_mirror_under_the_stored_rotation() {
    let g = d2r_assets::gamefiles::require();
    let text = String::from_utf8_lossy(&g.read("data/global/excel/lvlwarp.txt").unwrap()).into_owned();
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next().unwrap().split('\t').collect();
    let name = head.iter().position(|h| *h == "Name").unwrap();
    let names: BTreeSet<String> = lines.filter_map(|l| l.split('\t').nth(name)).filter(|n| !n.is_empty() && *n != "Expansion").map(str::to_owned).collect();
    let local = |n: &str| {
        let path = roomtile_path(n);
        let d = parse_roomtile(&path, &serde_json::from_slice(&g.read(&path).unwrap()).unwrap());
        (d.vfx.first().map(|v| v.local), d)
    };
    let mut pairs = Vec::new();
    for l in names.iter().filter(|n| n.ends_with(" L")) {
        let r = format!("{} R", &l[..l.len() - 2]);
        if names.contains(&r) {
            pairs.push((l.clone(), r));
        }
    }
    assert!(pairs.len() >= 8, "{pairs:?}");
    let (mut stored, mut ident) = (0.0_f32, 0.0_f32);
    for (l, r) in &pairs {
        let ((Some(a), da), (Some(b), db)) = (local(l), local(r)) else { continue };
        let err = |qa: [f32; 4], qb: [f32; 4]| {
            let (x, y) = (rotate(qa, a), rotate(qb, b));
            ((x[2] - y[0]).powi(2) + (x[0] - y[2]).powi(2)).sqrt()
        };
        let (s, i) = (err(da.root_q_with(true), db.root_q_with(true)), err([0., 0., 0., 1.], [0., 0., 0., 1.]));
        println!("warplight twins {l:?} {a:?} / {r:?} {b:?}: mirror error stored {s:.2}, identity {i:.2}");
        stored += s;
        ident += i;
    }
    let n = pairs.len() as f32;
    println!("warplight twins: {} pairs, mean mirror error stored {:.2}, identity {:.2}", pairs.len(), stored / n, ident / n);
    assert!(stored * 2. < ident, "stored rotation mirrors the twins: {stored} vs identity {ident}");
}

/// Every LvlWarp row names an installed room-tile definition and every definition names a row.
#[test]
fn roomtiles_match_lvlwarp() {
    let g = d2r_assets::gamefiles::require();
    let text = String::from_utf8_lossy(&g.read("data/global/excel/lvlwarp.txt").unwrap()).into_owned();
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next().unwrap().split('\t').collect();
    let name = head.iter().position(|h| *h == "Name").unwrap();
    let rows: BTreeSet<String> =
        lines.filter_map(|l| l.split('\t').nth(name)).filter(|n| !n.is_empty() && *n != "Expansion").map(roomtile_path).collect();
    let files: BTreeSet<String> = g.paths().filter(|p| p.to_ascii_lowercase().starts_with("data/hd/roomtiles/")).map(|p| p.to_ascii_lowercase()).collect();
    println!("warplight: {} LvlWarp rows, {} room-tile files", rows.len(), files.len());
    assert_eq!(rows, files);
    let mut lights = BTreeMap::<String, usize>::new();
    for f in &files {
        let v: Value = serde_json::from_slice(&g.read(f).unwrap()).unwrap();
        for x in parse_roomtile(f, &v).vfx {
            *lights.entry(x.filename).or_default() += 1;
        }
    }
    println!("warplight programs {lights:?}");
    assert_eq!(lights.get(SML), Some(&57));
}

/// The Den of Evil entrance warp (LvlWarp 3): one mouse-over light 3, -2, -4 HD units from the unit.
#[test]
fn den_entrance_definition() {
    let g = d2r_assets::gamefiles::require();
    let path = roomtile_path("Act 1 Wilderness to Cave Floor R");
    let d = parse_roomtile(&path, &serde_json::from_slice(&g.read(&path).unwrap()).unwrap());
    assert_eq!(d.vfx.len(), 1);
    assert_eq!(d.vfx[0].filename, SML);
    assert_eq!(d.vfx[0].local, [3., -2., -4.]);
}

fn power_curve(p: &LightProgram, sim: &mut WarpLightSim, t0: f64, frames: usize, state: i32) -> Vec<(f32, [f32; 3], f32)> {
    (1..=frames)
        .map(|k| {
            sim.step(t0 + k as f64 / 60.0, state).unwrap();
            let s = sim.samples(p);
            assert!(s.len() <= 1, "one light particle: {s:?}");
            s.first().map_or((0., [0.; 3], 0.), |s| (s.power, s.color, s.range))
        })
        .collect()
}

/// The installed mouse-over light: dark at `HighlightState` false, lit at true, dark again after release. Prints the
/// curves (the fade the GPU frames are compared with).
#[test]
fn mouse_over_light_follows_highlight_state() {
    let g = d2r_assets::gamefiles::require();
    let p = bind_light_program(&g.read(SML).unwrap()).unwrap();
    let mut sim = WarpLightSim::new(&p, [0., 0., 0., 1.], [10., -2., 20.], 0, 0.0).unwrap();
    assert_eq!(sim.inst.host_attribute_type(HIGHLIGHT), Some(1), "HighlightState is a bool attribute");
    let off = power_curve(&p, &mut sim, 0.0, 30, 0);
    let on = power_curve(&p, &mut sim, 0.5, 90, 1);
    let rel = power_curve(&p, &mut sim, 2.0, 180, 0);
    let fmt = |c: &[(f32, [f32; 3], f32)]| c.iter().step_by(3).map(|x| format!("{:.3}", x.0)).collect::<Vec<_>>().join(" ");
    println!("warplight power, state 0 (every 3rd frame): {}", fmt(&off));
    println!("warplight power, state 1: {}", fmt(&on));
    println!("warplight power, released: {}", fmt(&rel));
    println!("warplight lit sample: colour {:?} range {}", on.last().unwrap().1, on.last().unwrap().2);
    let first_full = on.iter().position(|x| (x.0 - on.last().unwrap().0).abs() < 1e-4);
    println!("warplight full power from hover frame {first_full:?}");
    assert!(off.iter().all(|x| x.0 == 0.), "no light before the hover");
    assert!(on.last().unwrap().0 > 0., "lit while hovered");
    let c = on.last().unwrap().1;
    assert!((c[0] - 0.937).abs() < 0.01 && (c[1] - 0.468).abs() < 0.01 && (c[2] - 0.175).abs() < 0.01, "{c:?}");
    assert!(rel.last().unwrap().0 < on.last().unwrap().0, "released: dims");
}

/// Serializes tests that touch the process-global `HOVER` / `STATE` statics.
static TEST_LOCK: Mutex<()> = Mutex::new(());

fn reset_global_state() {
    clear_hover();
    if let Ok(mut g) = STATE.lock()
        && let Some(st) = g.as_mut()
    {
        st.warps.clear();
    }
}

/// The scene hook end to end on the installed files: a hover report admits the light at the unit + offset on the
/// floor; no report for longer than the release time removes it.
#[test]
fn lights_admits_the_hovered_warp() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    reset_global_state();
    let _ = d2r_assets::gamefiles::require();
    let mut sources = MapLightSources::default();
    let floor = |_: f32, _: f32| Some(1.0_f32);
    let focus = [840., 1.0, 590.];
    let mut lit = 0;
    for k in 0..90 {
        let now = 100.0 + k as f64 / 60.0;
        hover([10., 10.], "Act 1 Wilderness to Cave Floor R", now);
        lit = lights(&mut sources, focus, &floor, now);
    }
    assert_eq!(lit, 1, "one admitted point while hovered");
    assert!(sources.points.iter().all(|l| l.label.starts_with(LABEL)));
    let n = lights(&mut sources, focus, &floor, 100.0 + 90. / 60. + RELEASE_S + 0.5);
    assert_eq!(n, 0);
    assert!(sources.points.is_empty());
    reset_global_state();
}

/// Every installed mouse-over light program responds on hover frame 0 (no blank spawn frame) and reaches
/// 100% authored peak power on the very first hover at the same frame as a pre-warmed or re-hovered room tile.
#[test]
fn first_hover_admits_immediately_and_reaches_full_peak_power() {
    let g = d2r_assets::gamefiles::require();
    for (prog_path, expected_peak) in [
        (LIGHT_PROGRAMS[0], 3600.0_f32),
        (LIGHT_PROGRAMS[1], 2400.0_f32),
        (LIGHT_PROGRAMS[2], 2500.0_f32),
    ] {
        let p = bind_light_program(&g.read(prog_path).unwrap()).unwrap();
        // Brand-new sim hovered immediately at frame 0.
        let mut first = WarpLightSim::new(&p, [0., 0., 0., 1.], [10., -2., 20.], 0, 0.0).unwrap();
        let mut first_curve = Vec::new();
        for k in 0..30 {
            first.step(k as f64 / 60.0, 1).unwrap();
            let s = first.samples(&p);
            assert_eq!(s.len(), 1, "{prog_path} frame {k}: expected 1 live light particle on first hover");
            first_curve.push(s[0].power);
        }
        // Pre-warmed sim alive at HighlightState=false for 30 frames before first hover.
        let mut warm = WarpLightSim::new(&p, [0., 0., 0., 1.], [10., -2., 20.], 0, 0.0).unwrap();
        for k in 0..30 {
            warm.step(k as f64 / 60.0, 0).unwrap();
            let s = warm.samples(&p);
            assert!(s.iter().all(|x| x.power == 0.0), "{prog_path} idle frame {k}: must stay dark");
        }
        let mut warm_curve = Vec::new();
        for k in 30..60 {
            warm.step(k as f64 / 60.0, 1).unwrap();
            let s = warm.samples(&p);
            assert_eq!(s.len(), 1, "{prog_path} warm hover frame {k}");
            warm_curve.push(s[0].power);
        }
        assert!(first_curve[0] > 0.0, "{prog_path}: frame 0 must already emit light (got {})", first_curve[0]);
        for (i, (&a, &b)) in first_curve.iter().zip(&warm_curve).enumerate() {
            assert!((a - b).abs() < 1e-3, "{prog_path} frame {i}: first hover {a} != pre-warmed {b}");
        }
        let peak_frame = first_curve.iter().position(|&v| (v - expected_peak).abs() < 1e-2);
        assert_eq!(peak_frame, Some(14), "{prog_path}: full peak {expected_peak} at hover frame 14 (0.233 s), curve={first_curve:?}");
        // Release and re-hover: same curve and peak.
        for k in 30..60 {
            first.step(k as f64 / 60.0, 0).unwrap();
        }
        assert_eq!(first.samples(&p)[0].power, 0.0, "{prog_path}: released light dims to 0");
        for k in 60..76 {
            first.step(k as f64 / 60.0, 1).unwrap();
        }
        assert!((first.samples(&p)[0].power - expected_peak).abs() < 1e-2, "{prog_path}: re-hover hits full peak");
    }
}

/// Moving player focus / rounding-boundary jitter must not recreate `WarpKey` or reset the highlight ramp,
/// and late terrain floor availability must update the light height without resetting brightness.
#[test]
fn moving_player_hover_does_not_reset_or_jitter_warp_key() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    reset_global_state();
    let _ = d2r_assets::gamefiles::require();
    let mut sources = MapLightSources::default();
    let mut prev_power = 0.0_f32;
    for k in 0..25 {
        let now = 200.0 + k as f64 / 60.0;
        // Simulate focus + rel_hd drifting across integer rounding boundaries (.4 -> .6 -> 1.4 -> 1.6)
        // within MATCH_RADIUS_SQ, and terrain floor becoming available at frame 5.
        let jitter = (k as f32) * 0.08;
        let focus = [840.0 + jitter, 0.0, 590.0 - jitter];
        let floor_ready = k >= 5;
        let floor = |_: f32, _: f32| floor_ready.then_some(-3.95_f32);
        hover([9.4, 10.4], "Act 1 Wilderness to Cave Floor R", now);
        let lit = lights(&mut sources, focus, &floor, now);
        assert_eq!(lit, 1, "frame {k}: exactly one point light (no duplicate ghost key)");
        assert_eq!(sources.points.len(), 1, "frame {k}: single warp light in grid");
        let rec = &sources.points[0].record;
        let y = f32::from_le_bytes(rec[4..8].try_into().unwrap());
        let scaled_power = f32::from_le_bytes(rec[12..16].try_into().unwrap());
        let power = scaled_power / f32::from_bits(0x3DA2_F983);
        assert!(power >= prev_power - 1e-2, "frame {k}: power dropped from {prev_power} to {power} (key reset!)");
        prev_power = power;
        if floor_ready {
            // Den local offset y = -2.0 on floor -3.95 => -5.95.
            assert!((y - (-5.95)).abs() < 0.05, "frame {k}: floor height updated to cave mouth ({y})");
        }
    }
    assert!((prev_power - 3600.0).abs() < 1.0, "reached 100% peak power 3600 while moving (got {prev_power})");
    reset_global_state();
}

/// Live hover from the connected client survives slow streaming frames (> HOLD_S) without dropping
/// HighlightState, and clears immediately on mouse leave via `clear_hover()`.
#[test]
fn live_hover_survives_slow_frame_and_clears_immediately_on_leave() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    reset_global_state();
    let _ = d2r_assets::gamefiles::require();
    let mut sources = MapLightSources::default();
    let floor = |_: f32, _: f32| Some(-3.95_f32);
    let focus = [840.0, 0.0, 590.0];
    let read_power = |s: &MapLightSources| -> f32 {
        s.points
            .first()
            .map_or(0.0, |p| f32::from_le_bytes(p.record[12..16].try_into().unwrap()) / f32::from_bits(0x3DA2_F983))
    };
    // Ramp to full power under live hover.
    for k in 0..20 {
        let now = 300.0 + k as f64 / 60.0;
        hover_live([10.0, 10.0], None, "Act 1 Wilderness to Cave Floor R", now);
        assert_eq!(lights(&mut sources, focus, &floor, now), 1);
    }
    assert!((read_power(&sources) - 3600.0).abs() < 1.0, "full peak before slow frame");
    // Simulate a 300 ms streaming hitch (> HOLD_S = 0.1 s) without a new overlay hover report yet.
    let hitch_now = 300.0 + 20.0 / 60.0 + 0.30;
    assert_eq!(lights(&mut sources, focus, &floor, hitch_now), 1, "live hover stays lit across 300 ms hitch");
    assert!((read_power(&sources) - 3600.0).abs() < 1.0, "no brightness dip across 300 ms hitch");
    // Mouse leaves: clear_hover() begins fade-out on the very next frame (0 extra hold frames).
    clear_hover();
    let leave_f1 = hitch_now + 1.0 / 60.0;
    lights(&mut sources, focus, &floor, leave_f1);
    let p_leave = read_power(&sources);
    assert!(p_leave < 3600.0, "frame +1 after clear_hover must immediately begin dimming (got {p_leave})");
    // By 0.30 s after leave, light is completely off (0 admitted points).
    let settled = hitch_now + 0.30;
    assert_eq!(lights(&mut sources, focus, &floor, settled), 0, "completely dark 0.30 s after mouse leave");
    reset_global_state();
}

#[cfg(feature = "map-viewer")]
#[test]
#[ignore = "GPU: run under gpu_run with D2R_WARP_LIGHT_GPU=<installed root>|<out dir> and D2R_START_FROM=8"]
fn den_hover_gpu_verify() {
    use crate::world_frame::{LocalHero, WorldFrameHost, WorldOpenOptions};
    use crate::world_host::{client::WorldScene, generated, rof, roof_fade};
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::time::Instant;

    let spec = std::env::var("D2R_WARP_LIGHT_GPU").expect("set D2R_WARP_LIGHT_GPU=<installed root>|<out dir>");
    let (root_s, out_s) = spec.split_once('|').expect("D2R_WARP_LIGHT_GPU must be <root>|<out>");
    let root = PathBuf::from(root_s.trim());
    let out = PathBuf::from(out_s.trim());
    std::fs::create_dir_all(&out).unwrap();

    // Limit object FX catalogue to match client-doors den preset for quick open.
    if std::env::var_os("D2R_OBJECT_FX_ONLY").is_none() {
        // SAFETY: test-only single-thread env setup before scene open.
        unsafe { std::env::set_var("D2R_OBJECT_FX_ONLY", "1314townportal") };
    }
    if std::env::var_os("D2R_START_FROM").is_none() {
        // SAFETY: test-only single-thread env setup before scene open.
        unsafe { std::env::set_var("D2R_START_FROM", "8") };
    }
    rof::flag("entrance").unwrap();
    let _ = d2r_assets::gamefiles::init_from_env();
    preload_async();
    preload_roomtile("Act 1 Wilderness to Cave Floor R");

    #[derive(Default)]
    struct Grab {
        want: bool,
        pending: Option<(wgpu::Buffer, u32, u32, u32, wgpu::TextureFormat)>,
    }
    let grab = Rc::new(RefCell::new(Grab::default()));
    let grab_cb = grab.clone();
    let mut present = move |device: &wgpu::Device, _queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, texture: &wgpu::Texture| {
        let mut g = grab_cb.borrow_mut();
        if !g.want {
            return;
        }
        g.want = false;
        let (w, h) = (texture.width(), texture.height());
        let row = (w * 4).div_ceil(256) * 256;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("warp_light_gpu_readback"),
            size: u64::from(row) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        g.pending = Some((buffer, w, h, row, texture.format()));
    };

    let mut host = WorldScene::open(WorldOpenOptions {
        root,
        extent: [1920, 1080],
        backend: "dx12".into(),
        seed: 0x1300,
        level: "2".into(),
        difficulty: "0".into(),
    })
    .expect("open Den of Evil Blood Moor scene");
    let plan = generated::plan_start().expect("plan start");
    let start_act = host.plan_to_act_hd(plan);
    let (appear_plan, base_plan) = rof::entrance().expect("Den of Evil entrance warp");
    let appear_act = host.plan_to_act_hd(appear_plan);
    let base_act = host.plan_to_act_hd(base_plan);
    let warp_name = rof::entrance_name().unwrap_or("Act 1 Wilderness to Cave Floor R").to_owned();
    println!(
        "DEN_GPU start_plan={plan:?} appear_plan={appear_plan:?} appear_act={appear_act:?} base_plan={base_plan:?} name={warp_name:?}"
    );

    host.set_focus(start_act);
    host.set_local_hero(Some(LocalHero { player: 1, class: 1, ground_hd: start_act }));
    // Wait until scene AND hero avatar are fully resident + settle 15 warm frames so baseline and
    // hover frames have identical hero/scene state and first-hover timing excludes avatar startup.
    let deadline = Instant::now() + std::time::Duration::from_secs(90);
    while !(host.resident() && host.player_ready()) && Instant::now() < deadline {
        host.frame(&mut present).unwrap();
    }
    assert!(host.resident() && host.player_ready(), "Den of Evil scene and hero avatar did not become resident");
    for _ in 0..15 {
        host.frame(&mut present).unwrap();
    }

    let device = host.device().clone();
    let capture = |host: &mut WorldScene, present: &mut dyn FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture), name: &str| -> Vec<u8> {
        grab.borrow_mut().want = true;
        host.frame(present).unwrap();
        let (buf, w, h, row, fmt) = grab.borrow_mut().pending.take().expect("readback buffer");
        let slice = buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().unwrap().unwrap();
        let mapped = slice.get_mapped_range().unwrap();
        let bgr = matches!(fmt, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h as usize {
            let src = &mapped[y * row as usize..y * row as usize + (w as usize) * 4];
            let dst = &mut rgba[y * (w as usize) * 4..(y + 1) * (w as usize) * 4];
            if bgr {
                for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
            } else {
                dst.copy_from_slice(src);
                for d in dst.chunks_exact_mut(4) {
                    d[3] = 255;
                }
            }
        }
        drop(mapped);
        buf.unmap();
        let path = out.join(format!("{name}.png"));
        let f = std::fs::File::create(&path).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&rgba).unwrap();
        rgba
    };

    // 1. Unhovered baseline.
    clear_hover();
    roof_fade::clear_warp_hover();
    let base_img = capture(&mut host, &mut present, "01_unhovered");

    // 2. First hover while hero moves smoothly across 4 HD units toward entrance (testing exact act_hd + no key reset).
    let hover_t0 = Instant::now();
    let mut step_hover = |host: &mut WorldScene, hero_offset: [f32; 2]| {
        let hero_act = [start_act[0] + hero_offset[0], start_act[1] + hero_offset[1]];
        host.set_local_hero(Some(LocalHero { player: 1, class: 1, ground_hd: hero_act }));
        // Camera stays fixed on entrance so pixel diffs compare identical geometry!
        let now = crate::object_pick::actors::door_anim::now();
        roof_fade::hover_warp_live([base_act[0] - hero_act[0], base_act[1] - hero_act[1]], Some(base_act), now);
        hover_live([appear_act[0] - hero_act[0], appear_act[1] - hero_act[1]], Some(appear_act), &warp_name, now);
    };

    // Immediate first hover frame (f0).
    step_hover(&mut host, [-4.0, 2.0]);
    let f0_img = capture(&mut host, &mut present, "02_first_hover_f0");
    let f0_ms = hover_t0.elapsed().as_secs_f32() * 1000.0;

    // Advance ~120 ms while hero walks closer across integer boundaries.
    let mut step_idx = 1usize;
    while hover_t0.elapsed().as_secs_f32() < 0.12 {
        let frac = (step_idx as f32 / 10.0).min(1.0);
        step_hover(&mut host, [-4.0 * (1.0 - frac), 2.0 * (1.0 - frac)]);
        host.frame(&mut present).unwrap();
        step_idx += 1;
    }
    step_hover(&mut host, [-1.5, 0.75]);
    let f_mid_img = capture(&mut host, &mut present, "03_first_hover_mid");
    let mid_ms = hover_t0.elapsed().as_secs_f32() * 1000.0;

    // Advance to ~350 ms (just past the 250 ms particle ramp): must already be at 100% brightness on first hover!
    while hover_t0.elapsed().as_secs_f32() < 0.35 {
        let frac = ((hover_t0.elapsed().as_secs_f32() / 0.35).min(1.0)) as f32;
        step_hover(&mut host, [-4.0 * (1.0 - frac), 2.0 * (1.0 - frac)]);
        host.frame(&mut present).unwrap();
    }
    step_hover(&mut host, [0.0, 0.0]);
    let f_peak_img = capture(&mut host, &mut present, "04_first_hover_peak");
    let peak_ms = hover_t0.elapsed().as_secs_f32() * 1000.0;

    // Sustained hover (~1.2 s) for 100% brightness reference.
    while hover_t0.elapsed().as_secs_f32() < 1.20 {
        step_hover(&mut host, [0.0, 0.0]);
        host.frame(&mut present).unwrap();
    }
    step_hover(&mut host, [0.0, 0.0]);
    let sust_img = capture(&mut host, &mut present, "05_sustained_hover");
    let sust_ms = hover_t0.elapsed().as_secs_f32() * 1000.0;

    // Unhover: clear immediately, capture frame +1 and settled (+0.45 s).
    let unhover_t0 = Instant::now();
    clear_hover();
    roof_fade::clear_warp_hover();
    let un_f1_img = capture(&mut host, &mut present, "06_unhover_f1");
    let un_f1_ms = unhover_t0.elapsed().as_secs_f32() * 1000.0;
    while unhover_t0.elapsed().as_secs_f32() < 0.45 {
        host.frame(&mut present).unwrap();
    }
    let un_end_img = capture(&mut host, &mut present, "07_unhover_settled");
    let un_end_ms = unhover_t0.elapsed().as_secs_f32() * 1000.0;

    // Measure warm orange glow delta vs unhovered baseline across the cave-mouth interior crop (960..1140, 340..560),
    // excluding the moving hero on the left and the torch below.
    let warm_metric = |img: &[u8]| -> (f64, f64, f64, usize) {
        let (mut dr, mut dg, mut db, mut n) = (0.0, 0.0, 0.0, 0usize);
        for y in 340..560usize {
            for x in 960..1140usize {
                let i = (y * 1920 + x) * 4;
                let r = img[i] as f64 - base_img[i] as f64;
                let g = img[i + 1] as f64 - base_img[i + 1] as f64;
                let b = img[i + 2] as f64 - base_img[i + 2] as f64;
                if r > 12.0 && r > b + 6.0 {
                    dr += r;
                    dg += g;
                    db += b;
                    n += 1;
                }
            }
        }
        let d = (n.max(1)) as f64;
        (dr / d, dg / d, db / d, n)
    };
    let m_f0 = warm_metric(&f0_img);
    let m_mid = warm_metric(&f_mid_img);
    let m_peak = warm_metric(&f_peak_img);
    let m_sust = warm_metric(&sust_img);
    let m_un1 = warm_metric(&un_f1_img);
    let m_un_end = warm_metric(&un_end_img);
    println!("DEN_GPU_METRIC 02_first_hover_f0 ({f0_ms:.1}ms): warm_px={} dRGB=({:.2},{:.2},{:.2})", m_f0.3, m_f0.0, m_f0.1, m_f0.2);
    println!("DEN_GPU_METRIC 03_first_hover_mid ({mid_ms:.1}ms): warm_px={} dRGB=({:.2},{:.2},{:.2})", m_mid.3, m_mid.0, m_mid.1, m_mid.2);
    println!("DEN_GPU_METRIC 04_first_hover_peak ({peak_ms:.1}ms): warm_px={} dRGB=({:.2},{:.2},{:.2})", m_peak.3, m_peak.0, m_peak.1, m_peak.2);
    println!("DEN_GPU_METRIC 05_sustained_hover ({sust_ms:.1}ms): warm_px={} dRGB=({:.2},{:.2},{:.2})", m_sust.3, m_sust.0, m_sust.1, m_sust.2);
    println!("DEN_GPU_METRIC 06_unhover_f1 ({un_f1_ms:.1}ms): warm_px={} dRGB=({:.2},{:.2},{:.2})", m_un1.3, m_un1.0, m_un1.1, m_un1.2);
    println!("DEN_GPU_METRIC 07_unhover_settled ({un_end_ms:.1}ms): warm_px={} dRGB=({:.2},{:.2},{:.2})", m_un_end.3, m_un_end.0, m_un_end.1, m_un_end.2);
    assert!(m_sust.3 > 200, "sustained hover must illuminate the cave mouth ({m_sust:?})");
    assert!(m_peak.3 >= m_sust.3 * 8 / 10, "first hover at {peak_ms:.0}ms must reach full brightness vs sustained ({m_peak:?} vs {m_sust:?})");
    assert!(m_un_end.3 * 5 < m_sust.3, "unhover must clear the mouth glow cleanly ({m_un_end:?} vs {m_sust:?})");
    drop(device);
}

#[test]
fn reset_session_clears_hover_and_preserves_immutable_definitions() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    reset_global_state();
    hover_live([5.0, 5.0], None, "synthetic_warp", 120.0);
    {
        let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let st = g.get_or_insert_with(State::default);
        st.defs.insert("synthetic/path.json".into(), None);
        st.said.insert("lit synthetic".into());
    }
    // Clock wrap before reset: a new session at t = 0.5 ignores stale t = 120.0 hover.
    let mut sources = MapLightSources::default();
    let floor = |_: f32, _: f32| Some(0.0_f32);
    assert_eq!(lights(&mut sources, [0.0; 3], &floor, 0.5), 0);

    reset_session();
    reset_session();
    assert!(HOVER.lock().unwrap_or_else(|e| e.into_inner()).is_none());
    let g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let st = g.as_ref().expect("state kept");
    assert!(st.warps.is_empty());
    assert!(st.said.is_empty());
    assert!(st.defs.contains_key("synthetic/path.json"), "immutable definition cache preserved");
    drop(g);
    reset_global_state();
}
