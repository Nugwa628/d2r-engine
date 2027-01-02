//! arrow GameFiles: the runtime's one source of original game files.
//!
//! When active, every original `data/...` file is read from the installed D2R CASC storage
//! (pure-Rust casc-reader, [`crate::casc`]) through a local mirror `<cache>/game/data/...`: a file is
//! extracted the first time it is asked for, then read from the mirror. The mirror manifest
//! (`<cache>/game/manifest.tsv`, `path <TAB> CASC content key`) is a cache key, not an
//! admission check: an entry whose content key differs from the storage (a game patch) is
//! extracted again. The reader authenticates the current install and resolves every requested
//! original through its full encoding and content keys; it hashes every decoded file against its content
//! key only with `D2R_CASC_VERIFY=1` (casc-reader-switch: the casc-reader `verify` option, off by default).
//!
//! Inactive (no [`init`]), every helper falls back to the caller's legacy extraction roots,
//! so the repository's reference paths stay selectable for comparison runs.
//!
//! Activation: `D2R_GAME_FILES=<cache dir>` (see [`init_from_env`]); the installed
//! storage is located by [`CascSource::locate`] (`D2R_GAME`).
use crate::casc::{CascEntry, CascSource};
use crate::gamefiles_index;
use crate::gamefiles_index::{OverlayFile, OverlayIndex};
use crate::skill_identity::SkillIdentity;
use crate::{Error, Result};
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub const ENV: &str = "D2R_GAME_FILES";
/// Opt-in legacy loose disk mirror under `<cache>/game/data/...` (default OFF: serve bytes directly
/// from the CASC storage in memory with a bounded LRU cache). Set `D2R_GAME_FILES_MIRROR=1` to
/// restore disk mirror extraction (`D2R_GAME_FILES_OFFLINE=1` also uses the mirror).
pub const MIRROR_ENV: &str = "D2R_GAME_FILES_MIRROR";
/// Bounded in-memory LRU cache cap in MiB for direct CASC reads (default 64 MiB; 0 disables).
pub const MEM_CACHE_MIB_ENV: &str = "D2R_GAME_FILES_MEM_MIB";
const DEFAULT_MEM_CACHE_MIB: usize = 64;
/// Single files larger than this (e.g. 76 MiB shader containers) bypass the in-memory cache so
/// they do not evict hot tables, models, textures, and audio.
const MAX_MEM_CACHE_ENTRY_BYTES: usize = 16 << 20;
/// engine-hygiene 2026-12-10: a mirror extraction of a file larger than this goes through the media source
/// ([`CascSource::open_media`], [`CascSource::extract_to`]). The storage reader's default admission is
/// 128 MiB of encoded span and 512 MiB of output, so the installed movies (158 to 534 MB) fail an ordinary read;
/// the margin below 128 MiB covers the BLTE headers of a stored (uncompressed) file. casc-reader-switch:
/// casc-reader has no streaming read, so the media source holds such a file whole once while it is written.
pub const STREAM_BYTES: u64 = 100 << 20;

/// loadhash: whether storage bytes differ from the catalogue row `(ckey, size)` of their path.
/// `verified` is the content key of the ENCODING row the reader decoded the bytes from (`Some` for a single-span
/// file, the only kind the catalogue lists as available). The bytes are bound to that key by the lookup and the
/// decoded size, so a read is checked by its size and a 16-byte key compare, without hashing the bytes: equal keys
/// pass, a different key (a catalogue from another build) fails. Only a read without a decode key (`None`, a joined
/// file) is hashed against the catalogue key, as that key is its only identity. This replaces the per-read MD5 and
/// folds in `D2R_CASC_SINGLE_MD5` (removed). casc-reader-switch: `verified` is the content key of the
/// storage's own catalogue row of the path, and casc-reader checks every decoded span against its ENCODING content
/// key, so the compare ties the cached catalogue row to the opened build.
pub(crate) fn catalogue_mismatch(bytes: &[u8], verified: Option<[u8; 16]>, ckey: &[u8; 16], size: u64) -> bool {
    use md5::{Digest, Md5};
    bytes.len() as u64 != size
        || match verified {
            Some(key) => key != *ckey,
            None => <[u8; 16]>::from(Md5::digest(bytes)) != *ckey,
        }
}

/// True when the legacy loose `<cache>/game/data/...` disk mirror is enabled (`D2R_GAME_FILES_MIRROR=1`
/// or `D2R_GAME_FILES_OFFLINE=1`). Default is `false` (direct in-memory CASC reads).
pub fn mirror_enabled() -> bool {
    offline() || std::env::var_os(MIRROR_ENV).is_some_and(|v| v == "1")
}

fn mem_cache_cap_bytes() -> usize {
    let mib = std::env::var(MEM_CACHE_MIB_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_MEM_CACHE_MIB);
    mib.saturating_mul(1 << 20)
}

struct MemCache {
    entries: HashMap<String, (u64, Arc<[u8]>)>,
    bytes: usize,
    cap: usize,
    max_entry: usize,
    clock: u64,
    evictions: u64,
}

impl MemCache {
    fn new(cap: usize, max_entry: usize) -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            cap,
            max_entry,
            clock: 0,
            evictions: 0,
        }
    }

    fn get(&mut self, key: &str) -> Option<Arc<[u8]>> {
        let entry = self.entries.get_mut(key)?;
        self.clock = self.clock.wrapping_add(1);
        entry.0 = self.clock;
        Some(Arc::clone(&entry.1))
    }

    fn insert(&mut self, key: String, bytes: Arc<[u8]>) {
        let len = bytes.len();
        if self.cap == 0 || len > self.max_entry || len > self.cap {
            return;
        }
        if let Some((_, old)) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(old.len());
        }
        if self.bytes.saturating_add(len) > self.cap {
            let target = self.cap.saturating_sub(len).min(self.cap * 7 / 8);
            let mut order: Vec<(u64, String)> = self
                .entries
                .iter()
                .map(|(k, (stamp, _))| (*stamp, k.clone()))
                .collect();
            order.sort_unstable_by_key(|(stamp, _)| *stamp);
            for (_, k) in order {
                if self.bytes <= target {
                    break;
                }
                if let Some((_, evicted)) = self.entries.remove(&k) {
                    self.bytes = self.bytes.saturating_sub(evicted.len());
                    self.evictions += 1;
                }
            }
        }
        self.clock = self.clock.wrapping_add(1);
        self.bytes += len;
        self.entries.insert(key, (self.clock, bytes));
    }

    fn trim_to(&mut self, target: usize) -> usize {
        let before = self.bytes;
        if self.bytes <= target {
            return 0;
        }
        if target == 0 {
            self.evictions += self.entries.len() as u64;
            self.entries.clear();
            self.entries.shrink_to_fit();
            self.bytes = 0;
            return before;
        }
        let mut order: Vec<(u64, String)> = self
            .entries
            .iter()
            .map(|(k, (stamp, _))| (*stamp, k.clone()))
            .collect();
        order.sort_unstable_by_key(|(stamp, _)| *stamp);
        for (_, k) in order {
            if self.bytes <= target {
                break;
            }
            if let Some((_, evicted)) = self.entries.remove(&k) {
                self.bytes = self.bytes.saturating_sub(evicted.len());
                self.evictions += 1;
            }
        }
        self.entries.shrink_to_fit();
        before.saturating_sub(self.bytes)
    }
}

pub struct GameFiles {
    overlays: OnceLock<OverlayIndex>,
    /// Retail-row identity of the skills, computed on first use once overlays are mounted.
    skill_identity: OnceLock<SkillIdentity>,
    mirror: PathBuf,
    /// `None` offline (`D2R_GAME_FILES_OFFLINE=1`): the mirror alone serves every file.
    casc: Mutex<Option<CascSource>>,
    /// prep W3b: game folder to open on the first miss when the storage
    /// index came from the on-disk cache. Retain any failure for later readers.
    lazy: Mutex<Option<std::result::Result<PathBuf, String>>>,
    /// Lower-case `data/...` path -> (content key, size) of every storage file.
    index: HashMap<String, ([u8; 16], u64)>,
    /// Mirror manifest: path -> content key hex of the extracted copy (used only when `mirror_enabled()`).
    manifest: Mutex<HashMap<String, String>>,
    /// `manifest.tsv` kept open for the appends of the extractions (mirror mode only).
    manifest_log: Mutex<Option<std::fs::File>>,
    /// Bounded in-memory LRU cache for direct CASC reads (default mode).
    mem: Mutex<MemCache>,
    /// engine-hygiene 2026-12-10: the media source of large mirror extractions ([`STREAM_BYTES`]), opened on the
    /// first one; its lock also lets one such extraction run at a time.
    media: Mutex<Option<std::result::Result<CascSource, String>>>,
    stats: Mutex<Stats>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub hits: u64,
    pub extracted: u64,
    pub extracted_bytes: u64,
    pub stale: u64,
    pub absent: u64,
}

