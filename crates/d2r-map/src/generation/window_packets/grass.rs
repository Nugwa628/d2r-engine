//! Grass window inputs: `grass-height-X-Z/{input.d12, runtime-grass.d12, source-wind.d12}`.
//!
//! Port of the project's Python region-5 grass pipeline. For each window
//! the grass input generator runs first, followed by the height rasteriser.
//!
//! AUTHORED host adapters (not recovered native passes): constant tables from the
//! original biome layers at origin `(x*10, z*10)` with extent 180 and virtual size
//! 2304 (from the project's grass table generator); neutral solid slot 10; the exact
//! texel permutation that de-phases ring slots 35/36 by `(x mod 18, z mod 18)*128`;
//! the slot-41 height texture rasterised from the window terrain (barycentric top
//! height at texel centres, `(512 - y) / 4096`, 0 where uncovered); the runtime
//! template (prepared material folder or [`direct`] parts from the installed game
//! files) with the window terrain (x,z) ownership triangles and a host input path string.
use super::packet::RingOutputs;
use super::scene::WindowTerrain;
use super::{Result, err};
use serde_json::Value;
use std::{path::{Path, PathBuf}, sync::{Arc, Condvar, Mutex, OnceLock, Weak}, time::SystemTime};

mod direct;
pub use direct::{ACT1_BIOME, ACT1_GRASS_LAYERS, GRASS_SHADERS, biome_grass_day_profile, biome_grass_slices, build_direct_biome_parts, build_direct_parts};

const N: usize = 2304;
/// bank_template A5: slot 41 as R32Float, 4 B/texel (the original CS reads only `.x`).
const HEIGHT_BYTES: usize = N * N * 4;
const GRID: u32 = 1152;
const C10: usize = 0;
const C3: usize = 928;
const C2: usize = 928 + 400 + 56336;
const CONSTANT_BYTES: usize = 928 + 400 + 56336 + 64;

/// perfb PF4: identity of a template file (canonical path, length, modification time).
type FileId = (PathBuf, u64, SystemTime);

/// perfb PF4: the immutable template parts (codes, tail, wind).
type Parts = (Arc<[u8]>, Arc<[u8]>, Arc<[u8]>);

/// perfb PF4/PF3: state of one template file identity.
enum Slot {
    /// One load is reading these files; later loads of the same identity wait for it.
    Loading(Arc<Pending>),
    /// Weak holds on the parts of the last completed load (never extend their lifetime).
    Ready { codes: Weak<[u8]>, tail: Weak<[u8]>, wind: Weak<[u8]> },
}

struct Entry {
    files: [FileId; 2],
    slot: Slot,
}

/// Completion signal of one in-flight read (per file identity, so waiting never holds the registry).
#[derive(Default)]
struct Pending {
    done: Mutex<bool>,
    cv: Condvar,
}

impl Pending {
    fn finish(&self) {
        *self.done.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.cv.notify_all();
    }
    fn wait(&self) {
        let mut done = self.done.lock().unwrap_or_else(|e| e.into_inner());
        while !*done {
            done = self.cv.wait(done).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// perfb PF4: process-wide registry. Every `WindowInputs::endless` load (the map producer,
/// every Bestiary Act stage load, the compact Chaos preview) reads the same `runtime-grass.d12` /
/// `source-wind.d12`; a later load reuses the parts a live template still holds instead of a second
/// 53 MiB copy. PF3: simultaneous first loads of one identity are coalesced: one reads, the others
/// wait on that identity only. The registry lock is held for lookups and updates, never during
/// file I/O; other identities load independently.
static PARTS: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

/// `D2R_GRASS_TEMPLATE_SHARE=0` reads every template from its files (former behaviour).
fn template_share_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_GRASS_TEMPLATE_SHARE").map_or(true, |v| v != "0"))
}

fn file_id(path: &Path) -> Option<FileId> {
    let meta = std::fs::metadata(path).ok()?;
    Some((std::fs::canonicalize(path).ok()?, meta.len(), meta.modified().ok()?))
}

fn template_files(material: &Path) -> Option<[FileId; 2]> {
    Some([file_id(&material.join("runtime-grass.d12"))?, file_id(&material.join("source-wind.d12"))?])
}

fn registry() -> std::sync::MutexGuard<'static, Vec<Entry>> {
    PARTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Result of [`claim`]: the live parts of an identity, or the duty to read it.
enum Claim {
    Shared(Parts),
    Lead(Lead),
}

/// The one load reading a file identity. [`Lead::publish`] stores weak holds on its parts.
/// Dropping it unpublished (read failure, files changed during the read, panic) removes the claim;
/// either way the waiters wake, and the first of them to find no live parts reads again (retry).
struct Lead {
    pending: Arc<Pending>,
    published: bool,
}

impl Lead {
    fn is_mine(&self, entry: &Entry) -> bool {
        matches!(&entry.slot, Slot::Loading(p) if Arc::ptr_eq(p, &self.pending))
    }
    fn publish(mut self, (codes, tail, wind): (&Arc<[u8]>, &Arc<[u8]>, &Arc<[u8]>)) {
        let mut registry = registry();
        if let Some(entry) = registry.iter_mut().find(|e| self.is_mine(e)) {
            entry.slot = Slot::Ready { codes: Arc::downgrade(codes), tail: Arc::downgrade(tail), wind: Arc::downgrade(wind) };
        }
        drop(registry);
        self.published = true;
    }
}

impl Drop for Lead {
    fn drop(&mut self) {
        if !self.published {
            registry().retain(|e| !self.is_mine(e));
        }
        self.pending.finish();
    }
}

/// Live parts of `files`, else the read duty for them. Waits (outside the registry lock) while
/// another load reads the same identity, then looks again.
fn claim(files: &[FileId; 2]) -> Claim {
    loop {
        let pending = {
            let mut registry = registry();
            registry.retain(|e| &e.files == files || !matches!(&e.slot, Slot::Ready { tail, .. } if tail.strong_count() == 0));
            let at = registry.iter().position(|e| &e.files == files);
            if let Some(Slot::Loading(pending)) = at.map(|i| &registry[i].slot) {
                pending.clone()
            } else {
                if let Some(Slot::Ready { codes, tail, wind }) = at.map(|i| &registry[i].slot)
                    && let (Some(codes), Some(tail), Some(wind)) = (codes.upgrade(), tail.upgrade(), wind.upgrade())
                {
                    return Claim::Shared((codes, tail, wind));
                }
                let pending = Arc::new(Pending::default());
                let slot = Slot::Loading(pending.clone());
                match at {
                    Some(i) => registry[i].slot = slot,
                    None => registry.push(Entry { files: files.clone(), slot }),
                }
                return Claim::Lead(Lead { pending, published: false });
            }
        };
        pending.wait();
    }
}

/// The asset-derived grass material folder
/// (`runtime-grass.d12` with the biome's own GrassTexture atlas, `source-wind.d12` with its own profile wind) of one
/// biome stem, provided by the host (d2r-render prepared `RuntimeGrass` per biome, converted on first use).
pub type GrassMaterial = fn(&str) -> Option<PathBuf>;
static MATERIAL: OnceLock<GrassMaterial> = OnceLock::new();
/// Registers the per-biome grass material provider (once per process; later calls are ignored).
pub fn set_grass_material(f: GrassMaterial) {
    let _ = MATERIAL.set(f);
}
/// Per-window grass by the window's own biome (`D2R_WINDOW_GRASS=0`: the former plan-wide / Act I table).
pub fn window_grass_on() -> bool {
    std::env::var("D2R_WINDOW_GRASS").map_or(true, |v| v.trim() != "0")
}
type BiomeGrassKey = (String, u8);
static BIOME_GRASS: OnceLock<Mutex<std::collections::HashMap<BiomeGrassKey, std::result::Result<Arc<GrassTemplate>, String>>>> = OnceLock::new();

impl GrassTemplate {
    /// Resolve a material identified by the checked tile owner list. Reuse
    /// the producer's template and its original shared atlas tail. An idle
    /// eviction can be serviced by the same direct provider at this tier.
    pub(crate) fn tile_material(
        primary: &str,
        secondary: &str,
        source: &[u8],
    ) -> Option<(Arc<[u8]>, crate::snapshot::Snapshot)> {
        use crate::authority::MAX_BYTES;
        use crate::grass::biomes::single_biome_rows;
        use crate::snapshot::Snapshot;
        if !window_grass_on() {
            return None;
        }
        let detail = crate::model_detail::settings().environment_detail;
        let cached = |stem: &str| {
            BIOME_GRASS
                .get()?
                .lock()
                .ok()?
                .get(&(stem.to_owned(), detail))
                .cloned()
        };
        let installed = |stem: &str| {
            if !grass_direct_on() || !stem.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
                return None;
            }
            d2r_assets::gamefiles::active()?
                .read(&format!("data/hd/env/biome/{stem}.json"))
                .ok()
        };
        let range = C2 - crate::clutter_table::CB11_BYTES..C2;
        // A cold primary needs just its authored rows. Keep its GPU atlas and
        // avoid decoding another copy of all ten slices to validate this packet.
        let rows = match cached(primary) {
            Some(t) => *single_biome_rows(&t.ok()?.layer_tables[range.clone()]).ok()?,
            None => {
                let layers = Self::biome_layers(&installed(primary)?, detail).ok()?;
                *single_biome_rows(&Self::layer_tables(&layers).ok()?[range.clone()]).ok()?
            }
        };
        if single_biome_rows(source).ok()? != &rows {
            return None;
        }
        let other = match cached(secondary) {
            Some(t) => t.ok()?,
            None => Arc::new(
                Self::load_direct_biome_bytes(secondary, &installed(secondary)?, detail)?.ok()?,
            ),
        };
        let cb11 = &other.layer_tables[range];
        single_biome_rows(cb11).ok()?;
        let tail = other.tail_arc().ok()?;
        let packet = if Snapshot::grass_composite_sha_on() {
            use sha2::{Digest, Sha256};
            Snapshot::from_segments_hashed(
                "grass tile atlas",
                Arc::from([]),
                tail,
                Sha256::digest([]).into(),
                other.tail_identity(),
                MAX_BYTES,
            )
        } else {
            Snapshot::from_segments("grass tile atlas", Arc::from([]), tail, MAX_BYTES)
        }
        .ok()?;
        Some((Arc::from(cb11), packet))
    }

    /// The grass template of biome `stem` (`data/hd/env/biome/{stem}.json`): its grass rows at this template's
    /// Environment Detail, its atlas and wind from the provider's material folder. Shared per (stem, tier) in the
    /// process. Err (UNRESOLVED) when no provider or material exists: the caller reports it and keeps its template.
    pub(in crate::generation) fn for_biome(&self, stem: &str, biome_json: &[u8]) -> std::result::Result<Arc<GrassTemplate>, String> {
        let key = (stem.to_owned(), self.environment_detail);
        let cache = BIOME_GRASS.get_or_init(Default::default);
        if let Some(r) = cache.lock().map_err(|_| "biome grass lock")?.get(&key) {
            return r.clone();
        }
        let r = (|| {
            if let Some(res) = Self::load_direct_biome_bytes(stem, biome_json, self.environment_detail) {
                return res.map(Arc::new).map_err(|e| format!("biome {stem} grass template: {e}"));
            }
            let provider = MATERIAL.get().ok_or("no per-biome grass material provider registered")?;
            let dir = provider(stem).ok_or_else(|| format!("no prepared grass material for biome {stem}"))?;
            Self::load_bytes(biome_json, &dir, self.environment_detail).map(Arc::new).map_err(|e| format!("biome {stem} grass template: {e}"))
        })();
        match &r {
            Ok(t) => eprintln!("906 GRASS biome {stem}: grass rows, atlas and wind of the biome (tier {}, tail {:.1} MiB)", self.environment_detail, t.tail_len as f64 / (1u64 << 20) as f64),
            Err(e) => eprintln!("906 GRASS biome {stem}: UNRESOLVED {e}"),
        }
        cache.lock().map_err(|_| "biome grass lock")?.insert(key, r.clone());
        r
    }
    /// Whether a window of `self`'s biome can take `other`'s tiles with one table and atlas (same grass rows
    /// addressable by `other`'s layers and the same atlas bytes).
    pub(in crate::generation) fn same_grass(&self, other: &GrassTemplate) -> bool {
        if self.layer_tables != other.layer_tables {
            return false;
        }
        if let (Ok(a), Ok(b)) = (self.tail_arc(), other.tail_arc()) {
            Arc::ptr_eq(&a, &b) || a == b
        } else {
            self.tail_len == other.tail_len && self.parts == other.parts
        }
    }
}

/// Transparently decompress Zstd-compressed `runtime-grass.d12` (magic `0xFD2FB528`)
/// while accepting legacy uncompressed `D2GRRUN1` files unchanged.
pub(super) fn decompress_runtime_grass(bytes: Vec<u8>) -> Result<Vec<u8>> {
    if bytes.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) {
        use std::io::Read as _;
        use structured_zstd::decoding::{ContentChecksum, StreamingDecoder};
        let mut plain = Vec::new();
        // A decoder panic on a damaged file is an error, not a crash.
        // The frame's XXH64
        // content checksum is neither computed nor verified (`ContentChecksum::None`; the default
        // `EmitOnly` still computes it). A truncated or malformed frame still fails the decode.
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut frames = StreamingDecoder::new(bytes.as_slice());
            frames.decoder_mut().set_content_checksum(ContentChecksum::None);
            frames.read_to_end(&mut plain).map(drop)
        }))
        .map_err(|_| {
            eprintln!("runtime-grass: zstd decoder panicked on a damaged file");
            super::WindowError("runtime-grass zstd decode: decoder panicked".into())
        })?
        .map_err(|e| super::WindowError(format!("runtime-grass zstd decode: {e}")))?;
        Ok(plain)
    } else {
        Ok(bytes)
    }
}

