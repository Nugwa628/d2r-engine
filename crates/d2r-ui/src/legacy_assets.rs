//! Classic Diablo II legacy 2D UI asset loader, act-palette-aware DC6 sprite
//! atlas packer, classic bitmap font GPU sheets, `800x600`/`640x480` viewport
//! coordinate mapping, and `DrawList` helpers.
//!
//! All classic sprites and bitmap fonts are packed into RGBA8 atlases and drawn
//! through [`crate::draw::Tex::SheetNearest`] inside the standard
//! `d2r_ui::gpu::Renderer` pass with zero extra render passes.

use crate::assets::{Files, Sheet, SheetRef};
use crate::draw::{DrawList, Rect, Tex};
use crate::jsonc::{self, Profile};
use d2r_legacy::dc6::Dc6;
use d2r_legacy::palette::Palette;
use serde_json::Value;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

pub use d2r_legacy::blit::LegacyAspectMode;
pub use d2r_legacy::renderer::LegacyViewport;
pub use d2r_legacy::ui_font::{
    parse_color_runs, ClassicBitmapFont, ClassicFontId, ClassicTextColor,
};

/// Verified installed CASC paths for classic Diablo II 2D UI sprites, palettes,
/// bitmap fonts, and SD layout JSON files.
pub mod paths {
    pub const PALETTE_UNITS: &str = "data/global/palette/units/pal.dat";
    pub const PALETTE_SKY: &str = "data/global/palette/sky/pal.dat";
    pub const PROFILE_SD: &str = "data/global/ui/layouts/_profilesd.json";
    pub const GLOBAL_DATA_SD: &str = "data/global/ui/layouts/globaldata.json";

    // Classic bottom HUD & mini-panel
    pub const HUD_800: &str = "data/global/ui/panel/800ctrlpnl7.dc6";
    pub const HUD_640: &str = "data/global/ui/panel/ctrlpnl7.dc6";
    pub const HLTH_MANA: &str = "data/global/ui/panel/hlthmana.dc6";
    pub const OVERLAP: &str = "data/global/ui/panel/overlap.dc6";
    pub const RUN_BUTTON: &str = "data/global/ui/panel/runbutton.dc6";
    pub const MENU_BUTTON: &str = "data/global/ui/panel/menubutton.dc6";
    pub const POP_BELT: &str = "data/global/ui/panel/ctrlpnl_popbelt.dc6";
    pub const MINI_PANEL: &str = "data/global/ui/panel/minipanel.dc6";
    pub const MINI_PANEL_SP: &str = "data/global/ui/panel/minipanel_s.dc6";
    pub const MINI_PANEL_9: &str = "data/global/ui/panel/minipanel_9.dc6";
    pub const MINI_PANEL_BTN: &str = "data/global/ui/panel/minipanelbtn.dc6";
    pub const MINI_PANEL_GREY_BTN: &str = "data/global/ui/panel/mp_greybtn.dc6";
    pub const LEVEL_UP: &str = "data/global/ui/panel/level.dc6";
    pub const LEVEL_SOCKET: &str = "data/global/ui/panel/levelsocket.dc6";
    pub const DURO_ICON: &str = "data/global/ui/panel/duroicon.dc6";

    // Skill icons
    pub const SKILL_ICON_AM: &str = "data/global/ui/spells/amskillicon.dc6";
    pub const SKILL_ICON_SO: &str = "data/global/ui/spells/soskillicon.dc6";
    pub const SKILL_ICON_NE: &str = "data/global/ui/spells/neskillicon.dc6";
    pub const SKILL_ICON_PA: &str = "data/global/ui/spells/paskillicon.dc6";
    pub const SKILL_ICON_BA: &str = "data/global/ui/spells/baskillicon.dc6";
    pub const SKILL_ICON_DR: &str = "data/global/ui/spells/drskillicon.dc6";
    pub const SKILL_ICON_AS: &str = "data/global/ui/spells/asskillicon.dc6";
    pub const SKILL_ICON_WA: &str = "data/global/ui/spells/waskillicon.dc6";
    pub const SKILL_ICON_SHARED: &str = "data/global/ui/spells/skillicon.dc6";

    // Skill tree backgrounds
    pub const SKLTREE_AM: &str = "data/global/ui/spells/skltree_a_back.dc6";
    pub const SKLTREE_SO: &str = "data/global/ui/spells/skltree_s_back.dc6";
    pub const SKLTREE_NE: &str = "data/global/ui/spells/skltree_n_back.dc6";
    pub const SKLTREE_PA: &str = "data/global/ui/spells/skltree_p_back.dc6";
    pub const SKLTREE_BA: &str = "data/global/ui/spells/skltree_b_back.dc6";
    pub const SKLTREE_DR: &str = "data/global/ui/spells/skltree_d_back.dc6";
    pub const SKLTREE_AS: &str = "data/global/ui/spells/skltree_i_back.dc6";
    pub const SKLTREE_WA: &str = "data/global/ui/spells/skltree_w_back.dc6";

    // Borders & side panels
    pub const BORDER_FRAME_800: &str = "data/global/ui/panel/800borderframe.dc6";
    pub const INV_CHAR_6: &str = "data/global/ui/panel/invchar6.dc6";
    pub const INV_CHAR: &str = "data/global/ui/panel/invchar.dc6";
    pub const INV_CHAR_6_TAB: &str = "data/global/ui/panel/invchar6tab.dc6";
    pub const GOLD_COIN_BTN: &str = "data/global/ui/panel/goldcoinbtn.dc6";
    pub const BUY_SELL_BTN: &str = "data/global/ui/panel/buysellbtn.dc6";
    pub const BUY_SELL_TABS: &str = "data/global/ui/panel/buyselltabs.dc6";
    pub const BUY_SELL: &str = "data/global/ui/panel/buysell.dc6";
    pub const REFRESH_BTN: &str = "data/global/ui/panel/refreshbtn.dc6";
    pub const GEM_SOCKET: &str = "data/global/ui/panel/gemsocket.dc6";
    pub const SKILL_POINTS: &str = "data/global/ui/panel/skillpoints.dc6";
    pub const INV_ARMOR: &str = "data/global/ui/panel/inv_armor.dc6";
    pub const INV_BELT: &str = "data/global/ui/panel/inv_belt.dc6";
    pub const INV_BOOTS: &str = "data/global/ui/panel/inv_boots.dc6";
    pub const INV_HELM_GLOVE: &str = "data/global/ui/panel/inv_helm_glove.dc6";
    pub const INV_RING_AMULET: &str = "data/global/ui/panel/inv_ring_amulet.dc6";
    pub const INV_WEAPONS: &str = "data/global/ui/panel/inv_weapons.dc6";

    // Quests, waypoints, party
    pub const QUEST_BACKGROUND: &str = "data/global/ui/menu/questbackground.dc6";
    pub const EXP_QUEST_TABS: &str = "data/global/ui/menu/expquesttabs.dc6";
    pub const QUEST_TABS: &str = "data/global/ui/menu/questtabs.dc6";
    pub const QUEST_DONE: &str = "data/global/ui/menu/questdone.dc6";
    pub const QUEST_SOCKETS: &str = "data/global/ui/menu/questsockets.dc6";
    pub const QUEST_LAST: &str = "data/global/ui/menu/questlast.dc6";
    pub const WAYGATE_BACKGROUND: &str = "data/global/ui/menu/waygatebackground.dc6";
    pub const EXP_WAYGATE_TABS: &str = "data/global/ui/menu/expwaygatetabs.dc6";
    pub const WAYGATE_TABS: &str = "data/global/ui/menu/waygatetabs.dc6";
    pub const WAYGATE_ICONS: &str = "data/global/ui/menu/waygateicons.dc6";
    pub const PARTY: &str = "data/global/ui/menu/party.dc6";
    pub const PARTY_BUTTONS: &str = "data/global/ui/menu/partybuttons.dc6";
    pub const PARTY_BOXES: &str = "data/global/ui/menu/partyboxes.dc6";
    pub const PARTY_BAR: &str = "data/global/ui/menu/partybar.dc6";

    // Stash, cube, vendor, trade, hireling, modals
    pub const EXPANDED_STASH: &str = "data/global/ui/panel/expandedstash.dc6";
    pub const ADDITIONAL_STASH: &str = "data/global/ui/panel/additionalstash.dc6";
    pub const TRADE_STASH: &str = "data/global/ui/panel/tradestash.dc6";
    pub const BANK: &str = "data/global/ui/panel/bank.dc6";
    pub const CUBE: &str = "data/global/ui/panel/supertransmogrifier.dc6";
    pub const MINI_CONVERT: &str = "data/global/ui/panel/miniconvert.dc6";
    pub const HORADRIC: &str = "data/global/ui/menu/horadric.dc6";
    pub const TRADE: &str = "data/global/ui/panel/trade.dc6";
    pub const NPC_INV: &str = "data/global/ui/panel/npcinv.dc6";
    pub const DIALOG_BACKGROUND: &str = "data/global/ui/menu/dialogbackground.dc6";
    pub const SPINNER: &str = "data/global/ui/menu/spinner.dc6";

    // Overlay, pause, options widgets, cursors
    pub const BOX_PIECES: &str = "data/global/ui/menu/boxpieces.dc6";
    pub const PENT_SPIN: &str = "data/global/ui/cursor/pentspin.dc6";
    pub const PENT_SPIN_SMALL: &str = "data/global/ui/cursor/pentspn2.dc6";
    pub const OPT_BAR: &str = "data/global/ui/widgets/optbar.dc6";
    pub const OPT_BAR_C: &str = "data/global/ui/widgets/optbarc.dc6";
    pub const OPT_SKULL: &str = "data/global/ui/widgets/optskull.dc6";
    pub const CURSOR_PROTATE: &str = "data/global/ui/cursor/protate.dc6";
    pub const CURSOR_OHAND: &str = "data/global/ui/cursor/ohand.dc6";
    pub const CURSOR_OROTATE: &str = "data/global/ui/cursor/orotate.dc6";
    pub const CURSOR_PPRESS: &str = "data/global/ui/cursor/ppress.dc6";
    pub const CURSOR_GAUNT: &str = "data/global/ui/cursor/gaunt.dc6";
    pub const CURSOR_BUYSELL: &str = "data/global/ui/cursor/buysell.dc6";

