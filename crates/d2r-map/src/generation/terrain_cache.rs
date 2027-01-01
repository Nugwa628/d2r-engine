//! Step C: original terrain compute inputs per ring window (908).
//!
//! Port of the from_window_sources region-5 ring-packet builder: `prepare_cache_packets.py`
//! (which rewrites `blood-moor-map-worker/render_cache27.py` into
//! `terrain/render_cache.py --ring`) and its native C++ twin
//! `service52/native-source20/compute20.cpp` (`Producer::Prepare`). The output is the
//! BMTC1101 packet consumed by the original terrain compute shader
//! (`synchronous-water/native07/original.dxbc`, 324 x `Dispatch(16,16,1)` over a
//! 2304x2304 ring): a 1088-byte header (magic, 2304x2304, 672-byte CB4, 400-byte CB7
//! template), the texture arrays `t10..t13, t34` of the base packet, the per-window
//! stamp mask array `t32`, and 324 400-byte per-tile CB7 records.
//!
//! Per tile `k` (`tx = k % 18`, `tz = k / 18`) of window offset `(x, z)` the record is:
//! * `[0..16)` i32: absolute tile `origin + offset + (tx, tz)`, physical ring tile
//!   `((x + tx) mod 18, (z + tz) mod 18)` (original CS: cb7[0].xy world tile, .zw output tile);
//! * `[16..32)` the four step-F floor mask words of region tile `offset + (tx, tz)`, or zeros;
//! * `[144..384)` the 240-byte stamp record of that tile with mask layer ids remapped
//!   to the window's mask array;
//! * `[388..392)` u32 `128` (tile resolution); every other byte zero.
//!
//! The mask array holds, in first-use order over the window's used stamps, the
//! `$r/$g/$b` channel textures of each stamp's original mask, decoded by
//! [`mips::decode_texture`] (equivalent of `Importer source-mips`), trimmed to the
//! largest common level size and the common mip depth.
//!
//! Retained inputs (from_window_sources adapter, not original-data rebuilds):
//! * the base packet `blood-moor-map-worker/region24/cache-packet.bin`: header = CB4 of the
//!   captured `synchronous-water/native07/riverbank.d12` plus a zero CB7 template; arrays
//!   10..13 equal that capture; array 34 (32x32x200, 6 mips) was added by a later
//!   step whose producer is UNRESOLVED. Array 32 of the base is replaced.
//! * stamps: until the Rust stamps stage lands, `terrain/stamps-X-Z.bin` and
//!   `terrain/stamp-windows.json` from region-5 ([`StampIndex`], [`WindowStamps`]).
//!
//! AUTHORED (from_window_sources adapter rules, retained unchanged):
//! * highest common existing source mask level selected; full original resource
//!   allocator behaviour unresolved;
//! * a tile without a floor record gets four zero floor words;
//! * ties between equal-area common level sizes take the lexicographically smallest
//!   `(width, height)` (C++ `std::set` + `max_element`; the Python `max` over a set is
//!   order-dependent). UNRESOLVED for the original; never observed (square masks).
//!
//! Functions are deterministic and thread-safe; the base packet and decoded mask
//! chains are shared immutable `Arc`s between windows.
pub mod mips;

use super::floors::FloorRecord;
use d2r_assets::source::AssetSource;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::io::{self, Write};
use std::ops::Range;
use std::sync::{Arc, Mutex, OnceLock, atomic::{AtomicU64, Ordering}};

/// loadperf Report 88: reuse the shared biome `BasePacket` and its GPU texture arrays
/// (`t10..t13, t34`) across windows of the same biome instead of allocating, copying and re-uploading
/// them per window: 43.8 MB per window for the stored (BC) form, 182.9 MB for the RGBA8 form
/// (`D2R_TERRAIN_FORM=rgba8`). deps 1209 lh-grass: the window packet is named by
/// [`RingPacket::identity_name`], so the base is not hashed either. Off: `D2R_TC_BASE_CACHE=0`.
pub const TC_BASE_CACHE_ENV: &str = "D2R_TC_BASE_CACHE";
pub fn tc_base_cache_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var(TC_BASE_CACHE_ENV).map_or(true, |v| v.trim() != "0"))
}

/// Revision of the terrain ring generation on the map side, covering:
/// - `build_ring_packet` and the BMTC1101 writer in this module and `terrain_cache/`;
/// - the ring anchor and phase rule of `game_ring`;
/// - how the window code reads the compute's ring outputs (u4..u7, `window_producer/compute.rs`).
///
/// The Bestiary stage cache keys on it, together with `crate::terrain_packet::TERRAIN_BASE_REVISION`
/// and the compute side's `TERRAIN_COMPUTE_REVISION` (d2r-render `terrain_cache_compute`). It
/// replaces hashing the compute input bytes on every load (user decision 2026-12-09) and the client
/// version. **Bump it in the same commit as any change to the ring packet or the ring outputs.**
/// `scripts/merge_guard.py hunks` warns when a pick edits these files without touching this line.
pub const TERRAIN_RING_REVISION: &str = "terrain-ring-v1";

static NEXT_BASE_ID: AtomicU64 = AtomicU64::new(1);

/// deps 1209 lh-grass: prefix of a base identity that names no stable source
/// ([`BasePacket::parse`]): unique within this process (the base id), never equal to another.
pub const UNIQUE_BASE: &str = "unique-base:";

/// deps 1209 lh-grass: prefix of [`RingPacket::identity_name`]. A SHA-256 name is 64 hex
/// digits, so no identity name equals one.
pub const PACKET_NAME_PREFIX: &str = "tcpk-";
/// deps 1209 lh-grass: prefix of [`mixed_name`].
pub const MIXED_NAME_PREFIX: &str = "tcmx-";

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// Domain-separated SHA-256 over length-prefixed small fields (names, never content).
fn name_digest(domain: &[u8], fields: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(domain);
    for f in fields {
        h.update((f.len() as u64).to_le_bytes());
        h.update(f);
    }
    h.finalize().into()
}

#[derive(Debug)]
pub struct TerrainCacheError(pub String);
impl std::fmt::Display for TerrainCacheError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for TerrainCacheError {}
pub type Result<T> = std::result::Result<T, TerrainCacheError>;
pub(crate) fn tcerr(m: impl Into<String>) -> TerrainCacheError {
    TerrainCacheError(m.into())
}

pub const MAGIC: &[u8; 8] = b"BMTC1101";
pub const HEADER_BYTES: usize = 1088;
pub const CB4_RANGE: Range<usize> = 16..688;
pub const CB7_TEMPLATE_RANGE: Range<usize> = 688..1088;
pub const RING_DIMENSION: u32 = 2304;
pub const RING_TILES: i64 = 18;
pub const TILE_COUNT: usize = 324;
pub const STAMP_RECORD_BYTES: usize = 240;
pub const TILE_RECORD_BYTES: usize = 400;
pub const MASK_SLOT: u32 = 32;
pub const TILE_RESOLUTION: u32 = 128;
/// Original dispatch per tile record.
pub const DISPATCH_GROUPS: [u32; 3] = [16, 16, 1];

