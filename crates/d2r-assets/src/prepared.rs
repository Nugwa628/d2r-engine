//! First-start asset preparation.
//!
//! Derived data that the runtime used to read from prepared repository packages (orb and map
//! particle bundles, the runtime grass template, translated shader stages, computed shader
//! inputs) is converted once on the user's machine from its own D2R install and cached in a
//! per-user folder. A [`Preparer`] is a deterministic conversion: it reads original game files
//! through [`Inputs::game`] (and other prepared entries through [`Inputs::prepared`]) and writes
//! named output files. The cache keys an entry by
//! (kind, converter version, authored parameters, content of every input actually read).
//!
//! Content keys are cache keys only. Nothing is refused because of a game version or a hash:
//! when an input's content differs (a game patch, another PC), the entry is converted again and
//! a console line names the changed input.
//!
//! Layout (`<dir>` = `D2R_PREPARED_DIR`, else `%LOCALAPPDATA%\D2RVS\cache\prepared`):
//! ```text
//! <dir>/<kind>@<identity>/<inputs>/ENTRY.json   kind, version, params sha256, inputs [path, size, sha256], outputs [name, size, sha256], outputs_digest
//! <dir>/<kind>@<identity>/<inputs>/<name>       output files (names may contain '/')
//! ```
//! `<identity>`: 16 hex of SHA-256 over (schema, kind, converter version, params sha256), so entries
//! of different converter versions or parameters (different exe generations) live side by side and
//! never invalidate each other. `<inputs>`: 16 hex of SHA-256 over the recorded inputs, so entries
//! built from different game content (a patch, the installed game vs extraction roots) coexist too.
//! A lookup takes the newest entry folder whose recorded inputs are unchanged.
//!
//! Writes: an entry is built in `<dir>/<kind>@<identity>/.tmp-<pid>-<n>/` and published with one
//! rename. A published entry folder is never renamed, rewritten or deleted (another process may be
//! reading it); when two processes convert the same entry, the first rename wins and the other keeps
//! the published folder (same identity and inputs give the same bytes). Folders of the older layout
//! (`<dir>/<kind>/`, written by older executables) are left alone.
//!
//! A failed conversion names the entry, the reason, the game source and the entry folder.
//!
//! `D2R_PREPARED=off` disables the cache for diagnostics (callers then use their legacy package
//! paths); `D2R_PREPARED=verify` converts again on every start and fails when the bytes differ
//! from the cached entry (determinism check).
//!
//! Start check (ckey, B12): an entry folder may hold `INPUT_KEYS.json`, the CASC content key of
//! every game input as the storage listed it when the entry was converted or last fully checked.
//! A game input whose current content key equals the recorded one is not read again; an input with
//! a changed or missing key (another storage, a patch, a source without keys such as extracted
//! roots) is read and compared by size and SHA-256 as before. After a full check that passes, the
//! keys are recorded (the one file added to a published folder; written by rename, never rewritten
//! in place). The content key is what GameFiles serves the mirror copy by, so the check trusts the
//! same thing the reads do. `D2R_PREPARED=full` ignores the keys (forced full check).
//!
//! Dependency check (loadhash): a dependent entry records each prepared input as `prep:<kind>` with that
//! entry's output digest ([`Entry::digest`], SHA-256 of its output listing). Since loadhash every published
//! ENTRY.json also records its own `outputs_digest` (the same value), so a start compares the two strings instead
//! of hashing the dependency's listing (2 MB for the 18,143-file particle entry) for every dependent; the digest of
//! an entry folder is kept for the process. Entries of older executables have no `outputs_digest`: their listing is
//! hashed once per process, as before, and stays valid (the recorded digest values are unchanged).
use crate::{Error, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub const ENV_DIR: &str = "D2R_PREPARED_DIR";
pub const ENV_MODE: &str = "D2R_PREPARED";
const ENTRY: &str = "ENTRY.json";
const SCHEMA: &str = "d2rvs-prepared1130/v1";
/// Content keys of an entry's game inputs (see the module notes).
const KEYS: &str = "INPUT_KEYS.json";
const KEYS_SCHEMA: &str = "d2rvs-prepared1130-input-keys/v1";
/// loadhash: ENTRY.json field with the entry's own output digest ([`Entry::digest`]; see the module notes).
const OUTPUTS_DIGEST: &str = "outputs_digest";

/// start: temporary folders of conversions that never published (a process killed or stopped
/// while writing) older than [`STALE_TMP`] are removed before a new one is written next to them.
/// A younger one may belong to a running process and stays.
pub const STALE_TMP: std::time::Duration = std::time::Duration::from_secs(3600);
/// Process-wide counter: several Cache objects of one process never share a temporary folder.
fn serial() -> u32 {
    static SERIAL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
/// A new temporary folder name of this process under the identity folder `at` (not created).
fn tmp_dir(at: &Path) -> PathBuf {
    at.join(format!(".tmp-{}-{}", std::process::id(), serial()))
}

// Only the final directory rename of a loose conversion can wait. A nested handle can
// prevent Windows from moving the whole tree even when the target name is free.
fn rename_entry(tmp: &Path, dest: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        retry_entry_rename(dest, || std::fs::rename(tmp, dest), std::thread::sleep)
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(tmp, dest)
    }
}

#[cfg(any(windows, test))]
fn retry_entry_rename(
    dest: &Path,
    mut rename: impl FnMut() -> std::io::Result<()>,
    mut wait: impl FnMut(std::time::Duration),
) -> std::io::Result<()> {
    // ERROR_ACCESS_DENIED (also reported for open descendants) or ERROR_SHARING_VIOLATION.
    // A real permissions failure must still surface. At most 126 ms of requested waits per destination.
    for ms in [2, 4, 8, 16, 32, 64] {
        let Err(err) = rename() else { return Ok(()) };
        // A competing publication or a damaged entry belongs to the caller's existing
        // winner/alternate handling. Never wait for a reader to release that destination.
        if !matches!(err.raw_os_error(), Some(5 | 32))
            || !dest.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            return Err(err);
        }
        wait(std::time::Duration::from_millis(ms));
    }
    rename()
}

fn remove_stale_tmp(at: &Path, mine: &Path, older_than: std::time::Duration) -> usize {
    let mut n = 0;
    let Ok(rd) = std::fs::read_dir(at) else { return 0 };
    for e in rd.flatten() {
        let p = e.path();
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age >= older_than);
        if p != mine && e.file_name().to_string_lossy().starts_with(".tmp-") && old && std::fs::remove_dir_all(&p).is_ok() {
            say(format!("prepared: removed the unfinished conversion {} (older than one hour)", p.display()));
            n += 1;
        }
    }
    n
}

/// Cross-platform `prepared/` cache directory (`%LOCALAPPDATA%\D2RES\cache\prepared`,
/// `~/Library/Caches/D2RES/prepared`, or `$XDG_CACHE_HOME/d2res/prepared`).
pub fn default_dir() -> PathBuf {
    crate::app_paths::prepared_cache_dir()
}

/// Cache mode from `D2R_PREPARED`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    On,
    Off,
    Verify,
    /// Cached entries are used, but every game input is read and hashed (content keys ignored).
    Full,
}
pub fn mode() -> Mode {
    match std::env::var(ENV_MODE).unwrap_or_default().to_ascii_lowercase().as_str() {
        "off" | "0" => Mode::Off,
        "verify" => Mode::Verify,
        "full" => Mode::Full,
        _ => Mode::On,
    }
}

pub fn sha256_hex(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}

// ----------------------------------------------------------------- progress ----
thread_local! {
    static SINK: std::cell::RefCell<Option<std::rc::Rc<dyn Fn(&str)>>> = const { std::cell::RefCell::new(None) };
}
/// Also hands every `prepared:` progress line of this thread to `sink` (e.g. the viewer's window title);
/// `None` removes it. Lines always go to stderr.
pub fn set_thread_progress(sink: Option<std::rc::Rc<dyn Fn(&str)>>) {
    SINK.with(|s| *s.borrow_mut() = sink);
}
fn has_thread_progress() -> bool {
    SINK.with(|s| s.borrow().is_some())
}
fn say(line: String) {
    eprintln!("{line}");
    if let Some(f) = SINK.with(|s| s.borrow().clone()) {
        f(&line);
    }
}

// ------------------------------------------------------------------ sources ----
/// Where original game files come from.
pub trait GameSource: Send + Sync {
    /// Whole original file `rel` (`data/...`); `Ok(None)` when the install has no such file.
    fn read(&self, rel: &str) -> Result<Option<Arc<[u8]>>>;
    fn label(&self) -> String;
    /// Whether already prepared entries must be checked again within this session.
    fn is_live(&self) -> bool {
        false
    }
    /// The content key of `rel`. `None` = this source has no keys
    /// (the start check then reads and hashes); `Some(None)` = no such file; `Some(Some(key))`.
    fn content_key(&self, _rel: &str) -> Option<Option<String>> {
        None
    }
}

/// The installed game through the active [`crate::gamefiles`] mirror (the runtime route).
pub struct InstalledGame;
impl GameSource for InstalledGame {
    fn read(&self, rel: &str) -> Result<Option<Arc<[u8]>>> {
        let g = crate::gamefiles::active().ok_or_else(|| Error("prepared: GameFiles inactive".into()))?;
        if !g.contains(rel) {
            return Ok(None);
        }
        Ok(Some(Arc::from(g.read(rel)?)))
    }
    fn label(&self) -> String {
        crate::gamefiles::active().map_or("installed game (inactive)".into(), |g| format!("installed game via {}", g.mirror().display()))
    }
    fn is_live(&self) -> bool {
        crate::gamefiles::active().is_some_and(|g| g.has_overlays())
    }
    fn content_key(&self, rel: &str) -> Option<Option<String>> {
        let g = crate::gamefiles::active()?;
        if g.has_overlays() && crate::mod_hooks::has_asset_hooks(rel) {
            return None;
        }
        let key = g.content_key(rel);
        if key.is_none() && g.has_overlays() && g.contains(rel) {
            return None;
        }
        Some(key)
    }
}

/// Extracted folders holding `data/...` (tests and comparison runs only; first root wins).
pub struct ExtractedRoots(pub Vec<PathBuf>);
impl GameSource for ExtractedRoots {
    fn read(&self, rel: &str) -> Result<Option<Arc<[u8]>>> {
        let lower = rel.replace('\\', "/").to_ascii_lowercase();
        for r in &self.0 {
            for p in [r.join(&lower), r.join(rel)] {
                if p.is_file() {
                    return std::fs::read(&p).map(|b| Some(Arc::from(b))).map_err(|e| Error(format!("{}: {e}", p.display())));
                }
            }
        }
        Ok(None)
    }
    fn label(&self) -> String {
        format!("extracted roots {:?}", self.0)
    }
}

/// [`InstalledGame`] when GameFiles is active, else the given extracted roots.
pub fn source_or(legacy: Vec<PathBuf>) -> Box<dyn GameSource> {
    if crate::gamefiles::active().is_some() { Box::new(InstalledGame) } else { Box::new(ExtractedRoots(legacy)) }
}

// ---------------------------------------------------------------- preparers ----
/// One deterministic conversion. Implementations must not read anything except through
/// [`Inputs`] (game files, other prepared entries) and their own `params()`; the same inputs
/// must give the same output bytes on every machine. No absolute paths in the outputs: refer to
/// sibling output files by their entry-relative names.
pub trait Preparer: Send + Sync {
    /// Folder name of the entry: `[a-z0-9._-]+`, unique per preparer (e.g. `orb-col`).
    fn kind(&self) -> String;
    /// Converter version; bump whenever the output bytes change for the same inputs.
    fn version(&self) -> u32;
    /// Human label for progress lines (e.g. `orb effects`).
    fn label(&self) -> String {
        self.kind()
    }
    /// Serialised authored parameters that change the output (part of the cache key).
    fn params(&self) -> Vec<u8> {
        Vec::new()
    }
    fn prepare(&self, input: &Inputs, out: &mut Outputs) -> Result<()>;
}

/// Read side of one conversion: records every input it hands out (the entry's cache key).
pub struct Inputs<'a> {
    cache: &'a Cache,
    source: &'a dyn GameSource,
    label: String,
    reads: Mutex<BTreeMap<String, (u64, String)>>,
    /// Content key of each game input, when the source has keys (`None` = absent file).
    keys: Mutex<BTreeMap<String, Option<String>>>,
    progress: Mutex<(Instant, bool)>,
    /// Reads outside a job scope are reported while on ([`Inputs::watch_jobs`]).
    watch: std::sync::atomic::AtomicBool,
    /// The first key read or noted outside a job scope while watched.
    unscoped: Mutex<Option<String>>,
}
impl Inputs<'_> {
    /// Original file `rel` (`data/...`), recorded as an input. A missing file is recorded too
    /// (size `u64::MAX`), so its later appearance re-converts.
    pub fn game_opt(&self, rel: &str) -> Result<Option<Arc<[u8]>>> {
        let key = format!("game:{}", rel.replace('\\', "/").to_ascii_lowercase());
        if let Some(k) = self.source.content_key(rel) {
            self.keys.lock().unwrap().insert(key.clone(), k);
        }
        let b = self.source.read(rel)?;
        let rec = match &b {
            Some(b) => (b.len() as u64, sha256_hex(b)),
            None => (u64::MAX, String::new()),
        };
        self.reads.lock().unwrap().insert(key.clone(), rec);
        self.note_read(&key);
        Ok(b)
    }
    /// [`Self::game_opt`], failing when the install has no such file.
    pub fn game(&self, rel: &str) -> Result<Arc<[u8]>> {
        self.game_opt(rel)?.ok_or_else(|| Error(format!("{rel}: not in the game ({})", self.source.label())))
    }
    /// Another prepared entry (converted first when needed), recorded as an input by its
    /// output digest.
    pub fn prepared(&self, p: &dyn Preparer) -> Result<Entry> {
        let e = self.cache.ensure(p, self.source)?;
        self.reads.lock().unwrap().insert(format!("prep:{}", e.kind), (0, self.cache.entry_digest(&e)));
        self.note_read(&format!("prep:{}", e.kind));
        Ok(e)
    }
    /// exit (root 21:43): `Err` once the process asked to stop ([`crate::stop`]: the stop
    /// file, or the viewer's window closing). A long preparer checks it between its items, so an
    /// exit during a background conversion ends it at the next item; [`Cache::ensure`] then removes
    /// the temporary folder and publishes nothing.
    pub fn stopped(&self) -> Result<()> {
        if crate::stop::requested() { Err(Error(format!("{} (conversion not published)", crate::stop::STOPPED))) } else { Ok(()) }
    }
    /// Progress line `prepared: <label> <done>/<total> <what>`, at most 4 per second plus the last.
    pub fn progress(&self, done: usize, total: usize, what: &str) {
        let mut p = self.progress.lock().unwrap();
        if done == total || !p.1 || p.0.elapsed().as_millis() >= 250 {
            say(format!("prepared: {} {done}/{total} {what}", self.label));
            *p = (Instant::now(), true);
        }
    }
}

/// Write side: named output files.
#[derive(Default)]
pub struct Outputs {
    files: BTreeMap<String, Vec<u8>>,
    /// Outputs already written into the conversion's temporary folder (size, sha256).
    streamed: BTreeMap<String, (u64, String)>,
    /// The conversion's temporary folder (`None`: every output is kept in memory).
    spill: Option<PathBuf>,
    /// link (prep b13): published files of earlier entries of the same kind, by (size, sha256).
    donors: Option<Arc<Donors>>,
    /// link: streamed outputs linked (count, bytes) and written (count, bytes).
    linked: [(usize, u64); 2],
}

/// link (prep b13). A streamed output whose
/// bytes equal a file that an earlier published entry of the same kind already holds (same size and
/// SHA-256, as that entry's ENTRY.json lists it, and the file still has that size) is published as a hard
/// link to that file instead of being written again. The new entry's files, sizes and SHA-256 are the same
/// as written ones; only the disk writes go. A cast entry version bump that changes two programs then
/// writes those two bundles (21 -> 23: 106 of 880 MiB) instead of every bundle.
/// - Trust: the donor's recorded SHA-256 and its size, the same check that accepts a cached entry.
///   `D2R_PREPARED=full` also reads the donor and compares the bytes.
/// - Fallback: no donor, another volume, a file system without hard links, any link error: written.
/// - Published files are never written again (entry rule), so a shared file never changes; removing an
///   entry folder removes only its own names.
/// - `D2R_PREPARED_LINK=0`: every output written, as before.
pub const LINK_ENV: &str = "D2R_PREPARED_LINK";
pub fn link_on() -> bool {
    std::env::var(LINK_ENV).map_or(true, |v| v.trim() != "0")
}
pub struct Donors {
    files: HashMap<(u64, String), PathBuf>,
    /// Read the donor and compare the bytes before linking (`D2R_PREPARED=full`).
    compare: bool,
}
impl Donors {
    /// The outputs of every published entry folder `<dir>/<kind>@*/<inputs>/` (temporary folders and
    /// unreadable entries left out).
    fn scan(dir: &Path, kind: &str, compare: bool) -> Self {
        let prefix = format!("{kind}@");
        let mut files = HashMap::new();
        let ids = std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&prefix));
        for e in ids.flat_map(|id| std::fs::read_dir(id.path()).into_iter().flatten().flatten()) {
            if e.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Some(v) = std::fs::read(e.path().join(ENTRY)).ok().and_then(|t| serde_json::from_slice::<Value>(&t).ok()) else { continue };
            if v["schema"] != SCHEMA || v["kind"] != kind {
                continue;
            }
            for o in v["outputs"].as_array().into_iter().flatten() {
                if let (Some(n), Some(s), Some(d)) = (o[0].as_str(), o[1].as_u64(), o[2].as_str()) {
                    files.entry((s, d.to_owned())).or_insert_with(|| e.path().join(n));
                }
            }
        }
        Self { files, compare }
    }
    /// Links `path` to a donor holding exactly `bytes` (`sha` = their SHA-256); `false` = not linked.
    fn link(&self, bytes: &[u8], sha: &str, path: &Path) -> bool {
        let Some(src) = self.files.get(&(bytes.len() as u64, sha.to_owned())) else { return false };
        if !std::fs::metadata(src).is_ok_and(|m| m.is_file() && m.len() == bytes.len() as u64) {
            return false;
        }
        if self.compare && std::fs::read(src).ok().as_deref() != Some(bytes) {
            return false;
        }
        std::fs::hard_link(src, path).is_ok()
    }
}
impl Outputs {
    fn admit(&self, name: &str) -> Result<()> {
        let ok = !name.is_empty() && name != ENTRY && name != KEYS && name != JOURNAL && !name.starts_with('/') && !name.contains('\\') && !name.split('/').any(|p| p.is_empty() || p == "." || p == ".." || p.contains(':'));
        if !ok {
            return Err(Error(format!("prepared: bad output name {name:?}")));
        }
        if self.files.contains_key(name) || self.streamed.contains_key(name) {
            return Err(Error(format!("prepared: output {name} written twice")));
        }
        Ok(())
    }
    /// Adds output `name` (relative, '/'-separated, no `..`, not `ENTRY.json`).
    pub fn put(&mut self, name: &str, bytes: Vec<u8>) -> Result<()> {
        self.admit(name)?;
        self.files.insert(name.to_owned(), bytes);
        Ok(())
    }
    /// [`Self::put`], but written at once into the conversion's temporary folder and not
    /// kept in memory (`get` does not see it). Same entry contents; only the memory peak differs.
    /// Without a temporary folder (verify mode, a scratch `Outputs`) it is `put`.
    pub fn put_streamed(&mut self, name: &str, bytes: Vec<u8>) -> Result<()> {
        let Some(dir) = self.spill.clone() else { return self.put(name, bytes) };
        self.admit(name)?;
        let path = dir.join(name);
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| Error(format!("{}: {e}", d.display())))?;
        }
        let sha = sha256_hex(&bytes);
        let size = bytes.len() as u64;
        // link: an identical published file of an earlier entry is linked, not written again.
        if self.donors.as_ref().is_some_and(|d| d.link(&bytes, &sha, &path)) {
            self.linked[0].0 += 1;
            self.linked[0].1 += size;
        } else {
            std::fs::write(&path, &bytes).map_err(|e| Error(format!("{}: {e}", path.display())))?;
            self.linked[1].0 += 1;
            self.linked[1].1 += size;
        }
        self.streamed.insert(name.to_owned(), (size, sha));
        Ok(())
    }
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.files.get(name).map(Vec::as_slice)
    }
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.files.keys().chain(self.streamed.keys()).map(String::as_str)
    }
    /// The outputs kept in memory, by name (a scratch `Outputs` handed on to another).
    pub fn into_files(self) -> BTreeMap<String, Vec<u8>> {
        self.files
    }
    /// Size and sha256 of every output (kept and streamed).
    fn listing(&self) -> BTreeMap<String, (u64, String)> {
        let mut m: BTreeMap<String, (u64, String)> = self.files.iter().map(|(n, b)| (n.clone(), (b.len() as u64, sha256_hex(b)))).collect();
        m.extend(self.streamed.iter().map(|(n, x)| (n.clone(), x.clone())));
        m
    }
}

