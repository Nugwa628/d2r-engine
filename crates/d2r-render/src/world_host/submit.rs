//! submit (arrow; frame-thread item: `queue.submit` is about 3.0-3.5 ms of the
//! frame thread at 4K, while the GPU span is about 5.6 ms, so the viewer is CPU-bound on the frame thread).
//!
//! AUTHORED host change: segments are submitted early and in order, on a submitter thread.
//! - Before: the frame's segments (shadow, terrain + Standard, grass + reflections, foliage,
//!   particles) were finished on the finisher threads and collected at the end of the frame.
//!   The frame thread then submitted them in one `queue.submit`, together with the display segment.
//! - Now: the finisher threads hand each finished segment to one submitter thread. It submits
//!   every segment as soon as all earlier segments are submitted (recording order = submission
//!   order on the one queue). The cost of those submits overlaps the recording of later segments.
//! - [`SegmentQueue::collect`] waits until every pushed segment is submitted and returns no
//!   command buffers. The caller's own `queue.submit` then carries only what it adds itself.
//!
//! Ordering (static audit; GPU A/B pending):
//! - GPU order of the segments is unchanged: one queue, submission order = recording order.
//! - Difference: a `queue.write_buffer` issued after segment j has been submitted lands after j.
//!   Before, every write of the frame landed before segment 0.
//!   - So a write issued after j's commands were recorded, for data j reads, would now reach j
//!     one frame late. That is a record-before-write pattern.
//!   - Conversely, a write meant for a later segment can no longer overwrite what an earlier
//!     segment reads.
//! - The NR-on path (nrorder `submit_before_present`) already submits segments 0-4 before the
//!   display-chain writes.
//!
//! `D2R_SEGMENT_SUBMIT=0` = the former single submit at the frame end, through [`b9::Finisher`].
use crate::map_binder as b9;
use std::collections::BTreeMap;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;
use crate::timeline as tl;
use super::frame_end::{After, Ended, Ticket};

/// True unless `D2R_SEGMENT_SUBMIT=0` (feature ON by default, off switch).
pub fn enabled() -> bool {
    std::env::var("D2R_SEGMENT_SUBMIT").map(|v| v.trim() != "0").unwrap_or(true)
}

#[path = "submit_observation.rs"]
pub(super) mod observation;
use observation::{Run, WorkerScope};

type FinishJob = (u64, Instant, wgpu::CommandEncoder, usize, u64);

enum Msg {
    Observe(mpsc::Sender<Run>),
    FinisherFailed,
    Empty(u64),
    Done(u64, wgpu::CommandBuffer, b9::FinishTiming, (u64, usize)), // + (frame, segment tag) (timeline)
    /// Reply once every segment with a sequence number below the target has been submitted.
    Flush(u64, mpsc::Sender<b9::FinishTiming>),
    /// Once every segment below the target has been submitted: run the closure, then finish the ticket.
    End(u64, Option<After>, Ticket),
}

/// The submitter's ordering state (pure, for tests): finished segments wait here until every
/// earlier one has been handed out.
pub struct InOrder<T> {
    next: u64,
    ready: BTreeMap<u64, T>,
}
impl<T> Default for InOrder<T> {
    fn default() -> Self {
        Self { next: 0, ready: BTreeMap::new() }
    }
}
impl<T> InOrder<T> {
    /// Adds finished segment `seq`; returns the run of consecutive segments that can be submitted now.
    pub fn add(&mut self, seq: u64, item: T) -> Vec<T> {
        self.ready.insert(seq, item);
        let mut out = Vec::new();
        while let Some(t) = self.ready.remove(&self.next) {
            out.push(t);
            self.next += 1;
        }
        out
    }
    /// Sequence number of the first segment not handed out yet.
    pub fn next(&self) -> u64 {
        self.next
    }
}

struct Early {
    failures: b9::WorkerFailures,
    observing: Option<Arc<WorkerScope>>,
    jobs: Option<mpsc::Sender<FinishJob>>,
    to_submitter: Option<mpsc::Sender<Msg>>,
    threads: Vec<std::thread::JoinHandle<()>>,
    submitter: Option<std::thread::JoinHandle<()>>,
    /// Threads from this index on are the extra finishers.
    base: usize,
    next: u64,
    /// `next` at the start of the frame (segment index = next - frame_base - tagged).
    frame_base: u64,
    /// Segments of this frame pushed with an explicit trace tag (`push_tag`).
    tagged: u64,
}

enum Inner {
    Former(b9::Finisher),
    Early(Early),
}

