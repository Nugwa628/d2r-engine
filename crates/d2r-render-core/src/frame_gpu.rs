//! Per-pass GPU timestamps of the viewer frame,
//! written as the `gpu_*` columns of the `D2R_FRAME_TRACE` CSV (`frame_trace`).
//!
//! Off unless `D2R_FRAME_TRACE` names a writable CSV and the device has `TIMESTAMP_QUERY`; when off,
//! every call is one check of a `OnceLock` and records nothing.
//!
//! Each pass gets its own begin / end pair, written by an empty compute pass with an end-of-pass
//! timestamp (the same mechanism as the viewer's existing frame-end stamp; no
//! `TIMESTAMP_QUERY_INSIDE_ENCODERS` needed). A pair is recorded into one encoder, so the pair stays
//! valid when segments are submitted out of recording order (with DLSS NR on, the display segment
//! and the NGX evaluation are submitted before the scene segments of the same frame).
//!
//! Host protocol, once per frame, all on the frame thread:
//! 1. `begin_frame(device, queue, frame)` before the first pass is recorded,
//! 2. `begin(enc, pass)` / `end(enc, pass)` around each pass,
//! 3. `resolve(enc)` into the command buffer that is submitted last in the frame,
//! 4. `after_submit()` after that submission.
//!
//! Results are read back without blocking (a ring of `RING` frames; a frame whose slot is still in
//! flight is not timed) and queued to `frame_trace::push_gpu`.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crate::frame_trace as trace;

/// The timed passes, in the order of `frame_trace::GPU_PASSES`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Pass {
    Shadow,
    Terrain,
    Standard,
    Grass,
    Assao,
    Ppr,
    Water,
    Foliage,
    Hair,
    Particles,
    /// Display chain including the atmosphere apply (input copy, LUT, bloom, tonemap, vignette).
    Display,
    Smaa,
    /// DLSS NR: from the mark before the NR hook (NR input copies) to the first command after the
    /// NGX evaluation (the readers' encoder). About zero when NR is off or skipped.
    Nr,
    /// The terrain colour pass drawn with depth EQUAL after the
    /// Standard props pass (the `Terrain` slot then holds the depth-only terrain prepass).
    /// Appended last so the earlier columns keep their places.
    TerrainColour,
    /// perf item 6 audit (diagnostic, `D2R_COPY_PROBE=N`): N full-size copies of the HDR target into
    /// a scratch texture after the particles, timed alone (the cost of one HDR copy on this GPU). Not run
    /// (no column value) unless asked.
    Probe,
    /// perf grass audit (diagnostic, `D2R_GRASS_SPLIT=1`): marks NESTED inside `Grass`, kept out of
    /// `gpu_sum_ms`. The frame square's height square + grass placement + Clutter placement + probe.
    GrassPlace,
    /// Nested in `Grass`: the frame square's grass draws (visibility + lit passes).
    GrassDraw,
    /// Nested in `Grass`: the Clutter key 4 prepass + key 1 opaque pass (perf item 1).
    Clutter,
    /// Full-screen lighting mode records these inside GrassDraw on the render passes themselves.
    GrassVisibility,
    GrassMask,
    GrassLighting,
    /// Optional in-pass pairs. Exclude all four from gpu_sum_ms like the grass breakdown.
    StandardProps,
    StandardAlpha,
    StandardFoliage,
    StandardActors,
}

/// The first nested pass (columns from here on are not summed, `frame_trace::GPU_NESTED_FROM`).
pub const NESTED_FROM: usize = Pass::GrassPlace as usize;

/// `D2R_GRASS_SPLIT=1`: write the nested grass marks (otherwise they stay unrecorded columns).
pub fn split_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("D2R_GRASS_SPLIT").is_ok_and(|v| v == "1");
        if on {
            println!("perf GRASS_SPLIT on: nested grass_place / grass_draw / clutter timestamps (timing only)");
        }
        on
    })
}
pub const PASSES: usize = Pass::StandardActors as usize + 1;
const QUERIES: u32 = 2 * PASSES as u32;

/// Query order of the passes: the live ones first, so a live-only frame resolves just that prefix.
const QUERY_PASSES: [usize; PASSES] = [0, 2, 9, 4, 1, 3, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24];

/// The begin query of `pass` within a frame's slot (its end query follows).
fn query_of(pass: usize) -> u32 {
    2 * QUERY_PASSES.iter().position(|&p| p == pass).unwrap_or(0) as u32
}

