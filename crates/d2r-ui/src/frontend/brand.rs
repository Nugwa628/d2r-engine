//! The caller-supplied backdrop and logo layer behind the sign-in screen ([`super::login::Login`]) and the account
//! screens ([`super::account::Account`]).
//!
//! D2R installs no art for these screens, so by default they draw on the host's clear colour with no backdrop and no
//! logo. A host (for example one that loads a mod pack) may name one backdrop sprite and one logo sprite and draw them
//! first, under the widgets, through one [`FrontendBrand`] so both screens stay consistent:
//! - sign-in: [`super::login::Login::with_brand`], drawn by [`super::login::Login::draw`] itself;
//! - account forms: the host calls [`FrontendBrand::draw`] on the same `Ui` immediately before
//!   [`super::account::Account::draw`] (the account screen draws no background of its own, so the order is the same).
//!
//! Sprites are layout sprite names, resolved like every other sprite of the layouts ([`crate::assets::sprite_path`],
//! `data/hd/global/ui/<name>.sprite` through the host's file source), so a pack ships them as ordinary HD sprites.
//!
//! Fallback rules, the same for each layer:
//! - no layer configured (`None`): nothing is drawn, the screen is the plain default;
//! - a configured sprite that cannot be read: that layer draws nothing and the failure is recorded in
//!   [`Assets::missing`] (as for every layout sprite). A host that prefers to fail early calls [`FrontendBrand::check`]
//!   once after loading its assets;
//! - a sprite without a frame of positive size or without pixels behind it, and a logo with a non-finite `anchor`,
//!   `pivot` or `offset` or a non-positive or non-finite `scale`: that layer draws nothing and fails
//!   [`FrontendBrand::check`];
//! - an output that is not positive and finite in both directions draws nothing.

use crate::assets::{Assets, SheetRef};
use crate::draw::{DrawList, Tex};
use crate::ui::{Ui, LAYOUT_HEIGHT};

/// How the backdrop sprite fills the output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackdropFit {
    /// Scaled up (or down) to cover the whole output at its own aspect ratio; the overflow is cropped evenly.
    #[default]
    Cover,
    /// Scaled to fit inside the output at its own aspect ratio and centred; the rest keeps the host's clear colour.
    Contain,
    /// Stretched to the output, ignoring the aspect ratio.
    Stretch,
}

/// The backdrop: one frame of a sprite, drawn over the whole output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backdrop {
    /// layout sprite name
    pub sheet: String,
    /// frame of the sprite (clamped to its last frame)
    pub frame: u32,
    pub fit: BackdropFit,
}

impl Backdrop {
    /// Frame 0 of `sheet`, [`BackdropFit::Cover`].
    pub fn new(sheet: impl Into<String>) -> Self {
        Self { sheet: sheet.into(), frame: 0, fit: BackdropFit::default() }
    }

    pub fn with_fit(mut self, fit: BackdropFit) -> Self {
        self.fit = fit;
        self
    }

    pub fn with_frame(mut self, frame: u32) -> Self {
        self.frame = frame;
        self
    }
}

/// The logo: one frame of a sprite placed like a layout widget.
///
/// `pivot` (0..1 of the logo's own size) sits on the point `anchor` (0..1 of the output) shifted by `offset`
/// (layout units, 2160 high as in the layouts). The logo is the sprite's frame size times `scale`, in layout units.
#[derive(Clone, Debug, PartialEq)]
pub struct Logo {
    /// layout sprite name
    pub sheet: String,
    /// frame of the sprite (clamped to its last frame)
    pub frame: u32,
    pub anchor: [f32; 2],
    pub pivot: [f32; 2],
    pub offset: [f32; 2],
    pub scale: f32,
}

impl Logo {
    /// Frame 0 of `sheet`, centred at the top of the output, 60 layout units down, at its own size.
    pub fn new(sheet: impl Into<String>) -> Self {
        Self { sheet: sheet.into(), frame: 0, anchor: [0.5, 0.], pivot: [0.5, 0.], offset: [0., 60.], scale: 1. }
    }

    pub fn with_frame(mut self, frame: u32) -> Self {
        self.frame = frame;
        self
    }