/// Build the grass runtime template (`codes`, `tail`, `wind`) directly in memory from
/// active CASC `GameFiles` (3-thread parallel decode of the 3 grass textures, ~20 ms, 0 disk bytes;
/// eliminates `prep-runtime-grass` `2.59 MiB` / `4` files). Off: `D2R_GRASS_DIRECT=0`.
pub const GRASS_DIRECT_ENV: &str = "D2R_GRASS_DIRECT";

pub fn grass_direct_on() -> bool {
    std::env::var(GRASS_DIRECT_ENV).map_or(true, |v| v.trim() != "0")
}

pub type DirectGrassParts = (Arc<[u8]>, Arc<[u8]>, Arc<[u8]>);

static DIRECT_GRASS_CACHE: Mutex<Option<std::result::Result<DirectGrassParts, String>>> = Mutex::new(None);
type DirectResult = std::result::Result<DirectGrassParts, String>;
type DirectCache = Mutex<std::collections::HashMap<String, Arc<OnceLock<DirectResult>>>>;
static DIRECT_BIOME_GRASS_CACHE: OnceLock<DirectCache> = OnceLock::new();

// A producer and the grass facts worker may request the same missing
// template concurrently. Only the matching stem shares this decode.
fn direct_cached(
    cache: &DirectCache,
    key: String,
    build: impl FnOnce() -> DirectResult,
) -> DirectResult {
    let cell = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(key)
        .or_default()
        .clone();
    cell.get_or_init(build).clone()
}

fn release_direct(cache: &DirectCache) -> usize {
    let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
    let mut bytes = 0;
    g.retain(|_, cell| {
        // Keep the initialization cell visible to arrivals during a decode.
        if Arc::strong_count(cell) > 1 {
            return true;
        }
        if let Some(Ok((c, t, w))) = cell.get() {
            bytes += c.len() + t.len() + w.len();
        }
        false
    });
    g.shrink_to_fit();
    bytes
}

#[test]
fn overlapping_windows_share_a_single_grass_decode() {
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };
    let cache = DirectCache::default();
    let count = AtomicUsize::new(0);
    let start = Barrier::new(4);
    let parts = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    direct_cached(&cache, "expansion_ruins".to_owned(), || {
                        count.fetch_add(1, Ordering::Relaxed);
                        assert_eq!(release_direct(&cache), 0);
                        Ok((Arc::from([1]), Arc::from([2, 3]), Arc::from([4])))
                    })
                    .unwrap()
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(count.load(Ordering::Relaxed), 1);
    assert!(parts.iter().all(|p| Arc::ptr_eq(&parts[0].1, &p.1)));
    assert_eq!(release_direct(&cache), 4);
    assert!(cache.lock().unwrap().is_empty());
}

fn direct_grass_parts() -> Option<Result<DirectGrassParts>> {
    if !grass_direct_on() {
        return None;
    }
    let gf = d2r_assets::gamefiles::active()?;
    if let Some(hit) = DIRECT_GRASS_CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return Some(hit.clone().map_err(super::WindowError));
    }
    let built = build_direct_parts(gf);
    let mut guard = DIRECT_GRASS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let res = guard.get_or_insert(built);
    Some(res.clone().map_err(super::WindowError))
}

/// Release cached uncompressed grass runtime templates (~53 MiB per biome) once initial
/// window loading settles or on act switches. Rebuilds lazily from CASC (~20 ms) on demand.
pub fn release_idle_caches() -> usize {
    let mut freed = 0usize;
    if let Some(Ok((c, t, w))) = DIRECT_GRASS_CACHE.lock().unwrap_or_else(|e| e.into_inner()).take() {
        freed += c.len() + t.len() + w.len();
    }
    if let Some(cache) = DIRECT_BIOME_GRASS_CACHE.get() {
        freed += release_direct(cache);
    }
    if let Some(cache) = BIOME_GRASS.get() {
        let mut g = cache.lock().unwrap_or_else(|e| e.into_inner());
        g.retain(|_, v| match v {
            // Keep templates whose parts had no stable source label (`unique:`) so a reload
            // cannot mint a different tail identity for previously catalogued windows.
            Ok(t) if t.parts.starts_with(UNIQUE_PARTS) => true,
            Ok(t) => {
                freed += t.codes.len() + t.release_idle() + t.wind.len();
                false
            }
            Err(_) => false,
        });
        g.shrink_to_fit();
    }
    freed
}

/// Build or reuse cached in-memory `(codes, tail, wind)` for any biome `stem` (e.g. `act2_desert`,
/// `act3_jungle`, `act5_harrogath`) directly from CASC without writing `runtime-grass.d12` to disk.
pub fn direct_biome_grass_parts(stem: &str) -> Option<Result<DirectGrassParts>> {
    if !grass_direct_on() {
        return None;
    }
    let key = stem.to_ascii_lowercase();
    if key == "act1_outdoors" {
        return direct_grass_parts();
    }
    let gf = d2r_assets::gamefiles::active()?;
    let cache = DIRECT_BIOME_GRASS_CACHE.get_or_init(DirectCache::default);
    let parts = direct_cached(cache, key.clone(), || build_direct_biome_parts(gf, &key));
    Some(parts.map_err(super::WindowError))
}

/// Revision of [`GrassTemplate`] construction: the biome layer tables, codes, runtime tail and
/// wind, from the `.d12` files or the direct CASC builder. The Bestiary stage cache keys on it,
/// together with the game build and the Environment Detail, instead of hashing the ~53 MiB tail
/// on every load. **Bump it in the same commit as any change to the
/// produced bytes.** `scripts/merge_guard.py hunks` warns when a pick edits this file without
/// touching this line.
pub const GRASS_TEMPLATE_REVISION: &str = "grass-template-v1";

/// deps 1209 lh-grass: revision of the window grass input and runtime prefix writers
/// ([`GrassTemplate::input_form`], `height_texture`, the D2GRRUN1 prefix) as far as the runtime
/// window producer names their bytes by identity ([`input_identity`],
/// [`GrassTemplate::segmented_runtime_named`]) instead of hashing them with SHA-256. **Bump it in
/// the same commit as any change to the bytes those functions write from the terrain mesh.**
pub const GRASS_INPUT_REVISION: &str = "grass-input-identity-v1";

/// The prefix of a template-part label that names no stable source (files that
/// could not be identified or changed while read, a game build that could not be keyed). Such a
/// label carries the process id and start time, so an identity formed from it matches only within
/// this process (a stage cache that records it reuses nothing in a later process).
pub(crate) const UNIQUE_PARTS: &str = "unique:";

/// A label no other template, in this or a later process, carries.
fn unique_parts() -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static START: OnceLock<u128> = OnceLock::new();
    let start = *START.get_or_init(|| SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{UNIQUE_PARTS}{}:{start}:{n}", std::process::id())
}

/// The installed game build key (`gamefiles_index::build_key`: `.build.info` and the CASC index
/// names, lengths and modification times; a metadata key), once per process.
fn build_label() -> &'static str {
    static LABEL: OnceLock<String> = OnceLock::new();
    LABEL.get_or_init(|| {
        match d2r_assets::gamefiles_index::build_key(&d2r_assets::casc::CascSource::locate_game()) {
            Some(key) => key.iter().map(|b| format!("{b:02x}")).collect(),
            None => unique_parts(),
        }
    })
}

/// Template parts built in memory from the game files by the direct CASC builder: the builder's
/// biome stem (`default` for the Act 1 outdoors parts every other stem falls back to) and the game build.
fn direct_parts(stem: Option<&str>) -> String {
    let stem = stem.map(str::to_ascii_lowercase).filter(|s| s != "act1_outdoors").unwrap_or_else(|| "default".to_owned());
    format!("direct:{stem};build={}", build_label())
}

/// Template parts read from `runtime-grass.d12` and `source-wind.d12`: their file identities
/// (canonical path, length, modification time), taken before the read and unchanged after it.
fn file_parts(files: Option<&[FileId; 2]>) -> String {
    let Some(files) = files else { return unique_parts() };
    let mut label = String::from("files:");
    for (path, len, modified) in files {
        let at = modified
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or_else(|_| format!("{modified:?}"), |d| d.as_nanos().to_string());
        label.push_str(&format!("{}|{len}|{at};", path.display()));
    }
    label
}

/// [`GrassTemplate::identity`] from its parts label, Environment Detail value and (capped) biome
/// layers, of which the layer tables are a pure function.
fn identity_of(parts: &str, environment_detail: u8, layers: &Value) -> Arc<str> {
    let layers = serde_json::to_string(layers).unwrap_or_else(|_| unique_parts());
    Arc::from(format!("{GRASS_TEMPLATE_REVISION};parts={parts};env={environment_detail};layers={layers}"))
}

/// deps 1209 lh-grass: domain-separated SHA-256 over length-prefixed small identity fields
/// (`domain` first, so no address of one kind can equal an address of another kind or the SHA-256
/// of produced bytes, which never start with these domain strings).
fn identity_address(domain: &[u8], fields: &[&[u8]]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(domain);
    for f in fields {
        h.update((f.len() as u64).to_le_bytes());
        h.update(f);
    }
    h.finalize().into()
}

