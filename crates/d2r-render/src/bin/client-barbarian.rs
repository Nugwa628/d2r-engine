//! barb batch (CL1.barbarian): every installed Barbarian skill (126..=155) through the connected client's host
//! path, headless 1920x1080, one launch.
//!
//! Opens `WorldScene` as d2r-client does. The local hero is a Barbarian (class 4) drawn by the other player path
//! (`client::equip`) with the worn items d2r-client would report (`set_local_worn`). Each skill goes through
//! `player_cast_with_fcr` exactly as `presentation::window::world_host::feed_casts` hands it over, including
//! the current local War Cry owner. No server: this checks the presentation (equipped clip, release, particle
//! programs, rings), not mana, hits, states or movement. Passive rows are cast too: the host must present nothing.
//!
//!     client-barbarian --root <installed root> --out <dir> [--seed N] [--level 1] [--skills 126,130,...]
//!         [--worn axe,axe] [--prepare] [--strip-ms 66 [--strip-span-ms 1600]]
//!
//! move `--strip-ms N`: the motion strip. Each skill runs at a fixed 1/60 s frame step (`set_fixed_dt`) and a
//! frame is dumped every N ms of that frame time for `--strip-span-ms` after the cast call, independent of the wall
//! clock (the dump's read-back and PNG write stall the wall clock, not the drawn time). PNGs are written on threads.
//!
//! Output: `<out>/<id>-<name>-<ms>.png` and `<out>/index.json` (per skill: result, clips seen, busy, frames).
//! Exit 0 when the world opened and the hero was drawn (per-skill verdicts are in the index), 1 on a setup error.

#[cfg(all(windows, feature = "map-viewer"))]
fn main() {
    let code = match imp::run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("client-barbarian: {e}");
            1
        }
    };
    d2r_render::batch_exit::finish("BARB", code)
}

#[cfg(not(all(windows, feature = "map-viewer")))]
fn main() {
    eprintln!("client-barbarian needs Windows and the map-viewer feature");
    std::process::exit(1);
}

#[cfg(all(windows, feature = "map-viewer"))]
mod imp {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use d2r_render::world_frame::{LocalHero, LocalWarCryOwner, PlayerCast, WorldFrameHost, WorldOpenOptions};
    use d2r_render::world_frame::whirlwind::{Assignment, Edge, PoseReceipt, Write};
    use d2r_render::world_frame::warcry_recipients::{Activation, Frame as RecipientFrame, Recipient};

    /// The simulated confirmed state starts this long after the cast call (about the cast marker).
    const SIM_STATE_AT_MS: u64 = 350;
    /// Installed states.txt *ID (host 3.3.93847) of each state skill drawn from confirmed server states.
    fn sim_state(skill: u32) -> Option<u8> {
        if std::env::var("D2R_BARB_SIM_STATES").is_ok_and(|v| v.trim() == "0") {
            return None;
        }
        match skill {
            138 => Some(26), // shout
            149 => Some(32), // battleorders
            155 => Some(51), // battlecommand
            147 => Some(94), // frenzy
            152 => Some(95), // berserk
            _ => None,
        }
    }
    use d2r_render::world_host::client::WorldScene;

