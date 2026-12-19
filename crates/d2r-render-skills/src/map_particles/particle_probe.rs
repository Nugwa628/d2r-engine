//! Probe-backed reference simulation for map-placed effects (887 milestone 2c/3, 887b).
//!
//! REFERENCE TESTS ONLY (`#[cfg(test)]`): the product streams the native in-engine runtime
//! (`native_particles`, `ParticleStreamer::attach_native`). This module keeps the external `particle_probe`/`probe_b`
//! lockstep path (one probe process per resident instance, bounded ring, recorded prefix
//! re-verification) as an independent reference for the native runtime; it needs the private
//! probe executable (D2R_PARTICLE_PROBE_EXE) and is never compiled into the product host.
use super::live_particles::*;
use super::*;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
/// 878b integration: the private particle_probe executable is a run input (D2R_PARTICLE_PROBE_EXE), not embedded.
pub const PROBE_ENV: &str = "D2R_PARTICLE_PROBE_EXE";
pub const PROBE_FLAGS: [(&str, &str); 11] = [
    ("D2R_SOURCE_COMPAT", "1"), ("D2R_SOURCE_INTEGER_DEFAULTS", "1"), ("D2R_SOURCE_EVENT_INDEX", "1"), ("D2R_DUMP_PROGRAMS", "1"), ("D2R_SOURCE_TURBULENCE", "1"),
    ("D2R_SOURCE_BOOL_INT_MASK", "1"), ("D2R_SOURCE_SCALAR_NOISE", "1"), ("D2R_EFFECT_DT_HOST", "1"), ("D2R_SOURCE_LINEAR_F1", "1"), ("D2R_SOURCE_LINEAR_F3", "1"), ("D2R_EFFECT_ORIENTATION_HOST", "1"),
];

// ------------------------------------------------ hooks for lane 887r ----
/// Extra probe inputs that seed one instance (887r hook). The probe's host
/// inputs are environment variables read before tick 0.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct ProbeSeed {
    /// Evidence label (reported verbatim).
    pub label: String,
    pub env: Vec<(String, String)>,
}
/// Per-instance seed source (887r hook). `None` = the probe's fixed seed, i.e.
/// exactly the recorded programs (the instance then shares the recorded prefix).
/// A seeded instance draws only its own live frames (no shared prefix).
pub trait SeedSource: Send + Sync {
    fn seed(&self, instance: &ParticleInstance) -> Option<ProbeSeed>;
    fn label(&self) -> String;
}
/// Default: the probe fixed seed (native per-instance seed rule UNRESOLVED).
pub struct ProbeFixedSeed;
impl SeedSource for ProbeFixedSeed {
    fn seed(&self, _: &ParticleInstance) -> Option<ProbeSeed> {
        None
    }
    fn label(&self) -> String {
        "probe fixed seed (EffectId 1, as recorded); native per-instance seed UNRESOLVED (887r)".into()
    }
}
impl SeedSource for PlacementSeed {
    fn seed(&self, instance: &ParticleInstance) -> Option<ProbeSeed> {
        let w = Self::word(instance);
        Some(ProbeSeed { label: format!("host-policy root word {w:#010x}"), env: vec![("D2R_NATIVE_SEED".into(), "1".into()), ("D2R_ROOT_WORD".into(), w.to_string())] })
    }
    fn label(&self) -> String {
        "HOST POLICY root word = FNV-1a32(source#entity@x,z) per instance (native root provider UNRESOLVED, 887r A.3); native child rule parentWord+RandomSeedModifier+111 (887r A.1)".into()
    }
}
/// Prewarm step (887r hook): original simulation ticks run before the instance's
/// displayed age 0 (displayed age a shows simulation frame a + ticks).
pub trait Prewarm: Send + Sync {
    fn ticks(&self, effect: &ParticleEffect) -> usize;
    fn label(&self) -> String;
}
/// Default and 887r result: no prewarm. The placed effects serialize no EnablePrewarm/PrewarmTime
/// (defaults false / 0; 887r B.1), so the original starts them at age 0.
pub struct NoPrewarm;
impl Prewarm for NoPrewarm {
    fn ticks(&self, _: &ParticleEffect) -> usize {
        0
    }
    fn label(&self) -> String {
        "none: EnablePrewarm false / PrewarmTime 0 for the placed effects (887r B.1 STATIC + data); sub-steps per 887r B.2 (n = 1 at 60 Hz)".into()
    }
}

