//! One long-lived worker reads item pictures before their first draw; only what waits undrawn is bounded and evicted.
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, OnceLock};

use crate::assets::Sheet;

/// Decoded bytes that may wait for their first draw; past it the oldest are dropped and read again when drawn.
const BUDGET: usize = 64 << 20;

pub(crate) type Reader = Box<dyn Fn(&str) -> Result<Vec<u8>, String> + Send>;

/// A `.sprite` is decoded by the worker; a `.dc6` keeps its bytes (its palette is chosen at the draw).
pub(crate) enum Picture {
    Sheet(Arc<Sheet>),
    Bytes(Vec<u8>),
}

impl Picture {
    fn size(&self) -> usize {
        match self {
            Picture::Sheet(s) => s.rgba.len(),
            Picture::Bytes(b) => b.len(),
        }
    }
}

#[derive(Default)]
struct State {
    queued: HashSet<String>,
    reading: Option<String>,
    done: HashMap<String, Picture>,
    failed: HashMap<String, String>,
    order: VecDeque<String>,
    bytes: usize,
}

pub(crate) enum Poll {
    Ready(Picture),
    Pending,
    Failed(String),
    Unqueued,
}

struct Shared {
    state: Mutex<State>,
    finished: Condvar,
    budget: usize,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn work(&self, jobs: mpsc::Receiver<String>, read: Reader, owners: std::sync::Weak<OnceLock<mpsc::Sender<String>>>) {
        for key in jobs {
            // A disconnected receiver still drains its backlog. Only handles own the send side.
            if owners.strong_count() == 0 {
                break;
            }
            {
                let mut state = self.lock();
                if !state.queued.remove(&key) {
                    continue; // a draw took it over
                }
                state.reading = Some(key.clone());
            }
            let picture = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let bytes = read(&key)?;
                if key.ends_with(".sprite") {
                    Sheet::decode(&key, &bytes).map(|s| Picture::Sheet(Arc::new(s)))
                } else {
                    Ok(Picture::Bytes(bytes))
                }
            }));
            let mut state = self.lock();
            state.reading = None;
            match picture {
                Ok(Ok(picture)) => {
                    state.failed.remove(&key);
                    state.bytes += picture.size();
                    state.order.push_back(key.clone());
                    state.done.insert(key, picture);
                    while state.bytes > self.budget {
                        let Some(oldest) = state.order.pop_front() else { break };
                        if let Some(dropped) = state.done.remove(&oldest) {
                            state.bytes -= dropped.size();
                        }
                    }
                }
                Ok(Err(err)) => {
                    state.failed.insert(key, err);
                }
                Err(_) => {
                    state.failed.insert(key, "item picture read panicked".into());
                }
            }
            self.finished.notify_all();
        }
    }
}

/// Shared handle; after the last clone drops, the worker finishes any active read and skips the queue.
#[derive(Clone)]
pub(crate) struct ReadAhead {
    shared: Arc<Shared>,
    jobs: Arc<OnceLock<mpsc::Sender<String>>>,
}

impl Default for ReadAhead {
    fn default() -> Self {
        Self::with_budget(BUDGET)
    }
}

impl ReadAhead {
    pub(crate) fn with_budget(budget: usize) -> Self {
        let shared = Arc::new(Shared { state: Mutex::default(), finished: Condvar::new(), budget });
        ReadAhead { shared, jobs: Arc::default() }
    }

    fn ensure_worker(&self, reader: impl FnOnce() -> Option<Reader>) -> Option<&mpsc::Sender<String>> {
        if let Some(jobs) = self.jobs.get() {
            return Some(jobs);
        }
        let read = reader()?;
        let (tx, rx) = mpsc::channel();
        let shared = self.shared.clone();
        let owners = Arc::downgrade(&self.jobs);
        match std::thread::Builder::new().name("ui item read-ahead".into()).spawn(move || shared.work(rx, read, owners)) {
            Ok(_) => {
                let _ = self.jobs.set(tx);
                self.jobs.get()
            }
            Err(e) => {
                eprintln!("906 ui WARNING item read-ahead thread: {e}");
                None
            }
        }
    }

    /// Queues new keys; `reader` makes the worker's file reader once, None where files cannot be read off thread.
    pub(crate) fn request(&self, keys: Vec<String>, reader: impl FnOnce() -> Option<Reader>) {
        if keys.is_empty() {
            return;
        }
        let Some(jobs) = self.ensure_worker(reader) else { return };
        let mut state = self.shared.lock();
        for key in keys {
            if state.done.contains_key(&key)
                || state.failed.contains_key(&key)
                || state.reading.as_ref() == Some(&key)
                || !state.queued.insert(key.clone())
            {
                continue;
            }
            let _ = jobs.send(key);
        }
    }

    pub(crate) fn poll_or_request(&self, key: &str, reader: impl FnOnce() -> Option<Reader>) -> Poll {
        {
            let mut state = self.shared.lock();
            if let Some(picture) = state.done.remove(key) {
                state.bytes -= picture.size();
                state.order.retain(|k| k != key);
                return Poll::Ready(picture);
            }
            if let Some(err) = state.failed.remove(key) {
                return Poll::Failed(err);
            }
            if state.queued.contains(key) || state.reading.as_deref() == Some(key) {
                return Poll::Pending;
            }
        }
        let Some(jobs) = self.ensure_worker(reader) else { return Poll::Unqueued };
        let mut state = self.shared.lock();
        if let Some(picture) = state.done.remove(key) {
            state.bytes -= picture.size();
            state.order.retain(|k| k != key);
            return Poll::Ready(picture);
        }
        if let Some(err) = state.failed.remove(key) {
            return Poll::Failed(err);
        }
        if state.queued.contains(key) || state.reading.as_deref() == Some(key) {
            return Poll::Pending;
        }
        let owned = key.to_owned();
        state.queued.insert(owned.clone());
        let _ = jobs.send(owned);
        Poll::Pending
    }