/// The frame-trace slot of segment `idx` of a frame (4 = particles and later).
/// Tags 5 and 6 are the segment-1 parts 1a / 1b (`push_tag`).
fn fin_slot(idx: usize) -> crate::frame_trace::Slot {
    use crate::frame_trace::Slot;
    match idx {
        TAG_SEG1A => Slot::FinSeg1aNs,
        TAG_SEG1B => Slot::FinSeg1bNs,
        TAG_SEG1B2 => Slot::FinSeg1b2Ns,
        TAG_SEG2A => Slot::FinSeg2aNs,
        TAG_SEG1A0 | TAG_SEG1A0P => Slot::FinSeg1a0Ns,
        TAG_SEG1A1 => Slot::FinSeg1a1Ns,
        TAG_UPLOAD | TAG_BELT => Slot::FinUploadNs,
        TAG_DISPLAY | TAG_UI => Slot::FinDisplayNs,
        TAG_SMAA => Slot::FinSmaaNs,
        TAG_HAIR | TAG_PARTICLES => Slot::FinSeg4Ns,
        i => [Slot::FinSeg0Ns, Slot::FinSeg1Ns, Slot::FinSeg2Ns, Slot::FinSeg3Ns, Slot::FinSeg4Ns][i.min(4)],
    }
}
/// True unless `D2R_SPLIT_SEG=0`. Segment 1 (terrain + Standard props
/// pass) is split into three encoders at two Standard-pass boundaries (Load / Store), so its `finish` runs on three
/// finisher threads; same commands, same order, one queue.
pub fn split_seg() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_SPLIT_SEG").map_or(true, |v| v.trim() != "0"))
}
/// Trace tag of segment part 1a (terrain + Standard models + AlphaThreshold).
pub const TAG_SEG1A: usize = 5;
/// Trace tag of segment part 1b (foliage key 4, or key 4 + key 1 without the
/// foliage split).
pub const TAG_SEG1B: usize = 6;
/// Trace tag of segment part 1b2 (foliage key 1, with the foliage split).
pub const TAG_SEG1B2: usize = 7;
/// True unless `D2R_SPLIT_FOLIAGE=0`. With the segment split on, the
/// foliage key 4 and key 1 commands go into two encoders (finished on two threads); same draws, same order.
pub fn split_foliage() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_SPLIT_FOLIAGE").map_or(true, |v| v.trim() != "0"))
}

/// Trace tag of segment part 1a0 (AlphaThreshold prepass + terrain depth).
pub const TAG_SEG1A0: usize = 9;
/// True unless `D2R_SPLIT_SEG1A=0` (and only with the segment-1 split on). Part 1a is pushed in two
/// encoders at the existing boundary between the terrain pass and the Standard props pass (no new pass break), so
/// the terrain part and the Standard colour part finish on two finisher threads; same commands, same order, one
/// queue.
pub fn split_seg1a() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| split_seg() && std::env::var("D2R_SPLIT_SEG1A").map_or(true, |v| v.trim() != "0"))
}

/// Timing only: trace tag of an earlier part of segment part 1a0 (see [`seg1a0_parts`]).
pub const TAG_SEG1A0P: usize = 14;
/// Number of encoders the terrain depth prepass (part 1a0) is cut into, by Standard model draw count, so their
/// `finish` runs on several finisher threads; same draws, same order, depth Load / Store across the cuts, one queue.
/// `D2R_SEG1A0_PARTS=<n>` (1 = off, at most 8), default 4; needs the part-1a split. In-run A/B name `seg1a0parts`.
pub fn seg1a0_parts() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        if !split_seg1a() {
            return 1;
        }
        std::env::var("D2R_SEG1A0_PARTS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(4).clamp(1, 8)
    })
}
/// Trace tag of segment part 1a1 (first half of the Standard model draws).
pub const TAG_SEG1A1: usize = 10;
/// Trace tag of the local hero's upload copy segment (the frame's first push).
pub const TAG_UPLOAD: usize = 11;
/// Timing only: trace tag of a frame-thread belt copy segment (`frame_upload::take_encoder`).
pub const TAG_BELT: usize = 15;
/// Trace tag of the display / SMAA / final segment.
pub const TAG_DISPLAY: usize = 12;
/// Trace tag of the SMAA / final segment.
pub const TAG_SMAA: usize = 13;
/// Trace tag of the host's UI segment ([`SegmentQueue::end`]).
pub const TAG_UI: usize = 16;
/// Trace tag of the hair / weighted transparency segment split ahead of late particles.
pub const TAG_HAIR: usize = 17;
/// Trace tag of the late particle segment ([`SegmentQueue::reserve`]).
pub const TAG_PARTICLES: usize = 18;
/// The display chain is pushed as segments of its own, so the frame's last encoder
/// (frame-end stamp, present copy, resolve) that the frame thread finishes is small, and the chain's finish runs on
/// finisher threads; same commands, same order, one queue. `D2R_SPLIT_FINAL`: 2 = display, then SMAA and final,
/// as two segments; 1 = one display-chain segment; 0 (default) = off: hold 18 measured both levels slower (in-run A/B:
/// 112.2 vs 114.1 and 109.7 vs 112.4 FPS), the collect then waits for the chain's finish instead. A/B name `display_split`.
pub fn split_final() -> u8 {
    static L: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *L.get_or_init(|| std::env::var("D2R_SPLIT_FINAL").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0).min(2))
}
/// Finisher threads beyond the base count (the frame now pushes up to 13 segments; the base
/// count follows 908-int5's "one per segment" of its 7). `D2R_FINISHERS=<n>`, default 0: hold 18 (parked without
/// a timed wake) measured 4 extra threads slower (102.5 vs 104.1, 112.2 vs 116.1 FPS); no segment waits for a thread
/// (fin_queue 0.03 ms). In-run A/B name `fin` parks them (base count only).
pub fn extra_finishers() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| std::env::var("D2R_FINISHERS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0).min(16))
}
static EXTRA_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// True only with `D2R_SPLIT_STANDARD=1` (and the part-1a split on). The Standard props pass ends
/// once at the middle of its model draws (by draw count) and resumes in a new encoder with Load / Store attachments,
/// so the two halves finish on two finisher threads; same draws, same order, one queue. Costs one render pass break
/// on the GPU.
pub fn split_standard() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| split_seg1a() && std::env::var("D2R_SPLIT_STANDARD").is_ok_and(|v| v.trim() == "1"))
}