/// Terrain ring size switch. By default (or `formula`) the ring is sized as the game does from the registered
/// output size W x H and Resolution Scale s: roundup to 144 of (2 H s + W s) / sqrt 2 (3024 at 1080p, 3888 at
/// 1440p, 5904 at 4K); without a registered output (offline builders, tests) it stays [`RING_DIMENSION`].
/// `off` (or `0`) keeps [`RING_DIMENSION`]; a number N (a multiple of 144, at most 8064) forces N.
pub const RING_SIZE_ENV: &str = "D2R_TERRAIN_RING";
static OUTPUT_EXTENT: OnceLock<[u32; 2]> = OnceLock::new();

/// The game's ring size for an output of `w` x `h` at Resolution Scale `scale` (1.0 = 100 %).
pub fn game_ring_texels(w: u32, h: u32, scale: f64) -> u32 {
    let s = std::f64::consts::SQRT_2;
    let v = (2.0 * f64::from(h) * scale / s + f64::from(w) * scale / s) as i64;
    ((v + 0x8f) / 144 * 144).clamp(144, 8064) as u32
}

/// Registers the render output size the `formula` ring size uses; call before the first window is built.
pub fn set_output_extent(w: u32, h: u32) {
    let _ = OUTPUT_EXTENT.set([w, h]);
}

/// The ring size [`ring_texels`] picks for the trimmed [`RING_SIZE_ENV`] value `v` and the registered output
/// `output`, with the warning it prints (an invalid value, or `formula` without a registered output).
pub fn resolve_ring_texels(v: &str, output: Option<[u32; 2]>) -> (u32, Option<String>) {
    match v {
        "0" | "off" => (RING_DIMENSION, None),
        "" => (output.map_or(RING_DIMENSION, |[w, h]| game_ring_texels(w, h, 1.0)), None),
        "formula" | "1" | "game" => match output {
            Some([w, h]) => (game_ring_texels(w, h, 1.0), None),
            None => (game_ring_texels(1920, 1080, 1.0), Some("terrain ring: no output size registered, formula uses 1920x1080".to_owned())),
        },
        n => match n.parse::<u32>() {
            Ok(n) if n % 144 == 0 && (144..=8064).contains(&n) => (n, None),
            _ => (
                RING_DIMENSION,
                Some(format!("terrain ring: {RING_SIZE_ENV}={n} is not off, formula or a multiple of 144 up to 8064; using {RING_DIMENSION}")),
            ),
        },
    }
}

static RING_N: OnceLock<u32> = OnceLock::new();

/// The ring size without fixing it: [`ring_texels`] once fixed, else the size it would fix now (L11perf: the
/// VRAM guard sizes its window estimate before the first window is built and must not fix the ring early).
pub fn planned_ring_texels() -> u32 {
    RING_N.get().copied().unwrap_or_else(|| {
        resolve_ring_texels(std::env::var(RING_SIZE_ENV).unwrap_or_default().trim(), OUTPUT_EXTENT.get().copied()).0
    })
}

/// Ring size in texels per axis (18 tiles of [`tile_texels`]), fixed for the process.
pub fn ring_texels() -> u32 {
    *RING_N.get_or_init(|| {
        let v = std::env::var(RING_SIZE_ENV).unwrap_or_default();
        let v = v.trim();
        let (n, warning) = resolve_ring_texels(v, OUTPUT_EXTENT.get().copied());
        if let Some(w) = warning {
            eprintln!("{w}");
        }
        let from = match OUTPUT_EXTENT.get() {
            Some([w, h]) => format!("output {w}x{h}"),
            None => "no output registered".to_owned(),
        };
        println!("terrain ring: {n}x{n} texels ({} per tile; {from}; {RING_SIZE_ENV}={v:?})", n / 18);
        n
    })
}

/// Texels per ring tile (cb7 row 24 .y of every tile record).
pub fn tile_texels() -> u32 {
    ring_texels() / RING_TILES as u32
}

fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap())).ok_or_else(|| tcerr("truncated packet"))
}

/// One texture array descriptor of the base packet (bytes kept in place).
#[derive(Clone, Debug)]
pub struct BaseArray {
    pub slot: u32,
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub mips: u32,
    /// Format word: 0 RGBA8 UNORM, 1 RGBA8 sRGB, or the DXGI format of stored blocks
    /// (77 BC3_UNORM, 78 BC3_UNORM_SRGB, 80 BC4_UNORM; terrain_packet, the game's own form).
    pub srgb: u32,
    /// Descriptor + length-prefixed subresources inside [`BasePacket::bytes`].
    pub range: Range<usize>,
}

/// Retained BMTC1101 base packet: header and texture arrays.
#[derive(Debug)]
pub struct BasePacket {
    bytes: Arc<[u8]>,
    pub arrays: Vec<BaseArray>,
    /// loadperf Report 88: process-unique id and cached SHA-256 prefix state over
    /// `header || (retained_count + 1) || retained arrays` (`t10..t13, t34`).
    base_id: u64,
    prefix_sha: OnceLock<Sha256>,
    /// deps 1209 lh-grass: [`Self::identity`].
    identity: Arc<str>,
}
impl BasePacket {
    /// Byte length of the retained base packet payload.
    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }
    /// Parses `bytes` with a process-unique identity ([`UNIQUE_BASE`] and the base id): windows
    /// built on this instance share names, no other instance matches them. A caller that knows the
    /// source of the bytes names them with [`Self::parse_named`].
    pub fn parse(bytes: Arc<[u8]>) -> Result<Self> {
        let mut base = Self::parse_named(bytes, Arc::from(""))?;
        base.identity = Arc::from(format!("{UNIQUE_BASE}{}:{}", std::process::id(), base.base_id));
        Ok(base)
    }

    /// deps 1209 lh-grass (no large-data hashing on load): [`Self::parse`] with the
    /// source identity of `bytes` (the prepared entry's output list, the CASC content keys of the files
    /// a build read, or a file identity; see `window_producer::terrain_base_packet` and
    /// `terrain_packet::BiomeBases`). Two bases with equal identities must hold equal bytes: the identity
    /// replaces the SHA-256 of the 43.8 MB base in every window packet name
    /// ([`RingPacket::identity_name`]). An empty identity is replaced by a unique one.
    pub fn parse_named(bytes: Arc<[u8]>, identity: Arc<str>) -> Result<Self> {
        if bytes.len() < HEADER_BYTES + 4 || &bytes[..8] != MAGIC {
            return Err(tcerr("base packet: BMTC1101 header required"));
        }
        let dim = u32_at(&bytes, 8)?;
        if (dim != RING_DIMENSION && dim != ring_texels()) || u32_at(&bytes, 12)? != dim {
            return Err(tcerr("base packet: ring dimensions"));
        }
        let mut at = HEADER_BYTES;
        let count = u32_at(&bytes, at)?;
        at += 4;
        if count == 0 || count > 8 {
            return Err(tcerr("base packet: array count"));
        }
        let mut arrays: Vec<BaseArray> = vec![];
        for _ in 0..count {
            let start = at;
            let d: Vec<u32> = (0..6).map(|i| u32_at(&bytes, at + i * 4)).collect::<Result<_>>()?;
            at += 24;
            let (slot, width, height, layers, mips, srgb) = (d[0], d[1], d[2], d[3], d[4], d[5]);
            if slot >= 35
                || arrays.iter().any(|a| a.slot == slot)
                || width == 0
                || height == 0
                || width > 4096
                || height > 4096
                || layers == 0
                || layers > 256
                || mips == 0
                || mips > 13
                || crate::inputs::level_bytes(srgb, 1, 1).is_none()
            {
                return Err(tcerr("base packet: texture descriptor"));
            }
            for k in 0..layers * mips {
                let n = u32_at(&bytes, at)? as usize;
                let level = k % mips;
                let expect = crate::inputs::level_bytes(srgb, (width >> level).max(1), (height >> level).max(1)).unwrap_or(0) as usize;
                if n != expect || at + 4 + n > bytes.len() {
                    return Err(tcerr("base packet: subresource footprint"));
                }
                at += 4 + n;
            }
            arrays.push(BaseArray { slot, width, height, layers, mips, srgb, range: start..at });
        }
        let base_id = NEXT_BASE_ID.fetch_add(1, Ordering::Relaxed);
        let identity =
            if identity.is_empty() { Arc::from(format!("{UNIQUE_BASE}{}:{base_id}", std::process::id())) } else { identity };
        Ok(Self { bytes, arrays, base_id, prefix_sha: OnceLock::new(), identity })
    }
    pub fn base_id(&self) -> u64 {
        self.base_id
    }
    /// deps 1209 lh-grass: the source identity of this base ([`Self::parse_named`]).
    pub fn identity(&self) -> &str {
        &self.identity
    }
    /// The SHA-256 prefix state of [`RingPacket::sha256_hex_fast`]. deps 1209 lh-grass: hashes
    /// the whole base (43.8 MB stored form) once per instance; the window producer names packets by
    /// [`RingPacket::identity_name`] and reaches this only for a mask array without chain identities.
    pub fn prefix_sha(&self) -> &Sha256 {
        self.prefix_sha.get_or_init(|| {
            let mut h = Sha256::new();
            h.update(self.header());
            h.update((self.retained().count() as u32 + 1).to_le_bytes());
            for a in self.retained() {
                h.update(self.array_bytes(a));
            }
            h
        })
    }
    pub fn header(&self) -> &[u8] {
        &self.bytes[..HEADER_BYTES]
    }
    pub fn cb4(&self) -> &[u8] {
        &self.bytes[CB4_RANGE]
    }
    /// Arrays copied into every window packet (all but the mask slot), in base order.
    pub fn retained(&self) -> impl Iterator<Item = &BaseArray> {
        self.arrays.iter().filter(|a| a.slot != MASK_SLOT)
    }
    pub fn array_bytes(&self, a: &BaseArray) -> &[u8] {
        &self.bytes[a.range.clone()]
    }
}

