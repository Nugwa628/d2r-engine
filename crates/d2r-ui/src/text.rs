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
    /// bumped on every change; the GPU side re-uploads when it differs
    pub version: u64,
    slots: HashMap<(Face, u32, u16), Option<GlyphSlot>>,
    pen: [u32; 2],
    row_h: u32,
    pub full: bool,
}

impl Atlas {
    pub fn new() -> Self {
        Atlas { w: ATLAS_W, h: ATLAS_H, rgba: vec![0; (ATLAS_W * ATLAS_H * 4) as usize], version: 1, slots: HashMap::new(), pen: [1, 1], row_h: 0, full: false }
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

pub struct Fonts {
    faces: Vec<FontArc>,
    pub atlas: Atlas,
}

impl Fonts {
    pub fn new(assets: &Assets) -> Result<Self, String> {
        // shared handles: no font bytes are copied per Fonts (BlizzardGlobal is 8 MB)
        let faces = Face::ALL.into_iter().map(|f| assets.font(f).ok_or_else(|| format!("font {f:?}: not loaded"))).collect::<Result<_, _>>()?;
        Ok(Fonts { faces, atlas: Atlas::new() })
    }

    #[cfg(test)]
    pub(crate) fn empty_for_test() -> Self {
        Fonts { faces: Vec::new(), atlas: Atlas::new() }
    }

    fn scale(&self, face: Face, em_px: f32) -> PxScale {
        let f = &self.faces[face as usize];
        let upem = f.units_per_em().unwrap_or(1000.);
        PxScale::from(em_px * f.height_unscaled() / upem)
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

    fn slot(&mut self, face: Face, em_px: f32, g: GlyphId) -> Option<GlyphSlot> {
        let size_key = (em_px * 4.).round() as u32; // quarter-pixel size buckets
        let key = (face, size_key, g.0);
        if let Some(s) = self.atlas.slots.get(&key) {
            return *s;
        }
        let em = size_key as f32 / 4.;
        let f = self.faces[face as usize].clone();
        let scale = self.scale(face, em);
        let out = f.outline_glyph(g.with_scale_and_position(scale, ab_glyph::point(0., 0.))).and_then(|og| {
            let b = og.px_bounds();
            let (w, h) = (b.width().ceil() as u32, b.height().ceil() as u32);
            let at = self.atlas.alloc(w.max(1), h.max(1))?;
            let aw = self.atlas.w;
            let buf = &mut self.atlas.rgba;
            og.draw(|x, y, c| {
                let o = (((at[1] + y) * aw + at[0] + x) * 4) as usize;
                buf[o] = 255;
                buf[o + 1] = 255;
                buf[o + 2] = 255;
                buf[o + 3] = (c.clamp(0., 1.) * 255.).round() as u8;
            });
            Some(GlyphSlot { x: at[0], y: at[1], w, h, ox: b.min.x, oy: b.min.y })
        });
        self.atlas.version += 1;
        self.atlas.slots.insert(key, out);
        out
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
        let width = self.measure(style.face, em, style.kerning, text);
        let (asc, desc) = self.metrics(style.face, em);
        let x = match style.h {
            HAlign::Left => area.x,
            HAlign::Center => area.x + (area.w - width) * 0.5,
            HAlign::Right => area.right() - width,
        };
        // baseline: the line box (ascent - descent) placed in the area
        let line_h = asc - desc;
        let top = match style.v {
            VAlign::Top => area.y,
            VAlign::Center => area.y + (area.h - line_h) * 0.5,
            VAlign::Bottom => area.bottom() - line_h,
        };
        let baseline = top + asc;
        if let Some((c, off)) = style.shadow {
            self.line(list, text, style, em, [x + off[0] * scale, baseline + off[1] * scale], [c[0], c[1], c[2], c[3] * style.color[3]]);
        }
        self.line(list, text, style, em, [x, baseline], style.color);
        let bounds = list.quads[start..].iter().map(|q| q.dst).reduce(|a, b| {
            let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
            [x0, y0, (a[0] + a[2]).max(b[0] + b[2]) - x0, (a[1] + a[3]).max(b[1] + b[3]) - y0]
        });
        (width, bounds.map(|d| Rect::new(d[0], d[1], d[2], d[3])))
    }

    fn line(&mut self, list: &mut DrawList, text: &str, style: &Style, em: f32, pen: [f32; 2], color: [f32; 4]) {
        let f = self.faces[style.face as usize].clone();
        let sf = f.as_scaled(self.scale(style.face, em));
        let mut x = pen[0];
        let mut prev: Option<GlyphId> = None;
        for ch in text.chars() {
            let g = sf.glyph_id(ch);
            if let Some(p) = prev {
                x += sf.kern(p, g);
            }
            // snap the pen to whole pixels so the cached bitmap stays sharp
            if let Some(s) = self.slot(style.face, em, g) {
                let dx = (x + s.ox).round();
                let dy = (pen[1] + s.oy).round();
                list.quad(Tex::Glyphs, [s.x as f32, s.y as f32, s.w as f32, s.h as f32], [dx, dy, s.w as f32, s.h as f32], color);
            }
            x += sf.h_advance(g) * style.kerning;
            prev = Some(g);
        }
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
