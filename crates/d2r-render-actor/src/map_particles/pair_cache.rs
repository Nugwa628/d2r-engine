//! prep P4 (B12 start-up time): the controlled preparation of every particle shader pair
//! (`prepare_controlled_graphics`, the in-process Iridia translation) kept on disk. The first
//! start translates and stores; later starts load the stored `PreparedGraphics`.
//!
//! Off unless the process calls [`enable`] (the viewer does, with `<prepared cache>/pairs`),
//! so tests and other tools always translate. Each preparation call captures the directory once
//! ([`current`]) and hands it to its translation threads.
//!
//! Key = SHA-256 over [`VERSION`], the Iridia converter identity (`lift::converter_identity`:
//! adapter and compute revisions, patched crate directories, consumed build identity or the
//! translator source identity (start; before: the executable's SHA-256)), the profile, both source identities (resource and DXBC digests), both
//! caller contracts, the draw contract and the target. Entry `<key>.json` = 64 hex digits of the
//! SHA-256 of the rest, then the serialized `PreparedGraphics`; written to a temporary file and
//! renamed. A load is accepted only when the digest matches, it parses and `validate_for_profile`
//! (profile, both source identities, `validate_artifact`) passes; the caller contracts, draw
//! contract and target are part of the key. Anything else translates again and rewrites the entry. The digest protects integrity, not authenticity: the cache has the trust of the
//! executable's folder (as the DXIL cache and the prepared cache).
//!
//! deps 1209 (user rule 2026-12-09: no hashing of data at load time or at run time; hashing
//! only when a cache is built): a load computes no digest at all. The entry digest field, the v2
//! archive trailer SHA-256 and the zstd XXH64 content checksum are still written (cache build time,
//! format compatibility) but never checked: decoders run with `ContentChecksum::None`, a damaged
//! file on disk is accepted risk (user decision). Structure checks stay (magic, version, lengths,
//! bounds, decode errors, JSON parse). Validation is a store-time step: an entry validated when it
//! was stored carries a mark (the archive's marks section, `MARKS_MAGIC`, trusted when its count
//! matches the records; a per-file entry carries [`STORE_MARK`] in place of its digest) and a
//! load compares only its profile and both source identities. An entry without a mark (archives and
//! files written before 1209) is a miss: the caller prepares again and stores (validation at store
//! time), so a load never runs `validate_artifact`.
//!
//! Memory: a loaded entry replaces the translation result one to one (no extra copy is kept).

use d2r_shader_iridia::stage_link::DrawContract;
use d2r_shader_iridia::resource_contract::CallerContract;
use d2r_shader_iridia::{PreparedGraphics, SourceShader, TargetContract};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, RwLock};
use structured_zstd::decoding::{ContentChecksum, FrameDecoder, StreamingDecoder};
use structured_zstd::encoding::{CompressionLevel, CompressionParameters, StreamingEncoder};

/// Bump when the stored bytes change for the same inputs and converter identity.
pub const VERSION: u32 = 1;

/// Compress `pairs` entries with Zstd level 5 (`<key>.json.zst`) by default
/// (fast ~1 GB/s decompression, ~8-10x smaller on disk; backward-compatible read of legacy `.json`).
/// Off: `D2R_PAIRS_COMPRESS=0`.
pub const COMPRESS_ENV: &str = "D2R_PAIRS_COMPRESS";
const ZSTD_LEVEL: i32 = 5;

/// Pack all `pairs` entries into one solid Zstd archive `bundle.zstb`
/// (~145 files -> 1 file, 1 file open + 1 Zstd decode on warm start).
/// Format v2 (`D2R_PAIRS_DEDUP=0` falls back to v1): deduplicates shared `vertex`/`fragment`
/// shaders into a content-addressed pool, stores SPIR-V `payload.words` as raw little-endian u32
/// bytes instead of ASCII decimal arrays, and compresses with Zstd level 7 + Long-Distance Matching
/// (`window_log = 27`, 128 MiB window) so repeated `correspondence`/`receipt` blobs deduplicate across
/// the entire archive.
/// Backward-compatible read & migration of v1 `bundle.zstb` and legacy `<key>.json.zst` / `<key>.json`.
/// Off: `D2R_PAIRS_BUNDLE=0` (or `D2R_PAIRS_COMPRESS=0`).
pub const BUNDLE_ENV: &str = "D2R_PAIRS_BUNDLE";
pub const DEDUP_ENV: &str = "D2R_PAIRS_DEDUP";
pub const ASYNC_LOAD_ENV: &str = "D2R_PAIRS_ASYNC_LOAD";
const BUNDLE_FILE: &str = "bundle1204.zstb";
const BUNDLE_MAGIC: &[u8; 8] = b"D2PB1204";
const BUNDLE_VERSION: u32 = 1;
const BUNDLE_VERSION_V2: u32 = 2;
/// V2 plus an identity table after the 20-byte header (u16 count, then per identity a u16
/// length and the converter identity string) and, after every record key, the record's identity index
/// (u16; [`UNKNOWN_IDENT`] = not known, a record carried over from a v2 archive) and its age (u8:
/// writing runs of another identity since it was last loaded or stored).
const BUNDLE_VERSION_V3: u32 = 3;
const UNKNOWN_IDENT: u16 = u16::MAX;
/// A record that is not of the running converter identity (or of an unknown one) is kept
/// through this many writing runs without a load and dropped at the next.
const LEGACY_RUNS: u8 = 3;

/// The bundle kept every
/// entry ever stored. Keys hash the converter identity, so the entries of an earlier translator never
/// load again (1486 -> 1543 entries over four legs, 641 MB plain, 2026-12-09), and testers' bundles
/// (one prepared cache per user) grew with every translator change. A write now copies the kept records
/// as they are (no rebuild, no JSON parse) and records each one's identity and age:
/// - stored or loaded this run, or of the running identity: kept, age 0;
/// - of another identity or of an unknown one (v2): age + 1, dropped after [`LEGACY_RUNS`] such runs
///   (so two builds that share a cache do not evict each other's records);
/// - without a store-time validation mark (archives before deps 1209): dropped, because a load
///   treats them as misses and stores a marked entry under the same key anyway.
///
/// An archive with such records is rewritten once per run (flush thread). Needs lazy and the v2
/// writer. Off: `D2R_PAIRS_PRUNE=0` (v2 archive of every entry, as before).
pub const PRUNE_ENV: &str = "D2R_PAIRS_PRUNE";
/// The flush at the end of a particle catalogue runs on the flush thread instead of the
/// catalogue caller (which waited for a running flush). Off: `D2R_PAIRS_FLUSH_BG=0`.
pub const FLUSH_BG_ENV: &str = "D2R_PAIRS_FLUSH_BG";

fn prune_on() -> bool {
    lazy_on() && dedup_on() && std::env::var(PRUNE_ENV).map_or(true, |v| v.trim() != "0")
}

fn flush_bg_on() -> bool {
    std::env::var(FLUSH_BG_ENV).map_or(true, |v| v.trim() != "0")
}

/// The running converter identity as recorded in the v3 identity table (no hash: the
/// string itself; None without one = no pruning).
fn ident() -> Option<&'static str> {
    converter_identity().filter(|c| c.len() <= u16::MAX as usize)
}
const ZSTD_V2_LEVEL: i32 = 9;
const ZSTD_V2_WLOG: u32 = 27;
const ZSTD_LDM_MIN_BYTES: usize = 2 << 20;
const SENTINEL_V_QUOTED: &[u8] = b"\"__D2PB_V__\"";
const SENTINEL_F_QUOTED: &[u8] = b"\"__D2PB_F__\"";
const SENTINEL_W_QUOTED: &[u8] = b"\"__D2PB_W__\"";
/// The marks section after the records of a v1/v2 archive (inside the v2 trailer
/// digest): this magic, the record count (u32), one byte per record in record order, 1 = the entry
/// passed `validate_artifact` when it was stored. Readers before 1209 stop after the records.
const MARKS_MAGIC: &[u8; 8] = b"D2PBVAL1";
#[cfg(test)]
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
/// A per-file entry (`D2R_PAIRS_BUNDLE=0`, or a file a bundle run migrates)
/// validated when it was stored carries these 64 bytes in place of the hex digest field. A digest is
/// lowercase hex, so the two never collide; readers before 1209 see a digest mismatch and translate.
/// A flush writes the real digest in place of it (cache build time).
pub const STORE_MARK: &[u8; 64] = b"pairs entry validated when stored...............................";

/// The digest field of a pooled entry rebuilt for an eager load (no hash on load);
/// never hex, so a flush recognises it and writes the real digest (cache build time).
const REBUILT_FIELD: &[u8; 64] = b"pairs1130 pooled entry rebuilt for load, digest written at flush";

fn compress_on() -> bool {
    std::env::var(COMPRESS_ENV).map_or(true, |v| v.trim() != "0")
}

pub fn bundle_on() -> bool {
    compress_on() && std::env::var(BUNDLE_ENV).map_or(true, |v| v.trim() != "0")
}

fn dedup_on() -> bool {
    std::env::var(DEDUP_ENV).map_or(true, |v| v.trim() != "0")
}

fn async_load_on() -> bool {
    std::env::var(ASYNC_LOAD_ENV).map_or(true, |v| v.trim() != "0")
}

struct BundleState {
    dir: PathBuf,
    /// Entries stored, migrated or (lazy off) decoded this run; they win over `lazy`.
    entries: HashMap<String, Vec<u8>>,
    /// The indexed archive read at start (None when off, v1 or no bundle).
    lazy: Option<std::sync::Arc<LazyBundle>>,
    /// Keys (in `entries` or `lazy`) validated when they were stored (this run, or
    /// marked in a v1 archive or a migrated file), on top of the archive's own marks
    /// (`LazyBundle::validated`); a flush writes them as marks.
    validated: HashSet<String>,
    dirty: bool,
    // Snapshot encoding and file replacement run outside the slot lock. An
    // overlapping trim must leave that snapshot available to subsequent stores.
    publishing: bool,
    release_requested: bool,
    // A cold slot loaded solely to restore a hit already reflects the trim's
    // aging pass. Every snapshot of this base, including retries, must keep it.
    preserve_ages: bool,
    legacy_to_prune: Vec<PathBuf>,
    /// Archive keys of a record not of the running identity that loaded this run (it is
    /// the running identity's: kept with age 0).
    touched: HashSet<String>,
    /// This run already wrote a v3 archive (the aging rewrite is due once per run).
    rewritten: bool,
    /// A record not of the running identity loaded since the last write.
    touch_unsaved: bool,
    /// `entries` came from a full decode (v1, or lazy off): no pruning this run.
    untagged: bool,
}

/// What a bundle read gives a new `BundleState`.
#[derive(Default)]
struct ReadBundle {
    entries: HashMap<String, Vec<u8>>,
    lazy: Option<std::sync::Arc<LazyBundle>>,
    validated: HashSet<String>,
}

impl BundleState {
    fn new(dir: PathBuf) -> Self {
        let read = read_bundle(&dir.join(BUNDLE_FILE));
        Self::with(dir, read.entries, read.lazy, read.validated)
    }

    fn with(dir: PathBuf, entries: HashMap<String, Vec<u8>>, lazy: Option<std::sync::Arc<LazyBundle>>, validated: HashSet<String>) -> Self {
        let untagged = !entries.is_empty();
        Self {
            dir,
            entries,
            lazy,
            validated,
            dirty: false,
            publishing: false,
            release_requested: false,
            preserve_ages: false,
            legacy_to_prune: Vec::new(),
            touched: HashSet::new(),
            rewritten: false,
            touch_unsaved: false,
            untagged,
        }
    }

    /// The converter identity a write records (None: this run writes v2, no pruning).
    fn prune_ident(&self) -> Option<&'static str> {
        ident().filter(|_| prune_on() && !self.untagged)
    }

    /// The read archive holds records a write would age or drop, and this run has not
    /// written them yet (or a record not of the running identity loaded since). Evaluated after a
    /// catalogue or at a flush, never in the prewarm.
    fn rewrite_due(&self) -> bool {
        (self.touch_unsaved || !self.rewritten)
            && self.prune_ident().is_some_and(|c| self.lazy.as_ref().is_some_and(|l| l.has_stale(c)))
    }

    fn len(&self) -> usize {
        self.entries.len() + self.lazy.as_ref().map_or(0, |l| l.index.keys().filter(|k| !self.entries.contains_key(*k)).count())
    }
}

static DIR: RwLock<Option<PathBuf>> = RwLock::new(None);
static BUNDLE: RwLock<Option<BundleState>> = RwLock::new(None);
static PREWARM_JOIN: Mutex<Option<(PathBuf, std::thread::JoinHandle<()>)>> = Mutex::new(None);
static BUNDLE_FLUSH_LOCK: Mutex<()> = Mutex::new(());
static FLUSH_SCHEDULED: AtomicBool = AtomicBool::new(false);
static HITS: AtomicUsize = AtomicUsize::new(0);
static STORED: AtomicUsize = AtomicUsize::new(0);
static REFUSED: AtomicUsize = AtomicUsize::new(0);
/// Why a load did not hit: no entry, no store-time validation mark
/// (deps 1209; before: digest mismatch), unreadable body, profile or source identity differs.
static MISS_ABSENT: AtomicUsize = AtomicUsize::new(0);
static MISS_UNMARKED: AtomicUsize = AtomicUsize::new(0);
static MISS_PARSE: AtomicUsize = AtomicUsize::new(0);
static MISS_VALIDATE: AtomicUsize = AtomicUsize::new(0);

/// `hits/stored/refused; absent/unmarked/parse/identity` since the start.
pub fn causes() -> String {
    format!(
        "{} loaded, {} stored, {} refused; misses: {} absent, {} unmarked, {} parse, {} identity",
        HITS.load(Relaxed), STORED.load(Relaxed), REFUSED.load(Relaxed),
        MISS_ABSENT.load(Relaxed), MISS_UNMARKED.load(Relaxed), MISS_PARSE.load(Relaxed), MISS_VALIDATE.load(Relaxed)
    )
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn extract_shader_for_pool(mut shader: serde_json::Value) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut words_shuffled = Vec::new();
    if let Some(payload) = shader.get_mut("payload").and_then(|v| v.as_object_mut()) {
        if let Some(arr) = payload.get("words").and_then(|v| v.as_array()) {
            if !arr.is_empty() && arr.iter().all(|x| x.as_u64().is_some_and(|n| n <= u32::MAX as u64)) {
                let n = arr.len();
                // 4-lane byte shuffle (transpose) so constant high bytes (0x00 in SPIR-V SSA IDs/opcodes)
                // form contiguous runs for Zstd RLE/LZ77.
                words_shuffled.resize(n * 4, 0);
                for (i, x) in arr.iter().enumerate() {
                    let b = (x.as_u64().unwrap() as u32).to_le_bytes();
                    words_shuffled[i] = b[0];
                    words_shuffled[n + i] = b[1];
                    words_shuffled[2 * n + i] = b[2];
                    words_shuffled[3 * n + i] = b[3];
                }
                payload.insert("words".into(), serde_json::Value::String("__D2PB_W__".into()));
            }
        }
    }
    let shell = serde_json::to_vec(&shader).ok()?;
    Some((shell, words_shuffled))
}

fn encode_bundle_v1(entries: &HashMap<String, Vec<u8>>, validated: &HashSet<String>) -> Option<Vec<u8>> {
    let mut keys: Vec<&String> = entries.keys().collect();
    keys.sort_unstable();
    let approx: usize = 16 + keys.iter().map(|k| 7 + k.len() + entries[*k].len()).sum::<usize>();
    let mut plain = Vec::with_capacity(approx);
    plain.extend_from_slice(BUNDLE_MAGIC);
    plain.extend_from_slice(&BUNDLE_VERSION.to_le_bytes());
    plain.extend_from_slice(&(keys.len() as u32).to_le_bytes());
    let mut marks = Vec::with_capacity(keys.len());
    for k in keys {
        let kb = k.as_bytes();
        let vb = &entries[k];
        if kb.len() > u16::MAX as usize || vb.len() > u32::MAX as usize {
            continue;
        }
        plain.extend_from_slice(&(kb.len() as u16).to_le_bytes());
        plain.extend_from_slice(kb);
        plain.extend_from_slice(&(vb.len() as u32).to_le_bytes());
        plain.extend_from_slice(vb);
        marks.push(validated.contains(k.as_str()));
    }
    push_marks(&mut plain, &marks);
    // Content size and XXH64 checksum in the frame, so a load skips the entry digests.
    // An encoder failure or panic skips the bundle write (None) instead of crashing (root 1209).
    let compressed = zstd_checked_frame(&plain, ZSTD_LEVEL);
    if compressed.is_none() {
        eprintln!("pairs: zstd encoder failed; v1 bundle write skipped");
    }
    compressed
}

