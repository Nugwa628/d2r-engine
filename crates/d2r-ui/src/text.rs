//! ui text: the game's own font files (Exocet OTF, Formal and BlizzardGlobal TTF; see `assets.rs`) rasterized
//! with `ab_glyph` into one shared glyph atlas (white RGB, coverage in alpha).
//!
//! Size rule (STATIC, see [`PX_PER_POINT`]): pixels per em = pointSize x 100/72 x output height / 2160.
//! Style `spacing.kerning` multiplies the advance (HYPOTHESIS: D2R styles carry
//! `{"leading": 0.9, "kerning": 0.95}`); font kerning pairs from the `kern` table (ab_glyph; the
//! OTF's GPOS pairs are not applied: UNRESOLVED whether the game applies them).
//! Drop shadow: `DefaultDropShadow` (SOURCE: black a 200, offset 3,3 layout units) drawn first.
use crate::assets::{Assets, Face};
use crate::draw::{DrawList, Rect, Tex};
use ab_glyph::{Font, FontArc, GlyphId, PxScale, ScaleFont};
use std::collections::HashMap;

/// Pixels per layout `pointSize` unit at layout scale 1. STATIC (wiki Technical/UI font point size
/// rule): the game's FreeType size is(pointSize x scale x 100/72 + 0.5) px, with scale = output
/// height / 2160. It matches the pause menu's measured mean of about 1.39 and the item tooltip's 25 px em.
pub const PX_PER_POINT: f32 = 100. / 72.;

/// The em in output pixels of a layout `pointSize` at `scale` (output height / 2160, times any widget scale).
/// STATIC: the game passes(pointSize x scale x 100/72 + 0.5) to FreeType, which clamps it to at least 1.
pub fn em_px(size: f32, scale: f32) -> f32 {
    (size * scale * PX_PER_POINT + 0.5).floor().max(1.)
}

/// The em in layout units (2160 lines) of a layout `pointSize`, for line heights: multiply by the output scale.
/// STATIC: the game's line metrics set the FreeType size(pointSize x 100/72 + 0.5) without the output scale
/// and return the face's line height at that size. Our line heights stay 1 em (or the authored factor) of it.
pub fn layout_em(size: f32) -> f32 {
    (size * PX_PER_POINT + 0.5).floor().max(1.)
}

/// FreeType's grid-fitted height: `FT_PIX_ROUND(FT_MulFix(units, FT_DivFix(em << 6, upem)))` in whole pixels, for
/// `units` > 0 (the face height in font units) at the integer em `em`.
pub fn ft_height_px(units: i64, upem: i64, em: f32) -> f32 {
    let em = em.max(1.) as i64;
    let upem = upem.max(1);
    let y_scale = ((em << 22) + upem / 2) / upem; // FT_DivFix(em << 6, upem)
    let h = (units * y_scale + 0x8000) >> 16; // FT_MulFix
    (((h + 32) & !63) >> 6) as f32 // FT_PIX_ROUND
}
pub const ATLAS_W: u32 = 2048;
pub const ATLAS_H: u32 = 2048;

/// Cap on retained per-glyph dirty-rect entries before compacting the oldest half.
const MAX_EDIT_HISTORY: usize = 16_384;

fn next_atlas_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug)]
struct GlyphSlot {
    /// atlas rect
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    /// offset of the bitmap from the pen position on the baseline
    ox: f32,
    oy: f32,
}

/// Shared glyph atlas (one texture for all faces and sizes).
pub struct Atlas {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
    /// bumped on every inked glyph write; the GPU side uploads the dirty sub-rect since its last version
    pub version: u64,
    id: u64,
    slots: HashMap<(Face, u32, u16), Option<GlyphSlot>>,
    pen: [u32; 2],
    row_h: u32,
    /// append-only log of `(version, [x, y, w, h])` glyph writes in strictly increasing version order
    edits: Vec<(u64, [u32; 4])>,
    /// earliest version whose subsequent writes are all present in `edits`
    history_base: u64,
    pub full: bool,
}

impl Atlas {
    pub fn new() -> Self {
        Atlas {
            w: ATLAS_W,
            h: ATLAS_H,
            rgba: vec![0; (ATLAS_W * ATLAS_H * 4) as usize],
            version: 1,
            id: next_atlas_id(),
            slots: HashMap::new(),
            pen: [1, 1],
            row_h: 0,
            edits: Vec::new(),
            history_base: 1,
            full: false,
        }
    }

    /// Unique monotonic identifier for this atlas instance.
    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// Number of rows from the top of the atlas covering all shelf allocations so far.
    pub fn used_height(&self) -> u32 {
        self.pen[1].saturating_add(self.row_h).min(self.h)
    }

    fn record_dirty(&mut self, rect: [u32; 4]) {
        self.record_dirty_with_limit(rect, MAX_EDIT_HISTORY);
    }

    fn record_dirty_with_limit(&mut self, rect: [u32; 4], max_history: usize) {
        if rect[2] == 0 || rect[3] == 0 {
            return;
        }
        let x0 = rect[0].min(self.w);
        let y0 = rect[1].min(self.h);
        let x1 = rect[0].saturating_add(rect[2]).min(self.w);
        let y1 = rect[1].saturating_add(rect[3]).min(self.h);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        self.version += 1;
        if max_history > 0 && self.edits.len() >= max_history {
            let drop_n = (max_history / 2).max(1).min(self.edits.len());
            self.edits.drain(..drop_n);
            self.history_base = self.edits.first().map_or(self.version - 1, |(v, _)| v.saturating_sub(1));
        }
        self.edits.push((self.version, [x0, y0, x1 - x0, y1 - y0]));
    }

