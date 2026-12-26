//! Keep the loading screen up while the hero's cast effects load so that spells such as Ice Armor
//! are available as soon as the hero spawns.
//!
//! Previously, the connected client waited until the first world frame to load cast and buff effects.
//! It loaded them on eight threads at the lowest CPU priority and then streamed them one effect at a time.
//! The client refused casts during this delay.
//! Every join or level reopen repeated the full load.
//!
//! Now (on unless `D2R_CAST_SPAWN=0`):
//! - **Gate.** A late cast load arms [`wait`]; the client keeps its loading screen up while it reports a reason.
//!   It clears when the stream has delivered the hero's own class effects and the effects every hero can meet (the
//!   first two stream groups), or when the load fails or the stream ends. The rest streams after the spawn.
//! - **Priority.** The late load, its load and bind threads and the stream use normal priority by default.
//!   `D2R_CAST_PRIORITY=lowest` or `D2R_CAST_SPAWN=0` selects the lowest priority in `priority`.
//!   At the lowest priority, loading has stalled for minutes on busy hosts after spawn.
//!   Loading behind the screen reduces competition with gameplay for CPU time.
//! - **Kept load.** The CPU result of a late load (bound programs, plans, the catalogue's cast effects) is kept for
//!   the process ([`keep`]); the next world open in the same process (a second join, a level reopen) delivers it
//!   at once instead of loading again (`D2R_CAST_KEEP=0` reloads it). GPU resources belong to the device.
//!   Reusing the device lets the stream retain images across worlds (see [`KEEP_DEVICE_ENV`]).
//! - **Hero class.** The client passes the connected hero's class id ([`set_hero_class`]); the stream puts that
//!   class's effects first (playerclass.txt row `Code`), instead of the start classes of classpre.
//! - **Report.** The stream logs time, pipelines, images and their bytes per group (own class, shared, rest), and one
//!   timing line per world ([`Times`]: world drawn, effects loaded, own class ready, spawn, all ready, in ms after
//!   the catalogue). These timings depend on host load.
//!
//! - **Settle.** After those reasons the screen waits until the world's frames are short
//!   ([`SETTLE_ENV`]).
//!
//! AUTHORED host policy: the gate, the priority, the kept load, the settle wait. No output byte depends on it.
use super::ParticleEffect;
use super::cast::Pending;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub const ENV: &str = "D2R_CAST_SPAWN";
pub const KEEP_ENV: &str = "D2R_CAST_KEEP";

pub fn on() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0")
}
pub(super) fn keep_on() -> bool {
    on() && std::env::var(KEEP_ENV).map_or(true, |v| v.trim() != "0")
}

const OPEN: u8 = 0;
const LOADING: u8 = 1;
const STREAMING: u8 = 2;
static STATE: AtomicU8 = AtomicU8::new(OPEN);
static DONE: AtomicUsize = AtomicUsize::new(0);
static TOTAL: AtomicUsize = AtomicUsize::new(0);
static ARMED_AT: Mutex<Option<std::time::Instant>> = Mutex::new(None);
/// The connected hero's class id (playerclass.txt row), `u8::MAX` = not known.
static HERO: AtomicU8 = AtomicU8::new(u8::MAX);
/// The gate's generation: each arm (a new world's load) starts one; a stream of an earlier world (its thread still
/// finishing after the world closed) neither counts nor opens the new gate.
static GEN: AtomicU64 = AtomicU64::new(0);
/// first: the era whose next stream is the own class's first part (it counts toward no gate; 0 = none), and the
/// era whose first part is streaming now (the wait text).
static FIRST_PART: AtomicU64 = AtomicU64::new(0);
static FIRST_RUN: AtomicU64 = AtomicU64::new(0);

/// After the effects gate opens, keep the loading screen up while the world loads, adopts, equips or dresses
/// the hero's avatar. `world_host::client` reports pending work each frame. On a level reopen,
/// adopting the avatar, loading items and applying the outfit can each delay a visible frame if the screen
/// closes as soon as the effects are ready. The wait covers only the initial placement in each world.
/// It expires [`AVATAR_LIMIT_S`] seconds after the gate opens. Set `D2R_SPAWN_AVATAR=0` to skip it.
/// AUTHORED host policy.
pub const AVATAR_ENV: &str = "D2R_SPAWN_AVATAR";
/// AUTHORED safety limit of the avatar wait (s after the effects gate opened).
pub const AVATAR_LIMIT_S: f64 = 20.0;
static AVATAR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The era whose avatar wait ended (latched).
static AVATAR_DONE: AtomicU64 = AtomicU64::new(0);
/// The era whose effects gate opened, and when (the avatar wait counts from there).
static OPENED: Mutex<Option<(u64, std::time::Instant)>> = Mutex::new(None);
fn avatar_on() -> bool {
    on() && std::env::var(AVATAR_ENV).map_or(true, |v| v.trim() != "0")
}
/// The world host, every frame: whether the hero's avatar is still loading, adopted, equipped or dressed.
pub fn avatar(pending: bool) {
    if !avatar_on() {
        return;
    }
    let was = AVATAR.swap(pending, Ordering::AcqRel);
    if let Some(entry) = crate::host_jobs::entry() {
        let era = gate_generation();
        let timely = OPENED.lock().ok().and_then(|opened| *opened)
            .is_some_and(|(id, at)| id == era && at.elapsed().as_secs_f64() < AVATAR_LIMIT_S);
        entry.avatar(era, pending, timely);
    }
    if !pending {
        // Latched per world: once the avatar was ready after the gate opened, a later dressing (a changed worn list)
        // never brings the screen back.
        if let Some((era, at)) = *OPENED.lock().unwrap_or_else(|p| p.into_inner()) {
            if era == GEN.load(Ordering::Acquire) && AVATAR_DONE.swap(era, Ordering::AcqRel) != era && was && at.elapsed().as_secs_f64() < AVATAR_LIMIT_S {
                println!("906 castspawn avatar: the hero avatar is placed and dressed {:.1} s after the effects gate opened, {:.1} s after the cast load started; the loading screen may end ({AVATAR_ENV}=0: no avatar wait)", at.elapsed().as_secs_f64(), armed_s().unwrap_or(0.0));
            }
        }
    }
}
fn avatar_waiting() -> bool {
    if !avatar_on() || !AVATAR.load(Ordering::Acquire) {
        return false;
    }
    let Some((era, at)) = *OPENED.lock().unwrap_or_else(|p| p.into_inner()) else { return false };
    era == GEN.load(Ordering::Acquire) && AVATAR_DONE.load(Ordering::Acquire) != era && at.elapsed().as_secs_f64() < AVATAR_LIMIT_S
}

