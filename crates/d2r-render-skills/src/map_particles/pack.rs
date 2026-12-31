//! start (root 02:43, B12 start-up): one pack file per prepared particle bundle.
//!
//! Measured on this host: a prepared cast bundle is ~1200 small files (record folders of
//! mesh-preview, sidecars, samplers, textures lists); reading them costs 3.5 ms (warm) to 13 ms
//! (cold) per file open, so the 26 cast and 7 buff bundles (~19 000 files) took 57-177 s at every
//! start while their bytes (869 MB) read in about a second. A bundle inside a prepared entry
//! (`<prepared>/<kind>@<identity>/<hash>/`, published once, never changed in place; its
//! `ENTRY.json` lists every output with size and sha256) is read once from its files and written
//! as one pack; later starts read the pack (one open). Same bytes, same parse: [`Files`] is
//! the only thing `ParticleEffect::load` / `ParticleRecord::load` read through.
//!
//! Pack key: sha256 of the entry's `ENTRY.json` (a re-converted entry is a new folder with a new
//! ENTRY.json, so its packs are new ones). Pack checks at read: magic, version, the key, every
//! packed file listed in ENTRY.json has its listed size, end marker; any failure reads the files
//! and writes the pack again (one console line). Bundles outside a prepared entry (repo
//! packages, diagnostics overrides) read their files as before.
//!
//! Folder: `D2R_BUNDLE_PACK` (a folder; `0` = off, files as before), default
//! `bundlepacks1243` beside the prepared cache folder.
//! Layout: `<folder>/<ENTRY.json sha256 16 hex>/<bundle path in the entry, '/' -> '~'>.pack`, plus
//! `ENTRY.path` (the entry folder). Pruning: once per process, a pack folder whose entry folder is
//! gone or whose ENTRY.json changed is removed (a pack duplicates its bundle's bytes on disk).
//!
//! A preparer may write the pack itself, inside its entry, instead of
//! the bundle's files ([`entry_pack`]; cast-sorc: 37 packs instead of ~14 500 files). Such a
//! pack is `<entry>/<bundle path>.pack`, listed in ENTRY.json by size and sha256 (that listing
//! decides, not the file's presence); its key is [`IN_ENTRY`] (ENTRY.json is written after it).
//! It is read whatever `D2R_BUNDLE_PACK` says (there are no files to read instead), never
//! rewritten, and a file of it is also readable one by one ([`read_file`]) for the readers
//! outside the bundle load (effect.json of the binds, record containers, released samples).

use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

mod compact;

const MAGIC: &[u8; 8] = b"D2BP1243";
const END: &[u8; 8] = b"D2BPEND!";
const VERSION: u32 = 1;
/// The key of a pack its preparer wrote inside the entry.
pub const IN_ENTRY: &str = "in-entry-cpack";
pub const ENV: &str = "D2R_BUNDLE_PACK";

/// What a bundle load reads: whole files and folder listings (file names only).
pub trait Files: Sync {
    fn read(&self, path: &Path) -> std::io::Result<Arc<[u8]>>;
    fn list(&self, dir: &Path) -> std::io::Result<Vec<String>>;
    /// The head of a recorded `mesh-preview.d12` (everything before its first sample)
    /// and the file's whole length, when this source left the sample bodies unread
    /// ([`with_files_heads`]). Handed out once. None: read the file.
    fn head(&self, _path: &Path) -> Option<Head> {
        None
    }
}

/// A recorded `mesh-preview.d12` whose sample bodies a pack read left unread.
pub struct Head {
    /// Everything before the first sample.
    pub head: Arc<[u8]>,
    /// The file's whole length.
    pub whole: u64,
    /// A record with an `atlas.d12`: its first enabled frame (the pack read went as far as that sample).
    pub first_enabled: Option<usize>,
}

/// Bundle loads that drop the recorded sample bodies right after the parse read only the
/// record heads from the pack (the bodies are ~94% of a cast or buff pack and were read, copied and
/// freed at every join). `D2R_PACK_HEADS=0`: whole files, as before.
pub const HEADS_ENV: &str = "D2R_PACK_HEADS";
/// Sample body bytes a pack read skipped so far (console lines).
pub static UNREAD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn heads_on() -> bool {
    !std::env::var(HEADS_ENV).is_ok_and(|v| v.trim() == "0")
}
/// A record with an `atlas.d12` bakes the atlas tile of its first enabled frame at load, and
/// a heads read took its whole `mesh-preview.d12` for that (sorceress cast packs: 464 of the 713 MiB a join
/// read from them, 2509 records; the first enabled frame is frame 10 at the median, 53 MiB up to it). The
/// pack read goes as far as that sample and hands its frame on ([`Head::first_enabled`]). A record
/// without an enabled frame is read whole, as before. `D2R_PACK_ATLAS_FIRST=0`: every atlas record whole.
pub const ATLAS_FIRST_ENV: &str = "D2R_PACK_ATLAS_FIRST";
fn atlas_first_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var(ATLAS_FIRST_ENV).is_ok_and(|v| v.trim() == "0"))
}
const PREVIEW: &str = "mesh-preview.d12";

/// Files on disk; `log` keeps every read and listing (the pack written after the load).
#[derive(Default)]
pub struct Disk {
    log: Option<Mutex<(Vec<(PathBuf, Vec<String>)>, Vec<(PathBuf, Arc<[u8]>)>)>>,
    reads: AtomicUsize,
}
impl Disk {
    pub fn plain() -> Self {
        Self::default()
    }
    fn recording() -> Self {
        Self { log: Some(Mutex::new(Default::default())), ..Self::default() }
    }
}
impl Files for Disk {
    fn read(&self, path: &Path) -> std::io::Result<Arc<[u8]>> {
        let b: Arc<[u8]> = Arc::from(std::fs::read(path)?);
        self.reads.fetch_add(1, Ordering::Relaxed);
        if let Some(l) = &self.log {
            l.lock().unwrap_or_else(|p| p.into_inner()).1.push((path.to_path_buf(), b.clone()));
        }
        Ok(b)
    }
    fn list(&self, dir: &Path) -> std::io::Result<Vec<String>> {
        let mut names = Vec::new();
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            if e.file_type()?.is_file() {
                names.push(e.file_name().to_string_lossy().into_owned());
            }
        }
        if let Some(l) = &self.log {
            l.lock().unwrap_or_else(|p| p.into_inner()).0.push((dir.to_path_buf(), names.clone()));
        }
        Ok(names)
    }
}

