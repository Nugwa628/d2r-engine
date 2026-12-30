//! clientsorc batch: every Sorceress cast through the connected client host path, headless, one launch.
//!
//! Opens `WorldScene` as d2r-client does (`world_host::open_request`), sends the 0x59 class (Sorceress),
//! waits for the avatar, then presents each active Sorceress skill through `player_cast` toward a fixed ground
//! point and dumps the presented output texture at fixed times after the cast. No server: this checks the
//! presentation path only (avatar clip, release, particle programs, sounds), not mana, hits or states.
//!
//!     client-casts --root <installed root> --out <dir> [--seed N] [--level 1] [--skills 36,38,...] [--reopen 1,1,3]
//!
//! `--reopen <levels>`: the world of `--level` gets ready (avatar, `00-idle.png`), is closed and the world of each
//! listed level opens in turn in the same process, as the window reopens after a waypoint or a town portal
//! (`world_host::reopen_world`); the casts then run in the last world (`01-reopen-idle.png`, `02-reopen-idle.png`
//! ... first). `--level 1 --reopen 1,1,3` covers the same-plan reopen, a repeated one and a plan change.
//!
//! `--hold <ids>` (`--hold-ms N`, default 1500): those skills keep the client's held cast for N ms after the press
//! (`player_held` every frame at the same target, then none), as d2r-client reports a held repeat skill.
//!
//! Hydra 62: the host draws the heads from the server's hydra units (`hydra`). With no server, the batch plays
//! the server's part (AUTHORED timing, not a server trace): the three `0xAC` at the source offsets around the target
//! at [`HYDRA_SPAWN_MS`], one attack per head at a point beside the target at [`HYDRA_ATTACK_MS`], DEATH at
//! [`HYDRA_END_MS`]. `--no-hydra-server` leaves them out (the heads then never attack).
//!
//! Thunder Storm 57: the strikes are the server's `0xA3` (`skill_event`). The batch plays them too (AUTHORED
//! timing): one strike at [`STORM_STRIKE_MS`] at the target, one beside it (`--no-hydra-server` leaves them out).
//!
//! `--attack <gap_ms>,<count>` (melee, `--worn <code>` default `sst`, `--attack-dumps <ms,...>` default `150,500`):
//! the hero wears that right-hand weapon (`set_local_worn`, as the server's worn list), waits for the weapon class
//! switch, then sends Attack (skill 0) every `gap_ms` for `count` swings, as the held left button resends it, and dumps
//! `attack-<n>-<ms>.png` after each swing. The skill list is skipped. With `D2R_ATTACK_LOG=1` the host prints one
//! `melee swing ...` line per press (started / restarted / dropped).
//!
//! `--attack-sweep <code,...>` (melee A1 / IAS scaling; `none` = bare hands; `--attack-ias <n,...>` default 0;
//! the swing count from `--attack`, default 6): one launch walks every worn code and IAS value, measures the presented
//! Attack length against the classic attack cycle and swings at that cycle (`attack_sweep`). `--attack-skill 2`
//! (ZIP 47d: the thrown Fulminating Potion) sends Throw instead and measures its TH clip on the same law.
//!
//! Output: `<out>/<id>-<name>-<ms>.png` (1920x1080) and `<out>/index.json` (one row per skill: presented or the
//! refusal, the dumped frames). Exit 0 when the world opened and every skill was presented; 2 when any was refused.

#[cfg(all(windows, feature = "map-viewer"))]
fn main() {
    // TerminateProcess after the flushed results: no process teardown inside the GPU hold (D2R_BATCH_EXIT=exit restores it).
    // The world open needs the client's stack (d2r-client links /STACK:16777216); the main thread has 1 MB.
    let run = std::thread::Builder::new().name("client-casts".into()).stack_size(16 * 1024 * 1024).spawn(imp::run)
        .map_err(|e| format!("spawn: {e}")).and_then(|h| h.join().map_err(|_| "the batch thread panicked".to_string())).and_then(|r| r);
    let code = match run {
        Ok(code) => code,
        Err(e) => {
            eprintln!("client-casts: {e}");
            1
        }
    };
    d2r_render::batch_exit::finish("CASTS", code)
}

#[cfg(not(all(windows, feature = "map-viewer")))]
fn main() {
    eprintln!("client-casts needs Windows and the map-viewer feature");
    std::process::exit(1);
}

#[cfg(all(windows, feature = "map-viewer"))]
mod imp {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use d2r_render::world_frame::{LocalHero, PlayerCast, WorldFrameHost, WorldOpenOptions};
    use d2r_render::world_host::client::WorldScene;