    const ME: u32 = 1;
    const BARBARIAN: u8 = 4;
    /// Installed skills.txt rows 126..=155 (charclass bar), active and passive.
    const SKILLS: [(u32, &str); 30] = [
        (126, "bash"), (127, "blade-mastery"), (128, "axe-mastery"), (129, "mace-mastery"), (130, "howl"),
        (131, "find-potion"), (132, "leap"), (133, "double-swing"), (134, "polearm-mastery"), (135, "throwing-mastery"),
        (136, "spear-mastery"), (137, "taunt"), (138, "shout"), (139, "stun"), (140, "double-throw"),
        (141, "increased-stamina"), (142, "find-item"), (143, "leap-attack"), (144, "concentrate"), (145, "iron-skin"),
        (146, "battle-cry"), (147, "frenzy"), (148, "increased-speed"), (149, "battle-orders"), (150, "grim-ward"),
        (151, "whirlwind"), (152, "berserk"), (153, "natural-resistance"), (154, "war-cry"), (155, "battle-command"),
    ];
    /// Passive rows (skills.txt passive): no cast request; `--skills all` still sends them.
    const PASSIVE: [u32; 10] = [127, 128, 129, 134, 135, 136, 141, 145, 148, 153];
    /// Dump times after the cast call (ms), then the spacing to the next skill (one hold under 60 s).
    const DUMPS_MS: [u64; 4] = [200, 450, 800, 1300];
    const SPACING_MS: u64 = 1500;
    /// The strip's fixed frame step (`--strip-ms`).
    const STRIP_DT: f32 = 1. / 60.;
    /// Whirlwind (151): the owner reducer's release edge this long after the admission (batch stand-in for the
    /// server's skill end).
    const SPIN_RELEASE_MS: u64 = 1200;
    const RESET_SETTLE_MS: u64 = 400;
    /// Target: this far from the start point (HD units, +x / +z), about six subtiles.
    const TARGET_OFFSET: [f32; 2] = [10.0, 6.0];

    struct Args {
        root: PathBuf,
        out: PathBuf,
        seed: u32,
        level: String,
        /// The confirmed skill level every cast notes (`--skill-level`); None: level 1.
        skill_level: Option<u8>,
        skills: Vec<(u32, &'static str)>,
        at: [f32; 2],
        hands: Vec<String>,
        prepare: bool,
        /// The motion strip (`--strip-ms`, `--strip-span-ms`).
        strip_ms: Option<u64>,
        strip_span_ms: u64,
    }

    fn args() -> Result<Args, String> {
        let mut a = Args { root: ".".into(), out: "client-barbarian".into(), seed: 0x1300, level: "1".into(), skill_level: None, skills: SKILLS.iter().copied().filter(|(id, _)| !PASSIVE.contains(id)).collect(), at: [-24.0, 24.0], hands: vec!["axe".into(), "axe".into()], prepare: false, strip_ms: None, strip_span_ms: 1600 };
        let mut it = std::env::args().skip(1);
        while let Some(k) = it.next() {
            if k == "--prepare" {
                a.prepare = true;
                continue;
            }
            let mut v = || it.next().ok_or(format!("{k} needs a value"));
            match k.as_str() {
                "--root" => a.root = v()?.into(),
                "--out" => a.out = v()?.into(),
                "--seed" => a.seed = v()?.parse().map_err(|e| format!("--seed: {e}"))?,
                "--level" => a.level = v()?,
                "--strip-ms" => a.strip_ms = Some(v()?.parse().map_err(|e| format!("--strip-ms: {e}"))?),
                "--strip-span-ms" => a.strip_span_ms = v()?.parse().map_err(|e| format!("--strip-span-ms: {e}"))?,
                "--skill-level" => a.skill_level = Some(v()?.parse().map_err(|e| format!("--skill-level: {e}"))?),
                "--worn" => a.hands = v()?.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect(),
                "--skills" => {
                    let want: Vec<u32> = v()?.split(',').map(|s| s.trim().parse::<u32>().map_err(|e| e.to_string())).collect::<Result<_, _>>()?;
                    a.skills = SKILLS.iter().copied().filter(|(id, _)| want.contains(id)).collect();
                }
                "--at" => {
                    let v: Vec<f32> = v()?.split(',').map(|s| s.trim().parse::<f32>().map_err(|e| e.to_string())).collect::<Result<_, _>>()?;
                    a.at = [*v.first().ok_or("--at x,z")?, *v.get(1).ok_or("--at x,z")?];
                }
                _ => return Err(format!("unknown option {k}")),
            }
        }
        Ok(a)
    }