/// The bytes of a ring-resident grass input ([`GrassTemplate::input_form`] with `ring_resident`) before
/// the t41 height raster: magic and grid, the CB constants (layer tables, key and ring origin rows), the
/// t35/t36 heads (no texels) and the t41 head. 57,864 B.
const RESIDENT_HEAD: usize = 20 + CONSTANT_BYTES + 4 + 40 + 2 * 24 + 24;

/// deps 1209 lh-grass: XXH3-64 (`twox_hash::XxHash3_64::oneshot`) digests and byte lengths of a
/// window terrain mesh, the only input of the t41 height raster besides the window key and of the
/// runtime prefix's ownership triangles besides the template codes. Computed once per window over
/// the mesh (vertices 28 B, indices 4 B each), not over the ~20 MiB raster drawn from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MeshDigest {
    vertices: u64,
    vertices_len: u64,
    indices: u64,
    indices_len: u64,
}

impl MeshDigest {
    pub(crate) fn of(terrain: &WindowTerrain) -> Self {
        // SAFETY: `[f32; 7]` and `u32` have no padding and every bit pattern is a valid `u8`; the
        // views cover exactly the vectors' initialised elements and live no longer than the borrow.
        let vertices = unsafe { std::slice::from_raw_parts(terrain.vertices.as_ptr().cast::<u8>(), std::mem::size_of_val(&terrain.vertices[..])) };
        let indices = unsafe { std::slice::from_raw_parts(terrain.indices.as_ptr().cast::<u8>(), std::mem::size_of_val(&terrain.indices[..])) };
        Self::of_bytes(vertices, indices)
    }

    fn of_bytes(vertices: &[u8], indices: &[u8]) -> Self {
        Self {
            vertices: twox_hash::XxHash3_64::oneshot(vertices),
            vertices_len: vertices.len() as u64,
            indices: twox_hash::XxHash3_64::oneshot(indices),
            indices_len: indices.len() as u64,
        }
    }

