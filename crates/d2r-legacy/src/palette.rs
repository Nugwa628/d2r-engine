//! Classic Diablo II palette (`pal.dat`), colormap (`pal.pl2`), monster/unit
//! color-shift (`palshift.dat`), and legacy gamma/contrast LUT decoders.

use crate::{LegacyError, Result};
use d2r_options::display::{
    legacy_palette_channel, LEGACY_CONTRAST_MAX, LEGACY_CONTRAST_MIN, LEGACY_GAMMA_MAX,
    LEGACY_GAMMA_MIN,
};

/// Exact byte length of a classic `pal.dat` file (256 × 3-byte BGR entries).
pub const PAL_DAT_BYTES: usize = 256 * 3;

/// Exact byte length of a classic `pal.pl2` file (`0x6C327` = 443,175 bytes).
pub const PL2_BYTES: usize = 0x6C327;

/// Number of light-level variation tables in `pal.pl2` (0 = darkest, 31 = full brightness).
pub const PL2_LIGHT_LEVELS: usize = 32;

/// Number of alpha-blend levels in `pal.pl2` (0 = 25%, 1 = 50%, 2 = 75% source opacity).
pub const PL2_ALPHA_LEVELS: usize = 3;

/// A 256-color RGB palette decoded from `pal.dat` (BGR) or `pal.pl2` (RGBX).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    pub colors: [[u8; 3]; 256],
}

impl Default for Palette {
    fn default() -> Self {
        Self::grayscale()
    }
}

impl Palette {
    /// Parses a 768-byte classic `pal.dat` file (stored in BGR byte order).
    pub fn parse_dat(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < PAL_DAT_BYTES {
            return Err(LegacyError::Truncated {
                offset: 0,
                expected: PAL_DAT_BYTES,
                actual: bytes.len(),
            });
        }
        let mut colors = [[0u8; 3]; 256];
        for (i, rgb) in colors.iter_mut().enumerate() {
            let b = bytes[i * 3];
            let g = bytes[i * 3 + 1];
            let r = bytes[i * 3 + 2];
            *rgb = [r, g, b];
        }
        Ok(Self { colors })
    }

    /// Parses the 1024-byte RGBX base palette block at the start of `pal.pl2`.
    pub fn parse_rgbx(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < 1024 {
            return Err(LegacyError::Truncated {
                offset: 0,
                expected: 1024,
                actual: bytes.len(),
            });
        }
        let mut colors = [[0u8; 3]; 256];
        for (i, rgb) in colors.iter_mut().enumerate() {
            *rgb = [bytes[i * 4], bytes[i * 4 + 1], bytes[i * 4 + 2]];
        }
        Ok(Self { colors })
    }

    /// Creates a linear grayscale palette (useful for tests).
    pub fn grayscale() -> Self {
        let mut colors = [[0u8; 3]; 256];
        for (i, rgb) in colors.iter_mut().enumerate() {
            let v = i as u8;
            *rgb = [v, v, v];
        }
        Self { colors }
    }

    /// Returns the `[r, g, b]` triplet for palette `index`.
    #[inline]
    pub fn rgb(&self, index: u8) -> [u8; 3] {
        self.colors[index as usize]
    }

    /// Returns `[r, g, b, 255]` for opaque indexed pixels, or `[0, 0, 0, 0]` for index `0`.
    #[inline]
    pub fn rgba_transparent_zero(&self, index: u8) -> [u8; 4] {
        if index == 0 {
            [0, 0, 0, 0]
        } else {
            let [r, g, b] = self.colors[index as usize];
            [r, g, b, 255]
        }
    }

    /// Returns `[r, g, b, 255]` for any palette index (including index `0` as black).
    #[inline]
    pub fn rgba_opaque(&self, index: u8) -> [u8; 4] {
        let [r, g, b] = self.colors[index as usize];
        [r, g, b, 255]
    }

    /// Builds a 256-entry opaque RGBA table modulated by a channel LUT (such as [`gamma_contrast_lut`]).
    pub fn to_rgba_table(&self, lut: &[u8; 256]) -> [[u8; 4]; 256] {
        let mut out = [[0u8; 4]; 256];
        for (i, dst) in out.iter_mut().enumerate() {
            let [r, g, b] = self.colors[i];
            *dst = [lut[r as usize], lut[g as usize], lut[b as usize], 255];
        }
        out
    }
}