/// A pack read into memory: files and listings by '/'-separated path in the entry. A file is
/// handed out once (taken, so the bytes go as soon as the parse keeps what it needs); anything
/// not in the pack is read from disk (a pack never makes a load fail that the files would pass).
struct Pack {
    entry: PathBuf,
    files: Mutex<HashMap<String, Arc<[u8]>>>,
    lists: HashMap<String, Vec<String>>,
    /// Record heads read without their sample bodies: (head, whole file length).
    heads: Mutex<HashMap<String, Head>>,
}
impl Files for Pack {
    fn read(&self, path: &Path) -> std::io::Result<Arc<[u8]>> {
        if let Some(b) = rel(&self.entry, path).and_then(|r| self.files.lock().unwrap_or_else(|p| p.into_inner()).remove(&r)) {
            return Ok(b);
        }
        read_file(path).map(Arc::from)
    }
    fn list(&self, dir: &Path) -> std::io::Result<Vec<String>> {
        match rel(&self.entry, dir).and_then(|r| self.lists.get(&r)) {
            Some(n) => Ok(n.clone()),
            None => Disk::plain().list(dir),
        }
    }
    fn head(&self, path: &Path) -> Option<Head> {
        rel(&self.entry, path).and_then(|r| self.heads.lock().unwrap_or_else(|p| p.into_inner()).remove(&r))
    }
}

/// '/'-separated path of `p` inside `entry` (None outside it).
fn rel(entry: &Path, p: &Path) -> Option<String> {
    let r = p.strip_prefix(entry).ok()?;
    let parts: Option<Vec<&str>> = r.components().map(|c| match c {
        std::path::Component::Normal(s) => s.to_str(),
        _ => None,
    }).collect();
    Some(parts?.join("/"))
}

/// Per prepared entry: sha256 of ENTRY.json and the listed size of every output.
type EntryInfo = Option<(String, Arc<HashMap<String, u64>>)>;
/// The listed size of every output of ENTRY.json.
fn entry_sizes(text: &[u8]) -> Option<Arc<HashMap<String, u64>>> {
    let v: serde_json::Value = serde_json::from_slice(text).ok()?;
    Some(Arc::new(v["outputs"].as_array()?.iter().filter_map(|o| Some((o[0].as_str()?.to_owned(), o[1].as_u64()?))).collect()))
}
/// The legacy pack identity of an entry (pack folder name and pack header): the ENTRY.json digest and the sizes
/// from the same bytes. Once per process and entry, and only for an entry without an in-entry pack.
fn entry_info(entry: &Path) -> EntryInfo {
    static SEEN: OnceLock<Mutex<HashMap<PathBuf, EntryInfo>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    if let Some(i) = seen.lock().unwrap_or_else(|p| p.into_inner()).get(entry) {
        return i.clone();
    }
    let info = (|| {
        let text = std::fs::read(entry.join("ENTRY.json")).ok()?;
        let sizes = entry_sizes(&text)?;
        Some((d2r_assets::prepared::sha256_hex(&text), sizes))
    })();
    seen.lock().unwrap_or_else(|p| p.into_inner()).insert(entry.to_path_buf(), info.clone());
    info
}
/// The listed sizes alone (the in-entry pack is keyed by [`IN_ENTRY`], not by the
/// ENTRY.json digest): no hash. Once per process and entry.
fn entry_listing(entry: &Path) -> Option<Arc<HashMap<String, u64>>> {
    static SEEN: OnceLock<Mutex<HashMap<PathBuf, Option<Arc<HashMap<String, u64>>>>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    if let Some(i) = seen.lock().unwrap_or_else(|p| p.into_inner()).get(entry) {
        return i.clone();
    }
    let sizes = std::fs::read(entry.join("ENTRY.json")).ok().and_then(|text| entry_sizes(&text));
    seen.lock().unwrap_or_else(|p| p.into_inner()).insert(entry.to_path_buf(), sizes.clone());
    sizes
}

/// Where the pack of `bundle` lives: (entry folder, ENTRY.json sha, listed sizes, pack file).
struct At {
    entry: PathBuf,
    sha: String,
    sizes: Arc<HashMap<String, u64>>,
    pack: PathBuf,
    /// A pack inside the entry, with its listed size.
    in_entry: Option<u64>,
}
/// The in-entry pack of `bundle`, when its entry lists one.
fn locate_in_entry(bundle: &Path) -> Option<At> {
    let entry = bundle.ancestors().skip(1).take(3).find(|a| a.join("ENTRY.json").is_file())?.to_path_buf();
    let sizes = entry_listing(&entry)?;
    let name = format!("{}.pack", rel(&entry, bundle)?);
    let n = *sizes.get(&name)?;
    Some(At { pack: entry.join(&name), entry, sha: IN_ENTRY.into(), sizes, in_entry: Some(n) })
}
fn locate(bundle: &Path) -> Option<At> {
    if let Some(at) = locate_in_entry(bundle) {
        return Some(at);
    }
    let env = std::env::var_os(ENV).filter(|v| !v.is_empty());
    if env.as_deref().is_some_and(|v| v == "0") {
        return None;
    }
    // The bundle folder sits at most three levels under its entry (`<entry>/bundles/fx-<key>`).
    let entry = bundle.ancestors().skip(1).take(3).find(|a| a.join("ENTRY.json").is_file())?.to_path_buf();
    let (sha, sizes) = entry_info(&entry)?;
    let name = rel(&entry, bundle)?.replace('/', "~");
    let root = match env {
        Some(d) => PathBuf::from(d),
        // <prepared>/<kind>@<identity>/<hash>: packs beside <prepared>
        None => entry.parent()?.parent()?.with_file_name("bundlepacks1243"),
    };
    Some(At { pack: root.join(&sha[..16]).join(format!("{name}.pack")), entry, sha, sizes, in_entry: None })
}

const ENTRY_PATH: &str = "ENTRY.path";
/// The length and modification time of the ENTRY.json a prune last proved live (by its
/// digest) for this pack folder.
const ENTRY_STAMP: &str = "ENTRY.stamp";
/// `<length>:<modification time in ns since the epoch>` of a file (None without a modification time).
fn stamp(file: &Path) -> Option<String> {
    let m = std::fs::metadata(file).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("{}:{}", m.len(), t.as_nanos()))
}
/// Whether the pack folder `dir` (named by the first characters of its entry's ENTRY.json digest) still belongs
/// to `entry`. An ENTRY.json with the stamp recorded at the last digest check is live
/// without reading it; otherwise its digest decides, and a live one records its stamp for the next prune.
fn live(dir: &Path, name: &str, entry: &Path) -> bool {
    let file = entry.join("ENTRY.json");
    let stamp = stamp(&file);
    if stamp.is_some() && std::fs::read_to_string(dir.join(ENTRY_STAMP)).ok() == stamp {
        return true;
    }
    let live = std::fs::read(&file).is_ok_and(|t| d2r_assets::prepared::sha256_hex(&t).starts_with(name));
    // Best effort; the stamp is taken before the read, so a file rewritten meanwhile has another stamp. A folder
    // that is not live is removed with its stamp.
    if let (Some(s), true) = (&stamp, live) {
        let _ = std::fs::write(dir.join(ENTRY_STAMP), s);
    }
    live
}
/// Removes the pack folders under `root` whose entry folder is gone or has another ENTRY.json
/// (once per process and folder; folders without ENTRY.path are left alone). Returns the count.
fn prune(root: &Path) -> usize {
    static DONE: OnceLock<Mutex<std::collections::HashSet<PathBuf>>> = OnceLock::new();
    if !DONE.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner()).insert(root.to_path_buf()) {
        return 0;
    }
    prune_now(root)
}
fn prune_now(root: &Path) -> usize {
    let mut n = 0;
    for d in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let Ok(entry) = std::fs::read_to_string(d.path().join(ENTRY_PATH)) else { continue };
        let name = d.file_name().to_string_lossy().into_owned();
        let live = live(&d.path(), &name, Path::new(&entry));
        if !live && std::fs::remove_dir_all(d.path()).is_ok() {
            println!("906 bundle pack: removed {} (its prepared entry {entry} is gone or changed)", d.path().display());
            n += 1;
        }
    }
    n
}

