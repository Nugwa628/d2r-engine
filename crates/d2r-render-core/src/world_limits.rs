//! world step 2 (monster): the world renderer's host limits, terrain ring order and frame watchdog in the
//! engine, so every host of the world frame (the d2r-es viewer, the parity client) applies the same rules.
//!
//! Moved without change from the d2r-es viewer's `scene.rs` (texts, AUTHORED values, env names, log lines and
//! tests are the viewer's). Adaptations, all marked `world`: the watchdog's exit is a host hook (the viewer
//! passes its stdout relay settle + exit code 3), and the scene's two direct uses of the watchdog statics are the
//! functions [`heartbeat_beat`] and [`take_hold_credit_ms`]. Domain neutral: pure CPU, std + serde_json.

use crate::map_viewer::{demand_tier, Class};
use serde_json::Value;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// 908-int4: upload ledger resource entries. A window holds ~360 entries (pinned: 2854 for
/// 8 windows); the former constant 4096 capped residency at ~11 windows and stalled every
/// further pending upload (int4 run 2: ledger 4096/4096, GW16, uploads 495 frames median).
/// The joined camp + Blood Moor + Cold Plains plan
/// has windows of up to 1765 resources (uploadprobe, cold-walk-3101 on bin-28; 44 windows,
/// median ~800). 400 per window filled the ledger at 7824/7824 entries with only 3.8 GiB of
/// destination bytes charged, and every pending upload waited ("destination ledger full") until
/// bound windows were evicted. The per-window allowance covers the largest window measured; the
/// byte ledger and the VRAM window cap stay the memory limits.
pub const LEDGER_ENTRIES_PER_WINDOW: usize = 1800;
/// The stall line names a full upload ledger when the last background step of a
/// pending upload was refused by it (entry count or destination bytes).
pub fn upload_ledger_hint(progress: &Value) -> Option<String> {
    if progress["last"].as_str() != Some("destination ledger full") {
        return None;
    }
    let pair = |k: &str| (progress["ledger"][k][0].as_u64().unwrap_or(0), progress["ledger"][k][1].as_u64().unwrap_or(0));
    let (n, max) = pair("entries");
    if max > 0 && n >= max {
        return Some(format!("upload ledger ENTRIES full ({n}/{max}; LEDGER_ENTRIES_PER_WINDOW {LEDGER_ENTRIES_PER_WINDOW}, AUTHORED host limit)"));
    }
    let (b, bmax) = pair("destination");
    Some(format!("upload ledger destination BYTES full ({:.2}/{:.2} GiB, --upload-dest-mib)", b as f64 / (1u64 << 30) as f64, bmax as f64 / (1u64 << 30) as f64))
}
pub fn window_resource_limit(gpu_windows: usize) -> usize {
    (gpu_windows * LEDGER_ENTRIES_PER_WINDOW + 1024).clamp(4096, 65536)
}
#[cfg(test)]
mod ledger_entries_tests {
    use super::*;
    #[test]
    fn entries_cover_the_largest_measured_window_per_slot() {
        // 17 windows (VRAM cap of the 5080 host): 12 bound + 3 pending windows of the joined plan
        // held 7824 entries under the former 400/window rule.
        assert_eq!(window_resource_limit(17), 31624);
        assert!(window_resource_limit(17) >= 17 * 1765);
        assert_eq!(window_resource_limit(1), 4096);
        assert_eq!(window_resource_limit(64), 65536);
    }
    #[test]
    fn stall_hint_names_the_full_ledger() {
        let entries = serde_json::json!({"last":"destination ledger full","ledger":{"destination":[3u64 << 30, 16u64 << 30],"entries":[7824,7824]}});
        assert!(upload_ledger_hint(&entries).unwrap().contains("ENTRIES full (7824/7824"));
        let bytes = serde_json::json!({"last":"destination ledger full","ledger":{"destination":[16u64 << 30, 16u64 << 30],"entries":[100,7824]}});
        assert!(upload_ledger_hint(&bytes).unwrap().contains("BYTES full"));
        assert!(upload_ledger_hint(&serde_json::json!({"last":"staged"})).is_none());
    }
}
/// arrow VRAM guard (AUTHORED host limits, no rendering change). The GPU window cap
/// (bound + pending uploads) comes from the adapter's local video memory budget (DXGI
/// local segment group budget: the OS's share of the adapter's dedicated memory for this
/// process). Measured (showcase3101b, bin-9): 0.64 GiB device memory per bound window
/// (4.48 GiB for 7), and a pending upload allocates its destination before it binds
/// (8 bound + 17 pending: device 4.5 -> 11 GiB, uploads stalled, the process hung in the
/// driver holding 12 GB VRAM). Budget minus a fixed base reserve, divided by the window
/// estimate, floored at VRAM_WINDOWS_MIN.
/// The estimate is 256 MiB, from the
/// measured growth per added GPU window with the 900c arena: pack cold p2 22:18 MEMSTAT
/// 0.12 GiB DXGI local / 0.16 GiB render alloc per window (frames 390 -> 799, 9 -> 17 windows);
/// camp walk 51warmb 0.14 / 0.19 GiB (frames 272 -> 1105, 8 -> 17). Was 768 MiB (the bin-9
/// measurement above): it capped this 14.85 GiB budget at 17 windows, fewer than the walk's
/// Visible set, and a walk-direction window waited 121 frames for a slot (cold p2 hole 1.46 s).
/// Env override D2R_VRAM_WINDOW_MIB. The DXGI usage guard (`over`: usage + headroom > budget
/// holds non-visible uploads) stays the safety net.
pub const VRAM_WINDOW_EST: u64 = 256 << 20;
/// The window estimate in bytes: D2R_VRAM_WINDOW_MIB (MiB, > 0) or VRAM_WINDOW_EST.
pub fn vram_window_est(env: Option<&str>) -> u64 {
    env.and_then(|v| v.trim().parse::<u64>().ok()).filter(|m| *m > 0).map_or(VRAM_WINDOW_EST, |m| m << 20)
}
/// The terrain ring edge VRAM_WINDOW_EST was measured with (the former fixed ring, 2304 texels).
pub const VRAM_EST_RING_TEXELS: u32 = 2304;
/// Bytes of one window's terrain ring pair (slots 35/36): two n x n RGBA8 textures with two mips,
/// 2 * 4 * n^2 * 1.25 = 10 n^2 (2304: 50.6 MiB, 3024: 87.2 MiB, 5904: 332.4 MiB).
pub fn ring_pair_bytes(n: u32) -> u64 {
    10 * u64::from(n) * u64::from(n)
}
/// L11perf (PF3, AUTHORED host policy): the window estimate for the planned ring edge. The
/// 256 MiB estimate was measured at the 2304 ring; the game-size ring (ring, default since
/// 2026-12-11) grows every window's ring pair (5904 at 3840x2160: +281.8 MiB), so the fixed
/// estimate let 51 windows through on a 14.85 GiB budget while one 4K window's ring alone is
/// 332 MiB (mem-footprint 1212: 7.3 GiB of terrain pairs for 22 windows at 4K). Adds the ring
/// pair growth over the measured ring; D2R_VRAM_WINDOW_MIB still wins, `ring_scaled` false
/// (D2R_VRAM_RING_EST=0) keeps the former fixed estimate.
pub fn vram_window_est_at(env: Option<&str>, ring_scaled: bool, ring: u32) -> u64 {
    let overridden = env.and_then(|v| v.trim().parse::<u64>().ok()).is_some_and(|m| m > 0);
    if overridden || !ring_scaled {
        return vram_window_est(env);
    }
    VRAM_WINDOW_EST + ring_pair_bytes(ring).saturating_sub(ring_pair_bytes(VRAM_EST_RING_TEXELS))
}
pub const VRAM_BASE_RESERVE: u64 = 2 << 30;
pub const VRAM_WINDOWS_MIN: usize = 4;
/// AUTHORED host limit: pending uploads and no window bound for this long = upload stall;
/// the viewer exits with a message instead of growing VRAM and hanging.
pub const UPLOAD_STALL_S: u64 = 30;
/// AUTHORED host limit: no frame reached the streaming step for this long after the first
/// frame = frame-thread hang; a watchdog thread prints the fact and exits the process.
pub const FRAME_HANG_S: u64 = 120;
/// follow step 4, AUTHORED host limit (user-confirm list): idle bound windows (not wanted for
/// `evict_after` frames) stay bound while at most this many windows are bound + pending; above it
/// the least recently wanted idle windows are evicted first. Before, every idle window was evicted
/// after 30 frames and re-uploaded 60-90 frames late when the walk came back (gate-walk-b24 walk
/// frames 1110-1170 and 3120-3150: 48-16 / 48-32 black). Env override D2R_GPU_IDLE_KEEP
/// (0 = the former rule). Clamped to the VRAM guard cap minus GPU_IDLE_KEEP_HEADROOM, so uploads
/// of wanted windows keep room without a room eviction.
pub const GPU_IDLE_KEEP_WINDOWS: usize = 12;
pub const GPU_IDLE_KEEP_HEADROOM: usize = 4;
pub fn gpu_idle_keep(env: Option<&str>, vram_cap: usize) -> usize {
    env.and_then(|v| v.trim().parse().ok()).unwrap_or(GPU_IDLE_KEEP_WINDOWS).min(vram_cap.saturating_sub(GPU_IDLE_KEEP_HEADROOM))
}
/// Idle windows (key, last wanted frame) to evict: least recently wanted first, until at most
/// `keep` windows remain of `occupied` (bound + pending).
pub fn idle_evictions(mut idle: Vec<(String, u64)>, occupied: usize, keep: usize) -> Vec<String> {
    idle.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
    idle.into_iter().take(occupied.saturating_sub(keep)).map(|(k, _)| k).collect()
}
pub fn vram_window_cap(budget: u64, est: u64) -> usize {
    ((budget.saturating_sub(VRAM_BASE_RESERVE) / est.max(1)) as usize).max(VRAM_WINDOWS_MIN)
}
/// Whether a window of demand `tier` may start its upload with `owned` upload owners. A window in view (tier 0) is
/// held only by `view_cap` (the ledger and the descriptor heap), every other one by the budget's `cap`.
pub fn window_admitted(tier: u8, owned: usize, cap: usize, view_cap: usize) -> bool {
    owned < if tier == 0 { view_cap } else { cap }
}
/// Whether a bound window may lose its slot to a request. One in view keeps it while `held` windows are below
/// `view_cap`: it would be admitted again at once.
pub fn yields_slot(class: Option<(Class, u64)>, held: usize, view_cap: usize) -> bool {
    held >= view_cap || class.is_none_or(|(c, rank)| demand_tier(c, rank) != 0)
}
/// Milliseconds since process start at the last frame's streaming step (0 = not armed).
static FRAME_HEARTBEAT_MS: AtomicU64 = AtomicU64::new(0);
/// The process clock (viewer prep P1: process start; world step 5d-2: one clock for the heartbeat, the scene and
/// the host, as in the viewer's main.rs before the split).
pub static PROCESS_T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
/// Milliseconds since the process start mark, for the priming timeline lines.
pub fn t_ms() -> f64 {
    PROCESS_T0.get().map_or(0., |t| t.elapsed().as_secs_f64() * 1e3)
}
fn heartbeat_now_ms() -> u64 {
    PROCESS_T0.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}
