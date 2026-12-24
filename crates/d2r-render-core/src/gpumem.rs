//! perfb Part O (root 02:52 item 2): live GPU allocations per owner, every 10 s next to `906 MEM`.
//!
//! The memory walk showed 5.7 GiB of write-combined private commit = CPU mappings of D3D12 UPLOAD heaps
//! (gpu-allocator memory blocks plus dedicated heaps). This module names their owners from wgpu's allocator
//! report (`Device::generate_allocator_report`): every live allocation carries the label of its buffer or
//! texture, so no per-pool hook is needed.
//! - `906 GPUMEM t <s> s live objects: ...`: live bind groups, texture views, samplers, buffers, textures,
//!   layouts, pipelines and command encoders (wgpu-hal counters, wgpu `counters` feature), each with its change
//!   since the previous line: a count that steps up per mode / style switch and never comes back holds
//!   shader-visible descriptors (the zip -50 loss was a bind group creation that found no free descriptor range);
//! - `906 GPUMEM t <s> s: ...`: allocator blocks, reserved and allocated bytes, dedicated blocks, and the
//!   blocks that hold upload allocations (labels of our MAP_WRITE pools and wgpu-core's internal staging);
//! - `906 GPUMEM t <s> s upload owner: <label> ...`: live upload bytes per owner (all of them);
//! - `906 GPUMEM t <s> s owner: <label> ...`: the largest owners of any kind (top 10, AUTHORED);
//! - `906 GPUMEM t <s> s dedicated: <label> ...`: allocations that have a memory block of their own (>= 64 MiB).
//!
//! Labels: digit runs are folded to `#`, so per-window labels group into one owner. Which labels are uploads is
//! the list [`UPLOAD_LABELS`] (the four MAP_WRITE pools and wgpu-core staging) plus any label containing
//! "staging" or "upload" (HYPOTHESIS for unlisted owners). `D2R_GPUMEM=0` turns the lines off. Counting only.
use std::collections::BTreeMap;

/// The latest device (was a `OnceLock` of the first one: a reopened world reported
/// the closed device and kept it alive for the process).
static DEV: std::sync::Mutex<Option<wgpu::Device>> = std::sync::Mutex::new(None);

/// Labels (digit runs folded) of known upload (MAP_WRITE / staging) owners: map_assets, map_streaming_gpu (+ prewarm),
/// map_grass_placement, terrain_cache_compute, wgpu-core internal staging (write_buffer / write_texture /
/// mapped_at_creation of non-mappable buffers).
pub const UPLOAD_LABELS: [&str; 6] =
    ["assets-staging", "original-map-staging", "original-map-staging-prewarm", "# grass staged texture upload (pooled)", "tc upload", "(wgpu internal) Staging"];
/// Owners printed in the "owner" list (AUTHORED).
const TOP: usize = 10;

pub fn on() -> bool {
    std::env::var("D2R_GPUMEM").map_or(true, |v| v != "0")
}

/// Keeps the device for the reports (called once at device creation).
pub fn keep(device: &wgpu::Device) {
    if on() {
        *DEV.lock().unwrap_or_else(|e| e.into_inner()) = Some(device.clone());
        if let Ok(mut last) = LAST.lock() {
            *last = None; // the deltas start again on the new device
        }
    }
}

