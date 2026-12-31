//! equip batch: the connected client's heroes wear the server-reported items, headless, one launch.
//!
//! Opens `WorldScene` as d2r-client does. The local hero is a Paladin (id 1): its worn items reach the world through
//! `set_local_worn` (d2r-client `local_worn`), so the other player path draws it (`client::equip`). Seven
//! other players of the other classes wear one item set each through `set_other_players` (every weapon family the
//! classes reach: bow, stf, 1hs, 1ss, 2ht, ht2, xbw), with a cap where listed.
//!
//! The batch starts with the local hero as the Sorceress avatar (`cast`): its avatar loads while the other
//! players' looks stage, and case 00 dresses it; then the avatar is dropped and the Paladin takes over.
//!
//! | case | local hero | check |
//! |---|---|---|
//! | 00-avatar | Sorceress avatar: cap, plate mail, wand, buckler | the dressed set (hvy parts) and the helm applied |
//! | 00b-avatar-<code> | Sorceress avatar: each two-handed sword (2hs, clm, gis, bsw, flb, gsd) | the sword staged in her hands, family 2hs |
//! | 00c-avatar-<label> | Sorceress avatar: Fire Bolt / Attack (staff) or Throw (potion), the hand lifted and 2hs worn mid-clip | 2hs staged after the clip, family 2hs |
//! | 01-dressed | Paladin: cap, quilted armor, short sword, large shield | every hero drawn; families; helm and held items staged; the bow and crossbow staged skinned |
//! | 02-cast-1hs | casts Holy Bolt (101) east | an action clip of the 1hs family plays |
//! | 03-cast-2hs | swaps to cap, plate mail, two-handed sword; casts 101 | the swap keeps the hero drawn; 2hs family clip |
//! | 04-cast-hth | swaps to no items; casts 101 | hth family clip |
//! | 05-dying / 06-dead / 07-alive | one-handed look; `set_local_down` Death, Dead, None | death, dead, neutral clip |
//! | close-ups | every hero at the focus, eye at 380 HD | dumps only (small held items by eye) |
//! | 09-colours | round 3: the worn colours (Tal Rasha's armor on 11, socketed cap and short sword on the Paladin) | the key-104 body draw on the armor parts, key-112 copies staged; close-ups with and without the colours |
//! | 10-own-poses | round 3: two Amazons (10, 21) with the same bow and look, standing and walking | each its own bow copy staged; index buffers shared, vertex buffers its own |
//! | 11-enchant | round 5: the Barbarian (13) with Enchant (state 16) on its cap and two hand axes | both axes (2, 9) by the colour state, the cap (armor) uncoloured, an axe copy `#c2.9` staged; close-up 13 shows them |
//!
//! Round 3 also records when the looks' action clips arrived (they load after the looks, `actions_s`); the cast
//! cases wait for them.
//!
//! Dumps one frame per case (1920x1080).
//!
//!     client-equip --root <installed root> --out <dir> [--seed N] [--level 1] [--part a|b|all] [--prepare]
//!
//! `--part a` runs 00 to 04, `--part b` 05 to 07, 09, 10 and the close-ups (one launch each keeps the GPU hold under
//! 60 s: every launch pays the world open and staging, about 41 s); `all` (default) runs every case in one launch.
//!
//! `--prepare` opens no device: it loads every look on the CPU (`others::prepare`) before the GPU hold.
//! Exit 0 when every case passed, 2 otherwise.

#[cfg(all(windows, feature = "map-viewer"))]
fn main() {
    imp::finish(match imp::run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("client-equip: {e}");
            1
        }
    })
}

#[cfg(not(all(windows, feature = "map-viewer")))]
fn main() {
    eprintln!("client-equip needs Windows and the map-viewer feature");
    std::process::exit(1);
}

#[cfg(all(windows, feature = "map-viewer"))]
mod imp {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use d2r_render::locomotion::{HeroMotion, Locomotion as L};
    use d2r_render::world_frame::{LocalHero, OtherPlayer, OtherPlayerPose, PlayerCast, WorldFrameHost, WorldOpenOptions};
    use d2r_render::world_host::client::WorldScene;
    use d2r_render::equip::colour::{ColourItem, Quality};

    /// Round 4 exit diagnosis: `D2R_EQUIP_EXIT=terminate` (default, HOST POLICY of this batch: every dump and
    /// index.json are written and flushed by then) ends the process with TerminateProcess, which skips the DLL
    /// detach and the main thread's TLS destructors; `exit` keeps std::process::exit (ExitProcess, the r5 path).
    pub const EXIT_ENV: &str = "D2R_EQUIP_EXIT";