// ------------------------------------------- per-instance simulations ----
/// Live simulation configuration (attached with `ParticleStreamer::attach_live`).
#[derive(Clone)]
pub struct LiveConfig {
    pub probe: PathBuf,
    /// `<repo>/.local/extracted` (original containers by effect key).
    pub extracted: PathBuf,
    /// Per-instance scratch root (one small capture file per running instance).
    pub work: PathBuf,
    /// Frames simulated ahead of the displayed frame (ring bound).
    pub lookahead: usize,
    pub seeds: Arc<dyn SeedSource>,
    pub prewarm: Arc<dyn Prewarm>,
}
impl LiveConfig {
    /// Probe from D2R_PARTICLE_PROBE_EXE, containers under `<repo>/.local/extracted`, fixed seed, no prewarm.
    pub fn from_env(repo: &Path, work: PathBuf) -> Result<Self> {
        let probe = std::env::var(PROBE_ENV).map(PathBuf::from).map_err(|_| bad("D2R_PARTICLE_PROBE_EXE (probe executable) not set"))?;
        need(probe.is_file(), "D2R_PARTICLE_PROBE_EXE is not a file")?;
        Ok(Self { probe, extracted: d2r_assets::gamefiles::root_or(repo.join(".local/extracted")), work, lookahead: 8, seeds: Arc::new(PlacementSeed), prewarm: Arc::new(NoPrewarm) })
    }
}
#[derive(Default, Debug, serde::Serialize, Clone)]
pub struct ParticleInstanceStats {
    pub frames: usize,
    pub verified_prefix: usize,
    pub ticks: u64,
    pub tick_ms_total: f64,
    pub startup_ms: Option<f64>,
    pub ring_max: usize,
    pub error: Option<String>,
}
/// Frames of one instance (one `ParticleFrame` per record), keyed by simulation frame.
#[derive(Default)]
struct FrameRing {
    base: usize,
    frames: std::collections::VecDeque<Vec<ParticleFrame>>,
}
struct SharedResources {
    demand: AtomicUsize,
    floor: AtomicUsize,
    stop: AtomicBool,
    ring: std::sync::Mutex<FrameRing>,
    stats: std::sync::Mutex<ParticleInstanceStats>,
}
/// One running original simulation of one resident instance (particle_probe process).
pub struct InstanceSim {
    pub serial: u64,
    pub prewarm: usize,
    pub shared_prefix: bool,
    recorded: usize,
    lookahead: usize,
    shared: Arc<SharedResources>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl InstanceSim {
    fn start(cfg: &LiveConfig, instance: &ParticleInstance, effect: Arc<ParticleEffect>) -> Result<Self> {
        let mut seed = cfg.seeds.seed(instance);
        // Original host functions (probe_b D2R_HOST; byte-neutral for effects that never call them),
        // per-instance EffectID (light-pool equality only) and, for object effects, the owner inputs.
        let mut env = seed.as_ref().map(|s| s.env.clone()).unwrap_or_default();
        env.push(("D2R_HOST".into(), "1".into()));
        env.push(("D2R_EFFECT_ID".into(), (instance.serial as u32 & 0x7fff_ffff).to_string()));
        if let Some(o) = &instance.owner {
            env.push(("D2R_OWNER".into(), format!("{},{},{},{}", o.q[0], o.q[1], o.q[2], o.q[3])));
            env.push(("D2R_OBJECT_STATE".into(), o.state.to_string()));
        }
        let shared_prefix = seed.is_none();
        seed = Some(ProbeSeed { label: seed.map(|s| s.label).unwrap_or_default(), env });
        let prewarm = cfg.prewarm.ticks(&effect);
        let recorded = effect.records[0].frames;
        let shared = Arc::new(SharedResources { demand: AtomicUsize::new(prewarm + cfg.lookahead + 1), floor: AtomicUsize::new(prewarm), stop: AtomicBool::new(false), ring: Default::default(), stats: Default::default() });
        let stem = instance.key.rsplit('/').next().unwrap_or("effect").trim_end_matches(".particles").to_owned();
        let work = cfg.work.join(format!("{:05}-{stem}", instance.serial));
        let (probe, source, sh) = (cfg.probe.clone(), d2r_assets::gamefiles::locate(&cfg.extracted, &instance.key), shared.clone());
        let thread = std::thread::Builder::new()
            .name(format!("live #{}", instance.serial))
            .spawn(move || {
                let mut child = None;
                let r = pump(&probe, &source, &work, seed.as_ref(), &effect, shared_prefix, &sh, &mut child);
                if let Some(mut c) = child {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                let _ = std::fs::remove_dir_all(&work);
                if let Err(e) = r {
                    sh.stats.lock().unwrap().error = Some(e.to_string());
                }
            })
            .map_err(|e| bad(e.to_string()))?;
        Ok(Self { serial: instance.serial, prewarm, shared_prefix, recorded, lookahead: cfg.lookahead, shared, thread: Some(thread) })
    }
    /// Sources of every record at simulation frame `f`; publishes the renderer's demand.
    pub fn view(&self, f: usize, records: usize) -> Vec<ParticleSource> {
        self.shared.floor.store(f, Ordering::Release);
        self.shared.demand.store(f + self.lookahead + 1, Ordering::Release);
        if self.shared_prefix && f < self.recorded {
            return (0..records).map(|_| ParticleSource::Recorded(f)).collect();
        }
        let ring = self.shared.ring.lock().unwrap();
        let newest = (ring.base + ring.frames.len()).checked_sub(1).filter(|_| !ring.frames.is_empty());
        match newest {
            Some(n) if f >= ring.base => {
                let at = f.min(n);
                ring.frames[at - ring.base].iter().map(|fr| ParticleSource::Live { frame: Arc::new(fr.clone()), hold: at < f }).collect()
            }
            _ if self.shared_prefix => (0..records).map(|_| ParticleSource::Recorded(self.recorded - 1)).collect(),
            _ => (0..records).map(|_| ParticleSource::Pending).collect(),
        }
    }
    pub fn stats(&self) -> ParticleInstanceStats {
        self.shared.stats.lock().unwrap().clone()
    }
    fn finished(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }
}
impl Drop for InstanceSim {
    /// Stop without blocking the frame thread; `LiveSet` joins retired workers.
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
    }
}
#[allow(clippy::too_many_arguments)]
fn pump(probe: &Path, source: &Path, work: &Path, seed: Option<&ProbeSeed>, effect: &ParticleEffect, shared_prefix: bool, sh: &SharedResources, child_out: &mut Option<std::process::Child>) -> Result<()> {
    let t_start = std::time::Instant::now();
    std::fs::create_dir_all(work)?;
    let capture = work.join("live.txt.jsonl");
    let _ = std::fs::remove_file(&capture);
    let mut cmd = std::process::Command::new(probe);
    for (k, _) in std::env::vars().filter(|(k, _)| k.starts_with("D2R_")) {
        cmd.env_remove(k);
    }
    cmd.envs(PROBE_FLAGS).env("D2R_LIVE_PARTICLES", "1").arg(source).arg(work.join("live.txt")).args(["--capture-audit", "2000000000", "256"]);
    if let Some(s) = seed {
        cmd.envs(s.env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    }
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000 | 0x0000_4000); // CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS
    }
    let child = child_out.insert(cmd.spawn().map_err(|e| bad(format!("probe spawn: {e}")))?);
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (ack_tx, ack_rx) = std::sync::mpsc::channel::<u64>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(|l| l.ok()) {
            if let Some(n) = line.strip_prefix("LIVE ") {
                if ack_tx.send(n.trim().parse().unwrap_or(u64::MAX)).is_err() {
                    break;
                }
            }
        }
    });
    let mut objects = BTreeMap::new();
    let mut configs: Option<Vec<ConversionConfig>> = None;
    let mut pending = String::new();
    let mut frame_no = 0usize;
    let recorded = effect.records[0].frames;
    loop {
        if sh.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        // Trim frames the renderer can no longer read (keep the newest for holds).
        {
            let floor = sh.floor.load(Ordering::Acquire);
            let mut ring = sh.ring.lock().unwrap();
            while ring.frames.len() > 1 && ring.base < floor {
                ring.frames.pop_front();
                ring.base += 1;
            }
        }
        if frame_no >= sh.demand.load(Ordering::Acquire) {
            std::thread::sleep(std::time::Duration::from_millis(2));
            continue;
        }
        let t0 = std::time::Instant::now();
        stdin.write_all(b"tick\n").map_err(|e| bad(format!("probe stdin: {e}")))?;
        stdin.flush().ok();
        let n = ack_rx.recv_timeout(std::time::Duration::from_secs(20)).map_err(|_| bad("probe tick acknowledgement timeout"))?;
        need(n as usize == frame_no, "probe tick order")?;
        // particle_probe truncates its capture file before every later tick: after each
        // acknowledgement the file holds exactly the new rows (plus the model rows once).
        let mut chunk = String::new();
        std::fs::File::open(&capture)?.read_to_string(&mut chunk)?;
        need(chunk.ends_with('\n') || chunk.is_empty(), "probe flushed whole rows")?;
        pending.push_str(&chunk);
        while let Some(nl) = pending.find('\n') {
            let line: String = pending.drain(..=nl).collect();
            let row: Value = serde_json::from_str(line.trim_end()).map_err(bad)?;
            match row["kind"].as_str() {
                Some("object") => object_row(&row, &mut objects),
                Some("frame") => {
                    if configs.is_none() {
                        configs = Some(live_configs(&objects, &row, effect)?);
                    }
                    let fno = row["frame"].as_u64().unwrap_or(u64::MAX) as usize;
                    need(fno == frame_no, "capture frame order")?;
                    let mut out = Vec::with_capacity(effect.records.len());
                    for (rec, c) in effect.records.iter().zip(configs.as_ref().unwrap()) {
                        let (sample, side) = convert(c, &row)?;
                        if shared_prefix && fno < recorded {
                            // Recorded prefix: the live original frames must reproduce it.
                            let old = rec.store.frame(fno)?;
                            need(old.sample[..] == sample[..] && side.iter().all(|(n, b)| old.side.get(n).is_some_and(|o| o[..] == b[..])), &format!("live frame {fno} differs from the recorded original"))?;
                            continue;
                        }
                        // Live atlas tiles (seed dependent) reach the draw through a per-slot VB (particle_gpu).
                        need(rec.files.contains_key("atlas.d12") == side.iter().any(|(n, _)| *n == "atlas.d12"), "live atlas sidecar layout")?;
                        out.push(ParticleFrame { sample: sample[..].try_into().map_err(bad)?, side: shared_side(side) });
                    }
                    if out.len() == effect.records.len() {
                        let mut ring = sh.ring.lock().unwrap();
                        if ring.frames.is_empty() {
                            ring.base = fno;
                        }
                        need(ring.base + ring.frames.len() == fno, "ring order")?;
                        ring.frames.push_back(out);
                        let len = ring.frames.len();
                        drop(ring);
                        let mut g = sh.stats.lock().unwrap();
                        g.ring_max = g.ring_max.max(len);
                    }
                    frame_no += 1;
                    let mut g = sh.stats.lock().unwrap();
                    g.frames = frame_no;
                    if shared_prefix {
                        g.verified_prefix = frame_no.min(recorded);
                    }
                    g.startup_ms.get_or_insert(t_start.elapsed().as_secs_f64() * 1e3);
                }
                _ => {}
            }
        }
        let mut g = sh.stats.lock().unwrap();
        g.ticks += 1;
        g.tick_ms_total += t0.elapsed().as_secs_f64() * 1e3;
    }
}