    /// Hands over `key` for a draw, waiting if it is being read; None (and unqueued) means the caller reads it.
    pub(crate) fn take(&self, key: &str) -> Option<Picture> {
        let mut state = self.shared.lock();
        loop {
            if let Some(picture) = state.done.remove(key) {
                state.bytes -= picture.size();
                state.order.retain(|k| k != key);
                return Some(picture);
            }
            if state.queued.remove(key) || state.reading.as_deref() != Some(key) {
                return None;
            }
            state = self.shared.finished.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    #[cfg(test)]
    pub(crate) fn wait_idle(&self) {
        let state = self.shared.lock();
        let _idle = self.shared.finished.wait_while(state, |s| !s.queued.is_empty() || s.reading.is_some()).unwrap_or_else(|e| e.into_inner());
    }

    #[cfg(test)]
    pub(crate) fn waiting(&self) -> (Vec<String>, usize) {
        let state = self.shared.lock();
        (state.order.iter().cloned().collect(), state.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader that reports each key it reads and then waits to be let through; a `.dc6` is eight bytes.
    fn held_reader() -> (Reader, mpsc::Receiver<String>, mpsc::Sender<()>) {
        let (reads_tx, reads) = mpsc::channel();
        let (release, held) = mpsc::channel::<()>();
        let read: Reader = Box::new(move |key| {
            reads_tx.send(key.to_string()).unwrap();
            let _ = held.recv();
            Ok(vec![0; 8])
        });
        (read, reads, release)
    }

    fn keys(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| format!("{n}.dc6")).collect()
    }

    #[test]
    fn a_picture_is_read_once_however_often_it_is_asked_for() {
        let ahead = ReadAhead::default();
        let (read, reads, release) = held_reader();
        ahead.request(keys(&["a", "b"]), || Some(read));
        assert_eq!(reads.recv().unwrap(), "a.dc6");
        ahead.request(keys(&["a", "b"]), || None);
        assert!(ahead.take("b.dc6").is_none(), "queued: the draw reads it itself");
        let waiter = std::thread::spawn({
            let ahead = ahead.clone();
            move || ahead.take("a.dc6").map(|p| p.size())
        });
        release.send(()).unwrap();
        assert_eq!(waiter.join().unwrap(), Some(8), "being read: the draw waits for it");
        ahead.wait_idle();
        assert!(reads.try_recv().is_err(), "neither was read a second time");
    }

    #[test]
    fn dropping_the_last_handle_cancels_only_queued_reads() {
        use std::time::Duration;
        let timeout = Duration::from_secs(5);
        let first = ReadAhead::default();
        let last = first.clone();
        let (read, reads, release) = held_reader();
        first.request(keys(&["a", "b", "c"]), || Some(read));
        assert_eq!(reads.recv_timeout(timeout).unwrap(), "a.dc6");
        drop(first);
        release.send(()).unwrap();
        assert_eq!(reads.recv_timeout(timeout).unwrap(), "b.dc6");
        drop(last);
        release.send(()).unwrap();
        assert_eq!(reads.recv_timeout(timeout), Err(mpsc::RecvTimeoutError::Disconnected));
    }

    #[test]
    fn what_waits_undrawn_stays_within_the_budget_dropping_the_oldest() {
        let ahead = ReadAhead::with_budget(20);
        ahead.request(keys(&["a", "b", "c"]), || Some(Box::new(|_: &str| Ok(vec![0u8; 8])) as Reader));
        ahead.wait_idle();
        assert_eq!(ahead.waiting(), (keys(&["b", "c"]), 16));
        assert!(ahead.take("a.dc6").is_none());
        assert!(ahead.take("c.dc6").is_some());
        assert_eq!(ahead.waiting(), (keys(&["b"]), 8));
    }

    #[test]
    fn an_unreadable_picture_is_left_to_the_draw() {
        let ahead = ReadAhead::default();
        let bad: Reader = Box::new(|key| if key == "p.sprite" { panic!("bad file") } else { Err("gone".into()) });
        ahead.request(vec!["p.sprite".into(), "g.dc6".into()], || Some(bad));
        ahead.wait_idle();
        assert!(ahead.take("p.sprite").is_none() && ahead.take("g.dc6").is_none());
    }

    #[test]
    fn poll_or_request_never_blocks_and_reports_ready_or_failed() {
        let ahead = ReadAhead::default();
        let (read, reads, release) = held_reader();
        assert!(matches!(ahead.poll_or_request("a.dc6", || Some(read)), Poll::Pending));
        assert_eq!(reads.recv().unwrap(), "a.dc6");
        assert!(matches!(ahead.poll_or_request("a.dc6", || None), Poll::Pending));
        release.send(()).unwrap();
        ahead.wait_idle();
        assert!(matches!(ahead.poll_or_request("a.dc6", || None), Poll::Ready(Picture::Bytes(b)) if b.len() == 8));
        assert!(matches!(ReadAhead::default().poll_or_request("x.dc6", || None), Poll::Unqueued));

        let failing = ReadAhead::default();
        assert!(matches!(failing.poll_or_request("missing.sprite", || Some(Box::new(|_: &str| Err("gone".into())) as Reader)), Poll::Pending));
        failing.wait_idle();
        assert!(matches!(failing.poll_or_request("missing.sprite", || None), Poll::Failed(e) if e == "gone"));
    }
}