    #[cfg(windows)]
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn TerminateProcess(process: *mut core::ffi::c_void, code: u32) -> i32;
    }

    static DONE_AT: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

    fn since_done() -> String {
        DONE_AT.get().map_or("(no done)".into(), |t| format!("+{:.3} s", t.elapsed().as_secs_f32()))
    }

    /// The batch's process end (the run's results are written): names the exit path and its time after `done`.
    pub fn finish(code: i32) -> ! {
        use std::io::Write;
        let mode = std::env::var(EXIT_ENV).unwrap_or_else(|_| "terminate".into());
        println!("EQUIP exit call {mode} code {code} at {}", since_done());
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        if mode.trim() == "exit" {
            std::process::exit(code);
        }
        #[cfg(windows)]
        {
            // SAFETY: the pseudo handle of the own process; TerminateProcess does not return on success.
            unsafe {
                TerminateProcess(GetCurrentProcess(), code as u32);
            }
        }
        std::process::exit(code)
    }

    const ME: u32 = 1;
    const PALADIN: u8 = 3;
    const SORCERESS: u8 = 1;
    const HOLY_BOLT: u32 = 101;

    fn worn(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items.iter().map(|(c, l)| (c.to_string(), l.to_string())).collect()
    }

    fn one_hand() -> Vec<(String, String)> {
        worn(&[("cap", "head"), ("qui", "tors"), ("ssd", "rarm"), ("lrg", "larm")])
    }

    /// the Paladin with a scepter and a buckler (the user's captures: an ethereal scepter, an ethereal shield).
    fn ethereal_hand() -> Vec<(String, String)> {
        worn(&[("cap", "head"), ("qui", "tors"), ("scp", "rarm"), ("buc", "larm")])
    }

    /// the Paladin's colour inputs for `ethereal_hand` (`ethereal`: every worn item ethereal, helm and armor
    /// included: only the scepter and the buckler may draw see-through).
    fn ethereal_colours(ethereal: bool) -> std::sync::Arc<std::collections::BTreeMap<u32, Vec<(String, ColourItem)>>> {
        let mut m = (*colours()).clone();
        let item = |code: &str| ColourItem { code: code.into(), quality: Some(Quality::Normal), ethereal, ..Default::default() };
        m.insert(ME, ethereal_hand().into_iter().map(|(code, loc)| (loc, item(&code))).collect());
        std::sync::Arc::new(m)
    }

    fn avatar_worn() -> Vec<(String, String)> {
        worn(&[("cap", "head"), ("plt", "tors"), ("wnd", "rarm"), ("buc", "larm")])
    }

    fn two_hand() -> Vec<(String, String)> {
        worn(&[("cap", "head"), ("plt", "tors"), ("2hs", "rarm")])
    }

    /// (id, class, worn, expected family, offset from the local hero in act HD).
    fn others() -> Vec<(u32, u8, Vec<(String, String)>, &'static str, [f32; 2])> {
        vec![
            (10, 0, worn(&[("cap", "head"), ("qui", "tors"), ("sbw", "rarm")]), "bow", [-12., -6.]),
            (11, 1, worn(&[("uth", "tors"), ("sst", "rarm")]), "stf", [-6., -10.]),
            (12, 2, worn(&[("cap", "head"), ("wnd", "rarm")]), "1hs", [2., -12.]),
            (13, 4, worn(&[("cap", "head"), ("axe", "rarm"), ("axe", "larm")]), "1ss", [10., -8.]),
            (14, 5, worn(&[("cap", "head"), ("spr", "rarm")]), "2ht", [12., 2.]),
            (15, 6, worn(&[("cap", "head"), ("ktr", "rarm"), ("ktr", "larm")]), "ht2", [-12., 6.]),
            (16, 7, worn(&[("cap", "head"), ("mxb", "rarm")]), "xbw", [8., 10.]),
            (17, 6, worn(&[("clw", "rarm"), ("clw", "larm")]), "ht2", [-20., 0.]),
            (18, 1, worn(&[("cap", "head"), ("ob1", "rarm")]), "1hs", [18., -16.]),
            (19, 4, worn(&[("fla", "rarm"), ("buc", "larm")]), "1hs", [-4., 16.]),
            (21, 0, worn(&[("cap", "head"), ("qui", "tors"), ("sbw", "rarm")]), "bow", [-18., -10.]),
        ]
    }

    /// the worn colour inputs (what d2r-client's `worn_colour` hands over): Tal Rasha's armor (set
    /// record 79, CPU-checked selector (8, 18)) on unit 11; the Paladin's cap and short sword socketed with a perfect
    /// ruby and a perfect sapphire (gems.txt `transform`).
    fn colours() -> std::sync::Arc<std::collections::BTreeMap<u32, Vec<(String, ColourItem)>>> {
        let item = |code: &str, q: Quality| ColourItem { code: code.into(), quality: Some(q), ..Default::default() };
        let mut m = std::collections::BTreeMap::new();
        m.insert(11, vec![("tors".to_string(), ColourItem { quality_row: Some(79), ..item("uth", Quality::Set) })]);
        // Enchant (states.txt 16: weap, cred) on the Barbarian: the hand axes take (Transform 2, cred 9), the
        // cap (armor) none.
        let enchanted = |code: &str| ColourItem { unit_states: vec![16], ..item(code, Quality::Normal) };
        m.insert(13, vec![("head".to_string(), enchanted("cap")), ("rarm".to_string(), enchanted("axe")), ("larm".to_string(), enchanted("axe"))]);
        m.insert(ME, vec![
            ("head".to_string(), ColourItem { first_socket: Some("gpr".into()), ..item("cap", Quality::Normal) }),
            ("rarm".to_string(), ColourItem { first_socket: Some("gpb".into()), ..item("ssd", Quality::Normal) }),
        ]);
        std::sync::Arc::new(m)
    }

    /// the Sorceress avatar's colour inputs (case 00, its worn list `avatar_worn`): cap + perfect ruby,
    /// plate mail + perfect emerald, wand + perfect sapphire; the buckler plain.
    fn avatar_colours() -> std::sync::Arc<std::collections::BTreeMap<u32, Vec<(String, ColourItem)>>> {
        let item = |code: &str, gem: &str| ColourItem { code: code.into(), quality: Some(Quality::Normal), first_socket: Some(gem.into()), ..Default::default() };
        let mut m = (*colours()).clone();
        m.insert(ME, vec![("head".to_string(), item("cap", "gpr")), ("tors".to_string(), item("plt", "gpg")), ("rarm".to_string(), item("wnd", "gpb"))]);
        std::sync::Arc::new(m)
    }

    /// (armor part groups drawn tinted, held codes bound with a colour) of the avatar in a tint report.
    fn avatar_tint(r: &serde_json::Value) -> (u64, Vec<String>) {
        let groups = r["avatar"]["groupsTintedThisFrame"].as_u64().unwrap_or(0);
        let held = r["avatarHeld"]["bound"].as_object().map(|b| b.iter().filter(|(_, v)| !v.is_null()).map(|(k, _)| k.clone()).collect()).unwrap_or_default();
        (groups, held)
    }

    struct Args {
        root: PathBuf,
        out: PathBuf,
        seed: u32,
        level: String,
        at: [f32; 2],
        prepare: bool,
        /// `a` = 00 to 04, `b` = 05 to 07, 09, 10 and the close-ups, `all` = every case (one launch each: holds under 60 s).
        /// `e` = 12-ethereal only (also in `b` and `all`).
        part: String,
    }

    fn args() -> Result<Args, String> {
        let mut a = Args { root: ".".into(), out: "client-equip".into(), seed: 0x1300, level: "1".into(), at: [-24.0, 24.0], prepare: false, part: "all".into() };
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
                "--part" => a.part = v()?,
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
                label: Some("client-equip readback"),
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

    fn player(id: u32, class: u8, at: [f32; 2], worn: Vec<(String, String)>) -> OtherPlayer {
        // unit 21 walks in place (another pose of the same bow and look as unit 10).
        let mode = if id == 21 { L::TownWalk } else { L::TownNeutral };
        OtherPlayer { id, generation: 1, class, ground_hd: at, pose: OtherPlayerPose::Loco(HeroMotion { mode, rate: 1. }), worn, corpse_of: None }
    }

    type Look = Option<(String, String, Vec<String>)>;

    fn has_helm(l: &Look) -> bool {
        l.as_ref().is_some_and(|l| l.2.iter().any(|u| u.contains("cap_hat")))
    }

    pub fn run() -> Result<i32, String> {
        let a = args()?;
        let t0 = Instant::now();
        let mut looks: Vec<(u8, Vec<(String, String)>)> = vec![(PALADIN, one_hand()), (PALADIN, two_hand()), (PALADIN, vec![]), (PALADIN, ethereal_hand())];
        looks.extend(others().into_iter().map(|o| (o.1, o.2)));
        if a.prepare {
            if let Some(g) = d2r_assets::gamefiles::init_from_env().map_err(|e| e.0)? {
                println!("EQUIP GAMEFILES mirror {}", g.mirror().display());
            }
            // The avatar's dressed look reads the same files (warms them for the avatar's dressing thread).
            let mut looks = looks.clone();
            looks.push((SORCERESS, avatar_worn()));
            for line in d2r_render::world_host::others::prepare(&a.root, &looks)? {
                println!("EQUIP prepared {line}");
            }
            println!("EQUIP prepared on the CPU {:.1} s", t0.elapsed().as_secs_f32());
            return Ok(0);
        }
        std::fs::create_dir_all(&a.out).map_err(|e| e.to_string())?;
        // Every look loads on the tracker's thread while the world opens. Round 5 (r12a): the game
        // storage is activated first; otherwise the first looks' item files are read before
        // `WorldScene::open` activates it and fail as missing paths (the Paladin 1hs / 2hs looks).
        d2r_assets::gamefiles::init_from_env().map_err(|e| e.0)?;
        let mut early = d2r_render::world_host::others::Others::new(a.root.clone());
        for (class, w) in &looks {
            early.prewarm(*class, w);
        }
        let grab = Rc::new(RefCell::new(Grab::default()));
        let mut present = present_into(grab.clone());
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
        let off = |d: [f32; 2]| [start[0] + d[0], start[1] + d[1]];
        host.set_focus(start);
        // The Sorceress avatar first (it loads while the looks stage), the Paladin after case 00.
        host.set_local_hero(Some(LocalHero { player: ME, class: SORCERESS, ground_hd: start }));
        host.set_local_worn(Some(avatar_worn()));
        host.set_worn_colours(avatar_colours()); // the avatar's own (the Paladin's at the switch)
        host.install_others(early);
        let open_s = t0.elapsed().as_secs_f32();
        println!("EQUIP open level {} {open_s:.1} s, start HD [{:.1}, {:.1}]", a.level, start[0], start[1]);
        let crowd: Vec<OtherPlayer> = others().into_iter().map(|(id, class, w, _, d)| player(id, class, off(d), w)).collect();
        let want = crowd.len();
        let deadline = Instant::now() + Duration::from_secs(240);
        // the staging timeline (when each gate first holds, seconds since start and frame).
        let mut gates: [Option<(f32, u64)>; 4] = [None; 4];
        loop {
            host.set_other_players(crowd.clone());
            frames += 1;
            host.frame(&mut present)?;
            let (settled, drawn) = host.others_state();
            let now = [host.resident(), settled, drawn[0] == want, host.player_ready()];
            for (i, name) in ["terrain resident", "looks settled", "every hero staged", "avatar ready"].iter().enumerate() {
                if now[i] && gates[i].is_none() {
                    gates[i] = Some((t0.elapsed().as_secs_f32(), frames));
                    println!("EQUIP gate {name} at {:.1} s, frame {frames} (staged {drawn:?})", t0.elapsed().as_secs_f32());
                }
            }
            if now.iter().all(|&g| g) {
                break;
            }
            if Instant::now() > deadline {
                return Err(format!("resident {} settled {settled} staged {drawn:?} ready {} after 240 s", host.resident(), host.player_ready()));
            }
        }
        let staged_s = t0.elapsed().as_secs_f32();
        println!("EQUIP heroes staged {staged_s:.1} s after {frames} frames");
        // the action clips and the colour programs arrive after the looks (the frames keep drawing).
        let mut actions_s = None;
        let mut tint_s = None;
        let mut note_ready = |host: &mut WorldScene| {
            let (tint, actions) = host.equip_ready();
            if tint && tint_s.is_none() {
                tint_s = Some(t0.elapsed().as_secs_f32());
                println!("EQUIP colour programs ready {:.1} s", t0.elapsed().as_secs_f32());
            }
            if actions && actions_s.is_none() {
                actions_s = Some(t0.elapsed().as_secs_f32());
                println!("EQUIP action clips of every look loaded {:.1} s", t0.elapsed().as_secs_f32());
            }
        };
        let device = host.device().clone();
        let (run_a, run_b, run_e) = match a.part.as_str() {
            "a" => (true, false, false),
            "b" => (false, true, true),
            "e" => (false, false, true),
            "all" => (true, true, true),
            p => return Err(format!("--part {p}: a, b, e or all")),
        };
        println!("EQUIP part {} (cases{}{})", a.part, if run_a { " 00 to 04" } else { "" }, if run_b { " 05 to 07, 09, 10, close-ups" } else { "" });
        if run_e {
            println!("EQUIP part {}: case 12-ethereal", a.part);
        }
        let mut rows = Vec::new();
        let mut failed = 0;
        const CLOSE_HD: f32 = 380.; // the zoom-depth near plane is about the eye distance - 335 HD (230 gave -105: invalid)
        // 00: the Sorceress avatar dressed (a body set with the worn part variants and the helm, swapped in when
        // its thread is done; the old set draws meanwhile).
        if run_a {
            let at = Instant::now();
            let mut drawn_without = 0usize;
            let mut state = host.avatar_dress();
            // and the avatar's colours (armor part groups and the coloured held codes: cap, wnd).
            let mut tint = avatar_tint(&host.tint_report());
            let tinted = |t: &(u64, Vec<String>)| t.0 > 0 && t.1.len() >= 2;
            while !(state.0.is_some() && !state.1 && tinted(&tint)) && at.elapsed().as_secs_f32() < 60. {
                host.set_other_players(crowd.clone());
                frames += 1;
                host.frame(&mut present)?;
                drawn_without += usize::from(!host.player_ready());
                state = host.avatar_dress();
                tint = avatar_tint(&host.tint_report());
                note_ready(&mut host);
            }
            let dress_s = at.elapsed().as_secs_f32();
            let report = host.tint_report();
            println!("EQUIP 00-avatar colours after {dress_s:.2} s: {tint:?} avatar {} held {}", report["avatar"], report["avatarHeld"]);
            let mut dumps = Vec::new();
            for (file, distance, coloured) in [("00-avatar-dressed.png", None, true), ("close-avatar-dressed.png", Some(CLOSE_HD), true), ("close-avatar-dressed-uncoloured.png", Some(CLOSE_HD), false)] {
                if !coloured {
                    host.set_worn_colours(std::sync::Arc::new(Default::default()));
                }
                host.foot_distance(distance);
                for i in 0..4 {
                    host.set_other_players(crowd.clone());
                    grab.borrow_mut().want = i == 3;
                    frames += 1;
                    host.frame(&mut present)?;
                }
                let path = a.out.join(file);
                dumps.push(save(&grab, Some(&device), &path).map_or_else(|e| format!("dump error {e}"), |()| file.to_string()));
            }
            host.foot_distance(None);
            let plain = avatar_tint(&host.tint_report());
            host.set_worn_colours(avatar_colours());
            let key = state.0.clone().unwrap_or_default();
            let ok = key.contains("hvy") && key.contains("Some(") && drawn_without == 0 && tinted(&tint) && plain.0 == 0 && plain.1.is_empty();
            println!("EQUIP 00-avatar colours: coloured {tint:?}, without inputs {plain:?}");
            if !ok {
                failed += 1;
            }
            println!("EQUIP 00-avatar: dressed {key:?} after {dress_s:.2} s, frames without the avatar {drawn_without}, dumps {dumps:?} {}", if ok { "OK" } else { "FAIL" });
            rows.push(serde_json::json!({"case": "00-avatar", "worn": avatar_worn(), "dressed": key, "dress_s": dress_s, "frames_without": drawn_without, "dumps": dumps, "colours": {"tinted": tint, "without_inputs": plain, "report": report}, "ok": ok}));
            // 00b (ZIP 47d user report Q30: a Sorceress with a two-handed sword shows no weapon): the avatar wears each
            // two-handed sword code in turn (weapons.txt 2handedwclass 2hs; bsw is a one-or-two-handed sword the
            // Sorceress holds in both hands). Pass: the code is staged on the avatar and the avatar family is 2hs.
            for code in ["2hs", "clm", "gis", "bsw", "flb", "gsd"] {
                let at = Instant::now();
                host.set_local_worn(Some(worn(&[("cap", "head"), ("plt", "tors"), (code, "rarm")])));
                let staged = |host: &WorldScene| host.tint_report()["avatarHeld"]["staged"].as_array().is_some_and(|s| s.iter().any(|c| c.as_str() == Some(code)));
                let mut frames_case = 0u32;
                while !(staged(&host) && d2r_render::weaponcast::weapon_class().token() == "2hs") && at.elapsed().as_secs_f32() < 20. {
                    host.set_other_players(crowd.clone());
                    frames += 1;
                    frames_case += 1;
                    host.frame(&mut present)?;
                    note_ready(&mut host);
                }
                let wait_s = at.elapsed().as_secs_f32();
                let family = d2r_render::weaponcast::weapon_class().token().to_string();
                let held = host.tint_report()["avatarHeld"]["staged"].clone();
                let file = format!("00b-avatar-{code}.png");
                for i in 0..4 {
                    host.set_other_players(crowd.clone());
                    grab.borrow_mut().want = i == 3;
                    frames += 1;
                    host.frame(&mut present)?;
                }
                let dump = save(&grab, Some(&device), &a.out.join(&file)).map_or_else(|e| format!("dump error {e}"), |()| file.clone());
                let ok = staged(&host) && family == "2hs";
                if !ok {
                    failed += 1;
                }
                println!("EQUIP 00b-avatar-{code}: family {family}, staged {held}, after {wait_s:.2} s ({frames_case} frames), dump {dump} {}", if ok { "OK" } else { "FAIL" });
                rows.push(serde_json::json!({"case": format!("00b-avatar-{code}"), "family": family, "staged": held, "wait_s": wait_s, "dump": dump, "ok": ok}));
            }
            // 00c (Q30, the live sequence): the avatar holds `from`, starts `skill` toward a point east, and while that
            // clip plays the hand is lifted (the client drops rarm from local_worn at the click) and the two-handed
            // sword is worn. Pass: 2hs staged and family 2hs within 20 s (the switch waits for the cast to end).
            for (label, skill, from) in [("firebolt", 36u32, "sst"), ("attack", 0, "sst"), ("throw", 2, "opl")] {
                let has = |host: &WorldScene, c: &str| host.tint_report()["avatarHeld"]["staged"].as_array().is_some_and(|s| s.iter().any(|x| x.as_str() == Some(c)));
                host.set_local_worn(Some(worn(&[("cap", "head"), ("plt", "tors"), (from, "rarm")])));
                let at = Instant::now();
                while !has(&host, from) && at.elapsed().as_secs_f32() < 20. {
                    host.set_other_players(crowd.clone());
                    frames += 1;
                    host.frame(&mut present)?;
                }
                let cast = host.player_cast(PlayerCast { skill, target_xz: off([30., 0.]) });
                host.set_other_players(crowd.clone());
                frames += 1;
                host.frame(&mut present)?;
                let busy_at_lift = host.player_busy();
                host.set_local_worn(Some(worn(&[("cap", "head"), ("plt", "tors")])));
                for _ in 0..3 {
                    host.set_other_players(crowd.clone());
                    frames += 1;
                    host.frame(&mut present)?;
                }
                host.set_local_worn(Some(worn(&[("cap", "head"), ("plt", "tors"), ("2hs", "rarm")])));
                let worn_at = Instant::now();
                let mut busy_frames = 0u32;
                while !(has(&host, "2hs") && d2r_render::weaponcast::weapon_class().token() == "2hs") && worn_at.elapsed().as_secs_f32() < 20. {
                    busy_frames += u32::from(host.player_busy());
                    host.set_other_players(crowd.clone());
                    frames += 1;
                    host.frame(&mut present)?;
                }
                let wait_s = worn_at.elapsed().as_secs_f32();
                let family = d2r_render::weaponcast::weapon_class().token().to_string();
                let held = host.tint_report()["avatarHeld"]["staged"].clone();
                let file = format!("00c-avatar-{label}.png");
                for i in 0..4 {
                    host.set_other_players(crowd.clone());
                    grab.borrow_mut().want = i == 3;
                    frames += 1;
                    host.frame(&mut present)?;
                }
                let dump = save(&grab, Some(&device), &a.out.join(&file)).map_or_else(|e| format!("dump error {e}"), |()| file.clone());
                let ok = has(&host, "2hs") && family == "2hs";
                if !ok {
                    failed += 1;
                }
                println!("EQUIP 00c-avatar-{label}: {from} then skill {skill} ({cast:?}), busy at the lift {busy_at_lift}, busy frames after the 2hs wear {busy_frames}; family {family}, staged {held}, after {wait_s:.2} s, dump {dump} {}", if ok { "OK" } else { "FAIL" });
                rows.push(serde_json::json!({"case": format!("00c-avatar-{label}"), "skill": skill, "from": from, "cast": format!("{cast:?}"), "busyAtLift": busy_at_lift, "busyFrames": busy_frames, "family": family, "staged": held, "wait_s": wait_s, "dump": dump, "ok": ok}));
            }
        }
        // The Paladin takes over: the avatar is dropped, the other player path draws the hero.
        host.drop_avatar();
        host.set_local_hero(Some(LocalHero { player: ME, class: PALADIN, ground_hd: start }));
        host.set_local_worn(Some(one_hand()));
        host.set_worn_colours(colours()); // the batch's avatar drop reset the hero's equipment state (round 4: the Paladin's inputs)
        let switch_at = Instant::now();
        while host.other_clip(ME).is_none() && switch_at.elapsed().as_secs_f32() < 30. {
            host.set_other_players(crowd.clone());
            frames += 1;
            host.frame(&mut present)?;
        }
        println!("EQUIP Paladin drawn {:.2} s after the avatar drop: {}", switch_at.elapsed().as_secs_f32(), host.other_clip(ME).is_some());
        let east = off([30., 0.]);
        // (name, local worn, expected local family, cast, seconds, dump time)
        let cases: [(&str, Vec<(String, String)>, &str, bool, f32, f32); 4] = [
            ("01-dressed", one_hand(), "1hs", false, 0.8, 0.5),
            ("02-cast-1hs", one_hand(), "1hs", true, 0.8, 0.3),
            ("03-cast-2hs", two_hand(), "2hs", true, 0.8, 0.3),
            ("04-cast-hth", vec![], "hth", true, 0.8, 0.3),
        ];
        for (name, local, family, cast, seconds, dump) in cases.into_iter().filter(|_| run_a) {
            host.set_local_worn(Some(local.clone()));
            let mut notes = Vec::new();
            // a cast waits for the look's action clips (they load after the look); 01 for the colours.
            let wait_at = Instant::now();
            loop {
                note_ready(&mut host);
                let (tint, actions) = host.equip_ready();
                if (if cast { actions } else { tint }) || wait_at.elapsed().as_secs_f32() > 60. {
                    break;
                }
                host.set_other_players(crowd.clone());
                frames += 1;
                host.frame(&mut present)?;
            }
            notes.push(format!("waited {:.2} s for the {}", wait_at.elapsed().as_secs_f32(), if cast { "action clips" } else { "colour programs" }));
            // A changed look: the hero stays drawn (the old actor) until the new look is loaded and drawn.
            let swap_at = Instant::now();
            let mut gaps = 0usize;
            loop {
                host.set_other_players(crowd.clone());
                frames += 1;
                host.frame(&mut present)?;
                if host.other_clip(ME).is_none() {
                    gaps += 1;
                }
                if host.other_look(ME).is_some_and(|l| l.1 == family) {
                    break;
                }
                if swap_at.elapsed().as_secs_f32() > 20. {
                    notes.push(format!("local look {:?} not in family {family} after 20 s", host.other_look(ME)));
                    break;
                }
            }
            notes.push(format!("look swap {:.2} s, frames without the hero {gaps}", swap_at.elapsed().as_secs_f32()));
            let mut cast_line = None;
            if cast {
                cast_line = Some(match host.player_cast(PlayerCast { skill: HOLY_BOLT, target_xz: east }) {
                    Ok(()) => "sent".to_string(),
                    Err(e) => format!("ERR {e}"),
                });
            }
            let case_at = Instant::now();
            let mut clips = std::collections::BTreeSet::new();
            let mut busy = false;
            let mut dumped = None;
            let mut items_staged = 0usize;
            while case_at.elapsed().as_secs_f32() < seconds || dumped.is_none() {
                host.set_other_players(crowd.clone());
                let due = dumped.is_none() && case_at.elapsed().as_secs_f32() >= dump;
                if due {
                    grab.borrow_mut().want = true;
                }
                frames += 1;
                host.frame(&mut present)?;
                busy |= host.player_busy();
                items_staged = items_staged.max(host.others_state().1[1]);
                if let Some((clip, moving, standing, _, _)) = host.other_clip(ME) {
                    let action = clip != moving && clip != standing;
                    clips.insert((clip, action));
                }
                if due {
                    let path = a.out.join(format!("{name}.png"));
                    dumped = Some(match save(&grab, Some(&device), &path) {
                        Ok(()) => path.file_name().unwrap().to_string_lossy().to_string(),
                        Err(e) => {
                            println!("EQUIP {name}: dump error {e}");
                            String::new()
                        }
                    });
                }
            }
            let look = host.other_look(ME);
            let mut ok = gaps == 0 && look.as_ref().is_some_and(|l| l.1 == family);
            ok &= has_helm(&look) == local.iter().any(|w| w.0 == "cap");
            if cast {
                ok &= cast_line.as_deref() == Some("sent") && busy && clips.iter().any(|c| c.1 && c.0.contains(family));
            }
            let mut crowd_rows = Vec::new();
            if name == "01-dressed" {
                // Skinned held items: the bow (Amazon) and the crossbow (class 7) staged with their item rigs.
                let (staged, rigs) = host.other_items();
                let skinned: Vec<&String> = staged.iter().filter(|k| k.contains('#')).collect();
                let good = ["short_bow", "crossbow", "flail"].iter().all(|u| skinned.iter().any(|k| k.contains(u))); // the flail's hand row
                ok &= good;
                println!("EQUIP {name}: skinned items staged {skinned:?}, rigs {rigs:?} {}", if good { "OK" } else { "FAIL" });
                crowd_rows.push(serde_json::json!({"skinned_staged": skinned, "rigs": rigs, "ok": good}));
                for (id, class, w, fam, _) in others() {
                    let l = host.other_look(id);
                    let good = l.as_ref().is_some_and(|l| l.1 == fam) && has_helm(&l) == w.iter().any(|x| x.0 == "cap");
                    ok &= good;
                    println!("EQUIP {name}: other {id} class {class} look {l:?} {}", if good { "OK" } else { "FAIL" });
                    crowd_rows.push(serde_json::json!({"id": id, "class": class, "worn": w, "want_family": fam, "look": l, "ok": good}));
                }
            }
            if !ok {
                failed += 1;
            }
            println!("EQUIP {name}: local look {look:?}, cast {cast_line:?}, busy {busy}, clips {clips:?}, item units {items_staged}, {notes:?} {}",
                if ok { "OK" } else { "FAIL" });
            rows.push(serde_json::json!({"case": name, "worn": local, "family": family, "look": look, "cast": cast_line, "busy": busy,
                "clips": clips.iter().map(|c| format!("{} (action {})", c.0, c.1)).collect::<Vec<_>>(), "item_units": items_staged,
                "others": crowd_rows, "notes": notes, "dump": dumped, "ok": ok}));
        }
        // The local hero's death on the other player path (`set_local_down`): dying plays the death clip once,
        // dead holds the dead clip, alive returns to locomotion. Back in the one-handed look first.
        host.set_local_worn(Some(one_hand()));
        let downs: [(&str, Option<OtherPlayerPose>, &str, f32); 3] =
            [("05-dying", Some(OtherPlayerPose::Death), "death", 1.2), ("06-dead", Some(OtherPlayerPose::Dead), "dead", 0.5), ("07-alive", None, "neutral", 0.6)];
        for (name, down, want, seconds) in downs.into_iter().filter(|_| run_b) {
            host.set_local_down(down);
            let case_at = Instant::now();
            let mut clips = std::collections::BTreeSet::new();
            let mut gaps = 0;
            let mut dumped = None;
            while case_at.elapsed().as_secs_f32() < seconds {
                host.set_other_players(crowd.clone());
                let due = dumped.is_none() && case_at.elapsed().as_secs_f32() >= seconds * 0.6;
                if due {
                    grab.borrow_mut().want = true;
                }
                frames += 1;
                host.frame(&mut present)?;
                match host.other_clip(ME) {
                    Some(c) => {
                        clips.insert(c.0);
                    }
                    None => gaps += 1,
                }
                if due {
                    let path = a.out.join(format!("{name}.png"));
                    dumped = Some(save(&grab, Some(&device), &path).map_or_else(|e| format!("dump error {e}"), |()| path.file_name().unwrap().to_string_lossy().to_string()));
                }
            }
            let last = host.other_clip(ME).map(|c| c.0);
            // dying plays the death clip once and then holds the dead clip, so 05 passes when the death clip
            // played and the last clip is death or dead (in part b no look swap delays the start: it ends in dead).
            let played = clips.iter().any(|c| c.contains(want));
            let last_ok = last.as_deref().is_some_and(|c| c.contains(want) || (want == "death" && c.contains("dead")));
            let ok = gaps == 0 && played && last_ok && host.other_look(ME).is_some_and(|l| l.1 == "1hs");
            if !ok {
                failed += 1;
            }
            println!("EQUIP {name}: down {down:?}, clips {clips:?}, last {last:?}, frames without the hero {gaps} {}", if ok { "OK" } else { "FAIL" });
            rows.push(serde_json::json!({"case": name, "down": format!("{down:?}"), "clips": clips, "last": last, "gaps": gaps, "dump": dumped, "ok": ok}));
        }
        // Round 3, 09 / 10: the worn colours and the per-unit skinned copies (one report of the other player path).
        if run_b {
            for _ in 0..3 {
                host.set_other_players(crowd.clone());
                frames += 1;
                host.frame(&mut present)?;
            }
            let r = host.tint_report();
            println!("EQUIP tint report {}", serde_json::to_string(&r).unwrap_or_default());
            // Round 4 report shape: per unit, one group per colour (`groups[i].receipt.tintedDraws`).
            let body = &r["body"]["11"];
            let tinted_draws: u64 = body["groups"].as_array().into_iter().flatten().filter(|g| g["tintedThisFrame"] == true).filter_map(|g| g["receipt"]["tintedDraws"].as_u64()).sum();
            let copies = r["copies"].as_object().cloned().unwrap_or_default();
            let coloured: Vec<&String> = copies.iter().filter(|(k, v)| k.contains("#c") && v["staged"] == true).map(|(k, _)| k).collect();
            let ok09 = r["tint"]["ready"] == true && body["groupsTintedThisFrame"].as_u64().unwrap_or(0) > 0 && tinted_draws > 0 && !coloured.is_empty();
            println!("EQUIP 09-colours: body 11 groups tinted {} ({tinted_draws} draws), coloured copies staged {coloured:?} {}", body["groupsTintedThisFrame"], if ok09 { "OK" } else { "FAIL" });
            rows.push(serde_json::json!({"case": "09-colours", "report": r, "coloured_staged": coloured, "ok": ok09}));
            let bows: Vec<(&String, &serde_json::Value)> = copies.iter().filter(|(k, v)| k.contains("short_bow") && (k.contains("#u10") || k.contains("#u21")) && v["staged"] == true).collect();
            let pair = r["copyPairs"].as_array().into_iter().flatten()
                .find(|p| ["a", "b"].iter().all(|x| p[*x].as_str().is_some_and(|k| k.contains("short_bow") && (k.contains("#u10") || k.contains("#u21")))) && p["a"].as_str().map(|k| k.contains("#u10")) != p["b"].as_str().map(|k| k.contains("#u10")))
                .cloned();
            // (meshes, vertex buffers shared, index buffers shared): own vertices, shared indices.
            let shared = pair.as_ref().and_then(|p| p["shared"].as_array().cloned()).unwrap_or_default();
            let n = shared.first().and_then(|x| x.as_u64()).unwrap_or(0);
            let ok10 = bows.len() == 2 && n > 0 && shared.get(1).and_then(|x| x.as_u64()) == Some(0) && shared.get(2).and_then(|x| x.as_u64()) == Some(n);
            println!("EQUIP 10-own-poses: bow copies staged {:?}, pair {pair:?} {}", bows.iter().map(|b| b.0).collect::<Vec<_>>(), if ok10 { "OK" } else { "FAIL" });
            rows.push(serde_json::json!({"case": "10-own-poses", "bows": bows.iter().map(|b| b.0).collect::<Vec<_>>(), "pair": pair, "ok": ok10}));
            // Round 5, 11: the colour state (Enchant) on the Barbarian's axes.
            let u13: Vec<String> = r["tint"]["units"]["13"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(String::from)).collect();
            let axes = u13.iter().filter(|l| l.contains(": axe (2, 9) state itemtrans")).count();
            let cap13 = u13.iter().any(|l| l.contains(": cap "));
            let axe_copy: Vec<&String> = copies.iter().filter(|(k, v)| k.contains("/axe/") && k.ends_with("#c2.9") && v["staged"] == true).map(|(k, _)| k).collect();
            let ok11 = r["tint"]["ready"] == true && axes == 2 && !cap13 && !axe_copy.is_empty();
            println!("EQUIP 11-enchant: unit 13 {u13:?}, axe copies {axe_copy:?} {}", if ok11 { "OK" } else { "FAIL" });
            rows.push(serde_json::json!({"case": "11-enchant", "unit13": u13, "axe_copies": axe_copy, "ok": ok11}));
            failed += i32::from(!ok09) + i32::from(!ok10) + i32::from(!ok11);
        }
        // Close-ups: each hero at the focus with the eye at CLOSE_HD (HD along the original view direction), so the
        // small held items can be checked by eye. Every look keeps its family and held items.
        host.foot_distance(Some(CLOSE_HD));
        let mut heroes: Vec<(u32, u8, Vec<(String, String)>, &str, [f32; 2])> = vec![(ME, PALADIN, one_hand(), "1hs", [0., 0.])];
        heroes.extend(others());
        let mut close = Vec::new();
        for (id, class, w, fam, d) in heroes.into_iter().filter(|_| run_b) {
            host.set_focus(off(d));
            for i in 0..4 {
                host.set_other_players(crowd.clone());
                if i == 3 {
                    grab.borrow_mut().want = true;
                }
                frames += 1;
                host.frame(&mut present)?;
            }
            let codes: Vec<&str> = w.iter().map(|x| x.0.as_str()).collect();
            let path = a.out.join(format!("close-{id}-{fam}-{}.png", codes.join("-")));
            let dump = save(&grab, Some(&device), &path).map_or_else(|e| format!("dump error {e}"), |()| path.file_name().unwrap().to_string_lossy().to_string());
            // the coloured heroes once more without their colours (the same frame setup).
            if id == ME || id == 11 {
                host.set_worn_colours(Default::default());
                for i in 0..4 {
                    host.set_other_players(crowd.clone());
                    grab.borrow_mut().want = i == 3;
                    frames += 1;
                    host.frame(&mut present)?;
                }
                let path = a.out.join(format!("close-{id}-{fam}-{}-uncoloured.png", codes.join("-")));
                let d = save(&grab, Some(&device), &path).map_or_else(|e| format!("dump error {e}"), |()| path.file_name().unwrap().to_string_lossy().to_string());
                println!("EQUIP close-up {id} without colours -> {d}");
                host.set_worn_colours(colours());
            }
            let look = host.other_look(id);
            println!("EQUIP close-up {id} class {class} {codes:?}: look {look:?} -> {dump}");
            close.push(serde_json::json!({"id": id, "class": class, "worn": w, "family": fam, "look": look, "dump": dump}));
        }
        host.foot_distance(None);
        host.set_focus(start);
        if run_b {
            rows.push(serde_json::json!({"case": "08-close-ups", "distance_hd": CLOSE_HD, "heroes": close}));
        }
        // Round 6, 12 (also: the scepter draws its own unit `scepter/scepter.json`, not its gfx `mac` mace)
        // Round 6, 12: ethereal scepter and buckler on the Paladin (helm and armor ethereal too): the control (same
        // look, not ethereal) draws nothing through the fade rows; ethereal draws the scepter (mode 1, 0.5) and the
        // buckler (mode 2, 0.75) through them, the helm and the armor opaque. Close-ups and the normal view of both.
        if run_e {
            let before = host.other_look(ME);
            host.set_local_worn(Some(ethereal_hand()));
            host.set_worn_colours(ethereal_colours(false));
            let at = Instant::now();
            while (host.other_look(ME) == before || !host.equip_ready().0) && at.elapsed().as_secs_f32() < 20. {
                host.set_other_players(crowd.clone());
                frames += 1;
                host.frame(&mut present)?;
            }
            let look = host.other_look(ME);
            println!("EQUIP 12-ethereal look after {:.2} s: {look:?}", at.elapsed().as_secs_f32());
            let eth = |r: &serde_json::Value| r["tint"]["ethereal"].clone();
            let mut dumps = Vec::new();
            let mut reports = Vec::new();
            let mut drawn = [0u64; 2];
            for (k, ethereal) in [(0usize, false), (1, true)] {
                host.set_worn_colours(ethereal_colours(ethereal));
                // Ethereal: wait for the fade rows (they compile after the colour programs) and the first draw.
                let wait = Instant::now();
                loop {
                    host.set_other_players(crowd.clone());
                    frames += 1;
                    host.frame(&mut present)?;
                    let e = eth(&host.tint_report());
                    let n = e["drawnLastFrame"].as_u64().unwrap_or(0);
                    if !ethereal || n > 0 || e["note"].as_str().is_some_and(|x| x.starts_with("WITHHELD")) || wait.elapsed().as_secs_f32() > 20. {
                        break;
                    }
                }
                for (file, distance) in [("normal", None), ("close", Some(CLOSE_HD))] {
                    host.foot_distance(distance);
                    for i in 0..4 {
                        host.set_other_players(crowd.clone());
                        grab.borrow_mut().want = i == 3;
                        frames += 1;
                        host.frame(&mut present)?;
                    }
                    let name = format!("12-ethereal-{}-{file}.png", if ethereal { "on" } else { "control" });
                    let path = a.out.join(&name);
                    dumps.push(save(&grab, Some(&device), &path).map_or_else(|e| format!("dump error {e}"), |()| name.clone()));
                }
                host.foot_distance(None);
                let e = eth(&host.tint_report());
                drawn[k] = e["drawnLastFrame"].as_u64().unwrap_or(0);
                println!("EQUIP 12-ethereal {}: {e}", if ethereal { "on" } else { "control" });
                reports.push(e);
            }
            // Round 6 diagnosis (r17e: the scepter drew nothing, the buckler drew see-through): 1 = the weighted row
            // with depth compare Always and no layer depth row; 2 = every ethereal slot forced to mode 2. Close-ups
            // with the ethereal colours on; evidence only, not part of the verdict.
            let mut diag = Vec::new();
            for (d, tag) in [(1u8, "always"), (2, "mode2")] {
                host.ethereal_diag(d);
                host.foot_distance(Some(CLOSE_HD));
                for i in 0..6 {
                    host.set_other_players(crowd.clone());
                    grab.borrow_mut().want = i == 5;
                    frames += 1;
                    host.frame(&mut present)?;
                }
                let name = format!("12-ethereal-diag-{tag}-close.png");
                let path = a.out.join(&name);
                dumps.push(save(&grab, Some(&device), &path).map_or_else(|e| format!("dump error {e}"), |()| name.clone()));
                let e = eth(&host.tint_report());
                println!("EQUIP 12-ethereal diag {tag}: draws {} units {}", e["draws"], e["units"]);
                diag.push(serde_json::json!({"diag": d, "tag": tag, "report": e}));
            }
            host.ethereal_diag(0);
            host.foot_distance(None);
            let units: Vec<String> = reports[1]["units"][ME.to_string()].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(String::from)).collect();
            let want_units = ["5: mode 1 visibility 0.50", "7: mode 2 visibility 0.75"];
            let ok12 = drawn[0] == 0 && drawn[1] > 0 && units == want_units && look.as_ref().is_some_and(|l| l.1 == "1hs" && l.2.iter().any(|u| u.ends_with("weapon/scepter/scepter.json")));
            println!("EQUIP 12-ethereal: control draws {}, ethereal draws {}, unit {ME} {units:?}, dumps {dumps:?} {}", drawn[0], drawn[1], if ok12 { "OK" } else { "FAIL" });
            rows.push(serde_json::json!({"case": "12-ethereal", "worn": ethereal_hand(), "look": look, "drawn": drawn, "units": units, "reports": reports, "diag": diag, "dumps": dumps, "ok": ok12}));
            failed += i32::from(!ok12);
            host.set_local_worn(Some(one_hand()));
            host.set_worn_colours(colours());
        }
        let n_run = rows.iter().filter(|r| r["case"] != "08-close-ups").count();
        let index = serde_json::json!({"seed": a.seed, "level": a.level, "extent": [1920, 1080], "start_hd": start, "frames_total": frames,
            "part": a.part, "seconds": t0.elapsed().as_secs_f32(), "open_s": open_s, "staged_s": staged_s, "gates_s_frame": gates, "actions_s": actions_s, "tint_s": tint_s, "cases": rows});
        std::fs::write(a.out.join("index.json"), serde_json::to_vec_pretty(&index).unwrap()).map_err(|e| e.to_string())?;
        println!("EQUIP done {:.1} s, {} cases, {failed} failed, {frames} frames; action clips {actions_s:?} s, colour programs {tint_s:?} s", t0.elapsed().as_secs_f32(), n_run);
        let code = if failed == 0 { 0 } else { 2 };
        // The exit watchdog of client-other-players: the process exits D2R_EQUIP_EXIT_WAIT seconds (default 8, HOST
        // POLICY of this batch) after `done` so the hold stays bounded.
        let wait = std::env::var("D2R_EQUIP_EXIT_WAIT").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(8.);
        let done_at = *DONE_AT.get_or_init(Instant::now);
        std::thread::spawn(move || {
            while done_at.elapsed().as_secs_f32() < wait {
                std::thread::sleep(Duration::from_millis(100));
            }
            println!("EQUIP exit watchdog {:.1} s after done; exiting {code}", done_at.elapsed().as_secs_f32());
            finish(code);
        });
        drop(device);
        host.teardown(&mut |what: &str| println!("EQUIP teardown {what} at +{:.3} s", done_at.elapsed().as_secs_f32()));
        println!("EQUIP teardown returned at {}", since_done());
        drop((present, grab));
        println!("EQUIP run locals dropped at {}", since_done());
        Ok(code)
    }
}
