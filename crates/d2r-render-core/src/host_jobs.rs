//! Worker receipts for the exclusive renderer host. Standalone callers retain native thread handles.
pub mod upload_epoch;
pub mod entry;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

#[derive(Default)]
struct Jobs {
    closed: bool,
    threads: Vec<thread::JoinHandle<()>>,
    failures: Vec<String>,
}

#[derive(Default)]
struct Generation {
    entry: std::sync::OnceLock<Arc<entry::Entry>>,
    #[cfg(feature = "map-viewer")]
    objects: std::sync::OnceLock<Arc<dyn WorldObjectsSlot>>,
    #[cfg(feature = "map-viewer")]
    images: std::sync::OnceLock<Arc<dyn std::any::Any + Send + Sync>>,
    jobs: Mutex<Jobs>,
    monitor: Arc<MonitorStop>,
    reaper: Mutex<()>,
    uploads: Arc<upload_epoch::Epoch>,
}
static ACTIVE: Mutex<Option<Arc<Generation>>> = Mutex::new(None);
thread_local! {
    // None is an entry thread. Some(None) is a child launched by a standalone renderer.
    static BINDING: std::cell::RefCell<Option<Option<Arc<Generation>>>> = const { std::cell::RefCell::new(None) };
}
fn current() -> Option<Arc<Generation>> {
    BINDING
        .with(|b| b.borrow().clone())
        .unwrap_or_else(|| ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

// The typed accessors (`bind_app_images`, `world_objects`, ...) are in d2r-render-skills.
#[cfg(feature = "map-viewer")]
pub trait WorldObjectsSlot: std::any::Any + Send + Sync {
    fn retire(&self) -> Result<(), String>;
}
#[cfg(feature = "map-viewer")]
pub fn bind_app_images_any(images: Arc<dyn std::any::Any + Send + Sync>) -> Result<(), String> {
    let owner=current().ok_or("missing renderer host for app image retention")?;
    owner.images.set(images).map_err(|_|"duplicate renderer app image retention".into())
}
#[cfg(feature = "map-viewer")]
pub fn app_images_any() -> Option<Arc<dyn std::any::Any + Send + Sync>> {
    current().and_then(|owner|owner.images.get().cloned())
}
#[cfg(feature = "map-viewer")]
pub fn bind_world_objects_with(world: impl FnOnce() -> Result<Arc<dyn WorldObjectsSlot>, String>) -> Result<(), String> {
    let owner = current().ok_or("missing object FX host generation")?;
    let world = world()?;
    owner.objects.set(world).map_err(|_| "duplicate object FX owner".into())
}
#[cfg(feature = "map-viewer")]
pub fn world_objects_any() -> Option<Arc<dyn WorldObjectsSlot>> {
    current().and_then(|owner| owner.objects.get().cloned())
}
// Installed only by an opted-in leased World constructor, before it starts cast work.
pub fn bind_entry(lease: (u64, u64), before: u64) -> Option<Arc<entry::Entry>> {
    let owner = current()?;
    let entry = Arc::new(entry::Entry::new(lease, before));
    owner.entry.set(entry.clone()).ok()?;
    Some(entry)
}

pub fn entry() -> Option<Arc<entry::Entry>> {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ENABLED.get_or_init(|| std::env::var_os("D2R_ENTRY_TIMING").is_some_and(|v| v == "1")) {
        return None;
    }
    let owner = current()?;
    let entry = owner.entry.get()?;
    if owner.jobs.lock().ok()?.closed { return None }
    Some(entry.clone())
}

pub struct Scope(Arc<Generation>);
impl Scope {
    // The existing HostScope CAS has already excluded every other attached opener.
    pub fn begin() -> Self {
        let owner = Arc::new(Generation::default());
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        assert!(active.is_none(), "renderer worker generation still owned");
        *active = Some(owner.clone());
        Self(owner)
    }
    pub fn finish(&self) -> Result<(), String> {
        self.seal();
        self.0.uploads.wait_for_calls();
        let _reap = self.0.reaper.lock().unwrap_or_else(|e| e.into_inner());
        let threads = {
            let mut jobs = self.0.jobs.lock().unwrap_or_else(|e| e.into_inner());
            jobs.closed = true;
            std::mem::take(&mut jobs.threads)
        };
        // Nested launches can acquire the lock, see the closed generation and use their ordinary refusal path.
        for job in threads {
            let name = job.thread().name().unwrap_or("renderer worker").to_owned();
            if job.join().is_err() {
                record(&self.0, format!("{name} panicked during thread shutdown"));
            }
        }
        #[cfg(feature = "map-viewer")]
        let objects = self.0.objects.get().map_or(Ok(()), |world| world.retire());
        #[cfg(not(feature = "map-viewer"))]
        let objects: Result<(), String> = Ok(());
        let jobs = self.0.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(error) = objects {
            let mut errors = jobs.failures.clone();
            errors.push(error);
            return Err(errors.join("; "));
        }
        if jobs.failures.is_empty() {
            Ok(())
        } else {
            Err(jobs.failures.join("; "))
        }
    }
    pub fn seal(&self) {
        self.0.jobs.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        self.0.uploads.seal();
        self.0.monitor.stop();
    }
    pub fn uploads_after_poll(&self) -> Result<(), String> { self.0.uploads.after_poll() }
    pub fn leave(&self) {
        let _ = self.finish();
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if active.as_ref().is_some_and(|g| Arc::ptr_eq(g, &self.0)) {
            active.take();
        }
    }
}
fn record(g: &Generation, cause: String) {
    g.jobs
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .failures
        .push(cause);
}
/// The bound a checked retirement waits, after its device poll, for completion closures another poller took.
pub const RETIRE_CALLBACK_SETTLE: std::time::Duration = upload_epoch::CALLBACK_SETTLE;
pub fn uploads() -> upload_epoch::Owner {
    upload_epoch::Owner(current().map(|g| g.uploads.clone()))
}
#[derive(Default)]
pub struct MonitorStop {
    claimed: AtomicBool,
    stopped: Mutex<bool>,
    wake: std::sync::Condvar,
}
impl MonitorStop {
    pub fn claim(&self) -> bool {
        !self.claimed.swap(true, Ordering::AcqRel)
    }
    fn stop(&self) {
        *self.stopped.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.wake.notify_all();
    }
    pub fn wait(&self, interval: std::time::Duration) -> bool {
        let stopped = self.stopped.lock().unwrap_or_else(|e| e.into_inner());
        let (stopped, _) = self.wake.wait_timeout_while(stopped, interval, |v| !*v)
            .unwrap_or_else(|e| e.into_inner());
        *stopped
    }
}

#[derive(Clone)]
pub struct WorkerOwner(Option<Arc<Generation>>);
impl WorkerOwner {
    pub fn capture() -> Self { Self(current()) }
    pub fn monitor(&self) -> Option<Arc<MonitorStop>> {
        self.0.as_ref().map(|g| g.monitor.clone())
    }
    pub fn uploads(&self) -> upload_epoch::Owner {
        upload_epoch::Owner(self.0.as_ref().map(|g| g.uploads.clone()))
    }
    pub fn closed(&self) -> bool {
        self.0.as_ref().is_some_and(|g| g.jobs.lock().unwrap_or_else(|e| e.into_inner()).closed)
    }
    pub fn spawn<T: Send + 'static>(&self, name: String, work: impl FnOnce() -> T + Send + 'static) -> io::Result<Job<T>> {
        Builder::new().name(name).spawn_in(self.0.clone(), work)
    }
}
/// Test only: an owner of a generation of its own (not the active one) and a reader of the failures its workers
/// recorded.
pub fn test_owner() -> (WorkerOwner, impl Fn() -> Vec<String>) {
    let g = Arc::new(Generation::default());
    let read = g.clone();
    (WorkerOwner(Some(g)), move || read.jobs.lock().unwrap_or_else(|e| e.into_inner()).failures.clone())
}
/// Test only: a generation bound to the calling thread (and its spawned workers) without touching
/// the process-wide active generation. Dropping the guard finishes the generation and restores the
/// previous thread binding.
pub struct TestScope {
    scope: Scope,
    previous: Option<Option<Arc<Generation>>>,
}
impl TestScope {
    pub fn begin() -> Self {
        let owner = Arc::new(Generation::default());
        let previous = BINDING.with(|b| b.replace(Some(Some(owner.clone()))));
        Self { scope: Scope(owner), previous }
    }
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
}
impl Drop for TestScope {
    fn drop(&mut self) {
        let _ = self.scope.finish();
        BINDING.with(|b| b.replace(self.previous.take()));
    }
}
pub fn record_failure(cause: String) {
    if let Some(g) = current() { record(&g, cause); }
}
pub fn record_panic(role: &str) {
    if let Some(g) = current() {
        record(&g, format!("{role} panicked"));
    }
}
pub fn closing() -> bool {
    current().is_some_and(|g| g.jobs.lock().unwrap_or_else(|e| e.into_inner()).closed)
}

pub enum Job<T> {
    Native(thread::JoinHandle<T>),
    Attached {
        result: Mutex<mpsc::Receiver<thread::Result<T>>>,
        done: Arc<AtomicBool>,
    },
}
impl<T> Job<T> {
    pub fn is_finished(&self) -> bool {
        match self {
            Self::Native(h) => h.is_finished(),
            Self::Attached { done, .. } => done.load(Ordering::Acquire),
        }
    }
    pub fn join(self) -> thread::Result<T> {
        match self {
            Self::Native(h) => h.join(),
            Self::Attached { result, .. } => result
                .into_inner()
                .unwrap_or_else(|e| e.into_inner())
                .recv()
                .unwrap_or_else(|_| Err(Box::new("renderer worker result disconnected"))),
        }
    }
}

/// A job of no generation. A load started in character select for the next
/// world outlives the stage's generation (its close does not wait for it) and is adopted by the world.
pub fn spawn_unowned<T: Send + 'static>(name: &str, work: impl FnOnce() -> T + Send + 'static) -> io::Result<Job<T>> {
    Builder::new().name(name.into()).spawn_in(None, work)
}

