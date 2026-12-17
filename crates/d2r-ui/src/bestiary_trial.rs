//! Fullscreen Bestiary header and search layouts (user's final choice 2026-11-25). The default ([`Trial::default`]) is
//! A2209 frame 1 on both rails with the A2151 search input and the results header; the alternatives stay selectable:
//!
//! - Header (left "Bestiary", right the selected monster): `D2R_BESTIARY_HEADER_TRIAL`
//!   - `tab1` (default) / `tab2` / `tab3`: A2209 `FrontEnd_Tabs` frames 1..3 (indices 0..2; frame 1 keeps its bottom
//!     blue gem), with the tab's top and side metal removed and the face stretched to the rail opening, 30 px per em
//!     title at the 328 px opening of 1080p;
//!   - `newchar`: A2255 `FrontEnd_NewCharButton` frame 0 with both ornament ends, cropped to its visible pixels and
//!     inset in the rail opening, 20 px per em title;
//!   - `strip`: the previous title strip.
//!   Titles are gold over a 2 px southeast shadow, centred by their ink on the face and raised 4 px (at the 328 px
//!   opening, scaled); they shrink only when the measured ink plus the shadow exceeds the face, so a whole name stays
//!   visible.
//! - Search (left rail): `D2R_BESTIARY_SEARCH_TRIAL`
//!   - default: A2151 `FrontEnd_CharNameEntry` as the search input (hint, typed text and caret in its source text box),
//!     then the results header: the live count left and the A2157 `FrontEnd_Cog` button right, before the scroll
//!     bar. The cog (normal / hover / pressed) opens the existing filter chooser (All Monsters, Bosses, ...);
//!   - `dropdown`: the previous search field, filter drop-down and count rows.
use crate::assets::{Assets, Sheet, SheetRef};
use crate::cinematic_chrome;
use crate::draw::Rect;
use crate::ui::Frames;

pub const TABS: &str = "FrontEnd\\HD\\Final\\FrontEnd_Tabs";
pub const NEW_CHAR: &str = "FrontEnd\\HD\\FrontEnd_NewCharButton";
pub const NAME_ENTRY: &str = "FrontEnd\\HD\\Final\\FrontEnd_CharNameEntry";
pub const COG: &str = "FrontEnd\\HD\\Final\\FrontEnd_Cog";
/// SOURCE charactercreatepanelhd.json: `InputText` (-360, 1806, 714 x 80) inside `InputBackground` (-444, 1778), the
/// text box relative to the 882 x 143 entry art.
pub const NAME_TEXT: [f32; 4] = [84., 28., 714., 80.];
pub const NAME_SIZE: [f32; 2] = [882., 143.];
/// Outer vertical edges of the rectangular rim in A2151 frame 0, excluding the gold finials.
pub const NAME_RIM_X: [f32; 2] = [49., 832.];
/// SOURCE mainmenupanelhd.json `OnlinePlaySettingsButton` (ButtonWidget): hoveredFrame 2, disabledFrame 3; pressed 1 is
/// the ButtonWidget default used by the other buttons here.
pub const COG_FRAMES: Frames = Frames { normal: 0, pressed: 1, disabled: 3, hovered: 2 };
pub const COG_SIZE: [f32; 2] = [92., 88.];
/// AUTHORED: the new-character button sits this far (layout units) inside the opening, like the rail controls' gutter.
const NEW_CHAR_INSET: f32 = 42.;
/// AUTHORED: the title's share of the new-character button between its ornament ends.
const NEW_CHAR_TEXT: f32 = 0.62;
/// AUTHORED (user / root reference 2026-11-25): title pixels per em at the 328 px rail opening of 1080p, scaled with
/// the opening: the A2209 tabs 30, A2255 the original 20.
pub const TAB_TITLE_EM: f32 = 30.;
/// AUTHORED (final choice): the title ink sits this many pixels (at the 328 px opening, scaled) above the face centre.
pub const TITLE_RAISE: f32 = 4.;
pub const NEW_CHAR_TITLE_EM: f32 = 20.;
pub const TITLE_OPENING: f32 = 328.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Header {
    /// The previous title strip (character-sheet title plate).
    Strip,
    /// A2209 frame index 0..2 (user frames 1..3), 30 px per em title; frame 1 is the default.
    Tab(u32),
    /// A2255, 20 px per em title.
    NewChar,
}