/// loadperf Report 72: in-memory payload table for entries loaded from or published into
/// `entries1204.bin` + `entries1204.idx`, keyed by the entry's virtual `dir` path. Keeps `Entry`'s
/// public struct layout unchanged while serving `Entry::read` / `Entry::read_to_string` with zero
/// disk syscalls.
fn mem_entries() -> &'static std::sync::RwLock<HashMap<PathBuf, Arc<BTreeMap<String, Vec<u8>>>>> {
    static MAP: std::sync::OnceLock<std::sync::RwLock<HashMap<PathBuf, Arc<BTreeMap<String, Vec<u8>>>>>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| std::sync::RwLock::new(HashMap::new()))
}

fn register_mem_entry(dir: &Path, files: BTreeMap<String, Vec<u8>>) {
    if let Ok(mut g) = mem_entries().write() {
        g.insert(dir.to_path_buf(), Arc::new(files));
    }
}

/// A ready cache entry.
#[derive(Clone, Debug)]
pub struct Entry {
    pub kind: String,
    pub dir: PathBuf,
    /// name -> (size, sha256).
    pub files: BTreeMap<String, (u64, String)>,
    /// Converted during this call (false = cache hit).
    pub converted: bool,
    pub seconds: f64,
}
impl Entry {
    /// Compact entries have virtual paths. Consumers that also enumerate
    /// folders must use the output manifest and [`Entry::read`] for these.
    pub fn is_bundled(&self) -> bool {
        mem_entries().read().is_ok_and(|entries| entries.contains_key(&self.dir))
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
    pub fn read(&self, name: &str) -> Result<Vec<u8>> {
        if let Ok(g) = mem_entries().read() {
            if let Some(files) = g.get(&self.dir) {
                return files
                    .get(name)
                    .cloned()
                    .ok_or_else(|| Error(format!("{}: absent from prepared bundle", self.path(name).display())));
            }
        }
        let p = self.path(name);
        std::fs::read(&p).map_err(|e| Error(format!("{}: {e}", p.display())))
    }
    /// Reads output `name` as UTF-8 text (serves from `entries1204.bin` when bundled, else disk).
    pub fn read_to_string(&self, name: &str) -> Result<String> {
        let bytes = self.read(name)?;
        String::from_utf8(bytes).map_err(|e| Error(format!("{}: {e}", self.path(name).display())))
    }
    /// Digest of the output list (what dependants record as their input key).
    pub fn digest(&self) -> String {
        files_digest(&self.files)
    }
}

/// loadhash: [`Entry::digest`] of an output listing (name -> size, sha256), in name order.
fn files_digest(files: &BTreeMap<String, (u64, String)>) -> String {
    let mut h = Sha256::new();
    for (n, (s, d)) in files {
        h.update(format!("{n}\t{s}\t{d}\n").as_bytes());
    }
    format!("{:x}", h.finalize())
}

/// loadhash: the output digest an ENTRY.json value records (`outputs_digest`), else the digest of its output
/// listing in array order (entries of older executables; [`Cache::publish`] writes the outputs in name order, so
/// both give the same value).
fn value_digest(v: &Value) -> String {
    if let Some(d) = v[OUTPUTS_DIGEST].as_str() {
        return d.to_owned();
    }
    let mut h = Sha256::new();
    for o in v["outputs"].as_array().into_iter().flatten() {
        h.update(format!("{}\t{}\t{}\n", o[0].as_str().unwrap_or(""), o[1].as_u64().unwrap_or(0), o[2].as_str().unwrap_or("")).as_bytes());
    }
    format!("{:x}", h.finalize())
}

/// Size of every file under `dir`, keyed by its '/'-separated relative name, from directory
/// listings only (symlinks and unreadable folders are left out, so their outputs count as missing).
fn listed_sizes(dir: &Path) -> HashMap<String, u64> {
    // A large entry (18,143 files in the front-end particle entry, 0.49 s per start on one
    // thread) is listed by several threads, one folder at a time from a shared stack; the same names and sizes.
    // D2R_PREPARED_LIST_THREADS=1: one thread, as before.
    let threads = std::env::var("D2R_PREPARED_LIST_THREADS").ok().and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()).min(8)).clamp(1, 16);
    let list = |d: &Path, prefix: &str, out: &mut HashMap<String, u64>, more: &mut Vec<(PathBuf, String)>| {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let (Ok(t), Some(name)) = (e.file_type(), e.file_name().to_str().map(str::to_owned)) else { continue };
            let rel = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            if t.is_dir() {
                more.push((e.path(), rel));
            } else if t.is_file() {
                if let Ok(m) = e.metadata() {
                    out.insert(rel, m.len());
                }
            }
        }
    };
    if threads == 1 {
        let mut out = HashMap::new();
        let mut todo = vec![(dir.to_path_buf(), String::new())];
        while let Some((d, prefix)) = todo.pop() {
            let mut more = Vec::new();
            list(&d, &prefix, &mut out, &mut more);
            todo.append(&mut more);
        }
        return out;
    }
    // (folders waiting, folders waiting or being listed): a thread ends when nothing waits and nothing is listed.
    let todo = std::sync::Mutex::new((vec![(dir.to_path_buf(), String::new())], 1usize));
    let parts: Vec<HashMap<String, u64>> = std::thread::scope(|s| {
        let jobs: Vec<_> = (0..threads).map(|_| s.spawn(|| {
            let mut out = HashMap::new();
            loop {
                let next = {
                    let mut t = todo.lock().unwrap_or_else(|p| p.into_inner());
                    match t.0.pop() {
                        Some(n) => Some(n),
                        None if t.1 == 0 => break,
                        None => None,
                    }
                };
                let Some((d, prefix)) = next else {
                    std::thread::yield_now();
                    continue;
                };
                let mut more = Vec::new();
                list(&d, &prefix, &mut out, &mut more);
                let mut t = todo.lock().unwrap_or_else(|p| p.into_inner());
                t.1 = t.1 + more.len() - 1;
                t.0.append(&mut more);
            }
            out
        })).collect();
        jobs.into_iter().map(|j| j.join().unwrap_or_default()).collect()
    });
    let mut out = HashMap::with_capacity(parts.iter().map(HashMap::len).sum());
    for p in parts {
        out.extend(p);
    }
    out
}

// ----------------------------------------------------------- content keys ----
fn keys_json(keys: &BTreeMap<String, Option<String>>) -> Vec<u8> {
    serde_json::to_vec_pretty(&json!({ "schema": KEYS_SCHEMA, "keys": keys })).unwrap_or_default()
}
/// Parses `INPUT_KEYS.json` bytes (empty when invalid).
fn parse_keys_bytes(raw: &[u8]) -> BTreeMap<String, Option<String>> {
    let Some(v) = serde_json::from_slice::<Value>(raw).ok() else { return BTreeMap::new() };
    if v["schema"] != KEYS_SCHEMA {
        return BTreeMap::new();
    }
    v["keys"].as_object().into_iter().flatten().filter_map(|(k, x)| Some((k.clone(), if x.is_null() { None } else { Some(x.as_str()?.to_owned()) }))).collect()
}
/// The recorded content keys of entry folder `dir` (empty when absent or unreadable: every input is
/// then read and hashed).
fn read_keys(dir: &Path) -> BTreeMap<String, Option<String>> {
    let Some(raw) = std::fs::read(dir.join(KEYS)).ok() else { return BTreeMap::new() };
    parse_keys_bytes(&raw)
}
/// Records `keys` in the published folder `dir`: written beside it and renamed over any older
/// record. Best effort: a failure only means the next start reads and hashes again.
fn write_keys(dir: &Path, keys: &BTreeMap<String, Option<String>>) {
    static SERIAL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{KEYS}.{}-{n}", std::process::id()));
    if std::fs::write(&tmp, keys_json(keys)).and_then(|_| std::fs::rename(&tmp, dir.join(KEYS))).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Per search: (dependency kind, output digest) -> whether live (`None` while being checked).
type LiveMemo = HashMap<(String, String), Option<bool>>;

enum ValidLoc {
    Disk(PathBuf),
    Bundle(String, BTreeMap<String, Vec<u8>>),
}

// -------------------------------------------------------------------- cache ----
pub struct Cache {
    dir: PathBuf,
    mode: Mode,
    /// Entries already ensured in this process (kind -> entry).
    ready: Mutex<BTreeMap<String, Entry>>,
    /// loadhash: output digest of each published entry folder seen in this process (published folders never
    /// change; bundled entries by their virtual folder).
    digests: Mutex<HashMap<PathBuf, String>>,
}

fn valid_kind(k: &str) -> bool {
    !k.is_empty() && k.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c)) && !k.starts_with('.')
}

/// Known independent startup shader conversions that may overlap inside [`Cache::ensure_each`].
/// Each reads only original game shader containers via [`Inputs::game`], never calls
/// [`Inputs::prepared`], writes small non-streamed outputs, and translates through the
/// thread-safe shader client.
const OVERLAP_CONVERSION_KINDS: [&str; 3] = [
    "grass-wgsl",
    "standard-spirv",
    "prep-lift-terrain-cs",
];

/// Exact shader-conversion tail assembled by the host startup preparer list.
/// `resolve-wgsl` stays serial while the three heavy independent shader conversions overlap.
const HOST_SHADER_TAIL: [&str; 4] = [
    "grass-wgsl",
    "resolve-wgsl",
    "standard-spirv",
    "prep-lift-terrain-cs",
];

/// Worker thread stack size for overlapped shader-translation conversions.
const OVERLAP_STACK_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
struct OverlapPlan {
    /// Prefix indices `0..tail_start` that run serially before the tail starts.
    tail_start: usize,
    /// Original `list` indices within `tail_start..` that may run concurrently when cold.
    overlap_indices: Vec<usize>,
    /// Original `list` indices within `tail_start..` that stay serial.
    serial_tail_indices: Vec<usize>,
}

fn overlap_thread_budget() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(OVERLAP_CONVERSION_KINDS.len())
}

fn plan_overlap(
    kinds: &[String],
    has_progress_sink: bool,
    has_job_scope: bool,
    thread_budget: usize,
) -> Option<OverlapPlan> {
    if has_progress_sink || has_job_scope || thread_budget <= 1 || kinds.len() < 2 {
        return None;
    }
    // Reject invalid or duplicate kinds anywhere in the list to preserve exact serial semantics.
    let mut seen = std::collections::BTreeSet::new();
    for k in kinds {
        if !valid_kind(k) || !seen.insert(k.as_str()) {
            return None;
        }
    }
    // Exact host shader tail: prefix entries finish serially first and nothing follows the tail.
    if kinds.len() >= HOST_SHADER_TAIL.len() {
        let tail_start = kinds.len() - HOST_SHADER_TAIL.len();
        if kinds[tail_start..]
            .iter()
            .zip(HOST_SHADER_TAIL.iter())
            .all(|(k, &want)| k.as_str() == want)
        {
            return Some(OverlapPlan {
                tail_start,
                overlap_indices: vec![tail_start, tail_start + 2, tail_start + 3],
                serial_tail_indices: vec![tail_start + 1],
            });
        }
    }
    // Or a list containing exclusively 2..=3 distinct known independent shader conversions.
    if kinds.len() <= OVERLAP_CONVERSION_KINDS.len()
        && kinds.iter().all(|k| OVERLAP_CONVERSION_KINDS.contains(&k.as_str()))
    {
        return Some(OverlapPlan {
            tail_start: 0,
            overlap_indices: (0..kinds.len()).collect(),
            serial_tail_indices: Vec::new(),
        });
    }
    None
}

impl Cache {
    pub fn open(dir: &Path, mode: Mode) -> Result<Self> {
        std::fs::create_dir_all(dir).map_err(|e| Error(format!("prepared: {}: {e}", dir.display())))?;
        Ok(Self { dir: dir.to_owned(), mode, ready: Default::default(), digests: Default::default() })
    }
    /// `D2R_PREPARED_DIR` (else [`default_dir`]) and `D2R_PREPARED`; `Ok(None)` when the mode is off.
    pub fn from_env() -> Result<Option<Self>> {
        let m = mode();
        if m == Mode::Off {
            return Ok(None);
        }
        let dir = std::env::var_os(ENV_DIR).filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(default_dir);
        Self::open(&dir, m).map(Some)
    }
    pub fn dir(&self) -> &Path {
        &self.dir
    }
    /// loadhash: [`Entry::digest`] of `e`, taken from the folder's recorded `outputs_digest` when `load` saw one,
    /// else computed once per folder per process.
    fn entry_digest(&self, e: &Entry) -> String {
        if let Some(d) = self.digests.lock().unwrap().get(&e.dir) {
            return d.clone();
        }
        let d = e.digest();
        self.digests.lock().unwrap().insert(e.dir.clone(), d.clone());
        d
    }
    /// loadhash: remembers the `outputs_digest` the ENTRY.json `v` of folder `dir` records (none: nothing).
    fn seed_digest(&self, dir: &Path, v: &Value) {
        if let Some(d) = v[OUTPUTS_DIGEST].as_str() {
            self.digests.lock().unwrap().insert(dir.to_owned(), d.to_owned());
        }
    }
    /// loadhash: the output digest of the published entry folder `dir`, from this process's memory or from
    /// `read` (its ENTRY.json value; `None` = unreadable, not remembered).
    fn folder_digest(&self, dir: PathBuf, read: impl FnOnce() -> Option<Value>) -> Option<String> {
        if let Some(d) = self.digests.lock().unwrap().get(&dir) {
            return Some(d.clone());
        }
        let d = value_digest(&read()?);
        self.digests.lock().unwrap().insert(dir, d.clone());
        Some(d)
    }

    fn params_sha(p: &dyn Preparer) -> String {
        sha256_hex(&p.params())
    }

    /// `<kind>@<identity>`: folder/key prefix per (schema, kind, converter version, parameters).
    fn identity_name(&self, p: &dyn Preparer) -> String {
        let id = sha256_hex(format!("{SCHEMA}\n{}\n{}\n{}", p.kind(), p.version(), Self::params_sha(p)).as_bytes());
        format!("{}@{}", p.kind(), &id[..16])
    }
    /// `<dir>/<kind>@<identity>`: one folder per (schema, kind, converter version, parameters).
    pub fn identity_dir(&self, p: &dyn Preparer) -> PathBuf {
        self.dir.join(self.identity_name(p))
    }
    /// Published entry folders of `p`'s identity, newest first (temporary folders excluded).
    fn candidates(&self, p: &dyn Preparer) -> Vec<PathBuf> {
        let mut v: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(self.identity_dir(p))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .filter_map(|e| {
                let m = std::fs::metadata(e.path().join(ENTRY)).ok()?;
                Some((m.modified().ok()?, e.path()))
            })
            .collect();
        v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        v.into_iter().map(|(_, p)| p).collect()
    }

    /// Why the cached entry of `p` cannot be used (`None` = usable). `n` counts the game inputs
    /// confirmed by their content key (`n[0]`) and the ones read and hashed (`n[1]`).
    fn stale(&self, p: &dyn Preparer, source: &dyn GameSource, dir: &Path, n: &mut [usize; 2]) -> Result<Option<String>> {
        let Ok(text) = std::fs::read(dir.join(ENTRY)) else { return Ok(Some("first start".into())) };
        let Ok(v) = serde_json::from_slice::<Value>(&text) else { return Ok(Some("unreadable entry".into())) };
        if v["schema"] != SCHEMA || v["kind"] != p.kind().as_str() {
            return Ok(Some("unreadable entry".into()));
        }
        if v["version"].as_u64() != Some(p.version() as u64) {
            return Ok(Some(format!("converter version {} -> {}", v["version"], p.version())));
        }
        if v["params_sha256"].as_str() != Some(Self::params_sha(p).as_str()) {
            return Ok(Some("authored parameters changed".into()));
        }
        // Every output exists with its recorded size, read from one listing per folder
        // (on Windows the listing carries the sizes; a metadata call per file opens each file).
        let sizes = listed_sizes(dir);
        for o in v["outputs"].as_array().into_iter().flatten() {
            let (Some(n), Some(s)) = (o[0].as_str(), o[1].as_u64()) else { return Ok(Some("unreadable entry".into())) };
            if sizes.get(n) != Some(&s) {
                return Ok(Some(format!("output {n} missing")));
            }
        }
        let recorded = if self.mode == Mode::Full { BTreeMap::new() } else { read_keys(dir) };
        // Current keys of every game input; `keyed` = the source gave a key for each of them.
        let (mut now, mut keyed, mut hashed) = (BTreeMap::new(), true, 0);
        for i in v["inputs"].as_array().into_iter().flatten() {
            let (Some(k), Some(s), Some(d)) = (i[0].as_str(), i[1].as_u64(), i[2].as_str()) else { return Ok(Some("unreadable entry".into())) };
            if let Some(rel) = k.strip_prefix("game:") {
                let cur = source.content_key(rel);
                match &cur {
                    Some(c) => {
                        now.insert(k.to_owned(), c.clone());
                    }
                    None => keyed = false,
                }
                if cur.is_some() && recorded.get(k) == cur.as_ref() {
                    n[0] += 1;
                    continue;
                }
                n[1] += 1;
                hashed += 1;
                let same = match source.read(rel)? {
                    Some(b) => b.len() as u64 == s && sha256_hex(&b) == d,
                    None => s == u64::MAX,
                };
                if !same {
                    return Ok(Some(format!("input changed: {rel}")));
                }
            } else if !k.starts_with("prep:") {
                return Ok(Some("unreadable entry".into()));
            }
        }
        // Every hashed input matched its recorded content: record the current keys, so the next
        // start confirms them without reading (entries of older executables, a changed key whose
        // content did not change, a forced full check).
        if hashed > 0 && keyed && !now.is_empty() {
            write_keys(dir, &now);
        }
        Ok(None)
    }