/// Append the marks section (`MARKS_MAGIC`) for the records just written.
fn push_marks(plain: &mut Vec<u8>, marks: &[bool]) {
    plain.extend_from_slice(MARKS_MAGIC);
    plain.extend_from_slice(&(marks.len() as u32).to_le_bytes());
    plain.extend(marks.iter().map(|&m| u8::from(m)));
}

/// The keys the marks section at `at` flags as validated: none when the section is
/// absent (archives written before 1209), malformed or not exactly one byte per record.
fn read_marks(b: &[u8], at: usize, order: &[String]) -> HashSet<String> {
    let rest = b.get(at..).unwrap_or_default();
    let n = order.len();
    if rest.len() != 12 + n || rest[..8] != MARKS_MAGIC[..] || rd_u32(rest, 8) != Some(n) {
        return HashSet::new();
    }
    order.iter().zip(&rest[12..]).filter(|(_, m)| **m == 1).map(|(k, _)| k.clone()).collect()
}

/// Content-addressed pool of `(shell, byte-shuffled words)` shaders for one archive write.
struct Pool<'a> {
    items: Vec<(Cow<'a, [u8]>, Cow<'a, [u8]>)>,
    idx: HashMap<String, u32>,
}

impl<'a> Pool<'a> {
    fn new() -> Self {
        Self { items: Vec::new(), idx: HashMap::new() }
    }

    fn intern(&mut self, shell: Cow<'a, [u8]>, words: Cow<'a, [u8]>) -> u32 {
        let mut h_in = Vec::with_capacity(8 + shell.len() + words.len());
        h_in.extend_from_slice(&(shell.len() as u64).to_le_bytes());
        h_in.extend_from_slice(&shell);
        h_in.extend_from_slice(&words);
        let h = d2r_shader_iridia::sha256(&h_in);
        if let Some(&id) = self.idx.get(&h) {
            return id;
        }
        let id = self.items.len() as u32;
        self.items.push((shell, words));
        self.idx.insert(h, id);
        id
    }

    fn intern_shader(&mut self, shader: serde_json::Value) -> Option<u32> {
        let (shell, words) = extract_shader_for_pool(shader)?;
        Some(self.intern(Cow::Owned(shell), Cow::Owned(words)))
    }
}

enum Rec<'a> {
    Raw(&'a [u8]),
    Pooled { v: u32, f: u32, shell: Cow<'a, [u8]> },
}

/// One stored entry (64-byte digest field + `PreparedGraphics` JSON) as a pooled record, else raw.
fn pooled_rec<'a>(vb: &'a [u8], pool: &mut Pool<'a>) -> Rec<'a> {
    let pooled = (|| -> Option<Rec<'a>> {
        let body = vb.get(64..)?;
        let mut val: serde_json::Value = serde_json::from_slice(body).ok()?;
        let obj = val.as_object_mut()?;
        if !obj.contains_key("vertex") || !obj.contains_key("fragment") {
            return None;
        }
        let v_val = obj.insert("vertex".into(), serde_json::Value::String("__D2PB_V__".into()))?;
        let f_val = obj.insert("fragment".into(), serde_json::Value::String("__D2PB_F__".into()))?;
        let shell = serde_json::to_vec(&val).ok()?;
        if find_subslice(&shell, SENTINEL_V_QUOTED).is_none() || find_subslice(&shell, SENTINEL_F_QUOTED).is_none() {
            return None;
        }
        let v = pool.intern_shader(v_val)?;
        let f = pool.intern_shader(f_val)?;
        Some(Rec::Pooled { v, f, shell: Cow::Owned(shell) })
    })();
    pooled.unwrap_or(Rec::Raw(vb))
}

/// One record of an archive write: key, prune `(identity index, age)` (v3 only), record, mark.
type WriteRec<'a> = (&'a [u8], (u16, u8), Rec<'a>, bool);

fn encode_bundle_v2(entries: &HashMap<String, Vec<u8>>, validated: &HashSet<String>) -> Option<Vec<u8>> {
    let mut keys: Vec<&String> = entries.keys().collect();
    keys.sort_unstable();
    let mut pool = Pool::new();
    let mut recs: Vec<WriteRec<'_>> = Vec::with_capacity(keys.len());
    for k in keys {
        let (kb, vb) = (k.as_bytes(), entries[k].as_slice());
        if kb.len() > u16::MAX as usize || vb.len() > u32::MAX as usize {
            continue;
        }
        recs.push((kb, (UNKNOWN_IDENT, 0), pooled_rec(vb, &mut pool), validated.contains(k.as_str())));
    }
    write_bundle(None, &pool, recs)
}

/// The v2 (`idents` None) or v3 (`idents` = the identity table) archive of `recs` (sorted by key).
fn write_bundle(idents: Option<&[&str]>, pool: &Pool<'_>, recs: Vec<WriteRec<'_>>) -> Option<Vec<u8>> {
    use std::io::Write;
    let ver = if idents.is_some() { BUNDLE_VERSION_V3 } else { BUNDLE_VERSION_V2 };
    let pool_bytes: usize = pool.items.iter().map(|(s, w)| 8 + s.len() + w.len()).sum();
    let mut plain = Vec::with_capacity(20 + pool_bytes + recs.len() * 512);
    plain.extend_from_slice(BUNDLE_MAGIC);
    plain.extend_from_slice(&ver.to_le_bytes());
    plain.extend_from_slice(&(recs.len() as u32).to_le_bytes());
    plain.extend_from_slice(&(pool.items.len() as u32).to_le_bytes());
    if let Some(idents) = idents {
        if idents.len() >= UNKNOWN_IDENT as usize || idents.iter().any(|i| i.len() > u16::MAX as usize) {
            return None;
        }
        plain.extend_from_slice(&(idents.len() as u16).to_le_bytes());
        for i in idents {
            plain.extend_from_slice(&(i.len() as u16).to_le_bytes());
            plain.extend_from_slice(i.as_bytes());
        }
    }
    for (shell, words_le) in &pool.items {
        plain.extend_from_slice(&(shell.len() as u32).to_le_bytes());
        plain.extend_from_slice(shell);
        plain.extend_from_slice(&((words_le.len() / 4) as u32).to_le_bytes());
        plain.extend_from_slice(words_le);
    }
    let mut marks = Vec::with_capacity(recs.len());
    for (kb, (ident, age), rec, mark) in recs {
        plain.extend_from_slice(&(kb.len() as u16).to_le_bytes());
        plain.extend_from_slice(kb);
        if idents.is_some() {
            plain.extend_from_slice(&ident.to_le_bytes());
            plain.push(age);
        }
        match rec {
            Rec::Raw(vb) => {
                plain.push(0u8);
                plain.extend_from_slice(&(vb.len() as u32).to_le_bytes());
                plain.extend_from_slice(vb);
            }
            Rec::Pooled { v, f, shell } => {
                plain.push(1u8);
                plain.extend_from_slice(&v.to_le_bytes());
                plain.extend_from_slice(&f.to_le_bytes());
                plain.extend_from_slice(&(shell.len() as u32).to_le_bytes());
                plain.extend_from_slice(&shell);
            }
        }
        marks.push(mark);
    }
    push_marks(&mut plain, &marks);
    // The trailer digest stays in the format (computed here, at cache build time); a reader skips it
    // when the frame's checksum was verified.
    let archive_digest = d2r_shader_iridia::sha256(&plain);
    plain.extend_from_slice(archive_digest.as_bytes());

    // Pledged size (content size in the header), XXH64 checksum, and from 2 MiB long-distance
    // matching over a 2^27 window: the settings libzstd wrote v2 bundles with.
    // An encoder panic skips the bundle write (None) instead of crashing (root 1209).
    let level = CompressionLevel::from_level(ZSTD_V2_LEVEL);
    let encoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Option<Vec<u8>> {
        let mut enc = StreamingEncoder::new(Vec::new(), level);
        enc.set_pledged_content_size(plain.len() as u64).ok()?;
        enc.set_content_checksum(true).ok()?;
        if plain.len() >= ZSTD_LDM_MIN_BYTES {
            enc.set_parameters(&v2_ldm_params(level)?).ok()?;
        }
        enc.write_all(&plain).ok()?;
        enc.finish().ok()
    }));
    encoded.unwrap_or_else(|_| {
        eprintln!("pairs1130: zstd encoder panicked; v2/v3 bundle write skipped");
        None
    })
}

/// What a write does with one record of the read archive that nobody replaced this run:
/// `Some((identity, age))` keeps it (identity None = unknown), None drops it. `marked`: it passed
/// validation when stored; `touched`: it loaded this run; `ident` / `age`: as read; `current`: the
/// running converter identity.
fn next_meta<'a>(ident: Option<&'a str>, age: u8, marked: bool, touched: bool, current: &'a str) -> Option<(Option<&'a str>, u8)> {
    if !marked {
        return None; // a load treats it as a miss: never loads again
    }
    if touched || ident == Some(current) {
        return Some((Some(current), 0));
    }
    (age < LEGACY_RUNS).then_some((ident, age + 1))
}

#[cfg(test)]
fn encode_bundle_v3(
    lz: Option<&LazyBundle>,
    new: &HashMap<String, Vec<u8>>,
    validated: &HashSet<String>,
    touched: &HashSet<String>,
    current: &str,
) -> Option<Vec<u8>> {
    encode_bundle_v3_with_aging(lz, new, validated, touched, current, false)
}

/// The v3 archive written under the converter identity `current`: `new` (this run's stored
/// and migrated entries, marked per `validated`, age 0) plus the read archive's records that
/// [`next_meta`] keeps, copied as they are (pool shaders remapped; nothing rebuilt or parsed).
/// Prints one line when a record was aged or dropped.
fn encode_bundle_v3_with_aging(
    lz: Option<&LazyBundle>,
    new: &HashMap<String, Vec<u8>>,
    validated: &HashSet<String>,
    touched: &HashSet<String>,
    current: &str,
    preserve_ages: bool,
) -> Option<Vec<u8>> {
    // (key, Some((identity, age)) for an archive record, None for a new entry)
    let mut keys: Vec<(&str, Option<(Option<&str>, u8)>)> = new.keys().map(|k| (k.as_str(), None)).collect();
    let (mut kept, mut aging, mut unmarked, mut expired) = (0usize, 0usize, 0usize, 0usize);
    if let Some(l) = lz {
        for k in l.index.keys().filter(|k| !new.contains_key(*k)) {
            let (ident, age) = l.meta(k);
            if preserve_ages && l.validated.contains(k) && !touched.contains(k) && ident != Some(current) {
                keys.push((k.as_str(), Some((ident, age))));
                continue;
            }
            match next_meta(ident, age, l.validated.contains(k), touched.contains(k), current) {
                Some(m) => {
                    if m.1 == 0 {
                        kept += 1;
                    } else {
                        aging += 1;
                    }
                    keys.push((k.as_str(), Some(m)));
                }
                None if !l.validated.contains(k) => unmarked += 1,
                None => expired += 1,
            }
        }
    }
    keys.sort_unstable_by(|a, b| a.0.cmp(b.0));
    let mut idents: Vec<&str> = vec![current];
    fn ident_at<'s>(idents: &mut Vec<&'s str>, i: Option<&'s str>) -> u16 {
        let Some(i) = i else { return UNKNOWN_IDENT };
        match idents.iter().position(|x| *x == i) {
            Some(p) => p as u16,
            None => {
                idents.push(i);
                (idents.len() - 1) as u16
            }
        }
    }
    let mut pool = Pool::new();
    let mut remap: HashMap<usize, u32> = HashMap::new();
    let mut recs: Vec<WriteRec<'_>> = Vec::with_capacity(keys.len());
    for (k, old) in keys {
        let kb = k.as_bytes();
        if kb.len() > u16::MAX as usize {
            continue;
        }
        let Some((ident, age)) = old else {
            let vb = new[k].as_slice();
            if vb.len() <= u32::MAX as usize {
                recs.push((kb, (0, 0), pooled_rec(vb, &mut pool), validated.contains(k)));
            }
            continue;
        };
        let l = lz?;
        let rec = match *l.index.get(k)? {
            LazyRec::Raw { at, len } => Rec::Raw(&l.plain[at..at + len]),
            LazyRec::Pooled { v, f, at, len } => {
                let mut map = |i: usize| -> u32 {
                    if let Some(&id) = remap.get(&i) {
                        return id;
                    }
                    let (sa, sl, wa, wl) = l.pool[i];
                    let id = pool.intern(Cow::Borrowed(&l.plain[sa..sa + sl]), Cow::Borrowed(&l.plain[wa..wa + wl]));
                    remap.insert(i, id);
                    id
                };
                let (v, f) = (map(v), map(f));
                Rec::Pooled { v, f, shell: Cow::Borrowed(&l.plain[at..at + len]) }
            }
        };
        recs.push((kb, (ident_at(&mut idents, ident), age), rec, true));
    }
    if aging + unmarked + expired > 0 {
        println!(
            "pairs prune: {} new and {kept} current records kept, {aging} of another or unknown converter identity aging; dropped {unmarked} without a validation mark and {expired} unloaded for {LEGACY_RUNS} runs; {} identities",
            new.len(),
            idents.len()
        );
    }
    write_bundle(Some(idents.as_slice()), &pool, recs)
}

/// The v2 writer's large-archive settings, one to one with what libzstd was given:
/// `long_distance_matching(true)` -> `enable_long_distance_matching(true)` (LDM knobs derived from the
/// window as upstream `ZSTD_ldm_adjustParameters`), `window_log(27)` -> `window_log(27)`. With the pledged
/// size the window shrinks to cover a smaller archive, as libzstd's `ZSTD_adjustCParams` does.
fn v2_ldm_params(level: CompressionLevel) -> Option<CompressionParameters> {
    CompressionParameters::builder(level)
        .enable_long_distance_matching(true)
        .window_log(ZSTD_V2_WLOG)
        .build()
        .ok()
}

fn encode_bundle(entries: &HashMap<String, Vec<u8>>, validated: &HashSet<String>) -> Option<Vec<u8>> {
    if dedup_on() {
        encode_bundle_v2(entries, validated)
    } else {
        encode_bundle_v1(entries, validated)
    }
}

/// The immutable archive already owns both sides of the word array, including
/// the large evidence block. Only the decimal expansion needs separate storage.
struct ExpandedWords {
    pos: usize,
    json: Box<str>,
}

fn expand_words(shell: &[u8], words_shuffled: &[u8]) -> Option<ExpandedWords> {
    use std::fmt::Write as _;
    let pos = find_subslice(shell, SENTINEL_W_QUOTED)?;
    let n_words = words_shuffled.len() / 4;
    let mut digits = String::with_capacity(n_words * 11 + 2);
    digits.push('[');
    for i in 0..n_words {
        if i > 0 {
            digits.push(',');
        }
        let w = u32::from_le_bytes([
            words_shuffled[i],
            words_shuffled[n_words + i],
            words_shuffled[2 * n_words + i],
            words_shuffled[3 * n_words + i],
        ]);
        let _ = write!(digits, "{w}");
    }
    digits.push(']');
    Some(ExpandedWords { pos, json: digits.into_boxed_str() })
}

/// Keep the decompressed v2 archive and an index of its entries; rebuild only
/// the entries a preparation asks for. Expand each pool slot's words at most once.
/// Before, the first `load()` waited for every entry of the never-pruned bundle (1486 entries,
/// 641 MB plain, 982 MB rebuilt, ~3.5 s idle and 15-25 s during a join) while it needs ~113.
/// Off: `D2R_PAIRS_LAZY=0` (rebuild every entry at load time, as before).
pub const LAZY_ENV: &str = "D2R_PAIRS_LAZY";

fn lazy_on() -> bool {
    std::env::var(LAZY_ENV).map_or(true, |v| v.trim() != "0")
}

