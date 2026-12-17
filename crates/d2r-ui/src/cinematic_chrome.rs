//! Paint-only adapter for Bestiary Cinematic View's installed front-end frame art.

use crate::assets::{Assets, Sheet, SheetRef};
use crate::draw::Rect;
use crate::ui::{Frames, Ui};

// Authored coordinates in CharacterSelectPanelHD/Background, registered against the player's cutouts.
const FRAME_WIDTH: usize = 800;
const FRAME_TOP: usize = 4;
const FRAME_HEIGHT: usize = 2160 - FRAME_TOP;
const OPENING_BOTTOM: usize = 2085;
const PLATE: [f32; 4] = [73., 1791., 654., 168.];

// CharacterStatsPanelHD/AdvancedStats.
const INFO_ARROW: &str = "PANEL/Character_Sheet/AdvancedStatsButton";
// SOURCE: the socket and both gold ornaments are pixels of the character sheet background, which is opaque all around
// them (its stone and frame fill the whole 59 x 147 rectangle). The separate arrow starts at (1108, 711) in that same
// CharacterStatsPanelHD layout, (5, 43) inside the socket.
const STATS_BACKGROUND: &str = "PANEL/Character_Sheet/Character_Background";
const STATS_SOCKET: [usize; 4] = [1103, 668, 59, 147];
const SOCKET_ARROW_OFFSET: [usize; 2] = [5, 43];
// AUTHORED (the player-approved mockup of 2026-11-24, restored after the rectangle of 4b468d82c): the ornaments are cut
// out of the background along this hexagon (socket pixels; the two triangle ends carry the gold ornaments), so nothing
// of the character sheet's own frame covers the rail. Polygon coverage on an 8 x 8 grid per pixel antialiases its edge.
const SOCKET_CUT: [[f32; 2]; 6] = [[29., 0.], [58., 30.], [58., 120.], [29., 146.], [0., 120.], [0., 30.]];
// AUTHORED, same mockup: the first and last gold tip of the two ornament triangles (socket coordinates, pixel centres).
// The cut turns about their midpoint until both lie on one vertical line (-0.85 degrees), drawn on the rail border's
// centreline (`BORDER_AXIS`).
const SOCKET_TIPS: [[f32; 2]; 2] = [[30.5, 6.5], [28.5, 141.5]];
// STATIC: the mirror axis of the left rail's right border strip on FrontEnd_RightPanel (source x; the inner bright rules
// span x 741..744 and 780..784). The approved mockup's guide line lay within 0.2 output px of it at 1080p.
const BORDER_AXIS: f32 = 762.75;
// The turned cut (socket + arrow) in socket pixels, the tips' midpoint at `SOCKET_CANVAS_MID`.
const SOCKET_CANVAS: [usize; 2] = [64, 150];
const SOCKET_CANVAS_MID: [f32; 2] = [32., 75.];
const INFO_HOVER_FRAME: u32 = 3;
pub(crate) const TITLE_SHEET: &str = "PANEL/Loot_Filter/slot_prof_name";

/// Measured source-pixel inset of the stone edge on the installed 803 × 2160 sheets.
pub const FRAME_INSET: f32 = 68.;
pub const ARROW_SIZE: [f32; 2] = [50., 68.];

fn panel_source(assets: &Assets) -> Option<SheetRef> {
    let widget = assets.fields("characterselectpanelhd.json", "Background");
    assets.sheet(widget["filename"].as_str()?)
}