    fn format_ensure_error(&self, p: &dyn Preparer, kind: &str, source: &dyn GameSource, at: &Path, e: Error) -> Error {
        Error(format!("prepared: {} ({kind}) FAILED: {}; source {}; entry folder {}", p.label(), e.0, source.label(), at.display()))
    }

    /// The entry of `p`: the newest cached one of its identity whose recorded inputs are unchanged,
    /// else a fresh conversion (published atomically next to any other entry). Progress and reasons
    /// go to stderr; a failure names the entry, the reason, the source and the entry folder.
    pub fn ensure(&self, p: &dyn Preparer, source: &dyn GameSource) -> Result<Entry> {
        let kind = p.kind();
        if !valid_kind(&kind) {
            return Err(Error(format!("prepared: bad kind {kind:?}")));
        }
        if !source.is_live() && let Some(e) = self.ready.lock().unwrap().get(&kind) {
            // Already ensured in this process: a cache hit for the caller.
            return Ok(Entry { converted: false, ..e.clone() });
        }
        let at = self.identity_dir(p);
        self.ensure_at(p, source, &at).map_err(|e| self.format_ensure_error(p, &kind, source, &at, e))
    }

    /// Checks whether `p` is already ready or valid in cache without converting, using the same
    /// error formatting as [`Self::ensure`]. Returns `Ok(None)` on cache miss or in `Mode::Verify`.
    fn try_cached_for_ensure(&self, p: &dyn Preparer, source: &dyn GameSource) -> Result<Option<Entry>> {
        let kind = p.kind();
        if !valid_kind(&kind) {
            return Err(Error(format!("prepared: bad kind {kind:?}")));
        }
        if !source.is_live() && let Some(e) = self.ready.lock().unwrap().get(&kind) {
            return Ok(Some(Entry { converted: false, ..e.clone() }));
        }
        if self.mode == Mode::Verify {
            return Ok(None);
        }
        let at = self.identity_dir(p);
        self.cached(p, source).map_err(|e| self.format_ensure_error(p, &kind, source, &at, e))
    }

    /// loadperf Report 72: checks whether a bundled entry record in `entries1204.bin` is usable.
    fn stale_bundle(
        &self,
        p: &dyn Preparer,
        source: &dyn GameSource,
        bundle_key: &str,
        files: &BTreeMap<String, Vec<u8>>,
        n: &mut [usize; 2],
    ) -> Result<Option<String>> {
        let Some(text) = files.get(ENTRY) else { return Ok(Some("first start".into())) };
        let Ok(v) = serde_json::from_slice::<Value>(text) else { return Ok(Some("unreadable entry".into())) };
        if v["schema"] != SCHEMA || v["kind"] != p.kind().as_str() {
            return Ok(Some("unreadable entry".into()));
        }
        if v["version"].as_u64() != Some(p.version() as u64) {
            return Ok(Some(format!("converter version {} -> {}", v["version"], p.version())));
        }
        if v["params_sha256"].as_str() != Some(Self::params_sha(p).as_str()) {
            return Ok(Some("authored parameters changed".into()));
        }
        for o in v["outputs"].as_array().into_iter().flatten() {
            let (Some(name), Some(s)) = (o[0].as_str(), o[1].as_u64()) else { return Ok(Some("unreadable entry".into())) };
            if files.get(name).map(|b| b.len() as u64) != Some(s) {
                return Ok(Some(format!("output {name} missing")));
            }
        }
        let recorded = if self.mode == Mode::Full {
            BTreeMap::new()
        } else {
            files.get(KEYS).map(|raw| parse_keys_bytes(raw)).unwrap_or_default()
        };
        let (mut now, mut keyed, mut hashed) = (BTreeMap::new(), true, 0);
        for i in v["inputs"].as_array().into_iter().flatten() {
            let (Some(k), Some(s), Some(d)) = (i[0].as_str(), i[1].as_u64(), i[2].as_str()) else { return Ok(Some("unreadable entry".into())) };
            if let Some(rel) = k.strip_prefix("game:") {
                let cur = source.content_key(rel);
                match &cur {
                    Some(c) => {
                        now.insert(k.to_owned(), c.clone());
                    }
                    None => keyed = false,
                }
                if cur.is_some() && recorded.get(k) == cur.as_ref() {
                    n[0] += 1;
                    continue;
                }
                n[1] += 1;
                hashed += 1;
                let same = match source.read(rel)? {
                    Some(b) => b.len() as u64 == s && sha256_hex(&b) == d,
                    None => s == u64::MAX,
                };
                if !same {
                    return Ok(Some(format!("input changed: {rel}")));
                }
            } else if !k.starts_with("prep:") {
                return Ok(Some("unreadable entry".into()));
            }
        }
        if hashed > 0 && keyed && !now.is_empty() {
            let _ = crate::prepared_bundle::put_entry_file(&self.dir, bundle_key, KEYS, keys_json(&now));
        }
        Ok(None)
    }

    fn dependency_changed_value(&self, v: &Value, source: &dyn GameSource, live: &mut LiveMemo) -> Result<Option<String>> {
        for i in v["inputs"].as_array().into_iter().flatten() {
            let (Some(k), Some(d)) = (i[0].as_str(), i[2].as_str()) else { continue };
            if let Some(dep) = k.strip_prefix("prep:") {
                if let Some(why) = self.dependency_stale(dep, d, source, live)? {
                    return Ok(Some(why));
                }
            }
        }
        Ok(None)
    }

    /// Why the recorded digest `d` of dependency `dep` is unusable: no such entry, or (live sources) none whose inputs still match.
    fn dependency_stale(&self, dep: &str, d: &str, source: &dyn GameSource, live: &mut LiveMemo) -> Result<Option<String>> {
        let changed = || Some(format!("prepared input changed: {dep}"));
        match self.ready.lock().unwrap().get(dep) {
            Some(e) if self.entry_digest(e) == d => {}
            Some(_) => return Ok(changed()),
            // Not ensured yet in this process: let the conversion ensure it (cheap when cached).
            None if !self.dependency_on_disk(dep, d) => return Ok(changed()),
            None => {}
        }
        if source.is_live() && !self.dependency_live(dep, d, source, live)? {
            return Ok(changed());
        }
        Ok(None)
    }

    /// Some entry of kind `dep` with output digest `digest` has all inputs, transitively, matching `source` now (a cycle is not live).
    fn dependency_live(&self, dep: &str, digest: &str, source: &dyn GameSource, live: &mut LiveMemo) -> Result<bool> {
        let memo_key = (dep.to_owned(), digest.to_owned());
        match live.get(&memo_key) {
            Some(Some(known)) => return Ok(*known),
            Some(None) => return Ok(false),
            None => {}
        }
        live.insert(memo_key.clone(), None);
        let mut usable = false;
        'entries: for (v, recorded) in self.dependency_entries(dep, digest) {
            for i in v["inputs"].as_array().into_iter().flatten() {
                let (Some(k), Some(s), Some(d)) = (i[0].as_str(), i[1].as_u64(), i[2].as_str()) else { continue 'entries };
                let current = if let Some(rel) = k.strip_prefix("game:") {
                    let cur = source.content_key(rel);
                    if cur.is_some() && recorded.get(k) == cur.as_ref() {
                        true
                    } else {
                        match source.read(rel)? {
                            Some(b) => b.len() as u64 == s && sha256_hex(&b) == d,
                            None => s == u64::MAX,
                        }
                    }
                } else if let Some(inner) = k.strip_prefix("prep:") {
                    self.dependency_live(inner, d, source, live)?
                } else {
                    false
                };
                if !current {
                    continue 'entries;
                }
            }
            usable = true;
            break;
        }
        live.insert(memo_key, Some(usable));
        Ok(usable)
    }