fn rd_u32(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// A structured-zstd decoder over `source`: no XXH64 content checksum pass (user rule
/// 2026-12-09, `ContentChecksum::None`: neither computed nor compared; the writers still put it in
/// the frame), windows up to 2^27 bytes (`ZSTD_d_windowLogMax`, the v2 writer's window). Frames
/// libzstd wrote before the switch decode unchanged.
fn zstd_decoder<R: Read>(source: R) -> Option<StreamingDecoder<R, FrameDecoder>> {
    let mut dec = StreamingDecoder::new(source);
    dec.decoder_mut().set_content_checksum(ContentChecksum::None);
    dec.decoder_mut().set_max_window_size(1 << ZSTD_V2_WLOG).ok()?;
    Some(dec)
}

/// Every frame of `compressed`, decoded. `read_to_end` decodes a frame straight into the output,
/// which it sizes once from the content size the frame header declares.
/// A decoder panic on damaged input is a miss (None), not a crash (root 1209).
fn zstd_decode_all(compressed: &[u8]) -> Option<Vec<u8>> {
    let mut plain = Vec::new();
    let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Option<()> {
        zstd_decoder(compressed)?.read_to_end(&mut plain).ok().map(drop)
    }));
    if decoded.is_err() {
        eprintln!("pairs: zstd decoder panicked on damaged input; treated as a miss");
    }
    decoded.ok()??;
    Some(plain)
}

/// Test only (writer property): `compressed` starts with a zstd frame that carries the XXH64 content
/// checksum (frame header descriptor bit 2) and declares a content size equal to `plain_len`.
/// No load consults this any more; the writers keep emitting both.
#[cfg(test)]
fn zstd_content_checked(compressed: &[u8], plain_len: usize) -> bool {
    if compressed.len() < 6 || compressed[..4] != ZSTD_MAGIC || compressed[4] & 0x04 == 0 {
        return false;
    }
    let size = std::panic::catch_unwind(|| structured_zstd::decoding::read_frame_content_size(compressed));
    matches!(size, Ok(Ok(structured_zstd::decoding::FrameContentSize::Known(n))) if n == plain_len as u64)
}

/// One zstd frame of `plain` with the content size and the XXH64 content checksum in
/// it (cache build time; the format the 1209 writers settled on, kept for older readers that verify
/// it). None when the encoder fails or panics (root 1209: a codec panic never takes the client down).
fn zstd_checked_frame(plain: &[u8], level: i32) -> Option<Vec<u8>> {
    use std::io::Write;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Option<Vec<u8>> {
        let mut enc = StreamingEncoder::new(Vec::new(), CompressionLevel::from_level(level));
        enc.set_pledged_content_size(plain.len() as u64).ok()?;
        enc.set_content_checksum(true).ok()?;
        enc.write_all(plain).ok()?;
        enc.finish().ok()
    }))
    .ok()
    .flatten()
}

/// A stored entry's body and whether it carries the per-file store-time mark. The
/// 64-byte field in front (hex digest or [`STORE_MARK`]) is never hashed or compared to the body.
/// None when the entry is shorter than that field (structure).
fn entry_body(bytes: &[u8], body_at: usize) -> Option<(&[u8], bool)> {
    let body = bytes.get(body_at..)?;
    let marked = body_at == 64 && bytes.get(..64) == Some(&STORE_MARK[..]);
    Some((body, marked))
}

/// Decompress a bundle (any version); the plain buffer is reserved from the frame header.
fn decompress_bundle(compressed: &[u8]) -> Option<Vec<u8>> {
    let plain = zstd_decode_all(compressed)?;
    (plain.len() >= 16 && &plain[..8] == BUNDLE_MAGIC).then_some(plain)
}

enum LazyRec {
    Raw { at: usize, len: usize },
    Pooled { v: usize, f: usize, at: usize, len: usize },
}

/// One v2 archive, indexed (structure only; deps 1209: its trailer digest is not
/// checked), entries rebuilt on request.
struct LazyBundle {
    /// The v2 plain archive without its 64-byte trailer.
    plain: Vec<u8>,
    /// Pool shader i: (shell offset, shell length, shuffled words offset, word bytes).
    pool: Vec<(usize, usize, usize, usize)>,
    pool_words: Vec<std::sync::OnceLock<Option<ExpandedWords>>>,
    index: HashMap<String, LazyRec>,
    /// Keys the archive's marks section flags as validated when stored.
    validated: HashSet<String>,
    /// The v3 identity table (empty for v2).
    idents: Vec<String>,
    /// Each v3 record's (identity index, age); absent (v2) = unknown identity, age 0.
    meta: HashMap<String, (u16, u8)>,
}

impl LazyBundle {
    /// Index a decompressed v2 archive (None: not v2, truncated or malformed). deps 1209: the
    /// 64-byte trailer digest (written at cache build time) is cut off without being hashed or compared.
    /// V3 (identity table, per-record identity and age) is indexed the same way.
    fn parse(mut plain: Vec<u8>) -> Option<Self> {
        let ver = rd_u32(&plain, 8)? as u32;
        if plain.len() < 20 + 64 || (ver != BUNDLE_VERSION_V2 && ver != BUNDLE_VERSION_V3) {
            return None;
        }
        let v3 = ver == BUNDLE_VERSION_V3;
        let body_len = plain.len() - 64;
        plain.truncate(body_len);
        let b = plain.as_slice();
        let count = rd_u32(b, 12)?;
        let pool_len = rd_u32(b, 16)?;
        let mut at = 20usize;
        let rd_u16 = |at: usize| -> Option<u16> { Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?)) };
        let mut idents = Vec::new();
        if v3 {
            let n = rd_u16(at)?;
            at += 2;
            for _ in 0..n {
                let len = rd_u16(at)? as usize;
                at += 2;
                idents.push(std::str::from_utf8(b.get(at..at + len)?).ok()?.to_owned());
                at += len;
            }
        }
        let mut meta = HashMap::with_capacity(if v3 { count.min(1 << 16) } else { 0 });
        let mut pool = Vec::with_capacity(pool_len.min(1 << 16));
        for _ in 0..pool_len {
            let slen = rd_u32(b, at)?;
            let shell_at = at + 4;
            at = shell_at.checked_add(slen)?;
            let wbytes = rd_u32(b, at)?.checked_mul(4)?;
            let words_at = at + 4;
            at = words_at.checked_add(wbytes)?;
            b.get(shell_at..at)?;
            pool.push((shell_at, slen, words_at, wbytes));
        }
        let mut index = HashMap::with_capacity(count.min(1 << 16));
        let mut order = Vec::with_capacity(count.min(1 << 16));
        for _ in 0..count {
            let klen = u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize;
            at += 2;
            let key = std::str::from_utf8(b.get(at..at + klen)?).ok()?.to_owned();
            at += klen;
            if v3 {
                let ident = rd_u16(at)?;
                let age = *b.get(at + 2)?;
                at += 3;
                if ident != UNKNOWN_IDENT && ident as usize >= idents.len() {
                    return None;
                }
                meta.insert(key.clone(), (ident, age));
            }
            let kind = *b.get(at)?;
            at += 1;
            let rec = match kind {
                0 => {
                    let len = rd_u32(b, at)?;
                    at += 4;
                    LazyRec::Raw { at, len }
                }
                1 => {
                    let (v, f, len) = (rd_u32(b, at)?, rd_u32(b, at + 4)?, rd_u32(b, at + 8)?);
                    at += 12;
                    if v >= pool_len || f >= pool_len {
                        return None;
                    }
                    LazyRec::Pooled { v, f, at, len }
                }
                _ => return None,
            };
            let len = match rec {
                LazyRec::Raw { len, .. } | LazyRec::Pooled { len, .. } => len,
            };
            b.get(at..at.checked_add(len)?)?;
            at += len;
            order.push(key.clone());
            index.insert(key, rec);
        }
        let validated = read_marks(b, at, &order);
        let pool_words = (0..pool.len()).map(|_| std::sync::OnceLock::new()).collect();
        Some(Self { plain, pool, pool_words, index, validated, idents, meta })
    }

    /// `key`'s identity (None = unknown) and age as read.
    fn meta(&self, key: &str) -> (Option<&str>, u8) {
        match self.meta.get(key) {
            Some(&(i, age)) => (self.idents.get(i as usize).map(String::as_str), age),
            None => (None, 0),
        }
    }

    /// `key` is a record of the running identity `current` (a load of it changes nothing).
    fn is_current(&self, key: &str, current: &str) -> bool {
        self.meta(key).0 == Some(current)
    }

    /// A write under `current` would age or drop a record (one without a validation mark,
    /// or not of `current`).
    fn has_stale(&self, current: &str) -> bool {
        self.validated.len() < self.index.len() || self.index.keys().any(|k| !self.is_current(k, current))
    }

    fn retained_word_bytes(&self) -> usize {
        self.pool_words.iter().filter_map(|slot| slot.get()?.as_ref()).map(|words| words.json.len()).sum()
    }

    /// Borrow three slices for the final pair copy. Shared slots and concurrent
    /// readers also reuse the marker lookup, word expansion and any failed lookup.
    fn pool_shader(&self, i: usize) -> Option<[&[u8]; 3]> {
        let (sa, sl, wa, wl) = *self.pool.get(i)?;
        let shell = &self.plain[sa..sa + sl];
        if wl == 0 {
            return Some([shell, &[], &[]]);
        }
        let words = self.pool_words[i].get_or_init(|| expand_words(shell, &self.plain[wa..wa + wl])).as_ref()?;
        Some([&shell[..words.pos], words.json.as_bytes(), &shell[words.pos + SENTINEL_W_QUOTED.len()..]])
    }

    /// The stored entry bytes (64 hex digest + body) for `key`, rebuilt now (flush and tests only).
    fn get(&self, key: &str) -> Option<Vec<u8>> {
        self.entry(key, true).map(|(raw, _)| raw)
    }

    /// `key`'s entry for an eager load: a pooled entry gets [`REBUILT_FIELD`]
    /// in place of its digest field (no hash on load); a flush writes the real digest.
    fn get_for_load(&self, key: &str) -> Option<Vec<u8>> {
        let (raw, at) = self.entry(key, false)?;
        if at == 64 {
            return Some(raw);
        }
        let mut full = Vec::with_capacity(64 + raw.len());
        full.extend_from_slice(REBUILT_FIELD);
        full.extend_from_slice(&raw);
        Some(full)
    }

    /// `key`'s stored bytes and the offset of its body in them. A pooled entry is
    /// rebuilt without its digest field unless `digest`: a load never hashes; the digest is computed
    /// only to write the entry out again (a flush, cache build time).
    fn entry(&self, key: &str, digest: bool) -> Option<(Vec<u8>, usize)> {
        self.entry_with_prefix(key, digest, false)
    }

    fn entry_with_prefix(&self, key: &str, digest: bool, recoverable: bool) -> Option<(Vec<u8>, usize)> {
        match *self.index.get(key)? {
            LazyRec::Raw { at, len } => Some((self.plain[at..at + len].to_vec(), 64)),
            LazyRec::Pooled { v, f, at, len } => {
                let shell = &self.plain[at..at + len];
                let (v_bytes, f_bytes) = (self.pool_shader(v)?, self.pool_shader(f)?);
                let vp = find_subslice(shell, SENTINEL_V_QUOTED)?;
                let fp = find_subslice(shell, SENTINEL_F_QUOTED)?;
                let (start, first, middle, second, end) = if vp < fp {
                    (vp, v_bytes, shell.get(vp + SENTINEL_V_QUOTED.len()..fp)?, f_bytes, fp + SENTINEL_F_QUOTED.len())
                } else {
                    (fp, f_bytes, shell.get(fp + SENTINEL_F_QUOTED.len()..vp)?, v_bytes, vp + SENTINEL_V_QUOTED.len())
                };
                let [a, b, c] = first;
                let [d, e, f] = second;
                // Reserve the digest field in the same allocation only when
                // this row can expire before validation finishes.
                if recoverable {
                    let raw = [REBUILT_FIELD.as_slice(), &shell[..start], a, b, c, middle, d, e, f, &shell[end..]].concat();
                    return Some((raw, 64));
                }
                let body = [&shell[..start], a, b, c, middle, d, e, f, &shell[end..]].concat();
                if !digest {
                    return Some((body, 0));
                }
                let mut full = Vec::with_capacity(64 + body.len());
                full.extend_from_slice(d2r_shader_iridia::sha256(&body).as_bytes());
                full.extend_from_slice(&body);
                Some((full, 64))
            }
        }
    }

    /// Every entry except those in `skip`; `strict`: None when one fails to rebuild, else it is left out.
    /// `digest` (flush, cache build time) computes the digest field of pooled entries;
    /// a load passes false and gets [`REBUILT_FIELD`] instead.
    fn materialize(&self, skip: &HashMap<String, Vec<u8>>, strict: bool, digest: bool) -> Option<HashMap<String, Vec<u8>>> {
        let mut out = HashMap::with_capacity(self.index.len());
        for k in self.index.keys().filter(|k| !skip.contains_key(*k)) {
            match if digest { self.get(k) } else { self.get_for_load(k) } {
                Some(raw) => {
                    out.insert(k.clone(), raw);
                }
                None if strict => return None,
                None => {}
            }
        }
        Some(out)
    }
}

/// Every entry of a decompressed archive (v1, or v2 rebuilt), with the keys its marks section flags
/// as validated when stored. deps 1209: the marks are trusted by structure (one byte per record,
/// count equal to the records); no digest is checked.
fn decode_plain(plain: Vec<u8>) -> Option<ReadBundle> {
    let ver = u32::from_le_bytes(plain.get(8..12)?.try_into().ok()?);
    if ver == BUNDLE_VERSION {
        let count = rd_u32(&plain, 12)?;
        let mut entries = HashMap::with_capacity(count.min(4096));
        let mut order = Vec::with_capacity(count.min(4096));
        let mut at = 16usize;
        for _ in 0..count {
            let klen = u16::from_le_bytes(plain.get(at..at + 2)?.try_into().ok()?) as usize;
            at += 2;
            let key = std::str::from_utf8(plain.get(at..at + klen)?).ok()?.to_owned();
            at += klen;
            let vlen = rd_u32(&plain, at)?;
            at += 4;
            let val = plain.get(at..at + vlen)?.to_vec();
            at += vlen;
            order.push(key.clone());
            entries.insert(key, val);
        }
        let validated = read_marks(&plain, at, &order);
        return Some(ReadBundle { entries, lazy: None, validated });
    }
    let lz = LazyBundle::parse(plain)?;
    let entries = lz.materialize(&HashMap::new(), true, false)?;
    Some(ReadBundle { entries, lazy: None, validated: lz.validated })
}

#[cfg(test)]
fn decode_bundle(compressed: &[u8]) -> Option<HashMap<String, Vec<u8>>> {
    decode_plain(decompress_bundle(compressed)?).map(|r| r.entries)
}

/// The bundle at `path` for a new `BundleState`: v2 with lazy on = (empty, index);
/// otherwise every entry rebuilt (missing or unreadable file = empty).
fn read_bundle(path: &Path) -> ReadBundle {
    let Some(plain) = std::fs::read(path).ok().and_then(|b| decompress_bundle(&b)) else {
        return ReadBundle::default();
    };
    let v2 = plain.get(8..12) == Some(&BUNDLE_VERSION_V2.to_le_bytes()[..])
        || plain.get(8..12) == Some(&BUNDLE_VERSION_V3.to_le_bytes()[..]);
    if v2 && lazy_on() {
        return match LazyBundle::parse(plain) {
            Some(lz) => ReadBundle { lazy: Some(std::sync::Arc::new(lz)), ..ReadBundle::default() },
            None => ReadBundle::default(),
        };
    }
    decode_plain(plain).unwrap_or_default()
}

fn bundle_header_count(path: &Path) -> Option<usize> {
    let file = std::fs::File::open(path).ok()?;
    let mut hdr = [0u8; 16];
    // A decoder panic on a damaged bundle is a miss, not a crash (root 1209).
    let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Option<()> {
        zstd_decoder(std::io::BufReader::new(file))?.read_exact(&mut hdr).ok()
    }));
    if read.is_err() {
        eprintln!("pairs: zstd decoder panicked on the bundle header; treated as a miss");
    }
    read.ok()??;
    if &hdr[..8] != BUNDLE_MAGIC {
        return None;
    }
    let ver = u32::from_le_bytes(hdr[8..12].try_into().ok()?);
    if ver != BUNDLE_VERSION && ver != BUNDLE_VERSION_V2 && ver != BUNDLE_VERSION_V3 {
        return None;
    }
    Some(u32::from_le_bytes(hdr[12..16].try_into().ok()?) as usize)
}

