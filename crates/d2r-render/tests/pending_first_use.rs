//! A skill's first use is still being built when its area, act, picture mode or process ends.
//!
//! Real worlds on a headless device, opened, leased and closed as the client does, with an empty cache, so every
//! first use is a real build. Each scenario is a process of its own: a hang ends it and fails its test.
//!
//!     D2R_CLIENT_WORLD_ROOT=<game> D2R_TRANSLATOR=<program> \
//!         cargo test --release -p d2r-render --features map-viewer --test pending_first_use -- --ignored
#![cfg(feature = "map-viewer")]

use d2r_render::locomotion::{HeroMotion, Locomotion};
use d2r_render::map_particles::{ParticleEffect, cast, castspawn};
use d2r_render::world_frame::{LocalHero, PlayerCast, WorldFrameHost, WorldOpenOptions, WorldUnitCommand};
use d2r_render::world_host::app_device::{self, AppGpu, Host, ImmutableRetention};
use d2r_render::world_host::client::WorldScene;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SCENARIO: &str = "D2R_PENDING_SCENARIO";
const NECROMANCER: u8 = 2;
/// Poison Nova: many missiles around the hero, bright and wide.
const NOVA: u32 = 92;
/// Bone Spear, never cast before the point where it is checked.
const SPEAR: u32 = 84;
const BOLT: &str = "data/hd/vfx/particles/missiles/firebolt/vfx_firebolt_trail.particles";
const PILLAR: &str = "data/hd/vfx/particles/overlays/object/horadric_light/FX_Horadric_Light.particles";
const ACT1: &str = "1";
const ACT2: &str = "40";
/// One world open, load or close may take this long; anything longer counts as a hang.
const PATIENCE: Duration = Duration::from_secs(90);

const EXTENT: [u32; 2] = [1280, 720];
const BACKEND: &str = if cfg!(windows) { "dx12" } else { "vulkan" };

fn root() -> PathBuf {
    std::env::var_os("D2R_CLIENT_WORLD_ROOT").map(PathBuf::from).expect("D2R_CLIENT_WORLD_ROOT")
}

struct Client {
    gpu: Arc<AppGpu>,
    retained: Arc<ImmutableRetention>,
}

struct World {
    host: WorldScene,
    at: [f32; 2],
}

impl Client {
    fn new() -> Self {
        if d2r_assets::gamefiles::init_from_env().unwrap().is_none() {
            d2r_assets::gamefiles::init(&d2r_assets::app_paths::cache_root()).unwrap();
        }
        castspawn::set_hero_class(Some(NECROMANCER));
        let (gpu, retained) = app_device::negotiate_headless().unwrap().expect("a GPU");
        Self { gpu, retained }
    }

    fn open(&self, level: &str) -> World {
        let options = WorldOpenOptions {
            root: root(),
            extent: EXTENT,
            backend: BACKEND.into(),
            seed: 518_106_277,
            level: level.into(),
            difficulty: "0".into(),
        };
        let ticket = self.gpu.reserve(&self.retained, Host::World).unwrap();
        let mut host = WorldScene::open_leased(options, Some(NECROMANCER), ticket, Arc::default()).unwrap();
        host.install_monsters(&[], d2r_render::map_monsters::DRAW_UNITS_MAX as u32).unwrap();
        let at = host.plan_to_act_hd(d2r_render::world_host::generated::plan_start().unwrap());
        host.player_class(NECROMANCER);
        host.set_local_worn(Some(Vec::new()));
        host.set_fixed_dt(Some(1. / 60.));
        World { host, at }
    }

    fn healthy(&self) {
        self.gpu.check_health().unwrap();
    }
}

impl World {
    fn frame(&mut self) {
        self.host.set_focus(self.at);
        self.host.set_local_hero(Some(LocalHero { player: 1, class: NECROMANCER, ground_hd: self.at }));
        self.host.set_local_motion(Some(HeroMotion { mode: Locomotion::TownNeutral, rate: 1. }));
        self.host.frame(&mut |_: &wgpu::Device, _: &wgpu::Queue, _: &mut wgpu::CommandEncoder, _: &wgpu::Texture| {}).unwrap();
    }