static READ: AtomicUsize = AtomicUsize::new(0);
static WRITTEN: AtomicUsize = AtomicUsize::new(0);
static FILES: AtomicUsize = AtomicUsize::new(0);
/// Packs read, packs written, files read from disk (outside packs) by the bundle loads so far.
pub fn stats() -> (usize, usize, usize) {
    (READ.load(Ordering::Relaxed), WRITTEN.load(Ordering::Relaxed), FILES.load(Ordering::Relaxed))
}

/// Runs the bundle parse `load` on the pack of `bundle` when there is a valid one, else on the
/// files (and then writes the pack when the bundle is in a prepared entry).
pub fn with_files<T, E: std::fmt::Display>(bundle: &Path, load: impl Fn(&dyn Files) -> Result<T, E>) -> Result<T, E> {
    with_files_heads(bundle, false, load)
}
/// [`with_files`]; with `heads` the pack read leaves recorded sample bodies unread
/// and `load` takes the record heads through [`Files::head`] (for loads that release the
/// bodies right after the parse; `D2R_PACK_HEADS=0`: whole files).
pub fn with_files_heads<T, E: std::fmt::Display>(bundle: &Path, heads: bool, load: impl Fn(&dyn Files) -> Result<T, E>) -> Result<T, E> {
    if let Some(files) = compact::lookup(bundle) {
        return load(&files);
    }
    let Some(at) = locate(bundle) else {
        let d = Disk::plain();
        let r = load(&d);
        count_files(&d);
        return r;
    };
    if at.in_entry.is_none() {
        if let Some(root) = at.pack.parent().and_then(Path::parent) {
            prune(root);
        }
    }
    match read_pack(&at, heads && heads_on()) {
        Ok(Some(p)) => match load(&p) {
            Ok(v) => {
                READ.fetch_add(1, Ordering::Relaxed);
                return Ok(v);
            }
            Err(e) => println!("906 bundle pack {}: the parse from the pack failed ({e}); read from the files", at.pack.display()),
        },
        Ok(None) => {}
        Err(why) => println!("906 bundle pack {}: {why}; read from the files and written again", at.pack.display()),
    }
    if at.in_entry.is_some() {
        // The entry holds no files to read instead and its pack is never rewritten; the
        // load below reports what is missing (the next start converts a damaged entry again).
        let d = Disk::plain();
        let r = load(&d);
        count_files(&d);
        return r;
    }
    let d = Disk::recording();
    let v = load(&d)?;
    count_files(&d);
    // A bundle that loaded whole is packed even when a stop request came meanwhile (one atomic write),
    // so an interrupted first start keeps what it read; a load the stop cut short returned above.
    match write_pack(&at, d) {
        Ok(Some((n, bytes))) => {
            WRITTEN.fetch_add(1, Ordering::Relaxed);
            println!("906 bundle pack written: {} ({n} files, {:.1} MB; later starts read this one file)", at.pack.display(), bytes as f64 / 1e6);
        }
        Ok(None) => {}
        Err(e) => println!("906 bundle pack {}: not written ({e}); the files are read again next start", at.pack.display()),
    }
    Ok(v)
}
fn count_files(d: &Disk) {
    FILES.fetch_add(d.reads.load(Ordering::Relaxed), Ordering::Relaxed);
}

fn put_str(w: &mut impl Write, s: &str) -> std::io::Result<()> {
    w.write_all(&(s.len() as u32).to_le_bytes())?;
    w.write_all(s.as_bytes())
}
fn get_u32(r: &mut impl Read) -> std::io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}
fn get_str(r: &mut impl Read) -> std::io::Result<String> {
    let n = get_u32(r)? as usize;
    if n > 4096 {
        return Err(std::io::Error::other("name length"));
    }
    let mut b = vec![0u8; n];
    r.read_exact(&mut b)?;
    String::from_utf8(b).map_err(std::io::Error::other)
}

fn head_buffer() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("D2R_PACK_HEAD_BUFFER").is_ok_and(|v| v.trim() == "0"))
}