/// B10b site 40: the window loop waits for a presentable surface (minimised or occluded
/// window) without rendering a frame. Refresh and return whether the watchdog was already armed.
pub fn heartbeat_waiting() -> bool {
    let armed = FRAME_HEARTBEAT_MS.load(Ordering::Relaxed) != 0;
    if armed {
        heartbeat_beat();
    }
    armed
}
/// AUTHORED host limit (light1124 + arrow, 2026-11-19): a known long one-time step inside a
/// frame (DLSS NR feature creation took 76-77 s on the 5080 under load, and the frame watchdog
/// ended frame 0) holds the frame watchdog; the held step itself may take this long.
pub const FRAME_HOLD_S: u64 = 600;
/// Start (ms since process start) of the active [`WatchdogHold`], 0 = none.
static FRAME_HOLD_MS: AtomicU64 = AtomicU64::new(0);
/// Milliseconds the frame thread spent in ended [`WatchdogHold`]s that the upload stall timer has
/// not yet been credited with (a held step keeps the frame thread from taking upload stages).
static FRAME_HOLD_CREDIT_MS: AtomicU64 = AtomicU64::new(0);
/// Holds the frame watchdog for one named one-time step (limit [`FRAME_HOLD_S`]); on drop the
/// heartbeat restarts, so the rest of the frame gets the normal [`FRAME_HANG_S`].
pub struct WatchdogHold(Instant);
impl WatchdogHold {
    pub fn new(what: &str) -> Self {
        println!("906 frame watchdog held for {what} (AUTHORED limit {FRAME_HOLD_S} s)");
        FRAME_HOLD_MS.store(heartbeat_now_ms(), Ordering::Release);
        Self(Instant::now())
    }
}
impl Drop for WatchdogHold {
    fn drop(&mut self) {
        FRAME_HOLD_CREDIT_MS.fetch_add(self.0.elapsed().as_millis() as u64, Ordering::Relaxed);
        heartbeat_waiting();
        FRAME_HOLD_MS.store(0, Ordering::Release);
        println!("906 frame watchdog resumed after {:.1} s", self.0.elapsed().as_secs_f64());
    }
}
#[derive(Clone, Copy)]
struct FrameTimeout {
    now_ms: u64,
    heartbeat_ms: u64,
    hold_ms: u64,
    idle_s: u64,
}