/// A waypoint can move the hero within one plan without reopening the world. For example, `group` keeps
/// plan 1+2+3+4+17 from the Rogue Encampment to the Cold Plains. In this case the ground remained black
/// while the host built the destination's terrain windows, with delays varying between clients.
/// The original game displays a loading screen during waypoint travel.
/// When the hero's focus jumps more than [`TRAVEL_JUMP_HD`] in one frame onto ground that is not resident,
/// keep the loading screen up until the host reports the same terrain readiness as at startup (ground under
/// the hero with no visible holes) or [`TRAVEL_LIMIT_S`] seconds elapse. A short Teleport over resident
/// ground does not trigger the wait. Set `D2R_SPAWN_TRAVEL=0` to disable the travel screen.
/// AUTHORED host policy.
pub const TRAVEL_ENV: &str = "D2R_SPAWN_TRAVEL";
/// AUTHORED: a focus move longer than this in one frame is a travel (HD units; a Sorceress Teleport stays below it).
pub const TRAVEL_JUMP_HD: f32 = 160.0;
/// AUTHORED safety limit of the travel wait.
pub const TRAVEL_LIMIT_S: f64 = 60.0;
struct Travel {
    last: Option<[f32; 2]>,
    since: Option<std::time::Instant>,
    suspended: bool,
}
static TRAVEL: Mutex<Travel> = Mutex::new(Travel { last: None, since: None, suspended: false });
static LEGACY_2D: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn legacy_2d() -> bool {
    LEGACY_2D.load(Ordering::Acquire)
}
// Legacy 2D renders its own map directly without waiting on 3D terrain residency or effect streams.
pub fn set_legacy_2d(active: bool) {
    let was = LEGACY_2D.swap(active, Ordering::AcqRel);
    if active && !was {
        let mut t = TRAVEL.lock().unwrap_or_else(|p| p.into_inner());
        if t.since.take().is_some() {
            t.suspended = true;
        }
        drop(t);
        SETTLE.lock().unwrap_or_else(|p| p.into_inner()).pending = false;
    }
}
fn travel_on() -> bool {
    on() && std::env::var(TRAVEL_ENV).map_or(true, |v| v.trim() != "0")
}
/// The world host, every frame: the hero's focus (x, z in HD) and whether the ground under it is resident.
pub fn terrain(focus: [f32; 2], resident: bool) {
    travel_frame(focus, resident);
    settle_frame(resident); // After the travel state of this frame
}
fn travel_frame(focus: [f32; 2], resident: bool) {
    if !travel_on() || legacy_2d() {
        return;
    }
    let mut t = TRAVEL.lock().unwrap_or_else(|p| p.into_inner());
    if legacy_2d() {
        return;
    }
    let jumped = t.last.is_some_and(|l| (focus[0] - l[0]).hypot(focus[1] - l[1]) > TRAVEL_JUMP_HD);
    let resume_suspended = std::mem::take(&mut t.suspended);
    t.last = Some(focus);
    match t.since {
        None if (jumped || resume_suspended) && !resident => {
            t.since = Some(std::time::Instant::now());
            println!("906 castspawn travel: the hero moved to [{:.0}, {:.0}] over ground that is not resident; the loading screen stays up until it is ({TRAVEL_ENV}=0: no travel screen)", focus[0], focus[1]);
        }
        Some(at) if resident || at.elapsed().as_secs_f64() >= TRAVEL_LIMIT_S => {
            let s = at.elapsed().as_secs_f64();
            t.since = None;
            if !resident && let Some(entry) = crate::host_jobs::entry() {
                entry.timeout(gate_generation());
            }
            if resident {
                println!("906 castspawn travel: the ground at the destination is resident {s:.1} s after the travel; the loading screen may end");
            } else {
                println!("906 castspawn travel: the loading screen ends after {TRAVEL_LIMIT_S} s although the ground at the destination is not resident");
            }
        }
        _ => {}
    }
}
/// A travel's loading screen is up (the ground at the destination is not resident yet).
pub fn travelling() -> bool {
    !legacy_2d() && travel_on() && TRAVEL.lock().unwrap_or_else(|p| p.into_inner()).since.is_some()
}
/// A new world: the next frame's focus is no travel.
pub(super) fn retire_wait() {
    // The old publisher threads have joined. No readiness milestone is emitted for a retired world.
    LEGACY_2D.store(false, Ordering::Release);
    STATE.store(OPEN, Ordering::Release);
    FIRST_PART.store(0, Ordering::Release);
    FIRST_RUN.store(0, Ordering::Release);
    AVATAR.store(false, Ordering::Release);
    ARMED_AT.lock().unwrap_or_else(|e| e.into_inner()).take();
    OPENED.lock().unwrap_or_else(|e| e.into_inner()).take();
    travel_reset();
    // loadperf settle: a new world's screen waits for its frames whether or not the effects gate arms (a kept load).
    SETTLE.lock().unwrap_or_else(|e| e.into_inner()).arm();
}

fn travel_reset() {
    let mut t = TRAVEL.lock().unwrap_or_else(|p| p.into_inner());
    (t.last, t.since, t.suspended) = (None, None, false);
}

/// Why the client keeps its loading screen up (the hero's own and the shared effects are not built yet, the hero's
/// avatar is not placed yet, or the ground at a travel's destination is not resident), or `None`.
pub fn wait() -> Option<String> {
    if legacy_2d() {
        return None;
    }
    let other = wait_other();
    if !settle_on() {
        return other;
    }
    let mut settle = SETTLE.lock().unwrap_or_else(|e| e.into_inner());
    match other {
        Some(why) => {
            settle.arm();
            Some(why)
        }
        None => {
            let (waiting, line) = settle.waiting(std::time::Instant::now());
            if let Some(line) = line {
                println!("{line}");
            }
            waiting.then(|| "settling the first frames".into())
        }
    }
}