/// `Ok(None)`: no pack yet. `Err`: a pack that fails its checks (the caller rewrites it).
/// loadperf `heads`: a recorded `mesh-preview.d12` is read up to its first sample and the bodies are
/// seeked over (a record with an `atlas.d12`: up to its first enabled frame, [`ATLAS_FIRST_ENV`]).
fn read_pack(at: &At, heads: bool) -> Result<Option<Pack>, String> {
    let f = match std::fs::File::open(&at.pack) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if let Some(n) = at.in_entry {
        let len = f.metadata().map_err(|e| e.to_string())?.len();
        if len != n {
            return Err(format!("{len} bytes, the entry lists {n}"));
        }
    }
    // A heads read seeks over most of the pack, and the buffer is filled again after every body it
    // skips. With the 1 MiB buffer that read nearly the whole pack after all (40 packs measured: 310 of 331 MiB;
    // 146 MiB with 16 KiB, heads are 8 KiB at the median, 26 KiB at most). D2R_PACK_HEAD_BUFFER=0: 1 MiB.
    let mut r = BufReader::with_capacity(if heads && head_buffer() { 16 << 10 } else { 1 << 20 }, f);
    let io = |e: std::io::Error| format!("unreadable pack ({e})");
    let mut magic = [0u8; 8];
    r.read_exact(&mut magic).map_err(io)?;
    if &magic != MAGIC || get_u32(&mut r).map_err(io)? != VERSION {
        return Err("not a pack of this version".into());
    }
    if get_str(&mut r).map_err(io)? != at.sha {
        return Err("pack of another entry".into());
    }
    // The offsets of the files as they go by (the layout `index` walks), so a later
    // single-file read of this pack finds its index without a second walk over the pack.
    let mut pos = 8 + 4 + 4 + at.sha.len() as u64 + 4;
    let mut index = HashMap::new();
    let mut lists = HashMap::new();
    for _ in 0..get_u32(&mut r).map_err(io)? {
        let dir = get_str(&mut r).map_err(io)?;
        let n = get_u32(&mut r).map_err(io)?;
        let names = (0..n).map(|_| get_str(&mut r)).collect::<std::io::Result<Vec<_>>>().map_err(io)?;
        pos += 4 + dir.len() as u64 + 4 + names.iter().map(|x| 4 + x.len() as u64).sum::<u64>();
        lists.insert(dir, names);
    }
    let (mut files, mut head_files, mut unread) = (HashMap::new(), HashMap::new(), 0u64);
    pos += 4;
    for _ in 0..get_u32(&mut r).map_err(io)? {
        let name = get_str(&mut r).map_err(io)?;
        let mut n = [0u8; 8];
        r.read_exact(&mut n).map_err(io)?;
        let n = u64::from_le_bytes(n);
        if at.sizes.get(&name).is_some_and(|&s| s != n) || n > 1 << 32 {
            return Err(format!("{name}: {n} bytes, the entry lists {:?}", at.sizes.get(&name)));
        }
        pos += 4 + name.len() as u64 + 8;
        index.insert(name.clone(), (pos, n));
        pos += n;
        let folder = name.strip_suffix(PREVIEW).and_then(|f| f.strip_suffix('/'));
        if let Some(folder) = folder.filter(|_| heads) {
            let atlas = lists.get(folder).is_some_and(|l| l.iter().any(|x| x == "atlas.d12"));
            let mut b = Vec::new();
            // (head length, an atlas record's first enabled frame) when the bodies after what was read stay unread
            let mut kept = None;
            if (!atlas || atlas_first_on()) && read_head(&mut r, n, &mut b).map_err(io)? {
                let head = b.len();
                if !atlas {
                    kept = Some((head, None));
                } else if let Some(first) = first_enabled(&mut r, &mut b, ((n - head as u64) / super::SAMPLE as u64) as usize).map_err(io)? {
                    kept = Some((head, Some(first)));
                }
            }
            match kept {
                Some((head, first_enabled)) => {
                    let rest = n - b.len() as u64;
                    r.seek_relative(rest as i64).map_err(io)?;
                    unread += rest;
                    b.truncate(head);
                    head_files.insert(name, Head { head: Arc::<[u8]>::from(b), whole: n, first_enabled });
                }
                None => {
                    // not a recorded container of the known layout, or an atlas record without an enabled
                    // frame: the whole file, as before
                    let got = b.len();
                    b.resize(n as usize, 0);
                    r.read_exact(&mut b[got..]).map_err(io)?;
                    files.insert(name, Arc::<[u8]>::from(b));
                }
            }
            continue;
        }
        // Read into the shared allocation (a Vec first copied every pack byte once more)
        let mut b: Arc<[u8]> = std::iter::repeat_n(0u8, n as usize).collect();
        r.read_exact(Arc::get_mut(&mut b).expect("just made")).map_err(io)?;
        files.insert(name, b);
    }
    r.read_exact(&mut magic).map_err(io)?;
    if &magic != END {
        return Err("no end marker".into());
    }
    UNREAD.fetch_add(unread, Ordering::Relaxed);
    if at.in_entry.is_some() {
        seen_index().lock().unwrap_or_else(|p| p.into_inner()).entry(at.pack.clone()).or_insert_with(|| Arc::new(index));
    }
    Ok(Some(Pack { entry: at.entry.clone(), files: Mutex::new(files), lists, heads: Mutex::new(head_files) }))
}

/// Reads the head of a recorded container of `n` bytes into `b` (D2ICE001, frame count,
/// fps, two sized DXBC blobs, material, physical word: the layout `ParticleRecord::load_in` parses). True
/// when the rest is exactly the frame count's samples; false leaves what was read so far in `b`
/// (always a prefix of the file) for the caller to read the remainder.
fn read_head(r: &mut impl Read, n: u64, b: &mut Vec<u8>) -> std::io::Result<bool> {
    fn take(r: &mut impl Read, n: u64, b: &mut Vec<u8>, k: usize) -> std::io::Result<bool> {
        if b.len() as u64 + k as u64 > n {
            return Ok(false);
        }
        let at = b.len();
        b.resize(at + k, 0);
        r.read_exact(&mut b[at..])?;
        Ok(true)
    }
    if !take(r, n, b, 16)? || &b[..8] != b"D2ICE001" {
        return Ok(false);
    }
    let frames = u32::from_le_bytes(b[8..12].try_into().unwrap()) as u64;
    for _ in 0..2 {
        if !take(r, n, b, 4)? {
            return Ok(false);
        }
        let k = u32::from_le_bytes(b[b.len() - 4..].try_into().unwrap()) as usize;
        if k == 0 || k > 1024 * 1024 || !take(r, n, b, k)? {
            return Ok(false);
        }
    }
    if !take(r, n, b, 112 + 4)? {
        return Ok(false);
    }
    Ok(frames > 0 && n == b.len() as u64 + super::SAMPLE as u64 * frames)
}

/// Reads the samples of a recorded container onto `b` up to the first enabled one (the word
/// `ParticleRecord::enabled` tests) and returns its frame. None: all `frames` samples read, none enabled.
fn first_enabled(r: &mut impl Read, b: &mut Vec<u8>, frames: usize) -> std::io::Result<Option<usize>> {
    for f in 0..frames {
        let at = b.len();
        b.resize(at + super::SAMPLE, 0);
        r.read_exact(&mut b[at..])?;
        if u32::from_le_bytes(b[at + 304..at + 308].try_into().unwrap()) != 0 {
            return Ok(Some(f));
        }
    }
    Ok(None)
}

/// Writes the pack from what the load read (beside it, then renamed: a reader never sees half a
/// pack). `Ok(None)`: not packable (a read outside the entry). Returns (files, bytes).
fn write_pack(at: &At, d: Disk) -> std::io::Result<Option<(usize, u64)>> {
    let Some(log) = d.log else { return Ok(None) };
    let (lists, files) = log.into_inner().unwrap_or_else(|p| p.into_inner());
    let lists: Option<Vec<(String, Vec<String>)>> = lists.into_iter().map(|(p, n)| Some((rel(&at.entry, &p)?, n))).collect();
    let files: Option<Vec<(String, Arc<[u8]>)>> = files.into_iter().map(|(p, b)| Some((rel(&at.entry, &p)?, b))).collect();
    let (Some(lists), Some(files)) = (lists, files) else { return Ok(None) };
    let dir = at.pack.parent().ok_or_else(|| std::io::Error::other("pack folder"))?;
    std::fs::create_dir_all(dir)?;
    if !dir.join(ENTRY_PATH).is_file() {
        std::fs::write(dir.join(ENTRY_PATH), at.entry.to_string_lossy().as_bytes())?;
    }
    static SERIAL: AtomicUsize = AtomicUsize::new(0);
    let tmp = dir.join(format!(".{}.{}-{}.tmp", at.pack.file_name().and_then(|n| n.to_str()).unwrap_or("pack"), std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed)));
    let mut bytes = 0u64;
    let r = (|| {
        let mut w = BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp)?);
        bytes = encode(&mut w, &at.sha, &lists, files.iter().map(|(n, b)| (n.as_str(), &b[..])))?;
        w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&tmp, &at.pack)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
        // another process (or thread) may have published the same pack meanwhile: that one stands
        if at.pack.is_file() {
            return Ok(None);
        }
    }
    r.map(|_| Some((files.len(), bytes)))
}