    /// Returns the installed `pal.dat` path for `act` (`1..=5`, clamped to `1..=5`).
    pub const fn act_palette_path(act: u8) -> &'static str {
        match act {
            2 => "data/global/palette/act2/pal.dat",
            3 => "data/global/palette/act3/pal.dat",
            4 => "data/global/palette/act4/pal.dat",
            5 => "data/global/palette/act5/pal.dat",
            _ => "data/global/palette/act1/pal.dat",
        }
    }

    /// Returns the installed `pal.pl2` path for `act` (`1..=5`, clamped to `1..=5`).
    pub const fn act_pl2_path(act: u8) -> &'static str {
        match act {
            2 => "data/global/palette/act2/pal.pl2",
            3 => "data/global/palette/act3/pal.pl2",
            4 => "data/global/palette/act4/pal.pl2",
            5 => "data/global/palette/act5/pal.pl2",
            _ => "data/global/palette/act1/pal.pl2",
        }
    }

    /// Returns the class skill icon sheet matching `_profilesd.json` `SkillIconFilenames`:
    /// `0=am, 1=so, 2=ne, 3=pa, 4=ba, 5=dr, 6=as, 7=wa, 8+=shared`.
    pub const fn class_skill_icon_path(class_id: u8) -> &'static str {
        match class_id {
            0 => SKILL_ICON_AM,
            1 => SKILL_ICON_SO,
            2 => SKILL_ICON_NE,
            3 => SKILL_ICON_PA,
            4 => SKILL_ICON_BA,
            5 => SKILL_ICON_DR,
            6 => SKILL_ICON_AS,
            7 => SKILL_ICON_WA,
            _ => SKILL_ICON_SHARED,
        }
    }

    /// Returns the class skill tree background DC6 (`0..=7`).
    pub const fn class_skill_tree_back_path(class_id: u8) -> &'static str {
        match class_id {
            0 => SKLTREE_AM,
            1 => SKLTREE_SO,
            2 => SKLTREE_NE,
            3 => SKLTREE_PA,
            4 => SKLTREE_BA,
            5 => SKLTREE_DR,
            6 => SKLTREE_AS,
            7 => SKLTREE_WA,
            _ => SKLTREE_PA,
        }
    }

    /// Returns `data/global/ui/menu/a{act}q{quest}.dc6`.
    pub fn quest_icon_path(act: u8, quest: u8) -> String {
        format!("data/global/ui/menu/a{act}q{quest}.dc6")
    }

    /// Normalizes a table `invfile` stem (e.g. `"invcap"` or `"items/invcap.dc6"`) to
    /// `data/global/items/<stem>.dc6`.
    pub fn item_dc6_path(invfile: &str) -> String {
        let lower = invfile.trim().replace('\\', "/").to_ascii_lowercase();
        let trimmed = lower
            .trim_start_matches('/')
            .trim_start_matches("data/global/items/")
            .trim_start_matches("items/")
            .trim_end_matches(".dc6");
        format!("data/global/items/{trimmed}.dc6")
    }

    /// Normalizes a hireable portrait filename to `data/global/ui/hireables/<name>.dc6`.
    pub fn hireable_dc6_path(name: &str) -> String {
        let lower = name.trim().replace('\\', "/").to_ascii_lowercase();
        let trimmed = lower
            .trim_start_matches('/')
            .trim_start_matches("data/global/ui/hireables/")
            .trim_start_matches("hireables/")
            .trim_end_matches(".dc6");
        format!("data/global/ui/hireables/{trimmed}.dc6")
    }
}

/// Per-frame source rect and anchor metadata inside a packed [`LegacySprite`] or [`LegacyFontSheet`] atlas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LegacyUiFrame {
    /// Source rectangle `[x, y, w, h]` inside the packed RGBA8 sheet texture.
    pub src: [f32; 4],
    pub width: u32,
    pub height: u32,
    pub offset_x: i32,
    pub offset_y: i32,
    pub flip: bool,
}

impl LegacyUiFrame {
    /// Top-left draw offset `(x, y)` relative to the frame anchor, matching `Dc6Frame::draw_origin`.
    #[inline]
    pub const fn draw_origin(&self) -> (i32, i32) {
        if self.flip {
            (self.offset_x, self.offset_y)
        } else {
            (self.offset_x, self.offset_y - self.height as i32)
        }
    }
}

/// Decoded classic `.dc6` sprite whose variable-sized frames are shelf-packed into
/// one shared RGBA8 GPU atlas (`SheetRef`) for single-pass nearest-neighbor rendering.
#[derive(Clone, Debug)]
pub struct LegacySprite {
    pub path: String,
    pub sheet: SheetRef,
    pub directions: u32,
    pub frames_per_direction: u32,
    pub frames: Vec<LegacyUiFrame>,
}

const ATLAS_MAX_ROW_W: u32 = 2048;
const ATLAS_GUTTER: u32 = 1;

struct PackedAtlas {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    frames: Vec<LegacyUiFrame>,
}

/// Shelf-packs variable-sized frame bitmaps into a single RGBA8 atlas with 1px transparent gutters.
fn pack_frames_rgba<F>(
    frame_meta: &[(u32, u32, i32, i32, bool)],
    mut write_pixels: F,
) -> PackedAtlas
where
    F: FnMut(usize, &mut [u8], u32, u32, u32),
{
    let max_frame_w = frame_meta.iter().map(|m| m.0).max().unwrap_or(1).max(1);
    let shelf_limit = ATLAS_MAX_ROW_W.max(max_frame_w);

    let mut placements = Vec::with_capacity(frame_meta.len());
    let mut cur_x = 0u32;
    let mut cur_y = 0u32;
    let mut row_h = 0u32;
    let mut used_w = 1u32;

    for &(w, h, offset_x, offset_y, flip) in frame_meta {
        if w == 0 || h == 0 {
            placements.push((0u32, 0u32, w, h, offset_x, offset_y, flip));
            continue;
        }
        if cur_x > 0 && cur_x + w > shelf_limit {
            cur_x = 0;
            cur_y = cur_y.saturating_add(row_h + ATLAS_GUTTER);
            row_h = 0;
        }
        placements.push((cur_x, cur_y, w, h, offset_x, offset_y, flip));
        cur_x = cur_x.saturating_add(w + ATLAS_GUTTER);
        used_w = used_w.max(cur_x.saturating_sub(ATLAS_GUTTER));
        row_h = row_h.max(h);
    }

    let atlas_w = used_w.max(1);
    let atlas_h = cur_y.saturating_add(row_h).max(1);
    let mut rgba = vec![0u8; (atlas_w as usize) * (atlas_h as usize) * 4];
    let mut frames = Vec::with_capacity(placements.len());

    for (idx, &(px, py, w, h, offset_x, offset_y, flip)) in placements.iter().enumerate() {
        if w > 0 && h > 0 {
            write_pixels(idx, &mut rgba, atlas_w, px, py);
        }
        frames.push(LegacyUiFrame {
            src: [px as f32, py as f32, w as f32, h as f32],
            width: w,
            height: h,
            offset_x,
            offset_y,
            flip,
        });
    }

    PackedAtlas {
        width: atlas_w,
        height: atlas_h,
        rgba,
        frames,
    }
}

impl LegacySprite {
    /// Packs all frames of a decoded [`Dc6`] into a shared RGBA8 atlas using `palette`
    /// (palette index `0` -> transparent `[0, 0, 0, 0]`).
    pub fn from_dc6(path: impl Into<String>, dc6: &Dc6, palette: &Palette) -> Self {
        let path = path.into();
        let meta: Vec<(u32, u32, i32, i32, bool)> = dc6
            .frames
            .iter()
            .map(|f| (f.width, f.height, f.offset_x, f.offset_y, f.flip))
            .collect();

        let packed = pack_frames_rgba(&meta, |idx, dst, atlas_w, px, py| {
            let f = &dc6.frames[idx];
            let fw = f.width as usize;
            let fh = f.height as usize;
            let stride = atlas_w as usize;
            for y in 0..fh {
                let src_row = y * fw;
                let dst_row = ((py as usize) + y) * stride + (px as usize);
                for x in 0..fw {
                    let c = f.pixels[src_row + x];
                    if c != 0 {
                        let rgba = palette.rgba_transparent_zero(c);
                        let o = (dst_row + x) * 4;
                        dst[o..o + 4].copy_from_slice(&rgba);
                    }
                }
            }
        });

        let sheet = Arc::new(Sheet::from_rgba_atlas(
            path.clone(),
            packed.width,
            packed.height,
            packed.rgba,
        ));
        Self {
            path,
            sheet,
            directions: dc6.directions,
            frames_per_direction: dc6.frames_per_direction,
            frames: packed.frames,
        }
    }

    /// Returns `true` if any pixel in `dc6` uses palette indices `225..=255`
    /// (the act-dependent terrain/sky range where `act1..act5/pal.dat` differ).
    pub fn dc6_uses_act_palette(dc6: &Dc6) -> bool {
        dc6.frames
            .iter()
            .any(|f| f.pixels.iter().any(|&idx| idx >= 225))
    }

    /// Returns the frame at flat `index` if in bounds.
    #[inline]
    pub fn frame(&self, index: usize) -> Option<&LegacyUiFrame> {
        self.frames.get(index)
    }

    /// Returns the frame at `(direction, frame)` if in bounds.
    #[inline]
    pub fn dir_frame(&self, direction: usize, frame: usize) -> Option<&LegacyUiFrame> {
        if direction >= self.directions as usize || frame >= self.frames_per_direction as usize {
            return None;
        }
        self.frames
            .get(direction * self.frames_per_direction as usize + frame)
    }

