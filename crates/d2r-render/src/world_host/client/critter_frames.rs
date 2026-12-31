//! ui-critter GPU frames: an ambient critter of Lut Gholein takes off when the hero
//! steps next to it, drawn through the connected client host (`WorldScene`), headless at 1920x1080.
//!
//! `D2R_CRITTER_FRAMES=<dir>` runs it (skipped otherwise). In one launch the same world opens twice with a fixed
//! 1/25 s frame step: `before` draws every mode's own clip name (`ambient_critters::set_drawn_clip(Some(false))`),
//! `after` the HD state machine binding (`Skill1` -> `run` for `bug` and `chicken`). The critter placement and AI are
//! seeded, so both runs see the same critter at the same place. Per run: the hero waits 12 HD from the nearest
//! critter of the kind, then stands 4 HD from it; every frame of the next `FRAMES` is written as
//! `<dir>/<mode>-<nn>.png` with the critter's mode and drawn clip in `<dir>/index.json`.
//!
//! Optional: `D2R_CRITTER_SEED` (default 688935003), `D2R_CRITTER_KIND` (default `bug`),
//! `D2R_CRITTER_LEVEL` (default `40`, Lut Gholein), `D2R_CRITTER_INSTALL` (the installed D2R folder).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::WorldScene;
use crate::world_frame::{LocalHero, Present, WorldFrameHost, WorldOpenOptions};
use crate::world_host::ambient_critters as critters;

/// The critters' own frame step (25 game frames per second).
const DT: f32 = 1.0 / 25.0;
/// Frames written after the hero steps next to the critter (2.4 s).
const FRAMES: usize = 60;
/// Frames run before the first look (the critters around the start place and the kinds load).
const SETTLE: usize = 150;

#[derive(Default)]
struct Grab {
    want: bool,
    pending: Option<(wgpu::Buffer, u32, u32, u32, wgpu::TextureFormat)>,
    error: Option<String>,
}

fn present_into(grab: std::rc::Rc<std::cell::RefCell<Grab>>) -> impl FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture) {
    move |device, _queue, encoder, texture| {
        let mut g = grab.borrow_mut();
        if !g.want {
            return;
        }
        g.want = false;
        if !texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
            g.error = Some(format!("output texture has no COPY_SRC ({:?})", texture.usage()));
            return;
        }
        let (w, h) = (texture.width(), texture.height());
        let row = (w * 4).div_ceil(256) * 256;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("critter_frames readback"),
            size: u64::from(row) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        g.pending = Some((buffer, w, h, row, texture.format()));
    }
}

fn save(grab: &std::cell::RefCell<Grab>, device: &wgpu::Device, path: &Path) -> Result<(), String> {
    let mut g = grab.borrow_mut();
    if let Some(e) = g.error.take() {
        return Err(e);
    }
    let (buffer, w, h, row, format) = g.pending.take().ok_or("no frame was presented")?;
    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let _ = device.poll(wgpu::PollType::Poll);
        match rx.try_recv() {
            Ok(r) => {
                r.map_err(|e| e.to_string())?;
                break;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(2)),
            Err(e) => return Err(format!("readback map: {e:?}")),
        }
    }
    let data = slice.get_mapped_range().map_err(|e| format!("read-back range: {e:?}"))?;
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        let line = &data[(y * row) as usize..][..(w * 4) as usize];
        for px in line.chunks_exact(4) {
            let p = [px[0], px[1], px[2], px[3]];
            match format {
                wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => rgb.extend([p[0], p[1], p[2]]),
                wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => rgb.extend([p[2], p[1], p[0]]),
                wgpu::TextureFormat::Rgb10a2Unorm => {
                    let v = u32::from_le_bytes(p);
                    rgb.extend([(v & 1023) >> 2, ((v >> 10) & 1023) >> 2, ((v >> 20) & 1023) >> 2].map(|c| c as u8));
                }
                f => return Err(format!("output format {f:?} not supported by the dump")),
            }
        }
    }
    drop(data);
    buffer.unmap();
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut wr| wr.write_image_data(&rgb)).map_err(|e| e.to_string())
}

fn env_or(k: &str, d: &str) -> String {
    std::env::var(k).ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| d.to_owned())
}

/// Hero and camera at `plan` (plan HD).
fn place(host: &mut WorldScene, plan: [f32; 2]) {
    let act = host.plan_to_act_hd(plan);
    host.set_focus(act);
    host.set_local_hero(Some(LocalHero { player: 1, class: 1, ground_hd: act }));
}

fn frames(host: &mut WorldScene, present: &mut Present<'_>, n: usize) -> Result<(), String> {
    for _ in 0..n {
        host.frame(present)?;
    }
    Ok(())
}

fn row(id: Option<u32>, kind: &str, near: [f32; 2]) -> Option<critters::CritterProbe> {
    let rows = critters::critter_probe_rows();
    match id {
        Some(id) => rows.into_iter().find(|r| r.id == id),
        None => rows
            .into_iter()
            .filter(|r| r.monstats == kind && r.mode != "death" && r.mode != "dead")
            .min_by(|a, b| {
                let d = |r: &critters::CritterProbe| (r.pos[0] - near[0]).powi(2) + (r.pos[1] - near[1]).powi(2);
                d(a).total_cmp(&d(b))
            }),
    }
}

