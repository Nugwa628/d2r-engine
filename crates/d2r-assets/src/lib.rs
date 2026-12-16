//! Original-data import. Unknown formats fail explicitly; no axis conversion occurs.
pub mod actor;
pub mod app_paths;
pub mod bitknit; // Safe Rust port of the pybg3 BitKnit2 decoder
pub mod casc;
pub mod gamefiles;
pub mod item_catalog;
pub mod monster_catalog;
pub mod gamefiles_index;
pub mod shader_container;
pub mod gr2;
pub mod hitch; // hitch: long-frame cause spans (timing only)
pub mod mem_hooks;
pub mod mod_hooks;
pub mod prepared;
pub mod prepared_bundle;
pub mod model;
pub mod pool;
pub mod skeleton;
pub mod skill_identity;
pub mod source;
pub mod sprite;
pub mod stop; // start: process-wide stop request seen by library loops
pub mod terrain_arrays;
pub mod texture;
pub mod vertex;
pub mod warlock_effects;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Error(pub String);
pub type Result<T> = std::result::Result<T, Error>;
pub(crate) fn require(ok: bool, message: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error(message.into()))
    }
}
pub(crate) fn u32_at(bytes: &[u8], at: usize) -> Result<u32> {
    let data = bytes
        .get(
            at..at
                .checked_add(4)
                .ok_or_else(|| Error("Offset overflow".into()))?,
        )
        .ok_or_else(|| Error("Truncated integer".into()))?;
    Ok(u32::from_le_bytes(data.try_into().unwrap()))
}