fn join_prewarm(dir: &Path) {
    let handle = {
        let mut slot = PREWARM_JOIN.lock().unwrap_or_else(|p| p.into_inner());
        if slot.as_ref().is_some_and(|(d, _)| d == dir) {
            slot.take().map(|(_, h)| h)
        } else {
            None
        }
    };
    if let Some(h) = handle {
        let _ = h.join();
    }
}

// Keep disk I/O outside the cache lock. Only cold loads need the second lock.
fn load_bundle_once<T>(
    slot: &RwLock<Option<T>>, loading: &Mutex<()>, matches: impl Fn(&T) -> bool, load: impl FnOnce() -> T,
) {
    let present = || slot.read().unwrap_or_else(|p| p.into_inner()).as_ref().is_some_and(&matches);
    if present() {
        return;
    }
    let _loading = loading.lock().unwrap_or_else(|p| p.into_inner());
    if present() {
        return;
    }
    let state = load();
    let previous = slot.write().unwrap_or_else(|p| p.into_inner()).replace(state);
    drop(previous);
}

static BUNDLE_LOADING: Mutex<()> = Mutex::new(());

fn load_bundle_for_dir(dir: &Path) {
    load_bundle_once(&BUNDLE, &BUNDLE_LOADING, |s| s.dir == dir, || BundleState::new(dir.to_path_buf()));
}

fn ensure_bundle_loaded(dir: &Path) {
    // The prewarm job enters load_bundle_for_dir itself. Join it before taking any load lock.
    join_prewarm(dir);
    load_bundle_for_dir(dir);
}

#[test]
fn concurrent_bundle_reload_after_eviction() {
    use std::sync::Barrier;
    const N: usize = 24;
    let slot = RwLock::new(None);
    let loading = Mutex::new(());
    let calls = AtomicUsize::new(0);
    for round in 1..=2 {
        let ready = Barrier::new(N);
        std::thread::scope(|s| {
            for _ in 0..N {
                s.spawn(|| {
                    ready.wait();
                    load_bundle_once(&slot, &loading, |&key| key == 17, || {
                        calls.fetch_add(1, Relaxed);
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        17
                    });
                    assert_eq!(*slot.read().unwrap(), Some(17));
                });
            }
        });
        assert_eq!(calls.load(Relaxed), round);
        load_bundle_once(&slot, &loading, |&key| key == 17, || panic!("unexpected warm read"));
        assert_eq!(slot.write().unwrap().take(), Some(17));
    }
    load_bundle_once(&slot, &loading, |_| false, || 17);
    load_bundle_once(&slot, &loading, |&key| key == 19, || 19);
    assert_eq!(*slot.read().unwrap(), Some(19));
}

/// Atomically persist any newly stored or migrated `pairs` entries into `bundle.zstb`.
pub fn flush_bundle() {
    if !bundle_on() {
        return;
    }
    let _flush = BUNDLE_FLUSH_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (dir, snapshot, prune, (was_rewritten, was_unsaved)) = {
        let mut g = BUNDLE.write().unwrap_or_else(|p| p.into_inner());
        let Some(state) = g.as_mut() else { return };
        if !state.dirty && !state.rewrite_due() {
            return;
        }
        state.publishing = true;
        state.dirty = false;
        // The identity a v3 write records (None: v2 of every entry, as before).
        let ident = state.prune_ident();
        let rewritten = state.rewritten || ident.is_some();
        let was_rewritten = std::mem::replace(&mut state.rewritten, rewritten);
        let was_unsaved = std::mem::take(&mut state.touch_unsaved);
        let snapshot = (state.entries.clone(), state.lazy.clone(), state.validated.clone(), state.touched.clone(), ident, state.preserve_ages);
        (state.dir.clone(), snapshot, std::mem::take(&mut state.legacy_to_prune), (was_rewritten, was_unsaved))
    };
    #[cfg(test)]
    hash_free_load_tests::AFTER_SNAPSHOT.with(|hook| {
        if let Some(callback) = hook.take() {
            callback();
        }
    });
    let (entries, lazy, validated, touched, ident, preserve_ages) = snapshot;
    let encoded = match ident {
        Some(current) => {
            let mut entries = entries;
            fix_digests(&mut entries);
            encode_bundle_v3_with_aging(lazy.as_deref(), &entries, &validated, &touched, current, preserve_ages)
        }
        None => flush_set(entries, lazy.as_deref(), validated).and_then(|(e, v)| encode_bundle(&e, &v)),
    };
    let published = encoded.is_some_and(|encoded| {
        let _ = std::fs::create_dir_all(&dir);
        static BN: AtomicUsize = AtomicUsize::new(0);
        let target = dir.join(BUNDLE_FILE);
        let tmp = dir.join(format!("bundle1204.{}-{}.tmp", std::process::id(), BN.fetch_add(1, Relaxed)));
        if std::fs::write(&tmp, &encoded).is_ok() && std::fs::rename(&tmp, &target).is_ok() {
            true
        } else {
            let _ = std::fs::remove_file(&tmp);
            false
        }
    });
    let released = {
        let mut g = BUNDLE.write().unwrap_or_else(|p| p.into_inner());
        if let Some(state) = g.as_mut().filter(|s| s.dir == dir && s.publishing) {
            state.publishing = false;
            if !published {
                state.dirty = true;
                state.rewritten = was_rewritten;
                state.touch_unsaved |= was_unsaved;
                state.legacy_to_prune.extend(prune);
                return;
            }
            // A newer store needs another successful write before it can be trimmed.
            if state.release_requested && !state.dirty && !state.rewrite_due() {
                g.take()
            } else {
                None
            }
        } else {
            None
        }
    };
    drop(released);
    if published {
        for p in prune {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// The flush at the end of a particle catalogue, on the
/// flush thread (default), else here (`D2R_PAIRS_FLUSH_BG=0`, as before). Also starts the
/// once-per-run prune rewrite of an archive with records to age or drop.
pub fn flush_after_catalogue() {
    if !flush_bg_on() {
        flush_bundle();
        return;
    }
    if !bundle_on() {
        return;
    }
    let due = BUNDLE.read().unwrap_or_else(|p| p.into_inner()).as_ref().is_some_and(|s| s.dirty || s.rewrite_due());
    if due {
        schedule_bundle_flush();
    }
}

/// Release the decompressed in-memory pair bundle (~220+ MiB) once pending writes are flushed.
/// If a writer already owns a snapshot, it completes the trim after publication.
/// Later lookups transparently reload the compressed archive from disk on demand.
pub fn release_memory() -> usize {
    if !bundle_on() {
        return 0;
    }
    if let Some(d) = dir() {
        join_prewarm(&d);
    }
    let mut g = BUNDLE.write().unwrap_or_else(|p| p.into_inner());
    let Some(state) = g.as_mut() else { return 0 };
    if !state.publishing && (state.dirty || state.rewrite_due()) {
        drop(g);
        flush_bundle();
        g = BUNDLE.write().unwrap_or_else(|p| p.into_inner());
    }
    let Some(state) = g.as_mut() else { return 0 };
    if state.publishing {
        // Count only memory freed on this call. The writer owns this trim.
        state.release_requested = true;
        return 0;
    }
    if state.dirty || state.rewrite_due() {
        // Our synchronous flush failed or a newer store arrived during it.
        // Leave the trim pending for the next successful publication.
        state.release_requested = true;
        return 0;
    }
    let Some(state) = g.take() else { return 0 };
    drop(g);
    let mut freed = state.entries.values().map(Vec::len).sum::<usize>();
    if let Some(lz) = &state.lazy {
        freed += lz.plain.len() + lz.retained_word_bytes();
    }
    drop(state);
    freed
}

/// What a flush writes: `entries` plus the archive entries nobody replaced, rebuilt here
/// in the flush thread, not at load; and the keys to mark validated (only keys still written).
/// A flush is a cache write; it re-checks no digest (the 1209 re-check of entries
/// from archives without a verified checksum is gone with the load-time checks it fed). Unmarked
/// entries are carried over unmarked, so a load still treats them as misses.
fn flush_set(
    mut entries: HashMap<String, Vec<u8>>,
    lazy: Option<&LazyBundle>,
    mut validated: HashSet<String>,
) -> Option<(HashMap<String, Vec<u8>>, HashSet<String>)> {
    if let Some(lz) = lazy {
        let old = lz.materialize(&entries, false, true)?;
        validated.extend(old.keys().filter(|k| lz.validated.contains(*k)).cloned());
        entries.extend(old);
    }
    fix_digests(&mut entries);
    validated.retain(|k| entries.contains_key(k));
    Some((entries, validated))
}

/// Entries that reached memory without a digest (eager load: REBUILT_FIELD; migrated per-file
/// entry: STORE_MARK) get their digest now, at cache build time, for readers before 1209.
fn fix_digests(entries: &mut HashMap<String, Vec<u8>>) {
    for raw in entries.values_mut() {
        if raw.len() >= 64 && !raw[..64].iter().all(|b| b.is_ascii_hexdigit()) {
            let digest = d2r_shader_iridia::sha256(&raw[64..]).into_bytes();
            raw[..64].copy_from_slice(&digest[..64]);
        }
    }
}

fn schedule_bundle_flush() {
    if FLUSH_SCHEDULED.swap(true, Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("pairs-flush".into())
        .spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(400));
            FLUSH_SCHEDULED.store(false, Relaxed);
            flush_bundle();
        });
}

/// Turn the cache on for this process with `dir` (created on the first store). The first call
/// wins. Temporary files older than one hour (a writer killed between write and rename) are
/// removed; returns (entries, bytes, stale temporary files removed).
pub fn enable(dir: PathBuf) -> (usize, u64, usize) {
    let stats = scan(&dir);
    if bundle_on() {
        if async_load_on() {
            let bg_dir = dir.clone();
            let mut slot = PREWARM_JOIN.lock().unwrap_or_else(|p| p.into_inner());
            if slot.as_ref().is_none_or(|(d, _)| d != &bg_dir) {
                let d2 = bg_dir.clone();
                if let Ok(h) = std::thread::Builder::new()
                    .name("pairs-prewarm".into())
                    .spawn(move || {
                        load_bundle_for_dir(&d2);
                    })
                {
                    *slot = Some((bg_dir, h));
                }
            }
        } else {
            ensure_bundle_loaded(&dir);
        }
    }
    let mut d = DIR.write().unwrap_or_else(|p| p.into_inner());
    if d.is_none() {
        *d = Some(dir);
    }
    stats
}

fn dir() -> Option<PathBuf> {
    DIR.read().unwrap_or_else(|p| p.into_inner()).clone()
}

/// The cache directory for a preparation started on this thread (None = off).
pub fn current() -> Option<PathBuf> {
    if let Some(d) = TEST_DIR.with(|d| d.borrow().clone()) {
        return Some(d);
    }
    dir()
}

thread_local! {
    static TEST_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Test only: point preparations started on this thread at `dir` (None = off) and reset the
/// counters; tests on other threads keep translating (counters are touched only through a cache).
#[doc(hidden)]
pub fn set_for_test(dir: Option<PathBuf>) {
    TEST_DIR.with(|d| *d.borrow_mut() = dir);
    for c in [&HITS, &STORED, &REFUSED] {
        c.store(0, Relaxed);
    }
}

/// (loaded, translated and stored, refused) since the start.
pub fn counts() -> (usize, usize, usize) {
    (HITS.load(Relaxed), STORED.load(Relaxed), REFUSED.load(Relaxed))
}

fn scan(dir: &Path) -> (usize, u64, usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return (0, 0, 0) };
    let (mut n, mut bytes, mut removed) = (0, 0, 0);
    for e in rd.filter_map(|e| e.ok()) {
        let p = e.path();
        let meta = e.metadata().ok();
        match p.extension().and_then(|x| x.to_str()) {
            Some("zstb") => {
                bytes += meta.map_or(0, |m| m.len());
                let cnt = {
                    let g = BUNDLE.read().unwrap_or_else(|p| p.into_inner());
                    g.as_ref()
                        .filter(|s| s.dir == dir)
                        .map(|s| s.len())
                }
                .or_else(|| bundle_header_count(&p))
                .unwrap_or(0);
                n += cnt;
            }
            Some("json") | Some("zst") => {
                n += 1;
                bytes += meta.map_or(0, |m| m.len());
            }
            Some("tmp") => {
                let old = meta.and_then(|m| m.modified().ok()).and_then(|m| m.elapsed().ok()).is_some_and(|a| a.as_secs() > 3600);
                if old && std::fs::remove_file(&p).is_ok() {
                    removed += 1;
                }
            }
            _ => {}
        }
    }
    (n, bytes, removed)
}

/// One line for the start log: loads, translations stored, entries refused since the start.
pub fn summary() -> Option<String> {
    flush_bundle();
    let dir = dir()?;
    let (n, bytes, _) = scan(&dir);
    Some(format!(
        "particle pair cache {}: {} loaded, {} translated and stored, {} refused; {n} entries, {:.1} MB",
        dir.display(),
        HITS.load(Relaxed),
        STORED.load(Relaxed),
        REFUSED.load(Relaxed),
        bytes as f64 / 1e6
    ))
}

fn converter_identity() -> Option<&'static str> {
    #[cfg(feature = "map-display")]
    return Some(crate::lift::converter_identity());
    #[allow(unreachable_code)]
    None
}

/// One pair's cache entry (None when the cache is off).
pub struct PairEntry {
    path: PathBuf,
    key: String,
}

#[allow(clippy::too_many_arguments)]
pub fn entry(dir: Option<&Path>, profile: &str, vs: &SourceShader, ps: &SourceShader, cv: &CallerContract, cp: &CallerContract, draw: &DrawContract, target: &TargetContract) -> Option<PairEntry> {
    let dir = dir?;
    let key_bytes = serde_json::to_vec(&serde_json::json!({
        "version": VERSION,
        "converter": converter_identity()?,
        "profile": profile,
        "vertex": vs.identity(),
        "fragment": ps.identity(),
        "caller_vertex": cv,
        "caller_fragment": cp,
        "draw": draw,
        "target": target,
        "fragment_projection": null,
    }))
    .ok()?;
    let key = d2r_shader_iridia::sha256(&key_bytes);
    Some(PairEntry { path: dir.join(format!("{key}.json")), key })
}

impl PairEntry {
    /// The complete, versioned preparation identity including the converter, profile,
    /// authenticated source identities, caller contracts, draw contract and target.
    pub fn preparation_key(&self) -> &str {
        &self.key
    }

    fn zst_path(&self) -> PathBuf {
        let mut p = self.path.as_os_str().to_os_string();
        p.push(".zst");
        PathBuf::from(p)
    }

