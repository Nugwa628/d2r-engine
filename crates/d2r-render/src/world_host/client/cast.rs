//! The local player of the connected client host. It is drawn by the viewer's `Avatars`
//! (installed Sorceress rig, idle/run and cast clips, release points) and its casts run the viewer's cast path
//! (`Scene::set_player` -> `take_casts` -> `cast::attach` + skill sounds).
//!
//! Server authority (connected client):
//! - The avatar stands at the server position (`set_focus`, the published 0x15 / 0x95 / walk position) every
//!   frame; nothing here moves the player.
//! - A cast is presented when the client sends its cast command (`WorldFrameHost::player_cast`). The 1.14d
//!   server does not echo the caster's own cast (D2MOO PlrMsg.cpp, public legacy code reconstruction). Mana, hits,
//!   states and teleport placement come only from server packets.
//! - No local monsters, ground items or held weapons are loaded (`SceneArgs::player_actor` stays false). The cast
//!   effects' own unit queries read the engine's local unit registry (`map_units`), which the client host never
//!   fills, so no effect deals a local hit. Server hit visuals (0x0C) are UNRESOLVED.
//!
//! Class and position: the window's `LocalHero` (the confirmed hero of the open world, already in plan HD).
//! Only the Sorceress (classic class 1) has an installed avatar in `Avatars`; every other class keeps the
//! connected hero sample (`connected_hero`, Neutral `PlayerActor`). While the Sorceress avatar is resident
//! the hero sample skips her, so she is drawn once ([`hero_sample`]).
//! Off switch: `D2R_CLIENT_AVATAR=0` (no avatar, no cast catalogue extension; the hero sample draws every class).
//!
//! The world's own effects of the scene tick (`Scene::set_player`: torch flames, monster clip effects, enchant
//! missiles, monster cast overlays, companions, missile and ambience sounds, the cast and weather clocks) run every
//! frame for every class from the first world frame on, behind the loading screen, with or without the avatar
//! ([`plan`]; NET.client-local-hero-class-fx). Before, they ran only while the Sorceress avatar was resident.
//! Off switch for the avatar-free tick: `D2R_CLIENT_WORLD_FX=0` (the old rule).

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use crate::host_jobs::Job as JoinHandle;

use super::super::scene::Scene;
use crate::map_avatar::{Avatars, CastOutcome};
use crate::map_particles as mp;
use crate::world_frame::{LocalHero, PlayerCast, PlayerHeld};

#[path = "platform_actor_root.rs"]
pub(super) mod platform_actor_root;

pub const ENV: &str = "D2R_CLIENT_AVATAR";
/// Classic class id of the Sorceress (0x59 assignment; D2MOO `D2C_PlayerClasses`).
pub const SORCERESS: u8 = 1;

/// The hero the connected hero sample draws (`Scene::sample_connected_hero`): none while the Avatars avatar
/// draws the Sorceress.
pub(super) fn hero_sample(hero: Option<LocalHero>, avatar_resident: bool) -> Option<LocalHero> {
    hero.filter(|h| !(h.class == SORCERESS && avatar_resident))
}

/// What the client host runs for the local hero of one class: the Avatars avatar (only the Sorceress has an
/// installed rig) and the world's own effects of the scene tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Load and draw the Avatars avatar (and present its casts).
    pub avatar: bool,
    /// Run `Scene::set_player` while no avatar is resident (the world's own effects).
    pub world_fx: bool,
}

/// The plan for classic class `class` (0 Amazon .. 6 Assassin) under the off switches.
pub fn plan(class: u8) -> Plan {
    Plan { avatar: on() && class == SORCERESS, world_fx: world_fx_on() }
}

/// melee test log (`D2R_ATTACK_LOG=1`): one line per Attack press.
pub(super) fn attack_log() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_ATTACK_LOG").is_ok_and(|v| v.trim() == "1"))
}
/// melee: Throw (skill 2) plays the avatar's TH clip of her weapon family. Off: `D2R_AVATAR_THROW=0`.
pub(super) fn avatar_throw_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_AVATAR_THROW").map_or(true, |v| v.trim() != "0"))
}
/// melee: a swing during the same A1 clip restarts it (`attack`). Off: `D2R_ATTACK_RESTART=0`.
pub(super) fn attack_restart() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_ATTACK_RESTART").map_or(true, |v| v.trim() != "0"))
}
/// `D2R_CLIENT_WORLD_FX=0` turns the avatar-free scene tick off (the world effects then wait for the avatar).
pub fn world_fx_on() -> bool {
    std::env::var("D2R_CLIENT_WORLD_FX").map_or(true, |v| v.trim() != "0")
}

/// Teleport (54) classic FCR SC animation timing (`D2R_TELEPORT_HOLD=0` off).
pub(super) fn teleport_timing_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_TELEPORT_HOLD").map_or(true, |v| v.trim() != "0"))
}

/// Scale ALL caster `SC` cast clips
/// (`Avatars` and `others`) to their exact classic FCR `AnimData` duration (`D2R_ALL_CASTER_FCR_CADENCE=0` off).
pub(super) fn all_caster_fcr_cadence_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_ALL_CASTER_FCR_CADENCE").map_or(true, |v| v.trim() != "0"))
}

