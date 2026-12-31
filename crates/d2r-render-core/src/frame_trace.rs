//! Per-frame counters of frame-thread work that the
//! viewer phase marks do not split, written as one CSV row per frame when
//! `D2R_FRAME_TRACE=<csv path>` is set (off otherwise: one relaxed atomic load per call site).
//!
//! Producers add to a slot from any thread (`add`); the host calls `end_frame(frame)` once per
//! frame, which writes the slots accumulated since the previous call and resets them. Rows join
//! `phases.csv` / `window_frames.csv` by the `frame` column.
//!
//! GPU columns (`gpu_frame`, `gpu_<pass>_ms`, `gpu_sum_ms`, `gpu_span_ms`): per-pass GPU timestamps
//! from `frame_gpu` (gpu feature). They arrive a few frames late, so each row carries the oldest
//! finished GPU frame not yet written (`gpu_frame` names it; empty when none finished).
use std::collections::VecDeque;
use std::io::Write;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// What a slot counts (ns slots are wall nanoseconds on the calling thread).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Slot {
    /// SourceBank setter builds (`patch_map_bank45`) and their time.
    BankBuilds,
    BankNs,
    /// Native particle simulation (native_particles `advance`): resident instances advanced this
    /// frame, simulation ticks stepped, and the time of all advances.
    ParticleInstances,
    ParticleTicks,
    ParticleTickNs,
    /// The part of `ParticleTickNs` spent on instances that were then drawn (`view`); the rest is
    /// culled or off-screen instances.
    ParticleVisibleInstances,
    ParticleVisibleTickNs,
    /// Packaging of drawn instances (`view`: frames of the current simulation frame).
    ParticlePackageNs,
    /// Splits of the viewer `stage` phase: drawn terrain windows (environment bank, shadow fit,
    /// ring stage), Standard model windows (root 0 refresh, frame banks), the player actor
    /// (re-skin + stage), and the other staged units (skull cores, camp objects, Hydra heads, water).
    StageTerrainNs,
    StageModelsNs,
    StageActorNs,
    StageUnitsNs,
    /// Splits of the `enc_particles` phase: streamer `sync` (spawn / despawn, cast missiles),
    /// `select` (simulation + cull + package), GPU `set_environment` + `update` (instance upload),
    /// particle pass `encode`, display + SMAA encode, and the host `present` callback.
    ParticleSyncNs,
    ParticleSelectNs,
    ParticleGpuUpdateNs,
    ParticleEncodeNs,
    DisplaySmaaNs,
    PresentNs,
    /// Splits of the `submit` phase: `encoder.finish` + `queue.submit`, and the after-submit duties
    /// (grass pool after_submit / trim, completion callbacks, timestamp map).
    QueueSubmitNs,
    AfterSubmitNs,
    /// Splits of `p_gpu_update`: the particle `set_environment` (lit draws), and from the particle
    /// GPU stats of `update`: draws submitted, bank/stream export time, belt write time, draws
    /// with NormalBend vertices, per-slot vertex rewrites (atlas tile / NormalBend), lit draws.
    ParticleSetEnvNs,
    ParticleDraws,
    ParticleExportNs,
    ParticleWriteNs,
    ParticleBendDraws,
    ParticleVbWrites,
    ParticleLitDraws,
    /// perf item 2: wall-time splits of the `p_select` phase:
    /// the parallel advance of the map instances, the map loop (cull + package), exp orbs,
    /// Diablo effects, Sorceress cast missiles, flying skulls.
    SelAdvanceNs,
    SelMapNs,
    SelOrbsNs,
    SelDiabloNs,
    SelCastsNs,
    SelSkullsNs,
    /// Split of `sel_advance` / `sel_casts`: the longest delay from the
    /// dispatch to a worker starting its share (max over the frame), the frame thread waiting for the
    /// workers after its own share, the longest worker share (max), and the cast-step start delay (max).
    SelAdvStartNs,
    SelAdvJoinNs,
    SelAdvWorkMaxNs,
    CastStepStartNs,
    /// draws (ORDER 09:05): frame-thread recording splits of the encode: foliage `stage_keyed` of the
    /// drawn windows, the shadow slice-0 pass (all casters), the foliage casters inside it, the terrain
    /// depth pass, the Standard model windows (bundles + AlphaThreshold), the foliage key-4 / key-1 passes
    /// , the units (player, skull cores, camp models, Hydra heads, cows) and the terrain colour pass.
    EncFoliageStageNs,
    EncShadowNs,
    EncFoliageCastersNs,
    EncTerrainNs,
    EncModelsNs,
    EncFoliageOpaqueNs,
    EncUnitsNs,
    EncTerrainColourNs,
    /// draws: monster cow stage splits: units staged (live + corpses), pose / skin / bind,
    /// frame bank + root write, cold shift stage, fur stage, weapons stage.
    CowUnits,
    CowPoseNs,
    CowBankNs,
    CowColdNs,
    CowFurNs,
    CowWeaponsNs,
    /// draws cut 1: the parallel CPU skin + pose of the live cows before the staging loop.
    CowPreskinNs,
    /// draws: `CommandEncoder::finish` wall time per frame segment (submit finishers, segment
    /// index inside the frame: 0 shadow, 1 terrain + Standard, 2 grass/refl, 3 foliage OIT, 4 particles and
    /// later), and the submitter's `queue.submit` wall time (sum over the frame).
    FinSeg0Ns,
    FinSeg1Ns,
    FinSeg2Ns,
    FinSeg3Ns,
    FinSeg4Ns,
    SubmitEarlyNs,
    /// draws (ORDER 10:36): advance pool jobs taken back unstarted (workers::steal), and the same
    /// for the monster preskin.
    SelAdvRevoked,
    PreskinRevoked,
    /// draws (ORDER 10:36 item 3): finish wall time of the segment-1 parts split off the Standard props pass
    /// (1a = terrain + Standard models + AlphaThreshold, 1b = foliage key 4 / key 1); `fin_seg1` is the rest (units,
    /// terrain colour) when the split is on.
    FinSeg1aNs,
    FinSeg1bNs,
    /// draws (ORDER 12:18 item 1): part 1b2 (foliage key 1) when the foliage split is on; 1b is then key 4.
    FinSeg1b2Ns,
    /// draws (ORDER 14:34 item 4): splits of `sel_casts` (cast `select`): the per-tick cast
    /// programs (tickers), the instance steps, the chill clock + unit-hit effects + lifecycle, the draw
    /// packaging; and the step shares taken back unrun (pool path).
    CastTickNs,
    CastStepNs,
    CastLifeNs,
    CastDrawNs,
    CastStepRevoked,
    /// draws (ORDER 17:45, stage_units): splits of `stage_units` (skull cores, camp objects, Hydra heads,
    /// monsters incl. their weapons, water + the shared model ring flush), and the time to post the monster
    /// preskin jobs at the start of the stage phase (cut 10).
    UnitsSkullNs,
    UnitsCampNs,
    UnitsHydraNs,
    UnitsCowsNs,
    UnitsWaterNs,
    PreskinPostNs,
    /// cut 11: the belt copy submit at the end of the monster stage.
    UploadNs,
    /// perf sprint: part 2a (grass, Clutter) when the segment 2 split is on; `fin_seg2` is then ASSAO, PPR, water.
    FinSeg2aNs,
    /// Part 1a0 (AlphaThreshold prepass + terrain depth) when the part-1a split is on; `fin_seg1a` is
    /// then the Standard colour pass and AlphaThreshold colour.
    FinSeg1a0Ns,
    /// Part 1a1 (the first half of the Standard model draws) when the Standard split is on; `fin_seg1a`
    /// is then the second half and AlphaThreshold colour.
    FinSeg1a1Ns,
    /// Splits of `stage_actor` (the connected hero): the body skin section (worker result or frame
    /// thread skin, vertex write, next-frame kick), inside it the wait for the worker's result and the next-frame
    /// kick, frames the frame thread skinned (count), the hair stage, the face skin stage and the shadow caster stage.
    ActorBodyNs,
    ActorTakeNs,
    ActorAheadNs,
    ActorSkinSync,
    ActorHairNs,
    ActorFaceNs,
    ActorCasterNs,
    /// The player belt's finish (copy command buffer submit).
    ActorBeltNs,
    /// Finish of the local hero's upload copy segment (segment queue).
    FinUploadNs,
    /// Finish of the display / SMAA / final segment (segment queue).
    FinDisplayNs,
    /// The frame thread's finish of the frame's last encoder.
    FinalFinishNs,
    /// The frame thread's wait in the segment queue's collect (every segment submitted).
    CollectWaitNs,
    /// The longest time a segment of the frame waited for a finisher thread.
    FinQueueNs,
    /// Finish of the SMAA / final segment (segment queue).
    FinSmaaNs,
    /// Particle GPU draws left after batching (`ParticleDraws` counts the draw list before it).
    ParticleGpuDraws,
    /// Wall time the frame thread waited to join the particle worker.
    ParticleJoinWaitNs,
}
const SLOTS: usize = 94;
const NAMES: [&str; SLOTS] = [
    "bank_builds",
    "bank_ms",
    "particle_instances",
    "particle_ticks",
    "particle_tick_ms",
    "particle_visible_instances",
    "particle_visible_tick_ms",
    "particle_package_ms",
    "stage_terrain_ms",
    "stage_models_ms",
    "stage_actor_ms",
    "stage_units_ms",
    "p_sync_ms",
    "p_select_ms",
    "p_gpu_update_ms",
    "p_encode_ms",
    "display_smaa_ms",
    "present_ms",
    "queue_submit_ms",
    "after_submit_ms",
    "p_set_env_ms",
    "p_draws",
    "p_export_ms",
    "p_write_ms",
    "p_bend_draws",
    "p_vb_writes",
    "p_lit_draws",
    "sel_advance_ms",
    "sel_map_ms",
    "sel_orbs_ms",
    "sel_diablo_ms",
    "sel_casts_ms",
    "sel_skulls_ms",
    "sel_adv_start_ms",
    "sel_adv_join_ms",
    "sel_adv_work_max_ms",
    "cast_step_start_ms",
    "enc_fol_stage_ms",
    "enc_shadow_ms",
    "enc_fol_casters_ms",
    "enc_terrain_ms",
    "enc_models_ms",
    "enc_fol_opaque_ms",
    "enc_units_ms",
    "enc_tcolour_ms",
    "cow_units",
    "cow_pose_ms",
    "cow_bank_ms",
    "cow_cold_ms",
    "cow_fur_ms",
    "cow_weapons_ms",
    "cow_preskin_ms",
    "fin_seg0_ms",
    "fin_seg1_ms",
    "fin_seg2_ms",
    "fin_seg3_ms",
    "fin_seg4_ms",
    "sub_early_ms",
    "sel_adv_revoked",
    "preskin_revoked",
    "fin_seg1a_ms",
    "fin_seg1b_ms",
    "fin_seg1b2_ms",
    "cast_tick_ms",
    "cast_step_ms",
    "cast_life_ms",
    "cast_draw_ms",
    "cast_step_revoked",
    "units_skull_ms",
    "units_camp_ms",
    "units_hydra_ms",
    "units_cows_ms",
    "units_water_ms",
    "preskin_post_ms",
    "upload_ms",
    "fin_seg2a_ms",
    "fin_seg1a0_ms",
    "fin_seg1a1_ms",
    "actor_body_ms",
    "actor_take_ms",
    "actor_ahead_ms",
    "actor_skin_sync",
    "actor_hair_ms",
    "actor_face_ms",
    "actor_caster_ms",
    "actor_belt_ms",
    "fin_upload_ms",
    "fin_display_ms",
    "final_finish_ms",
    "collect_wait_ms",
    "fin_queue_ms",
    "fin_smaa_ms",
    "p_gpu_draws",
    "p_join_wait_ms",
];
const IS_NS: [bool; SLOTS] = [false, true, false, false, true, false, true, true, true, true, true, true, true, true, true, true, true, true, true, true, true, false, true, true, false, false, false, true, true, true, true, true, true, true, true, true, true, true, true, true, true, true, true, true, true, false, true, true, true, true, true, true, true, true, true, true, true, true, false, false, true, true, true, true, true, true, true, false, true, true, true, true, true, true, true, true, true, true, true, true, true, false, true, true, true, true, true, true, true, true, true, true, false, true];

