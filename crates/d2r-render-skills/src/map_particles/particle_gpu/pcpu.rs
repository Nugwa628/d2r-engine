//! [`MapParticlesGpu::update`] split into
//! 1. an in-order pre-pass (the former per-draw checks: cast pipelines wait, withheld records, the lit
//!    environment invariant), one record lookup per draw;
//! 2. a pure per-draw PREPARE (export, exposure word, lit camera rows, atlas / NormalBend vertices, the
//!    batch test) spread over the workers pool in contiguous chunks;
//! 3. the former in-order COMMIT (shared bind groups, batch join, frame ring push, draw items).
//!
//! Same functions on the same inputs in the same draw order: the frame ring bytes, the vertex ring
//! bytes, the draw items and the batches are identical to the former path (`D2R_PARTICLE_CPU=0`).
//! `D2R_PARTICLE_CPU_CHECK=<n>` runs both paths every n-th frame and compares those bytes and items
//! (diagnostic, off by default). `D2R_PARTICLE_CPU_AB=<n>` uses the former path in every second
//! block of n trace frames (timing A/B in one run; the image is the same either way).
//! Measured window run w16 (2026-11-25, 123s, 4K): the frame thread waited 3.4 ms per frame at the
//! particle join (enc_foliage wall 3.60 ms, thread CPU 0.14 ms) for the 5.6 ms of `update`.
use super::*;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::OnceLock;

const ENV: &str = "D2R_PARTICLE_CPU";
/// Draws per claimed chunk (AUTHORED): neighbouring draws of one instance share the export camera.
const CHUNK: usize = 16;
/// Fewest draws worth spreading over the pool (AUTHORED); fewer are prepared on the calling thread.
const PARALLEL_FROM: usize = 48;

/// ON unless `D2R_PARTICLE_CPU=0` (read once).
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var(ENV).map_or(true, |v| v.trim() != "0");
        println!("906 particles pcpu: {} (parallel prepare + in-order commit of the particle draws; {ENV}=0 = former path)", if on { "ON" } else { "OFF" });
        on
    })
}

fn env_n(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.trim().parse::<u64>().ok().filter(|n| *n > 0)
}

/// Timing A/B in one run: the former path in every second block of `n` trace frames.
fn ab_off(epoch: u64) -> bool {
    static AB: OnceLock<Option<u64>> = OnceLock::new();
    AB.get_or_init(|| {
        let n = env_n("D2R_PARTICLE_CPU_AB");
        if let Some(n) = n {
            println!("906 particles pcpu A/B: former path in trace frames [n, 2n), [3n, 4n), ... with n = {n} (timing only)");
        }
        n
    })
    .is_some_and(|n| (epoch / n) % 2 == 1)
}

fn check_every() -> Option<u64> {
    static N: OnceLock<Option<u64>> = OnceLock::new();
    *N.get_or_init(|| env_n("D2R_PARTICLE_CPU_CHECK"))
}

/// `D2R_PARTICLE_DIGEST=1` (parity runs only, off by default): one line per update with a hash of the frame's
/// particle GPU inputs (ring bank / stream / vertex bytes, batch bytes, the draw items without their bind group keys).
fn digest_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PARTICLE_DIGEST").is_ok_and(|v| v == "1"))
}

/// The diagnostics that print per draw keep the former single-thread order.
fn diagnostics() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_DIAG").is_ok_and(|v| v == "1") || std::env::var("D2R_DIAG_GAIN").is_ok())
}

/// One draw that passed the pre-pass.
struct Job<'a> {
    draw: &'a ParticleDraw,
    inst: &'a ParticleInstance,
    effect: &'a ParticleEffect,
    pair: &'a ShaderPairGpu,
    behind_caster: bool,
    record_id: usize,
}

/// batch group 0 by (shared group id, batch stream bytes): what `make_groups` binds for a batch is the
/// record's pair, textures and samplers (= the shared group id), the frame ring, the soft-depth view and sampler,
/// the zero row and the stream ring range of that size. Emptied where the shared groups are (ring growth, lit images,
/// resize) and when the stream ring grows; the former path built every batch group every frame.
#[derive(Default)]
pub(super) struct Cache {
    groups: std::collections::HashMap<(usize, u64), wgpu::BindGroup>,
    /// Reusable per-chunk BANK/STREAM slabs (`D2R_PCPU_SLAB=0` off).
    slab: Vec<SlabChunk>,
    /// Reusable open-batch lookup table keyed by `(instance, group_id, pass_lvl)`.
    open_slab: std::collections::HashMap<(u64, usize, u8), usize>,
    /// Reusable ring-slot scatter source list `(chunk_idx, slot)` for parallel copy into `RingCpu`.
    slot_src: Vec<(usize, usize)>,
}
/// Most cached batch groups (AUTHORED); a full cache is emptied.
const CACHE_MAX: usize = 1024;
impl Cache {
    pub(super) fn invalidate(&mut self) {
        self.groups.clear();
    }
}

/// One chunk's reusable BANK/STREAM/metadata buffers (zero per-draw heap allocs).
struct SlabChunk {
    banks: Vec<[u8; BANK]>,
    streams: Vec<[u8; STREAM]>,
    meta: Vec<std::result::Result<PreparedMeta, Failed>>,
}

impl SlabChunk {
    fn new() -> Self {
        Self {
            banks: vec![[0u8; BANK]; CHUNK],
            streams: vec![[0u8; STREAM]; CHUNK],
            meta: Vec::with_capacity(CHUNK),
        }
    }
}

/// Per-draw metadata beside `SlabChunk::{banks, streams}`.
enum PreparedMeta {
    Zero,
    Draw {
        bytes: Option<Vec<u8>>,
        mv: M4,
        bend: bool,
        batch: bool,
        /// True when this draw and the previous slot in the same chunk are both batchable for
        /// the same `(instance, record_id)` and passed `batch::same_draw` on the worker thread.
        same_as_prev: bool,
    },
}

/// Slab-backed pending batch entry (stores `(chunk_idx, slot)` instead of boxed banks).
struct PendingSlab {
    item: usize,
    record_id: usize,
    mv: M4,
    members: Vec<(usize, usize)>,
}

/// Compact pre-pass draw entry storing dense `record_id` (zero per-draw `String` / `GroupKey` clones).
struct PickedSlab<'a> {
    draw: usize,
    behind_caster: bool,
    inst: &'a ParticleInstance,
    effect: &'a ParticleEffect,
    pair: usize,
    record_id: usize,
}

/// Zero-alloc slab + interned record keys + chunked timing (`D2R_PCPU_SLAB=0`: boxed path).
fn slab_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PCPU_SLAB").map_or(true, |v| v.trim() != "0"))
}

/// One draw after the pre-pass (boxed fallback path).
struct Picked<'a> {
    draw: usize,
    behind_caster: bool,
    inst: &'a ParticleInstance,
    effect: &'a ParticleEffect,
    pair: usize,
    record_id: usize,
}

/// Result of the pure part of one draw.
enum Prepared {
    /// Zero-area plane quad: skipped and counted, as the former path.
    Zero,
    Draw {
        bank: Box<[u8; BANK]>,
        stream: Box<[u8; STREAM]>,
        bytes: Option<Vec<u8>>,
        mv: M4,
        bend: bool,
        /// batch: the draw may join its instance's batch.
        batch: bool,
    },
}

/// A failed prepare and whether the former path had counted the draw as lit before the error.
type Failed = (crate::Error, bool);

/// Frame-constant inputs of the prepare.
struct Cx<'a> {
    view: &'a M4,
    projection: &'a M4,
    extent: [u32; 2],
    exposure: f32,
    rows: Option<&'a [u8; 208]>,
    batch_on: bool,
    reuse_camera: bool,
    export_ns: AtomicU64,
    /// The reduced levels (None = every draw at `extent`).
    transp: Option<&'a super::transp::Transp>,
}

/// Cache consecutive `(instance, record)` lookups in `pcpu`'s pre-pass and batch
/// per-worker `export_ns` atomic updates (`D2R_PCPU_FAST_PRE=0`: former per-draw lookups/atomics).
fn fast_pre_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PCPU_FAST_PRE").map_or(true, |v| v.trim() != "0"))
}

