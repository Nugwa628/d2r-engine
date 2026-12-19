//! The expanded (popped) lower-bar belt: the rows above the HUD's bottom belt row, drawn from the installed HD layout
//! and the original belt slot artwork. Shared by the offline host and the live client; the product owns every item.
//!
//! - Layout (SOURCE installed `hudpanelhd.json`, host 3.3.93847): `HUDPanel` anchor + rect; `BeltPopupArrow`
//!   (`PANEL/HUD_02/Belt_UpArrow`, rect 1695, 253); `Belt` BeltWidget (rect 1704, 278; `poppedRowFilename`
//!   `PANEL/HUD_02/belt_popped_row`; `poppedCapFilename` `PANEL/HUD_02/belt_popped_cap`; `cellOffsetInRow` 12, 6;
//!   `itemOffsetInCell` 1, 1; `cellPadding` 27, 15; `cellSize` `$ItemCellSize` from the profile).
//! - Artwork sizes (STATIC, installed sprites): `belt_popped_row` 493 x 113, `belt_popped_cap` 514 x 16,
//!   `Belt_UpArrow` 514 x 28. One popped row is `cellSize.y + cellPadding.y` = 98 + 15 = 113 high, and four cells
//!   (`cellOffsetInRow.x` 12 + 4 x 98 + 3 x 27 = 485) fit the 493 wide row.
//! - Belt size (SOURCE D2MOO 2eef3a65, legacy code reconstruction; D2R parity is a hypothesis):
//!   `INVENTORY_GetFreeBeltSlot` (D2Inventory.cpp 1785) takes the equipped belt's armor.txt `belt` column as the
//!   belts.txt row (`UNITS_GetBeltType`, Units.cpp 2240) and belt type 2 (`default`, 4 boxes) without a belt; slot ids
//!   run column + 4 x row (`nId += 4`). Only the 640x480 block of belts.txt is read (`DATATBLS_GetBeltsTxtRecord`
//!   with `bHigherRes` 0; the block ends at the `Expansion` marker row).
//! - Installed belts.txt `numboxes`: belt 12, sash 8, default 4, girdle 16, light belt 8, heavy belt 12, uber belt 16.
//! - Known original limitations kept here: only the bottom row (slots 0..3) has hotkeys (`CfgBelt1`..`CfgBelt4`, see
//!   [`hotkey_slot`]); a belt never has more than 4 columns; slots at or beyond the belt's box count are not shown;
//!   only beltable items (itemtypes `Beltable`) and 1 x 1 items go into the belt, which the product checks
//!   (`INVENTORY_PlaceItemInBeltSlot`, D2Inventory.cpp 1739); using an item and the shift of the column above it are
//!   server work (`INVENTORY_GetUseableItemFromBeltSlot`, 1884). This panel never moves an item.
//! - The bottom row and the arrow stay drawn by the lower HUD (`playtest_hud::lower`); this panel draws rows 1.. only.
//!   The arrow click (`HudEvents::belt_arrow`) and the `CfgBeltShow` command call [`BeltPanel::toggle`].
//! - STATIC (installed art compared pixel by pixel, host 3.3.93847; test
//!   `installed_popped_art_repeats_the_hud_row_and_the_arrow_rim`):
//!   - `belt_popped_row` is the HUD's own bottom belt row: it equals the `Overlay` art (`PANEL/HUD_02/front_panel`,
//!     rect x 34) at layout (1705, 278), mean RGB difference 0.4 over 55 709 opaque pixels (about 6 one pixel to
//!     either side, about 7 one pixel lower). The row stacks without overlap: every pixel row is opaque, 113 high.
//!   - `belt_popped_cap` is the arrow's rim without the arrow: its rows 0..15 equal `Belt_UpArrow` rows 12..27 at the
//!     same x (difference 0.0 over 2 930 opaque pixels, the centre 100 columns with the tip left out), i.e. the arrow
//!     is the cap plus a 12 pixel tip above it.
//! - Geometry (HYPOTHESIS for the engine's placement; no retail capture of the open belt was found, internet image
//!   search 2026-11-27):
//!   - popped row k (1 = the row above the bottom row) is drawn at the Belt rect moved up by k x 113 layout units, so
//!     each popped row repeats the bottom row's art one row higher. Its cells use `cellOffsetInRow` /
//!     `itemOffsetInCell` inside the row like the bottom row.
//!   - the cap (corrected 2026-11-27, was "right above the top row", which left the rim floating 3 units over the
//!     top row's frame): it rests on the top popped row the way the layout rests the arrow on the bottom row. The
//!     layout puts the arrow at `BeltPopupArrow.y - Belt.y` = -25 with its 28 rows, so its rim ends 3 units below the
//!     row's top edge; the cap, which is the arrow's lower 16 rows, is drawn at the arrow's x with its bottom at the
//!     same 3 units below the top popped row's top edge (top row y - 13 with the installed values,
//!     [`BeltLayout::cap_origin`]). With one row it coincides with the arrow's rim.
//!   - MEASURED (retail, closed belt only): in 4K retail screenshots (supplied
//!     downscaled to 2000 px, 1 layout unit = 0.52 px) the HUD bottom row matches `belt_popped_row` and `Belt_UpArrow`
//!     sits at (-10.1, -25.0 +- 0.5) layout units from it, the installed layout's (1695, 253) against the row art at
//!     (1705, 278). The rim-on-row relation the cap rule copies therefore holds as drawn by retail. No supplied image or
//!     clip shows the belt open, so the cap and popped-row placement stay a HYPOTHESIS.
//! - Game mode: the belt geometry has no Classic / Expansion switch. `hudpanelhd.json` has no mode keys (unlike the
//!   inventory and stash layouts), and both belts.txt blocks carry the same `numboxes` (STATIC installed files);
//!   armor.txt maps every exceptional and elite belt to type 6 (`uber belt`, 16 boxes). The Shift hireling use is an
//!   Expansion server rule (`belt_input` module note), not geometry.
//! - Keys: `CfgBelt1`..`CfgBelt4` use the bottom row and `CfgBeltShow` toggles; the defaults 1..4 and `~` come from
//!   public D2R control guides (gamenguides.com, magicgameworld.com; community documentation) and are bound in the
//!   client's `belt_input`.
//! - UNRESOLVED, not done (needs a live view of the retail game):
//!   - whether the arrow stays drawn while the belt is open. This panel draws over it, so only its end knobs stay
//!     visible at the joint of the bottom row and row 1 (they sit there in the closed state too);
//!   - the popped row's x: the layout Belt rect (1704, used) or the bottom row's art position (1705, one unit right);
//!     and the cap's 13 units above the top row's top edge. Deciding these needs an open-belt capture at native 4K
//!     as a lossless PNG (one unit is one pixel there); the downscaled captures cannot resolve one unit;
//!   - any automatic opening or closing (on hovering a bottom-row slot, as a community wiki snippet in an internet
//!     search claimed for the classic game but no page that could be read confirmed, on pick-up, on opening another
//!     panel), hover highlight and tooltips, item quantity text, hotkey labels on the popped rows (the lower HUD
//!     draws `HotkeyLabelTemplate` on the bottom row only);
//!   - the controller layout (`controller/hudpanelhd.json` BeltWidget rect 1591, 263, `cellPadding` 32, 15, no popped
//!     sprites named).