    /// ENTRY.json values and recorded content keys of the bundled and loose entries of kind `dep` with output digest `digest`.
    fn dependency_entries(&self, dep: &str, digest: &str) -> Vec<(Value, BTreeMap<String, Option<String>>)> {
        let prefix = format!("{dep}@");
        let keys_of = |raw: Option<&Vec<u8>>| if self.mode == Mode::Full { BTreeMap::new() } else { raw.map(|r| parse_keys_bytes(r)).unwrap_or_default() };
        let mut found = Vec::new();
        if crate::prepared_bundle::enabled() {
            for (key, _) in crate::prepared_bundle::list_prefix(&self.dir, &prefix) {
                let Some(files) = crate::prepared_bundle::get_files(&self.dir, &key) else { continue };
                let Some(v) = files.get(ENTRY).and_then(|t| serde_json::from_slice::<Value>(t).ok()) else { continue };
                if value_digest(&v) == digest {
                    found.push((v, keys_of(files.get(KEYS))));
                }
            }
        }
        let ids = std::fs::read_dir(&self.dir).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&prefix));
        for entry in ids.flat_map(|id| std::fs::read_dir(id.path()).into_iter().flatten().flatten()) {
            let path = entry.path();
            let Some(v) = std::fs::read(path.join(ENTRY)).ok().and_then(|t| serde_json::from_slice::<Value>(&t).ok()) else { continue };
            if value_digest(&v) == digest {
                found.push((v, keys_of(std::fs::read(path.join(KEYS)).ok().as_ref())));
            }
        }
        found
    }

    fn load_valid(&self, p: &dyn Preparer, loc: ValidLoc, t: Instant) -> Result<Entry> {
        match loc {
            ValidLoc::Disk(dir) => self.load(p, &dir, t),
            ValidLoc::Bundle(key, files) => {
                let text = files.get(ENTRY).ok_or_else(|| Error(format!("prepared: bundle {key}: missing {ENTRY}")))?;
                let v: Value = serde_json::from_slice(text).map_err(|e| Error(e.to_string()))?;
                let listing: BTreeMap<String, (u64, String)> = v["outputs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|o| Some((o[0].as_str()?.to_owned(), (o[1].as_u64()?, o[2].as_str()?.to_owned()))))
                    .collect();
                let virtual_dir = key.split('/').fold(self.dir.clone(), |p, part| p.join(part));
                self.seed_digest(&virtual_dir, &v);
                register_mem_entry(&virtual_dir, files);
                Ok(Entry { kind: p.kind(), dir: virtual_dir, files: listing, converted: false, seconds: t.elapsed().as_secs_f64() })
            }
        }
    }

    /// castbg (root 12:42, P2): the entry of `p` when a cached one is usable now, `Ok(None)` when
    /// [`Cache::ensure`] would convert (first start, version bump, changed input, verify mode). Never
    /// converts; a usable entry counts as ensured for the rest of the process.
    pub fn cached(&self, p: &dyn Preparer, source: &dyn GameSource) -> Result<Option<Entry>> {
        let kind = p.kind();
        if !source.is_live() && let Some(e) = self.ready.lock().unwrap().get(&kind) {
            return Ok(Some(Entry { converted: false, ..e.clone() }));
        }
        let t = Instant::now();
        let mut n = [0usize; 2];
        let (valid, _) = self.find_valid(p, source, &mut n)?;
        match valid {
            Some(loc) if self.mode != Mode::Verify => {
                let e = self.load_valid(p, loc, t)?;
                say(format!("prepared: {} ({kind}): cached, {} files, checked in {:.2} s ({} game inputs by content key, {} read)", p.label(), e.files.len(), e.seconds, n[0], n[1]));
                self.ready.lock().unwrap().insert(kind, e.clone());
                Ok(Some(e))
            }
            _ => Ok(None),
        }
    }

    /// The newest usable entry of `p` (bundled in `entries1204.bin` or loose on disk), or none with the first reason why not.
    fn find_valid(&self, p: &dyn Preparer, source: &dyn GameSource, n: &mut [usize; 2]) -> Result<(Option<ValidLoc>, Option<String>)> {
        let mut reason = None;
        let mut live = LiveMemo::new();
        if crate::prepared_bundle::enabled() {
            let prefix = format!("{}/", self.identity_name(p));
            for (key, _) in crate::prepared_bundle::list_prefix(&self.dir, &prefix) {
                let Some(files) = crate::prepared_bundle::get_files(&self.dir, &key) else { continue };
                let r = match self.stale_bundle(p, source, &key, &files, n)? {
                    None => match files.get(ENTRY).and_then(|t| serde_json::from_slice::<Value>(t).ok()) {
                        Some(v) => self.dependency_changed_value(&v, source, &mut live)?,
                        None => Some("unreadable entry".into()),
                    },
                    r => r,
                };
                match r {
                    None => return Ok((Some(ValidLoc::Bundle(key, files)), reason)),
                    Some(r) => reason = reason.or(Some(r)),
                }
            }
        }
        for dir in self.candidates(p) {
            let r = match self.stale(p, source, &dir, n)? {
                None => self.dependency_changed(source, &dir, &mut live)?,
                r => r,
            };
            match r {
                None => return Ok((Some(ValidLoc::Disk(dir)), reason)),
                Some(r) => reason = reason.or(Some(r)),
            }
        }
        Ok((None, reason))
    }

    fn ensure_at(&self, p: &dyn Preparer, source: &dyn GameSource, at: &Path) -> Result<Entry> {
        let kind = p.kind();
        let t = Instant::now();
        let mut n = [0usize; 2];
        let (valid, reason) = self.find_valid(p, source, &mut n)?;
        if self.mode != Mode::Verify {
            if let Some(loc) = valid {
                let e = self.load_valid(p, loc, t)?;
                say(format!("prepared: {} ({kind}): cached, {} files, checked in {:.2} s ({} game inputs by content key, {} read)", p.label(), e.files.len(), e.seconds, n[0], n[1]));
                self.ready.lock().unwrap().insert(kind, e.clone());
                return Ok(e);
            }
        }
        let why = match &valid {
            Some(_) => "verify mode".to_string(),
            None => reason.unwrap_or_else(|| "first start".into()),
        };
        say(format!("prepared: {} ({kind}): converting ({why})", p.label()));
        let inputs = Inputs { cache: self, source, label: p.label(), reads: Default::default(), keys: Default::default(), progress: Mutex::new((Instant::now(), false)), watch: Default::default(), unscoped: Default::default() };
        // A real conversion gets its temporary folder now, so a preparer can stream outputs
        // into it (`Outputs::put_streamed`); verify mode keeps everything in memory for the compare.
        let tmp = tmp_dir(at);
        let _ = std::fs::remove_dir_all(&tmp);
        let mut out = Outputs { spill: valid.is_none().then(|| tmp.clone()), ..Outputs::default() };
        if out.spill.is_some() && link_on() {
            out.donors = Some(Arc::new(Donors::scan(&self.dir, &kind, self.mode == Mode::Full)));
        }
        let prepared = p.prepare(&inputs, &mut out);
        if out.linked[0].0 > 0 {
            let mib = |b: u64| b as f64 / 1048576.0;
            say(format!(
                "prepared: {} ({kind}): {} streamed outputs ({:.1} MiB) linked to identical files of earlier entries, {} written ({:.1} MiB) ({LINK_ENV}=0: all written)",
                p.label(),
                out.linked[0].0,
                mib(out.linked[0].1),
                out.linked[1].0,
                mib(out.linked[1].1)
            ));
        }
        // start: a stop request during the conversion publishes nothing (a preparer may have
        // recorded the interrupted parts as refused); the entries published before stay and the
        // next start converts this one again.
        // A conversion with a resume journal keeps its folder for the next start.
        if crate::stop::requested() || prepared.is_err() {
            if tmp.join(JOURNAL).is_file() {
                say(format!("prepared: {} ({kind}): the unfinished conversion is kept for the next start ({}; resume, {RESUME_ENV}=0: removed)", p.label(), tmp.display()));
            } else {
                let _ = std::fs::remove_dir_all(&tmp);
            }
        }
        if crate::stop::requested() {
            return Err(Error(format!("{} (conversion not published)", crate::stop::STOPPED)));
        }
        prepared?;
        let reads = inputs.reads.into_inner().unwrap();
        let keys = inputs.keys.into_inner().unwrap();
        if let Some(loc) = valid {
            // Verify mode with a valid entry: the new bytes must equal the cached ones.
            let old = self.load_valid(p, loc, t)?;
            let now: BTreeMap<String, (u64, String)> = out.listing();
            let bad: Vec<&String> = now.keys().chain(old.files.keys()).filter(|n| now.get(*n) != old.files.get(*n)).collect();
            if !bad.is_empty() {
                return Err(Error(format!(
                    "verify: conversion differs from the cached entry {} ({} files: {:?})",
                    old.dir.display(),
                    bad.len(),
                    &bad[..bad.len().min(8)]
                )));
            }
            say(format!("prepared: {} ({kind}): verify OK, {} files identical in {:.2} s", p.label(), now.len(), t.elapsed().as_secs_f64()));
            self.ready.lock().unwrap().insert(kind, old.clone());
            return Ok(old);
        }
        let _ = std::fs::remove_file(tmp.join(JOURNAL)); // Not part of the entry
        let e = self.publish(p, at, out, tmp, reads, keys, t)?;
        let kept = if e.converted { "" } else { " (kept the entry another process published first)" };
        say(format!(
            "prepared: {} ({kind}): {} files, {:.1} MiB in {:.2} s -> {}{kept}",
            p.label(),
            e.files.len(),
            e.files.values().map(|f| f.0).sum::<u64>() as f64 / 1048576.0,
            e.seconds,
            e.dir.display()
        ));
        let e = Entry { converted: true, ..e };
        self.ready.lock().unwrap().insert(kind, e.clone());
        Ok(e)
    }

    fn dependency_changed(&self, source: &dyn GameSource, dir: &Path, live: &mut LiveMemo) -> Result<Option<String>> {
        let v: Value = match std::fs::read(dir.join(ENTRY)).ok().and_then(|t| serde_json::from_slice(&t).ok()) {
            Some(v) => v,
            None => return Ok(Some("unreadable entry".into())),
        };
        self.dependency_changed_value(&v, source, live)
    }

    /// Some published entry of kind `dep` (any identity) has output digest `digest`. loadhash: the digest an
    /// ENTRY.json records (`outputs_digest`) is compared as a string; only entries of older executables have their
    /// listing hashed, once per folder per process (see the module notes).
    fn dependency_on_disk(&self, dep: &str, digest: &str) -> bool {
        let prefix = format!("{dep}@");
        let entry_of = |path: &Path| std::fs::read(path.join(ENTRY)).ok().and_then(|t| serde_json::from_slice::<Value>(&t).ok());
        if crate::prepared_bundle::enabled() {
            for (key, _) in crate::prepared_bundle::list_prefix(&self.dir, &prefix) {
                let virtual_dir = key.split('/').fold(self.dir.clone(), |p, part| p.join(part));
                let found = self.folder_digest(virtual_dir, || {
                    let files = crate::prepared_bundle::get_files(&self.dir, &key)?;
                    files.get(ENTRY).and_then(|t| serde_json::from_slice::<Value>(t).ok())
                });
                if found.as_deref() == Some(digest) {
                    return true;
                }
            }
        }
        let ids = std::fs::read_dir(&self.dir).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&prefix));
        ids.flat_map(|id| std::fs::read_dir(id.path()).into_iter().flatten().flatten()).any(|e| {
            let path = e.path();
            // A temporary folder (`.tmp-*`) is renamed away: read it every time, never remember it.
            let found = if e.file_name().to_string_lossy().starts_with('.') {
                entry_of(&path).map(|c| value_digest(&c))
            } else {
                self.folder_digest(path.clone(), || entry_of(&path))
            };
            found.as_deref() == Some(digest)
        })
    }

    fn load(&self, p: &dyn Preparer, dir: &Path, t: Instant) -> Result<Entry> {
        let v: Value = serde_json::from_slice(&std::fs::read(dir.join(ENTRY)).map_err(|e| Error(format!("prepared: {}: {e}", dir.display())))?).map_err(|e| Error(e.to_string()))?;
        self.seed_digest(dir, &v);
        let files = v["outputs"].as_array().into_iter().flatten().filter_map(|o| Some((o[0].as_str()?.to_owned(), (o[1].as_u64()?, o[2].as_str()?.to_owned())))).collect();
        Ok(Entry { kind: p.kind(), dir: dir.into(), files, converted: false, seconds: t.elapsed().as_secs_f64() })
    }

    /// Writes the entry into `<at>/.tmp-<pid>-<n>/` and renames it to `<at>/<inputs>/`. Never moves
    /// or deletes a published folder: when `<at>/<inputs>/` already holds a complete entry (another
    /// process was first), that entry is kept and returned with `converted: false`.
    /// `tmp` is the conversion's temporary folder (it may already hold the streamed outputs).
    #[allow(clippy::too_many_arguments)]
    fn publish(&self, p: &dyn Preparer, at: &Path, out: Outputs, tmp: PathBuf, reads: BTreeMap<String, (u64, String)>, keys: BTreeMap<String, Option<String>>, t: Instant) -> Result<Entry> {
        let io = |e: std::io::Error, path: &Path| Error(format!("{}: {e}", path.display()));
        let inputs_key = {
            let mut h = Sha256::new();
            for (k, (s, d)) in &reads {
                h.update(format!("{k}\t{s}\t{d}\n").as_bytes());
            }
            format!("{:x}", h.finalize())
        };
        // loadperf Report 72: store small non-streamed entries in `entries1204.bin` + `entries1204.idx`
        // instead of creating nested `<kind>@<id>/<inputs>/` loose file trees on disk.
        let total_mem_bytes: u64 = out.files.values().map(|b| b.len() as u64).sum();
        if crate::prepared_bundle::enabled()
            && out.streamed.is_empty()
            && total_mem_bytes <= crate::prepared_bundle::MAX_BUNDLE_ENTRY_BYTES
        {
            let _ = std::fs::remove_dir_all(&tmp);
            let mut files = BTreeMap::new();
            let mut bundle_files = BTreeMap::new();
            for (name, bytes) in out.files {
                files.insert(name.clone(), (bytes.len() as u64, sha256_hex(&bytes)));
                bundle_files.insert(name, bytes);
            }
            let outputs_digest = files_digest(&files);
            let entry = json!({
                "schema": SCHEMA,
                "kind": p.kind(),
                "label": p.label(),
                "version": p.version(),
                "params_sha256": Self::params_sha(p),
                "seconds": t.elapsed().as_secs_f64(),
                "inputs": reads.iter().map(|(k, (s, d))| json!([k, s, d])).collect::<Vec<_>>(),
                "outputs": files.iter().map(|(k, (s, d))| json!([k, s, d])).collect::<Vec<_>>(),
                OUTPUTS_DIGEST: outputs_digest,
            });
            let text = serde_json::to_vec_pretty(&entry).map_err(|e| Error(e.to_string()))?;
            if !keys.is_empty() {
                bundle_files.insert(KEYS.to_owned(), keys_json(&keys));
            }
            bundle_files.insert(ENTRY.to_owned(), text);
            let bundle_key = format!("{}/{}", self.identity_name(p), &inputs_key[..16]);
            crate::prepared_bundle::put_files(&self.dir, &bundle_key, &bundle_files)?;
            let virtual_dir = at.join(&inputs_key[..16]);
            self.digests.lock().unwrap().insert(virtual_dir.clone(), outputs_digest);
            register_mem_entry(&virtual_dir, bundle_files);
            return Ok(Entry { kind: p.kind(), dir: virtual_dir, files, converted: true, seconds: t.elapsed().as_secs_f64() });
        }
        if let Err(e) = std::fs::create_dir_all(at) {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(io(e, at));
        }
        let dir = at.join(&inputs_key[..16]);
        if let Some(e) = self.complete(p, &dir, t) {
            let _ = std::fs::remove_dir_all(&tmp);
            return Ok(e);
        }
        let n = serial();
        remove_stale_tmp(at, &tmp, STALE_TMP);
        let written = (|| -> Result<BTreeMap<String, (u64, String)>> {
            std::fs::create_dir_all(&tmp).map_err(|e| io(e, &tmp))?;
            // The streamed outputs are in `tmp` already.
            let mut files = out.streamed.clone();
            for (name, bytes) in &out.files {
                let path = tmp.join(name);
                if let Some(d) = path.parent() {
                    std::fs::create_dir_all(d).map_err(|e| io(e, d))?;
                }
                std::fs::write(&path, bytes).map_err(|e| io(e, &path))?;
                files.insert(name.clone(), (bytes.len() as u64, sha256_hex(bytes)));
            }
            let entry = json!({
                "schema": SCHEMA,
                "kind": p.kind(),
                "label": p.label(),
                "version": p.version(),
                "params_sha256": Self::params_sha(p),
                "seconds": t.elapsed().as_secs_f64(),
                "inputs": reads.iter().map(|(k, (s, d))| json!([k, s, d])).collect::<Vec<_>>(),
                "outputs": files.iter().map(|(k, (s, d))| json!([k, s, d])).collect::<Vec<_>>(),
                OUTPUTS_DIGEST: files_digest(&files),
            });
            let text = serde_json::to_vec_pretty(&entry).map_err(|e| Error(e.to_string()))?;
            if !keys.is_empty() {
                std::fs::write(tmp.join(KEYS), keys_json(&keys)).map_err(|e| io(e, &tmp))?;
            }
            // ENTRY.json last: a folder without it is never taken for an entry.
            std::fs::write(tmp.join(ENTRY), text).map_err(|e| io(e, &tmp))?;
            Ok(files)
        })();
        let files = match written {
            Ok(f) => f,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(e);
            }
        };
        let mut dir = dir;
        if let Err(err) = rename_entry(&tmp, &dir) {
            // Reserve the alternate name for an existing, damaged destination. If the
            // Windows rename failed without a collision, preserve its original error.
            if cfg!(windows) && dir.symlink_metadata().is_err() {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(io(err, &dir));
            }
            // Another process published the same entry first: keep its folder.
            if let Some(e) = self.complete(p, &dir, t) {
                let _ = std::fs::remove_dir_all(&tmp);
                return Ok(e);
            }
            // A damaged folder of the same inputs (an output missing): it is never deleted (a reader
            // may hold it); publish beside it, the lookup takes the newest complete folder.
            let alt = at.join(format!("{}-{}-{n}", &inputs_key[..16], std::process::id()));
            if let Err(e) = rename_entry(&tmp, &alt) {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(io(e, &alt));
            }
            dir = alt;
        }
        Ok(Entry { kind: p.kind(), dir, files, converted: true, seconds: t.elapsed().as_secs_f64() })
    }

    /// The entry in `dir` when it is complete (ENTRY.json of `p`'s identity, every output present
    /// with its recorded size), as a cache hit.
    fn complete(&self, p: &dyn Preparer, dir: &Path, t: Instant) -> Option<Entry> {
        let v: Value = serde_json::from_slice(&std::fs::read(dir.join(ENTRY)).ok()?).ok()?;
        let ok = v["schema"] == SCHEMA
            && v["kind"] == p.kind().as_str()
            && v["version"].as_u64() == Some(p.version() as u64)
            && v["params_sha256"].as_str() == Some(Self::params_sha(p).as_str())
            && v["outputs"].as_array().into_iter().flatten().all(|o| {
                matches!((o[0].as_str(), o[1].as_u64()), (Some(n), Some(s)) if std::fs::metadata(dir.join(n)).is_ok_and(|m| m.len() == s))
            });
        if !ok {
            return None;
        }
        self.load(p, dir, t).ok()
    }

    /// Ensures every preparer in order, continuing past failures: each failure is printed (entry,
    /// reason, source, folder) and returned; the caller installs the entries that succeeded and the
    /// consumers of a failed kind use their labelled legacy path.
    ///
    /// Known independent shader conversions (`grass-wgsl`, `standard-spirv`, `prep-lift-terrain-cs`)
    /// may overlap on bounded worker threads when cold and no thread progress sink or job scope is
    /// active; returned entries and errors always stay in `list` order.
    pub fn ensure_each(&self, list: &[&dyn Preparer], source: &dyn GameSource) -> (Vec<Entry>, Vec<Error>) {
        self.ensure_each_with(list, source, overlap_thread_budget(), usize::MAX)
    }

    fn ensure_each_with(
        &self,
        list: &[&dyn Preparer],
        source: &dyn GameSource,
        thread_budget: usize,
        spawn_limit: usize,
    ) -> (Vec<Entry>, Vec<Error>) {
        let t = Instant::now();
        let (mut out, mut failed) = (Vec::new(), Vec::new());
        let kinds: Vec<String> = list.iter().map(|p| p.kind()).collect();
        let plan = plan_overlap(&kinds, has_thread_progress(), has_job_scope(), thread_budget);
        let push_result = |res: Result<Entry>, out: &mut Vec<Entry>, failed: &mut Vec<Error>| match res {
            Ok(e) => out.push(e),
            Err(e) => {
                say(format!("{}; its consumers use their legacy path", e.0));
                failed.push(e);
            }
        };
        if let Some(plan) = plan {
            for p in &list[..plan.tail_start] {
                push_result(self.ensure(*p, source), &mut out, &mut failed);
            }
            let tail_len = list.len() - plan.tail_start;
            let mut tail_results: Vec<Option<Result<Entry>>> = (0..tail_len).map(|_| None).collect();
            // Warm hits resolve on the calling thread in original order without spawning threads.
            for idx in plan.tail_start..list.len() {
                match self.try_cached_for_ensure(list[idx], source) {
                    Ok(Some(entry)) => tail_results[idx - plan.tail_start] = Some(Ok(entry)),
                    Ok(None) => {}
                    Err(err) => tail_results[idx - plan.tail_start] = Some(Err(err)),
                }
            }
            let cold_overlap: Vec<usize> = plan
                .overlap_indices
                .iter()
                .copied()
                .filter(|&idx| tail_results[idx - plan.tail_start].is_none())
                .collect();
            if cold_overlap.len() >= 2 {
                let batch = self.run_overlapped(list, &cold_overlap, source, thread_budget, spawn_limit);
                for (list_idx, res) in cold_overlap.into_iter().zip(batch) {
                    tail_results[list_idx - plan.tail_start] = Some(res);
                }
            } else {
                for list_idx in cold_overlap {
                    tail_results[list_idx - plan.tail_start] = Some(self.ensure(list[list_idx], source));
                }
            }
            for idx in plan.serial_tail_indices {
                if tail_results[idx - plan.tail_start].is_none() {
                    tail_results[idx - plan.tail_start] = Some(self.ensure(list[idx], source));
                }
            }
            for res in tail_results {
                push_result(res.expect("every tail entry ran"), &mut out, &mut failed);
            }
        } else {
            for p in list {
                push_result(self.ensure(*p, source), &mut out, &mut failed);
            }
        }
        let conv = out.iter().filter(|e| e.converted).count();
        say(format!(
            "prepared: {} entries ({conv} converted, {} cached, {} FAILED) in {:.2} s, cache {}",
            out.len() + failed.len(),
            out.len() - conv,
            failed.len(),
            t.elapsed().as_secs_f64(),
            self.dir.display()
        ));
        (out, failed)
    }

    fn run_overlapped(
        &self,
        list: &[&dyn Preparer],
        cold_overlap: &[usize],
        source: &dyn GameSource,
        thread_budget: usize,
        spawn_limit: usize,
    ) -> Vec<Result<Entry>> {
        // At most three independent shaders. Spawn the longest jobs first and run
        // the rest here, including any job for which thread creation failed.
        let workers = thread_budget.min(cold_overlap.len()).saturating_sub(1).min(spawn_limit);
        #[cfg(test)]
        let bundle = crate::prepared_bundle::enabled();
        std::thread::scope(|scope| {
            let mut jobs = Vec::with_capacity(workers);
            for &idx in &cold_overlap[..workers] {
                let worker = std::thread::Builder::new()
                    .name(format!("prepare {}", list[idx].kind()))
                    .stack_size(OVERLAP_STACK_BYTES)
                    .spawn_scoped(scope, move || {
                        #[cfg(test)]
                        crate::prepared_bundle::set_thread_override_for_test(Some(bundle));
                        self.ensure(list[idx], source)
                    });
                match worker {
                    Ok(job) => jobs.push(job),
                    Err(_) => break,
                }
            }
            let local: Vec<_> = cold_overlap[jobs.len()..].iter().map(|&idx| self.ensure(list[idx], source)).collect();
            jobs.into_iter()
                .map(|job| job.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
                .chain(local)
                .collect()
        })
    }

    /// Ensures every preparer in order and prints one summary line.
    pub fn ensure_all(&self, list: &[&dyn Preparer], source: &dyn GameSource) -> Result<Vec<Entry>> {
        let t = Instant::now();
        let mut out = Vec::new();
        for p in list {
            out.push(self.ensure(*p, source)?);
        }
        let conv = out.iter().filter(|e| e.converted).count();
        say(format!("prepared: {} entries ({conv} converted, {} cached) in {:.2} s, cache {}", out.len(), out.len() - conv, t.elapsed().as_secs_f64(), self.dir.display()));
        Ok(out)
    }
}

