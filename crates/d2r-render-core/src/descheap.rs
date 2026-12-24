//! perfb descheap: the bound-window cap respects the shader-visible
//! descriptor heap.
//!
//! GPU result (hold d1, 2026-11-22, user recipe): every bind group keeps its CBV/SRV/UAV views in the one
//! shader-visible heap of the DX12 device (1,000,000 descriptors, `max_non_sampler_bindings`) until it is
//! dropped. 12 bound windows held 411k descriptors (foliage draw groups 347k, 878b Standard 39k, 895
//! casters 18k), 16 windows 482k: about 34k descriptors per bound window, released only on eviction. The
//! VRAM guard allows 51 windows bound + pending, so a walk with mode switches can fill the heap. Then
//! `create_bind_group` fails with OutOfMemory and wgpu-core loses the device ("device lost: Out of
//! memory"; the next draw group creation reports "invalid").
//!
//! Policy (AUTHORED host limit, not an original value): the window cap is the VRAM cap, lowered to the
//! bound windows plus the windows that still fit into [`BUDGET_FRACTION`] of the heap at
//! [`NEW_WINDOW_MARGIN`] times the mean descriptors per bound window. Above the cap the existing room
//! and idle evictions of the scene run as for the VRAM cap. Rendering is unchanged; a window that does not
//! fit stays unbound (a missing window) instead of a lost device. `D2R_DESCHEAP=0` turns it off.
//! The heap counter comes from the authored wgpu-hal edit `shader_visible_views` (DX12 only).
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::OnceLock;

/// AUTHORED host limit: share of the shader-visible heap that bound windows may plan to fill.
pub const BUDGET_FRACTION: f64 = 0.85;
/// AUTHORED host limit: a window still to bind is planned at this multiple of the bound windows' mean.
pub const NEW_WINDOW_MARGIN: f64 = 1.5;

pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_DESCHEAP").map_or(true, |v| v != "0"))
}

/// The heap share in use: [`BUDGET_FRACTION`], or `D2R_DESCHEAP=<0..1>` for a test hold that
/// makes the cap engage early (a value of 1 or above, or not a number, keeps the authored share).
pub fn fraction() -> f64 {
    static F: OnceLock<f64> = OnceLock::new();
    *F.get_or_init(|| {
        std::env::var("D2R_DESCHEAP").ok().and_then(|v| v.trim().parse::<f64>().ok()).filter(|f| *f > 0.0 && *f < 1.0).unwrap_or(BUDGET_FRACTION)
    })
}

/// (used, total) descriptors of the shader-visible CBV/SRV/UAV heap; (0, 0) when unknown.
pub fn views() -> (u64, u64) {
    #[cfg(windows)]
    {
        wgpu::hal::dx12::shader_visible_views1248()
    }
    #[cfg(not(windows))]
    {
        (0, 0)
    }
}

/// Window cap for `bound` bound windows at heap fill (`used`, `total`), never above `base`.
/// None: no estimate yet (no window bound or heap size unknown).
pub fn cap_for(used: u64, total: u64, bound: usize, base: usize, fraction: f64) -> Option<usize> {
    if bound == 0 || total == 0 {
        return None;
    }
    let mean = used as f64 / bound as f64;
    let room = (total as f64 * fraction - used as f64).max(0.0);
    let more = if mean > 0.0 { (room / (mean * NEW_WINDOW_MARGIN)).floor() as usize } else { base };
    Some(bound.saturating_add(more).min(base).max(1))
}

static LAST: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5]; // used, total, bound, cap, base
static LOWERED: AtomicU64 = AtomicU64::new(0);