fn watchdog_timeout(now_ms: u64, heartbeat_ms: u64, hold_ms: u64) -> Option<FrameTimeout> {
    let (since, limit) = if hold_ms == 0 {
        (heartbeat_ms, FRAME_HANG_S)
    } else {
        (hold_ms, FRAME_HOLD_S)
    };
    let idle_s = now_ms.saturating_sub(since) / 1000;
    (since != 0 && idle_s >= limit).then_some(FrameTimeout { now_ms, heartbeat_ms, hold_ms, idle_s })
}

fn sample_watchdog() -> Option<FrameTimeout> {
    // Read the clock first. A suspended monitor must not age an old heartbeat
    // against a clock read taken after it resumes.
    let now_ms = heartbeat_now_ms();
    let hold_ms = FRAME_HOLD_MS.load(Ordering::Acquire);
    let heartbeat_ms = FRAME_HEARTBEAT_MS.load(Ordering::Relaxed);
    watchdog_timeout(now_ms, heartbeat_ms, hold_ms)
}

/// An optional report of the hung process (installed by the host, e.g. the stacks of every thread), written after
/// the watchdog line and before the hang handler ends the process.
static HANG_REPORT: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Installs the report that runs once when the frame watchdog fires (the first installation stays).
pub fn set_hang_report(report: fn()) {
    let _ = HANG_REPORT.set(report);
}