// ------------------------------------------------------------------ jobs ----
// Per-job read records of a conversion that packs independent
// jobs (cast). A preparer opens a [`JobScope`] on the thread that runs one job. Every input key that
// [`Inputs`] hands out on that thread, and every memo hit the preparer notes with [`Inputs::note_read`],
// is collected for that job. While [`Inputs::watch_jobs`] is on, a read or note on a thread without an
// open scope (a helper thread inside a job) marks the job records of the conversion incomplete
// ([`Inputs::unscoped`]); the preparer then records none. A record is a cache key only: a job whose
// record does not match is converted as before.
thread_local! {
    static JOB_SCOPE: std::cell::RefCell<Option<JobReads>> = const { std::cell::RefCell::new(None) };
}
fn has_job_scope() -> bool {
    JOB_SCOPE.with(|s| s.borrow().is_some())
}
/// What one job read and noted (see [`JobScope`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JobReads {
    /// Input keys as [`Inputs`] records them (`game:<rel>`, `prep:<kind>`).
    pub reads: std::collections::BTreeSet<String>,
    /// Other things the job used, named by the preparer (e.g. `texture:<path>`).
    pub notes: std::collections::BTreeSet<String>,
}
/// Collects [`JobReads`] on this thread until [`JobScope::finish`] (dropped: discarded). The scope
/// that was open before is restored either way.
pub struct JobScope {
    prev: Option<Option<JobReads>>,
}
impl JobScope {
    pub fn open() -> Self {
        Self { prev: Some(JOB_SCOPE.with(|s| s.replace(Some(JobReads::default())))) }
    }
    pub fn finish(mut self) -> JobReads {
        let prev = self.prev.take().flatten();
        JOB_SCOPE.with(|s| s.replace(prev)).unwrap_or_default()
    }
}
impl Drop for JobScope {
    fn drop(&mut self) {
        if let Some(prev) = self.prev.take() {
            JOB_SCOPE.with(|s| *s.borrow_mut() = prev);
        }
    }
}
/// Adds `key` to the scope open on this thread (`notes` when `note`, else `reads`); `false` = none open.
fn scope_note(key: &str, note: bool) -> bool {
    JOB_SCOPE.with(|s| match s.borrow_mut().as_mut() {
        Some(j) => {
            if note {
                j.notes.insert(key.to_owned());
            } else {
                j.reads.insert(key.to_owned());
            }
            true
        }
        None => false,
    })
}
/// The input key that [`Inputs::game_opt`] records for `rel`.
pub fn game_key(rel: &str) -> String {
    format!("game:{}", rel.replace('\\', "/").to_ascii_lowercase())
}
impl Inputs<'_> {
    /// Notes input `key` for the job scope of this thread (a preparer's memo hit of an input
    /// read before).
    pub fn note_read(&self, key: &str) {
        self.note(key, false);
    }
    /// Notes something else a job used (`<kind>:<name>`, e.g. a texture it registered).
    pub fn note_job(&self, key: &str) {
        self.note(key, true);
    }
    fn note(&self, key: &str, note: bool) {
        if !scope_note(key, note) && self.watch.load(std::sync::atomic::Ordering::SeqCst) {
            let mut first = self.unscoped.lock().unwrap();
            if first.is_none() {
                *first = Some(key.to_owned());
            }
        }
    }
    /// While on, a read or note outside any job scope makes [`Self::unscoped`] report it.
    pub fn watch_jobs(&self, on: bool) {
        self.watch.store(on, std::sync::atomic::Ordering::SeqCst);
    }
    /// The first key read or noted outside any job scope while watched (`None`: every read of
    /// the watched jobs was inside a scope).
    pub fn unscoped(&self) -> Option<String> {
        self.unscoped.lock().unwrap().clone()
    }
    /// Size and SHA-256 of input `key` as this conversion recorded it.
    pub fn recorded(&self, key: &str) -> Option<(u64, String)> {
        self.reads.lock().unwrap().get(key).cloned()
    }
    /// `D2R_PREPARED=full`, so the files of earlier entries are compared by their bytes too.
    pub fn full_check(&self) -> bool {
        self.cache.mode == Mode::Full
    }
    /// Published entry folders of `kind` (any identity) whose ENTRY.json lists output `name`,
    /// newest first, each with its output listing (name -> size, SHA-256). Temporary folders and
    /// unreadable entries are left out.
    pub fn published(&self, kind: &str, name: &str) -> Vec<(PathBuf, BTreeMap<String, (u64, String)>)> {
        self.published_with_meta(kind, Some(name), usize::MAX)
            .into_iter()
            .map(|d| (d.dir, d.outputs))
            .collect()
    }
    /// Published entry folders of `kind` (any identity), newest first, with their
    /// recorded outputs, inputs and `INPUT_KEYS.json` content keys (empty in `Mode::Full`).
    /// `required_output`: when `Some(n)`, only entries whose `outputs` contain `n`.
    pub fn published_with_meta(&self, kind: &str, required_output: Option<&str>, limit: usize) -> Vec<PublishedDonor> {
        let prefix = format!("{kind}@");
        let mut v = Vec::new();
        let ids = std::fs::read_dir(&self.cache.dir).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&prefix));
        for e in ids.flat_map(|id| std::fs::read_dir(id.path()).into_iter().flatten().flatten()) {
            if e.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = e.path().join(ENTRY);
            let Some(t) = std::fs::metadata(&path).and_then(|m| m.modified()).ok() else { continue };
            let Some(j) = std::fs::read(&path).ok().and_then(|t| serde_json::from_slice::<Value>(&t).ok()) else { continue };
            if j["schema"] != SCHEMA || j["kind"] != kind {
                continue;
            }
            let outputs: BTreeMap<String, (u64, String)> = j["outputs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| Some((o[0].as_str()?.to_owned(), (o[1].as_u64()?, o[2].as_str()?.to_owned()))))
                .collect();
            if required_output.is_some_and(|name| !outputs.contains_key(name)) {
                continue;
            }
            let inputs: BTreeMap<String, (u64, String)> = j["inputs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|i| Some((i[0].as_str()?.to_owned(), (i[1].as_u64()?, i[2].as_str()?.to_owned()))))
                .collect();
            v.push((t, e.path(), outputs, inputs));
        }
        v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        v.truncate(limit);
        let full = self.full_check();
        v.into_iter()
            .map(|(_, dir, outputs, inputs)| {
                let keys = if full { BTreeMap::new() } else { read_keys(&dir) };
                PublishedDonor { dir, outputs, inputs, keys }
            })
            .collect()
    }
    /// Confirm that input `key` (`game:<rel>`) still has `(size, sha)` using the
    /// donor's recorded `INPUT_KEYS.json` content key when available (zero file read), falling
    /// back to [`Self::game_opt`] when the key is absent, changed, or in `Mode::Full`. Records
    /// both `reads` and `keys` on a match so the new entry's `ENTRY.json` and `INPUT_KEYS.json`
    /// match a full conversion.
    pub fn confirm_game(&self, key: &str, want: (u64, &str), donor_keys: &BTreeMap<String, Option<String>>) -> Result<bool> {
        if let Some(rec) = self.recorded(key) {
            return Ok(rec.0 == want.0 && rec.1 == want.1);
        }
        let Some(rel) = key.strip_prefix("game:") else {
            return Ok(false);
        };
        if !self.full_check() {
            if let Some(cur) = self.source.content_key(rel) {
                if donor_keys.get(key) == Some(&cur) {
                    self.keys.lock().unwrap().insert(key.to_owned(), cur);
                    self.reads.lock().unwrap().insert(key.to_owned(), (want.0, want.1.to_owned()));
                    return Ok(true);
                }
            }
        }
        self.game_opt(rel)?;
        Ok(self.recorded(key).is_some_and(|rec| rec.0 == want.0 && rec.1 == want.1))
    }
}
/// One published donor entry returned by [`Inputs::published_with_meta`].
pub struct PublishedDonor {
    pub dir: PathBuf,
    pub outputs: BTreeMap<String, (u64, String)>,
    pub inputs: BTreeMap<String, (u64, String)>,
    pub keys: BTreeMap<String, Option<String>>,
}
impl Outputs {
    /// Outputs go into the conversion's temporary folder (not verify mode or a scratch set).
    pub fn streaming(&self) -> bool {
        self.spill.is_some()
    }
    /// Size and SHA-256 of output `name` (streamed, or kept in memory as in verify mode).
    pub fn streamed(&self, name: &str) -> Option<(u64, String)> {
        self.streamed.get(name).cloned().or_else(|| self.files.get(name).map(|b| (b.len() as u64, sha256_hex(b))))
    }
    /// Publishes output `name` as the published file `src`, which an earlier entry lists with
    /// (`size`, `sha`): a hard link, else a copy of the same size. `compare` reads `src` and checks its SHA-256
    /// first (`D2R_PREPARED=full`). `Ok(false)` = nothing done (no temporary folder, `src` missing, of another
    /// size or other bytes, link and copy failed); the caller then converts the output itself.
    pub fn link_published(&mut self, name: &str, src: &Path, size: u64, sha: &str, compare: bool) -> Result<bool> {
        let Some(dir) = self.spill.clone() else { return Ok(false) };
        self.admit(name)?;
        if !std::fs::metadata(src).is_ok_and(|m| m.is_file() && m.len() == size) {
            return Ok(false);
        }
        if compare && !std::fs::read(src).is_ok_and(|b| b.len() as u64 == size && sha256_hex(&b) == sha) {
            return Ok(false);
        }
        let path = dir.join(name);
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| Error(format!("{}: {e}", d.display())))?;
        }
        if !(std::fs::hard_link(src, &path).is_ok() || std::fs::copy(src, &path).is_ok_and(|n| n == size)) {
            let _ = std::fs::remove_file(&path);
            return Ok(false);
        }
        self.linked[0].0 += 1;
        self.linked[0].1 += size;
        self.streamed.insert(name.to_owned(), (size, sha.to_owned()));
        Ok(true)
    }
}

// ------------------------------------------------------------ resume ----
// clientload resume (root 2026-11-29: "a conversion killed at the cap is lost: fix this, a user's first
// start after an update must not lose its work either"). A preparer that packs independent jobs into streamed
// outputs appends one journal line per finished job to its conversion's temporary folder ([`Outputs::journal`]).
// A conversion that stops (window closed, stop request) or fails keeps that folder when it holds a journal (a
// killed process leaves it anyway). The next conversion of the same entry identity (kind, version, parameters: the
// same identity folder) lists those folders ([`Outputs::resume_dirs`]); the preparer checks each journaled job's
// recorded inputs against this conversion's and links the finished outputs ([`Outputs::link_published`])
// instead of converting them again. Stale folders go as before (`remove_stale_tmp`, one hour, at a publish).
// The journal is no output and leaves the folder before the publish. `D2R_PREPARED_RESUME=0`: no journal, a
// stopped or failed conversion's folder is removed as before.
pub const RESUME_ENV: &str = "D2R_PREPARED_RESUME";
pub const JOURNAL: &str = "RESUME.jsonl";
pub fn resume_on() -> bool {
    std::env::var(RESUME_ENV).map_or(true, |v| v.trim() != "0")
}
impl Outputs {
    /// resume: unfinished conversions of this entry identity that hold a journal, newest journal first (never
    /// this conversion's own folder). Empty without a temporary folder or with resume off.
    pub fn resume_dirs(&self) -> Vec<PathBuf> {
        let Some(own) = self.spill.as_ref().filter(|_| resume_on()) else { return Vec::new() };
        let Some(at) = own.parent() else { return Vec::new() };
        let mut v: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(at)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".tmp-"))
            .map(|e| e.path())
            .filter(|p| p != own)
            .filter_map(|p| Some((std::fs::metadata(p.join(JOURNAL)).and_then(|m| m.modified()).ok()?, p)))
            .collect();
        v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        v.into_iter().map(|(_, p)| p).collect()
    }
    /// resume: appends `line` (one JSON value, no newline) to this conversion's journal; `Ok(false)` without a
    /// temporary folder or with resume off. Call it after the job's outputs are written.
    pub fn journal(&self, line: &str) -> Result<bool> {
        use std::io::Write;
        let Some(dir) = self.spill.as_ref().filter(|_| resume_on()) else { return Ok(false) };
        std::fs::create_dir_all(dir).map_err(|e| Error(format!("{}: {e}", dir.display())))?;
        let path = dir.join(JOURNAL);
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path).map_err(|e| Error(format!("{}: {e}", path.display())))?;
        f.write_all(format!("{line}\n").as_bytes()).map_err(|e| Error(format!("{}: {e}", path.display())))?;
        Ok(true)
    }
}
impl Inputs<'_> {
    /// resume: every input this conversion has recorded so far (key -> size, SHA-256).
    pub fn reads_now(&self) -> BTreeMap<String, (u64, String)> {
        self.reads.lock().unwrap().clone()
    }
}

// ------------------------------------------------------- process-wide entries ----
static READY: std::sync::OnceLock<BTreeMap<String, Entry>> = std::sync::OnceLock::new();