/// Complete parsed classic Diablo II `pal.pl2` colormap and blending tables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pl2 {
    pub base_palette: Palette,
    /// 32 light-level colormaps (`0` = darkest, `31` = full brightness).
    pub light_level_variations: [[u8; 256]; PL2_LIGHT_LEVELS],
    /// 16 inventory / UI color-variation colormaps.
    pub inv_color_variations: [[u8; 256]; 16],
    /// Highlight colormap applied to a hovered/selected unit.
    pub selected_unit_shift: [u8; 256],
    /// 3 alpha-blend lookup tables (0 = 25% src, 1 = 50% src, 2 = 75% src),
    /// each indexed as `[src * 256 + dst]`.
    pub alpha_blend: Box<[[u8; 65536]; PL2_ALPHA_LEVELS]>,
    /// Additive blend table indexed as `[src * 256 + dst]`.
    pub additive_blend: Box<[u8; 65536]>,
    /// Multiplicative blend table indexed as `[src * 256 + dst]`.
    pub multiplicative_blend: Box<[u8; 65536]>,
    /// 111 hue-variation colormaps.
    pub hue_variations: Box<[[u8; 256]; 111]>,
    /// Red/green/blue channel tone maps.
    pub red_tones: [u8; 256],
    pub green_tones: [u8; 256],
    pub blue_tones: [u8; 256],
    /// 14 auxiliary color-variation colormaps.
    pub extra_color_variations: [[u8; 256]; 14],
    /// Maximum-component blend table indexed as `[src * 256 + dst]`.
    pub max_component_blend: Box<[u8; 65536]>,
    /// Darkened shadow colormap applied beneath blended shadows.
    pub darkened_color_shift: [u8; 256],
    /// 13 classic UI text colors (RGB).
    pub text_colors: [[u8; 3]; 13],
    /// 13 classic UI text color-shift colormaps.
    pub text_color_shifts: [[u8; 256]; 13],
}

impl Pl2 {
    /// Parses a complete `pal.pl2` file (`0x6C327` = 443,175 bytes).
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < PL2_BYTES {
            return Err(LegacyError::Truncated {
                offset: 0,
                expected: PL2_BYTES,
                actual: bytes.len(),
            });
        }

        let mut offset = 0usize;
        let base_palette = Palette::parse_rgbx(&bytes[offset..offset + 1024])?;
        offset += 1024;

        let mut light_level_variations = [[0u8; 256]; PL2_LIGHT_LEVELS];
        for row in &mut light_level_variations {
            row.copy_from_slice(&bytes[offset..offset + 256]);
            offset += 256;
        }

        let mut inv_color_variations = [[0u8; 256]; 16];
        for row in &mut inv_color_variations {
            row.copy_from_slice(&bytes[offset..offset + 256]);
            offset += 256;
        }

        let mut selected_unit_shift = [0u8; 256];
        selected_unit_shift.copy_from_slice(&bytes[offset..offset + 256]);
        offset += 256;

        let mut alpha_blend = Box::new([[0u8; 65536]; PL2_ALPHA_LEVELS]);
        for table in alpha_blend.iter_mut() {
            table.copy_from_slice(&bytes[offset..offset + 65536]);
            offset += 65536;
        }

        let mut additive_blend = Box::new([0u8; 65536]);
        additive_blend.copy_from_slice(&bytes[offset..offset + 65536]);
        offset += 65536;

        let mut multiplicative_blend = Box::new([0u8; 65536]);
        multiplicative_blend.copy_from_slice(&bytes[offset..offset + 65536]);
        offset += 65536;

        let mut hue_variations = Box::new([[0u8; 256]; 111]);
        for row in hue_variations.iter_mut() {
            row.copy_from_slice(&bytes[offset..offset + 256]);
            offset += 256;
        }

        let mut red_tones = [0u8; 256];
        red_tones.copy_from_slice(&bytes[offset..offset + 256]);
        offset += 256;

        let mut green_tones = [0u8; 256];
        green_tones.copy_from_slice(&bytes[offset..offset + 256]);
        offset += 256;

        let mut blue_tones = [0u8; 256];
        blue_tones.copy_from_slice(&bytes[offset..offset + 256]);
        offset += 256;

        let mut extra_color_variations = [[0u8; 256]; 14];
        for row in &mut extra_color_variations {
            row.copy_from_slice(&bytes[offset..offset + 256]);
            offset += 256;
        }

        let mut max_component_blend = Box::new([0u8; 65536]);
        max_component_blend.copy_from_slice(&bytes[offset..offset + 65536]);
        offset += 65536;

        let mut darkened_color_shift = [0u8; 256];
        darkened_color_shift.copy_from_slice(&bytes[offset..offset + 256]);
        offset += 256;

        let mut text_colors = [[0u8; 3]; 13];
        for rgb in &mut text_colors {
            *rgb = [bytes[offset], bytes[offset + 1], bytes[offset + 2]];
            offset += 3;
        }

