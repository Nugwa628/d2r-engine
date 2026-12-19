//! Classic Diablo II 2D legacy graphics asset decoders, software isometric
//! compositor, shared resource cache, and GPU presentation pass.
//!
//! All format decoders (`pal.dat`, `pal.pl2`, `palshift.dat`, `.dt1`, `.dc6`,
//! `.dcc`, `.cof`, `.ds1`) are clean-room implementations written from public
//! Diablo II file format documentation and operate exclusively on original
//! installed CASC classic 2D assets read via [`d2r_assets::gamefiles::GameFiles`].

pub mod anim_data;
pub mod blit;
pub mod cache;
pub mod cof;
pub mod dc6;
pub mod dcc;
pub mod dt1;
pub mod missiles;
pub mod overlays;
pub mod palette;
pub mod renderer;
pub mod tints;
pub mod ui_font;

use thiserror::Error;

/// Errors produced while decoding or loading classic 2D legacy assets.
#[derive(Debug, Error)]
pub enum LegacyError {
    #[error("truncated data: expected at least {expected} bytes at offset {offset}, got {actual}")]
    Truncated {
        offset: usize,
        expected: usize,
        actual: usize,
    },
    #[error("invalid {format} header: {detail}")]
    InvalidHeader {
        format: &'static str,
        detail: String,
    },
    #[error("corrupt {format} payload: {detail}")]
    CorruptPayload {
        format: &'static str,
        detail: String,
    },
    #[error("asset load error for {path}: {detail}")]
    AssetLoad { path: String, detail: String },
}

pub type Result<T> = std::result::Result<T, LegacyError>;

pub(crate) fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or(LegacyError::Truncated {
            offset,
            expected: offset + 2,
            actual: bytes.len(),
        })?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

pub(crate) fn read_i16_le(bytes: &[u8], offset: usize) -> Result<i16> {
    Ok(read_u16_le(bytes, offset)? as i16)
}

pub(crate) fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or(LegacyError::Truncated {
            offset,
            expected: offset + 4,
            actual: bytes.len(),
        })?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

pub(crate) fn read_i32_le(bytes: &[u8], offset: usize) -> Result<i32> {
    Ok(read_u32_le(bytes, offset)? as i32)
}
