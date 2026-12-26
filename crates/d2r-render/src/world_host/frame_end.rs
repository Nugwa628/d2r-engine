//! The end of a frame on the submit thread: its last segments, the UI and the present follow there while the
//! window thread starts the next frame. At most one frame is pending.
//!
//! - [`wait`] is the one wait for it, callable from anywhere: before a swap chain or window-mode change, and from
//!   [`before_queue_use`], which a host installs in wgpu so that no direct queue use of the next frame overtakes
//!   the pending one. Only threads marked with [`Lane`] are held back.
//! - A worker that dies drops its [`Ticket`], which fails the gate, so no wait can hang on it.
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// What the submit thread runs after the frame's last segment (the present).
pub type After = Box<dyn FnOnce(&wgpu::Queue) + Send>;

/// A frame whose last segment is submitted and whose [`After`] has run.
#[derive(Clone)]
pub struct Ended {
    pub index: Option<wgpu::SubmissionIndex>,
    pub timing: crate::map_binder::FinishTiming,
    pub after_ms: f32,
}

enum State {
    Pending,
    Ended(Ended),
    Failed,
}

struct Gate {
    state: Mutex<State>,
    done: Condvar,
}

impl Gate {
    fn set(&self, state: State) {
        *self.state.lock().unwrap_or_else(|p| p.into_inner()) = state;
        self.done.notify_all();
    }
    fn wait(&self) -> Result<Ended, String> {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            match &*state {
                State::Ended(e) => return Ok(e.clone()),
                State::Failed => return Err("the submit thread ended before the frame was presented".into()),
                State::Pending => {}
            }
            state = if cfg!(windows) {
                let (s, timeout) = self.done.wait_timeout(state, Duration::from_millis(1)).unwrap_or_else(|p| p.into_inner());
                if timeout.timed_out() {
                    drop(s);
                    serve_sent_messages();
                    self.state.lock().unwrap_or_else(|p| p.into_inner())
                } else {
                    s
                }
            } else {
                self.done.wait(state).unwrap_or_else(|p| p.into_inner())
            };
        }
    }
}

/// DXGI may send the window a message while another thread presents; the window thread answers it while it waits.
#[cfg(windows)]
fn serve_sent_messages() {
    #[repr(C)]
    struct Msg {
        hwnd: *mut std::ffi::c_void,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: [i32; 2],
        private: u32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn PeekMessageW(msg: *mut Msg, hwnd: *mut std::ffi::c_void, min: u32, max: u32, remove: u32) -> i32;
    }
    const PM_NOREMOVE_QS_SENDMESSAGE: u32 = 0x0040 << 16;
    let mut msg = std::mem::MaybeUninit::<Msg>::zeroed();
    // SAFETY: `msg` is a writable MSG; PM_NOREMOVE leaves every posted message in the queue.
    unsafe { PeekMessageW(msg.as_mut_ptr(), std::ptr::null_mut(), 0, 0, PM_NOREMOVE_QS_SENDMESSAGE) };
}
#[cfg(not(windows))]
fn serve_sent_messages() {}

static PENDING: AtomicBool = AtomicBool::new(false);
static GATE: Mutex<Option<Arc<Gate>>> = Mutex::new(None);
/// Waits of [`before_queue_use`] so far, and their time.
static GUARD_WAITS: AtomicU64 = AtomicU64::new(0);
static GUARD_NS: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static LANE: Cell<u32> = const { Cell::new(0) };
}

/// Marks the calling thread as recording for the next frame while it lives.
pub struct Lane(std::marker::PhantomData<*const ()>);

impl Lane {
    pub fn enter() -> Self {
        LANE.set(LANE.get() + 1);
        Self(std::marker::PhantomData)
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        LANE.set(LANE.get() - 1);
    }
}

/// The submit thread's side of a pending frame; dropped unfinished it fails the gate.
pub(super) struct Ticket(Option<Arc<Gate>>);

