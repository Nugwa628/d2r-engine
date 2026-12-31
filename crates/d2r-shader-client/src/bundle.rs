//! Compact cross-platform binary bundle + atomic index for `translated` shader results.
//!
//! Replaces hundreds of per-shader `<kk>/<key>.res.json.zst` files (and 256 hex subdirectories) with
//! two files inside `t-<cache_id>/`:
//! - `bundle.bin`: append-only stream of Zstd-compressed response records (each written with a CRC32).
//! - `bundle.idx`: compact sorted binary index (`key[32] -> (offset, comp_len, raw_len, flags)`),
//!   updated atomically via temp file + atomic replace under an exclusive `bundle.lock`.
//!
//! Crash / torn-write recovery: if `bundle.idx` is missing or structurally invalid (magic, version,
//! length), the reader scans `bundle.bin` sequentially and recovers every complete record.
//!
//! No hashing of data at load time (the risk of a damaged file on disk is accepted): readers compute
//! no CRC32 and no zstd XXH64 content checksum. Writers still write both (cache build time) for older
//! readers. Structure checks stay: magics, versions,
//! lengths, bounds, the record key, the decoded length and decode errors. The validated-artifact
//! digests that index v2 carried (SHA-256 of each artifact's JSON) are no longer read or written: a
//! prepared artifact now carries its own process-local validation mark (`cache.rs`); an older index
//! with digests still parses (its digest section is skipped) and new indexes write an empty section.
//!
//! Toggle: `D2R_TRANSLATED_BUNDLE=0` disables bundle writes and reverts to per-file
//! `.res.json.zst`/`.res.json` caching. Reads always check `bundle.bin` first and fall back to
//! legacy per-file `.res.json.zst` and `.res.json`.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};
use structured_zstd::decoding::{ContentChecksum, StreamingDecoder};
use structured_zstd::encoding::{CompressionLevel, compress_slice_to_vec};

/// Kill-switch: `D2R_TRANSLATED_BUNDLE=0` reverts to legacy per-file `.res.json*` writes.
pub const BUNDLE_ENV: &str = "D2R_TRANSLATED_BUNDLE";
/// Kill-switch: `D2R_SHADER_MEM_CACHE=0` disables the in-memory decoded shader cache.
pub const MEM_CACHE_ENV: &str = "D2R_SHADER_MEM_CACHE";
/// Byte budget in MiB for the in-memory decoded shader cache (default 16; max 64; 0 disables).
pub const MEM_CACHE_MB_ENV: &str = "D2R_SHADER_MEM_CACHE_MB";
const DEFAULT_MEM_CACHE_MB: usize = 16;
const MAX_MEM_CACHE_MB: usize = 64;
// Bound lookup overhead separately, even for tiny responses or unusually long cache paths.
const MAX_MEM_CACHE_ENTRIES: usize = 1024;
const MAX_MEM_CACHE_PATH_BYTES: usize = 4096;

pub const DATA_FILE: &str = "bundle.bin";
pub const INDEX_FILE: &str = "bundle.idx";
pub const LOCK_FILE: &str = "bundle.lock";

const DATA_MAGIC: &[u8; 8] = b"D2RBUN01";
const REC_MAGIC: &[u8; 4] = b"REC1";
const IDX_MAGIC: &[u8; 8] = b"D2RIDX01";
const IDX_VERSION: u32 = 2;
const FLAG_ZSTD: u32 = 1 << 0;

/// Header per record in `bundle.bin`: magic(4) + key(32) + flags(4) + raw_len(4) + comp_len(4) = 48 B.
const REC_HEADER_LEN: usize = 48;
/// Entry size in `bundle.idx`: key(32) + offset(8) + comp_len(4) + raw_len(4) + flags(4) = 52 B.
const IDX_ENTRY_LEN: usize = 52;
/// Index v2 header: magic(8) + version(4) + entry_count(4) + validated_count(4) = 20 B.
const IDX_HEADER_LEN: usize = 20;

pub static BUNDLE_HITS: AtomicU64 = AtomicU64::new(0);
pub static BUNDLE_WRITES: AtomicU64 = AtomicU64::new(0);
pub static BUNDLE_COMPRESSED_BYTES: AtomicU64 = AtomicU64::new(0);
pub static BUNDLE_DECOMPRESSED_BYTES: AtomicU64 = AtomicU64::new(0);
pub static BUNDLE_DECOMPRESS_NS: AtomicU64 = AtomicU64::new(0);
pub static MEM_CACHE_HITS: AtomicU64 = AtomicU64::new(0);
pub static MEM_CACHE_BYTES: AtomicU64 = AtomicU64::new(0);
pub static MEM_CACHE_EVICTIONS: AtomicU64 = AtomicU64::new(0);

/// True unless `D2R_TRANSLATED_BUNDLE=0`.
pub fn on() -> bool {
    std::env::var_os(BUNDLE_ENV).is_none_or(|v| v != "0")
}

