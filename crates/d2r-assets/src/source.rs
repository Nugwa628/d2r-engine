//! Immutable original-byte handles. SHA256 identifies exact bytes, not semantic equality.
use crate::{Error, Result, require};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

/// Prefix of an [`AssetBytes::identity_hex`] that is a game file content key.
pub const IDENTITY_CKEY_PREFIX: &str = "ckey:";

#[derive(Clone, Debug)]
pub struct AssetBytes {
    original_path: Arc<str>,
    bytes: Arc<[u8]>,
    /// Computed on the first
    /// [`Self::sha256`] or [`Self::sha256_hex`], once for this handle and its clones; a read whose
    /// identity nobody asks for is never hashed.
    sha256: Arc<OnceLock<[u8; 32]>>,
    /// Raw CASC or loose overlay identity, omitted after hook processing.
    content_key: Option<[u8; 16]>,
}
impl AssetBytes {
    pub fn new(path: impl Into<Arc<str>>, bytes: impl Into<Arc<[u8]>>) -> Self {
        Self {
            original_path: path.into(),
            bytes: bytes.into(),
            sha256: Arc::new(OnceLock::new()),
            content_key: None,
        }
    }
    /// Attach the raw key from [`crate::gamefiles::GameFiles::content_key_bytes`].
    pub fn with_content_key(mut self, key: [u8; 16]) -> Self {
        self.content_key = Some(key);
        self
    }
    /// Content key of the original bytes when available.
    pub fn content_key(&self) -> Option<[u8; 16]> {
        self.content_key
    }
    /// deps 1209 lh-srcid: a source identity for receipts and provenance without hashing the
    /// bytes when the storage key is known: `ckey:<32 hex>` for game-storage bytes, else the
    /// SHA-256 hex (64 digits, lazy and memoised as [`Self::sha256`]). The two forms never collide.
    /// Not a SHA-256 for game-storage bytes: callers that need SHA-256 use [`Self::sha256_hex`].
    pub fn identity_hex(&self) -> String {
        match self.content_key {
            Some(k) => {
                let mut s = String::with_capacity(5 + 32);
                s.push_str(IDENTITY_CKEY_PREFIX);
                s.extend(k.iter().map(|v| format!("{v:02x}")));
                s
            }
            None => self.sha256_hex(),
        }
    }
    pub fn sha256_hex(&self) -> String {
        self.sha256().iter().map(|v| format!("{v:02x}")).collect()
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn shared_bytes(&self) -> Arc<[u8]> {
        Arc::clone(&self.bytes)
    }
    pub fn sha256(&self) -> [u8; 32] {
        *self.sha256.get_or_init(|| Sha256::digest(&self.bytes).into())
    }
    /// The SHA-256 if this handle or a clone already computed it (never hashes; for checks that a
    /// path does not hash).
    pub fn sha256_if_computed(&self) -> Option<[u8; 32]> {
        self.sha256.get().copied()
    }
    pub fn original_path(&self) -> &str {
        &self.original_path
    }
}
pub trait AssetSource {
    fn read(&mut self, original_path: &str) -> Result<AssetBytes>;
    /// Present only when reads are served by this specific installed-game session.
    fn game_files_session(&self) -> Option<&'static crate::gamefiles::GameFiles> { None }
}

pub fn resource_path(name: &str) -> Result<PathBuf> {
    let normalized = name.replace('\\', "/");
    let name = normalized.strip_prefix("data:").unwrap_or(&normalized);
    require(
        name.starts_with("data/") && !name.contains(':') && !name.contains('\0'),
        "Original resource must be under data/",
    )?;
    require(
        name.split('/')
            .all(|p| !p.is_empty() && p != "." && p != ".."),
        "Unsafe original resource path",
    )?;
    Ok(PathBuf::from(name))
}
pub struct ExtractedFolder {
    root: PathBuf,
    pub max_bytes: u64,
}
impl ExtractedFolder {
    pub fn new(root: impl AsRef<Path>) -> Result<Self> {
        // arrow GameFiles: while active, the game storage is the only source of
        // original files; every extraction root reads through its mirror.
        if let Some(g) = crate::gamefiles::active() {
            return Ok(Self { root: g.mirror().to_path_buf(), max_bytes: 512 * 1024 * 1024 });
        }
        let root = root
            .as_ref()
            .canonicalize()
            .map_err(|e| Error(e.to_string()))?;
        require(root.is_dir(), "Extracted source root is not a directory")?;
        Ok(Self {
            root,
            max_bytes: 512 * 1024 * 1024,
        })
    }
}
impl AssetSource for ExtractedFolder {
    fn game_files_session(&self) -> Option<&'static crate::gamefiles::GameFiles> {
        crate::gamefiles::active()
    }
    fn read(&mut self, name: &str) -> Result<AssetBytes> {
        require(
            self.max_bytes <= 512 * 1024 * 1024,
            "Original resource configured limit exceeds 512MiB",
        )?;
        if let Some(g) = crate::gamefiles::active() {
            let relative = match g.overlay(name) {
                Some((path, _)) => PathBuf::from(path),
                None => resource_path(name)?,
            };
            let rel = relative.to_string_lossy();
            let raw = g.read_io_unhooked(&rel).map_err(|e| Error(e.to_string()))?;
            let (data, modified) = crate::mod_hooks::apply_global_asset_hooks(&rel, raw);
            require(data.len() as u64 <= self.max_bytes, "Original resource exceeds byte limit")?;
            let a = AssetBytes::new(rel.replace('\\', "/"), data);
            return Ok(if modified {
                a
            } else {
                match g.raw_key(&rel, Some(a.bytes())).filter(|k| *k != [0; 16]) {
                    Some(k) => a.with_content_key(k),
                    None => a,
                }
            });
        }
        let relative = resource_path(name)?;
        let path = self
            .root
            .join(&relative)
            .canonicalize()
            .map_err(|e| Error(format!("{}: {e}", relative.display())))?;
        require(
            path.starts_with(&self.root),
            "Original resource resolves outside root",
        )?;
        let size = path.metadata().map_err(|e| Error(e.to_string()))?.len();
        require(
            size <= self.max_bytes,
            "Original resource exceeds byte limit",
        )?;
        let file = std::fs::File::open(path).map_err(|e| Error(e.to_string()))?;
        let mut data = Vec::new();
        file.take(self.max_bytes + 1)
            .read_to_end(&mut data)
            .map_err(|e| Error(e.to_string()))?;
        require(
            data.len() as u64 <= self.max_bytes,
            "Original resource grew beyond byte limit",
        )?;
        let norm_rel = relative.to_string_lossy().replace('\\', "/");
        let (data, _) = crate::mod_hooks::apply_global_asset_hooks(&norm_rel, data);
        Ok(AssetBytes::new(norm_rel, data))
    }
}

