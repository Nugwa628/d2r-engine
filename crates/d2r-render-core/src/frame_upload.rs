//! 900 (CPU frame pacing): allocation-free per-frame buffer writes for the
//! frame thread.
//!
//! `wgpu::Queue::write_buffer` allocates a fresh staging buffer per call (the
//! device allocator's lock) and takes the queue's pending-writes lock, which
//! other threads hold for tens of milliseconds while they allocate and copy
//! large texture uploads (900-dx12-diag1: frame-thread `Queue::write_buffer`
//! blocked 9-109 ms behind `Queue::write_texture` / `StagingBuffer::new` /
//! `Device::create_buffer` on worker and upload threads).
//!
//! While installed on the frame thread, [`write`] stages the bytes in a
//! reused [`wgpu::util::StagingBelt`] chunk (allocated once, re-mapped
//! asynchronously) and records the copy into a separate upload command buffer
//! that the host submits immediately before the frame's commands
//! ([`take_commands`], [`recall`]). The destination receives the same bytes
//! before any command of the frame's submission reads it, as with
//! `queue.write_buffer`. Other threads, unaligned writes and hosts that never
//! call [`install`] use `queue.write_buffer` unchanged.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread::ThreadId;

static ERA: AtomicU64 = AtomicU64::new(0);

pub fn era() -> u64 {
    ERA.load(Ordering::Acquire)
}

pub fn bump_era() {
    ERA.fetch_add(1, Ordering::AcqRel);
}

pub struct Dispatch {
    pub pipeline: wgpu::ComputePipeline,
    pub group: wgpu::BindGroup,
    pub workgroups: u32,
}

struct FrameUploads {
    device: wgpu::Device,
    belt: wgpu::util::StagingBelt,
    encoder: Option<wgpu::CommandEncoder>,
    thread: ThreadId,
    writes: u64,
    bytes: u64,
    paused: bool,
    /// cast-stability 1212: the belt's chunk size and the largest write staged (worker belt statistics).
    chunk: u64,
    max_write: u64,
    dispatches: Vec<Dispatch>,
}

impl FrameUploads {
    fn dispatch(&mut self, e: &mut wgpu::CommandEncoder) {
        if self.dispatches.is_empty() {
            return;
        }
        let mut pass = e.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("frame upload post-copy compute"),
            timestamp_writes: None,
        });
        for d in self.dispatches.drain(..) {
            pass.set_pipeline(&d.pipeline);
            pass.set_bind_group(0, &d.group, &[]);
            pass.dispatch_workgroups(d.workgroups, 1, 1);
        }
    }
}
static ACTIVE: Mutex<Option<FrameUploads>> = Mutex::new(None);
/// cast-stability 1212: the particle worker's belt ([`begin_worker`]); a second slot, so the frame thread's
/// writes and the particle worker's writes never share a lock or an encoder.
static WORKER: Mutex<Option<FrameUploads>> = Mutex::new(None);
thread_local! {
    /// cast-stability 1212: this thread writes into [`WORKER`] (between `begin_worker` and `pause_worker`).
    static ON_WORKER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Installs the belt for the calling (frame) thread. `chunk` bytes per belt chunk.
pub fn install(device: &wgpu::Device, chunk: u64) {
    *ACTIVE.lock().unwrap() = Some(FrameUploads {
        device: device.clone(),
        belt: wgpu::util::StagingBelt::new(device.clone(), chunk),
        encoder: None,
        thread: std::thread::current().id(),
        writes: 0,
        bytes: 0,
        paused: false,
        chunk,
        max_write: 0,
        dispatches: Vec::new(),
    });
}
/// Removes both the frame-thread and worker staging belts (later writes use `queue.write_buffer`).
pub fn uninstall() {
    release();
}

/// Drops both the frame-thread and particle-worker staging belts, any unsubmitted copy encoders,
/// and their held device handles on session teardown. Safe to call repeatedly.
pub fn release() {
    crate::gpu_pose::release();
    bump_era();
    ON_WORKER.with(|w| w.set(false));
    drop(ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).take());
    drop(WORKER.lock().unwrap_or_else(|e| e.into_inner()).take());
}