/// Trace tag of segment part 2a (grass placement, visibility, lighting, Clutter).
pub const TAG_SEG2A: usize = 8;
/// True unless `D2R_SPLIT_SEG2=0`. Segment 2 is split after the grass and Clutter passes,
/// so the grass part and the ASSAO / PPR / water part finish on two finisher threads; same commands, same order,
/// one queue.
pub fn split_seg2() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_SPLIT_SEG2").map_or(true, |v| v.trim() != "0"))
}
/// True unless `D2R_PARTICLE_TILES=0`. The lit particles read the scene's 32 x 20 light
/// tiles (their own t4 / t5 / t8 filled by the same tiled writer) instead of one cell with every light.
pub fn particle_tiles() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PARTICLE_TILES").map_or(true, |v| v.trim() != "0"))
}
/// True unless `D2R_TILE_PLANES=0`. The light tiles of a point are bounded by its range
/// sphere against the tile boundary planes (`map_lights::tile_lights`), not only by the range box corners.
pub fn tile_planes() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_TILE_PLANES").map_or(true, |v| v.trim() != "0"))
}
/// perf sprint (timing A/B in one run): `D2R_PERF_AB=<name>:<n>` switches the named sprint cut (`early`, `seg2`,
/// `planes`; clientload: `seg1a`, `seg1a0parts`, `standard_body_instances`, `final`, `rows`, `pose`, `belt`, `display_split`, `fin`, `fpair`, `probe`, `atb`, `gruv`, `grasscb`; or `all`) off in every second block of `n` frames (frames `[0, n)` on, `[n, 2n)` off, ...). The image
/// is the same either way.
pub fn ab_off(name: &str, frame: u64) -> bool {
    static AB: std::sync::OnceLock<Option<(String, u64)>> = std::sync::OnceLock::new();
    AB.get_or_init(|| {
        let v = std::env::var("D2R_PERF_AB").ok()?;
        let (a, n) = v.split_once(':')?;
        let n = n.trim().parse::<u64>().ok().filter(|n| *n > 0)?;
        println!("906 perf A/B: cut '{}' alternates on / off every {n} frames (timing only)", a.trim());
        Some((a.trim().to_string(), n))
    })
    .as_ref()
    .is_some_and(|(a, n)| (a == name || a == "all") && (frame / n) % 2 == 1)
}

enum SubmitMode {
    Ordinary,
    Observed(mpsc::Sender<Run>),
    Stopped,
}

struct Submitter {
    queue: wgpu::Queue,
    order: InOrder<Option<wgpu::CommandBuffer>>,
    waiting: Vec<(u64, mpsc::Sender<b9::FinishTiming>)>,
    timing: b9::FinishTiming,
    tags: BTreeMap<u64, (u64, usize)>,
    index: Option<wgpu::SubmissionIndex>,
    ending: Option<(u64, Option<After>, Ticket)>,
}

impl Submitter {
    fn new(queue: wgpu::Queue) -> Self {
        Self {
            queue,
            order: InOrder::default(),
            waiting: Vec::new(),
            timing: b9::FinishTiming::default(),
            tags: BTreeMap::new(),
            index: None,
            ending: None,
        }
    }

