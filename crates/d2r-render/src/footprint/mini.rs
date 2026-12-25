//! Footprint mini scene (target under 15 s to the first
//! frame): the generated level with only the window(s) under a chosen plan point, the viewer's player avatar and the
//! footprint programs, built from the same engine parts as `WorldScene`
//! with smaller start settings. For footprint batches (`bin/client-footprint --mini`) and tests that
//! need a hero walking on one ground tile.
//!
//! # What it shares with the full host (`world_host::client::WorldScene::open_inner` / `frame`)
//! - Process start: game files, translator warm-up, prepared entries (`prepared::start`), the extent latch.
//! - The plan: `PlanArg::Seed` of the same seed / level / difficulty, `generated::runtime_producer`,
//!   `generated::stamped_windows`, the grassref ring anchor from the start.
//! - The device (`world_device::open_world_device`), `scene::prewarm`, `Scene::new`, the W5 overlap of
//!   the seed windows with `Scene::new`, `rig::setup_generated_source`, the rig (`rig_at`: original mode-1 foot
//!   pose), and per frame `Rig::step_with_play_focus` -> `Rig::classes` -> `rig::ramp` -> `Scene::frame` with the
//!   legacy NR mode, `Source::start_ramp` at the first resident frame.
//!
//! # What differs (all HOST POLICY of this batch, no source value)
//! - Seed windows: the `windows` plan windows nearest the chosen point (default 1) instead of `GENERATED_PRODUCERS`
//!   nearest the start; the catalogue and GPU window caps are that small too (`plan_cap` = `windows` + 2).
//! - `SceneArgs::player_actor` true: the viewer's avatar path (`Avatars` loaded by `Scene::new` through load,
//!   placed by `Scene::set_player`), not the client's `Player` (private to the client host). No monster load
//!   runs: `scene_hooks::load_cows` has no host in a batch.
//! - Foliage off (no clutter preparation); shadows, lit particles, the unit light and PPR as the host.
//! - The cast catalogue holds only the footprint plans ([`ONLY_ENV`], the cast HOOK), so the 200 cast
//!   programs are not bound.
//! - Residency: a presented frame that drew terrain with a floor under the focus. On-screen windows outside the
//!   small catalogue stay missing by design, so the host's "no on-screen hole" rule is not used.
//! - Camp models, server objects, ground items, monsters, other players and the connected hero sample are absent.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use crate::locomotion::HeroMotion;
use crate::map_viewer::{self as v, FlyInput, FlyParams};
use crate::standard_rock_component::AuthoredFrame;
use crate::world_host::generated::{self, PlanArg};
use crate::world_host::rig::{self, Mode, Rig, FLY_NEAR, PLAY_FLY_MARGIN};
use crate::world_host::scene::{self, Device, Scene, SceneArgs};
use crate::world_host::source::Source;

pub use super::{is_key, only, ONLY_ENV};

// The host's values where this scene keeps them (client.rs constants of clientload, copied).
const WORKERS: usize = 4;
const GENERATED_PIECES: usize = 8;
const GENERATED_LEAD_S: f32 = 4.;
const GENERATED_PIN_MIB: u64 = 8192;
const CACHE_MIB: u64 = 4096;
const EVICT_AFTER: u64 = 30;
const UPLOAD_MIB: u64 = 48;
const UPLOAD_DEST_MIB: u64 = 16384;
const VRAM_HEADROOM_MIB: u64 = 512;
const UPLOAD_MS: f64 = 8.;
const MARGIN_S: f32 = 3.;

pub struct MiniOpen {
    pub root: PathBuf,
    pub seed: u32,
    pub level: String,
    pub difficulty: String,
    /// Seed windows nearest `at_plan` (plan HD x, z); None = the plan start.
    pub at_plan: Option<[f32; 2]>,
    pub windows: usize,
    pub foliage: bool,
    /// A hero class (playerclass.txt row) drawn by the client's others path as the local player (id
    /// [`HERO_ID`], no worn items), as d2r-client draws every class but the Sorceress avatar; the viewer avatar
    /// then stands parked [`PARK_HD`] beside the focus. None = the Sorceress avatar walks (Avatars).
    pub hero: Option<u8>,
    /// Monster kinds (monstats Ids) drawn by d2r-client's monster path (`Cows::load_kinds_selectable`, as
    /// client `install_monsters`). The active one ([`Mini::set_monster`], first by default) is one
    /// `map_external_units` unit (key [`MONSTER_KEY`] + its index) at the focus with the driver's gait as its
    /// mode; the viewer avatar then stands parked as in hero mode. Empty = no monster. GPU w1: the
    /// Cows load withholds wolf / bear (the Druid shape form models have no `death` clip), so the open fails for
    /// them; other kinds load.
    pub monster: Vec<String>,
}