/// Passes timed this run: every pass for the CSV, else the live reader's four.
fn timed_passes() -> &'static [usize] {
    if trace::csv_enabled() { &QUERY_PASSES } else { &QUERY_PASSES[..trace::GPU_LIVE_PASSES.len()] }
}
/// Frames in flight.
const RING: usize = 4;
/// Resolve stride per slot, aligned to QUERY_RESOLVE_BUFFER_ALIGNMENT.
const STRIDE: u64 = 512;
const BYTES: u64 = QUERIES as u64 * 8;

struct Slot {
    readback: wgpu::Buffer,
    ready: Arc<AtomicBool>,
    /// Resolved and mapping (or mapped) until read.
    busy: bool,
    frame: u64,
    /// Bit 2p / 2p+1: begin / end of pass p written this frame.
    written: u64,
}

struct State {
    in_pass: bool,
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    slots: Vec<Slot>,
    period: f32,
    next: usize,
    /// The slot being recorded this frame (None: not timed).
    cur: Option<usize>,
    /// The slot resolved this frame, mapped by `after_submit`.
    resolved: Option<usize>,
}

/// A slot instead of a `OnceLock`, so `release` drops the query set and
/// buffers with the world that made them (the next open makes a new wgpu instance).
static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Drops the timestamp state of the closed world (`WorldScene::close`); the next `begin_frame` makes a new one.
pub fn release() {
    *STATE.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

fn make(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<State> {
    {
        if !trace::enabled() || !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let set = device.create_query_set(&wgpu::QuerySetDescriptor { label: Some("1142 pass timestamps"), ty: wgpu::QueryType::Timestamp, count: QUERIES * RING as u32 });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor { label: Some("1142 pass ts resolve"), size: STRIDE * RING as u64, usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
        let slots = (0..RING)
            .map(|_| Slot {
                readback: device.create_buffer(&wgpu::BufferDescriptor { label: Some("1142 pass ts readback"), size: BYTES, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
                ready: Arc::new(AtomicBool::new(false)),
                busy: false,
                frame: 0,
                written: 0,
            })
            .collect();
        println!("perf GPU pass timestamps on ({PASSES} passes, {RING} frames in flight)");
        Some(State { in_pass: device.features().contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_PASSES), set, resolve, slots, period: queue.get_timestamp_period(), next: 0, cur: None, resolved: None })
    }
}

/// Which begin / end pair each pass recorded (bit p = both marks written).
fn ran_mask(written: u64) -> u32 {
    (0..PASSES).filter(|p| written >> (2 * p) & 3 == 3).fold(0, |m, p| m | 1 << p)
}

/// One begin/end pair on an existing render pass. No extra commands or pass boundaries.
pub struct RenderStamps {
    set: wgpu::QuerySet,
    first: u32,
}

impl RenderStamps {
    pub fn writes(&self) -> wgpu::RenderPassTimestampWrites<'_> {
        wgpu::RenderPassTimestampWrites {
            query_set: &self.set,
            beginning_of_pass_write_index: Some(self.first),
            end_of_pass_write_index: Some(self.first + 1),
        }
    }
}

fn reserve_pair(written: &mut u64, slot: usize, pass: Pass) -> Option<u32> {
    let pair = reserve_bits(pass);
    if *written & pair != 0 {
        return None;
    }
    *written |= pair;
    Some(query_pair(slot, pass).0)
}

/// Only call immediately before encoding the corresponding pass. An absent mask stays untimed.
pub fn grass_stamps(pass: Pass) -> Option<RenderStamps> {
    if !split_on() || !timed_passes().contains(&(pass as usize)) || !matches!(pass, Pass::GrassVisibility | Pass::GrassMask | Pass::GrassLighting) {
        return None;
    }
    let mut g = STATE.lock().ok()?;
    let st = g.as_mut()?;
    let k = st.cur?;
    let first = reserve_pair(&mut st.slots[k].written, k, pass)?;
    Some(RenderStamps { set: st.set.clone(), first })
}

/// Insert the two timestamps directly in the existing draws. In a split
/// segment, the two passes can have separate encoders but must stay in
/// submission order. No extra attachment loads or render passes are needed.
pub fn standard_begin(pass: &mut wgpu::RenderPass<'_>, stage: Pass) -> Option<RenderStamps> {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var("D2R_STANDARD_TIMINGS").as_deref() == Ok("1")) {
        return None;
    }
    let stamps = {
        let mut g = STATE.lock().ok()?;
        let st = g.as_mut()?;
        if !st.in_pass || !timed_passes().contains(&(stage as usize)) { return None; }
        let k = st.cur?;
        let first = reserve_pair(&mut st.slots[k].written, k, stage)?;
        RenderStamps { set: st.set.clone(), first }
    };
    pass.write_timestamp(&stamps.set, stamps.first);
    Some(stamps)
}

pub fn standard_end(pass: &mut wgpu::RenderPass<'_>, stamps: Option<RenderStamps>) {
    if let Some(s) = stamps {
        pass.write_timestamp(&s.set, s.first + 1);
    }
}

/// Collects finished frames and opens a slot for `frame` (not timed when every slot is in flight).
pub fn begin_frame(device: &wgpu::Device, queue: &wgpu::Queue, frame: u64) {
    if !trace::enabled() {
        return;
    }
    let Ok(mut g) = STATE.lock() else { return };
    if g.is_none() {
        *g = make(device, queue);
    }
    let Some(st) = g.as_mut() else { return };
    let period = st.period;
    for s in st.slots.iter_mut().filter(|s| s.busy && s.ready.load(Ordering::Acquire)) {
        let stamps: Option<Vec<u64>> = s.readback.slice(..).get_mapped_range().ok().map(|v| {
            let raw: Vec<u64> = v.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
            (0..PASSES).flat_map(|p| { let q = query_of(p) as usize; [raw[q], raw[q + 1]] }).collect()
        });
        s.readback.unmap();
        s.ready.store(false, Ordering::Release);
        s.busy = false;
        if let Some(stamps) = stamps {
            trace::push_gpu(s.frame, &stamps, ran_mask(s.written), period);
        }
    }
    let k = st.next;
    st.cur = None;
    if !st.slots[k].busy {
        st.slots[k].frame = frame;
        st.slots[k].written = 0;
        st.cur = Some(k);
        st.next = (k + 1) % RING;
    }
}

/// Pre-reserved begin/end timestamp pair that a worker writes directly without locking `STATE`.
#[derive(Clone)]
pub struct ReservedPassStamp {
    set: wgpu::QuerySet,
    begin_idx: u32,
    end_idx: u32,
}

impl ReservedPassStamp {
    #[inline]
    pub fn begin(&self, enc: &mut wgpu::CommandEncoder) {
        write_mark(enc, &self.set, self.begin_idx);
    }

    #[inline]
    pub fn end(&self, enc: &mut wgpu::CommandEncoder) {
        write_mark(enc, &self.set, self.end_idx);
    }
}

fn write_mark(enc: &mut wgpu::CommandEncoder, set: &wgpu::QuerySet, index: u32) {
    drop(enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some("1142 pass timestamp"),
        timestamp_writes: Some(wgpu::ComputePassTimestampWrites { query_set: set, beginning_of_pass_write_index: None, end_of_pass_write_index: Some(index) }),
    }));
}

