//! Deferred cast build streamed per effect.
//!
//! Before: one thread built every deferred cast effect (192 effects, 78 pipelines, 289 images: 39.3 s on a cold
//! driver cache in the clientsorc batch) and delivered them together; a cast effect drawn before the whole job
//! finished joined the thread on the frame thread (first Fire Bolt: one frame of 15.4 s).
//!
//! Now (on unless `D2R_CAST_STREAM=0`):
//! - the same builder thread builds one effect at a time (its pairs not built yet, then its records) and sends
//!   each effect as soon as it is built; the frame takes what arrived at the start of each particle update;
//! - order: effects of the start classes first, then the effects every hero can meet, then the rest (the
//!   classpre classification from the installed plans and tables; key order inside a group, and key order
//!   only when the tables cannot be read);
//! - a cast effect drawn before it arrived moves to the front of the builder's queue, and the frame does not
//!   wait: its draws count as withheld until it arrives (one console line with the delay when it does);
//! - a failed effect is withheld alone (its own error scopes); the rest continue.
//! Same pairs, records, images and draws once built; only when they become available changes.
use super::*;
use std::collections::VecDeque;
use std::sync::mpsc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

pub const ENV: &str = "D2R_CAST_STREAM";
/// On unless `D2R_CAST_STREAM=0`.
pub fn enabled() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0")
}

/// One streamed effect: its key, then the pairs first built for it and its records (or why it failed).
pub(super) type Chunk = (String, std::result::Result<Built, String>);

/// The frame side of a streamed build.
pub(crate) struct Stream {
    rx: mpsc::Receiver<Chunk>,
    want: Arc<Mutex<Vec<String>>>,
    /// Effects not arrived yet.
    pending: BTreeSet<String>,
    /// Effects drawn before they arrived: when they were first drawn and how many draws were withheld.
    asked: BTreeMap<String, (std::time::Instant, u64)>,
    /// Arrived effects, records, pairs; failed effects.
    pub(super) got: (usize, usize, usize, usize),
    /// Set when this frame side drops (the particles GPU closed with its
    /// world); the builder stops before its next pair or record instead of building the remaining effects against a
    /// closed world (cold: up to the 39 s of the module note, through a world close and the next open).
    cancel: Arc<AtomicBool>,
}

#[cfg(test)]
impl Stream {
    /// A stream of `pending` whose builder never answers.
    pub(crate) fn of(pending: BTreeSet<String>) -> Self {
        Self::open(pending).0
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if cancel_enabled() {
            self.cancel.store(true, Ordering::Release);
        }
        self.pending.iter().for_each(|k| super::super::cast::late_bind::dropped(k));
    }
}

/// The builder's cancel on close, on unless `D2R_CAST_STREAM_CANCEL=0` (the builder then runs on
/// detached, as before).
pub(super) const CANCEL_ENV: &str = "D2R_CAST_STREAM_CANCEL";
pub(super) fn cancel_enabled() -> bool {
    std::env::var(CANCEL_ENV).map_or(true, |v| v.trim() != "0")
}

/// loadperf Report 88: skip CASC decode-ahead for direct BCn gate textures already resident on
/// `device` via `imageshare` / `keepdev` (eliminates 173 redundant CASC reads per act change).
/// Off: `D2R_CAST_AHEAD_SKIP_LIVE=0`.
pub const CAST_AHEAD_SKIP_LIVE_ENV: &str = "D2R_CAST_AHEAD_SKIP_LIVE";
pub fn cast_ahead_skip_live_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(CAST_AHEAD_SKIP_LIVE_ENV).map_or(true, |v| v.trim() != "0"))
}

/// The gate's textures decoded side by side before the stream (off: `D2R_CAST_DECODE_AHEAD=0`).
pub const DECODE_AHEAD_ENV: &str = "D2R_CAST_DECODE_AHEAD";