// Stages `data` at offset 0 of `target` and schedules `dispatch` in the same frame-upload encoder.
pub fn write_then_dispatch(device: &wgpu::Device, target: &wgpu::Buffer, data: &[u8], dispatch: Dispatch) -> bool {
    if data.is_empty() || data.len() as u64 % wgpu::COPY_BUFFER_ALIGNMENT != 0 || ON_WORKER.with(|w| w.get()) {
        return false;
    }
    let Ok(mut g) = ACTIVE.lock() else { return false };
    let Some(u) = g.as_mut().filter(|u| !u.paused && u.thread == std::thread::current().id() && u.device == *device) else {
        return false;
    };
    let FrameUploads { device, belt, encoder, .. } = u;
    let e = encoder.get_or_insert_with(|| device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("900 frame uploads") }));
    belt.write_buffer(e, target, 0, wgpu::BufferSize::new(data.len() as u64).unwrap()).copy_from_slice(data);
    u.writes += 1;
    u.bytes += data.len() as u64;
    u.dispatches.push(dispatch);
    true
}

/// Writes `data` to `target` at `offset` (see the module docs).
pub fn write(queue: &wgpu::Queue, target: &wgpu::Buffer, offset: u64, data: &[u8]) {
    if data.is_empty() {
        return;
    }
    if offset % wgpu::COPY_BUFFER_ALIGNMENT == 0 && data.len() as u64 % wgpu::COPY_BUFFER_ALIGNMENT == 0 {
        if ON_WORKER.with(|w| w.get()) && (data.len() as u64) <= worker_max() {
            if let Ok(mut g) = WORKER.lock()
                && let Some(u) = g.as_mut()
            {
                let FrameUploads { device, belt, encoder, chunk, .. } = u;
                let e = encoder.get_or_insert_with(|| device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("1212 particle worker uploads") }));
                worker_write(belt, e, target, offset, data, *chunk);
                u.writes += 1;
                u.bytes += data.len() as u64;
                u.max_write = u.max_write.max(data.len() as u64);
                return;
            }
        }
        if let Ok(mut g) = ACTIVE.lock() {
            if let Some(u) = g.as_mut().filter(|u| !u.paused && u.thread == std::thread::current().id()) {
                let FrameUploads { device, belt, encoder, .. } = u;
                let e = encoder.get_or_insert_with(|| device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("900 frame uploads") }));
                belt.write_buffer(e, target, offset, wgpu::BufferSize::new(data.len() as u64).unwrap()).copy_from_slice(data);
                u.writes += 1;
                u.bytes += data.len() as u64;
                return;
            }
        }
    }
    queue.write_buffer(target, offset, data);
}

