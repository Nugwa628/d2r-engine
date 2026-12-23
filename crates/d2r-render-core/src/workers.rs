//! Persistent worker threads for the per-frame parallel steps
//! (map particle advance `NativeRuntime::advance_all`, Sorceress cast steps `step_all`).
//!
//! Hold 13 trace (4K, camp, before this file): the advance phase `sel_advance` took 30-70 ms on
//! about 20 % of the frames, also on frames that stepped no tick at all. On frame 704 the summed
//! instance work was 3.6 ms against 56 ms of wall time. The time went to the scoped threads spawned
//! and joined every frame, not to any program. Here the threads are created once and wait on a
//! condition variable. A frame wakes them, runs the caller's share on its own thread and waits for
//! the others: same work, same split, same results.
//!
//! Default OFF (holds 14-16, 1080p: the 30-70 ms frames did not occur on either path, and the pool runs
//! had more slow cast frames; see wiki Frame time). `D2R_ADVANCE_POOL=1` turns the pool on for an A/B;
//! otherwise the former scoped spawn per frame runs.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Instant;

/// Most pool threads (the caller is one more worker). AUTHORED, as `ADVANCE_WORKERS` / `STEP_WORKERS`.
pub const POOL_THREADS: usize = 7;

/// What one `broadcast` measured (timing only).
#[derive(Clone, Copy, Debug, Default)]
pub struct Broadcast {
    /// Longest delay from the dispatch to a pool thread starting its share (ns).
    pub start_max_ns: u64,
    /// Time the caller waited for the pool after finishing its own share (ns).
    pub join_wait_ns: u64,
    /// A share panicked (the panic was caught; the caller reports it).
    pub panicked: bool,
}

/// True only with `D2R_ADVANCE_POOL=1` (default OFF).
pub fn pool_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_ADVANCE_POOL").is_ok_and(|v| v == "1"))
}

type Share = dyn Fn(usize) + Sync;

struct Done {
    left: Mutex<usize>,
    cv: Condvar,
    panicked: AtomicBool,
    start_max_ns: AtomicU64,
    t0: Instant,
}

struct Job {
    index: usize,
    /// Lifetime-erased pointer to the caller's share. SAFETY: `broadcast` does not return
    /// (not even by unwinding) before every job holding this pointer has finished and counted down.
    share: *const Share,
    done: Arc<Done>,
}
// SAFETY: the pointee is `Sync` and outlives every use (see `Job::share`).
unsafe impl Send for Job {}

#[derive(Default)]
struct Pending {
    immediate: Option<Job>,
    posted: Option<Job>,
}

struct Thread {
    pending: Mutex<Pending>,
    cv: Condvar,
}

struct Pool {
    threads: Vec<Arc<Thread>>,
    /// Held during one broadcast; a nested or concurrent call runs its shares inline instead.
    busy: Mutex<()>,
    /// One outstanding async ticket owns the posted slots until its join or drop.
    /// A claim-based batch can share the workers through their immediate slots.
    posted: AtomicBool,
}

fn make_pool(n: usize, name: &str) -> Pool {
    let threads = (0..n)
        .map(|i| {
            let t = Arc::new(Thread { pending: Mutex::new(Pending::default()), cv: Condvar::new() });
            let me = t.clone();
            let spawned = std::thread::Builder::new().name(format!("{name} {i}")).spawn(move || run(&me));
            spawned.map(|_| t)
        })
        .filter_map(|t| t.ok())
        .collect();
    Pool { threads, busy: Mutex::new(()), posted: AtomicBool::new(false) }
}

static POOL: OnceLock<Pool> = OnceLock::new();
static STAGE_POOL: OnceLock<Pool> = OnceLock::new();

/// Register allocator hooks from the host binary (`collect_current_thread` for per-thread
/// heap collection, `full_trim` for adopting abandoned segments and purging empty arena chunks).
pub fn register_allocator_hooks(thread_collect: fn(), full_trim: fn()) {
    d2r_assets::mem_hooks::register_allocator_hooks(thread_collect, full_trim);
}

/// Reclaim retired pages and cross-thread frees on the calling thread's allocator heap.
pub fn collect_current_thread() {
    d2r_assets::mem_hooks::collect_current_thread();
}