    fn submit_run<const OBSERVE: bool>(
        &mut self,
        first: u64,
        run: Vec<Option<wgpu::CommandBuffer>>,
        fallback_frame: u64,
        observer: &mut Option<mpsc::Sender<Run>>,
    ) -> bool {
        if run.is_empty() {
            return true;
        }
        let last = self.order.next() - 1;
        let bufs: Vec<wgpu::CommandBuffer> = run.into_iter().flatten().collect();
        if !bufs.is_empty() {
            let (frame, last_tag) = self.tags.range(..=last).next_back().map_or((fallback_frame, -1), |(_, &(f, t))| (f, t as i64));
            let trace_start = Instant::now();
            tl::ev_at(frame, "submit_begin", bufs.len() as i64);
            let Some(index) = self.queue.submit(bufs) else { return false };
            self.index = Some(index.clone());
            tl::ev_at(frame, "submit_end", last_tag);
            if OBSERVE
                && let Some(sender) = observer.as_ref()
                && sender.send(Run { segments: first..self.order.next(), index }).is_err()
            {
                *observer = None;
            }
            crate::frame_trace::add_since(crate::frame_trace::Slot::SubmitEarlyNs, trace_start);
        }
        self.tags.retain(|s, _| *s > last);
        true
    }

    // One receive loop per mode. The ordinary specialization has no observer
    // branch or channel send on a submitted run. An arm changes mode in FIFO
    // order before its first job can finish. A flush keeps the ordering state.
    fn drive<const OBSERVE: bool>(
        &mut self, sub_rx: &mpsc::Receiver<Msg>, mut observer: Option<mpsc::Sender<Run>>,
    ) -> SubmitMode {
        while let Ok(m) = sub_rx.recv() {
            match m {
                Msg::FinisherFailed => return SubmitMode::Stopped,
                Msg::Observe(sender) => return SubmitMode::Observed(sender),
                Msg::Empty(seq) => {
                    let first = if OBSERVE { self.order.next() } else { 0 };
                    let run = self.order.add(seq, None);
                    if !self.submit_run::<OBSERVE>(first, run, 0, &mut observer) { return SubmitMode::Stopped; }
                }
                Msg::Done(seq, commands, t, (frame, idx)) => {
                    self.tags.insert(seq, (frame, idx));
                    self.timing.queue_ms = self.timing.queue_ms.max(t.queue_ms);
                    self.timing.wall_ms = self.timing.wall_ms.max(t.wall_ms);
                    self.timing.cycles = self.timing.cycles.max(t.cycles);
                    let first = if OBSERVE { self.order.next() } else { 0 };
                    let run = self.order.add(seq, Some(commands));
                    if !self.submit_run::<OBSERVE>(first, run, frame, &mut observer) { return SubmitMode::Stopped; }
                }
                Msg::Flush(target, reply) => self.waiting.push((target, reply)),
                Msg::End(target, after, ticket) => self.ending = Some((target, after, ticket)),
            }
            let next = self.order.next();
            if let Some((_, after, ticket)) = self.ending.take_if(|(target, ..)| *target <= next) {
                let t0 = Instant::now();
                if let Some(after) = after {
                    after(&self.queue);
                }
                let timing = std::mem::take(&mut self.timing);
                ticket.finish(Ended { index: self.index.clone(), timing, after_ms: t0.elapsed().as_secs_f32() * 1e3 });
            }
            if self.waiting.iter().any(|(t, _)| *t <= next) {
                if OBSERVE { drop(observer.take()); }
                for (_, reply) in self.waiting.extract_if(.., |(t, _)| *t <= next) {
                    let _ = reply.send(self.timing);
                }
                self.timing = b9::FinishTiming::default();
                if OBSERVE { return SubmitMode::Ordinary; }
            }
        }
        SubmitMode::Stopped
    }
}

/// A pre-allocated sequence slot on [`SegmentQueue`] that a worker fills via [`Self::submit`] or [`Self::skip`].
pub(crate) struct ReservedSegment {
    seq: u64,
    tag: usize,
    frame: u64,
    jobs: Option<mpsc::Sender<FinishJob>>,
    to_submitter: Option<mpsc::Sender<Msg>>,
}

impl ReservedSegment {
    pub(crate) fn seq(&self) -> u64 {
        self.seq
    }

    pub(crate) fn submit(mut self, encoder: wgpu::CommandEncoder) {
        let jobs = self.jobs.take();
        let to_submitter = self.to_submitter.take();
        tl::ev_at(self.frame, "push", self.tag as i64);
        if let Some(tx) = jobs {
            if tx.send((self.seq, Instant::now(), encoder, self.tag, self.frame)).is_err() {
                if let Some(sub) = to_submitter {
                    let _ = sub.send(Msg::FinisherFailed);
                }
            }
        }
    }

    pub(crate) fn skip(mut self) {
        let _ = self.jobs.take();
        if let Some(sub) = self.to_submitter.take() {
            let _ = sub.send(Msg::Empty(self.seq));
        }
    }
}

impl Drop for ReservedSegment {
    fn drop(&mut self) {
        let _ = self.jobs.take();
        if let Some(sub) = self.to_submitter.take() {
            let _ = sub.send(Msg::FinisherFailed);
        }
    }
}