/// IEEE 802.3 CRC32 (table-driven, zero extra dependencies). Writers only.
fn crc32(bytes: &[u8]) -> u32 {
    static TABLE: OnceLock<[u32; 256]> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if (c & 1) != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *slot = c;
        }
        t
    });
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc = table[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

/// Parses a 64-char hex SHA-256 key into 32 raw bytes.
pub fn decode_key(hex: &str) -> Option<[u8; 32]> {
    let b = hex.as_bytes();
    if b.len() != 64 {
        return None;
    }
    let val = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = (val(b[i * 2])? << 4) | val(b[i * 2 + 1])?;
    }
    Some(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct IndexEntry {
    key: [u8; 32],
    offset: u64,
    comp_len: u32,
    raw_len: u32,
    flags: u32,
}

#[derive(Clone, Default)]
struct IndexData {
    entries: Vec<IndexEntry>,
}

#[derive(Clone)]
struct CachedIndex {
    stamp: Option<(u64, Option<SystemTime>)>,
    data: IndexData,
}

fn index_cache() -> &'static Mutex<HashMap<PathBuf, CachedIndex>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedIndex>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn file_stamp(path: &Path) -> Option<(u64, Option<SystemTime>)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), m.modified().ok()))
}

fn parse_index_bytes(bytes: &[u8]) -> Option<IndexData> {
    if bytes.len() < 16 + 4 || &bytes[0..8] != IDX_MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
    let (hdr_len, count, val_count) = match version {
        1 => (16usize, u32::from_le_bytes(bytes[12..16].try_into().ok()?) as usize, 0usize),
        IDX_VERSION => {
            if bytes.len() < IDX_HEADER_LEN + 4 {
                return None;
            }
            (
                IDX_HEADER_LEN,
                u32::from_le_bytes(bytes[12..16].try_into().ok()?) as usize,
                u32::from_le_bytes(bytes[16..20].try_into().ok()?) as usize,
            )
        }
        _ => return None,
    };
    let expected = hdr_len
        .checked_add(count.checked_mul(IDX_ENTRY_LEN)?)?
        .checked_add(val_count.checked_mul(32)?)?
        .checked_add(4)?;
    // Structure only (exact length); the trailing CRC32 is not computed on load.
    if bytes.len() != expected {
        return None;
    }
    let mut entries = Vec::with_capacity(count);
    let mut off = hdr_len;
    for _ in 0..count {
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes[off..off + 32]);
        let offset = u64::from_le_bytes(bytes[off + 32..off + 40].try_into().ok()?);
        let comp_len = u32::from_le_bytes(bytes[off + 40..off + 44].try_into().ok()?);
        let raw_len = u32::from_le_bytes(bytes[off + 44..off + 48].try_into().ok()?);
        let flags = u32::from_le_bytes(bytes[off + 48..off + 52].try_into().ok()?);
        entries.push(IndexEntry { key, offset, comp_len, raw_len, flags });
        off += IDX_ENTRY_LEN;
    }
    // The validated-digest section of older indexes is skipped.
    Some(IndexData { entries })
}

fn encode_index_bytes(data: &IndexData) -> Vec<u8> {
    let mut out = Vec::with_capacity(IDX_HEADER_LEN + data.entries.len() * IDX_ENTRY_LEN + 4);
    out.extend_from_slice(IDX_MAGIC);
    out.extend_from_slice(&IDX_VERSION.to_le_bytes());
    out.extend_from_slice(&(data.entries.len() as u32).to_le_bytes());
    // No validated digests (empty section; the format and version are unchanged).
    out.extend_from_slice(&0u32.to_le_bytes());
    for e in &data.entries {
        out.extend_from_slice(&e.key);
        out.extend_from_slice(&e.offset.to_le_bytes());
        out.extend_from_slice(&e.comp_len.to_le_bytes());
        out.extend_from_slice(&e.raw_len.to_le_bytes());
        out.extend_from_slice(&e.flags.to_le_bytes());
    }
    // Written at cache build time for older readers; not checked on load.
    let crc = crc32(&out);
    out.extend_from_slice(&crc.to_le_bytes());
    out
}

/// Scans `bundle.bin` sequentially and recovers every complete record (tolerant of torn tail writes).
/// By structure only (record magic, a bounded length, the whole record present); the
/// record CRC32 is not computed. Returns `(sorted_entries, valid_end_offset)`.
fn recover_index_from_data(data_path: &Path) -> (Vec<IndexEntry>, u64) {
    let Ok(mut f) = File::open(data_path) else {
        return (Vec::new(), 0);
    };
    let mut magic = [0u8; 8];
    if f.read_exact(&mut magic).is_err() || &magic != DATA_MAGIC {
        return (Vec::new(), 0);
    }
    let mut map: HashMap<[u8; 32], IndexEntry> = HashMap::new();
    let mut pos = 8u64;
    let mut hdr = [0u8; REC_HEADER_LEN];
    loop {
        if f.read_exact(&mut hdr).is_err() {
            break;
        }
        if &hdr[0..4] != REC_MAGIC {
            break;
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&hdr[4..36]);
        let flags = u32::from_le_bytes(hdr[36..40].try_into().unwrap());
        let raw_len = u32::from_le_bytes(hdr[40..44].try_into().unwrap());
        let comp_len = u32::from_le_bytes(hdr[44..48].try_into().unwrap());
        // Sanity guard against absurd corrupt length (256 MiB max single shader response).
        if comp_len > (256 << 20) {
            break;
        }
        // The payload and its CRC32 must be present (a torn tail stops here); the CRC is not checked.
        let mut payload_and_crc = vec![0u8; comp_len as usize + 4];
        if f.read_exact(&mut payload_and_crc).is_err() {
            break;
        }
        map.insert(key, IndexEntry { key, offset: pos, comp_len, raw_len, flags });
        pos += REC_HEADER_LEN as u64 + u64::from(comp_len) + 4;
    }
    let mut entries: Vec<IndexEntry> = map.into_values().collect();
    entries.sort_unstable_by_key(|e| e.key);
    (entries, pos)
}

