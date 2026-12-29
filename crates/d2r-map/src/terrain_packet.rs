//! terrain_packet: the terrain-cache base packet (BMTC1101 header with the consts CB4, arrays
//! t10..t13 and t34) of one biome, built from the installed game files, and its first-start
//! entry `terrain-base-<biome>` in the prepared cache (prep interface,
//! `d2r_assets::prepared`).
//!
//! A biome is keyed by its file stem (`act1_outdoors`, `act2_tomb`, ...; file
//! `data/hd/env/biome/<stem>.json`), the same string as `TerrainStampDefinitionComponent.biomeName`
//! and the stem of a preset JSON's `biomeFilename`.
//!
//! For `act1_outdoors` the packet is byte-equal to the arrays of the captured
//! `region24/cache-packet.bin` (CPU test `d2r-assets --test terrain_arrays`); the generation
//! 288-16 ring packet built from it is byte-equal to region-5. Other biomes: same game rules, no
//! capture to compare. Public page: wiki "Terrain cache arrays from installed files".
use crate::captured_inputs::{terrain_cb4, TerrainDataSet};
use d2r_assets::prepared::{Inputs, Outputs, Preparer};
use d2r_assets::terrain_arrays::{base_packet_rgba8_progress, base_packet_stored, layer_names, path_mask_names, terrain_arrays, terrain_arrays_parallel, StoredArray};
use d2r_assets::{Error, Result};
use std::sync::Arc;

/// Output file of an entry: the base packet `terrain_cache::BasePacket::parse` reads.
pub const PACKET: &str = "base-packet.bin";
/// The Act I outdoor biome (the region the window producer generates today).
pub const ACT1_OUTDOORS: &str = "act1_outdoors";
/// Biome file of [`ACT1_OUTDOORS`].
pub const BIOME: &str = "data/hd/env/biome/act1_outdoors.json";
/// The biome tier: "Environment Detail" 5 selects `terrainDataUltra` (RE, wiki 922).
pub const QUALITY: &str = "Ultra";

/// Form of the arrays inside a base packet.
///
/// - `Stored` (default since stored, root 2026-11-20 04:25, memory target): the stored BC3/BC4 blocks of the game files as they are (format words = DXGI
///   77/78/80), sampled by the graphics card like the game does (RE: the game's views use the
///   arrays' own formats). 43.8 MB instead of 182.8 MB for act1_outdoors. The frame changes
///   slightly (graphics-card decode instead of 8-bit values; GPU A/B on the wiki page 1132).
///   Read through the format words in `inputs` / `terrain_cache` and the BC uploads in
///   `terrain_cache_compute`.
/// - `Rgba8` (off switch): every stored mip decoded to 8-bit RGBA on the CPU (format words 0/1),
///   byte-equal to the captured region24 packet.
///
/// Unset, empty or `D2R_TERRAIN_FORM=stored` selects `Stored`; `D2R_TERRAIN_FORM=rgba8` selects
/// `Rgba8`. Each form has its own prepared entry ([`kind_of`]), so switching never rewrites the
/// other one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Form {
    Rgba8,
    Stored,
}
impl Form {
    /// The form selected by `D2R_TERRAIN_FORM` (read once per process; an unknown value is
    /// reported and `Stored` is used).
    pub fn selected() -> Form {
        static FORM: std::sync::OnceLock<Form> = std::sync::OnceLock::new();
        *FORM.get_or_init(|| match std::env::var("D2R_TERRAIN_FORM").ok().as_deref() {
            None | Some("") | Some("stored") => Form::Stored,
            Some("rgba8") => Form::Rgba8,
            Some(other) => {
                eprintln!("terrain arrays: D2R_TERRAIN_FORM={other}: expected `stored` or `rgba8`; stored used");
                Form::Stored
            }
        })
    }
    /// `rgba8` / `stored` (prepared params, log lines).
    pub fn word(self) -> &'static str {
        match self {
            Form::Rgba8 => "rgba8",
            Form::Stored => "stored",
        }
    }
}

/// `data/hd/env/biome/<stem>.json`. The stem must be a plain file stem (no path, no extension).
pub fn biome_file(stem: &str) -> Result<String> {
    let ok = !stem.is_empty() && stem.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-');
    if !ok {
        return Err(Error(format!("terrain: biome {stem:?} is not a biome file stem")));
    }
    Ok(format!("data/hd/env/biome/{stem}.json"))
}

/// Number of file reads [`build_biome`] makes (biome twice, each distinct member file of
/// t10..t13 once, the 200 path masks), for progress lines.
pub fn read_count(biome_json: &[u8]) -> Result<usize> {
    let mut n = 2 + path_mask_names().len();
    for (_, names) in layer_names(biome_json, selected_block("biome", biome_json)?.0)? {
        let mut seen: Vec<String> = names.iter().map(|s| s.to_ascii_lowercase()).collect();
        seen.sort();
        seen.dedup();
        n += seen.len();
    }
    Ok(n)
}

/// CB4 and the stored arrays (t10..t13, t34) of biome `stem`, without the 8-bit decode. Errors
/// name the game rule that refuses (CB4 layer limit, array member mismatch, absent key or file).
pub fn biome_parts(stem: &str, read: &mut dyn FnMut(&str) -> Result<Arc<[u8]>>) -> Result<([u8; 672], Vec<StoredArray>)> {
    let file = biome_file(stem)?;
    let biome = read(&file)?;
    // Environment Detail selects the biome block for CB4 and the arrays alike (cleanup OP3).
    let (word, set) = selected_block(stem, &biome)?;
    let cb4 = terrain_cb4(&biome, set).map_err(|e| Error(format!("{stem}: CB4: {}", e.0)))?;
    let arrays = terrain_arrays(&file, word, read).map_err(|e| Error(format!("{stem}: {}", e.0)))?;
    Ok((cb4, arrays))
}