/// Publishes the entries prepared at start for consumers in any crate (once per process).
pub fn install(entries: &[Entry]) -> Result<()> {
    READY.set(entries.iter().map(|e| (e.kind.clone(), e.clone())).collect()).map_err(|_| Error("prepared: entries already installed".into()))
}
/// True once the immutable installation has been published, even when
/// some conversions failed or no entries were requested.
pub fn installed() -> bool {
    READY.get().is_some()
}
/// Entry `kind` prepared at start; `None` when the cache is off or the kind was not prepared
/// (the consumer then uses its labelled legacy path).
pub fn get(kind: &str) -> Option<&'static Entry> {
    READY.get()?.get(kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Upper(u32);

    #[test]
    fn loose_overlay_cache_and_hooks() {
        use crate::source::{AssetSource, ExtractedFolder};
        use d2_mod::{AssetReadRaw, HookFlow, ModManager, Phase};
        use std::fs;

        const CHILD: &str = "D2R_OVERLAY_TEST_ROOT";
        let Some(root) = std::env::var_os(CHILD) else {
            let (root, _, _) = fixture("overlay");
            let test = format!("{}::loose_overlay_cache_and_hooks", module_path!().split_once("::").unwrap().1);
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &test, "--nocapture"])
                .env(CHILD, &root)
                .env("D2R_GAME_FILES_OFFLINE", "1")
                .output().unwrap();
            fs::remove_dir_all(root).unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success() && stdout.contains("overlay verified"), "{stdout}\n{stderr}");
            return;
        };
        let root = PathBuf::from(root);
        let retail = "900150983cd24fb0d6963f7d28e17f72";
        fs::write(root.join("game/manifest.tsv"), format!("data/a.txt\t{retail}\n")).unwrap();
        let g = crate::gamefiles::init(&root).unwrap();
        let open = || Cache::open(&root.join("cache"), Mode::On).unwrap();
        let cache = open();
        let prepare = || cache.ensure(&Upper(1), &InstalledGame).unwrap();
        assert_eq!(g.content_key("data/a.txt").as_deref(), Some(retail));
        assert_eq!(g.read("data/a.txt").unwrap(), b"abc");
        assert_eq!(g.read_io("data/missing.txt").unwrap_err().kind(), std::io::ErrorKind::NotFound);
        assert_eq!(prepare().read("missing").unwrap(), [0]);

        let package = root.join("mods/example");
        let files = package.join("files");
        fs::create_dir_all(&files).unwrap();
        fs::write(package.join("mod.toml"),
            "id='example'\nname='Example'\n[[asset_overlays]]\ndir='files'\nvirtual_prefix='DATA'").unwrap();
        fs::write(files.join("A.txt"), b"abc").unwrap();
        fs::write(files.join("Missing.TXT"), b"abc").unwrap();
        let mut manager = ModManager::new(d2_mod::global_hooks().clone());
        manager.discover_dir(&root.join("mods")).unwrap();
        manager.enable_all().unwrap();
        g.mount_mod_overlays(&manager).unwrap();
        let key = g.content_key("data/a.txt").unwrap();
        assert_ne!(key, retail);
        assert_eq!(key, g.content_key(r"DATA\A.TXT").unwrap());
        assert_ne!(key, g.content_key("data/missing.txt").unwrap());
        assert!(cache.cached(&Upper(1), &InstalledGame).unwrap().is_none());
        assert_eq!(prepare().read("missing").unwrap(), [1]);
        assert!(!prepare().converted);
        fs::write(files.join("A.txt"), b"def").unwrap();
        assert_ne!(key, g.content_key("data/a.txt").unwrap());
        assert_eq!(prepare().read("sub/a.up").unwrap(), b"DEF");
        assert!(!open().ensure(&Upper(1), &InstalledGame).unwrap().converted);
        fs::write(files.join("Missing.TXT"), b"xyz").unwrap();
        assert!(prepare().converted);
        let mut source = ExtractedFolder::new(&root).unwrap();
        let asset = source.read(r"DATA\A.txt").unwrap();
        assert_eq!(asset.content_key(), g.content_key_bytes("data/a.txt"));
        d2_mod::global_hooks().register::<AssetReadRaw, _>("example", Phase::After, 0, |payload| {
            payload.bytes.push(b'!');
            HookFlow::Continue
        });
        assert_eq!(g.read_io_unhooked("data/missing.txt").unwrap(), b"xyz");
        assert_eq!(g.read("data/missing.txt").unwrap(), b"xyz!");
        assert_eq!(source.read("data/a.txt").unwrap().content_key(), None);
        assert_eq!(prepare().read("sub/a.up").unwrap(), b"DEF!");
        assert_eq!(fs::read(root.join("game/data/a.txt")).unwrap(), b"abc");
        println!("overlay verified");
    }

    /// resume: a failed conversion with a journal keeps its folder; the next one lists it, links its finished
    /// output and publishes an entry without the journal.
    #[test]
    fn resume_keeps_the_journal_folder_and_links_finished_outputs() {
        struct Jobs(bool);
        impl Preparer for Jobs {
            fn kind(&self) -> String {
                "resume-test".into()
            }
            fn version(&self) -> u32 {
                1
            }
            fn prepare(&self, _: &Inputs, out: &mut Outputs) -> Result<()> {
                let donors = out.resume_dirs();
                let reused = donors.first().is_some_and(|d| out.link_published("a.bin", &d.join("a.bin"), 3, &sha256_hex(b"aaa"), true).unwrap());
                if !reused {
                    out.put_streamed("a.bin", b"aaa".to_vec())?;
                }
                out.journal(r#"{"job":"a"}"#)?;
                if self.0 {
                    return Err(Error("killed after job a".into()));
                }
                assert!(reused, "the second conversion takes job a from the first");
                out.put_streamed("b.bin", b"bbb".to_vec())
            }
        }
        let root = std::env::temp_dir().join(format!("resume-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cache = Cache::open(&root, Mode::On).unwrap();
        let src = ExtractedRoots(vec![root.join("src")]);
        assert!(cache.ensure(&Jobs(true), &src).is_err());
        let at = cache.identity_dir(&Jobs(true));
        let kept: Vec<_> = std::fs::read_dir(&at).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(".tmp-")).collect();
        assert_eq!(kept.len(), 1, "the failed conversion's folder stays");
        let e = cache.ensure(&Jobs(false), &src).unwrap();
        assert_eq!(e.files.keys().cloned().collect::<Vec<_>>(), vec!["a.bin".to_string(), "b.bin".to_string()]);
        assert!(!e.dir.join(JOURNAL).exists(), "the journal is not published");
        let _ = std::fs::remove_dir_all(&root);
    }

    impl Preparer for Upper {
        fn kind(&self) -> String {
            "test-upper".into()
        }
        fn version(&self) -> u32 {
            self.0
        }
        fn prepare(&self, input: &Inputs, out: &mut Outputs) -> Result<()> {
            let a = input.game("data/a.txt")?;
            let missing = input.game_opt("data/missing.txt")?;
            input.progress(1, 1, "a.txt");
            out.put("sub/a.up", a.to_ascii_uppercase())?;
            out.put("missing", vec![missing.is_some() as u8])
        }
    }
    struct Twice;
    impl Preparer for Twice {
        fn kind(&self) -> String {
            "test-twice".into()
        }
        fn version(&self) -> u32 {
            1
        }
        fn prepare(&self, input: &Inputs, out: &mut Outputs) -> Result<()> {
            let e = input.prepared(&Upper(1))?;
            let b = e.read("sub/a.up")?;
            out.put("aa", [b.clone(), b].concat())
        }
    }

    #[test]
    fn cache_lifecycle() {
        let root = std::env::temp_dir().join(format!("prep-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let game = root.join("game");
        std::fs::create_dir_all(game.join("data")).unwrap();
        std::fs::write(game.join("data/a.txt"), b"abc").unwrap();
        let src = ExtractedRoots(vec![game.clone()]);
        let cache = || Cache::open(&root.join("cache"), Mode::On).unwrap();
        // First start converts, second start (new process = new Cache) does not.
        let e = cache().ensure(&Upper(1), &src).unwrap();
        assert!(e.converted);
        assert_eq!(e.read("sub/a.up").unwrap(), b"ABC");
        let e = cache().ensure(&Upper(1), &src).unwrap();
        assert!(!e.converted);
        // Dependants: converted once, then cached; a changed dependency re-converts them.
        assert!(cache().ensure(&Twice, &src).unwrap().converted);
        assert!(!cache().ensure(&Twice, &src).unwrap().converted);
        // A changed input re-converts (no refusal); so does a newly present file and a version bump.
        std::fs::write(game.join("data/a.txt"), b"xyz").unwrap();
        let c = cache();
        assert!(c.ensure(&Upper(1), &src).unwrap().converted);
        let t = c.ensure(&Twice, &src).unwrap();
        assert!(t.converted);
        assert_eq!(t.read("aa").unwrap(), b"XYZXYZ");
        std::fs::write(game.join("data/missing.txt"), b"1").unwrap();
        let e = cache().ensure(&Upper(1), &src).unwrap();
        assert!(e.converted);
        assert_eq!(e.read("missing").unwrap(), [1]);
        assert!(cache().ensure(&Upper(2), &src).unwrap().converted);
        assert!(!cache().ensure(&Upper(2), &src).unwrap().converted);
        // Verify mode re-converts and compares.
        let v = Cache::open(&root.join("cache"), Mode::Verify).unwrap();
        assert!(!v.ensure(&Upper(2), &src).unwrap().converted);
        // A missing output re-converts; the damaged folder stays (never deleted), the new one is beside it.
        let damaged = cache().ensure(&Upper(2), &src).unwrap().dir;
        std::fs::remove_file(damaged.join("sub/a.up")).unwrap();
        let e = cache().ensure(&Upper(2), &src).unwrap();
        assert!(e.converted && e.dir != damaged && damaged.is_dir(), "{} vs {}", e.dir.display(), damaged.display());
        assert!(!cache().ensure(&Upper(2), &src).unwrap().converted);
        // An output whose size differs from the recorded one (listing check) re-converts too.
        std::fs::write(e.dir.join("sub/a.up"), b"ABCD").unwrap();
        let f = cache().ensure(&Upper(2), &src).unwrap();
        assert!(f.converted && f.dir != e.dir, "{}", f.dir.display());
        assert!(!cache().ensure(&Upper(2), &src).unwrap().converted);
        // Folders: one per identity (test-upper v1, v2, test-twice); no temporary folders left behind.
        let left = names(&root.join("cache"));
        assert_eq!(left.len(), 3, "{left:?}");
        assert!(left.iter().all(|n| n.contains('@')), "{left:?}");
        for id in &left {
            assert!(names(&root.join("cache").join(id)).iter().all(|n| !n.starts_with('.')), "{id}: temporary folder left");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }
    fn fixture(tag: &str) -> (PathBuf, PathBuf, ExtractedRoots) {
        let root = std::env::temp_dir().join(format!("prep-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let game = root.join("game");
        std::fs::create_dir_all(game.join("data")).unwrap();
        std::fs::write(game.join("data/a.txt"), b"abc").unwrap();
        (root.clone(), root.join("cache"), ExtractedRoots(vec![game]))
    }

    #[test]
    fn entry_rename_retries_only_transient_windows_errors() {
        let (root, dest, _) = fixture("rename-errors");
        let error = std::io::Error::from_raw_os_error;
        for code in [5, 32] {
            let mut attempts = 0;
            let mut waits = Vec::new();
            let result = retry_entry_rename(
                &dest,
                || {
                    attempts += 1;
                    Err(error(code))
                },
                |d| waits.push(d.as_millis()),
            );
            assert_eq!(result.unwrap_err().raw_os_error(), Some(code));
            assert_eq!(attempts, 7);
            assert_eq!(waits, [2, 4, 8, 16, 32, 64]);
        }
        for code in [2, 3, 17, 33, 112, 183] {
            let err = retry_entry_rename(&dest, || Err(error(code)), |_| panic!("unexpected wait for {code}")).unwrap_err();
            assert_eq!(err.raw_os_error(), Some(code));
        }
        let denied = std::io::ErrorKind::PermissionDenied;
        let err = retry_entry_rename(&dest, || Err(denied.into()), |_| panic!("no raw Windows error")).unwrap_err();
        assert_eq!(err.kind(), denied);
        let mut errors = [32, 5, 112].into_iter();
        let err = retry_entry_rename(&dest, || Err(error(errors.next().unwrap())), |_| {}).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(112));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn entry_rename_yields_to_a_competing_publisher() {
        let (root, dest, _) = fixture("rename-winner");
        let mut waits = 0;
        let err = retry_entry_rename(
            &dest,
            || Err(std::io::Error::from_raw_os_error(5)),
            |_| {
                waits += 1;
                std::fs::create_dir(&dest).unwrap();
                std::fs::write(dest.join(ENTRY), b"winner").unwrap();
            },
        );
        assert_eq!(err.unwrap_err().raw_os_error(), Some(5));
        assert_eq!(waits, 1);
        assert_eq!(std::fs::read(dest.join(ENTRY)).unwrap(), b"winner");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn entry_rename_publishes_atomically_after_a_nested_handle_closes() {
        use std::os::windows::fs::OpenOptionsExt;
        let (root, dest, _) = fixture("rename-handle");
        let tmp = tmp_dir(&root);
        std::fs::create_dir_all(tmp.join("sub")).unwrap();
        let file = tmp.join("sub/data");
        std::fs::write(&file, b"payload").unwrap();
        std::fs::write(tmp.join(ENTRY), b"complete").unwrap();
        let mut held = Some(std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap());
        retry_entry_rename(
            &dest,
            || std::fs::rename(&tmp, &dest),
            |_| {
                assert!(!dest.try_exists().unwrap());
                assert!(tmp.join(ENTRY).is_file());
                drop(held.take());
            },
        )
        .unwrap();
        assert!(held.is_none(), "a non-sharing child handle must block the first rename");
        assert!(!tmp.try_exists().unwrap());
        assert_eq!(std::fs::read(dest.join("sub/data")).unwrap(), b"payload");
        assert_eq!(std::fs::read(dest.join(ENTRY)).unwrap(), b"complete");
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Two exe generations (converter versions 1 and 2) alternating on one cache: each converts once,
    /// then both stay cached; neither invalidates the other. An older-layout folder is left alone.
    #[test]
    fn generations_coexist() {
        let (root, dir, src) = fixture("gen");
        let old_layout = dir.join("test-upper");
        std::fs::create_dir_all(&old_layout).unwrap();
        std::fs::write(old_layout.join(ENTRY), b"{\"schema\":\"d2rvs-prepared1130/v1\"}").unwrap();
        let open = || Cache::open(&dir, Mode::On).unwrap();
        assert!(open().ensure(&Upper(2), &src).unwrap().converted, "newer exe, first start");
        assert!(open().ensure(&Upper(1), &src).unwrap().converted, "older exe, first start");
        for _ in 0..3 {
            assert!(!open().ensure(&Upper(2), &src).unwrap().converted, "newer exe keeps its entry");
            assert!(!open().ensure(&Upper(1), &src).unwrap().converted, "older exe keeps its entry");
        }
        assert_ne!(open().identity_dir(&Upper(1)), open().identity_dir(&Upper(2)));
        assert_eq!(std::fs::read(old_layout.join(ENTRY)).unwrap(), b"{\"schema\":\"d2rvs-prepared1130/v1\"}", "older layout untouched");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Different game content (a patch, another source) gives a second folder; the first one stays
    /// readable while it is open, and returning to the first content is a cache hit again.
    #[test]
    fn inputs_coexist_and_open_entries_stay() {
        let (root, dir, src) = fixture("inputs");
        let open = || Cache::open(&dir, Mode::On).unwrap();
        let a = open().ensure(&Upper(1), &src).unwrap();
        let held = std::fs::File::open(a.path("sub/a.up")).unwrap();
        let game = src.0[0].clone();
        std::fs::write(game.join("data/a.txt"), b"xyz").unwrap();
        let b = open().ensure(&Upper(1), &src).unwrap();
        assert!(b.converted && b.dir != a.dir);
        assert_eq!(a.read("sub/a.up").unwrap(), b"ABC", "the open entry is never moved or deleted");
        drop(held);
        std::fs::write(game.join("data/a.txt"), b"abc").unwrap();
        let again = open().ensure(&Upper(1), &src).unwrap();
        assert!(!again.converted && again.dir == a.dir, "first content: cache hit on the first folder");
        let _ = std::fs::remove_dir_all(&root);
    }

    struct Slow;
    impl Preparer for Slow {
        fn kind(&self) -> String {
            "test-slow".into()
        }
        fn version(&self) -> u32 {
            1
        }
        fn prepare(&self, input: &Inputs, out: &mut Outputs) -> Result<()> {
            let a = input.game("data/a.txt")?;
            std::thread::sleep(std::time::Duration::from_millis(150));
            out.put("big/a", a.repeat(4096))
        }
    }

    /// Several processes (one Cache each) converting the same entry at once: all succeed, one folder
    /// is published, every caller reads the same bytes, no temporary folder is left.
    #[test]
    fn concurrent_first_starts() {
        let (root, dir, src) = fixture("race");
        let src = std::sync::Arc::new(src);
        let joins: Vec<_> = (0..6)
            .map(|_| {
                let (dir, src) = (dir.clone(), src.clone());
                std::thread::spawn(move || {
                    let e = Cache::open(&dir, Mode::On).unwrap().ensure(&Slow, src.as_ref()).unwrap();
                    (e.dir.clone(), e.read("big/a").unwrap())
                })
            })
            .collect();
        let got: Vec<_> = joins.into_iter().map(|j| j.join().unwrap()).collect();
        assert!(got.iter().all(|g| g == &got[0]), "same folder and bytes for every caller");
        let id = Cache::open(&dir, Mode::On).unwrap().identity_dir(&Slow);
        assert_eq!(names(&id).len(), 1, "{:?}", names(&id));
        let _ = std::fs::remove_dir_all(&root);
    }

    struct NeedsMissing;
    impl Preparer for NeedsMissing {
        fn kind(&self) -> String {
            "test-needs-missing".into()
        }
        fn version(&self) -> u32 {
            1
        }
        fn label(&self) -> String {
            "missing-file test".into()
        }
        fn prepare(&self, input: &Inputs, _out: &mut Outputs) -> Result<()> {
            input.game("data/hd/env/texture/terrain/path/000_PATH.texture").map(|_| ())
        }
    }

    /// A failed preparation names the entry, the reason (with the file), the source and the entry
    /// folder; `ensure_each` continues and returns the entries that succeeded.
    #[test]
    fn failure_is_named_and_others_continue() {
        let (root, dir, src) = fixture("fail");
        let c = Cache::open(&dir, Mode::On).unwrap();
        let (ok, failed) = c.ensure_each(&[&NeedsMissing, &Upper(1)], &src);
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].kind, "test-upper");
        assert_eq!(failed.len(), 1);
        let m = &failed[0].0;
        for part in ["missing-file test (test-needs-missing) FAILED", "000_PATH.texture: not in the game", "source extracted roots", "entry folder", "test-needs-missing@"] {
            assert!(m.contains(part), "{part:?} missing in {m}");
        }
        assert!(names(&dir).iter().all(|n| !n.starts_with("test-needs-missing@") || names(&dir.join(n)).is_empty()), "nothing published for the failure");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A source with content keys (keys set by the test) that counts its whole-file reads.
    struct Keyed {
        files: ExtractedRoots,
        keys: Mutex<BTreeMap<String, String>>,
        reads: std::sync::atomic::AtomicUsize,
    }
    impl Keyed {
        fn reads(&self) -> usize {
            self.reads.swap(0, std::sync::atomic::Ordering::Relaxed)
        }
        fn key(&self, rel: &str, k: &str) {
            self.keys.lock().unwrap().insert(rel.into(), k.into());
        }
    }
    impl GameSource for Keyed {
        fn read(&self, rel: &str) -> Result<Option<Arc<[u8]>>> {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.files.read(rel)
        }
        fn label(&self) -> String {
            "keyed test source".into()
        }
        fn content_key(&self, rel: &str) -> Option<Option<String>> {
            Some(self.keys.lock().unwrap().get(rel).cloned())
        }
    }

    /// The start check confirms unchanged inputs by content key without reading them; a changed key
    /// re-converts; a folder without recorded keys (older executable) is read and hashed once, then
    /// gets its keys; `Mode::Full` ignores the keys; a key change with identical bytes stays cached.
    #[test]
    fn content_keys_skip_reads_ckey() {
        let (root, dir, files) = fixture("ckey");
        let game = root.join("game");
        let src = Keyed { files, keys: Default::default(), reads: Default::default() };
        src.key("data/a.txt", "k1");
        let c = || Cache::open(&dir, Mode::On).unwrap();
        let e = c().ensure(&Upper(1), &src).unwrap();
        assert!(e.converted);
        assert!(e.dir.join(KEYS).is_file(), "keys recorded at publish");
        assert_eq!(read_keys(&e.dir).get("game:data/missing.txt"), Some(&None), "absent input recorded as absent");
        src.reads();
        // Second start: no read at all.
        assert!(!c().ensure(&Upper(1), &src).unwrap().converted);
        assert_eq!(src.reads(), 0, "unchanged inputs confirmed by key");
        // Same key, other bytes: the key is trusted (GameFiles serves the bytes by that key) ...
        std::fs::write(game.join("data/a.txt"), b"xyz").unwrap();
        assert!(!c().ensure(&Upper(1), &src).unwrap().converted);
        // ... and the forced full check finds the change.
        assert!(Cache::open(&dir, Mode::Full).unwrap().ensure(&Upper(1), &src).unwrap().converted);
        // A changed key with identical bytes: hashed once, cached, the new key recorded.
        src.key("data/a.txt", "k2");
        src.reads();
        let e = c().ensure(&Upper(1), &src).unwrap();
        assert!(!e.converted && src.reads() > 0);
        assert!(!c().ensure(&Upper(1), &src).unwrap().converted);
        assert_eq!(src.reads(), 0, "new key recorded after the full check");
        // A changed key with changed bytes re-converts.
        std::fs::write(game.join("data/a.txt"), b"def").unwrap();
        src.key("data/a.txt", "k3");
        let e = c().ensure(&Upper(1), &src).unwrap();
        assert!(e.converted);
        assert_eq!(e.read("sub/a.up").unwrap(), b"DEF");
        // A newly present file (absent key -> a key) re-converts.
        std::fs::write(game.join("data/missing.txt"), b"1").unwrap();
        src.key("data/missing.txt", "m1");
        let e = c().ensure(&Upper(1), &src).unwrap();
        assert!(e.converted && e.read("missing").unwrap() == [1]);
        // Older folder without recorded keys: read and hashed once, then keys recorded.
        std::fs::remove_file(e.dir.join(KEYS)).unwrap();
        src.reads();
        assert!(!c().ensure(&Upper(1), &src).unwrap().converted);
        assert!(src.reads() > 0 && e.dir.join(KEYS).is_file());
        assert!(!c().ensure(&Upper(1), &src).unwrap().converted);
        assert_eq!(src.reads(), 0);
        assert!(names(&e.dir).iter().all(|n| !n.starts_with('.')), "no temporary key file left");
        // A source without keys (extracted roots) still reads and hashes.
        let plain = ExtractedRoots(vec![game]);
        assert!(!c().ensure(&Upper(1), &plain).unwrap().converted);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Streamed outputs (written at once, not kept) and kept outputs give one entry with
    /// every output listed by size and sha256; a failing conversion leaves no temporary folder.
    struct Streams(bool);
    /// Whether the last `Streams` conversion still held its streamed output in memory.
    static STREAM_KEPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    impl Preparer for Streams {
        fn kind(&self) -> String {
            "test-streams".into()
        }
        fn version(&self) -> u32 {
            1
        }
        fn params(&self) -> Vec<u8> {
            vec![self.0 as u8]
        }
        fn prepare(&self, input: &Inputs, out: &mut Outputs) -> Result<()> {
            let a = input.game("data/a.txt")?;
            out.put_streamed("big/s1", a.repeat(1000))?;
            STREAM_KEPT.store(out.get("big/s1").is_some(), std::sync::atomic::Ordering::SeqCst);
            assert!(out.put("big/s1", vec![1]).is_err() && out.put_streamed("big/s1", vec![1]).is_err(), "twice");
            out.put("kept", a.to_vec())?;
            out.put_streamed("big/sub/s2", vec![7; 10])?;
            if self.0 {
                return Err(Error("failed after streaming".into()));
            }
            Ok(())
        }
    }
    #[test]
    fn streamed_outputs_are_published_and_failures_leave_nothing() {
        let (root, dir, src) = fixture("stream");
        let open = || Cache::open(&dir, Mode::On).unwrap();
        let e = open().ensure(&Streams(false), &src).unwrap();
        assert!(e.converted);
        assert!(!STREAM_KEPT.load(std::sync::atomic::Ordering::SeqCst), "a streamed output is not kept");
        assert_eq!(e.read("big/s1").unwrap(), b"abc".repeat(1000));
        assert_eq!(e.read("big/sub/s2").unwrap(), vec![7; 10]);
        assert_eq!(e.read("kept").unwrap(), b"abc");
        assert_eq!(e.files["big/s1"], (3000, sha256_hex(&b"abc".repeat(1000))));
        assert_eq!(e.files.len(), 3);
        assert!(!open().ensure(&Streams(false), &src).unwrap().converted, "a complete entry is a cache hit");
        // Verify mode (valid entry): the conversion keeps everything in memory and compares equal.
        assert!(!Cache::open(&dir, Mode::Verify).unwrap().ensure(&Streams(false), &src).unwrap().converted);
        assert!(STREAM_KEPT.load(std::sync::atomic::Ordering::SeqCst), "verify mode keeps it for the compare");
        assert!(open().ensure(&Streams(true), &src).is_err());
        for id in names(&dir) {
            assert!(names(&dir.join(&id)).iter().all(|n| !n.starts_with('.')), "{id}: temporary folder left");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// link: a version bump links the streamed outputs whose bytes did not change to the earlier
    /// entry's files and writes the others; the entry equals a fresh conversion in an empty cache, stays
    /// a cache hit, and survives the removal of the earlier entry. Under `Mode::Full` a donor whose bytes
    /// no longer match its record is not linked.
    struct Linked(u32, u8);
    static LINKED: Mutex<[(usize, u64); 2]> = Mutex::new([(0, 0); 2]);
    impl Preparer for Linked {
        fn kind(&self) -> String {
            "test-linked".into()
        }
        fn version(&self) -> u32 {
            self.0
        }
        fn prepare(&self, input: &Inputs, out: &mut Outputs) -> Result<()> {
            let a = input.game("data/a.txt")?;
            out.put_streamed("bundles/same.pack", a.repeat(1000))?;
            out.put_streamed("bundles/changed.pack", vec![self.1; 2000])?;
            out.put("report.json", vec![self.1])?;
            *LINKED.lock().unwrap() = out.linked;
            Ok(())
        }
    }
    #[test]
    fn unchanged_streamed_outputs_are_linked() {
        let (root, dir, src) = fixture("link");
        let open = |m| Cache::open(&dir, m).unwrap();
        let old = open(Mode::On).ensure(&Linked(1, 1), &src).unwrap();
        assert_eq!(*LINKED.lock().unwrap(), [(0, 0), (2, 5000)], "first start: everything written");
        let new = open(Mode::On).ensure(&Linked(2, 2), &src).unwrap();
        assert!(new.converted && new.dir != old.dir);
        assert_eq!(*LINKED.lock().unwrap(), [(1, 3000), (1, 2000)], "the unchanged output linked, the changed one written");
        // Same entry as a conversion into an empty cache.
        let fresh_dir = root.join("fresh");
        let fresh = Cache::open(&fresh_dir, Mode::On).unwrap().ensure(&Linked(2, 2), &src).unwrap();
        assert_eq!(new.files, fresh.files);
        for n in new.files.keys() {
            assert_eq!(new.read(n).unwrap(), fresh.read(n).unwrap(), "{n}");
        }
        // The listing check of the next start accepts the linked file (sizes from the folder listing).
        let again = open(Mode::On).ensure(&Linked(2, 2), &src).unwrap();
        assert!(!again.converted && again.dir == new.dir);
        // The earlier entry removed: the linked file stays in the new one.
        std::fs::remove_dir_all(&old.dir).unwrap();
        assert_eq!(new.read("bundles/same.pack").unwrap(), b"abc".repeat(1000));
        assert!(!open(Mode::On).ensure(&Linked(2, 2), &src).unwrap().converted);
        // Mode::Full: a donor changed behind its record is written, not linked.
        std::fs::remove_file(new.dir.join("bundles/same.pack")).unwrap();
        std::fs::write(new.dir.join("bundles/same.pack"), b"xyz".repeat(1000)).unwrap();
        let full = open(Mode::Full).ensure(&Linked(3, 2), &src).unwrap();
        assert_eq!(*LINKED.lock().unwrap(), [(1, 2000), (1, 3000)], "only the intact donor linked");
        assert_eq!(full.read("bundles/same.pack").unwrap(), b"abc".repeat(1000));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A job scope collects the reads of its thread (memo notes too) and restores the outer scope;
    /// a watched read outside any scope is reported; an earlier entry's file is published as a link, and a
    /// donor of another size or (full check) other bytes is refused.
    struct Jobs;
    static JOBS: Mutex<Option<(JobReads, JobReads, Option<String>, Option<(u64, String)>, [bool; 3])>> = Mutex::new(None);
    impl Preparer for Jobs {
        fn kind(&self) -> String {
            "test-jobs".into()
        }
        fn version(&self) -> u32 {
            1
        }
        fn prepare(&self, input: &Inputs, out: &mut Outputs) -> Result<()> {
            input.game("data/a.txt")?; // before the jobs: no scope, not watched
            input.watch_jobs(true);
            let outer = JobScope::open();
            let inner = JobScope::open();
            input.game_opt("data/missing.txt")?;
            input.note_job("texture:data/t.texture");
            let inner = inner.finish();
            input.note_read(&game_key("Data\\A.txt"));
            let outer = outer.finish();
            assert!(input.unscoped().is_none(), "every watched read was scoped");
            std::thread::scope(|s| {
                s.spawn(|| input.note_read("game:data/a.txt"));
            });
            let unscoped = input.unscoped();
            input.watch_jobs(false);
            let a = input.recorded("game:data/a.txt");
            let donor = input.published("test-linked", "bundles/same.pack");
            let mut linked = [false; 3];
            if let Some((dir, files)) = donor.first() {
                let (size, sha) = files["bundles/same.pack"].clone();
                let src = dir.join("bundles/same.pack");
                linked[0] = out.link_published("bundles/same.pack", &src, size, &sha, input.full_check())?;
                linked[1] = out.link_published("bundles/size.pack", &src, size + 1, &sha, false)?;
                linked[2] = out.link_published("bundles/bytes.pack", &src, size, &"0".repeat(64), true)?;
                assert_eq!(out.streamed("bundles/same.pack"), Some((size, sha)));
            }
            out.put("done", vec![1])?;
            *JOBS.lock().unwrap() = Some((inner, outer, unscoped, a, linked));
            Ok(())
        }
    }
    struct Donor;
    impl Preparer for Donor {
        fn kind(&self) -> String {
            "test-linked".into()
        }
        fn version(&self) -> u32 {
            1
        }
        fn prepare(&self, input: &Inputs, out: &mut Outputs) -> Result<()> {
            out.put_streamed("bundles/same.pack", input.game("data/a.txt")?.repeat(100))
        }
    }
    #[test]
    fn job_scopes_record_reads_and_link_published_files() {
        let (root, dir, src) = fixture("jobs");
        let donor = Cache::open(&dir, Mode::On).unwrap().ensure(&Donor, &src).unwrap();
        let e = Cache::open(&dir, Mode::On).unwrap().ensure(&Jobs, &src).unwrap();
        let (inner, outer, unscoped, a, linked) = JOBS.lock().unwrap().take().unwrap();
        assert_eq!(inner.reads.iter().cloned().collect::<Vec<_>>(), ["game:data/missing.txt"]);
        assert_eq!(inner.notes.iter().cloned().collect::<Vec<_>>(), ["texture:data/t.texture"]);
        assert_eq!(outer.reads.iter().cloned().collect::<Vec<_>>(), ["game:data/a.txt"], "the outer scope is restored after the inner one");
        assert!(outer.notes.is_empty());
        assert_eq!(unscoped.as_deref(), Some("game:data/a.txt"), "a watched note on a thread without a scope");
        assert_eq!(a, Some((3, sha256_hex(b"abc"))));
        assert_eq!(linked, [true, false, false]);
        assert_eq!(e.read("bundles/same.pack").unwrap(), donor.read("bundles/same.pack").unwrap());
        assert_eq!(e.files["bundles/same.pack"], donor.files["bundles/same.pack"]);
        assert!(!e.files.contains_key("bundles/size.pack") && !e.files.contains_key("bundles/bytes.pack"));
        assert!(!Cache::open(&dir, Mode::On).unwrap().ensure(&Jobs, &src).unwrap().converted, "the linked entry is a cache hit");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// castbg: `cached` reports a usable entry without converting, and nothing otherwise.
    #[test]
    fn cached_never_converts() {
        let (root, dir, src) = fixture("cached");
        let open = || Cache::open(&dir, Mode::On).unwrap();
        assert!(open().cached(&Upper(1), &src).unwrap().is_none(), "first start: nothing cached");
        assert!(!dir.exists() || names(&dir).iter().all(|id| names(&dir.join(id)).is_empty()), "nothing converted");
        assert!(open().ensure(&Upper(1), &src).unwrap().converted);
        let c = open();
        let e = c.cached(&Upper(1), &src).unwrap().expect("cached after the conversion");
        assert!(!e.converted && !e.files.is_empty());
        assert!(!c.ensure(&Upper(1), &src).unwrap().converted, "counts as ensured");
        assert!(Cache::open(&dir, Mode::Verify).unwrap().cached(&Upper(1), &src).unwrap().is_none(), "verify mode converts");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// start: unfinished conversions (temporary folders) are removed when old enough; the
    /// current writer's folder, published entries and young folders stay.
    #[test]
    fn stale_temporary_folders_are_removed() {
        let root = std::env::temp_dir().join(format!("prepared-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in [".tmp-1-0", ".tmp-2-5", "0123456789abcdef"] {
            std::fs::create_dir_all(root.join(d).join("sub")).unwrap();
            std::fs::write(root.join(d).join("sub").join("f"), b"x").unwrap();
        }
        let mine = root.join(".tmp-2-5");
        assert_eq!(remove_stale_tmp(&root, &mine, std::time::Duration::from_secs(3600)), 0, "young folders stay");
        assert!(mine.exists());
        assert_eq!(remove_stale_tmp(&root, &mine, std::time::Duration::ZERO), 1);
        assert!(!root.join(".tmp-1-0").exists());
        assert!(mine.exists() && root.join("0123456789abcdef").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `confirm_game` confirms unchanged inputs by content key without reading,
    /// falls back to reading when the key changes or in `Mode::Full`, and lets a second identity
    /// link outputs from the first.
    #[test]
    fn published_donor_and_confirm_game() {
        struct ReusePrep(&'static str);
        impl Preparer for ReusePrep {
            fn kind(&self) -> String { "test-reuse".into() }
            fn version(&self) -> u32 { 1 }
            fn params(&self) -> Vec<u8> { self.0.as_bytes().to_vec() }
            fn prepare(&self, input: &Inputs, out: &mut Outputs) -> Result<()> {
                let donors = input.published_with_meta("test-reuse", Some("bundles/a.pack"), 4);
                let mut linked = false;
                for d in &donors {
                    if let (Some((sz, sha)), Some((isz, isha))) = (d.outputs.get("bundles/a.pack"), d.inputs.get("game:data/a.txt")) {
                        if input.confirm_game("game:data/a.txt", (*isz, isha), &d.keys)? {
                            linked = out.link_published("bundles/a.pack", &d.dir.join("bundles/a.pack"), *sz, sha, input.full_check())?;
                            if linked { break; }
                        }
                    }
                }
                if !linked {
                    out.put_streamed("bundles/a.pack", input.game("data/a.txt")?.repeat(16))?;
                }
                out.put("tag.txt", self.0.as_bytes().to_vec())
            }
        }
        let (root, dir, files) = fixture("reuse");
        let src = Keyed { files, keys: Default::default(), reads: Default::default() };
        src.key("data/a.txt", "k1");
        let e1 = Cache::open(&dir, Mode::On).unwrap().ensure(&ReusePrep("v1"), &src).unwrap();
        assert!(e1.converted);
        assert_eq!(src.reads.load(std::sync::atomic::Ordering::SeqCst), 1);
        // Second identity reuses bundles/a.pack via content key with 0 additional file reads.
        let e2 = Cache::open(&dir, Mode::On).unwrap().ensure(&ReusePrep("v2"), &src).unwrap();
        assert!(e2.converted);
        assert_eq!(src.reads.load(std::sync::atomic::Ordering::SeqCst), 1, "content-key match avoids reading game file");
        assert_eq!(e2.files["bundles/a.pack"], e1.files["bundles/a.pack"]);
        // Key change + changed bytes forces a read and repacks.
        src.key("data/a.txt", "k2");
        std::fs::write(root.join("game/data/a.txt"), b"xyz").unwrap();
        let e3 = Cache::open(&dir, Mode::On).unwrap().ensure(&ReusePrep("v3"), &src).unwrap();
        assert_eq!(src.reads.load(std::sync::atomic::Ordering::SeqCst), 3, "miss checks + repacks new bytes");
        assert_eq!(e3.read("bundles/a.pack").unwrap(), b"xyz".repeat(16));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bundle_prepared_roundtrip_and_zero_loose_files() {
        crate::prepared_bundle::set_thread_override_for_test(Some(true));
        struct Guard;
        impl Drop for Guard {
            fn drop(&mut self) {
                crate::prepared_bundle::set_thread_override_for_test(None);
            }
        }
        let _g = Guard;

        let (root, dir, files) = fixture("bundle1204");
        let src = Keyed { files, keys: Default::default(), reads: Default::default() };
        src.key("data/a.txt", "k1");

        let e1 = Cache::open(&dir, Mode::On).unwrap().ensure(&Upper(1), &src).unwrap();
        assert!(e1.converted);
        assert_eq!(e1.read_to_string("sub/a.up").unwrap(), "ABC");
        assert_eq!(src.reads.load(std::sync::atomic::Ordering::SeqCst), 2);

        // Zero loose entry directories under `dir`: only `entries1204.bin` + `entries1204.idx`.
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, vec![crate::prepared_bundle::BIN_FILE.to_string(), crate::prepared_bundle::IDX_FILE.to_string()]);

        // Second Cache open hits the bundle with 0 game reads (content-key hit) and serves exact bytes.
        let e2 = Cache::open(&dir, Mode::On).unwrap().ensure(&Upper(1), &src).unwrap();
        assert!(!e2.converted);
        assert_eq!(e2.read_to_string("sub/a.up").unwrap(), "ABC");
        assert_eq!(src.reads.load(std::sync::atomic::Ordering::SeqCst), 2);

        // Input change invalidates and writes updated bundled entry cleanly.
        src.key("data/a.txt", "k2");
        std::fs::write(root.join("game/data/a.txt"), b"hello").unwrap();
        let e3 = Cache::open(&dir, Mode::On).unwrap().ensure(&Upper(1), &src).unwrap();
        assert!(e3.converted);
        assert_eq!(e3.read_to_string("sub/a.up").unwrap(), "HELLO");

        let _ = std::fs::remove_dir_all(&root);
    }

    fn entry_value(dir: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(dir.join(ENTRY)).unwrap()).unwrap()
    }
    fn recorded_input(v: &Value, key: &str) -> String {
        let rows = v["inputs"].as_array().unwrap();
        rows.iter().find(|i| i[0].as_str() == Some(key)).unwrap_or_else(|| panic!("{key} not recorded: {v}"))[2].as_str().unwrap().to_owned()
    }

    /// loadhash: a published entry records its own output digest (the value dependants record, unchanged);
    /// the dependency check compares that string, an entry without it (older executable) is hashed as before and
    /// stays valid, and a folder's digest is taken once per process.
    #[test]
    fn dependency_digest_is_recorded_and_old_entries_stay_valid() {
        let (root, dir, src) = fixture("digest");
        let open = || Cache::open(&dir, Mode::On).unwrap();
        let up = open().ensure(&Upper(1), &src).unwrap();
        let tw = open().ensure(&Twice, &src).unwrap();
        assert!(up.converted && tw.converted);
        let uv = entry_value(&up.dir);
        assert_eq!(uv[OUTPUTS_DIGEST].as_str(), Some(up.digest().as_str()), "recorded digest = Entry::digest");
        assert_eq!(value_digest(&uv), up.digest());
        let recorded = recorded_input(&entry_value(&tw.dir), "prep:test-upper");
        assert_eq!(recorded, up.digest(), "the dependant records the same value as before loadhash");
        assert!(open().dependency_on_disk("test-upper", &recorded));
        assert!(!open().ensure(&Twice, &src).unwrap().converted, "dependant cached");

        // An entry of an older executable (no `outputs_digest`): hashed from its listing, same value, still cached.
        let mut old = uv.clone();
        old.as_object_mut().unwrap().remove(OUTPUTS_DIGEST);
        assert_eq!(value_digest(&old), up.digest());
        std::fs::write(up.dir.join(ENTRY), serde_json::to_vec_pretty(&old).unwrap()).unwrap();
        assert!(open().dependency_on_disk("test-upper", &recorded));
        let c = open();
        assert!(!c.ensure(&Twice, &src).unwrap().converted, "old dependency entry stays valid");
        assert!(!c.ensure(&Upper(1), &src).unwrap().converted, "old entry stays valid");

        // The recorded string decides (no listing hash when it is present).
        let mut other = uv.clone();
        other[OUTPUTS_DIGEST] = Value::from("0".repeat(64));
        std::fs::write(up.dir.join(ENTRY), serde_json::to_vec_pretty(&other).unwrap()).unwrap();
        let c = open();
        assert!(!c.dependency_on_disk("test-upper", &recorded));
        assert!(c.dependency_on_disk("test-upper", &"0".repeat(64)));
        // Once per process: the same Cache keeps the folder's digest after the file changes again.
        std::fs::write(up.dir.join(ENTRY), serde_json::to_vec_pretty(&uv).unwrap()).unwrap();
        assert!(c.dependency_on_disk("test-upper", &"0".repeat(64)));
        assert!(open().dependency_on_disk("test-upper", &recorded), "a new process reads the file again");

        // A loaded entry seeds the digest from its file; an entry ensured in this process is hashed once.
        let c = open();
        let e = c.ensure(&Upper(1), &src).unwrap();
        assert_eq!(c.entry_digest(&e), up.digest());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// loadhash: bundled entries record `outputs_digest` too; a dependant stays cached across starts.
    #[test]
    fn bundled_dependency_digest() {
        crate::prepared_bundle::set_thread_override_for_test(Some(true));
        struct Guard;
        impl Drop for Guard {
            fn drop(&mut self) {
                crate::prepared_bundle::set_thread_override_for_test(None);
            }
        }
        let _g = Guard;
        let (root, dir, src) = fixture("bundle-digest");
        let up = Cache::open(&dir, Mode::On).unwrap().ensure(&Upper(1), &src).unwrap();
        let tw = Cache::open(&dir, Mode::On).unwrap().ensure(&Twice, &src).unwrap();
        assert!(up.converted && tw.converted);
        let c = Cache::open(&dir, Mode::On).unwrap();
        assert!(c.dependency_on_disk("test-upper", &up.digest()));
        assert!(!c.dependency_on_disk("test-upper", &"0".repeat(64)));
        assert!(!c.ensure(&Twice, &src).unwrap().converted, "bundled dependant cached");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A source that is live (overlays can change under it) and has no content keys.
    struct LiveRoots(ExtractedRoots);
    impl GameSource for LiveRoots {
        fn read(&self, rel: &str) -> Result<Option<Arc<[u8]>>> {
            self.0.read(rel)
        }
        fn label(&self) -> String {
            "live roots".into()
        }
        fn is_live(&self) -> bool {
            true
        }
    }

    fn live_dependency_chain_follows_edited_inputs(tag: &str, bundled: bool) {
        crate::prepared_bundle::set_thread_override_for_test(Some(bundled));
        struct Guard;
        impl Drop for Guard {
            fn drop(&mut self) {
                crate::prepared_bundle::set_thread_override_for_test(None);
            }
        }
        let _g = Guard;
        let (root, dir, base) = fixture(tag);
        let input = root.join("game/data/a.txt");
        let src = LiveRoots(base);
        let open = || Cache::open(&dir, Mode::On).unwrap();
        let same = open();
        assert!(same.ensure(&Twice, &src).unwrap().converted);
        assert!(!open().ensure(&Twice, &src).unwrap().converted, "unchanged inputs stay cached");
        assert!(!same.ensure(&Twice, &src).unwrap().converted);

        std::fs::write(&input, b"def").unwrap();
        let rebuilt = same.ensure(&Twice, &src).unwrap();
        assert!(rebuilt.converted, "a dependant of an ensured dependency follows the edited input");
        assert_eq!(rebuilt.read("aa").unwrap(), b"DEFDEF");

        std::fs::write(&input, b"xyz").unwrap();
        let rebuilt = open().ensure(&Twice, &src).unwrap();
        assert!(rebuilt.converted, "a new process ensuring the dependant first follows the edited input");
        assert_eq!(rebuilt.read("aa").unwrap(), b"XYZXYZ");
        assert!(!open().ensure(&Twice, &src).unwrap().converted);

        std::fs::write(&input, b"abc").unwrap();
        assert_eq!(open().ensure(&Twice, &src).unwrap().read("aa").unwrap(), b"ABCABC", "an older entry of the restored input is usable again");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn live_disk_dependency_chain_follows_edited_inputs() {
        live_dependency_chain_follows_edited_inputs("live-chain-disk", false);
    }

    #[test]
    fn live_bundled_dependency_chain_follows_edited_inputs() {
        live_dependency_chain_follows_edited_inputs("live-chain-bundle", true);
    }

    struct TrackedStats {
        active: std::sync::atomic::AtomicUsize,
        max_active: std::sync::atomic::AtomicUsize,
        calls: std::sync::atomic::AtomicUsize,
        events: Mutex<Vec<String>>,
    }
    impl TrackedStats {
        fn new() -> Self {
            Self {
                active: std::sync::atomic::AtomicUsize::new(0),
                max_active: std::sync::atomic::AtomicUsize::new(0),
                calls: std::sync::atomic::AtomicUsize::new(0),
                events: Mutex::new(Vec::new()),
            }
        }
        fn enter(&self, kind: &str) {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let now = self.active.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            let mut prev = self.max_active.load(std::sync::atomic::Ordering::SeqCst);
            while now > prev {
                match self.max_active.compare_exchange(
                    prev,
                    now,
                    std::sync::atomic::Ordering::SeqCst,
                    std::sync::atomic::Ordering::SeqCst,
                ) {
                    Ok(_) => break,
                    Err(p) => prev = p,
                }
            }
            self.events.lock().unwrap().push(format!("start:{kind}:{now}"));
        }
        fn leave(&self, kind: &str) {
            let left = self.active.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) - 1;
            self.events.lock().unwrap().push(format!("end:{kind}:{left}"));
        }
        fn max_active(&self) -> usize {
            self.max_active.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn calls(&self) -> usize {
            self.calls.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    struct TrackedPreparer {
        kind: &'static str,
        stats: Arc<TrackedStats>,
        barrier: Option<Arc<std::sync::Barrier>>,
        barrier_slots: Option<(Arc<std::sync::atomic::AtomicUsize>, usize)>,
        fail_msg: Option<&'static str>,
        wait_flag: Option<Arc<(Mutex<bool>, std::sync::Condvar)>>,
        signal_flag: Option<Arc<(Mutex<bool>, std::sync::Condvar)>>,
        emit_progress: bool,
    }
    impl TrackedPreparer {
        fn new(kind: &'static str, stats: Arc<TrackedStats>) -> Self {
            Self {
                kind,
                stats,
                barrier: None,
                barrier_slots: None,
                fail_msg: None,
                wait_flag: None,
                signal_flag: None,
                emit_progress: false,
            }
        }
    }
    impl Preparer for TrackedPreparer {
        fn kind(&self) -> String {
            self.kind.into()
        }
        fn version(&self) -> u32 {
            1
        }
        fn prepare(&self, input: &Inputs, out: &mut Outputs) -> Result<()> {
            self.stats.enter(self.kind);
            struct Leave<'a>(&'a TrackedStats, &'static str);
            impl Drop for Leave<'_> {
                fn drop(&mut self) {
                    self.0.leave(self.1);
                }
            }
            let _leave = Leave(&self.stats, self.kind);
            if self.emit_progress {
                input.progress(0, 1, self.kind);
            }
            let a = input.game("data/a.txt")?;
            if let Some(b) = &self.barrier {
                let should_wait = match &self.barrier_slots {
                    Some((entered, limit)) => entered.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < *limit,
                    None => true,
                };
                if should_wait {
                    b.wait();
                }
            }
            if let Some(flag) = &self.wait_flag {
                let (lock, cv) = &**flag;
                let guard = lock.lock().unwrap();
                let _ = cv.wait_timeout_while(guard, std::time::Duration::from_secs(2), |done| !*done);
            }
            if let Some(flag) = &self.signal_flag {
                let (lock, cv) = &**flag;
                *lock.lock().unwrap() = true;
                cv.notify_all();
            }
            if let Some(msg) = self.fail_msg {
                return Err(Error(msg.into()));
            }
            out.put("out.txt", format!("{}:{}", self.kind, String::from_utf8_lossy(&a)).into_bytes())?;
            if self.emit_progress {
                input.progress(1, 1, "done");
            }
            Ok(())
        }
    }

    #[test]
    fn overlap_host_list_overlaps_shader_conversions_and_keeps_warm_hits_serial() {
        let (root, dir, src) = fixture("overlap-host");
        let stats = Arc::new(TrackedStats::new());
        let barrier = Arc::new(std::sync::Barrier::new(3));
        let bank = TrackedPreparer::new("bank-base", stats.clone());
        let mut grass = TrackedPreparer::new("grass-wgsl", stats.clone());
        grass.barrier = Some(barrier.clone());
        let resolve = TrackedPreparer::new("resolve-wgsl", stats.clone());
        let mut standard = TrackedPreparer::new("standard-spirv", stats.clone());
        standard.barrier = Some(barrier.clone());
        let mut terrain = TrackedPreparer::new("prep-lift-terrain-cs", stats.clone());
        terrain.barrier = Some(barrier);
        let list: [&dyn Preparer; 5] = [&bank, &grass, &resolve, &standard, &terrain];
        let expected_kinds = ["bank-base", "grass-wgsl", "resolve-wgsl", "standard-spirv", "prep-lift-terrain-cs"];

        let cache = Cache::open(&dir, Mode::On).unwrap();
        let (ok, failed) = cache.ensure_each_with(&list, &src, 3, usize::MAX);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(ok.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), expected_kinds);
        assert!(ok.iter().all(|e| e.converted));
        for e in &ok {
            assert_eq!(e.read_to_string("out.txt").unwrap(), format!("{}:abc", e.kind));
        }
        assert_eq!(stats.max_active(), 3, "the three shader conversions must overlap concurrently");
        {
            let events = stats.events.lock().unwrap();
            assert_eq!(events.len(), 10);
            assert_eq!(events[0], "start:bank-base:1");
            assert_eq!(events[1], "end:bank-base:0");
            assert_eq!(events[8], "start:resolve-wgsl:1");
            assert_eq!(events[9], "end:resolve-wgsl:0");
        }

        // Warm hit on the same Cache: zero conversions, exact order.
        let (warm_same, failed) = cache.ensure_each(&list, &src);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(warm_same.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), expected_kinds);
        assert!(warm_same.iter().all(|e| !e.converted));
        assert_eq!(stats.calls(), 5);

        // Warm hit on a fresh Cache: zero conversions, exact order.
        let fresh = Cache::open(&dir, Mode::On).unwrap();
        let (warm_disk, failed) = fresh.ensure_each(&list, &src);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(warm_disk.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), expected_kinds);
        assert!(warm_disk.iter().all(|e| !e.converted));
        assert_eq!(stats.calls(), 5);

        // Verify mode still overlaps cleanly and compares identical bytes.
        let verify = Cache::open(&dir, Mode::Verify).unwrap();
        let (verified, failed) = verify.ensure_each_with(&list, &src, 3, usize::MAX);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(verified.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), expected_kinds);
        assert!(verified.iter().all(|e| !e.converted));
        assert_eq!(stats.calls(), 10);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn overlap_preserves_deterministic_result_and_error_order() {
        let (root, dir, src) = fixture("overlap-order");
        let stats = Arc::new(TrackedStats::new());
        let terrain_done = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let bank = TrackedPreparer::new("bank-base", stats.clone());
        let mut grass = TrackedPreparer::new("grass-wgsl", stats.clone());
        grass.wait_flag = Some(terrain_done.clone());
        grass.fail_msg = Some("grass failed second");
        let resolve = TrackedPreparer::new("resolve-wgsl", stats.clone());
        let standard = TrackedPreparer::new("standard-spirv", stats.clone());
        let mut terrain = TrackedPreparer::new("prep-lift-terrain-cs", stats.clone());
        terrain.signal_flag = Some(terrain_done);
        terrain.fail_msg = Some("terrain failed first");
        let list: [&dyn Preparer; 5] = [&bank, &grass, &resolve, &standard, &terrain];

        let cache = Cache::open(&dir, Mode::On).unwrap();
        let (ok, failed) = cache.ensure_each_with(&list, &src, 3, usize::MAX);
        assert_eq!(
            ok.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(),
            vec!["bank-base", "resolve-wgsl", "standard-spirv"]
        );
        assert_eq!(failed.len(), 2);
        assert!(
            failed[0].0.contains("(grass-wgsl) FAILED") && failed[0].0.contains("grass failed second"),
            "unexpected first error: {}",
            failed[0].0
        );
        assert!(
            failed[1].0.contains("(prep-lift-terrain-cs) FAILED") && failed[1].0.contains("terrain failed first"),
            "unexpected second error: {}",
            failed[1].0
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn overlap_preserves_serial_for_other_kinds_duplicates_dependencies_and_progress_sink() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            plan_overlap(&s(&["bank-base", "grass-wgsl", "resolve-wgsl", "standard-spirv", "prep-lift-terrain-cs"]), false, false, 3),
            Some(OverlapPlan { tail_start: 1, overlap_indices: vec![1, 3, 4], serial_tail_indices: vec![2] })
        );
        assert_eq!(
            plan_overlap(&s(&["grass-wgsl", "standard-spirv", "prep-lift-terrain-cs"]), false, false, 3),
            Some(OverlapPlan { tail_start: 0, overlap_indices: vec![0, 1, 2], serial_tail_indices: Vec::new() })
        );
        assert_eq!(plan_overlap(&s(&["test-upper", "test-twice"]), false, false, 3), None);
        assert_eq!(
            plan_overlap(&s(&["bank-base", "grass-wgsl", "resolve-wgsl", "standard-spirv", "prep-lift-terrain-cs", "test-after"]), false, false, 3),
            None
        );
        assert_eq!(
            plan_overlap(&s(&["grass-wgsl", "test-mid", "standard-spirv", "prep-lift-terrain-cs"]), false, false, 3),
            None
        );
        assert_eq!(plan_overlap(&s(&["grass-wgsl", "grass-wgsl"]), false, false, 3), None);
        assert_eq!(
            plan_overlap(&s(&["bank-base", "grass-wgsl", "grass-wgsl", "resolve-wgsl", "standard-spirv", "prep-lift-terrain-cs"]), false, false, 3),
            None
        );
        assert_eq!(
            plan_overlap(&s(&["bank-base", "grass-wgsl", "resolve-wgsl", "standard-spirv", "prep-lift-terrain-cs"]), true, false, 3),
            None
        );
        assert_eq!(
            plan_overlap(&s(&["bank-base", "grass-wgsl", "resolve-wgsl", "standard-spirv", "prep-lift-terrain-cs"]), false, true, 3),
            None
        );
        assert_eq!(
            plan_overlap(&s(&["bank-base", "grass-wgsl", "resolve-wgsl", "standard-spirv", "prep-lift-terrain-cs"]), false, false, 1),
            None
        );

        let (root, dir, src) = fixture("overlap-serial");
        // Dependencies between other kinds stay serial.
        let dep_cache = Cache::open(&dir.join("deps"), Mode::On).unwrap();
        let (ok, failed) = dep_cache.ensure_each_with(&[&Upper(1), &Twice], &src, 3, usize::MAX);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(ok.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), vec!["test-upper", "test-twice"]);
        assert_eq!(ok[1].read("aa").unwrap(), b"ABCABC");

        // Duplicates stay serial.
        let dup_stats = Arc::new(TrackedStats::new());
        let dup_a = TrackedPreparer::new("grass-wgsl", dup_stats.clone());
        let dup_b = TrackedPreparer::new("grass-wgsl", dup_stats.clone());
        let dup_cache = Cache::open(&dir.join("dup"), Mode::On).unwrap();
        let (ok, failed) = dup_cache.ensure_each_with(&[&dup_a, &dup_b], &src, 3, usize::MAX);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(ok.len(), 2);
        assert!(ok[0].converted && !ok[1].converted);
        assert_eq!(dup_stats.max_active(), 1);
        assert_eq!(dup_stats.calls(), 1);

        // Active progress sink keeps execution serial on the calling thread so all lines reach the sink.
        struct ProgressGuard;
        impl Drop for ProgressGuard {
            fn drop(&mut self) {
                set_thread_progress(None);
            }
        }
        let lines = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let lines_sink = lines.clone();
        set_thread_progress(Some(std::rc::Rc::new(move |line: &str| {
            lines_sink.borrow_mut().push(line.to_owned());
        })));
        let _progress_guard = ProgressGuard;
        let sink_stats = Arc::new(TrackedStats::new());
        let mut p0 = TrackedPreparer::new("bank-base", sink_stats.clone());
        let mut p1 = TrackedPreparer::new("grass-wgsl", sink_stats.clone());
        let mut p2 = TrackedPreparer::new("resolve-wgsl", sink_stats.clone());
        let mut p3 = TrackedPreparer::new("standard-spirv", sink_stats.clone());
        let mut p4 = TrackedPreparer::new("prep-lift-terrain-cs", sink_stats.clone());
        for p in [&mut p0, &mut p1, &mut p2, &mut p3, &mut p4] {
            p.emit_progress = true;
        }
        let sink_cache = Cache::open(&dir.join("sink"), Mode::On).unwrap();
        let (ok, failed) = sink_cache.ensure_each_with(&[&p0, &p1, &p2, &p3, &p4], &src, 3, usize::MAX);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(ok.len(), 5);
        assert_eq!(sink_stats.max_active(), 1);
        let captured = lines.borrow();
        for kind in ["grass-wgsl", "standard-spirv", "prep-lift-terrain-cs"] {
            assert!(
                captured.iter().any(|l| l.contains(kind)),
                "progress sink missed {kind}: {captured:?}"
            );
        }
        drop(captured);
        drop(_progress_guard);

        // Open JobScope stays serial on the calling thread.
        let scope_stats = Arc::new(TrackedStats::new());
        let s1 = TrackedPreparer::new("grass-wgsl", scope_stats.clone());
        let s2 = TrackedPreparer::new("standard-spirv", scope_stats.clone());
        let s3 = TrackedPreparer::new("prep-lift-terrain-cs", scope_stats.clone());
        let scope_cache = Cache::open(&dir.join("scope"), Mode::On).unwrap();
        let scope = JobScope::open();
        let (ok, failed) = scope_cache.ensure_each_with(&[&s1, &s2, &s3], &src, 3, usize::MAX);
        let recorded = scope.finish();
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(ok.len(), 3);
        assert_eq!(scope_stats.max_active(), 1);
        assert!(recorded.reads.contains("game:data/a.txt"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn overlap_handles_low_core_budget_and_spawn_failure() {
        let (root, dir, src) = fixture("overlap-bounds");
        let expected_host = ["bank-base", "grass-wgsl", "resolve-wgsl", "standard-spirv", "prep-lift-terrain-cs"];

        // 1-core budget stays strictly serial.
        let s1 = Arc::new(TrackedStats::new());
        let (b, g, r, st, t) = (
            TrackedPreparer::new("bank-base", s1.clone()),
            TrackedPreparer::new("grass-wgsl", s1.clone()),
            TrackedPreparer::new("resolve-wgsl", s1.clone()),
            TrackedPreparer::new("standard-spirv", s1.clone()),
            TrackedPreparer::new("prep-lift-terrain-cs", s1.clone()),
        );
        let (ok, failed) = Cache::open(&dir.join("budget1"), Mode::On)
            .unwrap()
            .ensure_each_with(&[&b, &g, &r, &st, &t], &src, 1, usize::MAX);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(ok.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), expected_host);
        assert_eq!(s1.max_active(), 1);

        // 2-core budget overlaps at most 2 concurrent conversions for 3 items.
        let s2 = Arc::new(TrackedStats::new());
        let barrier2 = Arc::new(std::sync::Barrier::new(2));
        let entered = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut g2 = TrackedPreparer::new("grass-wgsl", s2.clone());
        let mut st2 = TrackedPreparer::new("standard-spirv", s2.clone());
        let mut t2 = TrackedPreparer::new("prep-lift-terrain-cs", s2.clone());
        for p in [&mut g2, &mut st2, &mut t2] {
            p.barrier = Some(barrier2.clone());
            p.barrier_slots = Some((entered.clone(), 2));
        }
        let (ok, failed) = Cache::open(&dir.join("budget2"), Mode::On)
            .unwrap()
            .ensure_each_with(&[&g2, &st2, &t2], &src, 2, usize::MAX);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(
            ok.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(),
            vec!["grass-wgsl", "standard-spirv", "prep-lift-terrain-cs"]
        );
        assert_eq!(s2.max_active(), 2);

        // Total spawn failure falls back cleanly to the calling thread.
        let s0 = Arc::new(TrackedStats::new());
        let (b, g, r, st, t) = (
            TrackedPreparer::new("bank-base", s0.clone()),
            TrackedPreparer::new("grass-wgsl", s0.clone()),
            TrackedPreparer::new("resolve-wgsl", s0.clone()),
            TrackedPreparer::new("standard-spirv", s0.clone()),
            TrackedPreparer::new("prep-lift-terrain-cs", s0.clone()),
        );
        let (ok, failed) = Cache::open(&dir.join("spawn0"), Mode::On)
            .unwrap()
            .ensure_each_with(&[&b, &g, &r, &st, &t], &src, 3, 0);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(ok.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), expected_host);
        assert_eq!(s0.max_active(), 1);

        // Partial spawn failure (1 worker spawns, 2nd fails) finishes all items cleanly within 2 threads.
        let sp = Arc::new(TrackedStats::new());
        let (b, g, r, st, t) = (
            TrackedPreparer::new("bank-base", sp.clone()),
            TrackedPreparer::new("grass-wgsl", sp.clone()),
            TrackedPreparer::new("resolve-wgsl", sp.clone()),
            TrackedPreparer::new("standard-spirv", sp.clone()),
            TrackedPreparer::new("prep-lift-terrain-cs", sp.clone()),
        );
        let (ok, failed) = Cache::open(&dir.join("spawn1"), Mode::On)
            .unwrap()
            .ensure_each_with(&[&b, &g, &r, &st, &t], &src, 3, 1);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(ok.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), expected_host);
        assert!(sp.max_active() <= 2, "max_active={}", sp.max_active());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn overlap_supports_concurrent_ensure_each_calls_and_bundle_mode() {
        let expected_host = ["bank-base", "grass-wgsl", "resolve-wgsl", "standard-spirv", "prep-lift-terrain-cs"];

        for (tag, bundled) in [("overlap-concurrent-loose", false), ("overlap-concurrent-bundle", true)] {
            let (root, dir, src) = fixture(tag);
            let cache = Arc::new(Cache::open(&dir, Mode::On).unwrap());
            let src = Arc::new(src);
            let joins: Vec<_> = (0..4)
                .map(|_| {
                    let (cache, src) = (cache.clone(), src.clone());
                    std::thread::spawn(move || {
                        struct BundleGuard;
                        impl Drop for BundleGuard {
                            fn drop(&mut self) {
                                crate::prepared_bundle::set_thread_override_for_test(None);
                            }
                        }
                        crate::prepared_bundle::set_thread_override_for_test(Some(bundled));
                        let _guard = BundleGuard;
                        let stats = Arc::new(TrackedStats::new());
                        let (b, g, r, st, t) = (
                            TrackedPreparer::new("bank-base", stats.clone()),
                            TrackedPreparer::new("grass-wgsl", stats.clone()),
                            TrackedPreparer::new("resolve-wgsl", stats.clone()),
                            TrackedPreparer::new("standard-spirv", stats.clone()),
                            TrackedPreparer::new("prep-lift-terrain-cs", stats),
                        );
                        let list: [&dyn Preparer; 5] = [&b, &g, &r, &st, &t];
                        let (ok, failed) = cache.ensure_each(&list, src.as_ref());
                        assert!(failed.is_empty(), "{failed:?}");
                        let kinds: Vec<String> = ok.iter().map(|e| e.kind.clone()).collect();
                        let outputs: Vec<String> = ok.iter().map(|e| e.read_to_string("out.txt").unwrap()).collect();
                        (kinds, outputs)
                    })
                })
                .collect();
            for j in joins {
                let (kinds, outputs) = j.join().unwrap();
                assert_eq!(kinds.iter().map(String::as_str).collect::<Vec<_>>(), expected_host);
                for (kind, out) in expected_host.iter().zip(outputs.iter()) {
                    assert_eq!(out, &format!("{kind}:abc"));
                }
            }
            if bundled {
                struct BundleGuard;
                impl Drop for BundleGuard {
                    fn drop(&mut self) {
                        crate::prepared_bundle::set_thread_override_for_test(None);
                    }
                }
                crate::prepared_bundle::set_thread_override_for_test(Some(true));
                let _guard = BundleGuard;
                assert_eq!(
                    names(&dir),
                    vec![crate::prepared_bundle::BIN_FILE.to_string(), crate::prepared_bundle::IDX_FILE.to_string()]
                );
                let stats = Arc::new(TrackedStats::new());
                let (b, g, r, st, t) = (
                    TrackedPreparer::new("bank-base", stats.clone()),
                    TrackedPreparer::new("grass-wgsl", stats.clone()),
                    TrackedPreparer::new("resolve-wgsl", stats.clone()),
                    TrackedPreparer::new("standard-spirv", stats.clone()),
                    TrackedPreparer::new("prep-lift-terrain-cs", stats.clone()),
                );
                let fresh = Cache::open(&dir, Mode::On).unwrap();
                let (ok, failed) = fresh.ensure_each(&[&b, &g, &r, &st, &t], src.as_ref());
                assert!(failed.is_empty(), "{failed:?}");
                assert_eq!(ok.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), expected_host);
                assert!(ok.iter().all(|e| !e.converted));
                assert_eq!(stats.calls(), 0);
            } else {
                for id in names(&dir) {
                    assert!(
                        names(&dir.join(&id)).iter().all(|n| !n.starts_with('.')),
                        "{id}: temporary folder left"
                    );
                }
            }
            let _ = std::fs::remove_dir_all(&root);
        }
    }
}