/// AUTHORED host policy. The first frames can still be slow once terrain is resident and the other reasons
/// for [`wait`] have cleared. GPU measurements showed several slow frames on the first execution of
/// the terrain windows' render bundles. The frame thread waited for encoder workers in the graphics driver.
/// Keep drawing behind the loading screen until [`SETTLE_FRAMES`] consecutive resident frame intervals
/// each take at most [`SETTLE_FRAME_MS`] ms. The default limit is [`SETTLE_LIMIT_S`] seconds from
/// the first resident frame after the other waits clear. Each new world or other wait restarts this check.
/// The wait also ends if the world sends no frame for [`SETTLE_IDLE_S`] seconds.
/// Set `D2R_SPAWN_SETTLE=0` to disable settling or specify a limit of 0.1 to 5 seconds for diagnostics.
pub const SETTLE_ENV: &str = "D2R_SPAWN_SETTLE";
/// AUTHORED upper bound in milliseconds for a frame interval to count as settled.
pub const SETTLE_FRAME_MS: f64 = 50.0;
/// AUTHORED: this many settled frames in a row end the wait.
pub const SETTLE_FRAMES: u32 = 3;
/// AUTHORED settle limit in seconds from the first resident frame after other waits clear.
/// After joining, several more frames can exceed the threshold before frame times stabilise.
pub const SETTLE_LIMIT_S: f64 = 1.5;
/// AUTHORED limit without any world frame, s (after the other reasons ended or after the last frame).
pub const SETTLE_IDLE_S: f64 = 5.0;

fn settle_on() -> bool {
    // The gate's own tests read `wait` right after a reason ends; the settle wait has its tests on `Settle`.
    !cfg!(test) && on() && settle_limit().is_some()
}
/// The settle limit of this process, s ([`SETTLE_ENV`]); `None`: no settle wait.
fn settle_limit() -> Option<f64> {
    static LIMIT: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| settle_limit_value(std::env::var(SETTLE_ENV).ok().as_deref()))
}
/// [`settle_limit`] for a value of the switch: `0` is off, 0.1 to 5 is that limit, anything else the default.
pub fn settle_limit_value(v: Option<&str>) -> Option<f64> {
    match v.map(str::trim) {
        Some("0") => None,
        Some(v) => Some(v.parse::<f64>().ok().filter(|s| (0.1..=5.0).contains(s)).unwrap_or(SETTLE_LIMIT_S)),
        None => Some(SETTLE_LIMIT_S),
    }
}

/// The settle wait of one loading screen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Settle {
    /// Another reason held the screen and the frames have not settled since.
    pending: bool,
    /// When the other reasons were first seen ended.
    free: Option<std::time::Instant>,
    /// The first resident world frame after them.
    since: Option<std::time::Instant>,
    /// The last world frame, resident or not.
    tick: Option<std::time::Instant>,
    last: Option<std::time::Instant>,
    run: u32,
    slow: u32,
    worst_ms: f64,
    /// The limit of this wait, s.
    limit_s: f64,
}
static SETTLE: Mutex<Settle> = Mutex::new(Settle::new());

impl Settle {
    const fn new() -> Self {
        Self { pending: false, free: None, since: None, tick: None, last: None, run: 0, slow: 0, worst_ms: 0.0, limit_s: SETTLE_LIMIT_S }
    }
    /// Another reason holds the screen: the settle wait follows it.
    fn arm(&mut self) {
        *self = Self { pending: true, limit_s: self.limit_s, ..Self::new() };
    }
    /// One world frame while no other reason holds. The line when the wait ends with this frame.
    fn frame(&mut self, resident: bool, now: std::time::Instant) -> Option<String> {
        if !self.pending {
            return None;
        }
        self.free.get_or_insert(now);
        self.tick = Some(now);
        if !resident {
            (self.last, self.run) = (None, 0);
            return None;
        }
        let since = *self.since.get_or_insert(now);
        if let Some(last) = self.last {
            let ms = now.duration_since(last).as_secs_f64() * 1e3;
            if ms <= SETTLE_FRAME_MS {
                self.run += 1;
            } else {
                (self.run, self.slow, self.worst_ms) = (0, self.slow + 1, self.worst_ms.max(ms));
            }
        }
        self.last = Some(now);
        let waited = now.duration_since(since).as_secs_f64();
        let ended = if self.run >= SETTLE_FRAMES {
            Some(format!("{SETTLE_FRAMES} frames in a row took at most {SETTLE_FRAME_MS:.0} ms"))
        } else if waited >= self.limit_s {
            Some(format!("{} s passed and the frames are still longer than {SETTLE_FRAME_MS:.0} ms", self.limit_s))
        } else {
            None
        }?;
        self.pending = false;
        Some(format!(
            "906 castspawn settle: the loading screen may end {:.0} ms after the first resident frame: {ended}; {} frame(s) over {SETTLE_FRAME_MS:.0} ms stayed behind it (longest {:.0} ms) ({SETTLE_ENV}=0: no settle wait)",
            waited * 1e3, self.slow, self.worst_ms
        ))
    }
    /// Whether the screen still waits for the frames to settle (asked by the client each frame), and the line when a
    /// world that sends no frames ends the wait.
    fn waiting(&mut self, now: std::time::Instant) -> (bool, Option<String>) {
        if !self.pending {
            return (false, None);
        }
        let free = *self.free.get_or_insert(now);
        if now.duration_since(self.tick.unwrap_or(free)).as_secs_f64() >= SETTLE_IDLE_S {
            self.pending = false;
            return (false, Some(format!("906 castspawn settle: no world frame for {SETTLE_IDLE_S} s; no settle wait for this screen")));
        }
        (true, None)
    }
}

/// The world host, every frame (from [`terrain`]): counts the frame toward the settle wait.
fn settle_frame(resident: bool) {
    if !settle_on() || legacy_2d() {
        return;
    }
    let other = wait_other().is_some();
    let mut settle = SETTLE.lock().unwrap_or_else(|e| e.into_inner());
    if legacy_2d() {
        return;
    }
    settle.limit_s = settle_limit().unwrap_or(SETTLE_LIMIT_S);
    if other {
        settle.arm();
    } else if let Some(line) = settle.frame(resident, std::time::Instant::now()) {
        println!("{line}");
    }
}