/// Same calls as [`b9::Finisher`]: `push`, `collect`, `last_timing`.
pub struct SegmentQueue {
    inner: Inner,
    last: b9::FinishTiming,
    /// The first loss of a worker. No frame ends after it.
    failed: Option<String>,
}

impl SegmentQueue {
    /// `n` finisher threads; with the switch on, plus one submitter thread on `queue`.
    pub fn start(n: usize, queue: &wgpu::Queue) -> Self {
        Self::try_start(n, queue, Default::default()).expect("segment queue thread")
    }

    pub(crate) fn try_start(n: usize, queue: &wgpu::Queue, failures: b9::WorkerFailures) -> std::io::Result<Self> {
        let base = n;
        let n = n + extra_finishers();
        if !enabled() {
            println!("906 submit: OFF (D2R_SEGMENT_SUBMIT=0): one submit at the frame end");
            return Ok(Self { inner: Inner::Former(b9::Finisher::try_start(n, failures)?), last: b9::FinishTiming::default(), failed: None });
        }
        println!("906 submit: segments submitted early and in order on a submitter thread (D2R_SEGMENT_SUBMIT=0 off)");
        let (jobs_tx, jobs_rx) = mpsc::channel::<FinishJob>();
        let jobs_rx = Arc::new(Mutex::new(jobs_rx));
        let (sub_tx, sub_rx) = mpsc::channel::<Msg>();
        let mut pool = Early { failures, observing: None, jobs: Some(jobs_tx), to_submitter: Some(sub_tx.clone()), threads: Vec::with_capacity(n), submitter: None, base, next: 0, frame_base: 0, tagged: 0 };
        for i in 0..n {
                let (jobs, done) = (jobs_rx.clone(), sub_tx.clone());
                let wake = sub_tx.clone();
                let thread = std::thread::Builder::new()
                    .name(format!("906 finisher {i} (submit)"))
                    .spawn(move || b9::wake_collector(|| {
                        set_thread_priority_highest();
                        loop {
                            // An extra thread takes no job in an A/B off block.
                            // Parked without a timed wake (no scheduler load in the off block); unparked by
                            // `set_extra_off(false)` and by the queue's drop.
                            while i >= base && EXTRA_OFF.load(std::sync::atomic::Ordering::Acquire) {
                                std::thread::park();
                            }
                            let job = jobs.lock().ok().and_then(|j| j.recv().ok());
                            let Some((seq, pushed, enc, idx, frame)) = job else { break }; // draws HOOK; bundles HOOK: + frame
                            let _ = tl::hal_take(); // Drop hal time outside this finish
                            tl::ev_at(frame, "fin_begin", idx as i64);
                            let (t0, c0) = (Instant::now(), b9::thread_cycles());
                            let commands = enc.finish();
                            tl::ev_hal(frame, "fin_end", idx as i64, tl::hal_take());
                            crate::frame_trace::add_since(fin_slot(idx), t0);
                            let timing = b9::FinishTiming { queue_ms: (t0 - pushed).as_secs_f64() * 1e3, wall_ms: t0.elapsed().as_secs_f64() * 1e3, cycles: b9::thread_cycles() - c0 };
                            if done.send(Msg::Done(seq, commands, timing, (frame, idx))).is_err() {
                                break;
                            }
                        }
                    }, || { let _ = wake.send(Msg::FinisherFailed); }))?;
            pool.threads.push(thread);
        }
        let queue = queue.clone();
        let submitter = std::thread::Builder::new()
            .name("906 segment submitter (submit)".into())
            .spawn(move || {
                set_thread_priority_highest();
                let mut worker = Submitter::new(queue);
                let mut mode = SubmitMode::Ordinary;
                loop {
                    mode = match mode {
                        SubmitMode::Ordinary => worker.drive::<false>(&sub_rx, None),
                        SubmitMode::Observed(sender) => worker.drive::<true>(&sub_rx, Some(sender)),
                        SubmitMode::Stopped => break,
                    };
                }
            })?;
        pool.submitter = Some(submitter);
        Ok(Self { inner: Inner::Early(pool), last: b9::FinishTiming::default(), failed: None })
    }
    /// Finishes `encoder` (a completed segment) in the background; with the switch on it is also
    /// submitted as soon as every earlier segment is.
    pub fn push(&mut self, encoder: wgpu::CommandEncoder) {
        self.flush_belt();
        crate::weighted_frame::pushed(&encoder);
        match &mut self.inner {
            Inner::Former(f) => f.push(encoder),
            Inner::Early(e) => {
                if let Some(tx) = &e.jobs {
                    let idx = (e.next - e.frame_base - e.tagged) as usize;
                    tl::ev("push", idx as i64);
                    if tx.send((e.next, Instant::now(), encoder, idx, tl::frame())).is_ok() { // + frame
                        e.next += 1;
                    } else {
                        e.observing = None;
                        self.failed.get_or_insert_with(|| "the segment finishers stopped".into());
                    }
                }
            }
        }
    }
    /// As [`Self::push`] (same order, same submission), with an explicit frame-trace tag; the
    /// segment indices of later untagged pushes of the frame are not shifted by it.
    pub fn push_tag(&mut self, encoder: wgpu::CommandEncoder, tag: usize) {
        self.flush_belt();
        self.push_tag_raw(encoder, tag);
    }
    /// Reserves the next in-order sequence slot for an asynchronous encoder filled off the frame thread.
    pub(crate) fn reserve(&mut self, tag: usize) -> Result<ReservedSegment, String> {
        self.check()?;
        self.flush_belt();
        self.check()?;
        let Inner::Early(e) = &mut self.inner else {
            return Err("reserve: segments are not submitted early".into());
        };
        let jobs = e.jobs.clone().ok_or_else(|| "segment queue closed".to_string())?;
        let to_submitter = e.to_submitter.clone().ok_or_else(|| "segment queue closed".to_string())?;
        let seq = e.next;
        e.next += 1;
        e.tagged += 1;
        tl::ev("reserve", tag as i64);
        Ok(ReservedSegment {
            seq,
            tag,
            frame: tl::frame(),
            jobs: Some(jobs),
            to_submitter: Some(to_submitter),
        })
    }
    /// The frame-thread belt's copies staged since the last push (`frame_upload::take_encoder`), pushed as a
    /// segment of their own ahead of the next one.
    pub(crate) fn flush_belt(&mut self) {
        if let Some(e) = crate::frame_upload::take_encoder() {
            self.push_tag_raw(e, TAG_BELT);
        }
    }
    fn push_tag_raw(&mut self, encoder: wgpu::CommandEncoder, tag: usize) {
        crate::weighted_frame::pushed(&encoder);
        match &mut self.inner {
            Inner::Former(f) => f.push(encoder),
            Inner::Early(e) => {
                if let Some(tx) = &e.jobs {
                    tl::ev("push", tag as i64);
                    if tx.send((e.next, Instant::now(), encoder, tag, tl::frame())).is_ok() { // + frame
                        e.next += 1;
                        e.tagged += 1;
                    } else {
                        e.observing = None;
                        self.failed.get_or_insert_with(|| "the segment finishers stopped".into());
                    }
                }
            }
        }
    }
    /// Former: every pushed segment's command buffer, in push order (blocks until finished).
    /// Early: blocks until every pushed segment has been submitted; returns no command buffers.
    pub fn collect(&mut self) -> Vec<wgpu::CommandBuffer> {
        self.collect_checked().expect("segment queue could not complete its frame")
    }

