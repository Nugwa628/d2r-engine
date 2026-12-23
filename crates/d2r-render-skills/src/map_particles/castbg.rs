//! castbg (root 12:42, P2): on the first start after an update, the Sorceress skill effects
//! (prepared entry `cast-sorc`) are converted after the first frame instead of before it.
//!
//! - **When.** The viewer's catalogue asks [`start_if_needed`]. A usable cached entry loads
//!   with the catalogue as before. Otherwise (first start, version bump, changed input) one
//!   thread converts, loads and binds the programs, and the first frame does not wait for it.
//! - **Priority.** That thread and the load, bind and translation threads it starts run at
//!   [`priority`] (default the lowest CPU priority, normal I/O; prep b13). Loads,
//!   binds and pair translations use at most [`WORKERS`] threads. Under `--render-cores` the
//!   process default keeps them off the render cores.
//! - **Delivery.** One message, polled by the frame thread once per frame
//!   ([`Background::poll`]):
//!   - the streamer's catalogue becomes base plus casts (a map of `Arc`s, no record data copied);
//!   - the pairs, pipelines and records are built on a thread (`add_late`);
//!   - then the cast state is installed and the skills become castable.
//! - **Until then** a cast is refused with one reason: [`preparing_reason`] (skill bar,
//!   console line) and one HUD line ([`hud_line`]) with the percentage. No placeholder effect
//!   plays (root 12:42). A failure becomes the skill's WITHHELD reason.
//! - **Off switch.** `D2R_CAST_BACKGROUND=0` converts before the first frame, as before.
//!
//! AUTHORED: the HUD and reason texts, [`WORKERS`], and the percentage split: conversion
//! 0-90 % by program, load and bind 90-97 %, GPU build 97-99 %.
use super::cast::{CastSorc, Pending};
use super::particle_gpu::MapParticlesGpu;
use super::{Catalogue, ParticleEffect, ParticleStreamer};
use crate::map_avatar::Avatars;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};

pub const ENV: &str = "D2R_CAST_BACKGROUND";
/// Background work threads: loads, binds and pair translations (AUTHORED host value, root 12:42).
pub const WORKERS: usize = 2;

pub fn on() -> bool {
    std::env::var(ENV).map_or(true, |v| v != "0")
}

const IDLE: u32 = u32::MAX;
/// The percentage while the effects are prepared, else `IDLE`.
static PERCENT: AtomicU32 = AtomicU32::new(IDLE);
/// Why the effects did not arrive (the skills' WITHHELD reason).
static FAILED: Mutex<Option<String>> = Mutex::new(None);
/// The background work started by the catalogue, taken by the scene.
static HANDOFF: Mutex<Option<Background>> = Mutex::new(None);

/// The percentage while the skill effects are being prepared after the first frame.
pub fn preparing() -> Option<u32> {
    let p = PERCENT.load(Ordering::Relaxed);
    (p != IDLE).then_some(p)
}

/// The reason a cast is refused meanwhile (or the failure afterwards), for `cast::status`.
pub fn preparing_reason() -> Option<String> {
    if let Some(p) = preparing() {
        if WARM.load(Ordering::Relaxed) {
            return Some(format!("effects are being prepared {p}%")); // A warm start, no update
        }
        return Some(format!("effects are being prepared (first start after an update) {p}%"));
    }
    FAILED.lock().ok().and_then(|f| f.clone())
}

// ---------------------------------------------------------------------------------------------
// clientsorc first (root 2026-11-29; ported by clientload into the spawn gate)
// ---------------------------------------------------------------------------------------------
//
// The background work binds the plans of the connected hero's class first (`cast::Pending::build_first`)
// and sends them as a delivery of their own. The frame thread streams their effects and installs those skills while
// the other plans (monster missiles, enchants, overlays, other classes) bind. Then the full state replaces it; its
// late build starts after the first one ended (`particle_gpu::late_idle`: one late build at a time, pairs numbered
// after the first's). The spawn gate counts only the rest's stream (castspawn `first_part`), which holds
// the shared group. The class is the client's (castspawn `set_hero_class` from the HUD snapshot) as its
// playerclass.txt `Code`, the key skills.txt `charclass` uses. Unknown when the bind starts: one pass, as before.
// The late-pair prefetch runs for the first part only (the rest numbers after it).
// OFF by default (`D2R_CAST_FIRST=1`: phased). Live run 17 (CPU 100% builds): the own class bound after 28.3 s,
// because the plans of every class are built before any bind (class plans 20.9 s); the rest's 64 late pairs were then
// translated without the prefetch (23.0 s) after the first part's stream, and the first world's loading screen ended
// on its 90 s safety limit with 54/86 shared effects (one pass, runs 15/16: 40 s). The own class's first part gains
// nothing behind a screen that also waits for the shared group. AUTHORED host policy; the same programs and binds.
pub const FIRST_ENV: &str = "D2R_CAST_FIRST";
pub fn first_on() -> bool {
    std::env::var(FIRST_ENV).is_ok_and(|v| v.trim() == "1")
}
/// The own class's skills are installed while the rest still loads.
static OWN_READY: AtomicBool = AtomicBool::new(false);
/// first: the playerclass code and the admitted skills of the connected hero's class (`None`: not known yet, or
/// no admitted skill).
fn own_class_now(repo: &Path) -> std::result::Result<(String, std::collections::BTreeSet<u32>), String> {
    let id = super::castspawn::hero_class().ok_or("the hero's class is not known yet")?;
    let code = super::particle_gpu::classpre::hero_code(repo, id)?;
    let own = super::cast::own_class(repo, &code);
    if own.is_empty() {
        return Err(format!("class {code} has no admitted skill"));
    }
    Ok((code, own))
}
/// The percentage while the hero's casts still wait for their effects; `None` once the own class's skills are
/// installed (first) or nothing is prepared.
pub fn casts_waiting() -> Option<u32> {
    preparing().filter(|_| !OWN_READY.load(Ordering::Relaxed))
}

/// The one HUD line while preparing (the HUD font upper-cases it).
pub fn hud_line() -> Option<String> {
    casts_waiting().map(|p| if WARM.load(Ordering::Relaxed) {
        format!("SKILL EFFECTS ARE BEING PREPARED {p}%: CASTS ARE REFUSED UNTIL THEN")
    } else {
        format!("SKILL EFFECTS ARE BEING PREPARED {p}% (FIRST START AFTER AN UPDATE): CASTS ARE REFUSED UNTIL THEN")
    })
}

