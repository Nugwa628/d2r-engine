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
use super::super::batch::Kind;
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
}

/// batch group 0 by (shared group id, batch stream bytes): what `make_groups` binds for a batch is the
/// record's pair, textures and samplers (= the shared group id), the frame ring, the soft-depth view and sampler,
/// the zero row and the stream ring range of that size. Emptied where the shared groups are (ring growth, lit images,
/// resize) and when the stream ring grows; the former path built every batch group every frame.
#[derive(Default)]
pub(super) struct Cache {
    groups: std::collections::HashMap<(usize, u64), wgpu::BindGroup>,
    slab: Vec<SlabChunk>,
    open_slab: std::collections::HashMap<(u64, usize, u8, u64, Kind), usize>,
    slot_src: Vec<(usize, usize)>,
    pub(super) scratch: super::super::batch::BatchScratchPool,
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

enum PreparedMeta {
    Zero,
    Draw {
        custom_vb: Option<Vec<u8>>,
        atlas_tile: Option<[u8; 32]>,
        bend_corners: Option<[d2r_particles::normal_bend::Corner; 4]>,
        mv: M4,
        bend: bool,
        batch: Option<Kind>,
        bank_hash: u64,
        same_as_prev: bool,
    },
}

struct PendingSlabMember {
    ci: usize,
    slot: usize,
    record_id: usize,
    atlas_tile: Option<[u8; 32]>,
    bend_corners: Option<[d2r_particles::normal_bend::Corner; 4]>,
    /// A ribbon member's own vertices.
    own: Option<Vec<u8>>,
}

struct PendingSlab {
    item: usize,
    record_id: usize,
    mv: M4,
    kind: Kind,
    lit: bool,
    cross_instance: bool,
    members: Vec<PendingSlabMember>,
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

enum Prepared {
    Zero,
    Draw {
        bank: Box<[u8; BANK]>,
        stream: Box<[u8; STREAM]>,
        custom_vb: Option<Vec<u8>>,
        atlas_tile: Option<[u8; 32]>,
        bend_corners: Option<[d2r_particles::normal_bend::Corner; 4]>,
        mv: M4,
        bend: bool,
        batch: Option<Kind>,
        bank_hash: u64,
    },
}

type Failed = (crate::Error, bool);

struct Cx<'a> {
    view: &'a M4,
    projection: &'a M4,
    extent: [u32; 2],
    exposure: f32,
    rows: Option<&'a [u8; 208]>,
    batch_on: bool,
    cross_instance: bool,
    reuse_camera: bool,
    export_ns: AtomicU64,
    transp: Option<&'a super::transp::Transp>,
}

/// Cache consecutive `(instance, record)` lookups in `pcpu`'s pre-pass and batch
/// per-worker `export_ns` atomic updates (`D2R_PCPU_FAST_PRE=0`: former per-draw lookups/atomics).
fn fast_pre_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_PCPU_FAST_PRE").map_or(true, |v| v.trim() != "0"))
}