    /// Places the logo: `pivot` of the logo on `anchor` of the output plus `offset` layout units.
    pub fn with_placement(mut self, anchor: [f32; 2], pivot: [f32; 2], offset: [f32; 2]) -> Self {
        self.anchor = anchor;
        self.pivot = pivot;
        self.offset = offset;
        self
    }

    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }
}

/// A translucent framed panel drawn between the backdrop and the screen's widgets so labels,
/// inputs and status text remain legible over illustrated backdrops.
///
/// `rect` is `[x, y, width, height]` in layout units (`LAYOUT_HEIGHT = 2160`) relative to the
/// viewport centre `[0.5, 0.5]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panel {
    pub rect: [f32; 4],
    /// Subtle full-viewport backdrop dim (`[r, g, b, a]`; alpha `<= 0` disables).
    pub dim: [f32; 4],
    /// Translucent panel interior fill (`[r, g, b, a]`).
    pub fill: [f32; 4],
    /// Outer frame border colour (`[r, g, b, a]`; alpha `<= 0` disables).
    pub border: [f32; 4],
    /// Subtle inset highlight border colour (`[r, g, b, a]`; alpha `<= 0` disables).
    pub inner_border: [f32; 4],
    /// Outer border thickness in layout units (at least 1 screen pixel when positive).
    pub border_width: f32,
    /// Optional horizontal hairline divider y-coordinate in centred layout units.
    pub divider_y: Option<f32>,
}

impl Panel {
    /// Default framed dark panel sized for `layouts/loginhd.json` (`Title` through `Message`).
    pub fn login() -> Self {
        Self {
            rect: [-760., -720., 1520., 1500.],
            dim: [0., 0., 0., 0.18],
            fill: [0.035, 0.03, 0.045, 0.78],
            border: [0.66, 0.50, 0.25, 0.65],
            inner_border: [0.92, 0.78, 0.52, 0.15],
            border_width: 4.,
            divider_y: Some(-425.),
        }
    }

    /// Default framed dark panel sized for `layouts/accounthd.json` (`Title` through `Message`).
    pub fn account() -> Self {
        Self {
            rect: [-860., -780., 1720., 1675.],
            divider_y: None,
            ..Self::login()
        }
    }

    pub fn with_rect(mut self, rect: [f32; 4]) -> Self {
        self.rect = rect;
        self
    }

    pub fn with_divider_y(mut self, y: Option<f32>) -> Self {
        self.divider_y = y;
        self
    }

    fn valid(&self) -> Result<(), String> {
        let [x, y, w, h] = self.rect;
        if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w > 0. && h > 0.) {
            return Err(format!("panel rect {:?} must be finite with positive size", self.rect));
        }
        if !(self.border_width.is_finite() && self.border_width >= 0.) {
            return Err(format!("panel border_width {} must be finite and non-negative", self.border_width));
        }
        if let Some(dy) = self.divider_y {
            if !dy.is_finite() {
                return Err(format!("panel divider_y {dy} is not finite"));
            }
        }
        for c in [self.dim, self.fill, self.border, self.inner_border] {
            if !c.iter().all(|v| v.is_finite()) {
                return Err(format!("panel colour {c:?} is not finite"));
            }
        }
        Ok(())
    }

    /// Draws the backdrop dim and framed panel directly onto `list` for an output of `w` x `h` pixels.
    pub fn paint(&self, list: &mut DrawList, w: f32, h: f32) {
        if !(w.is_finite() && h.is_finite() && w > 0. && h > 0.) || self.valid().is_err() {
            return;
        }
        if self.dim[3] > 0. {
            push_solid(list, [0., 0., w, h], self.dim);
        }
        let k = h / LAYOUT_HEIGHT;
        let [rx, ry, rw, rh] = self.rect;
        let px = (w * 0.5 + rx * k).round();
        let py = (h * 0.5 + ry * k).round();
        let pw = (rw * k).round();
        let ph = (rh * k).round();
        if !(px.is_finite() && py.is_finite() && pw > 0. && ph > 0.) {
            return;
        }
        // Soft outer shadow behind the card to lift it cleanly off illustrated backdrops.
        let shadow = (6. * k).max(2.).round();
        push_solid(list, [px - shadow, py - shadow, pw + shadow * 2., ph + shadow * 2.], [0., 0., 0., 0.42]);
        if self.fill[3] > 0. {
            push_solid(list, [px, py, pw, ph], self.fill);
        }
        let bw = if self.border_width > 0. && self.border[3] > 0. { (self.border_width * k).max(1.).round() } else { 0. };
        if bw > 0. {
            push_frame(list, [px, py, pw, ph], bw, self.border);
        }
        if self.inner_border[3] > 0. {
            let inset = bw + (3. * k).max(2.).round();
            if pw > inset * 2. + 2. && ph > inset * 2. + 2. {
                push_frame(list, [px + inset, py + inset, pw - inset * 2., ph - inset * 2.], 1., self.inner_border);
            }
        }
        if let Some(dy) = self.divider_y {
            let line_y = (h * 0.5 + dy * k).round();
            if line_y > py + bw + 4. && line_y < py + ph - bw - 4. {
                let pad = (pw * 0.08).round();
                let line_w = pw - pad * 2.;
                if line_w > 2. {
                    let c = [self.border[0], self.border[1], self.border[2], (self.border[3] * 0.45).min(1.)];
                    push_solid(list, [px + pad, line_y, line_w, 1.], c);
                }
            }
        }
    }

    pub fn draw(&self, ui: &mut Ui<'_>) {
        self.paint(&mut ui.list, ui.w, ui.h);
    }
}