/// The conversion's progress (`done` of `total` steps), 0-90 %; only while a background conversion runs.
pub(crate) fn conversion_step(done: usize, total: usize) {
    if preparing().is_some() && total > 0 {
        PERCENT.store((done.min(total) * 90 / total) as u32, Ordering::Relaxed);
    }
}

fn set_percent(p: u32) {
    if preparing().is_some() {
        PERCENT.store(p, Ordering::Relaxed);
    }
}

thread_local! {
    static BACKGROUND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// prep b13 (skillpick measured more than 6.5 min without skills): the
/// priority of the background work. `D2R_CAST_PRIORITY`:
/// - `lowest` (default): Windows `THREAD_PRIORITY_LOWEST`, the CPU priority only; I/O and memory priority
///   stay normal, so the entry's ~900 MiB of writes are not queued behind every other disk user.
/// - `background`: `THREAD_MODE_BACKGROUND_BEGIN` (CPU, I/O and memory priority; the castbg rule before).
/// - `normal`: the thread keeps its priority.
/// AUTHORED host policy (no output byte depends on it).
pub const PRIORITY_ENV: &str = "D2R_CAST_PRIORITY";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    Lowest,
    Background,
    Normal,
}
pub fn priority() -> Priority {
    match std::env::var(PRIORITY_ENV).map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Ok("background") => Priority::Background,
        Ok("normal") => Priority::Normal,
        Ok("lowest") => Priority::Lowest,
        // Normal by default. The load runs behind the loading screen, and
        // at Lowest on a busy host it stalled at 90 % for more than 2 min (clientsorc duo24/duo25; `normal`: about
        // 21 s). `lowest` above or D2R_CAST_SPAWN=0 restore the Lowest default.
        _ if super::castspawn::on() => Priority::Normal,
        _ => Priority::Lowest,
    }
}

/// The calling thread at the background work's priority ([`priority`]); remembered for the work threads it starts.
pub fn background_thread() {
    BACKGROUND.with(|b| b.set(true));
    // P17 (pretrans prio1177): the translator processes this thread's requests start run below normal too, unless
    // the background work runs at normal priority (D2R_CAST_PRIORITY=normal). No output byte depends on it.
    #[cfg(feature = "shader-client")]
    d2r_shader_client::rpc::set_background_requests(priority() != Priority::Normal);
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentThread() -> isize;
            fn SetThreadPriority(thread: isize, priority: i32) -> i32;
        }
        const THREAD_MODE_BACKGROUND_BEGIN: i32 = 0x0001_0000;
        const THREAD_PRIORITY_LOWEST: i32 = -2;
        let p = match priority() {
            Priority::Lowest => Some(THREAD_PRIORITY_LOWEST),
            Priority::Background => Some(THREAD_MODE_BACKGROUND_BEGIN),
            Priority::Normal => None,
        };
        if let Some(p) = p {
            // SAFETY: documented call on the current thread's pseudo handle.
            unsafe { SetThreadPriority(GetCurrentThread(), p) };
        }
    }
}

/// Whether the calling thread does background work (its own work threads: [`WORKERS`], background).
pub fn in_background() -> bool {
    BACKGROUND.with(|b| b.get())
}

struct Delivery {
    effects: BTreeMap<String, Arc<ParticleEffect>>,
    pending: Option<Pending>,
    seconds: f64,
    /// first: the own class's part; a full state follows.
    first: bool,
}

/// The background conversion and what the frame thread does with its result.
pub struct Background {
    rx: mpsc::Receiver<Delivery>,
    started: std::time::Instant,
    /// After the delivery: the state that waits for the GPU build.
    pending: Option<Pending>,
    shown: u32,
    /// spawn: this load's era. first: a received delivery that waits for the previous late build; whether the
    /// pending state is the own class's part; whether that part is installed; the skills need a refresh.
    era: u64,
    queued: Option<Delivery>,
    pending_first: bool,
    first_done: bool,
    changed: bool,
    /// early: installed by [`Self::early`] in `Scene::new`; the first frame's poll ends it.
    done: bool,
    _unnumbered: Unnumbered,
}

/// Late loads whose builds have not numbered their pairs yet: a pair added before that voids their prefetch.
static UNNUMBERED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
struct Unnumbered;
impl Unnumbered {
    fn new() -> Self {
        UNNUMBERED.fetch_add(1, Ordering::AcqRel);
        Self
    }
}
impl Drop for Unnumbered {
    fn drop(&mut self) {
        UNNUMBERED.fetch_sub(1, Ordering::AcqRel);
    }
}
pub(super) fn unnumbered() -> bool {
    UNNUMBERED.load(Ordering::Acquire) != 0
}

/// clientload early (root 2026-11-29, item 3): a delivery already there when `Scene::new` has its particle
/// GPU (the kept load of an earlier world arrives 4 ms after the catalogue) streams from there, not after scene ready,
/// priming and the first frame (live run 16: taken 6.3 s after the catalogue). The late build runs on its own thread
/// (stream) or the one-block late thread; the open thread only starts it. `D2R_CAST_EARLY=0`: the first
/// frame takes it, as before. AUTHORED host policy.
pub const EARLY_ENV: &str = "D2R_CAST_EARLY";
pub fn early_on() -> bool {
    std::env::var(EARLY_ENV).map_or(true, |v| v.trim() != "0")
}