/// The reasons of [`wait`] before the settle wait.
fn wait_other() -> Option<String> {
    if travelling() {
        return Some("entering the area".into());
    }
    match STATE.load(Ordering::Acquire) {
        OPEN if avatar_waiting() => Some("placing the hero".into()),
        LOADING if FIRST_RUN.load(Ordering::Acquire) == GEN.load(Ordering::Acquire) => Some("building the hero's class skill effects".into()),
        LOADING => Some(match super::castbg::preparing() {
            Some(p) => format!("loading the skill effects {p}%"),
            None => "loading the skill effects".into(),
        }),
        STREAMING => Some(format!("building the skill effects {}/{}", DONE.load(Ordering::Relaxed), TOTAL.load(Ordering::Relaxed))),
        _ => None,
    }
}

/// Check whether the loading screen still covers the world without changing `Settle::free`
/// or writing to the log.
pub fn waiting_now() -> bool {
    if legacy_2d() {
        return false;
    }
    if wait_other().is_some() {
        return true;
    }
    settle_on() && SETTLE.lock().is_ok_and(|s| s.pending)
}

/// Clamp frame time during loading (settling, travel or priming) and after a hitch or Alt-Tab. A long frame
/// can otherwise advance `CAST_CLOCK` or `WorldTime` far ahead of `live_ticks`. When visible frames resume,
/// effects can then advance eight ticks per frame to catch up, running at eight times normal speed at 60 FPS
/// or sixteen times normal speed at 120 FPS.
/// Set `D2R_CLOCK_CLAMP=0` to use raw wall-clock frame time. AUTHORED host policy.
pub const CLOCK_CLAMP_ENV: &str = "D2R_CLOCK_CLAMP";
/// AUTHORED: max frame dt while the loading screen / warm pass covers the world (one 60 Hz tick per frame).
pub const MAX_LOADING_DT: f32 = 1.0 / 60.0;
/// AUTHORED: max live frame dt (100 ms = 6 ticks at 60 Hz, strictly below `MAX_TICKS_PER_FRAME = 8` and
/// 2.5 game frames at 25 Hz < `MAX_TICK_FRAMES = 8`, keeping 10..1000 FPS gameplay wall-clock accurate).
pub const MAX_LIVE_DT: f32 = 0.1;

pub fn clock_clamp_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(CLOCK_CLAMP_ENV).map_or(true, |v| v.trim() != "0"))
}

pub fn clamp_frame_dt_value(dt: f32, covered: bool, on: bool) -> f32 {
    if !on {
        return dt;
    }
    if !dt.is_finite() || dt <= 0.0 {
        return 0.0;
    }
    let cap = if covered { MAX_LOADING_DT } else { MAX_LIVE_DT };
    dt.min(cap)
}

pub fn clamp_frame_dt(dt: f32, covered: bool) -> f32 {
    let clamped = clamp_frame_dt_value(dt, covered, clock_clamp_on());
    SLOW.lock().unwrap_or_else(|e| e.into_inner()).note(dt, clamped, covered);
    clamped
}

/// Frames in a row over [`MAX_LIVE_DT`] that count as a slow computer, not as a hitch (AUTHORED).
const SLOW_FRAMES: u32 = 3;
/// Most time (s) one slow frame gives the cast clock (AUTHORED).
const MAX_SLOW_DT: f32 = 1.0;

/// While frames stay slow, the time the clamp takes away goes to the cast clock: effects that outlive their missiles pile up
/// and make the frames slower still.
struct Slow {
    frames: u32,
    lost_s: f32,
}

static SLOW: std::sync::Mutex<Slow> = std::sync::Mutex::new(Slow { frames: 0, lost_s: 0.0 });

impl Slow {
    fn note(&mut self, raw: f32, clamped: f32, covered: bool) {
        self.frames = if !covered && raw.is_finite() && raw > clamped { self.frames.saturating_add(1) } else { 0 };
        self.lost_s = if self.frames > SLOW_FRAMES { raw.min(MAX_SLOW_DT) - clamped } else { 0.0 };
    }
}

/// Whether frames stay slow.
pub(super) fn slow() -> bool {
    SLOW.lock().is_ok_and(|s| s.frames > SLOW_FRAMES)
}

/// The time (s) this slow frame lost to the clamp, once.
pub(super) fn take_lost_s() -> f32 {
    SLOW.lock().map_or(0.0, |mut s| std::mem::take(&mut s.lost_s))
}

/// Seconds since the gate was armed (the client's log line and its safety limit).
pub fn armed_s() -> Option<f64> {
    ARMED_AT.lock().ok()?.map(|t| t.elapsed().as_secs_f64())
}

/// castbg started a late (or background) load for a new world: the gate closes. Returns the new era (the load
/// thread's [`mark_loaded`]).
pub(super) fn arm() -> u64 {
    if !on() {
        return GEN.load(Ordering::Acquire);
    }
    let era = GEN.fetch_add(1, Ordering::AcqRel) + 1;
    travel_reset(); // travel: a new world's first focus is no travel
    if let Ok(mut t) = TIMES.lock() {
        *t = Times { era, at: Some(std::time::Instant::now()), ..Times::default() };
    }
    vram_sample(Some(era), "catalogue (cast load starts)");
    DONE.store(0, Ordering::Relaxed);
    TOTAL.store(0, Ordering::Relaxed);
    if let Ok(mut a) = ARMED_AT.lock() {
        *a = Some(std::time::Instant::now());
    }
    if let Some(entry) = crate::host_jobs::entry() { entry.arm(era); }
    STATE.store(LOADING, Ordering::Release);
    era
}

/// The gate opens (`why` for the log).
pub(super) fn open(why: &str) {
    open_observed(why, None);
}

fn open_observed(why: &str, successful_stream: Option<u64>) {
    if STATE.swap(OPEN, Ordering::AcqRel) != OPEN {
        let era = GEN.load(Ordering::Acquire);
        *OPENED.lock().unwrap_or_else(|p| p.into_inner()) = Some((era, std::time::Instant::now())); // avatar
        let avatar_pending = AVATAR.load(Ordering::Acquire);
        if successful_stream == Some(era) && let Some(entry) = crate::host_jobs::entry() {
            entry.released(era, avatar_pending);
        }
        if !avatar_pending {
            AVATAR_DONE.store(era, Ordering::Release); // avatar: ready already, no wait in this world
        }
        stage(None, "spawn (loading screen ends)", |t| &mut t.spawn);
        let s = armed_s().unwrap_or(0.0);
        println!("906 castspawn: the loading screen may end ({why}) {s:.1} s after the cast load started ({ENV}=0: no wait)");
    }
}