/// The `terrainData<Quality>` word that Environment Detail requests (wiki 922; [`QUALITY`] at 5).
fn requested_word() -> &'static str {
    d2r_quality::terrain::requested_word(crate::model_detail::settings().environment_detail)
}

/// The block this biome uses for the requested tier, as a quality word and data set. Ultra when the biome
/// lacks the requested block or that block holds another layer count (`d2r_quality::terrain::layers`);
/// every installed biome has all four blocks with equal counts (DATA).
fn selected_block(stem: &str, biome: &[u8]) -> Result<(&'static str, TerrainDataSet)> {
    let v: serde_json::Value = serde_json::from_slice(biome.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(biome))
        .map_err(|e| Error(format!("{stem}: biome json: {e}")))?;
    let word = d2r_quality::terrain::selected_word(&v, crate::model_detail::settings().environment_detail)
        .ok_or_else(|| Error(format!("{stem}: no terrainLayers")))?;
    let set = match word {
        "Low" => TerrainDataSet::Low,
        "Med" => TerrainDataSet::Med,
        "High" => TerrainDataSet::High,
        _ => TerrainDataSet::Ultra,
    };
    Ok((word, set))
}

/// The base packet of biome `stem` in the [`Form::selected`] form, calling `decoded(done, total)`
/// after each array's decode.
pub fn build_biome(stem: &str, read: &mut dyn FnMut(&str) -> Result<Arc<[u8]>>, decoded: &mut dyn FnMut(usize, usize)) -> Result<Vec<u8>> {
    build_biome_form(stem, Form::selected(), read, decoded)
}

/// The base packet of biome `stem` in form `form`.
pub fn build_biome_form(stem: &str, form: Form, read: &mut dyn FnMut(&str) -> Result<Arc<[u8]>>, decoded: &mut dyn FnMut(usize, usize)) -> Result<Vec<u8>> {
    let (cb4, arrays) = biome_parts(stem, read)?;
    match form {
        Form::Rgba8 => base_packet_rgba8_progress(&cb4, &arrays, decoded),
        Form::Stored => {
            decoded(arrays.len(), arrays.len());
            base_packet_stored(&cb4, &arrays)
        }
    }
}

/// The `act1_outdoors` base packet from original files read through `read` (`data/...` paths).
pub fn build(read: &mut dyn FnMut(&str) -> Result<Arc<[u8]>>) -> Result<Vec<u8>> {
    build_biome(ACT1_OUTDOORS, read, &mut |_, _| {})
}

/// Prepared kind of biome `stem` in the [`Form::selected`] form.
pub fn kind(stem: &str) -> String {
    kind_of(stem, Form::selected())
}

/// Prepared kind of biome `stem` in form `form`: `terrain-base-<stem>` (RGBA8, unchanged
/// since the first entry) or `terrain-stored-<stem>`.
pub fn kind_of(stem: &str, form: Form) -> String {
    match form {
        Form::Rgba8 => format!("terrain-base-{}", stem.to_ascii_lowercase()),
        Form::Stored => format!("terrain-stored-{}", stem.to_ascii_lowercase()),
    }
}

/// First-start entry [`kind_of`]`(biome, form)`: one output [`PACKET`] (act1_outdoors:
/// 182,852,852 B RGBA8, 43,838,532 B stored).
pub struct TerrainBase {
    pub biome: Arc<str>,
    pub form: Form,
}
impl Default for TerrainBase {
    /// act1_outdoors in the [`Form::selected`] form.
    fn default() -> Self {
        Self { biome: ACT1_OUTDOORS.into(), form: Form::selected() }
    }
}
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

/// Compress `terrain-stored-*` `base.d12` with Zstd level 1 (`D2R_TERRAIN_COMPRESS=0`: raw).
/// Level 1 compresses high-entropy BCn terrain packets ~6x faster than level 5 (~0.15 s vs ~1.0 s per cold act)
/// at virtually identical compressed size, while `maybe_decompress_zstd` transparently reads any Zstd level or raw.
pub fn terrain_compress_on() -> bool {
    std::env::var("D2R_TERRAIN_COMPRESS").map_or(true, |v| v.trim() != "0")
}

/// The base packet held in a prepared entry's [`PACKET`] output as stored (a Zstd
/// frame with [`terrain_compress_on`], else the raw packet), decoded as [`installed`] and the
/// on-demand path read it: raw bytes pass through, a frame is decompressed (no content checksum).
pub fn decode_packet_entry(stored: Vec<u8>) -> Result<Vec<u8>> {
    maybe_decompress_zstd(stored)
}

fn maybe_decompress_zstd(bytes: Vec<u8>) -> Result<Vec<u8>> {
    if bytes.starts_with(&ZSTD_MAGIC) {
        use std::io::Read as _;
        use structured_zstd::decoding::{ContentChecksum, StreamingDecoder};
        let mut plain = Vec::new();
        // A decoder panic on a damaged entry is an error, not a crash (root 1209).
        // The frame's XXH64
        // content checksum is neither computed nor verified (`ContentChecksum::None`; the default
        // `EmitOnly` still computes it). A truncated or malformed frame still fails the decode.
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut frames = StreamingDecoder::new(bytes.as_slice());
            frames.decoder_mut().set_content_checksum(ContentChecksum::None);
            frames.read_to_end(&mut plain).map(drop)
        }))
        .map_err(|_| {
            eprintln!("terrain: zstd decoder panicked on a damaged entry");
            Error("terrain zstd decode: decoder panicked".into())
        })?
        .map_err(|e| Error(format!("terrain zstd decode: {e}")))?;
        Ok(plain)
    } else {
        Ok(bytes)
    }
}

