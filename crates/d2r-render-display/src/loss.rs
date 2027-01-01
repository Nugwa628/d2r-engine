//! perfb Part O (zip -48 / -50 device lost "Out of memory"): the loss block.
//!
//! When the device is lost, one block of `906 LOSS` lines states what the run could not say before:
//! - the D3D12 device removed reason (`ID3D12Device::GetDeviceRemovedReason`): `S_OK` means D3D12 did NOT
//!   remove the device, so the loss was wgpu-core's reaction to a failed call (for example `E_OUTOFMEMORY` from a
//!   heap, descriptor or command allocator); a DXGI code means the driver removed the device;
//! - the last uncaptured wgpu error (with its label) and the last `906WGPU ERROR` log line, and their counts;
//! - both DXGI video memory segment groups (local, non-local: usage / budget, `QueryVideoMemoryInfo`);
//! - the process commit (private bytes) and the system commit limit / used / available (`906 SYSMEM`).
//!
//! [`prepare`] keeps a reference to the raw D3D12 device at start; [`note`] records each uncaptured error;
//! [`block`] prints the block (once). The viewer calls them from its error / device-lost callbacks (hooks).
//! `D2R_WGPU_LOG=0` turns the block off with the other Part O lines. Nothing here changes what is drawn.
use std::sync::{Mutex, OnceLock};

struct Raw(windows::Win32::Graphics::Direct3D12::ID3D12Device);
// SAFETY: ID3D12Device is free-threaded (D3D12 documents device methods as thread safe); only
// GetDeviceRemovedReason is called through this reference.
unsafe impl Send for Raw {}
unsafe impl Sync for Raw {}

static RAW: OnceLock<Option<(Raw, u32, u32)>> = OnceLock::new();
static LAST: Mutex<Option<String>> = Mutex::new(None);
static UNCAPTURED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static DONE: std::sync::Once = std::sync::Once::new();

/// Keeps the raw D3D12 device (DX12 backend only) and the adapter ids for the VRAM query.
pub fn prepare(device: &wgpu::Device, vendor: u32, device_id: u32) {
    crate::gpumem::keep(device);
    if !crate::wgpu_log::on() {
        return;
    }
    let _ = RAW.get_or_init(|| {
        // SAFETY: the raw device is cloned (AddRef) while the hal device is alive; the clone is only queried.
        let raw = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }.map(|h| h.raw_device().clone());
        Some((Raw(raw?), vendor, device_id))
    });
}

/// Records an uncaptured wgpu error (the latest one is shown in the loss block).
pub fn note(e: &str) {
    UNCAPTURED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut l) = LAST.lock() {
        *l = Some(e.chars().take(600).collect());
    }
}

/// Name of a device removed reason HRESULT (DXGI / Win32 codes D3D12 documents for it).
pub fn removed_name(hr: u32) -> &'static str {
    match hr {
        0 => "S_OK: D3D12 did not remove the device (wgpu lost it after a failed call)",
        0x887A_0005 => "DXGI_ERROR_DEVICE_REMOVED",
        0x887A_0006 => "DXGI_ERROR_DEVICE_HUNG",
        0x887A_0007 => "DXGI_ERROR_DEVICE_RESET",
        0x887A_0020 => "DXGI_ERROR_DRIVER_INTERNAL_ERROR",
        0x887A_0001 => "DXGI_ERROR_INVALID_CALL",
        0x8007_000E => "E_OUTOFMEMORY",
        _ => "other",
    }
}

#[repr(C)]
#[derive(Default)]
struct Counters {
    cb: u32,
    page_faults: u32,
    peak_ws: usize,
    ws: usize,
    quota_peak_paged: usize,
    quota_paged: usize,
    quota_peak_nonpaged: usize,
    quota_nonpaged: usize,
    pagefile: usize,
    peak_pagefile: usize,
    private: usize,
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn K32GetProcessMemoryInfo(p: isize, c: *mut Counters, cb: u32) -> i32;
}