use serde_json::Value;

use crate::assets::{Sheet, UiMode};
use crate::draw::Rect;
use crate::jsonc::{self, Profile};
use crate::ui::{Ui, id};

/// Installed HUD layout holding `HUDPanel`, `BeltPopupArrow` and `Belt`.
pub const HUD_PANEL: &str = "hudpanelhd.json";
/// Belt columns (SOURCE slot id = column + 4 x row).
pub const COLUMNS: u8 = 4;
/// belts.txt row used without an equipped belt (SOURCE `nBeltType = 2`).
pub const NO_BELT_TYPE: usize = 2;

/// The 640x480 block of the installed belts.txt (`numboxes` per belt type).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BeltTable {
    boxes: Vec<u8>,
}

impl BeltTable {
    /// Reads `name` / `numboxes` until the `Expansion` marker row (start of the 800x600 block).
    pub fn parse(belts_txt: &str) -> Result<Self, String> {
        let mut lines = belts_txt.lines();
        let head: Vec<&str> = lines.next().ok_or("belts.txt is empty")?.split('\t').collect();
        let col = |n: &str| head.iter().position(|h| h.trim().eq_ignore_ascii_case(n)).ok_or(format!("belts.txt has no `{n}` column"));
        let (name, numboxes) = (col("name")?, col("numboxes")?);
        let mut boxes = Vec::new();
        for line in lines {
            let cells: Vec<&str> = line.split('\t').collect();
            let cell = |i: usize| cells.get(i).map_or("", |s| s.trim());
            if cell(name).eq_ignore_ascii_case("expansion") {
                break;
            }
            if cell(name).is_empty() {
                continue;
            }
            boxes.push(cell(numboxes).parse::<u8>().map_err(|e| format!("belts.txt `{}` numboxes: {e}", cell(name)))?);
        }
        Ok(BeltTable { boxes })
    }