/// In-place `prepare` writing directly into reusable slab buffers (zero per-draw Box allocs).
fn prepare_into(
    cx: &Cx,
    job: &Job,
    camera: &mut Option<(u64, ExportCamera)>,
    bank: &mut [u8; BANK],
    stream: &mut [u8; STREAM],
) -> std::result::Result<PreparedMeta, Failed> {
    let (d, inst, effect) = (job.draw, job.inst, job.effect);
    let rec = &effect.records[d.record];
    if !cx.reuse_camera {
        *camera = None;
    }
    let camera = match camera {
        Some((id, current)) if *id == d.instance => current,
        slot => &mut slot.insert((d.instance, ExportCamera::new(&inst.world, cx.view, cx.projection))).1,
    };
    let recorded;
    let fr = match &d.data {
        Some(fr) => fr,
        None => {
            recorded = rec.store.frame(d.frame).map_err(|e| (e, false))?;
            &recorded
        }
    };
    let extent = cx.transp.map_or(cx.extent, |t| t.extent(&inst.key, d.record, job.behind_caster, job.pair.pass, cx.extent));
    match export_camera_into(rec, fr, camera, extent, bank, stream) {
        Ok(()) => {}
        Err(crate::Error::ZeroAreaQuad(_)) => {
            super::super::plane_lit::diag(&inst.key, d.record, "export", || "zero-area quad, skipped".into());
            return Ok(PreparedMeta::Zero);
        }
        Err(e) => return Err((e, false)),
    }
    crate::map_particles::exposure::patch(&mut bank[..], cx.exposure);
    let (lit, pass) = (job.pair.lit, job.pair.pass);
    if lit {
        let rows = cx.rows.ok_or_else(|| (bad("lit environment not set for this frame (set_environment)"), false))?;
        bank[2560..2560 + 208].copy_from_slice(rows);
        super::transp::patch_lit_rows(&mut bank[2560..2560 + 208], cx.extent, extent);
    }
    let baked = effect.atlas_tiles[d.record];
    let mut bytes: Option<Vec<u8>> = d.data.as_ref().and_then(super::super::enchant::node_vb);
    if bytes.is_none() {
        bytes = d.data.as_ref().and_then(|fr| super::super::castapi::diabclip::objfx_vb_part(fr, &effect.geometry[d.record].0, Some(rec.part as usize)));
    }
    let mut bend = false;
    if baked.is_some() || lit {
        let shared = &effect.geometry[d.record].0;
        let lit_err = |e| (e, lit);
        if let Some(baked) = baked {
            let tile: [u8; 32] = fr.side.get("atlas.d12").and_then(|b| b.get(..32)).ok_or_else(|| lit_err(bad("atlas frame")))?.try_into().unwrap();
            if tile != baked {
                bytes = Some(atlas_vertices(shared, &tile).map_err(lit_err)?);
            }
        }
        if lit {
            if let Some(corners) = record_normal_bend(rec, fr, &inst.world, cx.view).map_err(lit_err)? {
                apply_normal_bend(bytes.get_or_insert_with(|| shared.to_vec()), &corners).map_err(lit_err)?;
                bend = true;
            } else if let Some(corners) = super::super::plane_lit::corners(rec, fr).map_err(lit_err)? {
                super::super::plane_lit::diag(&inst.key, d.record, "bend", || format!("plane5 corners {:?}", corners[0]));
                apply_normal_bend(bytes.get_or_insert_with(|| shared.to_vec()), &corners).map_err(lit_err)?;
                bend = true;
            } else if let Some(corners) = super::super::fastlit_billboard::oriented_corners(rec, fr, camera, &stream[..]).map_err(lit_err)? {
                apply_normal_bend(bytes.get_or_insert_with(|| shared.to_vec()), &corners).map_err(lit_err)?;
                bend = true;
            }
            super::super::plane_lit::diag(&inst.key, d.record, "lit", || format!("pass {pass:?} pos {:?} scale {:?} plane5 {:?}", floats::<4>(&fr.sample[..], 0).ok(), floats::<4>(&fr.sample[..], 16).ok(), fr.side.get("source-plane5.d12").and_then(|p| floats::<7>(p, 0).ok())));
        }
    }
    let batch = !job.behind_caster && pass != ParticlePass::Opaque && !lit && cx.batch_on && {
        let (svb, sib) = &effect.geometry[d.record];
        super::super::batch::batchable(&bank[..], &stream[..], bytes.is_some(), svb, sib)
    };
    if lit {
        super::super::plane_lit::gain(&inst.key, rec, &mut stream[..]);
        super::super::plane_lit::diag(&inst.key, d.record, "dump", || {
            let hex = |b: &[u8]| b.chunks_exact(4).map(|w| format!("{:08x}", u32::from_le_bytes(w.try_into().unwrap()))).collect::<Vec<_>>().join(" ");
            format!("cb3[0..17] {} | vscb4[0..18] {} | vscb10[0] {} | pscb4[0..8] {} | pscb3 {} | stream {} | vb {}", hex(&bank[..272]), hex(&bank[512..512 + 288]), hex(&bank[1024..1040]), hex(&bank[1280..1280 + 128]), hex(&bank[2560..2560 + 208]), hex(&stream[..304]), bytes.as_deref().map_or("shared".into(), |b| hex(&b[..b.len().min(76 * 4)])))
        });
    }
    Ok(PreparedMeta::Draw { bytes, mv: camera.model_view, bend, batch, same_as_prev: false })
}

/// The former `draw_particle` from the export to the ring push, without the shared state (bind groups, batches, ring).
fn prepare(cx: &Cx, job: &Job, camera: &mut Option<(u64, ExportCamera)>, local_export_ns: &mut u64) -> std::result::Result<Prepared, Failed> {
    let (d, inst, effect) = (job.draw, job.inst, job.effect);
    let rec = &effect.records[d.record];
    let t0 = std::time::Instant::now();
    if !cx.reuse_camera {
        *camera = None;
    }
    let camera = match camera {
        Some((id, current)) if *id == d.instance => current,
        slot => &mut slot.insert((d.instance, ExportCamera::new(&inst.world, cx.view, cx.projection))).1,
    };
    // One decode of a recorded frame (the former path decoded it again for atlas / lit records: same bytes).
    let recorded;
    let fr = match &d.data {
        Some(fr) => fr,
        None => {
            recorded = rec.store.frame(d.frame).map_err(|e| (e, false))?;
            &recorded
        }
    };
    let extent = cx.transp.map_or(cx.extent, |t| t.extent(&inst.key, d.record, job.behind_caster, job.pair.pass, cx.extent));
    let (mut bank, mut stream) = match export_camera(rec, fr, camera, extent) {
        Ok(x) => x,
        Err(crate::Error::ZeroAreaQuad(_)) => {
            super::super::plane_lit::diag(&inst.key, d.record, "export", || "zero-area quad, skipped".into());
            return Ok(Prepared::Zero);
        }
        Err(e) => return Err((e, false)),
    };
    *local_export_ns += t0.elapsed().as_nanos() as u64;
    crate::map_particles::exposure::patch(&mut bank[..], cx.exposure);
    let (lit, pass) = (job.pair.lit, job.pair.pass);
    if lit {
        let rows = cx.rows.ok_or_else(|| (bad("lit environment not set for this frame (set_environment)"), false))?;
        bank[2560..2560 + 208].copy_from_slice(rows);
        super::transp::patch_lit_rows(&mut bank[2560..2560 + 208], cx.extent, extent);
    }
    let baked = effect.atlas_tiles[d.record];
    let mut bytes: Option<Vec<u8>> = d.data.as_ref().and_then(super::super::enchant::node_vb);
    if bytes.is_none() {
        bytes = d.data.as_ref().and_then(|fr| super::super::castapi::diabclip::objfx_vb_part(fr, &effect.geometry[d.record].0, Some(rec.part as usize)));
    }
    let mut bend = false;
    if baked.is_some() || lit {
        let shared = &effect.geometry[d.record].0;
        let lit_err = |e| (e, lit);
        if let Some(baked) = baked {
            let tile: [u8; 32] = fr.side.get("atlas.d12").and_then(|b| b.get(..32)).ok_or_else(|| lit_err(bad("atlas frame")))?.try_into().unwrap();
            if tile != baked {
                bytes = Some(atlas_vertices(shared, &tile).map_err(lit_err)?);
            }
        }
        if lit {
            if let Some(corners) = record_normal_bend(rec, fr, &inst.world, cx.view).map_err(lit_err)? {
                apply_normal_bend(bytes.get_or_insert_with(|| shared.to_vec()), &corners).map_err(lit_err)?;
                bend = true;
            } else if let Some(corners) = super::super::plane_lit::corners(rec, fr).map_err(lit_err)? {
                super::super::plane_lit::diag(&inst.key, d.record, "bend", || format!("plane5 corners {:?}", corners[0]));
                apply_normal_bend(bytes.get_or_insert_with(|| shared.to_vec()), &corners).map_err(lit_err)?;
                bend = true;
            } else if let Some(corners) = super::super::fastlit_billboard::oriented_corners(rec, fr, camera, &stream[..]).map_err(lit_err)? {
                apply_normal_bend(bytes.get_or_insert_with(|| shared.to_vec()), &corners).map_err(lit_err)?;
                bend = true;
            }
            super::super::plane_lit::diag(&inst.key, d.record, "lit", || format!("pass {pass:?} pos {:?} scale {:?} plane5 {:?}", floats::<4>(&fr.sample[..], 0).ok(), floats::<4>(&fr.sample[..], 16).ok(), fr.side.get("source-plane5.d12").and_then(|p| floats::<7>(p, 0).ok())));
        }
    }
    let batch = !job.behind_caster && pass != ParticlePass::Opaque && !lit && cx.batch_on && {
        let (svb, sib) = &effect.geometry[d.record];
        super::super::batch::batchable(&bank[..], &stream[..], bytes.is_some(), svb, sib)
    };
    if lit {
        super::super::plane_lit::gain(&inst.key, rec, &mut stream[..]);
        super::super::plane_lit::diag(&inst.key, d.record, "dump", || {
            let hex = |b: &[u8]| b.chunks_exact(4).map(|w| format!("{:08x}", u32::from_le_bytes(w.try_into().unwrap()))).collect::<Vec<_>>().join(" ");
            format!("cb3[0..17] {} | vscb4[0..18] {} | vscb10[0] {} | pscb4[0..8] {} | pscb3 {} | stream {} | vb {}", hex(&bank[..272]), hex(&bank[512..512 + 288]), hex(&bank[1024..1040]), hex(&bank[1280..1280 + 128]), hex(&bank[2560..2560 + 208]), hex(&stream[..304]), bytes.as_deref().map_or("shared".into(), |b| hex(&b[..b.len().min(76 * 4)])))
        });
    }
    Ok(Prepared::Draw { bank, stream, bytes, mv: camera.model_view, bend, batch })
}

