//! Classic Diablo II Latin bitmap font table (`.tbl`) and glyph sheet (`.dc6`)
//! parser, text measurement, word wrapping, color-code parser, and CPU glyph
//! rasterizer.
//!
//! Classic fonts live in `data/local/font/latin/<name>.{tbl,dc6}`. Each `.tbl`
//! starts with a 12-byte `"Woo!"` header followed by 14-byte glyph metric
//! records mapping character codes to advance widths, heights, and DC6 frame
//! indices.

use crate::dc6::{Dc6, Dc6Frame};
use crate::palette::Palette;
use crate::{read_u16_le, LegacyError, Result};
use std::collections::HashMap;

/// Signature bytes at the start of every classic Diablo II font `.tbl` file.
pub const FONT_TBL_MAGIC: &[u8; 4] = b"Woo!";

/// Byte length of the classic font `.tbl` header.
pub const FONT_TBL_HEADER_SIZE: usize = 12;

/// Byte length of one glyph metric record inside a classic font `.tbl` file.
pub const FONT_TBL_RECORD_SIZE: usize = 14;

/// Standard Latin classic bitmap font identifiers installed under `data/local/font/latin/`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClassicFontId {
    Font6,
    Font8,
    Font16,
    Font24,
    Font30,
    Font42,
    FontExocet8,
    FontExocet10,
    FontFormal10,
    FontFormal11,
    FontFormal12,
    FontInGameChat,
}

impl ClassicFontId {
    /// All 12 standard Latin classic bitmap fonts shipped in D2R CASC.
    pub const ALL: [ClassicFontId; 12] = [
        ClassicFontId::Font6,
        ClassicFontId::Font8,
        ClassicFontId::Font16,
        ClassicFontId::Font24,
        ClassicFontId::Font30,
        ClassicFontId::Font42,
        ClassicFontId::FontExocet8,
        ClassicFontId::FontExocet10,
        ClassicFontId::FontFormal10,
        ClassicFontId::FontFormal11,
        ClassicFontId::FontFormal12,
        ClassicFontId::FontInGameChat,
    ];

    /// File stem under `data/local/font/latin/`.
    #[inline]
    pub const fn stem(self) -> &'static str {
        match self {
            ClassicFontId::Font6 => "font6",
            ClassicFontId::Font8 => "font8",
            ClassicFontId::Font16 => "font16",
            ClassicFontId::Font24 => "font24",
            ClassicFontId::Font30 => "font30",
            ClassicFontId::Font42 => "font42",
            ClassicFontId::FontExocet8 => "fontexocet8",
            ClassicFontId::FontExocet10 => "fontexocet10",
            ClassicFontId::FontFormal10 => "fontformal10",
            ClassicFontId::FontFormal11 => "fontformal11",
            ClassicFontId::FontFormal12 => "fontformal12",
            ClassicFontId::FontInGameChat => "fontingamechat",
        }
    }

    /// Installed CASC path of the companion `.tbl` metric table.
    pub fn tbl_path(self) -> String {
        format!("data/local/font/latin/{}.tbl", self.stem())
    }

    /// Installed CASC path of the companion `.dc6` glyph sprite sheet.
    pub fn dc6_path(self) -> String {
        format!("data/local/font/latin/{}.dc6", self.stem())
    }

    /// Maps classic SD JSON `fontType` tokens (`"16pt"`, `"10ptF"`, `"Chat"`, ...)
    /// or file stems (`"font16"`, `"fontformal10"`, ...) to a [`ClassicFontId`].
    pub fn from_layout_font_type(name: &str) -> Option<Self> {
        let lower = name.trim().to_ascii_lowercase();
        match lower.as_str() {
            "6pt" | "font6" => Some(Self::Font6),
            "8pt" | "font8" => Some(Self::Font8),
            "16pt" | "font16" => Some(Self::Font16),
            "24pt" | "font24" => Some(Self::Font24),
            "30pt" | "font30" => Some(Self::Font30),
            "42pt" | "font42" => Some(Self::Font42),
            "8pte" | "exocet8" | "fontexocet8" => Some(Self::FontExocet8),
            "10pte" | "exocet10" | "fontexocet10" => Some(Self::FontExocet10),
            "10ptf" | "formal10" | "fontformal10" => Some(Self::FontFormal10),
            "11ptf" | "formal11" | "fontformal11" => Some(Self::FontFormal11),
            "12ptf" | "formal12" | "fontformal12" => Some(Self::FontFormal12),
            "chat" | "ingamechat" | "fontingamechat" => Some(Self::FontInGameChat),
            _ => None,
        }
    }
}