fn run(out: &Path) -> Result<serde_json::Value, String> {
    let install = PathBuf::from(env_or("D2R_CRITTER_INSTALL", "C:/Program Files (x86)/Diablo II Resurrected"));
    let seed: u32 = env_or("D2R_CRITTER_SEED", "688935003").parse().map_err(|e| format!("seed: {e}"))?;
    let kind = env_or("D2R_CRITTER_KIND", "bug");
    let level = env_or("D2R_CRITTER_LEVEL", "40");
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let grab = std::rc::Rc::new(std::cell::RefCell::new(Grab::default()));
    let mut present = present_into(grab.clone());
    let mut runs = vec![];
    let mut chosen: Option<u32> = None;
    for (mode, drawn) in [("before", false), ("after", true)] {
        critters::set_drawn_clip(Some(drawn));
        critters::critter_probe(true);
        let t0 = Instant::now();
        let mut host = WorldScene::open(WorldOpenOptions { root: install.clone(), extent: [1920, 1080], backend: "dx12".into(), seed, level: level.clone(), difficulty: "0".into() })?;
        host.set_fixed_dt(Some(DT));
        let installed = host.install_monsters(&[], 16)?;
        let start = crate::world_host::generated::plan_start().ok_or("no plan start")?;
        place(&mut host, start);
        let w = Instant::now();
        host.frame(&mut present)?;
        while !host.resident() && w.elapsed() < Duration::from_secs(60) {
            host.frame(&mut present)?;
        }
        frames(&mut host, &mut present, SETTLE)?;
        let all = critters::critter_probe_rows();
        let first = row(chosen, &kind, start).ok_or_else(|| format!("{mode}: no {kind} among {} critters of level {level} seed {seed}", all.len()))?;
        chosen = Some(first.id);
        // Wait 12 HD (6 sub-tiles) away: outside the flee distance (4 sub-tiles), the critter places and loads.
        place(&mut host, [first.pos[0] + 12.0, first.pos[1]]);
        frames(&mut host, &mut present, 100)?;
        let before_step = row(chosen, &kind, start).ok_or("the critter left the probe")?;
        let p = before_step.pos;
        place(&mut host, [p[0] + 4.0, p[1]]);
        let mut seq = vec![];
        for n in 0..FRAMES {
            grab.borrow_mut().want = true;
            host.frame(&mut present)?;
            let device = host.device().clone();
            let path = out.join(format!("{mode}-{n:02}.png"));
            save(&grab, &device, &path)?;
            let r = row(chosen, &kind, start);
            seq.push(serde_json::json!({
                "frame": n,
                "png": path.file_name().map(|f| f.to_string_lossy().into_owned()),
                "mode": r.as_ref().map(|r| r.mode),
                "drawn": r.as_ref().and_then(|r| r.drawn),
                "staged": r.as_ref().map(|r| r.staged),
                "pos": r.as_ref().map(|r| r.pos),
            }));
        }
        let modes: Vec<&str> = seq.iter().filter_map(|s| s["mode"].as_str()).collect();
        let drawn_clips: Vec<String> = seq.iter().filter_map(|s| s["drawn"].as_str().map(str::to_owned)).collect();
        println!(
            "CRITTER {mode}: {kind} id {} at [{:.1}, {:.1}], hero at [{:.1}, {:.1}]; skill1 frames {}; drawn override frames {} ({:?}); open+run {:.1} s; monsters {:?}",
            first.id,
            p[0],
            p[1],
            p[0] + 4.0,
            p[1],
            modes.iter().filter(|m| **m == "skill1").count(),
            drawn_clips.len(),
            drawn_clips.first(),
            t0.elapsed().as_secs_f32(),
            installed.notes,
        );
        runs.push(serde_json::json!({"mode": mode, "draws_binding": drawn, "critter": first.id, "kind": kind, "pos": p, "hero": [p[0] + 4.0, p[1]], "frames": seq}));
        critters::critter_probe(false);
        host.close()?;
    }
    critters::set_drawn_clip(None);
    Ok(serde_json::json!({"seed": seed, "level": level, "extent": [1920, 1080], "dt": DT, "runs": runs}))
}

#[test]
#[ignore = "GPU: opens Lut Gholein headless from the installed game and writes frames to D2R_CRITTER_FRAMES"]
fn critter_take_off_frames() {
    let Some(out) = std::env::var_os("D2R_CRITTER_FRAMES").map(PathBuf::from) else {
        eprintln!("critter_take_off_frames: D2R_CRITTER_FRAMES not set, skipped");
        return;
    };
    // The client exe runs with a 64 MB main stack (editbin): the world opens on a thread of that size.
    let index = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn({
            let out = out.clone();
            move || run(&out)
        })
        .expect("world thread")
        .join()
        .expect("world thread panicked")
        .expect("critter frames");
    std::fs::write(out.join("index.json"), serde_json::to_vec_pretty(&index).unwrap()).expect("index.json");
    let runs = index["runs"].as_array().unwrap();
    for r in runs {
        let skill1 = r["frames"].as_array().unwrap().iter().filter(|f| f["mode"] == "skill1").count();
        assert!(skill1 > 0, "{}: the critter took off (skill1) within {FRAMES} frames", r["mode"]);
    }
    let after = &runs[1]["frames"];
    assert!(
        after.as_array().unwrap().iter().any(|f| f["mode"] == "skill1" && f["drawn"] == "run"),
        "after: the take-off draws the bound clip `run`"
    );
    assert!(runs[0]["frames"].as_array().unwrap().iter().all(|f| f["drawn"].is_null()), "before: the mode's own clip");
}

include!("loot_pillar_frames.rs");
include!("crystal_sword_frames.rs");
include!("lantern_frames.rs");