/// Per-frame timing of the split path (CPU, timing only).
#[derive(Default, Clone, Copy)]
struct Times {
    total: f64,
    pre: f64,
    prep_wall: f64,
    prep_sum: f64,
    commit: f64,
    tail: f64,
    finish: f64,
    flush_ring: f64,
    flush_batch: f64,
    threads: f64,
}

/// Every 240 frames per mode while the frame trace or the A/B runs: one console line of medians.
fn log(on: bool, t: Times) {
    static ACC: std::sync::Mutex<[Vec<Times>; 2]> = std::sync::Mutex::new([Vec::new(), Vec::new()]);
    if !crate::frame_trace::enabled() {
        return;
    }
    let mut g = ACC.lock().unwrap_or_else(|p| p.into_inner());
    let v = &mut g[on as usize];
    v.push(t);
    if v.len() < 240 {
        return;
    }
    let med = |f: &dyn Fn(&Times) -> f64| {
        let mut x: Vec<f64> = v.iter().map(f).collect();
        x.sort_by(|a, b| a.total_cmp(b));
        x[x.len() / 2]
    };
    if on {
        println!(
            "906 PCPU on 240 frames median: update {:.3} ms = pre {:.3} + prepare wall {:.3} (sum {:.3} over {:.0} threads) + commit {:.3} + finish/flush {:.3} (batch finish {:.3}, ring write {:.3}, batch write {:.3})",
            med(&|t| t.total), med(&|t| t.pre), med(&|t| t.prep_wall), med(&|t| t.prep_sum), med(&|t| t.threads), med(&|t| t.commit), med(&|t| t.tail), med(&|t| t.finish), med(&|t| t.flush_ring), med(&|t| t.flush_batch)
        );
    } else {
        println!("906 PCPU off 240 frames median: update {:.3} ms (former path)", med(&|t| t.total));
    }
    v.clear();
}

/// Scatter-copies direct-draw bank and stream slices from prepared slabs into `RingCpu` in
/// parallel chunks (safe Rust, byte-identical to serial `RingCpu::push`).
fn scatter_slab_into_ring(
    slot_src: &[(usize, usize)],
    slab: &[SlabChunk],
    bank: &mut [u8],
    stream: &mut [u8],
) {
    const COPY_CHUNK: usize = 32;
    let n = slot_src.len();
    if n == 0 {
        return;
    }
    let bank_out = &mut bank[..n * BANK];
    let stream_out = &mut stream[..n * STREAM];
    if n >= PARALLEL_FROM && crate::workers::steal_on() {
        let chunks: Vec<std::sync::Mutex<Option<(usize, &mut [u8], &mut [u8])>>> = bank_out
            .chunks_mut(COPY_CHUNK * BANK)
            .zip(stream_out.chunks_mut(COPY_CHUNK * STREAM))
            .enumerate()
            .map(|(k, (b, s))| std::sync::Mutex::new(Some((k * COPY_CHUNK, b, s))))
            .collect();
        let next = AtomicUsize::new(0);
        let workers = (crate::workers::capacity() + 1).min(chunks.len()).max(1);
        let _ = crate::workers::steal(workers, &|| loop {
            let k = next.fetch_add(1, Ordering::Relaxed);
            let Some(cell) = chunks.get(k) else { break };
            let Some((base, b_dst, s_dst)) = cell.lock().unwrap_or_else(|p| p.into_inner()).take() else { continue };
            let count = b_dst.len() / BANK;
            for j in 0..count {
                let (ci, slot) = slot_src[base + j];
                b_dst[j * BANK..(j + 1) * BANK].copy_from_slice(&slab[ci].banks[slot]);
                s_dst[j * STREAM..(j + 1) * STREAM].copy_from_slice(&slab[ci].streams[slot]);
            }
        });
        for cell in chunks {
            if let Some((base, b_dst, s_dst)) = cell.into_inner().unwrap_or_else(|p| p.into_inner()) {
                let count = b_dst.len() / BANK;
                for j in 0..count {
                    let (ci, slot) = slot_src[base + j];
                    b_dst[j * BANK..(j + 1) * BANK].copy_from_slice(&slab[ci].banks[slot]);
                    s_dst[j * STREAM..(j + 1) * STREAM].copy_from_slice(&slab[ci].streams[slot]);
                }
            }
        }
    } else {
        for (j, &(ci, slot)) in slot_src.iter().enumerate() {
            bank_out[j * BANK..(j + 1) * BANK].copy_from_slice(&slab[ci].banks[slot]);
            stream_out[j * STREAM..(j + 1) * STREAM].copy_from_slice(&slab[ci].streams[slot]);
        }
    }
}

impl MapParticlesGpu {
    /// Which path this frame uses (the former loop when false).
    pub(super) fn split(&self) -> bool {
        on() && !ab_off(crate::frame_trace::frame_epoch())
    }

    /// The former path's timing line (A/B blocks).
    pub(super) fn former_done(&self, t0: std::time::Instant) {
        log(false, Times { total: t0.elapsed().as_secs_f64() * 1e3, ..Default::default() });
        self.digest();
    }

    /// `D2R_PARTICLE_DIGEST=1`: the digest line of this update (both paths).
    fn digest(&self) {
        if !digest_on() {
            return;
        }
        use std::hash::{Hash, Hasher};
        static UPDATES: AtomicU64 = AtomicU64::new(0);
        let n = UPDATES.fetch_add(1, Ordering::Relaxed);
        let mut h = std::hash::DefaultHasher::new(); // fixed keys: comparable across runs
        (self.cpu.bank_bytes(), self.cpu.stream_bytes(), &self.cpu.vb, &self.bstream, &self.bib).hash(&mut h);
        for x in &self.frame_items {
            let record = self.records.key_by_id(x.record_id);
            format!("{:?}", (x.pass, x.behind_caster, record, x.ring, x.vb, x.batch)).hash(&mut h);
        }
        for p in &self.placed {
            (p.stream, p.ib).hash(&mut h);
        }
        println!("906 PCPU digest update {n}: {:016x} ({} items, {} ring B)", h.finish(), self.frame_items.len(), self.cpu.bank_bytes().len());
    }