fn build_frame(source: &Sheet) -> Option<SheetRef> {
    if source.size() != [803., 2160.] || source.frames != 1 {
        return None;
    }
    let width = FRAME_WIDTH;
    let mut rgba = vec![0; width * FRAME_HEIGHT * 4];
    for (row, pixels) in rgba.chunks_exact_mut(width * 4).enumerate() {
        let y = row + FRAME_TOP;
        let start = y * source.strip_w as usize * 4;
        let original = &source.rgba[start..start + width * 4];
        if (69..OPENING_BOTTOM).contains(&y) {
            pixels[..73 * 4].copy_from_slice(&original[..73 * 4]);
            pixels[727 * 4..].copy_from_slice(&original[727 * 4..]);
        } else {
            pixels.copy_from_slice(original);
        }

        // Wrap the original lower gold edge around the top. The unequal side lengths
        // end each join where the reflected and original gold have matching brightness.
        let spans = match y {
            64..69 => [68..731, 0..0],
            69..547 => [68..73, 727..731],
            547..593 => [727..731, 0..0],
            _ => continue,
        };
        let reflected_row = (2157 - y) * source.strip_w as usize;
        for span in spans {
            for x in span {
                let offset = (reflected_row + width - 1 - x) * 4;
                pixels[x * 4..x * 4 + 4].copy_from_slice(&source.rgba[offset..offset + 4]);
            }
        }
    }
    Some(std::sync::Arc::new(Sheet {
        name: "bestiary/character-selection-cutout".into(),
        frame_w: width as u32, h: FRAME_HEIGHT as u32, frames: 1,
        stride: width as u32, strip_w: width as u32, rgba, frame_rects: Vec::new(),
    }))
}

pub(crate) struct RailArt {
    source: SheetRef,
    surround: SheetRef,
    /// The cut and turned Advanced Stats socket, one frame per arrow state (the arrow composited into it).
    socket: Option<SheetRef>,
}

fn rail_art(assets: &Assets) -> Option<&RailArt> {
    assets.bestiary_rail.get_or_init(|| {
        let source = panel_source(assets)?;
        let surround = build_frame(&source)?;
        let socket = assets.sheet(STATS_BACKGROUND).zip(arrow_sheet(assets)).and_then(|(b, a)| build_socket(&b, &a));
        Some(RailArt { source, surround, socket })
    }).as_ref()
}

fn tip_mid() -> [f32; 2] {
    let [top, bottom] = SOCKET_TIPS;
    [(top[0] + bottom[0]) * 0.5, (top[1] + bottom[1]) * 0.5]
}

/// cos / sin of the turn that stands the line through both tips upright.
fn socket_turn() -> [f32; 2] {
    let [top, bottom] = SOCKET_TIPS;
    let angle = (bottom[0] - top[0]).atan2(bottom[1] - top[1]);
    [angle.cos(), angle.sin()]
}

/// Socket coordinates (continuous) -> turned canvas coordinates.
fn socket_to_canvas([x, y]: [f32; 2]) -> [f32; 2] {
    let [c, s] = socket_turn();
    let [mx, my] = tip_mid();
    let (dx, dy) = (x - mx, y - my);
    [SOCKET_CANVAS_MID[0] + c * dx - s * dy, SOCKET_CANVAS_MID[1] + s * dx + c * dy]
}

fn inside_cut(x: f32, y: f32) -> bool {
    // convex, clockwise in screen space: every edge keeps the point on its inner side (edges included)
    (0..SOCKET_CUT.len()).all(|i| {
        let [ax, ay] = SOCKET_CUT[i];
        let [bx, by] = SOCKET_CUT[(i + 1) % SOCKET_CUT.len()];
        (bx - ax) * (y - ay) - (by - ay) * (x - ax) >= 0.
    })
}