/// Adopt abandoned segments and purge empty arena chunks via the host's trim hook.
pub fn trim_abandoned_and_purge() {
    d2r_assets::mem_hooks::trim_abandoned_and_purge();
}

/// Collect thread-local allocator heaps on the calling thread, every initialized worker pool,
/// and all registered persistent worker pools (`warm pool`, `d2r-map-generated`, `viewer-producer`),
/// then adopt abandoned segments and purge empty arena chunks.
pub fn collect_all_and_trim() {
    d2r_assets::mem_hooks::collect_current_thread();
    if let Some(p) = POOL.get() {
        let _ = broadcast_in(p, p.threads.len() + 1, &|_| d2r_assets::mem_hooks::collect_current_thread());
    }
    if let Some(p) = STAGE_POOL.get() {
        let _ = broadcast_in(p, p.threads.len() + 1, &|_| d2r_assets::mem_hooks::collect_current_thread());
    }
    d2r_assets::mem_hooks::request_worker_collect();
    std::thread::sleep(std::time::Duration::from_millis(50));
    d2r_assets::mem_hooks::trim_abandoned_and_purge();
}

/// The logical processors, asked once: on Linux `available_parallelism` reads the cgroup quota files on every call.
pub fn cores() -> usize {
    static CORES: OnceLock<usize> = OnceLock::new();
    *CORES.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()))
}

fn pool() -> &'static Pool {
    POOL.get_or_init(|| make_pool(cores().saturating_sub(1).clamp(1, POOL_THREADS), "perf worker"))
}

/// cast-stability 1212: most threads of the stage pool ([`steal_stage`]). AUTHORED.
pub const STAGE_THREADS: usize = 3;

/// cast-stability 1212: a second, smaller pool for claim batches of the frame thread's unit stage. The particle
/// chain runs on a frame worker at the same time and takes [`pool`] for its cast steps and CPU simulations; with
/// one pool, whichever batch came second ran all its items inline (hold h1, Sorceress 1080p: the Hydra
/// preskin on the pool moved `units_hydra` from 13.5 to 4.9 ms but `cast_step` from 1.7 to 7.1 ms).
fn stage_pool() -> &'static Pool {
    STAGE_POOL.get_or_init(|| make_pool(cores().saturating_sub(1).clamp(1, STAGE_THREADS), "stage worker"))
}

/// Pool threads available to one [`steal_stage`] batch (the caller adds one more share).
pub fn stage_capacity() -> usize {
    stage_pool().threads.len()
}

/// cast-stability 1212: [`steal`] on the stage pool (same claim, revocation and inline-when-busy rules),
/// so a frame-thread stage batch and a particle-chain batch both run in parallel.
pub fn steal_stage(n: usize, work: &(dyn Fn() + Sync)) -> Steal {
    steal_in(stage_pool(), n, work)
}

fn run(me: &Thread) {
    loop {
        let job = {
            let mut pending = me.pending.lock().unwrap_or_else(|p| p.into_inner());
            loop {
                if let Some(j) = pending.immediate.take().or_else(|| pending.posted.take()) {
                    break j;
                }
                pending = me.cv.wait(pending).unwrap_or_else(|p| p.into_inner());
            }
        };
        let done = job.done.clone();
        done.start_max_ns.fetch_max(done.t0.elapsed().as_nanos() as u64, Ordering::Relaxed);
        // SAFETY: see `Job::share`.
        let share: &Share = unsafe { &*job.share };
        if catch_unwind(AssertUnwindSafe(|| share(job.index))).is_err() {
            done.panicked.store(true, Ordering::Relaxed);
        }
        drop(job);
        let mut left = done.left.lock().unwrap_or_else(|p| p.into_inner());
        *left -= 1;
        if *left == 0 {
            done.cv.notify_all();
        }
    }
}

/// Pool threads available to one broadcast (the caller adds one more share).
pub fn capacity() -> usize {
    pool().threads.len()
}

/// Runs `share(i)` for every i in 0..n and returns when all have finished. Share 0, and shares beyond
/// the pool's capacity, run on the calling thread; the others run on the persistent pool threads.
/// The order between shares is unspecified (they must be independent, as in the scoped version).
pub fn broadcast(n: usize, share: &(dyn Fn(usize) + Sync)) -> Broadcast {
    broadcast_in(pool(), n, share)
}