/// Revision of the biome terrain base, meaning the BMTC1101 header and arrays t10..t13 and t34
/// that every ring packet of the biome embeds. It is the version of the prepared entry and part
/// of the Bestiary stage cache key, which no longer hashes the compute input on load (user
/// decision 2026-12-09). **Bump it in the same commit as any change to the produced bytes.**
pub const TERRAIN_BASE_REVISION: u32 = 1;

impl Preparer for TerrainBase {
    fn kind(&self) -> String {
        kind_of(&self.biome, self.form)
    }
    fn version(&self) -> u32 {
        TERRAIN_BASE_REVISION
    }
    fn label(&self) -> String {
        match self.form {
            Form::Rgba8 => format!("terrain arrays {}", self.biome),
            Form::Stored => format!("terrain arrays {} (stored blocks)", self.biome),
        }
    }
    fn params(&self) -> Vec<u8> {
        // The requested tier keys the entry; Ultra gives the former params, so Ultra entries stay valid.
        let mut p = format!("{}\n{}\n{}", self.biome, requested_word(), self.form.word());
        if terrain_compress_on() {
            p.push_str("\nzstd1");
        }
        p.into_bytes()
    }
    fn prepare(&self, input: &Inputs, out: &mut Outputs) -> Result<()> {
        let total = read_count(&input.game(&biome_file(&self.biome)?)?)?;
        let mut done = 0usize;
        let packet = build_biome_form(
            &self.biome,
            self.form,
            &mut |rel: &str| {
                done += 1;
                input.progress(done, total, "files read");
                input.game(rel)
            },
            &mut |a, n| input.progress(a, n, "arrays decoded"),
        )?;
        let stored = if terrain_compress_on() {
            // An encoder panic stores the packet uncompressed (the reader accepts both) instead of crashing (root 1209).
            let level = structured_zstd::encoding::CompressionLevel::from_level(1);
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| structured_zstd::encoding::compress_slice_to_vec(&packet, level))) {
                Ok(compressed) => compressed,
                Err(_) => {
                    eprintln!("terrain: zstd encoder panicked; base packet stored uncompressed");
                    packet
                }
            }
        } else {
            packet
        };
        out.put(PACKET, stored)
    }
}

/// Build `Form::Stored` terrain base packets directly in memory from native CASC
/// on parallel threads (`0` disk bytes, eliminates the `~37.35 MiB` `terrain-stored-*`
/// disk cache per act and cuts cold start by ~0.35 s). Off: `D2R_TERRAIN_DIRECT=0` (or
/// `D2R_TERRAIN_FORM=rgba8`).
pub const TERRAIN_DIRECT_ENV: &str = "D2R_TERRAIN_DIRECT";

pub fn terrain_direct_on() -> bool {
    Form::selected() == Form::Stored
        && d2r_assets::gamefiles::active().is_some()
        && std::env::var(TERRAIN_DIRECT_ENV).map_or(true, |v| v.trim() != "0")
}

/// Process-wide cache of directly built `Form::Stored` biome base packets so `window_producer`
/// and `BiomeBases` (and Act rejoins) share one parallel CASC read per biome. deps 1209
/// lh-grass: with the packet's source identity ([`build_biome_direct_named`]).
type DirectPackets = std::collections::HashMap<(String, &'static str), (Arc<[u8]>, Arc<str>)>;
static DIRECT_PACKET_CACHE: std::sync::OnceLock<std::sync::Mutex<DirectPackets>> = std::sync::OnceLock::new();

/// Release cached process-wide direct terrain base packets (~42 MiB per biome) when window
/// production is idle or on world close. Rebuilds lazily from CASC on demand.
pub fn release_direct_packet_cache() -> usize {
    release_direct_packet_cache_except(None)
}

pub fn release_direct_packet_cache_except(keep: Option<&str>) -> usize {
    let Some(map) = DIRECT_PACKET_CACHE.get() else {
        return 0;
    };
    let keep_lc = keep.map(str::to_ascii_lowercase);
    let mut g = map.lock().unwrap_or_else(|p| p.into_inner());
    let mut freed = 0usize;
    g.retain(|(stem, _), (bytes, _)| {
        if keep_lc.as_deref() == Some(stem.as_str()) {
            true
        } else {
            freed += bytes.len();
            false
        }
    });
    g.shrink_to_fit();
    freed
}

/// Build (or reuse from process cache) a `Form::Stored` terrain base packet directly from `gf`
/// using parallel CASC reads (`terrain_arrays_parallel`), with zero disk writes.
pub fn build_biome_direct(stem: &str, gf: &d2r_assets::gamefiles::GameFiles) -> Result<Arc<[u8]>> {
    build_biome_direct_named(stem, gf).map(|(packet, _)| packet)
}

/// deps 1209 lh-grass: [`build_biome_direct`] with the packet's source identity
/// ([`source_identity`] over the CASC content keys of every file the build read; empty when one has
/// none, and `terrain_cache::BasePacket::parse_named` then names the base uniquely).
pub fn build_biome_direct_named(stem: &str, gf: &d2r_assets::gamefiles::GameFiles) -> Result<(Arc<[u8]>, Arc<str>)> {
    let key = (stem.to_ascii_lowercase(), requested_word());
    let map = DIRECT_PACKET_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Some(hit) = map.lock().unwrap_or_else(|p| p.into_inner()).get(&key).cloned() {
        return Ok(hit);
    }
    let reads = ReadKeys::new(gf);
    let file = biome_file(stem)?;
    let biome: Arc<[u8]> = Arc::from(reads.read(&file)?);
    let (word, set) = selected_block(stem, &biome)?;
    let cb4 = terrain_cb4(&biome, set).map_err(|e| Error(format!("{stem}: CB4: {}", e.0)))?;
    let arrays = terrain_arrays_parallel(&file, word, &|rel: &str| reads.read(rel))
        .map_err(|e| Error(format!("{stem}: {}", e.0)))?;
    let packet: Arc<[u8]> = Arc::from(base_packet_stored(&cb4, &arrays)?);
    let identity: Arc<str> = Arc::from(reads.identity(stem, Form::Stored, word).unwrap_or_default());
    map.lock().unwrap_or_else(|p| p.into_inner()).insert(key, (packet.clone(), identity.clone()));
    Ok((packet, identity))
}

/// deps 1209 lh-grass: the CASC content key of every file a base build reads through it (reads from
/// the game session `gf`, whose content keys name exactly the bytes it serves).
struct ReadKeys<'g> {
    gf: &'g d2r_assets::gamefiles::GameFiles,
    keys: std::sync::Mutex<Vec<(String, Option<[u8; 16]>)>>,
}
impl<'g> ReadKeys<'g> {
    fn new(gf: &'g d2r_assets::gamefiles::GameFiles) -> Self {
        Self { gf, keys: std::sync::Mutex::new(Vec::new()) }
    }
    fn read(&self, rel: &str) -> Result<Arc<[u8]>> {
        let key = self.gf.content_key_bytes(rel);
        self.keys.lock().unwrap_or_else(|p| p.into_inner()).push((rel.to_ascii_lowercase(), key));
        self.gf.read(rel).map(Arc::from)
    }
    fn identity(&self, stem: &str, form: Form, word: &str) -> Option<String> {
        let keys = std::mem::take(&mut *self.keys.lock().unwrap_or_else(|p| p.into_inner()));
        let keys = keys.into_iter().map(|(rel, key)| key.map(|k| (rel, k))).collect::<Option<Vec<_>>>()?;
        Some(source_identity(stem, form, word, keys))
    }
}

