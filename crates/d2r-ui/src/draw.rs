//! ui draw list: textured quads in output pixels, clipped on the CPU, drawn in order by one
//! straight-alpha pass (`gpu.rs`) or by the CPU reference rasterizer ([`raster`]) for tests and
//! offline previews.
use crate::assets::SheetRef;
use std::sync::Arc;

/// What a quad samples.
#[derive(Clone, Debug)]
pub enum Tex {
    /// a solid colour (the tint)
    White,
    /// a sprite sheet sampled with bilinear filtering (straight-alpha RGBA, source rect in strip pixels)
    Sheet(SheetRef),
    /// a sprite sheet sampled with nearest-neighbor filtering (classic pixel-art DC6 sprites & bitmap fonts)
    SheetNearest(SheetRef),
    /// the text atlas (white RGB, coverage in alpha)
    Glyphs,
}

impl Tex {
    pub fn key(&self) -> usize {
        match self {
            Tex::White => 0,
            Tex::Glyphs => 1,
            Tex::Sheet(s) => Arc::as_ptr(s) as usize,
            Tex::SheetNearest(s) => (Arc::as_ptr(s) as usize) | 1,
        }
    }

    /// Returns the underlying sprite sheet if this texture samples a sheet (linear or nearest).
    pub fn sheet(&self) -> Option<&SheetRef> {
        match self {
            Tex::Sheet(s) | Tex::SheetNearest(s) => Some(s),
            Tex::White | Tex::Glyphs => None,
        }
    }

    /// Returns `true` when this quad uses nearest-neighbor texel sampling.
    pub fn is_nearest(&self) -> bool {
        matches!(self, Tex::SheetNearest(_))
    }
}

#[derive(Clone, Debug)]
pub struct Quad {
    pub tex: Tex,
    /// source rect in texture pixels (x, y, w, h); ignored for White
    pub src: [f32; 4],
    /// destination rect in output pixels (x, y, w, h)
    pub dst: [f32; 4],
    /// straight RGBA multiplier
    pub tint: [f32; 4],
    /// Optional orb hue shift and saturation/value deltas, applied to the filtered RGB.
    pub hsv: Option<[f32; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }
    pub fn contains(&self, p: [f32; 2]) -> bool {
        p[0] >= self.x && p[1] >= self.y && p[0] < self.x + self.w && p[1] < self.y + self.h
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = (self.x + self.w).min(o.x + o.w);
        let y1 = (self.y + self.h).min(o.y + o.h);
        Rect::new(x0, y0, (x1 - x0).max(0.), (y1 - y0).max(0.))
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn center(&self) -> [f32; 2] {
        [self.x + self.w * 0.5, self.y + self.h * 0.5]
    }
    pub fn arr(&self) -> [f32; 4] {
        [self.x, self.y, self.w, self.h]
    }
}

#[derive(Default)]
pub struct DrawList {
    pub quads: Vec<Quad>,
    clips: Vec<Rect>,
}

impl DrawList {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn push_clip(&mut self, r: Rect) {
        let r = match self.clips.last() {
            Some(c) => c.intersect(&r),
            None => r,
        };
        self.clips.push(r);
    }
    pub fn pop_clip(&mut self) {
        self.clips.pop();
    }
    pub fn clip(&self) -> Option<Rect> {
        self.clips.last().copied()
    }
    /// Adds a quad, clipped against the current clip rect (source rect shrunk in proportion).
    pub fn quad(&mut self, tex: Tex, src: [f32; 4], dst: [f32; 4], tint: [f32; 4]) {
        self.quad_with_hsv(tex, src, dst, tint, None);
    }

    /// Adds a nearest-neighbor sampled sprite quad, clipped against the current clip rect.
    pub fn quad_nearest(&mut self, sheet: SheetRef, src: [f32; 4], dst: [f32; 4], tint: [f32; 4]) {
        self.quad_with_hsv(Tex::SheetNearest(sheet), src, dst, tint, None);
    }