/// Classic Diablo II UI text colors corresponding to `_profilesd.json`
/// `FontColor*` values and `ÿc0..ÿc;` inline escape codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClassicTextColor {
    White,
    Red,
    Green,
    Blue,
    Gold,
    Grey,
    Black,
    Tan,
    Orange,
    Yellow,
    DarkGreen,
    Purple,
    BrightWhite,
}

impl ClassicTextColor {
    /// Decodes the character immediately following `ÿc` (`\u{00ff}c`) in classic strings.
    pub const fn from_color_code(code: char) -> Option<Self> {
        match code {
            '0' => Some(Self::White),
            '1' => Some(Self::Red),
            '2' => Some(Self::Green),
            '3' => Some(Self::Blue),
            '4' => Some(Self::Gold),
            '5' => Some(Self::Grey),
            '6' => Some(Self::Black),
            '7' => Some(Self::Tan),
            '8' => Some(Self::Orange),
            '9' => Some(Self::Yellow),
            ':' | 'a' | 'A' => Some(Self::DarkGreen),
            ';' | 'p' | 'P' => Some(Self::Purple),
            '<' | '.' => Some(Self::BrightWhite),
            _ => None,
        }
    }

    /// Classic sRGB 8-bit color triplet matching `_profilesd.json` / Diablo II UI palette.
    #[inline]
    pub const fn rgb_u8(self) -> [u8; 3] {
        match self {
            Self::White => [255, 255, 255],
            Self::Red => [255, 77, 77],
            Self::Green => [0, 255, 0],
            Self::Blue => [105, 105, 255],
            Self::Gold => [195, 175, 113],
            Self::Grey => [128, 128, 128],
            Self::Black => [0, 0, 0],
            Self::Tan => [208, 194, 151],
            Self::Orange => [255, 168, 0],
            Self::Yellow => [255, 255, 100],
            Self::DarkGreen => [0, 128, 0],
            Self::Purple => [174, 0, 255],
            Self::BrightWhite => [255, 255, 255],
        }
    }

    /// Linearized `[r, g, b, 1.0]` RGBA multiplier in `[0.0, 1.0]` for tinted UI quads.
    #[inline]
    pub fn rgba_f32(self) -> [f32; 4] {
        self.rgba_with_alpha(1.0)
    }

    /// `[r, g, b, alpha]` RGBA multiplier in `[0.0, 1.0]`.
    #[inline]
    pub fn rgba_with_alpha(self, alpha: f32) -> [f32; 4] {
        let [r, g, b] = self.rgb_u8();
        [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, alpha]
    }
}

/// Splits `text` into contiguous `(color, slice)` runs honoring inline Diablo II
/// `ÿc<code>` (`\u{00ff}c<code>`) escape codes.
pub fn parse_color_runs(text: &str, default_color: ClassicTextColor) -> Vec<(ClassicTextColor, &str)> {
    const PREFIX: &str = "\u{00ff}c";
    if !text.contains(PREFIX) {
        return if text.is_empty() {
            Vec::new()
        } else {
            vec![(default_color, text)]
        };
    }

    let mut runs = Vec::new();
    let mut color = default_color;
    let mut rest = text;
    while let Some(idx) = rest.find(PREFIX) {
        if idx > 0 {
            runs.push((color, &rest[..idx]));
        }
        let after_prefix = &rest[idx + PREFIX.len()..];
        if let Some(code_ch) = after_prefix.chars().next() {
            if let Some(next_color) = ClassicTextColor::from_color_code(code_ch) {
                color = next_color;
            }
            rest = &after_prefix[code_ch.len_utf8()..];
        } else {
            rest = "";
            break;
        }
    }
    if !rest.is_empty() {
        runs.push((color, rest));
    }
    runs
}

/// One 14-byte glyph metric entry from a classic Diablo II `.tbl` font table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FontGlyphMetric {
    pub code: u16,
    pub unk0: u8,
    pub width: u8,
    pub height: u8,
    pub flags: u8,
    pub unk1: u8,
    pub unk2: u8,
    pub glyph_index: u16,
}