/// The external unit key of the mini scene's first monster kind (the others follow).
pub const MONSTER_KEY: u64 = 1306;
/// the player id of the mini scene's first shape form kind (the others follow); its external key is
/// `shapeshift::shape_key(id)`.
pub const SHAPE_PLAYER: u32 = 1317;

/// the player id of the viewer avatar in the item state case (itemstate owner of the
/// set_player hero, as client's local hero id).
pub const AVATAR_PLAYER: u32 = 2;

/// The others unit id of the mini scene's hero.
pub const HERO_ID: u32 = 1;
/// Plan HD offset (x, z) of the parked viewer avatar from the focus in others hero mode (AUTHORED, out of the
/// feet crop).
pub const PARK_HD: [f32; 2] = [0.0, 20.0];

pub struct Mini {
    pub scene: Scene,
    src: Source,
    rig: Rig,
    frame: u64,
    started: Instant,
    last: Instant,
    /// Plan HD (x, z) of the hero and the camera focus.
    focus: [f32; 2],
    motion: Option<HeroMotion>,
    resident: bool,
    hero: Option<u8>,
    /// Monster mode: the active kind (external key, monstats, mode, seconds into the mode's clip, facing, last focus).
    monster: Option<(u64, String, crate::map_units::UnitMode, f32, f32, [f32; 2])>,
    monsters: Vec<String>,
    /// the opened kinds that are shape forms (monstats -> states.txt disguise state): they walk through
    /// `shapeshift` as a shape-shifted player (the client's split + stage), not as a server monster.
    shapes: BTreeMap<String, u16>,
    /// a forced mode of the active monster (the clip effect case: Death).
    forced: Option<crate::map_units::UnitMode>,
    /// the item-granted states of the drawn players (itemstate; as d2r-client's state sets).
    items: BTreeMap<u32, std::collections::BTreeSet<u16>>,
    pub t0: Instant,
    /// (stage, seconds since t0) of the open.
    pub stages: Vec<(String, f64)>,
}

/// the external key of opened kind `i`: a shape form takes its shape-shifted player's key.
fn key(shapes: &BTreeMap<String, u16>, i: usize, monstats: &str) -> u64 {
    if shapes.contains_key(monstats) {
        crate::shapeshift::shape_key(SHAPE_PLAYER + i as u32)
    } else {
        MONSTER_KEY + i as u64
    }
}