fn decode_ahead_on() -> bool {
    std::env::var(DECODE_AHEAD_ENV).map_or(true, |v| v.trim() != "0")
}

/// Starts the streamed builder thread (`effects`, `jobs`, `to_build`, `known` as for [`build_deferred`]).
#[allow(clippy::too_many_arguments)]
pub(super) fn start(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, effects: BTreeMap<String, Arc<ParticleEffect>>, jobs: Vec<((String, usize), usize)>, to_build: BTreeMap<usize, ShaderPair>, known: BTreeMap<usize, ([Vec<BindingManifestEntry>; 2], bool)>, compare: wgpu::CompareFunction, shared: SharedResources, ahead: AheadImages) -> Result<(crate::host_jobs::Job<DeferredOut>, Stream)> {
    let (tx, rx) = mpsc::channel();
    let want = Arc::new(Mutex::new(Vec::new()));
    let pending: BTreeSet<String> = effects.keys().cloned().collect();
    let cancel = Arc::new(AtomicBool::new(false));
    let (dev, q, w, repo, c) = (device.clone(), queue.clone(), want.clone(), repo.to_path_buf(), cancel.clone());
    let job = crate::host_jobs::Builder::new()
        .name("particles-casts".into())
        .spawn(move || build(&dev, &q, &repo, effects, jobs, to_build, BTreeMap::new(), known, compare, shared, ahead, tx, w, c))
        .map_err(|e| bad(format!("cast builder thread: {e}")))?;
    Ok((job, Stream { rx, want, pending, asked: BTreeMap::new(), got: (0, 0, 0, 0), cancel }))
}

/// What a late build prepares on its thread before it streams: the effects, every
/// record's pair, the new pairs to build and the start's pairs it reuses (as [`start`] takes them).
/// A late build's preparation; it is given the stream's cancel flag (set when the particles GPU closes).
pub(super) type LatePrepare = Box<dyn FnOnce(&AtomicBool) -> Result<LateInputs> + Send>;
/// The last map holds the new pairs that are still to translate (`pipes`: translated by the pool in
/// first-use order while the stream runs); a pair is in one of the two maps.
pub(super) type LateInputs = (BTreeMap<String, Arc<ParticleEffect>>, Vec<((String, usize), usize)>, BTreeMap<usize, ShaderPair>, BTreeMap<usize, ([Vec<BindingManifestEntry>; 2], bool)>, BTreeMap<usize, super::pipes::Later>);

/// clientsorc (root 2026-11-28, live run 21: casts in the first ~40 s after a join were refused while the late
/// build ran as one block): the castbg / castlate late build streamed as the deferred build is. `prepare`
/// runs first on the builder thread (the castbg priority and the late pair translation), then the same per-effect
/// stream: start classes first, a drawn effect first, the frame never waits. `keys`: the late effects.
#[allow(clippy::too_many_arguments)]
pub(super) fn start_late(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, keys: BTreeSet<String>, prepare: LatePrepare, compare: wgpu::CompareFunction, shared: SharedResources) -> Result<(crate::host_jobs::Job<DeferredOut>, Stream)> {
    let (tx, rx) = mpsc::channel();
    let want = Arc::new(Mutex::new(Vec::new()));
    let cancel = Arc::new(AtomicBool::new(false));
    let (dev, q, w, repo, c) = (device.clone(), queue.clone(), want.clone(), repo.to_path_buf(), cancel.clone());
    let job = crate::host_jobs::Builder::new()
        .name("particles-late".into())
        .spawn(move || {
            let (effects, jobs, to_build, known, later) = prepare(&c).map_err(|e| e.to_string())?;
            build(&dev, &q, &repo, effects, jobs, to_build, later, known, compare, shared, AheadImages::new(), tx, w, c)
        })
        .map_err(|e| bad(format!("late cast builder thread: {e}")))?;
    Ok((job, Stream { rx, want, pending: keys, asked: BTreeMap::new(), got: (0, 0, 0, 0), cancel }))
}