    fn until(&mut self, what: &str, done: impl Fn(&WorldScene) -> bool) {
        let end = Instant::now() + PATIENCE;
        while !done(&self.host) {
            assert!(Instant::now() < end, "{what}: not reached; {} effects wait, loading screen: {:?}", cast::first_use_waiting(), castspawn::wait());
            self.frame();
        }
    }

    /// As the loading screen: until the hero and the effects of the start are there, and nothing builds.
    fn ready(&mut self) {
        self.until("ready", |h| h.resident() && h.player_ready() && castspawn::wait().is_none());
        self.until("nothing building", |_| cast::first_use_waiting() == 0);
    }

    fn cast(&mut self, skill: u32) {
        self.host.player_cast(PlayerCast { skill, target_xz: [self.at[0] + 40., self.at[1]] }).unwrap();
    }

    /// Player effects of `skill` in this world (every skill for `None`): how many there are, and how many were drawn.
    fn effects(&mut self, skill: Option<u32>) -> (usize, usize) {
        let (scene, ..) = self.host.stage_parts().unwrap();
        let of = || scene.p_streamer.casts.iter().filter(|fx| fx.report.class_skill.is_some_and(|s| skill.is_none_or(|k| k == s)));
        (of().count(), of().filter(|fx| fx.report.drawn_max > 0).count())
    }

    /// Cast [`NOVA`] for the first time; its effects are still being built when this returns.
    fn first_nova(&mut self) {
        assert_eq!(cast::first_use_waiting(), 0);
        self.cast(NOVA);
        self.until("the build starts", |_| cast::first_use_waiting() > 0);
    }

    /// `skill` works here: its effects are drawn, and nothing is left waiting.
    fn works(&mut self, skill: u32) {
        self.until("earlier casts end", |_| cast::first_use_waiting() == 0);
        for _ in 0..180 {
            self.frame();
        }
        assert_eq!(self.effects(Some(skill)), (0, 0), "skill {skill} is idle before the cast");
        self.cast(skill);
        let mut most = 0;
        for _ in 0..240 {
            self.frame();
            most = most.max(self.effects(Some(skill)).1);
        }
        // The simulation advances at a fixed rate. An uncapped device can finish 240 frames
        // before the compiler completes its first use, so also bound that wait in wall time.
        self.until(&format!("skill {skill} first use"), |_| cast::first_use_waiting() == 0);
        assert!(most > 0, "skill {skill}: no effect was drawn");
        assert_eq!(cast::first_use_waiting(), 0, "skill {skill}: still waiting");
    }

    fn close(self) {
        let t = Instant::now();
        self.host.close().unwrap();
        assert!(t.elapsed() < Duration::from_secs(20), "the close took {:?}", t.elapsed());
    }
}

fn area_left(c: &Client) {
    let mut w = c.open(ACT1);
    w.ready();
    let home = w.at;
    w.first_nova();
    // A waypoint or portal inside the act: other ground, no unit of the old area.
    w.at = [home[0] - 900., home[1] - 300.];
    w.host.feed_units(vec![WorldUnitCommand::Reset]);
    w.frame();
    w.ready();
    c.healthy();
    w.works(NOVA);
    w.works(SPEAR);
    w.at = home;
    w.ready();
    w.works(NOVA);
    w.close();
}

fn act_changed(c: &Client) {
    let mut w = c.open(ACT1);
    w.ready();
    w.first_nova();
    w.close();
    let mut w = c.open(ACT2);
    w.frame();
    assert_eq!(w.effects(None), (0, 0), "an effect of Act 1 is in Act 2");
    w.ready();
    for _ in 0..60 {
        w.frame();
        assert_eq!(w.effects(None), (0, 0), "an effect of Act 1 arrived in Act 2");
    }
    c.healthy();
    w.works(NOVA);
    // Back again, with another build pending.
    w.cast(SPEAR);
    w.until("the build starts", |_| cast::first_use_waiting() > 0);
    w.close();
    let mut w = c.open(ACT1);
    w.ready();
    assert_eq!(w.effects(None), (0, 0));
    w.works(NOVA);
    w.works(SPEAR);
    w.close();
}