/// The connected client
/// also loads a cached (warm) cast entry on this background thread, after the first frame, instead of in
/// the particle catalogue that `Scene::new` waits for. The user's int log: the cast/buff part took
/// 5.7 s of the catalogue's 6.4 s and `Scene::new` waited 4.5 s for it; `NativeSet::new` then bound
/// those 192 programs a second time on the open thread. Same programs, plans, pairs and records; only
/// when they arrive changes (the castbg delivery). Until then a cast is refused with
/// [`preparing_reason`]. Warm work uses [`WORKERS_WARM`] load/bind threads at the castbg
/// priority. `D2R_CAST_LATE=0`: loaded in the catalogue as before. AUTHORED host policy.
pub const LATE_ENV: &str = "D2R_CAST_LATE";
/// Load/bind threads of a warm late load (AUTHORED host value: the start route's 8).
pub const WORKERS_WARM: usize = 8;
static WARM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn late_on() -> bool {
    std::env::var(LATE_ENV).map_or(true, |v| v != "0")
}
/// While the world primes (before its first presented frame) a warm late load is not
/// installed: its GPU build (pipelines and records, `add_late`) took a 6.9 s priming frame on the frame thread
/// (startup A/B 2026-11-28). The load threads keep working; the install follows at the first poll after the frame.
/// `D2R_CAST_HOLD=0`: installed in priming, as before.
/// No hold when the install streams (`streams`: the late build goes to its own thread,
/// `MapParticlesGpu::late_streams`) and the spawn loading screen covers the world: the stream then runs
/// beside the priming instead of after it (live run 15: the install waited 10.1 s for the first presented frame of a
/// reopened world under a busy CPU).
pub fn hold(priming: bool, streams: bool) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    priming
        && WARM.load(Ordering::Relaxed)
        && !(streams && super::castspawn::on())
        && *ON.get_or_init(|| std::env::var("D2R_CAST_HOLD").map_or(true, |v| v.trim() != "0"))
}
/// Load/bind threads of the background work: [`WORKERS`], or [`WORKERS_WARM`] for a warm late load.
pub fn workers() -> usize {
    if WARM.load(Ordering::Relaxed) { WORKERS_WARM } else { WORKERS }
}

/// loadperf build 8 (root 2026-12-04, stage-to-world hand-over): a cached cast and buff entry is loaded and bound
/// while character select is shown, and kept (`castspawn::keep`) for the world the player joins next. That
/// world's cast thread delivers the kept load at once, or waits for a load still running, instead of reading the
/// entry's packs (1 GiB of file reads on 8 threads) beside the scene build. The same build (`Pending::build`), the
/// same programs and binds; only its start moves. An entry that needs a conversion stays with the world's background
/// work. `D2R_CAST_PRELOAD=0`: the world loads it, as before. AUTHORED host policy.
pub const PRELOAD_ENV: &str = "D2R_CAST_PRELOAD";
static PRELOAD: Mutex<Option<crate::host_jobs::Job<()>>> = Mutex::new(None);

// Both the disk lookup and the unowned worker must target the same world, even
// if the stage closes between them. The negotiated mask is only for playback.
#[derive(Clone, Copy)]
struct PreloadCatalogue {
    native: bool,
}

impl PreloadCatalogue {
    fn run<R>(self, load: impl FnOnce() -> R) -> R {
        if self.native {
            crate::host_kind::with_world_cast_preload(load)
        } else {
            load()
        }
    }

    fn build(self, cat: &mut Catalogue, repo: &Path) -> Option<Pending> {
        self.run(|| Pending::build_lazy(cat, repo))
    }
}

/// Character select is on screen: starts the cast and buff load for the next world of `repo` (once; nothing when a
/// load is running or kept).
pub fn preload(repo: &Path) {
    if std::env::var(PRELOAD_ENV).is_ok_and(|v| v.trim() == "0") || !on() || !late_on() || !super::castspawn::keep_on() {
        return;
    }
    let target = PreloadCatalogue { native: super::castapi::monfx::warlock_demon::registered() };
    let admitted = super::cast::admitted();
    let mut slot = PRELOAD.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_some_and(|job| !job.is_finished()) || super::castspawn::has_kept(&admitted) {
        return;
    }
    let legacy = repo.join(super::cast::EXTRACTED);
    let cached = if crate::prepared::packaging::direct::direct_pvm_on() {
        Ok(true)
    } else {
        (|| -> Result<bool, String> {
            let Some(cache) = d2r_assets::prepared::Cache::from_env().map_err(|e| e.0)? else { return Ok(false) };
            let source = d2r_assets::prepared::source_or(vec![legacy.clone()]);
            let entry = target.run(|| cache.cached(&CastSorc(admitted.clone()), source.as_ref()));
            Ok(entry.map_err(|e| e.0)?.is_some())
        })()
    };
    if cached != Ok(true) {
        return;
    }
    let repo = repo.to_path_buf();
    let job = crate::host_jobs::spawn_unowned("casts preload", move || {
        let t = std::time::Instant::now();
        let mut cat = Catalogue { effects: BTreeMap::new() };
        let pending = target.build(&mut cat, &repo);
        match &pending {
            Some(p) if !d2r_assets::stop::requested() => {
                super::castspawn::keep(admitted, &cat.effects, p);
                println!("906 castbg preload: {} programs loaded and bound in {:.2} s during character select, kept for the next world", cat.effects.len(), t.elapsed().as_secs_f64());
            }
            _ => println!("906 castbg preload: nothing kept after {:.2} s (the world loads the effects)", t.elapsed().as_secs_f64()),
        }
    });
    match job {
        Ok(job) => {
            println!("906 castbg preload: the cast and buff effects load during character select ({PRELOAD_ENV}=0: when the world opens)");
            *slot = Some(job);
        }
        Err(e) => println!("906 castbg preload: thread not started ({e}); the world loads the effects"),
    }
}

/// The world's cast thread: waits for a character-select load still running; `true` when one was waited for.
fn wait_preload() -> bool {
    let job = PRELOAD.lock().unwrap_or_else(|e| e.into_inner()).take();
    job.is_some_and(|job| {
        let _ = job.join();
        true
    })
}

/// The catalogue's cast extension: `true` = the casts are prepared in the background (the entry needs
/// a conversion; nothing is added to the catalogue now), `false` = load them now as before.
pub fn start_if_needed(repo: &Path) -> bool {
    start_late(repo, false)
}