fn mark(enc: &mut wgpu::CommandEncoder, st: &mut State, k: usize, pass: usize, end: bool) {
    let q = query_of(pass) + end as u32;
    write_mark(enc, &st.set, k as u32 * QUERIES + q);
    st.slots[k].written |= 1u64 << (2 * pass + end as usize);
}

fn reserve_bits(pass: Pass) -> u64 {
    0b11u64 << (2 * pass as usize)
}

fn query_pair(slot: usize, pass: Pass) -> (u32, u32) {
    let base = slot as u32 * QUERIES + query_of(pass as usize);
    (base, base + 1)
}

/// Reserves `pass` in the active frame slot and marks its begin/end bits written ahead of `resolve`.
pub fn reserve_pass(pass: Pass) -> Option<ReservedPassStamp> {
    let mut g = STATE.lock().ok()?;
    let st = g.as_mut()?;
    let k = st.cur?;
    if (pass as usize >= NESTED_FROM && !split_on()) || !timed_passes().contains(&(pass as usize)) {
        return None;
    }
    let (begin_idx, end_idx) = query_pair(k, pass);
    st.slots[k].written |= reserve_bits(pass);
    Some(ReservedPassStamp { set: st.set.clone(), begin_idx, end_idx })
}

fn stamp(enc: &mut wgpu::CommandEncoder, pass: Pass, end: bool) {
    let Ok(mut g) = STATE.lock() else { return };
    let Some(st) = g.as_mut() else { return };
    let Some(k) = st.cur else { return };
    if (pass as usize >= NESTED_FROM && !split_on()) || !timed_passes().contains(&(pass as usize)) {
        return;
    }
    mark(enc, st, k, pass as usize, end);
}