    fn bytes(&self) -> [u8; 32] {
        let mut out = [0; 32];
        for (i, v) in [self.vertices, self.vertices_len, self.indices, self.indices_len].into_iter().enumerate() {
            out[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
        out
    }
}

/// deps 1209 lh-grass: the content address the
/// runtime window producer gives the grass input bytes `input` of window `key` drawn from the terrain
/// mesh with digest `mesh`, instead of their SHA-256 (~20 MiB per window). A domain-separated SHA-256
/// over small fields that decide every byte:
/// - [`GRASS_INPUT_REVISION`] (the writers' code), the key (the t41 origin) and the total length;
/// - the XXH3-64 digest and length of the 57,864 B head before the raster (constants: layer tables,
///   key rows, the session ring origin read from the bytes themselves, so a ring anchor set while the
///   window was produced cannot be missed);
/// - the mesh digest (the height raster is a pure function of the mesh and the key, `height_texture`).
///
/// `None` unless `input` has the ring-resident layout: the uploaded form (`D2R_GRASS_RING_RESIDENT=0`)
/// carries the compute's ring texels, which only the bytes name, so the caller hashes them as before.
pub(crate) fn input_identity(input: &[u8], key: [i32; 2], mesh: &MeshDigest) -> Option<[u8; 32]> {
    if (input.len() != RESIDENT_HEAD + HEIGHT_BYTES && input.len() != RESIDENT_HEAD)
        || input.get(..8) != Some(&b"D2GRASS1"[..])
    {
        return None;
    }
    let head = &input[..RESIDENT_HEAD];
    Some(identity_address(
        b"d2rvs/grass-input-identity1209\0",
        &[
            GRASS_INPUT_REVISION.as_bytes(),
            &key[0].to_le_bytes(),
            &key[1].to_le_bytes(),
            &(input.len() as u64).to_le_bytes(),
            &twox_hash::XxHash3_64::oneshot(head).to_le_bytes(),
            &(head.len() as u64).to_le_bytes(),
            &mesh.bytes(),
        ],
    ))
}

/// [`GrassTemplate::tail_identity`] of a template identity and tail length.
fn tail_identity_with(template: &str, tail_len: usize) -> [u8; 32] {
    identity_address(
        b"d2rvs/grass-template-tail1209\0",
        &[GRASS_TEMPLATE_REVISION.as_bytes(), template.as_bytes(), &(tail_len as u64).to_le_bytes()],
    )
}

/// The runtime prefix address of [`GrassTemplate::segmented_runtime_named`]: what decides every
/// prefix byte (`write_prefix`): the label written into it, the template codes (XXH3-64 digest and
/// length, a few KiB) and the mesh digest (the ownership triangles), with the prefix length.
fn prefix_identity_with(input_path: &str, codes: &[u8], mesh: &MeshDigest, prefix_len: usize) -> [u8; 32] {
    identity_address(
        b"d2rvs/grass-runtime-prefix1209\0",
        &[
            GRASS_INPUT_REVISION.as_bytes(),
            input_path.as_bytes(),
            &twox_hash::XxHash3_64::oneshot(codes).to_le_bytes(),
            &(codes.len() as u64).to_le_bytes(),
            &mesh.bytes(),
            &(prefix_len as u64).to_le_bytes(),
        ],
    )
}

/// Shared immutable grass inputs (biome table, runtime template, wind).
pub struct GrassTemplate {
    layer_tables: Vec<u8>,
    /// Environment Detail stored value (2..5) whose biome block `layer_tables` came
    /// from; River of Flame plans ([`Self::with_lava_biomes`]) read their biomes at the same value.
    environment_detail: u8,
    codes: Arc<[u8]>,
    /// Uncompressed runtime grass tail (~53 MiB). For direct CASC templates (`tail_stem` = `Some`),
    /// may be dropped during idle periods and reloaded lazily from CASC on demand.
    tail: Mutex<Option<Arc<[u8]>>>,
    tail_len: usize,
    tail_stem: Option<Arc<str>>,
    wind: Arc<[u8]>,
    /// [`Self::identity`].
    identity: Arc<str>,
    /// The label of the source of `codes`, `tail` and `wind` (see [`direct_parts`],
    /// [`file_parts`]); a River of Flame plan keeps the parts and so the label.
    parts: Arc<str>,
}

impl GrassTemplate {
    /// A stable build
    /// identity of this template's content, formed without reading or hashing its bytes. It changes
    /// whenever the content would: [`GRASS_TEMPLATE_REVISION`], the source of the runtime parts (the
    /// direct CASC builder's biome stem and the game build key, or the identities of the `.d12`
    /// files read), the Environment Detail value and the biome layers. Two templates with equal
    /// identities hold equal bytes; a source that cannot be identified gives a process-unique
    /// identity (starting the parts label with `unique:`).
    pub fn identity(&self) -> &str {
        &self.identity
    }

    fn assemble(layer_tables: Vec<u8>, environment_detail: u8, (codes, tail, wind): Parts, parts: &str, layers: &Value) -> Self {
        Self::assemble_with_stem(layer_tables, environment_detail, (codes, tail, wind), parts, layers, None)
    }

    fn assemble_with_stem(
        layer_tables: Vec<u8>,
        environment_detail: u8,
        (codes, tail, wind): Parts,
        parts: &str,
        layers: &Value,
        tail_stem: Option<Arc<str>>,
    ) -> Self {
        let tail_len = tail.len();
        Self {
            identity: identity_of(parts, environment_detail, layers),
            parts: Arc::from(parts),
            layer_tables,
            environment_detail,
            codes,
            tail: Mutex::new(Some(tail)),
            tail_len,
            tail_stem,
            wind,
        }
    }

    pub(super) fn tail_arc(&self) -> Result<Arc<[u8]>> {
        if let Some(t) = self.tail.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            return Ok(t.clone());
        }
        let stem = self.tail_stem.as_deref().ok_or_else(|| super::WindowError("grass template tail missing".into()))?;
        let (_, tail, _) = direct_biome_grass_parts(stem)
            .ok_or_else(|| super::WindowError(format!("grass template reload unavailable for {stem}")))??;
        let mut g = self.tail.lock().unwrap_or_else(|p| p.into_inner());
        Ok(g.get_or_insert(tail).clone())
    }

    /// Release the ~53 MiB runtime grass tail when window production is idle (direct CASC templates only).
    /// Reloads lazily on demand if another window is produced later.
    pub fn release_idle(&self) -> usize {
        if self.tail_stem.is_none() {
            return 0;
        }
        self.tail
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
            .map_or(0, |t| t.len())
    }

    pub(super) fn runtime_tail_weak(&self) -> Option<Weak<[u8]>> {
        self.tail.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(Arc::downgrade)
    }
    pub(super) fn cache_input_lengths(&self) -> (&[u8], [usize; 3]) {
        (&self.layer_tables, [self.codes.len(), self.tail_len, self.wind.len()])
    }

    /// `biome`: `data/hd/env/biome/act1_outdoors.json`; `material`: folder with
    /// `runtime-grass.d12` and `source-wind.d12`. The grass layers come from the biome block of the process's
    /// Environment Detail ([`crate::model_detail::settings`]), as in the game.
    pub fn load(biome: &Path, material: &Path) -> Result<Self> {
        Self::load_tier(biome, material, crate::model_detail::settings().environment_detail)
    }

    /// Same as [`Self::load`] taking already-read `act1_outdoors.json` bytes (avoids loose disk
    /// mirror extraction when `GameFiles` serves directly from native CASC in memory).
    pub fn load_biome_bytes(biome_bytes: &[u8], material: &Path) -> Result<Self> {
        Self::load_bytes(biome_bytes, material, crate::model_detail::settings().environment_detail)
    }

    /// Load a `GrassTemplate` for any biome `stem` directly from CASC in RAM
    /// (zero `.d12` disk files). Returns `None` when `D2R_GRASS_DIRECT=0` or no direct biome
    /// builder / active `GameFiles` is registered.
    pub fn load_direct_biome(stem: &str, biome_bytes: &[u8]) -> Option<Result<Self>> {
        Self::load_direct_biome_bytes(stem, biome_bytes, crate::model_detail::settings().environment_detail)
    }

    /// [`Self::load_direct_biome`] at an explicit Environment Detail stored value (2..5).
    pub fn load_direct_biome_bytes(stem: &str, biome_bytes: &[u8], environment_detail: u8) -> Option<Result<Self>> {
        let parts = direct_biome_grass_parts(stem)?;
        Some((|| {
            let layers = Self::biome_layers(biome_bytes, environment_detail)?;
            let layer_tables = Self::layer_tables(&layers)?;
            Ok(Self::assemble_with_stem(
                layer_tables,
                environment_detail,
                parts?,
                &direct_parts(Some(stem)),
                &layers,
                Some(Arc::from(stem)),
            ))
        })())
    }

    /// [`Self::load`] at an explicit Environment Detail stored value (2..5).
    ///
    /// perfb envgrass: only `layer_tables` depends on the value. The runtime template parts stay shared
    /// across loads by file identity (PF4/PF3), whatever the value. The cooked stage key hashes `layer_tables`
    /// ([`Self::cache_inputs`]), so a packet cooked from another block (for example a Low or Med packet
    /// written before this selection, which held the Ultra layers) fails its identity check and is cooked again.
    pub(in crate::generation) fn load_tier(biome: &Path, material: &Path, environment_detail: u8) -> Result<Self> {
        Self::load_bytes(&std::fs::read(biome)?, material, environment_detail)
    }

    /// [`Self::load_tier`] from the biome JSON bytes (maps: any biome, read through the producer's source).
    pub(in crate::generation) fn load_bytes(b: &[u8], material: &Path, environment_detail: u8) -> Result<Self> {
        let layers = Self::biome_layers(b, environment_detail)?;
        let layer_tables = Self::layer_tables(&layers)?;
        // When `prep-runtime-grass` was omitted by `D2R_GRASS_DIRECT` and no
        // explicit disk material folder is present, build `(codes, tail, wind)` directly from CASC in RAM.
        if d2r_assets::prepared::get("prep-runtime-grass").is_none()
            && !material.join("runtime-grass.d12").is_file()
        {
            if let Some(direct) = direct_grass_parts() {
                return Ok(Self::assemble_with_stem(
                    layer_tables,
                    environment_detail,
                    direct?,
                    &direct_parts(None),
                    &layers,
                    Some(Arc::from("act1_outdoors")),
                ));
            }
        }
        // The file identities also name the parts ([`Self::identity`]).
        let ids = template_files(material);
        // perfb PF4: same files (path, length, modification time) as a live template -> share its parts.
        let files = if template_share_on() { ids.clone() } else { None };
        let lead = match files.as_ref().map(claim) {
            Some(Claim::Lead(lead)) => Some(lead),
            None => None,
            Some(Claim::Shared((codes, tail, wind))) => {
                eprintln!(
                    "grass template: reused the live runtime template ({:.1} MiB tail, {} B codes, {} B wind) for {} (perfb PF4; D2R_GRASS_TEMPLATE_SHARE=0 reads it again)",
                    tail.len() as f64 / (1u64 << 20) as f64, codes.len(), wind.len(), material.display());
                let parts = file_parts(ids.as_ref());
                return Ok(Self::assemble(layer_tables, environment_detail, (codes, tail, wind), &parts, &layers));
            }
        };
        // A read error below drops `lead` unpublished: waiting loads of these files retry.
        let meta = decompress_runtime_grass(std::fs::read(material.join("runtime-grass.d12"))?)?;
        let rd = |at: usize| -> Result<usize> {
            meta.get(at..at + 4)
                .map(|s| u32::from_le_bytes(s.try_into().unwrap()) as usize)
                .ok_or_else(|| super::WindowError("runtime template".into()))
        };
        if meta.get(..8) != Some(b"D2GRRUN1") {
            return err("runtime template magic");
        }
        let mut a = 8;
        a += 4 + rd(a)?;
        let start = a;
        for _ in 0..2 {
            a += 4 + rd(a)?;
        }
        let codes = meta.get(start..a).ok_or_else(|| super::WindowError("runtime codes".into()))?.to_vec();
        a += 4 + rd(a)? * 24;
        let tail: Arc<[u8]> = Arc::from(meta.get(a..).ok_or_else(|| super::WindowError("runtime tail".into()))?);
        drop(meta);
        let wind: Arc<[u8]> = std::fs::read(material.join("source-wind.d12"))?.into();
        let codes: Arc<[u8]> = codes.into();
        // Register only when the files did not change while they were read.
        let after = template_files(material);
        if let Some(lead) = lead.filter(|_| after == files) {
            lead.publish((&codes, &tail, &wind));
        }
        // Files that changed while read name no stable content.
        let parts = file_parts(ids.as_ref().filter(|_| after == ids));
        Ok(Self::assemble(layer_tables, environment_detail, (codes, tail, wind), &parts, &layers))
    }

    /// The grass layers of the biome block an Environment Detail stored value selects (`terrainDataLow`, `Med`,
    /// `High`, `Ultra` for 2..5; cleanup OP3, STATIC). Ultra when that block is missing or has another layer
    /// count ([`d2r_quality::terrain::layers`]). Also the selector of the example-only
    /// `instance_generation::InstancedGrassTemplate`, so diagnostic output reads the same block as Play and Bestiary.
    pub(super) fn biome_layers(bytes: &[u8], environment_detail: u8) -> Result<Value> {
        let mut biome: Value = serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))?;
        d2r_quality::terrain::take_layers(&mut biome, environment_detail)
            // The same 10 layers as terrain CB4 and the arrays.
            .map(|(_, layers)| crate::captured_inputs::capped_layers(&layers).into_owned())
            .ok_or_else(|| super::WindowError("missing terrain layers".into()))
    }

    pub(super) fn layer_tables(layers: &Value) -> Result<Vec<u8>> {
        let tables = crate::grass::tables(layers, [0, 0])
            .map_err(|e| super::WindowError(e.to_string()))?;
        if tables.len() != CONSTANT_BYTES {
            return err("grass constant size");
        }
        Ok(tables)
    }

    pub(in crate::generation) fn with_lava_biomes(&self, lava: &[u8], bridge: Option<&[u8]>) -> Result<Option<Self>> {
        let layers = Self::biome_layers(lava, self.environment_detail)?;
        let layer_tables = Self::layer_tables(&layers)?;
        if let Some(bridge) = bridge {
            // Bridge1 and Bridge4 name act4_diab. A single frame table can serve the
            // plan when every grass row addressable by that biome is identical.
            let other = Self::biome_layers(bridge, self.environment_detail)?;
            let other_tables = Self::layer_tables(&other)?;
            let count = other.as_array().unwrap().len();
            let first = 928 + 400 + 2920 * 16;
            let rows = first..first + count * 15 * 16;
            if count > layers.as_array().unwrap().len() || layer_tables[rows.clone()] != other_tables[rows] {
                return Ok(None);
            }
        }
        let tail = self.tail_arc()?;
        Ok(Some(Self::assemble_with_stem(
            layer_tables,
            self.environment_detail,
            (self.codes.clone(), tail, self.wind.clone()),
            &self.parts,
            &layers,
            self.tail_stem.clone(),
        )))
    }

    pub fn wind(&self) -> &[u8] {
        &self.wind
    }

    /// `tables(layers, [x*10, z*10], 180, 2304)`; window rows recomputed for any
    /// signed key over the shared layer table.
    pub fn constants(&self, key: [i32; 2]) -> Vec<u8> {
        self.constants_for(key, false)
    }

    /// [`Self::constants`]; with `ring_resident` CB10[3].zw is the ring origin
    /// `(key - key mod 18) * 10` instead of the window origin (bank_template A5): the original CS reads
    /// t35/t36 toroidally relative to CB10[3].zw (t36 `ld` at `frc((p - CB10[3].zw) / 180)`, the
    /// `sample_l` reads through s0 = WRAP), so the resident ring is then read unpermuted.
    /// CB10[47].zw (t41) stays the window origin.
    pub fn constants_for(&self, key: [i32; 2], ring_resident: bool) -> Vec<u8> {
        let mut c = self.layer_tables.clone();
        let put = |c: &mut Vec<u8>, base: usize, row: usize, v: &[f64]| {
            for (col, x) in v.iter().enumerate() {
                let at = base + (row * 4 + col) * 4;
                c[at..at + 4].copy_from_slice(&(*x as f32).to_le_bytes());
            }
        };
        let (ox, oz) = (key[0] as f64 * 10.0, key[1] as f64 * 10.0);
        let (cx, cz) = (ox + 90.0, oz + 90.0);
        put(&mut c, C10, 1, &[cx, 20.0, cz]);
        let (rx, rz) = if ring_resident {
            // grassref GR1: the anchored ring origin (game_ring).
            let b = crate::generation::game_ring::ring_base(key);
            (b[0] as f64 * 10.0, b[1] as f64 * 10.0)
        } else {
            (ox, oz)
        };
        put(&mut c, C10, 3, &[0.0, 0.0, rx, rz]);
        put(&mut c, C10, 47, &[0.0, 0.0, ox, oz]);
        // CB10[13].x (an integer, `itof` in the CS): the ring extent the grass and Clutter `ld t36` scale the uv by.
        let at = C10 + 13 * 16;
        c[at..at + 4].copy_from_slice(&(crate::generation::terrain_cache::ring_texels() as i32).to_le_bytes());
        put(&mut c, C3, 24, &[-2.0 * cx / 180.0, -2.0 * cz / 180.0, 0.5, 1.0]);
        put(&mut c, C2, 3, &[0.0, 0.0, cx, cz]);
        c
    }

    /// `grass-height-X-Z/input.d12` (D2GRASS1), written in place into the shared bytes the
    /// window holds (bank_template: exact size, no copy of a `Vec` into an `Arc`).
    pub fn input(&self, key: [i32; 2], terrain: &WindowTerrain, ring: &RingOutputs) -> Result<Arc<[u8]>> {
        self.input_form_with(key, terrain, ring, ring_resident(), height_resident())
    }

    /// [`Self::input`] in a chosen form. `ring_resident`: t35/t36 keep their headers (ring extent)
    /// with 0 texel bytes; the viewer binds the window's resident terrain ring instead
    /// and CB10[3].zw is the ring origin ([`Self::constants_for`]).
    pub fn input_form(&self, key: [i32; 2], terrain: &WindowTerrain, ring: &RingOutputs, ring_resident: bool) -> Result<Arc<[u8]>> {
        self.input_form_with(key, terrain, ring, ring_resident, false)
    }

    /// [`Self::input_form`] with optional `height_resident`: when true, t41 keeps its header
    /// with 0 texel bytes (skipping the 20.25 MiB CPU height rasterization because the GPU height
    /// pass provides t41).
    pub fn input_form_with(
        &self,
        key: [i32; 2],
        terrain: &WindowTerrain,
        ring: &RingOutputs,
        ring_resident: bool,
        height_resident: bool,
    ) -> Result<Arc<[u8]>> {
        if ring.resident.is_some() && !ring_resident {
            return err("b3ring: a GPU-resident terrain ring needs the ring-resident grass form (D2R_GRASS_RING_RESIDENT=0 is refused)");
        }
        // t35/t36 carry the ring in its own texel form (RGBA8 UNORM like the game, or the old
        // RGBA32F); t41 is R32Float, 4 B/texel (only .r is read) or 0 B when height-resident.
        let texel = ring.format.texel_bytes();
        let Some(rn) = ring.u4.get(8..12).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize) else {
            return err("ring output header");
        };
        let ring_bytes = if ring_resident { 0 } else { rn * rn * texel };
        let height_bytes = if height_resident { 0 } else { HEIGHT_BYTES };
        let bytes_len = 20 + CONSTANT_BYTES + 4 + 40 + 2 * (24 + ring_bytes) + 24 + height_bytes;
        // Zeroed: the height raster leaves no gaps, the zeroing is only the safe initialiser.
        // SAFETY: an all-zero byte slice is initialised `[u8]`.
        let mut bytes = unsafe { Arc::<[u8]>::new_zeroed_slice(bytes_len).assume_init() };
        let mut out = Cursor { b: Arc::get_mut(&mut bytes).expect("new allocation is unique"), at: 0 };
        out.extend_from_slice(b"D2GRASS1");
        for v in [GRID, GRID, GRID * GRID] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&self.constants_for(key, ring_resident));
        out.extend_from_slice(&4u32.to_le_bytes());
        let head = |out: &mut Cursor, v: [u32; 6]| v.iter().for_each(|x| out.extend_from_slice(&x.to_le_bytes()));
        head(&mut out, [10, 1, 1, 1, 1, 16]);
        out.extend_from_slice(&[0; 16]);
        let ring_phase = crate::generation::game_ring::ring_phase(key).map(|p| p as usize * (rn / 18));
        for (slot, raw) in [(35, &ring.u4), (36, &ring.u5)] {
            head(&mut out, [slot, rn as u32, rn as u32, 1, 0, ring_bytes as u32]);
            if ring_resident {
                continue;
            }
            let data = &raw[16..];
            let row = rn * texel;
            for y in 0..rn {
                let src = ((y + ring_phase[1]) % rn) * row;
                let split = ring_phase[0] * texel;
                out.extend_from_slice(&data[src + split..src + row]);
                out.extend_from_slice(&data[src..src + split]);
            }
        }
        head(&mut out, [41, N as u32, N as u32, 1, 0, height_bytes as u32]);
        if !height_resident {
            height_texture(out.take(HEIGHT_BYTES), terrain, [key[0] as f64 * 10.0, key[1] as f64 * 10.0]);
        }
        if out.at != bytes_len {
            return err(format!("grass input wrote {} of {bytes_len} bytes", out.at));
        }
        Ok(bytes)
    }

    /// `grass-height-X-Z/runtime-grass.d12` (D2GRRUN1) with `input_path` as the
    /// host path string of the matching `input.d12`.
    pub fn runtime(&self, terrain: &WindowTerrain, input_path: &str) -> Vec<u8> {
        let tail = self.tail_arc().expect("grass template tail");
        let mut out = Vec::with_capacity(self.prefix_len(terrain, input_path) + tail.len());
        self.write_prefix(terrain, input_path, &mut out);
        out.extend_from_slice(&tail);
        out
    }

    /// Original window prefix and the same immutable template tail used by the pinned writer.
    pub(in crate::generation) fn segmented_runtime(&self, terrain: &WindowTerrain, input_path: &str) -> Result<crate::generation::stream_source::GrassRuntimePacket> {
        let mut prefix = Vec::with_capacity(self.prefix_len(terrain, input_path));
        self.write_prefix(terrain, input_path, &mut prefix);
        let tail = self.tail_arc()?;
        crate::generation::stream_source::GrassRuntimePacket::segmented(prefix.into(), tail)
            .map_err(|error| super::WindowError(error.to_string()))
    }

    /// The content address the runtime producer gives the template tail
    /// (the ~53 MiB blade atlas and the rest of D2GRRUN1 after the window prefix), formed from
    /// [`Self::identity`] (equal identities hold equal bytes) and the tail length instead of
    /// hashing the tail once per template per process (`snapshot.rs` `memoized_suffix_sha`).
    pub(crate) fn tail_identity(&self) -> [u8; 32] {
        tail_identity_with(&self.identity, self.tail_len)
    }

    /// [`Self::segmented_runtime`] for the runtime window producer: the packet is admitted with
    /// identity addresses for both spans (`GrassRuntimePacket::segmented_hashed`), so neither the
    /// window prefix (label, codes, the terrain's ownership triangles) nor the template tail is hashed
    /// with SHA-256.
    /// `mesh` must be [`MeshDigest::of`] this `terrain`. With `D2R_GRASS_COMPOSITE_SHA=0`
    /// (whole-stream SHA-256 identities) this is [`Self::segmented_runtime`].
    pub(in crate::generation) fn segmented_runtime_named(
        &self,
        terrain: &WindowTerrain,
        input_path: &str,
        mesh: &MeshDigest,
    ) -> Result<crate::generation::stream_source::GrassRuntimePacket> {
        if !crate::snapshot::Snapshot::grass_composite_sha_on() {
            return self.segmented_runtime(terrain, input_path);
        }
        let mut prefix = Vec::with_capacity(self.prefix_len(terrain, input_path));
        self.write_prefix(terrain, input_path, &mut prefix);
        let prefix_id = prefix_identity_with(input_path, &self.codes, mesh, prefix.len());
        let tail = self.tail_arc()?;
        crate::generation::stream_source::GrassRuntimePacket::segmented_hashed(prefix.into(), tail, prefix_id, self.tail_identity())
            .map_err(|error| super::WindowError(error.to_string()))
    }

    fn prefix_len(&self, terrain: &WindowTerrain, input_path: &str) -> usize {
        16 + input_path.len() + self.codes.len() + terrain.indices.len() / 3 * 24
    }

    fn write_prefix(&self, terrain: &WindowTerrain, input_path: &str, out: &mut Vec<u8>) {
        let tri = terrain.indices.len() / 3;
        out.extend_from_slice(b"D2GRRUN1");
        out.extend_from_slice(&(input_path.len() as u32).to_le_bytes());
        out.extend_from_slice(input_path.as_bytes());
        out.extend_from_slice(&self.codes);
        out.extend_from_slice(&(tri as u32).to_le_bytes());
        for t in terrain.indices.chunks_exact(3) {
            for &i in t {
                let v = terrain.vertices[i as usize];
                out.extend_from_slice(&v[0].to_le_bytes());
                out.extend_from_slice(&v[2].to_le_bytes());
            }
        }
    }
}

