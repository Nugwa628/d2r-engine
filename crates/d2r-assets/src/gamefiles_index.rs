//! prep B12 W3b: the GameFiles storage index (every `data/...` path with its CASC content
//! key and size) cached on disk next to the mirror, so a start does not enumerate the storage.
//!
//! The key is the installed build identity: the bytes of `<game>/.build.info` (names the active
//! build and CDN configuration; a patch rewrites it), the name, size and modification time of
//! every `<game>/Data/data/*.idx` storage index (an install, repair or download rewrites them)
//! plus the catalogue schema (casc-reader-switch: v3, the casc-reader catalogue, which lists joined files as
//! available). A key that does not match, a missing or damaged
//! file: the storage is enumerated as before and the cache rewritten. The runtime never refuses
//! to start over this cache.
//!
//! loadhash: the SHA-256 of the body (14 MB, 7 to 10 ms per start) is still written but no longer
//! checked on load; [`build_key`] already ties the file to the installed build. A load checks the structure
//! instead: magic, key, a row count that fits the body (at least 26 bytes per row), UTF-8 paths in strictly
//! increasing order (as [`encode`] writes them, so no duplicates), the exact end. A damaged file fails parsing
//! cleanly and is rebuilt. A damaged key or size that survives these checks is caught by the reads: GameFiles
//! compares every read's size and content key with the row (`catalogue_mismatch`) and fails the read.
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"D2GFIX01";
/// File name of the cache in the mirror folder.
pub const FILE: &str = "storage-index1130.bin";

pub type Index = HashMap<String, ([u8; 16], u64)>;

/// Build identity of the installed game at `game`; `None` when the
/// `.build.info` cannot be read (no cache then).
pub fn build_key(game: &Path) -> Option<[u8; 32]> {
    let mut h = Sha256::new();
    h.update(b"gamefiles-index1130 casc-reader catalogue v3\0");
    h.update(std::fs::read(game.join(".build.info")).ok()?);
    let mut idx: Vec<(String, u64, u128)> = std::fs::read_dir(game.join("Data").join("data"))
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.to_ascii_lowercase().ends_with(".idx") {
                return None;
            }
            let m = e.metadata().ok()?;
            let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
            Some((name, m.len(), t))
        })
        .collect();
    if idx.is_empty() {
        return None;
    }
    idx.sort();
    for (n, s, t) in idx {
        h.update(format!("{n}\t{s}\t{t}\n").as_bytes());
    }
    Some(h.finalize().into())
}

/// The cached index for `key`, or why it is not used.
pub fn load(mirror: &Path, key: &[u8; 32]) -> Result<Index, String> {
    let b = std::fs::read(mirror.join(FILE)).map_err(|e| format!("absent ({e})"))?;
    parse(&b, key)
}

/// The next `n` bytes of `b` at `*p` (bounds-checked), advancing `*p`.
fn take<'a>(b: &'a [u8], p: &mut usize, n: usize) -> Result<&'a [u8], String> {
    let s = p.checked_add(n).and_then(|end| b.get(*p..end)).ok_or("truncated")?;
    *p += n;
    Ok(s)
}

fn parse(b: &[u8], key: &[u8; 32]) -> Result<Index, String> {
    let mut p = 0usize;
    let mut take = |n: usize| take(b, &mut p, n);
    if take(8)? != MAGIC {
        return Err("not an index file".into());
    }
    if take(32)? != key {
        return Err("installed build changed".into());
    }
    let n = u32::from_le_bytes(take(4)?.try_into().unwrap()) as usize;
    // loadhash: the body digest is skipped (see the module notes); the structure below is checked instead.
    let _digest = take(32)?;
    let body_start = 8 + 32 + 4 + 32;
    // Every row holds at least a 2-byte length, a 16-byte key and an 8-byte size: a count beyond that is damage,
    // refused before the map is sized from it.
    if n > (b.len() - body_start) / ROW_MIN {
        return Err("damaged (row count)".into());
    }
    let mut index = HashMap::with_capacity(n);
    let mut prev: Option<&str> = None;
    for _ in 0..n {
        let len = u16::from_le_bytes(take(2)?.try_into().unwrap()) as usize;
        let path = std::str::from_utf8(take(len)?).map_err(|_| "path not UTF-8")?;
        if prev.is_some_and(|q| q >= path) {
            return Err("damaged (path order)".into());
        }
        prev = Some(path);
        let ckey: [u8; 16] = take(16)?.try_into().unwrap();
        let size = u64::from_le_bytes(take(8)?.try_into().unwrap());
        index.insert(path.to_owned(), (ckey, size));
    }
    if p != b.len() {
        return Err("trailing bytes".into());
    }
    Ok(index)
}