/// Resolve every recorded path before checking the resident image cache.
pub(super) fn read_ahead_slots<'a>(
    tpl: &'a super::super::DirectTemplate,
    paths: &'a [std::path::PathBuf],
) -> impl Iterator<Item = (&'a std::path::PathBuf, super::super::DirectTexMode)> {
    paths.iter().enumerate().map(move |(slot, path)| (path, tpl.texture_mode(slot)))
}

/// The textures of `effects` read and decoded side by side, for a build that uses them one at a time.
pub(super) fn read_ahead(device: &wgpu::Device, effects: &[&Arc<ParticleEffect>], shared: &SharedResources, laps: &mut GpuTimings, cancel: &AtomicBool) -> AheadImages {
    let mut ahead = AheadImages::new();
    if !decode_ahead_on() {
        return ahead;
    }
    let stage_start = std::time::Instant::now();
    // loadperf direct PVM: parallel CASC read + BCn header parse for direct gate textures
    // (deduplicated by CASC MD5 content key so identical textures at different paths read/upload once).
    let live_on_device = if cast_ahead_skip_live_on() {
        super::imageshare::live_keys_on(device)
    } else {
        std::collections::HashSet::new()
    };
    let mut seen_bcn: BTreeSet<(String, u8)> = BTreeSet::new();
    let mut bcn_jobs: Vec<(String, String, super::super::DirectTexMode, u8, std::path::PathBuf)> = Vec::new();
    for e in effects {
        let Some(direct) = &e.direct_pvm else { continue };
        for (r, paths) in e.textures.iter().enumerate() {
            let Some(tpl) = direct.templates.get(r) else { continue };
            for (p, mode) in read_ahead_slots(tpl, paths) {
                let rel = p.to_string_lossy().replace('\\', "/");
                let tag = super::direct_tex_mode_tag(mode);
                let dedup_id = super::direct_bcn_identity(&rel);
                let cache_key = format!("casc-bcn:{tag}:{dedup_id}");
                if !shared.images.contains_key(&cache_key)
                    && !live_on_device.contains(&cache_key)
                    && seen_bcn.insert((dedup_id.clone(), tag))
                {
                    bcn_jobs.push((dedup_id, rel, mode, tag, direct.legacy.clone()));
                }
            }
        }
    }
    if !bcn_jobs.is_empty() {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8).min(bcn_jobs.len()).max(1);
        let next = std::sync::atomic::AtomicUsize::new(0);
        let done = std::sync::Mutex::new(std::collections::HashMap::with_capacity(bcn_jobs.len()));
        std::thread::scope(|sc| {
            for _ in 0..threads {
                sc.spawn(|| loop {
                    if d2r_assets::stop::requested() || cancel.load(Ordering::Acquire) {
                        break;
                    }
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((dedup_id, rel, mode, tag, legacy)) = bcn_jobs.get(i) else { break };
                    let Ok(bytes) = d2r_assets::gamefiles::read_under(legacy, rel) else { continue };
                    let Ok(parsed) = crate::prepared::packaging::direct::parse_particle_texture(&bytes, *mode) else { continue };
                    done.lock().unwrap_or_else(|p| p.into_inner()).insert((dedup_id.clone(), *tag), parsed);
                });
            }
        });
        laps.ahead_bcn = done.into_inner().unwrap_or_else(|p| p.into_inner());
        println!("906 cast stream ahead: {} of {} direct BCn gate textures read from CASC side by side in {:.0} ms ({DECODE_AHEAD_ENV}=0: on demand)", laps.ahead_bcn.len(), bcn_jobs.len(), stage_start.elapsed().as_secs_f64() * 1e3);
    }
    let mut seen = BTreeSet::new();
    let paths: Vec<&std::path::PathBuf> = effects
        .iter()
        .filter(|e| e.direct_pvm.is_none())
        .flat_map(|e| e.textures.iter().flatten())
        .filter(|p| p.extension().is_none_or(|x| x != "texture") && seen.insert(p.as_os_str()) && !super::pathkey::seen(p))
        .collect();
    if !paths.is_empty() {
        let known_hashes: std::collections::HashSet<String> = shared.images.keys().cloned().collect();
        ahead = super::decode_paths_parallel(&paths, &known_hashes);
        println!(
            "906 cast stream ahead: {} of {} gate textures read ({} decoded, {} skipped known/dup) side by side in {:.0} ms ({DECODE_AHEAD_ENV}=0: one at a time on the stream thread)",
            ahead.len(),
            paths.len(),
            ahead.decoded_len(),
            ahead.len().saturating_sub(ahead.decoded_len()),
            stage_start.elapsed().as_secs_f64() * 1e3
        );
    }
    ahead
}

