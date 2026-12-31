//! clientload pipes (root 2026-11-29: "compiling pipelines in parallel on worker threads during the loading
//! screen, ordered by first use"): the cast stream's new shader pairs (render pipelines) are built by a pool of worker
//! threads in the stream's own effect order (the hero's class first, then the shared effects, then the rest), while
//! the stream thread builds the records. The stream takes each pair when an effect needs it: built by a worker
//! already, waited for when a worker is building it, or built on the stream thread itself when no worker has started
//! it yet (a drawn effect that jumped the queue).
//!
//! Before: the stream thread built every pair itself, one after the other (live run 20d: 78 pairs, pipelines lap
//! 11476 ms of a 12 s stream, under build load).
//!
//! Same pairs and pipelines; only which thread builds them and when changes. Each worker has its own wgpu error scopes
//! (wgpu keeps them per thread), so a pair's validation, memory or internal error fails that pair and its effect
//! alone, as before. A panic in a worker fails its pair. AUTHORED host policy: the thread count.
//! `D2R_CAST_PIPE_THREADS=0`: the stream thread builds every pair as before; another number sets the workers.
use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};

pub const ENV: &str = "D2R_CAST_PIPE_THREADS";
/// AUTHORED default worker count.
pub const DEFAULT_THREADS: usize = 4;

/// The worker count (`0`: none, the stream thread builds every pair).
pub(super) fn pipeline_threads() -> usize {
    std::env::var(ENV).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(DEFAULT_THREADS)
}

type Built = std::result::Result<ShaderPairGpu, String>;

// ---- lazy (loadperf: a cold translation cache at a join) ----
//
// Before: a late build translated every new pair (73 in the installed catalogue) on two threads before its stream
// started, so with a cold translation cache the loading screen waited for all of them (GPU result, connected joins on
// the packaged clients of 2026-12-05: 32.9 s and 33.6 s before the first effect was built), although the gate needs
// the pairs of the hero's class and of the shared effects only, and those can be built as they arrive.
// Now a late pair that is not translated yet is given to this pool as its translation ([`Later`]); a worker runs
// it and then builds the pair, in the stream's first-use order. While the loading screen's gate waits, up to
// [`translate_threads`] workers run; once the gate is open ([`Pool::calm`]) only
// `late_workers` of them take further translations (the in-play load of the late build before).
// Same translation call, profile index and pair as before; a pair whose translation fails now fails its own effects
// (as a failed pipeline does) instead of the whole late build. Off: `D2R_CAST_PAIRS_LAZY=0`.

/// A late pair's translation, run by the pool worker (or the stream thread) that builds the pair.
pub(in super::super) type Later = Box<dyn FnOnce() -> Result<ShaderPair> + Send>;

pub const LAZY_ENV: &str = "D2R_CAST_PAIRS_LAZY";
/// On unless `D2R_CAST_PAIRS_LAZY=0`.
pub fn lazy_on() -> bool {
    std::env::var(LAZY_ENV).map_or(true, |v| v.trim() != "0")
}
pub const TRANSLATE_THREADS_ENV: &str = "D2R_CAST_TRANSLATE_THREADS";
/// AUTHORED host policy: the workers while the loading screen waits for translations: the logical processors less
/// two, between 2 and 8 (`D2R_CAST_TRANSLATE_THREADS` = 1..16 sets it). Each translation is its own translator
/// process.
pub(super) fn translate_threads() -> usize {
    std::env::var(TRANSLATE_THREADS_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| (1..=16).contains(n))
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(2, |n| n.get().saturating_sub(2)).clamp(2, 8))
}

/// What the pool holds for a pair: translated already, or its translation.
enum Work {
    Ready(ShaderPair),
    Later(Later),
}

/// The next pair for a worker: in queue order; `ready_only`: the first translated one.
fn next(q: &mut (VecDeque<usize>, BTreeMap<usize, Work>), ready_only: bool) -> Option<(usize, Work)> {
    if ready_only {
        let at = q.0.iter().position(|i| matches!(q.1.get(i), Some(Work::Ready(_))))?;
        let i = q.0.remove(at)?;
        return q.1.remove(&i).map(|w| (i, w));
    }
    while let Some(i) = q.0.pop_front() {
        if let Some(w) = q.1.remove(&i) {
            return Some((i, w));
        }
    }
    None
}