static ACTIVE: OnceLock<GameFiles> = OnceLock::new();

fn hex(k: &[u8; 16]) -> String {
    k.iter().map(|b| format!("{b:02x}")).collect()
}

/// Normalised lower-case `data/...` path, or `None` for anything else.
pub fn normal(rel: &str) -> Option<String> {
    let r = rel.replace('\\', "/").to_ascii_lowercase();
    let r = r.strip_prefix("data:").unwrap_or(&r).trim_start_matches('/').to_owned();
    (r.starts_with("data/") && !r.split('/').any(|p| p.is_empty() || p == "." || p == ".." || p.contains(':'))).then_some(r)
}

/// `D2R_MIRROR_PARALLEL=0` restores the serial mirror miss (one extraction at a time under the
/// storage lock) and the file check before every read.
pub const MIRROR_PARALLEL_ENV: &str = "D2R_MIRROR_PARALLEL";
fn parallel_misses() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var(MIRROR_PARALLEL_ENV).is_ok_and(|v| v.trim() == "0"))
}

/// The folder of a mirror file is created once per run, not for each of its files (a folder walk
/// per extracted file before: 5.5 CPU-s of a first-time character-select open with 3700 files). A folder removed
/// during the run is made again by the write that misses it. `D2R_MIRROR_DIR_ONCE=0`: created for every file.
fn made_dir(d: &Path) -> io::Result<()> {
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| !std::env::var("D2R_MIRROR_DIR_ONCE").is_ok_and(|v| v.trim() == "0")) {
        return std::fs::create_dir_all(d);
    }
    static MADE: Mutex<Option<std::collections::HashSet<PathBuf>>> = Mutex::new(None);
    if MADE.lock().unwrap().as_ref().is_some_and(|s| s.contains(d)) {
        return Ok(());
    }
    std::fs::create_dir_all(d)?;
    MADE.lock().unwrap().get_or_insert_with(Default::default).insert(d.to_owned());
    Ok(())
}

/// Writes a mirror file; a folder that [`made_dir`] remembers but that is gone is made again.
fn write_made(file: &Path, bytes: &[u8]) -> io::Result<()> {
    match std::fs::write(file, bytes) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => match file.parent() {
            Some(d) => std::fs::create_dir_all(d).and_then(|_| std::fs::write(file, bytes)),
            None => Err(e),
        },
        r => r,
    }
}

/// `D2R_GAME_FILES_OFFLINE=1`: serve from the mirror only (see [`init`]).
pub fn offline() -> bool {
    std::env::var_os("D2R_GAME_FILES_OFFLINE").is_some_and(|v| !v.is_empty() && v != "0")
}

/// Activate GameFiles with the mirror under `cache` (idempotent for the same cache).
pub fn init(cache: &Path) -> Result<&'static GameFiles> {
    if let Some(g) = ACTIVE.get() {
        return if g.mirror == cache.join("game") { Ok(g) } else { Err(Error(format!("GameFiles already active at {}", g.mirror.display()))) };
    }
    let mirror = cache.join("game");
    if offline() {
        // Bundled mirror only (private test packages): no installed source or game version.
        let mut index = HashMap::new();
        let mut manifest = HashMap::new();
        let text = std::fs::read_to_string(mirror.join("manifest.tsv")).map_err(|e| Error(format!("offline game files: {}: {e}", mirror.join("manifest.tsv").display())))?;
        for l in text.lines() {
            if let Some((p, k)) = l.split_once('\t') {
                let mut key = [0u8; 16];
                for (i, b) in key.iter_mut().enumerate() {
                    *b = k.get(2 * i..2 * i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()).unwrap_or(0);
                }
                index.insert(p.to_owned(), (key, 0));
                manifest.insert(p.to_owned(), hex(&key));
            }
        }
        eprintln!("gamefiles: OFFLINE mirror {} ({} files; the D2R install is not used)", mirror.display(), index.len());
        let g = GameFiles { overlays: OnceLock::new(), skill_identity: OnceLock::new(), mirror, casc: Mutex::new(None), lazy: Mutex::new(None), index, manifest: Mutex::new(manifest), manifest_log: Mutex::new(None), mem: Mutex::new(MemCache::new(0, 0)), media: Mutex::new(None), stats: Mutex::new(Stats::default()) };
        let _ = ACTIVE.set(g);
        return Ok(ACTIVE.get().unwrap());
    }
    let game = CascSource::locate_game();
    let t = std::time::Instant::now();
    // prep W3b: the storage index of this installed build from the on-disk cache; on any
    // miss the storage is enumerated as before and the cache rewritten (never refuses).
    let key = gamefiles_index::build_key(&game);
    let cached = match &key {
        Some(k) => gamefiles_index::load(&mirror, k),
        None => Err("no build identity".into()),
    };
    let (casc, index, how) = match cached {
        Ok(index) => (None, index, "index cache".to_owned()),
        Err(why) => {
            let mut casc = CascSource::open(&game)?;
            let list: Vec<CascEntry> = casc.list()?;
            casc.prepare_keys()?;
            let index: HashMap<String, ([u8; 16], u64)> = list.into_iter().filter(|e| e.available).map(|e| (e.path, (e.ckey, e.size))).collect();
            let stored = match &key {
                Some(k) => match gamefiles_index::store(&mirror, k, &index) {
                    Ok(_) => "stored".to_owned(),
                    Err(e) => format!("not stored: {e}"),
                },
                None => "not stored".to_owned(),
            };
            (Some(casc), index, format!("enumerated; index cache {why}, {stored}"))
        }
    };
    std::fs::create_dir_all(&mirror).map_err(|e| Error(format!("{}: {e}", mirror.display())))?;
    let use_mirror = mirror_enabled();
    let mut manifest = HashMap::new();
    if use_mirror {
        if let Ok(text) = std::fs::read_to_string(mirror.join("manifest.tsv")) {
            for l in text.lines() {
                if let Some((p, k)) = l.split_once('\t') {
                    manifest.insert(p.to_owned(), k.to_owned());
                }
            }
        }
    }
    let mem_cap = if use_mirror { 0 } else { mem_cache_cap_bytes() };
    if use_mirror {
        eprintln!(
            "gamefiles: {} storage files from {} using casc-reader-rs/ada365cb in {:.0} ms ({how}); mirror {} ({} cached)",
            index.len(),
            game.display(),
            t.elapsed().as_secs_f64() * 1e3,
            mirror.display(),
            manifest.len()
        );
    } else {
        eprintln!(
            "gamefiles: {} storage files from {} using casc-reader-rs/ada365cb in {:.0} ms ({how}); direct in-memory CASC ({} MiB LRU; {MIRROR_ENV}=1: disk mirror)",
            index.len(),
            game.display(),
            t.elapsed().as_secs_f64() * 1e3,
            mem_cap >> 20
        );
    }
    let lazy = if casc.is_none() { Some(Ok(game)) } else { None };
    let warm = lazy.is_some() && warm_open();
    let g = GameFiles {
        overlays: OnceLock::new(), skill_identity: OnceLock::new(),
        mirror,
        casc: Mutex::new(casc),
        lazy: Mutex::new(lazy),
        index,
        manifest: Mutex::new(manifest),
        manifest_log: Mutex::new(None),
        mem: Mutex::new(MemCache::new(mem_cap, MAX_MEM_CACHE_ENTRY_BYTES)),
        media: Mutex::new(None),
        stats: Mutex::new(Stats::default()),
    };
    let _ = ACTIVE.set(g);
    let g = ACTIVE.get().unwrap();
    if warm {
        // hitch: open the storage now on a background thread, so the first mirror miss in play
        // (a sound, a texture) does not pay the open on whichever thread misses first.
        let _ = std::thread::Builder::new().name("gamefiles storage open".into()).spawn(move || {
            g.open_storage();
        });
    }
    Ok(g)
}