/// The optional backdrop, form panel, logo and sign-in text overrides of the sign-in and account screens; the default
/// configures none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrontendBrand {
    pub backdrop: Option<Backdrop>,
    pub logo: Option<Logo>,
    pub panel: Option<Panel>,
    /// Optional heading replacing the login layout's default `@strBattleNetLogin`.
    pub title: Option<String>,
    /// Optional subtitle replacing the login layout's default `@strEnterAccount`.
    pub instructions: Option<String>,
}

impl FrontendBrand {
    pub fn with_backdrop(mut self, backdrop: Backdrop) -> Self {
        self.backdrop = Some(backdrop);
        self
    }

    pub fn with_logo(mut self, logo: Logo) -> Self {
        self.logo = Some(logo);
        self
    }

    pub fn with_panel(mut self, panel: Panel) -> Self {
        self.panel = Some(panel);
        self
    }

    /// Removes any configured form panel while keeping backdrop, logo and text overrides intact.
    pub fn without_panel(mut self) -> Self {
        self.panel = None;
        self
    }

    /// Overrides the sign-in screen's heading text (literal text or `@Key`).
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Overrides the sign-in screen's subtitle/instructions text (literal text or `@Key`).
    pub fn with_instructions(mut self, instructions: impl Into<String>) -> Self {
        self.instructions = Some(instructions.into());
        self
    }

    /// No layer or text override is configured.
    pub fn is_empty(&self) -> bool {
        self.backdrop.is_none()
            && self.logo.is_none()
            && self.panel.is_none()
            && self.title.is_none()
            && self.instructions.is_none()
    }

    /// Reads every configured sprite and checks its geometry and the logo/panel placement; the first failure, for
    /// hosts that fail early instead of drawing the default (module note).
    pub fn check(&self, assets: &Assets) -> Result<(), String> {
        if let Some(b) = &self.backdrop {
            frame_of(assets, &b.sheet, b.frame).map_err(|e| format!("backdrop sprite {}: {e}", b.sheet))?;
        }
        if let Some(p) = &self.panel {
            p.valid()?;
        }
        if let Some(l) = &self.logo {
            l.placement_valid().map_err(|e| format!("logo sprite {}: {e}", l.sheet))?;
            frame_of(assets, &l.sheet, l.frame).map_err(|e| format!("logo sprite {}: {e}", l.sheet))?;
        }
        Ok(())
    }

    /// Draws the backdrop, optional framed panel, then logo, as the first quads of the frame.
    pub fn draw(&self, ui: &mut Ui<'_>) {
        self.paint(ui.assets, &mut ui.list, ui.w, ui.h);
    }