fn hang_report_then(on_hang: fn()) -> impl FnOnce() {
    move || {
        if let Some(report) = HANG_REPORT.get() {
            report();
        }
        on_hang();
    }
}

fn check_frame_watchdog(
    mut sample: impl FnMut() -> Option<FrameTimeout>,
    mut diagnostic: impl Write,
    on_hang: impl FnOnce(),
) -> bool {
    // Progress may resume or switch to a held step during the first sample.
    let Some(timeout) = sample().and_then(|_| sample()) else { return false };
    let (state, limit_s) = if timeout.hold_ms == 0 {
        ("frame heartbeat stalled", FRAME_HANG_S)
    } else {
        ("held frame step stalled", FRAME_HOLD_S)
    };
    // The launcher records stderr separately. Stdout forwarding may be the
    // stalled operation, and a closed diagnostic stream must not prevent exit.
    let _ = writeln!(
        diagnostic,
        "906 FRAME WATCHDOG: {state} for {} s (host limit {limit_s} s, pid {}, sample_ms {}, heartbeat_ms {}, hold_ms {})",
        timeout.idle_s, std::process::id(), timeout.now_ms, timeout.heartbeat_ms, timeout.hold_ms,
    );
    on_hang();
    true
}

/// Starts one monitor for the process-wide heartbeat, shared by all scenes.
/// The host owns shutdown after a confirmed timeout (the viewer settles its relay).
pub fn start_frame_watchdog(on_hang: fn()) {
    if let Err(e) = start_frame_watchdog_checked(on_hang) { crate::host_jobs::record_failure(e); }
}
pub fn start_frame_watchdog_checked(on_hang: fn()) -> Result<(), String> {
    static STARTED: AtomicBool = AtomicBool::new(false);
    let owner = crate::host_jobs::WorkerOwner::capture();
    if let Some(stop) = owner.monitor() {
        if !stop.claim() { return Ok(()); }
        if STARTED.swap(true, Ordering::AcqRel) {
            return Err("previous frame watchdog still active".into());
        }
        // The lifetime guard crosses spawn. A refused spawn drops it on this thread.
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FRAME_HEARTBEAT_MS.store(0, Ordering::Release);
                FRAME_HOLD_MS.store(0, Ordering::Release);
                FRAME_HOLD_CREDIT_MS.store(0, Ordering::Release);
                STARTED.store(false, Ordering::Release);
            }
        }
        let reset = Reset;
        FRAME_HEARTBEAT_MS.store(0, Ordering::Release);
        FRAME_HOLD_MS.store(0, Ordering::Release);
        FRAME_HOLD_CREDIT_MS.store(0, Ordering::Release);
        let _ = PROCESS_T0.get_or_init(Instant::now);
        if let Err(e) = owner.spawn("906-frame-watchdog".into(), move || {
            let _guard = reset;
            while !stop.wait(Duration::from_secs(5)) {
                if check_frame_watchdog(sample_watchdog, io::stderr(), hang_report_then(on_hang)) { break; }
            }
        }) {
            return Err(format!("frame watchdog spawn: {e}"));
        }
        return Ok(());
    }
    if STARTED.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    let _ = PROCESS_T0.get_or_init(Instant::now);
    let result = std::thread::Builder::new().name("906-frame-watchdog".into()).spawn(move || loop {
        std::thread::sleep(Duration::from_secs(5));
        if check_frame_watchdog(sample_watchdog, io::stderr(), hang_report_then(on_hang)) {
            break;
        }
    });
    if result.is_err() {
        STARTED.store(false, Ordering::Release);
    }
    Ok(())
}