/// hitch: the lazy storage open runs on a background thread at [`init`] (`D2R_GAMEFILES_WARM_OPEN=0`: off,
/// the storage then opens on the first mirror miss as before).
pub fn warm_open() -> bool {
    std::env::var("D2R_GAMEFILES_WARM_OPEN").map_or(true, |v| v != "0")
}

/// [`init`] with `D2R_GAME_FILES` when it is set; `Ok(None)` when it is not.
pub fn init_from_env() -> Result<Option<&'static GameFiles>> {
    match std::env::var_os(ENV) {
        Some(c) if !c.is_empty() => init(Path::new(&c)).map(Some),
        _ => Ok(None),
    }
}

pub fn active() -> Option<&'static GameFiles> {
    ACTIVE.get()
}

/// The installed game files for a test that reads them: the active ones, else [`init_from_env`], panicking when
/// `D2R_GAME_FILES` is unset or the storage does not open, so the test fails instead of skipping.
pub fn require() -> &'static GameFiles {
    if let Some(g) = active() {
        return g;
    }
    match init_from_env() {
        Ok(Some(g)) => g,
        Ok(None) => panic!("{ENV} is not set: this test reads the installed game files"),
        Err(e) => panic!("{ENV}: {}", e.0),
    }
}

impl GameFiles {
    /// Mount all roots once before loading assets. Names are fixed at mount, bytes are read live.
    pub fn mount_overlays(&self, roots: &[d2_mod::ResolvedAssetOverlay]) -> Result<()> {
        if roots.is_empty() {
            return Ok(());
        }
        let files = gamefiles_index::overlay_index(roots)?;
        self.overlays.set(files).map_err(|_| Error("asset overlays already mounted".into()))
    }

    /// Resolve enabled directory mods in load order from their mod.toml files and mount them once.
    pub fn mount_mod_overlays(&self, manager: &d2_mod::ModManager) -> Result<()> {
        let dirs: HashMap<_, _> = manager.statuses().into_iter().filter_map(|status| {
            match status.source {
                d2_mod::ModSource::Directory(dir) => Some((status.id, dir)),
                _ => None,
            }
        }).collect();
        let mut mods = Vec::new();
        for id in manager.enabled_mods() {
            let Some(dir) = dirs.get(id) else { continue };
            let manifest = d2_mod::ModManifest::load_from_file(&dir.join("mod.toml"))
                .map_err(|e| Error(format!("{}: {e}", dir.display())))?;
            if manifest.id != id.as_str() {
                return Err(Error(format!("mod identity changed at {}", dir.display())));
            }
            mods.push((dir.as_path(), manifest));
        }
        let roots = d2_mod::resolve_asset_overlays(mods.iter().map(|(dir, m)| (*dir, m)))
            .map_err(|e| Error(e.to_string()))?;
        for root in &roots {
            let base = mods[root.mod_order].0.canonicalize().map_err(|e| Error(e.to_string()))?;
            if !root.dir.canonicalize().map_err(|e| Error(e.to_string()))?.starts_with(base) {
                return Err(Error(format!("overlay outside mod directory: {}", root.dir.display())));
            }
        }
        self.mount_overlays(&roots)
    }

    /// Whether any asset overlay or global asset hook is active.
    pub fn has_overlays(&self) -> bool {
        self.overlays.get().is_some() || crate::mod_hooks::has_global_asset_hooks()
    }

    /// Whether `rel` is supplied by a mounted asset overlay or altered by an asset hook.
    pub fn is_overlay(&self, rel: &str) -> bool {
        if self.overlay(rel).is_some() {
            return true;
        }
        if !crate::mod_hooks::has_global_asset_hooks() || crate::mod_hooks::inside_asset_hook() {
            return false;
        }
        let Some(path) = normal(rel) else { return false };
        if path == "data/global/excel/skills.txt" {
            return self.skill_identity().skills_changed;
        }
        matches!((self.read(&path), self.read_base(&path)), (Ok(a), Ok(b)) if a != b)
    }

    pub(crate) fn overlay(&self, rel: &str) -> Option<(&str, &OverlayFile)> {
        let files = self.overlays.get()?;
        let rel = rel.get(..5).filter(|p| p.eq_ignore_ascii_case("data:")).map_or(rel, |_| &rel[5..]);
        let name = d2_mod::normalize_virtual_asset_path(rel).ok()?;
        files.get_key_value(&name).map(|(k, v)| (k.as_str(), v))
    }

    /// Which skill ids still carry their retail rows under mounted overlays (all of them without overlays).
    pub fn skill_identity(&self) -> &SkillIdentity {
        if !self.has_overlays() {
            return SkillIdentity::vanilla_ref();
        }
        if crate::mod_hooks::inside_asset_hook() {
            static UNAVAILABLE: OnceLock<SkillIdentity> = OnceLock::new();
            return UNAVAILABLE.get_or_init(SkillIdentity::none_retail);
        }
        self.skill_identity.get_or_init(|| {
            SkillIdentity::from_game_files(self).unwrap_or_else(|e| {
                eprintln!("gamefiles: skill identity unavailable, no skill is treated as retail: {e}");
                SkillIdentity::none_retail()
            })
        })
    }