fn legacy_switched(c: &Client) {
    let mut w = c.open(ACT1);
    w.ready();
    w.first_nova();
    // The client draws the classic picture and no world frame meanwhile (`note_legacy_frame_presented`).
    castspawn::set_legacy_2d(true);
    w.host.stage_parts().unwrap().0.pause_for_legacy_2d();
    std::thread::sleep(Duration::from_secs(2));
    castspawn::set_legacy_2d(false);
    w.ready();
    c.healthy();
    w.works(NOVA);
    // The cast and the switch in the same frame, and the act left in the classic picture.
    w.cast(SPEAR);
    castspawn::set_legacy_2d(true);
    w.host.stage_parts().unwrap().0.pause_for_legacy_2d();
    std::thread::sleep(Duration::from_millis(300));
    castspawn::set_legacy_2d(false);
    w.close();
    let mut w = c.open(ACT2);
    w.ready();
    assert_eq!(w.effects(None), (0, 0));
    w.works(SPEAR);
    w.close();
}

/// Back to character select with a build pending, and into a world again.
fn menu(c: &Client) {
    use d2r_render::world_host::frontend::{FrontendScene, specs::stage_specs};
    let mut w = c.open(ACT1);
    w.ready();
    w.first_nova();
    w.close();
    println!("MENU");
    let root = root();
    let ticket = c.gpu.reserve(&c.retained, Host::Stage).unwrap();
    let (specs, _) = stage_specs(&root, false, true, None).unwrap();
    let mut stage = FrontendScene::open_leased(root, BACKEND, EXTENT, &specs, ticket).unwrap();
    stage.select(0, None).unwrap();
    for _ in 0..90 {
        stage.frame(&mut |_, _, _, _| {}).unwrap();
        assert_eq!(cast::first_use_waiting(), 0, "the menu waits for a skill of the last world");
    }
    stage.close().unwrap();
    println!("MENU DONE");
    c.healthy();
    let mut w = c.open(ACT2);
    w.ready();
    w.works(NOVA);
    w.close();
}

/// The hero's skills are prepared in every world, and a cast then finds its effects there.
fn prepared(c: &Client) {
    let mut w = c.open(ACT1);
    w.ready();
    cast::prewarm_skills(&[NOVA, SPEAR]);
    w.until("the preparation starts", |_| cast::first_use_waiting() > 0);
    w.close();
    for level in [ACT2, ACT1] {
        let mut w = c.open(level);
        w.ready();
        cast::prewarm_skills(&[NOVA, SPEAR]);
        assert!(cast::first_use_waiting() > 0, "nothing is prepared in level {level}");
        w.until("prepared", |_| cast::first_use_waiting() == 0);
        w.cast(NOVA);
        for _ in 0..30 {
            w.frame();
            assert_eq!(cast::first_use_waiting(), 0, "the prepared skill waits");
        }
        w.works(SPEAR);
        w.close();
    }
}

/// An effect that arrives while the loading screen is up has no say in when it ends; one whose build fails is
/// tried once per cast, not on every frame.
fn loading(c: &Client) {
    let mut w = c.open(ACT1);
    let some = |w: &mut World| w.host.stage_parts().unwrap().0.p_streamer.catalogue.effects.values().find(|e| !e.records.is_empty() && e.direct_pvm.is_some()).unwrap().clone();
    let effect = some(&mut w);
    assert!(castspawn::wait().is_some(), "the loading screen is up");
    cast::enqueue_lazy_effect("test/early".into(), effect);
    w.ready();
    println!("LOADED");
    cast::enqueue_lazy_effect("test/broken".into(), broken(&some(&mut w)));
    for _ in 0..300 {
        w.frame();
    }
    assert_eq!(cast::first_use_waiting(), 0);
    w.works(NOVA);
    w.close();
}

/// `e` with textures that do not exist: its shader pairs build, its records do not.
fn broken(e: &ParticleEffect) -> Arc<ParticleEffect> {
    Arc::new(ParticleEffect {
        key: "test/broken".into(),
        bundle: e.bundle.clone(),
        duration: e.duration,
        bounds: e.bounds,
        records: e.records.clone(),
        geometry: e.geometry.clone(),
        textures: e.textures.iter().map(|t| t.iter().map(|_| "/nowhere/missing.png".into()).collect()).collect(),
        atlas_tiles: e.atlas_tiles.clone(),
        direct_pvm: None,
    })
}