fn load_index_uncached(dir: &Path, parse: impl FnOnce(&[u8]) -> Option<IndexData>) -> CachedIndex {
    // A publisher can replace the index after the read, even while we hold our process-local
    // mutex. Take the stamp from the same open file so old bytes never acquire the new stamp.
    if let Ok(mut file) = File::open(dir.join(INDEX_FILE)) {
        let stamp = file.metadata().ok().map(|m| (m.len(), m.modified().ok()));
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_ok() {
            drop(file);
            if let Some(data) = parse(&bytes) {
                return CachedIndex { stamp, data };
            }
        }
    }
    // A concurrent append during recovery must invalidate the scan on the next lookup.
    let data_path = dir.join(DATA_FILE);
    if data_path.is_file() {
        let stamp = file_stamp(&data_path);
        let (entries, _) = recover_index_from_data(&data_path);
        return CachedIndex { stamp, data: IndexData { entries } };
    }
    CachedIndex { stamp: None, data: IndexData::default() }
}

fn with_cached_index<R>(dir: &Path, f: impl FnOnce(&IndexData) -> R) -> Option<R> {
    let idx_path = dir.join(INDEX_FILE);
    let data_path = dir.join(DATA_FILE);
    let stamp = file_stamp(&idx_path).or_else(|| file_stamp(&data_path))?;
    let mut cache = index_cache().lock().unwrap_or_else(|p| p.into_inner());
    let need_reload = match cache.get(dir) {
        Some(c) => c.stamp != Some(stamp),
        None => true,
    };
    if need_reload {
        cache.insert(dir.to_path_buf(), load_index_uncached(dir, parse_index_bytes));
    }
    cache.get(dir).map(|c| f(&c.data))
}

fn lookup_entry(dir: &Path, key: &[u8; 32]) -> Option<IndexEntry> {
    with_cached_index(dir, |data| {
        data.entries.binary_search_by_key(key, |e| e.key).ok().map(|i| data.entries[i])
    })?
}

/// Returns true if `key_hex` is indexed in `dir/bundle.idx` (or recoverable from `dir/bundle.bin`).
pub fn contains(dir: &Path, key_hex: &str) -> bool {
    let Some(key) = decode_key(key_hex) else { return false };
    lookup_entry(dir, &key).is_some()
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct MemCacheKey {
    dir: PathBuf,
    stamp: (u64, SystemTime),
    flags: u32,
    key: [u8; 32],
    offset: u64,
    comp_len: u32,
    raw_len: u32,
}

struct ByteLruCache {
    budget: usize,
    bytes: usize,
    clock: u64,
    map: HashMap<MemCacheKey, (u64, Arc<[u8]>)>,
    lru: BTreeMap<u64, MemCacheKey>,
}

impl ByteLruCache {
    fn new(budget: usize) -> Self {
        Self {
            budget,
            bytes: 0,
            clock: 0,
            map: HashMap::new(),
            lru: BTreeMap::new(),
        }
    }

    fn get(&mut self, key: &MemCacheKey) -> Option<Arc<[u8]>> {
        let entry = self.map.get_mut(key)?;
        self.lru.remove(&entry.0);
        self.clock = self.clock.wrapping_add(1);
        entry.0 = self.clock;
        self.lru.insert(self.clock, key.clone());
        Some(Arc::clone(&entry.1))
    }

    fn insert(&mut self, key: MemCacheKey, val: Arc<[u8]>) -> (usize, u64) {
        let len = val.len();
        if len == 0 || len > self.budget || key.dir.as_os_str().len() > MAX_MEM_CACHE_PATH_BYTES {
            return (self.bytes, 0);
        }
        if let Some((old_tick, old_val)) = self.map.remove(&key) {
            self.lru.remove(&old_tick);
            self.bytes = self.bytes.saturating_sub(old_val.len());
        }
        let mut evicted = 0u64;
        while self.map.len() >= MAX_MEM_CACHE_ENTRIES || self.bytes.saturating_add(len) > self.budget {
            let Some((_, oldest_key)) = self.lru.pop_first() else { break };
            if let Some((_, old_val)) = self.map.remove(&oldest_key) {
                self.bytes = self.bytes.saturating_sub(old_val.len());
                evicted += 1;
            }
        }
        self.clock = self.clock.wrapping_add(1);
        self.bytes = self.bytes.saturating_add(len);
        self.lru.insert(self.clock, key.clone());
        self.map.insert(key, (self.clock, val));
        (self.bytes, evicted)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }

    #[cfg(test)]
    fn bytes(&self) -> usize {
        self.bytes
    }
}

fn parse_mem_cache_budget_bytes(enabled: Option<&OsStr>, mb: Option<&OsStr>) -> usize {
    if enabled.is_some_and(|v| v.to_str().is_some_and(|s| s.trim() == "0")) {
        return 0;
    }
    let mib = mb
        .and_then(|v| v.to_str())
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_MEM_CACHE_MB);
    mib.min(MAX_MEM_CACHE_MB) * 1024 * 1024
}

fn mem_cache() -> Option<&'static Mutex<ByteLruCache>> {
    static CACHE: OnceLock<Option<Mutex<ByteLruCache>>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let budget = parse_mem_cache_budget_bytes(
                std::env::var_os(MEM_CACHE_ENV).as_deref(),
                std::env::var_os(MEM_CACHE_MB_ENV).as_deref(),
            );
            (budget > 0).then(|| Mutex::new(ByteLruCache::new(budget)))
        })
        .as_ref()
}

struct ReadCounters<'a> {
    bundle_hits: &'a AtomicU64,
    mem_hits: &'a AtomicU64,
    mem_bytes: &'a AtomicU64,
    mem_evictions: &'a AtomicU64,
}

fn global_counters() -> ReadCounters<'static> {
    ReadCounters {
        bundle_hits: &BUNDLE_HITS,
        mem_hits: &MEM_CACHE_HITS,
        mem_bytes: &MEM_CACHE_BYTES,
        mem_evictions: &MEM_CACHE_EVICTIONS,
    }
}