/// The pack bytes: header (key), folder listings, files, end marker. Returns the file bytes.
fn encode<'a>(w: &mut impl Write, key: &str, lists: &[(String, Vec<String>)], files: impl ExactSizeIterator<Item = (&'a str, &'a [u8])>) -> std::io::Result<u64> {
    w.write_all(MAGIC)?;
    w.write_all(&VERSION.to_le_bytes())?;
    put_str(w, key)?;
    w.write_all(&(lists.len() as u32).to_le_bytes())?;
    for (dir, names) in lists {
        put_str(w, dir)?;
        w.write_all(&(names.len() as u32).to_le_bytes())?;
        for n in names {
            put_str(w, n)?;
        }
    }
    let mut bytes = 0u64;
    w.write_all(&(files.len() as u32).to_le_bytes())?;
    for (name, b) in files {
        put_str(w, name)?;
        w.write_all(&(b.len() as u64).to_le_bytes())?;
        w.write_all(b)?;
        bytes += b.len() as u64;
    }
    w.write_all(END)?;
    Ok(bytes)
}

/// The in-entry pack of the bundle `bundle_rel` (entry-relative, '/'-separated) from its
/// preparer's outputs `files` (entry-relative names, every one under `bundle_rel/`). The listings
/// hold every folder from `bundle_rel` down with the files directly in it (sorted), as a
/// [`Disk`] listing of the written folders would.
pub fn entry_pack(bundle_rel: &str, files: &BTreeMap<String, Vec<u8>>) -> std::io::Result<Vec<u8>> {
    let prefix = format!("{bundle_rel}/");
    let mut lists: BTreeMap<String, Vec<String>> = BTreeMap::new();
    lists.insert(bundle_rel.to_string(), Vec::new());
    for name in files.keys() {
        let inner = name.strip_prefix(&prefix).ok_or_else(|| std::io::Error::other(format!("{name}: outside the bundle {bundle_rel}")))?;
        let mut parts: Vec<&str> = inner.split('/').collect();
        let file = parts.pop().unwrap_or_default();
        // every folder between the bundle and this file is listed (possibly with no files)
        let mut d = bundle_rel.to_string();
        for part in parts {
            d = format!("{d}/{part}");
            lists.entry(d.clone()).or_default();
        }
        lists.entry(d).or_default().push(file.to_string());
    }
    for names in lists.values_mut() {
        names.sort();
    }
    let lists: Vec<(String, Vec<String>)> = lists.into_iter().collect();
    let mut w = Vec::with_capacity(files.values().map(|b| b.len() + 64).sum::<usize>() + 4096);
    encode(&mut w, IN_ENTRY, &lists, files.iter().map(|(n, b)| (n.as_str(), &b[..])))?;
    Ok(w)
}

/// Offset and size of every file in an in-entry pack, by entry-relative name (read once
/// per pack and process from its header and file heads, skipping the file bytes).
type Index = Arc<HashMap<String, (u64, u64)>>;
fn seen_index() -> &'static Mutex<HashMap<PathBuf, Index>> {
    static SEEN: OnceLock<Mutex<HashMap<PathBuf, Index>>> = OnceLock::new();
    SEEN.get_or_init(Default::default)
}
fn index(at: &At) -> std::io::Result<Index> {
    let seen = seen_index();
    if let Some(i) = seen.lock().unwrap_or_else(|p| p.into_inner()).get(&at.pack) {
        return Ok(i.clone());
    }
    let mut r = BufReader::with_capacity(1 << 16, std::fs::File::open(&at.pack)?);
    let mut magic = [0u8; 8];
    r.read_exact(&mut magic)?;
    if &magic != MAGIC || get_u32(&mut r)? != VERSION || get_str(&mut r)? != at.sha {
        return Err(std::io::Error::other(format!("{}: not an in-entry pack of this version", at.pack.display())));
    }
    let mut pos = 8 + 4 + 4 + at.sha.len() as u64 + 4;
    for _ in 0..get_u32(&mut r)? {
        pos += 4 + get_str(&mut r)?.len() as u64 + 4;
        for _ in 0..get_u32(&mut r)? {
            pos += 4 + get_str(&mut r)?.len() as u64;
        }
    }
    let mut index = HashMap::new();
    pos += 4;
    for _ in 0..get_u32(&mut r)? {
        let name = get_str(&mut r)?;
        let mut b = [0u8; 8];
        r.read_exact(&mut b)?;
        let len = u64::from_le_bytes(b);
        pos += 4 + name.len() as u64 + 8;
        index.insert(name, (pos, len));
        r.seek_relative(len as i64)?;
        pos += len;
    }
    r.read_exact(&mut magic)?;
    if &magic != END {
        return Err(std::io::Error::other(format!("{}: no end marker", at.pack.display())));
    }
    let index = Arc::new(index);
    seen.lock().unwrap_or_else(|p| p.into_inner()).insert(at.pack.clone(), index.clone());
    Ok(index)
}

/// Content-change stamp for a loose or in-entry packed file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FileStamp {
    Loose { len: u64, mtime_nanos: Option<u128> },
    Packed { pack: PathBuf, pack_len: u64, pack_mtime_nanos: Option<u128>, offset: u64, entry_len: u64 },
}

fn metadata_stamp(meta: &std::fs::Metadata) -> (u64, Option<u128>) {
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos());
    (meta.len(), mtime_nanos)
}