/// Whether the client host draws the local player (default on).
pub fn on() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0")
}

use crate::host_kind::CATALOGUE;

/// Before the scene opens (`WorldScene::open_inner`).
pub(super) fn begin() {
    CATALOGUE.store(on(), Ordering::Relaxed);
}

/// The hero avatar's load starts when the world
/// open starts and the client already knows the confirmed hero's class (the open thread's prime), beside
/// `Scene::new`, instead of on the first world frame. [`Player::class`] adopts the running load for the same
/// root and class; anything else loads as before. Run 22 (CPU 100% builds): the load ran 23.1 -> 38.8 s and was the
/// last item before the loading screen could end. Same load (`load`), only its start moves.
/// `D2R_CLIENT_AVATAR_AHEAD=0`: the load starts on the first frame as before.
pub const AHEAD_ENV: &str = "D2R_CLIENT_AVATAR_AHEAD";
type Load = JoinHandle<Result<Avatars, String>>;
static AHEAD: std::sync::Mutex<Option<(PathBuf, u8, Load, std::time::Instant)>> = std::sync::Mutex::new(None);

/// Starts the avatar load of `class` for a world of `root` that is about to open (one at a time; an earlier unused
/// load is detached and dropped when it ends).
pub fn ahead(root: &Path, class: u8) {
    if !on() || class != SORCERESS || std::env::var(AHEAD_ENV).is_ok_and(|v| v.trim() == "0") {
        return;
    }
    // loadperf build 8: the load started in character select for this root and class is the one to take.
    if let Some((_, _, job, t)) = AHEAD.lock().unwrap_or_else(|p| p.into_inner()).as_ref().filter(|(r, c, ..)| r == root && *c == class) {
        println!("world player avatar preload: the world takes the load started {:.1} s ago in character select ({})", t.elapsed().as_secs_f64(), if job.is_finished() { "done" } else { "still loading" });
        return;
    }
    let r = root.to_path_buf();
    match crate::host_jobs::Builder::new().name("world player avatar ahead (ahead)".into()).spawn(move || load(&r)) {
        Ok(job) => {
            *AHEAD.lock().unwrap_or_else(|p| p.into_inner()) = Some((root.to_path_buf(), class, job, std::time::Instant::now()));
            println!("world player avatar ahead: the hero avatar loads beside the scene build ({AHEAD_ENV}=0: on the first frame)");
        }
        Err(e) => println!("world player avatar ahead: thread not started ({e}); it loads on the first frame"),
    }
}

/// loadperf build 8 (stage-to-world hand-over): the avatar load of the character shown in
/// character select starts there, on a thread of no generation, and the world that opens for the same root and class
/// takes it ([`ahead`]) instead of loading beside its scene build. The same load (`load`), only its start
/// moves. An unused load is dropped when another class is shown or a world closes.
/// `D2R_AVATAR_PRELOAD=0`: the load starts with the world open, as before.
pub const PRELOAD_ENV: &str = "D2R_AVATAR_PRELOAD";
pub fn preload(root: &Path, class: u8) {
    if !on() || class != SORCERESS || [AHEAD_ENV, PRELOAD_ENV].iter().any(|e| std::env::var(e).is_ok_and(|v| v.trim() == "0")) {
        return;
    }
    let mut ahead = AHEAD.lock().unwrap_or_else(|p| p.into_inner());
    if ahead.as_ref().is_some_and(|(r, c, ..)| r == root && *c == class) {
        return;
    }
    let r = root.to_path_buf();
    match crate::host_jobs::spawn_unowned("world player avatar preload (preload)", move || load(&r)) {
        Ok(job) => {
            *ahead = Some((root.to_path_buf(), class, job, std::time::Instant::now()));
            println!("world player avatar preload: the hero avatar loads during character select ({PRELOAD_ENV}=0: when the world opens)");
        }
        Err(e) => println!("world player avatar preload: thread not started ({e}); it loads when the world opens"),
    }
}

pub(crate) fn discard_ahead() {
    AHEAD.lock().unwrap_or_else(|e| e.into_inner()).take();
}

/// The ahead load for `root` and `class`, if one was started (taken once).
fn take_ahead(root: &Path, class: u8) -> Option<(Load, std::time::Instant)> {
    let mut g = AHEAD.lock().unwrap_or_else(|p| p.into_inner());
    match g.take() {
        Some((r, c, job, t)) if r == root && c == class => Some((job, t)),
        other => {
            *g = other;
            None
        }
    }
}