    /// Folder whose `data/` subtree mirrors the storage (use as an extraction root).
    pub fn mirror(&self) -> &Path {
        &self.mirror
    }
    pub fn stats(&self) -> Stats {
        *self.stats.lock().unwrap()
    }
    /// Membership in the mounted overlay or installed catalogue.
    pub fn contains(&self, rel: &str) -> bool {
        self.overlay(rel).is_some() || normal(rel).is_some_and(|r| self.index.contains_key(&r))
    }
    /// Raw content key in hex, synthesized from the virtual name and bytes for loose files.
    pub fn content_key(&self, rel: &str) -> Option<String> {
        self.raw_key(rel, None).map(|k| hex(&k))
    }
    /// Raw content key, excluding damaged all-zero offline keys.
    pub fn content_key_bytes(&self, rel: &str) -> Option<[u8; 16]> {
        self.raw_key(rel, None).filter(|k| *k != [0; 16])
    }
    pub(crate) fn raw_key(&self, rel: &str, bytes: Option<&[u8]>) -> Option<[u8; 16]> {
        if let Some((name, file)) = self.overlay(rel) {
            return Some(match bytes {
                Some(b) => OverlayFile::key(name, b),
                None => OverlayFile::key(name, &file.read().ok()?),
            });
        }
        normal(rel).and_then(|r| self.index.get(&r).map(|(k, _)| *k))
    }
    /// Compare with current loose bytes or with the indexed CASC size and MD5.
    pub fn holds_bytes(&self, rel: &str, bytes: &[u8]) -> bool {
        use md5::{Digest, Md5};
        if let Some((_, file)) = self.overlay(rel) {
            return file.read().is_ok_and(|current| current == bytes);
        }
        normal(rel).and_then(|r| self.index.get(&r)).is_some_and(|(ckey, size)| {
            *ckey != [0; 16] && bytes.len() as u64 == *size && <[u8; 16]>::from(Md5::digest(bytes)) == *ckey
        })
    }
    /// Every visible normalized path once, including paths added by overlays.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        let added = self.overlays.get().into_iter().flat_map(|files| files.keys())
            .filter(|name| !self.index.contains_key(*name));
        self.index.keys().chain(added).map(String::as_str)
    }
    /// Loose overlay path or mirror path, extracting the storage file when needed.
    pub fn ensure(&self, rel: &str) -> Option<PathBuf> {
        match self.ensure_path(rel) {
            Ok(path) => Some(path),
            Err(err) => {
                if err.kind() != io::ErrorKind::NotFound {
                    eprintln!("gamefiles: {err}");
                }
                None
            }
        }
    }

    fn ensure_path(&self, rel: &str) -> io::Result<PathBuf> {
        if let Some((_, file)) = self.overlay(rel) {
            return file.checked_path();
        }
        if !mirror_enabled() {
            eprintln!("gamefiles: WARN legacy path-based ensure({rel}) extracted to disk mirror while {MIRROR_ENV} is off");
        }
        self.ensure_bytes(rel, false).map(|(path, _)| path)
    }

    /// The mirror path of `rel` and, when `keep` is set, the file's bytes if this call had them in hand (a read
    /// hit or a fresh extraction), so a reader does not open the file a second time.
    fn ensure_bytes(&self, rel: &str, keep: bool) -> io::Result<(PathBuf, Option<Vec<u8>>)> {
        let r = normal(rel).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput,
            format!("{rel}: invalid original resource path")))?;
        let Some((ckey, size)) = self.index.get(&r) else {
            if offline() {
                eprintln!("OFFLINE MISSING: {r}");
            }
            self.stats.lock().unwrap().absent += 1;
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("{r}: not in the game storage")));
        };
        let want = hex(ckey);
        let path = self.mirror.join(&r);
        let parallel = parallel_misses();
        // hitch: the manifest lock is held only for the look-up and the insert, never across the storage
        // open or an extraction, so a mirror hit on one thread never waits behind another thread's miss.
        // The look-up is its own statement. As the scrutinee of the `match` its guard lived to the
        // end of the match, so the manifest lock was held across the file check of every hit and the loader
        // threads of a join queued behind each other here.
        let listed = self.manifest.lock().unwrap().get(&r).map(|k| *k == want);
        match listed {
            // A reader opens the listed file at once; only a missing file falls through to the
            // extraction (one file open per read hit instead of a file check and an open).
            Some(true) if keep && parallel => match std::fs::read(&path) {
                Ok(bytes) => {
                    self.stats.lock().unwrap().hits += 1;
                    return Ok((path, Some(bytes)));
                }
                Err(_) if !path.is_file() => self.stats.lock().unwrap().stale += 1,
                Err(e) => return Err(io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
            },
            Some(true) if path.is_file() => {
                self.stats.lock().unwrap().hits += 1;
                return Ok((path, None));
            }
            Some(_) => self.stats.lock().unwrap().stale += 1,
            None => {}
        }
        let mut casc = self.casc.lock().unwrap();
        // Another thread may have extracted the file while this one waited for the storage.
        let listed = self.manifest.lock().unwrap().get(&r).is_some_and(|k| *k == want);
        if listed && path.is_file() {
            self.stats.lock().unwrap().hits += 1;
            return Ok((path, None));
        }
        self.open_lazy(&mut casc, &r)?;
        let _h = crate::hitch::span(format!("game storage extract {r}"));
        let Some(source) = casc.as_mut() else {
            eprintln!("OFFLINE MISSING: {r}");
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("{r}: missing from the offline mirror")));
        };
        if *size > STREAM_BYTES {
            let game = source.game().to_path_buf();
            drop(casc);
            self.stream_extract(&r, &path, &want, ckey, *size, &game)?;
            return Ok((path, None));
        }
        // The storage lock covers only the open. Each extraction reads the open storage through its
        // own reader (the storage is shared; a read opens its archive itself), so first-time files of several
        // loader threads are read, checked and written at the same time instead of one after the other.
        // `D2R_MIRROR_PARALLEL=0`: the lock is held through the write and the manifest insert, as before.
        let bytes = if parallel {
            let mut own = source.share();
            drop(casc);
            let (bytes, verified) = own.read_raw_ckey(&r).map_err(io::Error::other)?;
            self.store_extracted(&r, &path, &want, ckey, *size, &bytes, verified, true)?;
            bytes
        } else {
            let (bytes, verified) = source.read_raw_ckey(&r).map_err(io::Error::other)?;
            // The storage lock stays held through the write and the manifest insert, so two misses of one file
            // never write the same `.part~` at once (the manifest lock is not held here).
            self.store_extracted(&r, &path, &want, ckey, *size, &bytes, verified, false)?;
            bytes
        };
        Ok((path, keep.then_some(bytes)))
    }

    /// engine-hygiene 2026-12-10: extracts a file above [`STREAM_BYTES`] into the mirror without holding it whole.
    /// The media source streams it through the facade's seam (`casc::stream_bounded`, pieces of at most 1 MiB)
    /// and writes it; the
    /// bytes written are counted and hashed on the way, and the temporary file replaces the mirror copy only when
    /// their size and MD5 equal the catalogue's size and content key (the proof [`Self::store_extracted`] applies).
    fn stream_extract(&self, r: &str, path: &Path, want: &str, ckey: &[u8; 16], size: u64, game: &Path) -> io::Result<()> {
        use md5::{Digest, Md5};
        struct Counted<W: Write> {
            inner: W,
            md5: Md5,
            bytes: u64,
        }
        impl<W: Write> Write for Counted<W> {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                let n = self.inner.write(b)?;
                self.md5.update(&b[..n]);
                self.bytes += n as u64;
                Ok(n)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.inner.flush()
            }
        }
        let mut media = self.media.lock().unwrap();
        // Another thread may have extracted the file while this one waited.
        if self.manifest.lock().unwrap().get(r).is_some_and(|k| k == want) && path.is_file() {
            self.stats.lock().unwrap().hits += 1;
            return Ok(());
        }
        if media.is_none() {
            *media = Some(CascSource::open_media(game).map_err(|e| e.0));
        }
        let source = media.as_mut().unwrap().as_mut().map_err(|e| io::Error::other(e.clone()))?;
        let _h = crate::hitch::span(format!("game storage stream {r}"));
        if let Some(d) = path.parent() {
            made_dir(d).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", d.display())))?;
        }
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".{}-stream.part~", std::process::id()));
        let tmp = path.with_file_name(name);
        let written = (|| {
            let f = std::fs::File::create(&tmp)?;
            let mut w = Counted { inner: io::BufWriter::with_capacity(1 << 20, f), md5: Md5::new(), bytes: 0 };
            source.extract_to(r, &mut w).map_err(|e| io::Error::other(e.0))?;
            let Counted { inner, md5, bytes } = w;
            inner.into_inner().map_err(|e| e.into_error())?.sync_all()?;
            if bytes != size || <[u8; 16]>::from(md5.finalize()) != *ckey {
                return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{r}: installed bytes differ from the current catalogue")));
            }
            std::fs::rename(&tmp, path)
        })();
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(io::Error::new(e.kind(), format!("{}: {e}", path.display())));
        }
        drop(media);
        {
            let mut log = self.manifest_log.lock().unwrap();
            if log.is_none() {
                *log = std::fs::OpenOptions::new().create(true).append(true).open(self.mirror.join("manifest.tsv")).ok();
            }
            if let Some(f) = log.as_mut() {
                let _ = writeln!(f, "{r}\t{want}");
            }
        }
        self.manifest.lock().unwrap().insert(r.to_owned(), want.to_owned());
        let mut s = self.stats.lock().unwrap();
        s.extracted += 1;
        s.extracted_bytes += size;
        Ok(())
    }

    /// Checks the extracted bytes against the catalogue ([`catalogue_mismatch`]: size and content key, no hash
    /// for a single-span read), writes the mirror file and lists it.
    #[allow(clippy::too_many_arguments)]
    fn store_extracted(&self, r: &str, path: &Path, want: &str, ckey: &[u8; 16], size: u64, bytes: &[u8], verified: Option<[u8; 16]>, parallel: bool) -> io::Result<()> {
        if catalogue_mismatch(bytes, verified, ckey, size) {
            return Err(io::Error::new(io::ErrorKind::InvalidData,
                format!("{r}: installed bytes differ from the current catalogue")));
        }
        if let Some(d) = path.parent() {
            made_dir(d).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", d.display())))?;
        }
        let line = format!("{r}\t{want}");
        if parallel {
            // Two threads may extract the same file: each writes its own temporary file; the rename that loses
            // against an equal finished file is dropped.
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // The name carries the full file name, the process and a counter: files that differ only in their
            // extension, and two programs filling one mirror, never share a temporary file.
            let mut name = path.file_name().unwrap_or_default().to_os_string();
            name.push(format!(".{}-{n}.part~", std::process::id()));
            let tmp = path.with_file_name(name);
            write_made(&tmp, bytes).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", tmp.display())))?;
            if let Err(e) = std::fs::rename(&tmp, path) {
                let _ = std::fs::remove_file(&tmp);
                if !path.metadata().is_ok_and(|m| m.is_file() && m.len() == size) {
                    return Err(io::Error::new(e.kind(), format!("{}: {e}", path.display())));
                }
            }
            let mut log = self.manifest_log.lock().unwrap();
            if log.is_none() {
                *log = std::fs::OpenOptions::new().create(true).append(true).open(self.mirror.join("manifest.tsv")).ok();
            }
            if let Some(f) = log.as_mut() {
                let _ = writeln!(f, "{line}");
            }
        } else {
            let tmp = path.with_extension("part~");
            write_made(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, path))
                .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(self.mirror.join("manifest.tsv")) {
                let _ = writeln!(f, "{line}");
            }
        }
        self.manifest.lock().unwrap().insert(r.to_owned(), want.to_owned());
        let mut s = self.stats.lock().unwrap();
        s.extracted += 1;
        s.extracted_bytes += bytes.len() as u64;
        Ok(())
    }
    /// hitch: opens the storage now when its open was deferred (index from the cache); true when the
    /// storage is open afterwards. Called on a background thread by [`init`].
    pub fn open_storage(&self) -> bool {
        let mut casc = self.casc.lock().unwrap();
        if let Err(err) = self.open_lazy(&mut casc, "") {
            eprintln!("gamefiles: {err}");
        }
        casc.is_some()
    }
    /// The deferred storage open (taken once); `why` is the mirror miss that needs it ("" for [`Self::open_storage`]).
    fn open_lazy(&self, casc: &mut Option<CascSource>, why: &str) -> io::Result<()> {
        if casc.is_some() {
            return Ok(());
        }
        // Index from the cache: the storage opens on the first file the mirror lacks, or ahead on a background thread.
        let mut lazy = self.lazy.lock().unwrap();
        if let Some(Err(error)) = lazy.as_ref() {
            return Err(io::Error::other(error.clone()));
        }
        if let Some(Ok(game)) = lazy.take() {
            let t = std::time::Instant::now();
            let on = if why.is_empty() { "ahead of the first mirror miss".to_owned() } else { format!("on the first mirror miss ({why})") };
            match CascSource::open(&game) {
                Ok(c) => {
                    // The catalogue key table of read_raw_ckey, built here (usually the
                    // background open of init) instead of on the first read.
                    if let Err(e) = c.prepare_keys() {
                        eprintln!("gamefiles: {e}");
                    }
                    let ms = t.elapsed().as_secs_f64() * 1e3;
                    eprintln!("gamefiles: storage {} opened {on} in {ms:.0} ms [{}]", game.display(), std::thread::current().name().unwrap_or("unnamed thread"));
                    crate::hitch::record(format!("game storage open {on}"), ms); // hitch
                    *casc = Some(c);
                }
                Err(e) => {
                    let error = format!("storage {} cannot be opened: {e}", game.display());
                    *lazy = Some(Err(error.clone()));
                    return Err(io::Error::other(error));
                }
            }
        }
        Ok(())
    }
    /// Whole file `rel`: served directly from CASC + bounded in-memory LRU cache by default,
    /// or through the loose disk mirror when `D2R_GAME_FILES_MIRROR=1` / `D2R_GAME_FILES_OFFLINE=1`.
    /// When mod hooks are registered, active `asset.read_raw`, `table.parse_tsv`, and
    /// `asset.parse_json` callbacks run on the returned bytes without mutating the CASC cache.
    pub fn read(&self, rel: &str) -> Result<Vec<u8>> {
        self.read_io(rel).map_err(|e| Error(e.to_string()))
    }

    /// Whole installed file `rel`, ignoring mounted overlays and hooks (the retail bytes).
    pub fn read_base(&self, rel: &str) -> Result<Vec<u8>> {
        self.read_base_io(rel).map_err(|e| Error(e.to_string()))
    }

    /// Read raw bytes from overlays, CASC or the mirror before running any hooks.
    pub fn read_io_unhooked(&self, rel: &str) -> io::Result<Vec<u8>> {
        if let Some((_, file)) = self.overlay(rel) {
            return file.read();
        }
        self.read_base_io(rel)
    }

    fn read_base_io(&self, rel: &str) -> io::Result<Vec<u8>> {
        if !mirror_enabled() {
            return self.read_casc_memory(rel);
        }
        match self.ensure_bytes(rel, true)? {
            (_, Some(bytes)) => Ok(bytes),
            (path, None) => std::fs::read(&path).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
        }
    }

    /// Direct in-memory CASC read checked against the catalogue by size and content key
    /// ([`catalogue_mismatch`]) with a bounded LRU cache (zero writes to `<cache>/game/data/...`).
    fn read_casc_memory(&self, rel: &str) -> io::Result<Vec<u8>> {
        let r = normal(rel).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("{rel}: invalid original resource path")))?;
        let Some((ckey, size)) = self.index.get(&r) else {
            self.stats.lock().unwrap().absent += 1;
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("{r}: not in the game storage")));
        };
        if let Some(hit) = self.mem.lock().unwrap().get(&r) {
            self.stats.lock().unwrap().hits += 1;
            return Ok(hit.to_vec());
        }
        let parallel = parallel_misses();
        let bytes = {
            let mut casc = self.casc.lock().unwrap();
            self.open_lazy(&mut casc, &r)?;
            let _h = crate::hitch::span(format!("game storage read {r}"));
            let Some(source) = casc.as_mut() else {
                return Err(io::Error::new(io::ErrorKind::NotFound, format!("{r}: game storage unavailable")));
            };
            if parallel {
                let mut own = source.share();
                drop(casc);
                own.read_raw_ckey(&r).map_err(io::Error::other)?
            } else {
                source.read_raw_ckey(&r).map_err(io::Error::other)?
            }
        };
        let (bytes, verified) = bytes;
        // loadhash: size and a 16-byte key compare for a single-span read; no hash of the bytes.
        if catalogue_mismatch(&bytes, verified, ckey, *size) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{r}: installed bytes differ from the current catalogue")));
        }
        if bytes.len() <= MAX_MEM_CACHE_ENTRY_BYTES {
            let arc: Arc<[u8]> = Arc::from(bytes.as_slice());
            self.mem.lock().unwrap().insert(r, arc);
        }
        let mut s = self.stats.lock().unwrap();
        s.extracted += 1;
        s.extracted_bytes += bytes.len() as u64;
        Ok(bytes)
    }

    pub fn read_io(&self, rel: &str) -> io::Result<Vec<u8>> {
        let bytes = self.read_io_unhooked(rel)?;
        let (bytes, _) = crate::mod_hooks::apply_global_asset_hooks(rel, bytes);
        Ok(bytes)
    }

    /// Evict oldest entries from the in-memory CASC read cache down to `target_bytes`.
    pub fn trim_mem_cache(&self, target_bytes: usize) -> usize {
        self.mem.lock().unwrap_or_else(|e| e.into_inner()).trim_to(target_bytes)
    }
}