/// The smallest encoded row: path length (2), content key (16), size (8).
const ROW_MIN: usize = 2 + 16 + 8;

fn encode(index: &Index, key: &[u8; 32]) -> Vec<u8> {
    let mut rows: Vec<(&String, &([u8; 16], u64))> = index.iter().collect();
    rows.sort_by(|a, b| a.0.cmp(b.0));
    let mut body = Vec::with_capacity(rows.len() * 64);
    for (path, (ckey, size)) in rows {
        let p = path.as_bytes();
        body.extend((p.len().min(u16::MAX as usize) as u16).to_le_bytes());
        body.extend(&p[..p.len().min(u16::MAX as usize)]);
        body.extend(ckey);
        body.extend(size.to_le_bytes());
    }
    let mut out = Vec::with_capacity(body.len() + 76);
    out.extend(MAGIC);
    out.extend(key);
    out.extend((index.len() as u32).to_le_bytes());
    out.extend(Sha256::digest(&body));
    out.extend(body);
    out
}

/// Writes the index for `key` (temporary file + rename). Errors are returned for one console
/// line; the caller goes on.
pub fn store(mirror: &Path, key: &[u8; 32], index: &Index) -> Result<PathBuf, String> {
    std::fs::create_dir_all(mirror).map_err(|e| e.to_string())?;
    let path = mirror.join(FILE);
    let tmp = mirror.join(format!("{FILE}.{}.part~", std::process::id()));
    std::fs::write(&tmp, encode(index, key)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Index {
        let mut i = Index::new();
        i.insert("data/global/excel/levels.txt".into(), ([7; 16], 1234));
        i.insert("data/hd/env/model/a.model".into(), ([9; 16], u64::MAX));
        i
    }

    #[test]
    fn index_round_trips_and_misses_on_another_build_or_damage() {
        let dir = std::env::temp_dir().join(format!("gfidx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (k1, k2) = ([1u8; 32], [2u8; 32]);
        assert!(load(&dir, &k1).is_err(), "absent misses");
        store(&dir, &k1, &sample()).unwrap();
        assert_eq!(load(&dir, &k1).unwrap(), sample());
        assert_eq!(load(&dir, &k2).unwrap_err(), "installed build changed");
        let good = std::fs::read(dir.join(FILE)).unwrap();
        // loadhash: the body digest is not checked; a changed size byte of the last row loads (the read of that
        // file then fails its size check in GameFiles), a changed digest byte loads unchanged rows.
        let mut b = good.clone();
        let last = b.len() - 1;
        b[last] ^= 1;
        std::fs::write(dir.join(FILE), &b).unwrap();
        assert_eq!(load(&dir, &k1).unwrap()["data/hd/env/model/a.model"].1, u64::MAX ^ (1 << 56));
        let mut b = good.clone();
        b[8 + 32 + 4] ^= 1;
        std::fs::write(dir.join(FILE), &b).unwrap();
        assert_eq!(load(&dir, &k1).unwrap(), sample());
        std::fs::write(dir.join(FILE), &b[..20]).unwrap();
        assert!(load(&dir, &k1).is_err());
        // Rewritten after a miss.
        store(&dir, &k1, &sample()).unwrap();
        assert_eq!(load(&dir, &k1).unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// loadhash: without the body digest a damaged file still fails parsing cleanly (it is then rebuilt): a
    /// huge row count, a row count beyond the body, a path length beyond the end, a non-UTF-8 path, rows out of
    /// order or duplicated, trailing bytes, every truncation; every single-byte change ends with Ok or Err, no panic.
    #[test]
    fn damaged_index_fails_parsing_without_the_digest() {
        let k = [5u8; 32];
        let mut many = Index::new();
        for i in 0..50u64 {
            many.insert(format!("data/global/file{i:03}.bin"), ([i as u8; 16], i * 1000));
        }
        let good = encode(&many, &k);
        assert_eq!(parse(&good, &k).unwrap(), many);
        let count_at = 8 + 32;
        let body = 8 + 32 + 4 + 32;
        let with = |f: &dyn Fn(&mut Vec<u8>)| {
            let mut b = good.clone();
            f(&mut b);
            parse(&b, &k)
        };
        assert!(with(&|b| b[count_at..count_at + 4].copy_from_slice(&u32::MAX.to_le_bytes())).unwrap_err().contains("row count"));
        assert!(with(&|b| b[count_at..count_at + 4].copy_from_slice(&51u32.to_le_bytes())).is_err(), "one row too many");
        assert!(with(&|b| b[count_at..count_at + 4].copy_from_slice(&49u32.to_le_bytes())).unwrap_err().contains("trailing"));
        assert!(with(&|b| b[body..body + 2].copy_from_slice(&u16::MAX.to_le_bytes())).is_err(), "path past the end");
        assert!(with(&|b| b[body + 2] = 0xff).unwrap_err().contains("UTF-8"));
        // the second row's path made equal to, then smaller than, the first row's
        let row = 2 + "data/global/file000.bin".len() + 16 + 8;
        let second = body + row + 2;
        assert!(with(&|b| b[second + 18] = b'0').unwrap_err().contains("order"), "duplicate path");
        assert!(with(&|b| b[second + 5] = b'A').unwrap_err().contains("order"), "descending paths");
        assert!(with(&|b| b.push(0)).unwrap_err().contains("trailing"));
        for len in 0..good.len() {
            assert!(parse(&good[..len], &k).is_err(), "truncated to {len}");
        }
        for at in 0..good.len() {
            for x in [0x01u8, 0x80, 0xff] {
                let mut b = good.clone();
                b[at] ^= x;
                let _ = parse(&b, &k);
            }
        }
    }

    #[test]
    fn build_key_follows_build_info_and_storage_indices() {
        let g = std::env::temp_dir().join(format!("gfidx-game-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&g);
        std::fs::create_dir_all(g.join("Data/data")).unwrap();
        assert!(build_key(&g).is_none(), "no .build.info: no cache");
        std::fs::write(g.join(".build.info"), b"Branch!STRING:0|Build Key!HEX:16\nus|aaaa\n").unwrap();
        assert!(build_key(&g).is_none(), "no storage index: no cache");
        std::fs::write(g.join("Data/data/0000000011.idx"), b"x").unwrap();
        let a = build_key(&g).unwrap();
        assert_eq!(a, build_key(&g).unwrap());
        std::fs::write(g.join(".build.info"), b"Branch!STRING:0|Build Key!HEX:16\nus|bbbb\n").unwrap();
        let b = build_key(&g).unwrap();
        assert_ne!(a, b, "a patch rewrites .build.info");
        std::fs::write(g.join("Data/data/0000000011.idx"), b"xy").unwrap();
        assert_ne!(b, build_key(&g).unwrap(), "an index rewrite changes the key");
        let _ = std::fs::remove_dir_all(&g);
    }
}

pub(crate) struct OverlayFile {
    root: std::sync::Arc<Path>,
    path: PathBuf,
}

impl OverlayFile {
    pub(crate) fn checked_path(&self) -> std::io::Result<PathBuf> {
        let path = self.path.canonicalize()?;
        if !path.starts_with(&self.root) {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "asset outside overlay root"));
        }
        Ok(path)
    }

    pub(crate) fn read(&self) -> std::io::Result<Vec<u8>> {
        std::fs::read(self.checked_path()?)
    }

    pub(crate) fn key(name: &str, bytes: &[u8]) -> [u8; 16] {
        let mut hash = Sha256::new();
        hash.update(b"d2r-assets/overlay/v1\0");
        hash.update(name.as_bytes());
        hash.update([0]);
        hash.update(bytes);
        hash.finalize()[..16].try_into().unwrap()
    }
}

pub(crate) type OverlayIndex = std::collections::BTreeMap<String, OverlayFile>;

pub(crate) fn overlay_index(roots: &[d2_mod::ResolvedAssetOverlay]) -> crate::Result<OverlayIndex> {
    let mut files = OverlayIndex::new();
    let mut ordered: Vec<_> = roots.iter().collect();
    ordered.sort_by_key(|r| (r.priority, r.mod_order, r.declaration_order));
    for overlay in ordered {
        let prefix = if overlay.virtual_prefix.is_empty() {
            String::new()
        } else {
            d2_mod::normalize_virtual_asset_path(&overlay.virtual_prefix).map_err(|e| crate::Error(e.to_string()))?
        };
        let error = |e: &dyn std::fmt::Display| crate::Error(format!("asset overlay {}: {e}", overlay.dir.display()));
        let root: std::sync::Arc<Path> = overlay.dir.canonicalize().map_err(|e| error(&e))?.into();
        let start = root.to_path_buf();
        let mut walk = OverlayWalk { root, prefix, ancestors: Vec::new(), found: OverlayIndex::new() };
        walk.dir(&start, "").map_err(|e| error(&e.0))?;
        // Later roots override earlier ones; only names inside one root must be unique.
        files.extend(walk.found);
    }
    Ok(files)
}

struct OverlayWalk {
    root: std::sync::Arc<Path>,
    prefix: String,
    ancestors: Vec<PathBuf>,
    found: OverlayIndex,
}

impl OverlayWalk {
    /// Follows symlinks that stay inside the root; an escaping link, a link cycle or a repeated normalized name is an error.
    fn dir(&mut self, dir: &Path, relative: &str) -> crate::Result<()> {
        let canonical = self.contained(dir)?;
        if self.ancestors.contains(&canonical) {
            return Err(crate::Error(format!("{} is a directory symlink cycle", dir.display())));
        }
        self.ancestors.push(canonical);
        let io_error = |e: std::io::Error| crate::Error(format!("{}: {e}", dir.display()));
        let mut entries = std::fs::read_dir(dir).map_err(io_error)?.collect::<std::io::Result<Vec<_>>>().map_err(io_error)?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let name = entry.file_name().into_string().map_err(|_| crate::Error(format!("invalid UTF-8 asset path {}", path.display())))?;
            let relative = if relative.is_empty() { name } else { format!("{relative}/{name}") };
            let kind = std::fs::metadata(&path).map_err(|e| crate::Error(format!("{}: {e}", path.display())))?;
            if kind.is_dir() {
                self.dir(&path, &relative)?;
            } else if kind.is_file() {
                self.contained(&path)?;
                let name = d2_mod::normalize_virtual_asset_path(&format!("{}/{relative}", self.prefix)).map_err(|e| crate::Error(e.to_string()))?;
                let file = OverlayFile { root: self.root.clone(), path };
                if let Some(first) = self.found.insert(name.clone(), file) {
                    return Err(crate::Error(format!("{name} is ambiguous: {} and {}", first.path.display(), self.found[&name].path.display())));
                }
            }
        }
        self.ancestors.pop();
        Ok(())
    }

    fn contained(&self, path: &Path) -> crate::Result<PathBuf> {
        let canonical = path.canonicalize().map_err(|e| crate::Error(format!("{}: {e}", path.display())))?;
        if !canonical.starts_with(&self.root) {
            return Err(crate::Error(format!("{} outside overlay root", path.display())));
        }
        Ok(canonical)
    }
}