fn get_shared_with(
    dir: &Path,
    key_hex: &str,
    cache: Option<&Mutex<ByteLruCache>>,
    counters: &ReadCounters<'_>,
) -> std::io::Result<Option<Arc<[u8]>>> {
    let Some(key) = decode_key(key_hex) else { return Ok(None) };
    let Some(entry) = lookup_entry(dir, &key) else { return Ok(None) };
    let data_path = dir.join(DATA_FILE);
    // The index can survive a removed or truncated data file. Reuse an immutable
    // response only for a matching data generation, or do the normal disk read.
    let cached = cache.and_then(|cache| {
        let (size, modified) = file_stamp(&data_path)?;
        let mem_key = MemCacheKey {
            dir: dir.to_path_buf(),
            stamp: (size, modified?),
            flags: entry.flags,
            key,
            offset: entry.offset,
            comp_len: entry.comp_len,
            raw_len: entry.raw_len,
        };
        Some((cache, mem_key))
    });
    if let Some((cache, mem_key)) = &cached {
        let mut guard = cache.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(hit) = guard.get(mem_key) {
            counters.mem_hits.fetch_add(1, Ordering::Relaxed);
            return Ok(Some(hit));
        }
    }
    let mut f = match File::open(&data_path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    f.seek(SeekFrom::Start(entry.offset))?;
    let total = REC_HEADER_LEN + entry.comp_len as usize + 4;
    let mut buf = vec![0u8; total];
    if f.read_exact(&mut buf).is_err() {
        return Ok(None);
    }
    if &buf[0..4] != REC_MAGIC || &buf[4..36] != &key {
        return Ok(None);
    }
    let payload = &buf[REC_HEADER_LEN..REC_HEADER_LEN + entry.comp_len as usize];
    let t0 = std::time::Instant::now();
    let decoded = if (entry.flags & FLAG_ZSTD) != 0 {
        let mut plain = Vec::new();
        // A decoder panic on a damaged record is a miss, not a crash.
        let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut frames = StreamingDecoder::new(payload);
            frames.decoder_mut().set_content_checksum(ContentChecksum::None);
            frames.read_to_end(&mut plain).map(drop)
        }));
        match read {
            Ok(r) => r?,
            Err(_) => {
                eprintln!("shader-client bundle: zstd decoder panicked on a record; treated as a miss");
                return Ok(None);
            }
        }
        plain
    } else {
        payload.to_vec()
    };
    if decoded.len() != entry.raw_len as usize {
        return Ok(None);
    }
    let ns = t0.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
    counters.bundle_hits.fetch_add(1, Ordering::Relaxed);
    BUNDLE_COMPRESSED_BYTES.fetch_add(u64::from(entry.comp_len), Ordering::Relaxed);
    BUNDLE_DECOMPRESSED_BYTES.fetch_add(u64::from(entry.raw_len), Ordering::Relaxed);
    BUNDLE_DECOMPRESS_NS.fetch_add(ns, Ordering::Relaxed);
    let shared: Arc<[u8]> = Arc::from(decoded);
    if let Some((cache, mem_key)) = cached {
        let mut guard = cache.lock().unwrap_or_else(|p| p.into_inner());
        let (cur_bytes, evicted) = guard.insert(mem_key, Arc::clone(&shared));
        counters.mem_bytes.store(cur_bytes as u64, Ordering::Relaxed);
        if evicted > 0 {
            counters.mem_evictions.fetch_add(evicted, Ordering::Relaxed);
        }
    }
    Ok(Some(shared))
}

/// Reads the response JSON bytes as a shared buffer from RAM cache or `dir/bundle.bin`.
pub(crate) fn get_shared(dir: &Path, key_hex: &str) -> std::io::Result<Option<Arc<[u8]>>> {
    get_shared_with(dir, key_hex, mem_cache(), &global_counters())
}

/// Reads the response JSON bytes for `key_hex` from `dir/bundle.bin`. Structure
/// checks only (record magic and key, decode errors, decoded length); no CRC32, no XXH64 checksum.
pub fn get(dir: &Path, key_hex: &str) -> std::io::Result<Option<Vec<u8>>> {
    Ok(get_shared(dir, key_hex)?.map(|b| b.to_vec()))
}

/// Atomically replaces `dst` with `tmp` across Windows and Unix.
fn replace_atomic(tmp: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
        const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn MoveFileExW(src: *const u16, dst: *const u16, flags: u32) -> i32;
        }
        let src_w: Vec<u16> = tmp.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let dst_w: Vec<u16> = dst.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // Retry briefly if an antivirus or concurrent reader briefly holds the old index file.
        for attempt in 0..20 {
            // SAFETY: null-terminated UTF-16 paths valid for the duration of the call.
            let ok = unsafe {
                MoveFileExW(src_w.as_ptr(), dst_w.as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)
            };
            if ok != 0 {
                return Ok(());
            }
            let err = std::io::Error::last_os_error();
            if matches!(err.raw_os_error(), Some(5 | 32)) && attempt < 19 {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            return Err(err);
        }
        Err(std::io::Error::last_os_error())
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(tmp, dst)
    }
}