/// Parsed classic Diablo II `.tbl` bitmap font metric table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontTable {
    pub version: u16,
    pub cap_height: u8,
    pub max_width: u8,
    pub glyphs: Vec<FontGlyphMetric>,
    ascii_map: [Option<usize>; 256],
    extra_map: HashMap<u16, usize>,
}

impl FontTable {
    /// Parses a classic `.tbl` binary buffer (`"Woo!"` header + 14-byte records).
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < FONT_TBL_HEADER_SIZE {
            return Err(LegacyError::Truncated {
                offset: 0,
                expected: FONT_TBL_HEADER_SIZE,
                actual: bytes.len(),
            });
        }
        if &bytes[0..4] != FONT_TBL_MAGIC {
            return Err(LegacyError::InvalidHeader {
                format: "FontTBL",
                detail: format!("expected magic {:?}, got {:?}", FONT_TBL_MAGIC, &bytes[0..4]),
            });
        }
        let version = read_u16_le(bytes, 4)?;
        if version != 1 {
            return Err(LegacyError::InvalidHeader {
                format: "FontTBL",
                detail: format!("unsupported version {version}, expected 1"),
            });
        }
        let cap_height = bytes[8];
        let max_width = bytes[9];

        let payload_len = bytes.len() - FONT_TBL_HEADER_SIZE;
        let record_count = payload_len / FONT_TBL_RECORD_SIZE;
        if record_count == 0 {
            return Err(LegacyError::InvalidHeader {
                format: "FontTBL",
                detail: "font table contains no glyph metric records".into(),
            });
        }

        let mut glyphs = Vec::with_capacity(record_count);
        let mut ascii_map = [None; 256];
        let mut extra_map = HashMap::new();

        for i in 0..record_count {
            let off = FONT_TBL_HEADER_SIZE + i * FONT_TBL_RECORD_SIZE;
            let code = read_u16_le(bytes, off)?;
            let unk0 = bytes[off + 2];
            let width = bytes[off + 3];
            let height = bytes[off + 4];
            let flags = bytes[off + 5];
            let unk1 = bytes[off + 6];
            let unk2 = bytes[off + 7];
            let glyph_index = read_u16_le(bytes, off + 8)?;
            let rec = FontGlyphMetric {
                code,
                unk0,
                width,
                height,
                flags,
                unk1,
                unk2,
                glyph_index,
            };
            let idx = glyphs.len();
            glyphs.push(rec);
            if (code as usize) < 256 {
                ascii_map[code as usize].get_or_insert(idx);
            } else {
                extra_map.entry(code).or_insert(idx);
            }
        }

        Ok(Self {
            version,
            cap_height,
            max_width,
            glyphs,
            ascii_map,
            extra_map,
        })
    }

    /// Looks up the metric record for a 16-bit character code.
    #[inline]
    pub fn get_code(&self, code: u16) -> Option<FontGlyphMetric> {
        let idx = if (code as usize) < 256 {
            self.ascii_map[code as usize]
        } else {
            self.extra_map.get(&code).copied()
        }?;
        self.glyphs.get(idx).copied()
    }

    /// Looks up the metric record for a Unicode `char`, mapping common typographic
    /// punctuation to its Latin-1 equivalent when absent.
    #[inline]
    pub fn get_char(&self, ch: char) -> Option<FontGlyphMetric> {
        let mapped = map_to_classic_code(ch);
        self.get_code(mapped)
    }
}

#[inline]
fn map_to_classic_code(ch: char) -> u16 {
    let cp = ch as u32;
    if cp <= 0xFFFF {
        match ch {
            '\u{2018}' | '\u{2019}' => '\'' as u16,
            '\u{201C}' | '\u{201D}' => '"' as u16,
            '\u{2013}' | '\u{2014}' => '-' as u16,
            '\u{00A0}' => ' ' as u16,
            _ => cp as u16,
        }
    } else {
        '?' as u16
    }
}

/// Complete classic Diablo II bitmap font pairing `.tbl` glyph metrics with `.dc6` glyph bitmaps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassicBitmapFont {
    pub table: FontTable,
    pub dc6: Dc6,
    line_height: u32,
    space_width: u32,
}

impl ClassicBitmapFont {
    /// Parses both `.tbl` metric bytes and `.dc6` glyph sprite bytes.
    pub fn parse(tbl_bytes: &[u8], dc6_bytes: &[u8]) -> Result<Self> {
        let table = FontTable::parse(tbl_bytes)?;
        let dc6 = Dc6::parse(dc6_bytes)?;
        Ok(Self::from_parts(table, dc6))
    }

