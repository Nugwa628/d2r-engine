mod exceptions;

use super::WorldScene;
use crate::world_frame::{LocalHero, WorldFrameHost, WorldOpenOptions};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Intersect the rectangles along the shared axis. For the other axis the
/// midpoint is the border (or the middle of a small overlap between plans).
fn crossing(a: [i64; 4], b: [i64; 4]) -> ([f32; 2], [f32; 2]) {
    let gap = |i: usize| a[i].max(b[i]) - (a[i] + a[i + 2]).min(b[i] + b[i + 2]);
    let axis = usize::from(gap(1) > gap(0));
    let center = std::array::from_fn(|i| {
        (a[i].max(b[i]) + (a[i] + a[i + 2]).min(b[i] + b[i + 2])) as f32 * 5.
    });
    let mut direction = [0.; 2];
    direction[axis] = if b[axis] > a[axis] { 1. } else { -1. };
    (center, direction)
}

#[test]
fn crossing_uses_shared_edge_in_both_directions() {
    let a = [0, 0, 40, 20];
    let b = [40, 10, 10, 30];
    assert_eq!(crossing(a, b), ([400., 150.], [1., 0.]));
    assert_eq!(crossing(b, a), ([400., 150.], [-1., 0.]));
    assert_eq!(crossing(a, [10, 20, 10, 30]), ([150., 200.], [0., 1.]));
}

#[test]
#[ignore = "installed GameFiles and DX12 under gpu_run, D2R_BORDER_GROUP=0"]
fn installed_act_five_grass_crossings() {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap()
        .unwrap();
}

fn run() -> Result<(), String> {
    d2r_assets::gamefiles::require();
    let options = WorldOpenOptions {
        root: std::env::var_os("D2R_CLIENT_WORLD_ROOT")
            .map_or_else(|| PathBuf::from("."), PathBuf::from),
        extent: [1920, 1080],
        backend: "dx12".into(),
        seed: 3101,
        level: "109+110+111".into(),
        difficulty: "0".into(),
    };
    let mut host = WorldScene::open(options)?;
    let result = sample(&mut host);
    result.and(host.close())
}