/// [`start_if_needed`]; `late` (castlate, the connected client): a cached entry goes to the
/// background thread too.
pub fn start_late(repo: &Path, late: bool) -> bool {
    WARM.store(false, Ordering::Relaxed);
    if !on() {
        return false;
    }
    let legacy = repo.join(super::cast::EXTRACTED);
    let cached = if crate::prepared::packaging::direct::direct_pvm_on() {
        Ok(true)
    } else {
        (|| -> Result<bool, String> {
            let Some(cache) = d2r_assets::prepared::Cache::from_env().map_err(|e| e.0)? else { return Ok(true) };
            let source = d2r_assets::prepared::source_or(vec![legacy.clone()]);
            Ok(cache.cached(&CastSorc(super::cast::admitted()), source.as_ref()).map_err(|e| e.0)?.is_some())
        })()
    };
    // An error here is reported by the normal load (same check), so it takes the old path.
    let warm = late && cached == Ok(true);
    if cached != Ok(false) && !warm {
        return false;
    }
    WARM.store(warm, Ordering::Relaxed);
    OWN_READY.store(false, Ordering::Relaxed);
    PERCENT.store(0, Ordering::Relaxed);
    if let Ok(mut f) = FAILED.lock() {
        *f = None;
    }
    let (tx, rx) = mpsc::channel();
    let repo = repo.to_path_buf();
    let era = super::castspawn::arm(); // The loading screen waits for the hero's effects
    let admitted = super::cast::admitted();
    // A load kept from an earlier world of this process is delivered at once.
    let kept = super::castspawn::kept(&admitted);
    let was_kept = kept.is_some();
    let spawned = crate::host_jobs::Builder::new().name("casts background".into()).spawn(move || {
        background_thread();
        let t = std::time::Instant::now();
        // loadperf build 8: a load started in character select is waited for and taken, not started again.
        let kept = kept.or_else(|| {
            let waited = wait_preload().then(|| super::castspawn::kept(&admitted)).flatten();
            if waited.is_some() {
                println!("906 castbg preload: the world took the character-select load after waiting {:.2} s for it", t.elapsed().as_secs_f64());
            }
            waited
        });
        if let Some((effects, pending)) = kept {
            start_prefetch(&effects, &repo); // prep prefetch (this world's numbering)
            set_percent(97);
            super::castspawn::mark_loaded(era);
            let _ = tx.send(Delivery { effects, pending: Some(pending), seconds: t.elapsed().as_secs_f64(), first: false });
            return;
        }
        let mut cat = Catalogue { effects: BTreeMap::new() };
        // first: the connected hero's class skills first, when it is known and has any here.
        let own = if first_on() { own_class_now(&repo) } else { Err(format!("off by default; {FIRST_ENV}=1: phased")) };
        let mut first_programs: BTreeMap<String, Arc<ParticleEffect>> = BTreeMap::new();
        let pending = match &own {
            Err(why) => {
                println!("906 castbg first: one pass ({why})");
                Pending::build_lazy(&mut cat, &repo)
            }
            Ok((code, own)) => {
                let first_tx = tx.clone();
                let mut deliver = |c: Catalogue, p: Pending| {
                    println!("906 castbg first: class {code}: {} of {} own skills castable ({} programs) {:.1} s after the start; the rest follows", p.castable(), own.len(), c.effects.len(), t.elapsed().as_secs_f64());
                    start_prefetch(&c.effects, &repo); // prep prefetch: the first late build numbers after the start's
                    super::castspawn::mark_first(era);
                    first_programs = c.effects.clone();
                    let _ = first_tx.send(Delivery { effects: c.effects, pending: Some(p), seconds: t.elapsed().as_secs_f64(), first: true });
                };
                Pending::build_first(&mut cat, &repo, own, &mut deliver)
            }
        };
        if let Some(p) = &pending {
            if own.is_err() {
                start_prefetch(&cat.effects, &repo); // prep prefetch (phased: the rest numbers after the first part)
            }
            // Kept with every program (first: both parts).
            let mut all = first_programs;
            all.extend(cat.effects.iter().map(|(k, e)| (k.clone(), e.clone())));
            super::castspawn::keep(admitted, &all, p);
        }
        set_percent(97);
        super::castspawn::mark_loaded(era);
        let _ = tx.send(Delivery { effects: cat.effects, pending, seconds: t.elapsed().as_secs_f64(), first: false });
    });
    if let Err(e) = spawned {
        PERCENT.store(IDLE, Ordering::Relaxed);
        super::castspawn::open("the cast load thread did not start");
        println!("906 castbg: background thread not started ({e}); the casts load now");
        return false;
    }
    if was_kept {
        println!("906 castspawn: the cast and buff effects loaded by an earlier world of this process are delivered now (kept load; {}=0: loaded again)", super::castspawn::KEEP_ENV);
    } else if warm {
        println!("906 castlate: the cast and buff effects (cached) load after the first frame on their thread at {:?} priority, {WORKERS_WARM} load threads ({LATE_ENV}=0: in the catalogue before it)", priority());
    } else {
        println!("906 castbg: the Sorceress skill effects need a conversion (first start after an update); converted after the first frame at {:?} priority ({PRIORITY_ENV}: lowest, background, normal; {ENV}=0: before it)", priority());
    }
    {
        let mut h = HANDOFF.lock().unwrap_or_else(|e| e.into_inner());
        *h = Some(Background { rx, started: std::time::Instant::now(), pending: None, shown: 0, era, queued: None, pending_first: false, first_done: false, changed: false, done: false, _unnumbered: Unnumbered::new() });
    }
    true
}

/// The scene takes the background work started by its catalogue (once).
pub fn take() -> Option<Background> {
    HANDOFF.lock().ok()?.take()
}

impl Background {
    /// Once per frame, before the particle update. `true` = finished (installed or withheld; the
    /// caller drops this). Refreshes the skills' reasons when the percentage changed.
    #[allow(clippy::too_many_arguments)]
    pub fn poll(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, streamer: &mut ParticleStreamer, gpu: &mut MapParticlesGpu, projection: &super::M4, avatars: Option<&mut Avatars>) -> bool {
        let done = self.done || self.step(device, queue, repo, streamer, gpu, projection);
        let p = PERCENT.load(Ordering::Relaxed);
        if done || p != self.shown || std::mem::take(&mut self.changed) {
            self.shown = p;
            if let Some(a) = avatars {
                super::cast::apply(a);
            }
        }
        done
    }

    /// early: `Scene::new`, once its particle GPU exists: a delivery that is already there is taken now.
    pub fn early(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, streamer: &mut ParticleStreamer, gpu: &mut MapParticlesGpu, projection: &super::M4) {
        if !early_on() || self.done {
            return;
        }
        let waiting = self.queued.is_none() && self.pending.is_none();
        self.done = self.step(device, queue, repo, streamer, gpu, projection);
        if waiting && (self.queued.is_some() || self.pending.is_some() || self.done || self.first_done) {
            println!("906 castspawn early: the cast delivery was taken in Scene::new {:.1} s after the catalogue, before priming and the first frame ({EARLY_ENV}=0: at the first frame)", self.started.elapsed().as_secs_f64());
        }
    }