fn write_index_atomic(idx_path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = idx_path.parent().ok_or_else(|| std::io::Error::other("no index parent"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".bundle.idx.{}.{}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    {
        let mut f = File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if let Err(e) = replace_atomic(&tmp, idx_path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

struct BundleLock(PathBuf, Option<File>);

impl BundleLock {
    fn acquire(dir: &Path) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(LOCK_FILE);
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        loop {
            let mut o = OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                const GENERIC_WRITE: u32 = 0x4000_0000;
                const DELETE: u32 = 0x0001_0000;
                const FILE_SHARE_READ: u32 = 0x1;
                const FILE_SHARE_DELETE: u32 = 0x4;
                const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
                o.access_mode(GENERIC_WRITE | DELETE)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
                    .custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
            }
            match o.open(&path) {
                Ok(mut f) => {
                    let _ = write!(f, "{}", std::process::id());
                    return Ok(Self(path, Some(f)));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists || e.raw_os_error() == Some(5) => {
                    let stale = std::fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age.as_secs() > 60);
                    if stale {
                        let _ = std::fs::remove_file(&path);
                        continue;
                    }
                    if std::time::Instant::now() >= deadline {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            format!("timed out waiting for {}", path.display()),
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for BundleLock {
    fn drop(&mut self) {
        let delete_on_close = cfg!(windows) && self.1.is_some();
        drop(self.1.take());
        if !delete_on_close {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

/// Appends one compressed response record to `dir/bundle.bin` and atomically updates `dir/bundle.idx`.
/// Deduplicates if `key_hex` is already present in the index.
pub fn put(dir: &Path, key_hex: &str, json_bytes: &[u8]) -> std::io::Result<()> {
    let key = decode_key(key_hex)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("invalid key {key_hex:?}")))?;
    // An encoder panic stores the record uncompressed (flags 0; the reader accepts both) instead of crashing.
    let (compressed, flags) =
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| compress_slice_to_vec(json_bytes, CompressionLevel::from_level(crate::rpc::COMPRESS_LEVEL)))) {
            Ok(c) => (c, FLAG_ZSTD),
            Err(_) => {
                eprintln!("shader-client bundle: zstd encoder panicked; record stored uncompressed");
                (json_bytes.to_vec(), 0)
            }
        };
    let raw_len = u32::try_from(json_bytes.len())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "response exceeds 4 GiB"))?;
    let comp_len = u32::try_from(compressed.len())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "compressed response exceeds 4 GiB"))?;

    // Build full record buffer before taking the lock so the lock is held only for disk I/O.
    let mut rec = Vec::with_capacity(REC_HEADER_LEN + compressed.len() + 4);
    rec.extend_from_slice(REC_MAGIC);
    rec.extend_from_slice(&key);
    rec.extend_from_slice(&flags.to_le_bytes());
    rec.extend_from_slice(&raw_len.to_le_bytes());
    rec.extend_from_slice(&comp_len.to_le_bytes());
    rec.extend_from_slice(&compressed);
    // Written at cache build time for older readers; not checked on load.
    let rec_crc = crc32(&rec);
    rec.extend_from_slice(&rec_crc.to_le_bytes());

    let _lock = BundleLock::acquire(dir)?;
    let data_path = dir.join(DATA_FILE);
    let idx_path = dir.join(INDEX_FILE);

    // Load authoritative index under lock (recovering from bundle.bin if idx is missing/corrupt).
    let (mut index, recovered_end) = match std::fs::read(&idx_path).ok().and_then(|b| parse_index_bytes(&b)) {
        Some(data) => (data, None),
        None if data_path.is_file() => {
            let (entries, valid_end) = recover_index_from_data(&data_path);
            (IndexData { entries }, Some(valid_end))
        }
        None => (IndexData::default(), None),
    };

    if index.entries.binary_search_by_key(&key, |e| e.key).is_ok() {
        return Ok(());
    }

    let mut data = OpenOptions::new().create(true).read(true).write(true).open(&data_path)?;
    let mut len = data.metadata()?.len();
    if let Some(valid_end) = recovered_end {
        if valid_end >= 8 && valid_end < len {
            data.set_len(valid_end)?;
            len = valid_end;
        } else if valid_end == 0 {
            data.set_len(0)?;
            len = 0;
        }
    }
    if len == 0 {
        data.seek(SeekFrom::Start(0))?;
        data.write_all(DATA_MAGIC)?;
        len = DATA_MAGIC.len() as u64;
    }
    let offset = len;
    data.seek(SeekFrom::Start(offset))?;
    data.write_all(&rec)?;
    data.sync_data()?;

    let pos = index.entries.binary_search_by_key(&key, |e| e.key).unwrap_err();
    index.entries.insert(pos, IndexEntry { key, offset, comp_len, raw_len, flags });
    let idx_bytes = encode_index_bytes(&index);
    write_index_atomic(&idx_path, &idx_bytes)?;

    BUNDLE_WRITES.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut cache) = index_cache().lock() {
        cache.insert(dir.to_path_buf(), CachedIndex { stamp: file_stamp(&idx_path), data: index });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("translated-bundle-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn key_hex(n: u64) -> String {
        crate::sha256(&n.to_le_bytes())
    }

    #[test]
    fn roundtrip_dedup_and_only_two_files_on_disk() {
        let dir = scratch("roundtrip");
        let p1 = serde_json::to_vec(&serde_json::json!({
            "ok": { "spirv": vec![0x0723_0203u32; 2048], "tag": "shader-1" }
        }))
        .unwrap();
        let p2 = serde_json::to_vec(&serde_json::json!({
            "ok": { "spirv": vec![0x0001_0005u32; 1024], "tag": "shader-2" }
        }))
        .unwrap();
        let k1 = key_hex(1);
        let k2 = key_hex(2);
        let k_missing = key_hex(999);

        assert!(!contains(&dir, &k1));
        assert_eq!(get(&dir, &k1).unwrap(), None);

        put(&dir, &k1, &p1).unwrap();
        put(&dir, &k2, &p2).unwrap();
        let len_after_two = std::fs::metadata(dir.join(DATA_FILE)).unwrap().len();
        // Duplicate put must be a no-op (no extra bytes appended).
        put(&dir, &k1, &p1).unwrap();
        assert_eq!(std::fs::metadata(dir.join(DATA_FILE)).unwrap().len(), len_after_two);

        assert!(contains(&dir, &k1));
        assert!(contains(&dir, &k2));
        assert!(!contains(&dir, &k_missing));
        assert_eq!(get(&dir, &k1).unwrap().as_deref(), Some(p1.as_slice()));
        assert_eq!(get(&dir, &k2).unwrap().as_deref(), Some(p2.as_slice()));
        assert_eq!(get(&dir, &k_missing).unwrap(), None);

        // Exactly two files on disk (bundle.bin + bundle.idx), zero per-shader files or subdirs.
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, vec![DATA_FILE.to_string(), INDEX_FILE.to_string()]);

        // The index carries no validated digests (an empty section).
        let idx = std::fs::read(dir.join(INDEX_FILE)).unwrap();
        assert_eq!(&idx[16..20], &0u32.to_le_bytes(), "empty validated section");
        index_cache().lock().unwrap().remove(&dir);
        assert_eq!(get(&dir, &k1).unwrap().as_deref(), Some(p1.as_slice()));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovers_from_corrupt_index_and_torn_data_tail() {
        let dir = scratch("recovery");
        let payloads: Vec<(String, Vec<u8>)> = (0..6u64)
            .map(|i| {
                (
                    key_hex(100 + i),
                    format!(r#"{{"ok":{{"id":{i},"blob":"{}"}}}}"#, "shaderdata".repeat(120)).into_bytes(),
                )
            })
            .collect();
        for (k, p) in &payloads {
            put(&dir, k, p).unwrap();
        }

        // Simulate a crash mid-append (garbage torn tail in bundle.bin) AND corrupt bundle.idx.
        {
            let mut f = OpenOptions::new().append(true).open(dir.join(DATA_FILE)).unwrap();
            f.write_all(b"REC1partial_torn_record_without_crc").unwrap();
        }
        std::fs::write(dir.join(INDEX_FILE), b"CORRUPTED_INDEX").unwrap();
        index_cache().lock().unwrap().remove(&dir);

        // Reader must transparently recover all 6 committed records from bundle.bin!
        for (k, p) in &payloads {
            assert_eq!(get(&dir, k).unwrap().as_deref(), Some(p.as_slice()), "recovered {k}");
        }

        // Next put truncates the torn tail cleanly and writes a valid bundle.idx again.
        let k_new = key_hex(777);
        let p_new = br#"{"ok":{"id":777}}"#.to_vec();
        put(&dir, &k_new, &p_new).unwrap();
        assert!(parse_index_bytes(&std::fs::read(dir.join(INDEX_FILE)).unwrap()).is_some());
        assert_eq!(get(&dir, &k_new).unwrap().as_deref(), Some(p_new.as_slice()));
        for (k, p) in &payloads {
            assert_eq!(get(&dir, k).unwrap().as_deref(), Some(p.as_slice()));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn index_replaced_during_parse_is_visible_on_next_lookup() {
        let dir = scratch("replace-during-parse");
        let (a, b) = (key_hex(1), key_hex(2));
        put(&dir, &a, b"first").unwrap();
        let path = dir.join(INDEX_FILE);
        let first = std::fs::read(&path).unwrap();
        put(&dir, &b, b"second").unwrap();
        let second = std::fs::read(&path).unwrap();
        // Both records have been appended. Publish the second index as an external writer
        // would, without updating this process's cache. Different lengths avoid clock assumptions.
        write_index_atomic(&path, &first).unwrap();
        let snapshot = load_index_uncached(&dir, |bytes| {
            assert_eq!(bytes, first.as_slice());
            write_index_atomic(&path, &second).unwrap();
            parse_index_bytes(bytes)
        });
        assert_eq!(snapshot.data.entries.len(), 1);
        index_cache().lock().unwrap().insert(dir.clone(), snapshot);
        assert!(contains(&dir, &b));
        assert_eq!(get(&dir, &b).unwrap().unwrap().as_slice(), b"second");
        assert_eq!(get(&dir, &a).unwrap().unwrap().as_slice(), b"first");
        index_cache().lock().unwrap().remove(&dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_writers_are_atomic_and_lossless() {
        let dir = scratch("concurrent");
        std::thread::scope(|s| {
            for t in 0..8u64 {
                let d = dir.clone();
                s.spawn(move || {
                    for i in 0..5u64 {
                        let id = t * 10 + i;
                        let k = key_hex(1000 + id);
                        let p = format!(r#"{{"ok":{{"worker":{t},"item":{i}}}}}"#).into_bytes();
                        put(&d, &k, &p).unwrap();
                    }
                });
            }
        });
        index_cache().lock().unwrap().remove(&dir);
        for t in 0..8u64 {
            for i in 0..5u64 {
                let id = t * 10 + i;
                let k = key_hex(1000 + id);
                let want = format!(r#"{{"ok":{{"worker":{t},"item":{i}}}}}"#).into_bytes();
                assert_eq!(get(&dir, &k).unwrap().as_deref(), Some(want.as_slice()));
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Loads compute no CRC32 and no zstd checksum: a wrong index CRC, a wrong record CRC and an
    /// older v2 index with validated digests all still read; structure damage
    /// (length, magic, key, truncation) is still refused or recovered, never a panic.
    #[test]
    fn loads_check_structure_only() {
        let dir = scratch("nohash1209");
        let k1 = key_hex(11);
        let p1 = format!(r#"{{"ok":{{"wgsl":"{}"}}}}"#, "fn main() {}".repeat(200)).into_bytes();
        put(&dir, &k1, &p1).unwrap();
        let idx_path = dir.join(INDEX_FILE);
        let good_idx = std::fs::read(&idx_path).unwrap();
        // A wrong trailing index CRC still parses.
        let mut idx = good_idx.clone();
        let n = idx.len();
        idx[n - 1] ^= 0xFF;
        assert!(parse_index_bytes(&idx).is_some(), "index CRC not checked on load");
        // An older v2 index with two validated digests: the section is skipped.
        let mut old = good_idx[..n - 4].to_vec();
        old[16..20].copy_from_slice(&2u32.to_le_bytes());
        old.extend_from_slice(&[7u8; 64]);
        old.extend_from_slice(&crc32(&old).to_le_bytes());
        assert_eq!(parse_index_bytes(&old).map(|d| d.entries.len()), Some(1));
        // Structure: a wrong length or magic is refused.
        assert!(parse_index_bytes(&good_idx[..n - 1]).is_none(), "length");
        let mut bad_magic = good_idx.clone();
        bad_magic[0] ^= 1;
        assert!(parse_index_bytes(&bad_magic).is_none(), "magic");
        // A wrong record CRC (last 4 bytes of the record) still reads.
        let data_path = dir.join(DATA_FILE);
        let mut data = std::fs::read(&data_path).unwrap();
        let m = data.len();
        data[m - 1] ^= 0xFF;
        std::fs::write(&data_path, &data).unwrap();
        index_cache().lock().unwrap().remove(&dir);
        assert_eq!(get(&dir, &k1).unwrap().as_deref(), Some(p1.as_slice()), "record CRC not checked on load");
        // Recovery (no index) accepts the same record by structure.
        std::fs::remove_file(&idx_path).unwrap();
        index_cache().lock().unwrap().remove(&dir);
        assert_eq!(recover_index_from_data(&data_path).0.len(), 1);
        assert_eq!(get(&dir, &k1).unwrap().as_deref(), Some(p1.as_slice()));
        // A truncated record is refused (and stops the recovery scan).
        std::fs::write(&data_path, &data[..m - 10]).unwrap();
        index_cache().lock().unwrap().remove(&dir);
        assert_eq!(recover_index_from_data(&data_path).0.len(), 0);
        assert_eq!(get(&dir, &k1).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn byte_lru_cache_cap_eviction_and_oversized() {
        let mk = |n: u8, len: u32| MemCacheKey {
            dir: PathBuf::from("d"),
            stamp: (100, SystemTime::UNIX_EPOCH),
            flags: 0,
            key: [n; 32],
            offset: u64::from(n) * 100,
            comp_len: len,
            raw_len: len,
        };
        let mut lru = ByteLruCache::new(100);
        let k1 = mk(1, 40);
        let k2 = mk(2, 40);
        let k3 = mk(3, 40);
        let k_big = mk(9, 101);

        assert_eq!(lru.insert(k1.clone(), Arc::from(vec![1u8; 40])), (40, 0));
        assert_eq!(lru.insert(k2.clone(), Arc::from(vec![2u8; 40])), (80, 0));
        assert_eq!(lru.len(), 2);

        // Oversized entry must be skipped without evicting existing entries.
        assert_eq!(lru.insert(k_big.clone(), Arc::from(vec![9u8; 101])), (80, 0));
        assert!(lru.get(&k_big).is_none());
        assert_eq!(lru.len(), 2);

        // Touch k1 so k2 becomes least-recently used.
        assert!(lru.get(&k1).is_some());
        assert_eq!(lru.insert(k3.clone(), Arc::from(vec![3u8; 40])), (80, 1));
        assert!(lru.get(&k2).is_none(), "LRU entry k2 must be evicted");
        assert!(lru.get(&k1).is_some(), "recently used k1 must remain");
        assert!(lru.get(&k3).is_some(), "newly inserted k3 must remain");
        assert_eq!(lru.bytes(), 80);

        let mut many = ByteLruCache::new(1 << 20);
        for n in 0..=MAX_MEM_CACHE_ENTRIES {
            let mut k = mk(1, 1);
            k.offset = n as u64;
            many.insert(k, Arc::from([1u8]));
        }
        assert_eq!(many.len(), MAX_MEM_CACHE_ENTRIES);
        assert_eq!(many.bytes(), MAX_MEM_CACHE_ENTRIES);
        assert!(many.get(&MemCacheKey { offset: 0, ..mk(1, 1) }).is_none());
        assert_eq!(many.insert(mk(3, 0), Arc::from([])), (MAX_MEM_CACHE_ENTRIES, 0));
    }

    #[test]
    fn mem_cache_respects_truncated_or_removed_bundle_with_intact_index() {
        let dir = scratch("mem-replaced");
        let key = key_hex(9487);
        let payload = br#"{"ok":{"shader":"cached"}}"#;
        put(&dir, &key, payload).unwrap();
        let data = dir.join(DATA_FILE);
        let cache = Mutex::new(ByteLruCache::new(4096));
        let disk = AtomicU64::new(0);
        let hits = AtomicU64::new(0);
        let bytes = AtomicU64::new(0);
        let evictions = AtomicU64::new(0);
        let counters = ReadCounters {
            bundle_hits: &disk,
            mem_hits: &hits,
            mem_bytes: &bytes,
            mem_evictions: &evictions,
        };
        let read = || get_shared_with(&dir, &key, Some(&cache), &counters).unwrap();
        assert_eq!(read().as_deref(), Some(payload.as_slice()));
        assert_eq!(read().as_deref(), Some(payload.as_slice()));
        assert_eq!(hits.load(Ordering::Relaxed), 1);
        std::fs::write(&data, DATA_MAGIC).unwrap();
        assert!(read().is_none());
        std::fs::remove_file(&data).unwrap();
        assert!(read().is_none());
        assert_eq!(hits.load(Ordering::Relaxed), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mem_cache_opt_out_and_env_parsing() {
        assert_eq!(parse_mem_cache_budget_bytes(None, None), 16 * 1024 * 1024);
        assert_eq!(parse_mem_cache_budget_bytes(Some(OsStr::new("1")), None), 16 * 1024 * 1024);
        assert_eq!(parse_mem_cache_budget_bytes(Some(OsStr::new("0")), None), 0);
        assert_eq!(parse_mem_cache_budget_bytes(Some(OsStr::new(" 0 ")), Some(OsStr::new("512"))), 0);
        assert_eq!(parse_mem_cache_budget_bytes(None, Some(OsStr::new("0"))), 0);
        assert_eq!(parse_mem_cache_budget_bytes(None, Some(OsStr::new("64"))), 64 * 1024 * 1024);
        assert_eq!(parse_mem_cache_budget_bytes(None, Some(OsStr::new("invalid"))), 16 * 1024 * 1024);

        assert_eq!(parse_mem_cache_budget_bytes(None, Some(OsStr::new("9999"))), 64 * 1024 * 1024);

        let dir = scratch("mem-opt-out");
        let k = key_hex(4242);
        let payload = br#"{"ok":{"shader":"opt-out-check"}}"#.to_vec();
        put(&dir, &k, &payload).unwrap();

        let disk_hits = AtomicU64::new(0);
        let mem_hits = AtomicU64::new(0);
        let mem_bytes = AtomicU64::new(0);
        let mem_evictions = AtomicU64::new(0);
        let counters = ReadCounters {
            bundle_hits: &disk_hits,
            mem_hits: &mem_hits,
            mem_bytes: &mem_bytes,
            mem_evictions: &mem_evictions,
        };
        let a = get_shared_with(&dir, &k, None, &counters).unwrap().unwrap();
        let b = get_shared_with(&dir, &k, None, &counters).unwrap().unwrap();
        assert_eq!(&*a, payload.as_slice());
        assert_eq!(&*b, payload.as_slice());
        assert!(!Arc::ptr_eq(&a, &b));
        assert_eq!(disk_hits.load(Ordering::Relaxed), 2);
        assert_eq!(mem_hits.load(Ordering::Relaxed), 0);
        assert_eq!(mem_bytes.load(Ordering::Relaxed), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mem_cache_hit_miss_and_speedup() {
        let dir = scratch("mem-speedup");
        let k = key_hex(9001);
        let mut payload = Vec::with_capacity(600 * 1024);
        payload.extend_from_slice(br#"{"ok":{"wgsl":""#);
        for i in 0..18_000u32 {
            payload.extend_from_slice(format!("let v{i}: f32 = f32({i}) * 0.5;\\n").as_bytes());
        }
        payload.extend_from_slice(br#""}}"#);
        assert!(payload.len() >= 512 * 1024, "payload >= 512 KiB");
        put(&dir, &k, &payload).unwrap();

        let local = Mutex::new(ByteLruCache::new(16 * 1024 * 1024));
        let disk_hits = AtomicU64::new(0);
        let mem_hits = AtomicU64::new(0);
        let mem_bytes = AtomicU64::new(0);
        let mem_evictions = AtomicU64::new(0);
        let counters = ReadCounters {
            bundle_hits: &disk_hits,
            mem_hits: &mem_hits,
            mem_bytes: &mem_bytes,
            mem_evictions: &mem_evictions,
        };

        let t_miss0 = std::time::Instant::now();
        let first = get_shared_with(&dir, &k, Some(&local), &counters).unwrap().unwrap();
        let miss_us = t_miss0.elapsed().as_secs_f64() * 1e6;
        assert_eq!(&*first, payload.as_slice());
        assert_eq!(disk_hits.load(Ordering::Relaxed), 1);
        assert_eq!(mem_hits.load(Ordering::Relaxed), 0);
        assert_eq!(mem_bytes.load(Ordering::Relaxed), payload.len() as u64);

        const ITERS: u64 = 20;
        let t_hit0 = std::time::Instant::now();
        for _ in 0..ITERS {
            let hit = get_shared_with(&dir, &k, Some(&local), &counters).unwrap().unwrap();
            assert!(Arc::ptr_eq(&first, &hit), "RAM cache hit must reuse Arc<[u8]> without cloning");
        }
        let hit_us = (t_hit0.elapsed().as_secs_f64() * 1e6) / ITERS as f64;
        assert_eq!(disk_hits.load(Ordering::Relaxed), 1, "BUNDLE_HITS must count only disk decompressions");
        assert_eq!(mem_hits.load(Ordering::Relaxed), ITERS);

        if mem_cache().is_some() {
            let g1 = get_shared(&dir, &k).unwrap().unwrap();
            let g2 = get_shared(&dir, &k).unwrap().unwrap();
            assert!(Arc::ptr_eq(&g1, &g2));
            assert!(MEM_CACHE_HITS.load(Ordering::Relaxed) >= 1);
            assert!(MEM_CACHE_BYTES.load(Ordering::Relaxed) >= payload.len() as u64);
        }

        let speedup = if hit_us > 0.0 { miss_us / hit_us } else { f64::INFINITY };
        eprintln!(
            "MEM_CACHE_BENCH payload={} KiB disk_decompress={miss_us:.1} us mem_hit_avg={hit_us:.2} us speedup={speedup:.1}x",
            payload.len() / 1024
        );
        // The Arc identity and exact disk/memory counts above test reuse deterministically.
        // Leave wall-time ratios diagnostic so scheduler noise cannot fail a correct read.
        let _ = std::fs::remove_dir_all(&dir);
    }
}