/// Content-change stamp for `path`, checking disk first and falling back to an in-entry pack
/// (same lookup order as [`read_file`]). Returns `None` when absent in both.
pub fn file_stamp(path: &Path) -> Option<FileStamp> {
    if compact::lookup(path).is_some() {
        return None;
    }
    match std::fs::metadata(path) {
        Ok(meta) => {
            let (len, mtime_nanos) = metadata_stamp(&meta);
            return Some(FileStamp::Loose { len, mtime_nanos });
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    for bundle in path.ancestors().skip(1).take(4) {
        let Some(at) = locate_in_entry(bundle) else { continue };
        let Some(name) = rel(&at.entry, path) else { return None };
        let Some(&(offset, entry_len)) = index(&at).ok()?.get(&name) else { return None };
        let meta = std::fs::metadata(&at.pack).ok()?;
        let (pack_len, pack_mtime_nanos) = metadata_stamp(&meta);
        return Some(FileStamp::Packed { pack: at.pack, pack_len, pack_mtime_nanos, offset, entry_len });
    }
    None
}

/// Standalone material inputs (PNG or native texture), including compact entries.
pub(super) fn read_image(path: &Path) -> std::io::Result<Vec<u8>> {
    match compact::lookup(path) {
        Some(entry) => entry.bytes(path),
        None => std::fs::read(path),
    }
}

/// File `path` of a prepared entry, from its compact bundle, disk, else the in-entry pack of the bundle
/// that holds it (same bytes). Other paths read as `std::fs::read`.
pub fn read_file(path: &Path) -> std::io::Result<Vec<u8>> {
    if let Some(entry) = compact::lookup(path) {
        return entry.bytes(path);
    }
    let e = match std::fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => e,
        r => return r,
    };
    for bundle in path.ancestors().skip(1).take(4) {
        let Some(at) = locate_in_entry(bundle) else { continue };
        let Some(name) = rel(&at.entry, path) else { return Err(e) };
        let Some(&(offset, len)) = index(&at)?.get(&name) else { return Err(e) };
        use std::io::Seek;
        let mut f = std::fs::File::open(&at.pack)?;
        f.seek(std::io::SeekFrom::Start(offset))?;
        let mut b = vec![0u8; len as usize];
        f.read_exact(&mut b)?;
        return Ok(b);
    }
    Err(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pack-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }
    /// A fake prepared entry: <root>/prepared/k@id/h/{ENTRY.json, bundles/fx-a/{effect.d12, 0/x.d12, 0/y.d12}}.
    fn entry(root: &Path) -> (PathBuf, PathBuf) {
        let e = root.join("prepared").join("k@id").join("h");
        let b = e.join("bundles").join("fx-a");
        std::fs::create_dir_all(b.join("0")).unwrap();
        std::fs::write(b.join("effect.d12"), b"effect").unwrap();
        std::fs::write(b.join("0").join("x.d12"), b"x-bytes").unwrap();
        std::fs::write(b.join("0").join("y.d12"), b"yy").unwrap();
        let out = serde_json::json!({"outputs": [["bundles/fx-a/effect.d12", 6, "-"], ["bundles/fx-a/0/x.d12", 7, "-"], ["bundles/fx-a/0/y.d12", 2, "-"]]});
        std::fs::write(e.join("ENTRY.json"), serde_json::to_vec(&out).unwrap()).unwrap();
        (e, b)
    }
    /// The parse under test: effect.d12, then every file of folder 0 (sorted).
    fn parse(fs: &dyn Files, b: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
        let mut out = vec![("effect".to_string(), fs.read(&b.join("effect.d12")).map_err(|e| e.to_string())?.to_vec())];
        let mut names = fs.list(&b.join("0")).map_err(|e| e.to_string())?;
        names.sort();
        for n in names {
            out.push((n.clone(), fs.read(&b.join("0").join(&n)).map_err(|e| e.to_string())?.to_vec()));
        }
        Ok(out)
    }

    #[test]
    fn pack_written_then_read_gives_the_same_bytes() {
        let root = tmp("rt");
        let (_, b) = entry(&root);
        let disk = parse(&Disk::plain(), &b).unwrap();
        let first = with_files(&b, |fs| parse(fs, &b)).unwrap();
        assert_eq!(first, disk);
        let at = locate(&b).unwrap();
        assert!(at.pack.is_file(), "pack written beside the prepared folder: {}", at.pack.display());
        assert!(at.pack.starts_with(root.join("bundlepacks1243")));
        // the files go away: the second load reads only the pack
        std::fs::remove_dir_all(b.join("0")).unwrap();
        std::fs::remove_file(b.join("effect.d12")).unwrap();
        let second = with_files(&b, |fs| parse(fs, &b)).unwrap();
        assert_eq!(second, disk);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_pack_of_another_entry_or_size_is_refused_and_rewritten() {
        let root = tmp("bad");
        let (e, b) = entry(&root);
        with_files(&b, |fs| parse(fs, &b)).unwrap();
        let at = locate(&b).unwrap();
        // a changed file with the old pack: the entry's listed size refuses the packed bytes
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(e.join("ENTRY.json")).unwrap()).unwrap();
        v["outputs"][1][1] = serde_json::json!(8);
        let sizes: HashMap<String, u64> = v["outputs"].as_array().unwrap().iter().map(|o| (o[0].as_str().unwrap().to_owned(), o[1].as_u64().unwrap())).collect();
        let other = At { sizes: Arc::new(sizes), ..locate(&b).unwrap() };
        assert!(read_pack(&other, false).is_err());
        let foreign = At { sha: "0".repeat(64), ..locate(&b).unwrap() };
        assert!(matches!(read_pack(&foreign, false), Err(e) if e.contains("another entry")));
        // a torn pack (no end marker) is refused, then rewritten from the files
        let full = std::fs::read(&at.pack).unwrap();
        std::fs::write(&at.pack, &full[..full.len() - 3]).unwrap();
        assert!(read_pack(&at, false).is_err());
        let again = with_files(&b, |fs| parse(fs, &b)).unwrap();
        assert_eq!(again, parse(&Disk::plain(), &b).unwrap());
        assert_eq!(std::fs::read(&at.pack).unwrap(), full);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pack_folders_of_gone_entries_are_pruned() {
        let root = tmp("prune");
        let (e, b) = entry(&root);
        with_files(&b, |fs| parse(fs, &b)).unwrap();
        let at = locate(&b).unwrap();
        let packs = at.pack.parent().unwrap().parent().unwrap().to_path_buf();
        assert_eq!(std::fs::read_to_string(at.pack.parent().unwrap().join(ENTRY_PATH)).unwrap(), e.to_string_lossy());
        // a folder without ENTRY.path is left alone; the live entry's folder stays
        std::fs::create_dir_all(packs.join("foreign")).unwrap();
        assert_eq!(prune_now(&packs), 0);
        assert!(at.pack.is_file());
        // the entry goes: its pack folder goes at the next prune, the foreign folder stays
        std::fs::remove_dir_all(&e).unwrap();
        assert_eq!(prune_now(&packs), 1);
        assert!(!at.pack.parent().unwrap().exists() && packs.join("foreign").is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A prune proves a folder live by the ENTRY.json digest once and records the file's
    /// stamp; the next prune trusts the unchanged stamp without reading the file; a rewritten ENTRY.json is checked
    /// by its digest again and its folder goes.
    #[test]
    fn prune_records_the_entry_stamp_and_trusts_it_while_unchanged() {
        let root = tmp("stamp");
        let (e, b) = entry(&root);
        with_files(&b, |fs| parse(fs, &b)).unwrap();
        let at = locate(&b).unwrap();
        let dir = at.pack.parent().unwrap().to_path_buf();
        let packs = dir.parent().unwrap().to_path_buf();
        let _ = std::fs::remove_file(dir.join(ENTRY_STAMP));
        assert_eq!(prune_now(&packs), 0);
        let stamp = stamp(&e.join("ENTRY.json")).expect("ENTRY.json has a modification time");
        assert_eq!(std::fs::read_to_string(dir.join(ENTRY_STAMP)).unwrap(), stamp);
        // The stamp decides: a folder renamed away from the digest prefix still counts as live.
        let renamed = packs.join("0000000000000000");
        std::fs::rename(&dir, &renamed).unwrap();
        assert!(live(&renamed, "0000000000000000", &e), "an unchanged stamp is trusted without a digest");
        // ENTRY.json rewritten (another length): the digest is checked again and the renamed folder goes.
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(e.join("ENTRY.json")).unwrap()).unwrap();
        v["note"] = serde_json::json!("rewritten");
        std::fs::write(e.join("ENTRY.json"), serde_json::to_vec(&v).unwrap()).unwrap();
        assert_eq!(prune_now(&packs), 1);
        assert!(!renamed.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A pack written by the preparer inside the entry (no bundle files at all) loads the
    /// same as the files would; single files read back from it; a size the entry does not list is
    /// refused and nothing is written.
    #[test]
    fn in_entry_pack_reads_like_the_files() {
        let root = tmp("inentry");
        let (e, b) = entry(&root);
        let want = parse(&Disk::plain(), &b).unwrap();
        let mut files = BTreeMap::new();
        for n in ["bundles/fx-a/effect.d12", "bundles/fx-a/0/x.d12", "bundles/fx-a/0/y.d12"] {
            files.insert(n.to_string(), std::fs::read(e.join(n)).unwrap());
        }
        std::fs::create_dir_all(b.join("1").join("deep")).unwrap();
        std::fs::write(b.join("1").join("deep").join("z.d12"), b"zzz").unwrap();
        files.insert("bundles/fx-a/1/deep/z.d12".into(), b"zzz".to_vec());
        let pack = entry_pack("bundles/fx-a", &files).unwrap();
        assert!(entry_pack("bundles/fx-b", &files).is_err(), "files outside the bundle");
        std::fs::remove_dir_all(&b).unwrap();
        std::fs::write(e.join("bundles").join("fx-a.pack"), &pack).unwrap();
        let out = serde_json::json!({"outputs": [["bundles/fx-a.pack", pack.len(), "-"]]});
        std::fs::write(e.join("ENTRY.json"), serde_json::to_vec(&out).unwrap()).unwrap();
        let got = with_files(&b, |fs| parse(fs, &b)).unwrap();
        assert_eq!(got, want);
        let lists = with_files(&b, |fs| Ok::<_, String>((fs.list(&b).unwrap(), fs.list(&b.join("1")).unwrap(), fs.list(&b.join("1").join("deep")).unwrap()))).unwrap();
        assert_eq!(lists, (vec!["effect.d12".to_string()], vec![], vec!["z.d12".to_string()]));
        assert_eq!(read_file(&b.join("0").join("x.d12")).unwrap(), b"x-bytes");
        assert_eq!(read_file(&b.join("1").join("deep").join("z.d12")).unwrap(), b"zzz");
        assert!(read_file(&b.join("0").join("none.d12")).is_err());
        assert!(!root.join("bundlepacks1243").exists(), "nothing written beside the prepared folder");
        // a pack whose size the entry does not list: refused, no file to fall back to, nothing rewritten
        let out = serde_json::json!({"outputs": [["bundles/fx-a.pack", pack.len() + 1, "-"]]});
        let e2 = root.join("prepared").join("k@id").join("h2");
        let b2 = e2.join("bundles").join("fx-a");
        std::fs::create_dir_all(e2.join("bundles")).unwrap();
        std::fs::write(e2.join("bundles").join("fx-a.pack"), &pack).unwrap();
        std::fs::write(e2.join("ENTRY.json"), serde_json::to_vec(&out).unwrap()).unwrap();
        assert!(with_files(&b2, |fs| parse(fs, &b2)).is_err());
        assert_eq!(std::fs::read(e2.join("bundles").join("fx-a.pack")).unwrap(), pack);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn outside_a_prepared_entry_nothing_is_packed() {
        let root = tmp("plain");
        let b = root.join("pkg").join("fx-a");
        std::fs::create_dir_all(b.join("0")).unwrap();
        std::fs::write(b.join("effect.d12"), b"effect").unwrap();
        std::fs::write(b.join("0").join("x.d12"), b"x").unwrap();
        assert!(locate(&b).is_none());
        let r = with_files(&b, |fs| parse(fs, &b)).unwrap();
        assert_eq!(r.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A synthetic recorded record (AUTHORED bytes): D2ICE001, 3 frames at 60 fps, two DXBC blobs,
    /// material, physical word, then 3 samples whose bytes are their frame number.
    fn record_folder(root: &Path) -> (PathBuf, usize) {
        let d = root.join("rec");
        std::fs::create_dir_all(&d).unwrap();
        let mut b = b"D2ICE001".to_vec();
        b.extend(3u32.to_le_bytes());
        b.extend(60f32.to_le_bytes());
        for _ in 0..2 {
            b.extend(8u32.to_le_bytes());
            b.extend(b"DXBC0000");
        }
        b.extend([7u8; 112]);
        b.extend(1u32.to_le_bytes());
        let at = b.len();
        for f in 0..3u8 {
            b.extend([f + 1; super::super::SAMPLE]);
        }
        std::fs::write(d.join("mesh-preview.d12"), &b).unwrap();
        (d, at)
    }

    #[test]
    fn released_samples_read_back_the_same_frames() {
        let root = tmp("release");
        let (d, at) = record_folder(&root);
        let mut r = super::super::ParticleRecord::load(0, false, &d).unwrap();
        let before: Vec<_> = (0..3).map(|f| r.store.frame(f).unwrap().sample).collect();
        assert!(r.release_samples());
        assert_eq!(r.files["mesh-preview.d12"].len(), at, "prefix kept: shaders, material, physical");
        let l = r.store.released().expect("released");
        assert!(!l.loaded());
        let after: Vec<_> = (0..3).map(|f| r.store.frame(f).unwrap().sample).collect();
        assert_eq!(before, after);
        assert!(r.store.released().unwrap().loaded());
        assert!(!r.release_samples(), "nothing left to release");
        assert!(r.enabled(0));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A record loaded from an in-entry pack with heads only is the record loaded whole
    /// and released (same kept prefix, same frames read back from the pack on first use); a record
    /// with an atlas is read up to its first enabled frame, and whole when no frame is enabled.
    #[test]
    fn heads_only_pack_load_equals_whole_load_then_release() {
        let root = tmp("heads");
        let (d, at) = record_folder(&root);
        let bytes = std::fs::read(d.join("mesh-preview.d12")).unwrap();
        let e = root.join("prepared").join("k@id").join("h");
        let b = e.join("bundles").join("fx-a");
        let mut files = BTreeMap::new();
        files.insert("bundles/fx-a/0/mesh-preview.d12".to_string(), bytes.clone());
        files.insert("bundles/fx-a/0/textures.d12".to_string(), b"t".to_vec());
        files.insert("bundles/fx-a/1/mesh-preview.d12".to_string(), bytes.clone());
        files.insert("bundles/fx-a/1/atlas.d12".to_string(), vec![0u8; 32 + 36 * 3]);
        // records 2 and 3: frames 0 and 1 not enabled; frame 2 not enabled either in record 3
        let off = |frames: std::ops::Range<usize>| {
            let mut b = bytes.clone();
            for f in frames {
                b[at + f * super::super::SAMPLE + 304..at + f * super::super::SAMPLE + 308].fill(0);
            }
            b
        };
        files.insert("bundles/fx-a/2/mesh-preview.d12".to_string(), off(0..2));
        files.insert("bundles/fx-a/2/atlas.d12".to_string(), vec![0u8; 32 + 36 * 3]);
        files.insert("bundles/fx-a/3/mesh-preview.d12".to_string(), off(0..3));
        files.insert("bundles/fx-a/3/atlas.d12".to_string(), vec![0u8; 32 + 36 * 3]);
        let pack = entry_pack("bundles/fx-a", &files).unwrap();
        std::fs::create_dir_all(e.join("bundles")).unwrap();
        std::fs::write(e.join("bundles").join("fx-a.pack"), &pack).unwrap();
        std::fs::write(e.join("ENTRY.json"), serde_json::to_vec(&serde_json::json!({"outputs": [["bundles/fx-a.pack", pack.len(), "-"]]})).unwrap()).unwrap();
        let load = |heads: bool, folder: &str| with_files_heads(&b, heads, |fs| super::super::ParticleRecord::load_in(fs, 0, false, &b.join(folder))).unwrap();
        let mut whole = load(false, "0");
        let want: Vec<_> = (0..3).map(|f| whole.store.frame(f).unwrap().sample).collect();
        assert!(whole.release_samples());
        let unread = UNREAD.load(Ordering::Relaxed);
        let mut head = load(true, "0");
        assert!(UNREAD.load(Ordering::Relaxed) >= unread + (bytes.len() - at) as u64);
        assert_eq!(head.files["mesh-preview.d12"], whole.files["mesh-preview.d12"]);
        assert_eq!(head.files.keys().collect::<Vec<_>>(), whole.files.keys().collect::<Vec<_>>());
        assert_eq!((head.frames, head.vs.clone(), head.ps.clone(), head.material, head.physical), (whole.frames, whole.vs.clone(), whole.ps.clone(), whole.material, whole.physical));
        assert!(!head.store.released().expect("bodies unread").loaded());
        assert!(!head.release_samples(), "nothing held to release");
        assert_eq!((0..3).map(|f| head.store.frame(f).unwrap().sample).collect::<Vec<_>>(), want);
        // single-file reads use the offsets noted by the pack read (no index walk ran in this test)
        assert_eq!(read_file(&b.join("0").join("textures.d12")).unwrap(), b"t");
        assert_eq!(read_file(&b.join("1").join("mesh-preview.d12")).unwrap(), bytes);
        // an atlas record: read up to its first enabled frame, which the load takes from the pack read
        for (folder, first) in [("1", 0), ("2", 2)] {
            let unread = UNREAD.load(Ordering::Relaxed);
            let atlas = load(true, folder);
            assert!(UNREAD.load(Ordering::Relaxed) >= unread + ((2 - first) * super::super::SAMPLE) as u64);
            assert!(!atlas.store.released().expect("bodies unread").loaded());
            assert_eq!(atlas.files["mesh-preview.d12"].len(), at);
            assert_eq!(atlas.first_enabled(), Some(first));
            assert!(!atlas.store.released().unwrap().loaded(), "no read back for the first enabled frame");
            let mut whole = load(false, folder);
            assert_eq!(whole.first_enabled(), Some(first));
            assert!(whole.release_samples());
            assert_eq!(atlas.files["mesh-preview.d12"], whole.files["mesh-preview.d12"]);
            assert_eq!((0..3).map(|f| atlas.store.frame(f).unwrap().sample).collect::<Vec<_>>(), (0..3).map(|f| whole.store.frame(f).unwrap().sample).collect::<Vec<_>>());
        }
        // no enabled frame: the whole file, as before
        let never = load(true, "3");
        assert!(never.store.released().is_none());
        assert_eq!(never.files["mesh-preview.d12"].len(), bytes.len());
        assert_eq!(never.first_enabled(), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn released_samples_refuse_a_changed_file() {
        let root = tmp("release-changed");
        let (d, _) = record_folder(&root);
        let mut r = super::super::ParticleRecord::load(0, false, &d).unwrap();
        assert!(r.release_samples());
        std::fs::write(d.join("mesh-preview.d12"), b"D2ICE001 shorter").unwrap();
        let e = r.store.frame(0).unwrap_err().to_string();
        assert!(e.contains("layout changed"), "{e}");
        assert!(!r.enabled(0));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shared_store_is_not_released() {
        let root = tmp("release-shared");
        let (d, _) = record_folder(&root);
        let mut r = super::super::ParticleRecord::load(0, false, &d).unwrap();
        let keep = r.store.clone();
        assert!(!r.release_samples());
        assert!(keep.released().is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn file_stamp_covers_loose_packed_and_missing() {
        let root_loose = tmp("file-stamp-loose");
        let (_, b_loose) = entry(&root_loose);
        let loose_path = b_loose.join("0").join("x.d12");
        assert!(matches!(file_stamp(&loose_path), Some(FileStamp::Loose { len: 7, .. })));
        assert!(file_stamp(&b_loose.join("0").join("absent.d12")).is_none());

        let root_packed = tmp("file-stamp-packed");
        let (e_packed, b_packed) = entry(&root_packed);
        let mut files = BTreeMap::new();
        files.insert("bundles/fx-a/effect.d12".to_owned(), b"effect".to_vec());
        files.insert("bundles/fx-a/0/x.d12".to_owned(), b"x-bytes".to_vec());
        let packed_bytes = entry_pack("bundles/fx-a", &files).unwrap();
        let pack_path = e_packed.join("bundles").join("fx-a.pack");
        std::fs::remove_dir_all(&b_packed).unwrap();
        std::fs::write(&pack_path, &packed_bytes).unwrap();
        let out = serde_json::json!({"outputs": [["bundles/fx-a.pack", packed_bytes.len(), "-"]]});
        std::fs::write(e_packed.join("ENTRY.json"), serde_json::to_vec(&out).unwrap()).unwrap();

        let packed_member = b_packed.join("0").join("x.d12");
        let stamp1 = file_stamp(&packed_member);
        assert!(matches!(stamp1, Some(FileStamp::Packed { entry_len: 7, .. })));
        assert!(file_stamp(&b_packed.join("0").join("absent.d12")).is_none());

        std::fs::remove_file(&pack_path).unwrap();
        assert!(file_stamp(&packed_member).is_none());
        let _ = std::fs::remove_dir_all(&root_loose);
        let _ = std::fs::remove_dir_all(&root_packed);
    }
}