/// The closed world's device goes with it.
pub fn forget() {
    *DEV.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The bytes of every mip and layer of `texture`, without the allocator's alignment.
pub fn texture_bytes(texture: &wgpu::Texture) -> u64 {
    (0..texture.mip_level_count())
        .map(|m| texture.format().theoretical_memory_footprint(texture.size().mip_level_size(m, texture.dimension())))
        .sum()
}

/// Label with digit runs folded to `#`.
pub fn owner(label: &str) -> String {
    let mut o = String::with_capacity(label.len());
    let mut digit = false;
    for c in label.chars() {
        if c.is_ascii_digit() {
            if !digit {
                o.push('#');
            }
            digit = true;
        } else {
            o.push(c);
            digit = false;
        }
    }
    o
}

pub fn is_upload(owner: &str) -> bool {
    let l = owner.to_ascii_lowercase();
    UPLOAD_LABELS.contains(&owner) || l.contains("staging") || l.contains("upload")
}

#[derive(Default, Clone, Copy)]
pub struct Owner {
    pub bytes: u64,
    pub count: u64,
    pub dedicated: u64,
    pub largest: u64,
}

/// Summary of one allocator report.
#[derive(Default)]
pub struct Sum {
    pub owners: BTreeMap<String, Owner>,
    pub blocks: usize,
    pub reserved: u64,
    pub allocated: u64,
    pub dedicated_blocks: usize,
    pub dedicated_bytes: u64,
    pub upload_blocks: usize,
    pub upload_block_bytes: u64,
    pub dedicated: Vec<(String, u64)>,
}

pub fn summarize(r: &wgpu::AllocatorReport) -> Sum {
    let allocs: Vec<(&str, u64)> = r.allocations.iter().map(|a| (a.name.as_str(), a.size)).collect();
    let blocks: Vec<(u64, std::ops::Range<usize>)> = r.blocks.iter().map(|b| (b.size, b.allocations.clone())).collect();
    summarize_parts(&allocs, &blocks, r.total_allocated_bytes, r.total_reserved_bytes)
}

/// [`summarize`] on plain parts: allocations (label, size) and blocks (size, allocation index range).
pub fn summarize_parts(allocs: &[(&str, u64)], blocks: &[(u64, std::ops::Range<usize>)], allocated: u64, reserved: u64) -> Sum {
    let mut s = Sum { blocks: blocks.len(), reserved, allocated, ..Default::default() };
    for (bsize, range) in blocks {
        let bsize = *bsize;
        let list = allocs.get(range.clone()).unwrap_or(&[]);
        // gpu-allocator gives an allocation larger than the block size a block of exactly its size.
        let dedicated = list.len() == 1 && list[0].1 >= bsize.saturating_sub(64 << 10) && bsize >= 64 << 20;
        let mut upload = false;
        for (name, size) in list {
            let owner = owner(name);
            upload |= is_upload(&owner);
            let e = s.owners.entry(owner.clone()).or_default();
            e.bytes += size;
            e.count += 1;
            e.largest = e.largest.max(*size);
            if dedicated {
                e.dedicated += 1;
                s.dedicated.push((owner, bsize));
            }
        }
        if dedicated {
            s.dedicated_blocks += 1;
            s.dedicated_bytes += bsize;
        }
        if upload {
            s.upload_blocks += 1;
            s.upload_block_bytes += bsize;
        }
    }
    s.dedicated.sort_by(|a, b| b.1.cmp(&a.1));
    s
}

fn gib(b: u64) -> f64 {
    b as f64 / (1u64 << 30) as f64
}
fn mib(b: u64) -> f64 {
    b as f64 / (1u64 << 20) as f64
}

/// Live object counts of the last report (for the change per 10 s).
static LAST: std::sync::Mutex<Option<[isize; COUNTS]>> = std::sync::Mutex::new(None);
const COUNTS: usize = 9;
const COUNT_NAMES: [&str; COUNTS] = ["bind groups", "texture views", "samplers", "buffers", "textures", "bind group layouts", "render pipelines", "compute pipelines", "command encoders"];

/// The wgpu-hal live object counts (wgpu `counters` feature; all zero without it).
pub fn counts(dev: &wgpu::Device) -> [isize; COUNTS] {
    let c = dev.get_internal_counters();
    let h = &c.hal;
    [
        h.bind_groups.read(),
        h.texture_views.read(),
        h.samplers.read(),
        h.buffers.read(),
        h.textures.read(),
        h.bind_group_layouts.read(),
        h.render_pipelines.read(),
        h.compute_pipelines.read(),
        h.command_encoders.read(),
    ]
}

/// The kept device's live bind groups, texture views, buffers,
/// textures, render + compute pipelines, shader modules, buffer bytes and texture bytes (wgpu `counters`). None
/// without a kept device. Reads atomics only.
pub fn trace_counts() -> Option<[isize; 8]> {
    let dev = DEV.lock().ok()?.clone()?;
    let c = dev.get_internal_counters();
    let h = &c.hal;
    Some([
        h.bind_groups.read(),
        h.texture_views.read(),
        h.buffers.read(),
        h.textures.read(),
        h.render_pipelines.read() + h.compute_pipelines.read(),
        h.shader_modules.read(),
        h.buffer_memory.read(),
        h.texture_memory.read(),
    ])
}

/// `906 GPUMEM t <s> s live objects: bind groups N (+d) ...`: the change since the previous report in brackets.
pub fn counts_line(t: f64, now: &[isize; COUNTS], before: Option<&[isize; COUNTS]>) -> String {
    if now.iter().all(|v| *v == 0) {
        return format!("906 GPUMEM t {t:.0} s live objects: not counted (wgpu built without its counters feature)");
    }
    let parts: Vec<String> = (0..COUNTS)
        .map(|i| match before {
            Some(b) => format!("{} {} ({:+})", COUNT_NAMES[i], now[i], now[i] - b[i]),
            None => format!("{} {}", COUNT_NAMES[i], now[i]),
        })
        .collect();
    format!("906 GPUMEM t {t:.0} s live objects: {} (wgpu-hal counters; change since the previous line)", parts.join(", "))
}

/// Prints the report lines (`t` = seconds since start). No-op without a kept device.
pub fn report(t: f64) {
    let Some(dev) = DEV.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return };
    let now = counts(&dev);
    if let Ok(mut last) = LAST.lock() {
        println!("{}", counts_line(t, &now, last.as_ref()));
        *last = Some(now);
    }
    crate::descheap::report(t); // descheap: shader-visible view heap fill and window cap
    let Some(r) = dev.generate_allocator_report() else { return };
    for l in lines(t, &summarize(&r)) {
        println!("{l}");
    }
}

