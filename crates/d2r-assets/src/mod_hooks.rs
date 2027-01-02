//! Integration seam between [`crate::gamefiles`] / [`crate::source`] and [`d2_mod::HookRegistry`].
//!
//! When no hooks are registered, [`apply_global_asset_hooks`] short-circuits via a single relaxed
//! atomic check with zero allocations. When mods hook `asset.read_raw`, `table.parse_tsv`, or
//! `asset.parse_json`, loaded bytes pass through the cooperative hook chain in deterministic order
//! while a thread-local re-entrancy guard prevents recursive loops when a callback calls
//! `read_asset`.

use std::cell::Cell;

use d2_mod::{
    AssetParseJson, AssetParseJsonPayload, AssetReadRaw, AssetReadRawPayload, AssetReader,
    HookPoint, HookRegistry, TableParseTsv, TableParseTsvPayload, TsvTable,
};

use crate::{Error, Result};

thread_local! {
    static IN_ASSET_HOOK: Cell<bool> = const { Cell::new(false) };
}

/// Do not enter a table snapshot recursively from its own asset callback.
pub(crate) fn inside_asset_hook() -> bool {
    IN_ASSET_HOOK.with(Cell::get)
}

struct ReentrancyGuard;

impl ReentrancyGuard {
    fn enter() -> Option<Self> {
        IN_ASSET_HOOK.with(|flag| {
            if flag.get() {
                None
            } else {
                flag.set(true);
                Some(Self)
            }
        })
    }
}

impl Drop for ReentrancyGuard {
    fn drop(&mut self) {
        IN_ASSET_HOOK.with(|flag| flag.set(false));
    }
}

pub(crate) fn has_asset_hooks(path: &str) -> bool {
    if !d2_mod::has_global_hooks() {
        return false;
    }
    let hooks = d2_mod::global_hooks();
    let lower = path.to_ascii_lowercase();
    hooks.has_hooks(AssetReadRaw::ID)
        || ((lower.ends_with(".txt") || lower.ends_with(".tsv")) && hooks.has_hooks(TableParseTsv::ID))
        || (lower.ends_with(".json") && hooks.has_hooks(AssetParseJson::ID))
}

/// Applies active process-wide asset/table/JSON hooks to raw bytes loaded for `path`.
///
/// Returns `(bytes, modified)` where `modified` is `true` if any callback ran on the payload.
/// Fast-paths immediately without locking or allocating when no global hooks are registered.
#[inline]
pub fn apply_global_asset_hooks(path: &str, bytes: Vec<u8>) -> (Vec<u8>, bool) {
    if !d2_mod::has_global_hooks() {
        return (bytes, false);
    }
    apply_asset_hooks_with(d2_mod::global_hooks(), path, bytes)
}

/// Applies hooks from a specific [`HookRegistry`] to raw bytes loaded for `path`.
///
/// Hook order for a loaded asset:
/// 1. `asset.read_raw` (for any virtual path)
/// 2. `table.parse_tsv` (when `path` ends with `.txt` or `.tsv`)
/// 3. `asset.parse_json` (when `path` ends with `.json`)
pub fn apply_asset_hooks_with(
    hooks: &HookRegistry,
    path: &str,
    mut bytes: Vec<u8>,
) -> (Vec<u8>, bool) {
    if !hooks.has_any_hooks() {
        return (bytes, false);
    }
    let Some(_guard) = ReentrancyGuard::enter() else {
        return (bytes, false);
    };

    let norm_path = path.replace('\\', "/");
    let mut modified = false;

    if hooks.has_hooks(AssetReadRaw::ID) {
        let mut payload = AssetReadRawPayload {
            path: norm_path.clone(),
            bytes,
        };
        let report = hooks.dispatch::<AssetReadRaw>(&mut payload);
        bytes = payload.bytes;
        if report.invoked > 0 {
            modified = true;
        }
    }

    let lower = norm_path.to_ascii_lowercase();
    if (lower.ends_with(".txt") || lower.ends_with(".tsv")) && hooks.has_hooks(TableParseTsv::ID) {
        if let Ok(table) = TsvTable::parse_bytes(&bytes) {
            let mut payload = TableParseTsvPayload {
                path: norm_path.clone(),
                table_name: TsvTable::table_name_from_path(&norm_path),
                table,
            };
            let report = hooks.dispatch::<TableParseTsv>(&mut payload);
            if report.invoked > 0 {
                bytes = payload.table.to_tsv_bytes();
                modified = true;
            }
        }
    } else if lower.ends_with(".json") && hooks.has_hooks(AssetParseJson::ID) {
        if let Ok(text) = std::str::from_utf8(&bytes) {
            let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(stripped) {
                let mut payload = AssetParseJsonPayload {
                    path: norm_path,
                    value,
                };
                let report = hooks.dispatch::<AssetParseJson>(&mut payload);
                if report.invoked > 0 {
                    if let Ok(encoded) = serde_json::to_vec(&payload.value) {
                        bytes = encoded;
                        modified = true;
                    }
                }
            }
        }
    }

    (bytes, modified)
}