impl Mini {
    pub fn open(o: MiniOpen) -> Result<Self, String> {
        let t0 = *crate::world_limits::PROCESS_T0.get_or_init(Instant::now);
        let mut stages: Vec<(String, f64)> = Vec::new();
        let mut stage = |name: &str| {
            let s = t0.elapsed().as_secs_f64();
            println!("FOOT mini stage {name} {s:.1} s");
            stages.push((name.to_string(), s));
        };
        crate::map_lights::tiles();
        let _ = crate::world_host::extent::OUTPUT_EXTENT.set([1920, 1080]);
        if let Some(g) = d2r_assets::gamefiles::init_from_env().map_err(|e| e.0)? {
            eprintln!("mini GAMEFILES mirror {}", g.mirror().display());
        }
        crate::pretrans::start_warm_program();
        crate::prepared::start(&o.root).map_err(|e| format!("mini: asset preparation: {}", e.0))?;
        stage("prepared");
        let difficulty = d2r_map::generation::seed_world::difficulty_ref(&o.difficulty).ok_or("mini: difficulty")?;
        let level = match d2r_map::generation::seed_world::level_ref(&o.level) {
            Some(1 | 2) => "1+2".to_string(),
            _ => o.level.clone(),
        };
        let plan = PlanArg::Seed { seed: o.seed, difficulty, level };
        let prewarm = Some(scene::prewarm(scene::PrewarmArgs {
            root: o.root.clone(),
            stage_export: Default::default(),
            backend: "dx12".into(),
            generated: true,
            live_orbs: false,
            player_actor: true,
            particle_lit: true,
            lava_fx: crate::world_host::lava_fx::prewarm_for(Some(&plan)),
        }));
        crate::world_host::load::start_early(&o.root, true);
        let (producer, pieces, facts) = generated::runtime_producer(&o.root, GENERATED_PIECES, Some(&plan), None).map_err(|e| e.to_string())?;
        let start = generated::plan_start().unwrap_or([0., 0.]);
        let near = o.at_plan.unwrap_or(start);
        {
            use d2r_map::generation::game_ring as gr;
            if generated::hybrid_runtime().is_none() {
                gr::set_ring_anchor(gr::anchor_from_world([start[0], 0., start[1]]));
            }
        }
        let (stamped, _void) = generated::stamped_windows(near).map_err(|e| e.to_string())?;
        if stamped.is_empty() {
            return Err("mini: no plan window has a terrain stamp".into());
        }
        let windows = o.windows.max(1);
        let seed: Vec<_> = stamped.iter().take(windows).cloned().collect();
        let plan_cap = (windows + 2).min(stamped.len());
        let plan_stamped: Vec<_> = if generated::hybrid_runtime().is_none() { stamped.iter().take(plan_cap).cloned().collect() } else { vec![] };
        let gpu_windows = plan_cap.max(windows);
        let descriptor = serde_json::json!({"viewer":"footprint mini scene","world_seed":151,"producer":"runtime",
            "label":"908 WindowEngine: Rust stages + original terrain cache CS (GPU, SDK DXC -Od)","facts":facts});
        let pending = Source::begin_generated(&descriptor, "runtime", producer, &seed, WORKERS, windows.min(2), plan_cap, CACHE_MIB << 20, GENERATED_PIN_MIB << 20).map_err(|e| e.to_string())?;
        stage(&format!("seed windows started ({} of {} stamped, cap {plan_cap})", seed.len(), stamped.len()));
        let d = crate::world_device::open_world_device("dx12", false, "footprint mini Vulkan owner", &crate::world_device::plain_vulkan_owner)?;
        let dev = Device { instance: d.instance, device: d.device, queue: d.queue, info: d.info, owner: d.owner };
        stage("device");
        let rig = rig_at([near[0], v::FALLBACK_FLOOR_Y, near[1]]);
        let f0 = rig.frame(0.);
        let mut moved = rig.cam;
        moved.eye[0] += 97.5;
        moved.eye[2] += 41.25;
        let f1 = AuthoredFrame { view: moved.view(), ..f0.clone() };
        let start_keys = pending.key_strings();
        let args = SceneArgs {
            root: o.root.clone(),
            stage_export: Default::default(),
            grass_wgsl: Default::default(),
            backend: "dx12".into(),
            gpu_windows,
            evict_after: EVICT_AFTER,
            upload_mib: UPLOAD_MIB,
            upload_dest_mib: UPLOAD_DEST_MIB,
            vram_headroom_mib: VRAM_HEADROOM_MIB,
            upload_ms: UPLOAD_MS,
            foliage: o.foliage,
            foliage_windows: 0,
            shadows: true,
            ppr: true,
            particle_lit: true,
            unit_light: true,
            model_source_instances: false,
            clock_start: None,
            generated_pieces: Some(pieces),
            live_orbs: false,
            player_actor: true,
            upload_stall_fatal: false,
            prewarm,
        };
        let scene = Scene::new(dev, args, (f0, f1), &start_keys).map_err(|e| e.to_string())?;
        stage("Scene::new");
        let mut src = pending.finish().map_err(|e| e.to_string())?;
        rig::setup_generated_source(&mut src, gpu_windows, &plan_stamped, plan_cap, &[]).map_err(|e| e.to_string())?;
        stage("seed windows joined");
        let mut scene = scene;
        if let Some(class) = o.hero {
            // The look loads on the others loader thread while the windows ramp (the client's prewarm).
            let mut others = crate::world_host::others::Others::new(o.root.clone());
            others.prewarm(class, &[]);
            scene.others = Some(others);
        }
        let mut shapes = BTreeMap::new();
        if !o.monster.is_empty() {
            // client install_monsters: bare rows of the kinds (supplier owns mode and clip time), the HD dirs from
            // monsters.json (SOURCE), one shared selectable set each.
            use crate::map_units::UnitKind;
            let legacy = o.root.join(".local/extracted");
            let read = move |rel: &str| d2r_assets::gamefiles::read_under(&legacy, rel).map_err(|e| format!("{rel}: {e}"));
            let dirs: serde_json::Value = read("data/hd/character/monsters.json").and_then(|b| serde_json::from_slice(b.strip_prefix(&[0xef, 0xbb, 0xbf][..]).unwrap_or(&b)).map_err(|e| e.to_string()))?;
            let mut rows = Vec::new();
            for m in &o.monster {
                let dir = dirs.as_object().and_then(|d| d.iter().find(|(k, _)| k.eq_ignore_ascii_case(m))).and_then(|(_, d)| d.as_str()).ok_or_else(|| format!("{m}: not in monsters.json"))?;
                rows.push(UnitKind::blank(m, dir));
            }
            let (c, loaded) = crate::map_cows::Cows::load_kinds_selectable(&read, rows, 4);
            if loaded.len() != o.monster.len() {
                return Err(format!("monsters {:?}: loaded {:?}, withheld {:?}", o.monster, c.kind_names(), c.withheld));
            }
            scene.cows = Some(c);
            stage(&format!("monsters {:?} loaded", o.monster));
            // the shape forms among them (states.txt disguise gfxtype 1).
            let t = crate::shapeshift::Tables::read(&read)?;
            for m in &o.monster {
                if let Some(f) = t.forms.iter().find(|f| f.monstats.eq_ignore_ascii_case(m)) {
                    shapes.insert(m.clone(), f.state);
                }
            }
            stage(&format!("shape forms {shapes:?}"));
        }
        let now = Instant::now();
        let monster = o.monster.first().map(|m| (key(&shapes, 0, m), m.clone(), crate::map_units::UnitMode::Neutral, 0.0, 0.0, near));
        Ok(Self { scene, src, rig, frame: 0, started: now, last: now, focus: near, motion: None, resident: false, hero: o.hero, monster, monsters: o.monster, shapes, forced: None, items: BTreeMap::new(), t0, stages })
    }

