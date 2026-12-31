//! bundles D1 (timing only): a per-frame event timeline of the viewer frame (frame-thread
//! phase ends, segment pushes, finisher begin / end with the hal split of every
//! `CommandEncoder::finish`, the early submits on the submitter thread, the frame-end submit).
//!
//! `D2R_TIMELINE=<csv path>` turns it on; `D2R_TIMELINE_FRAMES=a:b` picks the recorded
//! frames relative to the frame the start gate opens (default 20:220: settled script frames, not
//! the loading frames before the gate). The rows are written once the frame thread passes `b`. With it on,
//! the patched wgpu-hal times every hal command-encoder call on the calling thread
//! (`wgpu_hal::timing1253`), so `fin_end` rows carry the backend share of that finish; the rest of
//! the finish is wgpu-core (validation of non-bundle commands, bundle replay loop, trackers,
//! barriers, init actions). Nothing is drawn differently.
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// Hal time slots, as `wgpu_hal::timing1253` (ALL, CLOSE, DRAW, BIND, PIPELINE, BUFFERS, PASS,
/// BARRIER, BEGIN, OTHER) followed by its counts (draws, binds, pipelines, buffers, root sets,
/// barriers), then the patched wgpu-core phase slots (`wgpu_hal::timing1253::C_*`: finish, lock
/// waits, render passes, bundle checks / buffer init / texture init / execute / merge, barriers;
/// counts of bundles and texture init actions; hal `begin_encoding` list reset / create / name and
/// counts of begins and created lists). Core spans include the hal calls made inside them.
pub const HAL_FIELDS: usize = 32;
const HAL_NAMES: [&str; HAL_FIELDS] = [
    "hal_ms", "close_ms", "draw_ms", "bind_ms", "pipe_ms", "buf_ms", "pass_ms", "barrier_ms", "begin_ms", "other_ms", "n_draws", "n_binds", "n_pipes", "n_bufs", "n_root", "n_barriers",
    "c_finish_ms", "c_lock_ms", "c_rpass_ms", "c_bpre_ms", "c_bbufinit_ms", "c_btexinit_ms", "c_bexec_ms", "c_bmerge_ms", "c_barriers_ms", "c_n_bundles", "c_n_texinit",
    "c_hal_reset_ms", "c_hal_create_ms", "c_hal_name_ms", "c_n_begin", "c_n_create",
];
const HAL_TIMES: usize = 10;
const HAL_COUNTS_END: usize = 16;
const CORE_TIMES: usize = 9;
/// Second run of core tick slots (`C_HAL_LIST_RESET`..=`C_HAL_LIST_NAME`).
const CORE_TIMES2: core::ops::Range<usize> = 11..14;

/// Whether field `i` is a tick sum (written in ms) rather than a count.
fn is_time(i: usize) -> bool {
    i < HAL_TIMES
        || (HAL_COUNTS_END..HAL_COUNTS_END + CORE_TIMES).contains(&i)
        || (HAL_COUNTS_END + CORE_TIMES2.start..HAL_COUNTS_END + CORE_TIMES2.end).contains(&i)
}

struct Row {
    frame: u64,
    thread: String,
    name: &'static str,
    tag: i64,
    t_ns: u64,
    hal: Option<[u64; HAL_FIELDS]>,
}

struct State {
    path: String,
    from: u64,
    to: u64,
    epoch: Instant,
    tick0: u64,
    rows: Mutex<Vec<Row>>,
    written: std::sync::atomic::AtomicBool,
}

static FRAME: AtomicU64 = AtomicU64::new(0);
/// The frame the start gate opened (u64::MAX until then).
static GATE: AtomicU64 = AtomicU64::new(u64::MAX);

fn state() -> Option<&'static State> {
    static S: OnceLock<Option<State>> = OnceLock::new();
    S.get_or_init(|| {
        let path = std::env::var("D2R_TIMELINE").ok().filter(|p| !p.is_empty() && p != "0")?;
        let (from, to) = std::env::var("D2R_TIMELINE_FRAMES")
            .ok()
            .and_then(|v| {
                let (a, b) = v.split_once(':')?;
                Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
            })
            .unwrap_or((20, 220));
        hal_enable();
        println!("906 timeline: ON, frames {from}..{to} after the start gate opens -> {path} (timing only; hal call timing on)");
        Some(State { path, from, to, epoch: Instant::now(), tick0: hal_ticks(), rows: Mutex::new(Vec::with_capacity(64 * 1024)), written: false.into() })
    })
    .as_ref()
}

#[cfg(windows)]
fn hal_enable() {
    wgpu_hal::timing1253::set_enabled(true);
}
#[cfg(not(windows))]
fn hal_enable() {}
#[cfg(windows)]
fn hal_ticks() -> u64 {
    wgpu_hal::timing1253::ticks()
}
#[cfg(not(windows))]
fn hal_ticks() -> u64 {
    0
}

/// D3D12 native bundles (bundles D2) so far: recorded, failed, executed.
#[cfg(windows)]
fn native_stats() -> String {
    let [recorded, failed, executed] = wgpu_hal::dx12::stats1253();
    format!("native bundles recorded {recorded} failed {failed} executed {executed}")
}
#[cfg(not(windows))]
fn native_stats() -> String {
    String::new()
}

/// The calling thread's hal slots since the last call (zeroed). All zero while off.
pub fn hal_take() -> [u64; HAL_FIELDS] {
    let mut out = [0; HAL_FIELDS];
    #[cfg(windows)]
    {
        let (t, c) = wgpu_hal::timing1253::take();
        out[..HAL_TIMES].copy_from_slice(&t);
        out[HAL_TIMES..HAL_COUNTS_END].copy_from_slice(&c);
        out[HAL_COUNTS_END..].copy_from_slice(&wgpu_hal::timing1253::take_core());
    }
    out
}

pub fn on() -> bool {
    state().is_some()
}