/// The frame thread reached its streaming step (arms and feeds the watchdog).
pub fn heartbeat_beat() {
    FRAME_HEARTBEAT_MS.fetch_max(heartbeat_now_ms(), Ordering::Relaxed);
}

/// The last heartbeat in milliseconds since the process start mark (plus one); 0 while the watchdog is not armed.
pub fn heartbeat_ms() -> u64 {
    FRAME_HEARTBEAT_MS.load(Ordering::Relaxed)
}

#[cfg(test)]
mod watchdog_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn only_armed_expired_frames_or_holds_time_out() {
        assert!(watchdog_timeout(900_000, 0, 0).is_none());
        assert!(watchdog_timeout(50, 55, 0).is_none());
        assert!(watchdog_timeout(120_999, 1_000, 0).is_none());
        assert_eq!(watchdog_timeout(121_000, 1_000, 0).unwrap().idle_s, 120);
        assert!(watchdog_timeout(601_999, 1_000, 2_000).is_none());
        assert_eq!(watchdog_timeout(602_000, 1_000, 2_000).unwrap().idle_s, 600);
    }

    #[test]
    fn resumed_frame_or_new_hold_cancels_the_timeout() {
        for (heartbeat, hold) in [(122_000, 0), (1, 122_000)] {
            let samples = &mut [(122_000, 1, 0), (122_001, heartbeat, hold)].into_iter();
            let expired = || {
                let (now, heartbeat, hold) = samples.next().unwrap();
                watchdog_timeout(now, heartbeat, hold)
            };
            let mut report = Vec::new();
            assert!(!check_frame_watchdog(expired, &mut report, || panic!("unexpected shutdown")));
            assert!(report.is_empty());
        }
    }

    #[test]
    fn a_confirmed_timeout_reports_sample_and_calls_shutdown() {
        let shutdown = Cell::new(false);
        let mut report = Vec::new();
        assert!(check_frame_watchdog(|| watchdog_timeout(122_000, 1, 0), &mut report, || shutdown.set(true)));
        assert!(shutdown.get());
        let report = String::from_utf8(report).unwrap();
        assert!(report.contains("frame heartbeat stalled for 121 s"));
        assert!(report.contains("sample_ms 122000, heartbeat_ms 1, hold_ms 0"));
    }

    #[test]
    fn closing_the_diagnostic_pipe_does_not_prevent_shutdown() {
        struct ClosedPipe;
        impl Write for ClosedPipe {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::from_raw_os_error(232))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let shutdown = Cell::new(false);
        assert!(check_frame_watchdog(|| watchdog_timeout(122_000, 1, 0), ClosedPipe, || shutdown.set(true)));
        assert!(shutdown.get());
    }
}