#[derive(Default)]
struct Stats {
    built: usize,
    failed: usize,
    /// worker time inside the builds, summed over the workers
    busy: f64,
    validate: f64,
    modules: f64,
    pipelines: f64,
    /// the last worker build's end after the pool's start (ms)
    last: f64,
    /// Pairs translated by the workers, the failed ones and the time inside (summed over the workers)
    translated: usize,
    untranslated: usize,
    translate: f64,
}

struct Shared {
    /// pair indices in first-use order, and the pairs not taken yet
    queue: Mutex<(VecDeque<usize>, BTreeMap<usize, Work>)>,
    done: Mutex<BTreeMap<usize, Built>>,
    cv: Condvar,
    stop: AtomicBool,
    stats: Mutex<Stats>,
    /// The loading screen's gate is open (or there is none): worker `n` takes a translation only when
    /// `n < calm.1`, and a worker beyond `calm.2` (the pipeline worker count) ends.
    calm: (AtomicBool, usize, usize),
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The workers of one stream.
pub(super) struct Pool {
    shared: Arc<Shared>,
    workers: Vec<std::thread::JoinHandle<()>>,
    t0: std::time::Instant,
    threads: usize,
    /// every pair index the pool was given, and those the stream has taken
    all: BTreeSet<usize>,
    taken: BTreeSet<usize>,
    /// taken by the stream thread before a worker started them, and taken after a wait (ms waited)
    inline: usize,
    waited: (usize, f64),
    /// Pairs given as their translation
    later: usize,
}

impl Pool {
    /// Starts `threads` workers over `to_build`, `order` first (first use), the remaining pairs after it.
    /// `later`: pairs to translate first (their workers: see [`translate_threads`]); `calm`: no
    /// loading screen waits for them.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start(device: &wgpu::Device, compare: wgpu::CompareFunction, order: Vec<usize>, to_build: BTreeMap<usize, ShaderPair>, later: BTreeMap<usize, Later>, calm: bool, threads: usize, cancel: Arc<AtomicBool>) -> Self {
        let n_later = later.len();
        let pipe_threads = threads;
        let threads = if n_later > 0 && !calm { threads.max(translate_threads()) } else { threads };
        let mut to_build: BTreeMap<usize, Work> = to_build.into_iter().map(|(i, p)| (i, Work::Ready(p))).collect();
        for (i, f) in later {
            to_build.entry(i).or_insert(Work::Later(f));
        }
        let all: BTreeSet<usize> = to_build.keys().copied().collect();
        let mut seen = BTreeSet::new();
        let mut queue: VecDeque<usize> = order.into_iter().filter(|i| all.contains(i) && seen.insert(*i)).collect();
        queue.extend(all.iter().copied().filter(|i| !seen.contains(i)));
        let shared = Arc::new(Shared {
            queue: Mutex::new((queue, to_build)),
            done: Mutex::new(BTreeMap::new()),
            cv: Condvar::new(),
            stop: AtomicBool::new(false),
            stats: Mutex::new(Stats::default()),
            calm: (AtomicBool::new(calm), late_workers(), pipe_threads),
        });
        let t0 = std::time::Instant::now();
        let workers = (0..threads.min(all.len()))
            .filter_map(|n| {
                let (s, d, c) = (shared.clone(), device.clone(), cancel.clone());
                std::thread::Builder::new().name(format!("particles-pipes-{n}")).spawn(move || worker(&s, &d, compare, &c, t0, n)).ok()
            })
            .collect();
        Self { shared, workers, t0, threads, all, taken: BTreeSet::new(), inline: 0, waited: (0, 0.0), later: n_later }
    }

    /// The loading screen's gate is open; the extra translation workers end after their pair.
    pub(super) fn calm(&self) {
        self.shared.calm.0.store(true, Ordering::Release);
    }