/// The approved socket for every arrow state: the background rectangle masked by the hexagon cut, the arrow frame
/// composited at its layout offset, then the whole turned about the tips' midpoint (4 x 4 supersampled bilinear).
fn build_socket(background: &Sheet, arrow: &Sheet) -> Option<SheetRef> {
    let [sx, sy, sw, sh] = STATS_SOCKET;
    let [ax, ay] = SOCKET_ARROW_OFFSET;
    let [aw, ah] = [arrow.frame_w as usize, arrow.h as usize];
    if background.frames != 1 || sx + sw > background.frame_w as usize || sy + sh > background.h as usize
        || ax + aw > sw || ay + ah > sh {
        return None;
    }
    // the masked socket, premultiplied
    let mut cut = vec![[0f32; 4]; sw * sh];
    for y in 0..sh {
        for x in 0..sw {
            let mut hits = 0;
            for j in 0..8 {
                for i in 0..8 {
                    hits += inside_cut((x * 8 + i) as f32 / 8., (y * 8 + j) as f32 / 8.) as u32;
                }
            }
            let o = ((sy + y) * background.strip_w as usize + sx + x) * 4;
            let p = &background.rgba[o..o + 4];
            let a = p[3] as f32 / 255. * hits as f32 / 64.;
            cut[y * sw + x] = [p[0] as f32 / 255. * a, p[1] as f32 / 255. * a, p[2] as f32 / 255. * a, a];
        }
    }
    let [cw, ch] = SOCKET_CANVAS;
    let frames = arrow.frames as usize;
    let mut rgba = vec![0u8; cw * frames * ch * 4];
    let [c, s] = socket_turn();
    let [mx, my] = tip_mid();
    for frame in 0..frames {
        let mut layer = cut.clone();
        let [fx, _, _, _] = arrow.frame_rect(frame as u32);
        for y in 0..ah {
            for x in 0..aw {
                let o = (y * arrow.strip_w as usize + fx as usize + x) * 4;
                let p = &arrow.rgba[o..o + 4];
                let a = p[3] as f32 / 255.;
                let d = &mut layer[(ay + y) * sw + ax + x];
                for k in 0..3 {
                    d[k] = p[k] as f32 / 255. * a + d[k] * (1. - a);
                }
                d[3] = a + d[3] * (1. - a);
            }
        }
        let sample = |u: f32, v: f32| -> [f32; 4] {
            // bilinear on pixel centres, transparent outside the socket
            let (fu, fv) = (u - 0.5, v - 0.5);
            let (iu, iv) = (fu.floor(), fv.floor());
            let (tu, tv) = (fu - iu, fv - iv);
            let mut out = [0.; 4];
            for (du, dv, w) in [(0., 0., (1. - tu) * (1. - tv)), (1., 0., tu * (1. - tv)), (0., 1., (1. - tu) * tv), (1., 1., tu * tv)] {
                let (x, y) = (iu + du, iv + dv);
                if x < 0. || y < 0. || x >= sw as f32 || y >= sh as f32 {
                    continue;
                }
                let p = layer[y as usize * sw + x as usize];
                for k in 0..4 {
                    out[k] += p[k] * w;
                }
            }
            out
        };
        for y in 0..ch {
            for x in 0..cw {
                let mut acc = [0f32; 4];
                for j in 0..4 {
                    for i in 0..4 {
                        let dx = x as f32 + (i as f32 + 0.5) / 4. - SOCKET_CANVAS_MID[0];
                        let dy = y as f32 + (j as f32 + 0.5) / 4. - SOCKET_CANVAS_MID[1];
                        let p = sample(mx + c * dx + s * dy, my - s * dx + c * dy);
                        for k in 0..4 {
                            acc[k] += p[k] / 16.;
                        }
                    }
                }
                let o = (y * cw * frames + frame * cw + x) * 4;
                if acc[3] > 0. {
                    for k in 0..3 {
                        rgba[o + k] = (acc[k] / acc[3] * 255.).round().clamp(0., 255.) as u8;
                    }
                    rgba[o + 3] = (acc[3] * 255.).round().clamp(0., 255.) as u8;
                }
            }
        }
    }
    Some(std::sync::Arc::new(Sheet {
        name: "bestiary/advanced-stats-socket".into(),
        frame_w: cw as u32, h: ch as u32, frames: frames as u32,
        stride: cw as u32, strip_w: (cw * frames) as u32, rgba, frame_rects: Vec::new(),
    }))
}