/// The upload commands recorded since the last call (submit them before the
/// frame's command buffers, in the same `queue.submit`).
pub fn take_commands() -> Option<wgpu::CommandBuffer> {
    let mut g = ACTIVE.lock().ok()?;
    let u = g.as_mut()?;
    let mut e = u.encoder.take()?;
    u.dispatch(&mut e);
    u.belt.finish();
    Some(e.finish())
}
/// After the submit that carried [`take_commands`]: re-map used chunks.
pub fn recall() {
    if let Ok(mut g) = ACTIVE.lock() {
        if let Some(u) = g.as_mut() {
            u.belt.recall();
        }
    }
}
/// Segmented hosts: opens the belt for the calling thread for one frame (installs it once with `chunk`-byte
/// chunks). Until [`pause`], [`write`] on this thread stages into the belt; the host pushes
/// [`take_encoder`] as a segment of its own before every frame segment, so each write lands before every
/// segment recorded after it, as a `queue.write_buffer` lands before the submit that follows it.
pub fn begin_frame(device: &wgpu::Device, chunk: u64) {
    let mut g = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(u) = g.as_mut() {
        if u.device == *device && u.chunk == chunk {
            u.thread = std::thread::current().id();
            u.paused = false;
            return;
        }
        *g = None;
    }
    drop(g);
    install(device, chunk);
}
/// Segmented hosts: the copy encoder of the writes staged since the last call (`None` without writes). Its
/// chunks return to the belt once its command buffer is submitted; submit it before the commands that read
/// the written buffers.
pub fn take_encoder() -> Option<wgpu::CommandEncoder> {
    let mut g = ACTIVE.lock().ok()?;
    let u = g.as_mut().filter(|u| u.thread == std::thread::current().id())?;
    let mut e = u.encoder.take()?;
    u.dispatch(&mut e);
    u.belt.finish_and_recall_on_submit(&e);
    Some(e)
}
/// Segmented hosts: later writes use `queue.write_buffer` until the next [`begin_frame`].
pub fn pause() {
    if let Ok(mut g) = ACTIVE.lock()
        && let Some(u) = g.as_mut()
    {
        u.paused = true;
    }
}
/// cast-stability 1212: opens the particle worker's belt for the calling thread (installs it once with
/// `chunk`-byte chunks): until [`pause_worker`], [`write`] on this thread stages into it. The host takes the
/// copies with [`take_worker`] after it joined the worker and submits them before every segment that reads
/// the written buffers (the particle segment and later), so each buffer holds the same bytes when it is read.
/// Profile p1 (Druid, 1080p): the particle update on the early_particles worker spent 1.9 s of 16 s in
/// `Queue::write_buffer` (a fresh staging buffer, mapped, per call) because the belt was the frame thread's only.
pub fn begin_worker(device: &wgpu::Device, chunk: u64) {
    let mut g = WORKER.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().is_none_or(|u| u.device != *device || u.chunk != chunk) {
        *g = Some(FrameUploads {
            device: device.clone(),
            belt: wgpu::util::StagingBelt::new(device.clone(), chunk),
            encoder: None,
            thread: std::thread::current().id(),
            writes: 0,
            bytes: 0,
            paused: false,
            chunk,
            max_write: 0,
            dispatches: Vec::new(),
        });
    }
    drop(g);
    ON_WORKER.with(|w| w.set(true));
}
fn worker_alloc_size(len: u64, chunk: u64, pow2: bool) -> u64 {
    if len > chunk && pow2 { len.next_power_of_two() } else { len }
}
/// One worker-belt write. A write larger than the chunk takes a chunk of its size rounded up
/// to a power of two so growing particle writes reuse buckets instead of pinning exact-size chunks.
fn worker_write(belt: &mut wgpu::util::StagingBelt, e: &mut wgpu::CommandEncoder, target: &wgpu::Buffer, offset: u64, data: &[u8], chunk: u64) {
    let len = data.len() as u64;
    let size = worker_alloc_size(len, chunk, pow2_on());
    let slice = belt.allocate(wgpu::BufferSize::new(size).unwrap(), const { wgpu::BufferSize::new(wgpu::COPY_BUFFER_ALIGNMENT).unwrap() });
    e.copy_buffer_to_buffer(slice.buffer(), slice.offset(), target, offset, len);
    let mut view = slice.get_mapped_range_mut().expect("worker belt chunk mapped");
    view.slice(..data.len()).copy_from_slice(data);
}
/// cast-stability 1212: `D2R_WORKER_BELT_MAX=<bytes>`: larger particle worker writes use `queue.write_buffer`
/// (unset: every aligned write uses the belt). Bounds the belt's chunks if power-of-two chunks are not enough.
fn worker_max() -> u64 {
    static MAX: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MAX.get_or_init(|| std::env::var("D2R_WORKER_BELT_MAX").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(u64::MAX))
}
/// cast-stability 1212: `D2R_WORKER_BELT_POW2=0` stages large worker writes in exact-size chunks.
fn pow2_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_WORKER_BELT_POW2").map_or(true, |v| v.trim() != "0"))
}
/// cast-stability 1212: (writes, bytes, largest write) staged through the particle worker's belt so far.
pub fn worker_stats() -> (u64, u64, u64) {
    WORKER.lock().ok().and_then(|g| g.as_ref().map(|u| (u.writes, u.bytes, u.max_write))).unwrap_or((0, 0, 0))
}
/// cast-stability 1212: later writes of the calling thread use the frame-thread rules again.
pub fn pause_worker() {
    ON_WORKER.with(|w| w.set(false));
}
/// Discards any uncommitted particle-worker staging belt and copy encoder after an aborted frame.
pub fn discard_worker() {
    ON_WORKER.with(|w| w.set(false));
    if let Some(mut u) = WORKER.lock().unwrap_or_else(|e| e.into_inner()).take() {
        drop(u.encoder.take());
        u.belt.finish();
        drop(u);
    }
}
/// cast-stability 1212: the copy encoder of the particle worker's writes since the last call (any thread; `None`
/// without writes). Its chunks return to the belt once its command buffer is submitted.
pub fn take_worker() -> Option<wgpu::CommandEncoder> {
    let mut g = WORKER.lock().ok()?;
    let u = g.as_mut()?;
    let e = u.encoder.take()?;
    u.belt.finish_and_recall_on_submit(&e);
    static TAKES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if TAKES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 1800 == 1799 {
        println!("906 cast-stability 1212 worker belt: {} writes, {:.1} MB staged, largest write {} KB", u.writes, u.bytes as f64 / 1048576.0, u.max_write >> 10);
    }
    Some(e)
}
/// cast-stability 1212: `D2R_WORKER_BELT=0` keeps the particle worker's writes on `queue.write_buffer`.
pub fn worker_belt_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_WORKER_BELT").map_or(true, |v| v.trim() != "0"))
}
/// Segmented hosts: `D2R_BELT=0` keeps every frame-thread write on `queue.write_buffer`.
pub fn belt_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_BELT").map_or(true, |v| v.trim() != "0"))
}
/// (writes, bytes) staged through the belt so far.
pub fn stats() -> (u64, u64) {
    ACTIVE.lock().ok().and_then(|g| g.as_ref().map(|u| (u.writes, u.bytes))).unwrap_or((0, 0))
}

