//! Immutable shared `Arc` resource cache for decoded classic Diablo II 2D assets
//! (`Palette`, `Pl2`, `PalShift`, `Dt1`, `Dc6`, `Dcc`, `Cof`).

use crate::cof::Cof;
use crate::dc6::Dc6;
use crate::dcc::Dcc;
use crate::dt1::{Ds1Room, Dt1};
use crate::palette::{PalShift, Palette, Pl2};
use crate::{LegacyError, Result};
use d2r_assets::gamefiles::GameFiles;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

/// Snapshot of cache hit/miss counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
}

/// Thread-safe immutable cache ensuring every decoded classic 2D asset is parsed once
/// and shared via `Arc` across all renderer instances and actors.
#[derive(Default)]
pub struct LegacyAssetCache {
    palettes: RwLock<HashMap<String, Arc<Palette>>>,
    pl2s: RwLock<HashMap<String, Arc<Pl2>>>,
    palshifts: RwLock<HashMap<String, Arc<PalShift>>>,
    dt1s: RwLock<HashMap<String, Arc<Dt1>>>,
    ds1s: RwLock<HashMap<String, Arc<Ds1Room>>>,
    dc6s: RwLock<HashMap<String, Arc<Dc6>>>,
    dccs: RwLock<HashMap<String, Arc<Dcc>>>,
    cofs: RwLock<HashMap<String, Arc<Cof>>>,
    missing: RwLock<HashSet<String>>,
    hits: AtomicU64,
    misses: AtomicU64,
}

