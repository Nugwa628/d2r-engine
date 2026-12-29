use crate::display_capture::{bytes_per_texel, pack_rows, padded_row, paper_white, rgba8_bytes};
use crate::frontend_hero::gfx::Items;
use crate::map_actor::actor_world;
use crate::world_host::frontend::{FrontendScene, specs::{LiveColored, stage_specs_lobby_confirmed}};
use d2r_animation::multiply;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SIZE: [u32; 2] = [1920, 1080];

fn capture(host: &mut FrontendScene, path: &Path) -> Result<(), String> {
    let [w, h] = SIZE;
    let mut pending = None;
    let frame = host.frame(&mut |device, _, encoder, texture| {
        if [texture.width(), texture.height()] != SIZE || !texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
            return;
        }
        let format = texture.format();
        let row = padded_row(w, format);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Warlock selection readback"),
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
        pending = Some((buffer, format, row));
    })?;
    println!("{} frame={} drawn={:?} {}", path.display(), frame.frame, frame.drawn, frame.state);
    if !frame.presented || !frame.resident || !host.tint_ready() || frame.drawn[0] != 1 || frame.drawn[1] == 0 {
        return Err("incomplete Warlock selection".into());
    }
    let (buffer, format, row) = pending.ok_or("no copyable 1920x1080 selection output")?;
    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); });
    host.device().poll(wgpu::PollType::Wait {
        submission_index: None, timeout: Some(Duration::from_secs(20)),
    }).map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(2)).map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
    let data = slice.get_mapped_range().map_err(|e| format!("{e:?}"))?;
    let tight = pack_rows(&data, w, h, row, bytes_per_texel(format));
    drop(data);
    buffer.unmap();
    use wgpu::TextureFormat::*;
    let rgb: Vec<u8> = match format {
        Bgra8Unorm | Bgra8UnormSrgb => tight.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect(),
        Rgba8UnormSrgb => tight.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect(),
        Rgb10a2Unorm => tight.chunks_exact(4).flat_map(|p| {
            let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
            [(v >> 2) as u8, (v >> 12) as u8, (v >> 22) as u8]
        }).collect(),
        _ => rgba8_bytes(tight, format, paper_white()).ok_or_else(|| format!("unsupported {format:?}"))?
            .chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect(),
    };
    crate::map_display::write_png(path, &rgb, w, h).map_err(|e| e.to_string())
}

const HAND: &str = "vfx_warlock_hand.particles";
const BLADE: &str = "vfx_levitating_falchion_objectfx.particles";

// Match the live cast first. A cached program alone says nothing about its socket.
fn socket_program<'a>(
    expected: &str,
    bone: usize,
    serial: u64,
    casts: impl IntoIterator<Item = (u64, &'a str)>,
) -> Result<&'a str, String> {
    let mut matching = casts.into_iter().filter(|(id, _)| *id == serial);
    let (_, path) = matching.next().ok_or_else(|| format!("missing cast {serial} at bone {bone}"))?;
    if matching.next().is_some() {
        return Err(format!("ambiguous cast {serial} at bone {bone}"));
    }
    if !path.rsplit('/').next().is_some_and(|name| name.eq_ignore_ascii_case(expected)) {
        return Err(format!("bone {bone} serial {serial} expected {expected}, got {path}"));
    }
    Ok(path)
}

#[test]
fn socket_program_follows_serial_independent_of_cast_order() {
    let hand = "player/vfx_warlock_hand.particles";
    let blade = "item/vfx_levitating_falchion_objectfx.particles";
    let casts = [(27, blade), (9, "unrelated"), (14, hand)];
    assert_eq!(socket_program(HAND, 3, 14, casts).unwrap(), hand);
    assert_eq!(socket_program(BLADE, 8, 27, casts).unwrap(), blade);
    let swapped = [(14, blade), (27, hand)];
    assert!(socket_program(HAND, 3, 14, swapped).is_err());
    assert!(socket_program(BLADE, 8, 27, swapped).is_err());
    assert!(socket_program(HAND, 3, 14, [(27, hand)]).is_err());
    assert!(socket_program(HAND, 3, 14, [(14, hand), (14, blade)]).is_err());
    assert!(socket_program(HAND, 3, 14, [(14, "other_vfx_warlock_hand.particles")]).is_err());
}