    /// Constructs a [`ClassicBitmapFont`] from pre-parsed [`FontTable`] and [`Dc6`].
    pub fn from_parts(table: FontTable, dc6: Dc6) -> Self {
        let max_glyph_h = (b'!'..=b'~')
            .filter_map(|c| {
                let m = table.get_code(u16::from(c))?;
                let frame_h = dc6
                    .frames
                    .get(usize::from(m.glyph_index))
                    .map_or(0, |f| f.height);
                Some(u32::from(m.height).max(frame_h))
            })
            .max()
            .unwrap_or_else(|| dc6.frames.iter().map(|f| f.height).max().unwrap_or(12));

        let line_height = if table.cap_height > 0 {
            u32::from(table.cap_height).max(max_glyph_h)
        } else {
            max_glyph_h.max(1)
        };

        let space_width = table
            .get_code(u16::from(b' '))
            .map(|m| u32::from(m.width))
            .filter(|&w| w > 0)
            .unwrap_or_else(|| {
                table
                    .get_code(u16::from(b'n'))
                    .or_else(|| table.get_code(u16::from(b'A')))
                    .map(|m| u32::from(m.width))
                    .filter(|&w| w > 0)
                    .unwrap_or((line_height / 3).max(3))
            });

        Self {
            table,
            dc6,
            line_height,
            space_width,
        }
    }

    /// Authentic vertical line height in classic pixels.
    #[inline]
    pub fn line_height(&self) -> u32 {
        self.line_height
    }

    /// Authentic space advance width in classic pixels.
    #[inline]
    pub fn space_width(&self) -> u32 {
        self.space_width
    }

    /// Looks up the metric record for `ch`, falling back to `'?'` for unknown non-space characters.
    pub fn glyph_metric(&self, ch: char) -> Option<FontGlyphMetric> {
        if ch == ' ' {
            return self.table.get_code(u16::from(b' '));
        }
        self.table
            .get_char(ch)
            .or_else(|| self.table.get_code(u16::from(b'?')))
    }

    /// Returns `(metric, dc6_frame_index, frame)` for `ch` if a non-empty glyph frame exists.
    pub fn glyph_frame(&self, ch: char) -> Option<(FontGlyphMetric, usize, &Dc6Frame)> {
        let metric = self.glyph_metric(ch)?;
        let idx = usize::from(metric.glyph_index);
        let frame = self.dc6.frames.get(idx)?;
        Some((metric, idx, frame))
    }

    /// Horizontal advance width of `ch` in classic pixels.
    pub fn glyph_advance(&self, ch: char) -> u32 {
        if ch == ' ' {
            return self.space_width;
        }
        if ch == '\t' {
            return self.space_width * 4;
        }
        if let Some(m) = self.glyph_metric(ch) {
            if m.width > 0 {
                return u32::from(m.width);
            }
            if let Some(frame) = self.dc6.frames.get(usize::from(m.glyph_index)) {
                if frame.width > 0 {
                    return frame.width;
                }
            }
        }
        self.space_width
    }

    /// Measures a single line of text in classic pixels `(width, height)`,
    /// ignoring `ÿc<code>` inline color escapes.
    pub fn measure_line(&self, text: &str) -> (u32, u32) {
        let mut width = 0u32;
        for (_, span) in parse_color_runs(text, ClassicTextColor::White) {
            for ch in span.chars() {
                if ch == '\r' || ch == '\n' {
                    continue;
                }
                width = width.saturating_add(self.glyph_advance(ch));
            }
        }
        (width, self.line_height)
    }

    /// Measures multi-line text (`'\n'` separated) in classic pixels `(max_width, total_height)`.
    pub fn measure_text(&self, text: &str, line_spacing: u32) -> (u32, u32) {
        if text.is_empty() {
            return (0, 0);
        }
        let mut max_w = 0u32;
        let mut lines = 0u32;
        for line in text.split('\n') {
            let (lw, _) = self.measure_line(line);
            max_w = max_w.max(lw);
            lines += 1;
        }
        let total_h = lines * self.line_height + lines.saturating_sub(1) * line_spacing;
        (max_w, total_h)
    }

