//! Decoded original mip chains for the terrain stamp mask array (slot 32).
//!
//! Equivalent of the from_window_sources `Importer.dll source-mips` step (C# `SourceTextureMips`
//! over `TextureReader.Load`, which decodes with BCnEncoder.NET 2.3.0): every stored
//! level from the first level whose larger dimension is at most 1024, decoded to RGBA8
//! without resampling, tint or alpha change. Original stamp masks are BC4 (tag 63):
//! BCnEncoder expands a BC4 texel to `(r, 0, 0, 255)` and builds the 8-entry palette
//! with rounded division (`(w0*a + w1*b + 3) / 7`, `(... + 2) / 5`). The rounding was
//! established by comparing against the retained D2MIPS01 decodes (CPU test
//! `generation_terrain_cache::mask_decode_matches_importer_cache`).
//!
//! UNRESOLVED: BC1/BC3 mask textures (none observed) would need BCnEncoder rounding
//! parity; they are rejected instead of decoded with a possibly different decoder.
use super::{Result, tcerr};
use std::borrow::Cow;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Level {
    pub width: u32,
    pub height: u32,
    texels: Texels,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Texels {
    Rgba(Arc<[u8]>),
    Red(Arc<[u8]>),
}

impl Level {
    pub fn of_rgba(width: u32, height: u32, rgba: Arc<[u8]>) -> Self {
        Self { width, height, texels: Texels::Rgba(rgba) }
    }
    pub fn of_red(width: u32, height: u32, red: Arc<[u8]>) -> Self {
        Self { width, height, texels: Texels::Red(red) }
    }
    pub fn rgba(&self) -> Cow<'_, [u8]> {
        match &self.texels {
            Texels::Rgba(rgba) => Cow::Borrowed(rgba),
            Texels::Red(red) => Cow::Owned(rgba_of_red(red)),
        }
    }
    pub fn rgba_len(&self) -> usize {
        match &self.texels {
            Texels::Rgba(rgba) => rgba.len(),
            Texels::Red(red) => red.len() * 4,
        }
    }
    pub fn red(&self) -> Option<Cow<'_, [u8]>> {
        match &self.texels {
            Texels::Rgba(rgba) => red_only(rgba).map(Cow::Owned),
            Texels::Red(red) => Some(Cow::Borrowed(red)),
        }
    }
    pub fn held_bytes(&self) -> usize {
        match &self.texels {
            Texels::Rgba(t) | Texels::Red(t) => t.len(),
        }
    }
}

fn rgba_of_red(red: &[u8]) -> Vec<u8> {
    red.iter().flat_map(|&r| [r, 0, 0, 255]).collect()
}

/// Extract red channel when every RGBA8 texel is `(r, 0, 0, 255)` so R8Unorm samples identically.
pub fn red_only(rgba: &[u8]) -> Option<Vec<u8>> {
    if rgba.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(rgba.len() / 4);
    for px in rgba.chunks_exact(4) {
        if px[1] != 0 || px[2] != 0 || px[3] != 255 {
            return None;
        }
        out.push(px[0]);
    }
    Some(out)
}

/// Decoded levels, largest first (D2MIPS01 order).
pub type Chain = Vec<Level>;

/// Importer `source-mips` first exported level.
fn first_level(width: u32, height: u32, levels: u32) -> u32 {
    let mut first = 0;
    while first + 1 < levels && (width >> first).max(height >> first) > 1024 {
        first += 1;
    }
    first
}

/// Decode an original `.texture` the way `Importer source-mips` (no normal flag) does.
pub fn decode_texture(bytes: &[u8]) -> Result<Chain> {
    let t = d2r_assets::texture::read_texture(bytes).map_err(|e| tcerr(format!("mask texture: {e}")))?;
    let first = first_level(t.width, t.height, t.mips.len() as u32) as usize;
    let mut out = Vec::with_capacity(t.mips.len() - first);
    for mip in &t.mips[first..] {
        if mip.width > 4096 || mip.height > 4096 {
            return Err(tcerr("mask mip exceeds 4096"));
        }
        out.push(match t.format {
            d2r_assets::texture::Format::Rgba8 => Level::of_rgba(mip.width, mip.height, Arc::from(&mip.bytes[..])),
            d2r_assets::texture::Format::Bc4 => Level::of_red(mip.width, mip.height, bc4_red(&mip.bytes, mip.width, mip.height)?.into()),
            f => return Err(tcerr(format!("UNRESOLVED: mask format {f:?} decode parity with Importer unverified"))),
        });
    }
    Ok(out)
}

/// BC4 UNORM -> RGBA8 `(r, 0, 0, 255)`, BCnEncoder.NET 2.3.0 palette rounding.
pub fn bc4_rgba(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    bc4_red(data, width, height).map(|red| rgba_of_red(&red))
}

/// BC4 UNORM -> red channel (1 byte per texel).
pub fn bc4_red(data: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let (bw, bh) = (width.div_ceil(4) as usize, height.div_ceil(4) as usize);
    if data.len() != bw * bh * 8 {
        return Err(tcerr("BC4 payload length"));
    }
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![0u8; w * h];
    for by in 0..bh {
        for bx in 0..bw {
            let at = (by * bw + bx) * 8;
            let raw = u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
            let (a, b) = ((raw & 255) as u32, ((raw >> 8) & 255) as u32);
            let mut p = [a, b, 0, 0, 0, 0, 0, 0];
            if a > b {
                for i in 0..6u32 {
                    p[i as usize + 2] = ((6 - i) * a + (1 + i) * b + 3) / 7;
                }
            } else {
                for i in 0..4u32 {
                    p[i as usize + 2] = ((4 - i) * a + (1 + i) * b + 2) / 5;
                }
                p[6] = 0;
                p[7] = 255;
            }
            let mut idx = raw >> 16;
            for k in 0..16 {
                let (x, y) = (bx * 4 + k % 4, by * 4 + k / 4);
                if x < w && y < h {
                    out[y * w + x] = p[(idx & 7) as usize] as u8;
                }
                idx >>= 3;
            }
        }
    }
    Ok(out)
}

/// Parse a retained `D2MIPS01` decode (verification input only).
pub fn read_d2mips(bytes: &[u8]) -> Result<Chain> {
    let u = |at: usize| -> Result<u32> {
        bytes.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| tcerr("D2MIPS01 truncated"))
    };
    if bytes.get(..8) != Some(b"D2MIPS01") {
        return Err(tcerr("D2MIPS01 magic"));
    }
    let count = u(8)?;
    let mut at = 12;
    let mut out = vec![];
    for _ in 0..count {
        let (w, h, n) = (u(at)?, u(at + 4)?, u(at + 8)? as usize);
        at += 12;
        if n as u64 != w as u64 * h as u64 * 4 || at + n > bytes.len() {
            return Err(tcerr("D2MIPS01 level size"));
        }
        out.push(Level::of_rgba(w, h, Arc::from(&bytes[at..at + n])));
        at += n;
    }
    if at != bytes.len() {
        return Err(tcerr("D2MIPS01 trailing bytes"));
    }
    Ok(out)
}