static ACC: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
/// Set by a host that reads the last closed frame itself (the client's performance log), with or without a CSV.
static LIVE: AtomicBool = AtomicBool::new(false);
static LAST: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
/// The passes read back in live mode, in the order of [`take_gpu_live`]: shadow, standard, particles, ambient occlusion.
pub const GPU_LIVE_PASSES: [usize; 4] = [0, 2, 9, 4];
/// Latest finished GPU frame of [`GPU_LIVE_PASSES`] as ns + 1 (0: none since the last take).
static GPU_LIVE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Frames closed by `end_frame` (producers use it to tell a new frame from a repeated call).
static FRAME: AtomicU64 = AtomicU64::new(0);
static OUT: OnceLock<Option<Mutex<std::io::BufWriter<std::fs::File>>>> = OnceLock::new();
/// The `hitch` spans of each frame, one row per span, in `<trace>.spans.csv`
/// (frame, ms, frame_thread, thread, what), and the time of the previous `end_frame` (the frame interval column).
static SPANS: OnceLock<Option<Mutex<std::io::BufWriter<std::fs::File>>>> = OnceLock::new();
static LAST_END: Mutex<Option<std::time::Instant>> = Mutex::new(None);
/// Event marks of the current frame (a level open, a reveal), written to the spans file as
/// `ms` 0 rows of thread `mark`.
static MARKS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Names an event of the current frame in `<trace>.spans.csv` (no-op when the trace
/// is off).
pub fn mark(what: impl Into<String>) {
    if enabled() && spans_out().is_some() {
        MARKS.lock().unwrap_or_else(|e| e.into_inner()).push(what.into());
    }
}

/// GPU pass names, in timestamp order of the pairs (`frame_gpu::Pass` has the same order).
pub const GPU_PASSES: [&str; 25] = ["shadow", "terrain", "standard", "grass", "assao", "ppr", "water", "foliage", "hair", "particles", "display", "smaa", "nr", "terrain_colour", "probe", "grass_place", "grass_draw", "clutter", "grass_visibility", "grass_mask", "grass_lighting", "standard_props", "standard_alpha", "standard_foliage", "standard_actors"];
/// Columns from this index on are nested inside an earlier pass (perf grass split) and stay out of the sum.
pub const GPU_NESTED_FROM: usize = 15;
/// Finished GPU frames waiting for a row (formatted columns without the leading comma).
static GPU_DONE: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
/// Bound on queued GPU rows (the producer keeps at most a few frames in flight).
const GPU_QUEUE_MAX: usize = 64;

fn gpu_header() -> String {
    let mut h = String::from("gpu_frame");
    for n in GPU_PASSES {
        h.push_str(&format!(",gpu_{n}_ms"));
    }
    h.push_str(",gpu_sum_ms,gpu_span_ms");
    // The wall time from the previous row's end_frame to this one (the whole host frame: world,
    // UI, present; empty on the first row). Not an `_ms` column, so tools that rank the slots leave it out.
    h.push_str(",frame_interval_us");
    h
}

/// Columns after `frame_interval_us`: the change since the previous row of the kept device's live
/// wgpu objects (bind groups, texture views, buffers, textures, render + compute pipelines, shader modules; net:
/// creations minus drops) and of its buffer / texture memory (KiB), then the process and frame-thread CPU time of
/// the row (us). A creation burst or an idle wait (wall time far above the process CPU time) of a slow frame shows
/// here. Empty cells without a kept device (`gpumem::keep`) or off Windows; the first row has no deltas.
pub const CREATE_HEADER: &str = ",d_bind_groups,d_views,d_buffers,d_textures,d_pipelines,d_modules,d_buffer_kib,d_texture_kib,proc_cpu_us,thread_cpu_us";
const CREATE_COLUMNS: usize = 10;
static LAST_COUNTS: Mutex<Option<[isize; 8]>> = Mutex::new(None);
static LAST_CPU: Mutex<Option<(u64, u64)>> = Mutex::new(None);

fn create_columns() -> String {
    #[cfg(feature = "gpu")]
    let counts = crate::gpumem::trace_counts();
    #[cfg(not(feature = "gpu"))]
    let counts: Option<[isize; 8]> = None;
    let mut cells = vec![String::new(); CREATE_COLUMNS];
    let before = std::mem::replace(&mut *LAST_COUNTS.lock().unwrap_or_else(|e| e.into_inner()), counts);
    if let (Some(now), Some(before)) = (counts, before) {
        for i in 0..8 {
            let d = now[i] - before[i];
            cells[i] = if i >= 6 { format!("{}", d / 1024) } else { format!("{d}") };
        }
    }
    let cpu = cpu_now();
    let before = std::mem::replace(&mut *LAST_CPU.lock().unwrap_or_else(|e| e.into_inner()), cpu);
    if let (Some(now), Some(before)) = (cpu, before) {
        // FILETIME units of 100 ns.
        cells[8] = format!("{:.1}", now.0.saturating_sub(before.0) as f64 / 10.0);
        cells[9] = format!("{:.1}", now.1.saturating_sub(before.1) as f64 / 10.0);
    }
    let mut s = String::new();
    for c in cells {
        s.push(',');
        s.push_str(&c);
    }
    s
}

/// (process user + kernel, calling thread user + kernel) CPU time in 100 ns units (Windows only).
#[cfg(windows)]
fn cpu_now() -> Option<(u64, u64)> {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetCurrentThread() -> *mut c_void;
        fn GetProcessTimes(h: *mut c_void, c: *mut u64, e: *mut u64, k: *mut u64, u: *mut u64) -> i32;
        fn GetThreadTimes(h: *mut c_void, c: *mut u64, e: *mut u64, k: *mut u64, u: *mut u64) -> i32;
    }
    let (mut c, mut e, mut k, mut u) = (0u64, 0u64, 0u64, 0u64);
    let (mut tc, mut te, mut tk, mut tu) = (0u64, 0u64, 0u64, 0u64);
    // SAFETY: pseudo handles of the current process / thread; out pointers to locals.
    let ok = unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) != 0 && GetThreadTimes(GetCurrentThread(), &mut tc, &mut te, &mut tk, &mut tu) != 0 };
    ok.then_some((k + u, tk + tu))
}
#[cfg(not(windows))]
fn cpu_now() -> Option<(u64, u64)> {
    None
}