/// Timestamp before `pass` (record into the same encoder as the matching `end`).
#[inline]
pub fn begin(enc: &mut wgpu::CommandEncoder, pass: Pass) {
    stamp(enc, pass, false);
}

/// Timestamp after `pass`.
#[inline]
pub fn end(enc: &mut wgpu::CommandEncoder, pass: Pass) {
    stamp(enc, pass, true);
}

/// The query prefix to resolve: without a nested mark, the nested pairs need no filler passes.
fn resolved_passes(written: u64, timed: &[usize]) -> &[usize] {
    if written >> (2 * NESTED_FROM) == 0 { &timed[..timed.len().min(NESTED_FROM)] } else { timed }
}

/// Writes the marks of passes that did not run (so every query is written before the resolve; the
/// mask keeps them out of the results), then resolves this frame's slot into its readback buffer.
/// `enc` must be submitted after every other command buffer of the frame.
pub fn resolve(enc: &mut wgpu::CommandEncoder) {
    let Ok(mut g) = STATE.lock() else { return };
    let Some(st) = g.as_mut() else { return };
    let Some(k) = st.cur.take() else { return };
    let written = st.slots[k].written;
    let timed = resolved_passes(written, timed_passes());
    for &pass in timed {
        for end in [false, true] {
            if written & (1u64 << (2 * pass + end as usize)) == 0 {
                mark(enc, st, k, pass, end);
            }
        }
    }
    st.slots[k].written = written;
    let base = k as u32 * QUERIES;
    let count = 2 * timed.len() as u32;
    enc.resolve_query_set(&st.set, base..base + count, &st.resolve, STRIDE * k as u64);
    enc.copy_buffer_to_buffer(&st.resolve, STRIDE * k as u64, &st.slots[k].readback, 0, u64::from(count) * 8);
    st.slots[k].busy = true;
    st.resolved = Some(k);
}

