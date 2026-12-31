//! Controls for terrain that must keep its original single-host draw. These
//! check the ring and placement records, not the raster state of clutter.
use super::{Duration, Instant, LocalHero, PathBuf, WorldFrameHost, WorldOpenOptions, WorldScene};
use crate::map_grass_placement::{RECORD_STRIDE, WindowPlacement};

#[test]
#[ignore = "installed GameFiles and DX12 under gpu_run, D2R_BORDER_GROUP=0, run alone"]
fn installed_frozen_tundra_keeps_snow_layers() {
    run("117", 3101, "expansion_ruins_snow", &[0, 7]);
}

#[test]
#[ignore = "installed GameFiles and DX12 under gpu_run, D2R_BORDER_GROUP=0, run alone"]
fn installed_camp_and_moor_keep_outdoor_layers() {
    run("1+2", 518106277, "act1_outdoors", &[5, 6, 7]);
}

fn run(level: &'static str, seed: u32, stem: &'static str, layers: &'static [u32]) {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            d2r_assets::gamefiles::require();
            let mut host = WorldScene::open(WorldOpenOptions {
                root: std::env::var_os("D2R_CLIENT_WORLD_ROOT")
                    .map_or_else(|| PathBuf::from("."), PathBuf::from),
                extent: [1920, 1080],
                backend: "dx12".into(),
                seed,
                level: level.into(),
                difficulty: "0".into(),
            })?;
            let result = sample(&mut host, level, stem, layers);
            result.and(host.close())
        })
        .unwrap()
        .join()
        .unwrap()
        .unwrap();
}

fn sample(host: &mut WorldScene, level: &str, stem: &str, layers: &[u32]) -> Result<(), String> {
    let levels = crate::world_host::generated::plan_levels();
    let positions = match levels {
        [(_, [x, y, w, h])] if level == "117" => {
            let center = [(*x + *w / 2) as f32 * 10., (*y + *h / 2) as f32 * 10.];
            // Move beyond the ring radius and return to force cell reuse.
            [center, [center[0], center[1] + 200.], center]
        }
        [(_, a), (_, b)] if level == "1+2" => {
            let (center, dir) = super::crossing(*a, *b);
            [-120., 0., 120.].map(|d| std::array::from_fn(|i| center[i] + d * dir[i]))
        }
        _ => return Err(format!("unexpected {level} plan {levels:?}")),
    };
    host.set_fixed_dt(Some(1. / 25.));
    let mut productive = false;
    for pos in positions {
        let at = host.plan_to_act_hd(pos);
        host.set_focus(at);
        host.set_local_hero(Some(LocalHero {
            player: 1,
            class: 1,
            ground_hd: at,
        }));
        let deadline = Instant::now() + Duration::from_secs(90);
        let mut settled = 0;
        while settled < 3 {
            if Instant::now() > deadline {
                return Err(format!("{level} grass did not settle at {at:?}"));
            }
            let presented = host.frame(&mut |_, _, _, _| {})?.presented;
            let frame = host.scene.grass_dom.as_ref().and_then(|d| d.frame_grass());
            if frame.as_ref().is_some_and(|g| g.mixed_ring_ready()) {
                return Err(format!("unexpected mixed ring in {level} at {at:?}"));
            }
            let ready = frame.is_some_and(|g| g.biome_coverage().0.as_deref() == Some(stem));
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
            .ok_or("lost grass host")?;
        let (_, sources) = grass.biome_coverage();
        let dev = &host.scene.dev;
        let slots = grass
            .check_material_ring(&dev.device, &dev.queue)
            .map_err(|e| e.to_string())?;
        if slots[0] == 0 || slots != [sources.values().sum::<usize>(), 0, 0, 0] {
            return Err(format!(
                "{level} {at:?} sources {sources:?}, slots {slots:?}"
            ));
        }
        let count = check_blades(&dev.device, &dev.queue, grass.bench_placement(), layers)?;
        productive |= count > 0;
        eprintln!(
            "{level} {at:?} host {stem}, blocks {sources:?}, slots {slots:?}, blades {count}"
        );
    }
    if !productive {
        return Err(format!("no blades emitted at any {stem} sample"));
    }
    Ok(())
}

// Bound the staging copy independently of scene capacity. Validate only the
// occupied prefix, since a prior frame can leave records past the live count.
fn check_blades(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    placement: &WindowPlacement,
    layers: &[u32],
) -> Result<u32, String> {
    let bytes = u64::from(placement.plan.capacity.min(4096)) * RECORD_STRIDE;
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("single-host grass placement check"),
        size: 8 + bytes,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(&placement.counter, 4, &staging, 0, 4);
    encoder.copy_buffer_to_buffer(&placement.args, 4, &staging, 4, 4);
    encoder.copy_buffer_to_buffer(&placement.records, 0, &staging, 8, bytes);
    let submission = queue.submit([encoder.finish()]).ok_or("grass blade submission failed")?;
    let slice = staging.slice(..);
    let (send, receive) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = send.send(r);
    });
    let timeout = Duration::from_secs(60);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(timeout),
        })
        .map_err(|e| e.to_string())?;
    receive
        .recv_timeout(timeout)
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let data = slice.get_mapped_range().map_err(|e| e.to_string())?;
    let word = |row: &[u8], at: usize| u32::from_le_bytes(row[at..at + 4].try_into().unwrap());
    let n = word(&data, 0);
    if n > placement.plan.capacity || n != word(&data, 4) {
        return Err(format!(
            "invalid blade count {n}, indirect {}",
            word(&data, 4)
        ));
    }
    let mut sampled = [0u32; 10];
    for row in data[8..]
        .chunks_exact(RECORD_STRIDE as usize)
        .take(n as usize)
    {
        let (slot, layer) = (word(row, 92), word(row, 12));
        if slot != 0 || !layers.contains(&layer) {
            return Err(format!(
                "unexpected slot {slot} layer {layer}, expected slot 0 layers {layers:?}"
            ));
        }
        sampled[layer as usize] += 1;
    }
    eprintln!("single-host blade prefix by layer {sampled:?}");
    drop(data);
    staging.unmap();
    Ok(n)
}