/// 900f: grows the driver's command-buffer memory once, at load, above the
/// traversal's peak.
///
/// 900f-dx12-kmt1 (in-process D3DKMT log): every remaining DX12 frame-thread /
/// finisher block in the traversal (3-11 ms in `begin_encoding`'s command-list
/// Reset, `Close`, `ExecuteCommandLists`) is the NVIDIA UMD allocating a new
/// 1 MiB command-buffer allocation (CreateAllocation + MapGpuVirtualAddress +
/// MakeResident on the device paging queue) and CPU-waiting for the paging
/// fence; it happens when more commands are in flight than ever before (a
/// window arrives) or a new raw encoder is created (wgpu-core's encoder pool
/// grows when more encoders are in flight). The driver keeps that memory
/// (no DestroyAllocation in the traversal), so `encoders` command encoders held
/// at the same time, each recording `copies` 4-byte buffer copies between two
/// scratch buffers, then submitted together and waited for, leave the pool with
/// at least `encoders` raw encoders whose allocators already own the memory.
/// Nothing reads the scratch buffers; no render target is touched.
pub fn prewarm_command_memory(device: &wgpu::Device, queue: &wgpu::Queue, encoders: usize, copies: u32) -> serde_json::Value {
    let t0 = std::time::Instant::now();
    if encoders == 0 || copies == 0 {
        return serde_json::json!({"encoders": 0});
    }
    const SPAN: u64 = 64 << 10;
    let buffer = |label, usage| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: SPAN, usage, mapped_at_creation: false });
    let src = buffer("900f command-memory prewarm src", wgpu::BufferUsages::COPY_SRC);
    let dst = buffer("900f command-memory prewarm dst", wgpu::BufferUsages::COPY_DST);
    let mut list: Vec<wgpu::CommandEncoder> = (0..encoders).map(|_| device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("900f command-memory prewarm") })).collect();
    let workers = 4.min(encoders);
    let per = encoders.div_ceil(workers);
    std::thread::scope(|s| {
        let jobs: Vec<_> = list
            .chunks_mut(per)
            .map(|part| {
                let (src, dst) = (&src, &dst);
                s.spawn(move || {
                    for e in part.iter_mut() {
                        for i in 0..copies as u64 {
                            let off = (i * 4) % SPAN;
                            e.copy_buffer_to_buffer(src, off, dst, off, 4);
                        }
                    }
                })
            })
            .collect();
        jobs.into_iter().for_each(|j| j.join().unwrap());
    });
    let buffers: Vec<wgpu::CommandBuffer> = list.into_iter().map(|e| e.finish()).collect();
    let recorded_ms = t0.elapsed().as_secs_f64() * 1e3;
    let waited = queue.submit(buffers).is_some_and(|index| {
        device.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: Some(std::time::Duration::from_secs(20)) }).is_ok()
    });
    serde_json::json!({"encoders": encoders, "copies_per_encoder": copies, "recorded_ms": recorded_ms, "total_ms": t0.elapsed().as_secs_f64() * 1e3, "completed": waited})
}