/// The local player of one opened world.
#[derive(Default)]
pub(super) struct Player {
    class: Option<u8>,
    loading: Option<JoinHandle<Result<Avatars, String>>>,
    /// The avatar load failed (thread spawn failure, asset error, or thread panic).
    withheld: bool,
    /// Casts sent before the avatar was resident: dropped with one line each (a late cast would not match the
    /// server's timing).
    pending: Vec<(PlayerCast, Option<u32>, bool)>,
    logged: bool,
    /// The avatar-free tick was announced (one line per world).
    world_fx_logged: bool,
    /// The client's held cast this frame (plan HD), reported to the viewer's held channel in [`Player::frame`].
    held: Option<PlayerHeld>,
    /// The client's locomotion mode and clip rate of this frame.
    pub(super) motion: Option<crate::locomotion::HeroMotion>,
    /// The installed mode tables (`attack::ModeTables`), read on their own thread.
    tables: Option<JoinHandle<Result<crate::attack::ModeTables, String>>>,
    modes: Option<crate::attack::ModeTables>,
    /// The classic mode of a cast no clip presents holds the cast gate ([`Player::busy`]).
    clock: crate::attack::ModeClock,
    /// Skills whose unpresented mode clock was announced (one line each).
    clock_logged: Vec<u32>,
    /// The Attack clip was announced (one line per world).
    attack_logged: bool,
}

fn load(root: &Path) -> Result<Avatars, String> {
    let mut src = d2r_assets::source::ExtractedFolder::new(root.join(".local/extracted")).map_err(|e| e.to_string())?;
    Avatars::load(&mut src).map_err(|e| e.to_string())
}

impl Player {
    /// The avatar is still loading on its thread (not adopted yet).
    pub(super) fn loading(&self) -> bool {
        self.loading.is_some()
    }

    /// The avatar load failed terminally on this world (spawn, load, or join error).
    pub(super) fn withheld(&self) -> bool {
        self.withheld
    }

    /// The confirmed class: the Sorceress avatar starts loading on its own thread (once per world).
    pub(super) fn class(&mut self, class: u8, root: &Path) {
        if self.class.is_some() {
            return;
        }
        self.class = Some(class);
        // The mode tables of every class (the unpresented mode clock), off the frame thread.
        if crate::attack::on() || class == SORCERESS {
            let ex = root.join(".local/extracted");
            self.tables = crate::host_jobs::Builder::new().name("world player mode tables (attack)".into()).spawn(move || crate::attack::ModeTables::load(&ex)).ok();
        }
        if !on() {
            println!("world player avatar off ({ENV}=0)");
            return;
        }
        if !plan(class).avatar {
            println!("world player avatar WITHHELD (class {class}: only the Sorceress avatar is installed in Avatars)");
            return;
        }
        // The load started with the world open, if any
        if let Some((job, t)) = take_ahead(root, class) {
            println!("world player avatar ahead: the first frame takes the load started {:.1} s ago ({})", t.elapsed().as_secs_f64(), if job.is_finished() { "done" } else { "still loading" });
            self.loading = Some(job);
            return;
        }
        let root: PathBuf = root.to_path_buf();
        match crate::host_jobs::Builder::new().name("world player avatar (clientsorc)".into()).spawn(move || load(&root)) {
            Ok(job) => self.loading = Some(job),
            Err(e) => {
                self.withheld = true;
                println!("world player avatar WITHHELD (thread: {e})");
            }
        }
    }

    /// Classic FCR `AnimData` SC
    /// cycle length (s) for ALL caster spells on the other-player path (not only Teleport), falling back to `"hth"`
    /// when a class/weapon family has no dedicated SC record.
    pub(super) fn spell_cycle_s(&self, class: u8, skill: u32, family: &str, fcr: Option<u32>) -> Option<f32> {
        let all_casters = all_caster_fcr_cadence_on();
        let retail_teleport = d2r_assets::skill_identity::retail(skill) && skill == crate::classfx::teleport::ID;
        if !all_casters && (!retail_teleport || !teleport_timing_on()) {
            return None;
        }
        let modes = self.modes.as_ref()?;
        modes
            .spell_timing(class, skill, family, fcr)
            .or_else(|| (family != "hth").then(|| modes.spell_timing(class, skill, "hth", fcr)).flatten())
            .map(|t| t.cycle_s)
    }

    /// One presented cast (`WorldFrameHost::player_cast`), played by the next frame.
    pub(super) fn cast(&mut self, cast: PlayerCast, fcr: Option<u32>, held_fire_bolt: bool, scene: &Scene) -> Result<(), String> {
        if scene.player_actor.is_none() {
            return Err(match (self.class, self.loading.is_some()) {
                (_, true) => format!("skill {}: the player avatar is still loading", cast.skill),
                (Some(c), false) if c != SORCERESS => format!("skill {}: class {c} has no player avatar", cast.skill),
                _ => format!("skill {}: no player avatar", cast.skill),
            });
        }
        self.pending.push((cast, fcr, held_fire_bolt));
        Ok(())
    }

    /// A cast sent for the local hero that no clip presents (the avatar lacks the skill, or the other
    /// player path has no clip of it): the hero stays busy for the skill's classic mode length (`attack`), so
    /// the client's held gate does not send the next command before the server's mode ends.
    /// `equipped`: the weapon family of the drawn hero, when known.
    pub(super) fn unpresented(&mut self, skill: u32, equipped: Option<&str>) {
        self.unpresented_with(skill, equipped, crate::attack::on());
    }