/// Parses a TSV `.txt` asset and runs `table.parse_tsv` hooks from `hooks`.
pub fn parse_tsv_with_hooks(hooks: &HookRegistry, path: &str, bytes: &[u8]) -> Result<TsvTable> {
    let table = TsvTable::parse_bytes(bytes).map_err(|e| Error(e.to_string()))?;
    if !hooks.has_hooks(TableParseTsv::ID) {
        return Ok(table);
    }
    let Some(_guard) = ReentrancyGuard::enter() else {
        return Ok(table);
    };
    let mut payload = TableParseTsvPayload {
        path: path.replace('\\', "/"),
        table_name: TsvTable::table_name_from_path(path),
        table,
    };
    hooks.dispatch::<TableParseTsv>(&mut payload);
    Ok(payload.table)
}

/// Parses a JSON asset and runs `asset.parse_json` hooks from `hooks`.
pub fn parse_json_with_hooks(
    hooks: &HookRegistry,
    path: &str,
    bytes: &[u8],
) -> Result<serde_json::Value> {
    let text = std::str::from_utf8(bytes).map_err(|e| Error(e.to_string()))?;
    let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value: serde_json::Value =
        serde_json::from_str(stripped).map_err(|e| Error(e.to_string()))?;
    if !hooks.has_hooks(AssetParseJson::ID) {
        return Ok(value);
    }
    let Some(_guard) = ReentrancyGuard::enter() else {
        return Ok(value);
    };
    let mut payload = AssetParseJsonPayload {
        path: path.replace('\\', "/"),
        value,
    };
    hooks.dispatch::<AssetParseJson>(&mut payload);
    Ok(payload.value)
}

/// [`AssetReader`] backed by the active [`crate::gamefiles::GameFiles`] session.
///
/// Reads original unhooked bytes so mod callbacks inspecting reference assets never recurse into
/// asset hooks.
#[derive(Clone, Copy, Debug, Default)]
pub struct GameFilesAssetReader;

impl AssetReader for GameFilesAssetReader {
    fn read_asset(&self, virtual_path: &str) -> std::result::Result<Vec<u8>, String> {
        let Some(files) = crate::gamefiles::active() else {
            return Err("game files session is not initialized".to_owned());
        };
        files
            .read_io_unhooked(virtual_path)
            .map_err(|e| e.to_string())
    }
}

/// Returns whether any process-wide asset/table/JSON mod hooks (`asset.read_raw`,
/// `asset.parse_json`, or `table.parse_tsv`) are currently registered.
///
/// Non-asset hooks (such as UI, input, lifecycle, or tooltip mods) do not alter
/// asset payloads and return `false`, allowing read-only asset caches to stay active.
#[inline]
pub fn has_global_asset_hooks() -> bool {
    d2_mod::has_global_hooks() && registry_has_asset_hooks(d2_mod::global_hooks())
}

#[inline]
fn registry_has_asset_hooks(hooks: &HookRegistry) -> bool {
    hooks.has_hooks(AssetReadRaw::ID)
        || hooks.has_hooks(AssetParseJson::ID)
        || hooks.has_hooks(TableParseTsv::ID)
}

#[cfg(test)]
mod tests {
    use d2_mod::{HookFlow, LifecycleWorldEnter, Phase};

    use super::*;

    #[test]
    fn has_global_asset_hooks_distinguishes_asset_from_non_asset_hooks() {
        let empty = HookRegistry::new();
        assert!(!registry_has_asset_hooks(&empty));

        let non_asset = HookRegistry::new();
        non_asset.register::<LifecycleWorldEnter, _>("ui-mod", Phase::After, 0, |_| {
            HookFlow::Continue
        });
        assert!(!registry_has_asset_hooks(&non_asset));

        let raw = HookRegistry::new();
        raw.register::<AssetReadRaw, _>("raw-mod", Phase::After, 0, |_| HookFlow::Continue);
        assert!(registry_has_asset_hooks(&raw));

        let json = HookRegistry::new();
        json.register::<AssetParseJson, _>("json-mod", Phase::After, 0, |_| HookFlow::Continue);
        assert!(registry_has_asset_hooks(&json));

        let tsv = HookRegistry::new();
        tsv.register::<TableParseTsv, _>("tsv-mod", Phase::After, 0, |_| HookFlow::Continue);
        assert!(registry_has_asset_hooks(&tsv));

        assert_eq!(
            has_global_asset_hooks(),
            d2_mod::has_global_hooks() && registry_has_asset_hooks(d2_mod::global_hooks())
        );
    }
}