/// world: milliseconds of ended held steps not yet credited to the upload stall timer, taken (was the
/// scene's `FRAME_HOLD_CREDIT_MS.swap(0, Relaxed)`).
pub fn take_hold_credit_ms() -> u64 {
    FRAME_HOLD_CREDIT_MS.swap(0, std::sync::atomic::Ordering::Relaxed)
}

/// Terrain bank ring windows per frame. The 878 traversal
/// host used 8; the viewer binds up to its GPU window cap, so the ring follows that cap.
pub const TERRAIN_RING_MIN: u32 = 8;
pub const TERRAIN_RING_MAX: u32 = 256;
pub fn terrain_ring_windows(gpu_windows: usize) -> u32 {
    (gpu_windows.min(TERRAIN_RING_MAX as usize) as u32).max(TERRAIN_RING_MIN)
}

pub struct TerrainDrawOrder<'a> {
    pub drawn: Vec<&'a str>,
    pub skipped: Vec<&'a str>,
}
/// Draw-test windows (key, [min x, min z, max x, max z])
/// ordered by ground distance from the eye (0 inside the window), key as tie break; the first
/// `cap` draw, the rest are skipped (farthest).
pub fn terrain_draw_order<'a>(eye_xz: [f32; 2], windows: impl Iterator<Item = (&'a str, [f32; 4])>, cap: usize) -> TerrainDrawOrder<'a> {
    let d2 = |b: &[f32; 4]| {
        let dx = (b[0] - eye_xz[0]).max(eye_xz[0] - b[2]).max(0.);
        let dz = (b[1] - eye_xz[1]).max(eye_xz[1] - b[3]).max(0.);
        dx * dx + dz * dz
    };
    let mut v: Vec<(f32, &'a str)> = windows.map(|(k, b)| (d2(&b), k)).collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)));
    let skipped = v.split_off(cap.min(v.len())).into_iter().map(|x| x.1).collect();
    TerrainDrawOrder { drawn: v.into_iter().map(|x| x.1).collect(), skipped }
}

/// Eye position from a row-vector LH view (inverse of the rotation part).
pub fn eye_of(view: &[f32; 16]) -> [f32; 3] {
    let t = [view[12], view[13], view[14]];
    // eye = -t * R^T for an orthonormal R (rows 0..2, columns 0..2).
    std::array::from_fn(|i| -(t[0] * view[i * 4] + t[1] * view[i * 4 + 1] + t[2] * view[i * 4 + 2]))
}

#[cfg(test)]
mod idle_keep_tests {
    use super::*;

    /// follow step 4: idle windows are evicted only above the keep count, least recently
    /// wanted first; keep 0 is the former rule (every idle window).
    #[test]
    fn idle_evictions_above_keep_only() {
        let idle = vec![("48-32".to_string(), 900), ("80-80".to_string(), 100), ("48-16".to_string(), 500)];
        assert!(idle_evictions(idle.clone(), 12, 12).is_empty());
        assert_eq!(idle_evictions(idle.clone(), 14, 12), vec!["80-80", "48-16"]);
        assert_eq!(idle_evictions(idle.clone(), 20, 12), vec!["80-80", "48-16", "48-32"]);
        assert_eq!(idle_evictions(idle, 5, 0), vec!["80-80", "48-16", "48-32"]);
    }