    fn unpresented_with(&mut self, skill: u32, equipped: Option<&str>, attack_on: bool) {
        if !attack_on {
            return;
        }
        let (Some(t), Some(class)) = (self.modes.as_ref(), self.class) else { return };
        let family = equipped.unwrap_or_else(|| if class == SORCERESS { crate::weaponcast::weapon_class().token() } else { "hth" });
        match t.mode_s(class, skill, family) {
            Ok((s, line)) => {
                self.clock.start(s);
                if !self.clock_logged.contains(&skill) {
                    self.clock_logged.push(skill);
                    let other = if class == SORCERESS || equipped.is_some() { "" } else { ", family hth for the other player path: HYPOTHESIS" };
                    println!("world player cast {skill} unpresented: the cast gate holds its classic mode ({line}{other}; D2R_CLIENT_ATTACK=0 off)");
                }
            }
            Err(e) => {
                if !self.clock_logged.contains(&skill) {
                    self.clock_logged.push(skill);
                    println!("world player cast {skill} unpresented and its mode length UNRESOLVED ({e}): the client's held fallback paces it");
                }
            }
        }
    }

    /// ord26 addendum + Round 53 addendum: classic AnimData SC timing for any class/skill/weapon family at live FCR.
    pub(super) fn spell_timing(&self, class: u8, skill: u32, family: &str, fcr: Option<u32>) -> Option<crate::attack::SpellTiming> {
        let retail = d2r_assets::skill_identity::retail(skill);
        let timed = all_caster_fcr_cadence_on()
            || (retail && skill == crate::classfx::fire_bolt::ID && crate::classfx::fire_bolt::on())
            || (retail && skill == crate::classfx::fire_ball::ID && fcr.is_some() && crate::classfx::fire_ball::on())
            || (retail && skill == crate::classfx::teleport::ID && teleport_timing_on());
        if !timed
            || (retail && skill == crate::classfx::fire_bolt::ID && !crate::classfx::fire_bolt::on())
            || (retail && skill == crate::classfx::fire_ball::ID && !crate::classfx::fire_ball::on())
            || (retail && skill == crate::classfx::teleport::ID && !teleport_timing_on())
        {
            return None;
        }
        self.modes.as_ref()?.spell_timing_with_fallback(class, skill, family, fcr)
    }

    /// melee: the classic attack cycle of `skill` (Attack and every A1 / A2 / TH / KK skill) for
    /// `class` holding `family` at the noted local attack rate (None: scaling off, the rate unknown, another mode, or no
    /// own AnimData record of the family).
    pub(super) fn attack_timing(&self, class: u8, skill: u32, family: &str) -> Option<crate::attack::SpellTiming> {
        self.modes.as_ref()?.skill_attack_timing(class, skill, family)
    }

    /// The unpresented mode clock holds ([`Player::unpresented`]).
    pub(super) fn busy(&self) -> bool {
        self.clock.busy()
    }

    /// Attack (skill 0) of the Sorceress avatar plays the A1 clip of the weapon family she holds
    /// (`attack::avatar_clip`). Err(true) = a clip already plays (the press is dropped, the clip holds the
    /// gate); Err(false) = no clip (the mode clock holds it).
    fn attack(a: &mut Avatars, target: [f32; 3], modes: Option<&crate::attack::ModeTables>, mode: &str) -> Result<String, (bool, String)> {
        let family = crate::weaponcast::weapon_class().token();
        let found = crate::attack::avatar_mode_clip(mode, family);
        // melee (every second staff swing played its sound without its clip): the client sends the
        // next swing on the classic attack cycle (0.77 s in this case), shorter than the HD A1 clip (stf_attack1
        // 0.800 s), so the next swing found the previous clip still playing and was dropped. Each swing is a new
        // attack mode on the server, so a swing during the same A1 clip restarts it; any other playing clip still
        // holds the press. Off: `D2R_ATTACK_RESTART=0`.
        let same_attack = attack_restart() && found.as_ref().is_some_and(|(_, clip)| a.active_actor().action() == Some(clip.as_str()));
        if a.busy() && !same_attack {
            return Err((true, "a cast clip is playing".into()));
        }
        let (label, clip) = found.ok_or((false, format!("no {mode} clip of the {family} family")))?;
        let actor = a.active_actor_mut();
        actor.face(target);
        let d = actor.play_action_as(&clip, Some(&label)).map_err(|e| (false, format!("{clip}: {e}")))?;
        // melee (A1 / IAS scaling): the clip spans the classic attack cycle at the hero's attack rate
        // (AnimData frames and speed of SOA1<family>, attackrate + diminished IAS - weapon speed). Bow and crossbow
        // clips carry an HD release point and take the release-mapped classic pose (as the SC casts, ord26); melee
        // clips carry no HD hit marker, so they scale uniformly (where the HD hit lands: UNRESOLVED). Without the rate
        // or an own AnimData record the clip stays unscaled. Off: `D2R_ATTACK_SCALE=0`.
        let timing = modes
            .filter(|_| crate::attack::attack_scale_on())
            .zip(crate::attack::local_attack_rate())
            .and_then(|(m, rates)| m.mode_timing(SORCERESS, mode, family, rates.attack_pct()));
        let Some(timing) = timing.filter(|t| d.is_finite() && d > 0.0 && t.cycle_s > 0.0) else {
            return Ok(format!("{label} {clip} ({family} family, {d:.3} s, unscaled)"));
        };
        let pose = crate::runcast::release_s(&clip).and_then(|release| crate::attack::ClassicSpellPose::new(&timing, release, d));
        let how = if let Some(pose) = pose {
            actor.set_classic_spell_pose(pose);
            "release-mapped classic pose"
        } else {
            actor.set_action_rate(d / timing.cycle_s);
            "uniform rate"
        };
        Ok(format!(
            "{label} {clip} ({family} family, {d:.3} s HD over the classic {:.3} s cycle, action {:.3} s, {how}: {})",
            timing.cycle_s, timing.action_s, timing.source
        ))
    }