    /// Total number of frames across all directions.
    #[inline]
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// Native classic pixel dimensions `[width, height]` of frame `index`.
    #[inline]
    pub fn size_of(&self, index: usize) -> Option<[f32; 2]> {
        self.frames
            .get(index)
            .map(|f| [f.width as f32, f.height as f32])
    }
}

/// Packed GPU-ready classic bitmap font pairing a [`ClassicBitmapFont`] with a single
/// tintable grayscale+shadow RGBA8 [`SheetRef`] atlas.
#[derive(Clone, Debug)]
pub struct LegacyFontSheet {
    pub id: ClassicFontId,
    pub font: Arc<ClassicBitmapFont>,
    pub sheet: SheetRef,
    pub frames: Vec<LegacyUiFrame>,
}

impl LegacyFontSheet {
    /// Packs all glyph frames of `font` into a tintable grayscale RGBA8 atlas using `palette`.
    pub fn from_font(
        id: ClassicFontId,
        font: Arc<ClassicBitmapFont>,
        palette: &Palette,
    ) -> Self {
        let peak_lum = font.peak_luminance(palette);
        let meta: Vec<(u32, u32, i32, i32, bool)> = font
            .dc6
            .frames
            .iter()
            .map(|f| (f.width, f.height, f.offset_x, f.offset_y, f.flip))
            .collect();

        let packed = pack_frames_rgba(&meta, |idx, dst, atlas_w, px, py| {
            let f = &font.dc6.frames[idx];
            let fw = f.width as usize;
            let fh = f.height as usize;
            let stride = atlas_w as usize;
            for y in 0..fh {
                let src_row = y * fw;
                let dst_row = ((py as usize) + y) * stride + (px as usize);
                for x in 0..fw {
                    let c = f.pixels[src_row + x];
                    if c == 0 {
                        continue;
                    }
                    let v = if peak_lum == 0 {
                        255u8
                    } else {
                        let [r, g, b] = palette.rgb(c);
                        let lum = r.max(g).max(b);
                        ((u16::from(lum) * 255) / u16::from(peak_lum)).min(255) as u8
                    };
                    let o = (dst_row + x) * 4;
                    dst[o] = v;
                    dst[o + 1] = v;
                    dst[o + 2] = v;
                    dst[o + 3] = 255;
                }
            }
        });

        let sheet = Arc::new(Sheet::from_rgba_atlas(
            format!("legacy-font:{}", id.stem()),
            packed.width,
            packed.height,
            packed.rgba,
        ));
        Self {
            id,
            font,
            sheet,
            frames: packed.frames,
        }
    }

    /// Authentic vertical line height in classic pixels.
    #[inline]
    pub fn line_height(&self) -> f32 {
        self.font.line_height() as f32
    }

    /// Measures a single line of text in classic pixels `[width, height]`.
    #[inline]
    pub fn measure_line(&self, text: &str) -> [f32; 2] {
        let (w, h) = self.font.measure_line(text);
        [w as f32, h as f32]
    }

    /// Measures multi-line text (`'\n'` separated) in classic pixels `[max_width, total_height]`.
    #[inline]
    pub fn measure_text(&self, text: &str, line_spacing: f32) -> [f32; 2] {
        let (w, h) = self.font.measure_text(text, line_spacing.max(0.0).round() as u32);
        [w as f32, h as f32]
    }

    /// Word-wraps `text` within `max_width` classic pixels, preserving `ÿc<code>` colors.
    #[inline]
    pub fn wrap_text(&self, text: &str, max_width: f32) -> Vec<String> {
        self.font.wrap_text(text, max_width.max(0.0).floor() as u32)
    }
}

/// Rectangle in classic legacy framebuffer pixel coordinates (`800x600` or `640x480`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LegacyUiRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl LegacyUiRect {
    #[inline]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    #[inline]
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    #[inline]
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    #[inline]
    pub fn center(&self) -> [f32; 2] {
        [self.x + self.w * 0.5, self.y + self.h * 0.5]
    }

    #[inline]
    pub fn contains(&self, p: [f32; 2]) -> bool {
        p[0] >= self.x && p[1] >= self.y && p[0] < self.x + self.w && p[1] < self.y + self.h
    }

    #[inline]
    pub fn intersect(&self, other: &Self) -> Self {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        Self::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }

    #[inline]
    pub fn inset(&self, dx: f32, dy: f32) -> Self {
        Self::new(
            self.x + dx,
            self.y + dy,
            (self.w - dx * 2.0).max(0.0),
            (self.h - dy * 2.0).max(0.0),
        )
    }

    #[inline]
    pub fn offset(&self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy, self.w, self.h)
    }

    /// Resolves a classic SD JSON `{ anchor, rect }` into classic canvas pixel coordinates.
    #[inline]
    pub fn anchored(
        anchor: [f32; 2],
        rel_x: f32,
        rel_y: f32,
        w: f32,
        h: f32,
        canvas: [f32; 2],
    ) -> Self {
        Self::new(anchor[0] * canvas[0] + rel_x, anchor[1] * canvas[1] + rel_y, w, h)
    }
}

/// Exact bidirectional coordinate space between classic `800x600`/`640x480` legacy UI pixels
/// and output swapchain pixels, backed directly by [`LegacyViewport`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LegacyUiSpace {
    pub viewport: LegacyViewport,
}

/// Type alias matching the viewport transform naming convention.
pub type LegacyUiFrameTransform = LegacyUiSpace;

impl LegacyUiSpace {
    /// Wraps an active [`LegacyViewport`] from the legacy world renderer.
    #[inline]
    pub const fn new(viewport: LegacyViewport) -> Self {
        Self { viewport }
    }

    /// Constructs a [`LegacyUiSpace`] directly from classic framebuffer size, swapchain
    /// window size, and aspect mode (`Pillarbox4x3` or `WidescreenFit`).
    #[inline]
    pub fn from_sizes(
        src_size: (u32, u32),
        dst_size: (u32, u32),
        aspect: LegacyAspectMode,
    ) -> Self {
        Self {
            viewport: LegacyViewport::new(src_size, dst_size, aspect, (0.0, 0.0)),
        }
    }

    /// Classic framebuffer dimensions `[width, height]` (e.g. `[800.0, 600.0]` or `[640.0, 480.0]`).
    #[inline]
    pub fn src_size(&self) -> [f32; 2] {
        [self.viewport.src_size.0 as f32, self.viewport.src_size.1 as f32]
    }

    /// Swapchain output dimensions `[width, height]`.
    #[inline]
    pub fn dst_size(&self) -> [f32; 2] {
        [self.viewport.dst_size.0 as f32, self.viewport.dst_size.1 as f32]
    }

    /// Returns `true` when running at `640x480` (or widescreen `853x480`) classic resolution instead of `800x600`.
    #[inline]
    pub fn is_640(&self) -> bool {
        self.viewport.src_size.1 <= 480
    }

    /// Output swapchain rectangle covering the active classic viewport (`[0..src_w, 0..src_h]`).
    #[inline]
    pub fn viewport_screen_rect(&self) -> Rect {
        let [sw, sh] = self.src_size();
        self.xywh_to_screen(0.0, 0.0, sw, sh)
    }

    /// Effective `(scale_x, scale_y)` from classic pixels to swapchain pixels.
    #[inline]
    pub fn scale_xy(&self) -> [f32; 2] {
        let [sw, sh] = self.src_size();
        if sw <= 0.0 || sh <= 0.0 {
            return [1.0, 1.0];
        }
        let vp = self.viewport_screen_rect();
        [vp.w / sw, vp.h / sh]
    }

    /// Maps a classic pixel coordinate `(lx, ly)` to swapchain pixels `[dst_x, dst_y]`.
    #[inline]
    pub fn point_to_screen(&self, lx: f32, ly: f32) -> [f32; 2] {
        let (x, y) = self.viewport.legacy_px_to_screen(lx, ly);
        [x, y]
    }

    /// Maps a swapchain pixel coordinate `dst` into classic framebuffer pixels.
    /// Returns `None` when `dst` lies inside the black pillarbox/letterbox bars.
    #[inline]
    pub fn point_to_legacy(&self, dst: [f32; 2]) -> Option<[f32; 2]> {
        self.viewport
            .screen_to_legacy_px(dst[0], dst[1])
            .map(|(x, y)| [x, y])
    }

    /// Maps a swapchain pixel coordinate `dst` into classic pixels, clamping pillarbox bars
    /// to the active classic viewport bounds.
    #[inline]
    pub fn point_to_legacy_clamped(&self, dst: [f32; 2]) -> [f32; 2] {
        let (x, y) = self.viewport.screen_to_legacy_px_clamped(dst[0], dst[1]);
        [x, y]
    }

    /// Maps a classic UI rectangle `(lx, ly, lw, lh)` to a swapchain [`Rect`].
    #[inline]
    pub fn xywh_to_screen(&self, lx: f32, ly: f32, lw: f32, lh: f32) -> Rect {
        let (x0, y0) = self.viewport.legacy_px_to_screen(lx, ly);
        let (x1, y1) = self.viewport.legacy_px_to_screen(lx + lw, ly + lh);
        Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }

    /// Maps a [`LegacyUiRect`] to a swapchain [`Rect`].
    #[inline]
    pub fn rect_to_screen(&self, r: LegacyUiRect) -> Rect {
        self.xywh_to_screen(r.x, r.y, r.w, r.h)
    }

    /// Tests whether swapchain cursor `cursor_screen` falls inside classic rectangle `rect`.
    /// Returns `false` if the cursor lies inside pillarbox bars.
    #[inline]
    pub fn hit_test(&self, cursor_screen: [f32; 2], rect: LegacyUiRect) -> bool {
        self.point_to_legacy(cursor_screen)
            .is_some_and(|p| rect.contains(p))
    }