    /// Word-wraps `text` into lines whose measured width does not exceed `max_width`
    /// classic pixels, preserving inline `ÿc<code>` colors across wrapped lines.
    pub fn wrap_text(&self, text: &str, max_width: u32) -> Vec<String> {
        if max_width == 0 {
            return text.split('\n').map(str::to_owned).collect();
        }
        let mut out = Vec::new();
        for raw_line in text.split('\n') {
            let (lw, _) = self.measure_line(raw_line);
            if lw <= max_width || raw_line.is_empty() {
                out.push(raw_line.to_owned());
                continue;
            }
            let mut current = String::new();
            let mut cur_w = 0u32;
            let mut active_escape: Option<String> = None;

            for word in raw_line.split(' ') {
                let (word_w, _) = self.measure_line(word);
                let space_w = if current.is_empty() { 0 } else { self.space_width };
                if !current.is_empty() && cur_w + space_w + word_w > max_width {
                    out.push(current);
                    current = active_escape.clone().unwrap_or_default();
                    cur_w = 0;
                }
                if !current.is_empty() && cur_w > 0 {
                    current.push(' ');
                    cur_w += self.space_width;
                }
                current.push_str(word);
                cur_w += word_w;
                if let Some(esc) = last_color_escape(word) {
                    active_escape = Some(esc);
                }
            }
            if !current.is_empty() {
                out.push(current);
            }
        }
        out
    }

    /// Computes the maximum non-zero grayscale luminance across all glyph frames
    /// under `palette`, used to normalize font glyphs into crisp tintable white+shadow RGBA8.
    pub fn peak_luminance(&self, palette: &Palette) -> u8 {
        let mut peak = 0u8;
        for frame in &self.dc6.frames {
            for &idx in &frame.pixels {
                if idx != 0 {
                    let [r, g, b] = palette.rgb(idx);
                    peak = peak.max(r.max(g).max(b));
                    if peak == 255 {
                        return 255;
                    }
                }
            }
        }
        peak
    }

    /// Converts one glyph DC6 frame into tintable grayscale RGBA8 (`idx == 0` transparent;
    /// non-zero pixels preserve dark outline/shadow shading while normalizing the brightest
    /// glyph stroke to `255` so multiplying by [`ClassicTextColor::rgba_f32`] reproduces
    /// authentic classic Diablo II colored bitmap typography).
    pub fn rasterize_frame_rgba(
        &self,
        frame_idx: usize,
        palette: &Palette,
        peak_lum: u8,
    ) -> Option<(u32, u32, Vec<u8>)> {
        let frame = self.dc6.frames.get(frame_idx)?;
        let w = frame.width;
        let h = frame.height;
        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
        for (i, &idx) in frame.pixels.iter().enumerate() {
            if idx == 0 {
                continue;
            }
            let v = if peak_lum == 0 {
                255u8
            } else {
                let [r, g, b] = palette.rgb(idx);
                let lum = r.max(g).max(b);
                ((u16::from(lum) * 255) / u16::from(peak_lum)).min(255) as u8
            };
            let o = i * 4;
            rgba[o] = v;
            rgba[o + 1] = v;
            rgba[o + 2] = v;
            rgba[o + 3] = 255;
        }
        Some((w, h, rgba))
    }

