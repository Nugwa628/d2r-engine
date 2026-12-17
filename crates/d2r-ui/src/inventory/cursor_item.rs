//! The server-confirmed cursor item drawn at the pointer across the gameplay window, whether or not a panel is open.
//!
//! - What already drew before this module (checked in the split-main source, 2026-11-27):
//!   - Inventory panel open: only its *local* carry (`InventoryPanel` selection, an item still stored on the server)
//!     follows the pointer.
//!   - Stash panel open: its local carry likewise.
//!   - Inventory closed: nothing at the pointer.
//!   - Nothing drew the server's cursor item (an item in cursor mode, live items `Place::Cursor`) anywhere.
//! - One cursor (SOURCE D2MOO 2eef3a65, MIT, 1.14d reconstruction; D2R parity a HYPOTHESIS): the server keeps one
//!   cursor item per player (`ITEMMODE_*` refuse a second pick while it exists). So while the server holds a cursor
//!   item the panels draw no local carry ([`super::InventoryPanel::set_server_cursor`]), and this module is the only
//!   picture at the pointer: no duplicate artwork.
//! - Size: the item's `invwidth` x `invheight` cells of the installed `_profilehd.json` `ItemCellSize` (98 x 98
//!   layout units, the inventory grid's `cellSize`). SOURCE profile value. The HD item sprites are 98 px per cell
//!   (STATIC, inventory module note), so the picture is drawn at its native size, centred in that box.
//! - Anchor: the box is centred on the pointer, the panels' carry rule (HYPOTHESIS: the classic placement rule; the
//!   installed layouts have no cursor item widget and the `data/global/ui/cursor` sheets are pointer sprites only).
//! - Unknown art stays UNRESOLVED: a known size with an uninstalled or unresolved picture draws the item's name in the
//!   box (the panels' visible gap, [`super::draw_item`]); an unknown size draws nothing. No replacement picture.
//! - UNRESOLVED: the pointer hot spot offset, any tint over an invalid placement and the cursor item's sound.
//! - Placing it: an inventory click reports [`super::CursorPlace`] (the host sends 0x18 / 0x1A / 0x1D through its item
//!   sequencer), a stash cell click reports [`crate::stash_panel::StashPanel::take_cursor_place`] (0x18 page 4),
//!   and a belt cell click goes to the belt guard.
//! - Dropping it: the host's world click path (an unconsumed left press over no panel) asks to drop it (0x17).
//!   [`hud_covers`] keeps the lower HUD out of the world: its `Overlay` art (`PANEL/HUD_02/front_panel`) from the first
//!   opaque pixel of each column down, so the globe interiors and the bar count as HUD. STATIC alpha of the installed
//!   sprite; that a click on the control panel never reaches the world is the classic rule (HYPOTHESIS for D2R).

use crate::assets::Assets;
use crate::draw::Rect;
use crate::jsonc;
use crate::ui::Ui;
use serde_json::Value;

use super::{draw_item_styled, Item, ItemVisual, Location};

/// Profile key of one item cell (`$ItemCellSize`).
pub const CELL_KEY: &str = "$ItemCellSize";

/// The server's cursor item as the game state publishes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorItem<'a> {
    /// server unit id
    pub id: u32,
    pub label: &'a str,
    /// cells (`invwidth`, `invheight`); `None` = not known, nothing is drawn
    pub size: Option<[u8; 2]>,
    /// HD inventory sprite as a layout sprite name (`super::icon_sheet`); `None` = unresolved picture
    pub icon: Option<&'a str>,
}

/// One item cell in layout units from the installed profile; `None` when the profile has no positive value.
pub fn cell_size(assets: &Assets) -> Option<[f32; 2]> {
    let cell = jsonc::xy_of(Some(&assets.profile.resolve(&Value::String(CELL_KEY.into()))));
    (cell[0] > 0. && cell[1] > 0.).then_some(cell)
}