/// Frame thread, at the start of frame `frame`. Writes the rows once the window has passed.
pub fn set_frame(frame: u64) {
    FRAME.store(frame, Ordering::Relaxed);
    native_ab(frame);
    particle_ab(frame);
    validation_ab(frame);
    tail_ab(frame);
    orb_ab(frame);
    final_ab(frame);
    bank_ab(frame);
    shared_ab(frame);
    pack_ab(frame);
    passlog(frame);
    if let Some(s) = state() {
        let gate = GATE.load(Ordering::Relaxed);
        if gate != u64::MAX && frame > gate + s.to && !s.written.swap(true, Ordering::AcqRel) {
            write(s);
        }
    }
}

/// bundles D2 A/B in one run: `D2R_NATIVE_AB=<n>` switches D3D12 native bundles off in
/// every second block of `n` frames (frames `[0, n)` on, `[n, 2n)` off, ...), at frame start.
/// The timeline carries a `native_ab` event per frame (tag 1 on, 0 off).
fn native_ab(frame: u64) {
    static PERIOD: OnceLock<Option<u64>> = OnceLock::new();
    let Some(n) = *PERIOD.get_or_init(|| {
        let n = std::env::var("D2R_NATIVE_AB").ok()?.trim().parse::<u64>().ok().filter(|&n| n > 0)?;
        println!("906 native-ab: D3D12 native bundles alternate on / off every {n} frames (timing A/B)");
        Some(n)
    }) else {
        return;
    };
    let on = (frame / n) % 2 == 0;
    #[cfg(windows)]
    wgpu_hal::dx12::set_native_allowed1253(on);
    push(frame, "native_ab", on as i64, None);
}

/// bundles cut 5: instance flags of the viewer's D3D12 device. wgpu passes object labels to
/// D3D12 unless `DISCARD_HAL_LABELS` is set: one `SetName` per command list (two lists per pass) and
/// one PIX event per pass; the `SetName` calls alone took 0.33-0.52 ms of thread time per frame at
/// 4K (GPU result, build 12, labels kept vs discarded). ON by default (labels
/// discarded); `D2R_HAL_LABELS=1` keeps them, e.g. for PIX or RenderDoc captures (read once).
/// wgpu-core error messages keep their labels either way.
pub fn instance_flags() -> wgpu::InstanceFlags {
    static KEEP: OnceLock<bool> = OnceLock::new();
    let keep = *KEEP.get_or_init(|| std::env::var_os("D2R_HAL_LABELS").is_some_and(|v| v == "1"));
    if keep {
        wgpu::InstanceFlags::empty()
    } else {
        wgpu::InstanceFlags::DISCARD_HAL_LABELS
    }
}

/// bundles cut 2: the particle CPU work runs on a scoped worker beside the static segment
/// encode. ON by default; `D2R_PARTICLE_OVERLAP=0` runs it inline after the foliage segment, as
/// before (read once per process).
pub fn particle_overlap() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| std::env::var_os("D2R_PARTICLE_OVERLAP").is_none_or(|v| v != "0"));
    on && PARTICLE_AB_ON.load(Ordering::Relaxed)
}

static PARTICLE_AB_ON: AtomicBool = AtomicBool::new(true);

/// bundles cut 2 A/B in one run: `D2R_PARTICLE_AB=<n>` switches the particle overlap off in
/// every second block of `n` frames (frames `[0, n)` on, `[n, 2n)` off, ...), at frame start.
/// The timeline carries a `particle_ab` event per frame (tag 1 on, 0 off).
fn particle_ab(frame: u64) {
    static PERIOD: OnceLock<Option<u64>> = OnceLock::new();
    let Some(n) = *PERIOD.get_or_init(|| {
        let n = std::env::var("D2R_PARTICLE_AB").ok()?.trim().parse::<u64>().ok().filter(|&n| n > 0)?;
        println!("906 particle-ab: particle overlap alternates on / off every {n} frames (timing A/B)");
        Some(n)
    }) else {
        return;
    };
    let on = (frame / n) % 2 == 0;
    PARTICLE_AB_ON.store(on, Ordering::Relaxed);
    push(frame, "particle_ab", on as i64, None);
}

/// bundles cuts 3+4 A/B in one run: `D2R_VALIDATION_AB1253=<n>` (the name the wgpu fork reads) turns the wgpu-core init
/// action dedup and the native bundle validation epoch off in every second block of `n` frames
/// (frames `[0, n)` on, `[n, 2n)` off, ...), at frame start. The timeline carries a
/// `validation_ab` event per frame (tag 1 on, 0 off).
fn validation_ab(frame: u64) {
    static PERIOD: OnceLock<Option<u64>> = OnceLock::new();
    let Some(n) = *PERIOD.get_or_init(|| {
        let n = std::env::var("D2R_VALIDATION_AB1253").ok()?.trim().parse::<u64>().ok().filter(|&n| n > 0)?;
        println!("906 validation-ab: init action dedup and validation epoch alternate on / off every {n} frames (timing A/B)");
        Some(n)
    }) else {
        return;
    };
    let on = (frame / n) % 2 == 0;
    #[cfg(windows)]
    wgpu_hal::timing1253::set_validation_cuts_off1253(!on);
    push(frame, "validation_ab", on as i64, None);
}

/// bundles cut 6 A/B in one run: `D2R_TAIL_AB=<n>` turns the one-list-per-pass recording
/// off in every second block of `n` frames (frames `[0, n)` on, `[n, 2n)` off, ...), at frame start.
/// The timeline carries a `tail_ab` event per frame (tag 1 on, 0 off).
fn tail_ab(frame: u64) {
    static PERIOD: OnceLock<Option<u64>> = OnceLock::new();
    let Some(n) = *PERIOD.get_or_init(|| {
        let n = std::env::var("D2R_TAIL_AB").ok()?.trim().parse::<u64>().ok().filter(|&n| n > 0)?;
        println!("906 tail-ab: one list per pass alternates on / off every {n} frames (timing A/B)");
        Some(n)
    }) else {
        return;
    };
    let on = (frame / n) % 2 == 0;
    #[cfg(windows)]
    wgpu_hal::dx12::set_pass_tail_off1253(!on);
    push(frame, "tail_ab", on as i64, None);
}