    /// Box count of a belt type (`None` = no belt equipped); 0 for an unknown row.
    pub fn boxes(&self, belt_type: Option<usize>) -> u8 {
        self.boxes.get(belt_type.unwrap_or(NO_BELT_TYPE)).copied().unwrap_or(0)
    }

    /// Rows of a belt type: `numboxes / 4` (the bottom row included).
    pub fn rows(&self, belt_type: Option<usize>) -> u8 {
        self.boxes(belt_type) / COLUMNS
    }
}

/// armor.txt `belt` column of the item `code` (the belts.txt row of an equipped belt); `None` for an unknown code
/// or an empty cell.
pub fn belt_type_of(armor_txt: &str, code: &str) -> Option<usize> {
    let mut lines = armor_txt.lines();
    let head: Vec<&str> = lines.next()?.split('\t').collect();
    let col = |n: &str| head.iter().position(|h| h.trim() == n);
    let (c, b) = (col("code")?, col("belt")?);
    lines.map(|l| l.split('\t').collect::<Vec<_>>()).find(|r| r.get(c).is_some_and(|v| v.trim() == code))?.get(b)?.trim().parse().ok()
}

/// The belt slot a `CfgBelt1`..`CfgBelt4` hotkey uses (index 0..3): the bottom row only.
pub fn hotkey_slot(index: u8) -> Option<u8> {
    (index < COLUMNS).then_some(index)
}

/// Column and row of a slot id (row 0 = the bottom row on the HUD).
pub fn slot_cell(slot: u8) -> (u8, u8) {
    (slot % COLUMNS, slot / COLUMNS)
}

/// One published belt item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BeltItem<'a> {
    pub id: u32,
    /// SOURCE slot id: column + 4 x row
    pub slot: u8,
    /// HD inventory sprite as a layout sprite name (`inventory::icon_sheet` of the d2r-assets item catalog path)
    pub icon: Option<&'a str>,
    pub label: &'a str,
}

/// One frame's published belt state (from the server).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BeltState<'a> {
    /// box count of the equipped belt type ([`BeltTable::boxes`]); `None` = not known, nothing above row 0 is drawn
    pub boxes: Option<u8>,
    pub items: &'a [BeltItem<'a>],
}

impl BeltState<'_> {
    /// Rows the panel shows (the bottom row included).
    pub fn rows(&self) -> u8 {
        self.boxes.map_or(1, |b| (b / COLUMNS).max(1))
    }
    /// The item in `slot`, if the slot exists on this belt.
    pub fn item(&self, slot: u8) -> Option<&BeltItem<'_>> {
        (slot < self.rows() * COLUMNS).then(|| self.items.iter().find(|i| i.slot == slot)).flatten()
    }
}

/// What the panel asks the product to do. Nothing here has changed any item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BeltEvent {
    /// A popped belt cell was clicked: the product picks the item up or places the cursor item (it checks beltable,
    /// 1 x 1 and the box count).
    Cell { slot: u8, item_id: Option<u32> },
    /// A `CfgBelt1`..`CfgBelt4` hotkey: the product uses the item in this bottom-row slot.
    Use { slot: u8, item_id: u32 },
}

/// Belt widget values in layout units (relative to the `HUDPanel` origin).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BeltLayout {
    pub anchor: [f32; 2],
    /// `HUDPanel` rect origin
    pub panel: [f32; 2],
    pub arrow: [f32; 2],
    pub belt: [f32; 2],
    pub cell_offset: [f32; 2],
    pub item_offset: [f32; 2],
    pub cell_padding: [f32; 2],
    pub cell_size: [f32; 2],
}

fn xy(f: &Value, key: &str) -> [f32; 2] {
    jsonc::xy_of(f.get(key))
}

fn rect_xy(f: &Value) -> [f32; 2] {
    let r = jsonc::rect_of(f.get("rect"));
    [r.x, r.y]
}

impl BeltLayout {
    /// Cached `BeltLayout` from `Assets` (`D2R_UI_HUD_CACHE=0`: resolve per call).
    pub fn cached_from_assets(assets: &crate::assets::Assets) -> Option<Self> {
        if crate::playtest_hud::ui_hud_cache_on() {
            return crate::playtest_hud::LowerHudCache::get(assets).belt.as_ref().map(|(b, _)| *b);
        }
        Self::from_layout(&assets.layout(HUD_PANEL), &assets.profile)
    }