/// The stream of an armed gate starts: `total` effects must arrive before the gate opens (0: opens now). `Some` =
/// this stream counts toward the gate (a stream without an armed gate does not): its generation for
/// [`stream_step`] and [`stream_open`].
pub(super) fn stream_begin(total: usize) -> Option<u64> {
    let era = GEN.load(Ordering::Acquire);
    if STATE.compare_exchange(LOADING, STREAMING, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return None;
    }
    TOTAL.store(total, Ordering::Relaxed);
    DONE.store(0, Ordering::Relaxed);
    if total == 0 {
        open("no own-class or shared effect to build");
    }
    Some(era)
}

/// One effect of the gate's set arrived (built or failed); ignored after a newer arm.
pub(super) fn stream_step(era: u64) {
    if GEN.load(Ordering::Acquire) == era {
        DONE.fetch_add(1, Ordering::Relaxed);
    }
}

/// The stream of generation `era` opens the gate; ignored after a newer arm (an earlier world's stream thread).
pub(super) fn stream_open(era: u64, why: &str) {
    if GEN.load(Ordering::Acquire) == era {
        open(why);
    }
}

/// Same gate transition as stream_open. Only its successful, nonempty delivery can qualify timing.
pub(super) fn delivered_open(era: u64, why: &str, delivered: bool) {
    if GEN.load(Ordering::Acquire) == era {
        open_observed(why, delivered.then_some(era));
    }
}

/// Read-only sample for the checked presenter. An open gate alone includes failure and timeout routes.
pub fn natural_entry_release(era: u64) -> bool {
    era != 0 && era == gate_generation() && avatar_on()
        && STATE.load(Ordering::Acquire) == OPEN && !travelling()
        && crate::host_jobs::entry().is_some_and(|entry| entry.natural(era))
}

/// first (castbg): the next late stream of `era` is the own class's first part of a phased load. It builds
/// those effects but counts toward no gate; the rest's stream (own class leftovers and the shared group) opens it.
pub(super) fn first_part(era: u64) {
    if on() && GEN.load(Ordering::Acquire) == era {
        FIRST_PART.store(era, Ordering::Release);
    }
}
/// The stream starting now: `Some(era)` (once) when it is the first part of the current era's phased load.
pub(super) fn take_first_part() -> Option<u64> {
    let era = FIRST_PART.swap(0, Ordering::AcqRel);
    (era != 0 && era == GEN.load(Ordering::Acquire) && STATE.load(Ordering::Acquire) == LOADING).then(|| {
        FIRST_RUN.store(era, Ordering::Release);
        era
    })
}
/// The load thread of `era` bound the own class's part first (first).
pub(super) fn mark_first(era: u64) {
    stage(Some(era), "own class bound", |t| &mut t.first);
}

/// Whether the stream counts toward an armed gate.
pub(super) fn streaming() -> bool {
    STATE.load(Ordering::Acquire) == STREAMING
}

/// The client: the connected hero's class id (`None` = not known).
pub fn set_hero_class(id: Option<u8>) {
    HERO.store(id.unwrap_or(u8::MAX), Ordering::Relaxed);
    if let Some(class_id) = id {
        super::cast::prebind_hero_class_if_loaded(class_id);
    }
}
pub(super) fn hero_class() -> Option<u8> {
    let h = HERO.load(Ordering::Relaxed);
    (h != u8::MAX && on()).then_some(h)
}
pub(super) fn hero_class_raw() -> Option<u8> {
    let h = HERO.load(Ordering::Relaxed);
    (h != u8::MAX).then_some(h)
}