/// The picture box of a `size` item centred on `pointer` (pixels) at layout `scale`, `cell` in layout units.
pub fn area_at(pointer: [f32; 2], size: [u8; 2], cell: [f32; 2], scale: f32) -> Rect {
    let (w, h) = (cell[0] * scale * f32::from(size[0]), cell[1] * scale * f32::from(size[1]));
    Rect::new(pointer[0] - w * 0.5, pointer[1] - h * 0.5, w, h)
}

/// The picture box of a `size` item centred on `pointer` (pixels), `cell` in layout units.
pub fn area(ui: &Ui<'_>, pointer: [f32; 2], size: [u8; 2], cell: [f32; 2]) -> Rect {
    area_at(pointer, size, cell, ui.scale)
}

/// Draws the cursor item at the pointer (call it last in the frame so it is above every panel), applying
/// ethereal translucency and quantity badge visuals. Returns the box drawn, `None` when nothing is drawn
/// (no item, unknown size or cell, pointer outside the window).
pub fn draw_styled(ui: &mut Ui<'_>, item: Option<&CursorItem<'_>>, visual: ItemVisual) -> Option<Rect> {
    let item = item?;
    let size = item.size.filter(|s| s[0] > 0 && s[1] > 0)?;
    let cell = cell_size(ui.assets)?;
    let p = ui.input.cursor;
    if p[0] < 0. || p[1] < 0. || p[0] >= ui.w || p[1] >= ui.h {
        return None;
    }
    let r = area(ui, p, size, cell);
    // The panels' item drawing; the location is unused for a centred picture.
    let shown = Item { id: item.id, label: item.label, size, location: Location::Bag { column: 0, row: 0 }, icon: item.icon };
    draw_item_styled(ui, &shown, r, true, visual);
    Some(r)
}

/// Draws the cursor item at the pointer with default visuals.
pub fn draw(ui: &mut Ui<'_>, item: Option<&CursorItem<'_>>) -> Option<Rect> {
    draw_styled(ui, item, ItemVisual::default())
}

/// O(1) `hud_covers` lookup via precomputed per-column top-opaque row table
/// (`D2R_UI_CURSOR_FAST_FRAME=0`: legacy vertical RGBA scan per frame).
pub fn ui_fast_frame_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_UI_CURSOR_FAST_FRAME").map_or(true, |v| v.trim() != "0"))
}