    /// From the installed HUD layout; `None` without `HUDPanel`, `Belt` or a resolved `cellSize`.
    pub fn from_layout(hud: &Value, profile: &Profile) -> Option<Self> {
        let panel = jsonc::fields(hud, profile, "HUDPanel")?;
        let belt = jsonc::fields(hud, profile, "Belt")?;
        let arrow = jsonc::fields(hud, profile, "BeltPopupArrow").unwrap_or(Value::Null);
        let cell_size = xy(&belt, "cellSize");
        if cell_size[0] <= 0. || cell_size[1] <= 0. {
            return None;
        }
        Some(BeltLayout {
            anchor: xy(&panel, "anchor"),
            panel: rect_xy(&panel),
            arrow: rect_xy(&arrow),
            belt: rect_xy(&belt),
            cell_offset: xy(&belt, "cellOffsetInRow"),
            item_offset: xy(&belt, "itemOffsetInCell"),
            cell_padding: xy(&belt, "cellPadding"),
            cell_size,
        })
    }

    pub fn from_layout_for_mode(hud: &Value, profile: &Profile, mode: UiMode) -> Option<Self> {
        match mode {
            UiMode::Hd => Self::from_layout(hud, profile),
            UiMode::Classic { .. } => {
                let panel = crate::playtest_hud::Panel::from_layout_for_mode(hud, mode)?;
                let middle_node = jsonc::find(hud, "Middle");
                let middle_w = middle_node
                    .and_then(|n| n.get("fields"))
                    .map(|f| jsonc::rect_of(profile.resolve(f).get("rect")).w)
                    .filter(|w| *w > 0.)
                    .unwrap_or(310.);
                let middle_x = if middle_node.is_some() { (panel.rect.w - middle_w) * 0.5 } else { 0. };
                let belt_node = middle_node
                    .and_then(|m| jsonc::find(m, "Belt"))
                    .or_else(|| jsonc::find(hud, "Belt"))?;
                let belt = belt_node.get("fields").map(|f| profile.resolve(f))?;
                let cell_size = xy(&belt, "cellSize");
                if cell_size[0] <= 0. || cell_size[1] <= 0. {
                    return None;
                }
                let belt_local = rect_xy(&belt);
                let belt_pos = [middle_x + belt_local[0], belt_local[1]];
                let arrow = jsonc::fields(hud, profile, "BeltPopupArrow").unwrap_or(Value::Null);
                let arrow_pos = if arrow.is_null() { belt_pos } else { rect_xy(&arrow) };
                Some(BeltLayout {
                    anchor: panel.anchor,
                    panel: [panel.rect.x, panel.rect.y],
                    arrow: arrow_pos,
                    belt: belt_pos,
                    cell_offset: xy(&belt, "cellOffsetInRow"),
                    item_offset: xy(&belt, "itemOffsetInCell"),
                    cell_padding: xy(&belt, "cellPadding"),
                    cell_size,
                })
            }
        }
    }

    pub fn for_ui(ui: &Ui<'_>) -> Option<Self> {
        match ui.mode {
            UiMode::Hd => Self::cached_from_assets(ui.assets),
            UiMode::Classic { .. } => {
                let hud = ui.assets.layout(crate::playtest_hud::Panel::HUD_PANEL_CLASSIC);
                Self::from_layout_for_mode(&hud, ui.assets.profile_for(ui.mode), ui.mode)
            }
        }
    }

    /// Height of one popped row: `cellSize.y + cellPadding.y`.
    pub fn row_pitch(&self) -> f32 {
        self.cell_size[1] + self.cell_padding[1]
    }

    /// HYPOTHESIS: top-left of row `row` (0 = the HUD's bottom row) relative to the panel origin.
    pub fn row_origin(&self, row: u8) -> [f32; 2] {
        [self.belt[0], self.belt[1] - f32::from(row) * self.row_pitch()]
    }

    /// Cell rect of a slot relative to the panel origin (layout units).
    pub fn cell(&self, slot: u8) -> [f32; 4] {
        let (column, row) = slot_cell(slot);
        let o = self.row_origin(row);
        let x = o[0] + self.cell_offset[0] + f32::from(column) * (self.cell_size[0] + self.cell_padding[0]);
        [x, o[1] + self.cell_offset[1], self.cell_size[0], self.cell_size[1]]
    }