/// Region stamp index (`terrain/stamp-windows.json`): mask source per stamp and the
/// per-window used stamps / stamp grid file.
#[derive(Clone, Debug)]
pub struct StampIndex {
    pub origin_tile: [i64; 2],
    /// `stamps[i].source.mask` (original path, original case).
    pub masks: Vec<String>,
    pub windows: Vec<StampWindow>,
}
#[derive(Clone, Debug)]
pub struct StampWindow {
    pub offset: [i64; 2],
    pub absolute_origin: [i64; 2],
    pub used_stamps: Vec<u32>,
    pub file: String,
    pub sha256: String,
}
fn pair(v: &Value) -> Result<[i64; 2]> {
    match v.as_array().map(|a| a.as_slice()) {
        Some([a, b]) => Ok([a.as_i64().ok_or_else(|| tcerr("pair"))?, b.as_i64().ok_or_else(|| tcerr("pair"))?]),
        _ => Err(tcerr("pair")),
    }
}
impl StampIndex {
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        let v: Value = serde_json::from_slice(bytes).map_err(|e| tcerr(format!("stamp index: {e}")))?;
        let masks = v["stamps"]
            .as_array()
            .ok_or_else(|| tcerr("stamp index: stamps"))?
            .iter()
            .map(|s| s["source"]["mask"].as_str().map(str::to_owned).ok_or_else(|| tcerr("stamp index: mask")))
            .collect::<Result<_>>()?;
        let windows = v["windows"]
            .as_array()
            .ok_or_else(|| tcerr("stamp index: windows"))?
            .iter()
            .map(|w| {
                Ok(StampWindow {
                    offset: pair(&w["offset"])?,
                    absolute_origin: pair(&w["absoluteOrigin"])?,
                    used_stamps: w["usedStamps"]
                        .as_array()
                        .ok_or_else(|| tcerr("usedStamps"))?
                        .iter()
                        .map(|i| i.as_u64().map(|i| i as u32).ok_or_else(|| tcerr("usedStamps")))
                        .collect::<Result<_>>()?,
                    file: w["file"].as_str().unwrap_or_default().to_owned(),
                    sha256: w["sha256"].as_str().unwrap_or_default().to_owned(),
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self { origin_tile: pair(&v["originTile"])?, masks, windows })
    }
    pub fn window(&self, offset: [i64; 2]) -> Option<&StampWindow> {
        self.windows.iter().find(|w| w.offset == offset)
    }
}

/// Stamp input of one window: the 324 x 240-byte stamp grid and the used stamps
/// (index into the region stamp list, original mask path) in usedStamps order.
#[derive(Clone, Debug)]
pub struct WindowStamps {
    pub offset: [i64; 2],
    pub grid: Arc<[u8]>,
    pub used: Vec<(u32, String)>,
}
impl WindowStamps {
    pub fn from_index(index: &StampIndex, offset: [i64; 2], grid: Arc<[u8]>) -> Result<Self> {
        let w = index.window(offset).ok_or_else(|| tcerr(format!("window {offset:?} absent from stamp index")))?;
        if w.absolute_origin != [index.origin_tile[0] + offset[0], index.origin_tile[1] + offset[1]] {
            return Err(tcerr("stamp index: absolute origin mismatch"));
        }
        let used = w
            .used_stamps
            .iter()
            .map(|&i| index.masks.get(i as usize).map(|m| (i, m.clone())).ok_or_else(|| tcerr("stamp index range")))
            .collect::<Result<_>>()?;
        Ok(Self { offset, grid, used })
    }
}

/// Decoded mask chain provider; implementations must be thread-safe.
pub trait MaskChains: Send + Sync {
    /// `path` is the lowercased original channel texture path.
    fn chain(&self, path: &str) -> Result<Arc<mips::Chain>>;
    /// deps 1209 lh-grass: an identity of the chain [`Self::chain`] returned for `path`, after that
    /// call: two equal identities from one provider name equal chains for as long as the provider lives.
    /// `None` (the default): the provider cannot name its chains, and window packets built from them are
    /// named by their SHA-256 ([`RingPacket::identity_name`] falls back to hashing).
    fn chain_identity(&self, path: &str) -> Option<Arc<str>> {
        let _ = path;
        None
    }
    /// Release cached decoded mask mip chains when window production is idle.
    /// Identities stay intact so subsequent decodes keep identical content names.
    fn release_idle(&self) -> usize {
        0
    }
}

static NEXT_MASKS: AtomicU64 = AtomicU64::new(1);

/// Decodes channel textures from an original asset source once and shares them.
pub struct SourceMasks<S: AssetSource + Send> {
    source: Mutex<S>,
    cache: Mutex<HashMap<String, Arc<mips::Chain>>>,
    /// Identity of each decoded chain ([`MaskChains::chain_identity`]),
    /// set on first decode and preserved across [`MaskChains::release_idle`].
    ids: Mutex<HashMap<String, Arc<str>>>,
    /// Process-unique number of this provider.
    instance: u64,
    /// Monotonic counter for fallback chain identities when no CASC content key is available.
    next_id: AtomicU64,
}
impl<S: AssetSource + Send> SourceMasks<S> {
    pub fn new(source: S) -> Self {
        Self {
            source: Mutex::new(source),
            cache: Mutex::new(HashMap::new()),
            ids: Mutex::new(HashMap::new()),
            instance: NEXT_MASKS.fetch_add(1, Ordering::Relaxed),
            next_id: AtomicU64::new(1),
        }
    }
    fn format_chain_id(&self, ckey: Option<[u8; 16]>) -> Arc<str> {
        let id = match ckey {
            Some(k) => format!("ckey:{}", hex(&k)),
            None => format!(
                "masks:{}:{}:{}",
                std::process::id(),
                self.instance,
                self.next_id.fetch_add(1, Ordering::Relaxed)
            ),
        };
        Arc::from(id)
    }
    /// Number of decoded chains held.
    pub fn len(&self) -> usize {
        self.cache.lock().unwrap().len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
impl<S: AssetSource + Send> MaskChains for SourceMasks<S> {
    fn chain(&self, path: &str) -> Result<Arc<mips::Chain>> {
        if let Some(c) = self.cache.lock().unwrap().get(path) {
            return Ok(c.clone());
        }
        let (bytes, ckey) = {
            let mut source = self.source.lock().unwrap();
            let bytes = source.read(path).map_err(|e| tcerr(format!("{path}: {e}")))?;
            // The CASC content key names the bytes only when the source states that
            // this game session served them (`AssetSource::game_files_session`).
            (bytes, source.game_files_session().and_then(|g| g.content_key_bytes(path)))
        };
        let chain = Arc::new(mips::decode_texture(bytes.bytes()).map_err(|e| tcerr(format!("{path}: {e}")))?);
        let mut cache = self.cache.lock().unwrap();
        let kept = cache.entry(path.to_owned()).or_insert_with(|| chain.clone()).clone();
        if Arc::ptr_eq(&kept, &chain) {
            // Preserve any existing identity across idle releases so re-decoded chains keep
            // identical packet names even when the cache was cleared.
            let mut ids = self.ids.lock().unwrap();
            ids.entry(path.to_owned()).or_insert_with(|| self.format_chain_id(ckey));
        }
        Ok(kept)
    }
    fn chain_identity(&self, path: &str) -> Option<Arc<str>> {
        self.ids.lock().unwrap().get(path).cloned()
    }
    fn release_idle(&self) -> usize {
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        let freed: usize = cache
            .values()
            .map(|chain| chain.iter().map(mips::Level::held_bytes).sum::<usize>())
            .sum();
        cache.clear();
        cache.shrink_to_fit();
        freed
    }
}

/// Region tile -> four floor mask words (later records replace earlier, as the
/// Python dict construction does; step F guarantees overlaps are identical).
pub type FloorLookup = HashMap<[i64; 2], [u32; 4]>;
pub fn floor_lookup<'a>(records: impl IntoIterator<Item = &'a FloorRecord>) -> FloorLookup {
    records.into_iter().map(|r| (r.tile, r.record)).collect()
}

/// The per-window `t32` mask array.
#[derive(Clone, Debug)]
pub struct MaskArray {
    pub width: u32,
    pub height: u32,
    pub mips: u32,
    pub paths: Vec<String>,
    chains: Vec<Arc<mips::Chain>>,
    first: Vec<usize>,
    /// deps 1209 lh-grass: the provider's identity of each chain ([`MaskChains::chain_identity`]),
    /// `None` when any chain has none.
    ids: Option<Vec<Arc<str>>>,
}
impl MaskArray {
    fn levels(&self) -> impl Iterator<Item = &mips::Level> {
        self.chains.iter().zip(&self.first).flat_map(|(c, &f)| c[f..f + self.mips as usize].iter())
    }
    pub fn mip_levels(&self) -> impl Iterator<Item = &mips::Level> {
        self.levels()
    }
    fn byte_len(&self) -> u64 {
        24 + self.levels().map(|l| 4 + l.rgba_len() as u64).sum::<u64>()
    }
    pub fn red_levels(&self) -> Option<Vec<std::borrow::Cow<'_, [u8]>>> {
        self.levels().map(mips::Level::red).collect()
    }
}

/// One window's BMTC1101 compute input packet.
pub struct RingPacket {
    base: Arc<BasePacket>,
    pub offset: [i64; 2],
    pub masks: MaskArray,
    tiles: Vec<[u8; TILE_RECORD_BYTES]>,
}
impl RingPacket {
    pub fn tile_record(&self, k: usize) -> &[u8; TILE_RECORD_BYTES] {
        &self.tiles[k]
    }
    pub fn byte_len(&self) -> u64 {
        HEADER_BYTES as u64
            + 4
            + self.base.retained().map(|a| a.range.len() as u64).sum::<u64>()
            + self.masks.byte_len()
            + 4
            + (self.tiles.len() * TILE_RECORD_BYTES) as u64
    }
    /// Serialize exactly as the Python/C++ producers write `packet.bin`.
    pub fn write_to<W: Write>(&self, w: &mut W) -> io::Result<()> {
        w.write_all(self.base.header())?;
        w.write_all(&(self.base.retained().count() as u32 + 1).to_le_bytes())?;
        for a in self.base.retained() {
            w.write_all(self.base.array_bytes(a))?;
        }
        let m = &self.masks;
        for v in [MASK_SLOT, m.width, m.height, m.paths.len() as u32, m.mips, 0] {
            w.write_all(&v.to_le_bytes())?;
        }
        for l in m.levels() {
            w.write_all(&(l.rgba_len() as u32).to_le_bytes())?;
            w.write_all(&l.rgba())?;
        }
        w.write_all(&(self.tiles.len() as u32).to_le_bytes())?;
        for t in &self.tiles {
            w.write_all(t)?;
        }
        Ok(())
    }
    pub fn base(&self) -> &Arc<BasePacket> {
        &self.base
    }
    pub fn tiles(&self) -> &[[u8; TILE_RECORD_BYTES]] {
        &self.tiles
    }
    /// deps 1209 lh-grass (no large-data hashing on load): the name the window
    /// producer gives this packet (the terrain compute names a GPU-resident ring by it, d2r-render
    /// `resident_ids`), formed from what decides every packet byte instead of hashing the packet:
    /// [`TERRAIN_RING_REVISION`] (the writer), the base identity ([`BasePacket::identity`]: header
    /// and arrays), the mask array (dimensions, mip count, and per layer its path, its provider's chain
    /// identity and its first level: the trim) and the offset, with the XXH3-64 digest of the 324 tile
    /// records (129,600 B: coordinates, ring slots, floor words, stamp records; the offset is a field of
    /// its own, so two packets share a digest only as two variants of one window). A domain-separated
    /// SHA-256 over these few hundred bytes, as [`PACKET_NAME_PREFIX`] and 64 hex digits.
    ///
    /// When the mask provider cannot name a chain this is [`Self::sha256_hex_fast`] (the SHA-256 of
    /// the packet bytes, as before).
    pub fn identity_name(&self) -> String {
        let Some(ids) = self.masks.ids.as_ref().filter(|ids| ids.len() == self.masks.paths.len()) else {
            return self.sha256_hex_fast();
        };
        let m = &self.masks;
        let mut masks = Vec::with_capacity(64 + 96 * ids.len());
        for v in [m.width, m.height, m.mips, m.paths.len() as u32] {
            masks.extend_from_slice(&v.to_le_bytes());
        }
        for ((path, id), first) in m.paths.iter().zip(ids).zip(&m.first) {
            for f in [path.as_bytes(), id.as_bytes()] {
                masks.extend_from_slice(&(f.len() as u64).to_le_bytes());
                masks.extend_from_slice(f);
            }
            masks.extend_from_slice(&(*first as u64).to_le_bytes());
        }
        let tiles = self.tiles.as_flattened();
        let offset = [self.offset[0].to_le_bytes(), self.offset[1].to_le_bytes()].concat();
        let digest = name_digest(
            b"d2rvs/terrain-packet1209\0",
            &[
                TERRAIN_RING_REVISION.as_bytes(),
                self.base.identity.as_bytes(),
                &masks,
                &offset,
                &(self.tiles.len() as u64).to_le_bytes(),
                &twox_hash::XxHash3_64::oneshot(tiles).to_le_bytes(),
            ],
        );
        format!("{PACKET_NAME_PREFIX}{}", hex(&digest))
    }

    /// loadperf Report 88: bit-identical SHA-256 hex to `sha256_hex` / `write_to`, cloning the
    /// cached `BasePacket` SHA-256 prefix state and hashing only `masks` + `tiles` (~1-10 MiB).
    pub fn sha256_hex_fast(&self) -> String {
        let mut h = self.base.prefix_sha().clone();
        let m = &self.masks;
        for v in [MASK_SLOT, m.width, m.height, m.paths.len() as u32, m.mips, 0] {
            h.update(v.to_le_bytes());
        }
        for l in m.levels() {
            h.update((l.rgba_len() as u32).to_le_bytes());
            h.update(l.rgba());
        }
        h.update((self.tiles.len() as u32).to_le_bytes());
        for t in &self.tiles {
            h.update(t);
        }
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
    pub fn sha256_hex(&self) -> String {
        struct H(Sha256);
        impl Write for H {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                self.0.update(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut h = H(Sha256::new());
        self.write_to(&mut h).unwrap();
        h.0.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
}

fn mask_channel_paths(stamps: &WindowStamps) -> Result<(Vec<String>, HashMap<u32, u32>)> {
    let (mut paths, mut remap) = (Vec::<String>::new(), HashMap::new());
    for (i, mask) in &stamps.used {
        let lower = mask.to_lowercase();
        let stem = lower.strip_suffix(".texture").ok_or_else(|| tcerr("original mask extension"))?;
        for (c, ch) in ['r', 'g', 'b'].into_iter().enumerate() {
            let p = format!("{stem}${ch}.texture");
            let at = match paths.iter().position(|x| *x == p) {
                Some(at) => at,
                None => {
                    paths.push(p);
                    paths.len() - 1
                }
            };
            remap.insert(i * 3 + c as u32, at as u32);
        }
    }
    if paths.is_empty() || paths.len() > 256 {
        return Err(tcerr("mask array must hold 1..=256 layers"));
    }
    Ok((paths, remap))
}

fn mask_array(paths: Vec<String>, masks: &dyn MaskChains) -> Result<MaskArray> {
    let chains = paths.iter().map(|p| masks.chain(p)).collect::<Result<Vec<_>>>()?;
    let mut common: Option<BTreeSet<(u32, u32)>> = None;
    for c in &chains {
        let dims: BTreeSet<_> = c.iter().map(|l| (l.width, l.height)).collect();
        common = Some(match common {
            None => dims,
            Some(s) => s.intersection(&dims).copied().collect(),
        });
    }
    let common = common.unwrap_or_default();
    // First maximum in ascending order (C++ std::max_element over std::set).
    let mut size: Option<(u32, u32)> = None;
    for &d in &common {
        if size.is_none_or(|s| d.0 as u64 * d.1 as u64 > s.0 as u64 * s.1 as u64) {
            size = Some(d);
        }
    }
    let (width, height) = size.ok_or_else(|| tcerr("no common original mask level"))?;
    let first: Vec<usize> =
        chains.iter().map(|c| c.iter().position(|l| (l.width, l.height) == (width, height)).unwrap()).collect();
    let mips = chains.iter().zip(&first).map(|(c, f)| c.len() - f).min().unwrap() as u32;
    let ids = paths.iter().map(|p| masks.chain_identity(p)).collect::<Option<Vec<_>>>();
    Ok(MaskArray { width, height, mips, paths, chains, first, ids })
}

/// deps 1209 lh-grass: the name of a mixed-biome window's merged ring (`window_producer`
/// mixed): the primary packet's name and each other biome's packet name with the ring tiles it
/// owns, under a domain-separated SHA-256 (names and tile indices only, no packet bytes), as
/// [`MIXED_NAME_PREFIX`] and 64 hex digits.
pub fn mixed_name<'a>(primary: &str, parts: impl IntoIterator<Item = (&'a str, &'a [usize])>) -> String {
    let mut fields: Vec<Vec<u8>> = vec![primary.as_bytes().to_vec()];
    for (name, tiles) in parts {
        fields.push(name.as_bytes().to_vec());
        fields.push(tiles.iter().flat_map(|&k| (k as u32).to_le_bytes()).collect());
    }
    let refs: Vec<&[u8]> = fields.iter().map(Vec::as_slice).collect();
    format!("{MIXED_NAME_PREFIX}{}", hex(&name_digest(b"d2rvs/mixed1209/v1\0", &refs)))
}

/// rof: the mask array of a window with no used stamp (see [`build_ring_packet`]).
pub const ZERO_STAMP_PLACEHOLDER: &str = "<rof zero-stamp placeholder, never sampled>";
fn zero_stamp_placeholder() -> MaskArray {
    let level = mips::Level::of_rgba(1, 1, Arc::from(vec![0u8; 4]));
    MaskArray {
        width: 1,
        height: 1,
        mips: 1,
        paths: vec![ZERO_STAMP_PLACEHOLDER.to_owned()],
        chains: vec![Arc::new(vec![level])],
        first: vec![0],
        // A fixed one-texel zero level: its own identity.
        ids: Some(vec![Arc::from("zero-stamp")]),
    }
}

/// Build one window's compute input packet (ring mode).
pub fn build_ring_packet(
    base: &Arc<BasePacket>,
    origin_tile: [i64; 2],
    stamps: &WindowStamps,
    floors: &FloorLookup,
    masks: &dyn MaskChains,
) -> Result<RingPacket> {
    if stamps.grid.len() != TILE_COUNT * STAMP_RECORD_BYTES {
        return Err(tcerr("stamp grid must be 324 x 240 bytes"));
    }
    let [x, z] = stamps.offset;
    // A window no stamp touches (stamp count 0 in all 324 records) is the game's own
    // case (wiki "Terrain windows without stamps", STATIC: the stamp loop runs zero times and
    // reads no mask texel). The binding gets a one-layer 1x1 zero placeholder that is never sampled.
    // Windows with stamps are unchanged (byte-identical packets).
    let (masks, remap) = if stamps.used.is_empty() {
        (zero_stamp_placeholder(), HashMap::new())
    } else {
        let (paths, remap) = mask_channel_paths(stamps)?;
        (mask_array(paths, masks)?, remap)
    };
    let mut tiles = Vec::with_capacity(TILE_COUNT);
    // grassref GR1: physical slot = (tile - ring anchor) mod 18 (game_ring; no anchor = old form).
    let anchor = super::game_ring::ring_anchor().map(i64::from);
    for k in 0..TILE_COUNT {
        let (tx, tz) = ((k % 18) as i64, (k / 18) as i64);
        let mut b = [0u8; TILE_RECORD_BYTES];
        let coords = [
            origin_tile[0] + x + tx,
            origin_tile[1] + z + tz,
            (x + tx - anchor[0]).rem_euclid(RING_TILES),
            (z + tz - anchor[1]).rem_euclid(RING_TILES),
        ];
        for (i, c) in coords.into_iter().enumerate() {
            let c = i32::try_from(c).map_err(|_| tcerr("tile coordinate exceeds i32"))?;
            b[i * 4..i * 4 + 4].copy_from_slice(&c.to_le_bytes());
        }
        if let Some(f) = floors.get(&[x + tx, z + tz]) {
            for (i, v) in f.iter().enumerate() {
                b[16 + i * 4..20 + i * 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        let rec = &mut b[144..384];
        rec.copy_from_slice(&stamps.grid[k * STAMP_RECORD_BYTES..(k + 1) * STAMP_RECORD_BYTES]);
        let n = u32_at(rec, 0)? as usize;
        if n > 2 {
            return Err(tcerr("stamp tile capacity"));
        }
        for j in 0..n {
            for c in 0..3 {
                let at = 16 + j * 112 + c * 4;
                let old = u32_at(rec, at)?;
                let new = remap.get(&old).ok_or_else(|| tcerr(format!("tile {k}: stamp mask {old} not attributed")))?;
                rec[at..at + 4].copy_from_slice(&new.to_le_bytes());
            }
        }
        b[388..392].copy_from_slice(&tile_texels().to_le_bytes());
        super::game_frame::apply(&mut b); // act tile frame (D2R_GAME_FRAME=0 = plan frame)
        tiles.push(b);
    }
    Ok(RingPacket { base: base.clone(), offset: stamps.offset, masks, tiles })
}

#[cfg(test)]
mod base_cache_tests {
    use super::*;

    #[test]
    fn fast_sha256_matches_full_write_to_bit_for_bit() {
        assert_eq!(TC_BASE_CACHE_ENV, "D2R_TC_BASE_CACHE");
        assert!(tc_base_cache_on());
        // Construct a minimal valid BMTC1101 BasePacket with 2 arrays (slot 10 RGBA8 2x2x1x1 + slot 32 placeholder).
        let mut raw = vec![0u8; HEADER_BYTES];
        raw[..8].copy_from_slice(MAGIC);
        raw[8..12].copy_from_slice(&RING_DIMENSION.to_le_bytes());
        raw[12..16].copy_from_slice(&RING_DIMENSION.to_le_bytes());
        raw.extend_from_slice(&2u32.to_le_bytes()); // array count
        for (slot, w, h, byte_val) in [(10u32, 2u32, 2u32, 0x5Au8), (MASK_SLOT, 1u32, 1u32, 0xAAu8)] {
            for v in [slot, w, h, 1u32, 1u32, 0u32] {
                raw.extend_from_slice(&v.to_le_bytes());
            }
            let data = vec![byte_val; (w * h * 4) as usize];
            raw.extend_from_slice(&(data.len() as u32).to_le_bytes());
            raw.extend_from_slice(&data);
        }
        let base = Arc::new(BasePacket::parse(raw.into()).unwrap());
        assert!(base.base_id() > 0);
        let pkt = RingPacket {
            base: Arc::clone(&base),
            offset: [16, 32],
            masks: zero_stamp_placeholder(),
            tiles: vec![[7u8; TILE_RECORD_BYTES]; 2],
        };
        let mut full_bytes = Vec::new();
        pkt.write_to(&mut full_bytes).unwrap();
        let expected: String = Sha256::digest(&full_bytes).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(pkt.sha256_hex(), expected);
        assert_eq!(pkt.sha256_hex_fast(), expected, "sha256_hex_fast must match write_to byte-for-byte");
        // Second call hits cached OnceLock prefix state and matches a different tile payload too.
        let pkt2 = RingPacket {
            base,
            offset: [32, 48],
            masks: zero_stamp_placeholder(),
            tiles: vec![[9u8; TILE_RECORD_BYTES]; 3],
        };
        assert_eq!(pkt2.sha256_hex_fast(), pkt2.sha256_hex());
        assert_ne!(pkt.sha256_hex_fast(), pkt2.sha256_hex_fast());
    }
}

#[cfg(test)]
mod identity_name_tests {
    use super::*;

    fn base_bytes(fill: u8) -> Arc<[u8]> {
        let mut raw = vec![0u8; HEADER_BYTES];
        raw[..8].copy_from_slice(MAGIC);
        raw[8..12].copy_from_slice(&RING_DIMENSION.to_le_bytes());
        raw[12..16].copy_from_slice(&RING_DIMENSION.to_le_bytes());
        raw.extend_from_slice(&1u32.to_le_bytes());
        for v in [10u32, 2, 2, 1, 1, 0] {
            raw.extend_from_slice(&v.to_le_bytes());
        }
        raw.extend_from_slice(&16u32.to_le_bytes());
        raw.extend_from_slice(&[fill; 16]);
        raw.into()
    }

    /// A provider whose chains are 4x4 + 2x2 + 1x1 levels and whose identities are given per path.
    struct Named(HashMap<String, Option<&'static str>>);
    impl MaskChains for Named {
        fn chain(&self, path: &str) -> Result<Arc<mips::Chain>> {
            let level = |w: u32| mips::Level::of_rgba(w, w, Arc::from(vec![path.len() as u8; (w * w * 4) as usize]));
            Ok(Arc::new(vec![level(4), level(2), level(1)]))
        }
        fn chain_identity(&self, path: &str) -> Option<Arc<str>> {
            self.0.get(path).copied().flatten().map(Arc::from)
        }
    }

    fn masks(ids: &[(&str, Option<&'static str>)]) -> MaskArray {
        let provider = Named(ids.iter().map(|(p, i)| (p.to_string(), *i)).collect());
        mask_array(ids.iter().map(|(p, _)| p.to_string()).collect(), &provider).unwrap()
    }

    fn packet(base: &Arc<BasePacket>, masks: MaskArray, offset: [i64; 2], tile: u8) -> RingPacket {
        RingPacket { base: base.clone(), offset, masks, tiles: vec![[tile; TILE_RECORD_BYTES]; TILE_COUNT] }
    }

    /// deps 1209 lh-grass (CPU test): a base parsed without a source identity is unique per
    /// instance (equal bytes parsed twice do not share names); a named base keeps its identity.
    #[test]
    fn base_identity_is_the_source_or_unique() {
        let a = BasePacket::parse(base_bytes(1)).unwrap();
        let b = BasePacket::parse(base_bytes(1)).unwrap();
        assert!(a.identity().starts_with(UNIQUE_BASE));
        assert_ne!(a.identity(), b.identity(), "equal bytes, two instances, two identities");
        let named = BasePacket::parse_named(base_bytes(1), Arc::from("prepared;x")).unwrap();
        assert_eq!(named.identity(), "prepared;x");
        let empty = BasePacket::parse_named(base_bytes(1), Arc::from("")).unwrap();
        assert!(empty.identity().starts_with(UNIQUE_BASE), "an empty identity is replaced");
    }

    /// deps 1209 lh-grass (CPU test): the packet name is stable for equal inputs and changes with
    /// the base identity, any tile record byte, the offset, the mask paths, a chain identity and the
    /// trim (first level); it carries its own prefix (never a 64-digit SHA-256 name), and without
    /// chain identities it is the packet's SHA-256 as before.
    #[test]
    fn packet_name_is_stable_and_field_sensitive() {
        let base = Arc::new(BasePacket::parse_named(base_bytes(1), Arc::from("base-a")).unwrap());
        let other_base = Arc::new(BasePacket::parse_named(base_bytes(1), Arc::from("base-b")).unwrap());
        let ids = [("data/a$r.texture", Some("ckey:01")), ("data/a$g.texture", Some("ckey:02"))];
        let name = packet(&base, masks(&ids), [16, 32], 7).identity_name();
        assert!(name.starts_with(PACKET_NAME_PREFIX) && name.len() == PACKET_NAME_PREFIX.len() + 64);
        assert_eq!(packet(&base, masks(&ids), [16, 32], 7).identity_name(), name, "stable");
        let same_base_again = Arc::new(BasePacket::parse_named(base_bytes(1), Arc::from("base-a")).unwrap());
        assert_eq!(packet(&same_base_again, masks(&ids), [16, 32], 7).identity_name(), name, "named by the source, not the instance");

        let mut changed = vec![
            packet(&other_base, masks(&ids), [16, 32], 7),
            packet(&base, masks(&ids), [16, 33], 7),
            packet(&base, masks(&ids), [16, 32], 8),
            packet(&base, masks(&[("data/a$r.texture", Some("ckey:01")), ("data/b$g.texture", Some("ckey:02"))]), [16, 32], 7),
            packet(&base, masks(&[("data/a$r.texture", Some("ckey:01")), ("data/a$g.texture", Some("ckey:03"))]), [16, 32], 7),
            packet(&base, masks(&ids[..1]), [16, 32], 7),
        ];
        let mut one_byte = packet(&base, masks(&ids), [16, 32], 7);
        one_byte.tiles[TILE_COUNT - 1][TILE_RECORD_BYTES - 1] ^= 1;
        changed.push(one_byte);
        let mut trimmed = packet(&base, masks(&ids), [16, 32], 7);
        trimmed.masks.first[1] = 1;
        changed.push(trimmed);
        let mut fewer_mips = packet(&base, masks(&ids), [16, 32], 7);
        fewer_mips.masks.mips = 2;
        changed.push(fewer_mips);
        for (i, p) in changed.iter().enumerate() {
            assert_ne!(p.identity_name(), name, "change {i}");
        }

        // A chain without identity: the SHA-256 of the packet bytes, as before.
        let unnamed = packet(&base, masks(&[("data/a$r.texture", Some("ckey:01")), ("data/a$g.texture", None)]), [16, 32], 7);
        assert!(unnamed.masks.ids.is_none());
        assert_eq!(unnamed.identity_name(), unnamed.sha256_hex());
        assert_ne!(packet(&base, masks(&ids), [16, 32], 7).sha256_hex(), name, "an identity, not the content SHA-256");
        // The zero-stamp placeholder names itself.
        let zero = RingPacket { base: base.clone(), offset: [0, 0], masks: zero_stamp_placeholder(), tiles: vec![[0; TILE_RECORD_BYTES]; TILE_COUNT] };
        assert!(zero.identity_name().starts_with(PACKET_NAME_PREFIX));
    }

    /// deps 1209 lh-grass (CPU test): the mixed ring name is stable and changes with the primary
    /// name, a part name, a part's tiles and the part order; it carries its own prefix.
    #[test]
    fn mixed_name_is_stable_and_field_sensitive() {
        let (t1, t2): (&[usize], &[usize]) = (&[1, 2, 3], &[4]);
        let name = mixed_name("p", [("a", t1), ("b", t2)]);
        assert!(name.starts_with(MIXED_NAME_PREFIX));
        assert_eq!(mixed_name("p", [("a", t1), ("b", t2)]), name, "stable");
        for other in [
            mixed_name("q", [("a", t1), ("b", t2)]),
            mixed_name("p", [("c", t1), ("b", t2)]),
            mixed_name("p", [("a", &[1, 2][..]), ("b", t2)]),
            mixed_name("p", [("b", t2), ("a", t1)]),
            mixed_name("p", [("a", t1)]),
        ] {
            assert_ne!(other, name);
        }
    }

    fn synthetic_rgba8_texture(fill: u8) -> Vec<u8> {
        let mut raw = vec![0u8; 44 + 16];
        raw[0..4].copy_from_slice(&0x2845443cu32.to_le_bytes());
        raw[4..8].copy_from_slice(&31u32.to_le_bytes()); // Format::Rgba8
        raw[8..12].copy_from_slice(&2u32.to_le_bytes()); // width = 2
        raw[12..16].copy_from_slice(&2u32.to_le_bytes()); // height = 2
        raw[28..32].copy_from_slice(&1u32.to_le_bytes()); // levels = 1
        raw[36..40].copy_from_slice(&16u32.to_le_bytes()); // mip 0 size = 16 B
        raw[40..44].copy_from_slice(&4u32.to_le_bytes()); // relative offset from byte 40 -> 44
        raw[44..60].fill(fill);
        raw
    }

    struct MemTextures(HashMap<String, Vec<u8>>);
    impl AssetSource for MemTextures {
        fn read(&mut self, path: &str) -> d2r_assets::Result<d2r_assets::source::AssetBytes> {
            let bytes = self
                .0
                .get(path)
                .ok_or_else(|| d2r_assets::Error(format!("missing test texture {path}")))?;
            Ok(d2r_assets::source::AssetBytes::new(path.to_owned(), bytes.clone()))
        }
    }

    #[test]
    fn source_masks_fallback_identities_persist_across_release_idle() {
        let paths = [
            "data/hd/env/texture/a$r.texture",
            "data/hd/env/texture/b$r.texture",
            "data/hd/env/texture/c$r.texture",
            "data/hd/env/texture/d$r.texture",
        ];
        let files: HashMap<String, Vec<u8>> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| ((*p).to_owned(), synthetic_rgba8_texture((i as u8 + 1) * 17)))
            .collect();
        let masks = SourceMasks::new(MemTextures(files));

        // Format check for both CASC content-key and fallback branches.
        let ckey_id = masks.format_chain_id(Some([0xab; 16]));
        assert_eq!(&*ckey_id, format!("ckey:{}", "ab".repeat(16)));

        // Decode a, b, c before idle release.
        for p in &paths[..3] {
            masks.chain(p).unwrap();
        }
        let id_a = masks.chain_identity(paths[0]).unwrap();
        let id_b = masks.chain_identity(paths[1]).unwrap();
        let id_c = masks.chain_identity(paths[2]).unwrap();
        assert!(id_a.starts_with("masks:"));
        assert_ne!(id_a, id_b);
        assert_ne!(id_b, id_c);
        assert_ne!(id_a, id_c);

        let base = Arc::new(BasePacket::parse_named(base_bytes(1), Arc::from("base-a")).unwrap());
        let window_paths = vec![paths[1].to_owned(), paths[2].to_owned()];
        let pkt_before = packet(&base, mask_array(window_paths.clone(), &masks).unwrap(), [16, 32], 5);
        let name_before = pkt_before.identity_name();

        let freed = masks.release_idle();
        assert!(freed > 0, "release_idle must free cached RGBA levels");
        assert!(masks.is_empty(), "decoded cache must be empty after release_idle");

        // Re-decode in reverse order (c then b) and decode a brand-new mask d.
        masks.chain(paths[2]).unwrap();
        masks.chain(paths[1]).unwrap();
        masks.chain(paths[3]).unwrap();

        assert_eq!(masks.chain_identity(paths[0]).unwrap(), id_a, "untouched entry keeps identity");
        assert_eq!(masks.chain_identity(paths[1]).unwrap(), id_b, "re-decoded b keeps identity");
        assert_eq!(masks.chain_identity(paths[2]).unwrap(), id_c, "re-decoded c keeps identity");
        let id_d = masks.chain_identity(paths[3]).unwrap();
        assert_ne!(id_d, id_a);
        assert_ne!(id_d, id_b);
        assert_ne!(id_d, id_c);

        let pkt_after = packet(&base, mask_array(window_paths, &masks).unwrap(), [16, 32], 5);
        assert_eq!(
            pkt_after.identity_name(),
            name_before,
            "RingPacket::identity_name must stay identical across release_idle"
        );
    }

    #[test]
    #[ignore = "requires installed D2R CASC (D2R_GAME_FILES); CPU only"]
    fn source_masks_ckey_identities_persist_across_release_idle() {
        let gf = d2r_assets::gamefiles::require();
        let folder = d2r_assets::source::ExtractedFolder::new(gf.mirror()).unwrap();
        let roots = super::super::assembly::Roots(vec![folder]);
        assert!(roots.game_files_session().is_some(), "Roots must expose active GameFiles session");

        // Pick three real BC4 channel mask textures from the installed storage.
        let mut mask_paths: Vec<String> = gf
            .paths()
            .filter(|p| p.contains("$r.texture") && p.starts_with("data/hd/env/"))
            .map(str::to_owned)
            .collect();
        mask_paths.sort();
        mask_paths.truncate(3);
        assert!(mask_paths.len() >= 2, "expected installed mask textures");

        let masks = SourceMasks::new(roots);
        for p in &mask_paths {
            masks.chain(p).unwrap();
        }
        let ids_before: Vec<Arc<str>> = mask_paths
            .iter()
            .map(|p| {
                let id = masks.chain_identity(p).unwrap();
                assert!(id.starts_with("ckey:"), "expected CASC ckey identity for {p}, got {id}");
                id
            })
            .collect();

        let base = Arc::new(BasePacket::parse_named(base_bytes(1), Arc::from("base-casc")).unwrap());
        let pkt_before = packet(&base, mask_array(mask_paths.clone(), &masks).unwrap(), [32, 48], 3);
        let name_before = pkt_before.identity_name();

        let freed = masks.release_idle();
        assert!(freed > 0);
        assert!(masks.is_empty());

        for p in mask_paths.iter().rev() {
            masks.chain(p).unwrap();
        }
        let ids_after: Vec<Arc<str>> = mask_paths.iter().map(|p| masks.chain_identity(p).unwrap()).collect();
        assert_eq!(ids_after, ids_before, "CASC ckey identities must stay identical across release_idle");

        let pkt_after = packet(&base, mask_array(mask_paths, &masks).unwrap(), [32, 48], 3);
        assert_eq!(pkt_after.identity_name(), name_before);
    }

    #[test]
    fn masks_held_as_red_bytes_are_the_same_masks() {
        struct One(bool);
        impl MaskChains for One {
            fn chain(&self, path: &str) -> Result<Arc<mips::Chain>> {
                let blocks: Vec<u8> = (0..4u8)
                    .flat_map(|k| [200 - k, 17 * k, 0x88, 0xa6, 0x13 ^ k, 0x5f, 0xc4, path.len() as u8])
                    .collect();
                Ok(Arc::new(
                    [(8u32, 32usize), (4, 8), (2, 8), (1, 8)]
                        .map(|(w, n)| match self.0 {
                            true => mips::Level::of_red(w, w, mips::bc4_red(&blocks[..n], w, w).unwrap().into()),
                            false => mips::Level::of_rgba(w, w, mips::bc4_rgba(&blocks[..n], w, w).unwrap().into()),
                        })
                        .to_vec(),
                ))
            }
        }
        let of = |red| mask_array(vec!["a".into(), "bc".into()], &One(red)).unwrap();
        let (red, four) = (of(true), of(false));
        assert_eq!(red.byte_len(), four.byte_len());
        assert!(
            red.mip_levels()
                .zip(four.mip_levels())
                .all(|(a, b)| a.rgba() == b.rgba() && a.rgba().len() == a.rgba_len() && a.held_bytes() * 4 == b.held_bytes())
        );
        assert_eq!(red.red_levels().expect("red only"), four.red_levels().expect("red only"));
        assert!(zero_stamp_placeholder().red_levels().is_none());
        let base = Arc::new(BasePacket::parse(base_bytes(1)).unwrap());
        let bytes = |m: MaskArray| {
            let p = packet(&base, m, [0, 0], 3);
            let mut out = Vec::new();
            p.write_to(&mut out).unwrap();
            (out, p.sha256_hex_fast())
        };
        assert!(bytes(red) == bytes(four));
    }
}

#[cfg(test)]
mod ring_size_tests {
    use super::*;

    #[test]
    fn game_formula_sizes() {
        assert_eq!(game_ring_texels(1920, 1080, 1.0), 3024);
        assert_eq!(game_ring_texels(2560, 1440, 1.0), 3888);
        assert_eq!(game_ring_texels(3840, 2160, 1.0), 5904);
        assert_eq!(game_ring_texels(1440, 810, 1.0), 2304);
        assert_eq!(game_ring_texels(1536, 864, 1.0), 2448);
        for (w, h) in [(1280, 720), (1920, 1080), (2000, 1125), (3440, 1440), (3840, 2160)] {
            let n = game_ring_texels(w, h, 1.0);
            assert_eq!(n % 144, 0);
            assert_eq!((n / 18) % 8, 0, "whole 8x8 thread groups per tile");
        }
    }

    #[test]
    fn default_ring_without_an_output_is_unchanged() {
        if std::env::var(RING_SIZE_ENV).is_err() && OUTPUT_EXTENT.get().is_none() {
            assert_eq!(ring_texels(), RING_DIMENSION);
            assert_eq!(tile_texels(), TILE_RESOLUTION);
        }
    }

    /// L11perf: the pure resolution behind `ring_texels` / `planned_ring_texels` keeps every former rule.
    #[test]
    fn ring_size_resolution_rules_l11perf() {
        let uhd = Some([3840, 2160]);
        assert_eq!(resolve_ring_texels("", uhd), (5904, None));
        assert_eq!(resolve_ring_texels("", Some([1920, 1080])), (3024, None));
        assert_eq!(resolve_ring_texels("", None), (RING_DIMENSION, None));
        for v in ["0", "off"] {
            assert_eq!(resolve_ring_texels(v, uhd), (RING_DIMENSION, None));
        }
        for v in ["formula", "1", "game"] {
            assert_eq!(resolve_ring_texels(v, uhd), (5904, None));
            let (n, warning) = resolve_ring_texels(v, None);
            assert_eq!(n, 3024);
            assert!(warning.is_some_and(|w| w.contains("1920x1080")));
        }
        assert_eq!(resolve_ring_texels("4032", uhd), (4032, None));
        for v in ["4000", "8208", "junk"] {
            let (n, warning) = resolve_ring_texels(v, uhd);
            assert_eq!(n, RING_DIMENSION, "{v}");
            assert!(warning.is_some(), "{v}");
        }
    }
}
