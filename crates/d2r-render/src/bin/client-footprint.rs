//! Compare footstep effects while walking and running on paths, mud and grass outdoors in Act I.
//! All cases run in one headless 1920x1080 launch.
//!
//! Opens `WorldScene` as d2r-client does (Sorceress), waits for the avatar, then finds near the start a point
//! of each surface in the engine's terrain layer map (`footprint::layers`, act1_outdoors indices: path 0
//! `HardPathDirt`, mud 3 `Wet`, grass 5..7 `grass`) and the direction in which the surface runs longest. Each case
//! walks or runs the hero back and forth along that line through `set_local_motion` (the walk speeds),
//! keeps a full frame at 0.8 s and feet crops of every frame for 0.35 s from the first step event at or after
//! 0.3 s (written after the case), and records the footprint receipt (`footprint::footprint_report`) before and
//! after. The mud runs on up to `--mud` distinct patches (25 HD apart).
//!
//!     client-footprint --root <installed root> --out <dir> [--seed N] [--level 1] [--seconds 1.6] [--mud 3]
//!
//! Output: `<out>/<case>-full-0800.png`, `<out>/<case>-feet-<ms after the step>.png`, `<out>/index.json`. Exit 0 when every path / mud case spawned its program and
//! every grass case spawned none; 2 otherwise (a surface not found near the start is reported and skipped).
//! Before every frame the batch checks `D2R_STOP_FILE` (gpu_run `--stop-env`). A stop request exits with
//! code 75 and leaves the completed case reports in the log.

#[cfg(all(windows, feature = "map-viewer"))]
fn main() {
    std::process::exit(match imp::run() {
        Ok(code) => code,
        Err(e) if e.starts_with(imp::STOP) => {
            println!("{e}");
            75
        }
        Err(e) => {
            eprintln!("client-footprint: {e}");
            1
        }
    })
}

#[cfg(not(all(windows, feature = "map-viewer")))]
fn main() {
    eprintln!("client-footprint needs Windows and the map-viewer feature");
    std::process::exit(1);
}

#[cfg(all(windows, feature = "map-viewer"))]
mod imp {
    /// The stop request message prefix maps to exit code 75 in `main`.
    pub const STOP: &str = "906 STOP";
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use d2r_render::footprint::{layers, footprint_report};
    use d2r_render::locomotion::{HeroMotion, Locomotion as L};
    use d2r_render::world_frame::{LocalHero, PlayerCast, WorldFrameHost, WorldOpenOptions};
    use d2r_render::world_host::client::WorldScene;

    /// Feet crop (x, y, width, height) in the 1920x1080 frame. Scale a 320x220 region at 1440x900 by
    /// 1080 / 900 and centre it on the hero's feet as observed in rendered frames.
    const FEET: (u32, u32, u32, u32) = (748, 368, 384, 264);
    /// Set once the game's Zoom command was tapped (`--zoom`): the feet crop covers the same ground at the zoomed scale.
    static ZOOMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    /// The feet crop of this run: [`FEET`], or at `--zoom` the same ground region scaled about the frame centre by the
    /// orthographic zoom factor fov(1) / fov(2.25) (camera SOURCE).
    fn feet() -> (u32, u32, u32, u32) {
        if !ZOOMED.load(std::sync::atomic::Ordering::Relaxed) {
            return FEET;
        }
        let k = 1.0 / d2r_render::camera::zoom::ortho_scale(d2r_render::camera::zoom::ZOOM_TO);
        let (cx, cy) = (FEET.0 as f32 + FEET.2 as f32 / 2.0, FEET.1 as f32 + FEET.3 as f32 / 2.0);
        let (zx, zy) = (960.0 + (cx - 960.0) * k, 540.0 + (cy - 540.0) * k);
        let (w, h) = ((FEET.2 as f32 * k).round(), (FEET.3 as f32 * k).round());
        ((zx - w / 2.0).round().max(0.0) as u32, (zy - h / 2.0).round().max(0.0) as u32, w as u32, h as u32)
    }
    /// Burst after a step event: every frame for this long.
    const BURST_S: f32 = 0.35;
    /// --plant: crops for 0.75 s (the HardPathDirt puffs live about 0.62 s), the rest crop 1.4 s after the event.
    const PLANT_S: f32 = 0.75;
    const PLANT_REST_S: f32 = 1.4;
    const WALK: i32 = 6;
    const RUN: i32 = 9;