    /// Pair `i` for the stream: `None` when the pool was not given it or it was taken before; built on this thread
    /// (into `laps`) when no worker has started it, else the worker's result, waited for if needed.
    pub(super) fn take(&mut self, device: &wgpu::Device, compare: wgpu::CompareFunction, i: usize, laps: &mut GpuTimings) -> Option<Result<ShaderPairGpu>> {
        if !self.all.contains(&i) || !self.taken.insert(i) {
            return None;
        }
        let mine = lock(&self.shared.queue).1.remove(&i);
        if let Some(w) = mine {
            self.inline += 1;
            let p = match w {
                Work::Ready(p) => p,
                Work::Later(f) => match f() {
                    Ok(p) => p,
                    Err(e) => return Some(Err(e)),
                },
            };
            return Some(pair_gpu(device, &p, compare, laps));
        }
        let w0 = std::time::Instant::now();
        let mut done = lock(&self.shared.done);
        let mut waited = false;
        loop {
            if let Some(r) = done.remove(&i) {
                if waited {
                    self.waited.0 += 1;
                }
                self.waited.1 += w0.elapsed().as_secs_f64() * 1e3;
                return Some(r.map_err(bad));
            }
            if self.workers.iter().all(|w| w.is_finished()) && !done.contains_key(&i) {
                return Some(Err(bad("pipes: the pair's worker ended without a result")));
            }
            waited = true;
            done = self.shared.cv.wait_timeout(done, std::time::Duration::from_millis(50)).map(|(g, _)| g).unwrap_or_else(|p| p.into_inner().0);
        }
    }

    /// Stops the workers (pairs not started stay unbuilt) and returns the console line.
    pub(super) fn finish(mut self) -> String {
        self.stop_join();
        let s = lock(&self.shared.stats);
        format!(
            "906 cast stream pipes: {} pairs, {} worker threads built {} ({} failed) in {:.0} ms of busy time (validate {:.0}, modules {:.0}, pipelines {:.0}), the last done {:.0} ms after the pool started; the stream thread built {} itself and waited for {} ({:.0} ms waiting in all); {} not taken ({ENV}=0: the stream thread builds every pair)",
            self.all.len(),
            self.workers.len().max(self.threads.min(self.all.len())),
            s.built,
            s.failed,
            s.busy,
            s.validate,
            s.modules,
            s.pipelines,
            s.last,
            self.inline,
            self.waited.0,
            self.waited.1,
            self.all.len() - self.taken.len()
        ) + &if self.later > 0 {
            format!(
                "; lazy: {} of the pairs arrived as translations to make, the workers translated {} ({} failed) in {:.0} ms of busy time, first use first ({LAZY_ENV}=0: every late pair before the stream)",
                self.later, s.translated, s.untranslated, s.translate
            )
        } else {
            String::new()
        }
    }

    fn stop_join(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.cv.notify_all();
        for w in self.workers.drain(..) {
            if w.join().is_err() { crate::host_jobs::record_panic("particles-pipes"); }
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.stop_join();
    }
}

fn worker(s: &Shared, device: &wgpu::Device, compare: wgpu::CompareFunction, cancel: &AtomicBool, t0: std::time::Instant, n: usize) {
    loop {
        if s.stop.load(Ordering::Acquire) || cancel.load(Ordering::Acquire) || d2r_assets::stop::requested() {
            break;
        }
        let calm = s.calm.0.load(Ordering::Acquire);
        if calm && n >= s.calm.2.max(s.calm.1) {
            break; // An extra translation worker of the loading screen
        }
        let next = next(&mut lock(&s.queue), calm && n >= s.calm.1);
        let Some((i, w)) = next else { break };
        let p = match w {
            Work::Ready(p) => p,
            Work::Later(f) => {
                let w0 = std::time::Instant::now();
                // The translator processes of these pairs keep the late build's rule (castbg P17): below normal
                // only when the background work is not at normal priority (D2R_CAST_PRIORITY).
                #[cfg(feature = "shader-client")]
                d2r_shader_client::rpc::set_background_requests(super::super::castbg::priority() != super::super::castbg::Priority::Normal);
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
                let r = match r {
                    Err(_) => { crate::host_jobs::record_panic("pipes pair translation"); Err("pipes: the pair's translation panicked".to_string()) },
                    Ok(r) => r.map_err(|e| e.to_string()),
                };
                {
                    let mut st = lock(&s.stats);
                    st.translate += w0.elapsed().as_secs_f64() * 1e3;
                    if r.is_ok() {
                        st.translated += 1;
                    } else {
                        st.untranslated += 1;
                    }
                }
                match r {
                    Ok(p) => p,
                    Err(e) => {
                        lock(&s.done).insert(i, Err(e));
                        s.cv.notify_all();
                        continue;
                    }
                }
            }
        };
        let b0 = std::time::Instant::now();
        let scopes = [device.push_error_scope(wgpu::ErrorFilter::Validation), device.push_error_scope(wgpu::ErrorFilter::OutOfMemory), device.push_error_scope(wgpu::ErrorFilter::Internal)];
        let mut laps = GpuTimings::default();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pair_gpu(device, &p, compare, &mut laps)));
        let errors = scopes.into_iter().rev().filter_map(|sc| crate::map_terrain::pollster_block(sc.pop())).map(|e| e.to_string()).collect::<Vec<_>>();
        let r: Built = match r {
            Err(_) => { crate::host_jobs::record_panic("pipes pair build"); Err(format!("pipes: the pair's build panicked; GPU scope cleanup={errors:?}")) },
            Ok(Err(e)) => Err(format!("{e}; GPU scope cleanup={errors:?}")),
            Ok(Ok(_)) if !errors.is_empty() => Err(format!("GPU preparation errors: {errors:?}")),
            Ok(Ok(g)) => Ok(g),
        };
        {
            let mut st = lock(&s.stats);
            st.busy += b0.elapsed().as_secs_f64() * 1e3;
            st.validate += laps.validate;
            st.modules += laps.modules;
            st.pipelines += laps.pipelines;
            if r.is_ok() {
                st.built += 1;
            } else {
                st.failed += 1;
            }
            st.last = t0.elapsed().as_secs_f64() * 1e3;
        }
        lock(&s.done).insert(i, r);
        s.cv.notify_all();
    }
}