    /// Union bounding rect `[x, y, w, h]` of all glyph writes with `version > last_uploaded_version`.
    ///
    /// Returns `None` when `last_uploaded_version == self.version`. On initial upload
    /// (`last_uploaded_version == 0`) returns the active top band `[0, 0, self.w, active_h]`
    /// (or the full atlas if history was compacted or `version` was mutated externally).
    /// On version reset (`last_uploaded_version > self.version`) or history overflow
    /// (`last_uploaded_version < history_base`) returns the full atlas `[0, 0, self.w, self.h]`.
    pub fn dirty_rect_since(&self, last_uploaded_version: u64) -> Option<[u32; 4]> {
        if self.w == 0 || self.h == 0 || last_uploaded_version == self.version {
            return None;
        }
        let full = [0, 0, self.w, self.h];
        if last_uploaded_version > self.version {
            return Some(full);
        }
        let history_consistent = if self.version == self.history_base {
            self.edits.is_empty()
        } else {
            self.edits.last().is_some_and(|&(v, _)| v == self.version)
        };
        if !history_consistent {
            return Some(full);
        }
        if last_uploaded_version == 0 {
            if self.history_base > 1 {
                return Some(full);
            }
            let edits_h = self.edits.iter().map(|(_, r)| r[1].saturating_add(r[3])).max().unwrap_or(0);
            let active_h = self.used_height().max(edits_h).min(self.h).max(1);
            return Some([0, 0, self.w, active_h]);
        }
        if last_uploaded_version < self.history_base {
            return Some(full);
        }
        let start = self.edits.partition_point(|(v, _)| *v <= last_uploaded_version);
        let slice = &self.edits[start..];
        if slice.is_empty() {
            return Some(full);
        }
        let mut x0 = u32::MAX;
        let mut y0 = u32::MAX;
        let mut x1 = 0u32;
        let mut y1 = 0u32;
        for &(_, [x, y, w, h]) in slice {
            if w == 0 || h == 0 {
                continue;
            }
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x.saturating_add(w));
            y1 = y1.max(y.saturating_add(h));
        }
        let x0 = x0.min(self.w);
        let y0 = y0.min(self.h);
        let x1 = x1.min(self.w);
        let y1 = y1.min(self.h);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some([x0, y0, x1 - x0, y1 - y0])
    }

    fn alloc(&mut self, w: u32, h: u32) -> Option<[u32; 2]> {
        if self.pen[0] + w + 1 > self.w {
            self.pen = [1, self.pen[1] + self.row_h + 1];
            self.row_h = 0;
        }
        if self.pen[1] + h + 1 > self.h {
            self.full = true;
            return None;
        }
        let at = self.pen;
        self.pen[0] += w + 1;
        self.row_h = self.row_h.max(h);
        Some(at)
    }

    #[cfg(test)]
    pub(crate) fn alloc_and_fill_for_test(&mut self, w: u32, h: u32, pixel: [u8; 4]) -> Option<[u32; 4]> {
        if w == 0 || h == 0 {
            return None;
        }
        let at = self.alloc(w, h)?;
        let aw = self.w;
        for y in 0..h {
            for x in 0..w {
                let o = (((at[1] + y) * aw + at[0] + x) * 4) as usize;
                self.rgba[o..o + 4].copy_from_slice(&pixel);
            }
        }
        let rect = [at[0], at[1], w, h];
        self.record_dirty(rect);
        Some(rect)
    }
}

impl Default for Atlas {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VAlign {
    Top,
    Center,
    Bottom,
}

/// A resolved layout text style.
#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub face: Face,
    /// layout units (em)
    pub size: f32,
    pub color: [f32; 4],
    pub shadow: Option<([f32; 4], [f32; 2])>,
    pub kerning: f32,
    pub h: HAlign,
    pub v: VAlign,
    /// `options.lineWrap`: [`crate::ui::Ui::text`] breaks a text wider than its area at spaces (and at `\n`).
    pub wrap: bool,
    /// `spacing.leading` (default 1): the line advance factor of wrapped lines.
    pub leading: f32,
}

impl Style {
    pub fn new(face: Face, size: f32, color: [f32; 4]) -> Self {
        Style { face, size, color, shadow: None, kerning: 1., h: HAlign::Left, v: VAlign::Center, wrap: false, leading: 1. }
    }
    pub fn color(mut self, c: [f32; 4]) -> Self {
        self.color = c;
        self
    }
    pub fn align(mut self, h: HAlign, v: VAlign) -> Self {
        self.h = h;
        self.v = v;
        self
    }
    pub fn size(mut self, s: f32) -> Self {
        self.size = s;
        self
    }
}

#[derive(Clone, Copy, Debug)]
struct ShapedGlyph {
    x: f32,
    slot: GlyphSlot,
}

pub struct Fonts {
    faces: Vec<FontArc>,
    pub atlas: Atlas,
    shaped: Vec<ShapedGlyph>,
}

impl Fonts {
    pub fn new(assets: &Assets) -> Result<Self, String> {
        // shared handles: no font bytes are copied per Fonts (BlizzardGlobal is 8 MB)
        let faces = Face::ALL.into_iter().map(|f| assets.font(f).ok_or_else(|| format!("font {f:?}: not loaded"))).collect::<Result<_, _>>()?;
        Ok(Fonts { faces, atlas: Atlas::new(), shaped: Vec::new() })
    }

    #[cfg(test)]
    pub(crate) fn from_font_arc(font: FontArc) -> Self {
        let faces = vec![font; Face::COUNT];
        Fonts { faces, atlas: Atlas::new(), shaped: Vec::new() }
    }

    fn scale_for_face(font: &FontArc, em_px: f32) -> PxScale {
        let upem = font.units_per_em().unwrap_or(1000.);
        PxScale::from(em_px * font.height_unscaled() / upem)
    }

    #[cfg(test)]
    pub(crate) fn empty_for_test() -> Self {
        Fonts { faces: Vec::new(), atlas: Atlas::new(), shaped: Vec::new() }
    }

    fn scale(&self, face: Face, em_px: f32) -> PxScale {
        Self::scale_for_face(&self.faces[face as usize], em_px)
    }