    fn step(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, streamer: &mut ParticleStreamer, gpu: &mut MapParticlesGpu, projection: &super::M4) -> bool {
        if self.pending.is_none() {
            if self.queued.is_none() {
                match self.rx.try_recv() {
                    Ok(d) => self.queued = Some(d),
                    Err(mpsc::TryRecvError::Empty) => return false,
                    Err(mpsc::TryRecvError::Disconnected) => return self.fail("the background conversion ended without a result".into()),
                }
                super::castspawn::mark_taken();
            }
            // first: the rest's late build starts after the own class's one ended (its pairs number after those).
            if self.first_done && !gpu.late_idle() {
                return false;
            }
            let Some(d) = self.queued.take() else { return false };
            let first = d.first;
            let Some(pending) = d.pending else { return self.fail("the background conversion stopped".into()) };
            if first && let Some(entry) = crate::host_jobs::entry() { entry.first(self.era); }
            let n = d.effects.len();
            let part = if first { " own class's" } else if self.first_done { " other" } else { "" };
            println!("906 castbg: {n}{part} cast programs converted, loaded and bound in the background in {:.1} s ({:.1} s after the catalogue)", d.seconds, self.started.elapsed().as_secs_f64());
            if n == 0 {
                if !first {
                    super::castspawn::open("no cast program to draw");
                }
                return self.install_part(first, pending, "no cast program to draw (each skill prints its WITHHELD line)".into());
            }
            let mut effects = streamer.catalogue.effects.clone();
            for (k, e) in &d.effects {
                effects.entry(k.clone()).or_insert_with(|| e.clone());
            }
            streamer.catalogue = Arc::new(Catalogue { effects });
            if first && gpu.late_streams() {
                super::castspawn::first_part(self.era); // first: this stream counts toward no gate
            }
            let hitch_span = d2r_assets::hitch::span("castbg late effects install");
            let r = gpu.add_late(device, queue, repo, d.effects, projection);
            drop(hitch_span);
            let streamed = match r {
                Err(e) => return self.fail(format!("late effect build: {e}")),
                Ok(streamed) => streamed,
            };
            // The effects stream in per effect (a drawn one first); the skills are
            // castable now, and a draw of an effect not arrived yet counts as withheld until it arrives.
            if streamed {
                return self.install_part(first, pending, format!("{n} late effects stream in per effect from their thread (late stream; D2R_CAST_LATE_STREAM=0: castable after one build)"));
            }
            if !first {
                set_percent(98);
            }
            self.pending = Some(pending);
            self.pending_first = first;
            return false;
        }
        match gpu.late_done() {
            None => false,
            Some(Ok(line)) => {
                let pending = self.pending.take().expect("checked above");
                if !self.pending_first {
                    super::castspawn::open("the late effects are built");
                }
                self.install_part(self.pending_first, pending, line)
            }
            Some(Err(e)) => self.fail(e),
        }
    }

    /// first: the own class's part is installed and the work goes on (`false`); a full state ends it.
    fn install_part(&mut self, first: bool, pending: Pending, line: String) -> bool {
        if !first {
            return self.install(pending, line);
        }
        pending.install();
        OWN_READY.store(true, Ordering::Relaxed);
        (self.first_done, self.changed) = (true, true);
        println!("906 castbg first: the own class's skill effects installed {:.1} s after the catalogue, the other effects still load; {line}", self.started.elapsed().as_secs_f64());
        false
    }

    fn install(&mut self, pending: Pending, line: String) -> bool {
        pending.install();
        if let Some(class_id) = super::castspawn::hero_class_raw() {
            super::cast::prebind_hero_class_if_loaded(class_id);
        }
        PERCENT.store(IDLE, Ordering::Relaxed);
        println!("906 castbg: Sorceress skill effects ready {:.1} s after the catalogue; {line}", self.started.elapsed().as_secs_f64());
        true
    }

    fn fail(&mut self, why: String) -> bool {
        PERCENT.store(IDLE, Ordering::Relaxed);
        super::castspawn::open("the cast load failed");
        println!("906 castbg: Sorceress skill effects WITHHELD ({why})");
        if let Ok(mut f) = FAILED.lock() {
            *f = Some(format!("skill effects WITHHELD ({why})"));
        }
        true
    }
}

// ---------------------------------------------------------------------------------------------
// prep prefetch (root 2026-11-21 10:0x; b13 proposal 2 = pretrans proposal 1)
// ---------------------------------------------------------------------------------------------
//
// b13 (GPU, zip -26): the late pairs started translating only when the frame thread took the delivery
// at scene ready, although the conversion had finished long before (g2: 27 s against 61.8 s; g1 with a
// cold translator: 52.9 s of late pairs after 165 s). The prefetch translates the late pairs right after
// the conversion, on the same thread count and priority as the late build:
// - it waits until the start's particle preparation published the late build's numbering
//   ([`start_pairs`]: base index, start pairs built now), because each pair's profile name
//   `map-particles/pair<index>` is part of its preparation;
// - it numbers the pairs with the late build's own function (`particle_gpu::late_unique`);
// - the late build takes a result only for the same base, the same pair list and the same index
//   ([`take_prefetch`]); anything else is translated there as before. A prefetch still running
//   when the late build starts is joined when it numbered alike (no pair translated twice), else told
//   to stop and its matching results are used.
// - Same bytes out: the very same `translate_pair` call with the same arguments; the late build's
//   checks run unchanged on the result. Off: `D2R_PREFETCH=0`.

use super::particle_gpu::{Known, TranslatedPair};
use std::sync::atomic::AtomicBool;

pub const PREFETCH_ENV: &str = "D2R_PREFETCH";
pub fn prefetch_on() -> bool {
    std::env::var(PREFETCH_ENV).map_or(true, |v| v != "0")
}

type Numbering = (usize, Arc<Known>);
/// The late build's numbering, published by the start's particle preparation (latest wins).
static START_PAIRS: Mutex<Option<Numbering>> = Mutex::new(None);
static START_READY: std::sync::Condvar = std::sync::Condvar::new();

/// The start's particle preparation (`MapParticlesGpu::prepare_at`): the late build's base index
/// and the start pairs it may reuse.
pub(crate) fn start_pairs(base: usize, known: Known) {
    *START_PAIRS.lock().unwrap_or_else(|p| p.into_inner()) = Some((base, Arc::new(known)));
    START_READY.notify_all();
}

struct PrefetchOut {
    done: BTreeMap<usize, TranslatedPair>,
    seconds: f64,
    waited: f64,
}
type Plan = Arc<Mutex<Option<(usize, Vec<(String, String)>)>>>;
struct Prefetch {
    /// (base, pair digests in order) once the prefetch numbered the pairs.
    plan: Plan,
    cancel: Arc<AtomicBool>,
    job: crate::host_jobs::Job<Option<PrefetchOut>>,
}
static PREFETCH: Mutex<Option<Prefetch>> = Mutex::new(None);