    pub(crate) fn collect_checked(&mut self) -> Result<Vec<wgpu::CommandBuffer>, String> {
        // Writes after the collect go to `queue.write_buffer` (they land before the caller's own submit).
        self.flush_belt();
        crate::frame_upload::pause();
        self.check()?;
        let collected = self.collect_inner();
        self.note(collected)
    }

    /// The failure that ended this queue's work, if any.
    pub(crate) fn check(&self) -> Result<(), String> {
        self.failed.clone().map_or(Ok(()), Err)
    }

    /// Keeps the first failure for [`Self::check`].
    pub(crate) fn note<T>(&mut self, result: Result<T, String>) -> Result<T, String> {
        result.map_err(|e| self.failed.get_or_insert(e).clone())
    }

    fn collect_inner(&mut self) -> Result<Vec<wgpu::CommandBuffer>, String> {
        match &mut self.inner {
            Inner::Former(f) => {
                let c = f.collect_checked()?;
                self.last = f.last_timing();
                Ok(c)
            }
            Inner::Early(e) => {
                tl::ev("collect_begin", (e.next - e.frame_base) as i64);
                let (tx, rx) = mpsc::channel();
                e.observing = None;
                e.frame_base = e.next;
                e.tagged = 0;
                let sender = e.to_submitter.as_ref().ok_or("segment queue closed")?;
                sender.send(Msg::Flush(e.next, tx)).map_err(|_| "segment submitter exited before flush")?;
                self.last = rx.recv().map_err(|_| "segment submitter exited during flush")?;
                tl::ev("collect_end", 0);
                Ok(Vec::new())
            }
        }
    }
    /// Whether segments are submitted on the submit thread ([`Self::end`] needs it) and none of its workers is lost.
    pub fn early(&self) -> bool {
        matches!(self.inner, Inner::Early(_)) && self.failed.is_none()
    }
    /// Ends the frame without waiting for its segments: once they are submitted, the submit thread runs `after` and
    /// finishes the pending frame ([`super::frame_end`]).
    pub(crate) fn end(&mut self, after: Option<After>) -> Result<(), String> {
        self.end_for(super::frame_end::next_frame_seq(), after)
    }