    /// The hero and camera focus (plan HD x, z).
    pub fn set_focus(&mut self, xz: [f32; 2]) {
        self.focus = xz;
    }

    /// forces the active monster's mode (None: the driver's gait).
    pub fn set_monster_mode(&mut self, mode: Option<crate::map_units::UnitMode>) {
        self.forced = mode;
    }

    /// Monster mode: makes `monstats` (one of the opened kinds) the walking unit; the previous one leaves the store.
    pub fn set_monster(&mut self, monstats: &str) -> Result<(), String> {
        let i = self.monsters.iter().position(|m| m == monstats).ok_or_else(|| format!("{monstats}: not opened"))?;
        let key = key(&self.shapes, i, monstats);
        if self.monster.as_ref().is_some_and(|m| m.0 == key) {
            return Ok(());
        }
        if let Some(old) = self.monster.take() {
            crate::map_external_units::with_external_units(|e| e.remove(old.0));
        }
        self.monster = Some((key, monstats.to_string(), crate::map_units::UnitMode::Neutral, 0.0, 0.0, self.focus));
        Ok(())
    }

    /// the server state set of player `who` for itemstate (empty: none). [`AVATAR_PLAYER`] is
    /// the viewer avatar; a shape form's player is [`Self::monster_player`].
    pub fn set_item_states(&mut self, who: u32, states: &[u16]) {
        if states.is_empty() {
            self.items.remove(&who);
        } else {
            self.items.insert(who, states.iter().copied().collect());
        }
    }

    /// the shape-shifted player id of the active monster, when it is a shape form.
    pub fn monster_player(&self) -> Option<u32> {
        self.monster.as_ref().filter(|m| self.shapes.contains_key(&m.1)).map(|m| (m.0 & 0xffff_ffff) as u32)
    }

    pub fn set_motion(&mut self, m: Option<HeroMotion>) {
        self.motion = m;
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.scene.dev.device
    }

    pub fn resident(&self) -> bool {
        self.resident
    }

    /// The hero is drawn: the avatar (and, in others hero mode, the hero's look as an actor).
    pub fn avatar_ready(&self) -> bool {
        self.scene.player_actor.is_some() && (self.hero.is_none() || self.hero_actor().is_some())
            && self.monsters.iter().all(|m| self.scene.cows.as_ref().is_some_and(|c| c.kind_names().iter().any(|k| k == m)))
    }

