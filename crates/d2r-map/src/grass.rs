//! Retained pre-height grass adapter constants. Neutral forcing, wind and height
//! are intermediate fixture semantics, not a completed source grass runtime.
pub mod biomes;

use crate::inputs::Error;
use serde_json::Value;
type Result<T> = std::result::Result<T, Error>;
fn get(v: &Value, key: &str, fallback: f64) -> Result<f64> {
    if !v.is_object() {
        return Err(Error::Invalid("biome object"));
    }
    match v.get(key) {
        None => Ok(fallback),
        Some(n) => n
            .as_f64()
            .filter(|x| x.is_finite())
            .ok_or(Error::Invalid("finite biome number")),
    }
}
fn component(v: &Value, key: &str, axis: &str) -> Result<f64> {
    match v.get(key) {
        None => Ok(0.0),
        Some(v) => get(v, axis, 0.0),
    }
}
fn put(b: &mut [u8], row: usize, col: usize, x: f64, integer: bool) -> Result<()> {
    let at = (row * 4 + col) * 4;
    let bytes = if integer {
        if x < 0.0 || x > u32::MAX as f64 || x.fract() != 0.0 {
            return Err(Error::Invalid("grass uint"));
        }
        (x as u32).to_le_bytes()
    } else {
        let f = x as f32;
        if !f.is_finite() {
            return Err(Error::Invalid("grass f32"));
        }
        f.to_le_bytes()
    };
    b.get_mut(at..at + 4)
        .ok_or(Error::Invalid("grass constant range"))?
        .copy_from_slice(&bytes);
    Ok(())
}
fn vector(b: &mut [u8], row: usize, x: &[f64]) -> Result<()> {
    for (col, n) in x.iter().enumerate() {
        put(b, row, col, *n, false)?;
    }
    Ok(())
}
/// Preserves the native21 adapter's ordered f64 arithmetic followed by f32
/// serialization. Rust casts select nearest representable, ties-to-even. This
/// is the host adapter profile, not evidence of an original game rounding mode.
pub fn tables(layers: &Value, window: [u32; 2]) -> Result<Vec<u8>> {
    let layers = layers
        .as_array()
        .ok_or(Error::Invalid("biome layers array"))?;
    if layers.len() > 40 {
        return Err(Error::Invalid("grass layer capacity"));
    }
    let (mut c10, mut c3, mut c11, mut c2) =
        (vec![0; 928], vec![0; 400], vec![0; 56336], vec![0; 64]);
    let ox = window[0] as f64 * 10.0;
    let oz = window[1] as f64 * 10.0;
    let cx = ox + 90.0;
    let cz = oz + 90.0;
    vector(&mut c10, 1, &[cx, 20.0, cz])?;
    vector(&mut c10, 3, &[0.0, 0.0, ox, oz])?;
    vector(&mut c10, 47, &[0.0, 0.0, ox, oz])?;
    put(&mut c10, 13, 0, f64::from(crate::generation::terrain_cache::ring_texels()), true)?;
    vector(&mut c10, 55, &[1.0, 0.0, 0.0, 0.0])?;
    vector(&mut c3, 21, &[2.0 / 180.0, 0.0, 0.0, 0.0])?;
    vector(&mut c3, 23, &[0.0, 2.0 / 180.0, 0.0, 0.0])?;
    vector(
        &mut c3,
        24,
        &[-2.0 * cx / 180.0, -2.0 * cz / 180.0, 0.5, 1.0],
    )?;
    vector(&mut c2, 3, &[0.0, 0.0, cx, cz])?;
    for (i, l) in layers.iter().enumerate() {
        let r = 2920 + i * 15;
        let xyz = |k, a| component(l, k, a);
        vector(
            &mut c11,
            r,
            &[
                get(l, "GrassDensity", 0.0)?,
                xyz("GrassDensityVariation", "x")?,
                xyz("GrassDensityVariation", "y")?,
                xyz("GrassDensityVariation", "z")?,
            ],
        )?;
        vector(
            &mut c11,
            r + 1,
            &[
                xyz("GrassHeightScale", "x")?,
                xyz("GrassHeightScale", "y")?,
                xyz("GrassWidthScale", "x")?,
                xyz("GrassWidthScale", "y")?,
            ],
        )?;
        vector(
            &mut c11,
            r + 2,
            &[
                0.0,
                xyz("GrassHeightVariation", "x")?,
                xyz("GrassHeightVariation", "y")?,
                xyz("GrassHeightVariation", "z")?,
            ],
        )?;
        for (off, name) in [(3, "GrassColor"), (4, "GrassColorOffsetMax")] {
            vector(
                &mut c11,
                r + off,
                &[xyz(name, "x")?, xyz(name, "y")?, xyz(name, "z")?],
            )?;
        }
        vector(
            &mut c11,
            r + 5,
            &[
                0.0,
                xyz("GrassColorVariation", "x")?,
                xyz("GrassColorVariation", "y")?,
                xyz("GrassColorVariation", "z")?,
            ],
        )?;
        vector(
            &mut c11,
            r + 6,
            &[
                xyz("GrassTerrainHeightBlendRange", "x")?,
                xyz("GrassTerrainHeightBlendRange", "y")?,
                get(l, "GrassNormalJitter", 0.0)?,
                get(l, "GrassTilt", 0.0)?,
            ],
        )?;
        vector(
            &mut c11,
            r + 7,
            &[
                xyz("GrassBend", "x")?,
                xyz("GrassBend", "y")?,
                get(l, "GrassThickness", 0.0)?,
                get(l, "GrassStiffness", 1.0)?,
            ],
        )?;
        vector(
            &mut c11,
            r + 8,
            &[
                xyz("GrassRoughness", "x")?,
                xyz("GrassRoughness", "y")?,
                xyz("GrassOcclusion", "x")?,
                xyz("GrassOcclusion", "y")?,
            ],
        )?;
        for (off, name) in [(9, "GrassBendVariation"), (10, "GrassTwistVariation")] {
            vector(
                &mut c11,
                r + off,
                &[0.0, xyz(name, "x")?, xyz(name, "y")?, xyz(name, "z")?],
            )?;
        }
        vector(
            &mut c11,
            r + 11,
            &[
                xyz("GrassShootsScale", "x")?,
                xyz("GrassShootsScale", "y")?,
                xyz("GrassSelfShadowHeightRange", "x")?,
                xyz("GrassSelfShadowHeightRange", "y")?,
            ],
        )?;
        vector(
            &mut c11,
            r + 12,
            &[
                get(l, "GrassShootsDensity", 0.0)?,
                get(l, "GrassBendHeightPower", 1.0)?,
                get(l, "GrassBendHeightMin", 0.2)?,
                get(l, "GrassWrapLighting", 0.0)?,
            ],
        )?;
        vector(
            &mut c11,
            r + 13,
            &[
                xyz("GrassProceduralNormalMapWidthRange", "x")?,
                xyz("GrassProceduralNormalMapWidthRange", "y")?,
                get(l, "GrassWindDetail", 0.0)?,
                get(l, "GrassWindNoise", 0.0)?,
            ],
        )?;
        put(&mut c11, r + 14, 0, xyz("GrassAtlas", "x")?, true)?;
        put(&mut c11, r + 14, 1, xyz("GrassAtlas", "y")?, true)?;
        put(
            &mut c11,
            r + 14,
            2,
            get(l, "GrassAlphaThreshold", 0.5)?,
            false,
        )?;
    }
    let mut out = c10;
    out.extend(c3);
    out.extend(c11);
    out.extend(c2);
    Ok(out)
}