/// Aggregate statistics of the live simulations of one traversal.
#[derive(Default, Debug, serde::Serialize, Clone)]
pub struct LiveReport {
    pub seed_source: String,
    pub prewarm: String,
    pub lookahead: usize,
    pub started: u64,
    pub stopped: u64,
    pub active: usize,
    pub max_active: usize,
    pub ticks: u64,
    pub tick_ms_total: f64,
    pub frames_simulated: u64,
    pub prefix_verified_instances: u64,
    pub startup_ms_max: f64,
    pub startup_ms_total: f64,
    pub ring_max: usize,
    pub hold_draws: u64,
    pub pending_draws: u64,
    pub errors: Vec<String>,
}
/// The per-instance simulations of a streamer: one particle_probe process per
/// resident instance, started on window residency and stopped on eviction.
pub struct LiveSet {
    pub cfg: LiveConfig,
    pub sims: BTreeMap<u64, InstanceSim>,
    retired: Vec<InstanceSim>,
    report: LiveReport,
}
impl LiveSet {
    pub fn new(cfg: LiveConfig) -> Self {
        let report = LiveReport { seed_source: cfg.seeds.label(), prewarm: cfg.prewarm.label(), lookahead: cfg.lookahead, ..Default::default() };
        Self { cfg, sims: BTreeMap::new(), retired: Vec::new(), report }
    }
    pub fn start(&mut self, instance: &ParticleInstance, effect: Arc<ParticleEffect>) {
        match InstanceSim::start(&self.cfg, instance, effect) {
            Ok(s) => {
                self.sims.insert(instance.serial, s);
                self.report.started += 1;
                self.report.max_active = self.report.max_active.max(self.sims.len());
            }
            Err(e) => self.error(format!("#{} start: {e}", instance.serial)),
        }
    }
    pub fn stop(&mut self, serial: u64) {
        if let Some(s) = self.sims.remove(&serial) {
            s.shared.stop.store(true, Ordering::Release);
            self.retired.push(s);
        }
    }
    fn error(&mut self, e: String) {
        if self.report.errors.len() < 16 {
            self.report.errors.push(e);
        }
    }
    fn fold(&mut self, serial: u64, st: &ParticleInstanceStats, recorded: usize) {
        let r = &mut self.report;
        r.ticks += st.ticks;
        r.tick_ms_total += st.tick_ms_total;
        r.frames_simulated += st.frames as u64;
        r.prefix_verified_instances += (st.verified_prefix >= recorded) as u64;
        r.startup_ms_max = r.startup_ms_max.max(st.startup_ms.unwrap_or(0.));
        r.startup_ms_total += st.startup_ms.unwrap_or(0.);
        r.ring_max = r.ring_max.max(st.ring_max);
        if let Some(e) = &st.error {
            self.error(format!("#{serial}: {e}"));
        }
    }
    /// Join finished retired workers (their processes are already killed and reaped).
    pub fn reap(&mut self) {
        let mut keep = Vec::new();
        for mut s in std::mem::take(&mut self.retired) {
            if s.finished() {
                if let Some(t) = s.thread.take() {
                    let _ = t.join();
                }
                let st = s.stats();
                self.fold(s.serial, &st, s.recorded);
                self.report.stopped += 1;
            } else {
                keep.push(s);
            }
        }
        self.retired = keep;
    }
    pub fn note(&mut self, hold: u64, pending: u64) {
        self.report.hold_draws += hold;
        self.report.pending_draws += pending;
    }
    /// Report including the running instances (their live counters are added, not folded).
    pub fn report(&self) -> LiveReport {
        let mut r = self.report.clone();
        r.active = self.sims.len();
        for s in self.sims.values().chain(&self.retired) {
            let st = s.stats();
            r.ticks += st.ticks;
            r.tick_ms_total += st.tick_ms_total;
            r.frames_simulated += st.frames as u64;
            r.ring_max = r.ring_max.max(st.ring_max);
            if let Some(e) = &st.error {
                if r.errors.len() < 16 {
                    r.errors.push(format!("#{} (running): {e}", s.serial));
                }
            }
        }
        r
    }
    /// particle_probe processes not yet reaped (running or stopping).
    pub fn running(&self) -> usize {
        self.sims.len() + self.retired.len()
    }
    /// Stop every simulation and join every worker (end of traversal).
    pub fn shutdown(&mut self) -> LiveReport {
        let serials: Vec<u64> = self.sims.keys().copied().collect();
        for s in serials {
            self.stop(s);
        }
        for s in &mut self.retired {
            if let Some(t) = s.thread.take() {
                let _ = t.join();
            }
        }
        self.reap();
        self.report()
    }
}
impl Drop for LiveSet {
    fn drop(&mut self) {
        self.shutdown();
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    fn repo() -> PathBuf {
        std::env::var("D2R_ROOT").map(PathBuf::from).unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
    }
    /// Host-policy seeded instances (default config): each instance draws its own live frames from
    /// frame 0 (no shared prefix), distinct instances differ, the same placement is reproducible.
    #[test]
    #[ignore = "runs probe_b (D2R_PARTICLE_PROBE_EXE) live on the CPU over the region-5 placements"]
    fn seeded_instances_draw_own_frames() {
        let bytes = std::fs::read(repo().join(PARTICLE_ASSEMBLY)).unwrap();
        let windows: Vec<WindowKey> = vec![d2r_map::map_vfx::parse_window("224-32").unwrap()];
        let index = d2r_map::map_vfx::WindowVfx::build(&bytes, assembly_anchor(&repo()).unwrap(), &windows).unwrap();
        let catalogue = Arc::new(Catalogue::load(&repo(), &index.effect_keys()).unwrap());
        let work = std::env::temp_dir().join(format!("live-seed-{}", std::process::id()));
        let (view, projection) = (ident(), scale([1. / 4000., 1. / 4000., 1. / 4000.]));
        let mut runs = Vec::new();
        for _ in 0..2 {
            let mut s = ParticleStreamer::new(catalogue.clone(), index.windows.clone()).unwrap();
            s.attach_live(LiveConfig::from_env(&repo(), work.clone()).unwrap());
            let resident: BTreeSet<WindowKey> = windows.iter().copied().collect();
            let mut samples = BTreeMap::new();
            let mut pending = 0;
            for f in 0..240 {
                let mut st = ParticleFrameStats::default();
                s.sync(&resident, f as f64 / 60., &mut st);
                let draws = s.select(f as f64 / 60., &view, &projection, &mut st);
                pending += st.pending_draws;
                if f == 239 {
                    for d in &draws {
                        let i = &s.instances[&d.instance];
                        samples.insert((i.entity_id, i.source.clone(), d.record), d.data.as_ref().map(|x| x.sample.to_vec()));
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(16));
            }
            let r = s.shutdown_live().unwrap();
            eprintln!("seeded run: pending draws {pending}, {r:?}");
            assert!(r.errors.is_empty(), "{:?}", r.errors);
            assert!(samples.values().all(|v| v.is_some()), "every draw at frame 239 is a live frame");
            runs.push(samples);
        }
        assert_eq!(runs[0], runs[1], "host-policy seeds are reproducible per placement");
        let fog: Vec<&Vec<u8>> = runs[0].iter().filter(|(k, _)| k.2 == 0).map(|(_, v)| v.as_ref().unwrap()).collect();
        assert!(fog.windows(2).any(|w| w[0] != w[1]), "distinct placements draw distinct original simulations");
        let _ = std::fs::remove_dir_all(&work);
    }
    /// Objects-domain hook: the two forest altars (objects.txt 81) of window 240-32 are placed and their
    /// original program (887r host functions, owner rotation, state 0) spawns drawable particles live.
    #[test]
    #[ignore = "runs probe_b (D2R_PARTICLE_PROBE_EXE) live on the CPU"]
    fn forest_altar_object_effects_spawn() {
        let bytes = std::fs::read(repo().join(PARTICLE_ASSEMBLY)).unwrap();
        let windows: Vec<WindowKey> = vec![d2r_map::map_vfx::parse_window("240-32").unwrap()];
        let objects = object_effects(&repo(), &bytes, &windows).unwrap();
        let pos: Vec<[f64; 3]> = objects.iter().map(|o| o.placement.position()).collect();
        assert_eq!(pos, vec![[2454., 0., 374.], [2434., 0., 454.]]);
        assert!(objects.iter().all(|o| o.owner == ParticleOwner { q: [0., 0.3826834, 0., 0.9238795], state: 0 }));
        let keys: BTreeSet<String> = objects.iter().map(|o| o.placement.effect_key()).collect();
        let catalogue = Arc::new(Catalogue::load(&repo(), &keys).unwrap());
        let mut s = ParticleStreamer::new(catalogue.clone(), BTreeMap::new()).unwrap();
        s.add_objects(objects).unwrap();
        let work = std::env::temp_dir().join(format!("live-altar-{}", std::process::id()));
        s.attach_live(LiveConfig::from_env(&repo(), work.clone()).unwrap());
        let (view, projection) = (ident(), scale([1. / 4000., 1. / 4000., 1. / 4000.]));
        let resident: BTreeSet<WindowKey> = windows.iter().copied().collect();
        let mut max_draws = 0;
        for f in 0..240 {
            let mut st = ParticleFrameStats::default();
            s.sync(&resident, f as f64 / 60., &mut st);
            let draws = s.select(f as f64 / 60., &view, &projection, &mut st);
            max_draws = max_draws.max(st.live_draws);
            for d in &draws {
                let i = &s.instances[&d.instance];
                export_frame(&catalogue.effects[&i.key].records[d.record], d.data.as_ref().unwrap(), &i.world, &view, &projection).unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        let r = s.shutdown_live().unwrap();
        eprintln!("altar: max live draws {max_draws}; {r:?}");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(max_draws > 0, "the forest altar spawns drawable original particles");
        let _ = std::fs::remove_dir_all(&work);
    }
    /// Per-instance live simulations over the real placements: one particle_probe per
    /// resident instance, the recorded prefix re-verified live by every instance,
    /// live frames past the recording from a bounded ring, identical frames for
    /// instances of the same effect (probe fixed seed), and every process killed
    /// and its scratch removed on eviction, over repeated residency cycles.
    #[test]
    #[ignore = "runs probe (D2R_PARTICLE_PROBE_EXE) live on the CPU over the region-5 placements"]
    fn per_instance_live_simulations() {
        let bytes = std::fs::read(repo().join(PARTICLE_ASSEMBLY)).unwrap();
        let windows: Vec<WindowKey> = ["224-16", "224-32"].iter().map(|w| d2r_map::map_vfx::parse_window(w).unwrap()).collect();
        let index = d2r_map::map_vfx::WindowVfx::build(&bytes, assembly_anchor(&repo()).unwrap(), &windows).unwrap();
        let catalogue = Arc::new(Catalogue::load(&repo(), &index.effect_keys()).unwrap());
        let mut s = ParticleStreamer::new(catalogue.clone(), index.windows.clone()).unwrap();
        let work = std::env::temp_dir().join(format!("live-test-{}", std::process::id()));
        // Control with the probe fixed seed: every instance re-verifies the recorded prefix.
        let mut cfg = LiveConfig::from_env(&repo(), work.clone()).unwrap();
        cfg.seeds = Arc::new(ProbeFixedSeed);
        s.attach_live(cfg);
        let resident: BTreeSet<WindowKey> = windows.iter().copied().collect();
        // Orthographic clip volume over the whole region (every instance visible).
        let (view, projection) = (ident(), scale([1. / 4000., 1. / 4000., 1. / 4000.]));
        for cycle in 0..2 {
            let t0 = std::time::Instant::now();
            let base = cycle as f64 * 100.;
            let mut st = ParticleFrameStats::default();
            s.sync(&resident, base, &mut st);
            assert_eq!(st.spawned, 9);
            assert_eq!(s.live.as_ref().unwrap().sims.len(), 9);
            let (mut live_draws, mut holds) = (0, 0);
            let frames = 1500;
            for f in 0..frames {
                let mut st = ParticleFrameStats::default();
                let now = base + f as f64 / 60.;
                s.sync(&resident, now, &mut st);
                let draws = s.select(now, &view, &projection, &mut st);
                live_draws += st.live_draws;
                holds += st.tail_hold_draws;
                assert_eq!(st.pending_draws, 0);
                for d in &draws {
                    let i = &s.instances[&d.instance];
                    let rec = &catalogue.effects[&i.key].records[d.record];
                    let (bank, _) = match &d.data {
                        Some(fr) => export_frame(rec, fr, &i.world, &view, &projection).unwrap(),
                        None => export_particles(rec, d.frame, &i.world, &view, &projection).unwrap(),
                    };
                    assert!(bank.iter().any(|b| *b != 0));
                }
                // Pace at ~4x real time.
                std::thread::sleep(std::time::Duration::from_micros(4000));
            }
            let live = s.live.as_ref().unwrap();
            for sim in live.sims.values() {
                let st = sim.stats();
                assert!(st.error.is_none(), "{st:?}");
                assert_eq!(st.verified_prefix, 600, "{st:?}");
                assert!(st.ring_max <= live.cfg.lookahead + 2, "{st:?}");
            }
            // Same effect, same simulation frame, probe fixed seed -> identical live frames.
            let fog: Vec<u64> = s.instances.values().filter(|i| i.key == BUNDLES[0].0).map(|i| i.serial).collect();
            assert!(fog.len() >= 2);
            let probe_frame = frames - 10;
            let a = live.sims[&fog[0]].view(probe_frame, 1);
            let b = live.sims[&fog[1]].view(probe_frame, 1);
            if let (ParticleSource::Live { frame: fa, hold: false }, ParticleSource::Live { frame: fb, hold: false }) = (&a[0], &b[0]) {
                assert_eq!(fa.sample, fb.sample);
                let old = catalogue.effects[BUNDLES[0].0].records[0].store.frame(599).unwrap();
                assert_ne!(fa.sample, old.sample, "the live simulation continues past the recording");
            }
            eprintln!("cycle {cycle}: {:.1} s, live draws {live_draws}, holds {holds}, report {:?}", t0.elapsed().as_secs_f64(), live.report());
            assert!(live_draws > 0);
            // Eviction: every process is killed, reaped and its scratch removed.
            let mut st = ParticleFrameStats::default();
            s.sync(&BTreeSet::new(), base + 50., &mut st);
            assert_eq!(st.despawned, 9);
            let t1 = std::time::Instant::now();
            while s.live.as_ref().unwrap().running() > 0 && t1.elapsed().as_secs() < 20 {
                s.sync(&BTreeSet::new(), base + 50., &mut st);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(s.live.as_ref().unwrap().running(), 0);
            assert_eq!(std::fs::read_dir(&work).map(|d| d.count()).unwrap_or(0), 0, "per-instance scratch removed");
        }
        let r = s.shutdown_live().unwrap();
        eprintln!("final {r:?}");
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!((r.started, r.stopped, r.prefix_verified_instances), (18, 18, 18));
        let _ = std::fs::remove_dir_all(&work);
    }
}