    /// The stored preparation after every check of the module doc, else None (translate).
    /// Reads in-memory solid bundle `bundle.zstb` first, falling back transparently to
    /// legacy `<key>.json.zst` and uncompressed `<key>.json`.
    /// No digest, no checksum and no `validate_artifact` on load. Only an entry
    /// validated when it was stored (bundle mark or [`STORE_MARK`]) is accepted, once its profile
    /// and both source identities (also part of the key) compare equal; an unmarked one is a miss.
    pub fn load(&self, profile: &str, vs: &SourceShader, ps: &SourceShader) -> Option<PreparedGraphics> {
        let mut migrated_from: Option<PathBuf> = None;
        let mut historical = None;
        // (stored bytes, body offset, validated when stored per the bundle's marks).
        let (bytes, body_at, bundle_marked) = if bundle_on() {
            let dir = self.path.parent()?;
            ensure_bundle_loaded(dir);
            let found = {
                let g = BUNDLE.read().unwrap_or_else(|p| p.into_inner());
                g.as_ref().filter(|s| s.dir == dir).and_then(|s| {
                    let marked = s.validated.contains(&self.key);
                    match s.entries.get(&self.key) {
                        Some(raw) => Some(Ok((raw.clone(), marked))),
                        None => s.lazy.clone().map(|lz| Err((lz, marked))),
                    }
                })
            };
            // Rebuild the archive entry outside the lock (without its digest field).
            let from_bundle = match found {
                Some(Ok((raw, marked))) => Some((raw, 64, marked)),
                Some(Err((lz, marked))) => {
                    let marked = marked || lz.validated.contains(&self.key);
                    if marked {
                        historical = ident().filter(|id| !lz.is_current(&self.key, id) && prune_on());
                    }
                    lz.entry_with_prefix(&self.key, false, historical.is_some()).map(|(raw, at)| (raw, at, marked))
                }
                None => None,
            };
            match from_bundle {
                Some(found) => found,
                None => {
                    let (raw, from) = self.read_file()?;
                    migrated_from = Some(from);
                    (raw, 64, false)
                }
            }
        } else {
            let (raw, _) = self.read_file()?;
            (raw, 64, false)
        };
        let r = (|| {
            // Each refusal cause counted.
            let Some((body, file_marked)) = entry_body(&bytes, body_at) else {
                MISS_PARSE.fetch_add(1, Relaxed);
                return None;
            };
            if !(bundle_marked || file_marked) {
                MISS_UNMARKED.fetch_add(1, Relaxed);
                return None;
            }
            let Ok(p) = serde_json::from_slice::<PreparedGraphics>(body) else {
                MISS_PARSE.fetch_add(1, Relaxed);
                return None;
            };
            if !(p.profile == profile && p.vertex.identity().source == *vs.identity() && p.fragment.identity().source == *ps.identity()) {
                MISS_VALIDATE.fetch_add(1, Relaxed);
                return None;
            }
            Some(p)
        })();
        match &r {
            Some(_) => {
                HITS.fetch_add(1, Relaxed);
                if let (Some(legacy), Some(dir)) = (migrated_from, self.path.parent()) {
                    // A marked per-file entry moves into the bundle with its mark.
                    if self.insert_bundle(dir, bytes, Some(legacy)) {
                        schedule_bundle_flush();
                    }
                } else if let Some(current) = historical {
                    self.touch(current, bytes);
                }
            }
            None => {
                REFUSED.fetch_add(1, Relaxed);
            }
        };
        r
    }

    // Promote only a successful read of a historical, marked archive record.
    // A concurrent trim can expire it during decoding. Its validated bytes are
    // still available to the reader, without keeping the whole archive alive.
    fn touch(&self, current: &str, raw: Vec<u8>) {
        let Some(dir) = self.path.parent() else { return };
        let (mut slot, reloaded) = Self::write_slot(dir);
        let Some(state) = slot.as_mut().filter(|s| s.dir == dir) else { return };
        // An unreadable archive is indistinguishable from a missing file.
        // Never reconstruct the whole archive from one row in that case.
        let save = if state.entries.contains_key(&self.key) || state.untagged || state.lazy.is_none() {
            false
        } else if let Some(lazy) = state.lazy.as_ref().filter(|l| l.index.contains_key(&self.key)) {
            // A newer store may already have reached disk and been reloaded.
            let new = !lazy.is_current(&self.key, current) && lazy.validated.contains(&self.key)
                && state.touched.insert(self.key.clone());
            state.touch_unsaved |= new;
            new
        } else {
            state.entries.insert(self.key.clone(), raw);
            state.validated.insert(self.key.clone());
            state.dirty = true;
            true
        };
        // A private recovery reload must not restart residency. Keep pending
        // changes through a failed publication, just like a normal cold trim.
        if reloaded {
            if !save {
                let unused = slot.take();
                drop(slot);
                drop(unused);
                return;
            }
            state.release_requested = true;
            state.preserve_ages = true;
        }
        drop(slot);
        if reloaded {
            flush_bundle();
        } else if save {
            schedule_bundle_flush();
        }
    }

    /// The per-file entry (`<key>.json.zst`, else `<key>.json`) and the file it came from; None when
    /// neither exists or the `.zst` does not decode (counted as refused).
    fn read_file(&self) -> Option<(Vec<u8>, PathBuf)> {
        let zp = self.zst_path();
        match std::fs::read(&zp) {
            Ok(compressed) => match zstd_decode_all(&compressed) {
                Some(raw) => Some((raw, zp)),
                None => {
                    REFUSED.fetch_add(1, Relaxed);
                    None
                }
            },
            Err(_) => match std::fs::read(&self.path) {
                Ok(raw) => Some((raw, self.path.clone())),
                Err(_) => {
                    MISS_ABSENT.fetch_add(1, Relaxed); // paircause (diagnostic only)
                    None
                }
            },
        }
    }

    // Cold release can remove a clean slot after ensure_bundle_loaded, including
    // while a legacy entry is read and checked. Rejoin the ordinary loader only
    // on that miss. Install the reloaded state and its first write together.
    fn write_slot(dir: &Path) -> (std::sync::RwLockWriteGuard<'static, Option<BundleState>>, bool) {
        let mut reloaded = false;
        let mut slot = BUNDLE.write().unwrap_or_else(|p| p.into_inner());
        if slot.is_none() {
            drop(slot);
            let _loading = BUNDLE_LOADING.lock().unwrap_or_else(|p| p.into_inner());
            slot = BUNDLE.write().unwrap_or_else(|p| p.into_inner());
            if slot.is_none() {
                drop(slot);
                let loaded = BundleState::new(dir.to_path_buf());
                slot = BUNDLE.write().unwrap_or_else(|p| p.into_inner());
                // Only loaders can populate an empty slot, all under BUNDLE_LOADING.
                *slot = Some(loaded);
                reloaded = true;
            }
        }
        (slot, reloaded)
    }

    fn insert_bundle(&self, dir: &Path, raw: Vec<u8>, legacy: Option<PathBuf>) -> bool {
        let (mut slot, _) = Self::write_slot(dir);
        let Some(state) = slot.as_mut().filter(|s| s.dir == dir) else { return false };
        let replaced = state.entries.insert(self.key.clone(), raw);
        state.validated.insert(self.key.clone());
        if let Some(path) = legacy {
            state.legacy_to_prune.push(path);
        }
        state.dirty = true;
        drop(slot);
        drop(replaced);
        true
    }