    /// `update` with the split per-draw work (same results as the former loop; see the module comment).
    pub(super) fn update_parallel(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, streamer: &ParticleStreamer, draws: &[ParticleDraw], view: &M4, projection: &M4) -> Result<ParticleGpuStats> {
        static FRAMES: AtomicU64 = AtomicU64::new(0);
        let frame = FRAMES.fetch_add(1, Ordering::Relaxed);
        let r = if let Some(n) = check_every().filter(|n| frame % n == 0) {
            self.check(device, queue, streamer, draws, view, projection, frame / n)
        } else {
            self.update_split(device, queue, streamer, draws, view, projection)
        };
        self.digest();
        r
    }

    fn update_split(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, streamer: &ParticleStreamer, draws: &[ParticleDraw], view: &M4, projection: &M4) -> Result<ParticleGpuStats> {
        if slab_on() {
            return self.update_split_slab(device, queue, streamer, draws, view, projection);
        }
        let t_all = std::time::Instant::now();
        let mut times = Times::default();
        let mut st = ParticleGpuStats::default();
        self.frame_items.clear();
        self.open.clear(); // batch: nothing left from a failed frame
        self.batches.clear();
        self.cpu.begin();
        self.poll_deferred(None); // prep (c)
        if let Some(soft) = self.soft.as_mut() {
            soft.set_far(queue, projection)?;
        }
        self.census(streamer, draws, view, projection); // torch diagnostic (off by default)
        self.ensure_ring(device, draws.len()); // perf (b)
        static REUSE_CAMERA: OnceLock<bool> = OnceLock::new();
        let reuse_camera = *REUSE_CAMERA.get_or_init(|| std::env::var("D2R_PARTICLE_EXPORT_CAMERA").as_deref() != Ok("0"));
        // 1. in-order pre-pass: the former loop's checks, in the former order.
        let t = std::time::Instant::now();
        let aura = crate::classfx::paladin_aura::caster_depth_aura(); // The connected hero's shown aura too
        let fast_pre = fast_pre_on();
        let mut last_hit: Option<(u64, usize, bool, &ParticleInstance, &ParticleEffect, usize, usize)> = None;
        let mut last_miss: Option<(u64, usize)> = None;
        let mut picked: Vec<Picked> = Vec::with_capacity(draws.len());
        for (i, d) in draws.iter().enumerate() {
            if fast_pre {
                if let Some((li, lr, behind_caster, inst, effect, pair, record_id)) = last_hit {
                    if li == d.instance && lr == d.record {
                        picked.push(Picked { draw: i, behind_caster, inst, effect, pair, record_id });
                        continue;
                    }
                } else if last_miss == Some((d.instance, d.record)) {
                    st.withheld_draws += 1;
                    continue;
                }
            }
            let inst = &streamer.instances[&d.instance];
            let record_id = if let Some(id) = self.records.id(&inst.key, d.record) {
                id
            } else {
                if self.deferred.as_ref().is_some_and(|x| x.job.is_some() && x.keys.contains(&inst.key))
                    && !self.deferred.as_mut().and_then(|x| x.stream.as_mut()).is_some_and(|s| s.ask(&inst.key)) // Asked first, not waited for
                {
                    let _h = d2r_assets::hitch::span(format!("particles wait for cast pipelines {}", inst.key));
                    self.poll_deferred(Some(&inst.key)); // This cast waits for its pipelines
                }
                if let Some(id) = self.records.id(&inst.key, d.record) {
                    id
                } else {
                    st.withheld_draws += 1; // 904: record withheld at preparation
                    if fast_pre {
                        last_hit = None;
                        last_miss = Some((d.instance, d.record));
                    }
                    continue;
                }
            };
            let rg = self.records.get_by_id(record_id);
            if self.pairs[rg.pair].as_ref().expect("a drawn record's pair is built with it").lit && self.lit.as_ref().and_then(|l| l.camera_rows.as_ref()).is_none() {
                return Err(bad("lit environment not set for this frame (set_environment)"));
            }
            let behind_caster = super::behind_caster(aura, streamer, &inst.key, d.instance, d.record);
            let pair = rg.pair;
            let effect = &streamer.catalogue.effects[&inst.key];
            if fast_pre {
                last_miss = None;
                last_hit = Some((d.instance, d.record, behind_caster, inst, effect, pair, record_id));
            }
            picked.push(Picked { draw: i, behind_caster, inst, effect, pair, record_id });
        }
        times.pre = t.elapsed().as_secs_f64() * 1e3;
        // 2. pure prepare, in parallel chunks.
        let t = std::time::Instant::now();
        let cx = Cx {
            view,
            projection,
            extent: self.extent,
            exposure: crate::map_particles::exposure::frame_value(self.exposure, true),
            rows: self.lit.as_ref().and_then(|l| l.camera_rows.as_ref()),
            batch_on: super::super::batch::on(),
            reuse_camera,
            export_ns: AtomicU64::new(0),
            transp: self.transp.as_ref(),
        };
        let jobs: Vec<Job> = picked
            .iter()
            .map(|p| Job { draw: &draws[p.draw], inst: p.inst, effect: p.effect, pair: self.pairs[p.pair].as_ref().expect("a drawn record's pair is built with it"), behind_caster: p.behind_caster, record_id: p.record_id })
            .collect();
        let results: Vec<OnceLock<std::result::Result<Prepared, Failed>>> = (0..jobs.len()).map(|_| OnceLock::new()).collect();
        let next = AtomicUsize::new(0);
        let sum_ns = AtomicU64::new(0);
        let work = || {
            let t = std::time::Instant::now();
            let mut camera = None;
            let mut local_export_ns = 0u64;
            loop {
                let c = next.fetch_add(1, Ordering::Relaxed);
                let from = c * CHUNK;
                if from >= jobs.len() {
                    break;
                }
                for i in from..(from + CHUNK).min(jobs.len()) {
                    let _ = results[i].set(prepare(&cx, &jobs[i], &mut camera, &mut local_export_ns));
                }
            }
            cx.export_ns.fetch_add(local_export_ns, Ordering::Relaxed);
            sum_ns.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
        };
        let chunks = jobs.len().div_ceil(CHUNK);
        let threads = if jobs.len() >= PARALLEL_FROM && crate::workers::steal_on() && !diagnostics() {
            let n = (crate::workers::capacity() + 1).min(chunks).max(1);
            let r = crate::workers::steal(n, &work);
            if r.panicked {
                return Err(bad("particle prepare worker panicked (pcpu)"));
            }
            n - r.revoked // pool jobs taken back unstarted did no work (a busy pool runs all of it here)
        } else {
            work();
            1
        };
        times.prep_wall = t.elapsed().as_secs_f64() * 1e3;
        times.prep_sum = sum_ns.load(Ordering::Relaxed) as f64 / 1e6;
        times.threads = threads as f64;
        st.export_ms += cx.export_ns.load(Ordering::Relaxed) as f64 / 1e6;
        drop(jobs);
        // 3. in-order commit.
        let t = std::time::Instant::now();
        let mut refused_now = BTreeSet::new();
        for (p, slot) in picked.into_iter().zip(results) {
            let d = &draws[p.draw];
            let prepared = slot.into_inner().expect("every claimed draw is prepared");
            if let Err(e) = self.commit(device, d, p.record_id, p.pair, p.behind_caster, prepared, &mut st) {
                let key = self.records.key_by_id(p.record_id).clone();
                st.refused_draws += 1;
                if refused_now.insert(key.clone()) && !self.refused_prev.contains(&key) {
                    println!("906 particles {} record {} REFUSED from frame draw (B10b per-draw refusal; episode {}): {e}", key.0, key.1, self.refused_episodes + 1);
                    self.refused_episodes += 1;
                }
            }
        }
        self.refused_prev = refused_now;
        times.commit = t.elapsed().as_secs_f64() * 1e3;
        let t0 = std::time::Instant::now();
        self.finish_parallel(streamer, &mut st); // batch (builds in parallel, placed in order)
        times.finish = t0.elapsed().as_secs_f64() * 1e3;
        let t = std::time::Instant::now();
        self.flush_ring(device, queue, &mut st);
        times.flush_ring = t.elapsed().as_secs_f64() * 1e3;
        let t = std::time::Instant::now();
        self.flush(device, queue)?; // batch (cached batch groups)
        times.flush_batch = t.elapsed().as_secs_f64() * 1e3;
        st.write_ms += t0.elapsed().as_secs_f64() * 1e3;
        times.tail = t0.elapsed().as_secs_f64() * 1e3;
        st.refused_episodes = self.refused_episodes;
        st.slots_live = self.frame_items.len();
        st.slots_created = self.groups_created;
        st.ring_cap = self.ring.as_ref().map_or(0, |r| r.cap);
        st.groups = self.groups.len();
        st.released_pending = self.released.len();
        st.weighted_draws = self.frame_items.iter().filter(|x| x.pass == ParticlePass::Weighted).count();
        st.additive_draws = self.frame_items.iter().filter(|x| x.pass == ParticlePass::Additive).count();
        st.opaque_draws = self.frame_items.iter().filter(|x| x.pass == ParticlePass::Opaque).count();
        times.total = t_all.elapsed().as_secs_f64() * 1e3;
        log(true, times);
        Ok(st)
    }