/// bundles cut 7 A/B in one run: `D2R_ORB_AB=<n>` turns the parallel exp-orb tick and packaging off
/// in every second block of `n` frames (frames `[0, n)` on, `[n, 2n)` off, ...), at frame start. The
/// timeline carries an `orb_ab` event per frame (tag 1 on, 0 off).
fn orb_ab(frame: u64) {
    static PERIOD: OnceLock<Option<u64>> = OnceLock::new();
    let Some(n) = *PERIOD.get_or_init(|| {
        let n = std::env::var("D2R_ORB_AB").ok()?.trim().parse::<u64>().ok().filter(|&n| n > 0)?;
        println!("906 orb-ab: parallel exp-orb tick alternates on / off every {n} frames (timing A/B)");
        Some(n)
    }) else {
        return;
    };
    let on = (frame / n) % 2 == 0;
    #[cfg(feature = "map-particles")]
    crate::map_particles::orbpar::set_orb_par_off(!on);
    push(frame, "orb_ab", on as i64, None);
}

/// bundles cut 8: the frame's last encoder (display chain, frame-end stamps) is finished before the
/// frame thread waits for the segment submits; only its submit has to follow them. ON by default;
/// `D2R_FINAL_FIRST=0` finishes it after the wait, as before (read once).
pub fn final_first() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    let on = *ON.get_or_init(|| {
        let on = std::env::var("D2R_FINAL_FIRST").map_or(true, |v| v.trim() != "0");
        println!("906 final-first: the frame encoder is finished before the segment wait {} (D2R_FINAL_FIRST=0 off)", if on { "ON" } else { "OFF" });
        on
    });
    on && !FINAL_OFF.load(Ordering::Relaxed)
}
static FINAL_OFF: AtomicBool = AtomicBool::new(false);

/// bundles cut 8 A/B in one run: `D2R_FINAL_AB=<n>` turns [`final_first`] off in every second
/// block of `n` frames (frames `[0, n)` on, `[n, 2n)` off, ...). The timeline carries a `final_ab` event
/// per frame (tag 1 on, 0 off).
fn final_ab(frame: u64) {
    static PERIOD: OnceLock<Option<u64>> = OnceLock::new();
    let Some(n) = *PERIOD.get_or_init(|| {
        let n = std::env::var("D2R_FINAL_AB").ok()?.trim().parse::<u64>().ok().filter(|&n| n > 0)?;
        println!("906 final-ab: final encoder finish before the wait alternates on / off every {n} frames (timing A/B)");
        Some(n)
    }) else {
        return;
    };
    let on = (frame / n) % 2 == 0;
    FINAL_OFF.store(!on, Ordering::Relaxed);
    push(frame, "final_ab", on as i64, None);
}

/// bundles cut 9 A/B in one run: `D2R_BANK_AB=<n>` turns the per-frame bank stamp off in every
/// second block of `n` frames. The timeline carries a `bank_ab` event per frame (tag 1 on, 0 off).
fn bank_ab(frame: u64) {
    static PERIOD: OnceLock<Option<u64>> = OnceLock::new();
    let Some(n) = *PERIOD.get_or_init(|| {
        let n = std::env::var("D2R_BANK_AB").ok()?.trim().parse::<u64>().ok().filter(|&n| n > 0)?;
        println!("906 bank-ab: per-frame bank stamp alternates on / off every {n} frames (timing A/B)");
        Some(n)
    }) else {
        return;
    };
    let on = (frame / n) % 2 == 0;
    if frame % (4 * n) == 0 {
        let (stamped, setter) = crate::standard_rock_component::bankstamp::take_counts();
        println!("906 bank-ab: frame {frame}: {stamped} banks stamped, {setter} full setter runs in the last {} frames", 4 * n);
    }
    crate::standard_rock_component::bankstamp::set_bank_stamp_off(!on);
    push(frame, "bank_ab", on as i64, None);
}

/// bundles in-run A/B of the shared donor frame bank (hitch crowd cut 1, `shared_bank`, and
/// the water placements of cut 11): `D2R_SHARED_AB=<n>` switches it on / off every n frames.
fn shared_ab(frame: u64) {
    static PERIOD: OnceLock<Option<u64>> = OnceLock::new();
    let Some(n) = *PERIOD.get_or_init(|| {
        let n = std::env::var("D2R_SHARED_AB").ok()?.trim().parse::<u64>().ok().filter(|&n| n > 0)?;
        println!("906 shared-ab: shared donor frame bank (shared_bank, water cut 11) alternates on / off every {n} frames (timing A/B)");
        Some(n)
    }) else {
        return;
    };
    let on = (frame / n) % 2 == 0;
    #[cfg(feature = "map-traversal")] // perf feature-gate repair: shared_bank needs the traversal banks
    crate::shared_bank::set_on(on);
    push(frame, "shared_ab", on as i64, None);
}

/// bundles cut 12 timing A/B: `D2R_PACK_AB=<n>` turns the parallel record packaging (`parallel_pack`) on and
/// off every `n` frames; event `pack_ab` (tag 1 = on).
fn pack_ab(frame: u64) {
    static PERIOD: OnceLock<Option<u64>> = OnceLock::new();
    let Some(n) = *PERIOD.get_or_init(|| {
        let n = std::env::var("D2R_PACK_AB").ok()?.trim().parse::<u64>().ok().filter(|&n| n > 0)?;
        println!("906 pack-ab: parallel particle record packaging (pack, cut 12) alternates on / off every {n} frames (timing A/B)");
        Some(n)
    }) else {
        return;
    };
    let on = (frame / n) % 2 == 0;
    crate::map_particles::native_particles::parallel_pack::set_on(on);
    push(frame, "pack_ab", on as i64, None);
}