fn spans_out() -> &'static Option<Mutex<std::io::BufWriter<std::fs::File>>> {
    SPANS.get_or_init(|| {
        let path = std::env::var_os("D2R_FRAME_TRACE").filter(|v| !v.is_empty() && v != "0")?;
        if std::env::var("D2R_FRAME_TRACE_SPANS").as_deref() == Ok("0") {
            return None;
        }
        let mut p = std::ffi::OsString::from(path);
        p.push(".spans.csv");
        let f = std::fs::File::create(&p).ok()?;
        let mut w = std::io::BufWriter::new(f);
        let _ = writeln!(w, "frame,ms,frame_thread,thread,what");
        Some(Mutex::new(w))
    })
}

/// Decodes one frame's resolved timestamps: `stamps[2p]` / `stamps[2p + 1]` are the begin / end of
/// pass `p`; bit `p` of `ran` says the pass recorded both marks this frame. Returns per-pass ms
/// (None for passes that did not run or whose end precedes the begin), their sum, and the span from
/// the earliest to the latest stamp of the passes that ran (queue time including idle gaps; with
/// DLSS NR on the display segment is submitted before the scene segments, so the span is not a
/// frame time).
pub fn decode_gpu(stamps: &[u64], ran: u32, period_ns: f32) -> (Vec<Option<f64>>, f64, Option<f64>) {
    let to_ms = |t: u64| t as f64 * period_ns as f64 / 1e6;
    let mut ms = Vec::with_capacity(GPU_PASSES.len());
    let (mut sum, mut lo, mut hi) = (0.0, u64::MAX, 0u64);
    for p in 0..GPU_PASSES.len() {
        let (Some(&a), Some(&b)) = (stamps.get(2 * p), stamps.get(2 * p + 1)) else {
            ms.push(None);
            continue;
        };
        if ran & (1 << p) == 0 || b < a {
            ms.push(None);
            continue;
        }
        let d = to_ms(b - a);
        if p < GPU_NESTED_FROM {
            sum += d;
        }
        lo = lo.min(a);
        hi = hi.max(b);
        ms.push(Some(d));
    }
    let span = (hi >= lo && hi > 0).then(|| to_ms(hi - lo));
    (ms, sum, span)
}