    /// Zero-alloc slab + interned record keys + MRU batch join (`D2R_PCPU_SLAB=0` -> boxed `update_split`).
    fn update_split_slab(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, streamer: &ParticleStreamer, draws: &[ParticleDraw], view: &M4, projection: &M4) -> Result<ParticleGpuStats> {
        let trace_on = crate::frame_trace::enabled();
        let t_all = std::time::Instant::now();
        let mut times = Times::default();
        let mut st = ParticleGpuStats::default();
        self.frame_items.clear();
        self.open.clear();
        self.batches.clear();
        self.cpu.begin();
        self.poll_deferred(None);
        if let Some(soft) = self.soft.as_mut() {
            soft.set_far(queue, projection)?;
        }
        self.census(streamer, draws, view, projection);
        self.ensure_ring(device, draws.len());
        static REUSE_CAMERA: OnceLock<bool> = OnceLock::new();
        let reuse_camera = *REUSE_CAMERA.get_or_init(|| std::env::var("D2R_PARTICLE_EXPORT_CAMERA").as_deref() != Ok("0"));
        // 1. in-order pre-pass using dense `record_id` (zero per-draw String/GroupKey clones).
        let t = std::time::Instant::now();
        let aura = crate::classfx::paladin_aura::caster_depth_aura();
        let fast_pre = fast_pre_on();
        let mut last_hit: Option<(u64, usize, bool, &ParticleInstance, &ParticleEffect, usize, usize)> = None;
        let mut last_miss: Option<(u64, usize)> = None;
        let mut picked: Vec<PickedSlab> = Vec::with_capacity(draws.len());
        for (i, d) in draws.iter().enumerate() {
            if fast_pre {
                if let Some((li, lr, behind_caster, inst, effect, pair, record_id)) = last_hit {
                    if li == d.instance && lr == d.record {
                        picked.push(PickedSlab { draw: i, behind_caster, inst, effect, pair, record_id });
                        continue;
                    }
                } else if last_miss == Some((d.instance, d.record)) {
                    st.withheld_draws += 1;
                    continue;
                }
            }
            let inst = &streamer.instances[&d.instance];
            let record_id = if let Some(id) = self.records.id(&inst.key, d.record) {
                id
            } else {
                if self.deferred.as_ref().is_some_and(|x| x.job.is_some() && x.keys.contains(&inst.key))
                    && !self.deferred.as_mut().and_then(|x| x.stream.as_mut()).is_some_and(|s| s.ask(&inst.key))
                {
                    let _h = d2r_assets::hitch::span(format!("particles wait for cast pipelines {}", inst.key));
                    self.poll_deferred(Some(&inst.key));
                }
                if let Some(id) = self.records.id(&inst.key, d.record) {
                    id
                } else {
                    st.withheld_draws += 1;
                    if fast_pre {
                        last_hit = None;
                        last_miss = Some((d.instance, d.record));
                    }
                    continue;
                }
            };
            let rg = self.records.get_by_id(record_id);
            if self.pairs[rg.pair].as_ref().expect("a drawn record's pair is built with it").lit && self.lit.as_ref().and_then(|l| l.camera_rows.as_ref()).is_none() {
                return Err(bad("lit environment not set for this frame (set_environment)"));
            }
            let behind_caster = super::behind_caster(aura, streamer, &inst.key, d.instance, d.record);
            let pair = rg.pair;
            let effect = &streamer.catalogue.effects[&inst.key];
            if fast_pre {
                last_miss = None;
                last_hit = Some((d.instance, d.record, behind_caster, inst, effect, pair, record_id));
            }
            picked.push(PickedSlab { draw: i, behind_caster, inst, effect, pair, record_id });
        }
        times.pre = t.elapsed().as_secs_f64() * 1e3;
        // 2. pure prepare into reusable per-chunk slabs (zero per-draw Box allocs).
        let t = std::time::Instant::now();
        let cx = Cx {
            view,
            projection,
            extent: self.extent,
            exposure: crate::map_particles::exposure::frame_value(self.exposure, true),
            rows: self.lit.as_ref().and_then(|l| l.camera_rows.as_ref()),
            batch_on: super::super::batch::on(),
            reuse_camera,
            export_ns: AtomicU64::new(0),
            transp: self.transp.as_ref(),
        };
        let jobs: Vec<Job> = picked
            .iter()
            .map(|p| Job { draw: &draws[p.draw], inst: p.inst, effect: p.effect, pair: self.pairs[p.pair].as_ref().expect("a drawn record's pair is built with it"), behind_caster: p.behind_caster, record_id: p.record_id })
            .collect();
        let chunks = jobs.len().div_ceil(CHUNK);
        while self.pcpu.slab.len() < chunks {
            self.pcpu.slab.push(SlabChunk::new());
        }
        let slab_mutexes: Vec<std::sync::Mutex<SlabChunk>> = self.pcpu.slab.drain(..chunks).map(std::sync::Mutex::new).collect();
        let next = AtomicUsize::new(0);
        let sum_ns = AtomicU64::new(0);
        let work = || {
            let tw = std::time::Instant::now();
            let mut camera = None;
            let mut local_export_ns = 0u64;
            loop {
                let c = next.fetch_add(1, Ordering::Relaxed);
                let from = c * CHUNK;
                if from >= jobs.len() {
                    break;
                }
                let end = (from + CHUNK).min(jobs.len());
                let mut ch = slab_mutexes[c].lock().unwrap_or_else(|p| p.into_inner());
                ch.meta.clear();
                let tc = trace_on.then(std::time::Instant::now);
                let mut prev_batch: Option<(u64, usize, usize)> = None;
                for (slot, i) in (from..end).enumerate() {
                    let SlabChunk { banks, streams, meta } = &mut *ch;
                    let r = prepare_into(&cx, &jobs[i], &mut camera, &mut banks[slot], &mut streams[slot]);
                    let r = match r {
                        Ok(PreparedMeta::Draw { bytes, mv, bend, batch, .. }) => {
                            let cur_inst = jobs[i].draw.instance;
                            let cur_rec = jobs[i].record_id;
                            let same_as_prev = if batch
                                && let Some((pi, pr, pslot)) = prev_batch
                                && pi == cur_inst
                                && pr == cur_rec
                            {
                                super::super::batch::same_draw(&banks[pslot][..], &banks[slot][..])
                            } else {
                                false
                            };
                            prev_batch = batch.then_some((cur_inst, cur_rec, slot));
                            Ok(PreparedMeta::Draw { bytes, mv, bend, batch, same_as_prev })
                        }
                        other => {
                            prev_batch = None;
                            other
                        }
                    };
                    meta.push(r);
                }
                if let Some(tc) = tc {
                    local_export_ns += tc.elapsed().as_nanos() as u64;
                }
            }
            if trace_on {
                cx.export_ns.fetch_add(local_export_ns, Ordering::Relaxed);
                sum_ns.fetch_add(tw.elapsed().as_nanos() as u64, Ordering::Relaxed);
            }
        };
        let threads = if jobs.len() >= PARALLEL_FROM && crate::workers::steal_on() && !diagnostics() {
            let n = (crate::workers::capacity() + 1).min(chunks).max(1);
            let r = crate::workers::steal(n, &work);
            if r.panicked {
                self.pcpu.slab.extend(slab_mutexes.into_iter().map(|m| m.into_inner().unwrap_or_else(|p| p.into_inner())));
                return Err(bad("particle prepare worker panicked (pcpu)"));
            }
            n - r.revoked
        } else {
            work();
            1
        };
        let mut slab_ready: Vec<SlabChunk> = slab_mutexes.into_iter().map(|m| m.into_inner().unwrap_or_else(|p| p.into_inner())).collect();
        times.prep_wall = t.elapsed().as_secs_f64() * 1e3;
        times.prep_sum = sum_ns.load(Ordering::Relaxed) as f64 / 1e6;
        times.threads = threads as f64;
        st.export_ms += cx.export_ns.load(Ordering::Relaxed) as f64 / 1e6;
        drop(jobs);
        // 3. in-order commit directly from `slab_ready` (dense IDs, zero String/GroupKey clones, parallel ring scatter).
        let t = std::time::Instant::now();
        let mut refused_now = BTreeSet::new();
        let mut pending_slab: Vec<PendingSlab> = Vec::new();
        let mut open_slab = std::mem::take(&mut self.pcpu.open_slab);
        open_slab.clear();
        let mut slot_src = std::mem::take(&mut self.pcpu.slot_src);
        slot_src.clear();
        let mut last_open: Option<(u64, usize, u8, usize)> = None;
        let mut last_joined: Option<(u64, usize, usize, usize, usize)> = None;
        for (idx, p) in picked.into_iter().enumerate() {
            let ci = idx / CHUNK;
            let slot = idx % CHUNK;
            let d = &draws[p.draw];
            let prepared = std::mem::replace(&mut slab_ready[ci].meta[slot], Ok(PreparedMeta::Zero));
            let group_id = if let Some(gid) = self.groups.for_record(p.record_id) {
                gid
            } else {
                let _h = d2r_assets::hitch::span("particles draw bind group");
                match self.group_id(device, p.record_id) {
                    Ok(g) => g,
                    Err(e) => {
                        let record = self.records.key_by_id(p.record_id).clone();
                        st.refused_draws += 1;
                        if refused_now.insert(record.clone()) && !self.refused_prev.contains(&record) {
                            println!("906 particles {} record {} REFUSED from frame draw (B10b per-draw refusal; episode {}): {e}", record.0, record.1, self.refused_episodes + 1);
                            self.refused_episodes += 1;
                        }
                        last_joined = None;
                        continue;
                    }
                }
            };
            let pair = self.pairs[p.pair].as_ref().expect("a drawn record's pair is built with it");
            let (lit, pass) = (pair.lit, pair.pass);
            let (bytes, mv, bend, batch, same_as_prev) = match prepared {
                Ok(PreparedMeta::Zero) => {
                    st.zero_area_draws += 1;
                    let effect_key = &self.records.key_by_id(p.record_id).0;
                    if !self.zero_area_reported.contains(effect_key) {
                        let k = effect_key.clone();
                        self.zero_area_reported.insert(k.clone());
                        println!("906 particles {k}: zero-area plane quads skipped (record {} first; source axes span no plane)", d.record);
                    }
                    last_joined = None;
                    continue;
                }
                Ok(PreparedMeta::Draw { bytes, mv, bend, batch, same_as_prev }) => (bytes, mv, bend, batch, same_as_prev),
                Err((e, counted_lit)) => {
                    st.lit_draws += counted_lit as usize;
                    st.refused_draws += 1;
                    let record = self.records.key_by_id(p.record_id).clone();
                    if refused_now.insert(record.clone()) && !self.refused_prev.contains(&record) {
                        println!("906 particles {} record {} REFUSED from frame draw (B10b per-draw refusal; episode {}): {e}", record.0, record.1, self.refused_episodes + 1);
                        self.refused_episodes += 1;
                    }
                    last_joined = None;
                    continue;
                }
            };
            st.lit_draws += lit as usize;
            st.bend_draws += bend as usize;
            if batch {
                let pass_lvl = pass as u8
                    | self.transp.as_ref().map_or(0, |t| {
                        let r = self.records.key_by_id(p.record_id);
                        t.level(&r.0, r.1, false, pass)
                    }) << 4;
                let existing = match last_open {
                    Some((li, lg, lpl, bi)) if li == d.instance && lg == group_id && lpl == pass_lvl => Some(bi),
                    _ => open_slab.get(&(d.instance, group_id, pass_lvl)).copied(),
                };
                let joined = if let Some(bi) = existing {
                    let b = &mut pending_slab[bi];
                    let same_quad = b.record_id == p.record_id || {
                        let (a, c) = (self.records.get_by_id(p.record_id), self.records.get_by_id(b.record_id));
                        Arc::ptr_eq(&a.vertex, &c.vertex) && Arc::ptr_eq(&a.index, &c.index)
                    };
                    let same_bank = if same_as_prev
                        && slot > 0
                        && last_joined == Some((d.instance, p.record_id, bi, ci, slot - 1))
                    {
                        true
                    } else {
                        let (fci, fslot) = b.members[0];
                        super::super::batch::same_draw(&slab_ready[fci].banks[fslot][..], &slab_ready[ci].banks[slot][..])
                    };
                    if same_quad && same_bank {
                        b.members.push((ci, slot));
                        last_open = Some((d.instance, group_id, pass_lvl, bi));
                        last_joined = Some((d.instance, p.record_id, bi, ci, slot));
                        true
                    } else {
                        last_joined = None;
                        false
                    }
                } else {
                    let bi = pending_slab.len();
                    open_slab.insert((d.instance, group_id, pass_lvl), bi);
                    pending_slab.push(PendingSlab { item: self.frame_items.len(), record_id: p.record_id, mv, members: vec![(ci, slot)] });
                    self.frame_items.push(Item { instance: d.instance, pass, behind_caster: false, record_id: p.record_id, group_id, ring: usize::MAX, vb: None, batch: None });
                    last_open = Some((d.instance, group_id, pass_lvl, bi));
                    last_joined = Some((d.instance, p.record_id, bi, ci, slot));
                    true
                };
                if joined {
                    continue;
                }
            } else {
                last_joined = None;
            }
            let (ring, vb) = self.cpu.reserve_slot(bytes.as_deref());
            slot_src.push((ci, slot));
            st.atlas_vb_writes += vb.is_some() as usize;
            st.bank_bytes_written += BANK + STREAM;
            self.frame_items.push(Item { instance: d.instance, pass, behind_caster: p.behind_caster, record_id: p.record_id, group_id, ring, vb, batch: None });
        }
        let tw = trace_on.then(std::time::Instant::now);
        self.cpu.ensure_draw_len();
        scatter_slab_into_ring(&slot_src, &slab_ready, &mut self.cpu.bank, &mut self.cpu.stream);
        if let Some(tw) = tw {
            st.write_ms += tw.elapsed().as_secs_f64() * 1e3;
        }
        self.pcpu.open_slab = open_slab;
        self.pcpu.slot_src = slot_src;
        self.refused_prev = refused_now;
        times.commit = t.elapsed().as_secs_f64() * 1e3;
        let t0 = std::time::Instant::now();
        self.finish_slab(streamer, &slab_ready, pending_slab, &mut st);
        for ch in &mut slab_ready {
            ch.meta.clear();
        }
        self.pcpu.slab.extend(slab_ready);
        times.finish = t0.elapsed().as_secs_f64() * 1e3;
        let t = std::time::Instant::now();
        self.flush_ring(device, queue, &mut st);
        times.flush_ring = t.elapsed().as_secs_f64() * 1e3;
        let t = std::time::Instant::now();
        self.flush(device, queue)?;
        times.flush_batch = t.elapsed().as_secs_f64() * 1e3;
        st.write_ms += t0.elapsed().as_secs_f64() * 1e3;
        times.tail = t0.elapsed().as_secs_f64() * 1e3;
        st.refused_episodes = self.refused_episodes;
        st.slots_live = self.frame_items.len();
        st.slots_created = self.groups_created;
        st.ring_cap = self.ring.as_ref().map_or(0, |r| r.cap);
        st.groups = self.groups.len();
        st.released_pending = self.released.len();
        st.weighted_draws = self.frame_items.iter().filter(|x| x.pass == ParticlePass::Weighted).count();
        st.additive_draws = self.frame_items.iter().filter(|x| x.pass == ParticlePass::Additive).count();
        st.opaque_draws = self.frame_items.iter().filter(|x| x.pass == ParticlePass::Opaque).count();
        times.total = t_all.elapsed().as_secs_f64() * 1e3;
        log(true, times);
        Ok(st)
    }