    /// As [`Self::end`], binding the frame-end ticket to `frame_seq`.
    pub(crate) fn end_for(&mut self, frame_seq: u64, after: Option<After>) -> Result<(), String> {
        self.flush_belt();
        crate::frame_upload::pause();
        self.check()?;
        let ended = self.end_inner(frame_seq, after);
        self.note(ended)
    }

    fn end_inner(&mut self, frame_seq: u64, after: Option<After>) -> Result<(), String> {
        let Inner::Early(e) = &mut self.inner else { return Err("frame end: segments are not submitted early".into()) };
        e.observing = None;
        e.frame_base = e.next;
        e.tagged = 0;
        let sender = e.to_submitter.as_ref().ok_or("segment queue closed")?;
        sender.send(Msg::End(e.next, after, Ticket::open_for(frame_seq))).map_err(|_| "segment submitter exited before the frame end".to_string())
    }
    /// The timing of a frame ended with [`Self::end`].
    pub(crate) fn set_last_timing(&mut self, timing: b9::FinishTiming) {
        self.last = timing;
    }
    /// True parks the extra finisher threads (in-run A/B off block); false
    /// wakes them.
    pub fn set_extra_off(&self, off: bool) {
        let was = EXTRA_OFF.swap(off, std::sync::atomic::Ordering::AcqRel);
        if was && !off
            && let Inner::Early(e) = &self.inner
        {
            for t in &e.threads[e.base.min(e.threads.len())..] {
                t.thread().unpark();
            }
        }
    }
    /// Timing of the last [`Self::collect`] (maxima over its segments).
    pub fn last_timing(&self) -> b9::FinishTiming {
        self.last
    }
}

impl SegmentQueue {
    pub(crate) fn finish(&mut self) {
        match &mut self.inner { Inner::Former(f) => f.finish(), Inner::Early(e) => e.finish() }
    }
}

impl Drop for Early {
    fn drop(&mut self) { self.finish(); }
}

impl Early {
    fn finish(&mut self) {
        if self.jobs.take().is_none() { return; }
        // Parked extra finishers leave their park loop and see the closed channel.
        EXTRA_OFF.store(false, std::sync::atomic::Ordering::Release);
        for t in &self.threads {
            t.thread().unpark();
        }
        for t in self.threads.drain(..) {
            self.failures.join(t);
        }
        drop(self.to_submitter.take());
        if let Some(t) = self.submitter.take() {
            self.failures.join(t);
        }
    }
}

/// THREAD_PRIORITY_HIGHEST, as the 900 finisher threads (that helper is private to map_binder).
#[cfg(windows)]
fn set_thread_priority_highest() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetThreadPriority(h: *mut std::ffi::c_void, priority: i32) -> i32;
        fn GetCurrentThread() -> *mut std::ffi::c_void;
    }
    unsafe { SetThreadPriority(GetCurrentThread(), 2) };
}
#[cfg(not(windows))]
fn set_thread_priority_highest() {}

#[cfg(test)]
mod submit_tests {
    use super::{InOrder, Inner, Msg, SegmentQueue, b9};

    fn noop_device() -> (wgpu::Device, wgpu::Queue) {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::NOOP;
        desc.backend_options.noop.enable = true;
        let block = crate::map_terrain::pollster_block;
        block(async { wgpu::Instance::new(desc).request_adapter(&Default::default()).await.unwrap().request_device(&Default::default()).await.unwrap() })
    }

    /// Every call after the loss reports it; nothing is dropped in silence.
    fn assert_lost(queue: &mut SegmentQueue, device: &wgpu::Device) {
        assert!(!queue.early(), "no later frame ends late");
        let first = queue.check().unwrap_err();
        queue.push(device.create_command_encoder(&Default::default()));
        assert_eq!(queue.end(Some(Box::new(|_| panic!("a present after the loss")))).unwrap_err(), first);
        assert_eq!(queue.collect_checked().unwrap_err(), first);
    }

    #[test]
    fn a_lost_submit_thread_fails_every_later_frame() {
        let _turn = super::super::frame_end::TEST_TURN.lock().unwrap_or_else(|p| p.into_inner());
        let (device, wgpu_queue) = noop_device();
        let failures = b9::WorkerFailures::default();
        let mut queue = SegmentQueue::try_start(2, &wgpu_queue, failures.clone()).unwrap();
        for lost in [false, true] {
            queue.push(device.create_command_encoder(&Default::default()));
            queue.end(Some(Box::new(move |_| assert!(!lost, "the present failed")))).unwrap();
            let ended = super::super::frame_end::take().unwrap();
            assert_eq!(ended.is_err(), lost);
            assert_eq!(queue.note(ended).is_err(), lost);
        }
        assert_lost(&mut queue, &device);
        queue.finish();
        assert!(failures.result().unwrap_err().contains("segment submitter"));
    }

