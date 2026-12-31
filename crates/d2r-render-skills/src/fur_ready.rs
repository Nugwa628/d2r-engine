//! hitch: monster fur prepared off the frame thread (AUTHORED host scheduling; no source value changes).
//!
//! Measured (zip -44 exe and the instrumented m1c hold, 4K): the first unit of a furred kind spent
//! 0.5-3.2 s on the frame thread in `ActorHairPrograms::prepare` (once per kind) and
//! `HairGpu::bind` (once per UNIT: stage modules, pipelines, samplers and the reflectance mip
//! compute, ~90 % of it). This module prepares, per furred kind, the programs (one preparation shared
//! by every kind with the same installed hair containers) and the kind's [`HairShared`] on one
//! worker thread, started at the first monster stage (the first priming frame, behind the loading
//! screen). The frame thread then only creates the unit's buffers and bind groups
//! ([`HairGpu::bind_shared`]).
//!
//! A unit of a kind whose preparation is still running is HELD (neither body nor fur drawn) until it is
//! ready, so the unit never draws without its fur; the delay is printed when the kind becomes ready
//! (`906 hitch fur <kind> ready ...`). A failed preparation falls back to the former inline path.
//! Off: `D2R_FUR_PREPARE=0` (the former inline preparation on the frame thread).
use crate::map_actor::ActorSet;
use crate::map_hair::{ActorHairPrograms, HairShared};
use crate::precise_stage::PreciseOwner;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

/// The background preparation runs unless `D2R_FUR_PREPARE=0`.
pub fn on() -> bool {
    std::env::var("D2R_FUR_PREPARE").map_or(true, |v| v != "0")
}

/// One kind's prepared fur.
pub struct FurReady {
    pub programs: Arc<ActorHairPrograms>,
    pub shared: Arc<HairShared>,
}

enum State {
    Pending,
    Ready(Arc<FurReady>),
    Failed,
}

/// Per kind: state, preparation time, and the held units (first held instant, held frames).
struct Kind {
    state: State,
    queued_at: Instant,
    ready_at: Option<Instant>,
    prepare_ms: f64,
    held: HashMap<u64, (Instant, u64)>,
    reported: bool,
}

static WORKERS: Mutex<Vec<std::thread::JoinHandle<()>>> = Mutex::new(Vec::new());
static KINDS: Mutex<Option<HashMap<String, Kind>>> = Mutex::new(None);
static STARTED: OnceLock<()> = OnceLock::new();
/// The world generation [`release`] ends; a start and its worker write only
/// into their own generation, and a closed world's generation starts again on the next world's device.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static STARTED_IN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

/// Forgets every prepared kind of the closed world.
/// The preparation ran once per process, so a reopened world bound the first world device's `HairShared`; a
/// reopened world's device also compares equal to the closed one (wgpu compares a device by its id in its own
/// instance). The next world's [`start_once`] prepares again on its device; a closed world's worker still running
/// writes into no kind. Returns the number of kinds forgotten.
pub fn release() -> usize {
    let (count, joined) = release_checked();
    if let Err(e) = joined { eprintln!("{e}"); }
    count
}

pub fn release_checked() -> (usize, Result<(), String>) {
    // All callers scheduling jobs have left before scene retirement. The workers never lock WORKERS.
    let mut workers = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
    let joined = crate::fur_shared::join_hair_workers(&mut workers);
    use std::sync::atomic::Ordering::SeqCst;
    GENERATION.fetch_add(1, SeqCst);
    *PROGRAMS.lock().unwrap_or_else(|e| e.into_inner()) = (u64::MAX, Vec::new());
    let count = with(|m| {
        let n = m.len();
        m.clear();
        n
    });
    (count, joined)
}

fn with<R>(f: impl FnOnce(&mut HashMap<String, Kind>) -> R) -> R {
    let mut g = KINDS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(HashMap::new))
}

/// An owned handle of the same device owner (the worker thread's copy; wgpu handles are shared clones).
pub(crate) fn owned(owner: &PreciseOwner) -> PreciseOwner {
    match owner {
        #[cfg(any(windows, all(unix, not(target_vendor = "apple"))))]
        PreciseOwner::Vulkan(o) => PreciseOwner::Vulkan(crate::precise_stage::VulkanPreciseOwner {
            device: o.device.clone(),
            queue: o.queue.clone(),
            info: o.info.clone(),
            enabled_extensions: o.enabled_extensions.clone(),
            float_controls2: o.float_controls2,
            mode: o.mode,
            caches: o.caches.clone(),
        }),
        #[cfg(all(feature = "iridia-adapter", windows))]
        PreciseOwner::Dx12(o) => PreciseOwner::Dx12(o.clone()),
        #[cfg(target_vendor = "apple")]
        PreciseOwner::Metal(o) => PreciseOwner::Metal(o.clone()),
    }
}