    pub(crate) fn cell_rect_raw(&self, ui: &Ui<'_>, slot: u8) -> Rect {
        let o = origin(ui, self);
        let [x, y, w, h] = self.cell(slot);
        Rect::new(o[0] + ui.px(x), o[1] + ui.px(y), ui.px(w), ui.px(h))
    }

    /// Screen rectangle used for drawing and hitting both the HUD row and popped rows.
    pub fn cell_rect(&self, ui: &Ui<'_>, slot: u8) -> Rect {
        // Callers with a cached HD layout still get classic HUD geometry when rendering in Classic mode.
        if ui.mode.is_classic()
            && let Some(classic) = Self::for_ui(ui)
        {
            return classic.cell_rect_raw(ui, slot);
        }
        self.cell_rect_raw(ui, slot)
    }

    /// The installed in-cell offset, with the original sprite frame's native extent.
    pub(crate) fn item_rect(&self, ui: &Ui<'_>, cell: Rect, sheet: &Sheet) -> Rect {
        let (fw, fh) = sheet.frame_size(0);
        let (mut w, mut h) = (ui.px(fw as f32), ui.px(fh as f32));
        if ui.mode.is_classic() && w > 0. && h > 0. {
            let max_w = (cell.w - ui.px(self.item_offset[0])).max(1.);
            let max_h = (cell.h - ui.px(self.item_offset[1])).max(1.);
            let fit = (max_w / w).min(max_h / h).min(1.0);
            w *= fit;
            h *= fit;
        }
        Rect::new(cell.x + ui.px(self.item_offset[0]), cell.y + ui.px(self.item_offset[1]), w, h)
    }

    /// HYPOTHESIS (module note): top-left of the cap above `rows` belt rows. The cap rests on the top row as the
    /// arrow rests on the bottom row: at the arrow's x, its bottom edge where the arrow's bottom edge would be with
    /// the arrow moved up to the top row (`arrow_h` / `cap_h` = arrow and cap sprite heights, layout units).
    pub fn cap_origin(&self, rows: u8, arrow_h: f32, cap_h: f32) -> [f32; 2] {
        let arrow_bottom = self.arrow[1] + arrow_h - self.belt[1];
        [self.arrow[0], self.row_origin(rows.saturating_sub(1))[1] + arrow_bottom - cap_h]
    }
}

/// Local open state of the popped belt (UI only; the belt contents come from the server).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BeltPanel {
    pub open: bool,
}

impl BeltPanel {
    /// `BeltPopupArrow` click or the `CfgBeltShow` command.
    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    /// A `CfgBelt1`..`CfgBelt4` press (index 0..3): a use request for the item in that bottom-row slot, open or not.
    pub fn hotkey(&self, state: &BeltState<'_>, index: u8) -> Option<BeltEvent> {
        let slot = hotkey_slot(index)?;
        state.item(slot).map(|i| BeltEvent::Use { slot, item_id: i.id })
    }

    /// Screen rect covered by the open popped rows and cap (for world click routing); `None` while closed or with one
    /// row.
    pub fn bounds(&self, ui: &Ui<'_>, state: &BeltState<'_>) -> Option<Rect> {
        let rows = state.rows();
        if !self.open || rows < 2 {
            return None;
        }
        let hud = ui.assets.layout(crate::playtest_hud::Panel::layout_file_for(ui.mode));
        let profile = ui.assets.profile_for(ui.mode);
        let l = BeltLayout::from_layout_for_mode(&hud, profile, ui.mode)?;
        let o = origin(ui, &l);
        if ui.mode.is_classic() {
            let row_px = popped_file(&hud, profile, "poppedRowFilename")
                .map(|f| ui.sheet_px(&f))
                .filter(|s| s[0] > 0. && s[1] > 0.);
            let row_w = row_px.map_or_else(
                || ui.px(l.cell_offset[0] * 2. + f32::from(COLUMNS) * l.cell_size[0] + f32::from(COLUMNS - 1) * l.cell_padding[0]),
                |s| s[0],
            );
            let row_h = row_px.map_or_else(|| l.row_pitch(), |s| (s[1] / ui.scale).max(l.row_pitch()));
            let top_y = l.row_origin(rows - 1)[1];
            let bottom_y = l.row_origin(1)[1] + row_h;
            return Some(Rect::new(o[0] + ui.px(l.belt[0]), o[1] + ui.px(top_y), row_w, ui.px(bottom_y - top_y)));
        }
        let row = ui.sheet_px(&popped_file(&hud, profile, "poppedRowFilename")?);
        let cap = ui.sheet_px(&popped_file(&hud, profile, "poppedCapFilename")?);
        let arrow = ui.sheet_px(&arrow_file(&hud, profile)?);
        let top = l.cap_origin(rows, arrow[1] / ui.scale, cap[1] / ui.scale);
        let bottom = l.row_origin(1)[1] + row[1] / ui.scale;
        let w = row[0].max(cap[0]);
        let x = o[0] + ui.px(l.belt[0].min(l.arrow[0]));
        Some(Rect::new(x, o[1] + ui.px(top[1]), w, ui.px(bottom - top[1])))
    }