    /// Parallel `batch` build reading directly from `slab_ready` (zero Box moves).
    fn finish_slab(&mut self, streamer: &ParticleStreamer, slab_ready: &[SlabChunk], batches: Vec<PendingSlab>, st: &mut ParticleGpuStats) {
        self.open.clear();
        self.bstream.clear();
        self.bib.clear();
        self.placed.clear();
        type Built = crate::Result<(Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>)>;
        let build = |b: &PendingSlab| -> Built {
            let rkey = self.records.key_by_id(b.record_id);
            let members: Vec<(&[u8], &[u8])> = b.members.iter().map(|&(ci, slot)| (&slab_ready[ci].banks[slot][..], &slab_ready[ci].streams[slot][..])).collect();
            let geometry = streamer.catalogue.effects.get(&rkey.0).and_then(|e| e.geometry.get(rkey.1)).ok_or_else(|| bad("shared quad of the batch"));
            geometry.and_then(|(vb, ib)| super::super::batch::build(&members, vb, ib, &b.mv))
        };
        let multi: Vec<usize> = (0..batches.len()).filter(|&i| batches[i].members.len() > 1).collect();
        let built: Vec<OnceLock<Built>> = (0..multi.len()).map(|_| OnceLock::new()).collect();
        let next = AtomicUsize::new(0);
        let work = || loop {
            let k = next.fetch_add(1, Ordering::Relaxed);
            let Some(&i) = multi.get(k) else { break };
            let _ = built[k].set(build(&batches[i]));
        };
        let members: usize = multi.iter().map(|&i| batches[i].members.len()).sum();
        if multi.len() >= 2 && members >= PARALLEL_FROM && crate::workers::steal_on() {
            let _ = crate::workers::steal((crate::workers::capacity() + 1).min(multi.len()), &work);
        } else {
            work();
        }
        let mut built = built.into_iter();
        for b in batches {
            let built = match b.members.len() {
                1 => None,
                _ => match built.next().and_then(OnceLock::into_inner).unwrap_or_else(|| Err(bad("batch build worker panicked"))) {
                    Ok(x) => Some(x),
                    Err(e) => {
                        let rkey = self.records.key_by_id(b.record_id);
                        st.refused_draws += b.members.len();
                        println!("906 particles batch {} record {}: batch of {} REFUSED from frame draw ({e})", rkey.0, rkey.1, b.members.len());
                        continue;
                    }
                },
            };
            let it = &mut self.frame_items[b.item];
            match built {
                None => {
                    let (ci, slot) = b.members[0];
                    let (ring, _) = self.cpu.push(&slab_ready[ci].banks[slot][..], &slab_ready[ci].streams[slot][..], None);
                    it.ring = ring;
                    st.bank_bytes_written += BANK + STREAM;
                }
                Some((bank, soa, vertices, indices)) => {
                    let (ring, vb) = self.cpu.push(&bank, &[0u8; STREAM], Some(&vertices));
                    let stream = (self.bstream.len() as u64, soa.len() as u64);
                    self.bstream.extend_from_slice(&soa);
                    let ib = (self.bib.len() as u64, (indices.len() / 4) as u32);
                    self.bib.extend_from_slice(&indices);
                    (it.ring, it.vb, it.batch) = (ring, vb, Some(self.placed.len()));
                    self.placed.push(Placed { stream, ib, group: None });
                    st.batches += 1;
                    st.batched_draws += b.members.len();
                    st.bank_bytes_written += BANK + soa.len();
                }
            }
        }
        st.batch_items = self.frame_items.len();
    }