/// Key of one programs preparation: the installed hair containers' bytes (same bytes = same programs).
fn programs_key(set: &ActorSet) -> Option<String> {
    let s = set.shaders.as_ref()?;
    Some(s.files.iter().map(|(p, b, _)| format!("{p}:{}", d2r_shader_iridia::sha256(b))).collect::<Vec<_>>().join(";"))
}

// At most one batch is admitted per generation. A failed worker releases only pending kinds.
struct PendingKinds(Option<u64>);
impl PendingKinds {
    fn complete(mut self) { self.0 = None; }
}
impl Drop for PendingKinds {
    fn drop(&mut self) {
        if let Some(generation) = self.0 {
            with(|kinds| {
                if GENERATION.load(std::sync::atomic::Ordering::SeqCst) == generation {
                    for kind in kinds.values_mut() {
                        if matches!(kind.state, State::Pending) { kind.state = State::Failed; }
                    }
                }
            });
        }
    }
}

/// Starts the worker once per process for `kinds` (monstats, actor set); kinds without hair meshes are
/// skipped. Later calls do nothing. Off switch: [`on`].
pub fn start_once(owner: &PreciseOwner, root: &Path, kinds: impl FnOnce() -> Vec<(String, Arc<ActorSet>)>) {
    use std::sync::atomic::Ordering::SeqCst;
    // Once per world generation (was: once per process, `STARTED`).
    let mut workers = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
    let generation = GENERATION.load(SeqCst);
    if !on() || STARTED_IN.swap(generation, SeqCst) == generation {
        return;
    }
    let _ = STARTED.set(());
    let jobs: Vec<(String, Arc<ActorSet>)> = kinds().into_iter().filter(|(_, s)| !s.hair.is_empty() && s.shaders.is_some()).collect();
    if jobs.is_empty() {
        return;
    }
    let now = Instant::now();
    // Skip kinds already claimed or prepared on a loader thread (`prepare_now`) so we never clobber Ready back to Pending.
    let jobs = with(|m| claim_batch(m, jobs, now));
    if jobs.is_empty() {
        return;
    }
    let owner = owned(owner);
    let root: PathBuf = root.to_path_buf();
    let names: Vec<&str> = jobs.iter().map(|(k, _)| k.as_str()).collect();
    println!("906 hitch fur: {} furred kinds prepared off the frame thread ({}) (D2R_FUR_PREPARE=0 off)", jobs.len(), names.join(", "));
    let batch = PendingKinds(Some(generation));
    let r = std::thread::Builder::new().name("fur prepare".into()).spawn(move || {
        let limits = owner.device().limits();
        let mut programs: HashMap<String, Arc<ActorHairPrograms>> = HashMap::new();
        for (kind, set) in jobs {
            let t0 = Instant::now();
            let r = (|| -> Result<FurReady, String> {
                let key = programs_key(&set).ok_or("unresolved input: installed hair shader containers")?;
                let p = match programs.get(&key).cloned().or_else(|| shared_programs(generation, &key)) {
                    Some(p) => {
                        programs.entry(key).or_insert_with(|| p.clone());
                        p
                    }
                    None => {
                        let _h = d2r_assets::hitch::span(format!("fur prepare {kind} programs"));
                        let shaders = set.shaders.as_ref().ok_or("unresolved input: installed hair shader containers")?;
                        let p = Arc::new(ActorHairPrograms::prepare(shaders, &limits).map_err(|e| format!("{e:?}"))?);
                        share_programs(generation, &key, &p); // loadperf (late kinds)
                        programs.insert(key, p.clone());
                        p
                    }
                };
                let _h = d2r_assets::hitch::span(format!("fur prepare {kind} shared bind"));
                let shared = Arc::new(HairShared::new(&owner, &root, &p, &set.hair, &set.reflectance).map_err(|e| format!("{e:?}"))?);
                Ok(FurReady { programs: p, shared })
            })();
            let ms = t0.elapsed().as_secs_f64() * 1e3;
            with(|m| {
                if GENERATION.load(std::sync::atomic::Ordering::SeqCst) != generation {
                    return; // The world this preparation was made for closed
                }
                if let Some(k) = m.get_mut(&kind) {
                    k.prepare_ms = ms;
                    k.ready_at = Some(Instant::now());
                    k.state = match r {
                        Ok(f) => State::Ready(Arc::new(f)),
                        Err(e) => {
                            println!("906 hitch fur {kind}: background preparation FAILED in {ms:.0} ms ({e}); the inline preparation on the frame thread is used");
                            State::Failed
                        }
                    };
                }
            });
        }
        batch.complete();
    });
    match r {
        Ok(job) => workers.push(job),
        Err(e) => {
            println!("906 hitch fur: worker not started ({e}); the inline preparation on the frame thread is used");
        }
    }
}