/// Maps the slot resolved this frame (call after the submission that carried `resolve`).
pub fn after_submit() {
    let Ok(mut g) = STATE.lock() else { return };
    let Some(st) = g.as_mut() else { return };
    let Some(k) = st.resolved.take() else { return };
    let ready = st.slots[k].ready.clone();
    ready.store(false, Ordering::Release);
    st.slots[k].readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        if r.is_ok() {
            ready.store(true, Ordering::Release);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn passes_match_trace_columns_and_fit_the_masks() {
        assert_eq!(&trace::GPU_PASSES[Pass::GrassVisibility as usize..=Pass::GrassLighting as usize], &["grass_visibility", "grass_mask", "grass_lighting"]);
        assert_eq!(&trace::GPU_PASSES[Pass::StandardProps as usize..], &["standard_props", "standard_alpha", "standard_foliage", "standard_actors"]);
        assert_eq!(trace::GPU_PASSES.len(), PASSES);
        assert_eq!(trace::GPU_NESTED_FROM, NESTED_FROM);
        assert!(QUERIES <= 64, "written mask is a u64");
        assert!(BYTES <= STRIDE && STRIDE % wgpu::QUERY_RESOLVE_BUFFER_ALIGNMENT == 0);
        let mut order = QUERY_PASSES;
        order.sort_unstable();
        assert_eq!(order, std::array::from_fn(|i| i), "every pass has one query pair");
        assert_eq!(QUERY_PASSES[..4], trace::GPU_LIVE_PASSES);
    }
    #[test]
    fn grass_pairs_are_slot_relative_and_allow_an_absent_mask() {
        let mut written = 0;
        let last = RING - 1;
        let vis = reserve_pair(&mut written, last, Pass::GrassVisibility).unwrap();
        let lit = reserve_pair(&mut written, last, Pass::GrassLighting).unwrap();
        assert_eq!(lit + 2, last as u32 * QUERIES + 2 * Pass::StandardProps as u32);
        assert_eq!(lit - vis, 4);
        assert_eq!(reserve_pair(&mut written, last, Pass::GrassVisibility), None);
        assert_eq!(ran_mask(written), (1 << Pass::GrassVisibility as usize) | (1 << Pass::GrassLighting as usize));
    }
    #[test]
    fn nested_pairs_are_resolved_only_when_one_was_written() {
        let outer = reserve_bits(Pass::Particles);
        assert_eq!(resolved_passes(outer, &QUERY_PASSES), &QUERY_PASSES[..NESTED_FROM]);
        assert!(QUERY_PASSES[..NESTED_FROM].iter().all(|&p| p < NESTED_FROM));
        assert_eq!(resolved_passes(outer | reserve_bits(Pass::GrassDraw), &QUERY_PASSES), &QUERY_PASSES[..]);
        assert_eq!(resolved_passes(outer, &QUERY_PASSES[..4]), &QUERY_PASSES[..4]);
    }
    #[test]
    fn ran_mask_needs_both_marks() {
        // pass 0 both, pass 1 begin only, pass 12 both.
        let written = 0b11 | 0b0100 | 0b11 << 24;
        assert_eq!(ran_mask(written), 1 | 1 << 12);
    }

    #[test]
    fn reserve_pass_marks_written_before_resolve_and_matches_ran_mask() {
        let slot_idx = 2;
        let expected_bits = reserve_bits(Pass::Particles);
        assert_eq!(expected_bits, 0b11u64 << (2 * Pass::Particles as usize));
        assert_eq!(ran_mask(expected_bits), 1 << (Pass::Particles as usize));
        let expected_pair = query_pair(slot_idx, Pass::Particles);
        assert_eq!(expected_pair, (slot_idx as u32 * QUERIES + query_of(Pass::Particles as usize), slot_idx as u32 * QUERIES + query_of(Pass::Particles as usize) + 1));

        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                release();
            }
        }
        let _reset = Reset;
        release();
        assert!(reserve_pass(Pass::Particles).is_none());

        let device_and_queue = crate::block_on(async {
            let mut noop = wgpu::InstanceDescriptor::new_without_display_handle();
            noop.backends = wgpu::Backends::NOOP;
            noop.backend_options.noop.enable = true;
            let adapter = match wgpu::Instance::new(noop).request_adapter(&Default::default()).await {
                Ok(a) => Ok(a),
                Err(_) => wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle())
                    .request_adapter(&Default::default())
                    .await,
            };
            let Ok(adapter) = adapter else { return None };
            if !adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
                return None;
            }
            adapter
                .request_device(&wgpu::DeviceDescriptor { required_features: wgpu::Features::TIMESTAMP_QUERY, ..Default::default() })
                .await
                .ok()
        });
        let Some((device, queue)) = device_and_queue else { return };

        let set = device.create_query_set(&wgpu::QuerySetDescriptor { label: Some("test ts"), ty: wgpu::QueryType::Timestamp, count: QUERIES * RING as u32 });
        let resolve_buf = device.create_buffer(&wgpu::BufferDescriptor { label: Some("test resolve"), size: STRIDE * RING as u64, usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
        let slots = (0..RING)
            .map(|_| Slot {
                readback: device.create_buffer(&wgpu::BufferDescriptor { label: Some("test readback"), size: BYTES, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }),
                ready: Arc::new(AtomicBool::new(false)),
                busy: false,
                frame: 7,
                written: 0,
            })
            .collect();
        *STATE.lock().unwrap() = Some(State { set, resolve: resolve_buf, slots, period: queue.get_timestamp_period(), in_pass: false, next: 3, cur: Some(slot_idx), resolved: None });

        let stamp = reserve_pass(Pass::Particles).expect("Particles is always in timed_passes");
        assert_eq!((stamp.begin_idx, stamp.end_idx), expected_pair);

        {
            let guard = STATE.lock().unwrap();
            let st = guard.as_ref().unwrap();
            assert_eq!(st.slots[slot_idx].written, expected_bits);
            assert_eq!(ran_mask(st.slots[slot_idx].written), 1 << (Pass::Particles as usize));
            let mut worker_enc = device.create_command_encoder(&Default::default());
            stamp.begin(&mut worker_enc);
            stamp.end(&mut worker_enc);
            let _ = worker_enc.finish();
        }

        let mut resolve_enc = device.create_command_encoder(&Default::default());
        resolve(&mut resolve_enc);
        let _ = resolve_enc.finish();

        let guard = STATE.lock().unwrap();
        let st = guard.as_ref().unwrap();
        assert_eq!(st.cur, None);
        assert_eq!(st.resolved, Some(slot_idx));
        assert_eq!(st.slots[slot_idx].written, expected_bits);
        assert_eq!(ran_mask(st.slots[slot_idx].written), 1 << (Pass::Particles as usize));
    }
}