/// deps 1209 lh-grass (no large-data hashing on load): the source identity of a base
/// packet built from the game files, which names the base in every window packet name instead of the
/// SHA-256 of its 43.8 MB (`terrain_cache::BasePacket::parse_named`): [`TERRAIN_BASE_REVISION`]
/// (the builder), the form, the biome stem, the terrain data block word, and the sorted, deduplicated
/// `(path, CASC content key)` list of every file read (the content key is the MD5 of the file content,
/// recorded in the storage index: a stored key, no read or hash). A SHA-256 over that list (about 12 KiB).
pub fn source_identity(stem: &str, form: Form, word: &str, mut keys: Vec<(String, [u8; 16])>) -> String {
    use sha2::{Digest, Sha256};
    keys.sort();
    keys.dedup();
    let mut h = Sha256::new();
    h.update(b"d2rvs/terrain-base-source1209\0");
    for (rel, key) in &keys {
        h.update((rel.len() as u64).to_le_bytes());
        h.update(rel.as_bytes());
        h.update(key);
    }
    let files: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "casc;rev={TERRAIN_BASE_REVISION};form={};stem={};word={word};files={}:{files}",
        form.word(),
        stem.to_ascii_lowercase(),
        keys.len()
    )
}

/// deps 1209 lh-grass: the base packet of biome `stem` in the [`Form::selected`] form built from the
/// installed files of `gf` ([`build_biome`]), with its source identity ([`source_identity`]; empty when
/// a file read has no content key).
pub fn build_biome_named(stem: &str, gf: &d2r_assets::gamefiles::GameFiles) -> Result<(Vec<u8>, Arc<str>)> {
    let reads = ReadKeys::new(gf);
    let packet = build_biome(stem, &mut |rel: &str| reads.read(rel), &mut |_, _| {})?;
    let biome = reads.read(&biome_file(stem)?)?;
    let (word, _) = selected_block(stem, &biome)?;
    Ok((packet, Arc::from(reads.identity(stem, Form::selected(), word).unwrap_or_default())))
}

/// deps 1209 lh-grass: the source identity of a prepared entry's base packet: the entry kind (biome
/// and form) and its output list digest (`Entry::digest`: name, size and the SHA-256 recorded when the
/// entry was prepared; a stored key, nothing read or hashed but the one-line list).
pub fn prepared_identity(entry: &d2r_assets::prepared::Entry) -> String {
    format!("prepared;rev={TERRAIN_BASE_REVISION};kind={};outputs={}", entry.kind, entry.digest())
}

/// prep hookup: the preparers of this hookup (the biome the window producer uses today).
/// Under `D2R_TERRAIN_DIRECT` (default ON for `Form::Stored` with active `GameFiles`),
/// returns empty so zero `terrain-stored-*` disk files are written.
pub fn preparers() -> Vec<Box<dyn Preparer>> {
    if terrain_direct_on() {
        return Vec::new();
    }
    vec![Box::new(TerrainBase::default())]
}

/// The installed entry's packet of biome `stem` in the [`Form::selected`] form (after
/// `prepared::install`); `None` when not prepared.
pub fn installed(stem: &str) -> Option<Result<Vec<u8>>> {
    d2r_assets::prepared::get(&kind(stem)).map(|e| e.read(PACKET).and_then(maybe_decompress_zstd))
}

/// deps 1209 lh-grass: [`installed`] with the entry's source identity ([`prepared_identity`]).
pub fn installed_named(stem: &str) -> Option<Result<(Vec<u8>, Arc<str>)>> {
    d2r_assets::prepared::get(&kind(stem))
        .map(|e| {
            let identity: Arc<str> = Arc::from(prepared_identity(e));
            e.read(PACKET).and_then(maybe_decompress_zstd).map(|packet| (packet, identity))
        })
}