    /// Active Sorceress skills (installed skills.txt ids; the masteries and Warmth are passive).
    const SKILLS: [(u32, &str); 26] = [
        (36, "fire-bolt"), (38, "charged-bolt"), (39, "ice-bolt"), (40, "frozen-armor"), (41, "inferno"),
        (42, "static-field"), (43, "telekinesis"), (44, "frost-nova"), (45, "ice-blast"), (46, "blaze"),
        (47, "fire-ball"), (48, "nova"), (49, "lightning"), (50, "shiver-armor"), (51, "fire-wall"),
        (52, "enchant"), (53, "chain-lightning"), (54, "teleport"), (55, "glacial-spike"), (56, "meteor"),
        (57, "thunder-storm"), (58, "energy-shield"), (59, "blizzard"), (60, "chilling-armor"), (62, "hydra"),
        (64, "frozen-orb"),
    ];
    /// Dump times after the cast call (ms), then the spacing to the next skill.
    const DUMPS_MS: [u64; 4] = [250, 600, 1100, 1800];
    const SPACING_MS: u64 = 2600;
    /// Frames after the reset: the ended instances' End events and sounds run (`reset`).
    const RESET_SETTLE_MS: u64 = 400;
    /// The batch's stand-in server for Hydra 62 (module note): spawns, attacks, deaths after the cast (ms).
    const HYDRA_SPAWN_MS: u64 = 400;
    const HYDRA_ATTACK_MS: [u64; 3] = [900, 1000, 1100];
    const HYDRA_END_MS: u64 = 2400;
    /// The stand-in server's Thunder Storm strikes after the cast (ms): at the target, then 6 HD beside it.
    const STORM_STRIKE_MS: [u64; 2] = [700, 1300];
    /// Source offsets (x, y) of hydra1..3 (D2MOO SrvDo144) and the HD units per subtile.
    const HYDRA_OFFSETS: [(f32, f32); 3] = [(-1.0, -1.0), (0.0, 0.0), (1.0, -1.0)];
    const HD_PER_SUBTILE: f32 = 2.0;
    /// Target: this far from the start point (HD units, +x / +z), about six subtiles.
    const TARGET_OFFSET: [f32; 2] = [10.0, 6.0];

    struct Args {
        root: PathBuf,
        out: PathBuf,
        seed: u32,
        level: String,
        skills: Vec<(u32, &'static str)>,
        /// Stand this far from the plan start (HD +x / +z): the Rogue Encampment start is under a tent.
        at: [f32; 2],
        /// Close the first world when ready and open these levels in turn in the same process.
        reopen: Vec<String>,
        /// Skills whose button is held for `hold_ms` after the press.
        hold: Vec<u32>,
        hold_ms: u64,
        /// Play the server's hydra units for Hydra 62 (module note).
        hydra_server: bool,
        /// melee: (gap ms, swings) of the Attack cadence; the worn right-hand code; dumps after each swing.
        attack: Option<(u64, u32)>,
        worn: String,
        attack_dumps: Vec<u64>,
        /// melee (Root: A1 / IAS scaling): worn codes (`none` = bare hands) swept in one launch, at these IAS values.
        attack_sweep: Vec<String>,
        /// melee: the skill the sweep sends (0 Attack, A1; 2 Throw, TH).
        attack_skill: u32,
        attack_ias: Vec<i32>,
    }