impl Ticket {
    /// A new pending frame.
    pub(super) fn open() -> Self {
        let gate = Arc::new(Gate { state: Mutex::new(State::Pending), done: Condvar::new() });
        *GATE.lock().unwrap_or_else(|p| p.into_inner()) = Some(gate.clone());
        PENDING.store(true, Ordering::Release);
        Self(Some(gate))
    }
    pub(super) fn finish(mut self, ended: Ended) {
        self.close(State::Ended(ended));
    }
    fn close(&mut self, state: State) {
        if let Some(gate) = self.0.take() {
            PENDING.store(false, Ordering::Release);
            gate.set(state);
        }
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.close(State::Failed);
    }
}

/// Waits until the pending frame is submitted and presented. Its result stays for [`take`].
pub fn wait() {
    if PENDING.load(Ordering::Acquire) {
        let gate = GATE.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let _ = gate.map(|g| g.wait());
    }
}

/// The result of the handed-over frame, once: waits for it. `None` without one.
pub(super) fn take() -> Option<Result<Ended, String>> {
    let gate = GATE.lock().unwrap_or_else(|p| p.into_inner()).take();
    gate.map(|g| g.wait())
}

/// Before a direct queue write or submit (installed by the host): on a [`Lane`] thread, [`wait`]s for the pending frame.
pub fn before_queue_use() {
    if !PENDING.load(Ordering::Acquire) || LANE.get() == 0 {
        return;
    }
    let t0 = Instant::now();
    wait();
    GUARD_NS.fetch_add(t0.elapsed().as_nanos() as u64, Ordering::Relaxed);
    let n = GUARD_WAITS.fetch_add(1, Ordering::Relaxed);
    if trace_on() && n % 97 == 0 {
        println!("906 frame end: direct queue use waited {} us on {:?}\n{}", t0.elapsed().as_micros(), std::thread::current().name(), std::backtrace::Backtrace::force_capture());
    }
}

/// `D2R_FRAME_END_TRACE=1`: every 97th waiting direct queue use with its call stack.
fn trace_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_FRAME_END_TRACE").is_ok_and(|v| v.trim() == "1"))
}

/// (waits, ms) of [`before_queue_use`] so far.
pub fn guard_stats() -> (u64, f64) {
    (GUARD_WAITS.load(Ordering::Relaxed), GUARD_NS.load(Ordering::Relaxed) as f64 / 1e6)
}

/// The pending frame is process-wide: its tests take turns.
#[cfg(test)]
pub(super) static TEST_TURN: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn ended(after_ms: f32) -> Ended {
        Ended { index: None, timing: Default::default(), after_ms }
    }

    #[test]
    fn only_marked_threads_wait_and_a_lost_submit_thread_fails_the_wait() {
        let _turn = TEST_TURN.lock().unwrap_or_else(|p| p.into_inner());
        assert!(take().is_none());
        before_queue_use();

        let ticket = Ticket::open();
        before_queue_use(); // Unmarked: returns while the frame is pending.
        let (began_tx, began) = std::sync::mpsc::channel();
        let (passed_tx, passed) = std::sync::mpsc::channel();
        let lane = std::thread::spawn(move || {
            let _lane = Lane::enter();
            began_tx.send(()).unwrap();
            before_queue_use();
            passed_tx.send(()).unwrap();
        });
        began.recv().unwrap();
        assert!(passed.recv_timeout(Duration::from_millis(50)).is_err(), "a marked thread waits for the pending frame");
        ticket.finish(ended(1.5));
        lane.join().unwrap();
        passed.recv().unwrap();
        wait(); // Keeps the result.
        assert_eq!(take().unwrap().unwrap().after_ms, 1.5);
        assert!(take().is_none());

        let ticket = Ticket::open();
        let lost = std::thread::spawn(move || {
            let _ticket = ticket;
            std::panic::resume_unwind(Box::new("submit thread lost"));
        });
        assert!(lost.join().is_err());
        wait();
        assert!(take().unwrap().is_err());
    }
}