/// Two effects of one batch share new shader pairs and the first to be built fails: the second still arrives.
fn shared(c: &Client) {
    let mut w = c.open(ACT1);
    w.ready();
    let bolt = cast::bound_effect(BOLT).expect("deferred, bound here");
    cast::enqueue_lazy_effect("a/broken".into(), broken(&bolt.effect)); // built first: the lane goes by name
    w.until("both are answered", |_| cast::first_use_waiting() == 0);
    c.healthy();
    w.works(NOVA);
    w.close();
}

/// A dropped item's light pillar, whose program is deferred until then.
fn pillar(c: &Client) {
    use d2r_render::ground_actors::{GroundItemHost, GroundItemInput, ground_key};
    let mut w = c.open(ACT1);
    w.ready();
    let key = ground_key(1, 7).unwrap();
    let item = GroundItemInput { code: "gld", table: None, ground_hd: w.at, dropped: true, arrival: 1, gold: Some(500), origin_hd: None };
    w.host.ground_item_actors(&[(key, item)]);
    GroundItemHost::loot_pillars(&mut w.host, &[key]);
    let shown = |w: &mut World| w.host.stage_parts().unwrap().0.p_streamer.casts.iter().any(|fx| fx.report.program == PILLAR && fx.report.drawn_max > 0);
    let end = Instant::now() + PATIENCE;
    while !shown(&mut w) {
        assert!(Instant::now() < end, "no pillar");
        w.frame();
    }
    for _ in 0..120 {
        w.frame();
    }
    assert_eq!(cast::first_use_waiting(), 0);
    w.close();
}

/// The window closes: the world closes and the process ends, whatever still builds.
fn quit(c: &Client) {
    let mut w = c.open(ACT1);
    w.ready();
    w.first_nova();
    w.close();
}

/// A requested stop (`world_host::stop`): the build gives up as well.
fn stopped(c: &Client) {
    let mut w = c.open(ACT1);
    w.ready();
    w.first_nova();
    d2r_render::world_host::stop::request("test");
    w.close();
    assert_eq!(cast::first_use_waiting(), 0, "a build outlived its world");
}

#[test]
#[ignore = "the child of the tests below"]
fn scenario() {
    let Ok(name) = std::env::var(SCENARIO) else { return };
    let c = Client::new();
    match name.as_str() {
        "area" => area_left(&c),
        "act" => act_changed(&c),
        "legacy" => legacy_switched(&c),
        "menu" => menu(&c),
        "prepared" => prepared(&c),
        "loading" => loading(&c),
        "shared" => shared(&c),
        "pillar" => pillar(&c),
        "quit" => quit(&c),
        "stop" => stopped(&c),
        other => panic!("scenario {other}"),
    }
    c.healthy();
    println!("SCENARIO {name} DONE");
}

/// Processes that still name `dir` on their command line (translators of an ended client).
#[cfg(target_os = "linux")]
fn left_behind(dir: &Path) -> Vec<String> {
    let dir = dir.to_string_lossy();
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|e| std::fs::read(e.path().join("cmdline")).ok())
        .map(|b| String::from_utf8_lossy(&b).replace('\0', " "))
        .filter(|line| line.contains(&*dir))
        .collect()
}