    /// Pixel width of `text` at `em_px` pixels per em.
    pub fn measure(&self, face: Face, em_px: f32, kerning: f32, text: &str) -> f32 {
        let f = &self.faces[face as usize];
        let sf = f.as_scaled(self.scale(face, em_px));
        let mut w = 0.;
        let mut prev: Option<GlyphId> = None;
        for ch in text.chars() {
            let g = sf.glyph_id(ch);
            if let Some(p) = prev {
                w += sf.kern(p, g);
            }
            w += sf.h_advance(g) * kerning;
            prev = Some(g);
        }
        w
    }

    /// Ink bounds `[x0, y0, x1, y1]` (pixels) of one line at `em_px`, relative to the pen on the baseline (y down),
    /// placed like [`Fonts::draw`] places the glyphs. None for a line without ink.
    pub fn ink(&self, face: Face, em_px: f32, kerning: f32, text: &str) -> Option<[f32; 4]> {
        let f = &self.faces[face as usize];
        let scale = self.scale(face, em_px);
        let sf = f.as_scaled(scale);
        let mut x = 0.;
        let mut prev: Option<GlyphId> = None;
        let mut out: Option<[f32; 4]> = None;
        for ch in text.chars() {
            let g = sf.glyph_id(ch);
            if let Some(p) = prev {
                x += sf.kern(p, g);
            }
            if let Some(og) = f.outline_glyph(g.with_scale_and_position(scale, ab_glyph::point(0., 0.))) {
                let b = og.px_bounds();
                let r = [x + b.min.x, b.min.y, x + b.max.x, b.max.y];
                out = Some(out.map_or(r, |o| [o[0].min(r[0]), o[1].min(r[1]), o[2].max(r[2]), o[3].max(r[3])]));
            }
            x += sf.h_advance(g) * kerning;
            prev = Some(g);
        }
        out
    }

    /// FreeType's `size->metrics.height` in pixels at the integer em `em` (STATIC, wiki Technical/UI font point size
    /// rule): the face height (ascender - descender + line gap, font units, as FreeType reads it from `hhea` or, with
    /// `USE_TYPO_METRICS`, OS/2) scaled in 16.16 / 26.6 fixed point and rounded to a whole pixel (`FT_PIX_ROUND`).
    pub fn line_height(&self, face: Face, em: f32) -> f32 {
        let f = &self.faces[face as usize];
        let units = f.ascent_unscaled() - f.descent_unscaled() + f.line_gap_unscaled();
        ft_height_px(units.round() as i64, f.units_per_em().unwrap_or(1000.) as i64, em)
    }

    /// Ascent / descent (pixels) at `em_px`.
    pub fn metrics(&self, face: Face, em_px: f32) -> (f32, f32) {
        let sf = self.faces[face as usize].as_scaled(self.scale(face, em_px));
        (sf.ascent(), sf.descent())
    }

    fn slot_for_face(
        font: &FontArc,
        atlas: &mut Atlas,
        face: Face,
        size_key: u32,
        slot_scale: PxScale,
        g: GlyphId,
    ) -> Option<GlyphSlot> {
        let key = (face, size_key, g.0);
        if let Some(s) = atlas.slots.get(&key) {
            return *s;
        }
        let out = font.outline_glyph(g.with_scale_and_position(slot_scale, ab_glyph::point(0., 0.))).and_then(|og| {
            let b = og.px_bounds();
            let (w, h) = (b.width().ceil() as u32, b.height().ceil() as u32);
            if w == 0 || h == 0 {
                return None;
            }
            let at = atlas.alloc(w, h)?;
            let aw = atlas.w;
            let buf = &mut atlas.rgba;
            og.draw(|x, y, c| {
                let o = (((at[1] + y) * aw + at[0] + x) * 4) as usize;
                buf[o] = 255;
                buf[o + 1] = 255;
                buf[o + 2] = 255;
                buf[o + 3] = (c.clamp(0., 1.) * 255.).round() as u8;
            });
            atlas.record_dirty([at[0], at[1], w, h]);
            Some(GlyphSlot { x: at[0], y: at[1], w, h, ox: b.min.x, oy: b.min.y })
        });
        atlas.slots.insert(key, out);
        out
    }

    fn emit_shaped(list: &mut DrawList, shaped: &[ShapedGlyph], pen: [f32; 2], color: [f32; 4]) {
        if color[3] <= 0. {
            return;
        }
        for &ShapedGlyph { x: gx, slot: s } in shaped {
            let dx = (pen[0] + gx + s.ox).round();
            let dy = (pen[1] + s.oy).round();
            list.quad(
                Tex::Glyphs,
                [s.x as f32, s.y as f32, s.w as f32, s.h as f32],
                [dx, dy, s.w as f32, s.h as f32],
                color,
            );
        }
    }

    /// Draws one line; `scale` = output height / 2160. Returns the drawn width (pixels).
    pub fn draw(&mut self, list: &mut DrawList, text: &str, style: &Style, area: Rect, scale: f32) -> f32 {
        self.draw_bounds(list, text, style, area, scale).0
    }