    fn worn(a: &Args) -> Vec<(String, String)> {
        let mut w = vec![("cap".to_string(), "head".to_string()), ("qui".to_string(), "tors".to_string())];
        for (code, loc) in a.hands.iter().zip(["rarm", "larm"]) {
            w.push((code.clone(), loc.to_string()));
        }
        w
    }

    /// The presented output of one frame, read back when asked.
    #[derive(Default)]
    struct Grab {
        want: bool,
        pending: Option<(wgpu::Buffer, u32, u32, u32, wgpu::TextureFormat)>,
        error: Option<String>,
    }

    fn present_into(grab: Rc<RefCell<Grab>>) -> impl FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture) {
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
                label: Some("client-casts readback"),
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

    /// Maps the read-back buffer of the last presented frame and writes it as RGB PNG.
    fn save(grab: &RefCell<Grab>, device: Option<&wgpu::Device>, path: &Path) -> Result<(), String> {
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
            if let Some(d) = device {
                let _ = d.poll(wgpu::PollType::Poll);
            }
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
        // The PNG is encoded on a writer thread ([`join_writers`] before the index is written).
        let path = path.to_path_buf();
        let handle = std::thread::spawn(move || {
            let file = std::fs::File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_compression(png::Compression::Fast);
            enc.write_header().and_then(|mut wr| wr.write_image_data(&rgb)).map_err(|e| format!("{}: {e}", path.display()))
        });
        WRITERS.lock().unwrap().push(handle);
        Ok(())
    }

    static WRITERS: std::sync::Mutex<Vec<std::thread::JoinHandle<Result<(), String>>>> = std::sync::Mutex::new(Vec::new());

    /// Waits for the PNG writer threads; the failed writes.
    fn join_writers() -> Vec<String> {
        let handles = std::mem::take(&mut *WRITERS.lock().unwrap());
        handles.into_iter().filter_map(|h| h.join().map_err(|_| "writer panicked".to_string()).and_then(|r| r).err()).collect()
    }

    type Present<'a> = dyn FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture) + 'a;

    pub fn run() -> Result<i32, String> {
        let a = args()?;
        let t0 = Instant::now();
        let look = worn(&a);
        if a.prepare {
            d2r_assets::gamefiles::init_from_env().map_err(|e| e.0)?;
            for line in d2r_render::world_host::others::prepare(&a.root, &[(BARBARIAN, look.clone())])? {
                println!("BARB prepared {line}");
            }
            // The prepared cast entry (skill plans and packs) on the CPU, so the GPU launch opens it cached.
            let cache = d2r_assets::prepared::Cache::from_env().map_err(|e| e.0)?.ok_or("preparation off (D2R_PREPARED=0)")?;
            let source = d2r_assets::prepared::source_or(vec![std::path::Path::new(&a.root).join(".local/extracted")]);
            let entry = cache.ensure(&d2r_render::map_particles::cast::CastSorc(d2r_render::map_particles::cast::admitted()), source.as_ref()).map_err(|e| e.0)?;
            println!("BARB prepared cast entry {}", entry.dir.display());
            println!("BARB prepared on the CPU {:.1} s", t0.elapsed().as_secs_f32());
            return Ok(0);
        }
        std::fs::create_dir_all(&a.out).map_err(|e| e.to_string())?;
        d2r_assets::gamefiles::init_from_env().map_err(|e| e.0)?;
        let mut early = d2r_render::world_host::others::Others::new(a.root.clone());
        early.prewarm(BARBARIAN, &look);
        let grab = Rc::new(RefCell::new(Grab::default()));
        let mut present = present_into(grab.clone());
        let present: &mut Present<'_> = &mut present;
        let mut frames = 0u64;
        let mut host = WorldScene::open(WorldOpenOptions {
            root: a.root.clone(),
            extent: [1920, 1080],
            backend: "dx12".into(),
            seed: a.seed,
            level: a.level.clone(),
            difficulty: "0".into(),
        })?;
        let plan = d2r_render::world_host::generated::plan_start().ok_or("no plan start")?;
        let start = host.plan_to_act_hd([plan[0] + a.at[0], plan[1] + a.at[1]]);
        host.set_focus(start);
        host.install_others(early);
        host.set_local_hero(Some(LocalHero { player: ME, class: BARBARIAN, ground_hd: start }));
        host.player_class(BARBARIAN);
        host.set_local_worn(Some(look.clone()));
        let owner = LocalWarCryOwner { player: ME, assignment: 1 };
        host.set_local_war_cry_owner(Some(owner));
        let spin_owner = Assignment { connection: 1, world: 1, player: ME, assignment: 1, placement: 1 };
        host.set_whirlwind_owner(Some(spin_owner));
        println!("BARB open level {} {:.1} s, start HD [{:.1}, {:.1}], worn {look:?}", a.level, t0.elapsed().as_secs_f32(), start[0], start[1]);
        let deadline = Instant::now() + Duration::from_secs(240);
        loop {
            frames += 1;
            host.frame(&mut *present)?;
            let (_, actions) = host.equip_ready();
            if host.resident() && host.player_ready() && host.other_clip(ME).is_some() && actions {
                break;
            }
            if Instant::now() > deadline {
                return Err(format!("resident {} ready {} clip {:?} actions {actions} after 240 s", host.resident(), host.player_ready(), host.other_clip(ME)));
            }
        }
        println!("BARB hero drawn {:.1} s after {frames} frames, look {:?}", t0.elapsed().as_secs_f32(), host.other_look(ME));
        let settle = Instant::now();
        while settle.elapsed() < Duration::from_millis(1200) {
            frames += 1;
            host.frame(&mut *present)?;
        }
        let device = host.device().clone();
        grab.borrow_mut().want = true;
        frames += 1;
        host.frame(&mut *present)?;
        save(&grab, Some(&device), &a.out.join("000-idle.png"))?;
        let target = [start[0] + TARGET_OFFSET[0], start[1] + TARGET_OFFSET[1]];
        let mut rows = Vec::new();
        for (id, name) in &a.skills {
            let reset = host.reset_casts();
            let calm = Instant::now();
            while calm.elapsed() < Duration::from_millis(RESET_SETTLE_MS) || host.player_busy() {
                frames += 1;
                host.frame(&mut *present)?;
                if calm.elapsed() > Duration::from_secs(5) {
                    break;
                }
            }
            let cast_at = Instant::now();
            // Whirlwind: the fitted owner binding exactly as feed_casts hands it over (write, then admit / release).
            let spin = (*id == 151).then(|| host.fitted_whirlwind().map(|r| (Write { owner: spin_owner, ordinal: 1 + 3 * *id as u64 }, r))).flatten();
            let cast = PlayerCast { skill: *id, target_xz: target };
            d2r_render::world_frame::note_local_skill_level(*id, a.skill_level);
            let result = if spin.is_some() || *id == 151 {
                println!("BARB whirlwind fitted resident {:?}", spin.map(|s| s.1));
                host.player_cast_with_owner(cast, None, false, Some(owner), spin)
            } else {
                host.player_cast_with_fcr(cast, None, false, Some(owner))
            };
            if let Some((write, _)) = spin {
                host.whirlwind_receipt(PoseReceipt { write, ordinal: write.ordinal + 1, edge: Edge::Admit });
            }
            let mut released = spin.is_none();
            // The release clock starts after the first frame of the cast returns (that frame can stall on
            // program warm-up; a wall clock from the cast call released the whirl after 0.13 s of actor time).
            let mut spin_clock: Option<Instant> = None;
            let mut dumped = Vec::new();
            let mut errors = Vec::new();
            let mut clips = std::collections::BTreeSet::new();
            let mut busy_seen = false;
            let mut next = 0;
            // The strip's drawn clock (fixed 1/60 s frames) or the wall clock.
            if a.strip_ms.is_some() {
                host.set_fixed_dt(Some(STRIP_DT));
            }
            let mut cast_frames = 0u64;
            let clock = |cast_frames: u64| match a.strip_ms {
                Some(_) => (cast_frames as f64 * f64::from(STRIP_DT) * 1000.).round() as u64,
                None => cast_at.elapsed().as_millis() as u64,
            };
            let dump_at = |next: usize| match a.strip_ms {
                Some(step) => Some(next as u64 * step).filter(|ms| *ms < a.strip_span_ms),
                None => DUMPS_MS.get(next).copied(),
            };
            let span = if a.strip_ms.is_some() { a.strip_span_ms } else { SPACING_MS };
            while clock(cast_frames) < span || dump_at(next).is_some() {
                let due = dump_at(next).is_some_and(|ms| clock(cast_frames) >= ms);
                if due {
                    grab.borrow_mut().want = true;
                }
                frames += 1;
                // A SIMULATED confirmed server state (batch stand-in, no server) for the state skills, from
                // the cast marker on: the connected client draws these overlays from the server's 0xA7/0xA8 facts
                // through the same recipient drawer. Off with D2R_BARB_SIM_STATES=0.
                let sim = sim_state(*id).filter(|_| cast_at.elapsed() >= Duration::from_millis(SIM_STATE_AT_MS));
                let active: Vec<Activation> = sim.map(|state| Activation { recipient: Recipient::Local { id: ME, assignment: 1 }, state: state.into(), revision: 1 }).into_iter().collect();
                host.frame_with_warcry_recipients(&mut *present, None, Some(RecipientFrame { active: &active, local: Some((ME, 1)), peers_current: true, warlock: None }), None)?;
                busy_seen |= host.player_busy();
                let spin_since = *spin_clock.get_or_insert_with(Instant::now);
                if !released && spin_since.elapsed() >= Duration::from_millis(SPIN_RELEASE_MS) {
                    let (write, _) = spin.unwrap();
                    host.whirlwind_receipt(PoseReceipt { write, ordinal: write.ordinal + 2, edge: Edge::Release });
                    released = true;
                }
                if let Some((clip, moving, standing, _, _)) = host.other_clip(ME) {
                    if clip != moving && clip != standing {
                        clips.insert(clip);
                    }
                }
                cast_frames += 1;
                if due {
                    let ms = clock(cast_frames - 1);
                    let path = a.out.join(format!("{id}-{name}-{:04}.png", dump_at(next).unwrap_or(ms)));
                    match save(&grab, Some(&device), &path) {
                        Ok(()) => dumped.push(serde_json::json!({"file": path.file_name().unwrap().to_string_lossy(), "ms": ms})),
                        Err(e) => errors.push(e),
                    }
                    next += 1;
                }
            }
            host.set_fixed_dt(None);
            println!("BARB skill {id} {name}: {} busy={busy_seen} clips={clips:?} frames={}", match &result { Ok(()) => "presented".to_string(), Err(e) => format!("REFUSED {e}") }, dumped.len());
            rows.push(serde_json::json!({"skill": id, "name": name, "reset": reset, "refused": result.as_ref().err(), "busy": busy_seen, "clips": clips, "frames": dumped, "errors": errors}));
        }
        let index = serde_json::json!({"seed": a.seed, "level": a.level, "extent": [1920, 1080], "worn": look, "target_hd": target, "start_hd": start,
            "frames_total": frames, "seconds": t0.elapsed().as_secs_f32(), "skills": rows});
        for e in join_writers() {
            eprintln!("BARB PNG write failed: {e}");
        }
        std::fs::write(a.out.join("index.json"), serde_json::to_vec_pretty(&index).unwrap()).map_err(|e| e.to_string())?;
        println!("BARB done {:.1} s, {} skills, {frames} frames", t0.elapsed().as_secs_f32(), a.skills.len());
        Ok(0)
    }
}