/// What one effect's build gives: its new pairs and its records.
pub(super) type Built = (Vec<(usize, ShaderPairGpu)>, Vec<((String, usize), RecordGpu)>);

/// One effect (`jobs`: its records and their pairs) under its own error scopes; also its ms in pipelines and in records.
/// A failed effect leaves its new pairs in `spare`, for the next effect that uses them.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_effect(device: &wgpu::Device, queue: &wgpu::Queue, compare: wgpu::CompareFunction, key: &str, effect: &ParticleEffect, jobs: &[(usize, usize)], bind: &mut BTreeMap<usize, ([Vec<BindingManifestEntry>; 2], bool)>, mut pool: Option<&mut super::pipes::Pool>, to_build: &mut BTreeMap<usize, ShaderPair>, later: &mut BTreeMap<usize, super::pipes::Later>, spare: &mut BTreeMap<usize, ShaderPairGpu>, shared: &mut SharedResources, ahead: &mut AheadImages, laps: &mut GpuTimings, cancel: &AtomicBool) -> (std::result::Result<Built, String>, (f64, f64)) {
    let scopes = [device.push_error_scope(wgpu::ErrorFilter::Validation), device.push_error_scope(wgpu::ErrorFilter::OutOfMemory), device.push_error_scope(wgpu::ErrorFilter::Internal)];
    let mut split = (0.0f64, 0.0f64); // spawn: pipelines ms, records ms
    let mut built = Vec::new();
    let r = (|| -> Result<_> {
        let p0 = std::time::Instant::now();
        for &(_, i) in jobs {
            if cancel.load(Ordering::Acquire) {
                return Err(bad("cancelled: the particles GPU closed"));
            }
            // pipes: a worker's pair, else built here as before
            let g = match (spare.remove(&i), pool.as_deref_mut()) {
                (Some(g), _) => Some(g),
                (None, Some(pool)) => pool.take(device, compare, i, laps).transpose()?,
                (None, None) => match (to_build.remove(&i), later.remove(&i)) {
                    (Some(p), _) => Some(pair_gpu(device, &p, compare, laps)?),
                    (None, Some(translate)) => Some(pair_gpu(device, &translate()?, compare, laps)?),
                    (None, None) => None,
                },
            };
            if let Some(g) = g {
                bind.insert(i, (g.bindings.clone(), g.lit));
                built.push((i, g));
            }
        }
        split.0 = p0.elapsed().as_secs_f64() * 1e3;
        let r0 = std::time::Instant::now();
        let mut records = Vec::new();
        for &(r, i) in jobs {
            if cancel.load(Ordering::Acquire) {
                return Err(bad("cancelled: the particles GPU closed"));
            }
            let (b, lit) = bind.get(&i).ok_or_else(|| bad("cast record pair absent (its effect's build failed)"))?;
            records.push(((key.to_owned(), r), record_gpu(device, queue, effect, r, i, b, *lit, shared, ahead, laps)?));
        }
        split.1 = r0.elapsed().as_secs_f64() * 1e3;
        Ok(records)
    })();
    let errors = scopes.into_iter().rev().filter_map(|s| crate::map_terrain::pollster_block(s.pop())).map(|e| e.to_string()).collect::<Vec<_>>();
    let r = match r {
        Ok(records) if errors.is_empty() => Ok((built, records)),
        r => {
            built.iter().for_each(|(i, _)| _ = bind.remove(i));
            if errors.is_empty() {
                spare.extend(built);
            }
            Err(match r {
                Err(e) => format!("{e}; GPU scope cleanup={errors:?}"),
                Ok(_) => format!("GPU preparation errors: {errors:?}"),
            })
        }
    };
    (r, split)
}