    /// Resolves a classic SD JSON `{ anchor, rect }` against the current classic canvas size.
    #[inline]
    pub fn anchored_rect(&self, anchor: [f32; 2], rx: f32, ry: f32, rw: f32, rh: f32) -> LegacyUiRect {
        LegacyUiRect::anchored(anchor, rx, ry, rw, rh, self.src_size())
    }
}

/// Lazily populated, act-palette-aware cache of decoded classic `.dc6` UI sprite sheets,
/// classic Latin bitmap font atlases, palettes (`act1..act5/pal.dat` + `units/pal.dat`),
/// and classic SD JSON layouts (`_profilesd.json`, `data/global/ui/layouts/*.json`).
#[derive(Default)]
pub struct LegacyUiAssets {
    active_act: Cell<u8>,
    /// `0` = `units/pal.dat`, `1..=5` = `act{1..5}/pal.dat`.
    palettes: RefCell<HashMap<u8, Arc<Palette>>>,
    /// Decoded raw `.dc6` cache (so act-dependent sprites re-palettize without re-reading CASC).
    raw_dc6: RefCell<HashMap<String, Option<Arc<Dc6>>>>,
    /// Act-independent sprites (pixels strictly in `0..=224`), shared across all 5 acts.
    shared_sprites: RefCell<HashMap<String, Option<Arc<LegacySprite>>>>,
    /// Act-dependent sprites (touching indices `225..=255`), keyed by `(normalized_path, act)`.
    act_sprites: RefCell<HashMap<(String, u8), Option<Arc<LegacySprite>>>>,
    /// Classic Latin bitmap font atlases keyed by [`ClassicFontId`].
    fonts: RefCell<HashMap<ClassicFontId, Option<Arc<LegacyFontSheet>>>>,
    /// Parsed classic SD profile (`_profilesd.json`).
    sd_profile: OnceCell<Arc<Profile>>,
    /// Parsed classic SD JSON layouts (`data/global/ui/layouts/<name>`).
    sd_layouts: RefCell<HashMap<String, Arc<Value>>>,
    /// Recorded load/parse failures for diagnostics.
    missing: RefCell<Vec<String>>,
    pub(crate) read_ahead: crate::read_ahead::ReadAhead,
    non_blocking_item_icons: Cell<bool>,
}

impl LegacyUiAssets {
    pub(crate) fn with_read_ahead(read_ahead: crate::read_ahead::ReadAhead) -> Self {
        Self { read_ahead, ..Self::new() }
    }

    pub(crate) fn set_non_blocking_item_icons(&self, on: bool) {
        self.non_blocking_item_icons.set(on);
    }

    /// Creates an empty lazy cache (defaults to Act 1 palette).
    pub fn new() -> Self {
        Self {
            active_act: Cell::new(1),
            ..Self::default()
        }
    }

    /// Returns the currently selected Act (`1..=5`).
    #[inline]
    pub fn active_act(&self) -> u8 {
        self.active_act.get().clamp(1, 5)
    }

    /// Sets the active Act (`1..=5`) palette used for act-dependent classic UI sprites.
    #[inline]
    pub fn set_act(&self, act: u8) {
        self.active_act.set(act.clamp(1, 5));
    }

    /// Returns recorded missing/corrupt classic asset diagnostics.
    pub fn missing(&self) -> Vec<String> {
        self.missing.borrow().clone()
    }

    fn normalize_path(path: &str) -> String {
        path.trim().replace('\\', "/").to_ascii_lowercase()
    }

    /// Loads or returns the cached [`Palette`] for `act` (`1..=5` for Act palettes,
    /// `0` for `units/pal.dat`), falling back to `units/pal.dat` and finally grayscale.
    pub fn palette(&self, files: &dyn Files, act: u8) -> Arc<Palette> {
        let key = if act == 0 { 0 } else { act.clamp(1, 5) };
        if let Some(p) = self.palettes.borrow().get(&key) {
            return Arc::clone(p);
        }

        let primary_path = if key == 0 {
            paths::PALETTE_UNITS
        } else {
            paths::act_palette_path(key)
        };
        let loaded = files
            .read(primary_path)
            .and_then(|b| Palette::parse_dat(&b).map_err(|e| e.to_string()))
            .or_else(|err| {
                if key != 0 {
                    files
                        .read(paths::PALETTE_UNITS)
                        .and_then(|b| Palette::parse_dat(&b).map_err(|e| e.to_string()))
                } else {
                    Err(err)
                }
            });

        let pal = match loaded {
            Ok(p) => Arc::new(p),
            Err(e) => {
                self.missing
                    .borrow_mut()
                    .push(format!("legacy palette {primary_path}: {e}"));
                Arc::new(Palette::grayscale())
            }
        };
        self.palettes.borrow_mut().insert(key, Arc::clone(&pal));
        pal
    }

    fn load_dc6(&self, files: &dyn Files, norm_path: &str) -> Option<Arc<Dc6>> {
        if let Some(cached) = self.raw_dc6.borrow().get(norm_path) {
            return cached.clone();
        }
        let bytes = match self.read_ahead.take(norm_path) {
            Some(crate::read_ahead::Picture::Bytes(bytes)) => Ok(bytes),
            _ => files.read(norm_path),
        };
        let parsed = match bytes.and_then(|b| Dc6::parse(&b).map_err(|e| e.to_string()))
        {
            Ok(dc6) => Some(Arc::new(dc6)),
            Err(e) => {
                self.missing
                    .borrow_mut()
                    .push(format!("legacy dc6 {norm_path}: {e}"));
                None
            }
        };
        self.raw_dc6
            .borrow_mut()
            .insert(norm_path.to_owned(), parsed.clone());
        parsed
    }

    /// Loads or returns a cached classic `.dc6` sprite sheet packed into a nearest-filtered atlas.
    ///
    /// Sprites that only use palette indices `0..=224` share a single cached atlas across all 5 Acts;
    /// sprites touching act-specific indices `225..=255` (such as `buysellbtn.dc6`) are cached per Act.
    pub fn sprite(&self, files: &dyn Files, path: &str) -> Option<Arc<LegacySprite>> {
        let already_norm = path.trim() == path
            && !path.bytes().any(|b| b.is_ascii_uppercase() || b == b'\\');
        if already_norm {
            if let Some(shared) = self.shared_sprites.borrow().get(path) {
                return shared.clone();
            }
        }
        let key = if already_norm {
            path.to_owned()
        } else {
            let norm = Self::normalize_path(path);
            if let Some(shared) = self.shared_sprites.borrow().get(&norm) {
                return shared.clone();
            }
            norm
        };
        let act = self.active_act();
        if let Some(per_act) = self.act_sprites.borrow().get(&(key.clone(), act)) {
            return per_act.clone();
        }

        let Some(dc6) = self.load_dc6(files, &key) else {
            self.shared_sprites.borrow_mut().insert(key, None);
            return None;
        };

        let act_dependent = LegacySprite::dc6_uses_act_palette(&dc6);
        let pal = self.palette(files, act);
        let sprite = Arc::new(LegacySprite::from_dc6(key.clone(), &dc6, &pal));

        if act_dependent {
            self.act_sprites
                .borrow_mut()
                .insert((key, act), Some(Arc::clone(&sprite)));
        } else {
            self.shared_sprites
                .borrow_mut()
                .insert(key, Some(Arc::clone(&sprite)));
        }
        Some(sprite)
    }

    /// Whether the DC6 of `path` (normalized) was read before.
    pub(crate) fn has_dc6(&self, path: &str) -> bool {
        self.raw_dc6.borrow().contains_key(path)
    }

    fn load_item_dc6(&self, files: &dyn Files, norm_path: &str) -> Result<Option<Arc<Dc6>>, ()> {
        if !self.non_blocking_item_icons.get() {
            return Ok(self.load_dc6(files, norm_path));
        }
        if let Some(cached) = self.raw_dc6.borrow().get(norm_path) {
            return Ok(cached.clone());
        }
        let reader = || {
            let games = d2r_assets::gamefiles::active().filter(|_| files.reads_game_files())?;
            Some(Box::new(move |key: &str| games.read(key).map_err(|e| e.0)) as crate::read_ahead::Reader)
        };
        match self.read_ahead.poll_or_request(norm_path, reader) {
            crate::read_ahead::Poll::Ready(crate::read_ahead::Picture::Bytes(bytes)) => {
                let parsed = match Dc6::parse(&bytes).map_err(|e| e.to_string()) {
                    Ok(dc6) => Some(Arc::new(dc6)),
                    Err(e) => {
                        self.missing.borrow_mut().push(format!("legacy dc6 {norm_path}: {e}"));
                        None
                    }
                };
                self.raw_dc6.borrow_mut().insert(norm_path.to_owned(), parsed.clone());
                Ok(parsed)
            }
            crate::read_ahead::Poll::Ready(crate::read_ahead::Picture::Sheet(_))
            | crate::read_ahead::Poll::Unqueued => Ok(self.load_dc6(files, norm_path)),
            crate::read_ahead::Poll::Pending => Err(()),
            crate::read_ahead::Poll::Failed(e) => {
                self.missing.borrow_mut().push(format!("legacy dc6 {norm_path}: {e}"));
                self.raw_dc6.borrow_mut().insert(norm_path.to_owned(), None);
                Ok(None)
            }
        }
    }