/// `D2R_CBWARM=encoders,copies` (default 32,16384; `0` disables).
pub fn command_prewarm_config() -> (usize, u32) {
    match std::env::var("D2R_CBWARM") {
        Ok(v) => {
            let mut it = v.split(',').map(|x| x.trim().parse::<u64>().unwrap_or(0));
            let e = it.next().unwrap_or(0) as usize;
            (e, it.next().unwrap_or(16384) as u32)
        }
        Err(_) => (32, 16384),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn release_is_idempotent_and_clears_worker_flag() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        ON_WORKER.with(|w| w.set(true));
        release();
        assert!(!ON_WORKER.with(|w| w.get()));
        assert_eq!(stats(), (0, 0));
        assert_eq!(worker_stats(), (0, 0, 0));
        assert!(take_commands().is_none());
        assert!(take_encoder().is_none());
        assert!(take_worker().is_none());
        release();
        uninstall();
        assert_eq!(stats(), (0, 0));
        assert_eq!(worker_stats(), (0, 0, 0));
    }

    #[test]
    fn discard_worker_cleans_uncommitted_state_and_allows_fresh_frame() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        release();
        ON_WORKER.with(|w| w.set(true));
        discard_worker();
        assert!(!ON_WORKER.with(|w| w.get()));
        assert_eq!(worker_stats(), (0, 0, 0));
        assert!(take_worker().is_none());

        let device_and_queue = crate::block_on(async {
            let mut noop = wgpu::InstanceDescriptor::new_without_display_handle();
            noop.backends = wgpu::Backends::NOOP;
            noop.backend_options.noop.enable = true;
            let adapter = wgpu::Instance::new(noop).request_adapter(&Default::default()).await.ok()?;
            adapter.request_device(&Default::default()).await.ok()
        });
        let Some((device, queue)) = device_and_queue else { return };
        let target = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("discard_worker test target"),
            size: 64,
            usage: wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        begin_worker(&device, 1024);
        write(&queue, &target, 0, &[1, 2, 3, 4]);
        assert_eq!(worker_stats(), (1, 4, 4));
        discard_worker();
        assert!(!ON_WORKER.with(|w| w.get()));
        assert_eq!(worker_stats(), (0, 0, 0));
        assert!(take_worker().is_none());

        begin_worker(&device, 1024);
        write(&queue, &target, 0, &[5, 6, 7, 8]);
        pause_worker();
        assert_eq!(worker_stats(), (1, 4, 4));
        assert!(take_worker().is_some());
        release();
    }

    #[test]
    fn worker_alloc_rounds_oversized_writes_to_power_of_two() {
        let chunk = 1 << 20;
        assert_eq!(worker_alloc_size(4096, chunk, true), 4096);
        assert_eq!(worker_alloc_size(chunk, chunk, true), chunk);
        assert_eq!(worker_alloc_size(chunk + 4, chunk, true), 2 << 20);
        assert_eq!(worker_alloc_size(chunk + 4, chunk, false), chunk + 4);
    }
}