/// Prepare the selected biome on demand, using the same source keys and form as the
/// first-start entries. A read-only or unavailable cache falls back to the source path.
fn prepare_requested(stem: &str) -> Option<(Vec<u8>, Arc<str>)> {
    use d2r_assets::prepared::{Cache, InstalledGame};
    if d2r_assets::gamefiles::offline() {
        return None;
    }
    let converter = TerrainBase { biome: stem.into(), form: Form::selected() };
    match Cache::from_env().and_then(|cache| {
        cache
            .map(|cache| {
                let entry = cache.ensure(&converter, &InstalledGame)?;
                // deps 1209 lh-grass: named by the entry (its output list), as an installed entry.
                let identity: Arc<str> = Arc::from(prepared_identity(&entry));
                entry.read(PACKET).and_then(maybe_decompress_zstd).map(|packet| (packet, identity))
            })
            .transpose()
    }) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("terrain arrays: {stem}: on-demand cache unavailable: {error}");
            None
        }
    }
}

#[derive(Default)]
struct BiomeBasesState {
    cache: std::collections::HashMap<Arc<str>, Arc<crate::generation::terrain_cache::BasePacket>>,
    /// Preserves fallback `unique-base:` identities across `release_idle()` reloads so
    /// re-produced windows keep identical packet names even without a stable source key.
    fallback_ids: std::collections::HashMap<Arc<str>, Arc<str>>,
}