#[allow(clippy::too_many_arguments)]
fn build(device: &wgpu::Device, queue: &wgpu::Queue, repo: &Path, effects: BTreeMap<String, Arc<ParticleEffect>>, jobs: Vec<((String, usize), usize)>, mut to_build: BTreeMap<usize, ShaderPair>, mut later: BTreeMap<usize, super::pipes::Later>, known: BTreeMap<usize, ([Vec<BindingManifestEntry>; 2], bool)>, compare: wgpu::CompareFunction, mut shared: SharedResources, mut ahead: AheadImages, tx: mpsc::Sender<Chunk>, want: Arc<Mutex<Vec<String>>>, cancel: Arc<AtomicBool>) -> DeferredOut {
    let t = std::time::Instant::now();
    let n0 = shared.images.len();
    // The late stream shares and keeps its images on a kept device.
    let keep = super::super::castspawn::keep_device_on();
    let before: BTreeSet<String> = shared.images.keys().cloned().collect();
    super::imageshare::late_share(keep);
    let mut by_key: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
    for ((k, r), i) in jobs {
        by_key.entry(k).or_default().push((r, i));
    }
    let (mut order, why, sizes) = super::classpre::order(repo, &by_key.keys().cloned().collect());
    println!("906 cast stream: {} cast effects built one at a time on their thread, {why}; a drawn effect goes first and the frame does not wait ({ENV}=0: one build, a draw before it waits)", by_key.len());
    // spawn: the group of every effect (own or start class, shared, rest), its cost, and the loading-screen gate
    // (the first two groups).
    let rank: BTreeMap<String, usize> = order.iter().enumerate().map(|(i, k)| (k.clone(), usize::from(i >= sizes[0]) + usize::from(i >= sizes[0] + sizes[1]))).collect();
    let mut gate: BTreeSet<String> = order.iter().take(sizes[0] + sizes[1]).cloned().collect();
    // first: the own class's first part of a phased load builds its effects outside the gate (the rest's stream,
    // with the shared group, opens it).
    let part = super::super::castspawn::take_first_part();
    let gating = if part.is_some() { None } else { super::super::castspawn::stream_begin(gate.len()) };
    let expected_first = by_key.len();
    let expected_gate = gate.len();
    let mut sent = 0;
    let mut opened = gating.is_none();
    // spawn timing: the own class group (the first `sizes[0]` keys) arrived.
    let mut own_left: BTreeSet<String> = order.iter().take(sizes[0]).cloned().collect();
    if let Some(era) = gating.filter(|_| own_left.is_empty()) {
        super::super::castspawn::stream_own(era);
    }
    let mut groups = [Group::default(); 3];
    // spawn: the device's allocator total (wgpu allocator report; the whole device, so concurrent allocations of
    // other owners count too) at the stream start, at the gate and at the end.
    let allocated = || device.generate_allocator_report().map(|r| r.total_allocated_bytes);
    let a0 = allocated();
    let grew = |a: Option<u64>| match (a0, a) {
        (Some(a0), Some(a)) => format!("device allocations {:+.1} MiB since the stream start ({:.2} GiB now; whole device)", (a as f64 - a0 as f64) / 1048576.0, a as f64 / 1073741824.0),
        _ => "device allocator report unavailable".into(),
    };
    let mut order: VecDeque<String> = order.drain(..).collect();
    // pipes: the new pairs on worker threads, in the stream's first-use order.
    let pipeline_threads = super::pipes::pipeline_threads();
    let mut pool = (pipeline_threads > 0 && !(to_build.is_empty() && later.is_empty())).then(|| {
        let first: Vec<usize> = order.iter().filter_map(|k| by_key.get(k)).flatten().map(|&(_, i)| i).collect();
        super::pipes::Pool::start(device, compare, first, std::mem::take(&mut to_build), std::mem::take(&mut later), opened, pipeline_threads, cancel.clone())
    });
    let mut laps = GpuTimings::default();
    let mut bind = known;
    let mut spare = BTreeMap::new();
    let cancelled = || cancel.load(Ordering::Acquire);
    // The PNG textures of the gate's effects (own class and shared) read and decoded on up to 8
    // threads before the stream uses them one at a time (build 8: 385 files, read and decode about 1 s of a 1.7 s
    // gate on this one thread). Paths read before in this process are found by their key and skipped here.
    let mut ahead_left = false;
    if ahead.is_empty() && !gate.is_empty() {
        ahead = read_ahead(device, &gate.iter().filter_map(|k| effects.get(k)).collect::<Vec<_>>(), &shared, &mut laps, &cancel);
        ahead_left = !ahead.is_empty();
    }
    loop {
        if d2r_assets::stop::requested() || cancelled() {
            break;
        }
        let asked: Vec<String> = std::mem::take(&mut *want.lock().unwrap_or_else(|p| p.into_inner()));
        let key = asked.into_iter().rev().find(|k| by_key.contains_key(k)).or_else(|| order.pop_front());
        let Some(key) = key else { break };
        let Some(jobs) = by_key.remove(&key) else { continue };
        let (k0, b0, i0) = (std::time::Instant::now(), bytes(&shared), shared.images.len());
        let (r, split) = build_effect(device, queue, compare, &key, &effects[&key], &jobs, &mut bind, pool.as_mut(), &mut to_build, &mut later, &mut spare, &mut shared, &mut ahead, &mut laps, &cancel);
        let g = &mut groups[rank.get(&key).copied().unwrap_or(2)];
        let b1 = bytes(&shared);
        g.effects += 1;
        g.ms += k0.elapsed().as_secs_f64() * 1e3;
        g.pipe_ms += split.0;
        g.record_ms += split.1;
        g.images += shared.images.len().saturating_sub(i0);
        g.image_bytes += b1.0.saturating_sub(b0.0);
        g.geometry_bytes += b1.1.saturating_sub(b0.1);
        if let Ok((pairs, records)) = &r {
            g.pipelines += pairs.len();
            g.records += records.len();
        } else {
            g.failed += 1;
        }
        let in_gate = gate.remove(&key);
        let own_done = own_left.remove(&key) && own_left.is_empty();
        if cancelled() || tx.send((key, r)).is_err() {
            break; // the particles GPU closed
        }
        sent += 1;
        if let Some(era) = gating.filter(|_| in_gate) {
            super::super::castspawn::stream_step(era);
        }
        if let Some(era) = gating.filter(|_| own_done) {
            super::super::castspawn::stream_own(era);
        }
        if !opened && gate.is_empty() {
            opened = true;
            if let Some(pool) = pool.as_ref() {
                pool.calm(); // The loading screen no longer waits for translations
            }
            println!("906 cast stream spawn: own class and shared effects built {:.0} ms after the stream start: {}; {}; {}", t.elapsed().as_secs_f64() * 1e3, groups[0].line("own class"), groups[1].line("shared"), grew(allocated()));
            if let Some(era) = gating {
                let delivered = crate::host_jobs::entry::delivered(
                    expected_gate, groups[0].effects + groups[1].effects, groups[0].failed + groups[1].failed,
                );
                super::super::castspawn::delivered_open(era, "the hero's class and the shared effects are built", delivered);
            }
            super::super::castbg::background_thread(); // the rest at the castbg priority (normal by default)
            if std::mem::take(&mut ahead_left) {
                ahead.clear(); // A decode made ahead that no gate record took (a stored image went first)
            }
            laps.ahead_bcn.clear();
        }
    }
    if let Some(era) = gating.filter(|_| !opened) {
        super::super::castspawn::stream_open(era, "the effect stream ended");
    }
    if let Some(pool) = pool.take() {
        println!("{}", pool.finish());
    }
    let all = groups.iter().fold(Group::default(), |a, g| a.add(g));
    println!("906 cast stream groups: {}; {}; {}; all {} (images and geometry: bytes created by this stream; pipelines: shader pairs built); {}", groups[0].line("own class"), groups[1].line("shared"), groups[2].line("rest"), all.line("effects"), grew(allocated()));
    if cancelled() {
        println!("906 cast stream: cancelled after {:.0} ms (the particles GPU closed; {} effects not built)", t.elapsed().as_secs_f64() * 1e3, by_key.len());
    }
    if keep && !cancelled() {
        let kept: Vec<_> = shared.images.iter().filter(|(k, _)| !before.contains(*k)).map(|(_, i)| i.clone()).collect();
        println!("906 cast stream keepdev: {} images of this stream kept on the device for the next world, {} reused from the earlier world ({}=0: none)", kept.len(), laps.shared, super::super::castspawn::KEEP_DEVICE_ENV);
        super::imageshare::keep(device,kept);
    }
    super::imageshare::late_share(false);
    if laps.bcn_dedup > 0 {
        println!("906 cast stream bcn_dedup: {} duplicate direct BCn texture paths deduplicated by CASC content key ({}=0: off)", laps.bcn_dedup, super::BCN_DEDUP_ENV);
    }
    println!("906 cast stream laps: texture read {:.0}, decode {:.0}, create+upload {:.0}, geometry {:.0}, validate {:.0}, modules {:.0}, pipelines {:.0} ms; {} images reused, {} ahead, {} record textures found by path without a read, {} files read and hashed in {:.0} ms ({}=0: read each; cancelled {})", laps.read, laps.decode, laps.upload, laps.geometry, laps.validate, laps.modules, laps.pipelines, laps.shared, laps.ahead_used, laps.pathkey, laps.fresh.0, laps.fresh.1, super::pathkey::ENV, cancelled());
    if let Some(era) = gating {
        super::super::castspawn::stream_end(era, by_key.len());
    }
    if let Some(era) = part.filter(|_| by_key.is_empty() && !cancelled()) {
        if crate::host_jobs::entry::delivered(expected_first, sent, groups.iter().map(|g| g.failed).sum())
            && let Some(entry) = crate::host_jobs::entry() {
            entry.first_delivered(era);
        }
        println!("906 cast stream first: the own class's first part built in {:.0} ms; the rest's stream opens the loading screen", t.elapsed().as_secs_f64() * 1e3);
        super::super::castspawn::stream_own(era);
    }
    Ok((Vec::new(), BTreeMap::new(), (shared.images.len() - n0).saturating_sub(laps.shared), t.elapsed().as_secs_f64() * 1e3, shared))
}