    /// Loads or returns a classic inventory/belt item icon (`data/global/items/<invfile>.dc6`).
    pub fn item_sprite(&self, files: &dyn Files, invfile: &str) -> Option<Arc<LegacySprite>> {
        let path = paths::item_dc6_path(invfile);
        if !self.non_blocking_item_icons.get() {
            return self.sprite(files, &path);
        }
        let key = Self::normalize_path(&path);
        if let Some(shared) = self.shared_sprites.borrow().get(&key) {
            return shared.clone();
        }
        let act = self.active_act();
        if let Some(per_act) = self.act_sprites.borrow().get(&(key.clone(), act)) {
            return per_act.clone();
        }
        let dc6 = match self.load_item_dc6(files, &key) {
            Ok(Some(dc6)) => dc6,
            Err(()) => return None,
            Ok(None) => {
                self.shared_sprites.borrow_mut().insert(key, None);
                return None;
            }
        };
        let act_dependent = LegacySprite::dc6_uses_act_palette(&dc6);
        let pal = self.palette(files, act);
        let sprite = Arc::new(LegacySprite::from_dc6(key.clone(), &dc6, &pal));
        if act_dependent {
            self.act_sprites.borrow_mut().insert((key, act), Some(Arc::clone(&sprite)));
        } else {
            self.shared_sprites.borrow_mut().insert(key, Some(Arc::clone(&sprite)));
        }
        Some(sprite)
    }

    /// Loads or returns the classic class skill icon sheet (`0..=7` class, `8+` shared).
    pub fn skill_icons(&self, files: &dyn Files, class_id: u8) -> Option<Arc<LegacySprite>> {
        self.sprite(files, paths::class_skill_icon_path(class_id))
    }

    /// Loads or returns the classic class skill tree background (`0..=7`).
    pub fn skill_tree_back(&self, files: &dyn Files, class_id: u8) -> Option<Arc<LegacySprite>> {
        self.sprite(files, paths::class_skill_tree_back_path(class_id))
    }

    /// Loads or returns a cached classic Latin bitmap font GPU sheet.
    pub fn font(&self, files: &dyn Files, id: ClassicFontId) -> Option<Arc<LegacyFontSheet>> {
        if let Some(cached) = self.fonts.borrow().get(&id) {
            return cached.clone();
        }
        let tbl_path = id.tbl_path();
        let dc6_path = id.dc6_path();
        let loaded = files.read(&tbl_path).and_then(|tbl| {
            let dc6 = files.read(&dc6_path)?;
            ClassicBitmapFont::parse(&tbl, &dc6).map_err(|e| e.to_string())
        });
        let sheet = match loaded {
            Ok(font) => {
                // Font glyphs use grayscale palette ramp 0..=31 (identical across units and act1..5).
                let pal = self.palette(files, 0);
                Some(Arc::new(LegacyFontSheet::from_font(
                    id,
                    Arc::new(font),
                    &pal,
                )))
            }
            Err(e) => {
                self.missing
                    .borrow_mut()
                    .push(format!("legacy font {}: {e}", id.stem()));
                None
            }
        };
        self.fonts.borrow_mut().insert(id, sheet.clone());
        sheet
    }

    /// Loads and caches the classic SD profile (`data/global/ui/layouts/_profilesd.json`).
    pub fn sd_profile(&self, files: &dyn Files) -> Arc<Profile> {
        Arc::clone(self.sd_profile.get_or_init(|| {
            match files
                .read(paths::PROFILE_SD)
                .and_then(|b| jsonc::parse(&String::from_utf8_lossy(&b)))
            {
                Ok(v) => Arc::new(Profile::from_value(v)),
                Err(e) => {
                    self.missing
                        .borrow_mut()
                        .push(format!("legacy sd profile {}: {e}", paths::PROFILE_SD));
                    Arc::new(Profile::default())
                }
            }
        }))
    }

    /// Loads and caches a classic SD JSON layout (`data/global/ui/layouts/<name>`).
    pub fn sd_layout(&self, files: &dyn Files, name: &str) -> Arc<Value> {
        if let Some(v) = self.sd_layouts.borrow().get(name) {
            return Arc::clone(v);
        }
        let rel = format!("data/global/ui/layouts/{name}");
        let v = match files
            .read(&rel)
            .and_then(|b| jsonc::parse(&String::from_utf8_lossy(&b)))
        {
            Ok(v) => Arc::new(v),
            Err(e) => {
                self.missing
                    .borrow_mut()
                    .push(format!("legacy sd layout {name}: {e}"));
                Arc::new(Value::Null)
            }
        };
        self.sd_layouts
            .borrow_mut()
            .insert(name.to_owned(), Arc::clone(&v));
        v
    }

    /// Inserts a pre-built palette (for pure-CPU unit tests).
    pub fn insert_palette(&self, act: u8, palette: Palette) {
        self.palettes.borrow_mut().insert(act, Arc::new(palette));
    }

    /// Inserts a pre-built [`LegacySprite`] under `path` (for pure-CPU unit tests).
    pub fn insert_sprite(&self, path: &str, sprite: LegacySprite) {
        self.shared_sprites
            .borrow_mut()
            .insert(Self::normalize_path(path), Some(Arc::new(sprite)));
    }

    /// Inserts a pre-built [`LegacyFontSheet`] under `id` (for pure-CPU unit tests).
    pub fn insert_font(&self, id: ClassicFontId, font: LegacyFontSheet) {
        self.fonts.borrow_mut().insert(id, Some(Arc::new(font)));
    }
}

/// Horizontal text alignment for classic bitmap font rendering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyTextAlign {
    Left,
    Center,
    Right,
}

/// Draws a solid-color rectangle in classic UI coordinates mapped through `space`.
pub fn draw_solid_rect(list: &mut DrawList, space: &LegacyUiSpace, rect: LegacyUiRect, rgba: [f32; 4]) {
    if rect.w <= 0.0 || rect.h <= 0.0 || rgba[3] <= 0.0 {
        return;
    }
    list.rect(space.rect_to_screen(rect), rgba);
}

/// Draws frame `frame_idx` of `sprite` at top-left classic position `pos_legacy` using its
/// native classic `(width, height)` with nearest-neighbor sampling.
/// Returns the drawn classic [`LegacyUiRect`] if the frame exists.
pub fn draw_sprite_frame(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    sprite: &LegacySprite,
    frame_idx: usize,
    pos_legacy: [f32; 2],
    tint: [f32; 4],
) -> Option<LegacyUiRect> {
    let frame = sprite.frame(frame_idx)?;
    if frame.width == 0 || frame.height == 0 {
        return None;
    }
    let rect = LegacyUiRect::new(
        pos_legacy[0],
        pos_legacy[1],
        frame.width as f32,
        frame.height as f32,
    );
    let dst = space.rect_to_screen(rect);
    list.quad_nearest(sprite.sheet.clone(), frame.src, dst.arr(), tint);
    Some(rect)
}

/// Draws frame `frame_idx` of `sprite` positioned by its DC6 `(offset_x, offset_y)` anchor
/// (`draw_origin()`) relative to `anchor_legacy` (ideal for cursors and animated overlays
/// such as `pentspin.dc6`).
pub fn draw_sprite_frame_anchored(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    sprite: &LegacySprite,
    frame_idx: usize,
    anchor_legacy: [f32; 2],
    tint: [f32; 4],
) -> Option<LegacyUiRect> {
    let frame = sprite.frame(frame_idx)?;
    let (ox, oy) = frame.draw_origin();
    draw_sprite_frame(
        list,
        space,
        sprite,
        frame_idx,
        [anchor_legacy[0] + ox as f32, anchor_legacy[1] + oy as f32],
        tint,
    )
}

/// Draws frame `frame_idx` of `sprite` stretched/placed into explicit classic rect `dst_legacy`.
pub fn draw_sprite_frame_in_rect(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    sprite: &LegacySprite,
    frame_idx: usize,
    dst_legacy: LegacyUiRect,
    tint: [f32; 4],
) -> bool {
    let Some(frame) = sprite.frame(frame_idx) else {
        return false;
    };
    if frame.width == 0 || frame.height == 0 || dst_legacy.w <= 0.0 || dst_legacy.h <= 0.0 {
        return false;
    }
    let dst = space.rect_to_screen(dst_legacy);
    list.quad_nearest(sprite.sheet.clone(), frame.src, dst.arr(), tint);
    true
}

/// Draws a sub-rectangle `src_sub` (in frame-local pixels `[0..frame.w, 0..frame.h]`) of
/// `frame_idx` into classic rect `dst_legacy`.
pub fn draw_sprite_frame_clipped(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    sprite: &LegacySprite,
    frame_idx: usize,
    src_sub: LegacyUiRect,
    dst_legacy: LegacyUiRect,
    tint: [f32; 4],
) -> bool {
    let Some(frame) = sprite.frame(frame_idx) else {
        return false;
    };
    if src_sub.w <= 0.0 || src_sub.h <= 0.0 || dst_legacy.w <= 0.0 || dst_legacy.h <= 0.0 {
        return false;
    }
    let clamped_x = src_sub.x.clamp(0.0, frame.width as f32);
    let clamped_y = src_sub.y.clamp(0.0, frame.height as f32);
    let clamped_w = src_sub.w.min(frame.width as f32 - clamped_x).max(0.0);
    let clamped_h = src_sub.h.min(frame.height as f32 - clamped_y).max(0.0);
    if clamped_w <= 0.0 || clamped_h <= 0.0 {
        return false;
    }
    let src = [
        frame.src[0] + clamped_x,
        frame.src[1] + clamped_y,
        clamped_w,
        clamped_h,
    ];
    let dst = space.rect_to_screen(dst_legacy);
    list.quad_nearest(sprite.sheet.clone(), src, dst.arr(), tint);
    true
}

/// Draws the bottom `fill_frac` (`0.0..=1.0`) of frame `frame_idx` at `pos_legacy`
/// (exact helper for classic `80x80` life and mana orbs in `hlthmana.dc6`).
pub fn draw_sprite_frame_clipped_bottom_up(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    sprite: &LegacySprite,
    frame_idx: usize,
    pos_legacy: [f32; 2],
    fill_frac: f32,
    tint: [f32; 4],
) -> Option<LegacyUiRect> {
    let frame = sprite.frame(frame_idx)?;
    let frac = fill_frac.clamp(0.0, 1.0);
    if frac <= 0.0 || frame.width == 0 || frame.height == 0 {
        return None;
    }
    let fh = frame.height as f32;
    let vis_h = (fh * frac).round().clamp(0.0, fh);
    if vis_h <= 0.0 {
        return None;
    }
    let cut_top = fh - vis_h;
    let src_sub = LegacyUiRect::new(0.0, cut_top, frame.width as f32, vis_h);
    let dst_rect = LegacyUiRect::new(pos_legacy[0], pos_legacy[1] + cut_top, frame.width as f32, vis_h);
    draw_sprite_frame_clipped(list, space, sprite, frame_idx, src_sub, dst_rect, tint)
        .then_some(dst_rect)
}