impl Default for Header {
    /// The user's final choice 2026-11-25: A2209 frame 1.
    fn default() -> Self {
        Header::Tab(0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Search {
    /// The previous search field, filter drop-down and count rows.
    Dropdown,
    /// A2151 search input, then a results header: the live count left, the A2157 cog right before the scroll bar.
    #[default]
    Results,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trial {
    pub header: Header,
    pub search: Search,
}

impl Trial {
    /// The previous layout (title strip, search field, filter drop-down, count row).
    pub const LEGACY: Trial = Trial { header: Header::Strip, search: Search::Dropdown };
}

/// AUTHORED (user / root reference 2026-11-25, 1080p, 328 px opening): pixels per em x 2 = layout units per em of the
/// search hint / typed text (18 px) and of the results count (17 px).
pub const SEARCH_TEXT_EM: f32 = 36.;
pub const COUNT_TEXT_EM: f32 = 34.;

pub const HEADER_ENV: &str = "D2R_BESTIARY_HEADER_TRIAL";
pub const SEARCH_ENV: &str = "D2R_BESTIARY_SEARCH_TRIAL";

impl Trial {
    /// Unknown or empty values keep the default layout.
    pub fn parse(header: &str, search: &str) -> Self {
        let header = match header.trim().to_ascii_lowercase().as_str() {
            "strip" | "legacy" | "off" => Header::Strip,
            "tab2" | "a2209-2" => Header::Tab(1),
            "tab3" | "a2209-3" => Header::Tab(2),
            "newchar" | "a2255" => Header::NewChar,
            _ => Header::Tab(0),
        };
        let search = match search.trim().to_ascii_lowercase().as_str() {
            "dropdown" | "legacy" | "off" => Search::Dropdown,
            _ => Search::Results,
        };
        Self { header, search }
    }

    pub fn from_env() -> Self {
        let get = |name| std::env::var(name).unwrap_or_default();
        Self::parse(&get(HEADER_ENV), &get(SEARCH_ENV))
    }

    /// File-name label of a combination, e.g. `tab1-results`.
    pub fn label(self) -> String {
        let header = match self.header {
            Header::Strip => "strip".to_string(),
            Header::Tab(frame) => format!("tab{}", frame + 1),
            Header::NewChar => "newchar".to_string(),
        };
        let search = match self.search {
            Search::Dropdown => "dropdown",
            Search::Results => "results",
        };
        format!("{header}-{search}")
    }
}

/// A2209 frame crop (frame-relative source pixels) and the tab body height (to the side metal's last row).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabCrop {
    pub src: [f32; 4],
    pub body_h: f32,
}

/// Flush at the tab's own metal: the first row / columns whose alpha reaches half, down to the lowest visible pixel
/// (frame 0 keeps its blue gem). The body ends where the side metal ends.
pub fn tab_crop(sheet: &Sheet, frame: u32) -> Option<TabCrop> {
    let [fx, _, fw, fh] = sheet.frame_rect(frame);
    let alpha = |x: u32, y: u32| sheet.rgba[((y * sheet.strip_w + fx + x) * 4 + 3) as usize];
    let solid_col = |x: u32| (0..fh).any(|y| alpha(x, y) >= 128);
    let solid_row = |y: u32| (0..fw).any(|x| alpha(x, y) >= 128);
    let left = (0..fw).find(|&x| solid_col(x))?;
    let right = (0..fw).rev().find(|&x| solid_col(x))? + 1;
    let top = (0..fh).find(|&y| solid_row(y))?;
    let bottom = (0..fh).rev().find(|&y| (0..fw).any(|x| alpha(x, y) > 0))? + 1;
    let side = left + (right - left) / 10;
    let body = (top..bottom).rev().find(|&y| alpha(side, y) >= 128).map_or(bottom, |y| y + 1);
    Some(TabCrop { src: [left as f32, top as f32, (right - left) as f32, (bottom - top) as f32], body_h: (body - top) as f32 })
}

/// Vertical bounds of the search box's solid rim, in fractions of its frame height.
pub fn entry_rim(sheet: &Sheet) -> Option<[f32; 2]> {
    let [x, y, width, height] = sheet.frame_rect(0);
    let solid_row = |&row: &u32| {
        let start = (((y + row) * sheet.strip_w + x) * 4) as usize;
        let end = start + width as usize * 4;
        sheet.rgba[start..end].chunks_exact(4).any(|pixel| pixel[3] >= 128)
    };
    let top = (0..height).find(solid_row)?;
    let bottom = (top..height).rfind(solid_row)? + 1;
    Some([top as f32 / height as f32, bottom as f32 / height as f32])
}

/// Build the approved first tab once from its installed RGBA sprite. Coordinates
/// after cropping are relative to the title face, with the crystal tip at x=155.
pub(crate) fn centered_title(tabs: &Sheet) -> Option<Sheet> {
    const CROP_X: usize = 5;
    const CROP_Y: usize = 3;
    const WIDTH: usize = 317;
    const HEIGHT: usize = 80;
    const RIGHT_START: usize = 168;
    // Nearest-column reduction of the 149 px right strip to the approved 142 px.
    const OMIT_IN_RIGHT: [usize; 7] = [10, 32, 53, 74, 95, 117, 138];
    if tabs.frames == 0 || (tabs.frame_w as usize) < CROP_X + WIDTH || (tabs.h as usize) < CROP_Y + HEIGHT {
        return None;
    }
    let output_width = WIDTH - OMIT_IN_RIGHT.len();
    let mut rgba = Vec::with_capacity(output_width * HEIGHT * 4);
    for y in CROP_Y..CROP_Y + HEIGHT {
        let start = (y * tabs.strip_w as usize + CROP_X) * 4;
        let row = tabs.rgba.get(start..start + WIDTH * 4)?;
        rgba.extend_from_slice(&row[..RIGHT_START * 4]);
        for (column, pixel) in row[RIGHT_START * 4..].chunks_exact(4).enumerate() {
            if !OMIT_IN_RIGHT.contains(&column) {
                rgba.extend_from_slice(pixel);
            }
        }
    }
    let w = output_width as u32;
    Some(Sheet { name: format!("{}#centered-title", tabs.name), frame_w: w, h: HEIGHT as u32,
        frames: 1, stride: w, strip_w: w, rgba, frame_rects: Vec::new() })
}

/// A2209 face rectangles on their drawing sheets. Frame zero uses the cached centered strip. The last row of the
/// straight lower trim is 68 on the active tab and 65 on both other tabs.
pub fn tab_face(frame: u32) -> Option<TabCrop> {
    match frame {
        0 => Some(TabCrop { src: [0., 0., 310., 80.], body_h: 66. }),
        1 | 2 => Some(TabCrop { src: [5., 5., 322., 66.], body_h: 61. }),
        _ => None,
    }
}

/// Where a header trial draws on one rail.
pub struct HeaderArt {
    pub sheet: SheetRef,
    pub frame: u32,
    /// Frame-relative source rectangle.
    pub src: [f32; 4],
    pub dst: Rect,
    /// The title's box.
    pub text: Rect,
    /// Title pixels per em at this opening (before width fitting).
    pub em: f32,
    /// Output y of the header's straight bottom border beside the face (the A2209 side metal's last row, read on an
    /// off-centre source column, so the hanging crystal is not counted); the art bottom for A2255.
    pub border: f32,
}

/// `scale` = layout units to output pixels. None for [`Header::Strip`] or missing art.
pub fn header_art(assets: &Assets, header: Header, rail: Rect, scale: f32) -> Option<HeaderArt> {
    let opening = cinematic_chrome::opening(rail);
    match header {
        Header::Strip => None,
        Header::Tab(frame) => {
            let sheet = if frame == 0 { assets.bestiary_title.clone()? } else { assets.sheet(TABS)? };
            if sheet.frames <= frame {
                return None;
            }
            let crop = tab_face(frame)?;
            let k = opening.w / TITLE_OPENING;
            let height = if frame == 0 { 75. } else { 68. };
            let dst = Rect::new(opening.x, opening.y, opening.w, height * k);
            let body = dst.h * crop.body_h / crop.src[3];
            let pad = 22. * k;
            let text = Rect::new(dst.x + pad, dst.y, (dst.w - 2. * pad).max(0.), body);
            let border = dst.y + body;
            Some(HeaderArt { sheet, frame, src: crop.src, dst, text, em: TAB_TITLE_EM * opening.w / TITLE_OPENING, border })
        }
        Header::NewChar => {
            // the whole button with both ornament ends, cropped to its visible pixels like the tabs
            let sheet = assets.sheet(NEW_CHAR)?;
            let crop = tab_crop(&sheet, 0)?;
            let inset = NEW_CHAR_INSET * scale;
            let width = (opening.w - 2. * inset).max(0.);
            let k = width / crop.src[2];
            let dst = Rect::new(opening.x + inset, opening.y + inset * 0.5, width, crop.src[3] * k);
            let text_w = dst.w * NEW_CHAR_TEXT;
            let text = Rect::new(dst.x + (dst.w - text_w) * 0.5, dst.y, text_w, dst.h);
            Some(HeaderArt { sheet, frame: 0, src: crop.src, dst, text, em: NEW_CHAR_TITLE_EM * opening.w / TITLE_OPENING,
                border: dst.bottom() })
        }
    }
}

/// The search text box inside the name-entry art drawn at `entry`.
pub fn name_text(entry: Rect) -> Rect {
    let [x, y, w, h] = NAME_TEXT;
    let [sw, sh] = NAME_SIZE;
    Rect::new(entry.x + entry.w * x / sw, entry.y + entry.h * y / sh, entry.w * w / sw, entry.h * h / sh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trial_switches_parse_and_default_to_the_shipping_layout() {
        assert_eq!(Trial::parse("", ""), Trial::default());
        assert_eq!(Trial::default(), Trial { header: Header::Tab(0), search: Search::Results });
        assert_eq!(Trial::parse("unknown", "nope"), Trial::default());
        assert_eq!(Trial::parse("tab1", "results"), Trial::default());
        assert_eq!(Trial::parse("newchar", ""), Trial { header: Header::NewChar, search: Search::Results });
        assert_eq!(Trial::parse("A2255", "off"), Trial { header: Header::NewChar, search: Search::Dropdown });
        assert_eq!(Trial::parse("TAB3", "legacy"), Trial { header: Header::Tab(2), search: Search::Dropdown });
        assert_eq!(Trial::parse("strip", "dropdown"), Trial { header: Header::Strip, search: Search::Dropdown });
        assert_eq!(Trial::parse("tab2", "").label(), "tab2-results");
        assert_eq!(name_text(Rect::new(0., 0., 882., 143.)).arr(), [84., 28., 714., 80.]);
    }

    #[test]
    fn tab_crop_is_flush_at_the_metal_and_keeps_what_hangs_below() {
        // 20 x 10 frame: transparent 2 px margin, opaque body rows 2..7, a centred 4 px gem down to row 9.
        let mut sheet = Sheet::solid("t", 20, 10, 1, [0, 0, 0, 0]);
        for y in 0..10u32 {
            for x in 0..20u32 {
                let body = (2..18).contains(&x) && (2..7).contains(&y);
                let gem = (8..12).contains(&x) && (7..10).contains(&y);
                if body || gem {
                    sheet.rgba[((y * 20 + x) * 4 + 3) as usize] = 255;
                }
            }
        }
        let crop = tab_crop(&sheet, 0).unwrap();
        assert_eq!(crop.src, [2., 2., 16., 8.]);
        assert_eq!(crop.body_h, 5.);
    }
}