    /// [`FrontendBrand::draw`] onto `list` for an output of `w` x `h` pixels; a viewport that is not positive and
    /// finite draws nothing.
    pub fn paint(&self, assets: &Assets, list: &mut DrawList, w: f32, h: f32) {
        if !(w.is_finite() && h.is_finite() && w > 0. && h > 0.) {
            return;
        }
        if let Some(b) = &self.backdrop {
            if let Ok((s, [fx, fy, fw, fh])) = frame_of(assets, &b.sheet, b.frame) {
                let (src, dst) = match b.fit {
                    BackdropFit::Stretch => ([fx, fy, fw, fh], [0., 0., w, h]),
                    BackdropFit::Cover => {
                        let k = (w / fw).max(h / fh);
                        let (sw, sh) = (w / k, h / k);
                        ([fx + (fw - sw) * 0.5, fy + (fh - sh) * 0.5, sw, sh], [0., 0., w, h])
                    }
                    BackdropFit::Contain => {
                        let k = (w / fw).min(h / fh);
                        let (dw, dh) = (fw * k, fh * k);
                        ([fx, fy, fw, fh], [(w - dw) * 0.5, (h - dh) * 0.5, dw, dh])
                    }
                };
                push(list, s, src, dst);
            }
        }
        if let Some(p) = &self.panel {
            p.paint(list, w, h);
        }
        if let Some(l) = &self.logo {
            if l.placement_valid().is_ok() {
                if let Ok((s, [fx, fy, fw, fh])) = frame_of(assets, &l.sheet, l.frame) {
                    let k = h / LAYOUT_HEIGHT * l.scale;
                    let (dw, dh) = (fw * k, fh * k);
                    let at = [l.anchor[0] * w + l.offset[0] * h / LAYOUT_HEIGHT - l.pivot[0] * dw, l.anchor[1] * h + l.offset[1] * h / LAYOUT_HEIGHT - l.pivot[1] * dh];
                    push(list, s, [fx, fy, fw, fh], [at[0], at[1], dw, dh]);
                }
            }
        }
    }
}

impl Logo {
    /// Anchor, pivot and offset finite, scale positive and finite.
    fn placement_valid(&self) -> Result<(), String> {
        let finite = |v: &[f32; 2]| v.iter().all(|x| x.is_finite());
        if !(finite(&self.anchor) && finite(&self.pivot) && finite(&self.offset)) {
            return Err(format!("placement anchor {:?}, pivot {:?}, offset {:?} is not finite", self.anchor, self.pivot, self.offset));
        }
        if !(self.scale.is_finite() && self.scale > 0.) {
            return Err(format!("scale {} is not a positive number", self.scale));
        }
        Ok(())
    }
}

/// The sheet `name` and the source rect (x, y, w, h) of `frame` (clamped to the last frame), when the sprite is
/// readable, has at least one frame of positive size and its pixels cover that rect.
fn frame_of(assets: &Assets, name: &str, frame: u32) -> Result<(SheetRef, [f32; 4]), String> {
    let s = assets.sheet(name).ok_or("not readable")?;
    if s.frames == 0 || s.frame_w == 0 || s.h == 0 {
        return Err(format!("empty sprite ({} frames of {} x {})", s.frames, s.frame_w, s.h));
    }
    let [x, y, w, h] = s.frame_rect(frame);
    let backed = u64::from(x) + u64::from(w) <= u64::from(s.strip_w) && u64::from(y) + u64::from(h) <= u64::from(s.h) && (s.rgba.len() as u64) >= u64::from(s.strip_w) * u64::from(s.h) * 4;
    if !backed {
        return Err("sprite pixels do not cover its frame".into());
    }
    Ok((s, [x as f32, y as f32, w as f32, h as f32]))
}

/// Adds the quad unless a rect is not finite or has no area.
fn push(list: &mut DrawList, s: SheetRef, src: [f32; 4], dst: [f32; 4]) {
    if src.iter().chain(&dst).all(|v| v.is_finite()) && dst[2] > 0. && dst[3] > 0. {
        list.quad(Tex::Sheet(s), src, dst, [1.; 4]);
    }
}