/// This generation's programs by [`programs_key`], shared between the first stage's
/// worker and the kinds prepared later on their loader threads ([`prepare_now`]).
static PROGRAMS: Mutex<(u64, Vec<(String, Arc<ActorHairPrograms>)>)> = Mutex::new((u64::MAX, Vec::new()));

fn shared_programs(generation: u64, key: &str) -> Option<Arc<ActorHairPrograms>> {
    let g = PROGRAMS.lock().unwrap_or_else(|e| e.into_inner());
    if g.0 != generation {
        return None;
    }
    g.1.iter().find(|(k, _)| k == key).map(|(_, p)| p.clone())
}

fn share_programs(generation: u64, key: &str, programs: &Arc<ActorHairPrograms>) {
    if GENERATION.load(std::sync::atomic::Ordering::SeqCst) != generation {
        return; // the world these programs were prepared for closed
    }
    let mut g = PROGRAMS.lock().unwrap_or_else(|e| e.into_inner());
    if g.0 != generation {
        *g = (generation, Vec::new());
    }
    if !g.1.iter().any(|(k, _)| k == key) {
        g.1.push((key.to_owned(), programs.clone()));
    }
}

/// The world generation a [`prepare_now`] caller prepares for.
pub fn generation() -> u64 {
    GENERATION.load(std::sync::atomic::Ordering::SeqCst)
}

/// Pure (CPU-tested): admits a late kind as pending. false: the kind is queued, ready or failed already.
fn claim_late(m: &mut HashMap<String, Kind>, kind: &str, now: Instant) -> bool {
    if m.contains_key(kind) {
        return false;
    }
    m.insert(kind.to_owned(), Kind { state: State::Pending, queued_at: now, ready_at: None, prepare_ms: 0.0, held: HashMap::new(), reported: false });
    true
}

/// Pure (CPU-tested): claims only the unclaimed kinds of a batch for `start_once`, preserving any
/// kind already pending, ready or failed from an earlier `prepare_now` and deduplicating the batch.
fn claim_batch<T>(m: &mut HashMap<String, Kind>, jobs: Vec<(String, T)>, now: Instant) -> Vec<(String, T)> {
    jobs.into_iter().filter(|(k, _)| claim_late(m, k, now)).collect()
}

/// Prepares one furred kind on the calling worker thread. [`start_once`] prepares the
/// kinds of the first monster stage only; a kind loaded on demand after it had no entry here, so its first unit
/// prepared the programs on the frame thread and every unit made its own shared part there (the former inline
/// path; measured 120 to 160 ms for a kind's first unit and 67 to 87 ms for each further unit). The caller is the
/// kind's loader (`map_cows/on_demand.rs`), before the frame adopts the kind, so no unit of it is held.
/// Returns the preparation time in ms; None: nothing was prepared here (off, no hair meshes or containers, another
/// world generation, or the kind is known already). A failure leaves the inline path, as for [`start_once`].
pub fn prepare_now(owner: &PreciseOwner, root: &Path, kind: &str, set: &ActorSet, generation: u64) -> Option<f64> {
    use std::sync::atomic::Ordering::SeqCst;
    if !on() || set.hair.is_empty() || set.shaders.is_none() || GENERATION.load(SeqCst) != generation {
        return None;
    }
    let t0 = Instant::now();
    if !with(|m| claim_late(m, kind, t0)) {
        return None;
    }
    let r = (|| -> Result<FurReady, String> {
        let key = programs_key(set).ok_or("unresolved input: installed hair shader containers")?;
        let p = match shared_programs(generation, &key) {
            Some(p) => p,
            None => {
                let _h = d2r_assets::hitch::span(format!("fur prepare {kind} programs"));
                let shaders = set.shaders.as_ref().ok_or("unresolved input: installed hair shader containers")?;
                let p = Arc::new(ActorHairPrograms::prepare(shaders, &owner.device().limits()).map_err(|e| format!("{e:?}"))?);
                share_programs(generation, &key, &p);
                p
            }
        };
        let _h = d2r_assets::hitch::span(format!("fur prepare {kind} shared bind"));
        let shared = Arc::new(HairShared::new(owner, root, &p, &set.hair, &set.reflectance).map_err(|e| format!("{e:?}"))?);
        Ok(FurReady { programs: p, shared })
    })();
    let ms = t0.elapsed().as_secs_f64() * 1e3;
    with(|m| {
        if GENERATION.load(SeqCst) != generation {
            return; // the world this preparation was made for closed
        }
        if let Some(k) = m.get_mut(kind) {
            k.prepare_ms = ms;
            k.ready_at = Some(Instant::now());
            k.state = match r {
                Ok(f) => State::Ready(Arc::new(f)),
                Err(e) => {
                    println!("906 hitch fur {kind}: preparation on the kind's loader thread FAILED in {ms:.0} ms ({e}); the inline preparation on the frame thread is used");
                    State::Failed
                }
            };
        }
    });
    Some(ms)
}