fn check_pose(host: &FrontendScene) -> Result<(), String> {
    let heroes = host.scene.frontend.as_ref().ok_or("missing selection heroes")?;
    let slot = &heroes.stages[0][0];
    let sword = super::visible_weapon(heroes, slot).ok_or("missing visible Warlock weapon")?;
    let actor = slot.own.as_ref().unwrap_or(&heroes.looks[slot.look].1);
    let set = actor.set();
    let key = actor.pose_key_now().map_err(|e| e.to_string())?;
    let pose = set.pose_matrices_key(&key).map_err(|e| e.to_string())?;
    let world = actor_world(set.root_rotation, actor.yaw(), actor.at()).map_err(|e| e.to_string())?;
    let hand = set.bone_index("R_Wrist_END").ok_or("missing wrist")?;
    let socket = set.bone_index(sword.socket).ok_or("missing sword socket")?;
    let wrist = multiply(&pose.world[hand], &world);
    let grip = multiply(&multiply(&sword.local, &pose.world[socket]), &world);
    let dy = grip[13] - wrist[13];
    println!("grip={:?} wrist={:?} dy={dy}", &grip[12..15], &wrist[12..15]);
    if !dy.is_finite() || dy <= 0. {
        return Err("sword grip is not above wrist".into());
    }
    if crate::warlock_gpu::fresnel_enabled() && set.warlock_effects.is_none() {
        return Err("Warlock actor missing decoded WarlockEffectsDefinitionComponent".into());
    }
    if crate::warlock_gpu::outline_enabled() {
        if host.scene.warlock_outline_withheld || host.scene.warlock_outline.is_none() {
            return Err(format!(
                "Warlock outline pass not active (initialized={}, withheld={})",
                host.scene.warlock_outline.is_some(),
                host.scene.warlock_outline_withheld
            ));
        }
        if heroes.warlock_outline_info().is_none() {
            return Err("Warlock outline info missing for staged falchion".into());
        }
    }
    let fx = &host.hero_fx.warlock;
    if !super::super::on() {
        return if fx.live.is_empty() { Ok(()) } else { Err("unexpected control effects".into()) };
    }
    if fx.live.len() != 2 || fx.live[0].serial == fx.live[1].serial {
        return Err(format!("expected two distinct Warlock attachments, got {}", fx.live.len()));
    }
    if hand == socket {
        return Err("wrist and sword resolved to the same bone".into());
    }
    for (program, bone, expected) in [(HAND, hand, wrist), (BLADE, socket, grip)] {
        let live = fx.live.iter().find(|a| a.bone == bone).ok_or_else(|| format!("missing attachment {bone}"))?;
        let path = socket_program(program, bone, live.serial,
            host.scene.p_streamer.casts.iter().map(|cast| (cast.serial(), cast.report.program.as_str())))?;
        if !fx.effects.contains_key(path) {
            return Err(format!("uncached live program {path} at bone {bone}"));
        }
        let actual = *live.world.lock().map_err(|_| "attachment lock poisoned")?;
        println!("{path} serial={} bone={bone} position={:?}", live.serial, &actual[12..15]);
        if actual != expected {
            return Err(format!("stale transform at bone {bone}"));
        }
    }
    Ok(())
}