/// Bucket hash and previous-draw match of the batchable draw in `slot`: a bank of the same kind that matches the
/// previous batchable draw's `(scope, hash, slot, kind)` under [`super::super::batch::same_bank`] takes that hash; only a
/// different bank is hashed.
fn chain_hash(batch: Option<Kind>, prev: Option<(u64, u64, usize, Kind)>, scope: u64, banks: &[[u8; BANK]], slot: usize) -> (u64, bool) {
    match (batch, prev) {
        (None, _) => (0, false),
        (Some(kind), Some((ps, ph, pslot, pk))) if ps == scope && pk == kind && super::super::batch::same_bank(kind, &banks[pslot][..], &banks[slot][..]) => (ph, true),
        _ => (super::super::batch::bank_hash(&banks[slot][..]), false),
    }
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
    let mut custom_vb: Option<Vec<u8>> = d.data.as_ref().and_then(super::super::enchant::node_vb);
    if custom_vb.is_none() {
        custom_vb = d.data.as_ref().and_then(|fr| super::super::castapi::diabclip::objfx_vb_part(fr, &effect.geometry[d.record].0, Some(rec.part as usize)));
    }
    let mut atlas_tile: Option<[u8; 32]> = None;
    let mut bend_corners: Option<[d2r_particles::normal_bend::Corner; 4]> = None;
    let mut bend = false;
    if baked.is_some() || lit {
        let shared = &effect.geometry[d.record].0;
        let lit_err = |e| (e, lit);
        if let Some(baked) = baked {
            let tile: [u8; 32] = fr.side.get("atlas.d12").and_then(|b| b.get(..32)).ok_or_else(|| lit_err(bad("atlas frame")))?.try_into().unwrap();
            if tile != baked {
                need(shared.len() == 4 * super::super::batch::VFX76, "four-corner atlas geometry").map_err(lit_err)?;
                custom_vb = None;
                atlas_tile = Some(tile);
            }
        }
        if lit {
            let corners = if let Some(corners) = record_normal_bend(rec, fr, &inst.world, cx.view).map_err(lit_err)? {
                Some(corners)
            } else if let Some(corners) = super::super::plane_lit::corners(rec, fr).map_err(lit_err)? {
                super::super::plane_lit::diag(&inst.key, d.record, "bend", || format!("plane5 corners {:?}", corners[0]));
                Some(corners)
            } else {
                super::super::fastlit_billboard::oriented_corners(rec, fr, camera, &stream[..]).map_err(lit_err)?
            };
            if let Some(corners) = corners {
                if let Some(vb) = custom_vb.as_mut() {
                    apply_normal_bend(vb, &corners).map_err(lit_err)?;
                } else {
                    super::super::batch::validate_bend_quad(shared).map_err(lit_err)?;
                    bend_corners = Some(corners);
                }
                bend = true;
            }
            super::super::plane_lit::diag(&inst.key, d.record, "lit", || format!("pass {pass:?} pos {:?} scale {:?} plane5 {:?}", floats::<4>(&fr.sample[..], 0).ok(), floats::<4>(&fr.sample[..], 16).ok(), fr.side.get("source-plane5.d12").and_then(|p| floats::<7>(p, 0).ok())));
        }
    }
    if lit {
        super::super::plane_lit::gain(&inst.key, rec, &mut stream[..]);
        super::super::plane_lit::diag(&inst.key, d.record, "dump", || {
            let hex = |b: &[u8]| b.chunks_exact(4).map(|w| format!("{:08x}", u32::from_le_bytes(w.try_into().unwrap()))).collect::<Vec<_>>().join(" ");
            let shared = &effect.geometry[d.record].0;
            let mat_vb = (custom_vb.is_none() && (atlas_tile.is_some() || bend_corners.is_some()))
                .then(|| super::super::batch::materialize_quad(shared, atlas_tile.as_ref(), bend_corners.as_ref()).ok())
                .flatten();
            let vb_hex = custom_vb
                .as_deref()
                .or(mat_vb.as_ref().map(|a| &a[..]))
                .map_or("shared".into(), |b| hex(&b[..b.len().min(76 * 4)]));
            format!("cb3[0..17] {} | vscb4[0..18] {} | vscb10[0] {} | pscb4[0..8] {} | pscb3 {} | stream {} | vb {}", hex(&bank[..272]), hex(&bank[512..512 + 288]), hex(&bank[1024..1040]), hex(&bank[1280..1280 + 128]), hex(&bank[2560..2560 + 208]), hex(&stream[..304]), vb_hex)
        });
    }
    let (svb, sib) = &effect.geometry[d.record];
    let batch = super::super::batch::classify(
        pass,
        job.pair.billboard,
        lit,
        cx.batch_on,
        &bank[..],
        &stream[..],
        custom_vb.as_deref(),
        svb,
        sib,
    );
    // The chunk loop fills `bank_hash` and `same_as_prev` once the previous draw's bank is at hand.
    Ok(PreparedMeta::Draw { custom_vb, atlas_tile, bend_corners, mv: camera.model_view, bend, batch, bank_hash: 0, same_as_prev: false })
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
    let mut custom_vb: Option<Vec<u8>> = d.data.as_ref().and_then(super::super::enchant::node_vb);
    if custom_vb.is_none() {
        custom_vb = d.data.as_ref().and_then(|fr| super::super::castapi::diabclip::objfx_vb_part(fr, &effect.geometry[d.record].0, Some(rec.part as usize)));
    }
    let mut atlas_tile: Option<[u8; 32]> = None;
    let mut bend_corners: Option<[d2r_particles::normal_bend::Corner; 4]> = None;
    let mut bend = false;
    if baked.is_some() || lit {
        let shared = &effect.geometry[d.record].0;
        let lit_err = |e| (e, lit);
        if let Some(baked) = baked {
            let tile: [u8; 32] = fr.side.get("atlas.d12").and_then(|b| b.get(..32)).ok_or_else(|| lit_err(bad("atlas frame")))?.try_into().unwrap();
            if tile != baked {
                need(shared.len() == 4 * super::super::batch::VFX76, "four-corner atlas geometry").map_err(lit_err)?;
                custom_vb = None;
                atlas_tile = Some(tile);
            }
        }
        if lit {
            let corners = if let Some(corners) = record_normal_bend(rec, fr, &inst.world, cx.view).map_err(lit_err)? {
                Some(corners)
            } else if let Some(corners) = super::super::plane_lit::corners(rec, fr).map_err(lit_err)? {
                super::super::plane_lit::diag(&inst.key, d.record, "bend", || format!("plane5 corners {:?}", corners[0]));
                Some(corners)
            } else {
                super::super::fastlit_billboard::oriented_corners(rec, fr, camera, &stream[..]).map_err(lit_err)?
            };
            if let Some(corners) = corners {
                if let Some(vb) = custom_vb.as_mut() {
                    apply_normal_bend(vb, &corners).map_err(lit_err)?;
                } else {
                    super::super::batch::validate_bend_quad(shared).map_err(lit_err)?;
                    bend_corners = Some(corners);
                }
                bend = true;
            }
            super::super::plane_lit::diag(&inst.key, d.record, "lit", || format!("pass {pass:?} pos {:?} scale {:?} plane5 {:?}", floats::<4>(&fr.sample[..], 0).ok(), floats::<4>(&fr.sample[..], 16).ok(), fr.side.get("source-plane5.d12").and_then(|p| floats::<7>(p, 0).ok())));
        }
    }
    if lit {
        super::super::plane_lit::gain(&inst.key, rec, &mut stream[..]);
        super::super::plane_lit::diag(&inst.key, d.record, "dump", || {
            let hex = |b: &[u8]| b.chunks_exact(4).map(|w| format!("{:08x}", u32::from_le_bytes(w.try_into().unwrap()))).collect::<Vec<_>>().join(" ");
            let shared = &effect.geometry[d.record].0;
            let mat_vb = (custom_vb.is_none() && (atlas_tile.is_some() || bend_corners.is_some()))
                .then(|| super::super::batch::materialize_quad(shared, atlas_tile.as_ref(), bend_corners.as_ref()).ok())
                .flatten();
            let vb_hex = custom_vb
                .as_deref()
                .or(mat_vb.as_ref().map(|a| &a[..]))
                .map_or("shared".into(), |b| hex(&b[..b.len().min(76 * 4)]));
            format!("cb3[0..17] {} | vscb4[0..18] {} | vscb10[0] {} | pscb4[0..8] {} | pscb3 {} | stream {} | vb {}", hex(&bank[..272]), hex(&bank[512..512 + 288]), hex(&bank[1024..1040]), hex(&bank[1280..1280 + 128]), hex(&bank[2560..2560 + 208]), hex(&stream[..304]), vb_hex)
        });
    }
    let (svb, sib) = &effect.geometry[d.record];
    let batch = super::super::batch::classify(
        pass,
        job.pair.billboard,
        lit,
        cx.batch_on,
        &bank[..],
        &stream[..],
        custom_vb.as_deref(),
        svb,
        sib,
    );
    let bank_hash = if batch.is_some() { super::super::batch::bank_hash(&bank[..]) } else { 0 };
    Ok(Prepared::Draw { bank, stream, custom_vb, atlas_tile, bend_corners, mv: camera.model_view, bend, batch, bank_hash })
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
    if !crate::frame_trace::csv_enabled() {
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
        let cross_instance = super::super::batch::cross_instance_on() && !crate::classfx::war_cry_trace::enabled();
        let cx = Cx {
            view,
            projection,
            extent: self.extent,
            exposure: crate::map_particles::exposure::frame_value(self.exposure, true),
            rows: self.lit.as_ref().and_then(|l| l.camera_rows.as_ref()),
            batch_on: super::super::batch::on(),
            cross_instance,
            reuse_camera,
            export_ns: AtomicU64::new(0),
            transp: self.transp.as_ref(),
        };
        let jobs: Vec<Job> = picked
            .iter()
            .map(|p| Job { draw: &draws[p.draw], inst: p.inst, effect: p.effect, pair: self.pairs[p.pair].as_ref().expect("a drawn record's pair is built with it"), behind_caster: p.behind_caster })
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
            if let Err(e) = self.commit(device, streamer, d, p.record_id, p.pair, p.behind_caster, cross_instance, prepared, &mut st) {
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
        let cross_instance = super::super::batch::cross_instance_on() && !crate::classfx::war_cry_trace::enabled();
        let cx = Cx {
            view,
            projection,
            extent: self.extent,
            exposure: crate::map_particles::exposure::frame_value(self.exposure, true),
            rows: self.lit.as_ref().and_then(|l| l.camera_rows.as_ref()),
            batch_on: super::super::batch::on(),
            cross_instance,
            reuse_camera,
            export_ns: AtomicU64::new(0),
            transp: self.transp.as_ref(),
        };
        let jobs: Vec<Job> = picked
            .iter()
            .map(|p| Job { draw: &draws[p.draw], inst: p.inst, effect: p.effect, pair: self.pairs[p.pair].as_ref().expect("a drawn record's pair is built with it"), behind_caster: p.behind_caster })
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
                let mut prev_batch: Option<(u64, u64, usize, Kind)> = None;
                for (slot, i) in (from..end).enumerate() {
                    let SlabChunk { banks, streams, meta } = &mut *ch;
                    let r = prepare_into(&cx, &jobs[i], &mut camera, &mut banks[slot], &mut streams[slot]);
                    let r = match r {
                        Ok(PreparedMeta::Draw { custom_vb, atlas_tile, bend_corners, mv, bend, batch, .. }) => {
                            let cur_scope = if cx.cross_instance && batch == Some(Kind::Quad) { 0 } else { jobs[i].draw.instance };
                            let (bank_hash, same_as_prev) = chain_hash(batch, prev_batch, cur_scope, banks, slot);
                            prev_batch = batch.map(|kind| (cur_scope, bank_hash, slot, kind));
                            Ok(PreparedMeta::Draw { custom_vb, atlas_tile, bend_corners, mv, bend, batch, bank_hash, same_as_prev })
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
        let t = std::time::Instant::now();
        let mut refused_now = BTreeSet::new();
        let mut pending_slab: Vec<PendingSlab> = Vec::new();
        let mut open_slab = std::mem::take(&mut self.pcpu.open_slab);
        open_slab.clear();
        let mut slot_src = std::mem::take(&mut self.pcpu.slot_src);
        slot_src.clear();
        let mut last_open: Option<(u64, usize, u8, u64, Kind, usize)> = None;
        let mut last_joined: Option<(u64, usize, usize, usize)> = None;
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
            let (mut custom_vb, atlas_tile, bend_corners, mv, bend, batch, bank_hash, same_as_prev) = match prepared {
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
                Ok(PreparedMeta::Draw { custom_vb, atlas_tile, bend_corners, mv, bend, batch, bank_hash, same_as_prev }) => {
                    (custom_vb, atlas_tile, bend_corners, mv, bend, batch, bank_hash, same_as_prev)
                }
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
            if let Some(kind) = batch {
                let level = self.transp.as_ref().map_or(0, |t| {
                    let r = self.records.key_by_id(p.record_id);
                    t.level(&r.0, r.1, p.behind_caster, pass)
                });
                let pass_lvl = super::super::batch::pass_key(pass, level, p.behind_caster);
                let cross = cross_instance && kind == Kind::Quad;
                let scope = if cross { 0 } else { d.instance };
                let existing = match last_open {
                    Some((ls, lg, lpl, lh, lk, bi)) if ls == scope && lg == group_id && lpl == pass_lvl && lh == bank_hash && lk == kind => Some(bi),
                    _ => open_slab.get(&(scope, group_id, pass_lvl, bank_hash, kind)).copied(),
                };
                let joined_bi = if let Some(bi) = existing {
                    let b = &mut pending_slab[bi];
                    let has_room = b.members.len() < crate::prepared::packaging::DRAW_LIMIT && same_geometry(&self.records, kind, p.record_id, b.record_id);
                    let same_bank = if has_room {
                        if same_as_prev
                            && slot > 0
                            && last_joined == Some((scope, bi, ci, slot - 1))
                        {
                            true
                        } else {
                            let first = &b.members[0];
                            super::super::batch::same_bank(kind, &slab_ready[first.ci].banks[first.slot][..], &slab_ready[ci].banks[slot][..])
                        }
                    } else {
                        false
                    };
                    if has_room && same_bank {
                        b.members.push(PendingSlabMember { ci, slot, record_id: p.record_id, atlas_tile, bend_corners, own: custom_vb.take() });
                        Some(bi)
                    } else {
                        None
                    }
                } else {
                    None
                };
                let bi = match joined_bi {
                    Some(bi) => bi,
                    None => {
                        let bi = pending_slab.len();
                        open_slab.insert((scope, group_id, pass_lvl, bank_hash, kind), bi);
                        pending_slab.push(PendingSlab {
                            item: self.frame_items.len(),
                            record_id: p.record_id,
                            mv,
                            kind,
                            lit,
                            cross_instance: cross,
                            members: vec![PendingSlabMember { ci, slot, record_id: p.record_id, atlas_tile, bend_corners, own: custom_vb.take() }],
                        });
                        self.frame_items.push(Item { instance: d.instance, pass, behind_caster: p.behind_caster, record_id: p.record_id, group_id, ring: usize::MAX, vb: None, batch: None });
                        bi
                    }
                };
                last_open = Some((scope, group_id, pass_lvl, bank_hash, kind, bi));
                last_joined = Some((scope, bi, ci, slot));
                continue;
            } else {
                last_joined = None;
            }
            let mat_vb = if custom_vb.is_none() && (atlas_tile.is_some() || bend_corners.is_some()) {
                match super::super::batch::materialize_quad(&p.effect.geometry[d.record].0, atlas_tile.as_ref(), bend_corners.as_ref()) {
                    Ok(v) => Some(v),
                    Err(e) => {
                        st.refused_draws += 1;
                        let record = self.records.key_by_id(p.record_id).clone();
                        if refused_now.insert(record.clone()) && !self.refused_prev.contains(&record) {
                            println!("906 particles {} record {} REFUSED from frame draw (B10b per-draw refusal; episode {}): {e}", record.0, record.1, self.refused_episodes + 1);
                            self.refused_episodes += 1;
                        }
                        continue;
                    }
                }
            } else {
                None
            };
            let vb_slice = custom_vb.as_deref().or(mat_vb.as_ref().map(|a| &a[..]));
            let (ring, vb) = self.cpu.reserve_slot(vb_slice);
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

    fn finish_slab(&mut self, streamer: &ParticleStreamer, slab_ready: &[SlabChunk], batches: Vec<PendingSlab>, st: &mut ParticleGpuStats) {
        self.open.clear();
        self.bstream.clear();
        self.bib.clear();
        self.placed.clear();
        let build = |b: &PendingSlab, out: &mut super::super::batch::BatchScratch| -> crate::Result<()> {
            match b.kind {
                Kind::Quad => {
                    let members: Result<Vec<super::super::batch::BatchMember<'_>>> = b
                        .members
                        .iter()
                        .map(|m| {
                            let mk = self.records.key_by_id(m.record_id);
                            let (svb, sib) = streamer.catalogue.effects.get(&mk.0).and_then(|e| e.geometry.get(mk.1)).ok_or_else(|| bad("shared quad of the batch"))?;
                            Ok(super::super::batch::BatchMember {
                                bank: &slab_ready[m.ci].banks[m.slot][..],
                                stream: &slab_ready[m.ci].streams[m.slot][..],
                                shared_vb: svb,
                                shared_ib: sib,
                                atlas_tile: m.atlas_tile,
                                bend_corners: m.bend_corners,
                            })
                        })
                        .collect();
                    let mv = (!b.cross_instance).then_some(&b.mv);
                    members.and_then(|m| super::super::batch::build_members(&m, mv, b.lit, out))
                }
                Kind::Ribbon => {
                    let members: Vec<(&[u8], &[u8])> = b.members.iter().map(|m| (&slab_ready[m.ci].banks[m.slot][..], &slab_ready[m.ci].streams[m.slot][..])).collect();
                    let own: Vec<&[u8]> = b.members.iter().filter_map(|m| m.own.as_deref()).collect();
                    super::super::ribbon_batch::build(&members, &own, out)
                }
            }
        };
        let multi: Vec<usize> = (0..batches.len()).filter(|&i| batches[i].members.len() > 1).collect();
        let built: Vec<OnceLock<crate::Result<()>>> = (0..multi.len()).map(|_| OnceLock::new()).collect();
        let mut pool = std::mem::take(&mut self.pcpu.scratch);
        let scratches: Vec<std::sync::Mutex<super::super::batch::BatchScratch>> = multi.iter().map(|_| std::sync::Mutex::new(pool.take())).collect();
        let next = AtomicUsize::new(0);
        let work = || loop {
            let k = next.fetch_add(1, Ordering::Relaxed);
            let Some(&i) = multi.get(k) else { break };
            let mut out = scratches[k].lock().unwrap_or_else(|p| p.into_inner());
            let _ = built[k].set(build(&batches[i], &mut out));
        };
        let members: usize = multi.iter().map(|&i| batches[i].members.len()).sum();
        if multi.len() >= 2 && members >= PARALLEL_FROM && crate::workers::steal_on() {
            let _ = crate::workers::steal((crate::workers::capacity() + 1).min(multi.len()), &work);
        } else {
            work();
        }
        // Place single-member batches before multi-member batches so `ring.stream` uploads omit batched slots.
        for b in batches.iter().filter(|b| b.members.len() == 1) {
            let m = &b.members[0];
            let rkey = self.records.key_by_id(m.record_id);
            let mat_vb = (m.own.is_none() && (m.atlas_tile.is_some() || m.bend_corners.is_some())).then(|| {
                streamer
                    .catalogue
                    .effects
                    .get(&rkey.0)
                    .and_then(|e| e.geometry.get(rkey.1))
                    .ok_or_else(|| bad("shared quad of the batch"))
                    .and_then(|(svb, _)| super::super::batch::materialize_quad(svb, m.atlas_tile.as_ref(), m.bend_corners.as_ref()))
            });
            let mat_vb = match mat_vb.transpose() {
                Ok(v) => v,
                Err(e) => {
                    st.refused_draws += 1;
                    println!("906 particles batch {} record {}: single draw REFUSED ({e})", rkey.0, rkey.1);
                    continue;
                }
            };
            let (ring, vb) = self.cpu.push(&slab_ready[m.ci].banks[m.slot][..], &slab_ready[m.ci].streams[m.slot][..], m.own.as_deref().or(mat_vb.as_ref().map(|a| &a[..])));
            let it = &mut self.frame_items[b.item];
            it.ring = ring;
            it.vb = vb;
            st.atlas_vb_writes += vb.is_some() as usize;
            st.bank_bytes_written += BANK + STREAM;
        }
        for ((i, slot), out) in multi.into_iter().zip(built).zip(scratches) {
            let b = &batches[i];
            let out = out.into_inner().unwrap_or_else(|p| p.into_inner());
            match slot.into_inner().unwrap_or_else(|| Err(bad("batch build worker panicked"))) {
                Ok(()) => self.place_batch(b.item, b.members.len(), &out, st),
                Err(e) => {
                    let rkey = self.records.key_by_id(b.record_id);
                    st.refused_draws += b.members.len();
                    println!("906 particles batch {} record {}: batch of {} REFUSED from frame draw ({e})", rkey.0, rkey.1, b.members.len());
                }
            }
            pool.give(out);
        }
        self.pcpu.scratch = pool;
        st.batch_items = self.frame_items.len();
    }

    pub(super) fn group_key_of(rg: &RecordGpu) -> GroupKey {
        static REUSE: OnceLock<bool> = OnceLock::new();
        if *REUSE.get_or_init(|| std::env::var("D2R_GROUP_KEY").as_deref() != Ok("0")) {
            rg.group_key.get_or_init(|| group_key(rg)).clone()
        } else {
            group_key(rg)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn commit(&mut self, device: &wgpu::Device, streamer: &ParticleStreamer, d: &ParticleDraw, record_id: usize, pair_index: usize, behind_caster: bool, cross_instance: bool, prepared: std::result::Result<Prepared, Failed>, st: &mut ParticleGpuStats) -> Result<()> {
        let group_id = if let Some(gid) = self.groups.for_record(record_id) {
            gid
        } else {
            let _h = d2r_assets::hitch::span("particles draw bind group");
            self.group_id(device, record_id)?
        };
        let pair = self.pairs[pair_index].as_ref().expect("a drawn record's pair is built with it");
        let (lit, pass) = (pair.lit, pair.pass);
        let (bank, stream, custom_vb, atlas_tile, bend_corners, mv, bend, batch, bank_hash) = match prepared {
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
            Ok(Prepared::Draw { bank, stream, custom_vb, atlas_tile, bend_corners, mv, bend, batch, bank_hash }) => {
                (bank, stream, custom_vb, atlas_tile, bend_corners, mv, bend, batch, bank_hash)
            }
            Err((e, counted_lit)) => {
                st.lit_draws += counted_lit as usize;
                return Err(e);
            }
        };
        st.lit_draws += lit as usize;
        st.bend_draws += bend as usize;
        if let Some(kind) = batch {
            let cross_instance = cross_instance && kind == Kind::Quad;
            self.join(d.instance, record_id, group_id, pass, behind_caster, lit, kind, cross_instance, bank_hash, mv, PendingMember { bank, stream, record_id, atlas_tile, bend_corners, own: custom_vb });
            return Ok(());
        }
        let mat_vb = if custom_vb.is_none() && (atlas_tile.is_some() || bend_corners.is_some()) {
            let rkey = self.records.key_by_id(record_id);
            let shared = &streamer.catalogue.effects[&rkey.0].geometry[rkey.1].0;
            Some(super::super::batch::materialize_quad(shared, atlas_tile.as_ref(), bend_corners.as_ref())?)
        } else {
            None
        };
        let vb_slice = custom_vb.as_deref().or(mat_vb.as_ref().map(|a| &a[..]));
        let t0 = std::time::Instant::now();
        let (ring, vb) = self.cpu.push(&bank[..], &stream[..], vb_slice);
        st.atlas_vb_writes += vb.is_some() as usize;
        st.write_ms += t0.elapsed().as_secs_f64() * 1e3;
        st.bank_bytes_written += BANK + STREAM;
        self.frame_items.push(Item { instance: d.instance, pass, behind_caster, record_id, group_id, ring, vb, batch: None });
        Ok(())
    }

    fn flush(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> Result<()> {
        if self.placed.is_empty() {
            return Ok(());
        }
        self.upload_batch_rings(device, queue);
        if self.pcpu.groups.len() > CACHE_MAX {
            self.pcpu.invalidate();
        }
        let buffer = &self.gstream.as_ref().expect("written above").0;
        let mut groups = Vec::with_capacity(self.placed.len());
        for it in self.frame_items.iter().filter(|it| it.batch.is_some()) {
            let i = it.batch.unwrap();
            let bucket = super::super::batch::stream_bind_bytes(self.placed[i].stream.1);
            let key = (it.group_id, bucket);
            let g0 = match self.pcpu.groups.get(&key) {
                Some(g) => g.clone(),
                None => {
                    let [g0, _] = self.make_groups(device, it.record_id, Some((buffer, bucket)))?;
                    self.pcpu.groups.insert(key, g0.clone());
                    g0
                }
            };
            groups.push((i, key, g0));
        }
        for (i, key, g0) in groups {
            self.placed[i].group = Some(g0);
            self.placed[i].group_key = Some(key);
        }
        Ok(())
    }

    fn finish_parallel(&mut self, streamer: &ParticleStreamer, st: &mut ParticleGpuStats) {
        self.open.clear();
        self.bstream.clear();
        self.bib.clear();
        self.placed.clear();
        let batches = std::mem::take(&mut self.batches);
        let build = |b: &Pending, out: &mut super::super::batch::BatchScratch| -> crate::Result<()> {
            match b.kind {
                Kind::Quad => {
                    let members: Result<Vec<super::super::batch::BatchMember<'_>>> = b
                        .members
                        .iter()
                        .map(|m| {
                            let mk = self.records.key_by_id(m.record_id);
                            let (svb, sib) = streamer.catalogue.effects.get(&mk.0).and_then(|e| e.geometry.get(mk.1)).ok_or_else(|| bad("shared quad of the batch"))?;
                            Ok(super::super::batch::BatchMember {
                                bank: &m.bank[..],
                                stream: &m.stream[..],
                                shared_vb: svb,
                                shared_ib: sib,
                                atlas_tile: m.atlas_tile,
                                bend_corners: m.bend_corners,
                            })
                        })
                        .collect();
                    let mv = (!b.cross_instance).then_some(&b.mv);
                    members.and_then(|m| super::super::batch::build_members(&m, mv, b.lit, out))
                }
                Kind::Ribbon => {
                    let members: Vec<(&[u8], &[u8])> = b.members.iter().map(|m| (&m.bank[..], &m.stream[..])).collect();
                    let own: Vec<&[u8]> = b.members.iter().filter_map(|m| m.own.as_deref()).collect();
                    super::super::ribbon_batch::build(&members, &own, out)
                }
            }
        };
        let multi: Vec<usize> = (0..batches.len()).filter(|&i| batches[i].members.len() > 1).collect();
        let built: Vec<OnceLock<crate::Result<()>>> = (0..multi.len()).map(|_| OnceLock::new()).collect();
        let mut pool = std::mem::take(&mut self.pcpu.scratch);
        let scratches: Vec<std::sync::Mutex<super::super::batch::BatchScratch>> = multi.iter().map(|_| std::sync::Mutex::new(pool.take())).collect();
        let next = AtomicUsize::new(0);
        let work = || loop {
            let k = next.fetch_add(1, Ordering::Relaxed);
            let Some(&i) = multi.get(k) else { break };
            let mut out = scratches[k].lock().unwrap_or_else(|p| p.into_inner());
            let _ = built[k].set(build(&batches[i], &mut out));
        };
        let members: usize = multi.iter().map(|&i| batches[i].members.len()).sum();
        if multi.len() >= 2 && members >= PARALLEL_FROM && crate::workers::steal_on() {
            let _ = crate::workers::steal((crate::workers::capacity() + 1).min(multi.len()), &work);
        } else {
            work();
        }
        for b in batches.iter().filter(|b| b.members.len() == 1) {
            let m = &b.members[0];
            let rkey = self.records.key_by_id(m.record_id);
            let mat_vb = (m.own.is_none() && (m.atlas_tile.is_some() || m.bend_corners.is_some())).then(|| {
                streamer
                    .catalogue
                    .effects
                    .get(&rkey.0)
                    .and_then(|e| e.geometry.get(rkey.1))
                    .ok_or_else(|| bad("shared quad of the batch"))
                    .and_then(|(svb, _)| super::super::batch::materialize_quad(svb, m.atlas_tile.as_ref(), m.bend_corners.as_ref()))
            });
            let mat_vb = match mat_vb.transpose() {
                Ok(v) => v,
                Err(e) => {
                    st.refused_draws += 1;
                    println!("906 particles batch {} record {}: single draw REFUSED ({e})", rkey.0, rkey.1);
                    continue;
                }
            };
            let (ring, vb) = self.cpu.push(&m.bank[..], &m.stream[..], m.own.as_deref().or(mat_vb.as_ref().map(|a| &a[..])));
            let it = &mut self.frame_items[b.item];
            it.ring = ring;
            it.vb = vb;
            st.atlas_vb_writes += vb.is_some() as usize;
            st.bank_bytes_written += BANK + STREAM;
        }
        for ((i, slot), out) in multi.into_iter().zip(built).zip(scratches) {
            let b = &batches[i];
            let out = out.into_inner().unwrap_or_else(|p| p.into_inner());
            match slot.into_inner().unwrap_or_else(|| Err(bad("batch build worker panicked"))) {
                Ok(()) => self.place_batch(b.item, b.members.len(), &out, st),
                Err(e) => {
                    let rkey = self.records.key_by_id(b.record_id);
                    st.refused_draws += b.members.len();
                    println!("906 particles batch {} record {}: batch of {} REFUSED from frame draw ({e})", rkey.0, rkey.1, b.members.len());
                }
            }
            pool.give(out);
        }
        self.pcpu.scratch = pool;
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
        assert_ne!(crate::map_particles::batch::bank_hash(&b0), crate::map_particles::batch::bank_hash(&b3));
    }

    #[test]
    fn chain_hash_reuses_the_previous_hash_only_for_an_equal_bank() {
        use crate::map_particles::batch::{bank_hash, same_draw};
        let q = Some(Kind::Quad);
        let mut base = [0u8; BANK];
        for (i, byte) in base.iter_mut().enumerate() {
            *byte = ((i * 29) % 247) as u8;
        }
        let mut banks = vec![base; 4];
        banks[1][80..144].fill(0xAA); // model page only
        banks[2][1280] ^= 1; // material differs
        banks[3][2560] ^= 1; // lit row differs
        let h0 = bank_hash(&banks[0][..]);
        assert_eq!(chain_hash(q, None, 0, &banks, 0), (h0, false), "no previous draw: hashed");
        assert_eq!(chain_hash(q, Some((0, h0, 0, Kind::Quad)), 0, &banks, 1), (h0, true), "model page only: same bank, previous hash taken");
        assert!(same_draw(&banks[0][..], &banks[1][..]));
        let (h2, same) = chain_hash(q, Some((0, h0, 0, Kind::Quad)), 0, &banks, 2);
        assert!(!same && h2 == bank_hash(&banks[2][..]) && h2 != h0, "different material: own hash, no match");
        let (h3, same) = chain_hash(q, Some((0, h2, 2, Kind::Quad)), 0, &banks, 3);
        assert!(!same && h3 == bank_hash(&banks[3][..]));
        assert_eq!(chain_hash(q, Some((7, h0, 0, Kind::Quad)), 0, &banks, 1), (bank_hash(&banks[1][..]), false), "another scope never matches");
        assert_eq!(chain_hash(None, Some((0, h0, 0, Kind::Quad)), 0, &banks, 1), (0, false), "not batchable: no hash, no match");
        let r = Some(Kind::Ribbon);
        assert_eq!(chain_hash(r, Some((0, h0, 0, Kind::Quad)), 0, &banks, 1), (h0, false), "another kind never matches");
        assert_eq!(chain_hash(r, Some((0, h0, 0, Kind::Ribbon)), 0, &banks, 1), (h0, false), "ribbons match only on the whole bank, model page included");
        banks[1] = banks[0];
        assert_eq!(chain_hash(r, Some((0, h0, 0, Kind::Ribbon)), 0, &banks, 1), (h0, true), "ribbons with an equal bank match");
    }

    #[test]
    fn atlas_and_plain_batch_stream_alignment_satisfies_storage_offset_rules() {
        use crate::map_particles::batch::{ATLAS_PARTICLE, PARTICLE, STREAM_ALIGN, stream_bind_bytes};
        let mut bstream: Vec<u8> = Vec::new();
        let mut placed: Vec<(u64, u64)> = Vec::new();
        for raw_len in [ATLAS_PARTICLE * 2, PARTICLE * 3, ATLAS_PARTICLE * 5, ATLAS_PARTICLE * 7] {
            let start = bstream.len() as u64;
            assert_eq!(start % STREAM_ALIGN as u64, 0, "dynamic storage offset must stay 256-byte aligned");
            bstream.resize(bstream.len() + raw_len, 0xAB);
            let padded = bstream.len().next_multiple_of(STREAM_ALIGN);
            bstream.resize(padded, 0);
            placed.push((start, raw_len as u64));
        }
        assert_eq!(bstream.len() % STREAM_ALIGN, 0);
        let need_cap = placed
            .iter()
            .map(|&(off, len)| off + stream_bind_bytes(len))
            .max()
            .unwrap()
            .max(bstream.len() as u64);
        let cap = need_cap.next_power_of_two().max(1 << 16);
        for &(off, len) in &placed {
            let bucket = stream_bind_bytes(len);
            assert!(bucket >= STREAM as u64 && bucket.is_power_of_two());
            assert!(off + bucket <= cap, "dynamic offset {off} + binding {bucket} must stay within {cap}");
        }
    }
}