/// Whether unit `unit` of `kind` is held this frame (its kind's preparation is still running). Counts
/// the held frame. A kind that is not prepared here (not started, failed, ready) is never held.
pub fn held(kind: &str, unit: u64) -> bool {
    with(|m| {
        let Some(k) = m.get_mut(kind) else { return false };
        if !matches!(k.state, State::Pending) {
            return false;
        }
        k.held.entry(unit).or_insert((Instant::now(), 0)).1 += 1;
        true
    })
}

/// Whether the kind's fur is still being prepared.
pub fn pending(kind: &str) -> bool {
    with(|m| m.get(kind).is_some_and(|k| matches!(k.state, State::Pending)))
}

/// Takes the prepared fur of a kind the renderer gives back; a later load prepares it again.
pub fn retire(kind: &str) -> Option<Arc<FurReady>> {
    match with(|m| m.remove(kind))?.state {
        State::Ready(f) => Some(f),
        State::Pending | State::Failed => None,
    }
}

/// The kind's prepared fur, once ready. Prints the kind's line the first time: preparation time and
/// the held units with their delay (time from the first held frame to ready).
pub fn ready(kind: &str) -> Option<Arc<FurReady>> {
    with(|m| {
        let k = m.get_mut(kind)?;
        let State::Ready(f) = &k.state else { return None };
        let f = f.clone();
        if !k.reported {
            k.reported = true;
            let at = k.ready_at.unwrap_or_else(Instant::now);
            println!("{}", ready_line(kind, k.prepare_ms, at.duration_since(k.queued_at).as_secs_f64() * 1e3, f.shared.create_ms, &held_delays(&k.held, at)));
        }
        Some(f)
    })
}

fn held_delays(held: &HashMap<u64, (Instant, u64)>, at: Instant) -> Vec<(u64, f64, u64)> {
    let mut v: Vec<(u64, f64, u64)> = held.iter().map(|(u, (t, n))| (*u, at.saturating_duration_since(*t).as_secs_f64() * 1e3, *n)).collect();
    v.sort_by_key(|x| x.0);
    v
}

/// The ready line (pure; CPU-tested). `held`: (unit, delay ms, held frames).
pub fn ready_line(kind: &str, prepare_ms: f64, since_start_ms: f64, shared_ms: f64, held: &[(u64, f64, u64)]) -> String {
    let mut s = format!("906 hitch fur {kind} ready off the frame thread: prepared in {prepare_ms:.0} ms (shared bind {shared_ms:.0} ms), {since_start_ms:.0} ms after the worker started; ");
    if held.is_empty() {
        s += "no unit was held (ready before its first unit)";
    } else {
        let worst = held.iter().map(|h| h.1).fold(0.0, f64::max);
        let frames: u64 = held.iter().map(|h| h.2).sum();
        s += &format!(
            "VISIBLE DIFFERENCE: {} units drawn later than their spawn by up to {worst:.0} ms ({frames} held unit-frames: {})",
            held.len(),
            held.iter().map(|(u, d, n)| format!("unit {u} {d:.0} ms/{n} frames")).collect::<Vec<_>>().join(", ")
        );
    }
    s
}