    /// Surfaces: name, act1_outdoors layer indices, expected program (None = no footprint).
    const SURFACES: [(&str, &[u32], Option<&str>); 3] = [
        ("path", &[0], Some("FX_HardPathDirt_Footprint.particles")),
        ("mud", &[3], Some("FX_Wet_Footprint.particles")),
        ("grass", &[5, 6, 7], None),
    ];
    /// Each gait gives a name, motion mode and velocity percentage. Level 1 (Rogue Encampment) uses
    /// `TownWalk` and other levels use `Walk` at 100%. Both use `Run` at 150%.
    fn gaits(level: &str) -> [(&'static str, L, i32); 2] {
        [(if level == "1" { "townwalk" } else { "walk" }, if level == "1" { L::TownWalk } else { L::Walk }, 100), ("run", L::Run, 150)]
    }

    struct Args {
        root: PathBuf,
        out: PathBuf,
        seed: u32,
        level: String,
        seconds: f32,
        mud: usize,
        /// Only these case names (empty = all).
        cases: Vec<String>,
        /// Tap the game's Zoom command (camera SOURCE toggle to zoom 2.25) before the cases.
        zoom: bool,
        /// Build the cast catalogue (prepared cast pack, footprint programs) on the CPU and exit (no device).
        prepare: bool,
        /// Diagnosis: after the first step event of a case the hero stands still at that spot (neutral), so the camera
        /// stays put; feet crops every frame for PLANT_S, then one rest crop after the puffs died (`<case>-rest.png`).
        plant: bool,
        /// The footprint-only mini scene (`footprint::mini`) limits loading to the windows nearest
        /// `at`, the viewer avatar and the footprint programs. The first-frame target is under 15 seconds.
        mini: bool,
        /// Mini scene: plan HD point whose nearest window(s) are produced (default: the seed 0x1300 camp path).
        at: [f32; 2],
        /// Mini scene: seed windows.
        windows: usize,
        /// Mini scene: the hero class drawn by d2r-client's others path (playerclass.txt row; None = the
        /// Sorceress avatar).
        hero: Option<u8>,
        /// Mini scene: monster kinds (monstats Ids, `--monster wolf,bear`) drawn by d2r-client's monster path walk the
        /// cases instead, each kind every case (case name surface-kind-gait).
        monster: Vec<String>,
        /// In the mini scene, force one loaded monster kind (`--clipfx fallen1`) into Death at the start.
        /// Check the spawned count in `clip_report` for the death clip's SpawnVFX events on external units
        /// (monfx). Exclude this kind from the walk cases.
        clipfx: Option<String>,
        /// Mini scene tests for itemstate cover full-set glow on the avatar and a wolf form, plus the
        /// Trang-Oul vampire form with its castoverlay. These cases require `--monster vampire5,wolf`.
        itemstate: bool,
    }

    /// playerclass.txt rows (the entity file names).
    const CLASSES: [&str; 8] = ["amazon", "sorceress", "necromancer", "paladin", "barbarian", "druid", "assassin", "warlock"];

    fn args() -> Result<Args, String> {
        let mut a = Args { root: ".".into(), out: "client-footprint".into(), seed: 0x1300, level: "1".into(), seconds: 1.6, mud: 3, cases: Vec::new(), zoom: false, prepare: false, plant: false, mini: false, at: [347.0, 239.0], windows: 1, hero: None, monster: Vec::new(), clipfx: None, itemstate: false };
        let mut it = std::env::args().skip(1);
        while let Some(k) = it.next() {
            let mut v = || it.next().ok_or(format!("{k} needs a value"));
            match k.as_str() {
                "--root" => a.root = v()?.into(),
                "--out" => a.out = v()?.into(),
                "--seed" => a.seed = v()?.parse().map_err(|e| format!("--seed: {e}"))?,
                "--level" => a.level = v()?,
                "--seconds" => a.seconds = v()?.parse().map_err(|e| format!("--seconds: {e}"))?,
                "--mud" => a.mud = v()?.parse().map_err(|e| format!("--mud: {e}"))?,
                "--cases" => a.cases = v()?.split(',').map(str::to_string).collect(),
                "--zoom" => a.zoom = true,
                "--prepare" => a.prepare = true,
                "--plant" => a.plant = true,
                "--mini" => a.mini = true,
                "--clipfx" => a.clipfx = Some(v()?),
                "--itemstate" => a.itemstate = true,
                "--monster" => a.monster = v()?.split(',').map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).collect(),
                "--hero" => {
                    let s = v()?;
                    a.hero = Some(CLASSES.iter().position(|c| c.eq_ignore_ascii_case(&s)).map(|i| i as u8).or_else(|| s.parse().ok()).ok_or_else(|| format!("--hero: {s}"))?);
                }
                "--windows" => a.windows = v()?.parse().map_err(|e| format!("--windows: {e}"))?,
                "--at" => {
                    let s = v()?;
                    let (x, z) = s.split_once(',').ok_or("--at x,z")?;
                    a.at = [x.trim().parse().map_err(|e| format!("--at: {e}"))?, z.trim().parse().map_err(|e| format!("--at: {e}"))?];
                }
                _ => return Err(format!("unknown option {k}")),
            }
        }
        Ok(a)
    }