    /// Software-rasterizes a single line of text into a top-down RGBA8 buffer at `(x0, y0)`.
    /// Useful for pure-CPU verification and offline classic UI rendering tests.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_line_rgba(
        &self,
        palette: &Palette,
        text: &str,
        default_color: ClassicTextColor,
        dst_rgba: &mut [u8],
        dst_w: u32,
        dst_h: u32,
        x0: i32,
        y0: i32,
    ) {
        let peak_lum = self.peak_luminance(palette);
        let mut pen_x = x0;
        for (color, span) in parse_color_runs(text, default_color) {
            let [tr, tg, tb] = color.rgb_u8();
            for ch in span.chars() {
                if ch == '\r' || ch == '\n' {
                    continue;
                }
                if ch == ' ' {
                    pen_x += self.space_width as i32;
                    continue;
                }
                if ch == '\t' {
                    pen_x += (self.space_width * 4) as i32;
                    continue;
                }
                let advance = self.glyph_advance(ch) as i32;
                if let Some((_metric, _idx, frame)) = self.glyph_frame(ch) {
                    let gx0 = pen_x;
                    let gy0 = y0 + (self.line_height as i32 - frame.height as i32).max(0);
                    let fw = frame.width as usize;
                    let fh = frame.height as usize;
                    for fy in 0..fh {
                        let dy = gy0 + fy as i32;
                        if dy < 0 || dy >= dst_h as i32 {
                            continue;
                        }
                        for fx in 0..fw {
                            let dx = gx0 + fx as i32;
                            if dx < 0 || dx >= dst_w as i32 {
                                continue;
                            }
                            let idx = frame.pixels[fy * fw + fx];
                            if idx == 0 {
                                continue;
                            }
                            let v = if peak_lum == 0 {
                                255u16
                            } else {
                                let [r, g, b] = palette.rgb(idx);
                                let lum = r.max(g).max(b);
                                ((u16::from(lum) * 255) / u16::from(peak_lum)).min(255)
                            };
                            let o = ((dy as u32 * dst_w + dx as u32) * 4) as usize;
                            dst_rgba[o] = ((u16::from(tr) * v) / 255) as u8;
                            dst_rgba[o + 1] = ((u16::from(tg) * v) / 255) as u8;
                            dst_rgba[o + 2] = ((u16::from(tb) * v) / 255) as u8;
                            dst_rgba[o + 3] = 255;
                        }
                    }
                }
                pen_x += advance;
            }
        }
    }
}