    fn args() -> Result<Args, String> {
        let mut a = Args { root: ".".into(), out: "client-casts".into(), seed: 0x1300, level: "1".into(), skills: SKILLS.to_vec(), at: [-24.0, 24.0], reopen: Vec::new(), hold: Vec::new(), hold_ms: 1500, hydra_server: true, attack: None, worn: "sst".into(), attack_dumps: vec![150, 500], attack_sweep: Vec::new(), attack_ias: vec![0], attack_skill: 0 };
        let mut it = std::env::args().skip(1);
        while let Some(k) = it.next() {
            let mut v = || it.next().ok_or(format!("{k} needs a value"));
            match k.as_str() {
                "--root" => a.root = v()?.into(),
                "--out" => a.out = v()?.into(),
                "--seed" => a.seed = v()?.parse().map_err(|e| format!("--seed: {e}"))?,
                "--level" => a.level = v()?,
                "--reopen" => a.reopen = v()?.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect(),
                "--hold" => a.hold = v()?.split(',').map(|s| s.trim().parse::<u32>().map_err(|e| e.to_string())).collect::<Result<_, _>>()?,
                "--hold-ms" => a.hold_ms = v()?.parse().map_err(|e| format!("--hold-ms: {e}"))?,
                "--no-hydra-server" => a.hydra_server = false,
                "--attack" => {
                    let v: Vec<u64> = v()?.split(',').map(|s| s.trim().parse::<u64>().map_err(|e| e.to_string())).collect::<Result<_, _>>()?;
                    a.attack = Some((*v.first().ok_or("--attack gap_ms,count")?, *v.get(1).ok_or("--attack gap_ms,count")? as u32));
                }
                "--worn" => a.worn = v()?,
                "--attack-sweep" => a.attack_sweep = v()?.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect(),
                "--attack-skill" => a.attack_skill = v()?.trim().parse::<u32>().map_err(|e| e.to_string())?,
                "--attack-ias" => a.attack_ias = v()?.split(',').map(|s| s.trim().parse::<i32>().map_err(|e| e.to_string())).collect::<Result<_, _>>()?,
                "--attack-dumps" => a.attack_dumps = v()?.split(',').map(|s| s.trim().parse::<u64>().map_err(|e| e.to_string())).collect::<Result<_, _>>()?,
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
        let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().and_then(|mut wr| wr.write_image_data(&rgb)).map_err(|e| e.to_string())
    }

    type Present<'a> = dyn FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture) + 'a;

    fn step(host: &mut WorldScene, present: &mut Present<'_>, frames: &std::cell::Cell<u64>) -> Result<bool, String> {
        frames.set(frames.get() + 1);
        Ok(host.frame(present)?.presented)
    }

    /// Opens `level` as the window does, waits for residency and the avatar, settles and dumps `<tag>-idle.png`.
    /// Returns the host and the start point (act HD).
    fn open_ready(a: &Args, level: &str, tag: &str, t0: Instant, frames: &std::cell::Cell<u64>, grab: &Rc<RefCell<Grab>>, present: &mut Present<'_>) -> Result<(WorldScene, [f32; 2]), String> {
        let mut host = WorldScene::open(WorldOpenOptions {
            root: a.root.clone(),
            extent: [1920, 1080],
            backend: "dx12".into(),
            seed: a.seed,
            level: level.to_owned(),
            difficulty: "0".into(),
        })?;
        let plan = d2r_render::world_host::generated::plan_start().ok_or("no plan start")?;
        // The window feeds act HD (server subtiles through `ground_hd`); the host converts to plan HD.
        let start = host.plan_to_act_hd([plan[0] + a.at[0], plan[1] + a.at[1]]);
        host.set_focus(start);
        // As the window: the confirmed hero of the open world gives the avatar's class and position.
        host.set_local_hero(Some(LocalHero { player: 1, class: 1, ground_hd: start }));
        println!("CASTS open level {level} {:.1} s, start HD [{:.1}, {:.1}]", t0.elapsed().as_secs_f32(), start[0], start[1]);
        // Residency, then the class (0x59) and the avatar.
        let deadline = Instant::now() + Duration::from_secs(240);
        while !host.resident() {
            step(&mut host, present, frames)?;
            if Instant::now() > deadline {
                return Err("the world did not become resident in 240 s".into());
            }
        }
        println!("CASTS resident {:.1} s after {} frames", t0.elapsed().as_secs_f32(), frames.get());
        let probe = PlayerCast { skill: u32::MAX, target_xz: start };
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            step(&mut host, present, frames)?;
            match host.player_cast(probe) {
                // u32::MAX is no skill: the avatar withholds it with one line, which proves it is resident.
                Ok(()) => break,
                Err(e) if e.contains("loading") && Instant::now() < deadline => {}
                Err(e) => return Err(format!("avatar: {e}")),
            }
        }
        // Settle: the idle clip and the ring at the start.
        let settle = Instant::now();
        while settle.elapsed() < Duration::from_millis(1500) {
            step(&mut host, present, frames)?;
        }
        grab.borrow_mut().want = true;
        step(&mut host, present, frames)?;
        let device = host.device().clone();
        save(grab, Some(&device), &a.out.join(format!("{tag}-idle.png")))?;
        println!("CASTS avatar ready {:.1} s", t0.elapsed().as_secs_f32());
        Ok((host, start))
    }

    pub fn run() -> Result<i32, String> {
        let a = args()?;
        std::fs::create_dir_all(&a.out).map_err(|e| e.to_string())?;
        let t0 = Instant::now();
        let grab = Rc::new(RefCell::new(Grab::default()));
        let mut present = present_into(grab.clone());
        let frames = std::cell::Cell::new(0u64);
        let (mut host, mut start) = open_ready(&a, &a.level, "00", t0, &frames, &grab, &mut present)?;
        let mut open_level = a.level.clone();
        for (n, level) in a.reopen.iter().enumerate() {
            // The window's same-process reopen (`world_host::reopen_world`): close, then open the next plan.
            let tc = Instant::now();
            host.close()?;
            println!("CASTS closed level {open_level} in {:.1} s; reopening level {level} ({} of {})", tc.elapsed().as_secs_f32(), n + 1, a.reopen.len());
            (host, start) = open_ready(&a, level, &format!("{:02}-reopen", n + 1), t0, &frames, &grab, &mut present)?;
            open_level = level.clone();
        }
        let device = host.device().clone();
        let target = [start[0] + TARGET_OFFSET[0], start[1] + TARGET_OFFSET[1]];

        if !a.attack_sweep.is_empty() {
            return attack_sweep(&a, &mut host, &mut present, &frames, &grab, &device, target, t0);
        }
        if let Some((gap, count)) = a.attack {
            return attack(&a, &mut host, &mut present, &frames, &grab, &device, target, gap, count, t0);
        }
        let mut rows = Vec::new();
        let mut refused = 0;
        for (id, name) in &a.skills {
            // Clean slate: the previous skill's effects end before this cast, so each frame shows one skill.
            println!("CASTS reset before {id}: {}", host.reset_casts());
            let calm = Instant::now();
            while calm.elapsed() < Duration::from_millis(RESET_SETTLE_MS) {
                step(&mut host, &mut present, &frames)?;
            }
            let cast_at = Instant::now();
            let result = host.player_cast(PlayerCast { skill: *id, target_xz: target });
            let mut dumped = Vec::new();
            let mut errors = Vec::new();
            let mut next = 0;
            let mut busy_seen = false;
            // Until the spacing ends and every dump was taken: a first cast may stall a frame for longer (program
            // preparation), and its dumps then carry their real time.
            let mut longest = Duration::ZERO;
            let mut holding = a.hold.contains(id);
            // The stand-in server's hydra units (Hydra 62): (due ms, event), sent in order.
            let mut hydra: Vec<(u64, d2r_render::world_frame::HydraEvent)> = Vec::new();
            if *id == 62 && a.hydra_server && result.is_ok() {
                use d2r_render::world_frame::HydraEvent as E;
                for (i, (ox, oy)) in HYDRA_OFFSETS.iter().enumerate() {
                    let uid = 0x7001 + i as u32;
                    let at_xz = [target[0] + ox * HD_PER_SUBTILE, target[1] + oy * HD_PER_SUBTILE];
                    hydra.push((HYDRA_SPAWN_MS, E::Spawn { id: uid, species: i as u8, at_xz }));
                    // A point beside the target, as a 0x4D at the path's first point.
                    hydra.push((HYDRA_ATTACK_MS[i], E::Attack { id: uid, aim_xz: Some([target[0] + 12.0, target[1] - 4.0 + 4.0 * i as f32]) }));
                    hydra.push((HYDRA_END_MS, E::End { id: uid, death: true }));
                }
                hydra.sort_by_key(|h| h.0);
            }
            let mut storm: Vec<(u64, d2r_render::world_frame::SkillEvent)> = Vec::new();
            if *id == 57 && a.hydra_server && result.is_ok() {
                for (k, ms) in STORM_STRIKE_MS.iter().enumerate() {
                    let at_xz = [target[0] + 6.0 * k as f32, target[1] - 3.0 * k as f32];
                    storm.push((*ms, d2r_render::world_frame::SkillEvent { skill: 57, param: 0, caster: None, target: Some(0x7101 + k as u32), at_xz: Some(at_xz) }));
                }
            }
            let mut storm_next = 0;
            let mut hydra_next = 0;
            while cast_at.elapsed() < Duration::from_millis(SPACING_MS) || next < DUMPS_MS.len() {
                let frame_at = Instant::now();
                if holding {
                    holding = cast_at.elapsed() < Duration::from_millis(a.hold_ms);
                    host.player_held(holding.then_some(d2r_render::world_frame::PlayerHeld { skill: *id, aim_xz: target }));
                    if !holding {
                        println!("CASTS skill {id} {name}: held released at {} ms", cast_at.elapsed().as_millis());
                    }
                }
                while hydra.get(hydra_next).is_some_and(|h| cast_at.elapsed() >= Duration::from_millis(h.0)) {
                    let (ms, e) = hydra[hydra_next];
                    let line = host.hydra(e);
                    println!("CASTS skill {id} stand-in server at {ms} ms: {e:?}{}", line.map_or(String::new(), |l| format!(" -> {l}")));
                    hydra_next += 1;
                }
                while storm.get(storm_next).is_some_and(|s| cast_at.elapsed() >= Duration::from_millis(s.0)) {
                    let (ms, e) = storm[storm_next];
                    let line = host.skill_event(e);
                    println!("CASTS skill {id} stand-in server at {ms} ms: 0xA3 {e:?}{}", line.map_or(String::new(), |l| format!(" -> {l}")));
                    storm_next += 1;
                }
                let due = DUMPS_MS.get(next).is_some_and(|ms| cast_at.elapsed() >= Duration::from_millis(*ms));
                if due {
                    grab.borrow_mut().want = true;
                }
                step(&mut host, &mut present, &frames)?;
                longest = longest.max(frame_at.elapsed());
                busy_seen |= host.player_busy();
                if due {
                    let ms = cast_at.elapsed().as_millis();
                    let path = a.out.join(format!("{id}-{name}-{:04}.png", DUMPS_MS[next]));
                    match save(&grab, Some(&device), &path) {
                        Ok(()) => dumped.push(serde_json::json!({"file": path.file_name().unwrap().to_string_lossy(), "ms": ms})),
                        Err(e) => errors.push(e),
                    }
                    next += 1;
                }
            }
            if result.is_err() {
                refused += 1;
            }
            println!("CASTS skill {id} {name}: {} busy={busy_seen} frames={} longest frame {} ms {}", if result.is_ok() { "sent" } else { "REFUSED" }, dumped.len(), longest.as_millis(),
                errors.first().map_or(String::new(), |e| format!("dump error: {e}")));
            rows.push(serde_json::json!({"skill": id, "name": name, "refused": result.as_ref().err(), "cast_clip_seen": busy_seen, "longest_frame_ms": longest.as_millis(),
                "frames": dumped, "errors": errors}));
        }
        let index = serde_json::json!({"seed": a.seed, "level": a.level, "reopen": a.reopen, "extent": [1920, 1080], "target_hd": target, "start_hd": start,
            "frames_total": frames.get(), "seconds": t0.elapsed().as_secs_f32(), "skills": rows});
        std::fs::write(a.out.join("index.json"), serde_json::to_vec_pretty(&index).unwrap()).map_err(|e| e.to_string())?;
        println!("CASTS done {:.1} s, {} skills, {refused} refused, {} frames", t0.elapsed().as_secs_f32(), a.skills.len(), frames.get());
        // End here, before the scene drops: its teardown would only lengthen the GPU hold.
        d2r_render::batch_exit::finish("CASTS", if refused == 0 { 0 } else { 2 })
    }

    /// melee (Root: A1 / IAS scaling): installed weapons.txt `code -> (speed, wclass)`.
    fn weapons(root: &Path) -> Result<std::collections::BTreeMap<String, (i32, String)>, String> {
        use d2r_assets::source::AssetSource;
        // The same reader as the host's mode tables (`ModeTables::load`; the game-file cache when `D2R_GAME_FILES` is set).
        let mut src = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted")).map_err(|e| e.to_string())?;
        let bytes = src.read("data/global/excel/weapons.txt").map_err(|e| format!("weapons.txt: {e}"))?;
        let text = String::from_utf8_lossy(bytes.bytes()).into_owned();
        let mut lines = text.lines();
        let head: Vec<&str> = lines.next().ok_or("weapons.txt: empty")?.split('\t').collect();
        let col = |n: &str| head.iter().position(|h| h.eq_ignore_ascii_case(n)).ok_or(format!("weapons.txt: no {n} column"));
        let (code, speed, wclass, two, two_class) = (col("code")?, col("speed")?, col("wclass")?, col("2handed")?, col("2handedwclass")?);
        // A two-handed weapon in a Sorceress's hands draws its `2handedwclass` (one-handed `wclass` is the Barbarian's).
        Ok(lines
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                let c = f.get(code)?.trim();
                let field = |i: usize| f.get(i).map_or("", |v| v.trim());
                let class = if field(two) == "1" && !field(two_class).is_empty() { field(two_class) } else { field(wclass) };
                (!c.is_empty()).then(|| (c.to_owned(), (field(speed).parse().unwrap_or(0), class.to_ascii_lowercase())))
            })
            .collect())
    }