/// One world's times in ms after the catalogue (the arm), for the one timing line.
#[derive(Default)]
struct Times {
    era: u64,
    at: Option<std::time::Instant>,
    drawn: Option<f64>,
    first: Option<f64>,
    loaded: Option<f64>,
    taken: Option<f64>,
    own: Option<f64>,
    spawn: Option<f64>,
    printed: bool,
    /// The process's local video memory use (bytes) when each stage was first reached
    vram: Vec<(&'static str, u64)>,
}
static TIMES: Mutex<Times> = Mutex::new(Times { era: 0, at: None, drawn: None, first: None, loaded: None, taken: None, own: None, spawn: None, printed: false, vram: Vec::new() });

/// Sets a time of the current world (`era`: only if still current; `None`: the current one).
fn mark(era: Option<u64>, set: impl FnOnce(&mut Times, f64)) {
    if let Ok(mut t) = TIMES.lock() {
        if era.is_some_and(|e| e != t.era) {
            return;
        }
        if let Some(ms) = t.at.map(|a| a.elapsed().as_secs_f64() * 1e3) {
            set(&mut t, ms);
        }
    }
}

/// [`mark`] for one named stage (`field`: its time, set once) plus vram's video memory sample when it is
/// first reached. The DXGI query runs outside the lock.
fn stage(era: Option<u64>, name: &'static str, field: fn(&mut Times) -> &mut Option<f64>) {
    let mut first = false;
    mark(era, |t, ms| {
        let f = field(t);
        if f.is_none() {
            *f = Some(ms);
            first = true;
        }
    });
    if first {
        vram_sample(era, name);
    }
}

/// The client registers the window adapter once per device with [`set_adapter`]. At each load stage,
/// sample this process's local video memory use through vram_tracking (DXGI `QueryVideoMemoryInfo`, local segment
/// group), the same figure as the Options VRAM row. The timing log lists the samples in stage order.
/// Without a registered adapter there is no sample. These measurements do not affect loading.
static ADAPTER: Mutex<Option<crate::vram_tracking::AdapterKey>> = Mutex::new(None);

/// The client's window adapter for the stage samples; one line with the use when a new device opens.
pub fn set_adapter(key: crate::vram_tracking::AdapterKey) {
    *ADAPTER.lock().unwrap_or_else(|p| p.into_inner()) = Some(key);
    if let Some((u, b)) = vram_now() {
        println!("906 castspawn vram: window device opened, local video memory use {:.2} GB of a {:.2} GB budget", gb(u), gb(b));
    }
}

/// (local use, local budget) in bytes of this process on the named adapter.
pub fn vram_now() -> Option<(u64, u64)> {
    let key = (*ADAPTER.lock().unwrap_or_else(|p| p.into_inner()))?;
    crate::vram_tracking::query_bar_for(key).filter(|b| b.os_budget).map(|b| (b.usage, b.budget))
}

pub fn gb(b: u64) -> f64 {
    b as f64 / 1e9
}

fn vram_sample(era: Option<u64>, name: &'static str) {
    let Some((used, _)) = vram_now() else { return };
    if let Ok(mut t) = TIMES.lock() {
        if era.is_none_or(|e| e == t.era) {
            t.vram.push((name, used));
        }
    }
}

/// clientload loadscreen: the current gate generation (a new world's load starts a new one).
pub fn gate_generation() -> u64 {
    GEN.load(Ordering::Acquire)
}

/// clientload loadscreen: how far the gate's wait has come, 0..=1, for the client's loading bar. AUTHORED
/// mapping of the gate's own counters (the game's own progress source is UNRESOLVED): loading the effects 0..0.5 by
/// castbg's percent (the own class's first part: 0.5), building the own and shared set 0.5..1 by effects built,
/// the gate open 1 (0.95 while the hero's avatar is still placed); entering an area by travel 0.5.
pub fn progress() -> f32 {
    if legacy_2d() {
        return 1.0;
    }
    if travelling() {
        return 0.5;
    }
    match STATE.load(Ordering::Acquire) {
        LOADING if FIRST_RUN.load(Ordering::Acquire) == GEN.load(Ordering::Acquire) => 0.5,
        LOADING => super::castbg::preparing().map_or(0.0, |p| p.min(100) as f32 / 200.0),
        STREAMING => {
            let (d, t) = (DONE.load(Ordering::Relaxed), TOTAL.load(Ordering::Relaxed));
            0.5 + if t == 0 { 0.5 } else { 0.5 * d.min(t) as f32 / t as f32 }
        }
        _ if avatar_waiting() => 0.95,
        _ => 1.0,
    }
}

/// The client drew the world for the first time (beneath the loading screen when it waits).
pub fn world_drawn() {
    stage(None, "world drawn", |t| &mut t.drawn);
}
/// The load thread of `era` delivered its result (built or kept).
pub(super) fn mark_loaded(era: u64) {
    stage(Some(era), "effects loaded", |t| &mut t.loaded);
}
/// The frame thread took the delivery (after the world's first frame).
pub(super) fn mark_taken() {
    stage(None, "taken by the frame", |t| &mut t.taken);
}
/// The stream of `era` has built the hero's own class group.
pub(super) fn stream_own(era: u64) {
    stage(Some(era), "own class ready", |t| &mut t.own);
}
/// The stream of `era` ended (`left` effects not built: the world closed); prints the timing line once.
pub(super) fn stream_end(era: u64, left: usize) {
    if left == 0 {
        vram_sample(Some(era), "all ready");
    }
    let mut line = None;
    mark(Some(era), |t, ms| {
        if t.printed {
            return;
        }
        t.printed = true;
        let f = |v: Option<f64>| v.map_or("-".to_string(), |v| format!("{v:.0}"));
        let all = if left == 0 { format!("{ms:.0}") } else { format!("not reached (the world closed at {ms:.0} with {left} effects not built)") };
        let first = t.first.map_or(String::new(), |v| format!("own class bound {v:.0} (first), "));
        let vram = if t.vram.is_empty() {
            String::new()
        } else {
            let v: Vec<String> = t.vram.iter().map(|(n, b)| format!("{n} {:.2}", gb(*b))).collect();
            format!("; vram local video memory use (GB, in stage order): {}", v.join(", "))
        };
        line = Some(format!(
            "906 castspawn timing (ms after the catalogue): world drawn {}, {first}effects loaded {}, taken by the frame {}, own class ready {}, spawn (loading screen ends) {}, all ready {all}{vram}",
            f(t.drawn), f(t.loaded), f(t.taken), f(t.own), f(t.spawn)
        ));
    });
    if let Some(l) = line {
        println!("{l}");
    }
}

/// The connected client reuses the world device across worlds in the same process (`world_host::client`).
/// The late cast stream retains images on that device through particle_gpu's `imageshare::keep`, so reopening
/// a world can reuse them without decoding or uploading them again. Set `D2R_CLIENT_KEEP_DEVICE=0` to create
/// a device per world and disable image retention. AUTHORED host policy.
pub const KEEP_DEVICE_ENV: &str = "D2R_CLIENT_KEEP_DEVICE";
pub fn keep_device_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(KEEP_DEVICE_ENV).map_or(true, |v| v.trim() != "0"))
}
/// The kept CPU result of a late load.
struct Kept {
    admitted: Vec<u32>,
    effects: BTreeMap<String, Arc<ParticleEffect>>,
    pending: Pending,
}
static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

/// Keep a delivered late load for the next world open of this process.
pub(super) fn keep(admitted: Vec<u32>, effects: &BTreeMap<String, Arc<ParticleEffect>>, pending: &Pending) {
    if !keep_on() {
        return;
    }
    if let Ok(mut k) = KEPT.lock() {
        *k = Some(Kept { admitted, effects: effects.clone(), pending: pending.keep() });
    }
}

/// The kept load for these admitted skills, if any (a copy of its maps; the programs are shared `Arc`s).
pub(super) fn kept(admitted: &[u32]) -> Option<(BTreeMap<String, Arc<ParticleEffect>>, Pending)> {
    if !keep_on() {
        return None;
    }
    let k = KEPT.lock().ok()?;
    let k = k.as_ref().filter(|k| k.admitted == admitted)?;
    Some((k.effects.clone(), k.pending.keep()))
}