/// Draws a standard classic 2x2 tiled `320x432` side-panel background (`first_frame..first_frame+4`:
/// `[0]=top-left, [1]=top-right, [2]=bottom-left, [3]=bottom-right`) anchored at `origin_legacy`.
/// Returns the combined bounding [`LegacyUiRect`].
pub fn draw_2x2_panel_tiles(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    sprite: &LegacySprite,
    first_frame: usize,
    origin_legacy: [f32; 2],
    tint: [f32; 4],
) -> Option<LegacyUiRect> {
    let f0 = *sprite.frame(first_frame)?;
    let f1 = *sprite.frame(first_frame + 1)?;
    let f2 = *sprite.frame(first_frame + 2)?;
    let f3 = *sprite.frame(first_frame + 3)?;

    let x0 = origin_legacy[0];
    let y0 = origin_legacy[1];
    let x1 = x0 + f0.width as f32;
    let y1 = y0 + f0.height as f32;

    draw_sprite_frame(list, space, sprite, first_frame, [x0, y0], tint);
    draw_sprite_frame(list, space, sprite, first_frame + 1, [x1, y0], tint);
    draw_sprite_frame(list, space, sprite, first_frame + 2, [x0, y1], tint);
    draw_sprite_frame(list, space, sprite, first_frame + 3, [x1, y1], tint);

    let total_w = (f0.width + f1.width).max(f2.width + f3.width) as f32;
    let total_h = (f0.height + f2.height).max(f1.height + f3.height) as f32;
    Some(LegacyUiRect::new(x0, y0, total_w, total_h))
}

/// Draws a classic Diablo II 9-slice dialog box using `data/global/ui/menu/boxpieces.dc6`
/// (`NineTileBoxPiecesFrames` from `npcdialogpanel.json`: `topLeft=0, topRight=1, top=2..=7,
/// bottomLeft=8, bottomRight=9, left=10..=12, right=13..=15, bottom=16..=21`) over `fill_rgba`.
pub fn draw_9slice_box(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    boxpieces: &LegacySprite,
    rect: LegacyUiRect,
    fill_rgba: [f32; 4],
) {
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return;
    }

    // Translucent interior backdrop.
    if fill_rgba[3] > 0.0 {
        draw_solid_rect(list, space, rect, fill_rgba);
    }

    let Some(tl) = boxpieces.frame(0) else {
        return;
    };
    let tile_w = (tl.width as f32).max(1.0);
    let tile_h = (tl.height as f32).max(1.0);
    let white = [1.0, 1.0, 1.0, 1.0];

    let inner_x0 = rect.x + tile_w;
    let inner_x1 = (rect.right() - tile_w).max(inner_x0);
    let inner_y0 = rect.y + tile_h;
    let inner_y1 = (rect.bottom() - tile_h).max(inner_y0);

    // Top edge (frames 2..=7) and bottom edge (frames 16..=21)
    let mut x = inner_x0;
    let mut seg = 0usize;
    while x < inner_x1 {
        let seg_w = tile_w.min(inner_x1 - x);
        let top_f = 2 + (seg % 6);
        let bot_f = 16 + (seg % 6);
        draw_sprite_frame_clipped(
            list,
            space,
            boxpieces,
            top_f,
            LegacyUiRect::new(0.0, 0.0, seg_w, tile_h),
            LegacyUiRect::new(x, rect.y, seg_w, tile_h),
            white,
        );
        draw_sprite_frame_clipped(
            list,
            space,
            boxpieces,
            bot_f,
            LegacyUiRect::new(0.0, 0.0, seg_w, tile_h),
            LegacyUiRect::new(x, rect.bottom() - tile_h, seg_w, tile_h),
            white,
        );
        x += seg_w;
        seg += 1;
    }

    // Left edge (frames 10..=12) and right edge (frames 13..=15)
    let mut y = inner_y0;
    let mut row = 0usize;
    while y < inner_y1 {
        let seg_h = tile_h.min(inner_y1 - y);
        let left_f = 10 + (row % 3);
        let right_f = 13 + (row % 3);
        draw_sprite_frame_clipped(
            list,
            space,
            boxpieces,
            left_f,
            LegacyUiRect::new(0.0, 0.0, tile_w, seg_h),
            LegacyUiRect::new(rect.x, y, tile_w, seg_h),
            white,
        );
        draw_sprite_frame_clipped(
            list,
            space,
            boxpieces,
            right_f,
            LegacyUiRect::new(0.0, 0.0, tile_w, seg_h),
            LegacyUiRect::new(rect.right() - tile_w, y, tile_w, seg_h),
            white,
        );
        y += seg_h;
        row += 1;
    }

    // Four corners: top-left (0), top-right (1), bottom-left (8), bottom-right (9).
    let cw = tile_w.min(rect.w * 0.5);
    let ch = tile_h.min(rect.h * 0.5);
    let c_sub = LegacyUiRect::new(0.0, 0.0, cw, ch);
    draw_sprite_frame_clipped(
        list,
        space,
        boxpieces,
        0,
        c_sub,
        LegacyUiRect::new(rect.x, rect.y, cw, ch),
        white,
    );
    draw_sprite_frame_clipped(
        list,
        space,
        boxpieces,
        1,
        c_sub,
        LegacyUiRect::new(rect.right() - cw, rect.y, cw, ch),
        white,
    );
    draw_sprite_frame_clipped(
        list,
        space,
        boxpieces,
        8,
        c_sub,
        LegacyUiRect::new(rect.x, rect.bottom() - ch, cw, ch),
        white,
    );
    draw_sprite_frame_clipped(
        list,
        space,
        boxpieces,
        9,
        c_sub,
        LegacyUiRect::new(rect.right() - cw, rect.bottom() - ch, cw, ch),
        white,
    );
}

/// Measures single- or multi-line classic text in classic pixels `[width, height]`.
pub fn measure_legacy_text(font: &LegacyFontSheet, text: &str, line_spacing: f32) -> [f32; 2] {
    font.measure_text(text, line_spacing)
}

/// Draws single- or multi-line classic bitmap text at `pos_legacy` using `font`,
/// honoring inline `ÿc<code>` color escapes and horizontal `align` relative to `pos_legacy[0]`.
/// Returns the bounding [`LegacyUiRect`] of the drawn text in classic pixels.
#[allow(clippy::too_many_arguments)]
pub fn draw_legacy_text(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    font: &LegacyFontSheet,
    text: &str,
    pos_legacy: [f32; 2],
    color: ClassicTextColor,
    align: LegacyTextAlign,
    line_spacing: f32,
) -> LegacyUiRect {
    draw_legacy_text_with_base(
        list,
        space,
        font,
        text,
        pos_legacy,
        color,
        color.rgba_f32(),
        align,
        line_spacing,
    )
}