    fn hero_actor(&self) -> Option<&crate::map_actor::PlayerActor> {
        self.scene.others.as_ref()?.actor(HERO_ID)
    }

    /// Foot bone world positions (plan HD) of the hero in the last drawn pose (as `WorldScene::hero_feet`).
    pub fn hero_feet(&mut self) -> Option<Vec<(String, [f32; 3])>> {
        if self.hero.is_some() {
            return self.hero_actor()?.feet_world().ok();
        }
        self.scene.avatars()?.active_actor().feet_world().ok()
    }

    /// One frame (the host's `frame` without units, objects and the hero sample). Returns whether the output was
    /// presented.
    pub fn frame(&mut self, present: &mut dyn FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder, &wgpu::Texture)) -> Result<bool, String> {
        let Self { scene, src, rig, frame, started, last, focus, motion, hero, monster, shapes, forced, items, .. } = self;
        *frame += 1;
        let now = Instant::now();
        let dt = now.duration_since(*last).as_secs_f32();
        *last = now;
        if let Mode::Gameplay(f) = &mut rig.mode {
            f[0] = focus[0];
            f[2] = focus[1];
        }
        let floor = |x: f32, z: f32| src.floor.sample(x, z);
        rig.step_with_play_focus(&FlyInput::default(), dt, &floor, false);
        let anchor = rig.focus();
        src.anchor = Some([anchor[0], anchor[2]]);
        src.anchor_focus = None;
        let classes = rig.classes(src, rig::horizon(src, Some(&*scene), MARGIN_S));
        rig::ramp(src, scene, rig, &classes, *frame);
        let f = rig.frame(started.elapsed().as_secs_f32());
        let fp = rig.footprint();
        // The avatar at the focus (Player::frame's locomotion rule: walk / run / neutral, the cast clip wins); in
        // others hero mode it stands parked beside the focus.
        let parked = hero.is_some() || monster.is_some();
        let xz = if parked { [focus[0] + PARK_HD[0], focus[1] + PARK_HD[1]] } else { *focus };
        let at = [xz[0], src.floor.sample(xz[0], xz[1]).unwrap_or(rig.focus()[1]), xz[1]];
        let moving = match (motion.filter(|_| !parked && crate::locomotion::on()), scene.avatars()) {
            (Some(m), Some(a)) => a.active_actor_mut().apply_hero_motion(m) && m.mode.moving(),
            _ => false,
        };
        if scene.player_actor.is_some() {
            scene.set_player(at, moving, dt);
        }
        // d2r-client's others step (client frame: `sample_others`, then the footprint HOOK).
        if let (Some(class), Some(o)) = (*hero, scene.others.as_mut()) {
            let pose = crate::world_frame::OtherPlayerPose::Loco(motion.unwrap_or(HeroMotion { mode: Default::default(), rate: 1.0 }));
            let me = crate::world_frame::OtherPlayer { id: HERO_ID, generation: 0, class, ground_hd: *focus, pose, worn: Vec::new(), corpse_of: None };
            let floor = |x: f32, z: f32| src.floor.sample(x, z);
            o.sample(&[me], &floor, dt);
        }
        // d2r-client's monster feed (client frame: `map_external_units` set before `Scene::frame`): the
        // driver's gait as the unit's mode (TownWalk / Walk -> Walk, Run -> Run, else Neutral), the clip clock from the
        // mode's start at 1x, the facing from the focus motion.
        if let Some((key, m, mode, clip_t, facing, last_xz)) = monster.as_mut() {
            use crate::locomotion::Locomotion as L;
            use crate::map_units::UnitMode as U;
            let want = forced.unwrap_or(match motion.map(|m| m.mode) {
                Some(L::Walk | L::TownWalk) => U::Walk,
                Some(L::Run) => U::Run,
                _ => U::Neutral,
            });
            if let Some(state) = shapes.get(m.as_str()).filter(|_| forced.is_none()) {
                // a shape form walks as a shape-shifted player through shapeshift (the client's split +
                // stage: states.txt form, D2MOO mode conversion of the driver's gait, facing from the motion).
                let pose = crate::world_frame::OtherPlayerPose::Loco(motion.unwrap_or(HeroMotion { mode: Default::default(), rate: 1.0 }));
                let y = src.floor.sample(focus[0], focus[1]).unwrap_or(rig.focus()[1]);
                let cows = scene.cows.as_ref();
                let ready = |k: &str| cows.is_some_and(|c| c.kind_state(k) == crate::map_cows::KindState::Ready);
                let clip_s = |k: &str, clip: &str| cows.and_then(|c| c.clip_seconds(k, clip));
                let pid = (*key & 0xffff_ffff) as u32;
                if let Some((k, u)) = crate::shapeshift::mini_unit(&scene.args.root, pid, &[*state], *focus, pose, &ready, &clip_s, y, dt) {
                    *mode = u.mode;
                    *clip_t = u.clip_t;
                    crate::map_external_units::with_external_units(|e| e.set(k, u));
                }
            } else {
            if want != *mode {
                *mode = want;
                *clip_t = 0.0;
            } else {
                *clip_t += dt;
            }
            let (dx, dz) = (focus[0] - last_xz[0], focus[1] - last_xz[1]);
            if dx * dx + dz * dz > 1e-8 {
                *facing = dz.atan2(dx);
            }
            *last_xz = *focus;
            let y = src.floor.sample(focus[0], focus[1]).unwrap_or(rig.focus()[1]);
            let u = crate::map_external_units::ExternalUnit { monstats: m.clone(), pos: [focus[0], y, focus[1]], facing: Some(*facing), mode: *mode, clip_t: *clip_t, life: 1.0, rh: None, sh: None, ghostly_mode: None, parts: None, color_shift: None };
            crate::map_external_units::with_external_units(|e| e.set(*key, u));
            }
        }
        super::units(&mut scene.p_streamer, &scene.args.root, scene.others.as_ref(), dt);
        // client's itemstate HOOK (after the shape form stage): the item state overlays.
        let local = items.contains_key(&AVATAR_PLAYER).then_some(()).and(scene.player_actor.as_ref()).map(|a| (AVATAR_PLAYER, a.active_actor()));
        let owners = crate::itemstate::owners(scene.others.as_ref(), local, items.keys().copied());
        crate::itemstate::frame(&mut scene.p_streamer, &scene.args.root, items, &owners, dt);
        let mut presented = false;
        let mut hand = |d: &wgpu::Device, q: &wgpu::Queue, e: &mut wgpu::CommandEncoder, t: &wgpu::Texture, _: crate::world_host::gameplay_nr::SceneInputs<'_>| {
            presented = true;
            present(d, q, e, t);
        };
        let st = scene
            .frame(src, &classes, &f, rig.focus(), &|b| v::hit(b, &fp) && v::window_in_frustum(b, &f.view, &f.projection), *frame, false, crate::world_host::gameplay_nr::Mode::Legacy, &mut hand)
            .map_err(|e| e.to_string())?;
        let ground = !st.terrain_drawn_keys.is_empty() && src.floor.sample(focus[0], focus[1]).is_some();
        if presented && ground && !self.resident {
            self.resident = true;
            if std::mem::take(&mut src.first_frame) {
                src.start_ramp(*frame);
            }
            let s = self.t0.elapsed().as_secs_f64();
            println!("FOOT mini stage first resident frame {s:.1} s (frame {}, drawn windows {:?}, on-screen missing {})", *frame, st.terrain_drawn_keys, st.onscreen_missing);
            self.stages.push(("first resident frame".into(), s));
        }
        Ok(presented)
    }
}

/// The on-foot rig over `focus` in the original mode-1 framing (copy of the host's `rig_at`).
fn rig_at(focus: [f32; 3]) -> Rig {
    let cam = rig::foot_pose(focus, v::ORIGINAL_MODE1_DISTANCE);
    Rig {
        cam,
        mode: Mode::Gameplay(focus),
        params: FlyParams { margin: PLAY_FLY_MARGIN, ..FlyParams::default() },
        view_distance: v::VIEW_DISTANCE,
        prev_eye: cam.eye,
        velocity: [0., 0.],
        generated_lead: Some(GENERATED_LEAD_S),
        fly_min_distance: 2. * v::ORIGINAL_MODE1_DISTANCE,
        chase: None,
        chase_yaw: 0.,
        fly_near: FLY_NEAR,
        flyfeel: Default::default(),
        foot_distance: v::ORIGINAL_MODE1_DISTANCE,
        yaw_rate: 0.,
        prev_yaw: cam.yaw_deg,
    }
}