/// Centre x of the Advanced Stats arrow on a rail drawn into `rail` at `arrow_scale` output px per source px: the cut's
/// tips on the border's centreline, the arrow half a socket pixel right of them (it spans socket x 5..55).
pub fn info_arrow_center_x(rail: Rect, arrow_scale: f32) -> f32 {
    let arrow_center = SOCKET_ARROW_OFFSET[0] as f32 + ARROW_SIZE[0] * 0.5;
    rail.x + rail.w * BORDER_AXIS / FRAME_WIDTH as f32 + (arrow_center - tip_mid()[0]) * arrow_scale
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArrowState {
    pub hovered: bool,
    pub pressed: bool,
    /// The host displays the open information pane. The source widget has no expanded frame.
    pub expanded: bool,
}

impl ArrowState {
    fn frame(self) -> u32 {
        let frames = Frames::default();
        if self.pressed {
            frames.pressed
        } else if self.hovered {
            INFO_HOVER_FRAME
        } else {
            frames.normal
        }
    }
}

fn arrow_sheet(assets: &Assets) -> Option<SheetRef> {
    let sheet = assets.sheet(INFO_ARROW)?;
    (sheet.size() == ARROW_SIZE && sheet.frames > INFO_HOVER_FRAME).then_some(sheet)
}

/// Warm the shared sprite cache before the cinematic picker opens.
pub fn preload(assets: &Assets) -> bool {
    rail_art(assets).is_some() && arrow_sheet(assets).is_some()
}

pub fn draw_panel_frame(ui: &mut Ui<'_>, bounds: Rect) -> bool {
    let Some(art) = rail_art(ui.assets) else { return false };
    ui.image_in(&art.surround, 0, bounds, [1.; 4]);
    true
}

/// Lower edge of the transparent cutout, measured on the stretched frame art.
pub fn opening_bottom(rail: Rect) -> f32 {
    rail.y + rail.h * (OPENING_BOTTOM - FRAME_TOP) as f32 / FRAME_HEIGHT as f32
}

/// The transparent cutout between the painted gold edges (source x 73..727, rows 69..2085) on the stretched frame
/// art: the rails' own metal surrounds it.
pub fn opening(rail: Rect) -> Rect {
    let sx = rail.w / FRAME_WIDTH as f32;
    let sy = rail.h / FRAME_HEIGHT as f32;
    let top = rail.y + (69 - FRAME_TOP) as f32 * sy;
    Rect::new(rail.x + PLATE[0] * sx, top, PLATE[2] * sx, (opening_bottom(rail) - top).max(0.))
}

/// The bottom backing ends immediately above the original gold line. A second
/// identical module stacks above it. Both are independent of the shared surround.
pub fn lower_plate(rail: Rect) -> Rect {
    let sx = rail.w / FRAME_WIDTH as f32;
    let sy = rail.h / FRAME_HEIGHT as f32;
    Rect::new(rail.x + PLATE[0] * sx, rail.y + (1922 - FRAME_TOP) as f32 * sy,
              PLATE[2] * sx, PLATE[3] * sy)
}

pub fn button_face(plate: Rect) -> Rect {
    let sx = plate.w / PLATE[2];
    let sy = plate.h / PLATE[3];
    Rect::new(plate.x + 92. * sx, plate.y + 24. * sy, 470. * sx, 118. * sy)
}

pub fn draw_plate(ui: &mut Ui<'_>, bounds: Rect) {
    if let Some(art) = rail_art(ui.assets) {
        ui.image_part(&art.source, 0, PLATE, bounds, [1.; 4]);
    }
}

/// Fit the whole title piece, preserving its aspect ratio and all source pixels.
pub fn draw_character_title_strip(ui: &mut Ui<'_>, bounds: Rect) -> Rect {
    let Some(sheet) = ui.sheet(TITLE_SHEET) else { return bounds };
    let [w, h] = sheet.size();
    let scale = ui.scale.min(bounds.w / w).min(bounds.h / h);
    let [x, y] = bounds.center();
    let strip = Rect::new(x - w * scale * 0.5, y - h * scale * 0.5, w * scale, h * scale);
    ui.image_in(&sheet, 0, strip, [1.; 4]);
    let pad = (22. * scale).min(strip.w * 0.2);
    Rect::new(strip.x + pad, strip.y, strip.w - 2. * pad, strip.h)
}

/// The caller fits the original Bestiary background at its full aspect ratio.
pub fn draw_overview_frame(ui: &mut Ui<'_>, bounds: Rect) {
    ui.fill(bounds, [0.02, 0.02, 0.02, 1.]);
    if let Some(sheet) = ui.sheet(crate::ui::WINDOW_SHEET) {
        ui.image_in(&sheet, 0, bounds, [1.; 4]);
    }
}

/// Draw the installed Advanced Stats arrow at native UI scale inside its hit rectangle.
pub fn draw_info_arrow(ui: &mut Ui<'_>, bounds: Rect, state: ArrowState) -> bool {
    let Some(sheet) = arrow_sheet(ui.assets) else { return false };
    let [w, h] = sheet.size();
    let scale = ui.scale.min(bounds.w / w).min(bounds.h / h);
    if !scale.is_finite() || scale <= 0. {
        return false;
    }
    let [x, y] = bounds.center();
    let (w, h) = (w * scale, h * scale);
    let dst = Rect::new(x - w * 0.5, y - h * 0.5, w, h);
    if let Some(socket) = rail_art(ui.assets).and_then(|art| art.socket.clone()) {
        // the turned cut carries the arrow state; its tips' midpoint keeps its place relative to the arrow
        ui.image_in(&socket, state.frame(), socket_rect(dst, scale), [1.; 4]);
    } else {
        ui.image_in(&sheet, state.frame(), dst, [1.; 4]);
    }
    true
}

/// Output rectangle of the turned socket canvas for an arrow drawn (unturned) into `arrow`.
fn socket_rect(arrow: Rect, scale: f32) -> Rect {
    let [mx, my] = tip_mid();
    let mid = [arrow.x + (mx - SOCKET_ARROW_OFFSET[0] as f32) * scale, arrow.y + (my - SOCKET_ARROW_OFFSET[1] as f32) * scale];
    let [cw, ch] = SOCKET_CANVAS.map(|v| v as f32 * scale);
    Rect::new(mid[0] - SOCKET_CANVAS_MID[0] * scale, mid[1] - SOCKET_CANVAS_MID[1] * scale, cw, ch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::{GameReader, sprite_path};
    use crate::draw::{Tex, raster};
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};

    fn write_png(path: &std::path::Path, w: u32, h: u32, rgba: &[u8]) {
        let file = std::fs::File::create(path).unwrap();
        let mut png = png::Encoder::new(file, w, h);
        png.set_color(png::ColorType::Rgba);
        png.set_depth(png::BitDepth::Eight);
        png.write_header().unwrap().write_image_data(rgba).unwrap();
    }

    /// `[x, y, w, h]` of `image` (`width` wide) enlarged `k` times, nearest neighbour.
    fn nearest_crop(image: &[u8], width: usize, [x0, y0, w, h]: [usize; 4], k: usize) -> Vec<u8> {
        let mut out = vec![0u8; w * k * h * k * 4];
        for y in 0..h * k {
            for x in 0..w * k {
                let o = ((y0 + y / k) * width + x0 + x / k) * 4;
                let d = (y * w * k + x) * 4;
                out[d..d + 4].copy_from_slice(&image[o..o + 4]);
            }
        }
        out
    }

    /// The Advanced Stats socket: the hexagon cut out of the (opaque) character sheet background, turned so both gold
    /// tips stand on the rail border's centreline, every arrow state baked in; on a 1080p rail it changes no rail pixel
    /// outside the cut, its tips lie on the border axis and the click target is centred on the drawn arrow.
    #[test]
    fn installed_stats_socket_cut_and_tip_alignment() {
        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).expect("installed UI assets and fonts");
        let background = assets.sheet(STATS_BACKGROUND).unwrap();
        let arrow = arrow_sheet(&assets).unwrap();
        let src = |s: &Sheet, x: usize, y: usize| -> [u8; 4] {
            let o = (y * s.strip_w as usize + x) * 4;
            s.rgba[o..o + 4].try_into().unwrap()
        };
        // why the rectangle of 4b468d82c covered the rail: the background is opaque in all four socket corners
        let [sx, sy, sw, sh] = STATS_SOCKET;
        for (x, y) in [(0, 0), (sw - 1, 0), (0, sh - 1), (sw - 1, sh - 1), (3, 10), (sw - 4, sh - 11)] {
            assert_eq!(src(&background, sx + x, sy + y)[3], 255, "socket corner ({x}, {y}) of the source rectangle");
        }
        let socket = rail_art(&assets).unwrap().socket.clone().expect("derived socket");
        assert!(std::sync::Arc::ptr_eq(&socket, rail_art(&assets).unwrap().socket.as_ref().unwrap()));
        assert_eq!((socket.frame_w, socket.h, socket.frames), (64, 150, arrow.frames));
        let canvas = |frame: u32, [x, y]: [f32; 2]| -> [u8; 4] {
            let [fx, _, _, _] = socket.frame_rect(frame);
            src(&socket, fx as usize + x.floor() as usize, y.floor() as usize)
        };
        // the tips stand upright on the canvas centre line, the turn is the approved -0.85 degrees
        let [top, bottom] = SOCKET_TIPS.map(socket_to_canvas);
        assert!((top[0] - SOCKET_CANVAS_MID[0]).abs() < 1e-4 && (bottom[0] - SOCKET_CANVAS_MID[0]).abs() < 1e-4, "{top:?} {bottom:?}");
        let degrees = socket_turn()[1].atan2(socket_turn()[0]).to_degrees();
        assert!((degrees + 0.8488).abs() < 1e-3, "turn {degrees}");
        for frame in 0..socket.frames {
            // nothing of the rectangle's corners (outside the hexagon) survives; the bed and arrow do
            for corner in [[1.5, 1.5], [57.5, 1.5], [1.5, 145.5], [57.5, 145.5], [8., 12.], [51., 135.]] {
                assert_eq!(canvas(frame, socket_to_canvas(corner))[3], 0, "frame {frame}: corner {corner:?} cut");
            }
            for inside in [[29.5, 74.], [29., 4.], [29., 143.], [4., 74.], [55., 74.]] {
                assert!(canvas(frame, socket_to_canvas(inside))[3] >= 250, "frame {frame}: {inside:?} kept");
            }
            // the gold ornaments right inside the tips (the tips themselves are the faint outermost gold pixels,
            // (51, 28, 18) on the source; two rows inward both triangles carry full gold, (131, 102, 63))
            for tip in [[30.5, 8.5], [28.5, 139.5]] {
                let [r, g, b, a] = canvas(frame, socket_to_canvas(tip));
                assert!(a >= 128 && r as f32 > b as f32 * 1.35 && r > 50 && r >= g, "frame {frame}: gold tip {tip:?} {:?}", [r, g, b, a]);
            }
        }
        let frame_pixels = |f: u32| {
            let [fx, _, fw, fh] = socket.frame_rect(f);
            (0..fh).flat_map(|y| (fx..fx + fw).map(move |x| (x, y))).map(|(x, y)| src(&socket, x as usize, y as usize)).collect::<Vec<_>>()
        };
        assert_ne!(frame_pixels(0), frame_pixels(3), "hover state baked in");
        assert_ne!(frame_pixels(0), frame_pixels(1), "pressed state baked in");

        // 1080p: the Bestiary's left rail (1920 x 1080 picker: 401.5 px wide), the arrow at half scale
        let (w, h) = (1920usize, 1080usize);
        let rail = Rect::new(0., 0., 401.5, 1080.);
        let scale = 0.5;
        let axis = rail.x + rail.w * BORDER_AXIS / FRAME_WIDTH as f32;
        let center_x = info_arrow_center_x(rail, scale);
        assert!((center_x - (axis + 0.5 * scale)).abs() < 1e-4, "arrow centre {center_x} vs axis {axis}");
        let bounds = Rect::new(center_x - 12.5, 540. - 17., 25., 34.);
        let mut fonts = Fonts::new(&assets).unwrap();
        let input = Input::default();
        let render = |fonts: &mut Fonts, rail_on: bool, state: Option<ArrowState>, fill: u8| -> Vec<u8> {
            let mut ui_state = UiState::default();
            let mut ui = Ui::new(&assets, fonts, &input, &mut ui_state, w as u32, h as u32);
            if rail_on {
                assert!(draw_panel_frame(&mut ui, rail));
            }
            if let Some(state) = state {
                assert!(draw_info_arrow(&mut ui, bounds, state));
            }
            let mut image = vec![fill; w * h * 4];
            if fill != 0 {
                image.chunks_exact_mut(4).for_each(|p| p[3] = 255);
            }
            raster(&ui.list, &ui.fonts.atlas, &mut image, w as u32, h as u32);
            image
        };
        let base = render(&mut fonts, true, None, 38);
        let proof = std::env::var_os("D2R_CINEMATIC_UI_PROOF").map(std::path::PathBuf::from);
        let arrow_dst = Rect::new(bounds.x, bounds.y, 25., 34.);
        let drawn = socket_rect(arrow_dst, scale);
        // the old rectangle on screen (socket pixels at the same scale, unturned): its corners must keep the rail
        let old = Rect::new(arrow_dst.x - 5. * scale, arrow_dst.y - 43. * scale, sw as f32 * scale, sh as f32 * scale);
        for (index, (state, frame)) in [
            (ArrowState::default(), 0),
            (ArrowState { hovered: true, ..Default::default() }, 3),
            (ArrowState { hovered: true, pressed: true, ..Default::default() }, 1),
            (ArrowState { expanded: true, ..Default::default() }, 0),
        ].into_iter().enumerate() {
            let alone = render(&mut fonts, false, Some(state), 0);
            let both = render(&mut fonts, true, Some(state), 38);
            let mut changed = 0;
            let mut corner_kept = 0;
            for y in 0..h {
                for x in 0..w {
                    let o = (y * w + x) * 4;
                    if alone[o + 3] == 0 {
                        assert_eq!(base[o..o + 4], both[o..o + 4], "state {index}: rail pixel ({x}, {y}) outside the cut");
                        let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                        corner_kept += (cx > old.x && cx < old.right() && cy > old.y && cy < old.bottom()) as u32;
                    } else {
                        changed += 1;
                        let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                        assert!(cx > drawn.x - 1. && cx < drawn.right() + 1. && cy > drawn.y - 1. && cy < drawn.bottom() + 1.);
                    }
                }
            }
            // the four triangles the hexagon leaves of the 59 x 147 rectangle cover 4 x 435 socket px = ~435 px here
            assert!(corner_kept >= 350, "state {index}: rail kept in the old rectangle's corners: {corner_kept} px");
            // gold tips on the raster: centroid of the gold ink in the 3 outermost gold rows at either end
            let gold = |x: usize, y: usize| {
                let o = (y * w + x) * 4;
                let [r, g, b, a] = [alone[o], alone[o + 1], alone[o + 2], alone[o + 3]];
                a > 130 && r > 50 && r as f32 > b as f32 * 1.35 && r >= g
            };
            let (x0, x1) = (drawn.x.floor() as usize, drawn.right().ceil() as usize);
            let rows: Vec<usize> = (drawn.y.floor() as usize..drawn.bottom().ceil() as usize)
                .filter(|&y| (x0..x1).any(|x| gold(x, y))).collect();
            let centroid = |ys: &[usize]| {
                let (mut sum, mut n) = (0., 0.);
                for &y in ys {
                    for x in (x0..x1).filter(|&x| gold(x, y)) {
                        sum += x as f32 + 0.5;
                        n += 1.;
                    }
                }
                sum / n
            };
            let (top_x, bottom_x) = (centroid(&rows[..3]), centroid(&rows[rows.len() - 3..]));
            eprintln!("SOCKET state {index} (frame {frame}): axis {axis:.3}, tips at x {top_x:.2} (rows {:?}) / {bottom_x:.2} (rows {:?}), \
                {changed} px drawn, {corner_kept} rail px kept inside the old rectangle {old:?}, canvas {drawn:?}, click centre {:.3}",
                &rows[..3], &rows[rows.len() - 3..], bounds.center()[0]);
            assert!((top_x - axis).abs() <= 0.75 && (bottom_x - axis).abs() <= 0.75, "state {index}: tips {top_x} / {bottom_x} vs axis {axis}");
            assert!((bounds.center()[0] - (axis + 0.5 * scale)).abs() < 1e-4);
            if let Some(dir) = &proof {
                // the approved mockup's detail box: 123 x 124 px around the socket, 3x nearest
                let box_ = [(axis - 46.8).round() as usize, 478usize, 123, 124];
                let tag = ["normal", "hover", "pressed", "expanded"][index];
                write_png(&dir.join(format!("stats-socket-{tag}-detail-1080p.png")), 369, 372, &nearest_crop(&both, w, box_, 3));
                if index == 0 {
                    write_png(&dir.join("stats-socket-rail-only-detail-1080p.png"), 369, 372, &nearest_crop(&base, w, box_, 3));
                    write_png(&dir.join("stats-socket-rail-1080p.png"), w as u32, h as u32, &both);
                }
            }
        }
    }

    #[test]
    fn installed_cinematic_chrome_raster_batch() {
        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).expect("installed UI assets and fonts");
        assert!(preload(&assets));
        for (layout, widget, name) in [
            ("characterselectpanelhd.json", "Background", "FrontEnd/HD/Final/FrontEnd_RightPanel"),
            ("characterstatspanelhd.json", "AdvancedStats", INFO_ARROW),
        ] {
            let fields = assets.fields(layout, widget);
            let installed = fields["filename"].as_str().expect("installed widget sprite");
            assert_eq!(sprite_path(installed), sprite_path(name));
        }
        assert_eq!(
            assets.fields("characterstatspanelhd.json", "AdvancedStats")["hoveredFrame"].as_u64(),
            Some(INFO_HOVER_FRAME.into()),
        );
        let frame = &rail_art(&assets).unwrap().surround;
        assert!(std::sync::Arc::ptr_eq(frame, &rail_art(&assets).unwrap().surround));
        let original = panel_source(&assets).unwrap();
        let pixel = |s: &Sheet, x: usize, y: usize| -> [u8; 4] {
            let offset = (y * s.strip_w as usize + x) * 4;
            s.rgba[offset..offset + 4].try_into().unwrap()
        };
        for (x,y) in [(391,67),(70,546),(728,592)] {
            assert_eq!(pixel(frame,x,y-FRAME_TOP), pixel(&original,799-x,2157-y));
        }
        for (x,y) in [(70,547),(728,593),(370,2090)] {
            assert_eq!(pixel(frame,x,y-FRAME_TOP), pixel(&original,x,y));
        }
        assert_eq!(pixel(frame,370,1200), [0;4]);
        let arrow = arrow_sheet(&assets).unwrap();
        assert_eq!(arrow.frames, 4);

        let mut fonts = Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let input = Input::default();
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        let left = Rect::new(0., 0., 389., 1080.);
        let right = Rect::new(1531., 0., 389., 1080.);
        assert!(draw_panel_frame(&mut ui, left));
        assert!(draw_panel_frame(&mut ui, right));
        assert_eq!(ui.list.quads.len(), 2);
        assert!(ui.list.quads.iter().all(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, frame))));
        for (index, (state, frame)) in [
            (ArrowState::default(), 0),
            (ArrowState { hovered: true, ..Default::default() }, 3),
            (ArrowState { hovered: true, pressed: true, ..Default::default() }, 1),
            (ArrowState { expanded: true, ..Default::default() }, 0),
        ].into_iter().enumerate() {
            let bounds = Rect::new(368., 400. + 84. * index as f32, 42., 42.);
            let before = ui.list.quads.len();
            assert!(draw_info_arrow(&mut ui, bounds, state));
            // one quad: the cut, turned socket with this arrow state baked in, its tips' midpoint fixed to the arrow
            assert_eq!(ui.list.quads.len(), before + 1);
            let q = ui.list.quads.last().unwrap();
            let socket = rail_art(&assets).unwrap().socket.clone().unwrap();
            assert!(matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, &socket)));
            assert_eq!(q.src, socket.frame_rect(frame).map(|v| v as f32));
            // arrow 25 x 34 at (376.5, 404 + 84 i); tips' midpoint (29.5, 74) - (5, 43) socket px right / below it
            assert_eq!(q.dst, [372.75, 382. + 84. * index as f32, 32., 75.]);
        }

        let mut image = vec![0; 1920 * 1080 * 4];
        raster(&ui.list, &ui.fonts.atlas, &mut image, 1920, 1080);
        let alpha = |x: usize, y: usize| image[(y * 1920 + x) * 4 + 3];
        assert_eq!(alpha(195, 540), 0);
        assert_eq!(alpha(1725, 540), 0);
        assert!(alpha(15, 540) > 0);
        assert!(alpha(1905, 540) > 0);
        assert_eq!(alpha(39, 540), 0);
        assert_eq!(alpha(1880, 540), 0);
        if let Some(path) = std::env::var_os("D2R_CINEMATIC_CHROME_TEST_PNG") {
            let file = std::fs::File::create(path).unwrap();
            let mut png = png::Encoder::new(file, 1920, 1080);
            png.set_color(png::ColorType::Rgba);
            png.set_depth(png::BitDepth::Eight);
            png.write_header().unwrap().write_image_data(&image).unwrap();
        }
        assert!(draw_panel_frame(&mut ui, Rect::new(42., 25., 40., 80.)));
        assert_eq!(ui.list.quads.last().unwrap().dst[2..], [40., 80.]);
    }
}