pub struct Builder(thread::Builder);
impl Builder {
    pub fn new() -> Self {
        Self(thread::Builder::new())
    }
    pub fn name(self, name: String) -> Self {
        Self(self.0.name(name))
    }
    pub fn spawn<T: Send + 'static>(
        self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> io::Result<Job<T>> {
        self.spawn_in(current(), f)
    }
    fn spawn_in<T: Send + 'static>(self, owner: Option<Arc<Generation>>, f: impl FnOnce() -> T + Send + 'static) -> io::Result<Job<T>> {
        let Some(g) = owner else {
            return self
                .0
                .spawn(move || {
                    BINDING.with(|b| b.replace(Some(None)));
                    f()
                })
                .map(Job::Native);
        };
        if let Ok(_reap) = g.reaper.try_lock() {
            let finished: Vec<_> = g
                .jobs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .threads
                .extract_if(.., |worker| worker.is_finished())
                .collect();
            for h in finished {
                let name = h.thread().name().unwrap_or("renderer worker").to_owned();
                if h.join().is_err() {
                    record(&g, format!("{name} panicked during thread shutdown"));
                }
            }
        }
        let mut jobs = g.jobs.lock().unwrap_or_else(|e| e.into_inner());
        if jobs.closed {
            return Err(io::Error::other("retiring renderer generation"));
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let done = Arc::new(AtomicBool::new(false));
        let completed = done.clone();
        let thread_owner = g.clone();
        let h = self.0.spawn(move || {
            BINDING.with(|b| b.replace(Some(Some(thread_owner.clone()))));
            let value = catch_unwind(AssertUnwindSafe(f));
            if value.is_err() {
                record(
                    &thread_owner,
                    format!(
                        "{} panicked",
                        thread::current().name().unwrap_or("renderer worker")
                    ),
                );
            }
            let _ = tx.send(value);
            completed.store(true, Ordering::Release);
        })?;
        jobs.threads.push(h);
        Ok(Job::Attached {
            result: Mutex::new(rx),
            done,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    static ACTIVE_SCOPE_LOCK: Mutex<()> = Mutex::new(());

    struct ActiveScope {
        scope: Option<Scope>,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl ActiveScope {
        fn begin() -> Self {
            let lock = ACTIVE_SCOPE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            Self {
                scope: Some(Scope::begin()),
                _lock: lock,
            }
        }
        fn scope(&self) -> &Scope {
            self.scope.as_ref().unwrap()
        }
        fn leave(mut self) {
            if let Some(s) = self.scope.take() {
                s.leave();
            }
        }
    }

    impl Drop for ActiveScope {
        fn drop(&mut self) {
            if let Some(s) = self.scope.take() {
                s.leave();
            }
        }
    }

    #[test]
    fn uploads_seal_blocks_new_submits_and_wait_for_calls_joins_in_flight_submit() {
        let active = ActiveScope::begin();
        let owner = uploads();
        assert!(!owner.closed());
        assert!(!closing());

        let entered = Arc::new(Barrier::new(2));
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (cb_tx, cb_rx) = mpsc::channel::<upload_epoch::Callback>();
        let call_released = Arc::new(AtomicBool::new(false));
        let finish_returned = Arc::new(AtomicBool::new(false));

        let entered_bg = entered.clone();
        let owner_bg = owner.clone();
        let call_released_bg = call_released.clone();
        let worker = Builder::new()
            .name("in-flight upload submit".into())
            .spawn(move || {
                let call = owner_bg.enter().expect("pre-seal upload admission must succeed");
                let receipt = call.callback();
                cb_tx.send(receipt).unwrap();
                entered_bg.wait();
                let _ = release_rx.recv();
                call_released_bg.store(true, Ordering::Release);
                drop(call);
            })
            .unwrap();

        entered.wait();
        let receipt = cb_rx.recv().unwrap();

        // Seal blocks all subsequent upload admission, proof admission, health watch registration, and spawns.
        active.scope().seal();
        assert!(owner.closed());
        assert!(closing());
        assert_eq!(owner.enter().err(), Some("retiring upload generation"));
        assert!(owner.start_proof().is_none());
        assert_eq!(owner.watch(|| Ok(())), Err("retiring upload generation"));
        assert!(Builder::new().name("post-seal spawn".into()).spawn(|| ()).is_err());

        // finish() must block in wait_for_calls() until the in-flight Call drops.
        let generation = active.scope().0.clone();
        let finish_returned_bg = finish_returned.clone();
        let waiter = thread::spawn(move || {
            let result = Scope(generation).finish();
            finish_returned_bg.store(true, Ordering::Release);
            result
        });

        thread::sleep(Duration::from_millis(25));
        assert!(!finish_returned.load(Ordering::Acquire), "wait_for_calls must block on active upload Call");
        assert!(!call_released.load(Ordering::Acquire));

        release_tx.send(()).unwrap();
        assert_eq!(waiter.join().unwrap(), Ok(()));
        assert!(call_released.load(Ordering::Acquire));
        assert!(finish_returned.load(Ordering::Acquire));
        worker.join().unwrap();

        // Device poll runs the receipt before uploads_after_poll(); zero open callbacks remain.
        receipt.complete();
        assert_eq!(active.scope().uploads_after_poll(), Ok(()));
        active.leave();
    }

    #[test]
    fn multi_generation_upload_fence_isolates_retired_owner_and_admits_fresh_generation() {
        let gen_first = ActiveScope::begin();
        let owner_first = uploads();
        let call_first = owner_first.enter().unwrap();
        let receipt_first = call_first.callback();
        drop(call_first);

        // Unsealed check immediately flags both active admission and open callback without waiting.
        let unsealed_err = gen_first.scope().uploads_after_poll().unwrap_err();
        assert!(
            unsealed_err.contains("upload admission still active")
                && unsealed_err.contains("1 outgoing upload callbacks"),
            "{unsealed_err}"
        );

        assert_eq!(gen_first.scope().finish(), Ok(()));
        receipt_first.complete();
        // Earlier failure from the unsealed check stays recorded on the first generation.
        assert!(gen_first.scope().uploads_after_poll().is_err());
        gen_first.leave();

        // Second generation gets a distinct upload epoch with clean admission and zero callback leakage.
        let gen_second = ActiveScope::begin();
        let owner_second = uploads();
        assert!(!owner_first.same(&owner_second));
        assert!(owner_first.closed());
        assert!(!owner_second.closed());
        assert_eq!(owner_first.enter().err(), Some("retiring upload generation"));

        let call_second = owner_second.enter().unwrap();
        let receipt_second = call_second.callback();
        drop(call_second);
        let proof_second = owner_second.start_proof().expect("fresh generation admits proof calls");
        proof_second.complete();

        assert_eq!(gen_second.scope().finish(), Ok(()));
        receipt_second.complete();
        assert_eq!(gen_second.scope().uploads_after_poll(), Ok(()));
        gen_second.leave();
    }

    #[test]
    fn uploads_after_poll_reports_uncompleted_proof_unwinding_call_and_watch_failure() {
        // Dropped ProofCall without complete() is reported by uploads_after_poll().
        let gen_proof = TestScope::begin();
        let proof = uploads().start_proof().unwrap();
        drop(proof);
        assert_eq!(gen_proof.scope().finish(), Ok(()));
        let proof_err = gen_proof.scope().uploads_after_poll().unwrap_err();
        assert!(proof_err.contains("actor mip proof delivery or execution failed"), "{proof_err}");
        drop(gen_proof);

        // Upload Call dropped during unwind is reported by uploads_after_poll().
        let gen_unwind = TestScope::begin();
        let owner = uploads();
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _call = owner.enter().unwrap();
            panic!("synthetic upload submit unwind");
        }));
        assert_eq!(gen_unwind.scope().finish(), Ok(()));
        let unwind_err = gen_unwind.scope().uploads_after_poll().unwrap_err();
        assert!(unwind_err.contains("upload operation unwound"), "{unwind_err}");
        drop(gen_unwind);

        // Failing watch health check is reported by uploads_after_poll() even with zero open callbacks.
        let gen_watch = TestScope::begin();
        uploads().watch(|| Err("retained store health fault".into())).unwrap();
        assert_eq!(gen_watch.scope().finish(), Ok(()));
        assert_eq!(
            gen_watch.scope().uploads_after_poll(),
            Err("retained store health fault".into())
        );
    }

    #[test]
    fn uploads_after_poll_reports_dropped_callback_after_settle_bound() {
        // Runs in a thread-local TestScope so it does not hold ACTIVE_SCOPE_LOCK across RETIRE_CALLBACK_SETTLE.
        let generation = TestScope::begin();
        let owner = uploads();
        let call = owner.enter().unwrap();
        let leaked_receipt = call.callback();
        drop(call);
        assert_eq!(generation.scope().finish(), Ok(()));
        drop(leaked_receipt);
        let err = generation.scope().uploads_after_poll().unwrap_err();
        assert!(err.contains("1 outgoing upload callbacks unconfirmed"), "{err}");
    }

    #[test]
    fn scope_finish_stops_monitor_joins_workers_and_propagates_panics() {
        let active = ActiveScope::begin();
        let owner = WorkerOwner::capture();
        let monitor = owner.monitor().expect("active generation has a monitor");
        assert!(monitor.claim());
        assert!(!monitor.claim(), "monitor claim must be exclusive");

        let waiting = Arc::new(Barrier::new(2));
        let waiting_bg = waiting.clone();
        let monitor_bg = monitor.clone();
        let monitor_worker = owner
            .spawn("monitor waiter".into(), move || {
                waiting_bg.wait();
                monitor_bg.wait(Duration::from_secs(30))
            })
            .unwrap();

        let panic_worker = Builder::new()
            .name("synthetic panic".into())
            .spawn(|| -> () { panic!("boom") })
            .unwrap();

        let value_worker = Builder::new()
            .name("value worker".into())
            .spawn(|| 42u32)
            .unwrap();

        waiting.wait();
        let finish_err = active.scope().finish().unwrap_err();
        assert!(finish_err.contains("synthetic panic panicked"), "{finish_err}");
        assert!(monitor_worker.join().unwrap(), "seal must wake monitor wait immediately");
        assert!(panic_worker.join().is_err());
        assert_eq!(value_worker.join().unwrap(), 42);
        assert!(owner.closed());
        assert!(owner.spawn("post-close worker".into(), || ()).is_err());
        active.leave();
    }

    #[cfg(feature = "map-viewer")]
    #[test]
    fn world_objects_slot_retire_and_rebind_across_active_generations() {
        use std::collections::BTreeMap;

        struct StubObjects {
            entries: Mutex<BTreeMap<u64, u8>>,
            retire_calls: AtomicUsize,
            retire_error: Option<&'static str>,
        }
        impl StubObjects {
            fn new(initial: &[(u64, u8)], retire_error: Option<&'static str>) -> Arc<Self> {
                Arc::new(Self {
                    entries: Mutex::new(initial.iter().copied().collect()),
                    retire_calls: AtomicUsize::new(0),
                    retire_error,
                })
            }
            fn get(&self, key: u64) -> Option<u8> {
                self.entries.lock().unwrap().get(&key).copied()
            }
        }
        impl WorldObjectsSlot for StubObjects {
            fn retire(&self) -> Result<(), String> {
                self.retire_calls.fetch_add(1, Ordering::AcqRel);
                self.entries.lock().unwrap().clear();
                match self.retire_error {
                    Some(msg) => Err(msg.into()),
                    None => Ok(()),
                }
            }
        }

        // Without an active generation, binding is refused cleanly.
        {
            let _lock = ACTIVE_SCOPE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let err = bind_world_objects_with(|| Ok(StubObjects::new(&[(101, 1)], None))).unwrap_err();
            assert!(err.contains("missing object FX host generation"), "{err}");
            assert!(world_objects_any().is_none());
        }

        // Generation 1 binds server object IDs 101 and 202, rejects duplicate bind, and retires cleanly.
        let gen_first = ActiveScope::begin();
        let slot_first = StubObjects::new(&[(101, 2), (202, 1)], None);
        let slot_first_dyn: Arc<dyn WorldObjectsSlot> = slot_first.clone();
        bind_world_objects_with(|| Ok(slot_first_dyn)).unwrap();
        let dup_err = bind_world_objects_with(|| Ok(StubObjects::new(&[(101, 9)], None))).unwrap_err();
        assert!(dup_err.contains("duplicate object FX owner"), "{dup_err}");

        let current_first = world_objects_any()
            .and_then(|w| {
                let any: Arc<dyn std::any::Any + Send + Sync> = w;
                any.downcast::<StubObjects>().ok()
            })
            .expect("first slot should downcast");
        assert!(Arc::ptr_eq(&slot_first, &current_first));
        assert_eq!(current_first.get(101), Some(2));
        assert_eq!(current_first.get(202), Some(1));

        assert_eq!(gen_first.scope().finish(), Ok(()));
        assert_eq!(slot_first.retire_calls.load(Ordering::Acquire), 1);
        assert_eq!(slot_first.get(101), None);
        assert_eq!(slot_first.get(202), None);
        gen_first.leave();
        assert!(world_objects_any().is_none());

        // Generation 2 rebinds reusing the exact same server object IDs 101 and 202 and propagates retire errors.
        let gen_second = ActiveScope::begin();
        let slot_second = StubObjects::new(&[(101, 0), (202, 3)], Some("synthetic retire fault"));
        let slot_second_dyn: Arc<dyn WorldObjectsSlot> = slot_second.clone();
        bind_world_objects_with(|| Ok(slot_second_dyn)).unwrap();

        let current_second = world_objects_any()
            .and_then(|w| {
                let any: Arc<dyn std::any::Any + Send + Sync> = w;
                any.downcast::<StubObjects>().ok()
            })
            .expect("second slot should downcast");
        assert!(!Arc::ptr_eq(&slot_first, &current_second));
        assert_eq!(current_second.get(101), Some(0));
        assert_eq!(current_second.get(202), Some(3));

        record_failure("prior worker fault".into());
        let combined_err = gen_second.scope().finish().unwrap_err();
        assert!(
            combined_err.contains("prior worker fault") && combined_err.contains("synthetic retire fault"),
            "{combined_err}"
        );
        assert_eq!(slot_second.get(101), None);
        gen_second.leave();
        assert!(world_objects_any().is_none());
    }
}