/// Kinds still pending / ready / failed (play report).
pub fn summary() -> String {
    with(|m| {
        if m.is_empty() {
            return "fur prepare: not started".into();
        }
        let mut v: Vec<String> = m
            .iter()
            .map(|(k, s)| {
                let state = match s.state {
                    State::Pending => "pending".to_string(),
                    State::Ready(_) => format!("ready {:.0} ms", s.prepare_ms),
                    State::Failed => "failed (inline)".to_string(),
                };
                format!("{k} {state}, held units {}", s.held.len())
            })
            .collect();
        v.sort();
        format!("fur prepare: {}", v.join("; "))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_line_names_the_held_units() {
        let l = ready_line("fallen1", 1800.0, 2500.0, 1100.0, &[(4, 350.0, 21), (3, 400.0, 24)]);
        assert!(l.starts_with("906 hitch fur fallen1 ready off the frame thread: prepared in 1800 ms (shared bind 1100 ms), 2500 ms after the worker started; "), "{l}");
        assert!(l.contains("VISIBLE DIFFERENCE: 2 units drawn later than their spawn by up to 400 ms (45 held unit-frames: unit 4 350 ms/21 frames, unit 3 400 ms/24 frames)"), "{l}");
        let l = ready_line("quillrat1", 10.0, 20.0, 5.0, &[]);
        assert!(l.ends_with("no unit was held (ready before its first unit)"), "{l}");
    }

    /// A late kind is admitted once; a kind the first stage queued, or one that is
    /// ready or failed, is left alone.
    #[test]
    fn a_late_kind_is_claimed_once() {
        let mut m = HashMap::new();
        let now = Instant::now();
        assert!(claim_late(&mut m, "warriv1", now));
        assert!(matches!(m["warriv1"].state, State::Pending));
        assert!(!claim_late(&mut m, "warriv1", now), "pending");
        m.get_mut("warriv1").unwrap().state = State::Failed;
        assert!(!claim_late(&mut m, "warriv1", now), "failed: the inline path, not a second preparation");
        assert!(claim_late(&mut m, "rogue1", now));
        assert_eq!(m.len(), 2);
    }

    /// Programs are shared inside one world generation only.
    #[test]
    fn programs_of_another_generation_are_not_shared() {
        assert!(shared_programs(u64::MAX - 7, "no-such-key").is_none());
        let source = include_str!("fur_ready.rs");
        let release = &source[source.find("pub fn release_checked").expect("release")..];
        let release = &release[..release.find("\n}").expect("end")];
        assert!(release.contains("*PROGRAMS.lock()"), "a world close forgets the shared programs");
    }

    /// A kind that was never queued is not held and has no prepared fur (the inline path runs).
    #[test]
    fn unqueued_kind_is_not_held() {
        assert!(!held("no-such-kind", 1));
        assert!(ready("no-such-kind").is_none());
    }

    /// `start_once` claims only unclaimed kinds and never clobbers a kind already pending or failed,
    /// nor duplicates a kind appearing twice in one batch.
    #[test]
    fn start_once_batch_skips_already_claimed_kinds() {
        let mut m = HashMap::new();
        let now = Instant::now();
        assert!(claim_late(&mut m, "zombie1", now));
        assert!(claim_late(&mut m, "fallen1", now));
        m.get_mut("fallen1").unwrap().state = State::Failed;
        let kept = claim_batch(
            &mut m,
            vec![("zombie1".into(), 1), ("fallen1".into(), 2), ("brute1".into(), 3), ("brute1".into(), 4)],
            now,
        );
        assert_eq!(kept, vec![("brute1".into(), 3)]);
        assert!(matches!(m["zombie1"].state, State::Pending));
        assert!(matches!(m["fallen1"].state, State::Failed));
        assert!(matches!(m["brute1"].state, State::Pending));
        let source = include_str!("fur_ready.rs");
        let start = &source[source.find("pub fn start_once").expect("start_once")..source.find("static PROGRAMS:").expect("programs")];
        assert!(start.contains("claim_batch("), "start_once filters already-claimed kinds");
        assert!(start.contains("shared_programs(generation, &key)"), "start_once reuses shared programs prepared earlier");
    }
}

#[cfg(test)]
mod device_tests {
    use super::*;

    /// A world close forgets every prepared kind and starts a new generation, and the
    /// world close runs the device caches' releases (fur here, the heroes' hair looks, the memory report device).
    #[test]
    fn device_world_close_forgets_prepared_fur() {
        use std::sync::atomic::Ordering::SeqCst;
        with(|m| {
            m.insert("t1300".into(), Kind { state: State::Failed, queued_at: Instant::now(), ready_at: None, prepare_ms: 0.0, held: HashMap::new(), reported: false });
        });
        let g = GENERATION.load(SeqCst);
        assert!(release() >= 1);
        assert!(GENERATION.load(SeqCst) > g);
        assert!(with(|m| m.is_empty()));
        let close = include_str!("../../d2r-render/src/world_host/client.rs");
        let at = close.find("fn release_device_caches").expect("the close's cache release");
        let body = &close[at..at + close[at..].find("\n}").expect("end")];
        for f in ["crate::fur_shared::release_checked()", "crate::fur_ready::release_checked()", "crate::gpumem::forget()", "crate::map_hair::release_mips()"] {
            assert!(body.contains(f), "{f}");
        }
    }
}