/// Evict oldest entries from the active `GameFiles` in-memory CASC cache down to `target_bytes`.
pub fn trim_mem_cache(target_bytes: usize) -> usize {
    active().map_or(0, |g| g.trim_mem_cache(target_bytes))
}

/// Whether `rel` is supplied by a mounted asset overlay on the active `GameFiles`.
pub fn is_overlay(rel: &str) -> bool {
    active().is_some_and(|g| g.is_overlay(rel))
}

/// Ordered extraction roots: the mirror alone when GameFiles is active, else the legacy roots
/// (relative to `repo`, kept when they exist).
pub fn roots(repo: &Path, legacy: &[&str]) -> Vec<PathBuf> {
    match active() {
        Some(g) => vec![g.mirror.clone()],
        None => legacy.iter().map(|r| repo.join(r)).filter(|p| p.is_dir()).collect(),
    }
}

/// Bytes of `rel` (`data/...`) from the first matching root in `roots`.
/// When a root is the active `GameFiles` root, reads directly via [`GameFiles::read_io`] (in-memory
/// CASC by default, zero loose disk extraction); legacy folder roots fall back to `std::fs::read`.
pub fn read_from_roots(roots: &[PathBuf], rel: &str) -> io::Result<Vec<u8>> {
    let g = active();
    for r in roots {
        if let Some(g) = g.filter(|g| g.mirror == *r) {
            match g.read_io(rel) {
                Ok(b) => return Ok(b),
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            }
        }
        let lower = r.join(rel.replace('\\', "/").to_ascii_lowercase());
        if lower.is_file() {
            let bytes = std::fs::read(&lower)?;
            return Ok(crate::mod_hooks::apply_global_asset_hooks(rel, bytes).0);
        }
        let exact = r.join(rel);
        if exact.is_file() {
            let bytes = std::fs::read(&exact)?;
            return Ok(crate::mod_hooks::apply_global_asset_hooks(rel, bytes).0);
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, format!("{rel}: absent from every root")))
}