    /// Draws the popped rows (1..rows) and the cap while open; a click on a popped cell is reported.
    pub fn draw(&mut self, ui: &mut Ui<'_>, state: &BeltState<'_>) -> Option<BeltEvent> {
        let rows = state.rows();
        if !self.open || rows < 2 {
            return None;
        }
        let assets = ui.assets;
        let hud = assets.layout(crate::playtest_hud::Panel::layout_file_for(ui.mode));
        let profile = assets.profile_for(ui.mode);
        let l = BeltLayout::from_layout_for_mode(&hud, profile, ui.mode)?;
        let row_sheet = popped_file(&hud, profile, "poppedRowFilename").and_then(|f| ui.sheet(&f));
        let cap_sheet = popped_file(&hud, profile, "poppedCapFilename").and_then(|f| ui.sheet(&f));
        let arrow_sheet = arrow_file(&hud, profile).and_then(|f| ui.sheet(&f));
        let o = origin(ui, &l);
        let scale = ui.scale;
        let at = |p: [f32; 2]| [o[0] + p[0] * scale, o[1] + p[1] * scale];
        let mut event = None;
        for row in 1..rows {
            if let Some(s) = &row_sheet {
                let p = at(l.row_origin(row));
                let (fw, fh) = s.frame_size(0);
                ui.image_in(s, 0, Rect::new(p[0], p[1], ui.px(fw as f32), ui.px(fh as f32)), [1.; 4]);
            }
            for column in 0..COLUMNS {
                let slot = column + row * COLUMNS;
                let cell = l.cell_rect_raw(ui, slot);
                let item = state.item(slot);
                let key = slot.to_string();
                if ui.interact(id(&["belt_panel", key.as_str()]), cell, true).clicked {
                    event = Some(BeltEvent::Cell { slot, item_id: item.map(|i| i.id) });
                }
                if let Some(s) = item.and_then(|i| i.icon).and_then(|n| {
                    if ui.mode.is_classic() {
                        ui.item_icon(n).or_else(|| ui.sheet(n))
                    } else {
                        ui.sheet(n)
                    }
                }) {
                    ui.image_in(&s, 0, l.item_rect(ui, cell, &s), [1.; 4]);
                }
            }
        }
        // The cap's place follows the arrow sprite's height (module note); without the arrow there is no cap.
        if let (Some(s), Some(a)) = (&cap_sheet, &arrow_sheet) {
            let p = at(l.cap_origin(rows, a.h as f32, s.h as f32));
            let (fw, fh) = s.frame_size(0);
            ui.image_in(s, 0, Rect::new(p[0], p[1], ui.px(fw as f32), ui.px(fh as f32)), [1.; 4]);
        }
        event
    }
}

/// `HUDPanel` origin in pixels.
fn origin(ui: &Ui<'_>, l: &BeltLayout) -> [f32; 2] {
    ui.anchored(l.anchor, l.panel)
}

fn popped_file(hud: &Value, profile: &Profile, key: &str) -> Option<String> {
    jsonc::fields(hud, profile, "Belt")?.get(key)?.as_str().map(str::to_owned)
}

/// The `BeltPopupArrow` sprite (its height places the cap).
fn arrow_file(hud: &Value, profile: &Profile) -> Option<String> {
    jsonc::fields(hud, profile, "BeltPopupArrow")?.get("filename")?.as_str().map(str::to_owned)
}