/// Process private commit and its peak, GiB.
pub fn process_commit() -> Option<(f64, f64)> {
    let mut c = Counters { cb: std::mem::size_of::<Counters>() as u32, ..Default::default() };
    // SAFETY: documented psapi call (kernel32 export) into a correctly sized PROCESS_MEMORY_COUNTERS_EX.
    if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } == 0 {
        return None;
    }
    let g = |b: usize| b as f64 / (1u64 << 30) as f64;
    Some((g(c.private), g(c.peak_pagefile)))
}

static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());
macro_rules! say {
    ($($t:tt)*) => {{
        let line = format!($($t)*);
        println!("{line}");
        LINES.lock().unwrap_or_else(|p| p.into_inner()).push(line);
    }};
}

pub fn take_lines() -> Vec<String> {
    std::mem::take(&mut *LINES.lock().unwrap_or_else(|p| p.into_inner()))
}

pub fn removed_reason() -> Option<u32> {
    let (raw, ..) = RAW.get()?.as_ref()?;
    // SAFETY: plain query on the kept device reference.
    Some(unsafe { raw.0.GetDeviceRemovedReason() }.err().map_or(0, |e| e.code().0 as u32))
}

pub fn record() -> Vec<String> {
    match RAW.get().and_then(|r| r.as_ref()) {
        Some((raw, ..)) if crate::dred::on() => crate::dred::read(&raw.0),
        _ => Vec::new(),
    }
}

/// Prints the loss block once (`why`: the device-lost reason and message from wgpu).
pub fn block(why: &str) {
    if !crate::wgpu_log::on() {
        return;
    }
    DONE.call_once(|| {
        let g = |b: u64| b as f64 / (1u64 << 30) as f64;
        say!("906 LOSS device lost: {why}");
        match RAW.get().and_then(|r| r.as_ref()) {
            Some((raw, vendor, dev)) => {
                // SAFETY: plain query on the kept device reference.
                let hr = match unsafe { raw.0.GetDeviceRemovedReason() } {
                    Ok(()) => 0u32,
                    Err(e) => e.code().0 as u32,
                };
                say!("906 LOSS D3D12 device removed reason 0x{hr:08X} ({})", removed_name(hr));
                match crate::vram_tracking::query_segments(*vendor, *dev) {
                    Some((l, n)) => say!("906 LOSS video memory: local {:.2} / budget {:.2} GiB, non-local {:.2} / budget {:.2} GiB (QueryVideoMemoryInfo)", g(l.usage), g(l.budget), g(n.usage), g(n.budget)),
                    None => say!("906 LOSS video memory: query unavailable"),
                }
            }
            None => say!("906 LOSS D3D12 device removed reason: no DX12 device kept"),
        }
        let (w, e) = crate::wgpu_log::counts();
        say!(
            "906 LOSS last uncaptured wgpu error ({} so far): {}",
            UNCAPTURED.load(std::sync::atomic::Ordering::Relaxed),
            LAST.lock().ok().and_then(|l| l.clone()).unwrap_or_else(|| "none".into())
        );
        say!("906 LOSS wgpu log: {e} errors, {w} warnings; last error line: {}", crate::wgpu_log::last_error().unwrap_or_else(|| "none".into()));
        match process_commit() {
            Some((c, p)) => say!("906 LOSS process commit {c:.2} GiB (peak {p:.2})"),
            None => say!("906 LOSS process commit unavailable"),
        }
        say!("906 LOSS system: {}", crate::wgpu_log::sysmem_line());
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_and_commit() {
        assert!(removed_name(0).starts_with("S_OK"));
        assert_eq!(removed_name(0x887A_0006), "DXGI_ERROR_DEVICE_HUNG");
        assert_eq!(removed_name(0x8007_000E), "E_OUTOFMEMORY");
        let (c, p) = process_commit().expect("process memory");
        assert!(c > 0.0 && p >= c * 0.5, "{c} {p}");
        note("Buffer 'x' is invalid");
        assert_eq!(LAST.lock().unwrap().as_deref(), Some("Buffer 'x' is invalid"));
    }
}