fn last_color_escape(word: &str) -> Option<String> {
    const PREFIX: &str = "\u{00ff}c";
    let idx = word.rfind(PREFIX)?;
    let code_ch = word[idx + PREFIX.len()..].chars().next()?;
    ClassicTextColor::from_color_code(code_ch)?;
    Some(format!("{PREFIX}{code_ch}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dc6::Dc6Frame;

    fn build_test_tbl(cap_height: u8, entries: &[(u16, u8, u8, u16)]) -> Vec<u8> {
        let mut buf = Vec::with_capacity(FONT_TBL_HEADER_SIZE + 256 * FONT_TBL_RECORD_SIZE);
        buf.extend_from_slice(FONT_TBL_MAGIC);
        buf.extend_from_slice(&1u16.to_le_bytes()); // version
        buf.extend_from_slice(&0u16.to_le_bytes()); // unknown
        buf.push(cap_height);
        buf.push(16); // max_width
        buf.extend_from_slice(&0u16.to_le_bytes()); // reserved

        for code in 0..256u16 {
            let (w, h, glyph_idx) = entries
                .iter()
                .find(|&&(c, _, _, _)| c == code)
                .map(|&(_, w, h, g)| (w, h, g))
                .unwrap_or((0, 0, 0));
            buf.extend_from_slice(&code.to_le_bytes());
            buf.push(0); // unk0
            buf.push(w);
            buf.push(h);
            buf.push(1); // flags
            buf.push(0); // unk1
            buf.push(0); // unk2
            buf.extend_from_slice(&glyph_idx.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes()); // pad
        }
        assert_eq!(buf.len(), 3596);
        buf
    }

    fn build_test_font() -> ClassicBitmapFont {
        let tbl_bytes = build_test_tbl(
            12,
            &[
                (u16::from(b' '), 5, 12, 0),
                (u16::from(b'A'), 8, 10, 1),
                (u16::from(b'B'), 7, 10, 2),
                (u16::from(b'?'), 6, 10, 1),
            ],
        );
        let table = FontTable::parse(&tbl_bytes).expect("parse synthetic font tbl");
        let dc6 = Dc6 {
            version: 6,
            flags: 1,
            encoding: 0,
            termination: [0xEE; 4],
            directions: 1,
            frames_per_direction: 3,
            frames: vec![
                Dc6Frame {
                    flip: false,
                    width: 1,
                    height: 1,
                    offset_x: 0,
                    offset_y: 0,
                    pixels: vec![0],
                },
                // 'A': 4x4 with bright pixels (31) and shadow pixels (19)
                Dc6Frame {
                    flip: false,
                    width: 4,
                    height: 4,
                    offset_x: 0,
                    offset_y: 4,
                    pixels: vec![
                        0, 31, 31, 0,
                        31, 19, 19, 31,
                        31, 31, 31, 31,
                        31, 0, 0, 31,
                    ],
                },
                // 'B': 3x4 solid bright (31)
                Dc6Frame {
                    flip: false,
                    width: 3,
                    height: 4,
                    offset_x: 0,
                    offset_y: 4,
                    pixels: vec![31; 12],
                },
            ],
        };
        ClassicBitmapFont::from_parts(table, dc6)
    }

    #[test]
    fn tbl_parser_rejects_bad_magic_and_parses_3596_byte_table() {
        assert!(FontTable::parse(b"BAD!\x01\x00\x00\x00\x0c\x10\x00\x00").is_err());
        let bytes = build_test_tbl(16, &[(u16::from(b'A'), 10, 14, 65)]);
        let tbl = FontTable::parse(&bytes).expect("valid 3596-byte tbl");
        assert_eq!(tbl.version, 1);
        assert_eq!(tbl.cap_height, 16);
        assert_eq!(tbl.glyphs.len(), 256);
        let a = tbl.get_char('A').expect("'A' metric");
        assert_eq!(a.width, 10);
        assert_eq!(a.height, 14);
        assert_eq!(a.glyph_index, 65);
    }

    #[test]
    fn color_code_runs_and_measurement_strip_escapes() {
        let runs = parse_color_runs(
            "Plain \u{00ff}c4Unique\u{00ff}c3Magic\u{00ff}c1Red",
            ClassicTextColor::White,
        );
        assert_eq!(
            runs,
            vec![
                (ClassicTextColor::White, "Plain "),
                (ClassicTextColor::Gold, "Unique"),
                (ClassicTextColor::Blue, "Magic"),
                (ClassicTextColor::Red, "Red"),
            ]
        );

        let font = build_test_font();
        // 'A' = 8, ' ' = 5, 'B' = 7 -> 20px regardless of color escapes
        assert_eq!(font.measure_line("A B"), (20, 12));
        assert_eq!(font.measure_line("\u{00ff}c4A \u{00ff}c3B"), (20, 12));
        assert_eq!(font.measure_text("A B\nAA", 2), (20, 26));
    }

    #[test]
    fn wrap_text_preserves_color_escape_across_lines() {
        let font = build_test_font();
        let wrapped = font.wrap_text("\u{00ff}c4AA BB AA", 18);
        assert_eq!(wrapped.len(), 3);
        assert_eq!(wrapped[0], "\u{00ff}c4AA");
        assert_eq!(wrapped[1], "\u{00ff}c4BB");
        assert_eq!(wrapped[2], "\u{00ff}c4AA");
    }

    #[test]
    fn cpu_rasterizer_tints_bright_and_shadow_ramp_pixels() {
        let font = build_test_font();
        let mut pal = Palette::grayscale();
        pal.colors[19] = [64, 64, 64];
        pal.colors[31] = [240, 240, 240];

        let mut buf = vec![0u8; 32 * 16 * 4];
        font.draw_line_rgba(&pal, "\u{00ff}c4A", ClassicTextColor::White, &mut buf, 32, 16, 0, 0);

        // 'A' is 4x4 placed at y = 12 - 4 = 8; pixel (1, 0) in glyph is index 31 -> full Gold.
        let o_bright = ((8 * 32 + 1) * 4) as usize;
        assert_eq!(&buf[o_bright..o_bright + 4], &[195, 175, 113, 255]);
        // Pixel (1, 1) in glyph is index 19 -> darker shaded Gold (~64/240).
        let o_shadow = ((9 * 32 + 1) * 4) as usize;
        assert_eq!(buf[o_shadow + 3], 255);
        assert!(buf[o_shadow] > 0 && buf[o_shadow] < 100);
        // Pixel (0, 0) in glyph is index 0 -> transparent.
        let o_trans = ((8 * 32) * 4) as usize;
        assert_eq!(buf[o_trans + 3], 0);
    }

    #[test]
    fn layout_font_type_mapping_covers_all_classic_fonts() {
        for id in ClassicFontId::ALL {
            assert_eq!(ClassicFontId::from_layout_font_type(id.stem()), Some(id));
        }
        assert_eq!(ClassicFontId::from_layout_font_type("16pt"), Some(ClassicFontId::Font16));
        assert_eq!(ClassicFontId::from_layout_font_type("42pt"), Some(ClassicFontId::Font42));
        assert_eq!(ClassicFontId::from_layout_font_type("10ptF"), Some(ClassicFontId::FontFormal10));
        assert_eq!(ClassicFontId::from_layout_font_type("Chat"), Some(ClassicFontId::FontInGameChat));
    }
}