    #[test]
    fn a_lost_finisher_fails_every_later_frame() {
        let _turn = super::super::frame_end::TEST_TURN.lock().unwrap_or_else(|p| p.into_inner());
        let (device, wgpu_queue) = noop_device();
        let mut queue = SegmentQueue::try_start(2, &wgpu_queue, Default::default()).unwrap();
        let Inner::Early(early) = &queue.inner else { panic!("segments are submitted early") };
        early.to_submitter.as_ref().unwrap().send(Msg::FinisherFailed).unwrap();
        queue.push(device.create_command_encoder(&Default::default()));
        let ended = queue.end(None).and_then(|()| super::super::frame_end::take().unwrap().map(|_| ()));
        assert!(queue.note(ended).is_err());
        let _ = super::super::frame_end::take();
        assert_lost(&mut queue, &device);
    }

    #[test]
    fn segments_are_handed_out_in_recording_order_only() {
        let mut o = InOrder::default();
        assert!(o.add(1, "terrain").is_empty(), "segment 1 waits for segment 0");
        assert!(o.add(3, "foliage").is_empty());
        assert_eq!(o.add(0, "shadow"), vec!["shadow", "terrain"]);
        assert_eq!(o.next(), 2);
        assert_eq!(o.add(2, "grass"), vec!["grass", "foliage"]);
        assert_eq!(o.add(4, "particles"), vec!["particles"]);
        assert_eq!(o.next(), 5);
    }

    #[test]
    fn the_switch_reads_zero_as_off() {
        // Only the parse; the process environment is shared by the tests, so it is not changed here.
        let off = |v: &str| v.trim() != "0";
        assert!(!off("0") && off("1") && off(""));
    }

    #[test]
    fn reserved_segments_submit_in_strict_seq_order_and_skip_advances_order() {
        let _turn = super::super::frame_end::TEST_TURN.lock().unwrap_or_else(|p| p.into_inner());
        let _ = super::super::frame_end::take();

        let mut o: InOrder<Option<&str>> = InOrder::default();
        assert!(o.add(2, Some("display")).is_empty());
        assert!(o.add(1, None).is_empty());
        assert_eq!(o.add(0, Some("hair")), vec![Some("hair"), None, Some("display")]);
        assert_eq!(o.next(), 3);
        assert_eq!(o.add(3, None), vec![None]);
        assert_eq!(o.next(), 4);

        let (device, wgpu_queue) = noop_device();
        let mut queue = SegmentQueue::try_start(2, &wgpu_queue, Default::default()).unwrap();
        let r0 = queue.reserve(super::TAG_HAIR).unwrap();
        let r1 = queue.reserve(super::TAG_PARTICLES).unwrap();
        assert_eq!((r0.seq(), r1.seq()), (0, 1));
        queue.push(device.create_command_encoder(&Default::default()));

        let (done_tx, done_rx) = std::sync::mpsc::channel();
        queue.end(Some(Box::new(move |_| {
            done_tx.send(()).unwrap();
        }))).unwrap();

        assert!(done_rx.recv_timeout(std::time::Duration::from_millis(50)).is_err(), "frame end waits for reserved slots");
        r1.skip();
        assert!(done_rx.recv_timeout(std::time::Duration::from_millis(50)).is_err(), "skipping seq 1 must still wait for seq 0");
        r0.submit(device.create_command_encoder(&Default::default()));

        done_rx.recv_timeout(std::time::Duration::from_secs(2)).expect("frame end runs once seq 0 submits and seq 1 skips");
        let ended = super::super::frame_end::take().unwrap().unwrap();
        assert!(ended.index.is_some());

        let r2 = queue.reserve(super::TAG_PARTICLES).unwrap();
        r2.skip();
        assert!(queue.collect_checked().unwrap().is_empty());
        queue.finish();
    }

    #[test]
    fn dropped_unfilled_reserved_segment_fails_frame_end_without_deadlock() {
        let _turn = super::super::frame_end::TEST_TURN.lock().unwrap_or_else(|p| p.into_inner());
        let _ = super::super::frame_end::take();
        let (device, wgpu_queue) = noop_device();
        let mut queue = SegmentQueue::try_start(2, &wgpu_queue, Default::default()).unwrap();
        let reserved = queue.reserve(super::TAG_PARTICLES).unwrap();
        queue.push(device.create_command_encoder(&Default::default()));
        queue.end(Some(Box::new(|_| panic!("after must not run when a reserved segment is dropped")))).unwrap();

        drop(reserved);
        let ended = super::super::frame_end::take().unwrap();
        assert!(ended.is_err());
        assert!(queue.note(ended).is_err());
        assert_lost(&mut queue, &device);
        queue.finish();
    }
}