    /// root 22:24 A: the cap arithmetic with the 256 MiB estimate and the env override.
    #[test]
    fn vram_cap_from_estimate() {
        let gib = 1u64 << 30;
        let budget = 14.85 * gib as f64;
        // This host (RTX 5080, 14.85 GiB budget): (14.85 - 2) / 0.25 = 51 windows; 768 MiB gave 17.
        assert_eq!(vram_window_cap(budget as u64, VRAM_WINDOW_EST), 51);
        assert_eq!(vram_window_cap(budget as u64, 768 << 20), 17);
        // A small card stays at the floor.
        assert_eq!(vram_window_cap(2 * gib, VRAM_WINDOW_EST), VRAM_WINDOWS_MIN);
        assert_eq!(vram_window_cap(3 * gib, VRAM_WINDOW_EST), VRAM_WINDOWS_MIN);
        assert_eq!(vram_window_cap(6 * gib, VRAM_WINDOW_EST), 16);
        // Env override (MiB); junk, empty and 0 keep the constant.
        assert_eq!(vram_window_est(None), 256 << 20);
        assert_eq!(vram_window_est(Some("768")), 768 << 20);
        assert_eq!(vram_window_est(Some(" 512 ")), 512 << 20);
        assert_eq!(vram_window_est(Some("0")), VRAM_WINDOW_EST);
        assert_eq!(vram_window_est(Some("junk")), VRAM_WINDOW_EST);
        assert_eq!(vram_window_cap(budget as u64, vram_window_est(Some("768"))), 17);
    }

    /// Uploads that start for `wanted` (class, rank) in demand order, with the bound windows that yield their slot.
    fn admit(wanted: &[(Class, u64)], cap: usize, view_cap: usize) -> Vec<(Class, u64)> {
        let mut held: Vec<(Class, u64)> = Vec::new();
        for &c in wanted {
            let tier = demand_tier(c.0, c.1);
            while held.len() >= cap {
                let names: Vec<String> = (0..held.len()).map(|i| i.to_string()).collect();
                let bound = names.iter().zip(&held).filter(|(_, h)| yields_slot(Some(**h), held.len(), view_cap)).map(|(n, h)| (n.as_str(), Some(*h), 0));
                let Some(i) = crate::map_viewer::room_victim(bound, c).map(|n| n.parse::<usize>().unwrap()) else { break };
                held.remove(i);
            }
            if window_admitted(tier, held.len(), cap, view_cap) {
                held.push(c);
            }
        }
        held
    }

    /// The hang of a small budget: seven windows in view, a cap of four, and a world that never appeared.
    #[test]
    fn windows_in_view_pass_the_budget_cap() {
        let view: Vec<_> = (0..7).map(|i| (Class::Visible, i * 200)).collect();
        let ring: Vec<_> = (0..60).map(|i| (Class::Ring, i)).collect();
        let far_first: Vec<_> = view.iter().rev().copied().collect();
        for (gib, cap) in [(2.5, 4), (3., 4), (4., 8), (16., 56)] {
            assert_eq!(vram_window_cap((gib * (1u64 << 30) as f64) as u64, VRAM_WINDOW_EST), cap, "{gib} GiB");
            for wanted in [[&view[..], &ring].concat(), [&far_first[..], &ring].concat(), [&ring[..], &view].concat()] {
                let held = admit(&wanted, cap, 64);
                assert!(view.iter().all(|v| held.contains(v)), "{gib} GiB: every window in view");
                assert_eq!(held.len(), cap.max(view.len()), "{gib} GiB: the others only up to the cap");
            }
        }
    }

    #[test]
    fn the_ledger_holds_windows_in_view_too() {
        let view: Vec<_> = (0..80).map(|i| (Class::Visible, i * 200)).collect();
        let held = admit(&view, 4, 64);
        assert_eq!(held, view[..64], "the nearest ones");
        assert!(window_admitted(0, 63, 4, 64) && !window_admitted(0, 64, 4, 64));
        assert!(!window_admitted(1, 4, 4, 64), "lookahead stays under the budget cap");
        assert!(!window_admitted(2, 4, 4, 64), "so does an off-screen footprint corner");
    }