/// scene.rs HOOK, once per streaming frame: `base` (the VRAM guard's current cap) and `ledger` (the upload ledger's
/// windows), each lowered to what the heap still holds for `bound` bound windows.
pub fn apply(base: usize, ledger: usize, bound: usize) -> (usize, usize) {
    if !on() {
        return (base, ledger);
    }
    let (used, total) = views();
    let (cap, view_cap) = caps(used, total, bound, base, ledger, fraction());
    if cap < base && LOWERED.fetch_add(1, Relaxed) == 0 {
        println!(
            "906 DESCHEAP first cap below the VRAM cap: {bound} bound windows hold {used} of {total} shader-visible descriptors; window cap {cap} (VRAM cap {base}; AUTHORED {:.0} % of the heap, new windows at {NEW_WINDOW_MARGIN} x the mean; D2R_DESCHEAP=0 off)",
            fraction() * 100.0
        );
    }
    for (a, v) in LAST.iter().zip([used, total, bound as u64, cap as u64, base as u64]) {
        a.store(v, Relaxed);
    }
    (cap, view_cap)
}

fn caps(used: u64, total: u64, bound: usize, base: usize, ledger: usize, fraction: f64) -> (usize, usize) {
    let view_cap = cap_for(used, total, bound, ledger, fraction).unwrap_or(ledger);
    (view_cap.min(base), view_cap)
}

pub fn line(t: f64, used: u64, total: u64, bound: u64, cap: u64, base: u64, lowered: u64, on: bool) -> String {
    let pct = if total > 0 { used as f64 * 100.0 / total as f64 } else { 0.0 };
    let per = if bound > 0 { used / bound } else { 0 };
    format!(
        "906 DESCHEAP t {t:.0} s: shader-visible views {used} / {total} ({pct:.1} %), {bound} bound windows (~{per} each); window cap {cap} of VRAM cap {base}, lowered on {lowered} frames ({})",
        if on { "descheap on, D2R_DESCHEAP=0 off" } else { "descheap OFF: counting only" }
    )
}

/// Every 10 s from the 906 GPUMEM report.
pub fn report(t: f64) {
    let (used, total) = views();
    if total == 0 {
        return;
    }
    let v: Vec<u64> = LAST.iter().map(|a| a.load(Relaxed)).collect();
    println!("{}", line(t, used, total, v[2], v[3], v[4], LOWERED.load(Relaxed), on()));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cap_follows_the_heap_fill() {
        // d1 at 71 s: 12 windows, 411392 of 1M descriptors; VRAM cap 51.
        assert_eq!(cap_for(411_392, 1_000_000, 12, 51, BUDGET_FRACTION), Some(12 + 8));
        // Full enough: no further window.
        assert_eq!(cap_for(840_000, 1_000_000, 24, 51, BUDGET_FRACTION), Some(24));
        // Over the budget (evicting): the cap is the bound count, the scene evicts only for room.
        assert_eq!(cap_for(900_000, 1_000_000, 26, 51, BUDGET_FRACTION), Some(26));
        // Small windows: the VRAM cap stays the limit.
        assert_eq!(cap_for(20_000, 1_000_000, 10, 51, BUDGET_FRACTION), Some(51));
        // No estimate yet.
        assert_eq!(cap_for(0, 1_000_000, 0, 51, BUDGET_FRACTION), None);
        assert_eq!(cap_for(5, 0, 3, 51, BUDGET_FRACTION), None);
        // Windows in view pass the budget's cap, never the heap's.
        assert_eq!(caps(20_000, 1_000_000, 10, 4, 64, BUDGET_FRACTION), (4, 64));
        assert_eq!(caps(840_000, 1_000_000, 24, 51, 64, BUDGET_FRACTION), (24, 24));
        assert_eq!(caps(0, 0, 0, 4, 64, BUDGET_FRACTION), (4, 64));
        // Test share 0.3: 12 windows at 411k already exceed it.
        assert_eq!(cap_for(411_392, 1_000_000, 12, 51, 0.3), Some(12));
        let l = line(71.0, 411_392, 1_000_000, 12, 20, 51, 3, true);
        assert!(l.contains("41.1 %") && l.contains("~34282 each") && l.contains("window cap 20 of VRAM cap 51"), "{l}");
    }
}