/// bank_template A5: window grass inputs are ring-resident by default (t35/t36 with no texels,
/// CB10[3].zw = ring origin); `D2R_GRASS_RING_RESIDENT=0` keeps the old uploaded form (t35/t36
/// texels permuted to the window origin, CB10[3].zw = window origin).
///
/// Ring-resident inputs reduce grass memory from ~60 to ~20 MB per window.
///
/// - The game's frame constant buffer stores the terrain ring origin as
///   CB10[3].zw = (origin - phase) * 10, with physical = wrap18(phase + local).
///   This equals `(key - key mod 18) * 10`
///   while the game's ring has not been reset since start (reset origin 0).
/// - A move of more than 324 cells resets the game's ring (origin = desired, phase 0); after it the
///   game's value is (R + 18 * floor((key - R) / 18)) * 10. grassref GR1: R is the session ring
///   anchor of game_ring (the viewer's start, like a game join; 0 when unset or
///   `D2R_RING_ANCHOR=0`); later resets inside a session are not modelled.
/// - The two forms differ in 1-11 of ~400k placement records per window (grass GPU and WARP
///   A/B; WARP binding control with the same CBs EQUAL; test a5ring_origin_ab): HYPOTHESIS
///   float rounding of the origin in `frc((p - CB10[3].zw) / 180)`, not a phase error.
/// - CB10[47].zw (t41 origin, key * 10 here) is UNRESOLVED against the game (grass open).
fn ring_resident() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| ring_resident_mode(std::env::var("D2R_GRASS_RING_RESIDENT").ok().as_deref()))
}
/// `D2R_GRASS_RING_RESIDENT` value -> ring-resident form: ON unless the value is `0`.
fn ring_resident_mode(v: Option<&str>) -> bool {
    v != Some("0")
}

/// Height-resident grass inputs omit the 20.25 MiB CPU t41 height raster when the GPU height
/// pass is active (frame grass mode or `D2R_GRASS_HEIGHT_PASS=1`), unless disabled with
/// `D2R_GRASS_HEIGHT_RESIDENT=0` or `D2R_GRASS_RING_RESIDENT=0`.
fn height_resident() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        height_resident_mode(
            ring_resident(),
            std::env::var("D2R_GRASS_FRAME").ok().as_deref(),
            std::env::var("D2R_GRASS_HEIGHT_PASS").ok().as_deref(),
            std::env::var("D2R_GRASS_HEIGHT_RESIDENT").ok().as_deref(),
        )
    })
}

fn height_resident_mode(ring: bool, frame: Option<&str>, pass: Option<&str>, opt: Option<&str>) -> bool {
    if !ring || opt.is_some_and(|v| v.trim() == "0") {
        return false;
    }
    pass.is_some_and(|v| v.trim() == "1") || frame.map_or(true, |v| v.trim() != "0")
}

#[cfg(test)]
mod ring_resident_default_tests {
    /// ring-resident is the default; only `D2R_GRASS_RING_RESIDENT=0` turns it off.
    #[test]
    fn ring_resident_default_on() {
        assert!(super::ring_resident_mode(None));
        assert!(super::ring_resident_mode(Some("1")));
        assert!(!super::ring_resident_mode(Some("0")));
        assert!(super::height_resident_mode(true, None, None, None));
        assert!(!super::height_resident_mode(false, None, None, None));
        assert!(!super::height_resident_mode(true, Some("0"), None, None));
        assert!(super::height_resident_mode(true, Some("0"), Some("1"), None));
        assert!(!super::height_resident_mode(true, None, None, Some("0")));
    }
}

/// bank_template A5: the from_window_sources form of a D2GRASS1 grass input, for byte comparisons with the
/// prepared region-5 files: an R32Float t41 (4 B/texel) is re-expanded to RGBA32F texels
/// `(x, 0, 0, 0)` exactly as the old producer wrote them; every other byte is copied.
pub fn legacy_grass_input(b: &[u8]) -> Result<Vec<u8>> {
    let u = |at: usize| -> Result<u32> {
        b.get(at..at + 4).map(|s| u32::from_le_bytes(s.try_into().unwrap())).ok_or_else(|| super::WindowError("truncated grass input".into()))
    };
    if b.get(..8) != Some(b"D2GRASS1") {
        return err("grass input magic");
    }
    let mut at = 20 + CONSTANT_BYTES;
    if u(at)? != 4 {
        return err("grass input texture count");
    }
    at += 4;
    let mut out = b.get(..at).ok_or_else(|| super::WindowError("truncated grass input".into()))?.to_vec();
    for _ in 0..4 {
        let (slot, texels, bytes) = (u(at)?, u64::from(u(at + 4)?) * u64::from(u(at + 8)?) * u64::from(u(at + 12)?), u(at + 20)? as usize);
        let data = b.get(at + 24..at + 24 + bytes).ok_or_else(|| super::WindowError("truncated grass input".into()))?;
        if slot == 41 && bytes as u64 == texels * 4 {
            out.extend_from_slice(&b[at..at + 20]);
            out.extend_from_slice(&((bytes * 4) as u32).to_le_bytes());
            for c in data.chunks_exact(4) {
                out.extend_from_slice(c);
                out.extend_from_slice(&[0; 12]);
            }
        } else {
            out.extend_from_slice(&b[at..at + 24 + bytes]);
        }
        at += 24 + bytes;
    }
    if at != b.len() {
        return err("trailing grass input bytes");
    }
    Ok(out)
}

/// bank_template: sequential writer over the exact-size grass input.
struct Cursor<'a> {
    b: &'a mut [u8],
    at: usize,
}
impl Cursor<'_> {
    fn extend_from_slice(&mut self, s: &[u8]) {
        self.take(s.len()).copy_from_slice(s);
    }
    /// The next `n` bytes (still zero), consumed.
    fn take(&mut self, n: usize) -> &mut [u8] {
        let at = self.at;
        self.at += n;
        &mut self.b[at..at + n]
    }
}

