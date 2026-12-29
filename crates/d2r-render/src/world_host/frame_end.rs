//! The end of a frame on the submit thread: its last segments, the UI and the present follow there while the
//! window thread starts the next frame. At most one frame is pending.
//!
//! - [`wait`] is the one wait for it, callable from anywhere: before a swap chain or window-mode change, and from
//!   [`before_queue_use`], which a host installs in wgpu so that no direct queue use of the next frame overtakes
//!   the pending one. Only threads marked with [`Lane`] are held back.
//! - A worker that dies drops its [`Ticket`], which fails the gate, so no wait can hang on it.
use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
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

static PENDING_SEQ: AtomicU64 = AtomicU64::new(0);
static NEXT_SEQ: AtomicU64 = AtomicU64::new(1);
static GATE: Mutex<Option<(u64, Arc<Gate>)>> = Mutex::new(None);
/// Waits of [`before_queue_use`] so far, and their time.
static GUARD_WAITS: AtomicU64 = AtomicU64::new(0);
static GUARD_NS: AtomicU64 = AtomicU64::new(0);

/// Allocates a non-zero monotonic frame sequence number, skipping `0` and `u64::MAX`.
pub(crate) fn next_frame_seq() -> u64 {
    loop {
        let seq = NEXT_SEQ.fetch_add(1, Ordering::Relaxed);
        if seq != 0 && seq != u64::MAX {
            return seq;
        }
    }
}

thread_local! {
    static LANE_SEQ: Cell<u64> = const { Cell::new(0) };
}

/// Marks the calling thread as recording for a frame while it lives.
pub struct Lane {
    prev: u64,
    _not_send: std::marker::PhantomData<*const ()>,
}

impl Lane {
    pub fn enter() -> Self {
        Self::enter_raw(u64::MAX)
    }

    pub fn enter_frame(seq: u64) -> Self {
        debug_assert!(seq != 0 && seq != u64::MAX);
        Self::enter_raw(seq)
    }

    fn enter_raw(seq: u64) -> Self {
        let prev = LANE_SEQ.replace(seq);
        Self { prev, _not_send: std::marker::PhantomData }
    }
}

impl Drop for Lane {
    fn drop(&mut self) {
        LANE_SEQ.set(self.prev);
    }
}

/// The submit thread's side of a pending frame; dropped unfinished it fails the gate.
pub(super) struct Ticket {
    gate: Option<Arc<Gate>>,
    seq: u64,
}

impl Ticket {
    /// A new pending frame with a freshly allocated sequence number.
    pub(super) fn open() -> Self {
        Self::open_for(next_frame_seq())
    }

    /// A new pending frame bound to `seq` so same-frame workers never block on their own handover.
    pub(super) fn open_for(seq: u64) -> Self {
        debug_assert!(seq != 0 && seq != u64::MAX);
        let gate = Arc::new(Gate { state: Mutex::new(State::Pending), done: Condvar::new() });
        *GATE.lock().unwrap_or_else(|p| p.into_inner()) = Some((seq, gate.clone()));
        PENDING_SEQ.store(seq, Ordering::Release);
        Self { gate: Some(gate), seq }
    }

    pub(super) fn finish(mut self, ended: Ended) {
        self.close(State::Ended(ended));
    }

    fn close(&mut self, state: State) {
        if let Some(gate) = self.gate.take() {
            let _ = PENDING_SEQ.compare_exchange(self.seq, 0, Ordering::Release, Ordering::Relaxed);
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
    if PENDING_SEQ.load(Ordering::Acquire) != 0 {
        let gate = GATE.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(|(_, g)| g.clone());
        let _ = gate.map(|g| g.wait());
    }
}

/// The result of the handed-over frame, once: waits for it. `None` without one.
pub(super) fn take() -> Option<Result<Ended, String>> {
    let gate = GATE.lock().unwrap_or_else(|p| p.into_inner()).take().map(|(_, g)| g);
    gate.map(|g| g.wait())
}

/// Before a direct queue write or submit (installed by the host): on a [`Lane`] thread, waits for any earlier pending frame.
pub fn before_queue_use() {
    let lane_seq = LANE_SEQ.get();
    if lane_seq == 0 {
        return;
    }
    let pending = PENDING_SEQ.load(Ordering::Acquire);
    if pending == 0 || lane_seq <= pending {
        return;
    }
    let t0 = Instant::now();
    let mut waited = false;
    loop {
        let pending = PENDING_SEQ.load(Ordering::Acquire);
        if pending == 0 || lane_seq <= pending {
            break;
        }
        let gate = {
            let guard = GATE.lock().unwrap_or_else(|p| p.into_inner());
            match guard.as_ref() {
                Some((seq, g)) if *seq != 0 && lane_seq > *seq => Some(g.clone()),
                _ => None,
            }
        };
        let Some(gate) = gate else { break };
        let _ = gate.wait();
        waited = true;
    }
    if waited {
        GUARD_NS.fetch_add(t0.elapsed().as_nanos() as u64, Ordering::Relaxed);
        let n = GUARD_WAITS.fetch_add(1, Ordering::Relaxed);
        if trace_on() && n % 97 == 0 {
            println!("906 frame end: direct queue use waited {} us on {:?}\n{}", t0.elapsed().as_micros(), std::thread::current().name(), std::backtrace::Backtrace::force_capture());
        }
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

    #[test]
    fn lane_with_same_frame_seq_does_not_block_on_own_ticket_but_next_frame_seq_waits() {
        let _turn = TEST_TURN.lock().unwrap_or_else(|p| p.into_inner());
        let _ = take();

        let seq1 = next_frame_seq();
        let seq2 = next_frame_seq();
        assert!(seq1 > 0 && seq2 > seq1 && seq2 < u64::MAX);

        let ticket = Ticket::open_for(seq1);

        let (same_tx, same_rx) = std::sync::mpsc::channel();
        let same = std::thread::spawn(move || {
            let _frame_lane = Lane::enter_frame(seq1);
            {
                let _nested = Lane::enter();
            }
            before_queue_use();
            same_tx.send(()).unwrap();
        });
        same_rx.recv_timeout(Duration::from_secs(1)).expect("same-frame lane must not block on its own ticket");
        same.join().unwrap();

        let (began_tx, began_rx) = std::sync::mpsc::channel();
        let (next_tx, next_rx) = std::sync::mpsc::channel();
        let next = std::thread::spawn(move || {
            let _frame_lane = Lane::enter_frame(seq2);
            began_tx.send(()).unwrap();
            before_queue_use();
            next_tx.send(()).unwrap();
        });
        began_rx.recv().unwrap();
        assert!(next_rx.recv_timeout(Duration::from_millis(50)).is_err(), "next-frame lane must wait on earlier pending ticket");

        ticket.finish(ended(2.25));
        next_rx.recv_timeout(Duration::from_secs(1)).expect("next-frame lane unblocks once earlier ticket finishes");
        next.join().unwrap();
        assert_eq!(take().unwrap().unwrap().after_ms, 2.25);
        assert!(take().is_none());
    }
}