/// Queues one finished GPU frame for the next rows (no-op when the trace is off).
pub fn push_gpu(frame: u64, stamps: &[u64], ran: u32, period_ns: f32) {
    if !enabled() {
        return;
    }
    let (ms, sum, span) = decode_gpu(stamps, ran, period_ns);
    if live() {
        for (slot, pass) in GPU_LIVE.iter().zip(GPU_LIVE_PASSES) {
            slot.store(ms[pass].map_or(0, |v| (v * 1e6) as u64 + 1), Ordering::Relaxed);
        }
    }
    if !csv_enabled() {
        return;
    }
    let mut row = format!("{frame}");
    for m in ms {
        match m {
            Some(v) => row.push_str(&format!(",{v:.4}")),
            None => row.push(','),
        }
    }
    row.push_str(&format!(",{sum:.4},"));
    if let Some(v) = span {
        row.push_str(&format!("{v:.4}"));
    }
    if let Ok(mut q) = GPU_DONE.lock() {
        if q.len() >= GPU_QUEUE_MAX {
            q.pop_front();
        }
        q.push_back(row);
    }
}

fn gpu_empty() -> String {
    ",".repeat(GPU_PASSES.len() + 2)
}

fn out() -> &'static Option<Mutex<std::io::BufWriter<std::fs::File>>> {
    OUT.get_or_init(|| {
        let path = std::env::var_os("D2R_FRAME_TRACE").filter(|v| !v.is_empty() && v != "0")?;
        match std::fs::File::create(&path) {
            Ok(f) => {
                let mut w = std::io::BufWriter::new(f);
                let _ = writeln!(w, "frame,{},{}{}", NAMES.join(","), gpu_header(), CREATE_HEADER);
                println!("perf frame trace -> {}", std::path::Path::new(&path).display());
                Some(Mutex::new(w))
            }
            Err(e) => {
                println!("perf frame trace OFF ({}: {e})", std::path::Path::new(&path).display());
                None
            }
        }
    })
}