        let mut text_color_shifts = [[0u8; 256]; 13];
        for row in &mut text_color_shifts {
            row.copy_from_slice(&bytes[offset..offset + 256]);
            offset += 256;
        }

        debug_assert_eq!(offset, PL2_BYTES);

        Ok(Self {
            base_palette,
            light_level_variations,
            inv_color_variations,
            selected_unit_shift,
            alpha_blend,
            additive_blend,
            multiplicative_blend,
            hue_variations,
            red_tones,
            green_tones,
            blue_tones,
            extra_color_variations,
            max_component_blend,
            darkened_color_shift,
            text_colors,
            text_color_shifts,
        })
    }

    /// Synthesizes a valid `Pl2` from a [`Palette`] for unit tests without CASC data.
    pub fn synthetic_from_palette(base_palette: Palette) -> Self {
        let mut identity = [0u8; 256];
        for (i, v) in identity.iter_mut().enumerate() {
            *v = i as u8;
        }

        let find_nearest = |r: i32, g: i32, b: i32| -> u8 {
            let mut best = 0u8;
            let mut best_dist = i64::MAX;
            for (i, [pr, pg, pb]) in base_palette.colors.iter().enumerate() {
                let dr = i64::from(*pr) - i64::from(r);
                let dg = i64::from(*pg) - i64::from(g);
                let db = i64::from(*pb) - i64::from(b);
                let dist = dr * dr + dg * dg + db * db;
                if dist < best_dist {
                    best_dist = dist;
                    best = i as u8;
                }
            }
            best
        };

        let mut light_level_variations = [[0u8; 256]; PL2_LIGHT_LEVELS];
        for (lvl, row) in light_level_variations.iter_mut().enumerate() {
            if lvl == PL2_LIGHT_LEVELS - 1 {
                *row = identity;
            } else {
                let scale = lvl as f32 / (PL2_LIGHT_LEVELS - 1) as f32;
                for (i, dst) in row.iter_mut().enumerate() {
                    let [r, g, b] = base_palette.colors[i];
                    *dst = find_nearest(
                        (r as f32 * scale).round() as i32,
                        (g as f32 * scale).round() as i32,
                        (b as f32 * scale).round() as i32,
                    );
                }
            }
        }

        let mut darkened_color_shift = [0u8; 256];
        for (i, dst) in darkened_color_shift.iter_mut().enumerate() {
            let [r, g, b] = base_palette.colors[i];
            *dst = find_nearest(i32::from(r) / 2, i32::from(g) / 2, i32::from(b) / 2);
        }

        let mut selected_unit_shift = [0u8; 256];
        for (i, dst) in selected_unit_shift.iter_mut().enumerate() {
            let [r, g, b] = base_palette.colors[i];
            *dst = find_nearest(
                (i32::from(r) + 48).min(255),
                (i32::from(g) + 48).min(255),
                (i32::from(b) + 48).min(255),
            );
        }

        let mut alpha_blend = Box::new([[0u8; 65536]; PL2_ALPHA_LEVELS]);
        let mut additive_blend = Box::new([0u8; 65536]);
        let mut multiplicative_blend = Box::new([0u8; 65536]);
        let mut max_component_blend = Box::new([0u8; 65536]);

        for src in 0..256usize {
            let [sr, sg, sb] = base_palette.colors[src];
            for dst in 0..256usize {
                let [dr, dg, db] = base_palette.colors[dst];
                let idx = src * 256 + dst;
                for (lvl, num) in [1i32, 2, 3].into_iter().enumerate() {
                    let den = 4 - num;
                    alpha_blend[lvl][idx] = find_nearest(
                        (i32::from(sr) * num + i32::from(dr) * den) / 4,
                        (i32::from(sg) * num + i32::from(dg) * den) / 4,
                        (i32::from(sb) * num + i32::from(db) * den) / 4,
                    );
                }
                additive_blend[idx] = find_nearest(
                    (i32::from(sr) + i32::from(dr)).min(255),
                    (i32::from(sg) + i32::from(dg)).min(255),
                    (i32::from(sb) + i32::from(db)).min(255),
                );
                multiplicative_blend[idx] = find_nearest(
                    (i32::from(sr) * i32::from(dr)) / 255,
                    (i32::from(sg) * i32::from(dg)) / 255,
                    (i32::from(sb) * i32::from(db)) / 255,
                );
                max_component_blend[idx] = find_nearest(
                    i32::from(sr.max(dr)),
                    i32::from(sg.max(dg)),
                    i32::from(sb.max(db)),
                );
            }
        }

        Self {
            base_palette,
            light_level_variations,
            inv_color_variations: [identity; 16],
            selected_unit_shift,
            alpha_blend,
            additive_blend,
            multiplicative_blend,
            hue_variations: Box::new([identity; 111]),
            red_tones: identity,
            green_tones: identity,
            blue_tones: identity,
            extra_color_variations: [identity; 14],
            max_component_blend,
            darkened_color_shift,
            text_colors: [[255, 255, 255]; 13],
            text_color_shifts: [identity; 13],
        }
    }

    /// Modulates palette index `color` by light level `0..=31` (`31` = full brightness).
    #[inline]
    pub fn apply_light(&self, color: u8, light_level: u8) -> u8 {
        let lvl = usize::from(light_level.min((PL2_LIGHT_LEVELS - 1) as u8));
        self.light_level_variations[lvl][color as usize]
    }

    /// Alpha-blends `src` over `dst` using level `0` (25%), `1` (50%), or `2` (75%).
    #[inline]
    pub fn blend_alpha(&self, level: usize, src: u8, dst: u8) -> u8 {
        let lvl = level.min(PL2_ALPHA_LEVELS - 1);
        self.alpha_blend[lvl][(src as usize) * 256 + (dst as usize)]
    }

    /// Additive-blends `src` over `dst`.
    #[inline]
    pub fn blend_additive(&self, src: u8, dst: u8) -> u8 {
        self.additive_blend[(src as usize) * 256 + (dst as usize)]
    }

    /// Multiplicative-blends `src` over `dst`.
    #[inline]
    pub fn blend_multiplicative(&self, src: u8, dst: u8) -> u8 {
        self.multiplicative_blend[(src as usize) * 256 + (dst as usize)]
    }

    /// Maximum-component-blends `src` over `dst`.
    #[inline]
    pub fn blend_max(&self, src: u8, dst: u8) -> u8 {
        self.max_component_blend[(src as usize) * 256 + (dst as usize)]
    }

    /// Applies the classic darkened shadow shift to `color`.
    #[inline]
    pub fn darken(&self, color: u8) -> u8 {
        self.darkened_color_shift[color as usize]
    }

    /// Applies the hovered/selected unit highlight shift to `color`.
    #[inline]
    pub fn highlight_selected(&self, color: u8) -> u8 {
        self.selected_unit_shift[color as usize]
    }
}