    /// The shared group key of a record, as `group` computes it.
    pub(super) fn group_key_of(rg: &RecordGpu) -> GroupKey {
        static REUSE: OnceLock<bool> = OnceLock::new();
        if *REUSE.get_or_init(|| std::env::var("D2R_GROUP_KEY").as_deref() != Ok("0")) {
            rg.group_key.get_or_init(|| group_key(rg)).clone()
        } else {
            group_key(rg)
        }
    }

    /// The former `draw_particle` shared-state part of one prepared draw, in draw order.
    #[allow(clippy::too_many_arguments)]
    fn commit(&mut self, device: &wgpu::Device, d: &ParticleDraw, record_id: usize, pair_index: usize, behind_caster: bool, prepared: std::result::Result<Prepared, Failed>, st: &mut ParticleGpuStats) -> Result<()> {
        let group_id = if let Some(gid) = self.groups.for_record(record_id) {
            gid
        } else {
            let _h = d2r_assets::hitch::span("particles draw bind group");
            self.group_id(device, record_id)?
        };
        let pair = self.pairs[pair_index].as_ref().expect("a drawn record's pair is built with it");
        let (lit, pass) = (pair.lit, pair.pass);
        let (mut bank, mut stream, bytes, mv, bend, batch) = match prepared {
            Ok(Prepared::Zero) => {
                st.zero_area_draws += 1;
                let effect_key = &self.records.key_by_id(record_id).0;
                if !self.zero_area_reported.contains(effect_key) {
                    let k = effect_key.clone();
                    self.zero_area_reported.insert(k.clone());
                    println!("906 particles {k}: zero-area plane quads skipped (record {} first; source axes span no plane)", d.record);
                }
                return Ok(());
            }
            Ok(Prepared::Draw { bank, stream, bytes, mv, bend, batch }) => (bank, stream, bytes, mv, bend, batch),
            Err((e, counted_lit)) => {
                st.lit_draws += counted_lit as usize;
                return Err(e);
            }
        };
        st.lit_draws += lit as usize;
        st.bend_draws += bend as usize;
        if batch {
            match self.join(d.instance, record_id, group_id, pass, mv, bank, stream) {
                None => return Ok(()),
                Some((b, s)) => (bank, stream) = (b, s),
            }
        }
        let t0 = std::time::Instant::now();
        let (ring, vb) = self.cpu.push(&bank[..], &stream[..], bytes.as_deref());
        st.atlas_vb_writes += vb.is_some() as usize;
        st.write_ms += t0.elapsed().as_secs_f64() * 1e3;
        st.bank_bytes_written += BANK + STREAM;
        self.frame_items.push(Item { instance: d.instance, pass, behind_caster, record_id, group_id, ring, vb, batch: None });
        Ok(())
    }