/// Height raster (prepare_height15 under NumPy 2 scalar promotion, as in
/// `crate::grass_height`): f32 determinant and texel range, f64 barycentrics.
/// `out`: the R32Float texture's `HEIGHT_BYTES`.
fn height_texture(out: &mut [u8], terrain: &WindowTerrain, origin: [f64; 2]) {
    let mut heights = vec![f32::NEG_INFINITY; N * N];
    let step = 180f64 / N as f64;
    for ix in terrain.indices.chunks_exact(3) {
        let t = [terrain.vertices[ix[0] as usize], terrain.vertices[ix[1] as usize], terrain.vertices[ix[2] as usize]];
        let x = [t[0][0], t[1][0], t[2][0]];
        let z = [t[0][2], t[1][2], t[2][2]];
        let det = (z[1] - z[2]) * (x[0] - x[2]) + (x[2] - x[1]) * (z[0] - z[2]);
        if det.abs() < 1e-8 {
            continue;
        }
        let range = |v: [f32; 3], o: f64| {
            let lo = v.into_iter().fold(f32::INFINITY, f32::min);
            let hi = v.into_iter().fold(f32::NEG_INFINITY, f32::max);
            let low = (((lo - o as f32) / step as f32 - 0.5f32).ceil() as i64).max(0).min(N as i64) as usize;
            let high = ((((hi - o as f32) / step as f32 - 0.5f32).floor() as i64).saturating_add(1))
                .max(0)
                .min(N as i64) as usize;
            (low, high)
        };
        let (x0, x1) = range(x, origin[0]);
        let (z0, z1) = range(z, origin[1]);
        let (dz12, dx21, dz20, dx02) = ((z[1] - z[2]) as f64, (x[2] - x[1]) as f64, (z[2] - z[0]) as f64, (x[0] - x[2]) as f64);
        let det = det as f64;
        for row in z0..z1 {
            let zz = origin[1] + (row as f64 + 0.5) * step;
            for col in x0..x1 {
                let xx = origin[0] + (col as f64 + 0.5) * step;
                let a = (dz12 * (xx - x[2] as f64) + dx21 * (zz - z[2] as f64)) / det;
                let c = (dz20 * (xx - x[2] as f64) + dx02 * (zz - z[2] as f64)) / det;
                let d = 1. - a - c;
                if a >= -1e-6 && c >= -1e-6 && d >= -1e-6 {
                    let yy = a * t[0][1] as f64 + c * t[1][1] as f64 + d * t[2][1] as f64;
                    let h = &mut heights[row * N + col];
                    let old = *h as f64;
                    *h = if old > yy { old as f32 } else { yy as f32 };
                }
            }
        }
    }
    debug_assert_eq!(out.len(), HEIGHT_BYTES);
    for (i, h) in heights.iter().enumerate() {
        let v = if h.is_finite() { *h } else { 0.0 };
        let packed = (512f32 - v) / 4096f32;
        out[i * 4..i * 4 + 4].copy_from_slice(&packed.to_le_bytes());
    }
}