    /// L11perf (PF3): the estimate follows the planned terrain ring edge, so the game-size
    /// 4K ring (5904) caps the 14.85 GiB budget at 24 windows instead of 51.
    #[test]
    fn vram_cap_follows_the_ring_l11perf() {
        let budget = (14.85 * (1u64 << 30) as f64) as u64;
        assert_eq!(ring_pair_bytes(2304), 53_084_160);
        assert_eq!(ring_pair_bytes(5904), 348_572_160);
        assert_eq!(vram_window_est_at(None, true, 2304), VRAM_WINDOW_EST);
        assert_eq!(vram_window_est_at(None, true, 1152), VRAM_WINDOW_EST, "a smaller ring never lowers the measured estimate");
        let uhd = vram_window_est_at(None, true, 5904);
        assert_eq!(uhd, VRAM_WINDOW_EST + 295_488_000);
        assert_eq!(vram_window_cap(budget, uhd), 24);
        assert_eq!(vram_window_cap(budget, vram_window_est_at(None, true, 3024)), 44);
        // Off switch and the explicit MiB override keep their former values.
        assert_eq!(vram_window_est_at(None, false, 5904), VRAM_WINDOW_EST);
        assert_eq!(vram_window_cap(budget, vram_window_est_at(None, false, 5904)), 51);
        assert_eq!(vram_window_est_at(Some("768"), true, 5904), 768 << 20);
        assert_eq!(vram_window_est_at(Some("junk"), true, 5904), uhd);
        // An 8 GiB card at 4K: (8 - 2) GiB / 537.8 MiB = 11 windows, above the floor.
        assert_eq!(vram_window_cap(8 << 30, uhd), 11);
    }

    /// The env override wins over the constant; both are clamped to the VRAM cap minus headroom.
    #[test]
    fn idle_keep_env_and_clamp() {
        assert_eq!(gpu_idle_keep(None, 17), GPU_IDLE_KEEP_WINDOWS.min(17 - GPU_IDLE_KEEP_HEADROOM));
        assert_eq!(gpu_idle_keep(Some("0"), 17), 0);
        assert_eq!(gpu_idle_keep(Some("8"), 17), 8);
        assert_eq!(gpu_idle_keep(Some("40"), 17), 13);
        assert_eq!(gpu_idle_keep(Some("junk"), 6), 2);
    }
}

#[cfg(test)]
mod terrainring_tests {
    use super::*;

    /// 14 draw-test windows against a cap of 8 (the user's zip -12 HUD: VISIBLE 14,
    /// T8). The window under the eye and its neighbours draw; the farthest are the skipped ones,
    /// whatever their key strings (lexicographic order used to drop "1120-Ã¢â‚¬Â¦" before "960-Ã¢â‚¬Â¦").
    #[test]
    fn nearest_windows_draw_first_under_a_cap() {
        let w = 160_f32;
        let eye = [712.9_f32, 470.5];
        let mut keys = vec![];
        for gx in 0..7 {
            for gz in 1..3 {
                keys.push((format!("{}-{}", gx * 16, gz * 16), [gx as f32 * w, gz as f32 * w, (gx + 1) as f32 * w, (gz + 1) as f32 * w]));
            }
        }
        assert_eq!(keys.len(), 14);
        let o = terrain_draw_order(eye, keys.iter().map(|(k, b)| (k.as_str(), *b)), 8);
        assert_eq!(o.drawn.len(), 8);
        assert_eq!(o.skipped.len(), 6);
        assert_eq!(o.drawn[0], "64-32", "the window under the eye draws first");
        assert!(o.drawn.contains(&"48-16") && o.drawn.contains(&"80-16") && o.drawn.contains(&"64-16"));
        assert!(o.skipped.contains(&"0-16") && o.skipped.contains(&"0-32"), "the farthest windows are dropped");
        // Lexicographic order (the former loop) would have kept "0-16".."32-32" and dropped "64-32".
        let mut lex: Vec<&str> = keys.iter().map(|(k, _)| k.as_str()).collect();
        lex.sort();
        assert!(!lex[..8].contains(&"64-32"));
    }

    /// The ring follows the GPU window cap (zip -12 RTX 3090: 51), so a full bound set never overflows.
    #[test]
    fn ring_covers_the_window_cap() {
        assert_eq!(terrain_ring_windows(51), 51);
        assert_eq!(terrain_ring_windows(2), TERRAIN_RING_MIN);
        assert_eq!(terrain_ring_windows(10_000), TERRAIN_RING_MAX);
        let b = |x: f32| (format!("{x}"), [x, 0., x + 160., 160.]);
        let ws: Vec<_> = (0..51).map(|i| b(i as f32 * 160.)).collect();
        let o = terrain_draw_order([0., 0.], ws.iter().map(|(k, b)| (k.as_str(), *b)), terrain_ring_windows(51) as usize);
        assert!(o.skipped.is_empty());
    }
}