    /// [`Fonts::draw`], also returning the bounds of the glyph quads it put into `list` (the shadow's included, after
    /// the list's clip); None when it added none. presentation-client HOOK: hit tests of drawn text (the hireling
    /// party frame's name) use exactly the drawn pixels.
    pub fn draw_bounds(&mut self, list: &mut DrawList, text: &str, style: &Style, area: Rect, scale: f32) -> (f32, Option<Rect>) {
        let start = list.quads.len();
        let em = em_px(style.size, scale);
        let f = &self.faces[style.face as usize];
        let sf = f.as_scaled(Self::scale_for_face(f, em));
        let (asc, desc) = (sf.ascent(), sf.descent());
        let size_key = (em * 4.).round() as u32;
        let slot_scale = Self::scale_for_face(f, size_key as f32 / 4.);

        self.shaped.clear();
        let mut width = 0.;
        let mut prev: Option<GlyphId> = None;
        for ch in text.chars() {
            let g = sf.glyph_id(ch);
            if let Some(p) = prev {
                width += sf.kern(p, g);
            }
            if let Some(slot) = Self::slot_for_face(f, &mut self.atlas, style.face, size_key, slot_scale, g) {
                self.shaped.push(ShapedGlyph { x: width, slot });
            }
            width += sf.h_advance(g) * style.kerning;
            prev = Some(g);
        }

        let x = match style.h {
            HAlign::Left => area.x,
            HAlign::Center => area.x + (area.w - width) * 0.5,
            HAlign::Right => area.right() - width,
        };
        let line_h = asc - desc;
        let top = match style.v {
            VAlign::Top => area.y,
            VAlign::Center => area.y + (area.h - line_h) * 0.5,
            VAlign::Bottom => area.bottom() - line_h,
        };
        let baseline = top + asc;
        if let Some((c, off)) = style.shadow {
            Self::emit_shaped(
                list,
                &self.shaped,
                [x + off[0] * scale, baseline + off[1] * scale],
                [c[0], c[1], c[2], c[3] * style.color[3]],
            );
        }
        Self::emit_shaped(list, &self.shaped, [x, baseline], style.color);
        let bounds = list.quads[start..].iter().map(|q| q.dst).reduce(|a, b| {
            let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
            [x0, y0, (a[0] + a[2]).max(b[0] + b[2]) - x0, (a[1] + a[3]).max(b[1] + b[3]) - y0]
        });
        (width, bounds.map(|d| Rect::new(d[0], d[1], d[2], d[3])))
    }
}

#[cfg(test)]
mod point_size_tests {
    use super::{em_px, ft_height_px, layout_em, PX_PER_POINT};

    #[test]
    fn point_size_rule_is_the_games() {
        assert_eq!(PX_PER_POINT, 100. / 72.);
        let em = |pt: f32, h: f32| (pt * h / 2160. * PX_PER_POINT + 0.5).floor();
        assert_eq!(em(38., 2160.), 53.);
        assert_eq!(em(38., 1080.), 26.);
        assert_eq!(em(36., 1080.), 25.); // the item tooltip's measured 25 px em
        for (pt, h) in [(38., 2160.), (38., 1080.), (36., 1080.), (26., 1440.), (18., 1125.)] {
            assert_eq!(em_px(pt, h / 2160.), em(pt, h));
        }
        assert_eq!(em_px(0., 0.5), 1.);
        // line heights round at the layout size: 26 pt is 36 layout units (36.1), 40 pt is 56 (55.6)
        assert_eq!((layout_em(26.), layout_em(36.), layout_em(40.)), (36., 50., 56.));
        // Exocet's face height is 1080 of 1000 units: 27 px at a 25 px em (the tooltip's measured 27.04 px pitch at
        // 1080 lines), 54 layout units at the 36 pt layout em of 50
        assert_eq!((ft_height_px(1080, 1000, 25.), ft_height_px(1080, 1000, 50.)), (27., 54.));
        assert_eq!((ft_height_px(1080, 1000, 18.), ft_height_px(1080, 1000, 36.)), (19., 39.));
    }

    /// Installed fonts (skipped without them): the line height of the item tooltip style.
    #[test]
    fn installed_exocet_line_height_is_the_tooltip_pitch() {
        let (_assets, fonts) = crate::frontend::testing::installed();
        assert_eq!(fonts.line_height(crate::assets::Face::Exocet, 25.), 27.);
        assert_eq!(fonts.line_height(crate::assets::Face::Exocet, layout_em(36.)) * 0.5, 27.);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{em_px, ATLAS_H, ATLAS_W, Atlas, Fonts, HAlign, Style, VAlign};
    use crate::assets::Face;
    use crate::draw::{raster, DrawList, Rect, Tex};
    use ab_glyph::{Font, FontArc, GlyphId, ScaleFont};

    fn build_synthetic_ttf() -> Vec<u8> {
        let num_glyphs: u16 = 97;
        let glyph_id_of = |ch: char| -> u16 {
            match ch {
                '\u{0020}'..='\u{007E}' => (ch as u16) - 0x0020 + 1,
                '\u{00FF}' => 96,
                _ => 0,
            }
        };

        let mut glyf = Vec::<u8>::new();
        let mut loca = Vec::<u8>::new();
        let mut hmtx = Vec::<u8>::new();

        for gid in 0..num_glyphs {
            loca.extend_from_slice(&((glyf.len() / 2) as u16).to_be_bytes());
            let ch = match gid {
                1..=95 => char::from_u32(0x20 + (gid - 1) as u32),
                96 => Some('ÿ'),
                _ => None,
            };
            let adv: u16 = match ch {
                Some(' ') => 300,
                Some('i' | 'l' | 'I' | '.' | ',' | ':') => 350,
                Some('W' | 'M' | 'm' | 'w') => 800,
                Some('0'..='9') => 550,
                Some(_) => 600,
                None => 500,
            };
            let lsb: i16 = if gid >= 2 { 40 } else { 0 };
            hmtx.extend_from_slice(&adv.to_be_bytes());
            hmtx.extend_from_slice(&lsb.to_be_bytes());

            if gid >= 2 {
                let x0: i16 = 40;
                let x1: i16 = (adv as i16) - 40;
                let y0: i16 = 0;
                let y1: i16 = 600 + ((gid % 3) as i16) * 40;
                glyf.extend_from_slice(&1i16.to_be_bytes());
                glyf.extend_from_slice(&x0.to_be_bytes());
                glyf.extend_from_slice(&y0.to_be_bytes());
                glyf.extend_from_slice(&x1.to_be_bytes());
                glyf.extend_from_slice(&y1.to_be_bytes());
                glyf.extend_from_slice(&3u16.to_be_bytes());
                glyf.extend_from_slice(&0u16.to_be_bytes());
                glyf.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]);
                for dx in [x0, 0, x1 - x0, 0] {
                    glyf.extend_from_slice(&dx.to_be_bytes());
                }
                for dy in [y0, y1 - y0, 0, -(y1 - y0)] {
                    glyf.extend_from_slice(&dy.to_be_bytes());
                }
            }
        }
        loca.extend_from_slice(&((glyf.len() / 2) as u16).to_be_bytes());