#[cfg(test)]
mod segmented_packet_tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn libzstd_runtime_grass_still_decodes() {
        use crate::terrain_packet::tests::{LIBZSTD_L5, libzstd_sample};
        let plain = libzstd_sample(2048);
        assert_eq!(decompress_runtime_grass(LIBZSTD_L5.to_vec()).unwrap(), plain);
        // Written by structured-zstd at the runtime-grass level, read back by the same reader.
        let ours = structured_zstd::encoding::compress_slice_to_vec(&plain, structured_zstd::encoding::CompressionLevel::from_level(5));
        assert_eq!(decompress_runtime_grass(ours).unwrap(), plain);
        // Legacy uncompressed files pass through; a truncated frame is an error (deps 1209: the
        // content checksum is not checked, so only structural damage is detected).
        assert_eq!(decompress_runtime_grass(plain.clone()).unwrap(), plain);
        let mut bad = LIBZSTD_L5.to_vec();
        bad.truncate(bad.len() - 9);
        assert!(decompress_runtime_grass(bad).is_err());
    }

    fn check_packet(grass: &GrassTemplate, terrain: &WindowTerrain, label: &str, expected: &[u8]) {
        let packet = grass.segmented_runtime(terrain, label).unwrap();
        assert_eq!(packet.len(), expected.len());
        assert_eq!(packet.sha256(), <[u8; 32]>::from(Sha256::digest(expected)));
        assert_eq!(packet.input_label().unwrap(), label);
        let mut offset = 0;
        for chunk in packet.chunks() {
            assert!(chunk == &expected[offset..offset + chunk.len()], "packet bytes differ at span {offset}");
            offset += chunk.len();
        }
        assert_eq!(offset, expected.len());
        assert!(std::ptr::eq(packet.chunks().last().unwrap(), grass.tail_arc().unwrap().as_ref()));
    }

    #[test]
    fn source_packets_keep_bytes_hashes_and_share_the_template_tail() {
        let grass = GrassTemplate {
            layer_tables: vec![], environment_detail: 5, codes: vec![1, 2, 3, 4].into(), tail: Mutex::new(Some(vec![42; 8192].into())), tail_len: 8192, tail_stem: None, wind: Arc::default(),
            identity: Arc::from("test"), parts: Arc::from("test"),
        };
        let terrain = WindowTerrain {
            vertices: vec![[1., 4., -2., 0., 0., 0., 0.], [-3., 2., 1., 0., 0., 0., 0.], [0., 9., 7., 0., 0., 0., 0.]],
            indices: vec![2, 0, 1, 1, 0, 2],
        };
        for window in [&WindowTerrain::default(), &terrain] {
            for label in ["", "generated://sha256/0123456789", "original-input.d12"] {
                let legacy = crate::generation::window_producer::relabel_runtime_grass(&grass.runtime(window, ""), label).unwrap();
                check_packet(&grass, window, label, &legacy);
            }
        }
    }

    /// The retained from_window_sources packets: each original rebuilt from its own section fields and triangles
    /// equals the independent, full-file oracle.
    #[test]
    #[ignore = "reads the retained region-5 runtime grass packets outside git (D2R_WINDOW_FIXTURE_ROOT)"]
    fn retained_runtime_grass_packets_rebuild_from_their_sections() {
        let root = std::env::var_os("D2R_WINDOW_FIXTURE_ROOT").expect("D2R_WINDOW_FIXTURE_ROOT: the checkout holding the retained packets");
        let dir = Path::new(&root).join("artifacts/blood-moor-endless151/pipeline17/region-5/terrain");
        let mut checked = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path().join("runtime-grass.d12");
            if !path.is_file() { continue; }
            let original = std::fs::read(&path).unwrap();
            let word = |at: usize| u32::from_le_bytes(original[at..at + 4].try_into().unwrap()) as usize;
            assert_eq!(&original[..8], b"D2GRRUN1");
            let codes_start = 12 + word(8);
            let path_label = std::str::from_utf8(&original[12..codes_start]).unwrap();
            let mut at = codes_start;
            for _ in 0..2 { at += 4 + word(at); }
            let codes = original[codes_start..at].to_vec();
            let triangles = word(at);
            at += 4;
            let mut terrain = WindowTerrain::default();
            for pair in original[at..at + triangles * 24].chunks_exact(8) {
                let x = f32::from_le_bytes(pair[..4].try_into().unwrap());
                let z = f32::from_le_bytes(pair[4..].try_into().unwrap());
                terrain.indices.push(terrain.vertices.len() as u32);
                terrain.vertices.push([x, 0., z, 0., 0., 0., 0.]);
            }
            let raw_tail: Arc<[u8]> = Arc::from(&original[at + triangles * 24..]);
            let tail_len = raw_tail.len();
            let template = GrassTemplate { codes: codes.into(), tail: Mutex::new(Some(raw_tail)), tail_len, tail_stem: None, layer_tables: vec![], environment_detail: 5, wind: Arc::default(), identity: Arc::from("test"), parts: Arc::from("test") };
            check_packet(&template, &terrain, path_label, &original);
            checked += 1;
        }
        assert!(checked > 0, "no original runtime grass packets");
        eprintln!("Compared {checked} complete pipeline17 runtime grass packets");
    }

    /// perfb PF4: a second load of the same files shares the live template's parts; a changed
    /// file is read again; a load after every holder is gone reads the files again.
    #[test]
    fn loads_of_the_same_files_share_the_live_template_parts() {
        let dir = std::env::temp_dir().join(format!("perfb-grass-share-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let biome = dir.join("biome.json");
        std::fs::write(&biome, br#"{"terrainDataUltra":{"terrainLayers":[{"GrassDensity":0,"GrassWidthScale":{"x":1}}]}}"#).unwrap();
        let runtime = |tail: &[u8]| {
            let mut v = b"D2GRRUN1".to_vec();
            for section in [&b"path"[..], &[1, 2][..], &[3, 4, 5][..]] {
                v.extend_from_slice(&(section.len() as u32).to_le_bytes());
                v.extend_from_slice(section);
            }
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(tail);
            v
        };
        std::fs::write(dir.join("runtime-grass.d12"), runtime(&[7; 64])).unwrap();
        std::fs::write(dir.join("source-wind.d12"), [9u8; 16]).unwrap();
        let first = GrassTemplate::load(&biome, &dir).unwrap();
        let first_tail = first.tail_arc().unwrap();
        assert_eq!(&first_tail[..], &[7; 64][..]);
        assert_eq!(&first.codes[..], &[2, 0, 0, 0, 1, 2, 3, 0, 0, 0, 3, 4, 5][..]);
        let second = GrassTemplate::load(&biome, &dir).unwrap();
        let second_tail = second.tail_arc().unwrap();
        assert!(Arc::ptr_eq(&first_tail, &second_tail) && Arc::ptr_eq(&first.codes, &second.codes) && Arc::ptr_eq(&first.wind, &second.wind));
        assert_eq!(first.layer_tables, second.layer_tables);

        std::fs::write(dir.join("runtime-grass.d12"), runtime(&[8; 80])).unwrap();
        let changed = GrassTemplate::load(&biome, &dir).unwrap();
        let changed_tail = changed.tail_arc().unwrap();
        assert!(!Arc::ptr_eq(&first_tail, &changed_tail));
        assert_eq!(&changed_tail[..], &[8; 80][..]);

        let tail = Arc::downgrade(&changed_tail);
        drop((first_tail, second_tail, changed_tail, first, second, changed));
        assert!(tail.upgrade().is_none(), "the registry holds no strong reference");
        let again = GrassTemplate::load(&biome, &dir).unwrap();
        assert_eq!(&again.tail_arc().unwrap()[..], &[8; 80][..]);
        drop(again);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// perfb PF3: simultaneous first loads of the same files read them once and share one copy.
    #[test]
    fn simultaneous_loads_of_the_same_files_share_one_copy() {
        let dir = std::env::temp_dir().join(format!("perfb-grass-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let biome = dir.join("biome.json");
        std::fs::write(&biome, br#"{"terrainDataUltra":{"terrainLayers":[{"GrassDensity":0,"GrassWidthScale":{"x":1}}]}}"#).unwrap();
        let mut runtime = b"D2GRRUN1".to_vec();
        for section in [&b"path"[..], &[1][..], &[2][..]] {
            runtime.extend_from_slice(&(section.len() as u32).to_le_bytes());
            runtime.extend_from_slice(section);
        }
        runtime.extend_from_slice(&0u32.to_le_bytes());
        runtime.extend(std::iter::repeat_n(5u8, 4 << 20));
        std::fs::write(dir.join("runtime-grass.d12"), &runtime).unwrap();
        std::fs::write(dir.join("source-wind.d12"), [9u8; 16]).unwrap();
        let start = Arc::new(std::sync::Barrier::new(8));
        let loads: Vec<_> = (0..8)
            .map(|_| {
                let (start, biome, dir) = (start.clone(), biome.clone(), dir.clone());
                std::thread::spawn(move || {
                    start.wait();
                    GrassTemplate::load(&biome, &dir).unwrap()
                })
            })
            .collect();
        let loaded: Vec<GrassTemplate> = loads.into_iter().map(|t| t.join().unwrap()).collect();
        let tail0 = loaded[0].tail_arc().unwrap();
        assert_eq!(tail0.len(), 4 << 20);
        assert!(loaded.iter().all(|g| Arc::ptr_eq(&g.tail_arc().unwrap(), &tail0) && Arc::ptr_eq(&g.codes, &loaded[0].codes)));
        drop(tail0);
        drop(loaded);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// perfb PF3: a waiter blocks only on its own identity, retries after an unpublished
    /// (failed) read, shares a published one, and nothing outlives the last user.
    #[test]
    fn coalesced_claims_wait_retry_and_keep_identities_independent() {
        let id = |name: &str| -> [FileId; 2] {
            let path = PathBuf::from(format!("perfb-claim-test-{}-{name}", std::process::id()));
            [(path.clone(), 1, SystemTime::UNIX_EPOCH), (path, 2, SystemTime::UNIX_EPOCH)]
        };
        let (a, b) = (id("a"), id("b"));
        let Claim::Lead(first) = claim(&a) else { panic!("the first claim must read") };
        let (tx, rx) = std::sync::mpsc::channel();
        let waiter = {
            let a = a.clone();
            std::thread::spawn(move || {
                let Claim::Lead(retry) = claim(&a) else { panic!("a failed read must hand the read on") };
                tx.send(()).unwrap();
                let parts: Parts = (Arc::from(&[1u8][..]), Arc::from(&[2u8][..]), Arc::from(&[3u8][..]));
                retry.publish((&parts.0, &parts.1, &parts.2));
                parts
            })
        };
        assert!(rx.recv_timeout(std::time::Duration::from_millis(200)).is_err(), "the waiter must wait for the reading load");
        let Claim::Lead(other) = claim(&b) else { panic!("another identity must not wait") };
        drop(other);
        drop(first); // unpublished, like a read error
        rx.recv_timeout(std::time::Duration::from_secs(10)).expect("the waiter retries the read");
        let parts = waiter.join().unwrap();
        let Claim::Shared(shared) = claim(&a) else { panic!("published parts must be shared") };
        assert!(Arc::ptr_eq(&shared.1, &parts.1));
        let tail = Arc::downgrade(&parts.1);
        drop((shared, parts));
        assert!(tail.upgrade().is_none(), "the registry keeps no strong reference");
        let Claim::Lead(again) = claim(&a) else { panic!("after the last user the files are read again") };
        drop(again);
        assert!(!registry().iter().any(|e| e.files == a || e.files == b));
    }

    #[test]
    fn shared_plan_grass_checks_every_bridge_layer() {
        let template = GrassTemplate {
            layer_tables: vec![], environment_detail: 5, codes: Arc::default(), tail: Mutex::new(Some(Arc::default())), tail_len: 0, tail_stem: None, wind: Arc::default(),
            identity: Arc::from("test"), parts: Arc::from("files:a|1|2;"),
        };
        let lava = br#"{"terrainDataUltra":{"terrainLayers":[{"GrassDensity":0,"GrassWidthScale":{"x":1}},{"GrassDensity":0}]}}"#;
        let compatible = br#"{"terrainDataUltra":{"terrainLayers":[{"GrassDensity":0,"GrassWidthScale":{"x":1}}]}}"#;
        let different = br#"{"terrainDataUltra":{"terrainLayers":[{"GrassDensity":0,"GrassWidthScale":{"x":2}}]}}"#;
        assert!(template.with_lava_biomes(lava, Some(compatible)).unwrap().is_some());
        assert!(template.with_lava_biomes(lava, Some(different)).unwrap().is_none());
        assert!(template.with_lava_biomes(compatible, Some(lava)).unwrap().is_none());
    }

    /// perfb envgrass (CPU, compile-only here): each Environment Detail value reads its own biome block,
    /// and the cooked stage key input (`cache_inputs()[0]`) separates the tiers.
    /// - Low and Med layer tables differ from Ultra, so a Low or Med packet cooked before the selection (Ultra
    ///   layers under the Low or Med key) fails its identity check after the upgrade and cannot replay Ultra
    ///   densities.
    /// - Low, Med and Ultra differ from each other. High equals Ultra when its block holds the same values
    ///   (the installed data, cleanup census); its stage path and key still carry its own value.
    /// - The runtime template parts stay shared across tiers (PF4), and River of Flame plans keep the tier.
    #[test]
    fn environment_detail_selects_the_grass_block_and_separates_cache_inputs() {
        let dir = std::env::temp_dir().join(format!("perfb-grass-tier-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let biome = dir.join("biome.json");
        let block = |a: f32, b: f32| format!(r#"{{"terrainLayers":[{{"GrassDensity":{a},"GrassWidthScale":{{"x":1}}}},{{"GrassDensity":{b}}}]}}"#);
        std::fs::write(&biome, format!(r#"{{"terrainDataLow":{},"terrainDataMed":{},"terrainDataHigh":{},"terrainDataUltra":{}}}"#,
            block(0.0, 0.0), block(0.5, 0.5), block(0.7, 0.65), block(0.7, 0.65))).unwrap();
        let mut runtime = b"D2GRRUN1".to_vec();
        for section in [&b"path"[..], &[1][..], &[2][..]] {
            runtime.extend_from_slice(&(section.len() as u32).to_le_bytes());
            runtime.extend_from_slice(section);
        }
        runtime.extend_from_slice(&0u32.to_le_bytes());
        runtime.extend_from_slice(&[6; 32]);
        std::fs::write(dir.join("runtime-grass.d12"), &runtime).unwrap();
        std::fs::write(dir.join("source-wind.d12"), [9u8; 16]).unwrap();
        let [low, med, high, ultra] = [2u8, 3, 4, 5].map(|v| GrassTemplate::load_tier(&biome, &dir, v).unwrap());
        let key = |g: &GrassTemplate| g.cache_input_lengths().0.to_vec();
        // Former reader (Ultra at every value): the layer table a pre-selection Low / Med packet was keyed by.
        let former = GrassTemplate::layer_tables(&serde_json::from_slice::<Value>(&std::fs::read(&biome).unwrap()).unwrap()["terrainDataUltra"]["terrainLayers"]).unwrap();
        assert_eq!(key(&ultra), former, "Ultra reads the former block");
        assert_ne!(key(&low), former);
        assert_ne!(key(&med), former);
        assert_ne!(key(&low), key(&med));
        assert_eq!(key(&high), key(&ultra), "equal blocks give equal content");
        let ultra_tail = ultra.tail_arc().unwrap();
        assert!([&low, &med, &high].iter().all(|g| Arc::ptr_eq(&g.tail_arc().unwrap(), &ultra_tail) && Arc::ptr_eq(&g.codes, &ultra.codes) && Arc::ptr_eq(&g.wind, &ultra.wind)));
        // River of Flame plans read their biome at the template's value.
        let lava = format!(r#"{{"terrainDataLow":{},"terrainDataUltra":{}}}"#, block(0.0, 0.0), block(0.7, 0.65));
        let lava_low = low.with_lava_biomes(lava.as_bytes(), None).unwrap().unwrap();
        let lava_ultra = ultra.with_lava_biomes(lava.as_bytes(), None).unwrap().unwrap();
        assert_eq!((lava_low.environment_detail, key(&lava_low)), (2, key(&low)));
        assert_eq!(key(&lava_ultra), former);
        // A lower block with another layer count keeps Ultra (positional layers).
        std::fs::write(&biome, format!(r#"{{"terrainDataLow":{{"terrainLayers":[{{"GrassDensity":0}}]}},"terrainDataUltra":{}}}"#, block(0.7, 0.65))).unwrap();
        assert_eq!(key(&GrassTemplate::load_tier(&biome, &dir, 2).unwrap()), former);
        drop((low, med, high, ultra, lava_low, lava_ultra));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A damaged runtime-grass file is an error, never a panic, and the uncompressed
/// D2GRRUN1 fallback written after an encoder panic reads back unchanged.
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
    fn damaged_runtime_grass_zstd_is_an_error_and_raw_reads_back() {
        let (plain, damaged) = damaged_frames();
        assert!(decompress_runtime_grass(damaged[0].clone()).is_err(), "truncated frame");
        assert!(decompress_runtime_grass(damaged[1].clone()).is_err(), "garbage after the magic");
        // No content checksum (ContentChecksum::None): a flipped byte may decode to other
        // bytes or fail; it must not panic. The packet checks downstream refuse a malformed packet.
        let _ = decompress_runtime_grass(damaged[2].clone());
        let mut raw = b"D2GRRUN1".to_vec();
        raw.extend_from_slice(&plain);
        assert_eq!(decompress_runtime_grass(raw.clone()).unwrap(), raw);
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;

    /// The
    /// template identity is formed from labels, never from the template bytes. It separates the
    /// revision-bearing parts label, the Environment Detail value and the biome layers; a River of
    /// Flame plan keeps the parts label and takes its own layers; an unidentified source is unique.
    #[test]
    fn template_identity_names_the_source_not_the_bytes() {
        let layers = serde_json::json!([{"GrassDensity": 0}]);
        let other_layers = serde_json::json!([{"GrassDensity": 1}]);
        let a = identity_of("files:a|1|2;", 5, &layers);
        assert_eq!(a, identity_of("files:a|1|2;", 5, &layers), "stable");
        assert!(a.starts_with(GRASS_TEMPLATE_REVISION), "the revision is part of the identity");
        assert_ne!(a, identity_of("files:a|1|3;", 5, &layers), "another file identity");
        assert_ne!(a, identity_of("files:a|1|2;", 4, &layers), "another Environment Detail value");
        assert_ne!(a, identity_of("files:a|1|2;", 5, &other_layers), "other layers");

        assert!(direct_parts(Some("ACT2_Desert")).starts_with("direct:act2_desert;build="));
        assert_eq!(direct_parts(Some("act1_outdoors")), direct_parts(None), "act1_outdoors is the default parts");
        assert_eq!(direct_parts(Some("act3_jungle")), direct_parts(Some("act3_jungle")));

        let (u, v) = (file_parts(None), unique_parts());
        assert!(u.starts_with(UNIQUE_PARTS) && v.starts_with(UNIQUE_PARTS));
        assert_ne!(u, v, "every unidentified source is distinct");
        // A multiple of 100 ns: Windows SystemTime has FILETIME (100 ns) resolution.
        let t = SystemTime::UNIX_EPOCH + std::time::Duration::from_nanos(700);
        let id = |len: u64| [(PathBuf::from("r.d12"), len, t), (PathBuf::from("w.d12"), 2, t)];
        assert_eq!(file_parts(Some(&id(1))), "files:r.d12|1|700;w.d12|2|700;");
        assert_ne!(file_parts(Some(&id(1))), file_parts(Some(&id(3))));

        // The same bytes under other labels are other identities; the bytes are never read.
        let template = GrassTemplate {
            layer_tables: vec![], environment_detail: 5, codes: Arc::default(), tail: Mutex::new(Some(vec![9; 64].into())), tail_len: 64, tail_stem: None, wind: Arc::default(),
            identity: identity_of("files:a|1|2;", 5, &layers), parts: Arc::from("files:a|1|2;"),
        };
        let lava = br#"{"terrainDataUltra":{"terrainLayers":[{"GrassDensity":0,"GrassWidthScale":{"x":1}}]}}"#;
        let plan = template.with_lava_biomes(lava, None).unwrap().unwrap();
        assert_eq!(&*plan.parts, "files:a|1|2;");
        assert!(Arc::ptr_eq(&plan.tail_arc().unwrap(), &template.tail_arc().unwrap()));
        let plan_layers = GrassTemplate::biome_layers(lava, 5).unwrap();
        assert_eq!(plan.identity(), &*identity_of("files:a|1|2;", 5, &plan_layers));
        assert_ne!(plan.identity(), template.identity());
    }
}

#[cfg(test)]
mod input_identity_tests {
    use super::*;
    use crate::generation::window_packets::packet::RingFormat;
    use sha2::{Digest, Sha256};

    fn terrain(lift: f32) -> WindowTerrain {
        let v = |x: f32, y: f32, z: f32| [x, y, z, 0.0, 1.0, 0.0, 0.0];
        WindowTerrain {
            vertices: vec![v(-1.0, lift, -1.0), v(200.0, 2.0, -1.0), v(-1.0, 3.0, 200.0), v(200.0, 4.0, 200.0)],
            indices: vec![0, 1, 2, 2, 1, 3],
        }
    }

    fn template(codes: &[u8]) -> GrassTemplate {
        GrassTemplate {
            layer_tables: vec![0; CONSTANT_BYTES], environment_detail: 5, codes: codes.into(), tail: Mutex::new(Some(vec![42; 4096].into())), tail_len: 4096, tail_stem: None, wind: Arc::default(),
            identity: Arc::from("test-template"), parts: Arc::from("test"),
        }
    }

    fn ring() -> RingOutputs {
        let mut raw = [0u8; 16];
        raw[..8].copy_from_slice(b"D2TCGPU1");
        raw[8..12].copy_from_slice(&(N as u32).to_le_bytes());
        raw[12..16].copy_from_slice(&(N as u32).to_le_bytes());
        let h: Arc<[u8]> = Arc::from(raw.as_slice());
        RingOutputs { u4: h.clone(), u5: h.clone(), u6: h.clone(), u7: h, format: RingFormat::Rgba8Unorm, resident: None }
    }

    /// deps 1209 lh-grass (CPU test): the mesh digest is stable for equal meshes and changes with
    /// any vertex component (also the attributes the raster does not read), any index and the counts.
    #[test]
    fn mesh_digest_is_stable_and_field_sensitive() {
        let a = terrain(1.0);
        assert_eq!(MeshDigest::of(&a), MeshDigest::of(&terrain(1.0)), "stable");
        let mut changed = Vec::new();
        for i in 0..7 {
            let mut t = terrain(1.0);
            t.vertices[2][i] += 0.25;
            changed.push(t);
        }
        let mut t = terrain(1.0);
        t.indices[4] = 0;
        changed.push(t);
        let mut t = terrain(1.0);
        t.indices.truncate(3);
        changed.push(t);
        let mut t = terrain(1.0);
        t.vertices.push([0.0; 7]);
        changed.push(t);
        changed.push(WindowTerrain::default());
        for (i, t) in changed.iter().enumerate() {
            assert_ne!(MeshDigest::of(t), MeshDigest::of(&a), "change {i}");
        }
        assert_eq!(MeshDigest::of(&WindowTerrain::default()), MeshDigest::of_bytes(&[], &[]));
    }

    /// deps 1209 lh-grass (CPU test): the grass input identity of the bytes `input_form` writes is
    /// stable (same inputs, same bytes, same identity) and changes with every input that changes the
    /// bytes: the terrain mesh, the key, the constants head (layer tables, ring origin) and the length.
    /// It is never the SHA-256 of the bytes, and the uploaded form (or any other layout) has none.
    #[test]
    fn grass_input_identity_is_stable_and_field_sensitive() {
        let g = template(&[1, 2, 3]);
        let (t, key) = (terrain(1.0), [0, 0]);
        let mesh = MeshDigest::of(&t);
        let input = g.input_form(key, &t, &ring(), true).unwrap();
        assert_eq!(input.len(), RESIDENT_HEAD + HEIGHT_BYTES, "ring-resident layout");
        let id = input_identity(&input, key, &mesh).expect("ring-resident form is named");
        let again = g.input_form(key, &t, &ring(), true).unwrap();
        assert_eq!(again[..], input[..], "the writer is deterministic");
        assert_eq!(input_identity(&again, key, &MeshDigest::of(&terrain(1.0))), Some(id), "stable");
        assert_ne!(id, <[u8; 32]>::from(Sha256::digest(&input[..])), "an identity, not the content SHA-256");

        // Another mesh: other raster bytes, other identity.
        let t2 = terrain(9.0);
        let other = g.input_form(key, &t2, &ring(), true).unwrap();
        assert_ne!(other[RESIDENT_HEAD..], input[RESIDENT_HEAD..], "the raster follows the mesh");
        assert_ne!(input_identity(&other, key, &MeshDigest::of(&t2)), Some(id));
        // Another key: other constants and raster origin.
        let k2 = [18, 0];
        let shifted = g.input_form(k2, &t, &ring(), true).unwrap();
        assert_ne!(input_identity(&shifted, k2, &mesh), Some(id));
        assert_ne!(input_identity(&input, k2, &mesh), Some(id), "the key is a field of its own");
        // Any head byte (layer tables, CB10[3].zw ring origin): read from the bytes themselves.
        for at in [0, 20, 20 + 3 * 16 + 8, 20 + CONSTANT_BYTES - 1, RESIDENT_HEAD - 1] {
            let mut b = input.to_vec();
            b[at] ^= 1;
            let got = input_identity(&b, key, &mesh);
            if at < 8 {
                assert_eq!(got, None, "magic {at}");
            } else {
                assert_ne!(got, Some(id), "head byte {at}");
            }
        }
        // The uploaded form (ring texels in the bytes) and truncated bytes have no identity.
        assert_eq!(input_identity(&input[..input.len() - 1], key, &mesh), None);
        let mut longer = input.to_vec();
        longer.extend_from_slice(&[0; 24]);
        assert_eq!(input_identity(&longer, key, &mesh), None);

        // Height-resident form omits t41 texels (57,864 B), parses cleanly, and gets a distinct identity.
        let compact = g.input_form_with(key, &t, &ring(), true, true).unwrap();
        assert_eq!(compact.len(), RESIDENT_HEAD);
        let compact_id = input_identity(&compact, key, &mesh).expect("height-resident form is named");
        assert_ne!(compact_id, id);
        let parsed = crate::inputs::grass(&mut std::io::Cursor::new(&compact[..])).expect("inputs::grass parses height-resident");
        let t41 = parsed.textures.iter().find(|tex| tex.slot == 41).expect("slot 41");
        assert_eq!(t41.format, crate::inputs::Format::R32Float);
        assert_eq!(t41.subresources[0].bytes, 0);
    }

    /// deps 1209 lh-grass (CPU test): the runtime prefix and tail identities are stable and change
    /// with the label, the codes, the mesh, the length, the template identity and the tail length; the
    /// named runtime packet holds exactly the bytes of `runtime` and is never addressed by its SHA-256.
    #[test]
    fn runtime_prefix_and_tail_identities_are_field_sensitive() {
        let mesh = MeshDigest::of(&terrain(1.0));
        let mesh2 = MeshDigest::of(&terrain(2.0));
        let base = prefix_identity_with("generated://sha256/aa", &[1, 2, 3], &mesh, 100);
        assert_eq!(base, prefix_identity_with("generated://sha256/aa", &[1, 2, 3], &mesh, 100), "stable");
        for other in [
            prefix_identity_with("generated://sha256/ab", &[1, 2, 3], &mesh, 100),
            prefix_identity_with("generated://sha256/aa", &[1, 2, 4], &mesh, 100),
            prefix_identity_with("generated://sha256/aa", &[1, 2, 3, 0], &mesh, 100),
            prefix_identity_with("generated://sha256/aa", &[1, 2, 3], &mesh2, 100),
            prefix_identity_with("generated://sha256/aa", &[1, 2, 3], &mesh, 101),
        ] {
            assert_ne!(other, base);
        }
        let tail = tail_identity_with("t", 10);
        assert_eq!(tail, tail_identity_with("t", 10), "stable");
        assert_ne!(tail, tail_identity_with("u", 10));
        assert_ne!(tail, tail_identity_with("t", 11));
        assert_ne!(tail, base, "domains differ");

        let g = template(&[7; 64]);
        let t = terrain(1.0);
        let label = "generated://sha256/0123";
        let named = g.segmented_runtime_named(&t, label, &MeshDigest::of(&t)).unwrap();
        let bytes: Vec<u8> = named.chunks().flat_map(|c| c.iter().copied()).collect();
        assert_eq!(bytes, g.runtime(&t, label), "same bytes as the writer");
        assert_eq!(named.input_label().unwrap(), label);
        if crate::snapshot::Snapshot::grass_composite_sha_on() {
            assert_ne!(named.sha256(), <[u8; 32]>::from(Sha256::digest(&bytes)), "named by identity, not hashed");
            let again = g.segmented_runtime_named(&t, label, &MeshDigest::of(&terrain(1.0))).unwrap();
            assert_eq!(again.sha256(), named.sha256(), "stable address");
            let moved = g.segmented_runtime_named(&terrain(3.0), label, &MeshDigest::of(&terrain(3.0))).unwrap();
            assert_ne!(moved.sha256(), named.sha256(), "another mesh, another address");
        }
    }

    #[test]
    fn grass_template_identity_and_cache_inputs_persist_across_release_idle() {
        let g = GrassTemplate {
            layer_tables: vec![1; CONSTANT_BYTES],
            environment_detail: 5,
            codes: vec![2; 64].into(),
            tail: Mutex::new(Some(vec![42; 4096].into())),
            tail_len: 4096,
            tail_stem: Some(Arc::from("act1_outdoors")),
            wind: vec![3; 32].into(),
            identity: Arc::from("grass-template-v1;parts=direct:default;build=test;env=5;layers=[]"),
            parts: Arc::from("direct:default;build=test"),
        };
        let id_before = g.identity().to_owned();
        let tail_id_before = g.tail_identity();
        let inputs_before = (g.cache_input_lengths().0.to_vec(), g.cache_input_lengths().1);
        let t = terrain(1.0);
        let mesh = MeshDigest::of(&t);
        let input_before = g.input_form_with([0, 0], &t, &ring(), true, true).unwrap();
        let input_id_before = input_identity(&input_before, [0, 0], &mesh).unwrap();

        let freed = g.release_idle();
        assert_eq!(freed, 4096);
        assert_eq!(g.identity(), id_before);
        assert_eq!(g.tail_identity(), tail_id_before);
        assert_eq!((g.cache_input_lengths().0.to_vec(), g.cache_input_lengths().1), inputs_before);
        let input_after = g.input_form_with([0, 0], &t, &ring(), true, true).unwrap();
        assert_eq!(input_identity(&input_after, [0, 0], &mesh).unwrap(), input_id_before);

        // Unidentified (`unique:`) biome entries must survive release_idle_caches so reload cannot change identity.
        let unique_key = ("__test_unique_biome__".to_owned(), 5u8);
        let unique_tpl = Arc::new(GrassTemplate {
            layer_tables: vec![],
            environment_detail: 5,
            codes: Arc::default(),
            tail: Mutex::new(Some(vec![9; 64].into())),
            tail_len: 64,
            tail_stem: None,
            wind: Arc::default(),
            identity: Arc::from("grass-template-v1;parts=unique:test;env=5;layers=[]"),
            parts: Arc::from(format!("{UNIQUE_PARTS}test")),
        });
        let cache = BIOME_GRASS.get_or_init(Default::default);
        cache.lock().unwrap().insert(unique_key.clone(), Ok(Arc::clone(&unique_tpl)));
        let _ = release_idle_caches();
        let kept = cache.lock().unwrap().remove(&unique_key);
        assert!(kept.is_some(), "unique-parts biome grass template must be retained across release_idle_caches");
    }
}