#[cfg(test)]
mod lazy_sha_tests {
    use super::*;

    /// The digest is not computed until asked, equals SHA-256 of the
    /// bytes, and is computed once for a handle and the clones made before or after.
    #[test]
    fn asset_sha256_is_computed_on_first_use() {
        let a = AssetBytes::new("data/t.bin", vec![1u8, 2, 3]);
        let early = a.clone();
        assert!(a.sha256.get().is_none(), "not hashed at construction");
        let want: [u8; 32] = Sha256::digest([1u8, 2, 3]).into();
        assert_eq!(a.sha256(), want);
        assert_eq!(early.sha256.get().copied(), Some(want), "shared with an earlier clone");
        assert_eq!(a.clone().sha256_hex(), want.iter().map(|v| format!("{v:02x}")).collect::<String>());
    }

    /// deps 1209 lh-srcid (CPU test): bytes with a storage content key give the key as their
    /// identity without hashing; the SHA-256 stays available on demand and equals a direct digest.
    #[test]
    fn content_key_identity_does_not_hash() {
        let key = [0xabu8; 16];
        let a = AssetBytes::new("data/t.bin", vec![4u8, 5, 6]).with_content_key(key);
        assert!(a.sha256.get().is_none(), "not hashed at construction");
        assert_eq!(a.content_key(), Some(key));
        assert_eq!(a.identity_hex(), format!("{IDENTITY_CKEY_PREFIX}{}", "ab".repeat(16)));
        assert!(a.sha256.get().is_none(), "identity_hex of a keyed handle does not hash");
        assert_eq!(a.sha256_if_computed(), None);
        let clone = a.clone();
        assert_eq!(clone.content_key(), Some(key), "clones keep the key");
        let want: [u8; 32] = Sha256::digest([4u8, 5, 6]).into();
        assert_eq!(a.sha256(), want, "lazy SHA-256 equals a direct digest");
        assert_eq!(clone.sha256.get().copied(), Some(want));
    }

    /// deps 1209 lh-srcid (CPU test): without a key the identity is the SHA-256 hex (64 digits),
    /// computed once, so it never equals a `ckey:` identity.
    #[test]
    fn identity_without_key_is_sha256_hex() {
        let a = AssetBytes::new("data/t.bin", vec![7u8; 33]);
        assert_eq!(a.content_key(), None);
        let id = a.identity_hex();
        assert_eq!(id.len(), 64);
        assert!(!id.starts_with(IDENTITY_CKEY_PREFIX));
        assert_eq!(id, a.sha256_hex());
        let want: [u8; 32] = Sha256::digest([7u8; 33]).into();
        assert_eq!(a.sha256.get().copied(), Some(want));
    }
}