pub fn lines(t: f64, s: &Sum) -> Vec<String> {
    let mut out = Vec::new();
    let up: Vec<(&String, &Owner)> = s.owners.iter().filter(|(k, _)| is_upload(k)).collect();
    let up_bytes: u64 = up.iter().map(|x| x.1.bytes).sum();
    out.push(format!(
        "906 GPUMEM t {t:.0} s: allocator blocks {} reserved {:.2} GiB, allocated {:.2} GiB; dedicated blocks {} ({:.2} GiB); upload allocations {:.2} GiB live in {} blocks reserving {:.2} GiB (perfb; D2R_GPUMEM=0 off)",
        s.blocks,
        gib(s.reserved),
        gib(s.allocated),
        s.dedicated_blocks,
        gib(s.dedicated_bytes),
        gib(up_bytes),
        s.upload_blocks,
        gib(s.upload_block_bytes)
    ));
    let mut up = up;
    up.sort_by(|a, b| b.1.bytes.cmp(&a.1.bytes));
    for (k, o) in up {
        out.push(format!("906 GPUMEM t {t:.0} s upload owner: {k}: {:.3} GiB in {} allocations, largest {:.1} MiB, dedicated {}", gib(o.bytes), o.count, mib(o.largest), o.dedicated));
    }
    let mut all: Vec<(&String, &Owner)> = s.owners.iter().collect();
    all.sort_by(|a, b| b.1.bytes.cmp(&a.1.bytes));
    for (k, o) in all.into_iter().take(TOP) {
        out.push(format!("906 GPUMEM t {t:.0} s owner: {k}: {:.3} GiB in {} allocations, largest {:.1} MiB, dedicated {}", gib(o.bytes), o.count, mib(o.largest), o.dedicated));
    }
    for (k, b) in s.dedicated.iter().take(TOP) {
        out.push(format!("906 GPUMEM t {t:.0} s dedicated: {k}: block {:.1} MiB", mib(*b)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owners_and_uploads() {
        assert_eq!(owner("window 12 albedo"), "window # albedo");
        assert_eq!(owner("original-map-staging"), "original-map-staging");
        assert_eq!(owner("tc upload"), "tc upload");
        assert!(is_upload("tc upload"));
        assert!(is_upload("(wgpu internal) Staging"));
        assert!(!is_upload("terrain albedo #"));
        let allocs = [("assets-staging", 8u64 << 20), ("window 12 albedo", 16 << 20), ("big 1", 300 << 20)];
        let blocks = [(64u64 << 20, 0..2), (300 << 20, 2..3)];
        let s = summarize_parts(&allocs, &blocks, 324 << 20, 364 << 20);
        assert_eq!(s.dedicated_blocks, 1);
        assert_eq!(s.upload_blocks, 1);
        assert_eq!(s.upload_block_bytes, 64 << 20);
        assert_eq!(s.owners["big #"].dedicated, 1);
        let l = lines(10.0, &s);
        assert!(l[1].contains("upload owner: assets-staging"), "{l:?}");
        assert!(l.iter().any(|x| x.contains("dedicated: big #")));
        let a = [10, 20, 3, 4, 5, 6, 7, 8, 9];
        let b = [12, 20, 3, 4, 5, 6, 7, 8, 9];
        let line = counts_line(20.0, &b, Some(&a));
        assert!(line.contains("bind groups 12 (+2)") && line.contains("texture views 20 (+0)"), "{line}");
        assert!(counts_line(0.0, &[0; COUNTS], None).contains("not counted"));
    }
}