/// After the conversion: translate the late pairs of `effects` ahead (one thread waits for the
/// numbering, then [`super::particle_gpu::late_workers`] translation threads).
pub(crate) fn start_prefetch(effects: &BTreeMap<String, Arc<ParticleEffect>>, repo: &Path) {
    if !prefetch_on() || effects.is_empty() {
        return;
    }
    let (effects, repo) = (effects.clone(), repo.to_path_buf());
    let (plan, cancel): (Plan, _) = (Arc::new(Mutex::new(None)), Arc::new(AtomicBool::new(false)));
    let (plan2, cancel2) = (plan.clone(), cancel.clone());
    let stop = move || cancel2.load(Ordering::Relaxed) || crate::host_jobs::closing() || d2r_assets::stop::requested();
    let job = crate::host_jobs::Builder::new().name("prefetch".into()).spawn(move || {
        background_thread();
        let t = std::time::Instant::now();
        let (base, known) = {
            let mut g = START_PAIRS.lock().unwrap_or_else(|p| p.into_inner());
            loop {
                if stop() {
                    return None;
                }
                if let Some(n) = g.as_ref() {
                    break n.clone();
                }
                g = START_READY.wait_timeout(g, std::time::Duration::from_millis(100)).unwrap_or_else(|p| p.into_inner()).0;
            }
        };
        let waited = t.elapsed().as_secs_f64();
        let Ok((unique, of_record)) = super::particle_gpu::late_unique(&effects, base, &known) else { return None };
        *plan2.lock().unwrap_or_else(|p| p.into_inner()) = Some((base, unique.iter().map(|r| (r.vs.2.clone(), r.ps.2.clone())).collect()));
        // First use first (the hero's class, the shared effects, the rest), so the pairs a
        // late build takes from a prefetch it stops are those its stream needs first.
        let order: Vec<usize> = if super::particle_gpu::lazy_pairs_on() { super::particle_gpu::late_first_use(&repo, &effects, &of_record, base, unique.len()) } else { (0..unique.len()).collect() };
        let workers = super::particle_gpu::late_workers();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let done = Mutex::new(BTreeMap::new());
        let cache = super::pair_cache::current();
        let cache = cache.as_deref();
        std::thread::scope(|s| {
            for _ in 0..workers.min(unique.len()) {
                s.spawn(|| {
                    background_thread();
                    while !stop() {
                        let Some(&i) = order.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                        let Some(rec) = unique.get(i) else { break };
                        let t = super::particle_gpu::translate_pair(&repo, rec, base + i, cache);
                        done.lock().unwrap_or_else(|p| p.into_inner()).insert(i, t);
                    }
                });
            }
        });
        super::pair_cache::flush_after_catalogue();
        let done = done.into_inner().unwrap_or_else(|p| p.into_inner());
        let seconds = t.elapsed().as_secs_f64() - waited;
        println!("906 prefetch: {} of {} late pairs translated or loaded ahead in {seconds:.1} s on {workers} workers (waited {waited:.1} s for the start's pairs)", done.len(), unique.len());
        Some(PrefetchOut { done, seconds, waited })
    });
    match job {
        Ok(job) => *PREFETCH.lock().unwrap_or_else(|p| p.into_inner()) = Some(Prefetch { plan, cancel, job }),
        Err(e) => println!("906 prefetch: thread not started ({e}); the late build translates its pairs"),
    }
}