// Only after the last readback: re-stage each attachment separately so
// unrelated scenery cannot mask a missing record in the aggregate draw count.
// This uses the scene's existing GPU records and never submits a second image.
fn check_gpu_records(host: &mut FrontendScene) -> Result<(), String> {
    if !super::super::on() { return Ok(()) }
    let stage = &host.stages[host.active];
    let camera = stage.camera.frame(stage.t, stage.near, host.started.elapsed().as_secs_f32());
    let scene = &mut host.scene;
    let _ = scene.join_particles();
    let streamer = &mut *scene.p_streamer;
    let mut errors = Vec::new();
    for live in &host.hero_fx.warlock.live {
        let cast = streamer.casts.iter_mut().find(|c| c.serial() == live.serial).ok_or("missing cast")?;
        let parts = cast.draw(&streamer.catalogue).ok_or("missing cast program")?;
        let mut draws = Vec::new();
        for (instance, records) in parts {
            let serial = instance.serial;
            let shown = streamer.instances.get(&serial).ok_or("attachment absent from selection")?;
            if !crate::map_particles::visible(&shown.world_bounds, &camera.view, &camera.projection) {
                return Err(format!("attachment {serial} outside the selected view"));
            }
            draws.extend(records.into_iter().map(|(record, data)| crate::map_particles::ParticleDraw {
                instance: serial, record, frame: cast.report.live_ticks, data: Some(data),
            }));
        }
        let name = cast.report.program.clone();
        if draws.is_empty() {
            errors.push(format!("{name}: no live draw records at final capture"));
            continue;
        }
        let stats = scene.p_gpu.update(&scene.dev.device, &scene.dev.queue, streamer, &draws,
            &camera.view, &camera.projection).map_err(|e| e.to_string())?;
        let line = format!("{name}: selected {} withheld {} refused {} zero-area {}",
            draws.len(), stats.withheld_draws, stats.refused_draws, stats.zero_area_draws);
        println!("{line}");
        if stats.withheld_draws != 0 || stats.refused_draws != 0 || stats.zero_area_draws >= draws.len() {
            errors.push(line);
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(errors.join(", ")) }
}

#[test]
#[ignore = "installed Windows DX12 selection capture under gpu_run"]
fn installed_warlock_confirmed_selection() -> Result<(), String> {
    let root = PathBuf::from(std::env::var_os("D2R_ROOT").ok_or("set D2R_ROOT")?);
    let out = PathBuf::from(std::env::var_os("D2R_WARLOCK_OUT").ok_or("set D2R_WARLOCK_OUT")?);
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let mut source = d2r_assets::source::ExtractedFolder::new(d2r_assets::gamefiles::require().mirror())
        .map_err(|e| e.to_string())?;
    let items = Items::load(&mut source)?;
    let worn = vec![("flc".to_owned(), "rarm".to_owned())];
    let gfx = items.worn_components(&worn)?;
    assert_ne!(gfx, [0xff; 11]);
    let live: [LiveColored; 1] = [("Warlock".into(), "Warlock".into(), gfx, [0xff; 11], vec![], 0)];
    let (stages, shots) = stage_specs_lobby_confirmed(&root, true, false, false, &live, &[worn])?;
    assert_eq!(shots, vec![("select-warlock".to_owned(), 0, Some(0))]);
    let hero = &stages[0].heroes[0].hero;
    assert_eq!(hero.family, "1hs");
    assert!(hero.selected.is_none());
    let sword = hero.items.iter().find(|i| i.slot == 5).ok_or("missing sword")?;
    assert_eq!(sword.unit, items.unit_path("flc")?);
    println!("{} {} {}", hero.clip, sword.unit, sword.socket);
    let mut host = FrontendScene::open(root, "dx12", SIZE, &stages)?;
    let result = (|| -> Result<(), String> {
        host.select(0, Some(0))?;
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut ready = None;
        let mut errors = Vec::new();
        for ms in [3000, 3250, 3500, 3750] {
            loop {
                let r = host.frame(&mut |_, _, _, _| {})?;
                if Instant::now() > deadline || std::env::var_os("D2R_STOP_FILE").is_some_and(|p| Path::new(&p).exists()) {
                    return Err(format!("capture stopped or timed out: {}", r.state));
                }
                if r.resident && host.tint_ready() && ready.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(ms) {
                    break;
                }
            }
            capture(&mut host, &out.join(format!("select-warlock-{ms}.png")))?;
            if let Err(e) = check_pose(&host) {
                errors.push(format!("{ms} ms: {e}"));
            }
        }
        if let Err(e) = check_gpu_records(&mut host) {
            errors.push(e);
        }
        if errors.is_empty() { Ok(()) } else { Err(errors.join(", ")) }
    })();
    let closed = host.close();
    result.and(closed)
}