/// Whether `point` (pixels, output `size` at `scale` pixels per layout unit) lies on the lower HUD's art (module
/// note): inside the installed `HUDPanel` `Overlay` sprite, at or below the first opaque pixel of its column. `false`
/// without the layout or the sprite.
pub fn hud_covers(assets: &Assets, size: [f32; 2], scale: f32, point: [f32; 2]) -> bool {
    if scale <= 0. {
        return false;
    }
    if crate::playtest_hud::ui_hud_cache_on() {
        let cache = crate::playtest_hud::LowerHudCache::get(assets);
        let (Some(panel), Some((sheet, at, _))) = (cache.panel, cache.overlay.as_ref()) else { return false };
        let o = panel.origin(size[0], size[1], scale);
        let (x, y) = ((point[0] - o[0]) / scale - at[0], (point[1] - o[1]) / scale - at[1]);
        if !(x >= 0. && y >= 0. && x < sheet.frame_w as f32 && y < sheet.h as f32) {
            return false;
        }
        let (x, y) = (x as u32, y as u32);
        if ui_fast_frame_on() && (x as usize) < cache.overlay_top_opaque.len() {
            let top = cache.overlay_top_opaque[x as usize];
            return top != u16::MAX && y >= u32::from(top);
        }
        return (0..=y).any(|row| sheet.rgba[((row * sheet.strip_w + x) * 4 + 3) as usize] > 0);
    }
    let hud = assets.layout(crate::playtest_hud::HUD_PANEL);
    let Some(panel) = crate::playtest_hud::Panel::from_layout(&hud) else { return false };
    let Some(overlay) = jsonc::fields(&hud, &assets.profile, "Overlay") else { return false };
    let Some(sheet) = overlay.get("filename").and_then(Value::as_str).and_then(|f| assets.sheet(f)) else { return false };
    let r = jsonc::rect_of(overlay.get("rect"));
    let at = [r.x, r.y];
    let o = panel.origin(size[0], size[1], scale);
    // One sprite pixel is one layout unit (the HUD draws its sprites at `Ui::px` of their size).
    let (x, y) = ((point[0] - o[0]) / scale - at[0], (point[1] - o[1]) / scale - at[1]);
    if !(x >= 0. && y >= 0. && x < sheet.frame_w as f32 && y < sheet.h as f32) {
        return false;
    }
    let (x, y) = (x as u32, y as u32);
    (0..=y).any(|row| sheet.rgba[((row * sheet.strip_w + x) * 4 + 3) as usize] > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AUTHORED tiny HUD: a 4 x 3 `Overlay` sprite whose column 0 is clear, column 1 starts at row 1, column 2 at row 0
    /// and column 3 at row 2; the panel anchored bottom centre as installed.
    #[test]
    fn the_hud_covers_its_art_from_the_first_opaque_pixel_of_each_column_down() {
        use crate::assets::Sheet;
        use crate::jsonc::Profile;
        let assets = Assets::synthetic(Profile::default(), vec![], Default::default());
        let hud = serde_json::json!({ "type": "PanelWidget", "name": "HUDPanel",
            "fields": { "anchor": { "x": 0.5, "y": 1 }, "rect": { "x": -10, "y": -6, "width": 20, "height": 12 } },
            "children": [ { "type": "ImageWidget", "name": "Overlay",
                "fields": { "filename": "PANEL/HUD_02/front_panel", "rect": { "x": 2 } } } ] });
        assert!(!hud_covers(&assets, [100., 50.], 1., [43., 45.]), "no layout");
        assets.insert_layout(crate::playtest_hud::HUD_PANEL, hud);
        assert!(!hud_covers(&assets, [100., 50.], 1., [43., 45.]), "no sprite");
        let first_opaque = [None, Some(1), Some(0), Some(2)];
        let mut rgba = vec![0u8; 4 * 3 * 4];
        for (x, top) in first_opaque.iter().enumerate() {
            if let Some(top) = top {
                rgba[(top * 4 + x) * 4 + 3] = 255; // only the column's top pixel; below it may be clear (globe)
            }
        }
        assets.insert_sheet("PANEL/HUD_02/front_panel", Sheet { name: "front_panel".into(), frame_w: 4, h: 3, frames: 1, stride: 4, strip_w: 4, rgba, frame_rects: Vec::new() });
        // Origin: (0.5 x 100 - 10, 50 - 6) = (40, 44); the overlay 2 units right.
        let at = |scale: f32, x: u32, y: u32| {
            let o = [50. - 10. * scale, 50. - 6. * scale];
            [o[0] + (2. + x as f32 + 0.5) * scale, o[1] + (y as f32 + 0.5) * scale]
        };
        for scale in [1., 2.] {
            for (x, top) in first_opaque.iter().enumerate() {
                for y in 0..3u32 {
                    let want = top.is_some_and(|t| y as usize >= t);
                    assert_eq!(hud_covers(&assets, [100., 50.], scale, at(scale, x as u32, y)), want, "scale {scale} column {x} row {y}");
                }
            }
            assert!(!hud_covers(&assets, [100., 50.], scale, at(scale, 4, 2)), "right of the sprite");
            assert!(!hud_covers(&assets, [100., 50.], scale, [at(scale, 2, 0)[0], at(scale, 2, 0)[1] - scale]), "above it");
        }
    }

    #[test]
    fn hud_covers_cached_top_opaque_matches_scan() {
        use crate::assets::Sheet;
        let mut rgba = vec![0u8; 5 * 4 * 4];
        // col 0: clear, col 1: row 2, col 2: row 0 & row 3, col 3: row 3, col 4: row 1
        for (x, y) in [(1usize, 2usize), (2, 0), (2, 3), (3, 3), (4, 1)] {
            rgba[(y * 5 + x) * 4 + 3] = 200;
        }
        let sheet = Sheet { name: "test".into(), frame_w: 5, h: 4, frames: 1, stride: 5, strip_w: 5, rgba, frame_rects: Vec::new() };
        let top = crate::playtest_hud::overlay_top_opaque_rows(&sheet);
        assert_eq!(top, vec![u16::MAX, 2, 0, 3, 1]);
        for x in 0..5u32 {
            for y in 0..4u32 {
                let scan = (0..=y).any(|row| sheet.rgba[((row * sheet.strip_w + x) * 4 + 3) as usize] > 0);
                let t = top[x as usize];
                let fast = t != u16::MAX && y >= u32::from(t);
                assert_eq!(fast, scan, "pixel ({x}, {y})");
            }
        }
    }

    /// Installed files (skipped without them): the profile cell, the real potion / axe sprites and the box at
    /// 1920x1080; unknown size and an off-window pointer draw nothing; an unresolved picture draws only its name.
    #[test]
    fn installed_cursor_item_is_centred_at_its_native_size() {
        use crate::assets::GameReader;
        use crate::text::Fonts;
        use crate::ui::{Input, UiState};
        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        assert_eq!(cell_size(&assets), Some([98., 98.]), "installed _profilehd.json ItemCellSize");
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut st = UiState::default();
        let axe = "items/weapon/axe/hand_axe";
        let potion = "items/misc/potion/lesser_healing_potion";
        let input = Input { cursor: [800., 500.], ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
        // 1 x 3 axe: 49 x 147 px at scale 0.5 (2160 layout units high), centred on the pointer.
        let item = CursorItem { id: 11, label: "Hand Axe", size: Some([1, 3]), icon: Some(axe) };
        let before = ui.mark();
        assert_eq!(draw(&mut ui, Some(&item)), Some(Rect::new(800. - 24.5, 500. - 73.5, 49., 147.)));
        assert!(ui.mark() > before, "the picture is drawn");
        let item = CursorItem { id: 12, label: "Minor Healing Potion", size: Some([1, 1]), icon: Some(potion) };
        assert_eq!(draw(&mut ui, Some(&item)), Some(Rect::new(775.5, 475.5, 49., 49.)));
        // Unknown art: the name in the box, never another picture; unknown size or no item: nothing.
        let unknown = CursorItem { id: 13, label: "Unknown", size: Some([2, 2]), icon: None };
        assert!(draw(&mut ui, Some(&unknown)).is_some());
        let before = ui.mark();
        assert_eq!(draw(&mut ui, Some(&CursorItem { size: None, ..unknown })), None);
        assert_eq!(draw(&mut ui, None), None);
        assert_eq!(ui.mark(), before);
        drop(ui);
        let outside = Input { cursor: [-1., -1.], ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &outside, &mut st, 1920, 1080);
        assert_eq!(draw(&mut ui, Some(&item)), None, "pointer outside the window");
    }

    #[test]
    fn styled_cursor_item_centers_on_hotspot_and_applies_ethereal_alpha() {
        use crate::jsonc::Profile;

        let profile = Profile::from_value(serde_json::json!({ "ItemCellSize": { "x": 98, "y": 98 } }));
        let assets = Assets::synthetic(profile, vec![], Default::default());
        let cell = cell_size(&assets).expect("profile ItemCellSize");
        assert_eq!(cell, [98., 98.]);
        // Scale 0.5 (1080p): 2x3 cells = 98x147 px, centered on pointer (600, 400).
        let drawn = area_at([600., 400.], [2, 3], cell, 0.5);
        assert_eq!(drawn, Rect::new(600. - 49., 400. - 73.5, 98., 147.));
        let tint = super::super::item_icon_tint(&assets, ItemVisual { ethereal: true, quantity: Some(10) });
        assert!((tint[3] - 0.5).abs() < 1e-4, "ethereal cursor item uses 0.5 alpha");
    }
}