// ---- start (cold DXIL 0130, root 01:30: "parallel DXC across cores") ----
//
// The particle core's start pairs (`prepare_core_scoped`, on the prewarm thread) were built one after the other.
// With a cold DXIL cache each pair is a DXC compile of its pixel and vertex shader (live49 cold: 62 pairs, render
// pipelines 24.8 s of a 25.9 s core; warm 0.3 s). Now scoped worker threads build them in pair order before the
// core's loop, which then takes each built pair (or builds one a worker did not get to, as before). Same pairs and
// pipelines; each worker has its own wgpu error scopes, and a failed pair fails the core as before (the first failed
// pair in pair order). AUTHORED host policy: the thread count. `D2R_START_PIPE_THREADS=0`: the prewarm thread
// builds every pair itself, as before.

pub const START_ENV: &str = "D2R_START_PIPE_THREADS";
/// AUTHORED default worker count for the start pairs.
pub const DEFAULT_START_THREADS: usize = 6;

fn start_threads() -> usize {
    std::env::var(START_ENV).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(DEFAULT_START_THREADS)
}

/// Builds the pairs in `now` on worker threads. The map lacks a pair that no worker built (off, a stop request, no
/// thread); the caller builds that one itself. Err: the first failed pair (in pair order).
pub(super) fn build_start(device: &wgpu::Device, pairs: &[ShaderPair], now: &BTreeSet<usize>, compare: wgpu::CompareFunction, laps: &mut GpuTimings) -> Result<BTreeMap<usize, ShaderPairGpu>> {
    let threads = start_threads().min(now.len());
    if threads < 2 {
        return Ok(BTreeMap::new());
    }
    let pending = now.iter().filter_map(|&i| pairs.get(i).map(|p| (i, p))).collect();
    build_scoped(device, pending, compare, threads, Batch::Startup(laps))
}

// A whole class can be registered synchronously on the frame worker. Only
// compile already-translated pairs here. Texture uploads and record binding
// stay on the caller in their original order.
fn immediate_threads(count: usize, requested: usize, startup: usize, cores: usize) -> usize {
    if count < 8 || cores < 8 {
        return 0;
    }
    match requested.min(startup).min(4) {
        0 | 1 => 0,
        n => n,
    }
}

pub(super) fn build_immediate(
    device: &wgpu::Device,
    pairs: &BTreeMap<usize, ShaderPair>,
    compare: wgpu::CompareFunction,
    owner: &crate::host_jobs::WorkerOwner,
) -> Result<BTreeMap<usize, ShaderPairGpu>> {
    if pairs.len() < 8 {
        return Ok(BTreeMap::new());
    }
    let requested = std::env::var("D2R_IMMEDIATE_PIPE_THREADS")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(4);
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let threads = immediate_threads(pairs.len(), requested, start_threads(), cores);
    if threads < 2 {
        return Ok(BTreeMap::new());
    }
    let pending = pairs.iter().map(|(&i, p)| (i, p)).collect();
    guard_immediate(|| build_scoped(device, pending, compare, threads, Batch::Immediate(owner)))
}