    /// (path velocity, ground HD/s, clip rate) of a mode at a velocity percent.
    fn motion(mode: L, percent: i32) -> (i32, f32, f32) {
        if !mode.moving() {
            return (0, 0., 1.);
        }
        let path = percent.max(25) * (WALK << 8) / 100;
        let ground = path as f32 / 4096. * 25. * 2.;
        let divisor = if mode == L::Run { RUN } else { WALK };
        (path, ground, path as f32 / 256. / divisor as f32)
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
                label: Some("client-footprint readback"),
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

    /// Maps the read-back buffer of the last presented frame: (width, height, RGB).
    fn read(grab: &RefCell<Grab>, device: Option<&wgpu::Device>) -> Result<(u32, u32, Vec<u8>), String> {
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
        Ok((w, h, rgb))
    }

    /// RGB PNG.
    fn write_png(path: &Path, w: u32, h: u32, rgb: &[u8]) -> Result<(), String> {
        let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().and_then(|mut wr| wr.write_image_data(rgb)).map_err(|e| e.to_string())
    }

    /// The feet crop of a frame: [`FEET`] (x, y, w, h) of the 1920x1080 output (the hero stands at the focus).
    fn crop(w: u32, rgb: &[u8]) -> Vec<u8> {
        let (x0, y0, cw, ch) = feet();
        let mut out = Vec::with_capacity((cw * ch * 3) as usize);
        for y in y0..y0 + ch {
            let at = ((y * w + x0) * 3) as usize;
            out.extend_from_slice(&rgb[at..at + (cw * 3) as usize]);
        }
        out
    }

    /// The longest straight run of `want` through `p` over 16 directions: (unit direction, from, to) along it (HD).
    fn longest_run(p: [f32; 3], want: &[u32], cap: f32) -> ([f32; 2], f32, f32) {
        let on = |q: [f32; 3]| layers::layer_at(q).is_some_and(|l| want.contains(&l.2));
        let mut best = ([1.0, 0.0], 0.0, 0.0);
        for k in 0..16 {
            let a = k as f32 * std::f32::consts::PI / 16.0;
            let d = [a.cos(), a.sin()];
            let reach = |sign: f32| {
                let mut s = 0.0;
                while s < cap && on([p[0] + sign * (s + 0.5) * d[0], p[1], p[2] + sign * (s + 0.5) * d[1]]) {
                    s += 0.5;
                }
                s
            };
            let (b, f) = (reach(-1.0), reach(1.0));
            if b + f > best.2 - best.1 {
                best = (d, -b, f);
            }
        }
        best
    }

    /// The candidate of `want` within `radius` of `at` (3 HD grid) with the longest straight run (capped at 2 x 15 HD);
    /// ties go to the nearer point. Returns (point, direction, from, to).
    fn best_runs(at: [f32; 3], want: &[u32], radius: f32, count: usize) -> Vec<([f32; 3], [f32; 2], f32, f32)> {
        let n = (radius / 3.0) as i32;
        let mut all: Vec<(f32, f32, [f32; 3], [f32; 2], f32, f32)> = Vec::new();
        for i in -n..=n {
            for j in -n..=n {
                let p = [at[0] + i as f32 * 3.0, at[1], at[2] + j as f32 * 3.0];
                if !layers::layer_at(p).is_some_and(|l| want.contains(&l.2)) {
                    continue;
                }
                let (d, b, f) = longest_run(p, want, 15.0);
                let (len, dist) = (f - b, (i * i + j * j) as f32);
                all.push((len, dist, p, d, b, f));
            }
        }
        // Longest first (0.5 HD classes), then nearest; keep candidates 25 HD apart (distinct patches).
        all.sort_by(|x, y| ((y.0 * 2.0).round()).total_cmp(&(x.0 * 2.0).round()).then(x.1.total_cmp(&y.1)));
        let mut out: Vec<([f32; 3], [f32; 2], f32, f32)> = Vec::new();
        for x in all {
            let centre = |p: [f32; 3], d: [f32; 2], b: f32, f: f32| [p[0] + (b + f) / 2.0 * d[0], p[2] + (b + f) / 2.0 * d[1]];
            let c = centre(x.2, x.3, x.4, x.5);
            if out.iter().all(|o| {
                let k = centre(o.0, o.1, o.2, o.3);
                (k[0] - c[0]).hypot(k[1] - c[1]) >= 25.0
            }) {
                out.push((x.2, x.3, x.4, x.5));
                if out.len() == count {
                    break;
                }
            }
        }
        out
    }

    /// Step events seen by the footprint hook so far (all clips).
    fn events_now() -> u64 {
        footprint_report()["eventsByClip"].as_object().map_or(0, |m| m.values().filter_map(|v| v.as_u64()).sum())
    }

    fn programs() -> std::collections::BTreeMap<String, u64> {
        serde_json::from_value(footprint_report()["byProgram"].clone()).unwrap_or_default()
    }

    /// The scene the cases run in: the client's world host or the footprint-only mini scene. Positions are plan HD.
    enum Host {
        World(Box<WorldScene>),
        Mini(Box<d2r_render::footprint::mini::Mini>),
    }
    impl Host {
        fn frame(&mut self, present: &mut dyn FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture)) -> Result<(), String> {
            if std::env::var_os("D2R_STOP_FILE").is_some_and(|p| std::path::Path::new(&p).exists()) {
                return Err(format!("{STOP} requested (D2R_STOP_FILE): run ended before its last case"));
            }
            match self {
                Host::World(h) => h.frame(present).map(|_| ()),
                Host::Mini(m) => m.frame(present).map(|_| ()),
            }
        }
        fn place(&mut self, plan_xz: [f32; 2]) {
            match self {
                Host::World(h) => {
                    let at = h.plan_to_act_hd(plan_xz);
                    h.set_focus(at);
                    h.set_local_hero(Some(LocalHero { player: 1, class: 1, ground_hd: at }));
                }
                Host::Mini(m) => m.set_focus(plan_xz),
            }
        }
        fn set_motion(&mut self, m: Option<HeroMotion>) {
            match self {
                Host::World(h) => h.set_local_motion(m),
                Host::Mini(x) => x.set_motion(m),
            }
        }
        fn resident(&self) -> bool {
            match self {
                Host::World(h) => h.resident(),
                Host::Mini(m) => m.resident(),
            }
        }
        /// The avatar is resident (World: the cast probe the client uses; it answers "loading" until then).
        fn avatar_ready(&mut self, probe: [f32; 2]) -> Result<bool, String> {
            match self {
                Host::World(h) => {
                    let target_xz = h.plan_to_act_hd(probe);
                    match h.player_cast(PlayerCast { skill: u32::MAX, target_xz }) {
                        Ok(()) => Ok(true),
                        Err(e) if e.contains("loading") => Ok(false),
                        Err(e) => Err(format!("avatar: {e}")),
                    }
                }
                Host::Mini(m) => Ok(m.avatar_ready()),
            }
        }
        fn floor_y(&mut self) -> Option<f32> {
            let feet = match self {
                Host::World(h) => h.hero_feet().map(|f| f.0),
                Host::Mini(m) => m.hero_feet(),
            };
            feet.and_then(|f| f.iter().map(|b| b.1[1]).reduce(f32::min))
        }
        fn device(&self) -> wgpu::Device {
            match self {
                Host::World(h) => h.device().clone(),
                Host::Mini(m) => m.device().clone(),
            }
        }
    }

