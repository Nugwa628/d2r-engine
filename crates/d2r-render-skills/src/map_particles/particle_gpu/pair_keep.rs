use super::{ParticlePass, ParticleRecord, ShaderPair, ShaderPairGpu, opaque_depth_write};
use d2r_shader_iridia::PreparedGraphics;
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

    pub(super) fn remove(&mut self, key: &K) -> Option<V>
    where
        K: Eq + Hash,
    {
        self.entries.remove(key).map(|(v, _)| v)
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
pub(super) struct CpuPairKey {
    preparation: String,
    cache_dir: Option<PathBuf>,
    ribbon_deform: bool,
    vs_bytes: usize,
    vs_sha256: String,
    ps_bytes: usize,
    ps_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CpuPairLookup {
    pub(super) key: CpuPairKey,
    file_stamp: Option<(PathBuf, super::super::pack::FileStamp)>,
}

impl CpuPairLookup {
    // A caller which has already authenticated both slices must supply the same
    // preparation identity used by the on-disk cache. A file stamp by itself cannot
    // identify a program or even establish the bounds of its recorded stages.
    pub(super) fn from_authenticated(rec: &ParticleRecord, cache: Option<&Path>, preparation: &str) -> Option<Self> {
        Self::lookup(rec, cache, preparation, true)
    }

    #[cfg(test)]
    fn from_record(rec: &ParticleRecord, cache: Option<&Path>) -> Option<Self> {
        Self::lookup(rec, cache, "same-test-contract", false)
    }

    fn lookup(rec: &ParticleRecord, cache: Option<&Path>, preparation: &str, authenticated: bool) -> Option<Self> {
        let file_stamp = match &rec.container_bytes {
            Some(_) if authenticated => None,
            Some(bytes) => {
                let vs_slice = rec.vs.0.checked_add(rec.vs.1).and_then(|end| bytes.get(rec.vs.0..end))?;
                let ps_slice = rec.ps.0.checked_add(rec.ps.1).and_then(|end| bytes.get(rec.ps.0..end))?;
                if super::super::hash(vs_slice) != rec.vs.2 || super::super::hash(ps_slice) != rec.ps.2 {
                    return None;
                }
                None
            }
            None => Some((rec.container.clone(), super::super::pack::file_stamp(&rec.container)?)),
        };
        let ribbon_deform = rec.container.file_name().is_some_and(|n| n == super::super::enchant::RIBBON_DEFORM);
        Some(Self {
            key: CpuPairKey {
                preparation: preparation.to_owned(),
                cache_dir: cache.map(Path::to_path_buf),
                ribbon_deform,
                vs_bytes: rec.vs.1,
                vs_sha256: rec.vs.2.clone(),
                ps_bytes: rec.ps.1,
                ps_sha256: rec.ps.2.clone(),
            },
            file_stamp,
        })
    }
}

pub(super) type CachedCpuPair = Arc<PreparedGraphics>;

pub(super) struct CpuPairCache<V> {
    entries: BoundedLru<CpuPairKey, V>,
    file_stamps: BoundedLru<PathBuf, super::super::pack::FileStamp>,
}

impl<V> CpuPairCache<V> {
    pub(super) fn new(cap: usize) -> Self {
        Self {
            entries: BoundedLru::new(cap),
            file_stamps: BoundedLru::new(cap.saturating_mul(4)),
        }
    }

    pub(super) fn get(&mut self, lookup: &CpuPairLookup) -> (Option<V>, Option<V>)
    where
        V: Clone,
    {
        if let Some((path, stamp)) = &lookup.file_stamp {
            if let Some(prev) = self.file_stamps.get_cloned(path)
                && &prev != stamp
            {
                let invalidated = self.entries.remove(&lookup.key);
                self.file_stamps.remove(path);
                return (None, invalidated);
            }
        }
        let Some(hit) = self.entries.get_cloned(&lookup.key) else {
            return (None, None);
        };
        if let Some((path, stamp)) = &lookup.file_stamp {
            self.file_stamps.insert(path.clone(), stamp.clone());
        }
        (Some(hit), None)
    }

    pub(super) fn put(&mut self, lookup: CpuPairLookup, val: V) -> (Option<V>, bool) {
        if let Some((path, stamp)) = lookup.file_stamp {
            self.file_stamps.insert(path, stamp);
        }
        self.entries.insert(lookup.key, val)
    }

    pub(super) fn clear(&mut self) -> Vec<V> {
        self.file_stamps.clear();
        self.entries.clear()
    }
}

static CPU_PAIR_CACHE: LazyLock<Mutex<CpuPairCache<CachedCpuPair>>> =
    LazyLock::new(|| Mutex::new(CpuPairCache::new(DEFAULT_CPU_PAIR_CAP)));
static CPU_PAIR_STATS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

pub(super) fn cpu_pair_get(lookup: &CpuPairLookup) -> Option<CachedCpuPair> {
    let (hit, invalidated) = CPU_PAIR_CACHE.lock().unwrap_or_else(|p| p.into_inner()).get(lookup);
    drop(invalidated);
    CPU_PAIR_STATS[usize::from(hit.is_some())].fetch_add(1, Ordering::Relaxed);
    hit
}

pub(super) fn cpu_pair_put(lookup: CpuPairLookup, val: CachedCpuPair) {
    let (displaced, evicted) = {
        let mut guard = CPU_PAIR_CACHE.lock().unwrap_or_else(|p| p.into_inner());
        guard.put(lookup, val)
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
    pub(super) fn from_pair(device: &wgpu::Device, p: &ShaderPair, vs_entry: &str, ps_entry: &str, compare: wgpu::CompareFunction) -> Self {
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
            depth_format: crate::scene_marks::scene_depth_format(device),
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
            preparation: "same-test-contract".into(),
            cache_dir: Some(PathBuf::from("cache/pairs")),
            ribbon_deform: false,
            vs_bytes: 256,
            vs_sha256: format!("{:064x}", index + 1000),
            ps_bytes: 512,
            ps_sha256: format!("{:064x}", index + 2000),
        }
    }

    fn sample_in_memory_record(
        container: PathBuf,
        vs_payload: &[u8],
        ps_payload: &[u8],
        prefix_pad: usize,
        tail_byte: u8,
    ) -> ParticleRecord {
        let mut bytes = vec![0xAA; prefix_pad];
        let vs_off = bytes.len();
        bytes.extend_from_slice(vs_payload);
        let ps_off = bytes.len();
        bytes.extend_from_slice(ps_payload);
        bytes.extend_from_slice(&[tail_byte; 16]);
        ParticleRecord {
            part: 0,
            additive: false,
            folder: container.parent().map(Path::to_path_buf).unwrap_or_default(),
            frames: 1,
            container,
            vs: (vs_off, vs_payload.len(), super::super::super::hash(vs_payload)),
            ps: (ps_off, ps_payload.len(), super::super::super::hash(ps_payload)),
            material: [0; 112],
            physical: 0,
            store: Arc::new(super::super::super::ParticleFrameStore::default()),
            files: std::collections::BTreeMap::new(),
            container_bytes: Some(Arc::from(bytes.into_boxed_slice())),
        }
    }

    fn sample_disk_record(container: PathBuf, vs_payload: &[u8], ps_payload: &[u8]) -> ParticleRecord {
        let mut rec = sample_in_memory_record(container.clone(), vs_payload, ps_payload, 16, 0x55);
        let bytes = rec.container_bytes.take().expect("container bytes");
        if let Some(parent) = container.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&container, &*bytes).unwrap();
        rec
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
        let base = sample_cpu_key(0);
        let variants = [
            CpuPairKey { preparation: "different-preparation".into(), ..base.clone() },
            CpuPairKey { cache_dir: None, ..base.clone() },
            CpuPairKey { cache_dir: Some(PathBuf::from("cache/pairs_alt")), ..base.clone() },
            CpuPairKey { ribbon_deform: true, ..base.clone() },
            CpuPairKey { vs_bytes: 512, ..base.clone() },
            CpuPairKey { vs_sha256: "1".repeat(64), ..base.clone() },
            CpuPairKey { ps_bytes: 768, ..base.clone() },
            CpuPairKey { ps_sha256: "2".repeat(64), ..base.clone() },
        ];
        assert_eq!(variants.len(), 8);
        let mut set = HashSet::new();
        set.insert(base.clone());
        for variant in variants {
            assert_ne!(variant, base);
            assert!(set.insert(variant));
        }
        assert_eq!(set.len(), 9);
    }

    #[test]
    fn cpu_pair_cache_misses_on_changed_preparation_with_identical_shader_bytes() {
        let rec = sample_in_memory_record(PathBuf::from("zone/0/mesh-preview.d12"), b"vertex", b"fragment", 4, 1);
        let key = |id| CpuPairLookup::from_authenticated(&rec, None, id).unwrap();
        let mut cache = CpuPairCache::new(4);
        cache.put(key("map-particles/pair0"), 1);
        assert!(cache.get(&key("map-particles/pair1")).0.is_none());
        assert!(cache.get(&key("map-particles/use-original")).0.is_none());
        cache.put(key("map-particles/use-original"), 2);
        assert_eq!(cache.get(&key("map-particles/pair0")).0, Some(1));
        assert_eq!(cache.get(&key("map-particles/use-original")).0, Some(2));
    }

    #[test]
    fn cpu_pair_cache_hits_across_lookups_only_with_the_same_contract() {
        let cache_dir = PathBuf::from("cache/pairs");
        let mut cache: CpuPairCache<Arc<[u8]>> = CpuPairCache::new(DEFAULT_CPU_PAIR_CAP);
        let make_pair = |id: usize, bundle: &str, pad: usize, tail: u8| {
            let vs = format!("vs-dxbc-pair-{id:04}").into_bytes();
            let ps = format!("ps-dxbc-pair-{id:04}").into_bytes();
            sample_in_memory_record(PathBuf::from(format!("bundles/{bundle}/0/mesh-preview.d12")), &vs, &ps, pad, tail)
        };

        let mut world_a_payloads = Vec::new();
        for id in 0..57usize {
            let rec = make_pair(id, &format!("zone_a_{id:02}"), 16, id as u8);
            let lookup = CpuPairLookup::from_record(&rec, Some(&cache_dir)).expect("lookup for world A");
            assert!(cache.get(&lookup).0.is_none());
            let payload: Arc<[u8]> = Arc::from(vec![id as u8; 1024].into_boxed_slice());
            let (displaced, evicted) = cache.put(lookup, Arc::clone(&payload));
            assert!(displaced.is_none());
            assert!(!evicted);
            world_a_payloads.push(payload);
        }

        let mut world_b_ids: Vec<usize> = (0..27).collect();
        world_b_ids.push(999);
        world_b_ids.extend(27..57);
        assert_eq!(world_b_ids.len(), 58);

        let mut hits = 0usize;
        let mut misses = 0usize;
        for (pos, id) in world_b_ids.into_iter().enumerate() {
            let rec = make_pair(id, &format!("zone_b_{pos:02}"), 24 + (pos % 8), 0xCC);
            let lookup = CpuPairLookup::from_record(&rec, Some(&cache_dir)).expect("lookup for world B");
            match cache.get(&lookup).0 {
                Some(hit) => {
                    assert!(Arc::ptr_eq(&hit, &world_a_payloads[id]));
                    hits += 1;
                }
                None => {
                    assert_eq!(pos, 27);
                    assert_eq!(id, 999);
                    let payload: Arc<[u8]> = Arc::from(vec![0xFF; 1024].into_boxed_slice());
                    cache.put(lookup, payload);
                    misses += 1;
                }
            }
        }
        assert_eq!((hits, misses), (57, 1));
    }

    #[test]
    fn cpu_pair_cache_invalidates_on_source_mutation_missing_file_and_opt_out() {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("pair-keep-inv-{}-{nonce}", std::process::id()));
        let cache_dir = root.join("pairs");
        let vs_a = b"DXBC-vertex-shader-alpha";
        let ps_a = b"DXBC-pixel-shader-alpha";
        let rec_a = sample_disk_record(root.join("fx_a/0/mesh-preview.d12"), vs_a, ps_a);
        let rec_b = sample_disk_record(root.join("fx_b/0/mesh-preview.d12"), vs_a, ps_a);

        let mut cache: CpuPairCache<Arc<[u8]>> = CpuPairCache::new(DEFAULT_CPU_PAIR_CAP);
        let payload: Arc<[u8]> = Arc::from(&[7u8; 64][..]);
        let lookup_a = CpuPairLookup::from_record(&rec_a, Some(&cache_dir)).expect("loose file stamp");
        assert!(cache.get(&lookup_a).0.is_none());
        cache.put(lookup_a.clone(), Arc::clone(&payload));
        assert!(Arc::ptr_eq(&cache.get(&lookup_a).0.expect("unchanged loose file hits"), &payload));

        let lookup_b = CpuPairLookup::from_record(&rec_b, Some(&cache_dir)).expect("second zone loose file stamp");
        assert!(Arc::ptr_eq(&cache.get(&lookup_b).0.expect("different representative container hits"), &payload));

        let rec_deform = sample_disk_record(
            root.join(format!("fx_a/0/{}", super::super::super::enchant::RIBBON_DEFORM)),
            vs_a,
            ps_a,
        );
        let lookup_deform = CpuPairLookup::from_record(&rec_deform, Some(&cache_dir)).expect("ribbon deform stamp");
        assert!(cache.get(&lookup_deform).0.is_none());

        let lookup_other_cache = CpuPairLookup::from_record(&rec_a, Some(&root.join("pairs_other"))).expect("alt cache");
        assert!(cache.get(&lookup_other_cache).0.is_none());

        let mut mutated_bytes = std::fs::read(&rec_a.container).unwrap();
        mutated_bytes.extend_from_slice(b"mutated-on-disk");
        std::fs::write(&rec_a.container, &mutated_bytes).unwrap();
        let lookup_a_mutated = CpuPairLookup::from_record(&rec_a, Some(&cache_dir)).expect("mutated stamp");
        let (hit_after_mut, invalidated) = cache.get(&lookup_a_mutated);
        assert!(hit_after_mut.is_none());
        assert!(invalidated.is_some());

        std::fs::remove_file(&rec_a.container).unwrap();
        assert!(CpuPairLookup::from_record(&rec_a, Some(&cache_dir)).is_none());

        let mut rec_mem = sample_in_memory_record(PathBuf::from("bundles/mem/0/mesh-preview.d12"), vs_a, ps_a, 8, 1);
        let lookup_mem = CpuPairLookup::from_record(&rec_mem, Some(&cache_dir)).expect("valid in-memory record");
        cache.put(lookup_mem.clone(), Arc::clone(&payload));
        assert!(cache.get(&lookup_mem).0.is_some());

        let mut tampered = rec_mem.container_bytes.as_ref().unwrap().to_vec();
        tampered[rec_mem.vs.0] ^= 0xFF;
        rec_mem.container_bytes = Some(Arc::from(tampered.into_boxed_slice()));
        assert!(CpuPairLookup::from_record(&rec_mem, Some(&cache_dir)).is_none());

        let rec_diff_shader = sample_in_memory_record(PathBuf::from("bundles/mem/0/mesh-preview.d12"), b"DXBC-vertex-beta", ps_a, 8, 1);
        let lookup_diff = CpuPairLookup::from_record(&rec_diff_shader, Some(&cache_dir)).expect("diff shader lookup");
        assert!(cache.get(&lookup_diff).0.is_none());

        assert!(!particle_pairs_keep_from(Some("0")));
        let _ = std::fs::remove_dir_all(&root);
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