/// Parsed base packets of the biomes a window producer asks for besides its start packet,
/// each made once on first request: the prepared entry when installed, else built from the
/// active GameFiles. Without GameFiles, or for a biome the game rules refuse (CB4 holds 10
/// layers), the request fails with the reason; nothing is substituted.
#[derive(Default)]
pub struct BiomeBases {
    state: std::sync::Mutex<BiomeBasesState>,
}
impl BiomeBases {
    /// Biomes made so far (sorted).
    pub fn resident(&self) -> Vec<Arc<str>> {
        let mut v: Vec<Arc<str>> = self.state.lock().unwrap_or_else(|p| p.into_inner()).cache.keys().cloned().collect();
        v.sort();
        v
    }
    pub fn insert_prewarmed(&self, stem: &str, base: Arc<crate::generation::terrain_cache::BasePacket>) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.cache.contains_key(stem) {
            return;
        }
        if base.identity().starts_with(crate::generation::terrain_cache::UNIQUE_BASE) {
            state.fallback_ids.entry(Arc::from(stem)).or_insert_with(|| Arc::from(base.identity()));
        }
        state.cache.insert(Arc::from(stem), base);
    }
    /// Release cached biome base packets (~42 MiB each) when window production is idle.
    /// Rebuilds lazily on demand if another window of that biome is produced later.
    pub fn release_idle(&self) -> usize {
        self.release_idle_except(None)
    }
    pub fn release_idle_except(&self, keep: Option<&str>) -> usize {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut freed = 0usize;
        state.cache.retain(|stem, base| {
            if keep.is_some_and(|k| stem.as_ref() == k) {
                true
            } else {
                freed += base.byte_len();
                false
            }
        });
        state.cache.shrink_to_fit();
        freed
    }
    pub fn get(&self, stem: &str) -> Result<Arc<crate::generation::terrain_cache::BasePacket>> {
        self.load(stem, false)
    }

    /// Also persist a missing base for later processes. Bestiary selects among its
    /// frontend biomes at runtime, so its first request alone prepares the entry.
    pub fn get_on_demand(&self, stem: &str) -> Result<Arc<crate::generation::terrain_cache::BasePacket>> {
        self.load(stem, true)
    }

    fn load_with(
        &self,
        stem: &str,
        build: impl FnOnce() -> Result<(Arc<[u8]>, Arc<str>, &'static str)>,
    ) -> Result<Arc<crate::generation::terrain_cache::BasePacket>> {
        // Held while building: one build per biome, concurrent windows of it wait.
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(b) = state.cache.get(stem) {
            return Ok(b.clone());
        }
        let t = std::time::Instant::now();
        let (packet, identity, from) = build()?;
        let identity = if identity.is_empty() {
            state.fallback_ids.get(stem).cloned().unwrap_or(identity)
        } else {
            identity
        };
        eprintln!("terrain arrays: {stem}: {} B base packet from {from} in {:.2} s", packet.len(), t.elapsed().as_secs_f64());
        let base = crate::generation::terrain_cache::BasePacket::parse_named(packet, identity)
            .map_err(|e| Error(format!("terrain: {stem}: {e}")))?;
        if base.identity().starts_with(crate::generation::terrain_cache::UNIQUE_BASE) {
            state.fallback_ids.entry(Arc::from(stem)).or_insert_with(|| Arc::from(base.identity()));
        }
        let base = Arc::new(base);
        state.cache.insert(stem.into(), base.clone());
        Ok(base)
    }

    fn load(&self, stem: &str, on_demand: bool) -> Result<Arc<crate::generation::terrain_cache::BasePacket>> {
        self.load_with(stem, || {
            // Every source names its packet (prepared entry, CASC content keys), so the
            // window packets of this biome are named without hashing the base.
            if terrain_direct_on() {
                let gf = d2r_assets::gamefiles::active()
                    .ok_or_else(|| Error(format!("terrain: base packet of biome {stem} needs the installed game files (set D2R_GAME_FILES)")))?;
                let (packet, identity) = build_biome_direct_named(stem, gf)?;
                Ok((packet, identity, "direct parallel CASC"))
            } else {
                let requested = || if on_demand { prepare_requested(stem).map(Ok) } else { None };
                match installed_named(stem).or_else(requested) {
                    Some(p) => {
                        let (packet, identity) = p?;
                        Ok((packet.into(), identity, "the prepared cache"))
                    }
                    None => {
                        let gf = d2r_assets::gamefiles::active()
                            .ok_or_else(|| Error(format!("terrain: base packet of biome {stem} needs the installed game files (set D2R_GAME_FILES)")))?;
                        let (packet, identity) = build_biome_named(stem, gf)?;
                        Ok((packet.into(), identity, "installed files"))
                    }
                }
            }
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    // Frames written by the C libzstd 1.5.6 (python `zstandard` 0.23.0, the generator
    // is quoted in wiki/Technical/Native build dependencies.md). Caches written before the switch to
    // structured-zstd carry exactly these frame forms, so these tests pin that they still decode.
    /// libzstd 1.5.6 one-shot level 1 of `libzstd_sample(2048)` (338 B, sha256 5d3e77823fa14247)
    pub(crate) const LIBZSTD_L1: &[u8] = b"\x28\xb5\x2f\xfd\x60\x00\x07\x45\x0a\x00\x14\x12\x00\x00\x77\xe5\x29\xb8\x94\x98\x2e\xc0\x01\x16\
        \xbb\x30\x1b\x4d\xe1\x1d\xc1\x02\x2e\x65\xe9\x86\x2b\xd6\x49\xb5\x03\x19\x89\x08\xee\x72\xcc\x6a\
        \x93\x04\x9b\x8b\xe0\xee\x31\x99\xdd\x17\x05\x4b\x7c\xd7\x3b\xfc\x92\x97\xde\x06\x0c\x2c\x68\x61\
        \x34\xe7\xe2\xe9\x07\x15\xf6\x5f\x15\xcb\x3a\x8f\x55\x08\xd5\xfc\x43\xda\x6c\x83\x17\x19\x09\x8a\
        \x7d\xae\xbb\xf8\xc9\x15\x69\x0a\xaa\xf8\x56\x1c\xa0\xec\xc2\x8b\x0b\xef\x6b\xab\xb8\x3b\x7f\xe8\
        \x0a\x0c\x42\x82\x31\xcb\x2a\x69\x58\xbf\x0d\xfa\x62\x34\x87\x81\x86\x8f\x3b\x0e\x77\x95\xb2\x39\
        \x9f\xff\x4e\x97\x0f\xb8\xef\xef\xd4\x43\x2d\x8f\xdc\x10\x4c\xe4\x2a\x3a\x98\xe6\xbb\xbd\x11\x77\
        \x9b\xf5\xcf\xf2\x81\x71\x0d\x12\xcd\xa6\x90\x97\xd6\x51\x46\x48\x13\x49\xb1\x67\x8e\x15\x8b\x2c\
        \xc3\x14\x68\x86\x8d\x61\x90\xf2\xa9\xb3\x15\x32\xd3\xf0\xde\x02\xcf\xdd\xb4\x16\xfe\x75\xda\x83\
        \xea\x68\x57\xcd\x17\xdb\x67\x12\xf9\x5d\x8f\x74\xcf\x18\xf4\x99\xb3\xe7\xcf\xbf\x0e\x84\x19\x43\
        \xe1\xd1\x2e\xdb\x34\x5d\xfb\x1a\x60\xee\x18\xe3\x0b\x82\xc4\x6b\x1b\xa9\xd4\xfd\xd3\xfd\x29\x24\
        \xaf\x1c\x12\xab\xbe\x71\x8f\x2b\xfa\xbb\x1d\xeb\x32\xbe\xad\x5e\xb7\xfb\x8d\x1e\xac\xd8\x45\x36\
        \x28\xc3\x81\x84\x1f\x24\xd8\xcc\xa9\x8e\x9f\xe8\x5a\x20\x14\x00\x26\x3c\x3c\x3c\x3c\x3c\x3c\x3c\
        \x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\x3c\
        \xc3\x02";

    /// libzstd 1.5.6 one-shot level 5 of `libzstd_sample(2048)` (326 B, sha256 af4c4c89d406d5a9)
    pub(crate) const LIBZSTD_L5: &[u8] = b"\x28\xb5\x2f\xfd\x60\x00\x07\xe5\x09\x00\x04\x12\x00\x77\xe5\x29\xb8\x94\x98\x2e\xc0\x01\x16\xbb\
        \x30\x1b\x4d\xe1\x1d\xc1\x02\x2e\x65\xe9\x86\x2b\xd6\x49\xb5\x03\x19\x89\x08\xee\x72\xcc\x6a\x93\
        \x04\x9b\x8b\xe0\xee\x31\x99\xdd\x17\x05\x4b\x7c\xd7\x3b\xfc\x92\x97\xde\x06\x0c\x2c\x68\x61\x34\
        \xe7\xe2\xe9\x07\x15\xf6\x5f\x15\xcb\x3a\x8f\x55\x08\xd5\xfc\x43\xda\x6c\x83\x17\x19\x09\x8a\x7d\
        \xae\xbb\xf8\xc9\x15\x69\x0a\xaa\xf8\x56\x1c\xa0\xec\xc2\x8b\x0b\xef\x6b\xab\xb8\x3b\x7f\xe8\x0a\
        \x0c\x42\x82\x31\xcb\x2a\x69\x58\xbf\x0d\xfa\x62\x34\x87\x81\x86\x8f\x3b\x0e\x77\x95\xb2\x39\x9f\
        \xff\x4e\x97\x0f\xb8\xef\xef\xd4\x43\x2d\x8f\xdc\x10\x4c\xe4\x2a\x3a\x98\xe6\xbb\xbd\x11\x77\x9b\
        \xf5\xcf\xf2\x81\x71\x0d\x12\xcd\xa6\x90\x97\xd6\x51\x46\x48\x13\x49\xb1\x67\x8e\x15\x8b\x2c\xc3\
        \x14\x68\x86\x8d\x61\x90\xf2\xa9\xb3\x15\x32\xd3\xf0\xde\x02\xcf\xdd\xb4\x16\xfe\x75\xda\x83\xea\
        \x68\x57\xcd\x17\xdb\x67\x12\xf9\x5d\x8f\x74\xcf\x18\xf4\x99\xb3\xe7\xcf\xbf\x0e\x84\x19\x43\xe1\
        \xd1\x2e\xdb\x34\x5d\xfb\x1a\x60\xee\x18\xe3\x0b\x82\xc4\x6b\x1b\xa9\xd4\xfd\xd3\xfd\x29\x24\xaf\
        \x1c\x12\xab\xbe\x71\x8f\x2b\xfa\xbb\x1d\xeb\x32\xbe\xad\x5e\xb7\xfb\x8d\x1e\xac\xd8\x45\x36\x28\
        \xc3\x81\x84\x1f\x24\xd8\xcc\xa9\x8e\x9f\xe8\x5a\x20\xa4\x10\x10\xe1\xf9\x01\xe0\xc7\x26\x24\x49\
        \x92\x24\x49\x92\x49\x12\x49\x92\x24\x49\xd6\x49\x02\x01";

    /// The plain bytes of the libzstd fixtures: 56 of every 64 bytes are the record counter.
    pub(crate) fn libzstd_sample(len: usize) -> Vec<u8> {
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
    fn libzstd_terrain_packets_still_decode() {
        let plain = libzstd_sample(2048);
        // Level 1 is the terrain writer's level, level 5 the legacy one; both carry the content size.
        for frame in [LIBZSTD_L1, LIBZSTD_L5] {
            assert!(frame.starts_with(&ZSTD_MAGIC));
            assert_eq!(
                structured_zstd::decoding::read_frame_content_size(frame).unwrap(),
                structured_zstd::decoding::FrameContentSize::Known(plain.len() as u64)
            );
            assert_eq!(maybe_decompress_zstd(frame.to_vec()).unwrap(), plain);
        }
    }

    #[test]
    fn terrain_zstd_roundtrip_and_raw_compat() {
        let mut raw = vec![0u8; 65536];
        for (i, b) in raw.iter_mut().enumerate() {
            *b = ((i * 31) ^ (i >> 4)) as u8;
        }
        // Raw uncompressed bytes pass through unchanged.
        assert_eq!(maybe_decompress_zstd(raw.clone()).unwrap(), raw);
        // Zstd level-1 and legacy level-5 compressed bytes carry the magic and round-trip byte-for-byte.
        for level in [1, 5] {
            let compressed = structured_zstd::encoding::compress_slice_to_vec(&raw, structured_zstd::encoding::CompressionLevel::from_level(level));
            // As libzstd's one-shot encoder: the content size is in the frame header.
            assert_eq!(
                structured_zstd::decoding::read_frame_content_size(&compressed).unwrap(),
                structured_zstd::decoding::FrameContentSize::Known(raw.len() as u64)
            );
            assert!(compressed.starts_with(&ZSTD_MAGIC));
            assert!(compressed.len() < raw.len());
            assert_eq!(maybe_decompress_zstd(compressed).unwrap(), raw);
        }
    }

    #[test]
    #[ignore = "requires installed D2R CASC (D2R_GAME_FILES); CPU only"]
    fn direct_parallel_terrain_matches_serial_byte_for_byte() {
        let gf = d2r_assets::gamefiles::require();
        let t0 = std::time::Instant::now();
        let par = build_biome_direct(ACT1_OUTDOORS, gf).expect("parallel direct build");
        let par_ms = t0.elapsed().as_secs_f64() * 1e3;
        let t1 = std::time::Instant::now();
        let ser = build_biome_form(ACT1_OUTDOORS, Form::Stored, &mut |rel: &str| gf.read(rel).map(Arc::from), &mut |_, _| {}).expect("serial build");
        let ser_ms = t1.elapsed().as_secs_f64() * 1e3;
        eprintln!("terrain direct parallel: {} B in {:.1} ms vs serial {:.1} ms ({:.2}x)", par.len(), par_ms, ser_ms, ser_ms / par_ms.max(0.1));
        assert_eq!(par.as_ref(), ser.as_slice(), "direct parallel packet must be byte-for-byte identical to serial");
    }
}

/// root 1209: damaged Zstd input is an error, never a panic, and the uncompressed fallback the
/// preparer writes after an encoder panic reads back unchanged.
#[cfg(test)]
mod panic_guard_tests {
    use super::*;

    fn damaged_frames() -> (Vec<u8>, Vec<Vec<u8>>) {
        let plain: Vec<u8> = (0..20_000u32).flat_map(|i| (i.wrapping_mul(2_654_435_761) >> 7).to_le_bytes()).collect();
        let good = structured_zstd::encoding::compress_slice_to_vec(&plain, structured_zstd::encoding::CompressionLevel::from_level(1));
        let truncated = good[..good.len() / 2].to_vec();
        let mut garbage = ZSTD_MAGIC.to_vec();
        garbage.extend_from_slice(&[0xFF; 64]);
        let mut flipped = good.clone();
        let mid = flipped.len() / 2;
        flipped[mid] ^= 0x55;
        (plain, vec![truncated, garbage, flipped])
    }

    #[test]
    fn damaged_terrain_zstd_is_an_error_and_raw_reads_back() {
        let (plain, damaged) = damaged_frames();
        assert!(maybe_decompress_zstd(damaged[0].clone()).is_err(), "truncated frame");
        assert!(maybe_decompress_zstd(damaged[1].clone()).is_err(), "garbage after the magic");
        // A flipped byte must not panic; whatever it decodes to, the packet checks downstream refuse it.
        // The content checksum is not checked (ContentChecksum::None), so it may decode.
        let _ = maybe_decompress_zstd(damaged[2].clone());
        assert_eq!(maybe_decompress_zstd(plain.clone()).unwrap(), plain);
    }
}

#[cfg(test)]
mod source_identity_tests {
    use super::*;

    /// deps 1209 lh-grass (CPU test): the base source identity is stable for equal inputs (read
    /// order and repeated reads do not matter) and changes with the stem, form, data block word, a file
    /// path, a content key and the file list; the prepared identity follows the entry kind and outputs.
    #[test]
    fn base_source_identity_is_stable_and_field_sensitive() {
        let files = || vec![("data/a.json".to_owned(), [1u8; 16]), ("data/b.texture".to_owned(), [2u8; 16])];
        let id = source_identity("Act1_Outdoors", Form::Stored, "high", files());
        assert!(id.starts_with("casc;"), "{id}");
        let mut shuffled = files();
        shuffled.reverse();
        shuffled.push(("data/a.json".to_owned(), [1u8; 16]));
        assert_eq!(source_identity("act1_outdoors", Form::Stored, "high", shuffled), id, "order, repeats and stem case");
        let mut other_key = files();
        other_key[1].1[15] ^= 1;
        let mut other_path = files();
        other_path[0].0 = "data/c.json".to_owned();
        for other in [
            source_identity("act2_outdoors", Form::Stored, "high", files()),
            source_identity("act1_outdoors", Form::Rgba8, "high", files()),
            source_identity("act1_outdoors", Form::Stored, "low", files()),
            source_identity("act1_outdoors", Form::Stored, "high", other_key),
            source_identity("act1_outdoors", Form::Stored, "high", other_path),
            source_identity("act1_outdoors", Form::Stored, "high", files()[..1].to_vec()),
        ] {
            assert_ne!(other, id);
        }

        let entry = |kind: &str, sha: &str| d2r_assets::prepared::Entry {
            kind: kind.into(),
            dir: std::path::PathBuf::new(),
            files: [(PACKET.to_owned(), (10u64, sha.to_owned()))].into_iter().collect(),
            converted: false,
            seconds: 0.0,
        };
        let prepared = prepared_identity(&entry("terrain-base-act1_outdoors", "aa"));
        assert_eq!(prepared_identity(&entry("terrain-base-act1_outdoors", "aa")), prepared);
        assert_ne!(prepared_identity(&entry("terrain-base-act1_outdoors", "ab")), prepared);
        assert_ne!(prepared_identity(&entry("terrain-base-act2_outdoors", "aa")), prepared);
        assert_ne!(prepared, id);
    }

    #[test]
    fn biome_bases_preserves_fallback_identity_across_release_idle() {
        use crate::generation::terrain_cache::{HEADER_BYTES, MAGIC, RING_DIMENSION, UNIQUE_BASE};
        let minimal_base = || -> Arc<[u8]> {
            let mut raw = vec![0u8; HEADER_BYTES];
            raw[..8].copy_from_slice(MAGIC);
            raw[8..12].copy_from_slice(&RING_DIMENSION.to_le_bytes());
            raw[12..16].copy_from_slice(&RING_DIMENSION.to_le_bytes());
            raw.extend_from_slice(&1u32.to_le_bytes());
            for v in [10u32, 2, 2, 1, 1, 0] {
                raw.extend_from_slice(&v.to_le_bytes());
            }
            raw.extend_from_slice(&16u32.to_le_bytes());
            raw.extend_from_slice(&[5u8; 16]);
            raw.into()
        };
        let bases = BiomeBases::default();
        let first = bases
            .load_with("act2_desert", || Ok((minimal_base(), Arc::from(""), "test")))
            .unwrap();
        assert!(first.identity().starts_with(UNIQUE_BASE));
        assert_eq!(bases.resident(), vec![Arc::from("act2_desert")]);
        let freed = bases.release_idle();
        assert_eq!(freed, first.byte_len());
        assert!(bases.resident().is_empty());
        let second = bases
            .load_with("act2_desert", || Ok((minimal_base(), Arc::from(""), "test")))
            .unwrap();
        assert_eq!(second.identity(), first.identity(), "fallback biome base identity must stay identical across release_idle");
    }

    #[test]
    fn biome_bases_release_idle_except_keeps_only_pinned_biome() {
        use crate::generation::terrain_cache::{BasePacket, HEADER_BYTES, MAGIC, RING_DIMENSION};
        let minimal_base = |fill: u8| -> Arc<[u8]> {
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
        };
        let bases = BiomeBases::default();
        let desert = bases
            .load_with("act2_desert", || Ok((minimal_base(1), Arc::from("src-desert"), "test")))
            .unwrap();
        let jungle = bases
            .load_with("act3_jungle", || Ok((minimal_base(2), Arc::from("src-jungle"), "test")))
            .unwrap();
        let lava_first = Arc::new(BasePacket::parse_named(minimal_base(3), Arc::from("src-lava")).unwrap());
        let lava_dup = Arc::new(BasePacket::parse_named(minimal_base(4), Arc::from("src-lava-dup")).unwrap());
        bases.insert_prewarmed("act4_lava", lava_first.clone());
        bases.insert_prewarmed("act4_lava", lava_dup);
        let lava_hit = bases.load_with("act4_lava", || panic!("prewarmed biome must hit cache")).unwrap();
        assert!(Arc::ptr_eq(&lava_hit, &lava_first), "insert_prewarmed must not overwrite an existing entry");
        assert_eq!(bases.resident(), vec![Arc::from("act2_desert"), Arc::from("act3_jungle"), Arc::from("act4_lava")]);

        let freed = bases.release_idle_except(Some("act2_desert"));
        assert_eq!(freed, jungle.byte_len() + lava_first.byte_len());
        assert_eq!(bases.resident(), vec![Arc::from("act2_desert")]);
        let desert_hit = bases.load_with("act2_desert", || panic!("pinned biome must stay resident")).unwrap();
        assert!(Arc::ptr_eq(&desert_hit, &desert));

        let freed_rest = bases.release_idle();
        assert_eq!(freed_rest, desert.byte_len());
        assert!(bases.resident().is_empty());
    }
}
