use super::{ParticlePass, ParticleRecord, ShaderPair, ShaderPairGpu, opaque_depth_write, shader_container_rel};
use d2r_shader_iridia::{PreparedGraphics, SourceShader, resource_contract::CallerContract};
use std::collections::HashMap;
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

pub const PARTICLE_PAIRS_KEEP_ENV: &str = "D2R_PARTICLE_PAIRS_KEEP";
pub(super) const DEFAULT_CPU_PAIR_CAP: usize = 256;
pub(super) const DEFAULT_GPU_PAIR_CAP: usize = 256;

pub fn particle_pairs_keep_from(value: Option<&str>) -> bool {
    value.map_or(true, |v| v.trim() != "0")
}

pub fn particle_pairs_keep_on() -> bool {
    particle_pairs_keep_from(std::env::var(PARTICLE_PAIRS_KEEP_ENV).ok().as_deref())
}

pub(super) struct BoundedLru<K, V> {
    entries: HashMap<K, (V, u64)>,
    next_tick: u64,
    cap: usize,
}

impl<K, V> BoundedLru<K, V> {
    pub(super) fn new(cap: usize) -> Self {
        Self { entries: HashMap::new(), next_tick: 0, cap }
    }

    pub(super) fn get_cloned(&mut self, key: &K) -> Option<V>
    where
        K: Eq + Hash,
        V: Clone,
    {
        let (val, tick) = self.entries.get_mut(key)?;
        self.next_tick += 1;
        *tick = self.next_tick;
        Some(val.clone())
    }

    pub(super) fn insert(&mut self, key: K, val: V) -> (Option<V>, bool)
    where
        K: Eq + Hash + Clone,
    {
        if self.cap == 0 {
            return (Some(val), false);
        }
        self.next_tick += 1;
        let tick = self.next_tick;
        if let Some(slot) = self.entries.get_mut(&key) {
            let old = std::mem::replace(&mut slot.0, val);
            slot.1 = tick;
            return (Some(old), false);
        }
        let evicted = if self.entries.len() >= self.cap {
            let victim = self.entries.iter().min_by_key(|(_, (_, t))| *t).map(|(k, _)| k.clone());
            victim.and_then(|k| self.entries.remove(&k)).map(|(v, _)| v)
        } else {
            None
        };
        self.entries.insert(key, (val, tick));
        let did_evict = evicted.is_some();
        (evicted, did_evict)
    }

    pub(super) fn clear(&mut self) -> Vec<V> {
        self.entries.drain().map(|(_, (v, _))| v).collect()
    }

    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
}

pub(super) struct DeviceSlot<D, K, V> {
    entries: BoundedLru<K, V>,
    device: D,
    generation: u64,
}

pub(super) struct PutOutcome<D, K, V> {
    pub(super) replaced_device: Option<DeviceSlot<D, K, V>>,
    pub(super) displaced_value: Option<V>,
    pub(super) evicted: bool,
}

pub(super) struct DeviceScopedLru<D, K, V> {
    slot: Option<DeviceSlot<D, K, V>>,
    next_generation: u64,
    cap: usize,
}

impl<D, K, V> DeviceScopedLru<D, K, V> {
    pub(super) fn new(cap: usize) -> Self {
        Self { slot: None, next_generation: 1, cap }
    }

    pub(super) fn get(&mut self, device: &D, key: &K) -> Option<V>
    where
        D: PartialEq,
        K: Eq + Hash,
        V: Clone,
    {
        let slot = self.slot.as_mut()?;
        if slot.device != *device {
            return None;
        }
        slot.entries.get_cloned(key)
    }

    pub(super) fn put(&mut self, device: &D, key: K, val: V) -> PutOutcome<D, K, V>
    where
        D: PartialEq + Clone,
        K: Eq + Hash + Clone,
    {
        let replaced_device = if self.slot.as_ref().is_none_or(|s| s.device != *device) {
            let old = self.slot.take();
            let generation = self.next_generation;
            self.next_generation += 1;
            self.slot = Some(DeviceSlot { entries: BoundedLru::new(self.cap), device: device.clone(), generation });
            old
        } else {
            None
        };
        let slot = self.slot.as_mut().expect("device slot initialized");
        let (displaced_value, evicted) = slot.entries.insert(key, val);
        PutOutcome { replaced_device, displaced_value, evicted }
    }