/// spawn: what one stream group cost.
#[derive(Clone, Copy, Default)]
struct Group {
    effects: usize,
    failed: usize,
    ms: f64,
    /// Of `ms`: the shader pairs (pipelines) and the records (images, geometry, bind groups).
    pipe_ms: f64,
    record_ms: f64,
    pipelines: usize,
    records: usize,
    images: usize,
    image_bytes: u64,
    geometry_bytes: u64,
}
impl Group {
    fn line(&self, what: &str) -> String {
        let mib = |b: u64| b as f64 / (1024.0 * 1024.0);
        format!("{what} {} effects ({} failed) in {:.0} ms (pipelines {:.0}, records {:.0}), {} pipelines, {} records, {} images {:.1} MiB, geometry {:.2} MiB", self.effects, self.failed, self.ms, self.pipe_ms, self.record_ms, self.pipelines, self.records, self.images, mib(self.image_bytes), mib(self.geometry_bytes))
    }
    fn add(mut self, o: &Self) -> Self {
        self.effects += o.effects;
        self.failed += o.failed;
        self.ms += o.ms;
        self.pipe_ms += o.pipe_ms;
        self.record_ms += o.record_ms;
        self.pipelines += o.pipelines;
        self.records += o.records;
        self.images += o.images;
        self.image_bytes += o.image_bytes;
        self.geometry_bytes += o.geometry_bytes;
        self
    }
}