    /// Store a fresh preparation (best effort: a failed write leaves no entry).
    /// When `D2R_PAIRS_BUNDLE` is on (default), stores into the solid Zstd-5
    /// `bundle.zstb` archive; with `=0`, writes individual `<key>.json.zst` (or `<key>.json`).
    /// Validation is the store-time step (cache build time; for a translator result
    /// the client's in-process mark answers it without a translator call or hash). Only a validated
    /// preparation is stored, marked, so later loads skip the validation; a refused one is not stored.
    pub fn store(&self, p: &PreparedGraphics) {
        let Ok(body) = serde_json::to_vec(p) else { return };
        let Some(dir) = self.path.parent() else { return };
        if p.validate_artifact().is_err() {
            return;
        }
        if bundle_on() {
            // The digest field stays in bundle entries (cache build time) for readers before 1209.
            let mut raw = d2r_shader_iridia::sha256(&body).into_bytes();
            raw.extend_from_slice(&body);
            ensure_bundle_loaded(dir);
            if self.insert_bundle(dir, raw, None) {
                STORED.fetch_add(1, Relaxed);
                schedule_bundle_flush();
            }
            return;
        }
        // A per-file entry carries the store-time mark in place of the digest field.
        let mut raw = STORE_MARK.to_vec();
        raw.extend_from_slice(&body);
        let _ = std::fs::create_dir_all(dir);
        static N: AtomicUsize = AtomicUsize::new(0);
        // An encoder failure or panic writes the plain entry instead (the reader accepts both) rather than
        // crashing (root 1209). The frame carries the content size and the XXH64 checksum (cache build
        // time); readers do not check it.
        let compressed = if compress_on() {
            let c = zstd_checked_frame(&raw, ZSTD_LEVEL);
            if c.is_none() {
                eprintln!("pairs: zstd encoder failed; entry stored uncompressed");
            }
            c
        } else {
            None
        };
        let (target, payload) = match compressed {
            Some(c) => (self.zst_path(), c),
            None => {
                // The loader prefers the .zst: drop a stale one so the plain entry is the one read.
                if compress_on() {
                    let _ = std::fs::remove_file(self.zst_path());
                }
                (self.path.clone(), raw)
            }
        };
        let tmp = self.path.with_extension(format!("{}-{}.tmp", std::process::id(), N.fetch_add(1, Relaxed)));
        if std::fs::write(&tmp, &payload).is_ok() && std::fs::rename(&tmp, &target).is_ok() {
            STORED.fetch_add(1, Relaxed);
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

#[cfg(test)]
mod lazy_pool_tests {
    use super::*;

    fn archive() -> (LazyBundle, HashMap<String, Vec<u8>>) {
        let entries = (0..2)
            .map(|i| {
                let pair = serde_json::json!({
                    "profile": format!("example-{i}"),
                    "vertex": {"payload": {"words": [0, 1, 119734787, u32::MAX], "evidence": "v".repeat(8192)}},
                    "fragment": {"payload": {"words": [], "text": format!("unique-{i}")}},
                });
                let mut raw = STORE_MARK.to_vec();
                raw.extend(serde_json::to_vec(&pair).unwrap());
                (format!("key-{i}"), raw)
            })
            .collect::<HashMap<_, _>>();
        let marked = entries.keys().cloned().collect();
        let encoded = encode_bundle_v3(None, &entries, &marked, &HashSet::new(), "converter").unwrap();
        let lazy = LazyBundle::parse(decompress_bundle(&encoded).unwrap()).unwrap();
        (lazy, entries)
    }

    #[test]
    fn shared_words_expand_once_and_unique_shells_stay_borrowed() {
        let (lazy, entries) = archive();
        assert_eq!(lazy.pool.len(), 3);
        assert_eq!(lazy.retained_word_bytes(), 0);
        let LazyRec::Pooled { v, f, .. } = lazy.index["key-0"] else { panic!("expected pooled entry") };
        let LazyRec::Pooled { v: other_v, f: other_f, .. } = lazy.index["key-1"] else { panic!("expected pooled entry") };
        assert_eq!(v, other_v);
        assert_ne!(f, other_f);
        std::thread::scope(|scope| {
            for (key, original) in &entries {
                let bundle = &lazy;
                scope.spawn(move || {
                    for _ in 0..3 {
                        let (body, at) = bundle.entry(key, false).unwrap();
                        assert_eq!(at, 0);
                        assert_eq!(body, original[64..]);
                    }
                });
            }
        });
        let parts = lazy.pool_shader(v).unwrap();
        assert_eq!(parts[1], b"[0,1,119734787,4294967295]");
        assert_eq!(lazy.retained_word_bytes(), parts[1].len());
        assert_eq!(parts[0].as_ptr(), lazy.plain[lazy.pool[v].0..].as_ptr());
        assert_eq!(lazy.pool_shader(f).unwrap()[0].as_ptr(), lazy.plain[lazy.pool[f].0..].as_ptr());
        for (key, original) in &entries {
            assert_eq!(lazy.get(key).unwrap()[64..], original[64..]);
            assert_eq!(lazy.pool_shader(v).unwrap()[1].as_ptr(), parts[1].as_ptr());
        }
        assert_eq!(lazy.retained_word_bytes(), parts[1].len());
    }

    #[test]
    fn damaged_word_marker_is_a_miss_for_all_references() {
        let (mut lazy, _) = archive();
        let LazyRec::Pooled { v, .. } = lazy.index["key-0"] else { panic!("expected pooled entry") };
        let (sa, sl, ..) = lazy.pool[v];
        let pos = find_subslice(&lazy.plain[sa..sa + sl], SENTINEL_W_QUOTED).unwrap();
        lazy.plain[sa + pos] = b'?';
        for key in ["key-0", "key-1", "key-0"] {
            assert!(lazy.entry(key, false).is_none());
            assert!(matches!(lazy.pool_words[v].get(), Some(None)));
        }
        assert_eq!(lazy.retained_word_bytes(), 0);
    }

    /// Read an existing archive without enabling the global cache or writing any entries.
    /// Compare the retained payload lengths for a full traversal of the same pool.
    #[test]
    #[ignore = "set D2R_TEST_PAIR_BUNDLE to a local pooled particle archive"]
    fn installed_pool_retained_bytes() {
        let path = std::env::var_os("D2R_TEST_PAIR_BUNDLE").expect("D2R_TEST_PAIR_BUNDLE");
        let encoded = std::fs::read(path).unwrap();
        let lazy = LazyBundle::parse(decompress_bundle(&encoded).unwrap()).unwrap();
        assert_eq!(lazy.retained_word_bytes(), 0);
        let mut whole_shader_bytes = 0;
        let mut borrowed_bytes = 0;
        for (i, &(sa, sl, wa, wl)) in lazy.pool.iter().enumerate() {
            let [before, words, after] = lazy.pool_shader(i).unwrap();
            let shell = &lazy.plain[sa..sa + sl];
            if wl == 0 {
                assert_eq!(before, shell);
                assert!(words.is_empty() && after.is_empty());
            } else {
                let pos = find_subslice(shell, SENTINEL_W_QUOTED).unwrap();
                assert_eq!(before, &shell[..pos]);
                assert_eq!(after, &shell[pos + SENTINEL_W_QUOTED.len()..]);
                let decoded: Vec<u32> = serde_json::from_slice(words).unwrap();
                assert_eq!(decoded.len(), wl / 4);
                for (j, w) in decoded.iter().enumerate() {
                    for (lane, byte) in w.to_le_bytes().iter().enumerate() {
                        assert_eq!(*byte, lazy.plain[wa + lane * decoded.len() + j]);
                    }
                }
            }
            whole_shader_bytes += before.len() + words.len() + after.len();
            borrowed_bytes += before.len() + after.len();
        }
        let retained = lazy.retained_word_bytes();
        assert!(borrowed_bytes > 0);
        assert_eq!(retained + borrowed_bytes, whole_shader_bytes);
        eprintln!(
            "pair pool: {} stages, archive {} B, whole shaders {} B, retained words {} B, saved {} B",
            lazy.pool.len(), lazy.plain.len(), whole_shader_bytes, retained, borrowed_bytes
        );
    }
}

#[cfg(test)]
mod compress_tests {
    use super::*;
    use structured_zstd::encoding::compress_slice_to_vec;

    #[test]
    fn zstd_level5_payload_compresses_and_scan_counts_both_extensions() {
        let dir = std::env::temp_dir().join(format!("pairs-zstd-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let body = serde_json::json!({"vertex": "x".repeat(4096), "fragment": "y".repeat(4096)}).to_string();
        let mut raw = d2r_shader_iridia::sha256(body.as_bytes()).into_bytes();
        raw.extend_from_slice(body.as_bytes());
        let compressed = compress_slice_to_vec(&raw, CompressionLevel::from_level(ZSTD_LEVEL));
        assert!(compressed.len() * 10 < raw.len(), "expected >10x compression on repetitive JSON ({} vs {})", compressed.len(), raw.len());
        let decoded = zstd_decode_all(&compressed).unwrap();
        assert_eq!(decoded, raw);
        std::fs::write(dir.join("aaa.json.zst"), &compressed).unwrap();
        std::fs::write(dir.join("bbb.json"), &raw).unwrap();
        let (n, bytes, removed) = scan(&dir);
        assert_eq!(n, 2);
        assert_eq!(bytes, (compressed.len() + raw.len()) as u64);
        assert_eq!(removed, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn solid_bundle_roundtrip_beats_per_file_zst_and_scans_entries() {
        let dir = std::env::temp_dir().join(format!("pairs-bundle-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut entries = HashMap::new();
        let mut indiv_bytes = 0usize;
        let shared = "\"uniforms\":[\"cb0\",\"cb1\",\"cb2\",\"cb3\",\"cb4\",\"cb5\",\"cb6\",\"cb7\"],\"words\":[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16]".repeat(64);
        for i in 0..32u32 {
            let key = format!("{i:064x}");
            let body = format!("{{\"pair\":{i},\"data\":{{{shared}}}}}");
            let mut raw = d2r_shader_iridia::sha256(body.as_bytes()).into_bytes();
            raw.extend_from_slice(body.as_bytes());
            indiv_bytes += compress_slice_to_vec(&raw, CompressionLevel::from_level(ZSTD_LEVEL)).len();
            entries.insert(key, raw);
        }
        let bundled = encode_bundle(&entries, &HashSet::new()).expect("encode bundle1204");
        assert!(
            bundled.len() * 3 < indiv_bytes,
            "solid bundle ({} B) should be >3x smaller than 32 individual .json.zst ({} B)",
            bundled.len(),
            indiv_bytes
        );
        let decoded = decode_bundle(&bundled).expect("decode bundle1204");
        assert_eq!(decoded, entries);
        assert!(decode_bundle(b"corrupt data").is_none(), "corrupt bundle returns None");

        let path = dir.join(BUNDLE_FILE);
        std::fs::write(&path, &bundled).unwrap();
        assert_eq!(bundle_header_count(&path), Some(32));
        let (n, bytes, removed) = scan(&dir);
        assert_eq!(n, 32);
        assert_eq!(bytes, bundled.len() as u64);
        assert_eq!(removed, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn solid_bundle_v2_dedup_and_binary_words_roundtrip() {
        // Simulate 40 pairs sharing 4 unique vertex + 5 unique fragment shaders with large SPIR-V word arrays.
        let mut entries = HashMap::new();
        let make_shader = |tag: u32| {
            let words: Vec<u32> = (0..2048u32).map(|i| 119734787u32.wrapping_add(tag * 997 + i * 13)).collect();
            serde_json::json!({
                "identity": {"tag": tag},
                "payload": {
                    "kind": "ControlledSpirv",
                    "words": words,
                    "evidence": {
                        "correspondence": format!("corr_{tag}_").repeat(120),
                        "receipt": format!("rcpt_{tag}_").repeat(40),
                    }
                }
            })
        };
        let vs: Vec<_> = (0..4u32).map(make_shader).collect();
        let fs: Vec<_> = (10..15u32).map(make_shader).collect();
        for i in 0..40u32 {
            let key = format!("{i:064x}");
            let body = serde_json::to_vec(&serde_json::json!({
                "schema": "test-v1",
                "profile": "p1",
                "requires_host_profile_admission": true,
                "vertex": vs[(i % 4) as usize],
                "fragment": fs[((i / 4) % 5) as usize],
                "linkage": {"id": i},
            }))
            .unwrap();
            let mut raw = d2r_shader_iridia::sha256(&body).into_bytes();
            raw.extend_from_slice(&body);
            entries.insert(key, raw);
        }
        let v1 = encode_bundle_v1(&entries, &HashSet::new()).expect("v1");
        let v2 = encode_bundle_v2(&entries, &HashSet::new()).expect("v2");
        assert!(
            v2.len() * 2 < v1.len(),
            "v2 pooled+binary+LDM ({} B) should be >2x smaller than v1 ({} B)",
            v2.len(),
            v1.len()
        );
        let decoded = decode_bundle(&v2).expect("decode v2");
        assert_eq!(decoded.len(), entries.len());
        for (k, orig) in &entries {
            let got = decoded.get(k).expect("key present");
            let (dig, body) = (got.get(..64).unwrap(), got.get(64..).unwrap());
            // An eager load hashes nothing; the flush writes the digest.
            assert_eq!(dig, &REBUILT_FIELD[..], "placeholder digest field on load");
            let orig_val: serde_json::Value = serde_json::from_slice(&orig[64..]).unwrap();
            let got_val: serde_json::Value = serde_json::from_slice(body).unwrap();
            assert_eq!(got_val, orig_val, "semantically identical PreparedGraphics JSON");
        }
        // Backward-compat: v1 still decodes cleanly too.
        assert_eq!(decode_bundle(&v1).expect("decode v1"), entries);
        // The indexed archive rebuilds each entry exactly as the eager decode does.
        let lz = LazyBundle::parse(decompress_bundle(&v2).unwrap()).expect("index v2");
        assert_eq!(lz.index.len(), entries.len());
        for (k, eager) in &decoded {
            let full = lz.get(k).expect("lazy entry");
            assert_eq!(full[64..], eager[64..], "lazy entry {k} equals the eager one");
            assert_eq!(&full[..64], d2r_shader_iridia::sha256(&full[64..]).as_bytes(), "flush form carries the digest");
            assert_eq!(lz.get_for_load(k).as_ref(), Some(eager), "load form {k}");
        }
        assert!(lz.get(&"f".repeat(64)).is_none(), "unknown key");
        let mut stored = HashMap::new();
        stored.insert(format!("{:064x}", 3), b"replaced".to_vec());
        stored.insert("new".to_string(), b"added".to_vec());
        let rest = lz.materialize(&stored, false, true).unwrap();
        assert_eq!(rest.len(), entries.len() - 1, "a replaced entry is not rebuilt");
        let state = BundleState::with(PathBuf::new(), stored, Some(std::sync::Arc::new(lz)), HashSet::new());
        assert_eq!(state.len(), entries.len() + 1, "stored + archive entries, a replaced one counted once");
        // A v1 archive is not indexed as v2; deps 1209: a changed trailer digest still indexes
        // (no load-time hash), a truncated archive does not (structure).
        assert!(LazyBundle::parse(decompress_bundle(&v1).unwrap()).is_none());
        let mut bad = decompress_bundle(&v2).unwrap();
        let n = bad.len();
        bad[n - 1] ^= 1;
        assert!(LazyBundle::parse(bad.clone()).is_some(), "the trailer digest is not checked on load");
        bad.truncate(n / 2);
        assert!(LazyBundle::parse(bad).is_none(), "truncated archive indexed");
        eprintln!("pairs v2 dedup+binary+LDM: v1 {} B -> v2 {} B ({:.2}x smaller)", v1.len(), v2.len(), v1.len() as f64 / v2.len() as f64);
    }
}

/// The pair cache's zstd streams as libzstd wrote them (before the switch to
/// structured-zstd) and as the v2 writer writes them now.
#[cfg(test)]
mod libzstd_compat_tests {
    use super::*;

    // Frames written by the C libzstd 1.5.6 (python `zstandard` 0.23.0, the generator
    // is quoted in wiki/Technical/Native build dependencies.md). Caches written before the switch to
    // structured-zstd carry exactly these frame forms, so these tests pin that they still decode.
    /// libzstd 1.5.6 streaming form, level 5, no content size, of `libzstd_sample(2048)` (325 B, sha256 bc3748d687dc2c73)
    const LIBZSTD_S5: &[u8] = b"\x28\xb5\x2f\xfd\x00\x08\xe5\x09\x00\x04\x12\x00\x77\xe5\x29\xb8\x94\x98\x2e\xc0\x01\x16\xbb\x30\
        \x1b\x4d\xe1\x1d\xc1\x02\x2e\x65\xe9\x86\x2b\xd6\x49\xb5\x03\x19\x89\x08\xee\x72\xcc\x6a\x93\x04\
        \x9b\x8b\xe0\xee\x31\x99\xdd\x17\x05\x4b\x7c\xd7\x3b\xfc\x92\x97\xde\x06\x0c\x2c\x68\x61\x34\xe7\
        \xe2\xe9\x07\x15\xf6\x5f\x15\xcb\x3a\x8f\x55\x08\xd5\xfc\x43\xda\x6c\x83\x17\x19\x09\x8a\x7d\xae\
        \xbb\xf8\xc9\x15\x69\x0a\xaa\xf8\x56\x1c\xa0\xec\xc2\x8b\x0b\xef\x6b\xab\xb8\x3b\x7f\xe8\x0a\x0c\
        \x42\x82\x31\xcb\x2a\x69\x58\xbf\x0d\xfa\x62\x34\x87\x81\x86\x8f\x3b\x0e\x77\x95\xb2\x39\x9f\xff\
        \x4e\x97\x0f\xb8\xef\xef\xd4\x43\x2d\x8f\xdc\x10\x4c\xe4\x2a\x3a\x98\xe6\xbb\xbd\x11\x77\x9b\xf5\
        \xcf\xf2\x81\x71\x0d\x12\xcd\xa6\x90\x97\xd6\x51\x46\x48\x13\x49\xb1\x67\x8e\x15\x8b\x2c\xc3\x14\
        \x68\x86\x8d\x61\x90\xf2\xa9\xb3\x15\x32\xd3\xf0\xde\x02\xcf\xdd\xb4\x16\xfe\x75\xda\x83\xea\x68\
        \x57\xcd\x17\xdb\x67\x12\xf9\x5d\x8f\x74\xcf\x18\xf4\x99\xb3\xe7\xcf\xbf\x0e\x84\x19\x43\xe1\xd1\
        \x2e\xdb\x34\x5d\xfb\x1a\x60\xee\x18\xe3\x0b\x82\xc4\x6b\x1b\xa9\xd4\xfd\xd3\xfd\x29\x24\xaf\x1c\
        \x12\xab\xbe\x71\x8f\x2b\xfa\xbb\x1d\xeb\x32\xbe\xad\x5e\xb7\xfb\x8d\x1e\xac\xd8\x45\x36\x28\xc3\
        \x81\x84\x1f\x24\xd8\xcc\xa9\x8e\x9f\xe8\x5a\x20\xa4\x10\x10\xe1\xf9\x01\xe0\xc7\x26\x24\x49\x92\
        \x24\x49\x92\x49\x12\x49\x92\x24\x49\xd6\x49\x02\x01";

    /// libzstd 1.5.6 pair-cache v2 form (level 9, pledged size, XXH64 checksum, LDM, windowLog 27) of `D2PB`, version 2, count 0, `libzstd_sample(2048)` (340 B, sha256 3392ccfd0448aff5)
    const LIBZSTD_V2: &[u8] = b"\x28\xb5\x2f\xfd\x64\x10\x07\x35\x0a\x00\x94\x12\x44\x32\x50\x42\x31\x32\x30\x34\x02\x00\x77\xe5\
        \x29\xb8\x94\x98\x2e\xc0\x01\x16\xbb\x30\x1b\x4d\xe1\x1d\xc1\x02\x2e\x65\xe9\x86\x2b\xd6\x49\xb5\
        \x03\x19\x89\x08\xee\x72\xcc\x6a\x93\x04\x9b\x8b\xe0\xee\x31\x99\xdd\x17\x05\x4b\x7c\xd7\x3b\xfc\
        \x92\x97\xde\x06\x0c\x2c\x68\x61\x34\xe7\xe2\xe9\x07\x15\xf6\x5f\x15\xcb\x3a\x8f\x55\x08\xd5\xfc\
        \x43\xda\x6c\x83\x17\x19\x09\x8a\x7d\xae\xbb\xf8\xc9\x15\x69\x0a\xaa\xf8\x56\x1c\xa0\xec\xc2\x8b\
        \x0b\xef\x6b\xab\xb8\x3b\x7f\xe8\x0a\x0c\x42\x82\x31\xcb\x2a\x69\x58\xbf\x0d\xfa\x62\x34\x87\x81\
        \x86\x8f\x3b\x0e\x77\x95\xb2\x39\x9f\xff\x4e\x97\x0f\xb8\xef\xef\xd4\x43\x2d\x8f\xdc\x10\x4c\xe4\
        \x2a\x3a\x98\xe6\xbb\xbd\x11\x77\x9b\xf5\xcf\xf2\x81\x71\x0d\x12\xcd\xa6\x90\x97\xd6\x51\x46\x48\
        \x13\x49\xb1\x67\x8e\x15\x8b\x2c\xc3\x14\x68\x86\x8d\x61\x90\xf2\xa9\xb3\x15\x32\xd3\xf0\xde\x02\
        \xcf\xdd\xb4\x16\xfe\x75\xda\x83\xea\x68\x57\xcd\x17\xdb\x67\x12\xf9\x5d\x8f\x74\xcf\x18\xf4\x99\
        \xb3\xe7\xcf\xbf\x0e\x84\x19\x43\xe1\xd1\x2e\xdb\x34\x5d\xfb\x1a\x60\xee\x18\xe3\x0b\x82\xc4\x6b\
        \x1b\xa9\xd4\xfd\xd3\xfd\x29\x24\xaf\x1c\x12\xab\xbe\x71\x8f\x2b\xfa\xbb\x1d\xeb\x32\xbe\xad\x5e\
        \xb7\xfb\x8d\x1e\xac\xd8\x45\x36\x28\xc3\x81\x84\x1f\x24\xd8\xcc\xa9\x8e\x9f\xe8\x5a\x20\x98\x10\
        \x5e\x7f\x00\x11\xfc\xff\xff\xf7\x1b\x24\x49\x92\x24\x49\x92\x24\x89\x64\x92\x24\x49\xc7\x56\xa5\
        \x78\xd3\x4c\x3f";

    /// The plain bytes of the libzstd fixtures: 56 of every 64 bytes are the record counter.
    fn libzstd_sample(len: usize) -> Vec<u8> {
        let mut x = 0x9E37_79B9u32;
        (0..len)
            .map(|i| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                if i % 64 < 56 { (i / 64) as u8 } else { x as u8 }
            })
            .collect()
    }

    #[test]
    fn libzstd_entry_and_v2_bundle_still_decode() {
        let plain = libzstd_sample(2048);
        // `<key>.json.zst` and v1 bundles: libzstd's streaming form, no content size in the header.
        assert_eq!(
            structured_zstd::decoding::read_frame_content_size(LIBZSTD_S5).unwrap(),
            structured_zstd::decoding::FrameContentSize::Unknown
        );
        assert_eq!(zstd_decode_all(LIBZSTD_S5).as_deref(), Some(plain.as_slice()));

        // v2 bundle: level 9, pledged size, checksum, LDM, window 2^27.
        let mut v2 = BUNDLE_MAGIC.to_vec();
        v2.extend_from_slice(&BUNDLE_VERSION_V2.to_le_bytes());
        v2.extend_from_slice(&0u32.to_le_bytes());
        v2.extend_from_slice(&plain);
        assert_eq!(decompress_bundle(LIBZSTD_V2).as_deref(), Some(v2.as_slice()));
        // libzstd's v2 frames carry the checksum and the content size; its streaming entries carry
        // neither (deps 1209: a load checks neither).
        assert!(zstd_content_checked(LIBZSTD_V2, v2.len()), "libzstd v2 frame is checksummed");
        assert!(!zstd_content_checked(LIBZSTD_S5, plain.len()), "libzstd streaming entry has no checksum");
        let dir = std::env::temp_dir().join(format!("pairs-libzstd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(BUNDLE_FILE);
        std::fs::write(&path, LIBZSTD_V2).unwrap();
        assert_eq!(bundle_header_count(&path), Some(0), "header-only streaming read");
        let _ = std::fs::remove_dir_all(&dir);

        // The last four bytes are the XXH64 content checksum. deps 1209: the decoder neither
        // computes nor compares it, so a flipped checksum bit still decodes to the same bytes.
        let mut bad = LIBZSTD_V2.to_vec();
        let n = bad.len();
        bad[n - 1] ^= 1;
        assert_eq!(decompress_bundle(&bad).as_deref(), Some(v2.as_slice()), "checksum consulted on load");
        assert!(zstd_decode_all(&LIBZSTD_S5[..LIBZSTD_S5.len() - 7]).is_none(), "truncated frame accepted");
        assert!(zstd_decode_all(&[]).is_none(), "empty input accepted");
    }

    #[test]
    fn v2_writer_settings_roundtrip() {
        // Over 2 MiB of plain archive, so the writer takes the long-distance-matching branch.
        let mut entries = HashMap::new();
        for i in 0..48u32 {
            let mut raw = libzstd_sample(64 << 10);
            raw[..4].copy_from_slice(&i.to_le_bytes());
            entries.insert(format!("{i:064x}"), raw);
        }
        let z = encode_bundle_v2(&entries, &HashSet::new()).expect("v2");
        let plain = decompress_bundle(&z).expect("decompress v2");
        assert!(plain.len() >= ZSTD_LDM_MIN_BYTES);
        assert_eq!(
            structured_zstd::decoding::read_frame_content_size(&z).unwrap(),
            structured_zstd::decoding::FrameContentSize::Known(plain.len() as u64),
            "pledged size in the header"
        );
        assert_eq!(z[4] & 0x04, 0x04, "content checksum flag");
        assert_eq!(decode_bundle(&z).expect("decode v2"), entries);
        // The checksum is written but not checked on load.
        let mut bad = z.clone();
        let n = bad.len();
        bad[n - 1] ^= 1;
        assert_eq!(decompress_bundle(&bad), Some(plain), "checksum consulted on load");
    }

    #[test]
    fn v2_ldm_window_settings_and_window_log_max() {
        // Encoder: LDM on and window log 27, as libzstd was configured.
        let p = v2_ldm_params(CompressionLevel::from_level(ZSTD_V2_LEVEL)).expect("v2 params");
        assert!(p.long_distance_matching_enabled(), "long-distance matching");
        assert_eq!(p.window_log_for(None, 0), ZSTD_V2_WLOG, "window log, unknown size");
        assert_eq!(p.window_log_for(Some(256 << 20), 0), ZSTD_V2_WLOG, "window log, 256 MiB archive");
        assert!(p.window_log_for(Some(3 << 20), 0) <= ZSTD_V2_WLOG, "window covers a small archive");
        // Decoder: libzstd's `window_log_max(27)` / default limit. A raw one-block frame ("A") whose
        // window descriptor asks for 2^27 decodes; one asking for 2^28 is refused, by the pair-cache
        // decoder and by a default decoder (the other call sites) alike.
        let frame = |wd: u8| vec![0x28, 0xB5, 0x2F, 0xFD, 0x00, wd, 0x09, 0x00, 0x00, b'A'];
        let (w27, w28) = (frame(17 << 3), frame(18 << 3));
        assert_eq!(zstd_decode_all(&w27).as_deref(), Some(&b"A"[..]), "2^27 window refused");
        assert!(zstd_decode_all(&w28).is_none(), "2^28 window accepted by the pair-cache decoder");
        let default_decode = |b: &[u8]| -> Option<Vec<u8>> {
            let mut plain = Vec::new();
            let mut frames = StreamingDecoder::new(b);
            frames.decoder_mut().set_content_checksum(ContentChecksum::None);
            frames.read_to_end(&mut plain).ok().map(|_| plain)
        };
        assert_eq!(default_decode(&w27).as_deref(), Some(&b"A"[..]), "default decoder refused 2^27");
        assert!(default_decode(&w28).is_none(), "default decoder accepted 2^28");
    }
}

/// root 1209: damaged pair archives and entries are misses (None), never panics.
#[cfg(test)]
mod panic_guard_tests {
    use super::*;

    fn damaged_frames() -> (Vec<u8>, Vec<Vec<u8>>) {
        let plain: Vec<u8> = (0..20_000u32).flat_map(|i| (i.wrapping_mul(2_654_435_761) >> 7).to_le_bytes()).collect();
        let good = structured_zstd::encoding::compress_slice_to_vec(&plain, structured_zstd::encoding::CompressionLevel::from_level(1));
        let truncated = good[..good.len() / 2].to_vec();
        let mut garbage = vec![0x28, 0xB5, 0x2F, 0xFD];
        garbage.extend_from_slice(&[0xFF; 64]);
        let mut flipped = good.clone();
        let mid = flipped.len() / 2;
        flipped[mid] ^= 0x55;
        (plain, vec![truncated, garbage, flipped])
    }

    #[test]
    fn damaged_pair_zstd_is_a_miss() {
        let (_, damaged) = damaged_frames();
        assert!(zstd_decode_all(&damaged[0]).is_none(), "truncated frame");
        assert!(zstd_decode_all(&damaged[1]).is_none(), "garbage after the magic");
        let _ = zstd_decode_all(&damaged[2]);
        let dir = std::env::temp_dir().join(format!("pairs-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (i, bad) in damaged.iter().enumerate() {
            assert!(decode_bundle(bad).is_none(), "bundle case {i}");
            let path = dir.join(format!("bad{i}.zstb"));
            std::fs::write(&path, bad).unwrap();
            assert!(bundle_header_count(&path).is_none(), "header case {i}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Loads compute no digest and no
/// checksum; marks set at store time are trusted by structure; damaged frames stay misses (no panics).
#[cfg(test)]
mod hash_free_load_tests {
    use super::*;

    fn entry_bytes(body: &[u8]) -> Vec<u8> {
        let mut raw = d2r_shader_iridia::sha256(body).into_bytes();
        raw.extend_from_slice(body);
        raw
    }

    fn sample_entries() -> HashMap<String, Vec<u8>> {
        let mut entries = HashMap::new();
        for i in 0..6u32 {
            let shader = |tag: u32| serde_json::json!({"identity": {"tag": tag}, "payload": {"words": (0..64u32).map(|w| w * 7 + tag).collect::<Vec<_>>()}});
            let body = if i < 4 {
                serde_json::to_vec(&serde_json::json!({"profile": "p", "vertex": shader(i % 2), "fragment": shader(10 + i), "linkage": {"id": i}})).unwrap()
            } else {
                format!("raw entry {i} ").repeat(40).into_bytes()
            };
            entries.insert(format!("{i:064x}"), entry_bytes(&body));
        }
        entries
    }

    // The test process owns the global bundle. Only its writer thread receives this hook.
    thread_local! {
        pub(super) static AFTER_SNAPSHOT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
            const { std::cell::RefCell::new(None) };
    }

    fn publication_order(fail_rename: bool, trim_initiated: bool) {
        use std::{fs, sync::mpsc};
        assert!(bundle_on() && lazy_on() && dedup_on());
        assert!(BUNDLE.read().unwrap().is_none() && dir().is_none());
        let root = std::env::temp_dir().join(format!(
            "pair-publication-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let target = root.join(BUNDLE_FILE);
        let legacy = root.join("migrated.json");
        fs::write(&legacy, b"retained until published").unwrap();
        if fail_rename {
            // A directory cannot be replaced by the temporary regular file.
            fs::create_dir(&target).unwrap();
        }
        let samples = sample_entries();
        let first = format!("{:064x}", 0);
        let second = format!("{:064x}", 1);
        // Use the ordinary state mutation without scheduling unrelated delayed writers.
        let store = |key: &String| {
            ensure_bundle_loaded(&root);
            let mut slot = BUNDLE.write().unwrap();
            let state = slot.as_mut().unwrap();
            assert_eq!(state.dir, root);
            state.entries.insert(key.clone(), samples[key].clone());
            state.validated.insert(key.clone());
            state.dirty = true;
            if key == &first {
                state.legacy_to_prune.push(legacy.clone());
            }
        };
        store(&first);
        let (ready, paused) = mpsc::sync_channel(0);
        let (resume, next) = mpsc::sync_channel(0);
        let released = std::thread::scope(|scope| {
            let signal = resume;
            let writer = scope.spawn(move || {
                AFTER_SNAPSHOT.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        ready.send(()).unwrap();
                        next.recv().unwrap();
                    }));
                });
                if trim_initiated {
                    release_memory()
                } else {
                    flush_bundle();
                    0
                }
            });
            paused.recv().unwrap();
            let released = if trim_initiated { 0 } else { release_memory() };
            store(&second);
            if !trim_initiated {
                assert_eq!(release_memory(), 0, "a second trim must not wait on the writer");
            }
            signal.send(()).unwrap();
            released + writer.join().unwrap()
        });
        let first_publish = if fail_rename {
            let slot = BUNDLE.read().unwrap();
            let s = slot.as_ref().unwrap();
            assert!(s.dirty && s.legacy_to_prune.contains(&legacy) && legacy.is_file());
            assert!(target.is_dir());
            fs::remove_dir(&target).unwrap();
            false
        } else {
            let read = decode_plain(decompress_bundle(&fs::read(&target).unwrap()).unwrap()).unwrap();
            assert_eq!(read.validated, HashSet::from([first.clone()]));
            assert_eq!(read.entries.len(), 1);
            assert!(!legacy.exists());
            true
        };
        flush_bundle();
        assert!(!legacy.exists());
        assert!(BUNDLE.read().unwrap().is_none(), "writer must honor the deferred release");
        ensure_bundle_loaded(&root);
        let archive = read_bundle(&target).lazy.unwrap();
        let decoded = archive.materialize(&HashMap::new(), true, true).unwrap();
        let keys = [first.clone(), second.clone()];
        let marked = keys.each_ref().map(|k| archive.validated.contains(k));
        let payload = |raw: &[u8]| serde_json::from_slice::<serde_json::Value>(&raw[64..]).unwrap();
        let retained = keys.each_ref().map(|k| {
            decoded.get(k).is_some_and(|raw| payload(raw) == payload(&samples[k]))
        });
        let loaded = {
            let slot = BUNDLE.read().unwrap();
            let state = slot.as_ref().unwrap();
            keys.each_ref().map(|k| state.lazy.as_ref().is_some_and(|l| l.validated.contains(k)))
        };
        assert!(release_memory() > 0);
        fs::remove_file(&target).unwrap();
        fs::remove_dir(&root).unwrap();
        eprintln!(
            "pair publication first_publish={first_publish} released={released} retained={retained:?} marked={marked:?} loaded={loaded:?}"
        );
        assert_eq!(retained, [true; 2], "a concurrent store replaced an unpublished entry");
        assert_eq!(marked, [true; 2]);
        assert_eq!(loaded, [true; 2]);
        assert_eq!(released, 0, "an unpublished snapshot is still live");
    }

    #[cfg(feature = "map-display")]
    #[test]
    #[ignore = "owns the process-wide pair cache, run in a fresh test process"]
    fn recovering_a_trimmed_hit_ages_other_entries_only_once() {
        use std::fs;
        assert!(bundle_on() && lazy_on() && prune_on() && dedup_on());
        assert!(BUNDLE.read().unwrap().is_none() && dir().is_none());
        let current = ident().unwrap();
        let root = std::env::temp_dir().join(format!(
            "pair-recovery-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let target = root.join(BUNDLE_FILE);
        let hit = format!("{:064x}", 0);
        let other = format!("{:064x}", 1);
        let pair = PairEntry { path: root.join(format!("{hit}.json")), key: hit.clone() };
        let mut entries = sample_entries();
        entries.retain(|k, _| k == &hit || k == &other);
        let frame = encode_bundle_v2(&entries, &entries.keys().cloned().collect()).unwrap();

        for fail_rename in [false, true] {
            // The reader has the marked bytes before trim, but promotes the hit only afterwards.
            let mut lazy = LazyBundle::parse(decompress_bundle(&frame).unwrap()).unwrap();
            lazy.meta.insert(hit.clone(), (UNKNOWN_IDENT, LEGACY_RUNS));
            lazy.meta.insert(other.clone(), (UNKNOWN_IDENT, LEGACY_RUNS - 1));
            let (raw, at) = lazy.entry_with_prefix(&hit, false, true).unwrap();
            assert!(lazy.validated.contains(&hit));
            assert_eq!(&raw[at..], &entries[&hit][64..]);
            let state = BundleState::with(root.clone(), HashMap::new(), Some(lazy.into()), HashSet::new());
            *BUNDLE.write().unwrap() = Some(state);
            assert!(release_memory() > 0 && BUNDLE.read().unwrap().is_none());
            let trimmed = read_bundle(&target).lazy.unwrap();
            assert!(!trimmed.index.contains_key(&hit));
            assert_eq!(trimmed.meta(&other), (None, LEGACY_RUNS));

            if fail_rename {
                let path = target.clone();
                AFTER_SNAPSHOT.with(|hook| {
                    *hook.borrow_mut() = Some(Box::new(move || {
                        fs::remove_file(&path).unwrap();
                        fs::create_dir(&path).unwrap();
                    }));
                });
            }
            pair.touch(current, raw);
            if fail_rename {
                let slot = BUNDLE.read().unwrap();
                let state = slot.as_ref().unwrap();
                assert!(state.dirty && state.release_requested && !state.publishing);
                drop(slot);
                fs::remove_dir(&target).unwrap();
                flush_bundle();
            }
            assert!(BUNDLE.read().unwrap().is_none());
            let recovered = read_bundle(&target).lazy.unwrap();
            assert_eq!(recovered.meta(&hit), (Some(current), 0));
            assert_eq!(recovered.meta(&other), (None, LEGACY_RUNS));
            for key in [&hit, &other] {
                assert!(recovered.validated.contains(key));
                assert_eq!(recovered.get(key).unwrap(), entries[key]);
            }

            // A normal reload must age the unrelated record again.
            ensure_bundle_loaded(&root);
            assert!(release_memory() > 0 && BUNDLE.read().unwrap().is_none());
            let next = read_bundle(&target).lazy.unwrap();
            assert!(next.is_current(&hit, current) && !next.index.contains_key(&other));
            fs::remove_file(&target).unwrap();
        }
        fs::remove_dir(&root).unwrap();
    }

    #[test]
    #[ignore = "owns the process-wide pair cache, run in a fresh test process"]
    fn eviction_during_publication_retains_both_entries() {
        publication_order(false, false);
    }

    #[test]
    #[ignore = "owns the process-wide pair cache, run in a fresh test process"]
    fn eviction_during_failed_publication_retains_both_entries() {
        publication_order(true, false);
    }

    #[test]
    #[ignore = "owns the process-wide pair cache, run in a fresh test process"]
    fn trim_initiated_flush_keeps_release_pending_across_a_second_store() {
        publication_order(false, true);
        publication_order(true, true);
    }

    #[test]
    fn a_wrong_digest_or_checksum_still_loads() {
        let raw = entry_bytes(&br#"{"vertex":"v","fragment":"f"}"#.repeat(50));
        let z = zstd_checked_frame(&raw, ZSTD_LEVEL).expect("encode");
        assert_eq!(z[4] & 0x04, 0x04, "the writer still emits the content checksum");
        let plain = zstd_decode_all(&z).expect("decode");
        assert_eq!(plain, raw);
        assert!(zstd_content_checked(&z, plain.len()), "content size and checksum in the frame");
        // The checksum (last four bytes) is neither computed nor compared on load.
        let mut bad_sum = z.clone();
        let n = bad_sum.len();
        bad_sum[n - 2] ^= 0x10;
        assert_eq!(zstd_decode_all(&bad_sum).as_deref(), Some(raw.as_slice()), "checksum consulted on load");
        // The digest field is never compared to the body.
        let mut wrong_digest = raw.clone();
        wrong_digest[0] = if wrong_digest[0] == b'0' { b'1' } else { b'0' };
        assert_eq!(entry_body(&wrong_digest, 64), Some((&raw[64..], false)));
        assert_eq!(entry_body(&raw, 64), Some((&raw[64..], false)), "a digest is not a store mark");
        assert_eq!(entry_body(&raw[..10], 64), None, "shorter than the field");
        assert_eq!(entry_body(&raw, 0), Some((&raw[..], false)), "rebuilt lazy entry without the field");
        // The per-file store mark.
        let mut marked = STORE_MARK.to_vec();
        marked.extend_from_slice(&raw[64..]);
        assert_eq!(entry_body(&marked, 64), Some((&raw[64..], true)));
        assert!(STORE_MARK.iter().any(|b| !b.is_ascii_hexdigit()), "never a hex digest");
        // Frames written before 1209 (no checksum, no content size) decode unchanged.
        let legacy = structured_zstd::encoding::compress_slice_to_vec(&raw, CompressionLevel::from_level(ZSTD_LEVEL));
        assert_eq!(legacy[4] & 0x04, 0, "the writer before 1209 has no checksum");
        assert_eq!(zstd_decode_all(&legacy).as_deref(), Some(raw.as_slice()));
        // Damaged structure is still a miss, never a panic.
        assert!(zstd_decode_all(&z[..z.len() / 2]).is_none(), "truncated frame decoded");
        for i in 18.min(z.len())..z.len() {
            let mut bad = z.clone();
            bad[i] ^= 0x80;
            let _ = zstd_decode_all(&bad);
        }
    }

    #[test]
    fn archive_marks_are_trusted_by_structure() {
        let entries = sample_entries();
        let validated: HashSet<String> = [format!("{:064x}", 1), format!("{:064x}", 4)].into_iter().collect();
        let z = encode_bundle_v2(&entries, &validated).expect("v2");
        assert_eq!(z[4] & 0x04, 0x04, "the v2 writer still emits the content checksum");
        let plain = decompress_bundle(&z).expect("decompress v2");
        let lz = LazyBundle::parse(plain.clone()).expect("index v2");
        assert_eq!(lz.validated, validated, "marks read back");
        // A changed trailer digest is not noticed on load (no hash).
        let mut t = plain.clone();
        let n = t.len();
        t[n - 1] ^= 1;
        assert_eq!(LazyBundle::parse(t).expect("changed trailer").validated, validated);
        // Entries rebuilt for a load (no digest computed) carry the same body as the stored form.
        for (k, raw) in &entries {
            let (b, at) = lz.entry(k, false).expect("entry");
            let full = lz.get(k).expect("entry with digest");
            assert_eq!(&full[64..], &b[at..], "same body {k}");
            let a: serde_json::Value = serde_json::from_slice(&raw[64..]).unwrap_or(serde_json::Value::Null);
            let c: serde_json::Value = serde_json::from_slice(&b[at..]).unwrap_or(serde_json::Value::Null);
            assert_eq!(a, c, "semantically equal body {k}");
        }
        // Eager v2 read and v1 (any frame form): marks kept.
        let r = decode_plain(plain).expect("eager v2");
        assert_eq!((r.entries.len(), &r.validated), (entries.len(), &validated));
        let z1 = encode_bundle_v1(&entries, &validated).expect("v1");
        let r1 = decode_plain(decompress_bundle(&z1).expect("decompress v1")).expect("v1");
        assert_eq!((&r1.entries, &r1.validated), (&entries, &validated));
        // A v1 archive written before 1209 (libzstd streaming form, no marks section): no entry marked,
        // so every load of it is a miss and the caller stores again (validation at store time).
        let mut old = BUNDLE_MAGIC.to_vec();
        old.extend_from_slice(&BUNDLE_VERSION.to_le_bytes());
        old.extend_from_slice(&1u32.to_le_bytes());
        let (k, v) = entries.iter().next().unwrap();
        old.extend_from_slice(&(k.len() as u16).to_le_bytes());
        old.extend_from_slice(k.as_bytes());
        old.extend_from_slice(&(v.len() as u32).to_le_bytes());
        old.extend_from_slice(v);
        let old_z = structured_zstd::encoding::compress_slice_to_vec(&old, CompressionLevel::from_level(ZSTD_LEVEL));
        let r0 = decode_plain(decompress_bundle(&old_z).expect("old v1")).expect("old v1");
        assert_eq!(r0.entries.len(), 1);
        assert!(r0.validated.is_empty(), "an archive without marks marks nothing");
        // Readers before 1209 stop after the records: the marks section changes no entry.
        assert_eq!(decode_bundle(&z).expect("v2 decode").len(), entries.len());
        assert_eq!(decode_bundle(&z1).expect("v1 decode"), entries);
    }

    #[test]
    fn marks_section_must_match_the_records() {
        let order: Vec<String> = vec!["a".into(), "b".into(), "c".into()];
        let mut b = vec![0u8; 5];
        push_marks(&mut b, &[true, false, true]);
        let want: HashSet<String> = ["a".to_string(), "c".to_string()].into_iter().collect();
        assert_eq!(read_marks(&b, 5, &order), want);
        assert!(read_marks(&b, 5, &order[..2]).is_empty(), "count differs");
        assert!(read_marks(&b, 4, &order).is_empty(), "misaligned");
        assert!(read_marks(&b, b.len(), &order).is_empty(), "absent");
        let mut extra = b.clone();
        extra.push(0);
        assert!(read_marks(&extra, 5, &order).is_empty(), "trailing bytes");
    }

    #[test]
    fn flush_checks_no_digest_and_keeps_marks_of_written_keys() {
        let good = entry_bytes(b"good body");
        let mut odd = entry_bytes(b"odd body");
        let last = odd.len() - 1;
        odd[last] ^= 1;
        let mut entries = HashMap::new();
        entries.insert("good".to_string(), good.clone());
        entries.insert("odd".to_string(), odd.clone());
        entries.insert("fresh".to_string(), b"stored this run".to_vec());
        // Entries that reached memory without a digest get it at flush (cache build time).
        for (k, field) in [("migrated", STORE_MARK), ("rebuilt", REBUILT_FIELD)] {
            let mut raw = field.to_vec();
            raw.extend_from_slice(k.as_bytes());
            entries.insert(k.to_string(), raw);
        }
        let validated: HashSet<String> = ["good".to_string(), "odd".to_string(), "migrated".to_string(), "gone".to_string()].into_iter().collect();
        let (out, marks) = flush_set(entries, None, validated).expect("flush set");
        assert_eq!(out.len(), 5, "a flush re-checks no digest");
        assert_eq!((out.get("good"), out.get("odd")), (Some(&good), Some(&odd)));
        assert_eq!(out.get("migrated"), Some(&entry_bytes(b"migrated")), "store mark replaced by the digest");
        assert_eq!(out.get("rebuilt"), Some(&entry_bytes(b"rebuilt")), "placeholder replaced by the digest");
        let want: HashSet<String> = ["good", "odd", "migrated"].into_iter().map(String::from).collect();
        assert_eq!(marks, want, "marks of written keys only");
        // With a lazy archive: its unreplaced entries come along with their marks.
        let arch = sample_entries();
        let arch_marks: HashSet<String> = [format!("{:064x}", 2)].into_iter().collect();
        let z = encode_bundle_v2(&arch, &arch_marks).expect("v2");
        let lz = LazyBundle::parse(decompress_bundle(&z).unwrap()).expect("index");
        let mut mine = HashMap::new();
        mine.insert(format!("{:064x}", 2), entry_bytes(b"replaced"));
        let (out, marks) = flush_set(mine, Some(&lz), HashSet::new()).expect("flush set");
        assert_eq!(out.len(), arch.len());
        assert!(marks.is_empty(), "a replaced entry does not inherit the archive's mark");
        let (_, marks) = flush_set(HashMap::new(), Some(&lz), HashSet::new()).expect("flush set");
        assert_eq!(marks, arch_marks);
    }
}

/// The v3 archive, record aging and dropping.
#[cfg(test)]
mod prune_tests {
    use super::*;

    /// `n` pooled entries (64-byte digest + PreparedGraphics-shaped JSON) sharing 3 vertex and 4
    /// fragment shaders, keyed `{i:064x}`.
    fn pooled_entries(n: u32) -> HashMap<String, Vec<u8>> {
        let shader = |tag: u32| {
            let words: Vec<u32> = (0..512u32).map(|i| 119734787u32.wrapping_add(tag * 997 + i * 13)).collect();
            serde_json::json!({"identity": {"tag": tag}, "payload": {"kind": "ControlledSpirv", "words": words}})
        };
        (0..n)
            .map(|i| {
                let body = serde_json::to_vec(&serde_json::json!({
                    "schema": "test-v1", "profile": "p1",
                    "vertex": shader(i % 3), "fragment": shader(10 + i % 4), "linkage": {"id": i},
                }))
                .unwrap();
                let mut raw = d2r_shader_iridia::sha256(&body).into_bytes();
                raw.extend_from_slice(&body);
                (format!("{i:064x}"), raw)
            })
            .collect()
    }

    fn index(z: &[u8]) -> LazyBundle {
        LazyBundle::parse(decompress_bundle(z).expect("frame")).expect("index")
    }

    fn json(raw: &[u8]) -> serde_json::Value {
        serde_json::from_slice(&raw[64..]).unwrap()
    }

    #[cfg(feature = "map-display")]
    #[test]
    fn recovery_preserves_ages_only_for_untouched_marked_records() {
        let current = ident().unwrap();
        let entries = pooled_entries(3);
        let [untouched, hit, unmarked] = [0, 1, 2].map(|i| format!("{i:064x}"));
        let marks = HashSet::from([untouched.clone(), hit.clone()]);
        let mut lazy = index(&encode_bundle_v2(&entries, &marks).unwrap());
        for key in entries.keys() {
            lazy.meta.insert(key.clone(), (UNKNOWN_IDENT, LEGACY_RUNS));
        }
        let touched = HashSet::from([hit.clone()]);
        let encoded = encode_bundle_v3_with_aging(Some(&lazy), &HashMap::new(), &HashSet::new(), &touched, current, true);
        let result = index(&encoded.unwrap());
        assert_eq!(result.meta(&untouched), (None, LEGACY_RUNS));
        assert_eq!(result.meta(&hit), (Some(current), 0));
        assert_eq!(result.validated, marks);
        assert!(!result.index.contains_key(&unmarked));
    }

    #[test]
    fn next_meta_keeps_current_ages_others_drops_unmarked_and_expired() {
        let (a, b) = ("ident-a", "ident-b");
        assert_eq!(next_meta(Some(a), 0, true, false, a), Some((Some(a), 0)), "running identity: kept, age 0");
        assert_eq!(next_meta(Some(a), 2, true, false, a), Some((Some(a), 0)), "running identity again: age reset");
        assert_eq!(next_meta(Some(b), 0, true, false, a), Some((Some(b), 1)), "another identity ages");
        assert_eq!(next_meta(None, 0, true, false, a), Some((None, 1)), "unknown identity (v2) ages");
        assert_eq!(next_meta(None, 2, true, true, a), Some((Some(a), 0)), "a loaded record is the running identity's");
        assert_eq!(next_meta(Some(b), LEGACY_RUNS - 1, true, false, a), Some((Some(b), LEGACY_RUNS)));
        assert_eq!(next_meta(Some(b), LEGACY_RUNS, true, false, a), None, "dropped after LEGACY_RUNS runs");
        assert_eq!(next_meta(Some(a), 0, false, true, a), None, "no validation mark: never loads, dropped");
    }

    #[test]
    fn v3_write_copies_kept_records_ages_unknown_and_drops_unmarked() {
        let entries = pooled_entries(40);
        let validated: HashSet<String> = (0..40u32).filter(|i| i % 5 != 0).map(|i| format!("{i:064x}")).collect();
        assert_eq!(validated.len(), 32, "8 of 40 unmarked (0, 5, .., 35)");
        let v2 = encode_bundle_v2(&entries, &validated).expect("v2");
        let lz = index(&v2);
        assert!(lz.idents.is_empty() && lz.meta.is_empty(), "v2: no identity table");
        assert!(lz.has_stale("ident-a"), "v2 records are of unknown identity");

        // Run 1 under ident-a: two loaded records, one new store.
        let touched: HashSet<String> = [format!("{:064x}", 1), format!("{:064x}", 2)].into_iter().collect();
        let mut new = HashMap::new();
        new.insert("b".repeat(64), entries[&format!("{:064x}", 5)].clone());
        let new_marks: HashSet<String> = new.keys().cloned().collect();
        let v3 = encode_bundle_v3(Some(&lz), &new, &new_marks, &touched, "ident-a").expect("v3");
        let lz3 = index(&v3);
        assert_eq!(lz3.idents, vec!["ident-a".to_string()]);
        assert_eq!(lz3.index.len(), 33, "32 marked + 1 new; the 8 unmarked dropped");
        assert_eq!(lz3.validated.len(), 33, "every written record keeps its mark");
        for k in &touched {
            assert_eq!(lz3.meta(k), (Some("ident-a"), 0), "loaded record {k} is current");
        }
        assert_eq!(lz3.meta(&"b".repeat(64)), (Some("ident-a"), 0), "new record is current");
        let aging = lz3.index.keys().filter(|k| lz3.meta(k) == (None, 1)).count();
        assert_eq!(aging, 30, "the other marked v2 records age once");
        for k in lz3.index.keys().filter(|k| *k != &"b".repeat(64)) {
            assert_eq!(lz3.get(k), lz.get(k), "kept record {k} copied unchanged");
        }
        assert_eq!(json(&lz3.get(&"b".repeat(64)).unwrap()), json(&new[&"b".repeat(64)]), "new record round-trips");
        assert!(lz3.pool.len() <= lz.pool.len(), "pool shaders shared, not duplicated");
        assert_eq!(decode_bundle(&v3).expect("eager v3").len(), 33, "v3 decodes eagerly too");
        let path = std::env::temp_dir().join(format!("pairs1130-v3-test-{}.zstb", std::process::id()));
        std::fs::write(&path, &v3).unwrap();
        assert_eq!(bundle_header_count(&path), Some(33));
        let _ = std::fs::remove_file(&path);

        // Runs 2..: nothing loads; the unknown records age and go after LEGACY_RUNS runs.
        let none = HashSet::new();
        let mut cur = lz3;
        for run in 2..=LEGACY_RUNS + 1 {
            assert!(cur.has_stale("ident-a"), "run {run}: a rewrite is due");
            cur = index(&encode_bundle_v3(Some(&cur), &HashMap::new(), &none, &none, "ident-a").expect("v3"));
        }
        assert_eq!(cur.index.len(), 3, "only the two loaded and the one stored record remain");
        assert!(!cur.has_stale("ident-a"), "nothing left to age: no rewrite due");
        assert!(cur.has_stale("ident-b"), "another identity would age them");
    }

    #[test]
    fn two_identities_sharing_a_cache_keep_each_others_records() {
        let all = pooled_entries(6);
        let pick = |r: std::ops::Range<u32>| -> HashMap<String, Vec<u8>> {
            r.map(|i| format!("{i:064x}")).map(|k| (k.clone(), all[&k].clone())).collect()
        };
        let (a_new, b_new) = (pick(0..3), pick(3..6));
        let marks = |m: &HashMap<String, Vec<u8>>| -> HashSet<String> { m.keys().cloned().collect() };
        let none = HashSet::new();
        let a1 = index(&encode_bundle_v3(None, &a_new, &marks(&a_new), &none, "ident-a").expect("a1"));
        assert_eq!(a1.index.len(), 3);
        assert!(!a1.has_stale("ident-a"));
        // Alternate builds A and B for many runs: nobody's records expire.
        let mut cur = index(&encode_bundle_v3(Some(&a1), &b_new, &marks(&b_new), &none, "ident-b").expect("b1"));
        for run in 0..(2 * LEGACY_RUNS as usize + 2) {
            let ident = if run % 2 == 0 { "ident-a" } else { "ident-b" };
            cur = index(&encode_bundle_v3(Some(&cur), &HashMap::new(), &none, &none, ident).expect("alternate"));
            assert_eq!(cur.index.len(), 6, "run {run} ({ident}): both builds' records kept");
            for k in cur.index.keys() {
                let (i, age) = cur.meta(k);
                assert!(age <= 1, "{k}: age {age} under {ident} (identity {i:?})");
            }
        }
        let mut idents = cur.idents.clone();
        idents.sort();
        assert_eq!(idents, vec!["ident-a".to_string(), "ident-b".to_string()]);
        // Build A retired: B alone ages A's records out.
        for _ in 0..=LEGACY_RUNS {
            cur = index(&encode_bundle_v3(Some(&cur), &HashMap::new(), &none, &none, "ident-b").expect("b only"));
        }
        assert_eq!(cur.index.len(), 3, "only B's records remain");
        assert!(cur.index.keys().all(|k| cur.meta(k) == (Some("ident-b"), 0)));
        assert_eq!(cur.idents, vec!["ident-b".to_string()], "the retired identity leaves the table");
    }

    #[test]
    fn v3_structure_errors_are_not_indexed() {
        let entries = pooled_entries(4);
        let marks: HashSet<String> = entries.keys().cloned().collect();
        let v3 = encode_bundle_v3(None, &entries, &marks, &HashSet::new(), "ident-a").expect("v3");
        let plain = decompress_bundle_plain(&v3);
        assert!(LazyBundle::parse(plain.clone()).is_some());
        let mut t = plain.clone();
        t.truncate(t.len() / 2);
        assert!(LazyBundle::parse(t).is_none(), "truncated v3");
        // The first record's identity index points past the table: refused.
        let mut bad = plain.clone();
        let rec0 = 20 + 2 + 2 + "ident-a".len() + pool_bytes(&plain);
        let klen = u16::from_le_bytes([bad[rec0], bad[rec0 + 1]]) as usize;
        let ident_at = rec0 + 2 + klen;
        assert_eq!(&bad[ident_at..ident_at + 3], &[0, 0, 0], "identity 0, age 0");
        bad[ident_at] = 5;
        assert!(LazyBundle::parse(bad).is_none(), "identity index outside the table");
    }

    fn decompress_bundle_plain(z: &[u8]) -> Vec<u8> {
        decompress_bundle(z).expect("frame")
    }

    /// Bytes of the shader pool of a v3 archive with a one-identity table.
    fn pool_bytes(plain: &[u8]) -> usize {
        let pool_len = rd_u32(plain, 16).unwrap();
        let mut at = 20 + 2 + 2 + u16::from_le_bytes([plain[22], plain[23]]) as usize;
        let start = at;
        for _ in 0..pool_len {
            at += 4 + rd_u32(plain, at).unwrap();
            at += 4 + rd_u32(plain, at).unwrap() * 4;
        }
        at - start
    }
}