fn run(name: &str, limit: Duration) -> String {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|p| p.into_inner());
    let dir = std::env::temp_dir().join(format!("pending-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("log.txt");
    let out = std::fs::File::create(&log).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "scenario", "--ignored", "--nocapture", "--test-threads=1"])
        .env(SCENARIO, name)
        .envs(["HOME", "XDG_CACHE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "LOCALAPPDATA"].map(|k| (k, &dir)))
        .envs([("D2R_AUDIO", "0"), ("D2R_MUSIC", "0"), ("RUST_MIN_STACK", "33554432")])
        .stdin(Stdio::null())
        .stdout(out.try_clone().unwrap())
        .stderr(out)
        .spawn()
        .unwrap();
    let end = Instant::now() + limit;
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break Some(s);
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let text = String::from_utf8_lossy(&std::fs::read(&log).unwrap()).into_owned();
    let tail: Vec<&str> = text.lines().rev().take(25).collect();
    let tail = tail.into_iter().rev().collect::<Vec<_>>().join("\n");
    let status = status.unwrap_or_else(|| panic!("{name}: hung ({}):\n{tail}", log.display()));
    assert!(status.success() && text.contains(&format!("SCENARIO {name} DONE")), "{name}: {status} ({}):\n{tail}", log.display());
    for bad in ["panicked at", "906WGPU ERROR", "Validation Error"] {
        assert!(!text.contains(bad), "{name}: {bad} in {}", log.display());
    }
    #[cfg(target_os = "linux")]
    {
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(left_behind(&dir), Vec::<String>::new(), "{name}: processes left behind");
    }
    let _ = std::fs::remove_dir_all(&dir);
    text
}

#[test]
#[ignore = "needs the installed game, a GPU and the shader translator"]
fn the_area_is_left() {
    run("area", Duration::from_secs(240));
}

#[test]
#[ignore = "needs the installed game, a GPU and the shader translator"]
fn the_act_changes() {
    let log = run("act", Duration::from_secs(300));
    let reused: Vec<u32> = log.lines().filter(|l| l.contains("906 cast stream keepdev:")).map(|l| l.split(", ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap()).collect();
    assert!(reused.len() == 3 && reused[1..].iter().all(|&n| n > 0), "a first use threw away the cast textures kept for the next world: {reused:?}");
}

#[test]
#[ignore = "needs the installed game, a GPU and the shader translator"]
fn the_picture_switches_to_legacy_and_back() {
    run("legacy", Duration::from_secs(300));
}

#[test]
#[ignore = "needs the installed game, a GPU and the shader translator"]
fn the_client_shuts_down() {
    run("quit", Duration::from_secs(150));
    run("stop", Duration::from_secs(150));
}

#[test]
#[ignore = "needs the installed game, a GPU and the shader translator"]
fn the_hero_leaves_for_character_select() {
    let log = run("menu", Duration::from_secs(300));
    let menu = &log[log.find("MENU").unwrap()..log.find("MENU DONE").unwrap()];
    assert!(!menu.contains("906 cast first use"), "a skill of the last world was built for the menu");
}

#[test]
#[ignore = "needs the installed game, a GPU and the shader translator"]
fn skills_are_prepared_in_every_world() {
    run("prepared", Duration::from_secs(300));
}

#[test]
#[ignore = "needs the installed game, a GPU and the shader translator"]
fn an_early_or_broken_effect_disturbs_nothing() {
    let log = run("loading", Duration::from_secs(200));
    let gate = log.find("the loading screen may end (the hero's class and the shared effects are built)").expect("the start's own effects end the loading screen");
    assert!(log.find("test/early").is_some_and(|at| at > gate || log[..at].contains("906 cast stream:")), "built before the start's effects were numbered");
    assert!(!log.contains("numbering differs"), "the start lost its prefetched translations");
    let loaded = &log[log.find("LOADED").unwrap()..];
    assert_eq!(loaded.matches("cast effect test/broken WITHHELD").count(), 1);
}

#[test]
#[ignore = "needs the installed game, a GPU and the shader translator"]
fn a_failed_effect_leaves_its_shader_pairs_to_the_next() {
    let log = run("shared", Duration::from_secs(150));
    assert!(log.contains("cast effect a/broken WITHHELD"));
    assert!(log.lines().any(|l| l.contains("906 cast first use: 2 effects") && l.contains(BOLT)), "not one batch");
    assert!(!log.contains(&format!("cast effect {BOLT} WITHHELD")));
}

#[test]
#[ignore = "needs the installed game, a GPU and the shader translator"]
fn a_loot_pillar_reaches_the_gpu() {
    let log = run("pillar", Duration::from_secs(150));
    assert!(log.lines().any(|l| l.contains("906 cast first use") && l.contains(PILLAR)), "the pillar has no GPU records");
}