/// bundles row 3 diagnostic: `D2R_PASSLOG=<frame>[:<path>]` writes the D3D12 command log of
/// frame `<frame>` (every pass with its attachments and load / store operations, clears, copies and
/// barriers, in submission order) to `<path>` (default `passlog.txt`). Lists recorded from frame
/// `<frame> - 1` on carry notes; the submits of frame `<frame>` are logged. Pass labels need
/// `D2R_HAL_LABELS=1` (cut 5 drops them otherwise). Run it with `D2R_PASS_TAIL=0` so that each
/// list keeps its own notes.
fn passlog(frame: u64) {
    static ARG: OnceLock<Option<(u64, String)>> = OnceLock::new();
    let Some((at, path)) = ARG.get_or_init(|| {
        let v = std::env::var("D2R_PASSLOG").ok()?;
        let (f, p) = v.split_once(':').map_or((v.as_str(), "passlog.txt"), |(f, p)| (f, p));
        let f = f.trim().parse::<u64>().ok().filter(|&f| f > 0)?;
        println!("906 passlog: D3D12 command log of frame {f} to {p}");
        Some((f, p.to_string()))
    }) else {
        return;
    };
    #[cfg(windows)]
    {
        if frame + 1 == *at {
            wgpu_hal::dx12::passlog_arm1253(true, false);
        } else if frame == *at {
            wgpu_hal::dx12::passlog_arm1253(true, true);
        } else if frame == at + 1 {
            wgpu_hal::dx12::passlog_arm1253(false, false);
            let log = wgpu_hal::dx12::passlog_take1253();
            match std::fs::write(path, log.join("\n") + "\n") {
                Ok(()) => println!("906 passlog: {} lines of frame {at} written to {path}", log.len()),
                Err(e) => println!("906 passlog: writing {path} failed: {e}"),
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (frame, path);
}

/// Start gate hook (startgate): the gate opened (or timed out) at frame `frame`.
pub fn gate_open(frame: u64) {
    if GATE.compare_exchange(u64::MAX, frame, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
        push(frame, "gate_open", 0, None);
    }
}

/// The frame most recently started on the frame thread.
pub fn frame() -> u64 {
    FRAME.load(Ordering::Relaxed)
}

fn push(frame: u64, name: &'static str, tag: i64, hal: Option<[u64; HAL_FIELDS]>) {
    let Some(s) = state() else { return };
    let gate = GATE.load(Ordering::Relaxed);
    if name != "gate_open" && (gate == u64::MAX || frame < gate + s.from || frame > gate + s.to) {
        return;
    }
    let t_ns = s.epoch.elapsed().as_nanos() as u64;
    let thread = std::thread::current().name().unwrap_or("?").to_string();
    if let Ok(mut r) = s.rows.lock() {
        r.push(Row { frame, thread, name, tag, t_ns, hal });
    }
}

/// An instant event of the current frame.
pub fn ev(name: &'static str, tag: i64) {
    push(frame(), name, tag, None);
}

/// An instant event of frame `frame` (work handed to another thread).
pub fn ev_at(frame: u64, name: &'static str, tag: i64) {
    push(frame, name, tag, None);
}

/// An event of frame `frame` with the hal slots of the work it ends.
pub fn ev_hal(frame: u64, name: &'static str, tag: i64, hal: [u64; HAL_FIELDS]) {
    push(frame, name, tag, Some(hal));
}

fn write(s: &State) {
    let rows = s.rows.lock().map(|mut r| std::mem::take(&mut *r)).unwrap_or_default();
    let ns = s.epoch.elapsed().as_nanos().max(1) as f64;
    let ticks_per_ms = (hal_ticks().wrapping_sub(s.tick0)) as f64 / ns * 1e6;
    let mut out = String::from("frame,thread,event,tag,t_ms");
    for n in HAL_NAMES {
        out.push(',');
        out.push_str(n);
    }
    out.push('\n');
    for r in &rows {
        let _ = write!(out, "{},{},{},{},{:.4}", r.frame, r.thread.replace(',', ";"), r.name, r.tag, r.t_ns as f64 / 1e6);
        for i in 0..HAL_FIELDS {
            match r.hal {
                Some(h) if is_time(i) => {
                    let _ = write!(out, ",{:.4}", if ticks_per_ms > 0. { h[i] as f64 / ticks_per_ms } else { 0. });
                }
                Some(h) => {
                    let _ = write!(out, ",{}", h[i]);
                }
                None => out.push(','),
            }
        }
        out.push('\n');
    }
    match std::fs::write(&s.path, out) {
        Ok(()) => println!("906 timeline: {} rows written to {} (tsc {:.0} ticks/ms; {})", rows.len(), s.path, ticks_per_ms, native_stats()),
        Err(e) => println!("906 timeline: write {} failed: {e}", s.path),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn hal_take_is_zero_while_off() {
        assert_eq!(super::hal_take(), [0; super::HAL_FIELDS]);
    }

    /// bundles cut 5: the viewer instance discards hal labels unless `D2R_HAL_LABELS=1`.
    #[test]
    fn hal_labels_discarded_by_default() {
        if std::env::var_os("D2R_HAL_LABELS").is_none() {
            assert_eq!(super::instance_flags(), wgpu::InstanceFlags::DISCARD_HAL_LABELS);
        }
    }

    /// bundles cut 2: the particle overlap is ON unless `D2R_PARTICLE_OVERLAP=0`, and the
    /// in-run A/B switch only turns it off for its own blocks.
    #[test]
    fn particle_overlap_on_by_default() {
        if std::env::var_os("D2R_PARTICLE_OVERLAP").is_some() {
            return;
        }
        assert!(super::particle_overlap());
        super::PARTICLE_AB_ON.store(false, std::sync::atomic::Ordering::Relaxed);
        assert!(!super::particle_overlap());
        super::PARTICLE_AB_ON.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(super::particle_overlap());
    }

    #[cfg(windows)]
    fn block<F: std::future::Future>(f: F) -> F::Output {
        use std::sync::Arc;
        use std::task::{Context, Poll, Wake, Waker};
        struct W(std::thread::Thread);
        impl Wake for W {
            fn wake(self: Arc<Self>) {
                self.0.unpark()
            }
        }
        let waker = Waker::from(Arc::new(W(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        let mut f = std::pin::pin!(f);
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::park();
        }
    }

    const SHADER: &str = r#"
struct Tint { color: vec4<f32>, offset: vec4<f32> }
@group(0) @binding(0) var<uniform> tint: Tint;
struct Out { @builtin(position) pos: vec4<f32>, @location(0) color: vec4<f32> }
@vertex fn vs(@location(0) p: vec2<f32>, @builtin(instance_index) i: u32) -> Out {
    var o: Out;
    o.pos = vec4<f32>(p * 0.12 + tint.offset.xy + vec2<f32>(f32(i) * 0.05, 0.0), 0.0, 1.0);
    o.color = tint.color * (1.0 - f32(i) * 0.1);
    return o;
}
@fragment fn fs(v: Out) -> @location(0) vec4<f32> { return v.color; }
@fragment fn fs_half(v: Out) -> @location(0) vec4<f32> { return v.color.bgra * 0.5; }
"#;

    /// bundles D2: the same wgpu render bundle drawn by replay (native bundles off), by the
    /// first native execution (records the D3D12 bundle) and by a later native execution gives
    /// identical pixels, including direct draws after the bundle (the pass state is set again).
    /// D3D12 WARP device (CPU).
    #[cfg(windows)]
    #[test]
    #[ignore = "D3D12 WARP device (CPU)"]
    fn native_bundle_pixels_equal_replay_on_warp() {
        use wgpu::util::DeviceExt as _;
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::DX12;
        desc.flags = wgpu::InstanceFlags::empty();
        let instance = wgpu::Instance::new(desc);
        let adapter = block(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::LowPower, force_fallback_adapter: true, compatible_surface: None, apply_limit_buckets: false })).unwrap();
        assert_eq!(adapter.get_info().device_type, wgpu::DeviceType::Cpu, "WARP only");
        let (device, queue) = block(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let fmt = wgpu::TextureFormat::Rgba8Unorm;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("native"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::VERTEX, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None }] });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&bgl)], immediate_size: 0 });
        let pipeline = |fs: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 8, step_mode: wgpu::VertexStepMode::Vertex, attributes: &wgpu::vertex_attr_array![0 => Float32x2] })] },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some(fs), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: fmt, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })] }),
                multiview_mask: None,
                cache: None,
            })
        };
        let (p_full, p_half) = (pipeline("fs"), pipeline("fs_half"));
        let verts: [f32; 12] = [-1., -1., 1., -1., 0., 1., -1., 1., 1., 1., 0., -1.];
        let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&verts), usage: wgpu::BufferUsages::VERTEX });
        let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&[0u16, 1, 2, 3, 4, 5]), usage: wgpu::BufferUsages::INDEX });
        let groups: Vec<wgpu::BindGroup> = (0..24)
            .map(|k| {
                let f = k as f32;
                let tint: [f32; 8] = [(f * 0.37) % 1.0, (f * 0.61) % 1.0, (f * 0.13) % 1.0, 0.7, -0.85 + (k % 6) as f32 * 0.3, -0.85 + (k / 6) as f32 * 0.4, 0., 0.];
                let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&tint), usage: wgpu::BufferUsages::UNIFORM });
                device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &bgl, entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }] })
            })
            .collect();
        let mut enc = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor { label: Some("native test bundle"), color_formats: &[Some(fmt)], depth_stencil: None, sample_count: 1, multiview: None });
        for (k, g) in groups.iter().enumerate() {
            enc.set_pipeline(if k % 5 == 3 { &p_half } else { &p_full });
            enc.set_bind_group(0, g, &[]);
            enc.set_vertex_buffer(0, vb.slice(..));
            if k % 2 == 0 {
                enc.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint16);
                enc.draw_indexed(0..6, 0, (k % 3) as u32..(k % 3) as u32 + 2);
            } else {
                enc.draw(0..3, 0..3);
            }
        }
        let bundle = enc.finish(&wgpu::RenderBundleDescriptor { label: Some("native test bundle") });
        let target = device.create_texture(&wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width: 64, height: 64, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: fmt, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, texture_binding_view_dimension: None, view_formats: &[] });
        let view = target.create_view(&Default::default());
        let read = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 64 * 256, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let draw = |allowed: bool| -> Vec<u8> {
            wgpu_hal::dx12::set_native_allowed1253(allowed);
            let mut e = device.create_command_encoder(&Default::default());
            {
                let mut pass = e.begin_render_pass(&wgpu::RenderPassDescriptor { label: None, color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.1, g: 0.2, b: 0.3, a: 1.0 }), store: wgpu::StoreOp::Store } })], depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None });
                pass.set_pipeline(&p_half);
                pass.set_bind_group(0, &groups[5], &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.draw(0..6, 0..1);
                pass.execute_bundles([&bundle, &bundle]);
                // Direct draws after the bundles: the pass state must be set again from scratch.
                pass.set_pipeline(&p_full);
                pass.set_bind_group(0, &groups[7], &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint16);
                pass.draw_indexed(0..6, 0, 0..2);
            }
            e.copy_texture_to_buffer(target.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &read, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: None } }, wgpu::Extent3d { width: 64, height: 64, depth_or_array_layers: 1 });
            queue.submit([e.finish()]).expect("GPU test submission failed");
            read.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
            device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(60)) }).unwrap();
            let px = read.slice(..).get_mapped_range().expect("mapped readback").to_vec();
            read.unmap();
            px
        };
        let [rec0, fail0, exe0] = wgpu_hal::dx12::stats1253();
        let replay = draw(false);
        assert_eq!(wgpu_hal::dx12::stats1253(), [rec0, fail0, exe0], "off: no native bundle");
        let first = draw(true);
        let [rec1, fail1, exe1] = wgpu_hal::dx12::stats1253();
        let again = draw(true);
        let [rec2, _, exe2] = wgpu_hal::dx12::stats1253();
        wgpu_hal::dx12::set_native_allowed1253(true);
        assert_eq!((rec1 - rec0, fail1 - fail0, exe1 - exe0), (1, 0, 2), "recorded once, executed twice");
        assert_eq!((rec2 - rec1, exe2 - exe1), (0, 2), "later frames execute the recorded bundle");
        let distinct = replay.chunks(4).collect::<std::collections::BTreeSet<_>>().len();
        assert!(distinct > 8, "the scene draws something ({distinct} colours)");
        assert!(replay == first, "first native execution equals replay");
        assert!(replay == again, "recorded bundle equals replay");
    }

    /// bundles cut 6: one D3D12 list per pass (the barriers of a pass appended to the list
    /// before it) gives the same pixels as two lists per pass: three render passes on two targets,
    /// copies between them (non-pass commands recorded into the open pass list), a render bundle in
    /// the second pass. D3D12 WARP device (CPU).
    #[test]
    #[ignore = "D3D12 WARP device (CPU)"]
    #[cfg(windows)]
    fn pass_tail_pixels_equal_two_lists_on_warp() {
        use wgpu::util::DeviceExt as _;
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::DX12;
        desc.flags = wgpu::InstanceFlags::empty();
        let instance = wgpu::Instance::new(desc);
        let adapter = block(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::LowPower, force_fallback_adapter: true, compatible_surface: None, apply_limit_buckets: false })).unwrap();
        assert_eq!(adapter.get_info().device_type, wgpu::DeviceType::Cpu, "WARP only");
        let (device, queue) = block(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let fmt = wgpu::TextureFormat::Rgba8Unorm;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("tail"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::VERTEX, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None }] });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&bgl)], immediate_size: 0 });
        let pipeline = |fs: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 8, step_mode: wgpu::VertexStepMode::Vertex, attributes: &wgpu::vertex_attr_array![0 => Float32x2] })] },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some(fs), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: fmt, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })] }),
                multiview_mask: None,
                cache: None,
            })
        };
        let (p_full, p_half) = (pipeline("fs"), pipeline("fs_half"));
        let verts: [f32; 12] = [-1., -1., 1., -1., 0., 1., -1., 1., 1., 1., 0., -1.];
        let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&verts), usage: wgpu::BufferUsages::VERTEX });
        let groups: Vec<wgpu::BindGroup> = (0..8)
            .map(|k| {
                let f = k as f32;
                let tint: [f32; 8] = [(f * 0.37) % 1.0, (f * 0.61) % 1.0, (f * 0.13) % 1.0, 0.7, -0.6 + (k % 4) as f32 * 0.4, -0.6 + (k / 4) as f32 * 0.8, 0., 0.];
                let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&tint), usage: wgpu::BufferUsages::UNIFORM });
                device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &bgl, entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }] })
            })
            .collect();
        let mut be = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor { label: Some("tail test bundle"), color_formats: &[Some(fmt)], depth_stencil: None, sample_count: 1, multiview: None });
        for g in &groups[4..] {
            be.set_pipeline(&p_half);
            be.set_bind_group(0, g, &[]);
            be.set_vertex_buffer(0, vb.slice(..));
            be.draw(0..3, 0..1);
        }
        let bundle = be.finish(&wgpu::RenderBundleDescriptor { label: Some("tail test bundle") });
        let tex = || device.create_texture(&wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width: 64, height: 64, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: fmt, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST, texture_binding_view_dimension: None, view_formats: &[] });
        let (a, b) = (tex(), tex());
        let (va, vb2) = (a.create_view(&Default::default()), b.create_view(&Default::default()));
        let read = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 2 * 64 * 256, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let size = wgpu::Extent3d { width: 64, height: 64, depth_or_array_layers: 1 };
        let to_read = |e: &mut wgpu::CommandEncoder, t: &wgpu::Texture, offset: u64| e.copy_texture_to_buffer(t.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &read, layout: wgpu::TexelCopyBufferLayout { offset, bytes_per_row: Some(256), rows_per_image: None } }, size);
        fn attach<'a>(view: &'a wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) -> Option<wgpu::RenderPassColorAttachment<'a>> {
            Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load, store: wgpu::StoreOp::Store } })
        }
        let draw = |tail: bool| -> Vec<u8> {
            wgpu_hal::dx12::set_pass_tail_off1253(!tail);
            let mut e = device.create_command_encoder(&Default::default());
            {
                let mut pass = e.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("tail pass 1"), color_attachments: &[attach(&va, wgpu::LoadOp::Clear(wgpu::Color { r: 0.1, g: 0.2, b: 0.3, a: 1.0 }))], depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None });
                pass.set_pipeline(&p_full);
                pass.set_vertex_buffer(0, vb.slice(..));
                for g in &groups[..4] {
                    pass.set_bind_group(0, g, &[]);
                    pass.draw(0..3, 0..1);
                }
            }
            e.copy_texture_to_texture(a.as_image_copy(), b.as_image_copy(), size);
            {
                let mut pass = e.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("tail pass 2"), color_attachments: &[attach(&va, wgpu::LoadOp::Load)], depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None });
                pass.execute_bundles([&bundle]);
            }
            {
                let mut pass = e.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("tail pass 3"), color_attachments: &[attach(&vb2, wgpu::LoadOp::Load)], depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None });
                pass.set_pipeline(&p_half);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_bind_group(0, &groups[6], &[]);
                pass.draw(0..6, 0..1);
            }
            to_read(&mut e, &a, 0);
            to_read(&mut e, &b, 64 * 256);
            queue.submit([e.finish()]).expect("GPU test submission failed");
            read.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
            device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(60)) }).unwrap();
            let px = read.slice(..).get_mapped_range().expect("mapped readback").to_vec();
            read.unmap();
            px
        };
        let two = draw(false);
        let one = draw(true);
        let again = draw(true);
        wgpu_hal::dx12::set_pass_tail_off1253(false);
        let (pa, pb) = two.split_at(64 * 256);
        assert!(pa != pb, "pass 2 and pass 3 change the two targets differently");
        let distinct = two.chunks(4).collect::<std::collections::BTreeSet<_>>().len();
        assert!(distinct > 4, "the passes draw something ({distinct} colours)");
        assert!(two == one, "one list per pass equals two lists per pass");
        assert!(two == again, "a reused encoder (second allocator) gives the same pixels");
    }

    /// A native bundle whose draws differ only by the dynamic
    /// offset of one uniform bind group gives the same pixels as the replay; the offsets become root
    /// CBV addresses recorded per draw. D3D12 WARP device (CPU).
    #[test]
    #[ignore = "D3D12 WARP device (CPU)"]
    #[cfg(windows)]
    fn native_dynamic_offsets_equal_replay_on_warp() {
        use wgpu::util::DeviceExt as _;
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::DX12;
        desc.flags = wgpu::InstanceFlags::empty();
        let instance = wgpu::Instance::new(desc);
        let adapter = block(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::LowPower, force_fallback_adapter: true, compatible_surface: None, apply_limit_buckets: false })).unwrap();
        assert_eq!(adapter.get_info().device_type, wgpu::DeviceType::Cpu, "WARP only");
        let (device, queue) = block(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let fmt = wgpu::TextureFormat::Rgba8Unorm;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("dyn"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::VERTEX, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: true, min_binding_size: wgpu::BufferSize::new(32) }, count: None }] });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&bgl)], immediate_size: 0 });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("dyn"),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 8, step_mode: wgpu::VertexStepMode::Vertex, attributes: &wgpu::vertex_attr_array![0 => Float32x2] })] },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: fmt, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })] }),
            multiview_mask: None,
            cache: None,
        });
        let verts: [f32; 6] = [-1., -1., 1., -1., 0., 1.];
        let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&verts), usage: wgpu::BufferUsages::VERTEX });
        // 16 tints at a 256-byte stride (the uniform offset alignment), one bind group.
        let mut tints = vec![0f32; 16 * 64];
        for k in 0..16 {
            let f = k as f32;
            tints[k * 64..k * 64 + 8].copy_from_slice(&[(f * 0.37) % 1.0, (f * 0.61) % 1.0, (f * 0.13) % 1.0, 0.7, -0.75 + (k % 4) as f32 * 0.5, -0.75 + (k / 4) as f32 * 0.5, 0., 0.]);
        }
        let ub = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&tints), usage: wgpu::BufferUsages::UNIFORM });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &bgl, entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &ub, offset: 0, size: wgpu::BufferSize::new(32) }) }] });
        let mut enc = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor { label: Some("dyn bundle"), color_formats: &[Some(fmt)], depth_stencil: None, sample_count: 1, multiview: None });
        enc.set_pipeline(&pipeline);
        enc.set_vertex_buffer(0, vb.slice(..));
        for k in 0..16u32 {
            enc.set_bind_group(0, &group, &[k * 256]);
            enc.draw(0..3, 0..1);
        }
        let bundle = enc.finish(&wgpu::RenderBundleDescriptor { label: Some("dyn bundle") });
        let target = device.create_texture(&wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width: 64, height: 64, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: fmt, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, texture_binding_view_dimension: None, view_formats: &[] });
        let view = target.create_view(&Default::default());
        let read = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 64 * 256, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let draw = |allowed: bool| -> Vec<u8> {
            wgpu_hal::dx12::set_native_allowed1253(allowed);
            let mut e = device.create_command_encoder(&Default::default());
            {
                let mut pass = e.begin_render_pass(&wgpu::RenderPassDescriptor { label: None, color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.1, g: 0.2, b: 0.3, a: 1.0 }), store: wgpu::StoreOp::Store } })], depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None });
                pass.execute_bundles([&bundle]);
            }
            e.copy_texture_to_buffer(target.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &read, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: None } }, wgpu::Extent3d { width: 64, height: 64, depth_or_array_layers: 1 });
            queue.submit([e.finish()]).expect("GPU test submission failed");
            read.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
            device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(60)) }).unwrap();
            let px = read.slice(..).get_mapped_range().expect("mapped readback").to_vec();
            read.unmap();
            px
        };
        let [rec0, fail0, _] = wgpu_hal::dx12::stats1253();
        let replay = draw(false);
        let native = draw(true);
        let again = draw(true);
        let [rec1, fail1, _] = wgpu_hal::dx12::stats1253();
        wgpu_hal::dx12::set_native_allowed1253(true);
        assert_eq!((rec1 - rec0, fail1 - fail0), (1, 0), "recorded once as a native bundle");
        let distinct = replay.chunks(4).collect::<std::collections::BTreeSet<_>>().len();
        assert!(distinct > 8, "the offsets draw distinct tints ({distinct} colours)");
        assert!(replay == native, "native bundle with dynamic offsets equals replay");
        assert!(replay == again, "recorded bundle equals replay");
    }

    /// bundles cut 8: finishing the frame's last encoder before the earlier segment encoders are finished
    /// and submitted gives the same pixels as finishing it last. The segment writes a never-initialised target
    /// (load: Load, so the lazy zero init and the barriers come from the submit) and a uniform written by the
    /// queue; the last encoder draws over it and copies it out. D3D12 WARP device (CPU).
    #[test]
    #[ignore = "D3D12 WARP device (CPU)"]
    #[cfg(windows)]
    fn final_first_finish_order_pixels_on_warp() {
        use wgpu::util::DeviceExt as _;
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::DX12;
        desc.flags = wgpu::InstanceFlags::empty();
        let instance = wgpu::Instance::new(desc);
        let adapter = block(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::LowPower, force_fallback_adapter: true, compatible_surface: None, apply_limit_buckets: false })).unwrap();
        assert_eq!(adapter.get_info().device_type, wgpu::DeviceType::Cpu, "WARP only");
        let (device, queue) = block(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let fmt = wgpu::TextureFormat::Rgba8Unorm;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("final"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &[wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::VERTEX, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None }] });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&bgl)], immediate_size: 0 });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("final"),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 8, step_mode: wgpu::VertexStepMode::Vertex, attributes: &wgpu::vertex_attr_array![0 => Float32x2] })] },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: fmt, blend: Some(wgpu::BlendState::ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })] }),
            multiview_mask: None,
            cache: None,
        });
        let verts: [f32; 6] = [-1., -1., 1., -1., 0., 1.];
        let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&verts), usage: wgpu::BufferUsages::VERTEX });
        let size = wgpu::Extent3d { width: 64, height: 64, depth_or_array_layers: 1 };
        let draw = |first: bool| -> Vec<u8> {
            let tint = |k: f32| -> [f32; 8] { [0.2 + 0.3 * k, 0.7 - 0.2 * k, 0.4, 0.6, -0.3 + 0.5 * k, 0.1 * k, 0., 0.] };
            let ua = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 32, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            let ub = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&tint(1.0)), usage: wgpu::BufferUsages::UNIFORM });
            let group = |b: &wgpu::Buffer| device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &bgl, entries: &[wgpu::BindGroupEntry { binding: 0, resource: b.as_entire_binding() }] });
            let (ga, gb) = (group(&ua), group(&ub));
            let target = device.create_texture(&wgpu::TextureDescriptor { label: None, size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: fmt, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, texture_binding_view_dimension: None, view_formats: &[] });
            let view = target.create_view(&Default::default());
            let read = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 64 * 256, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
            queue.write_buffer(&ua, 0, bytemuck::cast_slice(&tint(0.0)));
            let pass = |e: &mut wgpu::CommandEncoder, g: &wgpu::BindGroup| {
                let mut p = e.begin_render_pass(&wgpu::RenderPassDescriptor { label: None, color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })], depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None });
                p.set_pipeline(&pipeline);
                p.set_vertex_buffer(0, vb.slice(..));
                p.set_bind_group(0, g, &[]);
                p.draw(0..3, 0..1);
            };
            let mut seg = device.create_command_encoder(&Default::default());
            pass(&mut seg, &ga);
            let mut last = device.create_command_encoder(&Default::default());
            pass(&mut last, &gb);
            last.copy_texture_to_buffer(target.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &read, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: None } }, size);
            if first {
                let l = last.finish();
                let s = seg.finish();
                queue.submit([s]).expect("GPU test submission failed");
                queue.submit([l]).expect("GPU test submission failed");
            } else {
                queue.submit([seg.finish()]).expect("GPU test submission failed");
                queue.submit([last.finish()]).expect("GPU test submission failed");
            }
            read.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
            device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(60)) }).unwrap();
            let px = read.slice(..).get_mapped_range().expect("mapped readback").to_vec();
            read.unmap();
            px
        };
        let before = draw(false);
        let after = draw(true);
        let distinct = before.chunks(4).collect::<std::collections::BTreeSet<_>>().len();
        assert!(distinct >= 3, "zero init, the segment draw and the last draw are visible ({distinct} colours)");
        assert!(before == after, "finishing the last encoder first gives the same pixels");
    }

    /// bundles cut 4: a vertex buffer destroyed after its native bundle was recorded and
    /// validated still makes the next execution a validation error (destroying needs the exclusive
    /// snatch lock, which advances the snatch epoch). D3D12 WARP device (CPU).
    #[test]
    #[ignore = "D3D12 WARP device (CPU)"]
    #[cfg(windows)]
    fn native_destroyed_buffer_still_fails_on_warp() {
        use wgpu::util::DeviceExt as _;
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::DX12;
        desc.flags = wgpu::InstanceFlags::empty();
        let instance = wgpu::Instance::new(desc);
        let adapter = block(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::LowPower, force_fallback_adapter: true, compatible_surface: None, apply_limit_buckets: false })).unwrap();
        assert_eq!(adapter.get_info().device_type, wgpu::DeviceType::Cpu, "WARP only");
        let (device, queue) = block(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let fmt = wgpu::TextureFormat::Rgba8Unorm;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("epoch"),
            source: wgpu::ShaderSource::Wgsl("@vertex fn vs(@location(0) p: vec2<f32>) -> @builtin(position) vec4<f32> { return vec4<f32>(p, 0.0, 1.0); }
@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0, 0.5, 0.25, 1.0); }".into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("epoch"),
            layout: None,
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 8, step_mode: wgpu::VertexStepMode::Vertex, attributes: &wgpu::vertex_attr_array![0 => Float32x2] })] },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &[Some(fmt.into())] }),
            multiview_mask: None,
            cache: None,
        });
        let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: bytemuck::cast_slice(&[-1f32, -1., 1., -1., 0., 1.]), usage: wgpu::BufferUsages::VERTEX });
        let mut enc = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor { label: Some("epoch bundle"), color_formats: &[Some(fmt)], depth_stencil: None, sample_count: 1, multiview: None });
        enc.set_pipeline(&pipeline);
        enc.set_vertex_buffer(0, vb.slice(..));
        for _ in 0..4 {
            enc.draw(0..3, 0..1);
        }
        let bundle = enc.finish(&wgpu::RenderBundleDescriptor { label: Some("epoch bundle") });
        let target = device.create_texture(&wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width: 16, height: 16, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: fmt, usage: wgpu::TextureUsages::RENDER_ATTACHMENT, texture_binding_view_dimension: None, view_formats: &[] });
        let view = target.create_view(&Default::default());
        let run = || -> Option<wgpu::Error> {
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let mut e = device.create_command_encoder(&Default::default());
            {
                let mut pass = e.begin_render_pass(&wgpu::RenderPassDescriptor { label: None, color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })], depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None });
                pass.execute_bundles([&bundle]);
            }
            let Some(sub) = queue.submit([e.finish()]) else {
                // The destroyed-buffer case may fail validation before the submission starts.
                return Some(block(scope.pop()).expect("submission failed without a validation error"));
            };
            device.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(std::time::Duration::from_secs(60)) }).unwrap();
            block(scope.pop())
        };
        wgpu_hal::dx12::set_native_allowed1253(true);
        assert!(run().is_none(), "first execution (records the native bundle) is valid");
        assert!(run().is_none(), "second execution (validated epoch) is valid");
        vb.destroy();
        assert!(run().is_some(), "an execution after the vertex buffer was destroyed is a validation error");
    }
}