        let mut head = Vec::<u8>::with_capacity(54);
        head.extend_from_slice(&1u16.to_be_bytes());
        head.extend_from_slice(&0u16.to_be_bytes());
        head.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        head.extend_from_slice(&0u32.to_be_bytes());
        head.extend_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
        head.extend_from_slice(&0u16.to_be_bytes());
        head.extend_from_slice(&1000u16.to_be_bytes());
        head.extend_from_slice(&0i64.to_be_bytes());
        head.extend_from_slice(&0i64.to_be_bytes());
        head.extend_from_slice(&0i16.to_be_bytes());
        head.extend_from_slice(&(-200i16).to_be_bytes());
        head.extend_from_slice(&800i16.to_be_bytes());
        head.extend_from_slice(&880i16.to_be_bytes());
        head.extend_from_slice(&0u16.to_be_bytes());
        head.extend_from_slice(&8u16.to_be_bytes());
        head.extend_from_slice(&2i16.to_be_bytes());
        head.extend_from_slice(&0i16.to_be_bytes());
        head.extend_from_slice(&0i16.to_be_bytes());

        let mut hhea = Vec::<u8>::with_capacity(36);
        hhea.extend_from_slice(&1u16.to_be_bytes());
        hhea.extend_from_slice(&0u16.to_be_bytes());
        hhea.extend_from_slice(&880i16.to_be_bytes());
        hhea.extend_from_slice(&(-200i16).to_be_bytes());
        hhea.extend_from_slice(&0i16.to_be_bytes());
        hhea.extend_from_slice(&800u16.to_be_bytes());
        hhea.extend_from_slice(&0i16.to_be_bytes());
        hhea.extend_from_slice(&0i16.to_be_bytes());
        hhea.extend_from_slice(&800i16.to_be_bytes());
        hhea.extend_from_slice(&1i16.to_be_bytes());
        hhea.extend_from_slice(&0i16.to_be_bytes());
        hhea.extend_from_slice(&0i16.to_be_bytes());
        hhea.extend_from_slice(&[0u8; 8]);
        hhea.extend_from_slice(&0i16.to_be_bytes());
        hhea.extend_from_slice(&num_glyphs.to_be_bytes());

        let mut maxp = Vec::<u8>::with_capacity(32);
        maxp.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        maxp.extend_from_slice(&num_glyphs.to_be_bytes());
        maxp.extend_from_slice(&4u16.to_be_bytes());
        maxp.extend_from_slice(&1u16.to_be_bytes());
        maxp.extend_from_slice(&0u16.to_be_bytes());
        maxp.extend_from_slice(&0u16.to_be_bytes());
        maxp.extend_from_slice(&1u16.to_be_bytes());
        maxp.extend_from_slice(&[0u8; 16]);

        let mut cmap = Vec::<u8>::new();
        cmap.extend_from_slice(&0u16.to_be_bytes());
        cmap.extend_from_slice(&1u16.to_be_bytes());
        cmap.extend_from_slice(&3u16.to_be_bytes());
        cmap.extend_from_slice(&1u16.to_be_bytes());
        cmap.extend_from_slice(&12u32.to_be_bytes());
        let seg_count: u16 = 3;
        let sub_len: u16 = 14 + seg_count * 8 + 2;
        cmap.extend_from_slice(&4u16.to_be_bytes());
        cmap.extend_from_slice(&sub_len.to_be_bytes());
        cmap.extend_from_slice(&0u16.to_be_bytes());
        cmap.extend_from_slice(&(seg_count * 2).to_be_bytes());
        cmap.extend_from_slice(&4u16.to_be_bytes());
        cmap.extend_from_slice(&1u16.to_be_bytes());
        cmap.extend_from_slice(&2u16.to_be_bytes());
        for end in [0x007Eu16, 0x00FF, 0xFFFF] {
            cmap.extend_from_slice(&end.to_be_bytes());
        }
        cmap.extend_from_slice(&0u16.to_be_bytes());
        for start in [0x0020u16, 0x00FF, 0xFFFF] {
            cmap.extend_from_slice(&start.to_be_bytes());
        }
        for delta in [(1i32 - 0x20) as i16, (96i32 - 0xFF) as i16, 1i16] {
            cmap.extend_from_slice(&delta.to_be_bytes());
        }
        for _ in 0..seg_count {
            cmap.extend_from_slice(&0u16.to_be_bytes());
        }

        let mut pairs: Vec<(u16, u16, i16)> = vec![
            (glyph_id_of('A'), glyph_id_of('V'), -120),
            (glyph_id_of('F'), glyph_id_of('a'), -60),
            (glyph_id_of('T'), glyph_id_of('o'), -80),
            (glyph_id_of('W'), glyph_id_of('e'), -70),
        ];
        pairs.sort_by_key(|&(l, r, _)| ((l as u32) << 16) | (r as u32));
        let mut kern = Vec::<u8>::new();
        kern.extend_from_slice(&0u16.to_be_bytes());
        kern.extend_from_slice(&1u16.to_be_bytes());
        let sub_len = (14 + pairs.len() * 6) as u16;
        kern.extend_from_slice(&0u16.to_be_bytes());
        kern.extend_from_slice(&sub_len.to_be_bytes());
        kern.extend_from_slice(&1u16.to_be_bytes());
        kern.extend_from_slice(&(pairs.len() as u16).to_be_bytes());
        kern.extend_from_slice(&24u16.to_be_bytes());
        kern.extend_from_slice(&2u16.to_be_bytes());
        kern.extend_from_slice(&0u16.to_be_bytes());
        for (l, r, v) in pairs {
            kern.extend_from_slice(&l.to_be_bytes());
            kern.extend_from_slice(&r.to_be_bytes());
            kern.extend_from_slice(&v.to_be_bytes());
        }