    pub(crate) fn quad_with_hsv(
        &mut self, tex: Tex, src: [f32; 4], dst: [f32; 4], tint: [f32; 4], hsv: Option<[f32; 3]>,
    ) {
        if dst[2] <= 0. || dst[3] <= 0. || tint[3] <= 0. {
            return;
        }
        let (mut src, mut dst) = (src, dst);
        if let Some(c) = self.clip() {
            let x0 = dst[0].max(c.x);
            let y0 = dst[1].max(c.y);
            let x1 = (dst[0] + dst[2]).min(c.right());
            let y1 = (dst[1] + dst[3]).min(c.bottom());
            if x1 <= x0 || y1 <= y0 {
                return;
            }
            let sx = src[2] / dst[2];
            let sy = src[3] / dst[3];
            src = [src[0] + (x0 - dst[0]) * sx, src[1] + (y0 - dst[1]) * sy, (x1 - x0) * sx, (y1 - y0) * sy];
            dst = [x0, y0, x1 - x0, y1 - y0];
        }
        self.quads.push(Quad { tex, src, dst, tint, hsv });
    }
    pub fn rect(&mut self, r: Rect, rgba: [f32; 4]) {
        self.quad(Tex::White, [0., 0., 1., 1.], r.arr(), rgba);
    }
}

/// See-through preview (AUTHORED, the user's design 2026-11-22 04:10): quad `bg` (the full-screen darkening behind the
/// window) is hidden and every quad outside the `keep` index ranges is drawn at `alpha` of its opacity.
pub fn see_through(list: &mut DrawList, bg: Option<usize>, keep: &[(usize, usize)], alpha: f32) {
    for (i, q) in list.quads.iter_mut().enumerate() {
        if Some(i) == bg {
            q.tint[3] = 0.;
        } else if !keep.iter().any(|&(a, b)| i >= a && i < b) {
            q.tint[3] *= alpha;
        }
    }
    list.quads.retain(|q| q.tint[3] > 0.);
}

/// Offline preview rasterizer. Bilinear samples weight RGB by texel alpha before straight-alpha over.
pub fn raster(list: &DrawList, glyphs: &crate::text::Atlas, target: &mut [u8], w: u32, h: u32) {
    raster_with_bilinear::<true>(list, glyphs, target, w, h);
}

/// Orb fixture rasterizer with Play's independent bilinear interpolation of stored R, G, B and A.
/// Uses the CPU rasterizer's existing source-rectangle bounds, coverage and RGBA8 blend.
#[cfg(test)]
pub(crate) fn raster_straight_rgba(list: &DrawList, glyphs: &crate::text::Atlas, target: &mut [u8], w: u32, h: u32) {
    raster_with_bilinear::<false>(list, glyphs, target, w, h);
}

fn raster_with_bilinear<const ALPHA_WEIGHTED_RGB: bool>(
    list: &DrawList, glyphs: &crate::text::Atlas, target: &mut [u8], w: u32, h: u32,
) {
    for q in &list.quads {
        let (tex_w, tex_h, px, is_nearest): (u32, u32, &[u8], bool) = match &q.tex {
            Tex::White => (1, 1, &[255, 255, 255, 255], true),
            Tex::Sheet(s) => (s.strip_w, s.h, &s.rgba, false),
            Tex::SheetNearest(s) => (s.strip_w, s.h, &s.rgba, true),
            Tex::Glyphs => (glyphs.w, glyphs.h, &glyphs.rgba, false),
        };
        let x0 = q.dst[0].floor().max(0.) as i64;
        let y0 = q.dst[1].floor().max(0.) as i64;
        let x1 = ((q.dst[0] + q.dst[2]).ceil() as i64).min(w as i64);
        let y1 = ((q.dst[1] + q.dst[3]).ceil() as i64).min(h as i64);
        for y in y0..y1 {
            for x in x0..x1 {
                // pixel centre -> source coordinates; partial coverage at the rect edges
                let cx = x as f32 + 0.5;
                let cy = y as f32 + 0.5;
                let cov_x = ((cx + 0.5).min(q.dst[0] + q.dst[2]) - (cx - 0.5).max(q.dst[0])).clamp(0., 1.);
                let cov_y = ((cy + 0.5).min(q.dst[1] + q.dst[3]) - (cy - 0.5).max(q.dst[1])).clamp(0., 1.);
                let cov = cov_x * cov_y;
                if cov <= 0. {
                    continue;
                }
                let u = q.src[0] + (cx - q.dst[0]) / q.dst[2] * q.src[2];
                let v = q.src[1] + (cy - q.dst[1]) / q.dst[3] * q.src[3];
                let mut s = if matches!(q.tex, Tex::White) {
                    [1.; 4]
                } else if is_nearest {
                    nearest_sample(px, tex_w, tex_h, u, v, q.src)
                } else {
                    bilinear::<ALPHA_WEIGHTED_RGB>(px, tex_w, tex_h, u, v, q.src)
                };
                if let Some(hsv) = q.hsv {
                    s = hsv_sample(s, hsv);
                }
                let a = s[3] * q.tint[3] * cov;
                if a <= 0. {
                    continue;
                }
                let o = ((y as u32 * w + x as u32) * 4) as usize;
                for c in 0..3 {
                    let src = s[c] * q.tint[c] * 255.;
                    target[o + c] = (src * a + target[o + c] as f32 * (1. - a)).round().clamp(0., 255.) as u8;
                }
                target[o + 3] = ((a + target[o + 3] as f32 / 255. * (1. - a)) * 255.).round() as u8;
            }
        }
    }
}

/// The installed orb transform in display RGB. Sampling and source-over are separate.
pub(crate) fn hsv_sample([r, g, b, a]: [f32; 4], [dh, ds, dv]: [f32; 3]) -> [f32; 4] {
    let hi = r.max(g).max(b);
    let lo = r.min(g).min(b);
    let delta = hi - lo;
    let mut h = 0.;
    if delta > 0. {
        h = if hi == r {
            (g - b) / delta
        } else if hi == g {
            2. + (b - r) / delta
        } else {
            4. + (r - g) / delta
        };
        h /= 6.;
    }
    h += dh;
    h -= h.floor();
    let s = if hi > 0. { delta / hi } else { 0. };
    let s = s + s * ds;
    let v = hi + hi * dv;
    let channel = |offset| {
        let phase: f32 = h + offset;
        let ramp = (((phase - phase.floor()) * 6. - 3.).abs() - 1.).clamp(0., 1.);
        v * (1. + (ramp - 1.) * s)
    };
    [channel(0.), channel(2. / 3.), channel(1. / 3.), a]
}

fn nearest_sample(px: &[u8], w: u32, h: u32, u: f32, v: f32, src: [f32; 4]) -> [f32; 4] {
    if w == 0 || h == 0 {
        return [0.; 4];
    }
    let lo_x = src[0].floor().max(0.);
    let hi_x = ((src[0] + src[2]).ceil() - 1.).max(lo_x).min(w as f32 - 1.);
    let lo_y = src[1].floor().max(0.);
    let hi_y = ((src[1] + src[3]).ceil() - 1.).max(lo_y).min(h as f32 - 1.);
    let ix = u.floor().clamp(lo_x, hi_x) as usize;
    let iy = v.floor().clamp(lo_y, hi_y) as usize;
    let o = (iy * w as usize + ix) * 4;
    [
        px[o] as f32 / 255.,
        px[o + 1] as f32 / 255.,
        px[o + 2] as f32 / 255.,
        px[o + 3] as f32 / 255.,
    ]
}

fn bilinear<const ALPHA_WEIGHTED_RGB: bool>(
    px: &[u8], w: u32, h: u32, u: f32, v: f32, src: [f32; 4],
) -> [f32; 4] {
    // clamp to the source rect so neighbouring frames never bleed in
    let (lo_x, hi_x) = (src[0].floor(), (src[0] + src[2]).ceil() - 1.);
    let (lo_y, hi_y) = (src[1].floor(), (src[1] + src[3]).ceil() - 1.);
    let fx = (u - 0.5).clamp(lo_x, hi_x.max(lo_x));
    let fy = (v - 0.5).clamp(lo_y, hi_y.max(lo_y));
    let (ix, iy) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - ix, fy - iy);
    let get = |x: f32, y: f32| {
        let x = x.clamp(lo_x, hi_x.max(lo_x)).min(w as f32 - 1.) as usize;
        let y = y.clamp(lo_y, hi_y.max(lo_y)).min(h as f32 - 1.) as usize;
        let o = (y * w as usize + x) * 4;
        [px[o] as f32 / 255., px[o + 1] as f32 / 255., px[o + 2] as f32 / 255., px[o + 3] as f32 / 255.]
    };
    let (a, b, c, d) = (get(ix, iy), get(ix + 1., iy), get(ix, iy + 1.), get(ix + 1., iy + 1.));
    let mut out = [0.; 4];
    let mut alpha = 0.;
    for (p, wgt) in [(a, (1. - tx) * (1. - ty)), (b, tx * (1. - ty)), (c, (1. - tx) * ty), (d, tx * ty)] {
        let rgb_alpha = if ALPHA_WEIGHTED_RGB { p[3] } else { 1. };
        for k in 0..3 {
            out[k] += p[k] * rgb_alpha * wgt;
        }
        alpha += p[3] * wgt;
    }
    if ALPHA_WEIGHTED_RGB && alpha > 0. {
        for k in 0..3 {
            out[k] /= alpha;
        }
    }
    out[3] = alpha;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clip_shrinks_source_in_proportion() {
        let mut d = DrawList::new();
        d.push_clip(Rect::new(10., 0., 100., 100.));
        d.quad(Tex::White, [0., 0., 20., 10.], [0., 0., 40., 20.], [1.; 4]);
        let q = &d.quads[0];
        assert_eq!(q.dst, [10., 0., 30., 20.]);
        assert_eq!(q.src, [5., 0., 15., 10.]);
        d.quad(Tex::White, [0.; 4], [200., 0., 10., 10.], [1.; 4]);
        assert_eq!(d.quads.len(), 1);
    }