/// spawn: the bytes of the shared images and of the shared geometry buffers (`SharedResources::payload_bytes`).
fn bytes(shared: &SharedResources) -> (u64, u64) {
    let geometry: u64 = shared.geometry.values().map(|(v, i)| v.size() + i.size()).sum();
    (shared.payload_bytes().saturating_sub(geometry), geometry)
}

impl Stream {
    /// The frame side for a builder of `pending`, and what that builder gets.
    pub(super) fn open(pending: BTreeSet<String>) -> (Self, mpsc::Sender<Chunk>, Arc<AtomicBool>) {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        (Self { rx, want: Default::default(), pending, asked: BTreeMap::new(), got: (0, 0, 0, 0), cancel: cancel.clone() }, tx, cancel)
    }

    /// True while `key` has not arrived (it is drawn now: it goes first; the draw is withheld, not waited for).
    pub(super) fn ask(&mut self, key: &str) -> bool {
        if !self.pending.contains(key) {
            return false;
        }
        let e = self.asked.entry(key.to_string()).or_insert_with(|| {
            self.want.lock().unwrap_or_else(|p| p.into_inner()).push(key.to_string());
            (std::time::Instant::now(), 0)
        });
        e.1 += 1;
        true
    }

    /// The builder ended: an effect it did not send has no records to wait for, or its build `failed`.
    pub(super) fn settle_rest(&mut self, failed: bool) {
        for key in std::mem::take(&mut self.pending) {
            if failed {
                super::super::cast::late_bind::gpu_failed(&key);
            } else {
                super::super::cast::late_bind::settled(&key);
            }
        }
    }