    /// melee (Root: A1 / IAS scaling): for each worn code and IAS, the classic attack rate (SOURCE D2MOO
    /// `UNITS_UpdateAttackAnimRateAndVelocity`: player attackrate 100 - weapons.txt speed + 120 x IAS / (120 + IAS),
    /// clamped 15..175) and its cycle (`ModeTables::attack_timing`). Phase 1: one swing, then the frames until
    /// the avatar's clip releases the gate (the presented length). Phase 2: `count` swings at the classic cycle (the
    /// client's held resend), counting restarted / dropped presses. One process runs one switch state
    /// (`D2R_ATTACK_SCALE`); index.json carries both lengths per case.
    #[allow(clippy::too_many_arguments)]
    fn attack_sweep(a: &Args, host: &mut WorldScene, present: &mut Present<'_>, frames: &std::cell::Cell<u64>, grab: &Rc<RefCell<Grab>>, device: &wgpu::Device, target: [f32; 2], t0: Instant) -> Result<i32, String> {
        let weapons = weapons(&a.root)?;
        let modes = d2r_render::attack::ModeTables::load(&a.root.join(".local/extracted"))?;
        let scale = d2r_render::attack::attack_scale_on();
        const HZ: u64 = 60;
        const SORCERESS: u8 = 1;
        let count = a.attack.map_or(6, |(_, c)| c);
        let mut cases = Vec::new();
        let mut failed = 0;
        let mut longest = Duration::ZERO;
        let mut sim = 0u64;
        fn tick(host: &mut WorldScene, present: &mut Present<'_>, frames: &std::cell::Cell<u64>, sim: &mut u64, longest: &mut Duration) -> Result<(), String> {
            let f = Instant::now();
            step(host, present, frames)?;
            *longest = (*longest).max(f.elapsed());
            *sim += 1;
            Ok(())
        }
        for code in &a.attack_sweep {
            let (speed, want) = if code == "none" { (0, "hth".to_owned()) } else { weapons.get(code).cloned().ok_or(format!("weapons.txt: no code {code}"))? };
            host.set_fixed_dt(None);
            host.set_local_worn(Some(if code == "none" { Vec::new() } else { vec![(code.clone(), "rarm".into())] }));
            // The connected client hands the confirmed hand items to the missile ports (play.rs check_cast_equipment,
            // `double_throw::set_arms`); this test stands in for it (Throw reads the held potion from it).
            d2r_render::classfx::double_throw::set_arms((code != "none").then_some(code.as_str()), None);
            let wait = Instant::now();
            while d2r_render::weaponcast::weapon_class().token() != want && wait.elapsed() < Duration::from_secs(30) {
                step(host, present, frames)?;
            }
            let family = d2r_render::weaponcast::weapon_class().token();
            println!("CASTS sweep worn {code} (speed {speed}, wclass {want}): weapon class {family} after {} ms", wait.elapsed().as_millis());
            let settle = Instant::now();
            while settle.elapsed() < Duration::from_millis(800) || host.player_busy() {
                step(host, present, frames)?;
                if settle.elapsed() > Duration::from_secs(10) {
                    break;
                }
            }
            host.set_fixed_dt(Some(1.0 / HZ as f32));
            for &ias in &a.attack_ias {
                let diminished = if ias > 0 { 120 * ias / (120 + ias) } else { 0 };
                let rates = d2r_render::attack::AttackRates { attack: (100 - speed + diminished) as i32, ..Default::default() };
                d2r_render::attack::note_local_attack_rate(Some(rates));
                let rate = rates.attack_pct();
                let mode = if a.attack_skill == d2r_render::attack::THROW { d2r_render::attack::THROW_MODE } else { d2r_render::attack::ATTACK_MODE };
                let timing = modes.mode_timing(SORCERESS, mode, family, rate);
                let gap_ms = timing.as_ref().map_or(800, |t| u64::from(t.cycle_ticks) * 40);
                let gap_frames = ((gap_ms * HZ + 500) / 1000).max(1);
                // Phase 1: the presented length of one swing.
                let start = sim;
                let sent = host.player_cast(PlayerCast { skill: a.attack_skill, target_xz: target });
                tick(host, present, frames, &mut sim, &mut longest)?;
                let mut dumped = Vec::new();
                let dump_at: Vec<u64> = timing.as_ref().map_or(vec![(400 * HZ) / 1000], |t| vec![((t.action_s * HZ as f32).round() as u64).max(1), ((t.cycle_s * 0.9 * HZ as f32).round() as u64).max(2)]);
                while host.player_busy() && sim - start < 5 * HZ {
                    if dump_at.contains(&(sim - start)) {
                        grab.borrow_mut().want = true;
                        tick(host, present, frames, &mut sim, &mut longest)?;
                        let path = a.out.join(format!("sweep-{code}-ias{ias}-{:04}ms.png", (sim - start) * 1000 / HZ));
                        match save(grab, Some(device), &path) {
                            Ok(()) => dumped.push(path.file_name().unwrap().to_string_lossy().into_owned()),
                            Err(e) => println!("CASTS sweep dump error: {e}"),
                        }
                        continue;
                    }
                    tick(host, present, frames, &mut sim, &mut longest)?;
                }
                let held_s = (sim - start) as f32 / HZ as f32;
                let rest = sim + HZ / 2;
                // Throw (skill 2): the potion lands after the clip ends, so two more dumps 0.40 s and 0.56 s after the
                // action show the range-end explosion.
                let late: Vec<u64> = match (&timing, a.attack_skill == d2r_render::attack::THROW) {
                    (Some(t), true) => [0.40f32, 0.56].iter().map(|d| ((t.action_s + d) * HZ as f32).round() as u64).collect(),
                    _ => Vec::new(),
                };
                while sim < rest {
                    if late.contains(&(sim - start)) {
                        grab.borrow_mut().want = true;
                        tick(host, present, frames, &mut sim, &mut longest)?;
                        let path = a.out.join(format!("sweep-{code}-ias{ias}-{:04}ms.png", (sim - start) * 1000 / HZ));
                        match save(grab, Some(device), &path) {
                            Ok(()) => dumped.push(path.file_name().unwrap().to_string_lossy().into_owned()),
                            Err(e) => println!("CASTS sweep dump error: {e}"),
                        }
                        continue;
                    }
                    tick(host, present, frames, &mut sim, &mut longest)?;
                }
                // Phase 2: swings at the classic cycle.
                let mut swings = Vec::new();
                let begin = sim;
                for n in 0..count {
                    while sim < begin + gap_frames * u64::from(n) {
                        tick(host, present, frames, &mut sim, &mut longest)?;
                    }
                    let busy = host.player_busy();
                    let r = host.player_cast(PlayerCast { skill: a.attack_skill, target_xz: target });
                    swings.push(serde_json::json!({"swing": n, "busy_before": busy, "refused": r.as_ref().err()}));
                }
                let tail = sim + gap_frames + HZ / 2;
                while sim < tail || (host.player_busy() && sim < tail + 5 * HZ) {
                    tick(host, present, frames, &mut sim, &mut longest)?;
                }
                let busy_at_send = swings.iter().filter(|s| s["busy_before"].as_bool() == Some(true)).count();
                // Verdict (scaling on): the presented length is the classic cycle within 2 frames of the 60 Hz clock.
                let cycle_s = timing.as_ref().map(|t| t.cycle_s);
                let ok = match (scale, cycle_s) {
                    (true, Some(c)) => (held_s - c).abs() <= 2.0 / HZ as f32 + 1e-3 && sent.is_ok(),
                    (true, None) => false,
                    (false, _) => sent.is_ok(),
                };
                if !ok {
                    failed += 1;
                }
                println!(
                    "CASTS sweep skill {} {code} family {family} ias {ias} rate {rate}%: classic cycle {} action {}, presented {held_s:.3} s, {busy_at_send}/{count} swings sent while busy -> {}",
                    a.attack_skill,
                    cycle_s.map_or("UNRESOLVED".into(), |c| format!("{c:.3} s")),
                    timing.as_ref().map_or("-".into(), |t| format!("{:.3} s", t.action_s)),
                    if ok { "PASS" } else { "FAIL" }
                );
                cases.push(serde_json::json!({"worn": code, "speed": speed, "wclass": want, "family": family, "ias": ias, "rate_pct": rate,
                    "classic": timing.as_ref().map(|t| serde_json::json!({"cycle_ticks": t.cycle_ticks, "action_ticks": t.action_ticks, "cycle_s": t.cycle_s, "action_s": t.action_s, "source": t.source})),
                    "sent": sent.as_ref().err(), "presented_s": held_s, "gap_ms": gap_ms, "swings": swings, "busy_at_send": busy_at_send, "frames": dumped, "pass": ok}));
            }
        }
        host.set_fixed_dt(None);
        let index = serde_json::json!({"seed": a.seed, "level": a.level, "scale": scale, "restart": std::env::var("D2R_ATTACK_RESTART").ok(),
            "sim_hz": HZ, "longest_frame_ms": longest.as_millis(), "frames_total": frames.get(), "seconds": t0.elapsed().as_secs_f32(), "cases": cases});
        std::fs::write(a.out.join("index.json"), serde_json::to_vec_pretty(&index).unwrap()).map_err(|e| e.to_string())?;
        println!("CASTS sweep done {:.1} s, scale {scale}, {} cases, {failed} failed", t0.elapsed().as_secs_f32(), index["cases"].as_array().map_or(0, Vec::len));
        d2r_render::batch_exit::finish("CASTS", if failed == 0 { 0 } else { 2 })
    }