    /// The client's held cast (`WorldFrameHost::player_held`), already in plan HD.
    pub(super) fn held(&mut self, held: Option<PlayerHeld>) {
        self.held = held;
    }

    /// Once per frame before `Scene::frame`: take the class from the confirmed hero, adopt a finished avatar load,
    /// then place the avatar at the hero's server position (plan HD, y = floor; without a hero the rig focus) and
    /// start this frame's casts (`floor`: HD ground height at x, z).
    pub(super) fn frame(&mut self, scene: &mut Scene, hero: Option<LocalHero>, focus: [f32; 3], dt: f32, floor: &dyn Fn(f32, f32) -> Option<f32>) {
        if let Some(h) = hero {
            let root = scene.args.root.clone();
            self.class(h.class, &root);
        }
        self.clock.step(dt);
        if self.tables.as_ref().is_some_and(JoinHandle::is_finished) {
            match self.tables.take().expect("checked").join() {
                Ok(Ok(t)) => {
                    // The other player path times other players' casts with the same tables.
                    crate::attack::share_mode_tables(std::sync::Arc::new(t.clone()));
                    self.modes = Some(t);
                }
                Ok(Err(e)) => println!("world player mode tables WITHHELD ({e}): an unpresented cast is paced by the client's held fallback"),
                Err(_) => println!("world player mode tables WITHHELD (the load thread panicked)"),
            }
        }
        let at = hero.map_or(focus, |h| floor(h.ground_hd[0], h.ground_hd[1]).map_or([h.ground_hd[0], focus[1], h.ground_hd[1]], |y| crate::unit_ray::feet(h.ground_hd, y))); // Unit ray
        if self.loading.as_ref().is_some_and(JoinHandle::is_finished) {
            let job = self.loading.take().expect("checked");
            match job.join() {
                Ok(Ok(mut a)) => {
                    mp::cast::apply(&mut a); // the castable skills now (castbg refreshes them when ready)
                    let limits = scene.dev.device.limits();
                    a.active_actor_mut().prewarm_programs(&limits);
                    crate::caster_shared::start(&scene.dev.owner, &scene.args.root, a.active_actor().set().shaders.clone().into_iter().collect(), "client hero avatar"); // Shared caster part and skin pipeline off the frame thread
                    crate::fur_shared::start(&scene.dev.owner, &scene.args.root, crate::fur_shared::Inputs::of(a.active_actor().set()).into_iter().collect(), "client hero avatar"); // Shared hair off the frame thread
                    println!("world player avatar (clientsorc): {}", a.active_actor().receipt());
                    scene.player_actor = Some(a);
                }
                Ok(Err(e)) => {
                    self.withheld = true;
                    println!("world player avatar WITHHELD ({e})");
                }
                Err(_) => {
                    self.withheld = true;
                    println!("world player avatar WITHHELD (the load thread panicked)");
                }
            }
        }
        if scene.player_actor.is_none() {
            // publish held channeled-skill state and dynamic aim for non-Sorceress local heroes (e.g. Druid
            // Arctic Blast 230 drawn via `others` / `other`) before stepping tickers in `set_player`.
            mp::castapi::set_local_held_unit(hero.map(|h| h.player));
            mp::castapi::set_cast_held(crate::map_avatar::AvatarId::Sorceress, self.held.map(|h| h.skill));
            let aim = self.held.map(|h| crate::unit_ray::feet(h.aim_xz, floor(h.aim_xz[0], h.aim_xz[1]).unwrap_or(at[1])));
            mp::castapi::inferno::set_cast_aim(aim);
            // Every class, from the first frame (behind the loading screen): the world's own effects of the tick.
            if self.class.map_or(world_fx_on(), |c| plan(c).world_fx) {
                if !self.world_fx_logged {
                    let why = match self.class {
                        Some(c) if !plan(c).avatar => format!("class {c} has no Avatars avatar"),
                        Some(_) => "the avatar is not resident yet".into(),
                        None => "the hero class is not confirmed yet".into(),
                    };
                    println!("world player world effects run without an avatar ({why}): torch flames, monster clip effects, enchant missiles, monster cast overlays, sounds (D2R_CLIENT_WORLD_FX=0 off)");
                    self.world_fx_logged = true;
                }
                scene.set_player(at, false, dt);
            }
            return;
        }
        for (c, fcr, held_fire_bolt) in std::mem::take(&mut self.pending) {
            let y = floor(c.target_xz[0], c.target_xz[1]).unwrap_or(at[1]);
            let Some(a) = scene.avatars() else { break };
            let target = crate::unit_ray::feet(c.target_xz, y);
            // melee: Attack is absent from the Sorceress rows and plays her weapon family's A1 clip.
            // A thrown Fulminating Potion needs both sound and clip. Throw (skill 2, plrmode TH,
            // empty skills.txt charclass) is no Sorceress row either; it plays the TH clip of her weapon family, timed by
            // the attack rate as A1 (D2MOO `gaPlayerModesAnimModulators`). Off: `D2R_AVATAR_THROW=0`.
            let retail_skill = d2r_assets::skill_identity::retail(c.skill);
            let generic_mode = match c.skill {
                crate::attack::ATTACK if retail_skill => Some(crate::attack::ATTACK_MODE),
                crate::attack::THROW if retail_skill && avatar_throw_on() => Some(crate::attack::THROW_MODE),
                _ => None,
            };
            if let Some(mode) = generic_mode
                && crate::attack::on()
                && !a.skills(a.active()).iter().any(|s| s.id == c.skill)
            {
                let restart = a.busy();
                let result = Self::attack(a, target, self.modes.as_ref(), mode);
                if attack_log() {
                    // melee test log: one line per swing press (started / restarted / dropped).
                    let what = match &result { Ok(_) if restart => "restarted", Ok(_) => "started", Err((true, _)) => "dropped (a cast clip is playing)", Err((false, _)) => "not presented" };
                    let line = result.as_ref().map_or("", String::as_str);
                    println!("melee swing {what} {line}");
                }
                match result {
                    Ok(line) => {
                        if retail_skill && c.skill == crate::attack::THROW {
                            // The held throwing potion's
                            // flight and range-end hit (classfx::throw), created at the TH mode's classic action
                            // time (SrvDo003 runs at the mode's action frame), else the clip's HD release point.
                            let family = crate::weaponcast::weapon_class().token();
                            let timing = self.modes.as_ref()
                                .filter(|_| crate::attack::attack_scale_on())
                                .zip(crate::attack::local_attack_rate())
                                .and_then(|(m, rates)| m.mode_timing(SORCERESS, mode, family, rates.attack_pct()));
                            let (delay_s, how) = match timing {
                                Some(t) => (t.action_s, format!("classic TH action {:.3} s of {:.3} s: {}", t.action_s, t.cycle_s, t.source)),
                                None => match crate::attack::avatar_mode_clip(mode, family).and_then(|(_, clip)| crate::runcast::release_s(&clip).map(|r| (clip, r))) {
                                    Some((clip, r)) => (r, format!("{clip} HD release point {r:.3} s (no classic timing)")),
                                    None => (0.0, "no classic timing nor HD release point: at the press (UNRESOLVED)".to_string()),
                                },
                            };
                            println!("{}", crate::classfx::throw::avatar_throw(at, target, delay_s, &how));
                        }
                        if c.skill != crate::attack::ATTACK {
                            println!("world player cast {} (melee avatar {mode}) plays {line}", c.skill);
                        } else if !self.attack_logged {
                            self.attack_logged = true;
                            println!("world player attack (clientsorc): skill 0 Attack plays {line}; the clip holds the cast gate (D2R_CLIENT_ATTACK=0 off)");
                        }
                    }
                    Err((true, _)) => {}
                    Err((false, why)) => {
                        println!("world player cast {} not presented ({why})", c.skill);
                        self.unpresented(c.skill, None);
                    }
                }
                continue;
            }
            // The Attack and Throw off switches hold for the row's mode clip too.
            let switched_off = retail_skill && match c.skill {
                crate::attack::ATTACK => !crate::attack::on(),
                crate::attack::THROW => !crate::attack::on() || !avatar_throw_on(),
                _ => false,
            };
            if switched_off {
                println!("world player cast {} not presented (switched off)", c.skill);
                self.unpresented(c.skill, None);
                continue;
            }
            // ord26 addendum + Round 53 addendum: apply AnimData SC FCR cast timing systemically to ALL
            // Sorceress SC caster skills (`ClassicSpellPose`, e.g. 12 frames = 480 ms @ 10% FCR), never waiting
            // for unscaled HD clips or longer cast-overlay particle effects.
            let (class, family) = (self.class.unwrap_or(SORCERESS), crate::weaponcast::weapon_class().token());
            let timing = self.spell_timing(class, c.skill, family, fcr).or_else(|| self.attack_timing(class, c.skill, family));
            match a.cast_with_timing(c.skill, at, target, timing, held_fire_bolt) {
                CastOutcome::Started { .. } => {}
                CastOutcome::Withheld { reason, clip } => {
                    println!("world player cast {} not presented ({reason})", c.skill);
                    if clip.is_none() && reason != "a cast clip is playing" {
                        self.unpresented(c.skill, None);
                    }
                }
            }
        }
        // The held channel (the viewer's input side, map-viewer `held` / `heldaim`): the held skill of the
        // active avatar while the client sends its held commands, else none (a press is then one release, as the
        // viewer's one press without the button held); the channel's flames aim at the last sent held target and
        // the caster turns to the aim of the last flame request.
        if let Some(a) = scene.avatars() {
            mp::castapi::set_local_held_unit(None);
            mp::castapi::set_cast_held(a.active(), self.held.map(|h| h.skill));
            let aim = self.held.map(|h| crate::unit_ray::feet(h.aim_xz, floor(h.aim_xz[0], h.aim_xz[1]).unwrap_or(at[1])));
            mp::castapi::inferno::set_cast_aim(aim);
            if let Some(face) = mp::castapi::inferno::take_face() {
                a.active_actor_mut().face(face);
            }
        }
        if !self.logged {
            println!("world player avatar placed at the server position [{:.1}, {:.1}, {:.1}]", at[0], at[1], at[2]);
            self.logged = true;
        }
        // Walk / run / neutral from the client's movement state; a cast action keeps winning
        // (its own clock, `PlayerActor::apply_hero_motion`).
        let moving = match (self.motion.filter(|_| crate::locomotion::on()), scene.avatars()) {
            (Some(m), Some(a)) => a.active_actor_mut().apply_hero_motion(m) && m.mode.moving(),
            _ => false,
        };
        scene.set_player(at, moving, dt);
    }
}