/// True when `D2R_FRAME_TRACE` names a writable CSV.
#[inline]
pub fn csv_enabled() -> bool {
    out().is_some()
}

/// True while counters are collected: for the CSV or for a live reader.
#[inline]
pub fn enabled() -> bool {
    live() || csv_enabled()
}

/// True while a live reader is attached ([`set_live`]).
#[inline]
pub fn live() -> bool {
    LIVE.load(Ordering::Relaxed)
}

/// Turns live collection on or off; turning it on drops what an earlier collection left behind.
pub fn set_live(on: bool) {
    if on == live() {
        return;
    }
    if on && !csv_enabled() {
        ACC.iter().chain(&LAST).for_each(|a| a.store(0, Ordering::Relaxed));
        GPU_LIVE.iter().for_each(|a| a.store(0, Ordering::Relaxed));
    }
    LIVE.store(on, Ordering::Relaxed);
}

/// The value of `slot` in the last frame closed while live (ns slots in ns).
pub fn last(slot: Slot) -> u64 {
    LAST[slot as usize].load(Ordering::Relaxed)
}

/// GPU ns of [`GPU_LIVE_PASSES`] from the newest GPU frame finished since the last call. GPU results lag a few frames.
pub fn take_gpu_live() -> [Option<u64>; 4] {
    std::array::from_fn(|i| GPU_LIVE[i].swap(0, Ordering::Relaxed).checked_sub(1))
}