/// First root holding `rel` (`data/...`); the mirror root extracts on demand.
pub fn find(roots: &[PathBuf], rel: &str) -> Option<PathBuf> {
    let g = active();
    for r in roots {
        if let Some(g) = g.filter(|g| g.mirror == *r) {
            if let Some(p) = g.ensure(rel) {
                return Some(p);
            }
            continue;
        }
        let p = r.join(rel.replace('\\', "/").to_ascii_lowercase());
        if p.is_file() {
            return Some(p);
        }
        let p = r.join(rel);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// `root.join(rel)`, extracted first when `root` is the active mirror.
pub fn locate(root: &Path, rel: &str) -> PathBuf {
    if let Some(g) = active().filter(|g| g.mirror == root) {
        if let Some(p) = g.ensure(rel) {
            return p;
        }
    }
    root.join(rel)
}

/// One original file: from the mirror when active, else `legacy_root/rel` under `repo`.
pub fn file(repo: &Path, legacy_root: &str, rel: &str) -> PathBuf {
    match active() {
        Some(g) => g.ensure(rel).unwrap_or_else(|| g.mirror.join(rel)),
        None => repo.join(legacy_root).join(rel),
    }
}

/// Bytes of original file `rel` (`data/...`) from the storage when active, else from
/// `legacy_root/rel` (`legacy_root` is ignored while active).
pub fn read_under(legacy_root: &Path, rel: &str) -> std::io::Result<Vec<u8>> {
    match active() {
        Some(g) => g.read_io(rel),
        None => std::fs::read(legacy_root.join(rel)),
    }
}

/// Folder to use as an extraction root: the mirror when active, else `legacy`.
pub fn root_or(legacy: PathBuf) -> PathBuf {
    active().map_or(legacy, |g| g.mirror.clone())
}

/// DXBC of permutation `key` of original shader resource `rel` (`data/hd/shaders/...bin`),
/// selected by the original PRM[ table ([`crate::shader_container`]); requires GameFiles.
pub fn shader_permutation(rel: &str, key: u32) -> Result<Vec<u8>> {
    let g = active().ok_or_else(|| Error(format!("{rel}: GameFiles inactive")))?;
    let bytes = g.read(rel)?;
    let r = crate::shader_container::ShaderResource::parse(&bytes).map_err(|e| Error(format!("{rel}: {}", e.0)))?;
    Ok(r.dxbc(key).map_err(|e| Error(format!("{rel}: {}", e.0)))?.to_vec())
}

#[cfg(test)]
mod cold_start_tests {
    use super::*;
    use md5::Md5;
    use sha2::{Digest, Sha256};

    #[test]
    #[ignore = "requires installed D2R storage for a cold disk mirror extraction"]
    fn startup_shader_from_empty_mirror_preserves_caller_errors() {
        // ACTIVE, the mirror mode and the reader cap must be private to this fixture.
        // The parent owns the directory until the child's manifest handle is closed.
        const CHILD: &str = "D2R_COLD_TEST_CHILD";
        const DONE: &str = "cold71 disk mirror fixture complete";
        if std::env::var(CHILD).as_deref() != Ok("1") {
            let module = module_path!().split_once("::").unwrap().1;
            let test = format!("{module}::startup_shader_from_empty_mirror_preserves_caller_errors");
            let exe = std::env::current_exe().unwrap();
            let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let cache = std::env::temp_dir().join(format!("d2r-cold71-{}-{nonce}", std::process::id()));
            std::fs::create_dir(&cache).unwrap();
            let output = std::process::Command::new(exe)
                .args(["--ignored", "--exact", &test, "--nocapture"])
                .env(CHILD, "1")
                .env(ENV, &cache)
                .env(MIRROR_ENV, "1")
                .env("D2R_GAME_FILES_OFFLINE", "0")
                .output();
            let cleanup = std::fs::remove_dir_all(&cache);
            let output = output.expect("run isolated cold mirror test");
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            // An exact filter matching zero tests also exits successfully.
            assert!(
                output.status.success() && stdout.contains(DONE),
                "{test} exited with {}\n{stdout}\n{stderr}",
                output.status
            );
            // Forward the extraction evidence without a second libtest result in the parent log.
            eprint!("{stderr}");
            cleanup.unwrap();
            return;
        }

        assert!(mirror_enabled() && !offline());
        let cache = PathBuf::from(std::env::var_os(ENV).unwrap());
        assert!(std::fs::read_dir(&cache).unwrap().next().is_none());
        let path = "data/hd/shaders/ps_popcorn_uber_billboard_p.bin";
        let g = require();
        assert_eq!(g.mirror(), cache.join("game"));
        let ckey = "6b1103fc56aaf386f7b69ee9b4a799d8";
        assert_eq!(g.content_key(path).as_deref(), Some(ckey));
        assert!(!g.mirror.join(path).exists());
        assert!(!g.mirror.join("manifest.tsv").exists());
        assert_eq!(g.stats().extracted, 0);

        let old_cap = {
            let mut source = g.casc.lock().unwrap();
            std::mem::replace(&mut source.as_mut().unwrap().max_bytes, 76_874_383)
        };
        let error = read_under(Path::new(""), path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert!(error.to_string().contains(path));
        assert!(error.to_string().contains("CASC limit reached: requested output"));
        assert_eq!(g.stats().extracted, 0);
        assert!(!g.mirror.join(path).exists());
        assert!(!g.mirror.join("manifest.tsv").exists());
        assert_eq!(read_under(Path::new(""), "data/__cold71_missing__.bin").unwrap_err().kind(),
            io::ErrorKind::NotFound);
        g.casc.lock().unwrap().as_mut().unwrap().max_bytes = old_cap;

        let bytes = g.read(path).unwrap();
        assert_eq!(bytes.len(), 76_874_384);
        assert_eq!(format!("{:x}", Md5::digest(&bytes)), ckey);
        let sha = format!("{:x}", Sha256::digest(&bytes));
        assert_eq!(sha, "726f7732604643905fe4f4930a27099751fbf72fe462913c92f131568f711867");
        drop(bytes);
        assert_eq!(g.stats().extracted, 1);
        assert_eq!(g.stats().extracted_bytes, 76_874_384);
        assert_eq!(g.stats().hits, 0);
        assert_eq!(g.mirror.join(path).metadata().unwrap().len(), 76_874_384);
        assert_eq!(std::fs::read_to_string(g.mirror.join("manifest.tsv")).unwrap().trim_end(), format!("{path}\t{ckey}"));
        assert_eq!(format!("{:x}", Sha256::digest(read_under(Path::new(""), path).unwrap())), sha);
        assert_eq!(g.stats().hits, 1);
        assert_eq!(g.stats().extracted, 1);
        eprintln!("cold mirror installed 76,874,384 bytes, CKey {ckey}, SHA-256 {sha}");
        eprintln!("bounded refusal propagated as {error}; genuine absence remained NotFound");
        println!("{DONE}");
    }
}

#[cfg(test)]
mod skill_loader_tests {
    use super::*;
    use d2_mod::{AssetReadRaw, HookFlow, Phase};
    use std::{env, fs, process, sync::atomic::{AtomicBool, Ordering}, time::Duration};

    #[test]
    fn skill_identity_through_offline_loader() {
        const CASE: &str = "D2R_SKILL_LOADER_CASE";
        const DONE: &str = "skill loader assertions complete";
        // Each child owns ACTIVE, the hook registry and the cached identity.
        let Ok(case) = env::var(CASE) else {
            let module = module_path!().split_once("::").unwrap().1;
            let name = format!("{module}::skill_identity_through_offline_loader");
            for case in ["stock", "noop", "skills", "missiles"] {
                let cache = env::temp_dir().join(format!("d2r-skills-{}-{case}", process::id()));
                fs::create_dir(&cache).unwrap();
                let result = process::Command::new(env::current_exe().unwrap())
                    .args(["--exact", &name, "--nocapture"])
                    .env(CASE, case)
                    .env(ENV, &cache)
                    .env("D2R_GAME_FILES_OFFLINE", "1")
                    .output();
                fs::remove_dir_all(&cache).unwrap();
                let out = result.unwrap();
                let stdout = String::from_utf8_lossy(&out.stdout);
                assert!(out.status.success() && stdout.contains(DONE),
                    "{case}: {stdout}\n{}", String::from_utf8_lossy(&out.stderr));
            }
            return;
        };

        const SKILLS: &str = "data/global/excel/skills.txt";
        const MISSILES: &str = "data/global/excel/missiles.txt";
        const BASE: &str = "skill\t*Id\tsrvmissile\nAttack\t0\t\nFire Bolt\t36\tfirebolt\n";
        let cache = PathBuf::from(env::var_os(ENV).unwrap());
        let root = cache.join("game");
        fs::create_dir_all(root.join("data/global/excel")).unwrap();
        let key = "00".repeat(16);
        fs::write(root.join("manifest.tsv"), format!("{SKILLS}\t{key}\n{MISSILES}\t{key}\n")).unwrap();
        fs::write(root.join(SKILLS), BASE).unwrap();
        fs::write(root.join(MISSILES), "Missile\tpSrvDoFunc\nfirebolt\t1\n").unwrap();
        let gf = init(&cache).unwrap();
        let skills = case == "skills";
        let missiles = case == "missiles";
        static REENTERED: AtomicBool = AtomicBool::new(false);
        if case != "stock" {
            d2_mod::global_hooks().register::<AssetReadRaw, _>("fixture", Phase::Before, 0, move |p| {
                if p.path == SKILLS {
                    // Query both APIs while the outer OnceLock is still initializing.
                    REENTERED.store(!gf.skill_identity().is_retail(0) && !is_overlay(SKILLS), Ordering::SeqCst);
                    if skills {
                        p.bytes = BASE.replace("Fire Bolt", "Replacement").into_bytes();
                    }
                } else if missiles && p.path == MISSILES {
                    p.bytes = b"Missile\tpSrvDoFunc\nfirebolt\t2\n".to_vec();
                }
                HookFlow::Continue
            });
        }
        // A recursive OnceLock wait must fail the child instead of wedging the suite.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(gf.skill_identity()).unwrap());
        let identity = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(REENTERED.load(Ordering::SeqCst), case != "stock");
        assert!(identity.is_retail(0));
        assert_eq!(identity.is_retail(36), !skills && !missiles);
        assert_eq!(is_overlay(SKILLS), skills);
        assert_eq!(is_overlay(MISSILES), missiles);
        assert_eq!(gf.read_base(SKILLS).unwrap(), BASE.as_bytes());
        println!("{DONE}");
    }
}

#[cfg(test)]
mod mem_cache_tests {
    use super::*;

    /// loadhash: a single-span read is checked by size and a key compare (no hash), so bytes that differ from
    /// the key are trusted when the decode key equals the catalogue key; a different decode key or size fails; a
    /// read without a decode key is hashed against the catalogue key.
    #[test]
    fn catalogue_check_compares_keys_and_hashes_only_joined_reads() {
        use md5::{Digest, Md5};
        let bytes = b"catalogue bytes".to_vec();
        let ckey: [u8; 16] = Md5::digest(&bytes).into();
        let size = bytes.len() as u64;
        let mut other = ckey;
        other[0] ^= 1;
        assert!(!catalogue_mismatch(&bytes, Some(ckey), &ckey, size));
        assert!(catalogue_mismatch(&bytes, Some(other), &ckey, size), "decode key differs from the catalogue");
        assert!(catalogue_mismatch(&bytes, Some(ckey), &ckey, size + 1), "size differs");
        assert!(catalogue_mismatch(&bytes[1..], Some(ckey), &ckey, size), "size differs");
        assert!(!catalogue_mismatch(b"other  content!", Some(ckey), &ckey, size), "single-span content trusted");
        assert!(!catalogue_mismatch(&bytes, None, &ckey, size));
        assert!(catalogue_mismatch(b"other  content!", None, &ckey, size), "joined read hashed");
    }

    #[test]
    fn mem_cache_lru_evicts_oldest_and_skips_oversized_entries() {
        let mut c = MemCache::new(100, 60);
        c.insert("a".into(), Arc::from(&[1u8; 40][..]));
        c.insert("b".into(), Arc::from(&[2u8; 40][..]));
        assert_eq!(c.bytes, 80);
        // Touch "a" so "b" becomes least-recently used.
        assert_eq!(c.get("a").unwrap().as_ref(), &[1u8; 40]);
        // Insert "c" (40 bytes): 80 + 40 = 120 > 100, must evict "b" (oldest), keep "a".
        c.insert("c".into(), Arc::from(&[3u8; 40][..]));
        assert!(c.get("b").is_none(), "oldest entry evicted");
        assert!(c.get("a").is_some(), "recently touched entry retained");
        assert!(c.get("c").is_some(), "new entry stored");
        assert!(c.evictions >= 1);
        assert!(c.bytes <= 100);
        // Oversized entry (> max_entry 60) bypasses cache without evicting live entries.
        let before = c.bytes;
        c.insert("huge".into(), Arc::from(&[9u8; 64][..]));
        assert!(c.get("huge").is_none());
        assert_eq!(c.bytes, before);
        // Trimming down to 40 bytes evicts the older entry and keeps the newest.
        let freed = c.trim_to(40);
        assert_eq!(freed, 40);
        assert_eq!(c.bytes, 40);
        assert!(c.get("a").is_none());
        assert!(c.get("c").is_some());
        assert_eq!(c.trim_to(0), 40);
        assert_eq!(c.bytes, 0);
    }

    #[test]
    fn read_from_roots_reads_legacy_folder_case_insensitive() {
        let dir = std::env::temp_dir().join(format!("gamefiles-roots-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("data").join("test").join("sample.txt");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"hello-casc").unwrap();
        let bytes = read_from_roots(&[dir.clone()], "data/Test/Sample.txt").unwrap();
        assert_eq!(bytes, b"hello-casc");
        assert_eq!(read_from_roots(&[dir.clone()], "data/test/missing.txt").unwrap_err().kind(), io::ErrorKind::NotFound);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod overlay_tests {
    use super::*;
    use d2_mod::ResolvedAssetOverlay;
    use std::fs;

    fn session() -> GameFiles {
        let mut mem = MemCache::new(100, 100);
        mem.insert("data/ui/base.bin".into(), Arc::from(&b"base"[..]));
        GameFiles {
            overlays: OnceLock::new(), skill_identity: OnceLock::new(),
            mirror: PathBuf::new(),
            casc: Mutex::new(None),
            lazy: Mutex::new(None),
            index: HashMap::from([("data/ui/base.bin".into(), ([1; 16], 4))]),
            manifest: Mutex::default(),
            manifest_log: Mutex::default(),
            mem: Mutex::new(mem),
            media: Mutex::new(None),
            stats: Mutex::default(),
        }
    }

    fn root(dir: PathBuf, priority: i32, mod_order: usize, declaration_order: usize) -> ResolvedAssetOverlay {
        ResolvedAssetOverlay { dir, virtual_prefix: "Data/UI".into(), priority, mod_order, declaration_order }
    }

    #[test]
    fn overlays_merge_by_priority_mod_and_declaration_before_cached_storage() {
        let g = session();
        assert_eq!(g.read_casc_memory("data/ui/base.bin").unwrap(), b"base");
        assert!(!g.contains("data/ui/new.bin"));
        let dir = std::env::temp_dir().join(format!("asset-order-{}", std::process::id()));
        let roots = [
            root(dir.join("winner"), 2, 1, 1),
            root(dir.join("first"), 2, 1, 0),
            root(dir.join("earlier"), 2, 0, 2),
            root(dir.join("lower"), 1, 2, 0),
        ];
        for r in &roots {
            fs::create_dir_all(&r.dir).unwrap();
            fs::write(r.dir.join("BASE.bin"), r.dir.file_name().unwrap().as_encoded_bytes()).unwrap();
        }
        fs::write(roots[2].dir.join("New.BIN"), b"new").unwrap();
        g.mount_overlays(&roots).unwrap();
        assert_eq!(g.read("data/ui/base.bin").unwrap(), b"winner");
        assert!(g.holds_bytes("data/ui/base.bin", b"winner"));
        assert!(!g.holds_bytes("data/ui/base.bin", b"base"));
        let name = r"DATA\Ui\NEW.bin";
        assert!(g.contains(name));
        assert_eq!(g.read(name).unwrap(), b"new");
        assert_eq!(g.read("data:/data/ui/new.bin").unwrap(), b"new");
        assert_eq!(fs::read(g.ensure(name).unwrap()).unwrap(), b"new");
        let mut paths: Vec<_> = g.paths().filter(|p| p.starts_with("data/ui/")).collect();
        paths.sort();
        assert_eq!(paths, ["data/ui/base.bin", "data/ui/new.bin"]);
        assert_eq!(g.stats().absent, 0);
        assert!(g.mount_overlays(&roots).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn is_overlay_distinguishes_mounted_overlay_files_from_base_storage() {
        let g = session();
        assert!(!g.is_overlay("data/ui/base.bin"));
        assert!(!g.is_overlay("data/ui/new.bin"));
        let dir = std::env::temp_dir().join(format!("asset-is-overlay-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let r = root(dir.join("files"), 0, 0, 0);
        fs::create_dir_all(&r.dir).unwrap();
        fs::write(r.dir.join("New.bin"), b"added").unwrap();
        g.mount_overlays(&[r]).unwrap();
        assert!(g.is_overlay("data/ui/new.bin"));
        assert!(g.is_overlay(r"DATA\Ui\NEW.BIN"));
        assert!(g.is_overlay("data:/data/ui/new.bin"));
        assert!(!g.is_overlay("data/ui/base.bin"));
        assert!(!g.is_overlay("data/ui/absent.bin"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn read_base_ignores_mounted_overlays() {
        let g = session();
        let dir = std::env::temp_dir().join(format!("asset-base-{}", std::process::id()));
        let r = root(dir.join("files"), 0, 0, 0);
        fs::create_dir_all(&r.dir).unwrap();
        fs::write(r.dir.join("base.bin"), b"overlaid").unwrap();
        assert_eq!(g.read_base("data/ui/base.bin").unwrap(), b"base");
        g.mount_overlays(&[r]).unwrap();
        assert_eq!(g.read("data/ui/base.bin").unwrap(), b"overlaid");
        assert_eq!(g.read_base("data/ui/base.bin").unwrap(), b"base");
        assert_eq!(g.read_base(r"DATA\UI\Base.bin").unwrap(), b"base", "the same path normalisation as read");
        assert!(g.read_base("data/ui/absent.bin").is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn skill_identity_follows_the_mounted_skill_tables() {
        const SKILLS: &str = "skill\t*Id\tsrvdofunc\nAttack\t0\t1\nFire Bolt\t36\t3\n";
        const MISSILES: &str = "Missile\tpSrvDoFunc\nfirebolt\t1\n";
        let mut g = session();
        for (name, text) in [("skills", SKILLS), ("missiles", MISSILES)] {
            let rel = format!("data/global/excel/{name}.txt");
            g.mem.get_mut().unwrap().insert(rel.clone(), Arc::from(text.as_bytes()));
            g.index.insert(rel, ([2; 16], text.len() as u64));
        }
        assert!(g.skill_identity().is_retail(12345), "no overlay: every id is retail");
        let dir = std::env::temp_dir().join(format!("asset-skill-identity-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("skills.txt"), SKILLS.replace("Fire Bolt\t36\t3", "Fire Bolt\t36\t9")).unwrap();
        g.mount_overlays(&[ResolvedAssetOverlay { dir: dir.clone(), virtual_prefix: "Data/Global/Excel".into(), priority: 0, mod_order: 0, declaration_order: 0 }]).unwrap();
        let id = g.skill_identity();
        assert!(id.is_retail(0));
        assert!(!id.is_retail(36), "the overlaid skills.txt changed srvdofunc of 36");
        assert!(!id.is_retail(400));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_paths_never_publish_partial_overlays() {
        let g = session();
        let dir = std::env::temp_dir().join(format!("asset-invalid-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("test.bin"), b"test").unwrap();
        let valid = root(dir.clone(), 0, 0, 0);
        let invalid = ResolvedAssetOverlay { virtual_prefix: "data/../outside".into(), priority: 1, ..valid.clone() };
        assert!(g.mount_overlays(&[valid.clone(), invalid]).is_err());
        assert!(!g.contains("data/ui/test.bin"));
        g.mount_overlays(&[valid]).unwrap();
        for name in ["data/ui/../ui/test.bin", r"data\..\ui\test.bin", "C:/data/ui/test.bin"] {
            assert!(!g.contains(name));
            assert!(g.content_key(name).is_none());
            assert_eq!(g.read_io(name).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    fn tree(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("asset-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("files")).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn contained_symlinks_are_followed_and_rechecked_on_read() {
        use std::os::unix::fs::symlink;
        let g = session();
        let dir = tree("contained");
        let files = dir.join("files");
        fs::create_dir_all(files.join("real")).unwrap();
        fs::write(files.join("real/data.bin"), b"inside").unwrap();
        symlink(files.join("real"), files.join("dir-link")).unwrap();
        symlink("real/data.bin", files.join("file-link")).unwrap();
        g.mount_overlays(&[root(files.clone(), 0, 0, 0)]).unwrap();
        for name in ["data/ui/real/data.bin", "data/ui/dir-link/data.bin", "data/ui/file-link"] {
            assert_eq!(g.read(name).unwrap(), b"inside", "{name}");
        }
        let outside = dir.join("outside");
        fs::write(&outside, b"private").unwrap();
        fs::remove_file(files.join("file-link")).unwrap();
        symlink(&outside, files.join("file-link")).unwrap();
        assert_eq!(g.read_io("data/ui/file-link").unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert!(g.content_key("data/ui/file-link").is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn escaping_symlinks_and_cycles_are_rejected_without_a_partial_mount() {
        use std::os::unix::fs::symlink;
        let dir = tree("rejected");
        let files = dir.join("files");
        fs::write(files.join("ok.bin"), b"ok").unwrap();
        fs::write(dir.join("outside"), b"private").unwrap();
        fs::create_dir_all(dir.join("elsewhere")).unwrap();
        let cases: [(&str, &str, &str); 4] = [
            ("file-escape", "../outside", "outside overlay root"),
            ("dir-escape", "../elsewhere", "outside overlay root"),
            ("self-cycle", ".", "cycle"),
            ("parent-cycle", "sub/..", "cycle"),
        ];
        for (name, target, expected) in cases {
            let g = session();
            fs::create_dir_all(files.join("sub")).unwrap();
            let link = files.join(name);
            symlink(target, &link).unwrap();
            let err = g.mount_overlays(&[root(files.clone(), 0, 0, 0)]).unwrap_err();
            assert!(err.0.contains(expected), "{name}: {}", err.0);
            assert!(!g.contains("data/ui/ok.bin"), "{name}: nothing mounted");
            fs::remove_file(link).unwrap();
        }
        let g = session();
        g.mount_overlays(&[root(files, 0, 0, 0)]).unwrap();
        assert_eq!(g.read("data/ui/ok.bin").unwrap(), b"ok");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn case_folded_duplicates_within_one_root_are_rejected_but_roots_still_override() {
        use std::os::unix::fs::symlink;
        let dir = tree("duplicates");
        let files = dir.join("files");
        fs::write(files.join("Dup.bin"), b"one").unwrap();
        fs::write(files.join("dup.BIN"), b"two").unwrap();
        let g = session();
        let err = g.mount_overlays(&[root(files.clone(), 0, 0, 0)]).unwrap_err();
        assert!(err.0.contains("ambiguous") && err.0.contains("data/ui/dup.bin"), "{}", err.0);
        assert!(!g.contains("data/ui/dup.bin"));

        fs::remove_file(files.join("dup.BIN")).unwrap();
        symlink("Dup.bin", files.join("DUP.bin")).unwrap();
        assert!(session().mount_overlays(&[root(files.clone(), 0, 0, 0)]).is_err(), "a link repeating a name is ambiguous too");
        fs::remove_file(files.join("DUP.bin")).unwrap();

        let other = dir.join("other");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("DUP.BIN"), b"two").unwrap();
        let g = session();
        g.mount_overlays(&[root(files, 0, 0, 0), root(other, 1, 1, 0)]).unwrap();
        assert_eq!(g.read("data/ui/dup.bin").unwrap(), b"two");
        fs::remove_dir_all(dir).unwrap();
    }
}