/// Like [`draw_legacy_text`], using an explicit `[r, g, b, a]` base tint (for custom opacity
/// or `_profilesd.json` RGBA colors). Inline `ÿc<code>` escapes inherit the base alpha `tint[3]`.
#[allow(clippy::too_many_arguments)]
pub fn draw_legacy_text_rgba(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    font: &LegacyFontSheet,
    text: &str,
    pos_legacy: [f32; 2],
    tint: [f32; 4],
    align: LegacyTextAlign,
    line_spacing: f32,
) -> LegacyUiRect {
    draw_legacy_text_with_base(
        list,
        space,
        font,
        text,
        pos_legacy,
        ClassicTextColor::White,
        tint,
        align,
        line_spacing,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_legacy_text_with_base(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    font: &LegacyFontSheet,
    text: &str,
    pos_legacy: [f32; 2],
    default_color: ClassicTextColor,
    base_tint: [f32; 4],
    align: LegacyTextAlign,
    line_spacing: f32,
) -> LegacyUiRect {
    if text.is_empty() || base_tint[3] <= 0.0 {
        return LegacyUiRect::new(pos_legacy[0], pos_legacy[1], 0.0, 0.0);
    }

    let line_h = font.line_height();
    let step_y = line_h + line_spacing.max(0.0);
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut line_count = 0usize;

    let mut active_color = default_color;
    let mut using_base_tint = true;

    for (line_idx, raw_line) in text.split('\n').enumerate() {
        line_count += 1;
        let line_y = pos_legacy[1] + (line_idx as f32) * step_y;
        let [line_w, _] = font.measure_line(raw_line);
        let start_x = match align {
            LegacyTextAlign::Left => pos_legacy[0],
            LegacyTextAlign::Center => pos_legacy[0] - line_w * 0.5,
            LegacyTextAlign::Right => pos_legacy[0] - line_w,
        };
        min_x = min_x.min(start_x);
        max_x = max_x.max(start_x + line_w);

        let mut pen_x = start_x;
        let has_escape = raw_line.contains("\u{00ff}c");
        let runs = parse_color_runs(raw_line, active_color);
        for (run_idx, (run_color, span)) in runs.into_iter().enumerate() {
            if has_escape && (run_idx > 0 || raw_line.starts_with("\u{00ff}c")) {
                using_base_tint = false;
                active_color = run_color;
            }
            let tint = if using_base_tint {
                base_tint
            } else {
                run_color.rgba_with_alpha(base_tint[3])
            };

            for ch in span.chars() {
                if ch == '\r' {
                    continue;
                }
                if ch == ' ' {
                    pen_x += font.font.space_width() as f32;
                    continue;
                }
                if ch == '\t' {
                    pen_x += (font.font.space_width() * 4) as f32;
                    continue;
                }
                let advance = font.font.glyph_advance(ch) as f32;
                if let Some((_metric, frame_idx, _dc6_frame)) = font.font.glyph_frame(ch) {
                    if let Some(atlas_frame) = font.frames.get(frame_idx) {
                        if atlas_frame.width > 0 && atlas_frame.height > 0 {
                            let gy = line_y + (line_h - atlas_frame.height as f32).max(0.0);
                            let dst = space.xywh_to_screen(
                                pen_x,
                                gy,
                                atlas_frame.width as f32,
                                atlas_frame.height as f32,
                            );
                            list.quad(
                                Tex::SheetNearest(font.sheet.clone()),
                                atlas_frame.src,
                                dst.arr(),
                                tint,
                            );
                        }
                    }
                }
                pen_x += advance;
            }
        }
    }

    let total_h = if line_count == 0 {
        0.0
    } else {
        (line_count as f32) * line_h + ((line_count - 1) as f32) * line_spacing.max(0.0)
    };
    if !min_x.is_finite() {
        LegacyUiRect::new(pos_legacy[0], pos_legacy[1], 0.0, total_h)
    } else {
        LegacyUiRect::new(min_x, pos_legacy[1], (max_x - min_x).max(0.0), total_h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::raster;
    use crate::text::Atlas;
    use d2r_legacy::dc6::Dc6Frame;
    use d2r_legacy::ui_font::{FontTable, FONT_TBL_HEADER_SIZE, FONT_TBL_MAGIC, FONT_TBL_RECORD_SIZE};

    struct MapFiles(HashMap<String, Vec<u8>>);
    impl Files for MapFiles {
        fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
            self.0
                .get(&rel.to_ascii_lowercase())
                .cloned()
                .ok_or_else(|| format!("missing {rel}"))
        }
    }

    fn make_dc6(frames: Vec<Dc6Frame>) -> Dc6 {
        Dc6 {
            version: 6,
            flags: 1,
            encoding: 0,
            termination: [0xEE; 4],
            directions: 1,
            frames_per_direction: frames.len() as u32,
            frames,
        }
    }

    fn encode_dc6_bytes(frames: &[(u32, u32, u8)]) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&6i32.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&[0xEE; 4]);
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&(frames.len() as u32).to_le_bytes());
        let ptr_start = buf.len();
        buf.resize(ptr_start + frames.len() * 4, 0);
        for (i, &(w, h, color)) in frames.iter().enumerate() {
            let ptr = buf.len() as u32;
            buf[ptr_start + i * 4..ptr_start + (i + 1) * 4].copy_from_slice(&ptr.to_le_bytes());
            let mut rle = Vec::new();
            for _ in 0..h {
                rle.push(w as u8);
                rle.extend(std::iter::repeat_n(color, w as usize));
                rle.push(0x80);
            }
            buf.extend_from_slice(&0u32.to_le_bytes()); // flip
            buf.extend_from_slice(&w.to_le_bytes());
            buf.extend_from_slice(&h.to_le_bytes());
            buf.extend_from_slice(&0i32.to_le_bytes());
            buf.extend_from_slice(&(h as i32).to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&(rle.len() as u32).to_le_bytes());
            buf.extend_from_slice(&rle);
        }
        buf
    }

    fn make_test_font_sheet() -> LegacyFontSheet {
        let mut tbl = Vec::with_capacity(FONT_TBL_HEADER_SIZE + 256 * FONT_TBL_RECORD_SIZE);
        tbl.extend_from_slice(FONT_TBL_MAGIC);
        tbl.extend_from_slice(&1u16.to_le_bytes());
        tbl.extend_from_slice(&0u16.to_le_bytes());
        tbl.push(10); // cap_height
        tbl.push(8); // max_width
        tbl.extend_from_slice(&0u16.to_le_bytes());
        for code in 0..256u16 {
            let (w, h, g): (u8, u8, u16) = match code as u8 {
                b' ' => (4, 10, 0),
                b'H' => (6, 8, 1),
                b'I' => (4, 8, 2),
                _ => (0, 0, 0),
            };
            tbl.extend_from_slice(&code.to_le_bytes());
            tbl.extend_from_slice(&[0, w, h, 1, 0, 0]);
            tbl.extend_from_slice(&g.to_le_bytes());
            tbl.extend_from_slice(&0u32.to_le_bytes());
        }
        let table = FontTable::parse(&tbl).unwrap();
        let dc6 = make_dc6(vec![
            Dc6Frame { flip: false, width: 1, height: 1, offset_x: 0, offset_y: 0, pixels: vec![0] },
            Dc6Frame { flip: false, width: 5, height: 8, offset_x: 0, offset_y: 8, pixels: vec![31; 40] },
            Dc6Frame { flip: false, width: 3, height: 8, offset_x: 0, offset_y: 8, pixels: vec![31; 24] },
        ]);
        let font = Arc::new(ClassicBitmapFont::from_parts(table, dc6));
        let mut pal = Palette::grayscale();
        pal.colors[31] = [255, 255, 255];
        LegacyFontSheet::from_font(ClassicFontId::Font16, font, &pal)
    }

    #[test]
    fn legacy_ui_space_matches_pillarbox_4x3_and_widescreen_fit() {
        // 800x600 inside 1920x1080 Pillarbox4x3 -> centered 1440x1080 at x=[240, 1680], scale=1.8
        let space = LegacyUiSpace::from_sizes((800, 600), (1920, 1080), LegacyAspectMode::Pillarbox4x3);
        let vp = space.viewport_screen_rect();
        assert!((vp.x - 240.0).abs() < 1e-3);
        assert!(vp.y.abs() < 1e-3);
        assert!((vp.w - 1440.0).abs() < 1e-3);
        assert!((vp.h - 1080.0).abs() < 1e-3);
        let [sx, sy] = space.scale_xy();
        assert!((sx - 1.8).abs() < 1e-4 && (sy - 1.8).abs() < 1e-4);

        // Points inside pillarbox bars return None and never hit-test positive.
        assert_eq!(space.point_to_legacy([100.0, 540.0]), None);
        assert_eq!(space.point_to_legacy([1800.0, 540.0]), None);

        // Classic left panel: anchor (0.5, 0.5), rect (-320, -240, 320, 432) -> (80, 60, 320, 432)
        let left_panel = space.anchored_rect([0.5, 0.5], -320.0, -240.0, 320.0, 432.0);
        assert_eq!(left_panel, LegacyUiRect::new(80.0, 60.0, 320.0, 432.0));
        let screen_panel = space.rect_to_screen(left_panel);
        assert!((screen_panel.x - (240.0 + 80.0 * 1.8)).abs() < 1e-3);
        assert!((screen_panel.y - (60.0 * 1.8)).abs() < 1e-3);
        assert!(space.hit_test(screen_panel.center(), left_panel));
        assert!(!space.hit_test([screen_panel.x - 2.0, screen_panel.y + 10.0], left_panel));

        // WidescreenFit preserves source aspect without stretching: a 4:3 buffer stays pillarboxed
        // while a widened 16:9 framebuffer (1066x600) spans the full 1920x1080 swapchain at uniform 1.8x scale.
        let wide_4x3 = LegacyUiSpace::from_sizes((800, 600), (1920, 1080), LegacyAspectMode::WidescreenFit);
        let wide_4x3_vp = wide_4x3.viewport_screen_rect();
        assert!((wide_4x3_vp.x - 240.0).abs() < 1e-3);
        assert!((wide_4x3_vp.w - 1440.0).abs() < 1e-3);
        let wide = LegacyUiSpace::from_sizes((1066, 600), (1920, 1080), LegacyAspectMode::WidescreenFit);
        let wide_vp = wide.viewport_screen_rect();
        assert!(wide_vp.y.abs() < 1e-3);
        assert!((wide_vp.w - 1918.8).abs() < 1.5);
        assert!((wide_vp.h - 1080.0).abs() < 1e-3);
        let [wsx, wsy] = wide.scale_xy();
        assert!((wsx - wsy).abs() < 1e-3);
    }

    #[test]
    fn variable_frame_atlas_packing_and_bottom_up_orb_clipping() {
        let mut pal = Palette::grayscale();
        pal.colors[10] = [220, 20, 20];
        pal.colors[20] = [20, 40, 230];
        let dc6 = make_dc6(vec![
            Dc6Frame { flip: false, width: 4, height: 6, offset_x: 0, offset_y: 6, pixels: vec![10; 24] },
            Dc6Frame { flip: false, width: 8, height: 4, offset_x: -2, offset_y: 4, pixels: vec![20; 32] },
        ]);
        let sprite = LegacySprite::from_dc6("test.dc6", &dc6, &pal);
        assert_eq!(sprite.frame_count(), 2);
        assert_eq!(sprite.size_of(0), Some([4.0, 6.0]));
        assert_eq!(sprite.size_of(1), Some([8.0, 4.0]));
        // Frames are placed side-by-side with 1px transparent gutter.
        assert_eq!(sprite.frames[0].src, [0.0, 0.0, 4.0, 6.0]);
        assert_eq!(sprite.frames[1].src, [5.0, 0.0, 8.0, 4.0]);

        // Half-filled bottom-up orb draws only the bottom 3 rows (y=3..6).
        let space = LegacyUiSpace::from_sizes((16, 16), (16, 16), LegacyAspectMode::Pillarbox4x3);
        let mut list = DrawList::new();
        let drawn = draw_sprite_frame_clipped_bottom_up(
            &mut list,
            &space,
            &sprite,
            0,
            [2.0, 2.0],
            0.5,
            [1.0; 4],
        )
        .expect("half orb drawn");
        assert_eq!(drawn, LegacyUiRect::new(2.0, 5.0, 4.0, 3.0));
        assert!(list.quads[0].tex.is_nearest());

        let mut target = vec![0u8; 16 * 16 * 4];
        raster(&list, &Atlas::new(), &mut target, 16, 16);
        // Top half (y=2..5) remains transparent, bottom half (y=5..8) is pure red [220, 20, 20, 255].
        assert_eq!(target[((3 * 16 + 3) * 4) + 3], 0);
        assert_eq!(&target[((6 * 16 + 3) * 4)..((6 * 16 + 3) * 4) + 4], &[220, 20, 20, 255]);
    }

    #[test]
    fn nine_slice_box_and_legacy_text_emit_nearest_quads() {
        let mut pal = Palette::grayscale();
        pal.colors[15] = [180, 150, 90];
        let frames: Vec<Dc6Frame> = (0..22)
            .map(|_| Dc6Frame {
                flip: false,
                width: 12,
                height: 12,
                offset_x: 0,
                offset_y: 12,
                pixels: vec![15; 144],
            })
            .collect();
        let boxpieces = LegacySprite::from_dc6(paths::BOX_PIECES, &make_dc6(frames), &pal);
        let space = LegacyUiSpace::from_sizes((800, 600), (800, 600), LegacyAspectMode::Pillarbox4x3);

        let mut list = DrawList::new();
        draw_9slice_box(
            &mut list,
            &space,
            &boxpieces,
            LegacyUiRect::new(100.0, 100.0, 60.0, 48.0),
            [0.0, 0.0, 0.0, 0.5],
        );
        // 1 fill quad + 3 top + 3 bottom + 2 left + 2 right + 4 corners = 15 quads.
        assert_eq!(list.quads.len(), 15);
        assert!(matches!(list.quads[0].tex, Tex::White));
        assert!(list.quads[1..].iter().all(|q| q.tex.is_nearest()));

        let font = make_test_font_sheet();
        let mut text_list = DrawList::new();
        let bounds = draw_legacy_text(
            &mut text_list,
            &space,
            &font,
            "HI\n\u{00ff}c4H I",
            [200.0, 50.0],
            ClassicTextColor::White,
            LegacyTextAlign::Center,
            2.0,
        );
        // Line 0 "HI" = 10px wide, Line 1 "H I" = 14px wide; height = 10 + 2 + 10 = 22px.
        assert_eq!(measure_legacy_text(&font, "HI\n\u{00ff}c4H I", 2.0), [14.0, 22.0]);
        assert_eq!(bounds, LegacyUiRect::new(193.0, 50.0, 14.0, 22.0));
        assert_eq!(text_list.quads.len(), 4); // H, I, H, I
        assert!(text_list.quads.iter().all(|q| q.tex.is_nearest()));
        assert_eq!(text_list.quads[0].tint, ClassicTextColor::White.rgba_f32());
        assert_eq!(text_list.quads[2].tint, ClassicTextColor::Gold.rgba_f32());
    }

    #[test]
    fn act_palette_sharing_repalettizes_only_act_dependent_sprites() {
        let mut files = HashMap::new();
        // Act 1 pal.dat: idx 10 = [10,20,30], idx 242 = [255, 0, 0]
        let mut pal1 = vec![0u8; 768];
        pal1[10 * 3..10 * 3 + 3].copy_from_slice(&[30, 20, 10]); // BGR
        pal1[242 * 3..242 * 3 + 3].copy_from_slice(&[0, 0, 255]); // BGR -> red
        // Act 2 pal.dat: idx 10 = [10,20,30], idx 242 = [0, 255, 0]
        let mut pal2 = pal1.clone();
        pal2[242 * 3..242 * 3 + 3].copy_from_slice(&[0, 255, 0]); // BGR -> green

        files.insert(paths::act_palette_path(1).to_owned(), pal1);
        files.insert(paths::act_palette_path(2).to_owned(), pal2);
        files.insert("data/global/ui/panel/shared.dc6".to_owned(), encode_dc6_bytes(&[(2, 2, 10)]));
        files.insert("data/global/ui/panel/actdep.dc6".to_owned(), encode_dc6_bytes(&[(2, 2, 242)]));

        let reader = MapFiles(files);
        let cache = LegacyUiAssets::new();
        cache.set_act(1);
        let shared_a1 = cache.sprite(&reader, "data/global/ui/panel/shared.dc6").unwrap();
        let dep_a1 = cache.sprite(&reader, "data/global/ui/panel/actdep.dc6").unwrap();
        assert_eq!(&dep_a1.sheet.rgba[0..4], &[255, 0, 0, 255]);

        cache.set_act(2);
        let shared_a2 = cache.sprite(&reader, "data/global/ui/panel/shared.dc6").unwrap();
        let dep_a2 = cache.sprite(&reader, "data/global/ui/panel/actdep.dc6").unwrap();

        // Shared sprite reuses the exact same Arc across acts; act-dependent sprite re-palettizes!
        assert!(Arc::ptr_eq(&shared_a1, &shared_a2));
        assert!(!Arc::ptr_eq(&dep_a1, &dep_a2));
        assert_eq!(&dep_a2.sheet.rgba[0..4], &[0, 255, 0, 255]);
    }

    #[test]
    fn steady_state_second_frame_performs_zero_file_reads_or_redecodes() {
        struct CountingFiles {
            inner: MapFiles,
            reads: Cell<usize>,
        }
        impl Files for CountingFiles {
            fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
                self.reads.set(self.reads.get() + 1);
                self.inner.read(rel)
            }
        }

        let mut files = HashMap::new();
        let mut pal1 = vec![0u8; 768];
        pal1[10 * 3..10 * 3 + 3].copy_from_slice(&[30, 20, 10]);
        pal1[242 * 3..242 * 3 + 3].copy_from_slice(&[0, 0, 255]);
        files.insert(paths::act_palette_path(1).to_owned(), pal1.clone());
        files.insert(paths::PALETTE_UNITS.to_owned(), pal1);
        files.insert(
            paths::HUD_800.to_owned(),
            encode_dc6_bytes(&[(4, 4, 10)]),
        );
        files.insert(
            paths::BUY_SELL_BTN.to_owned(),
            encode_dc6_bytes(&[(4, 4, 242)]),
        );

        let reader = CountingFiles {
            inner: MapFiles(files),
            reads: Cell::new(0),
        };
        let cache = LegacyUiAssets::new();

        // Frame 1: loads palette, shared sprite, act-dependent sprite, and negatively caches missing sprite.
        cache.set_act(1);
        let hud_f1 = cache.sprite(&reader, paths::HUD_800).expect("hud frame 1");
        let btn_f1 = cache.sprite(&reader, paths::BUY_SELL_BTN).expect("btn frame 1");
        assert!(cache.sprite(&reader, "data/global/ui/panel/absent.dc6").is_none());
        let reads_after_frame1 = reader.reads.get();
        assert!(reads_after_frame1 >= 3);

        // Frame 2 (same act set repeatedly, as on every redraw): zero file reads, identical Arc sheets.
        cache.set_act(1);
        let hud_f2 = cache.sprite(&reader, paths::HUD_800).expect("hud frame 2");
        let btn_f2 = cache.sprite(&reader, paths::BUY_SELL_BTN).expect("btn frame 2");
        assert!(cache.sprite(&reader, "data/global/ui/panel/absent.dc6").is_none());
        assert_eq!(
            reader.reads.get(),
            reads_after_frame1,
            "second steady-state frame must perform zero file reads or DC6 re-decodes"
        );
        assert!(Arc::ptr_eq(&hud_f1, &hud_f2));
        assert!(Arc::ptr_eq(&hud_f1.sheet, &hud_f2.sheet));
        assert!(Arc::ptr_eq(&btn_f1, &btn_f2));
        assert!(Arc::ptr_eq(&btn_f1.sheet, &btn_f2.sheet));
    }

    #[test]
    #[ignore = "requires installed D2R game files"]
    fn casc_legacy_ui_assets_loads_hud_padded_sprites_fonts_and_sd_layouts() {
        let reader = crate::assets::GameReader::new().expect("open installed game files");
        let assets = LegacyUiAssets::new();
        let space = LegacyUiSpace::from_sizes((800, 600), (1920, 1080), LegacyAspectMode::Pillarbox4x3);

        let hud = assets.sprite(&reader, paths::HUD_800).expect("load 800ctrlpnl7.dc6");
        assert_eq!(hud.frame_count(), 7);
        let buysell = assets.sprite(&reader, paths::BUY_SELL_BTN).expect("load buysellbtn.dc6");
        assert_eq!(buysell.frame_count(), 25);
        let boxpieces = assets.sprite(&reader, paths::BOX_PIECES).expect("load boxpieces.dc6");
        assert_eq!(boxpieces.frame_count(), 22);
        let font16 = assets.font(&reader, ClassicFontId::Font16).expect("load font16");
        assert!(font16.line_height() >= 10.0);

        let sd_profile = assets.sd_profile(&reader);
        assert!(!sd_profile.vars.is_empty(), "_profilesd.json should resolve vars");
        let hud_layout = assets.sd_layout(&reader, "hudpanel.json");
        assert!(!hud_layout.is_null(), "hudpanel.json should parse");

        let mut list = DrawList::new();
        assert!(draw_sprite_frame(&mut list, &space, &hud, 0, [0.0, 496.0], [1.0; 4]).is_some());
        draw_9slice_box(
            &mut list,
            &space,
            &boxpieces,
            LegacyUiRect::new(200.0, 150.0, 240.0, 120.0),
            [0.0, 0.0, 0.0, 0.5],
        );
        let text_rect = draw_legacy_text(
            &mut list,
            &space,
            &font16,
            "Diablo II",
            [320.0, 180.0],
            ClassicTextColor::Gold,
            LegacyTextAlign::Center,
            2.0,
        );
        assert!(text_rect.w > 20.0);
        assert!(assets.missing().is_empty(), "unexpected missing: {:?}", assets.missing());
    }
}