impl LegacyAssetCache {
    /// Creates an empty shared asset cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns cumulative hit/miss statistics across all asset kinds.
    pub fn stats(&self) -> CacheStats {
        CacheStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
        }
    }

    fn normalize_key(path: &str) -> String {
        path.replace('\\', "/").to_ascii_lowercase()
    }

    fn load_or_decode<T, F>(
        &self,
        map: &RwLock<HashMap<String, Arc<T>>>,
        gamefiles: &GameFiles,
        path: &str,
        decode: F,
    ) -> Result<Arc<T>>
    where
        F: FnOnce(&[u8]) -> Result<T>,
    {
        let key = Self::normalize_key(path);
        if let Some(existing) = map.read().unwrap().get(&key).cloned() {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(existing);
        }
        self.misses.fetch_add(1, Ordering::Relaxed);
        let bytes = gamefiles.read(&key).map_err(|e| LegacyError::AssetLoad {
            path: key.clone(),
            detail: e.0,
        })?;
        let parsed = Arc::new(decode(&bytes)?);
        let mut guard = map.write().unwrap();
        Ok(Arc::clone(guard.entry(key).or_insert(parsed)))
    }

    pub fn load_palette(&self, gamefiles: &GameFiles, path: &str) -> Result<Arc<Palette>> {
        self.load_or_decode(&self.palettes, gamefiles, path, Palette::parse_dat)
    }

    pub fn load_pl2(&self, gamefiles: &GameFiles, path: &str) -> Result<Arc<Pl2>> {
        self.load_or_decode(&self.pl2s, gamefiles, path, Pl2::parse)
    }

    pub fn load_palshift(&self, gamefiles: &GameFiles, path: &str) -> Result<Arc<PalShift>> {
        self.load_or_decode(&self.palshifts, gamefiles, path, PalShift::parse)
    }

    pub fn load_dt1(&self, gamefiles: &GameFiles, path: &str) -> Result<Arc<Dt1>> {
        self.load_or_decode(&self.dt1s, gamefiles, path, Dt1::parse)
    }

    pub fn load_ds1(&self, gamefiles: &GameFiles, path: &str) -> Result<Arc<Ds1Room>> {
        self.load_or_decode(&self.ds1s, gamefiles, path, Ds1Room::parse)
    }

    /// Returns `true` if `path` was previously recorded as absent in CASC.
    pub fn is_known_missing(&self, path: &str) -> bool {
        let key = Self::normalize_key(path);
        self.missing.read().unwrap().contains(&key)
    }

    /// Records `path` as absent so repeated optional probes skip CASC lookups.
    pub fn mark_missing(&self, path: &str) {
        let key = Self::normalize_key(path);
        self.missing.write().unwrap().insert(key);
    }

    pub fn load_dc6(&self, gamefiles: &GameFiles, path: &str) -> Result<Arc<Dc6>> {
        self.load_or_decode(&self.dc6s, gamefiles, path, Dc6::parse)
    }

    pub fn load_dcc(&self, gamefiles: &GameFiles, path: &str) -> Result<Arc<Dcc>> {
        self.load_or_decode(&self.dccs, gamefiles, path, Dcc::parse)
    }

    pub fn load_cof(&self, gamefiles: &GameFiles, path: &str) -> Result<Arc<Cof>> {
        self.load_or_decode(&self.cofs, gamefiles, path, Cof::parse)
    }

    /// Inserts a pre-decoded [`Palette`] under `key` (returning the shared `Arc`).
    pub fn insert_palette(&self, key: &str, value: Palette) -> Arc<Palette> {
        let norm = Self::normalize_key(key);
        let mut guard = self.palettes.write().unwrap();
        Arc::clone(guard.entry(norm).or_insert_with(|| Arc::new(value)))
    }

    /// Inserts a pre-decoded [`Pl2`] under `key`.
    pub fn insert_pl2(&self, key: &str, value: Pl2) -> Arc<Pl2> {
        let norm = Self::normalize_key(key);
        let mut guard = self.pl2s.write().unwrap();
        Arc::clone(guard.entry(norm).or_insert_with(|| Arc::new(value)))
    }

    /// Inserts a pre-decoded [`Dt1`] under `key`.
    pub fn insert_dt1(&self, key: &str, value: Dt1) -> Arc<Dt1> {
        let norm = Self::normalize_key(key);
        let mut guard = self.dt1s.write().unwrap();
        Arc::clone(guard.entry(norm).or_insert_with(|| Arc::new(value)))
    }

    /// Inserts a pre-decoded [`Dc6`] under `key`.
    pub fn insert_dc6(&self, key: &str, value: Dc6) -> Arc<Dc6> {
        let norm = Self::normalize_key(key);
        let mut guard = self.dc6s.write().unwrap();
        Arc::clone(guard.entry(norm).or_insert_with(|| Arc::new(value)))
    }

    /// Inserts a pre-decoded [`Dcc`] under `key`.
    pub fn insert_dcc(&self, key: &str, value: Dcc) -> Arc<Dcc> {
        let norm = Self::normalize_key(key);
        let mut guard = self.dccs.write().unwrap();
        Arc::clone(guard.entry(norm).or_insert_with(|| Arc::new(value)))
    }

    /// Inserts a pre-decoded [`Cof`] under `key`.
    pub fn insert_cof(&self, key: &str, value: Cof) -> Arc<Cof> {
        let norm = Self::normalize_key(key);
        let mut guard = self.cofs.write().unwrap();
        Arc::clone(guard.entry(norm).or_insert_with(|| Arc::new(value)))
    }

    pub fn get_palette(&self, key: &str) -> Option<Arc<Palette>> {
        let hit = self.palettes.read().unwrap().get(&Self::normalize_key(key)).cloned();
        if hit.is_some() {
            self.hits.fetch_add(1, Ordering::Relaxed);
        }
        hit
    }

    pub fn get_pl2(&self, key: &str) -> Option<Arc<Pl2>> {
        let hit = self.pl2s.read().unwrap().get(&Self::normalize_key(key)).cloned();
        if hit.is_some() {
            self.hits.fetch_add(1, Ordering::Relaxed);
        }
        hit
    }

    pub fn get_dt1(&self, key: &str) -> Option<Arc<Dt1>> {
        let hit = self.dt1s.read().unwrap().get(&Self::normalize_key(key)).cloned();
        if hit.is_some() {
            self.hits.fetch_add(1, Ordering::Relaxed);
        }
        hit
    }

    pub fn get_dc6(&self, key: &str) -> Option<Arc<Dc6>> {
        let hit = self.dc6s.read().unwrap().get(&Self::normalize_key(key)).cloned();
        if hit.is_some() {
            self.hits.fetch_add(1, Ordering::Relaxed);
        }
        hit
    }

    pub fn get_dcc(&self, key: &str) -> Option<Arc<Dcc>> {
        let hit = self.dccs.read().unwrap().get(&Self::normalize_key(key)).cloned();
        if hit.is_some() {
            self.hits.fetch_add(1, Ordering::Relaxed);
        }
        hit
    }

    pub fn get_cof(&self, key: &str) -> Option<Arc<Cof>> {
        let hit = self.cofs.read().unwrap().get(&Self::normalize_key(key)).cloned();
        if hit.is_some() {
            self.hits.fetch_add(1, Ordering::Relaxed);
        }
        hit
    }
}