fn broadcast_in(p: &Pool, n: usize, share: &(dyn Fn(usize) + Sync)) -> Broadcast {
    let mut out = Broadcast::default();
    if n == 0 {
        return out;
    }
    let Some(_busy) = p.busy.try_lock().ok().filter(|_| !p.posted.load(Ordering::Acquire)) else {
        // Nested or concurrent use, or posted work running: run inline (same results, no parallelism).
        for i in 0..n {
            if catch_unwind(AssertUnwindSafe(|| share(i))).is_err() {
                out.panicked = true;
            }
        }
        return out;
    };
    let remote = (n - 1).min(p.threads.len());
    let done = Arc::new(Done { left: Mutex::new(remote), cv: Condvar::new(), panicked: AtomicBool::new(false), start_max_ns: AtomicU64::new(0), t0: Instant::now() });
    // SAFETY: lifetime erasure only; this function waits for all `remote` jobs below before it returns or unwinds.
    let erased: *const Share = unsafe { std::mem::transmute::<*const (dyn Fn(usize) + Sync + '_), *const Share>(share as *const _) };
    for (k, t) in p.threads.iter().take(remote).enumerate() {
        let mut pending = t.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.immediate = Some(Job { index: k + 1, share: erased, done: done.clone() });
        t.cv.notify_one();
    }
    // The caller's shares: 0, then any beyond the pool's capacity.
    for i in std::iter::once(0).chain(remote + 1..n) {
        if catch_unwind(AssertUnwindSafe(|| share(i))).is_err() {
            out.panicked = true;
        }
    }
    let t = Instant::now();
    let mut left = done.left.lock().unwrap_or_else(|e| e.into_inner());
    while *left > 0 {
        left = done.cv.wait(left).unwrap_or_else(|e| e.into_inner());
    }
    drop(left);
    out.join_wait_ns = t.elapsed().as_nanos() as u64;
    out.start_max_ns = done.start_max_ns.load(Ordering::Relaxed);
    out.panicked |= done.panicked.load(Ordering::Relaxed);
    out
}

/// What one [`steal`] measured (timing only).
#[derive(Clone, Copy, Debug, Default)]
pub struct Steal {
    /// Longest delay from the dispatch to a pool thread starting `work` (ns), started threads only.
    pub start_max_ns: u64,
    /// Time the caller waited, after its own `work` returned, for pool threads already inside `work` (ns).
    pub join_wait_ns: u64,
    /// Pool jobs taken back unstarted (their thread had not been scheduled when the caller ran out of work).
    pub revoked: usize,
    /// `work` panicked somewhere (caught; the caller reports it).
    pub panicked: bool,
}

/// True unless `D2R_STEAL=0` (draws, ORDER 10:36 item 1: claim-based sharing with revocation).
pub fn steal_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_STEAL").map_or(true, |v| v.trim() != "0"))
}

/// draws (ORDER 10:36 item 1): runs `work()` on the caller and on up to `n - 1` pool threads. `work` claims
/// its own items (for example from an atomic counter) and returns when none are left, so any participant may do
/// any item; the items must be independent (same rule as the static split of [`broadcast`]).
///
/// When the caller's `work()` returns, every pool job that no thread has picked up yet is taken back, so the
/// caller waits only for threads already inside `work` (finishing their current item), never for a thread to
/// be scheduled. Holds on34 / pool34 (4K, host at 100 % CPU): the scoped and the pooled advance workers started
/// 4-9 ms p50 (p99 20-35 ms) after the dispatch, against 0.4-0.6 ms of work per share.
pub fn steal(n: usize, work: &(dyn Fn() + Sync)) -> Steal {
    steal_in(pool(), n, work)
}

fn steal_in(p: &Pool, n: usize, work: &(dyn Fn() + Sync)) -> Steal {
    let mut out = Steal::default();
    if n == 0 {
        return out;
    }
    let share = |_: usize| work();
    let remote = (n - 1).min(p.threads.len());
    let Some(_busy) = p.busy.try_lock().ok() else {
        out.panicked = catch_unwind(AssertUnwindSafe(work)).is_err();
        return out;
    };
    let share_ref: &(dyn Fn(usize) + Sync) = &share;
    let done = Arc::new(Done { left: Mutex::new(remote), cv: Condvar::new(), panicked: AtomicBool::new(false), start_max_ns: AtomicU64::new(0), t0: Instant::now() });
    // SAFETY: lifetime erasure only; every job holding this pointer is either taken back below (never run)
    // or counted down by its thread before this function returns or unwinds.
    let erased: *const Share = unsafe { std::mem::transmute::<*const (dyn Fn(usize) + Sync + '_), *const Share>(share_ref as *const _) };
    for (k, t) in p.threads.iter().take(remote).enumerate() {
        let mut pending = t.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.immediate = Some(Job { index: k + 1, share: erased, done: done.clone() });
        t.cv.notify_one();
    }
    if catch_unwind(AssertUnwindSafe(work)).is_err() {
        out.panicked = true;
    }
    // Take back the jobs not picked up yet (their thread never runs them).
    for t in p.threads.iter().take(remote) {
        let mut pending = t.pending.lock().unwrap_or_else(|e| e.into_inner());
        if pending.immediate.as_ref().is_some_and(|j| Arc::ptr_eq(&j.done, &done)) {
            pending.immediate = None;
            drop(pending);
            out.revoked += 1;
            *done.left.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        }
    }
    let t = Instant::now();
    let mut left = done.left.lock().unwrap_or_else(|e| e.into_inner());
    while *left > 0 {
        left = done.cv.wait(left).unwrap_or_else(|e| e.into_inner());
    }
    drop(left);
    out.join_wait_ns = t.elapsed().as_nanos() as u64;
    out.start_max_ns = done.start_max_ns.load(Ordering::Relaxed);
    out.panicked |= done.panicked.load(Ordering::Relaxed);
    out
}

/// Shares `items` out through [`steal`]: every element is handed to `work` exactly once, claimed through one atomic
/// cursor by whichever participant is free, and mutated in place; no lock or allocation is involved.
pub fn steal_each<C: Send>(n: usize, items: &mut [C], work: &(dyn Fn(&mut C) + Sync)) -> Steal {
    struct Base<C>(*mut C);
    // SAFETY: the pointer is only dereferenced through `claim`, which hands each index to one thread.
    unsafe impl<C: Send> Sync for Base<C> {}
    impl<C> Base<C> {
        /// SAFETY: `i` is in bounds and claimed by exactly one caller while the slice borrow lives.
        unsafe fn claim(&self, i: usize) -> &mut C {
            unsafe { &mut *self.0.add(i) }
        }
    }
    let len = items.len();
    if len == 0 {
        return Steal::default();
    }
    let base = Base(items.as_mut_ptr());
    let next = std::sync::atomic::AtomicUsize::new(0);
    steal(n, &|| loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        if i >= len {
            break;
        }
        // SAFETY: `fetch_add` yields each index below `len` once, so no two threads hold the same element, and
        // `steal` returns only after every participant has left this closure, inside the `items` borrow.
        work(unsafe { base.claim(i) });
    })
}

/// draws cut 10 (ORDER 17:45, stage_units): `work` posted to up to `n` pool threads now and joined later
/// with [`Posted::join`], so the caller does other work in between. `work` claims its own items and
/// owns its data (`'static`). At the join the caller runs `work` too (the items nobody claimed yet), the jobs
/// no thread has picked up are taken back, and the caller waits only for threads inside `work`.
/// A claim-based batch can run alongside this ticket. A fixed-share broadcast runs inline while
/// a ticket is outstanding. When the pool is
/// already in use, nothing is posted and the join runs every item on the caller.
pub fn post(n: usize, work: Arc<dyn Fn() + Send + Sync>) -> Posted {
    let mut out = Posted { work: work.clone(), share: None, done: None, remote: 0, joined: false };
    let p = pool();
    let remote = n.min(p.threads.len());
    if remote == 0 {
        return out;
    }
    {
        let Some(_busy) = p.busy.try_lock().ok().filter(|_| !p.posted.load(Ordering::Acquire)) else { return out };
        p.posted.store(true, Ordering::Release);
    }
    let share: Arc<dyn Fn(usize) + Send + Sync> = Arc::new(move |_| work());
    let erased: *const Share = Arc::as_ptr(&share) as *const (dyn Fn(usize) + Send + Sync) as *const Share;
    let done = Arc::new(Done { left: Mutex::new(remote), cv: Condvar::new(), panicked: AtomicBool::new(false), start_max_ns: AtomicU64::new(0), t0: Instant::now() });
    for (k, t) in p.threads.iter().take(remote).enumerate() {
        let mut pending = t.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.posted = Some(Job { index: k + 1, share: erased, done: done.clone() });
        t.cv.notify_one();
    }
    out.share = Some(share);
    out.done = Some(done);
    out.remote = remote;
    out
}

/// Work posted by [`post`]; joined by [`Posted::join`] or, if dropped, by its `Drop`.
pub struct Posted {
    work: Arc<dyn Fn() + Send + Sync>,
    /// Keeps the pointee of the posted jobs' erased `share` pointer alive until every job is counted down.
    share: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    done: Option<Arc<Done>>,
    remote: usize,
    /// The work has been joined (by `join` or `Drop`); a ticket that posted nothing still runs it at the join.
    joined: bool,
}

impl Posted {
    /// Runs the unclaimed items on the caller, takes back unstarted jobs, waits for the started ones.
    pub fn join(mut self) -> Steal {
        self.finish()
    }

    fn finish(&mut self) -> Steal {
        let mut out = Steal::default();
        self.joined = true;
        if catch_unwind(AssertUnwindSafe(|| (self.work)())).is_err() {
            out.panicked = true;
        }
        let Some(done) = self.done.take() else { return out };
        let p = pool();
        for t in p.threads.iter().take(self.remote) {
            let mut pending = t.pending.lock().unwrap_or_else(|e| e.into_inner());
            if pending.posted.as_ref().is_some_and(|j| Arc::ptr_eq(&j.done, &done)) {
                pending.posted = None;
                drop(pending);
                out.revoked += 1;
                *done.left.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
            }
        }
        let t = Instant::now();
        let mut left = done.left.lock().unwrap_or_else(|e| e.into_inner());
        while *left > 0 {
            left = done.cv.wait(left).unwrap_or_else(|e| e.into_inner());
        }
        drop(left);
        self.share = None;
        p.posted.store(false, Ordering::Release);
        out.join_wait_ns = t.elapsed().as_nanos() as u64;
        out.start_max_ns = done.start_max_ns.load(Ordering::Relaxed);
        out.panicked |= done.panicked.load(Ordering::Relaxed);
        out
    }
}

impl Drop for Posted {
    fn drop(&mut self) {
        if !self.joined {
            self.finish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cores_is_the_processor_count_and_does_not_change() {
        let asked = std::thread::available_parallelism().map_or(1, |n| n.get());
        assert_eq!(cores(), asked);
        assert_eq!(cores(), cores());
    }

    #[test]
    fn particle_workers_remain_available_before_pose_ticket_join() {
        if capacity() == 0 {
            return;
        }
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let posted = loop {
            let ticket = post(1, Arc::new(|| {}));
            if ticket.done.is_some() {
                break ticket;
            }
            assert!(Instant::now() < deadline, "another test retained the worker pool");
            std::thread::yield_now();
        };
        // Wait for the pose share to finish; its ticket and its result still belong to the caller.
        let done = posted.done.as_ref().unwrap();
        let left = done.left.lock().unwrap();
        let (left, _) = done.cv.wait_timeout_while(left, deadline.saturating_duration_since(Instant::now()), |n| *n != 0).unwrap();
        assert_eq!(*left, 0);
        drop(left);

        // Other tests may submit a synchronous batch. Retry until this caller gets a remote worker.
        let caller = std::thread::current().id();
        let ran_remotely = AtomicBool::new(false);
        while !ran_remotely.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline, "an outstanding pose ticket excluded particle workers");
            let r = steal(2, &|| {
                if std::thread::current().id() == caller {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                } else {
                    ran_remotely.store(true, Ordering::Release);
                }
            });
            assert!(!r.panicked);
        }
        assert!(!posted.join().panicked);
    }

    /// Every claimed item runs exactly once across repeated steals (frames), whoever claims it, with
    /// borrowed data; the pool keeps working after revocations.
    /// Every item of posted work runs exactly once whoever claims it (pool thread before the join, or the
    /// caller at the join); concurrent claim-based work must leave the posted ticket intact.
    #[test]
    fn posted_work_runs_every_item_once() {
        for frame in 0..200usize {
            let items = frame % 30;
            let hits: Arc<Vec<AtomicU64>> = Arc::new((0..items).map(|_| AtomicU64::new(0)).collect());
            let next = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let (h, nx) = (hits.clone(), next.clone());
            let posted = post(1 + frame % 8, Arc::new(move || loop {
                let i = nx.fetch_add(1, Ordering::Relaxed);
                if i >= items {
                    break;
                }
                h[i].fetch_add(1, Ordering::Relaxed);
            }));
            // A claim-based call in between must leave all posted items accounted for.
            let inner = AtomicU64::new(0);
            assert!(!steal(3, &|| { inner.fetch_add(1, Ordering::Relaxed); }).panicked);
            if frame % 5 == 0 {
                drop(posted); // Drop joins
            } else {
                assert!(!posted.join().panicked);
            }
            assert!(hits.iter().all(|h| h.load(Ordering::Relaxed) == 1), "frame {frame}");
        }
        let after = AtomicU64::new(0);
        assert!(!broadcast(4, &|_| { after.fetch_add(1, Ordering::Relaxed); }).panicked);
        assert_eq!(after.load(Ordering::Relaxed), 4);
    }
    #[test]
    fn steal_runs_every_item_once() {
        for frame in 0..300usize {
            let items = frame % 40;
            let hits: Vec<AtomicU64> = (0..items).map(|_| AtomicU64::new(0)).collect();
            let next = std::sync::atomic::AtomicUsize::new(0);
            let r = steal(1 + frame % 9, &|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= items {
                    break;
                }
                hits[i].fetch_add(1, Ordering::Relaxed);
            });
            assert!(!r.panicked);
            assert!(hits.iter().all(|h| h.load(Ordering::Relaxed) == 1), "frame {frame}");
        }
        // The static-split broadcast still works after steals.
        let n = AtomicU64::new(0);
        broadcast(5, &|_| {
            n.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(n.load(Ordering::Relaxed), 5);
    }
    /// cast-stability 1212: a stage batch and a main-pool batch running at the same time both get pool threads
    /// (neither runs all its items inline on its caller), and every item of both runs exactly once.
    #[test]
    fn stage_and_main_batches_run_side_by_side() {
        if capacity() == 0 || stage_capacity() == 0 {
            return;
        }
        let deadline = Instant::now() + std::time::Duration::from_secs(20);
        let (mut main_remote, mut stage_remote) = (false, false);
        while !(main_remote && stage_remote) {
            assert!(Instant::now() < deadline, "the stage and main batches did not both reach pool threads");
            let gate = std::sync::Barrier::new(2);
            let batch = |stage: bool| {
                let caller = std::thread::current().id();
                let (hits, next, remote) = ((0..64).map(|_| AtomicU64::new(0)).collect::<Vec<_>>(), std::sync::atomic::AtomicUsize::new(0), AtomicBool::new(false));
                let work = || loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(h) = hits.get(i) else { break };
                    if std::thread::current().id() != caller {
                        remote.store(true, Ordering::Relaxed);
                    }
                    std::thread::sleep(std::time::Duration::from_micros(200));
                    h.fetch_add(1, Ordering::Relaxed);
                };
                gate.wait();
                let r = if stage { steal_stage(1 + stage_capacity(), &work) } else { steal(1 + capacity(), &work) };
                assert!(!r.panicked);
                assert!(hits.iter().all(|h| h.load(Ordering::Relaxed) == 1));
                remote.load(Ordering::Relaxed)
            };
            let (m, st) = std::thread::scope(|sc| {
                let m = sc.spawn(|| batch(false));
                let st = batch(true);
                (m.join().unwrap(), st)
            });
            main_remote |= m;
            stage_remote |= st;
        }
    }
    /// The cast step pattern (draws ORDER 14:34 item 4): mutable items behind `Mutex<Option<&mut T>>`,
    /// claimed by index; each item is stepped exactly once per frame and ends as the serial loop leaves it.
    #[test]
    fn steal_steps_each_mut_item_once() {
        let mut serial: Vec<u64> = (0..37).collect();
        let mut pooled = serial.clone();
        let step = |x: &mut u64, k: u64| *x = x.wrapping_mul(6364136223846793005).wrapping_add(k);
        for frame in 0..200u64 {
            for x in serial.iter_mut() {
                step(x, frame);
            }
            let items: Vec<std::sync::Mutex<Option<&mut u64>>> = pooled.iter_mut().map(|x| std::sync::Mutex::new(Some(x))).collect();
            let next = std::sync::atomic::AtomicUsize::new(0);
            let r = steal(1 + (frame as usize) % 8, &|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(i) else { break };
                let Some(x) = item.lock().unwrap().take() else { continue };
                step(x, frame);
            });
            assert!(!r.panicked);
            assert!(items.iter().all(|m| m.lock().unwrap().is_none()), "frame {frame}: an item was not stepped");
            drop(items);
            assert_eq!(serial, pooled, "frame {frame}");
        }
    }
    /// Every share runs exactly once, with borrowed data, across repeated broadcasts (frames).
    #[test]
    fn broadcast_runs_every_share_once() {
        for frame in 0..200usize {
            let n = 1 + frame % 12;
            let hits: Vec<AtomicU64> = (0..n).map(|_| AtomicU64::new(0)).collect();
            let r = broadcast(n, &|i| {
                hits[i].fetch_add(1 + frame as u64, Ordering::Relaxed);
            });
            assert!(!r.panicked);
            assert!(hits.iter().all(|h| h.load(Ordering::Relaxed) == 1 + frame as u64), "frame {frame}");
        }
    }
    /// A panicking share is reported, the others still run, and the pool keeps working.
    #[test]
    fn broadcast_survives_a_panicking_share() {
        let ran = AtomicU64::new(0);
        let r = broadcast(4, &|i| {
            if i == 2 {
                panic!("share 2");
            }
            ran.fetch_add(1, Ordering::Relaxed);
        });
        assert!(r.panicked);
        assert_eq!(ran.load(Ordering::Relaxed), 3);
        let again = AtomicU64::new(0);
        assert!(!broadcast(3, &|_| { again.fetch_add(1, Ordering::Relaxed); }).panicked);
        assert_eq!(again.load(Ordering::Relaxed), 3);
    }
    /// Every element is claimed once and mutated in place, whatever the participant count and pool state.
    #[test]
    fn steal_each_visits_every_element_once() {
        for n in [1usize, 2, 8] {
            for len in [0usize, 1, 5, 300] {
                let mut items: Vec<(usize, u32)> = (0..len).map(|i| (i, 0)).collect();
                let r = steal_each(n, &mut items, &|c| c.1 += 1 + c.0 as u32);
                assert!(!r.panicked);
                assert!(items.iter().all(|&(i, v)| v == 1 + i as u32), "n {n} len {len}");
            }
        }
    }
    /// A batch opened inside a claimed element runs inline on that participant and still visits everything.
    #[test]
    fn steal_each_nested_runs_inline() {
        let mut outer: Vec<Vec<u8>> = (0..16).map(|_| vec![0u8; 10]).collect();
        steal_each(4, &mut outer, &|inner| {
            steal_each(4, inner, &|b| *b += 1);
        });
        assert!(outer.iter().all(|v| v.iter().all(|&b| b == 1)));
    }
    /// A panicking element is reported, not unwound through the caller.
    #[test]
    fn steal_each_reports_a_panicking_element() {
        let mut items = vec![0u8; 8];
        let hit = AtomicU64::new(0);
        let r = steal_each(1, &mut items, &|_| {
            if hit.fetch_add(1, Ordering::Relaxed) == 3 {
                panic!("element 3");
            }
        });
        assert!(r.panicked);
        assert_eq!(hit.load(Ordering::Relaxed), 4);
    }
    /// A nested broadcast runs inline instead of deadlocking.
    #[test]
    fn nested_broadcast_runs_inline() {
        let n = AtomicU64::new(0);
        broadcast(3, &|_| {
            broadcast(2, &|_| {
                n.fetch_add(1, Ordering::Relaxed);
            });
        });
        assert_eq!(n.load(Ordering::Relaxed), 6);
    }
}