/// Monster/champion/unique palette-shift tables (`palshift.dat`, 256 bytes per shift table).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PalShift {
    pub tables: Vec<[u8; 256]>,
}

impl PalShift {
    /// Parses a `palshift.dat` byte buffer (sequence of 256-byte palette remap tables).
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.is_empty() || !bytes.len().is_multiple_of(256) {
            return Err(LegacyError::InvalidHeader {
                format: "palshift.dat",
                detail: format!("length {} is not a non-zero multiple of 256", bytes.len()),
            });
        }
        let count = bytes.len() / 256;
        let mut tables = Vec::with_capacity(count);
        for i in 0..count {
            let mut table = [0u8; 256];
            table.copy_from_slice(&bytes[i * 256..(i + 1) * 256]);
            tables.push(table);
        }
        Ok(Self { tables })
    }

    /// Creates a single-table identity shift.
    pub fn identity() -> Self {
        let mut table = [0u8; 256];
        for (i, v) in table.iter_mut().enumerate() {
            *v = i as u8;
        }
        Self {
            tables: vec![table],
        }
    }

    /// Remaps `color` through table `shift_index` (returns `color` unchanged if out of range or 0).
    #[inline]
    pub fn remap(&self, shift_index: usize, color: u8) -> u8 {
        if color == 0 {
            return 0;
        }
        self.tables
            .get(shift_index)
            .map_or(color, |t| t[color as usize])
    }
}

/// Builds a 256-entry RGB channel LUT honoring `d2r_options::display::ids::{LEGACY_GAMMA, LEGACY_CONTRAST}`
/// (`gamma` clamped to `55..=255`, `contrast` clamped to `0..=100`).
pub fn gamma_contrast_lut(gamma: i64, contrast: i64) -> [u8; 256] {
    let g = gamma.clamp(LEGACY_GAMMA_MIN, LEGACY_GAMMA_MAX) as i32;
    let c = contrast.clamp(LEGACY_CONTRAST_MIN, LEGACY_CONTRAST_MAX) as i32;
    let mut lut = [0u8; 256];
    for (i, dst) in lut.iter_mut().enumerate() {
        let x = i as f32 / 255.0;
        let y = legacy_palette_channel(x, g, c);
        *dst = (y * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    lut
}