    #[test]
    fn nearest_sheet_rasterizes_crisp_without_bilinear_bleed() {
        // 2x1 sheet: left pixel red, right pixel blue.
        let sheet = Arc::new(crate::assets::Sheet::from_rgba_atlas(
            "px",
            2,
            1,
            vec![255, 0, 0, 255, 0, 0, 255, 255],
        ));
        let glyphs = crate::text::Atlas::new();

        let mut nearest_list = DrawList::new();
        nearest_list.quad_nearest(sheet.clone(), [0., 0., 2., 1.], [0., 0., 4., 1.], [1.; 4]);
        let mut nearest_out = vec![0u8; 4 * 4];
        raster(&nearest_list, &glyphs, &mut nearest_out, 4, 1);
        // Pixels 0, 1 are pure red; pixels 2, 3 are pure blue (zero purple blend).
        assert_eq!(&nearest_out[0..4], &[255, 0, 0, 255]);
        assert_eq!(&nearest_out[4..8], &[255, 0, 0, 255]);
        assert_eq!(&nearest_out[8..12], &[0, 0, 255, 255]);
        assert_eq!(&nearest_out[12..16], &[0, 0, 255, 255]);

        let mut linear_list = DrawList::new();
        linear_list.quad(Tex::Sheet(sheet.clone()), [0., 0., 2., 1.], [0., 0., 4., 1.], [1.; 4]);
        let mut linear_out = vec![0u8; 4 * 4];
        raster(&linear_list, &glyphs, &mut linear_out, 4, 1);
        // Linear filtering blends red and blue at interior pixels 1 and 2.
        assert!(linear_out[4] > 0 && linear_out[6] > 0);
        assert!(linear_out[8] > 0 && linear_out[10] > 0);
        assert_ne!(Tex::Sheet(sheet.clone()).key(), Tex::SheetNearest(sheet).key());
    }
}