/// Whether a load for these admitted skills is kept (no copy).
pub(super) fn has_kept(admitted: &[u32]) -> bool {
    keep_on() && KEPT.lock().is_ok_and(|k| k.as_ref().is_some_and(|k| k.admitted == admitted))
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The gate is process state: its tests run one at a time.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    /// loadperf settle: not armed, nothing waits; armed, the screen waits until three resident frames in a row
    /// were short; a long frame starts the count again and is reported; frames over ground that is not resident do
    /// not count.
    #[test]
    fn the_settle_wait_ends_after_short_frames_in_a_row() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut s = Settle::new();
        assert_eq!(s.waiting(at(0)), (false, None), "no reason held the screen");
        assert_eq!(s.frame(true, at(0)), None);
        s.arm();
        assert!(s.waiting(at(0)).0);
        assert_eq!(s.frame(false, at(10)), None, "not resident");
        assert_eq!(s.frame(true, at(100)), None, "the first resident frame has no interval");
        assert_eq!(s.frame(true, at(230)), None, "130 ms");
        assert_eq!(s.frame(true, at(246)), None);
        assert_eq!(s.frame(true, at(340)), None, "94 ms: the count starts again");
        assert_eq!(s.frame(true, at(356)), None);
        assert_eq!(s.frame(true, at(372)), None);
        assert!(s.waiting(at(380)).0);
        let line = s.frame(true, at(388)).expect("three short frames in a row");
        assert!(line.contains("may end 288 ms after the first resident frame") && line.contains("2 frame(s) over 50 ms") && line.contains("longest 130 ms"), "{line}");
        assert_eq!(s.waiting(at(400)), (false, None));
        assert_eq!(s.frame(true, at(900)), None, "ended: a later long frame brings nothing back");
    }

    /// loadperf settle: frames that stay long end the wait at its limit; a world that sends no frames ends it
    /// after the idle limit, frames over ground that is not resident keep it; a new reason arms it again.
    #[test]
    fn the_settle_wait_is_bounded() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut s = Settle::new();
        s.arm();
        let mut line = None;
        let mut t = 0;
        while line.is_none() && t < 5000 {
            line = s.frame(true, at(t));
            t += 80;
        }
        let line = line.expect("ends at the limit");
        assert!(t <= 80 * 20 && line.contains("1.5 s passed"), "{t} {line}");
        assert_eq!(settle_limit_value(None), Some(SETTLE_LIMIT_S));
        assert_eq!(settle_limit_value(Some(" 0 ")), None, "off");
        assert_eq!(settle_limit_value(Some("0.75")), Some(0.75));
        for other in ["1", "", "x", "9", "0.01", "nan"] {
            let want = if other == "1" { 1.0 } else { SETTLE_LIMIT_S };
            assert_eq!(settle_limit_value(Some(other)), Some(want), "{other:?}");
        }
        s.arm();
        assert_eq!(s.waiting(at(6000)), (true, None));
        assert_eq!(s.frame(false, at(10_900)), None, "a frame 4.9 s later, not resident");
        assert!(s.waiting(at(15_800)).0, "4.9 s after that frame");
        let (waiting, told) = s.waiting(at(15_900));
        assert!(!waiting && told.is_some_and(|l| l.contains("no world frame for 5 s")));
        s.arm();
        let (waiting, told) = s.waiting(at(20_000));
        assert!(waiting && told.is_none());
        assert!(!s.waiting(at(25_000)).0, "never a frame: 5 s after the other reasons ended");
        s.arm();
        assert!(s.pending && s.since.is_none() && s.run == 0);
    }

    /// travel: a long jump over ground that is not resident holds the screen until it is; a short move or a jump
    /// onto resident ground does not.
    #[test]
    fn travel_holds_a_long_jump_until_the_ground_is_resident() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        STATE.store(OPEN, Ordering::Release);
        travel_reset();
        terrain([0.0, 0.0], true);
        terrain([50.0, 0.0], false);
        assert!(!travelling(), "a short move is no travel");
        terrain([900.0, 0.0], true);
        assert!(!travelling(), "a jump onto resident ground");
        terrain([0.0, 900.0], false);
        assert_eq!(wait().as_deref(), Some("entering the area"));
        terrain([0.0, 900.0], false);
        assert!(travelling());
        terrain([0.0, 900.0], true);
        assert!(!travelling() && wait().is_none());
        travel_reset();
    }

    /// avatar: an avatar still on its way at the gate's opening holds the screen until it is ready, once per
    /// world; a later dressing does not bring the screen back.
    #[test]
    fn spawn_avatar_wait_holds_after_the_gate_once() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        STATE.store(OPEN, Ordering::Release);
        arm();
        avatar(true);
        assert!(wait().is_some_and(|w| w.starts_with("loading")), "the effects first");
        open("test");
        assert_eq!(wait().as_deref(), Some("placing the hero"));
        avatar(false);
        assert!(wait().is_none());
        avatar(true);
        assert!(wait().is_none(), "latched: a later dressing does not wait");
        arm();
        avatar(false);
        open("test");
        avatar(true);
        assert!(wait().is_none(), "ready at the opening: no wait in this world");
        avatar(false);
    }

    /// The gate: armed by a load, streaming its set, open after the set or at once for an empty set; a stream
    /// without an armed gate does not arm it.
    #[test]
    fn spawn_gate_opens_after_the_own_and_shared_set() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        STATE.store(OPEN, Ordering::Release);
        assert!(stream_begin(3).is_none());
        assert!(wait().is_none() && !streaming(), "a stream alone does not arm the gate");
        arm();
        assert!(wait().is_some_and(|w| w.starts_with("loading the skill effects")));
        let era = stream_begin(2).expect("armed");
        stream_step(era);
        assert_eq!(wait().as_deref(), Some("building the skill effects 1/2"));
        stream_step(era);
        stream_open(era, "test");
        assert!(wait().is_none());
        arm();
        assert!(stream_begin(0).is_some());
        assert!(wait().is_none(), "an empty set opens at once");
        // An earlier world's stream thread finishing after the next arm neither counts nor opens.
        arm();
        let old = stream_begin(1).expect("armed");
        arm();
        stream_step(old);
        stream_open(old, "an earlier world");
        assert!(wait().is_some_and(|w| w.starts_with("loading")), "the new gate stays closed");
        // first: a first part is taken once, only for the current era, and its stream opens nothing.
        let e = arm();
        first_part(e - 1);
        assert_eq!(take_first_part(), None, "an earlier era's first part");
        first_part(e);
        assert_eq!(take_first_part(), Some(e));
        assert_eq!(take_first_part(), None, "once");
        assert!(wait().is_some_and(|w| w.starts_with("building the hero's class")));
        assert!(stream_begin(1).is_some(), "the rest's stream still opens the gate");
        // Timing marks: only the current era counts.
        let now = arm();
        mark_loaded(now - 1);
        mark_loaded(now);
        world_drawn();
        let t = TIMES.lock().unwrap();
        assert!(t.era == now && t.loaded.is_some() && t.drawn.is_some() && t.own.is_none());
    }

    /// loadscreen: the bar's fraction rises through loading, streaming and the open gate.
    #[test]
    fn loadscreen_progress_rises_with_the_gate() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        STATE.store(OPEN, Ordering::Release);
        travel_reset();
        let era = arm();
        assert!(gate_generation() == era && progress() <= 0.5);
        let s = stream_begin(4).expect("armed");
        assert_eq!(progress(), 0.5);
        stream_step(s);
        stream_step(s);
        assert_eq!(progress(), 0.75);
        stream_open(s, "test");
        assert_eq!(progress(), 1.0);
    }

    #[test]
    fn only_frames_that_stay_slow_give_their_lost_time_back() {
        let mut slow = Slow { frames: 0, lost_s: 0.0 };
        let mut lost = |raw: f32, covered: bool| {
            slow.note(raw, clamp_frame_dt_value(raw, covered, true), covered);
            slow.lost_s
        };
        assert_eq!([2.0, 0.3, 0.3].map(|raw| lost(raw, false)), [0.0; 3], "a hitch");
        assert!((lost(0.3, false) - 0.2).abs() < 1e-6 && (lost(5.0, false) - 0.9).abs() < 1e-6);
        assert_eq!(lost(0.05, false), 0.0);
        assert_eq!([0.3; 6].map(|raw| lost(raw, true)), [0.0; 6], "behind the loading screen");
    }

    /// Slow frames behind the loading screen or after a hitch or Alt-Tab must not accumulate enough clock debt
    /// to advance effects by eight ticks per frame when visible frames resume.
    #[test]
    fn clock_clamp_prevents_post_load_effect_catchup_burst() {
        // Basic clamp policy
        assert_eq!(clamp_frame_dt_value(0.5, true, true), MAX_LOADING_DT);
        assert_eq!(clamp_frame_dt_value(10.0, true, true), MAX_LOADING_DT);
        assert_eq!(clamp_frame_dt_value(0.5, false, true), MAX_LIVE_DT);
        assert_eq!(clamp_frame_dt_value(10.0, false, true), MAX_LIVE_DT);
        assert!((clamp_frame_dt_value(1.0 / 60.0, false, true) - 1.0 / 60.0).abs() < 1e-7);
        assert!((clamp_frame_dt_value(1.0 / 120.0, false, true) - 1.0 / 120.0).abs() < 1e-7);
        assert!((clamp_frame_dt_value(1.0 / 30.0, false, true) - 1.0 / 30.0).abs() < 1e-7);
        assert_eq!(clamp_frame_dt_value(f32::NAN, false, true), 0.0);
        assert_eq!(clamp_frame_dt_value(-0.5, false, true), 0.0);
        assert_eq!(clamp_frame_dt_value(1.5, true, false), 1.5, "off switch keeps raw dt");

        // Simulate five 400 ms frames during travel or settling, then resume visible play at 120 FPS.
        use super::super::cast::{CastClock, MAX_TICKS_PER_FRAME, ticks_due};
        let run = |clamp_on: bool| -> (usize, usize) {
            let mut clock = CastClock::default();
            let start = clock.t;
            let mut done = 0usize;
            for _ in 0..5 {
                clock.advance(clamp_frame_dt_value(0.4, true, clamp_on));
                let (last, _) = ticks_due((clock.t - start) as f32, done);
                done = done.max(last);
            }
            let mut max_visible_step = 0usize;
            let mut clipped_visible = 0usize;
            for _ in 0..24 {
                clock.advance(clamp_frame_dt_value(1.0 / 120.0, false, clamp_on));
                let (last, clipped) = ticks_due((clock.t - start) as f32, done);
                max_visible_step = max_visible_step.max(last - done);
                clipped_visible += usize::from(clipped);
                done = done.max(last);
            }
            (max_visible_step, clipped_visible)
        };
        let (raw_max, raw_clipped) = run(false);
        assert_eq!(raw_max, MAX_TICKS_PER_FRAME, "unclamped reproduces 8-tick/frame burst (16x at 120 FPS)");
        assert!(raw_clipped > 0, "unclamped clips visible frames after loading screen drops");
        let (clamped_max, clamped_clipped) = run(true);
        assert!(clamped_max <= 1, "clamped steps at most 1 tick per 120 FPS frame, got {clamped_max}");
        assert_eq!(clamped_clipped, 0, "clamped never clips visible frames");
    }

    #[test]
    fn legacy_2d_bypasses_3d_residency_and_resumes_cleanly_in_hd() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        set_legacy_2d(false);
        STATE.store(OPEN, Ordering::Release);
        travel_reset();

        terrain([1246.0, 926.0], true);
        terrain([306.0, 536.0], false);
        assert!(travelling());
        assert_eq!(wait().as_deref(), Some("entering the area"));

        set_legacy_2d(true);
        assert!(!travelling());
        assert!(wait().is_none());
        assert!(!waiting_now());
        assert_eq!(progress(), 1.0);

        terrain([1500.0, 900.0], false);
        assert!(!travelling());
        assert!(wait().is_none());

        // Background arm() must not clobber active Legacy 2D mode; synchronous retire_wait() resets it on teardown.
        arm();
        assert!(legacy_2d(), "background arm() preserves active legacy_2d bypass");
        assert!(wait().is_none());
        retire_wait();
        assert!(!legacy_2d(), "world retirement clears legacy_2d bypass until new world renders");
        arm();
        assert!(wait().is_some(), "new world arm() after retirement holds loading screen until first frame");
        set_legacy_2d(true);
        assert!(wait().is_none());
        open("test");

        // Returning from Legacy 2D to HD at an unresident destination that was mid-travel must re-arm travel wait.
        set_legacy_2d(false);
        assert!(!travelling());
        terrain([306.0, 536.0], true);
        terrain([1500.0, 900.0], false);
        assert!(travelling(), "jumping onto unresident ground arms HD travel wait");
        set_legacy_2d(true);
        assert!(!travelling() && wait().is_none(), "entering Legacy 2D suspends HD travel wait");
        set_legacy_2d(false);
        terrain([1500.0, 900.0], false);
        assert!(travelling(), "returning to HD over the same unresident destination resumes suspended travel wait");
        terrain([1500.0, 900.0], true);
        assert!(!travelling() && wait().is_none());

        set_legacy_2d(false);
        travel_reset();
    }
}