/// Adds a solid/translucent coloured quad unless the rect is not finite or has no area.
fn push_solid(list: &mut DrawList, dst: [f32; 4], tint: [f32; 4]) {
    if dst.iter().chain(&tint).all(|v| v.is_finite()) && dst[2] > 0. && dst[3] > 0. && tint[3] > 0. {
        list.quad(Tex::White, [0.; 4], dst, tint);
    }
}

/// Adds a non-overlapping 4-edge rectangular border of thickness `t` inside `rect`.
fn push_frame(list: &mut DrawList, [x, y, w, h]: [f32; 4], t: f32, tint: [f32; 4]) {
    if w <= 0. || h <= 0. || t <= 0. {
        return;
    }
    let t = t.min(w * 0.5).min(h * 0.5);
    push_solid(list, [x, y, w, t], tint);
    push_solid(list, [x, y + h - t, w, t], tint);
    let inner_h = h - t * 2.;
    if inner_h > 0. {
        push_solid(list, [x, y + t, t, inner_h], tint);
        push_solid(list, [x + w - t, y + t, t, inner_h], tint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::Sheet;
    use crate::draw::Quad;
    use crate::jsonc::Profile;

    fn assets() -> Assets {
        let a = Assets::synthetic(Profile::default(), Vec::new(), Default::default());
        a.insert_sheet("brand/backdrop", Sheet::solid("backdrop", 400, 300, 2, [10, 20, 30, 255]));
        a.insert_sheet("brand/wide", Sheet::solid("wide", 800, 100, 1, [10, 20, 30, 255]));
        a.insert_sheet("brand/logo", Sheet::solid("logo", 200, 100, 3, [200, 100, 50, 255]));
        a
    }

    fn painted(brand: &FrontendBrand, w: f32, h: f32) -> Vec<Quad> {
        let mut list = DrawList::new();
        brand.paint(&assets(), &mut list, w, h);
        list.quads
    }

    fn close(a: [f32; 4], b: [f32; 4]) {
        assert!(a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3), "{a:?} != {b:?}");
    }

    #[test]
    fn the_default_draws_nothing() {
        let brand = FrontendBrand::default();
        assert!(brand.is_empty());
        assert!(painted(&brand, 1920., 1080.).is_empty());
        assert_eq!(brand.check(&assets()), Ok(()));
    }

    #[test]
    fn cover_fills_the_output_and_crops_the_overflow_evenly() {
        // 400 x 300 on 1920 x 1080: k = 4.8, the visible source is 400 x 225, 37.5 px cropped top and bottom
        let q = painted(&FrontendBrand::default().with_backdrop(Backdrop::new("brand/backdrop")), 1920., 1080.);
        assert_eq!(q.len(), 1);
        close(q[0].dst, [0., 0., 1920., 1080.]);
        close(q[0].src, [0., 37.5, 400., 225.]);
        // 800 x 100 on 1920 x 1080: k = 10.8, the visible source is 177.77 x 100, cropped left and right
        let q = painted(&FrontendBrand::default().with_backdrop(Backdrop::new("brand/wide")), 1920., 1080.);
        close(q[0].dst, [0., 0., 1920., 1080.]);
        close(q[0].src, [(800. - 1920. / 10.8) * 0.5, 0., 1920. / 10.8, 100.]);
    }

    #[test]
    fn contain_letterboxes_and_stretch_ignores_the_aspect_ratio() {
        let brand = |fit| FrontendBrand::default().with_backdrop(Backdrop::new("brand/backdrop").with_fit(fit));
        // k = 3.6: 1440 x 1080 centred in 1920 x 1080
        let q = painted(&brand(BackdropFit::Contain), 1920., 1080.);
        close(q[0].dst, [240., 0., 1440., 1080.]);
        close(q[0].src, [0., 0., 400., 300.]);
        let q = painted(&brand(BackdropFit::Stretch), 1920., 1080.);
        close(q[0].dst, [0., 0., 1920., 1080.]);
        close(q[0].src, [0., 0., 400., 300.]);
    }

    #[test]
    fn the_backdrop_frame_is_selected_and_clamped() {
        let at = |frame| painted(&FrontendBrand::default().with_backdrop(Backdrop::new("brand/backdrop").with_frame(frame).with_fit(BackdropFit::Stretch)), 800., 450.)[0].src;
        close(at(0), [0., 0., 400., 300.]);
        close(at(1), [400., 0., 400., 300.]);
        close(at(9), [400., 0., 400., 300.]);
    }

    #[test]
    fn the_logo_is_placed_by_anchor_pivot_offset_and_scale() {
        // 1080 high: one layout unit is 0.5 px; the 200 x 100 frame at scale 2 is 200 x 100 px
        let logo = Logo::new("brand/logo").with_scale(2.);
        let q = painted(&FrontendBrand::default().with_logo(logo), 1920., 1080.);
        assert_eq!(q.len(), 1);
        // top centre: x = 960 - 100, y = 60 * 0.5
        close(q[0].dst, [860., 30., 200., 100.]);
        close(q[0].src, [0., 0., 200., 100.]);
        let logo = Logo::new("brand/logo").with_placement([1., 1.], [1., 1.], [-100., -40.]).with_frame(2);
        let q = painted(&FrontendBrand::default().with_logo(logo), 1920., 1080.);
        // 100 x 50 px at the bottom right corner, 50 px left and 20 px up
        close(q[0].dst, [1920. - 50. - 100., 1080. - 20. - 50., 100., 50.]);
        close(q[0].src, [400., 0., 200., 100.]);
    }

    #[test]
    fn both_layers_draw_the_backdrop_first() {
        let brand = FrontendBrand::default().with_backdrop(Backdrop::new("brand/backdrop")).with_logo(Logo::new("brand/logo"));
        assert!(!brand.is_empty());
        let q = painted(&brand, 1920., 1080.);
        assert_eq!(q.len(), 2);
        close(q[0].dst, [0., 0., 1920., 1080.]);
        close(q[1].dst, [910., 30., 100., 50.]);
        assert_eq!(brand.check(&assets()), Ok(()));
    }

    #[test]
    fn each_layer_works_alone() {
        let only_backdrop = painted(&FrontendBrand::default().with_backdrop(Backdrop::new("brand/backdrop")), 1920., 1080.);
        let only_logo = painted(&FrontendBrand::default().with_logo(Logo::new("brand/logo")), 1920., 1080.);
        assert_eq!((only_backdrop.len(), only_logo.len()), (1, 1));
        close(only_backdrop[0].dst, [0., 0., 1920., 1080.]);
        close(only_logo[0].dst, [910., 30., 100., 50.]);
    }

    #[test]
    fn an_unreadable_sprite_draws_nothing_records_the_failure_and_fails_the_check() {
        let a = assets();
        let brand = FrontendBrand::default().with_backdrop(Backdrop::new("brand/absent")).with_logo(Logo::new("brand/logo"));
        let mut list = DrawList::new();
        brand.paint(&a, &mut list, 1920., 1080.);
        // only the logo is drawn
        assert_eq!(list.quads.len(), 1);
        assert!(a.missing.borrow().iter().any(|m| m.contains("brand/absent")), "{:?}", a.missing.borrow());
        assert!(brand.check(&a).unwrap_err().contains("brand/absent"));
        let brand = FrontendBrand::default().with_logo(Logo::new("brand/absent"));
        assert!(brand.check(&a).unwrap_err().contains("brand/absent"));
    }

    #[test]
    fn a_logo_without_a_positive_scale_draws_nothing_and_fails_the_check() {
        for scale in [0., -1., f32::NAN, f32::INFINITY] {
            let brand = FrontendBrand::default().with_logo(Logo::new("brand/logo").with_scale(scale));
            assert!(painted(&brand, 1920., 1080.).is_empty(), "{scale}");
            assert!(brand.check(&assets()).unwrap_err().contains("scale"), "{scale}");
        }
    }

    #[test]
    fn the_layout_scales_with_the_output_height() {
        let brand = FrontendBrand::default().with_logo(Logo::new("brand/logo"));
        let (small, large) = (painted(&brand, 960., 540.), painted(&brand, 3840., 2160.));
        close(small[0].dst, [480. - 25., 15., 50., 25.]);
        close(large[0].dst, [1920. - 100., 60., 200., 100.]);
    }

    #[test]
    fn a_sprite_without_a_usable_frame_draws_nothing_and_fails_the_check() {
        let a = assets();
        let empty = |name: &str, w, h, frames| a.insert_sheet(name, Sheet::solid(name, w, h, frames, [1, 2, 3, 255]));
        empty("brand/no_frames", 10, 10, 0);
        empty("brand/no_width", 0, 10, 1);
        empty("brand/no_height", 10, 0, 1);
        let mut short = Sheet::solid("brand/short", 10, 10, 2, [1, 2, 3, 255]);
        short.rgba.truncate(100);
        a.insert_sheet("brand/short", short);
        for name in ["brand/no_frames", "brand/no_width", "brand/no_height", "brand/short"] {
            for brand in [FrontendBrand::default().with_backdrop(Backdrop::new(name)), FrontendBrand::default().with_logo(Logo::new(name))] {
                let mut list = DrawList::new();
                brand.paint(&a, &mut list, 1920., 1080.);
                assert!(list.quads.is_empty(), "{name}");
                assert!(brand.check(&a).is_err(), "{name}");
            }
        }
    }

    #[test]
    fn a_logo_with_a_non_finite_placement_draws_nothing_and_fails_the_check() {
        let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
        for v in bad {
            let logo = Logo::new("brand/logo");
            for logo in [logo.clone().with_placement([v, 0.], [0.5, 0.], [0., 0.]), logo.clone().with_placement([0.5, 0.], [0., v], [0., 0.]), logo.with_placement([0.5, 0.], [0.5, 0.], [v, 0.])] {
                let brand = FrontendBrand::default().with_logo(logo);
                assert!(painted(&brand, 1920., 1080.).is_empty(), "{v}");
                assert!(brand.check(&assets()).unwrap_err().contains("not finite"), "{v}");
            }
        }
    }

    #[test]
    fn a_viewport_that_is_not_positive_and_finite_draws_nothing() {
        let brand = FrontendBrand::default().with_backdrop(Backdrop::new("brand/backdrop")).with_logo(Logo::new("brand/logo"));
        for (w, h) in [(0., 1080.), (1920., 0.), (0., 0.), (-1., 1080.), (1920., -1.), (f32::NAN, 1080.), (1920., f32::NAN), (f32::INFINITY, 1080.), (1920., f32::INFINITY)] {
            assert!(painted(&brand, w, h).is_empty(), "{w} x {h}");
        }
    }

    #[test]
    fn a_placement_that_overflows_draws_nothing() {
        let brand = FrontendBrand::default().with_logo(Logo::new("brand/logo").with_scale(f32::MAX));
        assert!(painted(&brand, 1920., 1080.).is_empty());
    }

    #[test]
    fn panel_draws_between_backdrop_and_logo_and_validates_geometry() {
        let brand = FrontendBrand::default()
            .with_backdrop(Backdrop::new("brand/backdrop"))
            .with_panel(Panel::login())
            .with_logo(Logo::new("brand/logo"));
        assert!(!brand.is_empty());
        assert_eq!(brand.check(&assets()), Ok(()));
        let q = painted(&brand, 1920., 1080.);
        assert!(q.len() > 2, "expected backdrop + panel quads + logo, got {}", q.len());
        // First quad is backdrop, last quad is logo, middle quads are Tex::White panel scrim/frame/divider.
        assert!(matches!(q.first().unwrap().tex, Tex::Sheet(_)));
        assert!(matches!(q.last().unwrap().tex, Tex::Sheet(_)));
        assert!(q[1..q.len() - 1].iter().all(|quad| matches!(quad.tex, Tex::White)));
        assert_eq!(Panel::account().valid(), Ok(()));
        // Invalid panel geometry fails check and draws nothing.
        for bad in [
            Panel::login().with_rect([0., 0., 0., 100.]),
            Panel::login().with_rect([0., 0., -10., 100.]),
            Panel::login().with_rect([f32::NAN, 0., 100., 100.]),
            Panel::login().with_divider_y(Some(f32::INFINITY)),
        ] {
            let b = FrontendBrand::default().with_panel(bad);
            assert!(b.check(&assets()).is_err(), "{bad:?}");
            assert!(painted(&b, 1920., 1080.).is_empty(), "{bad:?}");
        }
    }

    /// The sign-in and account screens draw the same layer first, and without one they draw as before.
    mod screens {
        use super::*;
        use crate::frontend::account::{Account, Form};
        use crate::frontend::login::{self, Login};
        use crate::frontend::testing::{frames, idle, installed};
        use crate::ui::UiState;

        const FORMS: [Form; 6] = [Form::Menu, Form::CreateAccount, Form::ChangePassword, Form::GetNewPassword, Form::ChangeEmail, Form::BindEmail];

        type Signature = (usize, bool, [f32; 4], [f32; 4], [f32; 4], Option<[f32; 3]>);

        /// Everything a quad draws with: texture identity, sampling, rects, tint and hue shift.
        fn geometry(q: &[Quad]) -> Vec<Signature> {
            q.iter().map(|q| (q.tex.key(), q.tex.is_nearest(), q.src, q.dst, q.tint, q.hsv)).collect()
        }

        fn with_sheets(assets: &Assets) {
            assets.insert_sheet("brand/backdrop", Sheet::solid("backdrop", 400, 300, 1, [10, 20, 30, 255]));
            assets.insert_sheet("brand/logo", Sheet::solid("logo", 200, 100, 1, [200, 100, 50, 255]));
        }

        fn layers() -> [FrontendBrand; 3] {
            let (backdrop, logo) = (Backdrop::new("brand/backdrop"), Logo::new("brand/logo"));
            [FrontendBrand::default().with_backdrop(backdrop.clone()), FrontendBrand::default().with_logo(logo.clone()), FrontendBrand::default().with_backdrop(backdrop).with_logo(logo)]
        }

        fn check(default: &[Quad], branded: &[Quad], brand: &FrontendBrand, assets: &Assets) {
            let mut layer = DrawList::new();
            brand.paint(assets, &mut layer, 1920., 1080.);
            assert_eq!(geometry(&branded[..layer.quads.len()]), geometry(&layer.quads), "the layer comes first");
            assert_eq!(geometry(&branded[layer.quads.len()..]), geometry(default), "the widgets draw as before");
        }

        #[test]
        fn the_sign_in_screen_draws_the_layer_first_and_is_unchanged_without_one() {
            let (assets, mut fonts) = installed();
            with_sheets(&assets);
            let t = login::layout(&assets).expect("layout");
            let mut st = UiState::default();
            let mut draw = |login: Login| frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, _| { login.clone().draw(ui, &t, &[]); }).quads;
            let default = draw(Login::default());
            assert!(!default.is_empty());
            assert_eq!(geometry(&draw(Login::default().with_brand(FrontendBrand::default()))), geometry(&default));
            for brand in layers() {
                check(&default, &draw(Login::default().with_brand(brand.clone())), &brand, &assets);
            }
        }

        #[test]
        fn every_account_form_draws_over_the_layer_and_is_unchanged_without_one() {
            let (assets, mut fonts) = installed();
            with_sheets(&assets);
            let mut st = UiState::default();
            for form in FORMS {
                let mut draw = |brand: Option<FrontendBrand>| {
                    let mut a = Account::new(&assets, form, "acc").expect("account layout");
                    frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, _| {
                        if let Some(b) = &brand {
                            b.draw(ui);
                        }
                        a.draw(ui, &[]);
                    }).quads
                };
                let default = draw(None);
                assert!(!default.is_empty(), "{form:?}");
                assert_eq!(geometry(&draw(Some(FrontendBrand::default()))), geometry(&default), "{form:?}");
                for brand in layers() {
                    check(&default, &draw(Some(brand.clone())), &brand, &assets);
                }
            }
        }
    }
}