fn sample(host: &mut WorldScene) -> Result<(), String> {
    let levels = crate::world_host::generated::plan_levels();
    eprintln!("grass crossing levels {levels:?}");
    if levels.len() != 3 {
        return Err("expected the three joined Act V levels".into());
    }
    host.set_fixed_dt(Some(1.0 / 25.0));
    let deadline = Instant::now() + Duration::from_secs(375);
    let check_mixed = crate::map_grass::frame_grass::mixed_enabled();
    let output = std::env::var_os("D2R_GRASS_CROSSING_DIR")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from);
    if let Some(dir) = &output {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut visible_pair = [false; 2];
    for (from, to) in [(0, 1), (1, 2), (2, 1), (1, 0)] {
        let (center, dir) = crossing(levels[from].1, levels[to].1);
        let mut samples = 0;
        for offset in (-120..=120).step_by(10) {
            let pos = std::array::from_fn(|i| center[i] + dir[i] * offset as f32);
            let at = host.plan_to_act_hd(pos);
            host.set_focus(at);
            host.set_local_hero(Some(LocalHero {
                player: 1,
                class: 1,
                ground_hd: at,
            }));
            let mut settled = 0;
            // Compare the same resident footprint in both modes. The draw host can
            // become resident before the neighboring terrain has filled the ring.
            let check_edge = offset == 0;
            let edge_deadline = Instant::now() + Duration::from_secs(25);
            while settled < 3 {
                if Instant::now() > deadline {
                    return Err(format!("grass crossing timeout at {at:?}"));
                }
                if check_mixed && offset % 40 == 0 && settled == 2 {
                    if let Some(grass) = host.scene.grass_dom.as_ref().and_then(|d| d.frame_grass())
                    {
                        grass.request_lit_check();
                    }
                }
                let presented = host.frame(&mut |_, _, _, _| {})?.presented;
                let ready = !check_edge
                    || host
                        .scene
                        .grass_dom
                        .as_ref()
                        .and_then(|d| d.frame_grass())
                        .is_some_and(|g| g.complete_ring() && (!check_mixed || g.mixed_ring_ready()));
                if !ready && Instant::now() > edge_deadline {
                    return Err(format!("no complete grass ring at {from}->{to} {at:?}"));
                }
                settled = if presented && host.resident() && ready {
                    settled + 1
                } else {
                    0
                };
            }
            let grass = host
                .scene
                .grass_dom
                .as_ref()
                .and_then(|d| d.frame_grass())
                .ok_or("no frame grass")?;
            let (selected, sources) = grass.biome_coverage();
            if check_edge {
                assert_eq!(sources.values().sum::<usize>(), 324, "incomplete terrain at {at:?}");
                assert!(sources.len() >= 2, "missing neighboring terrain at {at:?}");
            }
            if grass.mixed_ring_ready() && offset % 40 == 0 {
                let dev = &host.scene.dev;
                let targets = host.scene.grass_dom.as_ref().unwrap().targets();
                let (blades, clutter, visible, lit) = grass
                    .check_material_placement(&dev.device, &dev.queue, targets.ids.texture())
                    .map_err(|e| e.to_string())?;
                if lit.iter().filter(|&&n| n > 0).count() >= 2 {
                    visible_pair[from.min(to)] = true;
                }
                eprintln!(
                    "grass verified records {from}->{to} offset {offset} blades {blades:?} clutter {clutter:?} visible {visible:?} lit {lit:?}"
                );
            }
            if grass.mixed_ring_ready() && offset % 40 == 0 {
                let dev = &host.scene.dev;
                let slots = grass
                    .check_material_ring(&dev.device, &dev.queue)
                    .map_err(|e| e.to_string())?;
                eprintln!("grass verified ring {from}->{to} at {at:?} slots {slots:?}");
                assert_eq!(slots.iter().sum::<usize>(), sources.values().sum::<usize>());
                if check_edge {
                    assert_eq!(slots.iter().sum::<usize>(), 324);
                }
                assert!(slots.iter().filter(|&&n| n != 0).count() >= 2);
            }
            eprintln!(
                "grass crossing {from}->{to} offset {offset} act {at:?} host {selected:?} blocks {sources:?}"
            );
            assert_eq!(
                selected.is_some(),
                !sources.is_empty(),
                "resident grass lost its draw host at {at:?}"
            );
            if let Some(key) = selected {
                assert!(
                    sources.contains_key(&key),
                    "host missing from the resident ring"
                );
                samples += 1;
            }
            if offset == 0
                && let Some(dir) = &output
            {
                let rgba = host.scene.read_display().map_err(|e| e.to_string())?;
                assert_eq!(rgba.len(), 1920 * 1080 * 4);
                let file = std::fs::File::create(dir.join(format!("crossing-{from}-{to}.png")))
                    .map_err(|e| e.to_string())?;
                let mut enc = png::Encoder::new(std::io::BufWriter::new(file), 1920, 1080);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header()
                    .and_then(|mut w| w.write_image_data(&rgba))
                    .map_err(|e| e.to_string())?;
            }
            // Exercise the same physical pending bits on a fully resident,
            // productive ring. Both placement dispatches must reject all cells
            // and recover on the next frame, without rebuilding the scene.
            if check_mixed && check_edge && from == 0 {
                for masked in [true, false] {
                    let frame = host
                        .scene
                        .grass_dom
                        .as_ref()
                        .and_then(|d| d.frame_grass())
                        .unwrap();
                    if masked {
                        frame.request_masked_check();
                    } else {
                        frame.request_lit_check();
                    }
                    assert!(host.frame(&mut |_, _, _, _| {})?.presented);
                    let dev = &host.scene.dev;
                    let dom = host.scene.grass_dom.as_ref().unwrap();
                    let frame = dom.frame_grass().unwrap();
                    let (blades, clutter, visible, lit) = frame
                        .check_material_placement(
                            &dev.device,
                            &dev.queue,
                            dom.targets().ids.texture(),
                        )
                        .map_err(|e| e.to_string())?;
                    eprintln!(
                        "grass pending control masked={masked} blades {blades:?} clutter {clutter:?} visible {visible:?} lit {lit:?}"
                    );
                    for count in [blades, clutter, visible, lit] {
                        assert_eq!(count.iter().all(|&n| n == 0), masked);
                    }
                }
            }
        }
        if samples == 0 {
            return Err(format!("no resident grass samples along {from}->{to}"));
        }
    }
    if check_mixed {
        assert_eq!(
            visible_pair,
            [true, true],
            "both material slots must contribute lit pixels along each crossing"
        );
    }
    Ok(())
}