// pair_gpu has its own unwind guard. Also contain an unexpected failure
// opening or closing a worker's GPU error scopes after all siblings join.
fn guard_immediate<T>(batch: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(batch)).unwrap_or_else(|_| {
        crate::host_jobs::record_panic("immediate particle pipeline worker");
        Err(bad("immediate particle pipeline worker panicked"))
    })
}

enum Batch<'a> {
    Startup(&'a mut GpuTimings),
    Immediate(&'a crate::host_jobs::WorkerOwner),
}

fn ordered_pairs<T>(
    done: BTreeMap<usize, std::result::Result<T, String>>,
    stopped: bool,
) -> Result<BTreeMap<usize, T>> {
    let mut out = BTreeMap::new();
    for (i, r) in done {
        out.insert(i, r.map_err(bad)?);
    }
    need(!stopped, d2r_assets::stop::STOPPED)?;
    Ok(out)
}

fn build_scoped(
    device: &wgpu::Device,
    pending: VecDeque<(usize, &ShaderPair)>,
    compare: wgpu::CompareFunction,
    threads: usize,
    batch: Batch<'_>,
) -> Result<BTreeMap<usize, ShaderPairGpu>> {
    let (prefix, owner) = match &batch {
        Batch::Startup(_) => ("particles-start", None),
        Batch::Immediate(owner) => ("particles-immediate", Some(*owner)),
    };
    let count = pending.len();
    let t0 = std::time::Instant::now();
    let queue = Mutex::new(pending);
    let done: Mutex<BTreeMap<usize, Built>> = Mutex::new(BTreeMap::new());
    let stats: Mutex<Stats> = Mutex::new(Stats::default());
    let mut started = 0;
    std::thread::scope(|scope| {
        for n in 0..threads {
            let (queue, done, stats) = (&queue, &done, &stats);
            let spawned = std::thread::Builder::new().name(format!("{prefix}-{n}")).spawn_scoped(scope, move || loop {
                if d2r_assets::stop::requested() || owner.is_some_and(|o| o.closed()) {
                    break;
                }
                let Some((i, pair)) = lock(queue).pop_front() else { break };
                let b0 = std::time::Instant::now();
                let scopes = [device.push_error_scope(wgpu::ErrorFilter::Validation), device.push_error_scope(wgpu::ErrorFilter::OutOfMemory), device.push_error_scope(wgpu::ErrorFilter::Internal)];
                let mut l = GpuTimings::default();
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pair_gpu(device, pair, compare, &mut l)));
                let errors = scopes.into_iter().rev().filter_map(|sc| crate::map_terrain::pollster_block(sc.pop())).map(|e| e.to_string()).collect::<Vec<_>>();
                let r: Built = match r {
                    Err(_) => { crate::host_jobs::record_panic(prefix); Err(format!("{prefix}: the pair's build panicked; GPU scope cleanup={errors:?}")) },
                    Ok(Err(e)) => Err(format!("{e}; GPU scope cleanup={errors:?}")),
                    Ok(Ok(_)) if !errors.is_empty() => Err(format!("GPU preparation errors: {errors:?}")),
                    Ok(Ok(g)) => Ok(g),
                };
                {
                    let mut st = lock(stats);
                    st.busy += b0.elapsed().as_secs_f64() * 1e3;
                    st.validate += l.validate;
                    st.modules += l.modules;
                    st.pipelines += l.pipelines;
                    if r.is_ok() {
                        st.built += 1;
                    } else {
                        st.failed += 1;
                    }
                    st.last = t0.elapsed().as_secs_f64() * 1e3;
                }
                if owner.is_some() && r.is_err() {
                    // FIFO guarantees all earlier indices were already claimed.
                    // Keep their outcomes, but skip further speculative compiles.
                    lock(queue).clear();
                }
                lock(done).insert(i, r);
            });
            started += spawned.is_ok() as usize;
        }
    });
    let done = done.into_inner().unwrap_or_else(|p| p.into_inner());
    if let Batch::Startup(laps) = batch {
        let st = stats.into_inner().unwrap_or_else(|p| p.into_inner());
        // the core's split keeps its meaning: the pipelines lap is the wall time the workers took (their sum is in the line)
        laps.validate += st.validate;
        laps.modules += st.modules;
        laps.pipelines += st.last;
        println!(
            "906 particles start: {} of {} start pairs built by {started} worker threads in {:.0} ms (busy {:.0} ms: validate {:.0}, modules {:.0}, pipelines {:.0}; {} failed); the prewarm thread builds the rest ({START_ENV}=0: every pair there, as before)",
            st.built,
            count,
            st.last,
            st.busy,
            st.validate,
            st.modules,
            st.pipelines,
            st.failed
        );
    }
    ordered_pairs(done, owner.is_some_and(|o| d2r_assets::stop::requested() || o.closed()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immediate_pipeline_budget_keeps_small_batches_and_small_hosts_serial() {
        for args in [
            (7, 4, 6, 16),
            (8, 4, 6, 7),
            (38, 0, 6, 16),
            (38, 1, 6, 16),
            (38, 4, 1, 16),
            (38, 4, 0, 16),
        ] {
            assert_eq!(immediate_threads(args.0, args.1, args.2, args.3), 0);
        }
        assert_eq!(immediate_threads(8, 4, 6, 8), 4);
        assert_eq!(immediate_threads(38, 2, 6, 16), 2);
        assert_eq!(immediate_threads(38, 4, 3, 16), 3);
        assert_eq!(immediate_threads(38, 64, 64, 64), 4);
    }

    #[test]
    fn immediate_pipeline_results_keep_global_indices_and_first_failure() {
        let mut done = BTreeMap::from([(65, Ok(4)), (61, Ok(0))]);
        assert_eq!(
            ordered_pairs(done.clone(), false).unwrap(),
            BTreeMap::from([(61, 0), (65, 4)])
        );
        done.insert(64, Err("later shader".into()));
        done.insert(62, Err("earlier shader".into()));
        let failure = ordered_pairs(done, false).unwrap_err().to_string();
        assert!(failure.contains("earlier shader") && !failure.contains("later shader"));
    }

    #[test]
    fn immediate_pipeline_spawn_fallback_is_distinct_from_stop() {
        let none = BTreeMap::<usize, std::result::Result<u8, String>>::new();
        assert!(ordered_pairs(none.clone(), false).unwrap().is_empty());
        assert!(ordered_pairs(none, true).is_err());
        let partial = BTreeMap::from([(61, Ok(1))]);
        assert!(ordered_pairs(partial, true).is_err());
    }

    #[test]
    #[cfg(panic = "unwind")]
    fn immediate_pipeline_worker_panic_joins_siblings_and_marks_the_caller() {
        let jobs = crate::host_jobs::TestScope::begin();
        let joined = std::sync::atomic::AtomicBool::new(false);
        let result = guard_immediate(|| {
            std::thread::scope(|s| {
                s.spawn(|| joined.store(true, Ordering::Release));
                s.spawn(|| panic!("simulated scope cleanup failure"));
            });
            Ok(())
        });
        assert!(result.is_err());
        assert!(joined.load(Ordering::Acquire));
        assert!(
            jobs.scope()
                .finish()
                .unwrap_err()
                .contains("immediate particle pipeline worker")
        );
    }

    /// A worker takes the pairs in queue order; one that may not translate takes none of the pairs that
    /// are still to translate and leaves them in their order.
    #[test]
    fn a_limited_worker_leaves_the_translations_in_order() {
        let later = |n: usize| Work::Later(Box::new(move || Err(bad(format!("pair {n}")))));
        let mut q: (VecDeque<usize>, BTreeMap<usize, Work>) = (VecDeque::from([5, 3, 9]), BTreeMap::from([(3, later(3)), (5, later(5)), (9, later(9))]));
        assert!(next(&mut q, true).is_none());
        assert_eq!(q.0, VecDeque::from([5, 3, 9]));
        q.1.remove(&3); // taken by the stream thread meanwhile
        let got: Vec<usize> = std::iter::from_fn(|| next(&mut q, false)).map(|(i, _)| i).collect();
        assert_eq!(got, vec![5, 9]);
        assert!(q.0.is_empty() && q.1.is_empty());
    }

    #[test]
    fn the_translation_worker_count_stays_in_its_bounds() {
        assert!((1..=16).contains(&translate_threads()));
    }
}