    /// The effects that arrived since the last call (non-blocking).
    pub(super) fn take(&mut self) -> Vec<Chunk> {
        let mut out = Vec::new();
        while let Ok(c) = self.rx.try_recv() {
            self.pending.remove(&c.0);
            match &c.1 {
                Ok((pairs, records)) => {
                    super::super::cast::late_bind::settled(&c.0);
                    self.got.0 += 1;
                    self.got.1 += records.len();
                    self.got.2 += pairs.len();
                    if let Some((t, n)) = self.asked.remove(&c.0) {
                        println!("906 particles: cast effect {} arrived {:.0} ms after its first draw (cast stream: no frame waited; {n} draws withheld until now)", c.0, t.elapsed().as_secs_f64() * 1e3);
                    }
                }
                Err(e) => {
                    self.got.3 += 1;
                    self.asked.remove(&c.0);
                    super::super::cast::late_bind::gpu_failed(&c.0);
                    println!("906 particles: cast effect {} WITHHELD (cast stream: its build failed: {e}); its draws count as withheld", c.0);
                }
            }
            out.push(c);
        }
        out
    }
}

#[cfg(test)]
mod cast_ahead_skip_tests {
    use super::*;

    #[test]
    fn cast_ahead_skip_live_gate() {
        assert_eq!(CAST_AHEAD_SKIP_LIVE_ENV, "D2R_CAST_AHEAD_SKIP_LIVE");
        assert!(cast_ahead_skip_live_on());
    }
}