/// clientsorc batch (`bin/client-casts`): the world device, to complete a frame read-back.
impl super::WorldScene {
    pub fn device(&self) -> &wgpu::Device {
        &self.scene.dev.device
    }

    /// clientsorc batch (`bin/client-class-fx`): the local player as at a new world's first frame (no class,
    /// no avatar, nothing pending), so the next `set_local_hero` confirms another class. Not a game behavior.
    pub fn reset_player(&mut self) {
        self.player = Player::default();
        self.scene.player_actor = None;
    }

    /// clientsorc batch: whether the Avatars avatar is resident.
    pub fn avatar_resident(&self) -> bool {
        self.scene.player_actor.is_some()
    }

    /// Plan HD to act HD (the inverse of `act_to_plan_hd`): the batch feeds the host as the window does.
    pub fn plan_to_act_hd(&self, plan_xz: [f32; 2]) -> [f32; 2] {
        let back = crate::object_pick::actors::act_to_plan_hd([0.0, 0.0], self.plan_origin_tiles);
        [plan_xz[0] - back[0], plan_xz[1] - back[1]]
    }

    /// A clean slate between batch skills: the viewer reset key's cast side (`castapi::reset`, AUTHORED test
    /// feature, the game has no such key) ends every running cast instance, ticker and state. One console line.
    pub fn reset_casts(&mut self) -> String {
        let _ = self.scene.join_particles();
        let line = mp::castapi::reset::reset_casts(&mut self.scene.p_streamer).line();
        mp::castapi::hydra::server::reset();
        mp::castapi::storm_server::reset();
        // The viewer side of the key also removes the Hydra head actors (`Heads::clear`).
        format!("{line}; {} Hydra head actor(s) removed", self.scene.hydra_heads.clear())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NET.client-local-hero-class-fx: every class runs the world's own effects; only the Sorceress loads the avatar.
    #[test]
    fn every_class_runs_the_world_effects_and_only_the_sorceress_loads_the_avatar() {
        const CLASSES: [(u8, &str); 7] = [(0, "Amazon"), (1, "Sorceress"), (2, "Necromancer"), (3, "Paladin"), (4, "Barbarian"), (5, "Druid"), (6, "Assassin")];
        for (class, name) in CLASSES {
            let p = plan(class);
            assert!(p.world_fx, "{name}: the world effects run");
            assert_eq!(p.avatar, class == SORCERESS, "{name}: avatar");
        }
    }

    #[test]
    #[ignore = "installed GameFiles and DX12, run alone in a fresh process with avatar preload enabled"]
    fn installed_cold_world_adopts_sorceress_avatar() {
        use crate::world_frame::{WorldFrameHost, WorldOpenOptions};
        use crate::world_host::{client::WorldScene, generated};
        use std::time::{Duration, Instant};

        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(|| -> Result<(), String> {
                // Intentionally do not call gamefiles::require or prepare the avatar here.
                assert!(d2r_assets::gamefiles::active().is_none());
                assert!(std::env::var_os("D2R_GAME_FILES").is_some_and(|p| !p.is_empty()));
                assert!(AHEAD.lock().unwrap().is_none());
                let root = std::env::var_os("D2R_CLIENT_WORLD_ROOT").map_or_else(|| PathBuf::from("."), PathBuf::from);
                assert!(!root.join(".local/extracted").try_exists().unwrap());
                let mut host = WorldScene::open_with_avatar(
                    WorldOpenOptions {
                        root: root.clone(),
                        extent: [1920, 1080],
                        backend: "dx12".into(),
                        seed: 518106277,
                        level: "1".into(),
                        difficulty: "0".into(),
                    },
                    Some(SORCERESS),
                )?;
                let result = (|| -> Result<(), String> {
                    if d2r_assets::gamefiles::active().is_none()
                        || !AHEAD.lock().unwrap().as_ref().is_some_and(|(r, c, ..)| r == &root && *c == SORCERESS)
                    {
                        return Err("missing installed game files or queued Sorceress avatar".into());
                    }
                    let at = host.plan_to_act_hd(generated::plan_start().ok_or("no plan start")?);
                    host.set_focus(at);
                    host.set_local_hero(Some(LocalHero { player: 1, class: SORCERESS, ground_hd: at }));
                    let end = Instant::now() + Duration::from_secs(90);
                    while Instant::now() < end {
                        let frame = host.frame(&mut |_, _, _, _| {})?;
                        if !frame.presented || host.player.loading() {
                            continue;
                        }
                        // player_ready() can also mean the fallback hero was drawn.
                        let avatar = host.scene.player_actor.as_ref().ok_or("Sorceress avatar was withheld")?;
                        if avatar.active() != crate::map_avatar::AvatarId::Sorceress || AHEAD.lock().unwrap().is_some() {
                            return Err("queued avatar was not adopted".into());
                        }
                        return Ok(());
                    }
                    Err("timed out waiting for the local Sorceress".into())
                })();
                result.and(host.close())
            })
            .unwrap()
            .join()
            .unwrap()
            .unwrap();
    }

    #[test]
    fn the_hero_sample_skips_only_a_drawn_sorceress() {
        let sorc = LocalHero { player: 1, class: SORCERESS, ground_hd: [1.0, 2.0] };
        let necro = LocalHero { class: 2, ..sorc };
        assert_eq!(hero_sample(Some(sorc), true), None, "the avatar draws her");
        assert_eq!(hero_sample(Some(sorc), false), Some(sorc), "loading: the hero sample draws her");
        assert_eq!(hero_sample(Some(necro), true), Some(necro));
        assert_eq!(hero_sample(None, true), None);
    }

    fn animdata(records: &[(&str, u32, u32)]) -> Vec<u8> {
        let mut out = (records.len() as u32).to_le_bytes().to_vec();
        for (name, frames, speed) in records {
            let mut r = vec![0u8; 160];
            r[..name.len()].copy_from_slice(name.as_bytes());
            r[8..12].copy_from_slice(&frames.to_le_bytes());
            r[12..16].copy_from_slice(&speed.to_le_bytes());
            out.extend(r);
        }
        out.extend(std::iter::repeat_n(0u8, 255 * 4));
        out
    }

    /// An unpresented sequence skill of the Assassin (anim SQ, no AnimData record of its own) starts its mode clock.
    #[test]
    fn an_unpresented_assassin_sequence_holds_the_cast_gate() {
        let plrtype = "Name\tToken\nAmazon\tAM\nSorceress\tSO\nNecromancer\tNE\nPaladin\tPA\nBarbarian\tBA\nExpansion\t\nDruid\tDZ\nAssassin\tAI\n";
        let skills = "skill\t*Id\tanim\tseqtrans\tseqnum\nInnate Sequence\t65\tSQ\tA1\t16\n";
        let tables = crate::attack::ModeTables::parse(animdata(&[("AIA1HTH", 13, 256)]), plrtype.as_bytes(), skills.as_bytes());
        let mut player = Player { class: Some(6), modes: Some(tables), ..Default::default() };
        assert!(!player.busy());
        player.unpresented(65, None);
        assert!(player.busy(), "the mode clock runs");
        assert_eq!(player.clock_logged, vec![65]);
    }

    /// A family with its own AnimData record only: the equipped one resolves, the bare hands one does not.
    #[test]
    fn an_unpresented_cast_uses_the_equipped_family() {
        let plrtype = "Name\tToken\nAmazon\tAM\nSorceress\tSO\nNecromancer\tNE\nPaladin\tPA\nBarbarian\tBA\n";
        let skills = "skill\t*Id\tanim\nSwing\t70\tA2\n";
        let tables = crate::attack::ModeTables::parse(animdata(&[("BAA21HS", 13, 256)]), plrtype.as_bytes(), skills.as_bytes());
        let mut player = Player { class: Some(4), modes: Some(tables), ..Default::default() };
        player.unpresented(70, None);
        assert!(!player.busy(), "no BAA2HTH record");
        player.unpresented(70, Some("1hs"));
        assert!(player.busy(), "BAA21HS runs the mode clock");
    }

    /// With D2R_CLIENT_ATTACK=0, unpresented never starts the mode clock even when mode tables are loaded.
    #[test]
    fn an_unpresented_cast_respects_the_attack_off_switch() {
        let plrtype = "Name\tToken\nAmazon\tAM\nSorceress\tSO\n";
        let skills = "skill\t*Id\tanim\nAttack\t0\tA1\n";
        let tables = crate::attack::ModeTables::parse(animdata(&[("SOA1HTH", 13, 256)]), plrtype.as_bytes(), skills.as_bytes());
        let mut player = Player { class: Some(SORCERESS), modes: Some(tables), ..Default::default() };
        player.unpresented_with(0, Some("hth"), false);
        assert!(!player.busy(), "attack off must not start the unpresented mode clock");
        assert!(player.clock_logged.is_empty());
    }
}