/// Lists every sprite sheet referenced by the popped belt panel (`poppedRowFilename`,
/// `poppedCapFilename`, `BeltPopupArrow`) so the host can prefetch them off the main thread.
pub fn sheet_files(assets: &crate::assets::Assets) -> Vec<String> {
    let hud = assets.layout(HUD_PANEL);
    let profile = &assets.profile;
    let mut out: Vec<String> = [
        popped_file(&hud, profile, "poppedRowFilename"),
        popped_file(&hud, profile, "poppedCapFilename"),
        arrow_file(&hud, profile),
    ]
    .into_iter()
    .flatten()
    .filter(|f| !f.is_empty())
    .collect();
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod classic_tests {
    use super::*;
    use crate::assets::{Assets, Sheet};
    use crate::draw::Tex;
    use crate::playtest_hud::{Icon, LowerHud, Panel, draw_lower};
    use crate::text::Fonts;
    use crate::ui::{Input, UiState};
    use serde_json::json;

    fn classic_belt_assets() -> Assets {
        let hd_profile = Profile::from_value(json!({ "ItemCellSize": { "x": 98, "y": 98 } }));
        let mut assets = Assets::synthetic(hd_profile, vec![crate::search_list::test_support::box_font()], Default::default());
        assets.profile_sd = Profile::from_value(json!({ "ItemCellSize": { "x": 29, "y": 29 } }));
        assets.insert_layout(
            HUD_PANEL,
            json!({
                "name": "HUDPanel",
                "fields": { "anchor": { "x": 0.5, "y": 1 }, "rect": { "x": -1454, "y": -412 } },
                "children": [
                    {
                        "name": "Belt",
                        "fields": {
                            "rect": { "x": 1704, "y": 278 },
                            "cellOffsetInRow": { "x": 12, "y": 6 },
                            "itemOffsetInCell": { "x": 1, "y": 1 },
                            "cellPadding": { "x": 27, "y": 15 },
                            "cellSize": "$ItemCellSize"
                        }
                    },
                    { "name": "BeltPopupArrow", "fields": { "rect": { "x": 1695, "y": 253 } } }
                ]
            }),
        );
        assets.insert_layout(
            Panel::HUD_PANEL_CLASSIC,
            json!({
                "type": "SDHeadsUpPanel",
                "name": "HUDPanel",
                "fields": { "anchor": { "x": 0.5, "y": 1 }, "rect": { "y": -104, "height": 104 } },
                "children": [{
                    "type": "Widget",
                    "name": "Middle",
                    "fields": { "rect": { "width": 310, "height": 104 } },
                    "children": [{
                        "type": "BeltWidget",
                        "name": "Belt",
                        "fields": {
                            "rect": { "x": 176, "y": 63 },
                            "poppedRowFilename": "PANEL/ctrlpnl_popbelt",
                            "cellOffsetInRow": { "x": 1, "y": 2 },
                            "itemOffsetInCell": { "x": 1, "y": 1 },
                            "cellPadding": { "x": 2, "y": 3 },
                            "cellSize": "$ItemCellSize"
                        }
                    }]
                }]
            }),
        );
        let classic = UiMode::classic(Rect::new(0., 0., 800., 600.), [800., 600.]);
        assets.insert_sheet_for(classic, "PANEL/ctrlpnl_popbelt", Sheet::solid("ctrlpnl_popbelt", 124, 32, 1, [90, 90, 90, 255]));
        assets.insert_sheet_for(classic, "data/global/items/invhp1", Sheet::solid("invhp1", 28, 28, 1, [220, 40, 40, 255]));
        assets
    }

    #[test]
    fn classic_belt_cell_rects_match_lower_hud_across_4x3_and_16x9_modes() {
        let assets = classic_belt_assets();
        let mut fonts = Fonts::new(&assets).unwrap();
        let hd_layout = BeltLayout::cached_from_assets(&assets).expect("cached HD belt layout");
        let input = Input { cursor: [-1., -1.], ..Default::default() };

        let cases = [
            ([800u32, 600], [800.0f32, 600.], 800.0f32, 0.0f32, 496.0f32),
            ([1066, 600], [1066., 600.], 800., 133., 496.),
            ([640, 480], [640., 480.], 640., 0., 376.),
            ([853, 480], [853., 480.], 640., 106.5, 376.),
        ];

        for ([w, h], ref_size, bar_w, bar_x, bar_y) in cases {
            let mode = UiMode::classic(Rect::new(0., 0., w as f32, h as f32), ref_size);
            let middle_x = (bar_w - 310.) * 0.5;
            let mut st = UiState::default();
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, w, h).with_mode(mode);

            let classic_layout = BeltLayout::for_ui(&ui).expect("classic belt layout");
            assert_eq!(classic_layout.row_pitch(), 32.);

            for col in 0..COLUMNS {
                let want = Rect::new(bar_x + middle_x + 177. + f32::from(col) * 31., bar_y + 65., 29., 29.);
                assert_eq!(classic_layout.cell_rect(&ui, col), want, "{w}x{h} col {col}");
                // HD-cached BeltLayout::cell_rect resolves classic geometry in Classic mode.
                assert_eq!(hd_layout.cell_rect(&ui, col), want, "{w}x{h} HD->classic col {col}");
            }

            // Popped rows 1..3 stack cleanly upward by row_pitch = 32 classic px.
            for row in 1..4u8 {
                let slot = row * COLUMNS;
                let cell = hd_layout.cell_rect(&ui, slot);
                let base = hd_layout.cell_rect(&ui, 0);
                assert_eq!(cell, Rect::new(base.x, base.y - f32::from(row) * 32., 29., 29.), "{w}x{h} row {row}");
            }

            // Rendered bottom-row belt items in draw_lower match BeltLayout::cell_rect exactly.
            let icon = Some(Icon { sheet: "data/global/items/invhp1.dc6", frame: 0 });
            let lower = LowerHud { belt: [icon; 4], ..Default::default() };
            let _ = draw_lower(&mut ui, &lower);
            let (list, _, _) = ui.finish();
            let item_quads: Vec<_> = list
                .quads
                .iter()
                .filter(|q| matches!(&q.tex, Tex::Sheet(s) if s.name == "invhp1"))
                .collect();
            assert_eq!(item_quads.len(), 4, "{w}x{h}");
            let mut st2 = UiState::default();
            let ui2 = Ui::new(&assets, &mut fonts, &input, &mut st2, w, h).with_mode(mode);
            for col in 0..COLUMNS {
                let cell = hd_layout.cell_rect(&ui2, col);
                let dst = item_quads[usize::from(col)].dst;
                assert_eq!(dst, [cell.x + 1., cell.y + 1., 28., 28.], "{w}x{h} lower HUD item col {col}");
            }
        }
    }

    #[test]
    fn classic_popped_belt_draws_bounds_and_hit_tests_in_1066x600_and_853x480() {
        let assets = classic_belt_assets();
        let mut fonts = Fonts::new(&assets).unwrap();
        let items = [
            BeltItem { id: 10, slot: 4, icon: Some("data/global/items/invhp1.dc6"), label: "Potion" },
            BeltItem { id: 11, slot: 15, icon: Some("data/global/items/invhp1.dc6"), label: "Potion" },
        ];
        let state = BeltState { boxes: Some(16), items: &items };

        for ([w, h], ref_size) in [([1066u32, 600], [1066.0f32, 600.]), ([853, 480], [853., 480.])] {
            let mode = UiMode::classic(Rect::new(0., 0., w as f32, h as f32), ref_size);
            let mut panel = BeltPanel { open: true };
            let idle = Input { cursor: [-1., -1.], ..Default::default() };
            let mut st = UiState::default();
            let mut ui = Ui::new(&assets, &mut fonts, &idle, &mut st, w, h).with_mode(mode);

            let layout = BeltLayout::for_ui(&ui).expect("classic belt layout");
            let bounds = panel.bounds(&ui, &state).expect("classic popped belt bounds");
            let slot4 = layout.cell_rect(&ui, 4);
            let slot15 = layout.cell_rect(&ui, 15);
            assert!(bounds.contains(slot4.center()), "{w}x{h}: bounds {bounds:?} must contain slot 4 {slot4:?}");
            assert!(bounds.contains(slot15.center()), "{w}x{h}: bounds {bounds:?} must contain slot 15 {slot15:?}");
            assert!(!bounds.contains([20., h as f32 - 30.]), "left wing must stay outside popped belt bounds");
            assert!(!bounds.contains([w as f32 - 20., h as f32 - 30.]), "right wing must stay outside popped belt bounds");

            assert_eq!(panel.draw(&mut ui, &state), None);
            let (list, _, _) = ui.finish();
            assert_eq!(list.quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(s) if s.name == "ctrlpnl_popbelt")).count(), 3);
            assert_eq!(list.quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(s) if s.name == "invhp1")).count(), 2);

            let click_at = slot15.center();
            let mut cs = UiState::default();
            let press = Input { cursor: click_at, down: true, pressed: true, ..Default::default() };
            let mut ui_p = Ui::new(&assets, &mut fonts, &press, &mut cs, w, h).with_mode(mode);
            assert_eq!(panel.draw(&mut ui_p, &state), None);
            drop(ui_p);
            let release = Input { cursor: click_at, released: true, ..Default::default() };
            let mut ui_r = Ui::new(&assets, &mut fonts, &release, &mut cs, w, h).with_mode(mode);
            assert_eq!(panel.draw(&mut ui_r, &state), Some(BeltEvent::Cell { slot: 15, item_id: Some(11) }));
            drop(ui_r);
        }
    }
}
