//! Host-local admission for windows on a transferable device store.
use std::collections::BTreeSet;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long a retirement keeps polling a device that still answers before it gives up. A slow card is not a fault.
pub const RETIRE_LIMIT: Duration = Duration::from_secs(60);
const NOTE_AFTER: Duration = Duration::from_secs(2);
const NOTE_EVERY: Duration = Duration::from_secs(5);
/// One wait between two device polls.
const STEP: Duration = Duration::from_millis(20);
/// Cap one iteration's active credit so OS standby pauses do not exhaust the wait budget.
const MAX_STEP_CREDIT: Duration = Duration::from_secs(2);

/// Calls `step` (which waits at most the given time and polls the device) until it returns `Ok(true)`. A line after
/// 2 s and then every 5 s; `Err` on the step's own error (a lost device) or after `limit`.
pub fn poll_until(what: &str, limit: Duration, mut step: impl FnMut(Duration) -> Result<bool, String>) -> Result<(), String> {
    poll_until_clocked(what, limit, Duration::MAX, |s, _| step(s))
}

/// Like [`poll_until`], also passing the accumulated active (suspend-capped) wait duration to `step`.
pub fn poll_until_with_waited(what: &str, limit: Duration, step: impl FnMut(Duration, Duration) -> Result<bool, String>) -> Result<(), String> {
    poll_until_clocked(what, limit, MAX_STEP_CREDIT, step)
}

fn poll_until_clocked(
    what: &str,
    limit: Duration,
    max_credit: Duration,
    step: impl FnMut(Duration, Duration) -> Result<bool, String>,
) -> Result<(), String> {
    let mut last = Instant::now();
    poll_until_with(what, limit, max_credit, step, || {
        let now = Instant::now();
        let dt = now.saturating_duration_since(last);
        last = now;
        dt
    })
}

fn poll_until_with(
    what: &str,
    limit: Duration,
    max_credit: Duration,
    mut step: impl FnMut(Duration, Duration) -> Result<bool, String>,
    mut elapsed_step: impl FnMut() -> Duration,
) -> Result<(), String> {
    let mut waited = Duration::ZERO;
    let mut note = NOTE_AFTER;
    loop {
        if step(STEP, waited)? {
            if waited >= NOTE_AFTER {
                eprintln!("renderer retirement: {what} finished after {:.1} s", waited.as_secs_f64());
            }
            return Ok(());
        }
        let dt = elapsed_step();
        let paused = dt > max_credit;
        waited = waited.saturating_add(dt.min(max_credit));
        if paused {
            eprintln!("renderer retirement: {what} resumed after a {:.1} s pause; continuing wait", dt.as_secs_f64());
            note = waited + NOTE_EVERY;
        }
        if waited >= limit {
            return Err(format!("{what} not finished after {} ms; the device reported no error", waited.as_millis()));
        }
        if !paused && waited >= note {
            eprintln!("renderer retirement: still waiting for {what} after {:.0} s; the device reported no error", waited.as_secs_f64());
            note = waited + NOTE_EVERY;
        }
    }
}

type Health = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

#[derive(Default)]
struct State {
    sealed: bool,
    calls: usize,
    callbacks: usize,
    /// Receipts whose closure was dropped without a run: nothing can complete them.
    dropped: usize,
    failures: BTreeSet<String>,
    health: Vec<Health>,
}

#[derive(Default)]
pub struct Epoch {
    state: Mutex<State>,
    idle: Condvar,
}
impl Epoch {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn seal(&self) {
        self.lock().sealed = true;
    }
    pub(super) fn wait_for_calls(&self) {
        let s = self.lock();
        drop(self.idle.wait_while(s, |s| s.calls != 0).unwrap_or_else(|e| e.into_inner()));
    }
    // wgpu hands a finished submission's closures to whichever thread polls first and runs them after that
    // poll has released the device. When a concurrent poller (the store worker, a frame loop) takes a receipt,
    // this thread's waiting poll can return before the receipt runs, so it waits and goes on polling.
    pub(super) fn after_poll(&self, limit: Duration, poll: impl Fn() -> Result<(), String>) -> Result<(), String> {
        let start = Instant::now();
        let s = self.lock();
        let open = s.callbacks;
        let wait = open != 0 && s.sealed && s.calls == 0;
        drop(s);
        let waited = if wait {
            poll_until(&format!("{open} outgoing upload callbacks"), limit, |step| {
                let s = self.lock();
                let s = self.idle.wait_timeout_while(s, step, |s| s.callbacks != s.dropped).unwrap_or_else(|e| e.into_inner()).0;
                if s.callbacks == s.dropped { return Ok(true); }
                drop(s);
                poll().map(|()| false)
            })
        } else {
            Ok(())
        };
        let mut s = self.lock();
        if wait && s.callbacks == 0 {
            eprintln!("upload epoch: {open} outgoing upload callbacks confirmed {} ms after device poll (run by another poller)",
                start.elapsed().as_millis());
        }
        if !s.sealed || s.calls != 0 {
            s.failures.insert("upload admission still active".into());
        }
        if s.callbacks != 0 {
            let missing = s.callbacks;
            let cause = match (&waited, s.dropped) {
                (_, dropped @ 1..) => format!(" ({dropped} dropped without a run)"),
                (Err(e), _) => format!(" ({e})"),
                _ => String::new(),
            };
            s.failures.insert(format!("{missing} outgoing upload callbacks unconfirmed {} ms after device poll{cause}",
                start.elapsed().as_millis()));
        }
        let checks = s.health.clone();
        drop(s);
        for check in checks {
            if let Err(e) = check() { self.lock().failures.insert(e); }
        }
        let errors = self.lock().failures.clone();
        if errors.is_empty() { Ok(()) } else { Err(errors.into_iter().collect::<Vec<_>>().join("; ")) }
    }
}