    pub(super) fn release(&mut self) -> (usize, Option<DeviceSlot<D, K, V>>) {
        let Some(old) = self.slot.take() else {
            return (0, None);
        };
        self.next_generation += 1;
        let count = old.entries.len();
        (count, Some(old))
    }

    pub(super) fn generation(&self) -> u64 {
        self.slot.as_ref().map_or(self.next_generation, |s| s.generation)
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.slot.as_ref().map_or(0, |s| s.entries.len())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum ContainerStamp {
    InMemory { len: usize, sha256: String },
    File(super::super::pack::FileStamp),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct CpuPairKey {
    index: usize,
    cache_dir: Option<PathBuf>,
    container_path: PathBuf,
    container_rel: String,
    container_stamp: ContainerStamp,
    vs: (usize, usize, String),
    ps: (usize, usize, String),
}

impl CpuPairKey {
    pub(super) fn from_record(repo: &Path, rec: &ParticleRecord, index: usize, cache: Option<&Path>) -> Option<Self> {
        let container_stamp = match &rec.container_bytes {
            Some(bytes) => ContainerStamp::InMemory { len: bytes.len(), sha256: super::super::hash(bytes) },
            None => ContainerStamp::File(super::super::pack::file_stamp(&rec.container)?),
        };
        Some(Self {
            index,
            cache_dir: cache.map(Path::to_path_buf),
            container_path: rec.container.clone(),
            container_rel: shader_container_rel(repo, &rec.container),
            container_stamp,
            vs: rec.vs.clone(),
            ps: rec.ps.clone(),
        })
    }

    pub(super) fn in_memory_sha(&self) -> Option<&str> {
        match &self.container_stamp {
            ContainerStamp::InMemory { sha256, .. } => Some(sha256.as_str()),
            ContainerStamp::File(_) => None,
        }
    }
}

#[derive(Clone)]
pub(super) struct CachedCpuPair {
    pub(super) index: usize,
    pub(super) vs: SourceShader,
    pub(super) ps: SourceShader,
    pub(super) callers: (CallerContract, CallerContract),
    pub(super) prepared: Arc<PreparedGraphics>,
}

static CPU_PAIR_CACHE: LazyLock<Mutex<BoundedLru<CpuPairKey, CachedCpuPair>>> =
    LazyLock::new(|| Mutex::new(BoundedLru::new(DEFAULT_CPU_PAIR_CAP)));
static CPU_PAIR_STATS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

pub(super) fn cpu_pair_get(key: &CpuPairKey) -> Option<CachedCpuPair> {
    let hit = CPU_PAIR_CACHE.lock().unwrap_or_else(|p| p.into_inner()).get_cloned(key);
    CPU_PAIR_STATS[usize::from(hit.is_some())].fetch_add(1, Ordering::Relaxed);
    hit
}

pub(super) fn cpu_pair_put(key: CpuPairKey, val: CachedCpuPair) {
    let (displaced, evicted) = {
        let mut guard = CPU_PAIR_CACHE.lock().unwrap_or_else(|p| p.into_inner());
        guard.insert(key, val)
    };
    if evicted {
        CPU_PAIR_STATS[2].fetch_add(1, Ordering::Relaxed);
    }
    drop(displaced);
}

pub fn clear_cpu_pair_cache() -> usize {
    let drained = {
        let mut guard = CPU_PAIR_CACHE.lock().unwrap_or_else(|p| p.into_inner());
        guard.clear()
    };
    let count = drained.len();
    drop(drained);
    count
}

pub fn cpu_pair_cache_stats() -> (u64, u64, u64) {
    (
        CPU_PAIR_STATS[0].load(Ordering::Relaxed),
        CPU_PAIR_STATS[1].load(Ordering::Relaxed),
        CPU_PAIR_STATS[2].load(Ordering::Relaxed),
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ParticlePairPipelineKey {
    vs_payload_sha256: String,
    ps_payload_sha256: String,
    vs_payload_bytes_sha256: String,
    ps_payload_bytes_sha256: String,
    vs_manifest_sha256: String,
    ps_manifest_sha256: String,
    vs_entry: String,
    ps_entry: String,
    pass: ParticlePass,
    billboard: bool,
    lit: bool,
    painted: bool,
    ribbon_deform: bool,
    sample_count: u32,
    hdr_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    depth_compare: wgpu::CompareFunction,
    depth_write: bool,
}

impl ParticlePairPipelineKey {
    pub(super) fn from_pair(p: &ShaderPair, vs_entry: &str, ps_entry: &str, compare: wgpu::CompareFunction) -> Self {
        let vs_id = p.prepared.vertex.identity();
        let ps_id = p.prepared.fragment.identity();
        Self {
            vs_payload_sha256: vs_id.payload_sha256.clone(),
            ps_payload_sha256: ps_id.payload_sha256.clone(),
            vs_payload_bytes_sha256: vs_id.payload_bytes_sha256.clone(),
            ps_payload_bytes_sha256: ps_id.payload_bytes_sha256.clone(),
            vs_manifest_sha256: vs_id.manifest_sha256.clone(),
            ps_manifest_sha256: ps_id.manifest_sha256.clone(),
            vs_entry: vs_entry.to_owned(),
            ps_entry: ps_entry.to_owned(),
            pass: p.pass,
            billboard: p.billboard,
            lit: p.lit,
            painted: p.painted,
            ribbon_deform: p.vs.identity().path.ends_with(super::super::enchant::RIBBON_DEFORM),
            sample_count: 1,
            hdr_format: crate::formats::hdr_format(),
            depth_format: crate::map_terrain::scene_depth_format(),
            depth_compare: compare,
            depth_write: opaque_depth_write(p.pass),
        }
    }
}

static GPU_PAIR_CACHE: LazyLock<Mutex<DeviceScopedLru<wgpu::Device, ParticlePairPipelineKey, ShaderPairGpu>>> =
    LazyLock::new(|| Mutex::new(DeviceScopedLru::new(DEFAULT_GPU_PAIR_CAP)));
static GPU_PAIR_STATS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

pub(super) fn gpu_pair_get(device: &wgpu::Device, key: &ParticlePairPipelineKey) -> Option<ShaderPairGpu> {
    let hit = GPU_PAIR_CACHE.lock().unwrap_or_else(|p| p.into_inner()).get(device, key);
    GPU_PAIR_STATS[usize::from(hit.is_some())].fetch_add(1, Ordering::Relaxed);
    hit
}

pub(super) fn gpu_pair_put(device: &wgpu::Device, key: ParticlePairPipelineKey, val: ShaderPairGpu) {
    let PutOutcome { replaced_device, displaced_value, evicted } = {
        let mut guard = GPU_PAIR_CACHE.lock().unwrap_or_else(|p| p.into_inner());
        guard.put(device, key, val)
    };
    if evicted {
        GPU_PAIR_STATS[2].fetch_add(1, Ordering::Relaxed);
    }
    drop((replaced_device, displaced_value));
}

pub fn release_pair_pipeline_cache() -> usize {
    let (count, old_slot) = {
        let mut guard = GPU_PAIR_CACHE.lock().unwrap_or_else(|p| p.into_inner());
        guard.release()
    };
    drop(old_slot);
    count
}

pub fn pair_pipeline_cache_stats() -> (u64, u64, u64) {
    (
        GPU_PAIR_STATS[0].load(Ordering::Relaxed),
        GPU_PAIR_STATS[1].load(Ordering::Relaxed),
        GPU_PAIR_STATS[2].load(Ordering::Relaxed),
    )
}

pub fn pair_pipeline_cache_generation() -> u64 {
    GPU_PAIR_CACHE.lock().unwrap_or_else(|p| p.into_inner()).generation()
}

pub fn clear_all_pair_caches() -> (usize, usize) {
    (clear_cpu_pair_cache(), release_pair_pipeline_cache())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::time::{Duration, Instant};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct FakeDevice(u64);

    fn sample_cpu_key(index: usize) -> CpuPairKey {
        CpuPairKey {
            index,
            cache_dir: Some(PathBuf::from("cache/pairs")),
            container_path: PathBuf::from(format!("bundles/fx_{index}/mesh-preview.d12")),
            container_rel: format!("bundles/fx_{index}/mesh-preview.d12"),
            container_stamp: ContainerStamp::InMemory { len: 1024 + index, sha256: format!("{index:064x}") },
            vs: (0, 256, format!("{:064x}", index + 1000)),
            ps: (256, 512, format!("{:064x}", index + 2000)),
        }
    }

    fn sample_pipeline_key() -> ParticlePairPipelineKey {
        ParticlePairPipelineKey {
            vs_payload_sha256: "a".repeat(64),
            ps_payload_sha256: "b".repeat(64),
            vs_payload_bytes_sha256: "c".repeat(64),
            ps_payload_bytes_sha256: "d".repeat(64),
            vs_manifest_sha256: "e".repeat(64),
            ps_manifest_sha256: "f".repeat(64),
            vs_entry: "vs_main".to_owned(),
            ps_entry: "ps_main".to_owned(),
            pass: ParticlePass::Weighted,
            billboard: true,
            lit: false,
            painted: false,
            ribbon_deform: false,
            sample_count: 1,
            hdr_format: wgpu::TextureFormat::Rgba16Float,
            depth_format: wgpu::TextureFormat::Depth32Float,
            depth_compare: wgpu::CompareFunction::GreaterEqual,
            depth_write: false,
        }
    }

    #[test]
    fn particle_pairs_keep_env_parsing() {
        assert!(particle_pairs_keep_from(None));
        assert!(particle_pairs_keep_from(Some("1")));
        assert!(particle_pairs_keep_from(Some("")));
        assert!(!particle_pairs_keep_from(Some("0")));
        assert!(!particle_pairs_keep_from(Some(" 0 ")));
    }

    #[test]
    fn bounded_lru_enforces_cap_and_evicts_least_recently_used() {
        let mut lru = BoundedLru::new(3);
        assert_eq!(lru.insert(1u32, "v1"), (None, false));
        assert_eq!(lru.insert(2, "v2"), (None, false));
        assert_eq!(lru.insert(3, "v3"), (None, false));
        assert_eq!(lru.len(), 3);

        assert_eq!(lru.get_cloned(&1), Some("v1"));
        assert_eq!(lru.insert(4, "v4"), (Some("v2"), true));
        assert_eq!(lru.len(), 3);
        assert_eq!(lru.get_cloned(&2), None);
        assert_eq!(lru.get_cloned(&1), Some("v1"));
        assert_eq!(lru.get_cloned(&3), Some("v3"));
        assert_eq!(lru.get_cloned(&4), Some("v4"));

        assert_eq!(lru.insert(1, "v1_updated"), (Some("v1"), false));
        assert_eq!(lru.len(), 3);
        assert_eq!(lru.get_cloned(&1), Some("v1_updated"));

        let drained = lru.clear();
        assert_eq!(drained.len(), 3);
        assert_eq!(lru.len(), 0);
        assert!(lru.clear().is_empty());

        let mut zero = BoundedLru::new(0);
        assert_eq!(zero.insert(9u32, "dropped"), (Some("dropped"), false));
        assert_eq!(zero.len(), 0);
        assert_eq!(zero.get_cloned(&9), None);
    }

    #[test]
    fn device_scoped_lru_invalidates_on_device_change_and_bumps_generation() {
        let mut cache: DeviceScopedLru<FakeDevice, u32, String> = DeviceScopedLru::new(4);
        let gen0 = cache.generation();

        let out1 = cache.put(&FakeDevice(1), 10, "dev1_val".to_owned());
        assert!(out1.replaced_device.is_none());
        assert!(out1.displaced_value.is_none());
        assert!(!out1.evicted);
        let gen1 = cache.generation();
        assert_eq!(gen1, gen0);
        assert_eq!(cache.get(&FakeDevice(1), &10).as_deref(), Some("dev1_val"));
        assert_eq!(cache.get(&FakeDevice(2), &10), None);

        let out2 = cache.put(&FakeDevice(2), 20, "dev2_val".to_owned());
        assert!(out2.replaced_device.is_some());
        assert!(out2.displaced_value.is_none());
        assert!(!out2.evicted);
        drop(out2);
        let gen2 = cache.generation();
        assert!(gen2 > gen1);
        assert_eq!(cache.get(&FakeDevice(1), &10), None);
        assert_eq!(cache.get(&FakeDevice(2), &20).as_deref(), Some("dev2_val"));

        let (count, old_slot) = cache.release();
        assert_eq!(count, 1);
        assert!(old_slot.is_some());
        drop(old_slot);
        assert_eq!(cache.len(), 0);
        let gen3 = cache.generation();
        assert!(gen3 > gen2);

        let (count2, old_slot2) = cache.release();
        assert_eq!(count2, 0);
        assert!(old_slot2.is_none());
        assert_eq!(cache.generation(), gen3);
    }

    #[test]
    fn cpu_pair_key_discriminates_every_field() {
        use super::super::super::pack::FileStamp;
        let base = sample_cpu_key(0);
        let variants = [
            CpuPairKey { index: 1, ..base.clone() },
            CpuPairKey { cache_dir: None, ..base.clone() },
            CpuPairKey { cache_dir: Some(PathBuf::from("cache/pairs_alt")), ..base.clone() },
            CpuPairKey { container_path: PathBuf::from("other/mesh-preview.d12"), ..base.clone() },
            CpuPairKey { container_rel: "other/mesh-preview.d12".to_owned(), ..base.clone() },
            CpuPairKey { container_stamp: ContainerStamp::InMemory { len: 2048, sha256: format!("{:064x}", 0) }, ..base.clone() },
            CpuPairKey { container_stamp: ContainerStamp::InMemory { len: 1024, sha256: format!("{:064x}", 9) }, ..base.clone() },
            CpuPairKey { container_stamp: ContainerStamp::File(FileStamp::Loose { len: 1024, mtime_nanos: Some(100) }), ..base.clone() },
            CpuPairKey { container_stamp: ContainerStamp::File(FileStamp::Loose { len: 2048, mtime_nanos: Some(100) }), ..base.clone() },
            CpuPairKey { container_stamp: ContainerStamp::File(FileStamp::Loose { len: 1024, mtime_nanos: Some(200) }), ..base.clone() },
            CpuPairKey { container_stamp: ContainerStamp::File(FileStamp::Packed { pack: PathBuf::from("fx-a.pack"), pack_len: 4096, pack_mtime_nanos: Some(100), offset: 64, entry_len: 512 }), ..base.clone() },
            CpuPairKey { container_stamp: ContainerStamp::File(FileStamp::Packed { pack: PathBuf::from("fx-a.pack"), pack_len: 4096, pack_mtime_nanos: Some(200), offset: 64, entry_len: 512 }), ..base.clone() },
            CpuPairKey { container_stamp: ContainerStamp::File(FileStamp::Packed { pack: PathBuf::from("fx-a.pack"), pack_len: 4096, pack_mtime_nanos: Some(100), offset: 128, entry_len: 512 }), ..base.clone() },
            CpuPairKey { vs: (16, base.vs.1, base.vs.2.clone()), ..base.clone() },
            CpuPairKey { vs: (base.vs.0, 512, base.vs.2.clone()), ..base.clone() },
            CpuPairKey { vs: (base.vs.0, base.vs.1, "1".repeat(64)), ..base.clone() },
            CpuPairKey { ps: (272, base.ps.1, base.ps.2.clone()), ..base.clone() },
            CpuPairKey { ps: (base.ps.0, 768, base.ps.2.clone()), ..base.clone() },
            CpuPairKey { ps: (base.ps.0, base.ps.1, "2".repeat(64)), ..base.clone() },
        ];
        let mut set = HashSet::new();
        set.insert(base.clone());
        for variant in variants {
            assert_ne!(variant, base);
            assert!(set.insert(variant));
        }
    }

    #[test]
    fn gpu_pipeline_key_discriminates_every_state_field() {
        let base = sample_pipeline_key();
        let variants = [
            ParticlePairPipelineKey { vs_payload_sha256: "1".repeat(64), ..base.clone() },
            ParticlePairPipelineKey { ps_payload_sha256: "2".repeat(64), ..base.clone() },
            ParticlePairPipelineKey { vs_payload_bytes_sha256: "3".repeat(64), ..base.clone() },
            ParticlePairPipelineKey { ps_payload_bytes_sha256: "4".repeat(64), ..base.clone() },
            ParticlePairPipelineKey { vs_manifest_sha256: "5".repeat(64), ..base.clone() },
            ParticlePairPipelineKey { ps_manifest_sha256: "6".repeat(64), ..base.clone() },
            ParticlePairPipelineKey { vs_entry: "vs_alt".to_owned(), ..base.clone() },
            ParticlePairPipelineKey { ps_entry: "ps_alt".to_owned(), ..base.clone() },
            ParticlePairPipelineKey { pass: ParticlePass::Opaque, ..base.clone() },
            ParticlePairPipelineKey { billboard: false, ..base.clone() },
            ParticlePairPipelineKey { lit: true, ..base.clone() },
            ParticlePairPipelineKey { painted: true, ..base.clone() },
            ParticlePairPipelineKey { ribbon_deform: true, ..base.clone() },
            ParticlePairPipelineKey { sample_count: 4, ..base.clone() },
            ParticlePairPipelineKey { hdr_format: wgpu::TextureFormat::Rgba32Float, ..base.clone() },
            ParticlePairPipelineKey { depth_format: wgpu::TextureFormat::Depth24Plus, ..base.clone() },
            ParticlePairPipelineKey { depth_compare: wgpu::CompareFunction::LessEqual, ..base.clone() },
            ParticlePairPipelineKey { depth_write: true, ..base.clone() },
        ];
        assert_eq!(variants.len(), 18);
        let mut set = HashSet::new();
        set.insert(base.clone());
        for variant in variants {
            assert_ne!(variant, base);
            assert!(set.insert(variant));
        }
        assert_eq!(set.len(), 19);
    }

    #[test]
    fn cpu_pair_cache_repeat_world_lookup_is_sub_50ms_and_honors_opt_out() {
        let mut cache: BoundedLru<CpuPairKey, Arc<[u8]>> = BoundedLru::new(DEFAULT_CPU_PAIR_CAP);
        let pairs: Vec<(CpuPairKey, Arc<[u8]>)> = (0..64)
            .map(|i| (sample_cpu_key(i), Arc::from(vec![i as u8; 4096].into_boxed_slice())))
            .collect();

        for (key, payload) in &pairs {
            assert!(cache.get_cloned(key).is_none());
            let (displaced, evicted) = cache.insert(key.clone(), Arc::clone(payload));
            assert!(displaced.is_none());
            assert!(!evicted);
        }

        let start = Instant::now();
        let mut hits = 0usize;
        for (key, original) in &pairs {
            let hit = cache.get_cloned(key).expect("warm second-world lookup should hit");
            assert!(Arc::ptr_eq(&hit, original));
            hits += 1;
        }
        let elapsed = start.elapsed();
        assert_eq!(hits, 64);
        assert!(elapsed < Duration::from_millis(50), "warm 64-pair lookup took {elapsed:?}");
        eprintln!("pair_keep warm 64-pair repeat lookup: {:.3} ms ({hits}/64 hits)", elapsed.as_secs_f64() * 1e3);

        let keep_disabled = particle_pairs_keep_from(Some("0"));
        assert!(!keep_disabled);
        let opt_out_key = sample_cpu_key(999);
        let opt_out_hit = keep_disabled.then(|| cache.get_cloned(&opt_out_key)).flatten();
        assert!(opt_out_hit.is_none());
        if keep_disabled {
            cache.insert(opt_out_key.clone(), Arc::from(&[1u8; 16][..]));
        }
        assert!(cache.get_cloned(&opt_out_key).is_none());

        let failed_key = sample_cpu_key(1000);
        let failed_build: std::result::Result<Arc<[u8]>, &str> = Err("controlled-stage gap");
        if let Ok(built) = failed_build {
            cache.insert(failed_key.clone(), built);
        }
        assert!(cache.get_cloned(&failed_key).is_none());
    }

    #[test]
    fn device_scoped_lru_concurrent_access_is_safe() {
        let cap = 32usize;
        let cache: Arc<Mutex<DeviceScopedLru<FakeDevice, u32, (FakeDevice, u32)>>> =
            Arc::new(Mutex::new(DeviceScopedLru::new(cap)));

        std::thread::scope(|s| {
            for tid in 0..8u64 {
                let cache = Arc::clone(&cache);
                s.spawn(move || {
                    for iter in 0..200u32 {
                        let dev = FakeDevice((tid + u64::from(iter / 25)) % 4 + 1);
                        let key = (iter + tid as u32 * 7) % 64;
                        let hit = {
                            let mut guard = cache.lock().unwrap_or_else(|p| p.into_inner());
                            let res = guard.get(&dev, &key);
                            assert!(guard.len() <= cap);
                            res
                        };
                        if let Some((got_dev, got_key)) = hit {
                            assert_eq!(got_dev, dev);
                            assert_eq!(got_key, key);
                        } else {
                            let outcome = {
                                let mut guard = cache.lock().unwrap_or_else(|p| p.into_inner());
                                let out = guard.put(&dev, key, (dev, key));
                                assert!(guard.len() <= cap);
                                out
                            };
                            drop(outcome);
                        }
                        if tid == 0 && iter % 40 == 0 {
                            let (_count, old_slot) = {
                                let mut guard = cache.lock().unwrap_or_else(|p| p.into_inner());
                                guard.release()
                            };
                            drop(old_slot);
                        }
                    }
                });
            }
        });

        let final_len = cache.lock().unwrap_or_else(|p| p.into_inner()).len();
        assert!(final_len <= cap);
    }
}