/// The late build (`particle_gpu::late_pairs`, pairs `base + i` with digests `shas[i]`): the prefetched
/// translations of exactly these pairs (pair i -> its translation; empty without a prefetch).
pub(super) fn take_prefetch(base: usize, shas: &[(String, String)]) -> BTreeMap<usize, TranslatedPair> {
    take_prefetch_inner(base, shas, true)
}
/// [`take_prefetch`] that does not wait for the prefetch's remaining pairs: the prefetch
/// stops after the pairs it is working on and those translated so far are taken (the caller translates the rest).
pub(super) fn take_prefetch_now(base: usize, shas: &[(String, String)]) -> BTreeMap<usize, TranslatedPair> {
    take_prefetch_inner(base, shas, false)
}
fn take_prefetch_inner(base: usize, shas: &[(String, String)], finish: bool) -> BTreeMap<usize, TranslatedPair> {
    let Some(p) = PREFETCH.lock().unwrap_or_else(|p| p.into_inner()).take() else { return BTreeMap::new() };
    // With a published numbering the prefetch numbers its pairs within milliseconds: wait for its plan
    // (or its end) instead of stopping it; without one it would wait forever, so it is stopped.
    if START_PAIRS.lock().unwrap_or_else(|p| p.into_inner()).is_some() {
        while p.plan.lock().unwrap_or_else(|p| p.into_inner()).is_none() && !p.job.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    let alike =p.plan.lock().unwrap_or_else(|p| p.into_inner()).as_ref().is_some_and(|(b, s)| *b == base && s.as_slice() == shas);
    if !alike || !finish {
        p.cancel.store(true, Ordering::Relaxed); // numbered otherwise (or not yet), or lazy: stop taking new pairs
    }
    let t = std::time::Instant::now();
    let Ok(Some(out)) = p.job.join() else {
        println!("906 prefetch: no prefetched pairs (stopped before numbering, or the thread failed)");
        return BTreeMap::new();
    };
    let joined = t.elapsed().as_secs_f64();
    let plan = p.plan.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let n = out.done.len();
    let taken: BTreeMap<usize, TranslatedPair> = match plan {
        Some((b, s)) if b == base => out.done.into_iter().filter(|(i, t)| s.get(*i).is_some_and(|d| shas.get(*i) == Some(d)) && t.index() == base + *i).collect(),
        _ => BTreeMap::new(),
    };
    println!(
        "906 prefetch: late build took {} of {n} prefetched pairs ({} pairs; {}; joined after {joined:.1} s; prefetch {:.1} s after {:.1} s waiting)",
        taken.len(),
        shas.len(),
        if !alike { "numbering differs: the rest is translated in the late build" } else if finish { "same numbering" } else { "same numbering; lazy: the prefetch stopped here, the rest is translated beside the stream" },
        out.seconds,
        out.waited
    );
    taken
}

/// Called after every old catalogue/prefetch/GPU publisher has joined and before the next owner opens.
pub fn retire_delivery() {
    HANDOFF.lock().unwrap_or_else(|e| e.into_inner()).take();
    PREFETCH.lock().unwrap_or_else(|e| e.into_inner()).take();
    START_PAIRS.lock().unwrap_or_else(|e| e.into_inner()).take();
    WARM.store(false, Ordering::Relaxed);
    OWN_READY.store(false, Ordering::Relaxed);
    PERCENT.store(IDLE, Ordering::Relaxed);
    FAILED.lock().unwrap_or_else(|e| e.into_inner()).take();
    super::castspawn::retire_wait();
    super::cast::late_bind::retire();
}
/// Test only: forget the published numbering and stop a running prefetch.
#[cfg(test)]
pub(crate) fn reset_prefetch_for_test() {
    *START_PAIRS.lock().unwrap_or_else(|p| p.into_inner()) = None;
    if let Some(p) = PREFETCH.lock().unwrap_or_else(|p| p.into_inner()).take() {
        p.cancel.store(true, Ordering::Relaxed);
        let _ = p.job.join();
    }
}

#[cfg(test)]
mod preload_tests {
    use super::*;
    use crate::host_kind::{cast_catalogue, world_active};

    #[cfg(feature = "map-viewer")]
    mod refusal_cache;

    #[test]
    fn native_preload_is_local_to_the_worker_and_restores_the_stage() {
        let native = PreloadCatalogue { native: true };
        let classic = PreloadCatalogue { native: false };
        let before = (world_active(), cast_catalogue());
        assert_eq!(classic.run(cast_catalogue), before.1);
        native.run(|| {
            assert!(cast_catalogue());
            assert_eq!(world_active(), before.0);
            assert!(native.run(cast_catalogue));
            assert!(cast_catalogue());
            std::thread::spawn(move || {
                assert_eq!(cast_catalogue(), before.1);
                assert!(native.run(cast_catalogue));
                assert_eq!(cast_catalogue(), before.1);
            }).join().unwrap();
        });
        assert_eq!((world_active(), cast_catalogue()), before);
        #[cfg(panic = "unwind")]
        assert!(std::panic::catch_unwind(|| native.run(|| panic!("cancelled preload"))).is_err());
        assert_eq!(classic.run(cast_catalogue), before.1);
    }

    #[cfg(feature = "map-viewer")]
    #[test]
    fn native_preload_probe_and_worker_share_the_connected_key() {
        use d2r_assets::prepared::Preparer;
        let key = || String::from_utf8(CastSorc(super::super::cast::admitted()).params()).unwrap();
        let ordinary = key();
        let native = PreloadCatalogue { native: true };
        let probe = native.run(key);
        let worker = std::thread::spawn(move || native.run(key)).join().unwrap();
        assert_eq!(worker, probe);
        assert!(probe.contains("revealed-miasma") && probe.contains("revealed-sigils-v1"));
        if crate::classfx::on() {
            assert!(probe.contains("psychic-ward-state206") && probe.contains("hex-confirmed-states"));
        }
        assert_eq!(PreloadCatalogue { native: false }.run(key), ordinary);
        if !cast_catalogue() {
            assert_ne!(ordinary, probe);
        }
    }

    // Run alone in a fresh process. Both startup registrations live for the process,
    // while the callbacks below keep live playback disabled throughout this check.
    #[cfg(feature = "map-viewer")]
    #[test]
    #[ignore = "isolated CPU process with D2R_ROOT, D2R_GAME_FILES and default skill switches"]
    fn installed_registered_warlock_catalogue_before_handshake() {
        use super::super::cast::{MissilePlan, admitted, unit_overlay_plans_test};
        use super::super::castspawn::{has_kept, kept};
        use super::super::castapi::{self, monfx::{clip_plans, warlock_demon}};
        use crate::map_monster_missile::plan_key;
        use d2r_assets::prepared::Preparer;

        let game = d2r_assets::gamefiles::require();
        let repo = std::path::PathBuf::from(std::env::var_os("D2R_ROOT").expect("D2R_ROOT"));
        let key = || String::from_utf8(CastSorc(admitted()).params()).unwrap();
        let unregistered = PreloadCatalogue { native: true }.run(key);
        assert!(warlock_demon::register_native(|| false));
        castapi::register_warlock_flights(|| false);
        let target = PreloadCatalogue { native: warlock_demon::registered() };
        assert!(target.native);
        let probe = target.run(key);
        for tag in ["warlock-demon-arrivals-ground-v1", "revealed-warlock-fire-v1"] {
            assert!(!unregistered.contains(tag) && probe.contains(tag), "{tag}");
        }
        for tag in ["psychic-ward-overlay-v2", "cast-i4-bool-v1", "revealed-miasma705-v2", "revealed-sigils-v1"] {
            assert!(probe.contains(tag), "missing revision {tag}");
        }
        assert_eq!(std::thread::spawn(move || target.run(key)).join().unwrap(), probe);

        let admitted = admitted();
        assert!(!has_kept(&admitted));
        preload(&repo);
        assert!(wait_preload(), "cold preload did not start");
        let (cold, pending) = kept(&admitted).expect("cold preload did not publish");
        preload(&repo);
        assert!(!wait_preload(), "warm preload rebuilt the catalogue");
        let (warm, reused) = kept(&admitted).expect("missing retained catalogue");
        assert_eq!(cold.len(), warm.len());
        for (path, effect) in &cold {
            assert!(std::sync::Arc::ptr_eq(effect, &warm[path]), "replaced {path}");
        }
        let contents = reused.contents_by_key();
        assert_eq!(pending.contents_by_key(), contents);
        let (plans, programs) = contents;
        // Re-read the installed plans independently of the binder. A plan can
        // survive a failed optional caster bind, so inspect its programs too.
        let read = |path: &str| game.read(path).map_err(|e| e.to_string());
        let mut missing = Vec::new();
        let mut check = |key: u32, plan: &MissilePlan| {
            if plans.get(&key) != Some(&true) {
                missing.push(format!("plan {key} ({})", plan.skill_name));
            }
            let main = plan.all().into_iter().map(|p| &p.program).filter(|p| !p.is_empty());
            let caster = plan.caster.iter().map(|c| &c.program);
            let mut paths = main.chain(caster).peekable();
            assert!(paths.peek().is_some(), "no source program for {key}");
            for path in paths {
                if !programs.contains(path) || !warm.get(path).is_some_and(|e| !e.records.is_empty()) {
                    missing.push(format!("{key} {path}"));
                }
            }
        };
        target.run(|| {
            let classes: BTreeMap<_, _> = crate::classfx::class_plans(&read, false).into_iter().collect();
            // The four passives and the Mirrored Blades attachment have no cast plan.
            for id in [
                373, 375, 376, 377, 379, 380, 381, 382, 384, 385, 386, 387, 388, 389, 390, 391,
                393, 394, 395, 396, 398, 399, 400, 401, 402,
            ] {
                check(id, classes[&id].as_ref().unwrap());
            }
            let revealed: BTreeMap<_, _> = castapi::revealed_missiles::plans(&read).collect();
            for id in [686, 687, 688, 699, 700, 701, 702, 703, 704, 705, 709, 716] {
                let key = plan_key(id);
                check(key, revealed[&key].as_ref().unwrap());
            }
            let clips = clip_plans(&read, false);
            for name in ["wargoatman", "warbighead", "warputriddefiler"] {
                let (key, plan) = clips.iter().find(|(_, p)| p.as_ref().is_ok_and(|p| p.skill_name == name))
                    .unwrap_or_else(|| panic!("missing arrival for {name}"));
                check(*key, plan.as_ref().unwrap());
            }
            let ground = warlock_demon::ground_asset().unwrap();
            let (key, plan) = unit_overlay_plans_test(&read).into_iter()
                .find(|(_, p)| p.as_ref().is_ok_and(|p| p.entity == ground.definition))
                .expect("linked summon ground");
            check(key, &plan.unwrap());
        });
        assert!(missing.is_empty(), "unbound native effects {missing:#?}");
        assert!(!castapi::warlock_flights_enabled());
        assert!(warlock_demon::confirmed_ground(214, "wargoatman").is_none());
    }

    #[cfg(feature = "map-viewer")]
    #[test]
    #[ignore = "CPU catalogue bind with D2R_ROOT, D2R_GAME_FILES and default skill switches"]
    fn installed_native_preload_binds_connected_plans_before_negotiation() {
        use crate::map_monster_missile::plan_key;
        use crate::map_particles::cast::warlock_hex::Hex;
        d2r_assets::gamefiles::require();
        let repo = std::path::PathBuf::from(std::env::var_os("D2R_ROOT").expect("D2R_ROOT"));
        let target = PreloadCatalogue { native: true };
        let mut cat = Catalogue { effects: BTreeMap::new() };
        let pending = target.build(&mut cat, &repo).expect("world catalogue");
        let (plans, _) = pending.contents_by_key();
        for id in [69, 104, 105, 705, 686, 687, 688, 699, 700, 701, 702, 703, 704] {
            assert_eq!(plans.get(&plan_key(id)), Some(&true), "revealed missile {id}");
        }
        for id in [382, 384, 385, 386, 387, 389] {
            assert_eq!(plans.get(&id), Some(&true), "class skill {id}");
        }
        for state in [198, 200, 202] {
            assert!(crate::classfx::confirmed_hex(Hex::from_state(state).unwrap()).is_ok());
        }
    }
}

#[cfg(test)]
mod first_tests {
    use super::*;
    use std::collections::BTreeSet;

    /// first (host check, CPU only; clientsorc 6b1533a88): the phased bind delivers exactly the own class's
    /// plans first and ends with the same plans, castable skills and bound programs as one pass; the two catalogues
    /// split the one-pass programs.
    #[test]
    #[ignore = "host check: needs game files and the prepared cast entry (D2R_ROOT, D2R_PREPARED_DIR); CPU only"]
    fn the_phased_bind_equals_one_pass() {
        let repo = std::env::var("D2R_ROOT").map(std::path::PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        let code = super::super::particle_gpu::classpre::hero_code(&repo, 1).expect("playerclass.txt");
        assert_eq!(code, "sor", "playerclass.txt Code row 1");
        let own = super::super::cast::own_class(&repo, &code);
        assert!(!own.is_empty(), "the Sorceress has admitted skills");
        let t = std::time::Instant::now();
        let mut one = Catalogue { effects: BTreeMap::new() };
        let whole = Pending::build(&mut one, &repo).expect("one pass").ordered_contents();
        let one_s = t.elapsed().as_secs_f64();
        let t = std::time::Instant::now();
        let mut rest = Catalogue { effects: BTreeMap::new() };
        let mut parts = Vec::new();
        let phased = Pending::build_first(&mut rest, &repo, &own, &mut |c, p| parts.push((c.effects.keys().cloned().collect::<BTreeSet<_>>(), p.ordered_contents(), t.elapsed().as_secs_f64())))
            .expect("phased")
            .ordered_contents();
        let phased_s = t.elapsed().as_secs_f64();
        assert_eq!(parts.len(), 1, "one early delivery");
        let (first_programs, (first_plans, _), first_s) = parts.pop().unwrap();
        assert!(first_plans.iter().all(|(k, _)| own.contains(k)), "only own plans first");
        assert_eq!(first_plans, whole.0.iter().filter(|(k, _)| own.contains(k)).cloned().collect::<Vec<_>>(), "every own plan, same verdict");
        assert_eq!(phased, whole, "same plans, verdicts and bound programs");
        let rest_programs: BTreeSet<String> = rest.effects.keys().cloned().collect();
        assert!(first_programs.is_disjoint(&rest_programs));
        assert_eq!(first_programs.union(&rest_programs).cloned().collect::<BTreeSet<_>>(), one.effects.keys().cloned().collect::<BTreeSet<_>>());
        eprintln!(
            "first: one pass {one_s:.1} s; phased: {} own plans ({} castable, {} programs) after {first_s:.1} s, all {} plans after {phased_s:.1} s",
            first_plans.len(),
            first_plans.iter().filter(|(_, ok)| *ok).count(),
            first_programs.len(),
            phased.0.len()
        );
    }
}

#[cfg(all(test, feature = "shader-client"))]
mod request_priority_tests {
    /// P17: a background work thread also marks its translator requests as background work (pretrans's
    /// `rpc::set_background_requests`); threads it does not mark keep normal requests.
    #[test]
    fn background_thread_marks_its_translator_requests() {
        let expect = super::priority() != super::Priority::Normal;
        let marked = std::thread::spawn(|| {
            super::background_thread();
            d2r_shader_client::rpc::background_requests()
        })
        .join()
        .unwrap();
        assert_eq!(marked, expect);
        assert!(!std::thread::spawn(d2r_shader_client::rpc::background_requests).join().unwrap());
    }
}