    pub fn run() -> Result<i32, String> {
        let a = args()?;
        std::fs::create_dir_all(&a.out).map_err(|e| e.to_string())?;
        let t0 = Instant::now();
        if a.prepare {
            // No device: the cast catalogue (the prepared cast pack with the footprint programs), as the world host
            // builds it, so the GPU hold starts with a warm cache. The world host installs the game files on open.
            d2r_assets::gamefiles::init_from_env().map_err(|e| e.0)?.ok_or("--prepare needs D2R_GAME_FILES")?;
            let mut catalogue = d2r_render::map_particles::Catalogue { effects: Default::default() };
            d2r_render::map_particles::cast::extend_catalogue(&mut catalogue, &a.root);
            let ready = d2r_render::footprint::footprint_plan_ready();
            println!("FOOT prepared on the CPU {:.1} s: {} cast effects, footprint programs bound {ready}", t0.elapsed().as_secs_f32(), catalogue.effects.len());
            return Ok(if ready { 0 } else { 2 });
        }
        let grab = Rc::new(RefCell::new(Grab::default()));
        let mut present = present_into(grab.clone());
        let mut frames = 0u64;
        let mut host = if a.mini {
            // SAFETY: process start, no other thread exists yet.
            unsafe { std::env::set_var(d2r_render::footprint::ONLY_ENV, "1") };
            Host::Mini(Box::new(d2r_render::footprint::mini::Mini::open(d2r_render::footprint::mini::MiniOpen {
                root: a.root.clone(),
                seed: a.seed,
                level: a.level.clone(),
                difficulty: "0".into(),
                at_plan: Some(a.at),
                windows: a.windows,
                foliage: false,
                hero: a.hero,
                monster: a.monster.clone(),
            })?))
        } else {
            Host::World(Box::new(WorldScene::open(WorldOpenOptions {
                root: a.root.clone(),
                extent: [1920, 1080],
                backend: "dx12".into(),
                seed: a.seed,
                level: a.level.clone(),
                difficulty: "0".into(),
            })?))
        };
        // The mini scene centres its cases on `--at` (only its windows have layer maps); the world host on the start.
        let plan = if a.mini { a.at } else { d2r_render::world_host::generated::plan_start().ok_or("no plan start")? };
        let place = |host: &mut Host, plan_xz: [f32; 2]| host.place(plan_xz);
        place(&mut host, plan);
        println!("FOOT open level {} {:.1} s, plan start [{:.1}, {:.1}]", a.level, t0.elapsed().as_secs_f32(), plan[0], plan[1]);
        let deadline = Instant::now() + Duration::from_secs(240);
        while !host.resident() {
            frames += 1;
            host.frame(&mut present)?;
            if Instant::now() > deadline {
                return Err("the world did not become resident in 240 s".into());
            }
        }
        println!("FOOT resident {:.1} s", t0.elapsed().as_secs_f32());
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            frames += 1;
            host.frame(&mut present)?;
            if host.avatar_ready(plan)? {
                break;
            }
            if Instant::now() > deadline {
                return Err("avatar: still loading after 120 s".into());
            }
        }
        // The cast effect state (castbg) installs after the first frames; the footprint programs bind with it.
        let deadline = Instant::now() + Duration::from_secs(120);
        while !d2r_render::footprint::footprint_plan_ready() {
            frames += 1;
            host.frame(&mut present)?;
            if Instant::now() > deadline {
                return Err("the footprint programs did not bind in 120 s".into());
            }
        }
        println!("FOOT footprint programs bound {:.1} s", t0.elapsed().as_secs_f32());
        let y = host.floor_y().unwrap_or(0.0);
        println!("FOOT avatar ready {:.1} s after {frames} frames, floor y {y:.2}; layer maps {:?}, ring anchor {:?}", t0.elapsed().as_secs_f32(), layers::stats(), d2r_map::generation::game_ring::ring_anchor());
        if a.zoom {
            // The game's Zoom command (camera: a key tap toggles to zoom 2.25 over 0.5 s of frame time).
            d2r_render::camera::zoom::viewer::press();
            d2r_render::camera::zoom::viewer::release();
            let s = Instant::now();
            while s.elapsed() < Duration::from_millis(800) {
                frames += 1;
                host.frame(&mut present)?;
            }
            ZOOMED.store(true, std::sync::atomic::Ordering::Relaxed);
            println!("FOOT Zoom tapped: zoom {:.3}, feet crop {:?}", d2r_render::camera::zoom::viewer::zoom(), feet());
        }
        let device = host.device();
        let mut rows = Vec::new();
        let mut failed = 0;
        for (surface, want, expect) in SURFACES {
            let found = best_runs([plan[0], y, plan[1]], want, if a.mini { 40.0 } else { 70.0 }, if surface == "mud" { a.mud } else { 1 });
            if found.is_empty() {
                println!("FOOT {surface}: no layer {want:?} within 70 HD of the start (skipped)");
                rows.push(serde_json::json!({"surface": surface, "skipped": "not found near the start"}));
                continue;
            }
            for (ci, (p, d, b, f)) in found.into_iter().enumerate() {
                let surface = if ci == 0 { surface.to_string() } else { format!("{surface}{}", ci + 1) };
                let mid = (b + f) / 2.0;
                let centre = [p[0] + mid * d[0], p[2] + mid * d[1]];
                let half = ((f - b) / 2.0 - 1.0).max(0.5);
                println!("FOOT {surface}: layer {:?} at [{:.1}, {:.1}], straight run {:.1} HD along [{:.2}, {:.2}]", layers::layer_at(p).map(|l| (l.0, l.1, l.2)), centre[0], centre[1], f - b, d[0], d[1]);
                let walkers: Vec<String> = a.monster.iter().filter(|m| a.clipfx.as_ref() != Some(*m)).cloned().collect(); // Exclude the monster used for the death clip from walking cases.
                let kinds: Vec<Option<String>> = if walkers.is_empty() { vec![None] } else { walkers.into_iter().map(Some).collect() };
                for (gait, mode, percent) in gaits(&a.level) {
                for mon in kinds.clone() {
                    let name = match &mon { Some(m) => format!("{surface}-{m}-{gait}"), None => format!("{surface}-{gait}") };
                    if !a.cases.is_empty() && !a.cases.contains(&name) {
                        continue;
                    }
                    let (_, ground, rate) = motion(mode, percent);
                    if let (Host::Mini(m), Some(k)) = (&mut host, &mon) {
                        m.set_monster(k)?;
                    }
                    // Settle standing at the centre, then move back and forth along the run.
                    let s = Instant::now();
                    while s.elapsed() < Duration::from_millis(500) {
                        place(&mut host, centre);
                        host.set_motion(Some(HeroMotion { mode: if a.level == "1" { L::TownNeutral } else { L::Neutral }, rate: 1.0 }));
                        frames += 1;
                        host.frame(&mut present)?;
                    }
                    let before = programs();
                    let before_report = footprint_report();
                    let events0 = events_now();
                    let case_at = Instant::now();
                    // In normal mode, keep a full frame at 0.8 s. Time the feet crops from the first step event
                    // at or after 0.3 s. Capture for BURST_S normally or PLANT_S with `--plant`. Buffer the images
                    // until the case ends so file writes do not stretch the frame times during the burst.
                    let mut full: Option<(u32, u32, Vec<u8>)> = None;
                    let mut burst_from: Option<f32> = None;
                    let mut burst: Vec<(u32, Vec<u8>)> = Vec::new();
                    let mut errors: Vec<String> = Vec::new();
                    let mut last_events = events0;
                    let mut off_surface = 0u32;
                    let mut samples = 0u32;
                    let mut frozen: Option<[f32; 2]> = None;
                    let mut rest: Option<Vec<u8>> = None;
                    let burst_s = if a.plant { PLANT_S } else { BURST_S };
                    loop {
                        let t = case_at.elapsed().as_secs_f32();
                        let burst_open = burst_from.is_some_and(|b| t < b + burst_s);
                        let want_rest = a.plant && rest.is_none() && burst_from.is_some_and(|b| t >= b + PLANT_REST_S);
                        if a.plant {
                            if rest.is_some() || t > a.seconds + 4.0 {
                                break;
                            }
                        } else if (t >= a.seconds && full.is_some() && !burst_open) || t > a.seconds + 3.0 {
                            break;
                        }
                        // triangle wave over [-half, half] at the ground speed, starting at the centre
                        let period = 4.0 * half / ground.max(1e-3);
                        let ph = (t / period + 0.25).fract();
                        let s = if ph < 0.5 { -half + 4.0 * half * ph } else { 3.0 * half - 4.0 * half * ph };
                        let at = frozen.unwrap_or([centre[0] + s * d[0], centre[1] + s * d[1]]);
                        samples += 1;
                        if !layers::layer_at([at[0], y, at[1]]).is_some_and(|l| want.contains(&l.2)) {
                            off_surface += 1;
                        }
                        place(&mut host, at);
                        if frozen.is_some() {
                            host.set_motion(Some(HeroMotion { mode: if a.level == "1" { L::TownNeutral } else { L::Neutral }, rate: 1.0 }));
                        } else {
                            host.set_motion(Some(HeroMotion { mode, rate }));
                        }
                        let want_full = full.is_none() && t >= 0.8 && !a.plant;
                        if burst_open || want_full || want_rest {
                            grab.borrow_mut().want = true;
                        }
                        frames += 1;
                        host.frame(&mut present)?;
                        if burst_open || want_full || want_rest {
                            match read(&grab, Some(&device)) {
                                Ok((w, h, rgb)) => {
                                    if want_rest {
                                        rest = Some(crop(w, &rgb));
                                    }
                                    if let Some(b) = burst_from.filter(|_| burst_open) {
                                        burst.push((((t - b) * 1000.0).round() as u32, crop(w, &rgb)));
                                    }
                                    if want_full {
                                        full = Some((w, h, rgb));
                                    }
                                }
                                Err(e) => errors.push(e),
                            }
                        }
                        // The footprint hook ran inside this frame: a new step event opens the burst at the next frame.
                        let ev = events_now();
                        if burst_from.is_none() && t >= 0.3 && ev > last_events {
                            burst_from = Some(case_at.elapsed().as_secs_f32());
                            if a.plant {
                                frozen = Some(at);
                            }
                        }
                        last_events = ev;
                    }
                    let mut dumped = Vec::new();
                    if let Some((w, h, rgb)) = &full {
                        let path = a.out.join(format!("{name}-full-0800.png"));
                        match write_png(&path, *w, *h, rgb) {
                            Ok(()) => dumped.push(path.file_name().unwrap().to_string_lossy().to_string()),
                            Err(e) => errors.push(e),
                        }
                    }
                    if let Some(rgb) = &rest {
                        let path = a.out.join(format!("{name}-rest.png"));
                        match write_png(&path, feet().2, feet().3, rgb) {
                            Ok(()) => dumped.push(path.file_name().unwrap().to_string_lossy().to_string()),
                            Err(e) => errors.push(e),
                        }
                    }
                    for (ms, rgb) in &burst {
                        let path = a.out.join(format!("{name}-feet-{ms:03}.png"));
                        match write_png(&path, feet().2, feet().3, rgb) {
                            Ok(()) => dumped.push(path.file_name().unwrap().to_string_lossy().to_string()),
                            Err(e) => errors.push(e),
                        }
                    }
                    let after = programs();
                    let delta: std::collections::BTreeMap<String, u64> = after.iter().map(|(k, v)| (k.clone(), v - before.get(k).copied().unwrap_or(0))).filter(|(_, v)| *v > 0).collect();
                    let spawned: u64 = delta.values().sum();
                    let sources = |r: &serde_json::Value| -> std::collections::BTreeMap<String, u64> { serde_json::from_value(r["bySource"].clone()).unwrap_or_default() };
                    let (s0, s1) = (sources(&before_report), sources(&footprint_report()));
                    let by_source: std::collections::BTreeMap<String, u64> = s1.iter().map(|(k, v)| (k.clone(), v - s0.get(k).copied().unwrap_or(0))).filter(|(_, v)| *v > 0).collect();
                    // others hero mode: the spawns must come from the hero's actor on that path.
                    // Monster mode: from the monster's unit, with its Category's program of that surface (a Tentacle key may
                    // name another program than the Biped one the hero expects), so any spawn of that source counts.
                    let want_source = mon.as_ref().map(|m| format!("monster {m}")).or_else(|| a.hero.map(|c| format!("other {}", CLASSES.get(usize::from(c)).copied().unwrap_or("?"))));
                    let source_ok = want_source.as_ref().is_none_or(|w| expect.is_none() || by_source.get(w).is_some_and(|n| *n > 0));
                    let ok = source_ok && match expect {
                        Some(prog) if mon.is_none() => delta.get(prog).is_some_and(|n| *n > 0),
                        Some(_) => spawned > 0,
                        None => spawned == 0,
                    };
                    if !ok {
                        failed += 1;
                    }
                    let report = footprint_report();
                    let clips = |r: &serde_json::Value| -> std::collections::BTreeMap<String, u64> { serde_json::from_value(r["eventsByClip"].clone()).unwrap_or_default() };
                    let (c0, c1) = (clips(&before_report), clips(&report));
                    let events: std::collections::BTreeMap<String, u64> = c1.iter().map(|(k, v)| (k.clone(), v - c0.get(k).copied().unwrap_or(0))).filter(|(_, v)| *v > 0).collect();
                    println!("FOOT {name} {mode:?} ground {ground:.2} HD/s rate {rate:.3}: spawned {delta:?} by source {by_source:?}, expected {expect:?}, events {events:?}, burst {} crops from {:?} s, unit off the surface {off_surface}/{samples} frames; no-entry {}; dump errors {errors:?} {}",
                        burst.len(), burst_from, report["noFootprintEntry"], if ok { "OK" } else { "FAIL" });
                    rows.push(serde_json::json!({"case": name, "surface": surface, "layers": want, "gait": gait, "rate": rate, "ground_hd_per_s": ground, "centre_plan_hd": centre,
                        "dir": d, "half_hd": half, "spawned": delta, "by_source": by_source, "hero": a.hero, "monster": mon, "expected": expect, "events": events, "burst_from_s": burst_from, "feet_crop": [feet().0, feet().1, feet().2, feet().3], "zoom": ZOOMED.load(std::sync::atomic::Ordering::Relaxed),
                        "off_surface_frames": off_surface, "frames": samples, "dumps": dumped, "dump_errors": errors, "ok": ok,
                        "report_before": before_report, "report_after": report}));
                }
                }
            }
        }
        // Test one server monster's death clip (monfx external units). The monster stands at the start, then
        // enters Death. Check that SpawnVFX events start and capture frames at 0.25 and 0.6 s after death begins.
        if let Some(k) = a.clipfx.clone().filter(|_| a.mini) {
            use d2r_render::map_particles::castapi::monfx::clip_report;
            use d2r_render::map_units::UnitMode as U;
            let set = |host: &mut Host, mode: U| -> Result<(), String> {
                if let Host::Mini(m) = host {
                    m.set_monster(&k)?;
                    m.set_monster_mode(Some(mode));
                }
                Ok(())
            };
            let stand = HeroMotion { mode: if a.level == "1" { L::TownNeutral } else { L::Neutral }, rate: 1.0 };
            set(&mut host, U::Neutral)?;
            let s = Instant::now();
            while s.elapsed() < Duration::from_millis(300) {
                place(&mut host, plan);
                host.set_motion(Some(stand));
                frames += 1;
                host.frame(&mut present)?;
            }
            let c0 = clip_report();
            set(&mut host, U::Death)?;
            let s = Instant::now();
            let (mut dumped, mut errors, mut grabs) = (Vec::new(), Vec::new(), vec![250u32, 600]);
            while s.elapsed() < Duration::from_millis(1200) {
                let ms = s.elapsed().as_millis() as u32;
                let want = grabs.first().is_some_and(|g| ms >= *g);
                place(&mut host, plan);
                host.set_motion(Some(stand));
                if want {
                    grab.borrow_mut().want = true;
                }
                frames += 1;
                host.frame(&mut present)?;
                if want {
                    let g = grabs.remove(0);
                    match read(&grab, Some(&device)) {
                        Ok((w, h, rgb)) => {
                            let path = a.out.join(format!("clipfx-{k}-death-{g:04}.png"));
                            match write_png(&path, w, h, &rgb) {
                                Ok(()) => dumped.push(path.file_name().unwrap().to_string_lossy().to_string()),
                                Err(e) => errors.push(e),
                            }
                        }
                        Err(e) => errors.push(e),
                    }
                }
            }
            let c1 = clip_report();
            let n = |r: &serde_json::Value, f: &str| r[f].as_u64().unwrap_or(0);
            let spawned = n(&c1, "spawned") - n(&c0, "spawned");
            let ok = spawned > 0;
            if !ok {
                failed += 1;
            }
            println!("FOOT clipfx-{k}-death: monfx spawned {spawned}, no bone pose {}, start failures {}; dumps {dumped:?} errors {errors:?} {}",
                n(&c1, "noBonePose") - n(&c0, "noBonePose"), n(&c1, "startFailures") - n(&c0, "startFailures"), if ok { "OK" } else { "FAIL" });
            rows.push(serde_json::json!({"case": format!("clipfx-{k}-death"), "monster": k, "spawned": spawned, "clip_before": c0, "clip_after": c1, "dumps": dumped, "dump_errors": errors, "ok": ok}));
        }
        // Test itemstate overlays granted to players by items using synthetic server state sets equivalent to
        // d2r-client's 0xA8 / 0xAA facts. Capture full frames at the listed times in ms after the case starts.
        if a.itemstate && a.mini {
            use d2r_render::footprint::mini::AVATAR_PLAYER;
            use d2r_render::itemstate::report;
            let stand = HeroMotion { mode: if a.level == "1" { L::TownNeutral } else { L::Neutral }, rate: 1.0 };
            let (walk_mode, walk_pct) = (gaits(&a.level)[0].1, gaits(&a.level)[0].2);
            let (_, walk_ground, walk_rate) = motion(walk_mode, walk_pct);
            let count = |r: &serde_json::Value, f: &str| -> std::collections::BTreeMap<String, u64> { serde_json::from_value(r[f].clone()).unwrap_or_default() };
            // (case, monster, state steps (ms, states), walks, grabs (ms), expected overlay start, an end expected)
            let cases: [(&str, Option<&str>, &[(u32, &[u16])], bool, &[u32], &str, bool); 3] = [
                ("itemstate-avatar-fullsetgeneric", None, &[(0, &[175]), (1200, &[])], false, &[900, 1700], "aura_fanatic", true),
                ("itemstate-vampire5-monsterset", Some("vampire5"), &[(0, &[176])], true, &[80, 320, 1400], "fire_cast_2", false),
                ("itemstate-wolf-fullsetgeneric", Some("wolf"), &[(0, &[139, 175])], true, &[800], "aura_fanatic", false),
            ];
            for (name, mon, steps, walk, grabs, want, want_end) in cases {
                let Host::Mini(m) = &mut host else { break };
                if let Some(k) = mon {
                    if let Err(e) = m.set_monster(k) {
                        println!("FOOT {name}: {e} FAIL");
                        rows.push(serde_json::json!({"case": name, "error": e, "ok": false}));
                        failed += 1;
                        continue;
                    }
                }
                // Settle: the form kind drawn, no states.
                let s = Instant::now();
                while s.elapsed() < Duration::from_millis(300) {
                    place(&mut host, plan);
                    host.set_motion(Some(stand));
                    frames += 1;
                    host.frame(&mut present)?;
                }
                let Host::Mini(m) = &mut host else { break };
                let who = match mon {
                    None => Some(AVATAR_PLAYER),
                    Some(_) => m.monster_player(),
                };
                let Some(who) = who else {
                    println!("FOOT {name}: the active monster is not a shape form FAIL");
                    rows.push(serde_json::json!({"case": name, "error": "not a shape form", "ok": false}));
                    failed += 1;
                    continue;
                };
                let r0 = report();
                let (mut dumped, mut errors, mut next, mut step) = (Vec::new(), Vec::new(), 0usize, 0usize);
                let end_ms = grabs.last().copied().unwrap_or(0) + 100;
                let s = Instant::now();
                loop {
                    let ms = s.elapsed().as_millis() as u32;
                    if ms > end_ms {
                        break;
                    }
                    while step < steps.len() && ms >= steps[step].0 {
                        if let Host::Mini(m) = &mut host {
                            m.set_item_states(who, steps[step].1);
                        }
                        step += 1;
                    }
                    // Walk: a triangle wave of +-4 HD along plan x at the walk ground speed.
                    let t = ms as f32 / 1000.0;
                    let x = if walk {
                        let ph = (t * walk_ground / 16.0 + 0.25).fract();
                        if ph < 0.5 { -4.0 + 16.0 * ph } else { 12.0 - 16.0 * ph }
                    } else {
                        0.0
                    };
                    place(&mut host, [plan[0] + x, plan[1]]);
                    host.set_motion(Some(if walk { HeroMotion { mode: walk_mode, rate: walk_rate } } else { stand }));
                    let want_grab = grabs.get(next).is_some_and(|g| ms >= *g);
                    if want_grab {
                        grab.borrow_mut().want = true;
                    }
                    frames += 1;
                    host.frame(&mut present)?;
                    if want_grab {
                        let g = grabs[next];
                        next += 1;
                        match read(&grab, Some(&device)) {
                            Ok((w, h, rgb)) => {
                                let path = a.out.join(format!("{name}-{g:04}.png"));
                                match write_png(&path, w, h, &rgb) {
                                    Ok(()) => dumped.push(path.file_name().unwrap().to_string_lossy().to_string()),
                                    Err(e) => errors.push(e),
                                }
                            }
                            Err(e) => errors.push(e),
                        }
                    }
                }
                if let Host::Mini(m) = &mut host {
                    m.set_item_states(who, &[]);
                }
                let r1 = report();
                let delta = |f: &str| -> std::collections::BTreeMap<String, u64> {
                    let (b, a) = (count(&r0, f), count(&r1, f));
                    a.iter().map(|(k, v)| (k.clone(), v - b.get(k).copied().unwrap_or(0))).filter(|(_, v)| *v > 0).collect()
                };
                let (started, failures) = (delta("started"), delta("failures"));
                let ended = r1["ended"].as_u64().unwrap_or(0) - r0["ended"].as_u64().unwrap_or(0);
                let ok = started.get(want).is_some_and(|n| *n > 0) && failures.is_empty() && (!want_end || ended > 0);
                if !ok {
                    failed += 1;
                }
                println!("FOOT {name} (player {who}, monster {mon:?}, walk {walk}): started {started:?}, ended {ended}, failures {failures:?}, expected {want} start{}; live {}; dumps {dumped:?} errors {errors:?} {}",
                    if want_end { " + an end" } else { "" }, r1["live"], if ok { "OK" } else { "FAIL" });
                rows.push(serde_json::json!({"case": name, "player": who, "monster": mon, "steps": steps.iter().map(|(ms, st)| serde_json::json!({"ms": ms, "states": st})).collect::<Vec<_>>(), "walk": walk,
                    "started": started, "ended": ended, "failures": failures, "expected": want, "expect_end": want_end, "dumps": dumped, "dump_errors": errors, "ok": ok, "report_after": r1}));
            }
        }
        let stages = match &host {
            Host::Mini(m) => serde_json::json!(m.stages),
            Host::World(_) => serde_json::Value::Null,
        };
        let index = serde_json::json!({"mini": a.mini, "mini_stages": stages, "seed": a.seed, "level": a.level, "extent": [1920, 1080], "plan_start": plan, "seconds_per_case": a.seconds,
            "frames_total": frames, "seconds": t0.elapsed().as_secs_f32(), "cases": rows, "footprint": footprint_report(), "shapeshift": d2r_render::shapeshift::report(), "itemstate": d2r_render::itemstate::report()});
        std::fs::write(a.out.join("index.json"), serde_json::to_vec_pretty(&index).unwrap()).map_err(|e| e.to_string())?;
        println!("FOOT done {:.1} s, {failed} failed, {frames} frames", t0.elapsed().as_secs_f32());
        // Dropping the host waits for pending terrain windows and can hold the GPU for minutes after capture.
        // Once results are on disk, exit directly and let the OS release the device.
        use std::io::Write as _;
        let _ = std::io::stdout().flush();
        std::process::exit(if failed == 0 { 0 } else { 2 });
    }
}