    /// melee: the worn weapon, then Attack every `gap` ms for `count` swings (module note).
    #[allow(clippy::too_many_arguments)]
    fn attack(a: &Args, host: &mut WorldScene, present: &mut Present<'_>, frames: &std::cell::Cell<u64>, grab: &Rc<RefCell<Grab>>, device: &wgpu::Device, target: [f32; 2], gap: u64, count: u32, t0: Instant) -> Result<i32, String> {
        let before = d2r_render::weaponcast::weapon_class();
        host.set_local_worn(Some(vec![(a.worn.clone(), "rarm".into())]));
        let wait = Instant::now();
        while d2r_render::weaponcast::weapon_class() == before && wait.elapsed() < Duration::from_secs(30) {
            step(host, present, frames)?;
        }
        let class = d2r_render::weaponcast::weapon_class();
        println!("CASTS attack: worn {} rarm, weapon class {} -> {} after {} ms", a.worn, before.token(), class.token(), wait.elapsed().as_millis());
        let settle = Instant::now();
        while settle.elapsed() < Duration::from_millis(1000) {
            step(host, present, frames)?;
        }
        grab.borrow_mut().want = true;
        step(host, present, frames)?;
        save(grab, Some(device), &a.out.join("attack-worn-idle.png"))?;
        let mut rows = Vec::new();
        let mut refused = 0;
        // A fixed 60 Hz simulated clock (`set_fixed_dt`): the swing gap and the dump times are frames, so a dump's
        // read-back stall (a few hundred ms) neither shortens nor stretches the gap the avatar sees.
        const HZ: u64 = 60;
        host.set_fixed_dt(Some(1.0 / HZ as f32));
        let to_frames = |ms: u64| (ms * HZ + 500) / 1000;
        let gap_frames = to_frames(gap).max(1);
        let mut sim = 0u64;
        let mut longest = Duration::ZERO;
        fn tick(host: &mut WorldScene, present: &mut Present<'_>, frames: &std::cell::Cell<u64>, sim: &mut u64, longest: &mut Duration) -> Result<(), String> {
            let f = Instant::now();
            step(host, present, frames)?;
            *longest = (*longest).max(f.elapsed());
            *sim += 1;
            Ok(())
        }
        for n in 0..count {
            while sim < gap_frames * u64::from(n) {
                tick(host, present, frames, &mut sim, &mut longest)?;
            }
            let sent_ms = sim * 1000 / HZ;
            let busy_before = host.player_busy();
            let result = host.player_cast(PlayerCast { skill: 0, target_xz: target });
            if result.is_err() {
                refused += 1;
            }
            println!("CASTS attack swing {n} at sim {sent_ms} ms (frame {sim}): {} (busy before {busy_before})", result.as_ref().map_or_else(|e| format!("REFUSED {e}"), |_| "sent".into()));
            let swing_frame = sim;
            let mut dumped = Vec::new();
            for ms in a.attack_dumps.iter().copied().filter(|ms| to_frames(*ms) < gap_frames) {
                while sim + 1 < swing_frame + to_frames(ms) {
                    tick(host, present, frames, &mut sim, &mut longest)?;
                }
                grab.borrow_mut().want = true;
                tick(host, present, frames, &mut sim, &mut longest)?;
                let path = a.out.join(format!("attack-{n:02}-{ms:04}.png"));
                match save(grab, Some(device), &path) {
                    Ok(()) => dumped.push(serde_json::json!({"file": path.file_name().unwrap().to_string_lossy(), "sim_ms": (sim - swing_frame) * 1000 / HZ})),
                    Err(e) => println!("CASTS attack swing {n} dump error: {e}"),
                }
            }
            rows.push(serde_json::json!({"swing": n, "sim_ms": sent_ms, "refused": result.as_ref().err(), "busy_before": busy_before, "frames": dumped}));
        }
        let tail = sim + gap_frames;
        while sim < tail {
            tick(host, present, frames, &mut sim, &mut longest)?;
        }
        host.set_fixed_dt(None);
        let index = serde_json::json!({"seed": a.seed, "level": a.level, "attack": {"gap_ms": gap, "count": count, "worn": a.worn, "class_before": before.token(), "class": class.token(),
            "restart": std::env::var("D2R_ATTACK_RESTART").ok(), "sim_hz": HZ, "gap_frames": gap_frames}, "longest_frame_ms": longest.as_millis(), "frames_total": frames.get(), "seconds": t0.elapsed().as_secs_f32(), "swings": rows});
        std::fs::write(a.out.join("index.json"), serde_json::to_vec_pretty(&index).unwrap()).map_err(|e| e.to_string())?;
        println!("CASTS attack done {:.1} s, {count} swings, {refused} refused, class {}, longest frame {} ms", t0.elapsed().as_secs_f32(), class.token(), longest.as_millis());
        d2r_render::batch_exit::finish("CASTS", if refused == 0 && class.token() == "stf" { 0 } else { 2 })
    }
}