    /// `flush_batches` with group 0 of each batch taken from [`Cache`] (built as before on a miss).
    fn flush(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> Result<()> {
        if self.placed.is_empty() {
            return Ok(());
        }
        let mut regrown = false;
        for (cpu, gpu, usage, label, stream) in [(&self.bstream, &mut self.gstream, wgpu::BufferUsages::STORAGE, "887 batch SoA stream ring", true), (&self.bib, &mut self.gib, wgpu::BufferUsages::INDEX, "887 batch index ring", false)] {
            let n = cpu.len() as u64;
            if gpu.as_ref().is_none_or(|g| g.1 < n) {
                let cap = n.next_power_of_two().max(1 << 16);
                if let Some((old, _)) = gpu.take() {
                    self.released.push(old);
                }
                *gpu = Some((device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: cap, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }), cap));
                regrown |= stream;
            }
            crate::frame_upload::write(queue, &gpu.as_ref().unwrap().0, 0, cpu);
        }
        if regrown || self.pcpu.groups.len() > CACHE_MAX {
            self.pcpu.invalidate();
        }
        let buffer = &self.gstream.as_ref().expect("written above").0;
        let mut groups = Vec::with_capacity(self.placed.len());
        for it in self.frame_items.iter().filter(|it| it.batch.is_some()) {
            let i = it.batch.unwrap();
            let bytes = self.placed[i].stream.1;
            let key = (it.group_id, bytes);
            let g0 = match self.pcpu.groups.get(&key) {
                Some(g) => g.clone(),
                None => {
                    let [g0, _] = self.make_groups(device, it.record_id, Some((buffer, bytes)))?;
                    self.pcpu.groups.insert(key, g0.clone());
                    g0
                }
            };
            groups.push((i, g0));
        }
        for (i, g0) in groups {
            self.placed[i].group = Some(g0);
        }
        Ok(())
    }

    /// `finish` with the multi-member batches built on the pool first (pure `build`); the ring places,
    /// streams, indices, counters and console lines then follow in the former order.
    fn finish_parallel(&mut self, streamer: &ParticleStreamer, st: &mut ParticleGpuStats) {
        self.open.clear();
        self.bstream.clear();
        self.bib.clear();
        self.placed.clear();
        let batches = std::mem::take(&mut self.batches);
        type Built = crate::Result<(Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>)>;
        let build = |b: &Pending| -> Built {
            let rkey = self.records.key_by_id(b.record_id);
            let members: Vec<(&[u8], &[u8])> = b.members.iter().map(|(x, y)| (&x[..], &y[..])).collect();
            let geometry = streamer.catalogue.effects.get(&rkey.0).and_then(|e| e.geometry.get(rkey.1)).ok_or_else(|| bad("shared quad of the batch"));
            geometry.and_then(|(vb, ib)| super::super::batch::build(&members, vb, ib, &b.mv))
        };
        let multi: Vec<usize> = (0..batches.len()).filter(|&i| batches[i].members.len() > 1).collect();
        let built: Vec<OnceLock<Built>> = (0..multi.len()).map(|_| OnceLock::new()).collect();
        let next = AtomicUsize::new(0);
        let work = || loop {
            let k = next.fetch_add(1, Ordering::Relaxed);
            let Some(&i) = multi.get(k) else { break };
            let _ = built[k].set(build(&batches[i]));
        };
        let members: usize = multi.iter().map(|&i| batches[i].members.len()).sum();
        if multi.len() >= 2 && members >= PARALLEL_FROM && crate::workers::steal_on() {
            let _ = crate::workers::steal((crate::workers::capacity() + 1).min(multi.len()), &work);
        } else {
            work();
        }
        let mut built = built.into_iter();
        for b in batches {
            let built = match b.members.len() {
                1 => None,
                _ => match built.next().and_then(OnceLock::into_inner).unwrap_or_else(|| Err(bad("batch build worker panicked"))) {
                    Ok(x) => Some(x),
                    Err(e) => {
                        let rkey = self.records.key_by_id(b.record_id);
                        st.refused_draws += b.members.len(); // the placeholder item keeps ring usize::MAX: not encoded
                        println!("906 particles batch {} record {}: batch of {} REFUSED from frame draw ({e})", rkey.0, rkey.1, b.members.len());
                        continue;
                    }
                },
            };
            let it = &mut self.frame_items[b.item];
            match built {
                None => {
                    let (bank, stream) = &b.members[0];
                    let (ring, _) = self.cpu.push(&bank[..], &stream[..], None);
                    it.ring = ring;
                    st.bank_bytes_written += BANK + STREAM;
                }
                Some((bank, soa, vertices, indices)) => {
                    let (ring, vb) = self.cpu.push(&bank, &[0u8; STREAM], Some(&vertices));
                    let stream = (self.bstream.len() as u64, soa.len() as u64);
                    self.bstream.extend_from_slice(&soa);
                    let ib = (self.bib.len() as u64, (indices.len() / 4) as u32);
                    self.bib.extend_from_slice(&indices);
                    (it.ring, it.vb, it.batch) = (ring, vb, Some(self.placed.len()));
                    self.placed.push(Placed { stream, ib, group: None });
                    st.batches += 1;
                    st.batched_draws += b.members.len();
                    st.bank_bytes_written += BANK + soa.len();
                }
            }
        }
        st.batch_items = self.frame_items.len();
    }

    /// `D2R_PARTICLE_CPU_CHECK`: the former loop, then the split path on the same frame; compares the ring,
    /// vertex ring, batch bytes and the draw items. The split result is the one drawn.
    #[allow(clippy::too_many_arguments)]
    fn check(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, streamer: &ParticleStreamer, draws: &[ParticleDraw], view: &M4, projection: &M4, n: u64) -> Result<ParticleGpuStats> {
        static CHECKED: AtomicU64 = AtomicU64::new(0);
        static DIFFER: AtomicU64 = AtomicU64::new(0);
        let (prev, episodes) = (self.refused_prev.clone(), self.refused_episodes);
        let former = self.update_former(device, queue, streamer, draws, view, projection);
        let snap = |s: &Self| {
            let items: Vec<_> = s.frame_items.iter().map(|x| {
                (x.pass, x.behind_caster, s.records.key_by_id(x.record_id).clone(), s.groups.key_by_id(x.group_id).clone(), x.ring, x.vb, x.batch)
            }).collect();
            let placed: Vec<_> = s.placed.iter().map(|p| (p.stream, p.ib)).collect();
            (s.cpu.bank_bytes().to_vec(), s.cpu.stream_bytes().to_vec(), s.cpu.vb.clone(), s.bstream.clone(), s.bib.clone(), items, placed)
        };
        let a = former.as_ref().ok().map(|_| snap(self));
        (self.refused_prev, self.refused_episodes) = (prev, episodes);
        let split = self.update_split(device, queue, streamer, draws, view, projection);
        let b = split.as_ref().ok().map(|_| snap(self));
        let same = match (&former, &split, &a, &b) {
            (Ok(x), Ok(y), Some(a), Some(b)) => {
                a == b && (x.withheld_draws, x.zero_area_draws, x.refused_draws, x.lit_draws, x.bend_draws, x.atlas_vb_writes, x.bank_bytes_written, x.batches, x.batched_draws) == (y.withheld_draws, y.zero_area_draws, y.refused_draws, y.lit_draws, y.bend_draws, y.atlas_vb_writes, y.bank_bytes_written, y.batches, y.batched_draws)
            }
            (Err(x), Err(y), _, _) => x.to_string() == y.to_string(),
            _ => false,
        };
        let checked = CHECKED.fetch_add(1, Ordering::Relaxed) + 1;
        let differ = DIFFER.fetch_add((!same) as u64, Ordering::Relaxed) + (!same) as u64;
        if !same || n % 20 == 0 {
            let draws_n = b.as_ref().map_or(0, |b| b.5.len());
            println!("906 PCPU check: {checked} frames compared, {differ} differ (this frame {}; {draws_n} draw items, ring {} B)", if same { "identical" } else { "DIFFERS" }, b.as_ref().map_or(0, |b| b.0.len()));
        }
        split
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_cpu_scatter_matches_serial_push_exact() {
        let count = 96usize; // exercises PARALLEL_FROM (>= 48) across multiple COPY_CHUNK slices
        let chunks = count.div_ceil(CHUNK);
        let mut slab: Vec<SlabChunk> = (0..chunks).map(|_| SlabChunk::new()).collect();
        let mut slot_src = Vec::with_capacity(count);
        let mut serial = RingCpu::default();
        let mut scattered = RingCpu::default();

        // Populate two frames (second frame smaller to verify retained-length slicing).
        for n in [count, 19usize] {
            serial.begin();
            scattered.begin();
            slot_src.clear();
            for i in 0..n {
                let ci = i / CHUNK;
                let slot = i % CHUNK;
                let b_val = ((i * 13 + n) % 251) as u8;
                let s_val = ((i * 29 + n) % 241) as u8;
                slab[ci].banks[slot].fill(b_val);
                slab[ci].banks[slot][0..4].copy_from_slice(&(i as u32).to_le_bytes());
                slab[ci].streams[slot].fill(s_val);
                slab[ci].streams[slot][0..4].copy_from_slice(&((i as u32) ^ 0x5A5A).to_le_bytes());
                let vb = (i % 7 == 0).then(|| vec![b_val; 76]);
                let (r1, v1) = serial.push(&slab[ci].banks[slot], &slab[ci].streams[slot], vb.as_deref());
                let (r2, v2) = scattered.reserve_slot(vb.as_deref());
                assert_eq!((r1, v1), (r2, v2));
                slot_src.push((ci, slot));
            }
            scattered.ensure_draw_len();
            scatter_slab_into_ring(&slot_src, &slab, &mut scattered.bank, &mut scattered.stream);
            assert_eq!(serial.bank_bytes(), scattered.bank_bytes());
            assert_eq!(serial.stream_bytes(), scattered.stream_bytes());
            assert_eq!(serial.vb, scattered.vb);
            assert_eq!(serial.bank_bytes().len(), n * BANK);
            assert_eq!(serial.stream_bytes().len(), n * STREAM);
        }
    }

    #[test]
    fn same_draw_transitivity_matches_first_member_comparison() {
        let mut b0 = [0u8; BANK];
        for (i, byte) in b0.iter_mut().enumerate() {
            *byte = ((i * 17) % 251) as u8;
        }
        let mut b1 = b0;
        b1[80..144].fill(0xAA); // model page differs
        let mut b2 = b0;
        b2[80..144].fill(0x55); // model page differs differently
        assert!(crate::map_particles::batch::same_draw(&b0, &b1));
        assert!(crate::map_particles::batch::same_draw(&b1, &b2));
        assert!(crate::map_particles::batch::same_draw(&b0, &b2));

        let mut b3 = b2;
        b3[1280] ^= 1; // material differs outside model page
        assert!(!crate::map_particles::batch::same_draw(&b2, &b3));
        assert!(!crate::map_particles::batch::same_draw(&b0, &b3));
    }
}