#[inline]
pub fn add(slot: Slot, v: u64) {
    if enabled() {
        ACC[slot as usize].fetch_add(v, Ordering::Relaxed);
    }
}

/// Keeps the larger of `slot` and `v` for this frame (a per-frame maximum, e.g. ns).
#[inline]
pub fn max(slot: Slot, v: u64) {
    if enabled() {
        ACC[slot as usize].fetch_max(v, Ordering::Relaxed);
    }
}

/// Adds the wall time since `t0` to `slot` (ns).
#[inline]
pub fn add_since(slot: Slot, t0: std::time::Instant) {
    if enabled() {
        ACC[slot as usize].fetch_add(t0.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
}

/// Number of frames closed so far (changes once per `end_frame`).
#[inline]
pub fn frame_epoch() -> u64 {
    FRAME.load(Ordering::Relaxed)
}

/// The slot columns of a row (each with its leading comma): ns slots as ms, the others as counts.
fn slot_cells(values: impl Iterator<Item = u64>) -> String {
    let mut cells = String::new();
    for (i, v) in values.enumerate() {
        if IS_NS[i] {
            cells.push_str(&format!(",{:.4}", v as f64 / 1e6));
        } else {
            cells.push_str(&format!(",{v}"));
        }
    }
    cells
}

/// Closes `frame`: resets the slots, keeping them for [`last`] while live and writing a CSV row when the file is on.
pub fn end_frame(frame: u64) {
    if !enabled() {
        return;
    }
    let values: [u64; SLOTS] = std::array::from_fn(|i| ACC[i].swap(0, Ordering::Relaxed));
    if live() {
        LAST.iter().zip(values).for_each(|(last, v)| last.store(v, Ordering::Relaxed));
    }
    let Some(w) = out() else {
        FRAME.fetch_add(1, Ordering::Relaxed);
        return;
    };
    // The frame thread is the one that closes the frames (its spans count as frame-thread spans).
    d2r_assets::hitch::mark_frame_thread();
    let interval = {
        let now = std::time::Instant::now();
        let mut last = LAST_END.lock().unwrap_or_else(|e| e.into_inner());
        let d = last.map(|t| now.duration_since(t).as_secs_f64() * 1e6);
        *last = Some(now);
        d
    };
    if let Some(sw) = spans_out() {
        let (recs, dropped) = d2r_assets::hitch::take();
        if let Ok(mut sw) = sw.lock() {
            for r in &recs {
                let what: String = r.what.chars().map(|c| if c == ',' || c == '\n' || c == '"' { ';' } else { c }).collect();
                let thread: String = r.thread.chars().map(|c| if c == ',' { ';' } else { c }).collect();
                let _ = writeln!(sw, "{frame},{:.3},{},{thread},{what}", r.ms, u8::from(r.frame_thread));
            }
            for m in std::mem::take(&mut *MARKS.lock().unwrap_or_else(|e| e.into_inner())) {
                let m: String = m.chars().map(|c| if c == ',' || c == '\n' || c == '"' { ';' } else { c }).collect();
                let _ = writeln!(sw, "{frame},0,0,mark,{m}");
            }
            if dropped > 0 {
                let _ = writeln!(sw, "{frame},0,0,-,{dropped} spans over the cap");
            }
            let _ = sw.flush();
        }
    }
    let mut row = format!("{frame}");
    row.push_str(&slot_cells(values.into_iter()));
    let gpu = GPU_DONE.lock().ok().and_then(|mut q| q.pop_front()).unwrap_or_else(gpu_empty);
    row.push(',');
    row.push_str(&gpu);
    row.push(',');
    if let Some(us) = interval {
        row.push_str(&format!("{us:.1}"));
    }
    row.push_str(&create_columns());
    FRAME.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut w) = w.lock() {
        let _ = writeln!(w, "{row}");
        // One small write per frame: rows survive an abrupt end of the process.
        let _ = w.flush();
    }
}

/// Flushes the CSV (rows are already flushed once per frame).
pub fn flush() {
    if let Some(w) = out() {
        if let Ok(mut w) = w.lock() {
            let _ = w.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_cover_every_slot() {
        assert_eq!(Slot::ParticleJoinWaitNs as usize + 1, SLOTS);
        assert_eq!(NAMES.len(), IS_NS.len());
        assert_eq!(NAMES[Slot::ParticleJoinWaitNs as usize], "p_join_wait_ms");
        assert!(IS_NS[Slot::ParticleJoinWaitNs as usize]);
        assert!(NAMES.iter().zip(IS_NS).all(|(n, ns)| n.ends_with("_ms") == ns));
    }
    #[test]
    fn post_batch_draw_count_is_its_own_count_column() {
        let at = |name: &str| NAMES.iter().position(|n| *n == name).unwrap();
        assert_eq!(at("p_gpu_draws"), Slot::ParticleGpuDraws as usize);
        assert_eq!(at("p_draws"), Slot::ParticleDraws as usize);
        assert!(!IS_NS[Slot::ParticleGpuDraws as usize]);
        let mut values = [0u64; SLOTS];
        values[Slot::ParticleDraws as usize] = 601;
        values[Slot::ParticleGpuDraws as usize] = 3;
        values[Slot::BankNs as usize] = 2_500_000;
        let cells = slot_cells(values.into_iter());
        let row: Vec<&str> = cells[1..].split(',').collect();
        assert_eq!(row.len(), SLOTS);
        assert_eq!(row[Slot::ParticleDraws as usize], "601");
        assert_eq!(row[Slot::ParticleGpuDraws as usize], "3");
        assert_eq!(row[Slot::BankNs as usize], "2.5000");
        assert_eq!(row.len(), NAMES.len(), "one cell per header column");
    }
    #[test]
    fn live_capture_keeps_the_last_frame_and_stays_empty_when_off() {
        if csv_enabled() {
            return;
        }
        add(Slot::CowUnits, 5);
        end_frame(1);
        assert_eq!(last(Slot::CowUnits), 0, "off: nothing is collected");
        set_live(true);
        add(Slot::CowUnits, 7);
        add(Slot::CowPoseNs, 1_500);
        end_frame(2);
        assert_eq!((last(Slot::CowUnits), last(Slot::CowPoseNs)), (7, 1_500));
        end_frame(3);
        assert_eq!(last(Slot::CowUnits), 0, "each frame starts from zero");
        let mut stamps = vec![0u64; 2 * GPU_PASSES.len()];
        (stamps[0], stamps[1], stamps[18], stamps[19]) = (100, 300, 400, 900);
        push_gpu(3, &stamps, 1 | 1 << 9, 1000.0);
        assert_eq!(take_gpu_live(), [Some(200_000), None, Some(500_000), None]);
        assert_eq!(take_gpu_live(), [None; 4], "a result is read once");
        set_live(false);
    }
    #[test]
    fn gpu_columns_line_up() {
        // gpu_frame + one column per pass + sum + span; the empty row has one comma fewer.
        // + the frame interval column, written after the GPU columns.
        assert_eq!(gpu_header().split(',').count(), GPU_PASSES.len() + 4);
        assert_eq!(gpu_empty().split(',').count(), GPU_PASSES.len() + 3);
        // The creation / CPU columns follow the interval, one cell each (empty or not).
        assert_eq!(CREATE_HEADER.split(',').count() - 1, CREATE_COLUMNS);
        assert_eq!(create_columns().split(',').count() - 1, CREATE_COLUMNS);
    }
    #[test]
    fn decode_gpu_pairs_mask_and_span() {
        let n = GPU_NESTED_FROM;
        let mut st = vec![0u64; 2 * GPU_PASSES.len()];
        // shadow 100..300, terrain 300..1300, nr 5000..17000 (submitted out of order is fine), rest absent.
        (st[0], st[1]) = (100, 300);
        (st[2], st[3]) = (300, 1300);
        (st[2 * (n - 1)], st[2 * (n - 1) + 1]) = (5000, 17000);
        // standard ran but its end precedes its begin (stale query): reported as None.
        (st[4], st[5]) = (900, 800);
        let ran = 1 | 2 | 4 | (1 << (n - 1));
        let (ms, sum, span) = decode_gpu(&st, ran, 1000.0); // 1 tick = 1 us
        assert_eq!(ms[0], Some(0.2));
        assert_eq!(ms[1], Some(1.0));
        assert_eq!(ms[2], None);
        assert_eq!(ms[n - 1], Some(12.0));
        assert!(ms[3..n - 1].iter().all(|m| m.is_none()));
        assert!((sum - 13.2).abs() < 1e-9);
        assert_eq!(span, Some(16.9));
        let (ms, sum, span) = decode_gpu(&st, 0, 1000.0);
        assert!(ms.iter().all(|m| m.is_none()) && sum == 0.0 && span.is_none());
        // A nested pass (perf grass split) gets its column but stays out of the sum.
        (st[2 * n], st[2 * n + 1]) = (400, 900);
        let (ms, sum, _) = decode_gpu(&st, ran | 1 << n, 1000.0);
        assert_eq!(ms[n], Some(0.5));
        assert!((sum - 13.2).abs() < 1e-9);
    }
}