#[derive(Clone, Default)]
pub struct Owner(pub(super) Option<Arc<Epoch>>);
impl Owner {
    pub fn same(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a,b),
            (None,None) => true,
            _ => false,
        }
    }
    pub fn closed(&self) -> bool {
        self.0.as_ref().is_some_and(|e| e.lock().sealed)
    }
    pub fn enter(&self) -> Result<Call<'_>, &'static str> {
        if let Some(e) = &self.0 {
            let mut s = e.lock();
            if s.sealed { return Err("retiring upload generation"); }
            s.calls += 1;
        }
        Ok(Call(self))
    }
    pub fn watch(&self, check: impl Fn() -> Result<(), String> + Send + Sync + 'static) -> Result<(), &'static str> {
        if let Some(e) = &self.0 {
            let mut s = e.lock();
            if s.sealed { return Err("retiring upload generation"); }
            s.health.push(Arc::new(check));
        }
        Ok(())
    }
    pub fn fail(&self, cause: String) {
        if let Some(e) = &self.0 { e.lock().failures.insert(cause); }
    }
}
/// The immutable proof service can outlive a scene. Its individual requests cannot.
pub struct ProofCall {
    epoch: Option<Arc<Epoch>>,
    completed: bool,
}
impl Owner {
    pub fn start_proof(&self) -> Option<ProofCall> {
        if let Some(epoch) = &self.0 {
            let mut s = epoch.lock();
            if s.sealed { return None; }
            s.calls += 1;
        }
        Some(ProofCall { epoch: self.0.clone(), completed: false })
    }
}
impl ProofCall {
    pub fn complete(mut self) { self.completed = true; }
}
impl Drop for ProofCall {
    fn drop(&mut self) {
        if let Some(epoch) = &self.epoch {
            let mut s = epoch.lock();
            if !self.completed { s.failures.insert("actor mip proof delivery or execution failed".into()); }
            s.calls -= 1;
            if s.calls == 0 { epoch.idle.notify_all(); }
        }
    }
}

pub struct Call<'a>(&'a Owner);
impl Call<'_> {
    /// Reserve before the submit or callback registration can enter the provider.
    pub fn callback(&self) -> Callback {
        if let Some(e) = &self.0.0 { e.lock().callbacks += 1; }
        Callback(self.0.clone())
    }
}
impl Drop for Call<'_> {
    fn drop(&mut self) {
        if let Some(e) = &self.0.0 {
            let mut s = e.lock();
            if std::thread::panicking() { s.failures.insert("upload operation unwound".into()); }
            s.calls -= 1;
            if s.calls == 0 { e.idle.notify_all(); }
        }
    }
}
// Only the actual device callback acknowledges this reservation. Dropping its closure
// or unwinding a submit leaves an outstanding receipt visible at the checked boundary.
pub struct Callback(Owner);
impl Callback {
    pub fn complete(mut self) {
        if let Some(e) = self.0.0.take() {
            let mut s = e.lock();
            s.callbacks -= 1;
            if s.callbacks == s.dropped { e.idle.notify_all(); }
        }
    }
}
impl Drop for Callback {
    fn drop(&mut self) {
        if let Some(e) = self.0.0.take() {
            let mut s = e.lock();
            s.dropped += 1;
            if s.callbacks == s.dropped { e.idle.notify_all(); }
        }
    }
}

#[cfg(test)]
#[path = "upload_epoch_tests.rs"]
mod tests;