        let tables: [([u8; 4], Vec<u8>); 8] = [
            (*b"cmap", cmap),
            (*b"glyf", glyf),
            (*b"head", head),
            (*b"hhea", hhea),
            (*b"hmtx", hmtx),
            (*b"kern", kern),
            (*b"loca", loca),
            (*b"maxp", maxp),
        ];

        let mut out = Vec::<u8>::new();
        out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        out.extend_from_slice(&(tables.len() as u16).to_be_bytes());
        out.extend_from_slice(&128u16.to_be_bytes());
        out.extend_from_slice(&3u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());

        let mut offset = 12 + tables.len() * 16;
        for (tag, data) in &tables {
            let sum = data
                .chunks(4)
                .fold(0u32, |acc, c| {
                    let mut b = [0u8; 4];
                    b[..c.len()].copy_from_slice(c);
                    acc.wrapping_add(u32::from_be_bytes(b))
                });
            out.extend_from_slice(tag);
            out.extend_from_slice(&sum.to_be_bytes());
            out.extend_from_slice(&(offset as u32).to_be_bytes());
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            offset += (data.len() + 3) & !3;
        }
        for (_, data) in &tables {
            out.extend_from_slice(data);
            while out.len() % 4 != 0 {
                out.push(0);
            }
        }
        out
    }

    pub(crate) fn synthetic_test_fonts() -> Fonts {
        let font = FontArc::try_from_vec(build_synthetic_ttf()).expect("valid synthetic TTF");
        Fonts::from_font_arc(font)
    }

    fn draw_bounds_multi_pass_ref(
        fonts: &mut Fonts,
        list: &mut DrawList,
        text: &str,
        style: &Style,
        area: Rect,
        scale: f32,
    ) -> (f32, Option<Rect>) {
        let start = list.quads.len();
        let em = em_px(style.size, scale);
        let width = fonts.measure(style.face, em, style.kerning, text);
        let (asc, desc) = fonts.metrics(style.face, em);
        let x = match style.h {
            HAlign::Left => area.x,
            HAlign::Center => area.x + (area.w - width) * 0.5,
            HAlign::Right => area.right() - width,
        };
        let line_h = asc - desc;
        let top = match style.v {
            VAlign::Top => area.y,
            VAlign::Center => area.y + (area.h - line_h) * 0.5,
            VAlign::Bottom => area.bottom() - line_h,
        };
        let baseline = top + asc;
        let emit_line = |fonts: &mut Fonts, list: &mut DrawList, pen: [f32; 2], color: [f32; 4]| {
            let f = fonts.faces[style.face as usize].clone();
            let sf = f.as_scaled(fonts.scale(style.face, em));
            let size_key = (em * 4.).round() as u32;
            let slot_scale = fonts.scale(style.face, size_key as f32 / 4.);
            let mut cur_x = pen[0];
            let mut prev: Option<GlyphId> = None;
            for ch in text.chars() {
                let g = sf.glyph_id(ch);
                if let Some(p) = prev {
                    cur_x += sf.kern(p, g);
                }
                if let Some(s) = Fonts::slot_for_face(&f, &mut fonts.atlas, style.face, size_key, slot_scale, g) {
                    let dx = (cur_x + s.ox).round();
                    let dy = (pen[1] + s.oy).round();
                    list.quad(
                        Tex::Glyphs,
                        [s.x as f32, s.y as f32, s.w as f32, s.h as f32],
                        [dx, dy, s.w as f32, s.h as f32],
                        color,
                    );
                }
                cur_x += sf.h_advance(g) * style.kerning;
                prev = Some(g);
            }
        };
        if let Some((c, off)) = style.shadow {
            emit_line(fonts, list, [x + off[0] * scale, baseline + off[1] * scale], [c[0], c[1], c[2], c[3] * style.color[3]]);
        }
        emit_line(fonts, list, [x, baseline], style.color);
        let bounds = list.quads[start..].iter().map(|q| q.dst).reduce(|a, b| {
            let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
            [x0, y0, (a[0] + a[2]).max(b[0] + b[2]) - x0, (a[1] + a[3]).max(b[1] + b[3]) - y0]
        });
        (width, bounds.map(|d| Rect::new(d[0], d[1], d[2], d[3])))
    }

    #[test]
    fn single_pass_shadowed_draw_bounds_matches_multi_pass_reference() {
        let mut actual_fonts = synthetic_test_fonts();
        let mut ref_fonts = synthetic_test_fonts();

        let area = Rect::new(24.0, 16.0, 320.0, 64.0);
        let shadow_color = [0.0, 0.0, 0.0, 200.0 / 255.0];
        let shadow_offset = [3.0, 3.0];

        let cases = [
            ("AVATAR To Fallen We", HAlign::Left, VAlign::Top, 1.0, 0.5, Some((shadow_color, shadow_offset)), [1.0, 0.85, 0.4, 1.0], None),
            ("AVATAR To Fallen We", HAlign::Center, VAlign::Center, 0.95, 0.5, Some((shadow_color, shadow_offset)), [1.0, 1.0, 1.0, 0.75], None),
            ("AVATAR To Fallen We", HAlign::Right, VAlign::Bottom, 0.95, 0.75, Some((shadow_color, shadow_offset)), [0.8, 0.9, 1.0, 1.0], Some(Rect::new(40.0, 20.0, 220.0, 50.0))),
            ("Shadowless Line", HAlign::Center, VAlign::Center, 1.0, 1.0, None, [0.9, 0.9, 0.9, 1.0], None),
            ("     ", HAlign::Center, VAlign::Center, 1.0, 0.5, Some((shadow_color, shadow_offset)), [1.0; 4], None),
            ("", HAlign::Left, VAlign::Top, 1.0, 0.5, Some((shadow_color, shadow_offset)), [1.0; 4], None),
        ];

        for (text, h, v, kerning, scale, shadow, color, clip) in cases {
            let mut style = Style::new(Face::Exocet, 36.0, color).align(h, v);
            style.kerning = kerning;
            style.shadow = shadow;

            let mut actual_list = DrawList::new();
            let mut ref_list = DrawList::new();
            if let Some(c) = clip {
                actual_list.push_clip(c);
                ref_list.push_clip(c);
            }

            let (actual_w, actual_b) = actual_fonts.draw_bounds(&mut actual_list, text, &style, area, scale);
            let (ref_w, ref_b) = draw_bounds_multi_pass_ref(&mut ref_fonts, &mut ref_list, text, &style, area, scale);

            assert_eq!(actual_w, actual_fonts.measure(style.face, em_px(style.size, scale), style.kerning, text));
            assert_eq!(actual_w, ref_w, "width mismatch for {text:?}");
            assert_eq!(actual_b, ref_b, "bounds mismatch for {text:?}");
            assert_eq!(actual_list.quads.len(), ref_list.quads.len(), "quad count mismatch for {text:?}");

            if shadow.is_some() && !actual_list.quads.is_empty() {
                let half = actual_list.quads.len() / 2;
                let expected_shadow_tint = [shadow_color[0], shadow_color[1], shadow_color[2], shadow_color[3] * color[3]];
                assert!(actual_list.quads[..half].iter().all(|q| q.tint == expected_shadow_tint));
                assert!(actual_list.quads[half..].iter().all(|q| q.tint == color));
            }

            for (i, (a, r)) in actual_list.quads.iter().zip(ref_list.quads.iter()).enumerate() {
                assert_eq!(a.tex.key(), r.tex.key(), "tex mismatch at quad {i} for {text:?}");
                assert_eq!(a.src, r.src, "src UV mismatch at quad {i} for {text:?}");
                assert_eq!(a.dst, r.dst, "dst rect mismatch at quad {i} for {text:?}");
                assert_eq!(a.tint, r.tint, "tint mismatch at quad {i} for {text:?}");
                assert_eq!(a.hsv, r.hsv, "hsv mismatch at quad {i} for {text:?}");
            }

            let (rw, rh) = (400u32, 100u32);
            let mut actual_px = vec![0u8; (rw * rh * 4) as usize];
            let mut ref_px = vec![0u8; (rw * rh * 4) as usize];
            raster(&actual_list, &actual_fonts.atlas, &mut actual_px, rw, rh);
            raster(&ref_list, &ref_fonts.atlas, &mut ref_px, rw, rh);
            assert_eq!(actual_px, ref_px, "rasterized pixels differ for {text:?}");
        }
    }

    #[test]
    fn empty_rects_do_not_bump_version_or_record_dirty_history() {
        let mut atlas = Atlas::new();
        let v0 = atlas.version;
        atlas.record_dirty([10, 10, 0, 16]);
        atlas.record_dirty([10, 10, 16, 0]);
        atlas.record_dirty([0, 0, 0, 0]);
        assert_eq!(atlas.version, v0);
        assert!(atlas.edits.is_empty());
        assert_eq!(atlas.dirty_rect_since(v0), None);
    }

    #[test]
    fn single_new_glyph_yields_tight_dirty_sub_rect() {
        let mut atlas = Atlas::new();
        let v0 = atlas.version;
        let rect = atlas.alloc_and_fill_for_test(16, 20, [255, 255, 255, 200]).expect("glyph fits");
        assert_eq!(rect, [1, 1, 16, 20]);
        assert_eq!(atlas.version, v0 + 1);
        let dirty = atlas.dirty_rect_since(v0).expect("dirty rect present");
        assert_eq!(dirty, [1, 1, 16, 20]);
        let full_bytes = (ATLAS_W * ATLAS_H * 4) as usize;
        let dirty_bytes = (dirty[2] * dirty[3] * 4) as usize;
        assert_eq!(dirty_bytes, 1280);
        assert!(dirty_bytes * 1000 < full_bytes, "expected tight dirty rect, got {dirty_bytes} vs {full_bytes}");
        assert_eq!(atlas.dirty_rect_since(atlas.version), None);
    }

    #[test]
    fn multiple_renderers_receive_exact_union_of_missed_glyphs() {
        let mut atlas = Atlas::new();
        let r0 = atlas.alloc_and_fill_for_test(10, 12, [255, 255, 255, 100]).unwrap();
        assert_eq!(r0, [1, 1, 10, 12]);
        let v1 = atlas.version;

        // Both renderers synced to v1
        let mut r1_ver = v1;
        let mut r2_ver = v1;

        let g2 = atlas.alloc_and_fill_for_test(14, 16, [255, 255, 255, 150]).unwrap();
        assert_eq!(g2, [12, 1, 14, 16]);
        let v2 = atlas.version;

        // Renderer 1 uploads g2 while renderer 2 lags behind at v1
        assert_eq!(atlas.dirty_rect_since(r1_ver), Some([12, 1, 14, 16]));
        r1_ver = v2;

        let g3 = atlas.alloc_and_fill_for_test(8, 20, [255, 255, 255, 220]).unwrap();
        assert_eq!(g3, [27, 1, 8, 20]);
        let v3 = atlas.version;

        // Renderer 1 only needs g3; renderer 2 needs the exact union of g2 and g3
        assert_eq!(atlas.dirty_rect_since(r1_ver), Some([27, 1, 8, 20]));
        assert_eq!(atlas.dirty_rect_since(r2_ver), Some([12, 1, 23, 20]));
        r1_ver = v3;
        r2_ver = v3;
        assert_eq!(atlas.dirty_rect_since(r1_ver), None);
        assert_eq!(atlas.dirty_rect_since(r2_ver), None);
    }

    #[test]
    fn shelf_row_wrap_union_spans_both_rows_cleanly() {
        let mut atlas = Atlas::new();
        // Place a glyph near the right edge of row 1
        atlas.pen = [ATLAS_W - 20, 1];
        atlas.row_h = 18;
        let v_before = atlas.version;
        let right_edge = atlas.alloc_and_fill_for_test(16, 18, [255, 255, 255, 180]).unwrap();
        assert_eq!(right_edge, [ATLAS_W - 20, 1, 16, 18]);
        let v_after_row1 = atlas.version;

        // Next glyph wraps onto row 2 at x = 1, y = 20
        let wrapped = atlas.alloc_and_fill_for_test(14, 16, [255, 255, 255, 240]).unwrap();
        assert_eq!(wrapped, [1, 20, 14, 16]);

        // Renderer synced after row 1 gets only the tiny row 2 glyph
        assert_eq!(atlas.dirty_rect_since(v_after_row1), Some([1, 20, 14, 16]));
        // Renderer lagging across the wrap gets the bounding union across both rows
        let union = atlas.dirty_rect_since(v_before).unwrap();
        assert_eq!(union, [1, 1, (ATLAS_W - 20 + 16) - 1, (20 + 16) - 1]);
    }

    #[test]
    fn initial_upload_reset_and_overflow_cover_active_or_full_atlas() {
        let mut atlas = Atlas::new();
        let g = atlas.alloc_and_fill_for_test(18, 24, [255, 255, 255, 255]).unwrap();
        assert_eq!(g, [1, 1, 18, 24]);

        // Initial bootstrap (last_uploaded_version == 0) covers the active band
        let initial = atlas.dirty_rect_since(0).unwrap();
        assert_eq!(initial, [0, 0, ATLAS_W, 25]);
        assert!(initial[0] <= g[0] && initial[1] <= g[1]);
        assert!(initial[0] + initial[2] >= g[0] + g[2] && initial[1] + initial[3] >= g[1] + g[3]);

        // Version ahead of atlas (reset) falls back to full atlas
        assert_eq!(atlas.dirty_rect_since(atlas.version + 10), Some([0, 0, ATLAS_W, ATLAS_H]));

        // External manual version bump without edit history falls back to full atlas
        let mut manual = Atlas::new();
        manual.version += 1;
        assert_eq!(manual.dirty_rect_since(1), Some([0, 0, ATLAS_W, ATLAS_H]));
        assert_eq!(manual.dirty_rect_since(0), Some([0, 0, ATLAS_W, ATLAS_H]));

        // Edit history overflow: stale renderer falls back to full atlas; recent renderer stays incremental
        let mut capped = Atlas::new();
        let v_stale = capped.version;
        for i in 0..8u32 {
            capped.record_dirty_with_limit([1 + i * 10, 1, 8, 8], 4);
        }
        let v_recent = capped.version;
        capped.record_dirty_with_limit([200, 1, 12, 14], 4);
        assert_eq!(capped.dirty_rect_since(v_stale), Some([0, 0, ATLAS_W, ATLAS_H]));
        assert_eq!(capped.dirty_rect_since(0), Some([0, 0, ATLAS_W, ATLAS_H]));
        assert_eq!(capped.dirty_rect_since(v_recent), Some([200, 1, 12, 14]));
    }

    #[test]
    fn installed_whitespace_glyphs_skip_version_bump_and_new_glyph_is_tight() {
        let (_assets, mut fonts) = crate::frontend::testing::installed();
        let style = Style::new(Face::Exocet, 36., [1.; 4]);
        let area = Rect::new(0., 0., 400., 60.);
        let mut list = DrawList::new();

        // Whitespace glyphs must not bump version or add dirty rects
        let v0 = fonts.atlas.version;
        fonts.draw(&mut list, "     ", &style, area, 0.5);
        assert_eq!(fonts.atlas.version, v0);
        assert_eq!(fonts.atlas.dirty_rect_since(v0), None);

        // Rasterizing one inked glyph bumps version and yields a tight sub-rect
        fonts.draw(&mut list, "A", &style, area, 0.5);
        let v1 = fonts.atlas.version;
        assert_eq!(v1, v0 + 1);
        let rect_a = fonts.atlas.dirty_rect_since(v0).expect("glyph A dirty rect");
        let bytes_a = (rect_a[2] * rect_a[3] * 4) as usize;
        assert!(bytes_a > 0 && bytes_a < 16 * 1024, "glyph A bytes {bytes_a} (rect {rect_a:?})");

        // Re-drawing cached glyph + spaces does not bump version
        fonts.draw(&mut list, " A  A ", &style, area, 0.5);
        assert_eq!(fonts.atlas.version, v1);
        assert_eq!(fonts.atlas.dirty_rect_since(v1), None);

        // Adding one more unseen glyph yields only that glyph's tiny rect
        fonts.draw(&mut list, "B", &style, area, 0.5);
        let v2 = fonts.atlas.version;
        assert_eq!(v2, v1 + 1);
        let rect_b = fonts.atlas.dirty_rect_since(v1).expect("glyph B dirty rect");
        let bytes_b = (rect_b[2] * rect_b[3] * 4) as usize;
        let full_bytes = (ATLAS_W * ATLAS_H * 4) as usize;
        assert!(bytes_b > 0 && bytes_b < 16 * 1024, "glyph B bytes {bytes_b} (rect {rect_b:?})");
        assert!(bytes_b * 1000 < full_bytes);
        eprintln!(
            "atlas incremental glyph upload: 'A'={}x{} ({} B), 'B'={}x{} ({} B) vs full {} B",
            rect_a[2], rect_a[3], bytes_a, rect_b[2], rect_b[3], bytes_b, full_bytes
        );
    }
}
