//! The player inventory panel (Classic and Expansion) drawn from the installed HD layouts, and the move requests
//! it sends. Shared by the offline host and the live client; the product owns every item mutation.
//!
//! - Layout, sprites, styles and messages: [`crate::inventory_layout`] (SOURCE `playerinventory*layouthd.json`,
//!   `_profilehd.json`). The panel sits at `RightPanelAnchor` + `RightPanelRect` like the other right side panels.
//! - Item pictures: the caller passes each item's HD inventory sprite (`Item::icon`, a layout sprite name; convert a
//!   storage path with [`icon_sheet`]). The live client takes it from the d2r-assets item catalog (packet item code
//!   -> `data/hd/global/ui/items/<weapon|armor|misc>/<items.json asset>.sprite`). Sizes: `Item::size` in cells
//!   (`invwidth` x `invheight`); one cell is `$ItemCellSize` (98 x 98 layout units), and the installed HD item
//!   sprites are 98 px per cell (STATIC, e.g. dirk 98 x 196 for 1 x 2, circlet 196 x 196 for 2 x 2), so a picture is
//!   drawn at its native size.
//! - Mutations stay server-owned: a click never moves an item here. Picking an item selects it; the next valid click
//!   returns a [`MoveRequest`] ([`PanelEvent::Move`]); the product validates it and publishes the new inventory, and
//!   a selection that no longer matches the published data is dropped. The close button closes the panel (local UI
//!   state) and reports [`PanelEvent::Close`]; the gold button and the weapon swap tabs only report events.
//! - HYPOTHESIS: an equipped item is centred in its slot rect (the classic client centres equipped pictures in the
//!   body location box); a bag item fills its footprint from the top-left cell.
//! - HYPOTHESIS: a slot's `backgroundFilename` (paperdoll silhouette) shows only while the slot is empty.
//! - HYPOTHESIS: the selected item is the item on the cursor: it is drawn centred on the cursor and not at its
//!   published place (presentation only; the published data is unchanged). A bag click places it at the footprint
//!   centred on the cursor, kept inside the grid (the classic placement rule). With nothing carried a click on an
//!   item picks it. While an item is carried a click only requests a move: to a bag footprint that fits (the other
//!   items, not the carried one, must leave it free), to a bag footprint over exactly one other item (place or swap:
//!   the host picks the carried item up and sends 0x1F, so the other item comes to the server's cursor), to a free
//!   equipment slot or to an occupied one (items: the host swaps with 0x1D and the old item comes to the server's
//!   cursor, the original's swap); otherwise nothing changes and the item stays on the cursor. SOURCE D2MOO 2eef3a65 `ItemMode.cpp`
//!   `ITEMMODE_SwapCursorAndStoredItem` (the stored item goes to the cursor, the cursor item to the cell; a failed
//!   place aborts the client, so the host checks the fit without the swapped item). That the classic client swaps on
//!   exactly one overlapped item is the public play rule; D2R parity is a HYPOTHESIS.
//! - Placement feedback ([`InventoryPanel::placement`], [`InventoryPanel::placement_feedback`]): while an item is
//!   carried (local carry or server cursor item) every drawn frame records the target under the pointer (the bag
//!   footprint centred on the pointer, the carry rule, or the hovered body location), its screen area and a
//!   geometric [`Verdict`]. A local carry uses it to request a move (`activate`), and clicking its source cancels
//!   the selection. A server cursor click asks the host to recheck the target using its planner
//!   (`LiveItems::plan_place_cursor`): bag = known size, inside the bag, no other item overlapped, a swap (0x1F)
//!   over exactly one; body location 1..=10 = accepted when empty, a swap (0x1D) when occupied. A local carry over
//!   exactly one bag item is a swap too. The panel only sees drawn items. The host also checks unknown bag
//!   footprints and equipment requirements before sending. UNRESOLVED imagery: the installed grid widget
//!   (`playerinventory*layouthd.json`: rect, cellCount, `$ItemCellSize`, gemSocketFilename, the Chronicle flourish),
//!   the slot widgets (rect, cellSize, location, gemSocketFilename, backgroundFilename), `_profilehd.json` (only
//!   `ItemCellSize` and font colours) and the `data/hd/global/ui/panel/inventory/` sprites (backgrounds, buttons,
//!   paperdoll silhouettes, tabs) hold no highlight sprite, colour or tint (STATIC: none of the 205 installed
//!   `data/global/ui/layouts` files, PC or controller, names a cell highlight; the only `highlight` entries are text
//!   backgrounds), and no public original screenshot found gives an authoritative value. So nothing is drawn unless a host sets an approved [`FeedbackStyle`]
//!   ([`InventoryPanel::set_feedback_style`], default none); its draw order (over the bag items and slots, under the
//!   carried picture) is a HYPOTHESIS.
//! - Socket pictures ([`draw_socket_area`], the one drawer of every panel whose original widget has a
//!   `gemSocketFilename`: this panel's grid and head, torso and arm slots ([`InventoryPanel::draw_sockets`]), the
//!   stash grid, the shop grid and the hireling's head, torso and arm slots; each panel gives its [`SocketArea`]).
//!   The host draws these over the hovered item. Both empty sockets and filled sockets use the original ring
//!   at reduced opacity. A confirmed filler uses its own HD item sprite over the ring. Unknown slots draw
//!   nothing. The retail Short Staff and equipped Crystal Sword corroborate their respective arrangements
//!   from the legacy client, including socket order on the Crystal Sword.
//! - Cell fills ([`CellFills`], [`InventoryPanel::follow_act_palette`]): stored items blue, unusable or broken items
//!   red, the pointed item green while nothing is carried. Retail shows this on the equipped Cracked Sash and
//!   Call to Arms. Other occupied slots use the same interaction and fill rules.
//! - UNRESOLVED, not drawn (no installed value found): item tooltips
//!   (the panel exposes [`InventoryPanel::hovered_item`] for the description box), the gold amount tooltip, the Chronicle
//!   reward flourish, right-click equip.
//! - Right-click use ([`InventoryPanel::draw_with_input`], [`PanelEvent::Use`]): SOURCE D2MOO 2eef3a65 (MIT,
//!   third-party classic 1.14d source; D2R parity is a HYPOTHESIS): the game server's use command 0x20
//!   (`D2GAME_PACKETCALLBACK_Rcv0x20_UseGridItem`, `source/D2Game/src/PLAYER/PlrMsg.cpp`) takes only a stored item
//!   (`IMODE_STORED`) of the player's own inventory, and `ITEMMODE_UseStoredItemAtCoordinates`
//!   (`source/D2Game/src/ITEMS/ItemMode.cpp`) refuses it while an item is on the cursor or the item is not useable
//!   (`ITEMS_CheckIfUseable`, `source/D2Common/src/Items/Items.cpp`: the item table row's `useable` column, the
//!   installed weapons / armor / misc.txt column of that name). So the panel reports a use only for a bag item, with
//!   nothing selected (carried), and only when the caller's `usable` says the row is useable; equipped items are not
//!   used. The panel never changes the item; the product sends the use command and publishes the result.
//!   HYPOTHESIS: the press edge of the right button triggers it (the shared ui `Input` has no right button, so the
//!   host passes its native right-button press in [`PanelInput`]).
//! - Drop gold: the gold button reports [`PanelEvent::DropGold`]; the host opens [`gold_drop::GoldDropDialog`]
//!   locally (sources in that module) and sets [`InventoryPanel::block_input`] while it is open.
//! - Shift + left click on a bag item ([`InventoryPanel::set_shift`], [`InventoryPanel::take_to_belt`]): the item's
//!   move into the belt instead of a pick. SOURCE D2MOO 2eef3a65: the server command 0x63
//!   (`D2GAME_PACKETCALLBACK_Rcv0x63_ShiftLeftClickItemToBelt`, `source/D2Game/src/PLAYER/PlrMsg.cpp`) takes a stored
//!   item of the inventory page and chooses the belt slot itself; public documentation (D2R control guides, the
//!   handler name) gives Shift + left click in the inventory as its input. The panel only reports the item with
//!   nothing carried; the product's belt guard checks beltable, 1 x 1, the page and the cursor. It is reported apart
//!   from [`PanelEvent`] so the hosts' exhaustive event matches keep compiling. UNRESOLVED: whether the original
//!   picks a non-beltable item up normally on Shift + click (here nothing is picked; the guard refuses the request).
//! - Send to stash ([`InventoryPanel::take_send_to_stash`], reported apart from [`PanelEvent`]): Ctrl + right-click or the button, only while available and the stash is open.
//! - Server cursor item ([`InventoryPanel::set_server_cursor`], drawn by [`cursor_item`]): the server keeps one cursor
//!   item, so while it holds one the panel drops its local carry and picks nothing (no second picture at the pointer;
//!   sources in [`cursor_item`]). A click on a bag cell or a body location then asks the host to place that item
//!   there ([`InventoryPanel::take_cursor_place`], once): a bag target is the footprint centred on the pointer, the
//!   carry rule, when the item's size is known. The panel moves nothing and checks nothing else; the host plans and
//!   guards the request and the item moves only with the server's answer. Shift + click asks for no belt move then.
//!   It is reported apart from [`PanelEvent`] so the hosts' exhaustive event matches keep compiling.

use crate::inventory_layout::{PanelTransform, ScreenGrid};

pub mod cursor_item;
pub mod gold_drop;

use crate::draw::Rect;
pub use crate::inventory_layout::GridDims;
use crate::inventory_layout::{ButtonLayout, ImageLayout, SwapTabLayout, TextLayout};
use crate::jsonc::LRect;
use crate::ui::{Frames, Ui, id};

pub use crate::inventory_layout::{InventoryLayout, Variant, body_loc};

impl InventoryLayout {
    /// Lists every sprite sheet referenced by the inventory panel layout (background, hinge,
    /// buttons, socket ring, paperdoll silhouettes, and weapon-swap tabs) so the host can
    /// prefetch them off the main thread (`Assets::prefetch_sheets`).
    pub fn sheet_files(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        if let Some(bg) = &self.background {
            out.push(bg.sheet());
        }
        if let Some(hinge) = &self.hinge {
            out.push(&hinge.sheet);
        }
        for btn in [&self.gold_button, &self.send_stash_button, &self.inv_tabs_button, &self.close].into_iter().flatten() {
            out.push(&btn.sheet);
        }
        if let Some(gem) = &self.grid.gem_socket {
            out.push(gem);
        }
        for slot in &self.slots {
            if let Some(bg) = &slot.background {
                out.push(bg);
            }
            if let Some(gem) = &slot.gem_socket {
                out.push(gem);
            }
        }
        if let Some(swap) = &self.swap {
            for tab in &swap.tabs {
                if let Some(img) = &tab.set_one {
                    out.push(&img.sheet);
                }
                out.push(&tab.set_two.sheet);
            }
        }
        out.retain(|f| !f.is_empty());
        out.sort_unstable();
        out.dedup();
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Location {
    Bag { column: u8, row: u8 },
    /// `bodylocs.txt` row ([`body_loc`])
    Equipment(u8),
}

#[derive(Clone, Copy, Debug)]
pub struct Item<'a> {
    /// the server's unit id
    pub id: u32,
    /// display name (drawn only when the picture is unavailable, as a visible gap)
    pub label: &'a str,
    /// footprint in cells (`invwidth`, `invheight`)
    pub size: [u8; 2],
    pub location: Location,
    /// HD inventory sprite as a layout sprite name (`items\weapon\axe\hand_axe`); `None` = unresolved picture
    pub icon: Option<&'a str>,
}

#[derive(Clone, Copy, Debug)]
pub struct EquipmentSlot<'a> {
    /// `bodylocs.txt` row ([`body_loc`])
    pub id: u8,
    pub label: &'a str,
}

/// The ten body locations of the player inventory panel (the slots of both installed layouts).
pub const BODY_SLOTS: [EquipmentSlot<'static>; 10] = [
    EquipmentSlot { id: body_loc::HEAD, label: "head" },
    EquipmentSlot { id: body_loc::NECK, label: "neck" },
    EquipmentSlot { id: body_loc::TORSO, label: "tors" },
    EquipmentSlot { id: body_loc::RIGHT_ARM, label: "rarm" },
    EquipmentSlot { id: body_loc::LEFT_ARM, label: "larm" },
    EquipmentSlot { id: body_loc::RIGHT_RING, label: "rrin" },
    EquipmentSlot { id: body_loc::LEFT_RING, label: "lrin" },
    EquipmentSlot { id: body_loc::BELT, label: "belt" },
    EquipmentSlot { id: body_loc::FEET, label: "feet" },
    EquipmentSlot { id: body_loc::GLOVES, label: "glov" },
];

pub struct Inventory<'a> {
    /// Columns and rows of the served bag (10 x 4 vanilla, 10 x 6 extended); authoritative over the art grid.
    pub size: [u8; 2],
    pub equipment: &'a [EquipmentSlot<'a>],
    pub items: &'a [Item<'a>],
}

impl Inventory<'_> {
    /// [`Self::size`] as [`GridDims`].
    pub fn dims(&self) -> GridDims {
        self.size.into()
    }

    fn item_at(&self, target: Location) -> Option<&Item<'_>> {
        self.items
            .iter()
            .find(|item| match (item.location, target) {
                (Location::Bag { column, row }, Location::Bag { column: x, row: y }) => {
                    let bounds = bag_rect(column, row, item.size);
                    bounds.contains([f32::from(x), f32::from(y)])
                }
                (Location::Equipment(a), Location::Equipment(b)) => a == b,
                _ => false,
            })
    }

    fn has_location(&self, target: Location) -> bool {
        match target {
            Location::Bag { column, row } => column < self.size[0] && row < self.size[1],
            Location::Equipment(id) => self.equipment.iter().any(|slot| slot.id == id),
        }
    }

    fn fits(&self, item: &Item<'_>, target: Location) -> bool {
        let Location::Bag { column, row } = target else {
            return true;
        };
        if item.size.contains(&0) {
            return false;
        }
        let bounds = bag_rect(column, row, item.size);
        if bounds.right() > f32::from(self.size[0]) || bounds.bottom() > f32::from(self.size[1]) {
            return false;
        }
        self.items
            .iter()
            .filter(|other| other.id != item.id)
            .all(|other| {
                let Location::Bag { column, row } = other.location else {
                    return true;
                };
                let overlap = bounds.intersect(&bag_rect(column, row, other.size));
                overlap.w == 0. || overlap.h == 0.
            })
    }
}

fn bag_rect(column: u8, row: u8, size: [u8; 2]) -> Rect {
    Rect::new(column.into(), row.into(), size[0].into(), size[1].into())
}

/// The server's confirmed cursor item as the panel needs it ([`InventoryPanel::set_server_cursor`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServerCursor {
    /// server unit id
    pub id: u32,
    /// cells; `None` = unknown (a bag click then names the clicked cell)
    pub size: Option<[u8; 2]>,
}

/// items: a change of the local carry made by a click ([`InventoryPanel::take_carry`], once), for the host's
/// item sounds. Nothing is sent for either: the pick is the local selection (module note).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Carry {
    /// the click picked this item
    Picked(u32),
    /// the click on the carried item's own place put it back
    PutBack(u32),
}

/// A click that asks the host to place the server's cursor item ([`InventoryPanel::take_cursor_place`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorPlace {
    /// the cursor item id the panel was given
    pub item_id: u32,
    /// the bag cell (footprint top-left) or body location
    pub to: Location,
}

/// What a click on a target would do with the carried item (module note: the click's own rule).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// a move or place is requested: a free bag footprint, an empty body location (or the carried item's own place)
    Accepted,
    /// an occupied body location or a bag footprint over exactly one other item (either carry): the host asks the
    /// server to swap (0x1D / 0x1F); the other item comes to the server's cursor and stays there
    Swap,
    /// nothing is requested (local carry) or the host refuses it (server cursor item): overlap, outside the bag,
    /// an unknown size, a body location the panel does not have
    Rejected,
}

/// The carried item's target under the pointer in the last drawn frame ([`InventoryPanel::placement_feedback`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacementFeedback {
    /// the carried item (local selection or server cursor item)
    pub item_id: u32,
    /// the bag footprint's top-left cell or the body location a click there names
    pub to: Location,
    /// screen rect of that footprint or slot
    pub area: Rect,
    pub verdict: Verdict,
}

/// Fill colours of the placement feedback (module note). No default exists: the values must come from an approved
/// source; without a style nothing is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FeedbackStyle {
    pub accepted: [f32; 4],
    pub swap: [f32; 4],
    pub rejected: [f32; 4],
}

impl FeedbackStyle {
    /// The fill of `verdict`.
    pub fn color(&self, verdict: Verdict) -> [f32; 4] {
        match verdict {
            Verdict::Accepted => self.accepted,
            Verdict::Swap => self.swap,
            Verdict::Rejected => self.rejected,
        }
    }
}

/// Item grid fills use the first 256 four-byte records in `data/global/palette/act%d/pal.pl2`.
/// Choose the nearest entry by squared RGB distance, taking the earlier entry on a tie. Draw it
/// behind the item at alpha 63/255. Use `[0, 128, 0]` for hover and accepted placements,
/// `[128, 128, 0]` for swaps and `[128, 0, 0]` for refused placements and unusable items.
/// HYPOTHESIS: stored items target `[0, 0, 128]`. Act I entry 234 `[24, 0, 104]` at 63/255 matches the blue
/// MEASURED over black (9, 2, 28) in retail screenshots of 2026-12-11 (wiki `UI/Item tooltips`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellFills {
    pub hover: [f32; 4],
    pub swap: [f32; 4],
    pub unusable: [f32; 4],
    pub stored: [f32; 4],
}

impl CellFills {
    pub fn from_palette(palette: &[u8]) -> Option<Self> {
        let entries = palette.get(..256 * 4)?.chunks_exact(4);
        let closest = |target: [i32; 3]| {
            let rgb = entries
                .clone()
                .min_by_key(|rgb| target.iter().zip(*rgb).map(|(&value, &channel)| (value - i32::from(channel)).pow(2)).sum::<i32>())
                .unwrap();
            [f32::from(rgb[0]) / 255., f32::from(rgb[1]) / 255., f32::from(rgb[2]) / 255., 63. / 255.]
        };
        Some(CellFills { hover: closest([0, 128, 0]), swap: closest([128, 128, 0]), unusable: closest([128, 0, 0]), stored: closest([0, 0, 128]) })
    }

    /// The installed palette of the zero-based `act`.
    pub fn of_act(assets: &crate::assets::Assets, act: u8) -> Option<Self> {
        let bytes = assets.read_game_file(&format!("data/global/palette/act{}/pal.pl2", act + 1)).ok()?;
        Self::from_palette(&bytes)
    }

    /// The placement feedback colours of the same palette.
    pub fn feedback(&self) -> FeedbackStyle {
        FeedbackStyle { accepted: self.hover, swap: self.swap, rejected: self.unusable }
    }
}

/// The bag cell under `cursor` (`first` = the screen rect of cell 0, 0), inside `cells`.
#[cfg(test)]
pub(crate) fn cell_under(cursor: [f32; 2], first: Rect, cells: [u8; 2]) -> Option<(u8, u8)> {
    let (fx, fy) = ((cursor[0] - first.x) / first.w.max(1e-3), (cursor[1] - first.y) / first.h.max(1e-3));
    (fx >= 0. && fy >= 0. && fx < f32::from(cells[0]) && fy < f32::from(cells[1])).then(|| (fx as u8, fy as u8))
}

/// The top-left cell of the footprint of `size` centred on `cursor`, kept inside `cells` (module note: the carry
/// rule; `first` = the screen rect of cell 0, 0).
pub(crate) fn centred_footprint(cursor: [f32; 2], first: Rect, size: [u8; 2], cells: [u8; 2]) -> (u8, u8) {
    let place = |cursor: f32, start: f32, cell: f32, size: u8, count: u8| -> u8 {
        let first = ((cursor - start) / cell.max(1e-3) - f32::from(size) * 0.5 + 0.5).floor();
        first.clamp(0., f32::from(count.saturating_sub(size))) as u8
    };
    (place(cursor[0], first.x, first.w, size[0], cells[0]), place(cursor[1], first.y, first.h, size[1], cells[1]))
}

/// Centre a footprint from the cell we actually hit. An even-sized item crosses to its next target at the
/// midpoint of that cell. Using the hit cell keeps odd-sized items on the correct side of a pixel-space seam.
pub(crate) fn footprint_from_hit(
    cursor: [f32; 2], hit: (u8, u8), area: Rect, size: [u8; 2], cells: [u8; 2],
) -> (u8, u8) {
    let centre = area.center();
    let start = |cell: u8, pointer: f32, midpoint: f32, size: u8, count: u8| {
        let next = u8::from(size > 0 && size % 2 == 0 && pointer >= midpoint);
        cell.saturating_sub(size / 2 - next).min(count.saturating_sub(size))
    };
    (start(hit.0, cursor[0], centre[0], size[0], cells[0]), start(hit.1, cursor[1], centre[1], size[1], cells[1]))
}

/// Scales both edges to keep adjacent cell hit regions aligned at fractional window scales.
#[cfg(test)]
pub(crate) fn grid_screen_rect(origin: [f32; 2], scale: f32, area: LRect) -> Rect {
    let x = origin[0] + area.x * scale;
    let y = origin[1] + area.y * scale;
    let right = origin[0] + (area.x + area.w) * scale;
    let bottom = origin[1] + (area.y + area.h) * scale;
    Rect::new(x, y, right - x, bottom - y)
}

/// The product validates the request and publishes the resulting inventory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveRequest {
    pub item_id: u32,
    pub from: Location,
    pub to: Location,
}

/// Weapon set of the Expansion swap tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeaponSet {
    One,
    Two,
}

/// What a panel frame asks the product to do. Nothing here has changed any item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelEvent {
    Move(MoveRequest),
    /// `PlayerInventoryPanelMessage:Close` (the panel is already closed locally)
    Close,
    /// `PlayerInventoryPanelMessage:DropGold` (the product opens its gold drop dialog)
    DropGold,
    /// A swap tab half was clicked. The half is reported for tests and traces only: the product swaps on a click
    /// on either half, whichever set is active (tabs, user report of retail).
    SelectWeaponSet(WeaponSet),
    /// Right-click use of a stored item (module note). Separate from placement: no move is implied.
    Use(UseRequest),
}

/// Use of one stored item (the product sends the game's use command for `item_id`; the server validates).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UseRequest {
    /// the server's unit id
    pub item_id: u32,
    /// the item's published place (always a bag cell)
    pub from: Location,
}

/// A request to move one stored bag item into the stash (the host builds the command; the server validates).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SendToStash {
    /// the server's unit id
    pub item: u32,
    /// the stash tab (index of the stash tabs bar) the host set with [`InventoryPanel::set_send_to_stash_tab`]
    pub tab: usize,
}

/// The tab of a [`SendToStash`] while the host has set none: the first stash tab.
pub const DEFAULT_SEND_TAB: usize = 0;

/// Picture of the send button (the stash page arrow: frames normal 0 / hovered 1 / pressed 2 / disabled 3).
pub const SEND_BUTTON_SHEET: &str = "PANEL\\Stash\\Stash_RightArrow";

/// Gap (layout units) between the gold amount and the send button.
const SEND_BUTTON_GAP: f32 = 12.;

/// This frame's native input that the shared ui [`crate::ui::Input`] does not carry.
#[derive(Clone, Copy)]
pub struct PanelInput<'a> {
    /// the right mouse button went down this frame
    pub secondary_pressed: bool,
    /// the item table row's `useable` for a server item id (SOURCE column, module note); false = never used
    pub usable: &'a dyn Fn(u32) -> bool,
}

impl PanelInput<'_> {
    /// No right button this frame (what [`InventoryPanel::draw`] passes).
    pub const NONE: PanelInput<'static> = PanelInput { secondary_pressed: false, usable: &never_usable };
}

fn never_usable(_: u32) -> bool {
    false
}

/// One frame's published state.
pub struct PanelFrame<'a> {
    pub inventory: &'a Inventory<'a>,
    /// gold carried; `None` = not known, nothing is drawn
    pub gold: Option<u32>,
    /// active weapon set (Expansion); `None` = not known, no tab is drawn active
    pub weapon_set: Option<WeaponSet>,
}

/// Layout sprite name of an installed HD item sprite path (`data/hd/global/ui/items/x/y.sprite` -> `items/x/y`);
/// `None` for any other path.
pub fn icon_sheet(path: &str) -> Option<&str> {
    path.strip_prefix("data/hd/global/ui/")?.strip_suffix(".sprite").filter(|s| s.starts_with("items/"))
}

pub fn icon_sheet_for(mode: crate::assets::UiMode, path: &str) -> Option<&str> {
    match mode {
        crate::assets::UiMode::Hd => icon_sheet(path),
        crate::assets::UiMode::Classic { .. } => {
            path.starts_with("data/global/items/").then(|| path.strip_suffix(".dc6")).flatten()
        }
    }
}

/// Default ethereal item icon alpha matching `globaldatahd.json` `etherealIconTransparency`.
pub const DEFAULT_ETHEREAL_ICON_ALPHA: f32 = 0.5;

/// Point size and bottom-right inset (layout units) of an item icon's stack/quantity badge.
pub const QUANTITY_POINTS: f32 = 26.;
pub const QUANTITY_INSET: [f32; 2] = [2., -1.];

/// Reads `etherealIconTransparency` from `globaldatahd.json` (defaults to `0.5`, clamped to `0.0..=1.0`).
pub fn ethereal_icon_alpha(assets: &crate::assets::Assets) -> f32 {
    let global = assets.layout("globaldatahd.json");
    let raw = global
        .get("fields")
        .and_then(|f| f.get("etherealIconTransparency"))
        .and_then(|v| crate::jsonc::num(Some(&assets.profile.resolve(v))));
    raw.filter(|v| v.is_finite()).map_or(DEFAULT_ETHEREAL_ICON_ALPHA, |v| v.clamp(0.0, 1.0))
}

/// Per-item icon presentation overlays (ethereal translucency and stack/tome/key quantity badge).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ItemVisual {
    pub ethereal: bool,
    pub quantity: Option<u32>,
}

/// Map from server item unit id to its icon presentation state.
pub type ItemVisuals = std::collections::HashMap<u32, ItemVisual>;

/// The panel's screen rect for `layout` (for world click routing; the panel's click catcher covers it).
pub fn panel_rect(ui: &Ui<'_>, layout: &InventoryLayout) -> Rect {
    layout.transform_for_ui(ui).bounds(layout.rect, layout.click_catcher)
}

/// [`panel_rect`] for a served bag of `dims`: the rect also covers the rows and columns beyond the installed art.
pub fn panel_rect_for(ui: &Ui<'_>, layout: &InventoryLayout, dims: GridDims) -> Rect {
    layout.bounds_for_in_mode(ui.mode, [ui.w, ui.h], dims)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemPressCarry {
    Empty,
    Local { id: u32, from: Location, size: [u8; 2] },
    Server(ServerCursor),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct EquipmentPress {
    slot: u8,
    item_id: Option<u32>,
    weapon_set: Option<WeaponSet>,
}

#[derive(Clone, Copy)]
struct ItemPress {
    carry: ItemPressCarry,
    equipment: Option<EquipmentPress>,
}

#[derive(Default)]
pub struct InventoryPanel {
    open: bool,
    selected: Option<(u32, Location)>,
    hovered: Option<u32>,
    /// a modal over the panel (the drop gold dialog) takes the input; the panel is still drawn
    blocked: bool,
    /// Shift is held (host modifier state): a left click on a bag item asks for its move into the belt
    shift: bool,
    /// the Shift + left click request of the last drawn frame, until the host takes it
    to_belt: Option<u32>,
    /// Ctrl is held (host modifier state): a right-click on a bag item asks for its move into the stash
    ctrl: bool,
    /// the host's stash-send feature is available
    send_available: bool,
    /// the stash panel is open
    stash_open: bool,
    /// the stash tab a [`SendToStash`] names; `None` = [`DEFAULT_SEND_TAB`]
    send_tab: Option<usize>,
    /// the send request of the last drawn frame, until the host takes it
    send_to_stash: Option<SendToStash>,
    /// bulk send request queued by clicking the Send-to-Stash button with nothing carried
    send_all_to_stash: bool,
    /// the server's confirmed cursor item (module note): no local carry while it exists
    server_cursor: Option<ServerCursor>,
    /// the click that asked to place the server cursor item, until the host takes it
    cursor_place: Option<CursorPlace>,
    /// items: the last click's change of the local carry, until the host takes it
    carry: Option<Carry>,
    /// The carry and equipped item at the start of a left press.
    item_press: Option<ItemPress>,
    /// the carried item's target under the pointer in the last drawn frame (module note)
    feedback: Option<PlacementFeedback>,
    /// approved feedback colours; `None` = UNRESOLVED imagery, nothing drawn (module note)
    feedback_style: Option<FeedbackStyle>,
    /// The weapon swap tab focus rect under the pointer in the last drawn frame
    swap_hover: Option<Rect>,
    /// Equipment slots (bitmask by `body_loc`) drawn with the retail
    /// dark-red unusable backdrop (e.g. bow + empty/lifted quiver slot).
    red_slots: u16,
    /// Item IDs (bag or paperdoll) drawn with the retail
    /// dark-red unusable backdrop.
    red_items: Vec<u32>,
    /// Optional ghosted weapon icon (`(body_loc, layout sprite name)`)
    /// drawn in an empty/lifted opposite arm slot over the red backdrop.
    ghost_slot: Option<(u8, String)>,
    /// The act whose palette gives [`InventoryPanel::fills`] (`Some(None)`: unknown act, Act I).
    palette_act: Option<Option<u8>>,
    /// Bag and slot cell fills ([`CellFills`]); `None` draws none.
    fills: Option<CellFills>,
    /// Per-item ethereal translucency and quantity badges for drawn bag, equipped and carried items.
    item_visuals: ItemVisuals,
}

impl InventoryPanel {
    /// Use the original palette of the confirmed zero-based act for the cell fills, read once per act change.
    /// HYPOTHESIS: an unknown act (offline hosts) uses Act I.
    pub fn follow_act_palette(&mut self, assets: &crate::assets::Assets, act: Option<u8>) {
        let act = act.filter(|act| *act < 5);
        if self.palette_act != Some(act) {
            self.palette_act = Some(act);
            self.fills = CellFills::of_act(assets, act.unwrap_or(0));
        }
    }

    /// The cell fills in use.
    pub fn fills(&self) -> Option<CellFills> {
        self.fills
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
        if !open {
            self.selected = None;
            self.hovered = None;
            self.to_belt = None;
            self.send_to_stash = None;
            self.send_all_to_stash = false;
            self.cursor_place = None;
            self.carry = None;
            self.item_press = None;
            self.feedback = None;
        }
    }

    /// The host's Shift state for the next drawn frames (module note: Shift + left click moves a bag item into the
    /// belt).
    pub fn set_shift(&mut self, held: bool) {
        self.shift = held;
    }

    /// The host's Ctrl state for the next drawn frames (module note: Ctrl + right-click sends a bag item to the stash).
    pub fn set_ctrl(&mut self, held: bool) {
        self.ctrl = held;
    }

    /// Whether the host's stash-send feature is available (module note).
    pub fn set_send_to_stash_available(&mut self, available: bool) {
        self.send_available = available;
        self.drop_inactive_send();
    }

    /// Whether the stash panel is open (module note).
    pub fn set_stash_open(&mut self, open: bool) {
        self.stash_open = open;
        self.drop_inactive_send();
    }

    /// The stash tab later requests name; `None` = [`DEFAULT_SEND_TAB`].
    pub fn set_send_to_stash_tab(&mut self, tab: Option<usize>) {
        self.send_tab = tab;
    }

    /// The send button and Ctrl + right-click take effect whenever the stash-send feature is available.
    pub fn send_to_stash_active(&self) -> bool {
        self.send_available
    }

    fn drop_inactive_send(&mut self) {
        if !self.send_to_stash_active() {
            self.send_to_stash = None;
            self.send_all_to_stash = false;
        }
    }

    /// The send request of the last drawn frame, once.
    pub fn take_send_to_stash(&mut self) -> Option<SendToStash> {
        self.send_to_stash.take()
    }

    /// Whether the Send-to-Stash button was clicked with nothing carried on the last drawn frame, once.
    pub fn take_send_all_to_stash(&mut self) -> bool {
        std::mem::take(&mut self.send_all_to_stash)
    }

    /// The request a Ctrl + right-click on `target` makes: an active send, an open panel that takes input, a bag cell
    /// covered by a drawable item and nothing carried. Changes nothing; the host's guard checks the item.
    pub fn send_to_stash(&self, inventory: &Inventory<'_>, target: Location) -> Option<SendToStash> {
        let carrying = self.selection(inventory).is_some() || self.server_cursor.is_some();
        if !self.send_to_stash_active() || !self.open || self.blocked || carrying
            || !matches!(target, Location::Bag { .. }) || !inventory.has_location(target)
        {
            return None;
        }
        let item = inventory.item_at(target)?;
        inventory.fits(item, item.location).then(|| self.send_request(item.id))
    }

    fn send_request(&self, item: u32) -> SendToStash {
        SendToStash { item, tab: self.send_tab.unwrap_or(DEFAULT_SEND_TAB) }
    }

    /// Bitmask of `body_loc` equipment slots to paint with the retail
    /// dark-red unusable backdrop this frame.
    pub fn set_red_slots(&mut self, mask: u16) {
        self.red_slots = mask;
    }

    /// Item IDs (bag grid or paperdoll) to paint with the
    /// retail dark-red unusable backdrop this frame.
    pub fn set_red_items(&mut self, ids: Vec<u32>) {
        self.red_items = ids;
    }

    /// Optional ghosted weapon icon `(body_loc, layout sprite name)` to
    /// paint in an empty/lifted opposite arm slot this frame.
    pub fn set_ghost_slot(&mut self, ghost: Option<(u8, String)>) {
        self.ghost_slot = ghost;
    }

    /// Per-item ethereal alpha and quantity badges for this frame.
    pub fn set_item_visuals(&mut self, visuals: ItemVisuals) {
        self.item_visuals = visuals;
    }

    fn item_visual(&self, id: u32) -> ItemVisual {
        self.item_visuals.get(&id).copied().unwrap_or_default()
    }

    /// The bag item a Shift + left click asked to move into the belt (server unit id), once.
    pub fn take_to_belt(&mut self) -> Option<u32> {
        self.to_belt.take()
    }

    /// The server's confirmed cursor item for the next drawn frames (`None` = an empty server cursor). While it is
    /// some, the local carry is dropped and no item is picked; a click asks to place it (module note).
    pub fn set_server_cursor(&mut self, item: Option<ServerCursor>) {
        if item != self.server_cursor {
            self.item_press = None;
            self.cursor_place = None;
        }
        self.server_cursor = item;
        if item.is_some() {
            self.selected = None;
        }
    }

    /// The click that asked to place the server cursor item (module note), once.
    pub fn take_cursor_place(&mut self) -> Option<CursorPlace> {
        self.cursor_place.take()
    }

    /// items: the last click's change of the local carry (a pick, or a pick put back on its own place), once.
    pub fn take_carry(&mut self) -> Option<Carry> {
        self.carry.take()
    }

    /// The carried item's target under the pointer in the last drawn frame and its verdict (module note); `None`
    /// with nothing carried, the pointer off the grid and the slots, or the input blocked.
    pub fn placement_feedback(&self) -> Option<PlacementFeedback> {
        self.feedback
    }

    /// Colours for drawing the placement feedback; `None` (the default) draws nothing (module note: no installed or
    /// approved value).
    pub fn set_feedback_style(&mut self, style: Option<FeedbackStyle>) {
        self.feedback_style = style;
    }

    /// What a click on `target` would do with the carried item (module note); `None` with nothing carried, a closed
    /// panel or a location the panel does not have. Changes nothing.
    pub fn placement(&self, inventory: &Inventory<'_>, target: Location) -> Option<Verdict> {
        if !self.open || !inventory.has_location(target) {
            return None;
        }
        if let Some(item) = self.selection(inventory) {
            // A carried item never switches the selection to another item: a bag footprint must be free of the other
            // items or cover exactly one (a swap), an equipment slot empty (or holding the carried item itself) or,
            // items (user report zip 19: a ring onto a worn ring must swap), a body location of the panel held by
            // another item: a swap (the host's `LiveItems::plan_move`: 0x1D; the old item stays on the server's cursor,
            // the original's swap).
            return Some(match target {
                Location::Bag { .. } if inventory.fits(item, target) => Verdict::Accepted,
                Location::Bag { column, row } if crate::stash_panel::swap_target(inventory, item.id, item.size, column, row).is_some() => {
                    Verdict::Swap
                }
                Location::Bag { .. } => Verdict::Rejected,
                Location::Equipment(_) if inventory.item_at(target).is_none_or(|other| other.id == item.id) => Verdict::Accepted,
                Location::Equipment(id) if BODY_SLOTS.iter().any(|slot| slot.id == id) => Verdict::Swap,
                Location::Equipment(_) => Verdict::Rejected,
            });
        }
        let cursor = self.server_cursor?;
        // The host's planner (`LiveItems::plan_place_cursor`): a failed 0x18 / 0x1F aborts the client, so a bag place
        // needs the known footprint, free or over exactly one item (0x1F); a body location of the panel is placed
        // (0x1A) or swapped (0x1D).
        Some(match target {
            Location::Bag { column, row } => match cursor.size {
                Some(size) if inventory.fits(&Item { id: cursor.id, label: "", size, location: target, icon: None }, target) => {
                    Verdict::Accepted
                }
                Some(size) if crate::stash_panel::swap_target(inventory, cursor.id, size, column, row).is_some() => Verdict::Swap,
                _ => Verdict::Rejected,
            },
            Location::Equipment(id) if !BODY_SLOTS.iter().any(|slot| slot.id == id) => Verdict::Rejected,
            Location::Equipment(_) if inventory.item_at(target).is_some() => Verdict::Swap,
            Location::Equipment(_) => Verdict::Accepted,
        })
    }

    /// The item a Shift + left click on `target` moves into the belt: an open panel, a bag cell covered by an item and
    /// nothing carried. Changes nothing; the product's belt guard checks the item.
    pub fn to_belt(&self, inventory: &Inventory<'_>, target: Location) -> Option<u32> {
        let carrying = self.selection(inventory).is_some() || self.server_cursor.is_some();
        if !self.open || !matches!(target, Location::Bag { .. }) || !inventory.has_location(target) || carrying {
            return None;
        }
        inventory.item_at(target).map(|item| item.id)
    }

    /// While `blocked` (the host passes `gold_drop::GoldDropDialog::is_open`), the panel draws but takes no clicks,
    /// hover or right-click (HYPOTHESIS: the modal blocks the panel under it).
    pub fn block_input(&mut self, blocked: bool) {
        self.blocked = blocked;
        if blocked {
            self.item_press = None;
        }
    }

    /// Forget the current item press, so its release neither selects nor places anything (the host took the press,
    /// e.g. as the connected client's identify target).
    pub fn forget_press(&mut self) {
        self.item_press = None;
    }

    pub fn clear_local_selection(&mut self) {
        self.selected = None;
    }

    pub fn selected_item(&self, inventory: &Inventory<'_>) -> Option<u32> {
        self.selection(inventory).map(|item| item.id)
    }

    /// The currently locally carried `(item_id, location)` on the inventory panel.
    pub fn selected_location(&self) -> Option<(u32, Location)> {
        self.selected
    }

    /// loadperf Report 70: fast check whether the inventory panel holds any local item selection.
    pub fn has_selection(&self) -> bool {
        self.selected.is_some()
    }

    /// The item under the cursor in the last drawn frame (for the product's item description box).
    pub fn hovered_item(&self) -> Option<u32> {
        self.hovered
    }

    /// The weapon swap tab (`weaponswap_right_arm` / `weaponswap_left_arm` focus) under the pointer in
    /// the last drawn frame, for the host's "Swap Weapons" hover text.
    pub fn hovered_swap_tab(&self) -> Option<Rect> {
        self.swap_hover
    }

    fn tooltip_item<'a>(&self, inventory: &'a Inventory<'_>, item_id: u32) -> Option<&'a Item<'a>> {
        if !self.open || self.blocked || self.hovered != Some(item_id)
            || self.selection(inventory).is_some() || self.server_cursor.is_some()
        {
            return None;
        }
        inventory.items.iter().find(|item| item.id == item_id)
    }

    /// Retail 02: the card sits against the hovered equipment slot, independent of the pointer within it.
    pub fn hovered_equipment_tooltip_anchor(
        &self, ui: &Ui<'_>, layout: &InventoryLayout, inventory: &Inventory<'_>, item_id: u32,
    ) -> Option<Rect> {
        let Location::Equipment(loc) = self.tooltip_item(inventory, item_id)?.location else { return None };
        Some(layout.transform_for_ui(ui).rect(layout.slot(loc)?.rect))
    }

    /// Anchor the bag item's description to the same footprint used by the item draw and socket markers.
    /// The id must be the item hit by the ordinary inventory draw this frame.
    pub fn hovered_bag_tooltip_anchor(
        &self, ui: &Ui<'_>, layout: &InventoryLayout, inventory: &Inventory<'_>, item_id: u32,
    ) -> Option<Rect> {
        let item = self.tooltip_item(inventory, item_id)?;
        let Location::Bag { column, row } = item.location else { return None };
        if !inventory.fits(item, item.location) {
            return None;
        }
        let grid = &layout.grid;
        let cells = inventory.size;
        let bag = ScreenGrid::new(grid, layout.transform_for_ui(ui), cells);
        bag.fits(column, row, item.size).then(|| bag.area(column, row, item.size))
    }

    fn selection<'a>(&self, inventory: &'a Inventory<'_>) -> Option<&'a Item<'a>> {
        let (id, location) = self.selected?;
        inventory
            .items
            .iter()
            .find(|item| item.id == id && item.location == location)
    }

    /// The use request for a right-click on a valid stored footprint, while the panel can take input
    /// and neither the local selection nor the confirmed server cursor holds an item. Changes nothing.
    pub fn use_item(&self, inventory: &Inventory<'_>, target: Location, usable: &dyn Fn(u32) -> bool) -> Option<UseRequest> {
        if !self.open || self.blocked || self.server_cursor.is_some() || self.selection(inventory).is_some()
            || !matches!(target, Location::Bag { .. }) || !inventory.has_location(target)
        {
            return None;
        }
        let item = inventory.item_at(target)?;
        (inventory.fits(item, item.location) && usable(item.id)).then_some(UseRequest { item_id: item.id, from: item.location })
    }

    pub fn activate(&mut self, inventory: &Inventory<'_>, target: Location) -> Option<MoveRequest> {
        if !self.open || !inventory.has_location(target) {
            return None;
        }
        if let Some(item) = self.selection(inventory).copied() {
            if item.location == target {
                self.selected = None;
                self.carry = Some(Carry::PutBack(item.id));
                return None;
            }
            // The feedback's rule (`placement`): only an accepted target or a bag swap is requested; the selection
            // never switches.
            let free = matches!(self.placement(inventory, target), Some(Verdict::Accepted | Verdict::Swap));
            return free.then_some(MoveRequest { item_id: item.id, from: item.location, to: target });
        }
        if let Some(cursor) = self.server_cursor {
            // One cursor: nothing is picked while the server holds an item; the click asks to place it (module note).
            self.cursor_place = Some(CursorPlace { item_id: cursor.id, to: target });
            return None;
        }
        if let Some(item) = inventory.item_at(target) {
            self.selected = Some((item.id, item.location));
            self.carry = Some(Carry::Picked(item.id));
        }
        None
    }

    /// Draws the open panel of `layout` with this frame's published state and handles its clicks.
    pub fn draw(&mut self, ui: &mut Ui<'_>, layout: &InventoryLayout, frame: &PanelFrame<'_>) -> Option<PanelEvent> {
        self.draw_with_input(ui, layout, frame, PanelInput::NONE)
    }

    /// [`InventoryPanel::draw`] with the host's native right button (right-click use, module note).
    pub fn draw_with_input(&mut self, ui: &mut Ui<'_>, layout: &InventoryLayout, frame: &PanelFrame<'_>, input: PanelInput<'_>) -> Option<PanelEvent> {
        let was = ui.blocked;
        ui.blocked |= self.blocked;
        self.swap_hover = None;
        let transform = layout.transform_for_ui(ui);
        let event = transform.paint(ui, |ui| self.draw_panel(ui, layout, frame, input, transform));
        ui.blocked = was;
        if self.blocked {
            self.hovered = None;
        }
        event
    }

    /// The send-to-stash button while sending is active: honours the layout-authored button when mounted, else falls back beside gold.
    fn draw_send_button(&mut self, ui: &mut Ui<'_>, layout: &InventoryLayout, inventory: &Inventory<'_>, transform: PanelTransform) {
        if !self.send_to_stash_active() {
            return;
        }
        let authored = layout.send_stash_button.as_ref().filter(|b| ui.sheet(&b.sheet).is_some());
        let (sheet_name, at, frames, tooltip, tip_fields, sound): (&str, [f32; 2], Frames, String, &serde_json::Value, Option<&str>) =
            if let Some(b) = authored {
                let Some(sheet) = ui.sheet(&b.sheet) else { return };
                let text = if b.tooltip.is_empty() { "Send to Stash".to_owned() } else { ui.assets.text(&b.tooltip) };
                (&b.sheet, transform.point(b.at), resolve_button_frames(ui, b, &sheet), text, &b.fields, b.sound.as_deref())
            } else {
                let Some(sheet) = ui.sheet(SEND_BUTTON_SHEET) else { return };
                let Some(amount) = layout.gold_amount.as_ref().map(|a| a.rect).or_else(|| {
                    layout.gold_button.as_ref().and_then(|b| {
                        ui.sheet(&b.sheet).map(|s| {
                            let (fw, fh) = s.frame_size(b.frames().normal);
                            LRect { x: b.at[0], y: b.at[1], w: fw as f32, h: fh as f32 }
                        })
                    })
                }) else {
                    return;
                };
                let (_, sh) = sheet.frame_size(0);
                let h = sh as f32;
                let at = transform.point([amount.x + amount.w + SEND_BUTTON_GAP, amount.y + (amount.h - h) / 2.]);
                let frames = Frames { normal: 0, hovered: 1, pressed: 2, disabled: 3 };
                (SEND_BUTTON_SHEET, at, frames, "Send to Stash".to_owned(), &serde_json::Value::Null, None)
            };
        let Some(sheet) = ui.sheet(sheet_name) else { return };
        let (fw, fh) = sheet.frame_size(frames.normal);
        let (w, h) = (fw as f32, fh as f32);
        let carried = self.selection(inventory).map(|item| item.id).or(self.server_cursor.map(|cursor| cursor.id));
        let style = crate::text::Style::new(crate::assets::Face::Exocet, 26., crate::style::WHITE);
        let resp = ui.button("inventory.send_to_stash", sheet_name, frames, at, "", &style, true, false, sound);
        let area = Rect::new(at[0], at[1], ui.px(w), ui.px(h));
        let tip = crate::options::tip_style(ui, tip_fields);
        let scale = ui.mode.scale_for(ui.h);
        let panel_scale = std::mem::replace(&mut ui.scale, scale);
        ui.tooltip(id(&["inventory.send_to_stash", "tooltip"]), area, &tooltip, &tip);
        ui.scale = panel_scale;
        if resp.clicked {
            if let Some(item) = carried {
                self.send_to_stash = Some(self.send_request(item));
            } else {
                self.send_all_to_stash = true;
            }
        }
    }

    fn draw_panel(&mut self, ui: &mut Ui<'_>, layout: &InventoryLayout, frame: &PanelFrame<'_>, input: PanelInput<'_>, transform: PanelTransform) -> Option<PanelEvent> {
        if !self.open {
            return None;
        }
        let inventory = frame.inventory;
        let mut event = None;
        self.hovered = None;
        self.feedback = None;

        // The click catcher first: the widgets after it take the press over it.
        let catcher = transform.rect(layout.catcher_for(inventory.dims()));
        ui.interact(id(&["inventory", "click_catcher"]), catcher, true);

        if let Some(bg) = &layout.background {
            bg.draw(ui, transform, [1.; 4]);
        }
        if let Some(hinge) = &layout.hinge {
            let p = transform.point(hinge.at);
            draw_image(ui, hinge, p);
        }
        if let Some(title) = &layout.title {
            let (text, area) = (ui.assets.text(&title.text), transform.rect(title.rect));
            draw_text(ui, title, &text, area);
        }
        if let (Some(gold), Some(amount)) = (frame.gold, &layout.gold_amount) {
            let area = transform.rect(amount.rect);
            draw_text(ui, amount, &gold.to_string(), area);
        }
        if let Some(b) = &layout.gold_button {
            let p = transform.point(b.at);
            if button(ui, "inventory.gold_button", b, p) {
                event = Some(PanelEvent::DropGold);
            }
        }
        self.draw_send_button(ui, layout, inventory, transform);
        if let Some(b) = &layout.close {
            let p = transform.point(b.at);
            if button(ui, "inventory.close", b, p) {
                self.set_open(false);
                return Some(PanelEvent::Close);
            }
        }

        let selection = self.selection(inventory).copied();
        let selected = selection.map(|item| item.id);
        let carrying = selected.is_some() || self.server_cursor.is_some();
        let carry = match (self.server_cursor, selection) {
            (Some(item), _) => ItemPressCarry::Server(item),
            (None, Some(item)) => ItemPressCarry::Local { id: item.id, from: item.location, size: item.size },
            (None, None) => ItemPressCarry::Empty,
        };
        if ui.blocked {
            self.item_press = None;
        } else if ui.input.pressed {
            self.item_press = Some(ItemPress { carry, equipment: None });
        }
        let item_click = ui.input.released && self.item_press.is_some_and(|press| press.carry == carry);
        let mut target = None;
        let mut clicked_cell = None;

        // The classic tab picture of weapon set II includes the arm slot's background, so it goes under the items.
        if ui.mode.is_classic() {
            for image in layout.swap.iter().flat_map(|swap| &swap.tabs).filter_map(|tab| tab.image(frame.weapon_set)) {
                draw_image(ui, image, transform.point(image.at));
            }
        }

        // Bag grid: one hit cell per grid cell; items over them by footprint.
        let grid = &layout.grid;
        let cells = inventory.size;
        let bag = ScreenGrid::new(grid, transform, cells);
        let bag_id = id(&["inventory", "bag"]);
        let mut hovered_cell = None;
        for row in 0..cells[1] {
            for column in 0..cells[0] {
                let cell = bag.area(column, row, [1, 1]);
                let hit = ui.interact(bag_id ^ u64::from(u16::from_le_bytes([column, row])), cell, true);
                if hit.hovered {
                    hovered_cell = Some(((column, row), cell));
                }
                if hit.clicked && item_click {
                    clicked_cell = Some((column, row));
                }
            }
        }
        for item in inventory.items {
            let Location::Bag { column, row } = item.location else { continue };
            if Some(item.id) == selected || !bag.fits(column, row, item.size) || !inventory.fits(item, item.location) {
                continue;
            }
            let area = bag.area(column, row, item.size);
            // Retail 01 / 03: blue behind a stored item, red when unusable or broken, green under the pointer (over
            // red too) while nothing is carried.
            let pointed = area.contains(ui.input.cursor);
            if let Some(fills) = self.fills {
                let fill = if pointed && !carrying && !ui.blocked {
                    fills.hover
                } else if self.red_items.contains(&item.id) {
                    fills.unusable
                } else {
                    fills.stored
                };
                ui.fill(area, fill);
            }
            draw_item_scaled(ui, item, area, false, self.item_visual(item.id), grid.scale);
            if pointed {
                self.hovered = Some(item.id);
            }
        }

        // A carried item goes to the footprint centred on the cursor, kept inside the grid (HYPOTHESIS: the classic
        // placement rule, matching the picture drawn centred on the cursor), wherever the clicked cell is: whether
        // that footprint is free is decided by `activate` over the whole footprint, not by the clicked cell.
        // The local carry's size, else the server cursor item's (module note).
        let carried = selection.map(|item| item.size).or_else(|| self.server_cursor.and_then(|c| c.size));
        let carried_id = selected.or_else(|| self.server_cursor.map(|c| c.id));
        let cursor = ui.input.cursor;
        let bag_target = hovered_cell.map(|(hit, area)| {
            let (column, row) = carried.map_or(hit, |size| footprint_from_hit(cursor, hit, area, size, cells));
            (Location::Bag { column, row }, bag.area(column, row, carried.unwrap_or([1, 1])))
        });

        // Placement feedback: the target a click would name now, with the click's verdict (module note).
        if let Some(item_id) = carried_id
            && !ui.blocked
        {
            let hover = bag_target.or_else(|| {
                layout.slots.iter().map(|slot| (Location::Equipment(slot.body_loc), transform.rect(slot.rect))).find(|(_, area)| area.contains(cursor))
            });
            if let Some((to, area)) = hover
                && let Some(verdict) = self.placement(inventory, to)
            {
                self.feedback = Some(PlacementFeedback { item_id, to, area, verdict });
            }
        }

        if let Some((column, row)) = clicked_cell
            && let Some(item_id) = self.shift.then(|| self.to_belt(inventory, Location::Bag { column, row })).flatten()
        {
            // Shift + left click: the move into the belt, no pick (module note).
            self.to_belt = Some(item_id);
        } else if clicked_cell.is_some() {
            target = bag_target.map(|(to, _)| to);
        }

        // Right-click use goes to the same displayed bag item as hover. Consume refused presses inside the panel.
        if input.secondary_pressed && !ui.blocked && catcher.contains(ui.input.cursor) {
            ui.consumed = true;
            if let Some(((column, row), _)) = hovered_cell
                && let Some(hovered) = self.hovered
            {
                let target = Location::Bag { column, row };
                if self.ctrl && self.send_to_stash_active() {
                    if let Some(request) = self.send_to_stash(inventory, target)
                        && request.item == hovered
                    {
                        self.send_to_stash = Some(request);
                    }
                } else if let Some(request) = self.use_item(inventory, target, input.usable)
                    && request.item_id == hovered
                {
                    event = Some(PanelEvent::Use(request));
                }
            }
        }

        // Equipment slots.
        let slot_id = id(&["inventory", "slot"]);
        for slot in &layout.slots {
            let area = transform.rect(slot.rect);
            let location = Location::Equipment(slot.body_loc);
            let item = inventory.item_at(location);
            let hit = ui.interact(slot_id ^ u64::from(slot.body_loc), area, true);
            let visible = item.filter(|item| Some(item.id) != selected);
            if let Some(fills) = self.fills {
                // Retail 01 / 02: hover replaces red behind the item. Empty and ghost slots keep their mask.
                if hit.hovered && !carrying && visible.is_some() {
                    ui.fill(area, fills.hover);
                } else if (slot.body_loc < 16 && (self.red_slots & (1u16 << slot.body_loc)) != 0)
                    || visible.is_some_and(|i| self.red_items.contains(&i.id))
                {
                    ui.fill(area, fills.unusable);
                }
            }
            match visible {
                Some(item) => {
                    let item_area = Rect::new(
                        area.x + ui.px(slot.item_offset[0] * slot.scale),
                        area.y + ui.px(slot.item_offset[1] * slot.scale),
                        area.w,
                        area.h,
                    );
                    draw_item_scaled(ui, item, item_area, true, self.item_visual(item.id), slot.scale);
                    if hit.hovered {
                        self.hovered = Some(item.id);
                    }
                }
                None => {
                    let mut drew_ghost = false;
                    if let Some((ghost_loc, ref ghost_icon)) = self.ghost_slot
                        && ghost_loc == slot.body_loc
                        && let Some(sheet) = resolve_item_icon(ui, ghost_icon)
                    {
                        let (fw, fh) = sheet.frame_size(0);
                        let mut size = [ui.px(fw as f32 * slot.scale), ui.px(fh as f32 * slot.scale)];
                        if ui.mode.is_classic() && size[0] > 0. && size[1] > 0. {
                            let fit = (area.w / size[0]).min(area.h / size[1]).min(1.0);
                            size = [size[0] * fit, size[1] * fit];
                        }
                        let at = [area.x + (area.w - size[0]) * 0.5, area.y + (area.h - size[1]) * 0.5];
                        ui.image_in(&sheet, 0, Rect::new(at[0], at[1], size[0], size[1]), [1.0, 0.65, 0.65, 0.42]);
                        drew_ghost = true;
                    }
                    if !drew_ghost && let Some(bg) = &slot.background {
                        let bg_at = [
                            area.x + ui.px(slot.background_offset[0] * slot.scale),
                            area.y + ui.px(slot.background_offset[1] * slot.scale),
                        ];
                        ui.scaled(slot.scale, |ui| ui.image(bg, slot.background_frame, bg_at, [1.; 4]));
                    }
                }
            }

            // A slot keeps its widget ID across a weapon swap or an equipment update.
            let weapon_set = if matches!(slot.body_loc, body_loc::RIGHT_ARM | body_loc::LEFT_ARM) { frame.weapon_set } else { None };
            let current = EquipmentPress { slot: slot.body_loc, item_id: item.map(|item| item.id), weapon_set };
            if hit.hovered && ui.input.pressed
                && let Some(press) = self.item_press.as_mut()
            {
                press.equipment = Some(current);
            }
            let pressed = self.item_press.and_then(|press| press.equipment);
            if pressed.is_some_and(|press| press.slot == current.slot && press != current) {
                self.item_press = None;
            }
            if hit.clicked && item_click && pressed == Some(current) {
                target = Some(location);
            }
        }
        if ui.input.released {
            self.item_press = None;
        }

        // Expansion weapon swap tabs.
        if let Some(swap) = &layout.swap {
            for (side, tab) in swap.tabs.iter().enumerate() {
                if !ui.mode.is_classic()
                    && let Some(image) = tab.image(frame.weapon_set)
                {
                    let p = transform.point(image.at);
                    draw_image(ui, image, p);
                }
                if let Some(labels) = &tab.labels {
                    for (set, label) in [WeaponSet::One, WeaponSet::Two].into_iter().zip(labels) {
                        let mut l = label.clone();
                        l.style.color = if frame.weapon_set == Some(set) { swap.active_color } else { swap.inactive_color };
                        let area = transform.rect(l.rect);
                        draw_text(ui, &l, &l.text, area);
                    }
                }
                let focus = transform.rect(tab.focus);
                let resp = ui.interact(id(&["inventory", "weaponswap", if side == 0 { "right_arm" } else { "left_arm" }]), focus, true);
                if resp.hovered {
                    self.swap_hover = Some(focus);
                }
                if resp.clicked {
                    let x = ui.input.cursor[0];
                    let split = match &tab.labels {
                        Some(labels) => transform.rect(labels[1].rect).x,
                        None => focus.x + focus.w * 0.5,
                    };
                    let set = if x < split { WeaponSet::One } else { WeaponSet::Two };
                    event = Some(PanelEvent::SelectWeaponSet(set));
                }
            }
        }

        // The placement feedback, only with an approved style (module note: UNRESOLVED imagery; HYPOTHESIS order).
        if let (Some(feedback), Some(style)) = (self.feedback, self.feedback_style) {
            ui.fill(feedback.area, style.color(feedback.verdict));
        }

        // The selected item on the cursor.
        if let Some(item) = selection {
            let area = cursor_item::area(ui, cursor, item.size, grid.cell);
            draw_item_styled(ui, &item, area, true, self.item_visual(item.id));
        }

        if let Some(request) = target.and_then(|target| self.activate(inventory, target)) {
            event = Some(PanelEvent::Move(request));
        }
        event
    }
}

/// One socket of a socketed item, by socket number (the host maps `ItemHover::socket_items`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocketPicture<'a> {
    /// No filler: the widget's `gemSocketFilename` is drawn.
    Empty,
    /// A filler as a layout sprite name ([`icon_sheet`]); `None` = its picture is UNRESOLVED and nothing is drawn.
    Filled(Option<&'a str>),
    /// Filled by the header, but its filler is not known yet: nothing is drawn, never an empty socket.
    Unknown,
}

/// Socket centers in half-cell units. The legacy inventory uses footprint size and socket count,
/// and iterates in socket order. The HD Short Staff and Crystal Sword captures confirm those two patterns.
fn socket_centers([width, height]: [u8; 2], count: usize) -> Option<Vec<[u8; 2]>> {
    Some(match (width, height, count) {
        (1..=2, 1..=4, 1) => vec![[width, height]],
        (1..=2, 2..=4, 2) => {
            let spacing = if width == 2 && height == 4 { 2 } else { 1 };
            vec![[width, height - spacing], [width, height + spacing]]
        }
        (2, 1, 2) => vec![[1, 1], [3, 1]],
        (2, 2, 3) => vec![[1, 1], [3, 1], [2, 3]],
        (1..=2, 3..=4, 3) => vec![[width, height - 2], [width, height], [width, height + 2]],
        (1..=2, 4, 4) => vec![[width, 1], [width, 3], [width, 5], [width, 7]],
        (2, 2..=3, 4) => vec![[1, height - 1], [3, height + 1], [1, height + 1], [3, height - 1]],
        (2, 3..=4, 5) => vec![[2, height], [1, height - 2], [3, height + 2], [1, height + 2], [3, height - 2]],
        (2, 3..=4, 6) => [1, 3].into_iter().flat_map(|x| [height - 2, height, height + 2].map(|y| [x, y])).collect(),
        _ => return None,
    })
}

/// The layers of the drawn sockets: the spot with the filler's picture over the socket picture, or `None` for an
/// empty socket. Unknown sockets and fillers without a picture are left out.
fn socket_layers<'a, R: Copy>(spots: &[R], pictures: &[SocketPicture<'a>]) -> Vec<(R, Option<&'a str>)> {
    spots
        .iter()
        .zip(pictures)
        .filter_map(|(&spot, picture)| match *picture {
            SocketPicture::Empty => Some((spot, None)),
            SocketPicture::Filled(Some(icon)) => Some((spot, Some(icon))),
            SocketPicture::Filled(None) | SocketPicture::Unknown => None,
        })
        .collect()
}

/// The socket sprite rects in socket order, centered on the footprint's half-cell positions.
pub fn socket_rects(area: LRect, size: [u8; 2], count: usize, socket: [f32; 2]) -> Option<Vec<LRect>> {
    let centers = socket_centers(size, count)?;
    let half_cell = [area.w / (2. * f32::from(size[0])), area.h / (2. * f32::from(size[1]))];
    Some(centers.into_iter().map(|[x, y]| LRect {
        x: area.x + f32::from(x) * half_cell[0] - socket[0] * 0.5,
        y: area.y + f32::from(y) * half_cell[1] - socket[1] * 0.5,
        w: socket[0],
        h: socket[1],
    }).collect())
}

/// An equipped item's footprint for its sockets: its cells of `cell` size centred in the slot rect (HYPOTHESIS,
/// module note); `None` without a cell size.
pub fn slot_footprint(slot: LRect, size: [u8; 2], cell: [f32; 2]) -> Option<LRect> {
    if cell[0] <= 0. || cell[1] <= 0. {
        return None;
    }
    let (w, h) = (f32::from(size[0]) * cell[0], f32::from(size[1]) * cell[1]);
    Some(LRect { x: slot.x + (slot.w - w) * 0.5, y: slot.y + (slot.h - h) * 0.5, w, h })
}

/// Where a panel draws an item's socket pictures: the widget's `gemSocketFilename`, the item's footprint (layout
/// units from the panel origin) and its size in cells. Each panel with an original socket picture gives one
/// ([`InventoryPanel::socket_area`], `StashPanel`, `VendorPanel`, `HirelingPanel::socket_area`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SocketArea<'l> {
    pub sheet: &'l str,
    pub area: LRect,
    pub size: [u8; 2],
}

fn socket_draw_size(at: SocketArea<'_>, native: [f32; 2]) -> Option<[f32; 2]> {
    if at.size[0] == 0 || at.size[1] == 0 || at.area.w <= 0. || at.area.h <= 0. {
        return None;
    }
    let cell = [at.area.w / f32::from(at.size[0]), at.area.h / f32::from(at.size[1])];
    Some([native[0].min(cell[0]), native[1].min(cell[1])])
}

fn fit_socket_filler(area: Rect, raw: [f32; 2]) -> Rect {
    let scale = if raw[0] > 0. && raw[1] > 0. {
        (area.w / raw[0]).min(area.h / raw[1]).min(1.)
    } else {
        1.
    };
    let s = [raw[0] * scale, raw[1] * scale];
    Rect::new(area.x + (area.w - s[0]) * 0.5, area.y + (area.h - s[1]) * 0.5, s[0], s[1])
}

/// The one socket drawer of the panels (module note), `origin` = the panel origin in pixels. Returns the pictures
/// drawn (socket and filler pictures); none without the socket picture's sheet or an arrangement.
pub fn draw_socket_area(ui: &mut Ui<'_>, origin: [f32; 2], at: SocketArea<'_>, widget_scale: f32, pictures: &[SocketPicture<'_>]) -> usize {
    let Some(socket) = ui.sheet(at.sheet) else { return 0 };
    let (sw, sh) = socket.frame_size(0);
    let Some(native) = socket_draw_size(at, [sw as f32 * widget_scale, sh as f32 * widget_scale]) else { return 0 };
    let Some(rects) = socket_rects(at.area, at.size, pictures.len(), native) else { return 0 };
    let mut drawn = 0;
    for (spot, icon) in socket_layers(&rects, pictures) {
        let filler = match icon {
            Some(name) => {
                let Some(sheet) = resolve_item_icon(ui, name) else { continue };
                Some(sheet)
            }
            None => None,
        };
        let area = Rect::new(origin[0] + ui.px(spot.x), origin[1] + ui.px(spot.y), ui.px(spot.w), ui.px(spot.h));
        // The classic ring uses TRANS25. The retail HD capture also shows item art through its opaque center.
        ui.image_in(&socket, 0, area, [1., 1., 1., 0.25]);
        drawn += 1;
        if let Some(filler) = filler {
            let (fw, fh) = filler.frame_size(0);
            let raw = [ui.px(fw as f32 * widget_scale), ui.px(fh as f32 * widget_scale)];
            ui.image_in(&filler, 0, fit_socket_filler(area, raw), [1.; 4]);
            drawn += 1;
        }
    }
    drawn
}

impl InventoryPanel {
    /// Where the panel draws the socket pictures of `item_id` now ([`SocketArea`]): a bag item where its footprint
    /// fits, an equipped item in a slot with `gemSocketFilename` (its cells centred in the slot). `None` with a closed
    /// panel, an item carried (HYPOTHESIS, module note), or an item or widget without a socket picture.
    pub fn socket_area<'l>(&self, layout: &'l InventoryLayout, inventory: &Inventory<'_>, item_id: u32) -> Option<SocketArea<'l>> {
        self.socket_target(layout, inventory, item_id).map(|(area, _)| area)
    }

    /// [`Self::socket_area`] with the `rect.scale` of the grid or slot that holds the item.
    fn socket_target<'l>(&self, layout: &'l InventoryLayout, inventory: &Inventory<'_>, item_id: u32) -> Option<(SocketArea<'l>, f32)> {
        if !self.open || self.selection(inventory).is_some() || self.server_cursor.is_some() {
            return None;
        }
        let item = inventory.items.iter().find(|item| item.id == item_id)?;
        let (sheet, area, scale) = match item.location {
            // The bag draws an item only where its footprint fits (`draw_panel`).
            Location::Bag { column, row } if inventory.fits(item, item.location) => {
                (layout.grid.gem_socket.as_deref()?, layout.grid.footprint(column, row, item.size), layout.grid.scale)
            }
            Location::Bag { .. } => return None,
            Location::Equipment(body) => {
                let slot = layout.slots.iter().find(|slot| slot.body_loc == body)?;
                (slot.gem_socket.as_deref()?, slot_footprint(slot.rect, item.size, slot.cell)?, slot.scale)
            }
        };
        Some((SocketArea { sheet, area, size: item.size }, scale))
    }

    /// Draws the socket pictures of `item_id` (module note), one [`SocketPicture`] per socket by socket number, over
    /// the panel drawn this frame; the host calls it after [`InventoryPanel::draw_with_input`] for
    /// [`InventoryPanel::hovered_item`]. Returns the number of pictures drawn (socket and filler pictures).
    pub fn draw_sockets(
        &self,
        ui: &mut Ui<'_>,
        layout: &InventoryLayout,
        inventory: &Inventory<'_>,
        item_id: u32,
        pictures: &[SocketPicture<'_>],
    ) -> usize {
        let Some((at, scale)) = self.socket_target(layout, inventory, item_id) else { return 0 };
        let transform = layout.transform_for_ui(ui);
        transform.paint(ui, |ui| draw_socket_area(ui, transform.origin, at, scale, pictures))
    }
}

impl SwapTabLayout {
    /// The picture shown while `set` is active.
    fn image(&self, set: Option<WeaponSet>) -> Option<&ImageLayout> {
        match set? {
            WeaponSet::One => self.set_one.as_ref(),
            WeaponSet::Two => Some(&self.set_two),
        }
    }
}

pub(crate) fn draw_image(ui: &mut Ui<'_>, image: &ImageLayout, at: [f32; 2]) {
    ui.image(&image.sheet, image.frame, at, [1.; 4]);
}

pub(crate) fn draw_text(ui: &mut Ui<'_>, layout: &TextLayout, text: &str, area: Rect) {
    if !text.is_empty() {
        ui.text(text, &layout.style, area);
    }
}

pub(crate) fn resolve_item_icon(ui: &Ui<'_>, name: &str) -> Option<crate::assets::SheetRef> {
    ui.item_icon(name).or_else(|| ui.sheet(name))
}

/// Resolves button frames against the loaded sheet so 2/3-frame classic DC6 sheets never clamp hover onto disabled/pressed frames.
pub(crate) fn resolve_button_frames(ui: &Ui<'_>, b: &ButtonLayout, sheet: &crate::assets::Sheet) -> Frames {
    let mut frames = b.frames();
    let count = sheet.frames.max(1);
    let has_hovered = b.fields.get("hoveredFrame").is_some();
    let has_disabled = b.fields.get("disabledFrame").is_some();
    if !has_hovered && (ui.mode.is_classic() || frames.hovered >= count) {
        frames.hovered = frames.normal;
    }
    if !has_disabled && (frames.disabled >= count || frames.disabled == frames.hovered) {
        frames.disabled = frames.normal;
    }
    if count > 1 && frames.pressed >= count {
        frames.pressed = frames.normal.min(count - 1);
    }
    frames
}

/// A layout `ButtonWidget`: normal / pressed / disabled frames 0 / 1 / 2 (ui default), the layout's
/// `hoveredFrame`, its click sound and its tooltip. True on a click.
pub(crate) fn button(ui: &mut Ui<'_>, wid: &str, b: &ButtonLayout, at: [f32; 2]) -> bool {
    button_enabled(ui, wid, b, at, true)
}

/// Panel button with explicit `enabled` state while preserving hover tooltips.
pub(crate) fn button_enabled(ui: &mut Ui<'_>, wid: &str, b: &ButtonLayout, at: [f32; 2], enabled: bool) -> bool {
    let frames = ui
        .sheet(&b.sheet)
        .map(|sheet| resolve_button_frames(ui, b, &sheet))
        .unwrap_or_else(|| {
            let mut frames = b.frames();
            if frames.disabled == frames.hovered && b.fields.get("disabledFrame").is_none() {
                frames.disabled = frames.normal;
            }
            frames
        });
    let style = crate::text::Style::new(crate::assets::Face::Exocet, 26., crate::style::WHITE);
    let resp = ui.button(wid, &b.sheet, frames, at, "", &style, enabled, false, b.sound.as_deref());
    if !b.tooltip.is_empty() {
        let size = ui.sheet_frame_px(&b.sheet, frames.normal);
        let tip = crate::options::tip_style(ui, &b.fields);
        let text = ui.assets.text(&b.tooltip);
        let scale = ui.mode.scale_for(ui.h);
        let panel_scale = std::mem::replace(&mut ui.scale, scale);
        ui.tooltip(id(&[wid, "tooltip"]), Rect::new(at[0], at[1], size[0], size[1]), &text, &tip);
        ui.scale = panel_scale;
    }
    resp.clicked
}

/// Tint colour for an item icon (`[1, 1, 1, ethereal_icon_alpha]` when ethereal, `[1, 1, 1, 1]` otherwise).
pub fn item_icon_tint(assets: &crate::assets::Assets, visual: ItemVisual) -> [f32; 4] {
    let alpha = if visual.ethereal { ethereal_icon_alpha(assets) } else { 1.0 };
    [1., 1., 1., alpha]
}

/// Bottom-right text rectangle for an item's quantity badge inside `area` at layout scale `scale`.
pub fn quantity_badge_rect(area: Rect, scale: f32) -> Rect {
    let inset = [QUANTITY_INSET[0] * scale, QUANTITY_INSET[1] * scale];
    Rect::new(area.x, area.y, (area.w - inset[0]).max(0.), (area.h - inset[1]).max(0.))
}

/// Draws an item's stack/tome/key quantity badge at the bottom-right corner of `area`.
pub(crate) fn draw_quantity_badge(ui: &mut Ui<'_>, area: Rect, quantity: u32) {
    let mode_ratio = ui.mode.layout_height() / crate::ui::LAYOUT_HEIGHT;
    let mut style = crate::text::Style::new(crate::assets::Face::Exocet, QUANTITY_POINTS * mode_ratio, crate::style::WHITE)
        .align(crate::text::HAlign::Right, crate::text::VAlign::Bottom);
    style.shadow = Some(([0., 0., 0., 220. / 255.], [2. * mode_ratio, 2. * mode_ratio]));
    let rect = quantity_badge_rect(area, ui.scale * mode_ratio);
    ui.push_clip(area);
    ui.text(&quantity.to_string(), &style, rect);
    ui.pop_clip();
}

/// [`draw_item_styled`] at a widget's `rect.scale` (sprite, label and quantity badge scale with it).
pub(crate) fn draw_item_scaled(ui: &mut Ui<'_>, item: &Item<'_>, area: Rect, centred: bool, visual: ItemVisual, widget_scale: f32) {
    ui.scaled(widget_scale, |ui| draw_item_styled(ui, item, area, centred, visual));
}

pub(crate) fn draw_item_fitted(ui: &mut Ui<'_>, item: &Item<'_>, area: Rect, visual: ItemVisual, widget_scale: f32) {
    ui.scaled(widget_scale, |ui| {
        let tint = item_icon_tint(ui.assets, visual);
        if let Some(sheet) = item.icon.and_then(|name| resolve_item_icon(ui, name)) {
            let (fw, fh) = sheet.frame_size(0);
            let mut size = [ui.px(fw as f32), ui.px(fh as f32)];
            if size[0] > 0. && size[1] > 0. {
                let fit = (area.w / size[0]).min(area.h / size[1]).min(1.0);
                size = [size[0] * fit, size[1] * fit];
            }
            let at = [area.x + (area.w - size[0]) * 0.5, area.y + (area.h - size[1]) * 0.5];
            ui.image_in(&sheet, 0, Rect::new(at[0], at[1], size[0], size[1]), tint);
        } else {
            let mode_ratio = ui.mode.layout_height() / crate::ui::LAYOUT_HEIGHT;
            let mut color = crate::style::WHITE;
            color[3] *= tint[3];
            let style = crate::text::Style::new(crate::assets::Face::Formal, 20. * mode_ratio, color)
                .align(crate::text::HAlign::Center, crate::text::VAlign::Center);
            ui.push_clip(area);
            ui.text(item.label, &style, area);
            ui.pop_clip();
        }
        if let Some(quantity) = visual.quantity {
            draw_quantity_badge(ui, area, quantity);
        }
    });
}

/// An item picture at its native size (aspect-fitted and centred in Classic mode): centred in `area` (`centred`)
/// or from its top-left corner, applying ethereal alpha translucency and a bottom-right quantity badge when present.
pub(crate) fn draw_item_styled(ui: &mut Ui<'_>, item: &Item<'_>, area: Rect, centred: bool, visual: ItemVisual) {
    let tint = item_icon_tint(ui.assets, visual);
    if let Some(sheet) = item.icon.and_then(|name| resolve_item_icon(ui, name)) {
        let (fw, fh) = sheet.frame_size(0);
        let mut size = [ui.px(fw as f32), ui.px(fh as f32)];
        let center_in_area = centred || ui.mode.is_classic();
        if ui.mode.is_classic() && size[0] > 0. && size[1] > 0. {
            let fit = (area.w / size[0]).min(area.h / size[1]).min(1.0);
            size = [size[0] * fit, size[1] * fit];
        }
        let at = if center_in_area {
            [area.x + (area.w - size[0]) * 0.5, area.y + (area.h - size[1]) * 0.5]
        } else {
            [area.x, area.y]
        };
        ui.image_in(&sheet, 0, Rect::new(at[0], at[1], size[0], size[1]), tint);
    } else {
        let mode_ratio = ui.mode.layout_height() / crate::ui::LAYOUT_HEIGHT;
        let mut color = crate::style::WHITE;
        color[3] *= tint[3];
        let style = crate::text::Style::new(crate::assets::Face::Formal, 20. * mode_ratio, color)
            .align(crate::text::HAlign::Center, crate::text::VAlign::Center);
        ui.push_clip(area);
        ui.text(item.label, &style, area);
        ui.pop_clip();
    }
    if let Some(quantity) = visual.quantity {
        draw_quantity_badge(ui, area, quantity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_from_footprint_sends_equipment_move_without_mutating_items() {
        let initial = Location::Bag { column: 0, row: 0 };
        let items = [Item {
            id: 4,
            label: "Tool",
            size: [2, 2],
            location: initial,
            icon: None,
        }];
        let equipment = [EquipmentSlot {
            id: 8,
            label: "Off hand",
        }];
        let inventory = Inventory {
            size: [4, 3],
            equipment: &equipment,
            items: &items,
        };
        let mut panel = InventoryPanel::default();
        let corner = Location::Bag { column: 1, row: 1 };
        assert_eq!(panel.activate(&inventory, corner), None);
        panel.set_open(true);
        assert_eq!(panel.activate(&inventory, corner), None);
        assert_eq!(panel.selected_item(&inventory), Some(4));
        assert_eq!(panel.activate(&inventory, Location::Equipment(16)), None);
        assert_eq!(
            panel.activate(&inventory, Location::Equipment(8)),
            Some(MoveRequest {
                item_id: 4,
                from: initial,
                to: Location::Equipment(8)
            })
        );
        assert_eq!(items[0].location, initial);
        panel.set_open(false);
        assert_eq!(panel.selected_item(&inventory), None);
    }

    #[test]
    fn destination_checks_footprint_and_authoritative_updates_clear_selection() {
        let equipment = [EquipmentSlot {
            id: 8,
            label: "Off hand",
        }];
        let items = [
            Item {
                id: 4,
                label: "Tool",
                size: [2, 2],
                location: Location::Equipment(8),
                icon: None,
            },
            Item {
                id: 7,
                label: "Charm",
                size: [1, 1],
                location: Location::Bag { column: 1, row: 1 },
                icon: None,
            },
        ];
        let inventory = Inventory {
            size: [4, 3],
            equipment: &equipment,
            items: &items,
        };
        let mut panel = InventoryPanel::default();
        panel.set_open(true);
        panel.activate(&inventory, Location::Equipment(8));
        assert_eq!(
            panel.activate(&inventory, Location::Bag { column: 3, row: 0 }),
            None
        );
        assert_eq!(
            panel.activate(&inventory, Location::Bag { column: 0, row: 0 }),
            Some(MoveRequest { item_id: 4, from: items[0].location, to: Location::Bag { column: 0, row: 0 } })
        );
        let to = Location::Bag { column: 2, row: 0 };
        assert_eq!(panel.activate(&inventory, to).unwrap().to, to);
        let updated = [
            Item {
                location: to,
                ..items[0]
            },
            items[1],
        ];
        assert_eq!(
            panel.selected_item(&Inventory {
                items: &updated,
                ..inventory
            }),
            None
        );
    }

    #[test]
    fn a_carried_item_can_swap_with_a_single_bag_item_without_switching_selection() {
        let ring_slot = Location::Equipment(body_loc::LEFT_RING);
        let items = [
            Item { id: 1, label: "Hand Axe", size: [1, 3], location: Location::Bag { column: 0, row: 0 }, icon: None },
            Item { id: 2, label: "Potion", size: [1, 1], location: Location::Bag { column: 3, row: 1 }, icon: None },
            Item { id: 3, label: "Ring", size: [1, 1], location: ring_slot, icon: None },
        ];
        let inventory = Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &items };
        let mut panel = InventoryPanel::default();
        panel.set_open(true);
        // Any cell of the 1 x 3 footprint picks the axe.
        assert_eq!(panel.activate(&inventory, Location::Bag { column: 0, row: 2 }), None);
        assert_eq!(panel.selected_item(&inventory), Some(1));
        // Both footprints cover the potion. Its server-confirmed swap leaves the request's source on the cursor until the reply.
        for target in [Location::Bag { column: 3, row: 0 }, Location::Bag { column: 3, row: 1 }] {
            assert_eq!(panel.activate(&inventory, target), Some(MoveRequest { item_id: 1, from: items[0].location, to: target }));
            assert_eq!(panel.selected_item(&inventory), Some(1), "{target:?}");
        }
        // items: an occupied body location is a swap request too (the host's 0x1D; the ring reaches the cursor).
        assert_eq!(panel.activate(&inventory, ring_slot), Some(MoveRequest { item_id: 1, from: items[0].location, to: ring_slot }));
        assert_eq!(panel.selected_item(&inventory), Some(1));
        // Out of the grid (rows 2..5 of 4): nothing.
        assert_eq!(panel.activate(&inventory, Location::Bag { column: 5, row: 2 }), None);
        // A free footprint overlapping only the axe's own published cells, and a free slot: move requests.
        let down = Location::Bag { column: 0, row: 1 };
        assert_eq!(panel.activate(&inventory, down), Some(MoveRequest { item_id: 1, from: items[0].location, to: down }));
        let beside_potion = Location::Bag { column: 4, row: 0 };
        assert_eq!(panel.activate(&inventory, beside_potion), Some(MoveRequest { item_id: 1, from: items[0].location, to: beside_potion }));
        let arm = Location::Equipment(body_loc::RIGHT_ARM);
        assert_eq!(panel.activate(&inventory, arm), Some(MoveRequest { item_id: 1, from: items[0].location, to: arm }));
        // Its own place puts it back; then a click on the potion picks the potion.
        assert_eq!(panel.activate(&inventory, items[0].location), None);
        assert_eq!(panel.selected_item(&inventory), None);
        assert_eq!(panel.activate(&inventory, items[1].location), None);
        assert_eq!(panel.selected_item(&inventory), Some(2));
        assert!(items.iter().zip([Location::Bag { column: 0, row: 0 }, Location::Bag { column: 3, row: 1 }, ring_slot]).all(|(i, l)| i.location == l), "nothing moved");
    }

    #[test]
    fn right_click_use_only_for_a_useable_stored_item_with_nothing_carried() {
        let items = [
            Item { id: 21, label: "Minor Healing Potion", size: [1, 1], location: Location::Bag { column: 3, row: 1 }, icon: None },
            Item { id: 22, label: "Hand Axe", size: [1, 3], location: Location::Bag { column: 0, row: 0 }, icon: None },
            Item { id: 23, label: "Ring", size: [1, 1], location: Location::Equipment(body_loc::LEFT_RING), icon: None },
        ];
        let inventory = Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &items };
        // misc.txt hp1 has useable 1; weapons.txt hax and misc.txt rin have 0 (installed tables).
        let usable = |id: u32| id == 21;
        let mut panel = InventoryPanel::default();
        let potion = Location::Bag { column: 3, row: 1 };
        assert_eq!(panel.use_item(&inventory, potion, &usable), None, "closed panel");
        panel.set_open(true);
        assert_eq!(panel.use_item(&inventory, potion, &usable), Some(UseRequest { item_id: 21, from: potion }));
        assert_eq!(panel.use_item(&inventory, Location::Bag { column: 0, row: 2 }, &usable), None, "not useable");
        assert_eq!(panel.use_item(&inventory, Location::Bag { column: 5, row: 0 }, &usable), None, "empty cell");
        assert_eq!(panel.use_item(&inventory, Location::Equipment(body_loc::LEFT_RING), &|_| true), None, "equipped items are not stored");
        assert_eq!(panel.use_item(&inventory, potion, PanelInput::NONE.usable), None);
        panel.block_input(true);
        assert_eq!(panel.use_item(&inventory, potion, &usable), None, "modal");
        panel.block_input(false);
        for size in [Some([2, 2]), None] {
            panel.set_server_cursor(Some(ServerCursor { id: 24, size }));
            assert_eq!(panel.use_item(&inventory, potion, &usable), None, "confirmed cursor");
        }
        panel.set_server_cursor(None);
        assert_eq!(panel.use_item(&inventory, potion, &usable), Some(UseRequest { item_id: 21, from: potion }));
        // An item on the cursor (selected) blocks the use, as the server refuses it then.
        assert_eq!(panel.activate(&inventory, Location::Bag { column: 0, row: 1 }), None);
        assert_eq!(panel.selected_item(&inventory), Some(22));
        assert_eq!(panel.use_item(&inventory, potion, &usable), None, "item on the cursor");
        assert_eq!(items[0].location, potion, "nothing moved");
    }

    /// items: a pick and a put-back on the item's own place are reported once each; a move request, a click on
    /// an empty cell and a click with the server's cursor item report no carry change.
    #[test]
    fn a_pick_and_its_put_back_are_reported_once() {
        let items = [
            Item { id: 41, label: "Quilted Armor", size: [2, 3], location: Location::Equipment(body_loc::TORSO), icon: None },
            Item { id: 42, label: "Hand Axe", size: [1, 3], location: Location::Bag { column: 0, row: 0 }, icon: None },
        ];
        let inventory = Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &items };
        let mut panel = InventoryPanel::default();
        panel.set_open(true);
        let torso = Location::Equipment(body_loc::TORSO);
        assert_eq!(panel.activate(&inventory, Location::Bag { column: 5, row: 0 }), None);
        assert_eq!(panel.take_carry(), None, "an empty cell picks nothing");
        assert_eq!(panel.activate(&inventory, torso), None);
        assert_eq!((panel.take_carry(), panel.take_carry()), (Some(Carry::Picked(41)), None));
        assert_eq!(panel.activate(&inventory, torso), None);
        assert_eq!((panel.take_carry(), panel.selected_item(&inventory)), (Some(Carry::PutBack(41)), None));
        // a move request is no carry change of its own (its sounds are the confirmed commands')
        assert_eq!(panel.activate(&inventory, torso), None);
        assert_eq!(panel.take_carry(), Some(Carry::Picked(41)));
        let to = Location::Bag { column: 5, row: 0 };
        assert_eq!(panel.activate(&inventory, to), Some(MoveRequest { item_id: 41, from: torso, to }));
        assert_eq!(panel.take_carry(), None);
        // the server's cursor item: a click asks to place it, no local carry
        panel.set_server_cursor(Some(ServerCursor { id: 50, size: Some([1, 1]) }));
        assert_eq!(panel.activate(&inventory, Location::Bag { column: 0, row: 1 }), None);
        assert_eq!(panel.take_carry(), None);
        // closing the panel drops an untaken change
        panel.set_server_cursor(None);
        assert_eq!(panel.activate(&inventory, Location::Bag { column: 0, row: 1 }), None);
        panel.set_open(false);
        assert_eq!(panel.take_carry(), None);
    }

    #[test]
    fn a_server_cursor_item_drops_the_local_carry_and_blocks_picks() {
        let items = [
            Item { id: 41, label: "Minor Healing Potion", size: [1, 1], location: Location::Bag { column: 3, row: 1 }, icon: None },
            Item { id: 42, label: "Hand Axe", size: [1, 3], location: Location::Bag { column: 0, row: 0 }, icon: None },
        ];
        let inventory = Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &items };
        let mut panel = InventoryPanel::default();
        panel.set_open(true);
        assert_eq!(panel.activate(&inventory, Location::Bag { column: 0, row: 1 }), None);
        assert_eq!(panel.selected_item(&inventory), Some(42));
        // The server cursor now holds another item (id 50, not in the bag): one cursor, no local carry.
        panel.set_server_cursor(Some(ServerCursor { id: 50, size: Some([1, 1]) }));
        assert_eq!(panel.selected_item(&inventory), None);
        assert_eq!(panel.take_cursor_place(), None);
        assert_eq!(panel.activate(&inventory, Location::Bag { column: 3, row: 1 }), None);
        assert_eq!(panel.selected_item(&inventory), None, "no pick while the server holds a cursor item");
        // The click asks to place the cursor item instead (the host checks the target), once.
        assert_eq!(panel.take_cursor_place(), Some(CursorPlace { item_id: 50, to: Location::Bag { column: 3, row: 1 } }));
        assert_eq!(panel.take_cursor_place(), None);
        assert_eq!(panel.activate(&inventory, Location::Equipment(1)), None);
        assert_eq!(panel.take_cursor_place(), Some(CursorPlace { item_id: 50, to: Location::Equipment(1) }));
        assert_eq!(panel.activate(&inventory, Location::Equipment(16)), None, "not a panel location");
        assert_eq!(panel.take_cursor_place(), None);
        assert_eq!(panel.to_belt(&inventory, Location::Bag { column: 3, row: 1 }), None, "Shift + click: no belt move");
        // A cleared server cursor drops an untaken request.
        let _ = panel.activate(&inventory, Location::Bag { column: 5, row: 0 });
        panel.set_server_cursor(None);
        assert_eq!(panel.take_cursor_place(), None);
        assert_eq!(panel.use_item(&inventory, Location::Bag { column: 3, row: 1 }, &|_| true).map(|u| u.item_id), Some(41), "use is the server's check (it refuses with a cursor item)");
        // The server cursor is empty again: picks work.
        panel.set_server_cursor(None);
        assert_eq!(panel.activate(&inventory, Location::Bag { column: 3, row: 1 }), None);
        assert_eq!(panel.selected_item(&inventory), Some(41));
        assert_eq!(items[0].location, Location::Bag { column: 3, row: 1 }, "nothing moved");
    }

    #[test]
    fn placement_verdicts_follow_the_click_rule_for_both_carries() {
        let ring_slot = Location::Equipment(body_loc::LEFT_RING);
        let items = [
            Item { id: 1, label: "Hand Axe", size: [1, 3], location: Location::Bag { column: 0, row: 0 }, icon: None },
            Item { id: 2, label: "Potion", size: [1, 1], location: Location::Bag { column: 3, row: 1 }, icon: None },
            Item { id: 3, label: "Ring", size: [1, 1], location: ring_slot, icon: None },
            Item { id: 4, label: "Gem", size: [1, 1], location: Location::Bag { column: 3, row: 3 }, icon: None },
        ];
        let inventory = Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &items };
        let mut panel = InventoryPanel::default();
        let bag = |column, row| Location::Bag { column, row };
        assert_eq!(panel.placement(&inventory, bag(5, 0)), None, "closed panel");
        panel.set_open(true);
        assert_eq!(panel.placement(&inventory, bag(5, 0)), None, "nothing carried");
        // Local carry (the axe): the verdict is the click's rule, and every accepted target is requested.
        let _ = panel.activate(&inventory, bag(0, 1));
        assert_eq!(panel.selected_item(&inventory), Some(1));
        let cases = [
            (bag(0, 1), Verdict::Accepted),          // overlaps only its own cells
            (bag(4, 0), Verdict::Accepted),          // free
            (bag(3, 0), Verdict::Swap),              // covers the potion only: place or swap (0x1F)
            (bag(3, 1), Verdict::Rejected),          // covers the potion and the gem
            (bag(9, 2), Verdict::Rejected),          // rows 2..5 of 4
            (Location::Equipment(body_loc::RIGHT_ARM), Verdict::Accepted),
            (ring_slot, Verdict::Swap),              // occupied (items): the host swaps (0x1D), the ring reaches the cursor
        ];
        for (target, verdict) in cases {
            assert_eq!(panel.placement(&inventory, target), Some(verdict), "{target:?}");
            let mut probe = InventoryPanel::default();
            probe.set_open(true);
            let _ = probe.activate(&inventory, bag(0, 1));
            assert_eq!(probe.activate(&inventory, target).is_some(), verdict != Verdict::Rejected, "click agrees: {target:?}");
            assert_eq!(probe.selected_item(&inventory), Some(1), "no switch: {target:?}");
        }
        assert_eq!(panel.placement(&inventory, bag(10, 0)), None, "not a panel location");
        assert_eq!(panel.placement(&inventory, Location::Equipment(16)), None, "not a panel location");
        // Server cursor item, 2 x 2 (id 50): the host planner's footprint rule; occupied body locations swap.
        panel.set_server_cursor(Some(ServerCursor { id: 50, size: Some([2, 2]) }));
        assert_eq!(panel.placement(&inventory, bag(0, 0)), Some(Verdict::Swap), "covers the axe only (not the carried item here)");
        assert_eq!(panel.placement(&inventory, bag(1, 0)), Some(Verdict::Accepted));
        assert_eq!(panel.placement(&inventory, bag(2, 1)), Some(Verdict::Swap), "covers the potion only");
        assert_eq!(panel.placement(&inventory, bag(3, 2)), Some(Verdict::Swap), "covers the gem only");
        assert_eq!(panel.placement(&inventory, bag(9, 0)), Some(Verdict::Rejected), "right edge");
        assert_eq!(panel.placement(&inventory, bag(8, 2)), Some(Verdict::Accepted), "bottom-right corner");
        assert_eq!(panel.placement(&inventory, Location::Equipment(body_loc::HEAD)), Some(Verdict::Accepted));
        assert_eq!(panel.placement(&inventory, ring_slot), Some(Verdict::Swap));
        // A body location the host's planner does not take (a host slot list beyond the panel's ten).
        let wider = [BODY_SLOTS.as_slice(), &[EquipmentSlot { id: 11, label: "rarm2" }]].concat();
        let wide = Inventory { equipment: &wider, ..inventory };
        assert_eq!(panel.placement(&wide, Location::Equipment(11)), Some(Verdict::Rejected));
        // A 1 x 3 cursor item over the potion and the gem: two items, no swap.
        panel.set_server_cursor(Some(ServerCursor { id: 50, size: Some([1, 3]) }));
        assert_eq!(panel.placement(&inventory, bag(3, 1)), Some(Verdict::Rejected), "covers the potion and the gem");
        assert_eq!(panel.placement(&inventory, bag(3, 0)), Some(Verdict::Swap), "covers the potion only");
        // Unknown size: the host refuses a bag place (a failed 0x18 aborts the client); body locations still work.
        panel.set_server_cursor(Some(ServerCursor { id: 50, size: None }));
        assert_eq!(panel.placement(&inventory, bag(5, 0)), Some(Verdict::Rejected));
        assert_eq!(panel.placement(&inventory, Location::Equipment(body_loc::HEAD)), Some(Verdict::Accepted));
        panel.set_server_cursor(None);
        assert_eq!(panel.placement(&inventory, bag(5, 0)), None);
        assert_eq!((panel.placement_feedback(), panel.feedback_style), (None, None), "no frame drawn, no style by default");
    }

    #[test]
    fn the_served_bag_is_10_by_4_vanilla_or_10_by_6_extended() {
        let item = |id: u32, size: [u8; 2], column: u8, row: u8| Item { id, label: "item", size, location: Location::Bag { column, row }, icon: None };
        let items = [item(1, [2, 2], 0, 0), item(2, [1, 3], 9, 3)];
        let vanilla = Inventory { size: GridDims::BACKPACK.cells(), equipment: &BODY_SLOTS, items: &items[..1] };
        let extended = Inventory { size: [10, 6], equipment: &BODY_SLOTS, items: &items };
        assert_eq!((vanilla.dims(), extended.dims()), (GridDims::new(10, 4), GridDims::new(10, 6)));
        let bag = |column, row| Location::Bag { column, row };
        for (inventory, edge, below) in [(&vanilla, bag(9, 3), bag(0, 4)), (&extended, bag(9, 5), bag(0, 6))] {
            assert!(inventory.has_location(edge), "last cell");
            assert!(!inventory.has_location(below), "first cell below the grid");
            assert!(!inventory.has_location(bag(10, 0)), "first cell right of the grid");
        }
        assert!(inventory_has_room(&vanilla, [1, 3], bag(5, 1)) && !inventory_has_room(&vanilla, [1, 3], bag(5, 2)), "a 1 x 3 item needs rows 1..4 of 4");
        assert!(inventory_has_room(&extended, [1, 3], bag(5, 3)), "rows 3..6 exist only in 10 x 6");
        assert!(inventory_has_room(&extended, [2, 2], bag(7, 4)) && !inventory_has_room(&extended, [2, 2], bag(7, 5)));
        assert!(!inventory_has_room(&extended, [1, 1], bag(9, 3)), "item 2 occupies (9, 3)..(9, 5)");
        assert!(!inventory_has_room(&extended, [1, 1], bag(9, 5)), "item 2's last cell");
        assert!(inventory_has_room(&extended, [1, 1], bag(8, 5)));
        assert!(!inventory_has_room(&extended, [0, 1], bag(0, 5)), "an empty footprint never fits");
    }

    fn inventory_has_room(inventory: &Inventory<'_>, size: [u8; 2], at: Location) -> bool {
        inventory.fits(&Item { id: 99, label: "probe", size, location: at, icon: None }, at)
    }

    #[test]
    fn a_taller_served_bag_extends_the_panel_rect_and_hover_rows() {
        use crate::inventory_layout::GridLayout;
        let layout = InventoryLayout {
            variant: Variant::Expansion,
            anchor: [0., 0.],
            panel_scale: 1.,
            rect: LRect { x: 0., y: 0., w: 1162., h: 1507. },
            click_catcher: LRect { x: 0., y: 0., w: 1162., h: 1507. },
            background: None,
            hinge: None,
            title: None,
            gold_amount: None,
            gold_button: None,
            send_stash_button: None,
            inv_tabs_button: None,
            close: None,
            grid: GridLayout { origin: [93., 897.], cells: [10, 4], cell: [98., 98.], scale: 1., gem_socket: None },
            slots: Vec::new(),
            swap: None,
        };
        let extent = [3840., 2160.];
        let vanilla = layout.bounds_for(extent, GridDims::BACKPACK);
        let extended = layout.bounds_for(extent, GridDims::new(10, 6));
        assert_eq!((vanilla.w, vanilla.h), (1162., 1507.));
        assert_eq!((extended.w, extended.h), (1162., 1507. + 196.), "two more 98 unit rows");
        assert_eq!((extended.x, extended.y), (vanilla.x, vanilla.y));
        let (x, y) = (93. + 98. * 9.5, 897. + 98. * 5.5);
        assert_eq!(layout.bag_target_at(extent, [10, 6], [x, y], [1, 1]), Some((9, 5)), "row 5 of the extended bag");
        assert_eq!(layout.bag_target_at(extent, [10, 4], [x, y], [1, 1]), None, "the same point misses a 10 x 4 bag");
    }

    #[test]
    fn the_centred_footprint_clamps_to_the_grid() {
        let first = Rect::new(100., 50., 10., 10.);
        let cells = [10, 4];
        // A 1 x 3 item over cell (5, 1): the footprint starts at (5, 0); over (5, 3): clamped to row 1.
        assert_eq!(centred_footprint([155., 65.], first, [1, 3], cells), (5, 0));
        assert_eq!(centred_footprint([155., 85.], first, [1, 3], cells), (5, 1));
        // A 2 x 2 item: the cell edge under the pointer splits the footprint; the left and right edges clamp.
        assert_eq!(centred_footprint([150., 60.], first, [2, 2], cells), (4, 0));
        assert_eq!(centred_footprint([101., 51.], first, [2, 2], cells), (0, 0));
        assert_eq!(centred_footprint([199., 89.], first, [2, 2], cells), (8, 2));
        assert_eq!(cell_under([155., 65.], first, cells), Some((5, 1)));
        assert_eq!(cell_under([99., 65.], first, cells), None);
        assert_eq!(cell_under([200., 65.], first, cells), None);
        assert_eq!(cell_under([155., 90.], first, cells), None);
    }

    #[test]
    fn shift_click_to_belt_only_for_a_stored_item_with_nothing_carried() {
        let items = [
            Item { id: 31, label: "Minor Healing Potion", size: [1, 1], location: Location::Bag { column: 3, row: 1 }, icon: None },
            Item { id: 32, label: "Hand Axe", size: [1, 3], location: Location::Bag { column: 0, row: 0 }, icon: None },
            Item { id: 33, label: "Ring", size: [1, 1], location: Location::Equipment(body_loc::LEFT_RING), icon: None },
        ];
        let inventory = Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &items };
        let mut panel = InventoryPanel::default();
        let potion = Location::Bag { column: 3, row: 1 };
        assert_eq!(panel.to_belt(&inventory, potion), None, "closed panel");
        panel.set_open(true);
        assert_eq!(panel.to_belt(&inventory, potion), Some(31));
        assert_eq!(panel.to_belt(&inventory, Location::Bag { column: 0, row: 2 }), Some(32), "any footprint cell; the guard checks beltable");
        assert_eq!(panel.to_belt(&inventory, Location::Bag { column: 5, row: 0 }), None, "empty cell");
        assert_eq!(panel.to_belt(&inventory, Location::Bag { column: 10, row: 0 }), None, "outside the grid");
        assert_eq!(panel.to_belt(&inventory, Location::Equipment(body_loc::LEFT_RING)), None, "0x63 takes stored items only");
        assert_eq!(panel.activate(&inventory, Location::Bag { column: 0, row: 1 }), None);
        assert_eq!(panel.to_belt(&inventory, potion), None, "item on the cursor");
        panel.to_belt = Some(31);
        panel.set_open(false);
        assert_eq!(panel.take_to_belt(), None, "closing drops an untaken request");
        assert_eq!(items[0].location, potion, "nothing moved");
    }

    #[test]
    fn socket_pictures_follow_the_item_across_a_move_and_leave_unknown_sockets_out() {
        use crate::inventory_layout::{GridLayout, SlotLayout};
        // An authored layout with the installed grid values and socket picture name (`$ItemCellSize` 98).
        let socket = Some("PANEL\\gemsocket".to_owned());
        let slot = |name: &str, body_loc: u8, rect: LRect, gem_socket: Option<String>| SlotLayout {
            name: name.to_owned(),
            body_loc,
            rect,
            cell: [98., 98.],
            scale: 1.,
            background: None,
            background_frame: 0,
            background_offset: [0., 0.],
            item_offset: [0., 0.],
            gem_socket,
        };
        let layout = InventoryLayout {
            variant: Variant::Classic,
            anchor: [0., 0.],
            panel_scale: 1.,
            rect: LRect::default(),
            click_catcher: LRect::default(),
            background: None,
            hinge: None,
            title: None,
            gold_amount: None,
            gold_button: None,
            send_stash_button: None,
            inv_tabs_button: None,
            close: None,
            grid: GridLayout { origin: [93., 897.], cells: [10, 4], cell: [98., 98.], scale: 1., gem_socket: socket.clone() },
            slots: vec![
                slot("slot_head", body_loc::HEAD, LRect { x: 600., y: 40., w: 216., h: 216. }, socket.clone()),
                slot("slot_neck", body_loc::NECK, LRect { x: 840., y: 80., w: 98., h: 98. }, None),
            ],
            swap: None,
        };
        // The installed `PANEL\gemsocket` is 98 x 98.
        let plan = |panel: &InventoryPanel, inventory: &Inventory<'_>, id: u32, count: usize| {
            panel.socket_area(&layout, inventory, id).and_then(|at| socket_rects(at.area, at.size, count, [98., 98.]).map(|r| (at.sheet, r)))
        };
        let spot = |x: f32, y: f32| LRect { x, y, w: 98., h: 98. };
        let cap = |location: Location| Item { id: 7, label: "Cap", size: [2, 2], location, icon: Some("items/armor/helmet/cap") };
        let amulet = Item { id: 8, label: "Amulet", size: [1, 1], location: Location::Equipment(body_loc::NECK), icon: None };
        let ruby = "items/misc/gem/chipped_ruby";
        let pictures = [SocketPicture::Filled(Some(ruby)), SocketPicture::Empty];

        let before = [cap(Location::Bag { column: 0, row: 0 }), amulet];
        let inventory = Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &before };
        let mut panel = InventoryPanel::default();
        assert_eq!(plan(&panel, &inventory, 7, 2), None, "closed panel");
        panel.set_open(true);
        assert_eq!(
            panel.socket_area(&layout, &inventory, 7),
            Some(SocketArea { sheet: "PANEL\\gemsocket", area: LRect { x: 93., y: 897., w: 196., h: 196. }, size: [2, 2] })
        );
        // 2 sockets on a 2 x 2 item: one column in the middle at a quarter and three quarters of the height.
        let start = vec![spot(142., 897.), spot(142., 995.)];
        assert_eq!(plan(&panel, &inventory, 7, 2), Some(("PANEL\\gemsocket", start.clone())));
        assert_eq!(socket_layers(&start, &pictures), [(start[0], Some(ruby)), (start[1], None)], "filled and empty socket");

        // The item moved two columns right and one row down: the same sockets move with it.
        let after = [cap(Location::Bag { column: 2, row: 1 }), amulet];
        let inventory = Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &after };
        let moved = vec![spot(338., 995.), spot(338., 1093.)];
        assert_eq!(plan(&panel, &inventory, 7, 2), Some(("PANEL\\gemsocket", moved.clone())));
        assert_eq!(socket_layers(&moved, &pictures), [(moved[0], Some(ruby)), (moved[1], None)], "both sockets kept across the move");
        // A filler not received yet, or without a picture, is drawn as nothing, never as an empty socket.
        assert_eq!(socket_layers(&moved, &[SocketPicture::Unknown, SocketPicture::Empty]), [(moved[1], None)]);
        assert_eq!(socket_layers(&moved, &[SocketPicture::Filled(None), SocketPicture::Empty]), [(moved[1], None)]);
        // No arrangement or an item the panel does not have: nothing placed by guess.
        assert_eq!(plan(&panel, &inventory, 7, 7), None);
        assert_eq!(plan(&panel, &inventory, 9, 2), None);

        // Equipped: the item's cells centred in the slot; a slot without `gemSocketFilename` draws no sockets.
        let worn = [cap(Location::Equipment(body_loc::HEAD)), amulet];
        let inventory = Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &worn };
        assert_eq!(plan(&panel, &inventory, 7, 2), Some(("PANEL\\gemsocket", vec![spot(659., 50.), spot(659., 148.)])));
        assert_eq!(plan(&panel, &inventory, 8, 1), None, "neck slot has no socket picture");
        assert_eq!(slot_footprint(LRect { x: 600., y: 40., w: 216., h: 216. }, [2, 2], [0., 0.]), None, "no cell size");

        // While an item is carried no socket is drawn (module note).
        let inventory = Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &after };
        assert_eq!(panel.activate(&inventory, Location::Bag { column: 3, row: 2 }), None);
        assert_eq!(panel.selected_item(&inventory), Some(7));
        assert_eq!(plan(&panel, &inventory, 7, 2), None, "carried");
    }

    #[test]
    fn retail_staff_and_runeword_socket_positions_follow_wire_order() {
        let area = LRect { x: 0., y: 0., w: 98., h: 294. };
        let origins = |area, size, count| socket_rects(area, size, count, [98., 98.])
            .unwrap().into_iter().map(|r| [r.x, r.y]).collect::<Vec<_>>();
        assert_eq!(origins(area, [1, 3], 2), [[0., 49.], [0., 147.]]);
        let area = LRect { w: 196., h: 392., ..area };
        // Amn, Ral, Mal, Ist, Ohm in the Call to Arms reference.
        assert_eq!(
            origins(area, [2, 4], 5),
            [[49., 147.], [0., 49.], [98., 245.], [0., 245.], [98., 49.]],
        );
    }

    /// AUTHORED strips have a second frame so an incorrect frame index remains visible in the source rect.
    /// Only the font files come from the installation, as required by the UI constructor.
    #[test]
    fn inventory_item_and_socket_draw_use_frame_zero_of_the_selected_sheet() {
        use crate::assets::{Assets, Files, GameReader, Sheet, FONT_EXOCET, FONT_FORMAL};
        use crate::draw::Tex;
        use crate::text::Fonts;
        use crate::ui::{Input, UiState};

        let reader = GameReader::new().expect("the installed game files");
        let fonts = [FONT_EXOCET, FONT_FORMAL].map(|path| reader.read(path).unwrap()).to_vec();
        let assets = Assets::synthetic(Default::default(), fonts, Default::default());
        let mut fonts = Fonts::new(&assets).unwrap();

        let ring = "items/misc/ring/ring3";
        let jewel = "items/misc/gem/perfect_diamond6";
        let socket = "PANEL/gemsocket";
        for name in [ring, jewel, socket] {
            assets.insert_sheet(name, Sheet::solid(name, 4, 4, 2, [255; 4]));
        }
        let mut state = UiState::default();
        let input = Input::default();
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        let location = Location::Bag { column: 0, row: 0 };
        let item = Item { id: 1, label: "Ring", size: [1, 1], location, icon: Some(ring) };
        draw_item_styled(&mut ui, &item, Rect::new(50., 50., 49., 49.), false, ItemVisual::default());
        let spot = SocketArea { sheet: socket, area: LRect { x: 100., y: 100., w: 98., h: 98. }, size: [1, 1] };
        assert_eq!(draw_socket_area(&mut ui, [0., 0.], spot, 1., &[SocketPicture::Filled(Some(jewel))]), 2);
        assert_eq!(draw_socket_area(&mut ui, [0., 0.], spot, 1., &[SocketPicture::Filled(Some("missing-filler"))]), 0);
        let draw = ui.finish().0;
        assert_eq!(draw.quads.len(), 3);
        for (quad, name) in draw.quads.iter().zip([ring, socket, jewel]) {
            assert!(matches!(&quad.tex, Tex::Sheet(sheet) if sheet.name == name));
            assert_eq!(quad.src, [0., 0., 4., 4.], "{name} uses frame zero");
            assert_eq!(quad.tint[3], if name == socket { 0.25 } else { 1. });
        }
    }

    /// Retail screenshots 01 / 03 (2026-12-11): stored blue, unusable red, hover green from the installed act palette;
    /// MEASURED retail over black (9, 2, 28), (38, 2, 2), (12, 29, 9) vs these entries at 63/255.
    #[test]
    fn installed_act_palettes_give_the_retail_cell_fills() {
        use crate::assets::{Assets, GameReader};
        let assets = Assets::load(Box::new(GameReader::new().expect("the installed game files"))).unwrap();
        let rgba = |r: f32, g: f32, b: f32| [r / 255., g / 255., b / 255., 63. / 255.];
        let act1 = CellFills::of_act(&assets, 0).expect("Act I palette");
        assert_eq!(act1, CellFills { hover: rgba(24., 100., 8.), swap: rgba(112., 132., 56.), unusable: rgba(144., 0., 0.), stored: rgba(24., 0., 104.) });
        assert_eq!(act1.feedback(), FeedbackStyle { accepted: act1.hover, swap: act1.swap, rejected: act1.unusable });
        for act in 0..5 {
            let fills = CellFills::of_act(&assets, act).expect("act palette");
            assert_eq!(fills.unusable, rgba(144., 0., 0.), "Act {}", act + 1);
            // Blended over the measured retail background (4, 4, 4): within 2 of the measured retail blue and red.
            let over = |c: [f32; 4]| [0, 1, 2].map(|i| (c[i] * 255. * c[3] + 4. * (1. - c[3])).round() as i32);
            // The retail blue was measured in Act I (the Rogue camp of screenshots 14 - 16); the other acts' nearest
            // entries differ (an Act II / III entry blends to (3, 3, 25)): only Act I is checked against it.
            if act == 0 {
                assert!(over(fills.stored).iter().zip([9, 2, 28]).all(|(a, b)| (a - b).abs() <= 2), "{:?}", over(fills.stored));
            }
            assert!(over(fills.unusable).iter().zip([38, 2, 2]).all(|(a, b)| (a - b).abs() <= 2), "{:?}", over(fills.unusable));
        }
        let mut panel = InventoryPanel::default();
        panel.follow_act_palette(&assets, None);
        assert_eq!(panel.fills(), Some(act1), "an unknown act uses Act I");
    }

    #[test]
    fn hd_item_paths_become_layout_sprite_names() {
        assert_eq!(icon_sheet("data/hd/global/ui/items/weapon/axe/hand_axe.sprite"), Some("items/weapon/axe/hand_axe"));
        assert_eq!(crate::assets::sprite_path(icon_sheet("data/hd/global/ui/items/misc/ring/ring.sprite").unwrap()), "data/hd/global/ui/items/misc/ring/ring.sprite");
        assert_eq!(icon_sheet("data/hd/global/ui/panel/gemsocket.sprite"), None);
        assert_eq!(icon_sheet("data/global/items/invaxe.dc6"), None);
    }

    #[test]
    fn installed_inventory_hit_and_carry_share_grid_edges() {
        use crate::{assets::{Assets, GameReader}, draw::Tex, text::Fonts, ui::{Input, UiState}};
        use std::sync::Arc;

        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let axe = "items/weapon/axe/hand_axe";
        let tome = "items/misc/book/town_portal_book";
        let cap = "items/armor/helmet/cap_hat";
        let plate = "items/armor/armor/breast_plate";
        for (name, size) in [(axe, [98, 294]), (tome, [98, 196]), (cap, [196, 196]), (plate, [196, 294])] {
            let s = assets.sheet(name).expect(name);
            assert_eq!(([s.frame_w, s.h], s.frames), (size, 1), "{name}");
        }
        let axe_sheet = assets.sheet(axe).unwrap();
        let plate_sheet = assets.sheet(plate).unwrap();
        let bag = |column, row| Location::Bag { column, row };
        let items = [
            Item { id: 11, label: "Hand Axe", size: [1, 3], location: bag(5, 0), icon: Some(axe) },
            Item { id: 12, label: "Tome of Town Portal", size: [1, 2], location: bag(6, 1), icon: Some(tome) },
            Item { id: 13, label: "Cap", size: [2, 2], location: bag(2, 0), icon: Some(cap) },
        ];
        let inventory = Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &items };
        let usable = |id| id == 12;
        let held = cursor_item::CursorItem { id: 14, label: "Breast Plate", size: Some([2, 3]), icon: Some(plate) };
        let close = |a: [f32; 4], b: [f32; 4]| {
            assert!(a.into_iter().zip(b).all(|(x, y)| (x - y).abs() < 0.001), "{a:?} vs {b:?}");
        };
        for variant in [Variant::Classic, Variant::Expansion] {
            let layout = InventoryLayout::load(&assets, variant).unwrap();
            assert_eq!((layout.grid.cells, layout.grid.cell), ([10, 4], [98., 98.]));
            assert_eq!(cursor_item::cell_size(&assets), Some(layout.grid.cell));
            for (w, h) in [(1920, 1080), (2560, 1440)] {
                let scale = h as f32 / crate::ui::LAYOUT_HEIGHT;
                let origin = [layout.anchor[0] * w as f32 + layout.rect.x * scale, layout.anchor[1] * h as f32 + layout.rect.y * scale];
                let edge = |c, r| {
                    let cell = layout.grid.footprint(c, r, [1, 1]);
                    [origin[0] + cell.x * scale, origin[1] + cell.y * scale]
                };
                let centre = |c, r| {
                    let [x, y] = edge(c, r);
                    let [right, bottom] = edge(c + 1, r + 1);
                    [x + (right - x) * 0.5, y + (bottom - y) * 0.5]
                };
                let frame = PanelFrame { inventory: &inventory, gold: None, weapon_set: None };
                let mut anchor_panel = InventoryPanel::default();
                anchor_panel.set_open(true);
                let mut anchor_state = UiState::default();
                for cursor in [centre(2, 0), centre(3, 1)] {
                    let input = Input { cursor, ..Default::default() };
                    let mut ui = Ui::new(&assets, &mut fonts, &input, &mut anchor_state, w, h);
                    anchor_panel.draw(&mut ui, &layout, &frame);
                    let anchor = anchor_panel.hovered_bag_tooltip_anchor(&ui, &layout, &inventory, 13).unwrap();
                    let [x, y] = edge(2, 0);
                    close([anchor.x, anchor.y, anchor.w, anchor.h], [x, y, 196. * scale, 196. * scale]);
                    assert!(anchor_panel.hovered_bag_tooltip_anchor(&ui, &layout, &inventory, 12).is_none());
                    let sockets = [SocketPicture::Empty, SocketPicture::Unknown];
                    assert_eq!(anchor_panel.draw_sockets(&mut ui, &layout, &inventory, 13, &sockets), 1);
                    let tip = crate::item_tooltip::place(anchor, 100., 2, 20., [0.; 4], w as f32, h as f32);
                    close([tip.center()[0], tip.bottom(), tip.w, tip.h], [anchor.center()[0], y, 100., 40.]);
                }
                let mut state = UiState::default();
                let mut run = |panel: &mut InventoryPanel, cursor, click, secondary_pressed, server_held| {
                    let panel_input = PanelInput { secondary_pressed, usable: &usable };
                    if click {
                        let press = Input { cursor, down: true, pressed: true, ..Default::default() };
                        let mut ui = Ui::new(&assets, &mut fonts, &press, &mut state, w, h);
                        assert_eq!(panel.draw_with_input(&mut ui, &layout, &frame, panel_input), None);
                    }
                    let input = Input { cursor, released: click, ..Default::default() };
                    let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, w, h);
                    let event = panel.draw_with_input(&mut ui, &layout, &frame, panel_input);
                    if server_held {
                        assert!(cursor_item::draw(&mut ui, Some(&held)).is_some());
                    }
                    (event, ui.finish().0)
                };
                let mut panel = InventoryPanel::default();
                panel.set_open(true);
                // Hit the Cap through the bottom-right of its 2 x 2 footprint.
                assert_eq!(run(&mut panel, centre(3, 1), true, false, false).0, None);
                assert_eq!(panel.hovered_item(), Some(13));
                assert_eq!(panel.selected_item(&inventory), Some(13));
                panel.set_open(false);
                panel.set_open(true);

                let seam_left = edge(6, 2)[0];
                let seam_right = edge(7, 2)[0];
                let y = centre(6, 2)[1];
                // Exact leading edge and the last representable pixel coordinate before the trailing edge.
                for x in [seam_left, seam_right.next_down()] {
                    let pointer = [x, y];
                    let event = run(&mut panel, pointer, false, true, false).0;
                    assert_eq!(panel.hovered_item(), Some(12), "{variant:?} {w}x{h} {pointer:?}");
                    assert_eq!(event, Some(PanelEvent::Use(UseRequest { item_id: 12, from: bag(6, 1) })));
                    assert_eq!(run(&mut panel, pointer, true, false, false).0, None);
                    assert_eq!(panel.selected_item(&inventory), Some(12));
                    panel.set_open(false);
                    panel.set_open(true);
                }
                let [left, top] = edge(0, 0);
                let [right, bottom] = edge(10, 4);
                let top_left = [left + 0.25, top + 0.25];
                let bottom_right = [right - 0.25, bottom - 0.25];
                let outside = [[right, bottom - 0.25], [right - 0.25, bottom]];
                let axe_bottom = centre(5, 2);
                let (_, list) = run(&mut panel, axe_bottom, true, false, false);
                assert_eq!((panel.hovered_item(), panel.selected_item(&inventory)), (Some(11), Some(11)));
                let [x, y] = edge(5, 0);
                let stored = list.quads.iter().find(|q| matches!(&q.tex, Tex::Sheet(s) if Arc::ptr_eq(s, &axe_sheet))).unwrap();
                close(stored.dst, [x, y, 98. * scale, 294. * scale]);

                for (pointer, to, verdict) in [
                    (top_left, bag(0, 0), Verdict::Accepted),
                    (bottom_right, bag(9, 1), Verdict::Accepted),
                    ([seam_left, centre(6, 3)[1]], bag(6, 1), Verdict::Swap),
                ] {
                    let (event, list) = run(&mut panel, pointer, true, false, false);
                    let feedback = panel.placement_feedback().unwrap();
                    assert_eq!((feedback.to, feedback.verdict), (to, verdict), "{variant:?} {w}x{h} {pointer:?}");
                    assert_eq!(event, Some(PanelEvent::Move(MoveRequest { item_id: 11, from: bag(5, 0), to })));
                    let sprite = list.quads.iter().find(|q| matches!(&q.tex, Tex::Sheet(s) if Arc::ptr_eq(s, &axe_sheet))).unwrap();
                    close(sprite.dst, [pointer[0] - 49. * scale, pointer[1] - 147. * scale, 98. * scale, 294. * scale]);
                }
                for pointer in outside {
                    assert_eq!(run(&mut panel, pointer, true, false, false).0, None);
                    assert_eq!(panel.placement_feedback(), None, "the right and bottom edges are outside the bag");
                }

                panel.set_server_cursor(Some(ServerCursor { id: held.id, size: held.size }));
                assert_eq!(panel.selected_item(&inventory), None);
                for (pointer, column, row) in [(top_left, 0, 0), (bottom_right, 8, 1)] {
                    let (event, list) = run(&mut panel, pointer, true, false, true);
                    assert_eq!(event, None);
                    let to = bag(column, row);
                    assert_eq!(panel.take_cursor_place(), Some(CursorPlace { item_id: held.id, to }));
                    let feedback = panel.placement_feedback().unwrap();
                    assert_eq!((feedback.to, feedback.verdict), (to, Verdict::Accepted));
                    let [x, y] = edge(column, row);
                    let [r, b] = edge(column + 2, row + 3);
                    close(feedback.area.arr(), [x, y, r - x, b - y]);
                    let sprite = list.quads.iter().find(|q| matches!(&q.tex, Tex::Sheet(s) if Arc::ptr_eq(s, &plate_sheet))).unwrap();
                    close(sprite.dst, [pointer[0] - 98. * scale, pointer[1] - 147. * scale, 196. * scale, 294. * scale]);
                }
                for pointer in outside {
                    assert_eq!(run(&mut panel, pointer, true, false, true).0, None);
                    assert_eq!((panel.placement_feedback(), panel.take_cursor_place()), (None, None));
                }
            }
        }
    }

    #[test]
    fn installed_equipment_hover_fill_and_anchor_follow_the_visible_item() {
        use crate::assets::{Assets, GameReader};
        use crate::draw::Tex;
        use crate::text::Fonts;
        use crate::ui::{Input, UiState};

        let assets = Assets::load(Box::new(GameReader::new().expect("the installed game files"))).unwrap();
        let layout = InventoryLayout::load(&assets, Variant::Expansion).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let mut panel = InventoryPanel::default();
        panel.set_open(true);
        panel.follow_act_palette(&assets, Some(0));
        let fills = panel.fills().unwrap();
        let items = [
            Item { id: 9, label: "Cracked Sash", size: [2, 1], location: Location::Equipment(body_loc::BELT), icon: None },
            Item { id: 10, label: "Short Sword", size: [1, 3], location: Location::Equipment(body_loc::RIGHT_ARM), icon: Some("items/weapon/sword/short_sword") },
        ];
        let inventory = Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &items };
        let frame = PanelFrame { inventory: &inventory, gold: None, weapon_set: Some(WeaponSet::One) };
        let slot = |loc| layout.transform([1920., 1080.]).rect(layout.slot(loc).unwrap().rect);
        let (belt, arm, empty) = (slot(body_loc::BELT), slot(body_loc::RIGHT_ARM), slot(body_loc::LEFT_ARM));
        let hover = |r: Rect| Input { cursor: r.center(), ..Default::default() };
        let mut draw = |panel: &mut InventoryPanel, input: Input, area: Rect, id| {
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            assert_eq!(panel.draw(&mut ui, &layout, &frame), None);
            let anchor = panel.hovered_equipment_tooltip_anchor(&ui, &layout, &inventory, id);
            let colors: Vec<_> = ui.finish().0.quads.iter()
                .filter(|q| matches!(q.tex, Tex::White) && q.dst == area.arr())
                .map(|q| q.tint)
                .collect();
            (anchor, colors)
        };
        panel.set_red_items(vec![9]);
        assert_eq!(draw(&mut panel, hover(arm), arm, 10), (Some(arm), vec![fills.hover]));
        assert_eq!(draw(&mut panel, hover(arm), belt, 9), (None, vec![fills.unusable]));
        assert_eq!(draw(&mut panel, hover(belt), belt, 9), (Some(belt), vec![fills.hover]));
        panel.block_input(true);
        assert_eq!(draw(&mut panel, hover(belt), belt, 9), (None, vec![fills.unusable]));
        assert_eq!(panel.hovered_item(), None);
        panel.block_input(false);
        assert_eq!(draw(&mut panel, hover(empty), empty, 10), (None, vec![]));
        panel.set_red_slots(1 << body_loc::LEFT_ARM);
        panel.set_ghost_slot(Some((body_loc::LEFT_ARM, items[1].icon.unwrap().into())));
        assert_eq!(draw(&mut panel, hover(empty), empty, 10), (None, vec![fills.unusable]));
        assert_eq!(panel.hovered_item(), None);

        // Pick up the sword through a real press/release. Neither a local carry nor a confirmed
        // cursor may turn a swap target green or expose a tooltip, even with no known cursor size.
        draw(&mut panel, Input { pressed: true, down: true, ..hover(arm) }, arm, 10);
        draw(&mut panel, Input { released: true, ..hover(arm) }, arm, 10);
        assert_eq!(panel.selected_item(&inventory), Some(10));
        assert_eq!(draw(&mut panel, hover(arm), arm, 10), (None, vec![]));
        assert_eq!(panel.hovered_item(), None);
        for held in [None, Some(ServerCursor { id: 11, size: Some([2, 1]) }), Some(ServerCursor { id: 11, size: None })] {
            panel.set_server_cursor(held);
            assert_eq!(draw(&mut panel, hover(belt), belt, 9), (None, vec![fills.unusable]));
            assert_eq!(panel.hovered_item(), Some(9));
            let feedback = panel.placement_feedback().unwrap();
            assert_eq!((feedback.item_id, feedback.to, feedback.verdict), (held.map_or(10, |c| c.id), items[0].location, Verdict::Swap));
        }
        panel.set_server_cursor(None);
        assert_eq!(draw(&mut panel, hover(belt), belt, 9), (Some(belt), vec![fills.hover]));
        assert_eq!(panel.placement_feedback(), None);
    }

    #[test]
    fn installed_equipment_hover_tracks_resize_and_a_press_keeps_its_item_and_weapon_set() {
        use crate::assets::{Assets, GameReader};
        use crate::draw::Tex;
        use crate::text::Fonts;
        use crate::ui::{Input, UiState};

        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let axe = "items/weapon/axe/hand_axe";
        let sword = "items/weapon/sword/short_sword";
        let axe_sheet = assets.sheet(axe).expect("installed hand axe");
        let sword_sheet = assets.sheet(sword).expect("installed short sword");
        for sheet in [&axe_sheet, &sword_sheet] {
            assert_eq!([sheet.frame_w, sheet.h], [98, 294]);
        }

        let location = Location::Equipment(body_loc::RIGHT_ARM);
        let original = [Item { id: 10, label: "Hand Axe", size: [1, 3], location, icon: Some(axe) }];
        let replacement = [Item { id: 11, label: "Short Sword", size: [1, 3], location, icon: Some(sword) }];
        let initial = Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &original };
        let changed = Inventory { size: initial.size, equipment: initial.equipment, items: &replacement };
        let native = [1920, 1080];
        let resized = [1601, 1001];
        for variant in [Variant::Classic, Variant::Expansion] {
            let layout = InventoryLayout::load(&assets, variant).unwrap();
            let right = layout.slot(body_loc::RIGHT_ARM).unwrap().rect;
            let left = layout.slot(body_loc::LEFT_ARM).unwrap().rect;
            assert_eq!(right, LRect { x: 108., y: 232., w: 196., h: 392. });
            assert_eq!(left, LRect { x: 860., y: 232., w: 196., h: 392. });
            let area = |[w, h]: [u32; 2], slot: LRect| {
                let scale = h as f32 / crate::ui::LAYOUT_HEIGHT;
                let x = layout.anchor[0] * w as f32 + layout.rect.x * scale;
                let y = layout.anchor[1] * h as f32 + layout.rect.y * scale;
                Rect::new(x + slot.x * scale, y + slot.y * scale, slot.w * scale, slot.h * scale)
            };
            let native_at = area(native, right).center();
            let resized_area = area(resized, right);
            let resized_at = resized_area.center();
            let first = (variant == Variant::Expansion).then_some(WeaponSet::One);
            let mut state = UiState::default();
            let mut panel = InventoryPanel::default();
            panel.set_open(true);
            let hover = |cursor| Input { cursor, ..Default::default() };
            let press = |cursor| Input { cursor, pressed: true, down: true, ..Default::default() };
            let release = |cursor| Input { cursor, released: true, ..Default::default() };
            let mut draw = |panel: &mut InventoryPanel, inventory: &Inventory<'_>, set: Option<WeaponSet>, [w, h]: [u32; 2], input: Input| {
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, w, h);
                let frame = PanelFrame { inventory, gold: None, weapon_set: set };
                assert_eq!(panel.draw(&mut ui, &layout, &frame), None);
                ui.finish().0.quads
            };

            draw(&mut panel, &initial, first, native, press(native_at));
            assert_eq!(panel.hovered_item(), Some(10));
            draw(&mut panel, &initial, first, resized, release(resized_at));
            assert_eq!(panel.selected_item(&initial), Some(10), "same logical slot under the resized pointer");
            panel.set_open(false);
            panel.set_open(true);

            let quads = draw(&mut panel, &initial, first, resized, hover(resized_at));
            assert_eq!(panel.hovered_item(), Some(10));
            let rect = quads.iter().find(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(&s, &axe_sheet))).unwrap().dst;
            let scale = resized[1] as f32 / crate::ui::LAYOUT_HEIGHT;
            assert_eq!([rect[2], rect[3]], [98. * scale, 294. * scale]);
            assert!((rect[0] + rect[2] * 0.5 - resized_at[0]).abs() < 0.001);
            assert!((rect[1] + rect[3] * 0.5 - resized_at[1]).abs() < 0.001);
            for x in [resized_area.x, resized_area.right()] {
                draw(&mut panel, &initial, first, resized, hover([x, resized_at[1]]));
                assert_eq!(panel.hovered_item(), (x == resized_area.x).then_some(10), "half-open slot hit");
            }

            let second = first.map(|_| WeaponSet::Two);
            if variant == Variant::Expansion {
                draw(&mut panel, &initial, first, native, press(native_at));
                draw(&mut panel, &changed, first, resized, Input { cursor: resized_at, down: true, ..Default::default() });
                assert_eq!(panel.hovered_item(), Some(11), "equipped packets can arrive before the tab acknowledgment");
                draw(&mut panel, &changed, second, resized, release(resized_at));
                assert_eq!(panel.selected_item(&changed), None);
            }

            draw(&mut panel, &initial, first, native, press(native_at));
            if variant == Variant::Expansion {
                draw(&mut panel, &initial, second, resized, Input { cursor: resized_at, down: true, ..Default::default() });
                assert_eq!(panel.hovered_item(), Some(10), "confirmed tab can arrive before the equipped packet");
            }
            let quads = draw(&mut panel, &changed, second, resized, release(resized_at));
            assert!(quads.iter().any(|q| matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(&s, &sword_sheet))));
            assert_eq!(panel.hovered_item(), Some(11));
            assert_eq!(panel.selected_item(&changed), None, "the old release cannot pick the replacement");

            draw(&mut panel, &changed, second, resized, press(resized_at));
            draw(&mut panel, &changed, second, resized, release(resized_at));
            assert_eq!(panel.selected_item(&changed), Some(11), "a fresh press picks the current weapon");

            if variant == Variant::Expansion {
                panel.set_server_cursor(Some(ServerCursor { id: 12, size: Some([1, 3]) }));
                draw(&mut panel, &changed, second, resized, press(resized_at));
                draw(&mut panel, &changed, first, resized, Input { cursor: resized_at, down: true, ..Default::default() });
                draw(&mut panel, &changed, second, resized, release(resized_at));
                assert_eq!(panel.take_cursor_place(), None, "an observed set change retires the old placement press");
            }
        }
    }

    #[test]
    fn installed_inventory_placement_requires_a_press_for_the_current_carry_and_open_panel() {
        use crate::{assets::{Assets, GameReader}, text::Fonts, ui::{Input, LAYOUT_HEIGHT, UiState}};
        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let (w, h) = (1920, 1080);
        let scale = h as f32 / LAYOUT_HEIGHT;
        let bag = |column, row| Location::Bag { column, row };
        let from = bag(1, 0);
        let items = [
            Item { id: 11, label: "Breast Plate", size: [2, 3], location: from, icon: Some("items/armor/armor/breast_plate") },
            Item { id: 12, label: "Cap", size: [2, 2], location: bag(5, 2), icon: Some("items/armor/helmet/cap_hat") },
        ];
        let inventory = Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &items };
        let replacement_inventory = Inventory { items: &items[1..], ..inventory };
        let cap = ServerCursor { id: 101, size: Some([2, 2]) };
        let axe = ServerCursor { id: 102, size: Some([1, 3]) };

        for variant in [Variant::Classic, Variant::Expansion] {
            let layout = InventoryLayout::load(&assets, variant).unwrap();
            let centre = |area: LRect| [
                layout.anchor[0] * w as f32 + (layout.rect.x + area.x + area.w * 0.5) * scale,
                layout.anchor[1] * h as f32 + (layout.rect.y + area.y + area.h * 0.5) * scale,
            ];
            let plate_cell = centre(layout.grid.footprint(2, 2, [1, 1]));
            let cap_cell = centre(layout.grid.footprint(6, 3, [1, 1]));
            let edge = centre(layout.grid.footprint(9, 3, [1, 1]));
            let body = body_loc::TORSO;
            let body_cell = centre(layout.slot(body).unwrap().rect);
            let mut state = UiState::default();
            let mut draw = |panel: &mut InventoryPanel, contents, cursor, pressed, released| {
                let input = Input { cursor, down: pressed, pressed, released, ..Input::default() };
                let frame = PanelFrame { inventory: contents, gold: None, weapon_set: None };
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, w, h);
                panel.draw(&mut ui, &layout, &frame)
            };
            let mut panel = InventoryPanel::default();
            panel.set_open(true);
            assert_eq!(draw(&mut panel, &inventory, plate_cell, true, false), None);
            assert_eq!(draw(&mut panel, &inventory, plate_cell, false, true), None);
            assert_eq!(panel.selected_item(&inventory), Some(11), "pick through the plate's far cell");
            assert_eq!(draw(&mut panel, &inventory, edge, true, false), None);
            assert_eq!(
                draw(&mut panel, &inventory, edge, false, true),
                Some(PanelEvent::Move(MoveRequest { item_id: 11, from, to: bag(8, 1) })),
            );
            // A published removal during a local move must not turn the release into a pick of the other item.
            assert_eq!(draw(&mut panel, &inventory, cap_cell, true, false), None);
            assert_eq!(draw(&mut panel, &replacement_inventory, cap_cell, false, true), None);
            assert_eq!(panel.selected_item(&replacement_inventory), None);

            assert_eq!(draw(&mut panel, &inventory, cap_cell, true, false), None);
            panel.set_open(false);
            panel.set_open(true);
            assert_eq!(draw(&mut panel, &inventory, cap_cell, false, true), None);
            assert_eq!(panel.selected_item(&inventory), None, "reopening also retires the old local press");

            for (prior, next, point) in [
                (Some(cap), Some(axe), edge),
                (Some(cap), Some(axe), body_cell),
                (None, Some(axe), edge),
                (Some(cap), None, plate_cell),
                (Some(ServerCursor { size: None, ..cap }), Some(cap), edge),
            ] {
                panel.set_server_cursor(prior);
                assert_eq!(draw(&mut panel, &inventory, point, true, false), None);
                panel.set_server_cursor(next);
                assert_eq!(draw(&mut panel, &inventory, point, false, true), None);
                assert_eq!(panel.take_cursor_place(), None, "{variant:?} {prior:?} to {next:?}");
                assert_eq!(panel.selected_item(&inventory), None);
            }

            panel.set_server_cursor(Some(cap));
            assert_eq!(draw(&mut panel, &inventory, edge, true, false), None);
            panel.set_open(false);
            panel.set_open(true);
            panel.set_server_cursor(Some(cap));
            assert_eq!(draw(&mut panel, &inventory, edge, false, true), None);
            assert_eq!(panel.take_cursor_place(), None, "a reopened inventory needs a fresh press");

            assert_eq!(draw(&mut panel, &inventory, edge, true, false), None);
            panel.block_input(true);
            panel.block_input(false);
            assert_eq!(draw(&mut panel, &inventory, edge, false, true), None);
            assert_eq!(panel.take_cursor_place(), None, "a modal invalidates the press even if it closes before release");

            assert_eq!(draw(&mut panel, &inventory, edge, true, false), None);
            panel.set_server_cursor(Some(cap)); // The window republishes the same cursor during the click.
            assert_eq!(draw(&mut panel, &inventory, edge, false, true), None);
            assert_eq!(panel.placement_feedback().map(|feedback| feedback.to), Some(bag(8, 2)));
            assert_eq!(panel.take_cursor_place(), Some(CursorPlace { item_id: cap.id, to: bag(8, 2) }));
            assert_eq!(panel.take_cursor_place(), None);

            assert_eq!(draw(&mut panel, &inventory, edge, true, false), None);
            assert_eq!(draw(&mut panel, &inventory, edge, false, true), None);
            panel.set_server_cursor(Some(axe));
            assert_eq!(panel.take_cursor_place(), None, "a retired cursor id cannot keep an undrained request");

            assert_eq!(draw(&mut panel, &inventory, body_cell, true, false), None);
            assert_eq!(draw(&mut panel, &inventory, body_cell, false, true), None);
            let to = Location::Equipment(body);
            assert_eq!(panel.take_cursor_place(), Some(CursorPlace { item_id: axe.id, to }));
        }
    }

    /// Installed files (skipped without them): both layouts load, every panel sprite is installed, and a click
    /// sequence over the real rects selects, requests a move, swaps tabs and closes, without changing any item.
    #[test]
    fn installed_panels_draw_and_click_through_the_original_rects() {
        use crate::{assets::{Assets, GameReader}, text::Fonts, ui::{Input, UiState}};
        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let classic = InventoryLayout::load(&assets, Variant::Classic).unwrap();
        let expansion = InventoryLayout::load(&assets, Variant::Expansion).unwrap();
        assert!(classic.swap.is_none() && expansion.swap.is_some());
        for layout in [&classic, &expansion] {
            assert_eq!(layout.grid.origin, [93., 897.]);
            assert_eq!(layout.grid.cells, [10, 4]);
            assert_eq!(layout.grid.cell, [98., 98.]);
            assert_eq!(layout.slots.len(), 10);
        }
        let mut sheets: Vec<&str> = Vec::new();
        for l in [&classic, &expansion] {
            sheets.extend(l.background.as_ref().map(|b| b.sheet()));
            sheets.extend(l.hinge.as_ref().map(|i| i.sheet.as_str()));
            sheets.extend([&l.gold_button, &l.close].into_iter().flatten().map(|b| b.sheet.as_str()));
            sheets.extend(l.slots.iter().filter_map(|s| s.background.as_deref()));
        }
        sheets.extend(expansion.swap.iter().flat_map(|s| {
            s.tabs.iter().flat_map(|t| t.set_one.iter().map(|i| i.sheet.as_str()).chain([t.set_two.sheet.as_str()]))
        }));
        for s in &sheets {
            assert!(assets.sheet(s).is_some(), "installed sprite {s}");
        }
        let hand_axe = "items/weapon/axe/hand_axe";
        assert!(assets.sheet(hand_axe).is_some());

        let potion = "items/misc/potion/lesser_healing_potion";
        let tome = "items/misc/book/town_portal_book";
        assert!(assets.sheet(potion).is_some());
        let tome_sheet = assets.sheet(tome).expect("installed town portal tome");
        assert_eq!([tome_sheet.frame_w, tome_sheet.h], [98, 196]);
        let items = [
            Item { id: 11, label: "Hand Axe", size: [1, 3], location: Location::Bag { column: 0, row: 0 }, icon: Some(hand_axe) },
            Item { id: 12, label: "Minor Healing Potion", size: [1, 1], location: Location::Bag { column: 3, row: 1 }, icon: Some(potion) },
            Item { id: 13, label: "Tome of Town Portal", size: [1, 2], location: Location::Bag { column: 8, row: 2 }, icon: Some(tome) },
            // Fixture only: the same valid item type at a stale cell beyond which the footprint does not fit.
            Item { id: 14, label: "Tome of Town Portal", size: [1, 2], location: Location::Bag { column: 9, row: 3 }, icon: Some(tome) },
        ];
        let inventory = Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &items };
        let mut panel = InventoryPanel::default();
        panel.set_open(true);
        let (w, h) = (1920, 1080);
        let usable = |id: u32| matches!(id, 12..=14);
        // One left click (press frame, release frame), or one right button press frame.
        let mut run = |panel: &mut InventoryPanel, layout: &InventoryLayout, cursor: [f32; 2], set: Option<WeaponSet>, right: bool| {
            let frame = PanelFrame { inventory: &inventory, gold: Some(1234), weapon_set: set };
            let inputs = if right {
                vec![Input { cursor, ..Default::default() }]
            } else {
                vec![Input { cursor, down: true, pressed: true, ..Default::default() }, Input { cursor, released: true, ..Default::default() }]
            };
            let (mut out, mut consumed) = (None, false);
            for input in inputs {
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, w, h);
                out = panel.draw_with_input(&mut ui, layout, &frame, PanelInput { secondary_pressed: right, usable: &usable }).or(out);
                consumed |= ui.consumed;
                assert!(ui.mark() > 0 || !panel.is_open());
            }
            (out, consumed)
        };
        let scale = h as f32 / crate::ui::LAYOUT_HEIGHT;
        let origin = [expansion.anchor[0] * w as f32 + expansion.rect.x * scale, expansion.anchor[1] * h as f32 + expansion.rect.y * scale];
        let centre = |r: LRect| [origin[0] + (r.x + r.w * 0.5) * scale, origin[1] + (r.y + r.h * 0.5) * scale];
        for layout in [&classic, &expansion] {
            let origin = [layout.anchor[0] * w as f32 + layout.rect.x * scale, layout.anchor[1] * h as f32 + layout.rect.y * scale];
            let cell = |column, row| grid_screen_rect(origin, scale, layout.grid.footprint(column, row, [1, 1])).center();
            let tome = cell(8, 3);
            let use_tome = Some(PanelEvent::Use(UseRequest { item_id: 13, from: items[2].location }));
            assert_eq!(run(&mut panel, layout, tome, None, true), (use_tome, true));
            assert_eq!(panel.hovered_item(), Some(13), "non-origin cell of the visible tome");
            assert_eq!(run(&mut panel, layout, cell(9, 3), None, true), (None, true), "record that cannot be drawn");
            assert_eq!(panel.hovered_item(), None);
            for size in [Some([2, 2]), None] {
                panel.set_server_cursor(Some(ServerCursor { id: 15, size }));
                assert_eq!(run(&mut panel, layout, tome, None, true), (None, true));
                assert_eq!(panel.hovered_item(), Some(13), "cursor refusal keeps the item under the pointer");
                assert_eq!(panel.take_cursor_place(), None);
            }
            panel.set_server_cursor(None);
            assert_eq!(run(&mut panel, layout, tome, None, true), (use_tome, true));
            assert_eq!(panel.selected_item(&inventory), None);
        }
        // Right-click use: the useable potion gives a use intent, the axe (useable 0) nothing; both presses are taken.
        let potion_cell = centre(expansion.grid.footprint(3, 1, [1, 1]));
        let axe_cell = centre(expansion.grid.footprint(0, 1, [1, 1]));
        assert_eq!(run(&mut panel, &expansion, potion_cell, None, true), (Some(PanelEvent::Use(UseRequest { item_id: 12, from: items[1].location })), true));
        assert_eq!(run(&mut panel, &expansion, axe_cell, None, true), (None, true));
        assert_eq!(panel.selected_item(&inventory), None, "a right-click selects nothing");
        // Shift + left click: the move into the belt instead of a pick, for any bag item (the belt guard checks it).
        panel.set_shift(true);
        assert_eq!(run(&mut panel, &expansion, potion_cell, None, false).0, None);
        assert_eq!((panel.selected_item(&inventory), panel.take_to_belt(), panel.take_to_belt()), (None, Some(12), None));
        assert_eq!(run(&mut panel, &expansion, axe_cell, None, false).0, None);
        assert_eq!((panel.selected_item(&inventory), panel.take_to_belt()), (None, Some(11)));
        panel.set_shift(false);
        // Pick the axe from its lowest cell, put it on the right arm slot.
        assert_eq!(run(&mut panel, &expansion, centre(expansion.grid.footprint(0, 2, [1, 1])), Some(WeaponSet::One), false).0, None);
        assert_eq!(panel.selected_item(&inventory), Some(11));
        assert_eq!(run(&mut panel, &expansion, potion_cell, None, true).0, None, "no use while an item is carried");
        // Multi-cell placement over the real grid: from the empty cell (3, 2) the axe's centred 1 x 3 footprint starts
        // at (3, 1), under the potion. From the potion itself it starts at (3, 0). Both request a swap.
        for (cell, row) in [(centre(expansion.grid.footprint(3, 2, [1, 1])), 1), (potion_cell, 0)] {
            let to = Location::Bag { column: 3, row };
            assert_eq!(run(&mut panel, &expansion, cell, Some(WeaponSet::One), false).0,
                Some(PanelEvent::Move(MoveRequest { item_id: 11, from: items[0].location, to })));
            assert_eq!(panel.selected_item(&inventory), Some(11), "the carried axe stays on the cursor");
        }
        let arm = expansion.slot(body_loc::RIGHT_ARM).unwrap().rect;
        assert_eq!(run(&mut panel, &expansion, centre(arm), Some(WeaponSet::One), false).0, Some(PanelEvent::Move(MoveRequest { item_id: 11, from: items[0].location, to: Location::Equipment(body_loc::RIGHT_ARM) })));
        assert_eq!(items[0].location, Location::Bag { column: 0, row: 0 });
        // Feedback while the axe is carried, over the real rects (no style: nothing drawn, the verdict is recorded).
        // Own fonts and ui state: `run` holds the others mutably.
        let (mut hover_fonts, mut hover_state) = (Fonts::new(&assets).unwrap(), UiState::default());
        let mut feedback = |panel: &mut InventoryPanel, cursor: [f32; 2]| {
            let frame = PanelFrame { inventory: &inventory, gold: None, weapon_set: Some(WeaponSet::One) };
            let input = Input { cursor, ..Default::default() };
            let mut ui = Ui::new(&assets, &mut hover_fonts, &input, &mut hover_state, w, h);
            let _ = panel.draw(&mut ui, &expansion, &frame);
            panel.placement_feedback()
        };
        let over_potion = feedback(&mut panel, potion_cell).unwrap();
        assert_eq!((over_potion.item_id, over_potion.to, over_potion.verdict), (11, Location::Bag { column: 3, row: 0 }, Verdict::Swap));
        let free = feedback(&mut panel, centre(expansion.grid.footprint(5, 1, [1, 1]))).unwrap();
        assert_eq!((free.to, free.verdict), (Location::Bag { column: 5, row: 0 }, Verdict::Accepted));
        let o = [origin[0] + expansion.grid.footprint(5, 0, [1, 3]).x * scale, origin[1] + expansion.grid.footprint(5, 0, [1, 3]).y * scale];
        assert!((free.area.x - o[0]).abs() < 0.5 && (free.area.y - o[1]).abs() < 0.5, "{:?}", free.area);
        let slot = feedback(&mut panel, centre(arm)).unwrap();
        assert_eq!((slot.to, slot.verdict), (Location::Equipment(body_loc::RIGHT_ARM), Verdict::Accepted));
        assert_eq!(panel.selected_item(&inventory), Some(11), "hovering changes nothing");
        // The carried 1 x 3 axe over cell (5, 1): its footprint centred on the cursor starts at (5, 0).
        let to = Location::Bag { column: 5, row: 0 };
        assert_eq!(run(&mut panel, &expansion, centre(expansion.grid.footprint(5, 1, [1, 1])), Some(WeaponSet::One), false).0, Some(PanelEvent::Move(MoveRequest { item_id: 11, from: items[0].location, to })));
        // The II half of the right arm tab.
        let tab = &expansion.swap.as_ref().unwrap().tabs[0];
        let labels = tab.labels.as_ref().unwrap();
        assert_eq!(run(&mut panel, &expansion, centre(labels[1].rect), Some(WeaponSet::One), false).0, Some(PanelEvent::SelectWeaponSet(WeaponSet::Two)));
        // While the drop gold dialog is open the panel takes nothing (block_input).
        panel.block_input(true);
        assert_eq!(run(&mut panel, &expansion, potion_cell, None, true), (None, false), "no right-click under the dialog");
        assert_eq!(panel.placement_feedback(), None, "a blocked frame clears its placement feedback");
        assert_eq!(run(&mut panel, &expansion, centre(labels[1].rect), Some(WeaponSet::One), false), (None, false), "no click under the dialog");
        assert_eq!(panel.hovered_item(), None);
        panel.block_input(false);
        // Classic: the close button closes the panel.
        let close = classic.close.as_ref().unwrap();
        let size = assets.sheet(&close.sheet).unwrap().size();
        let close_rect = LRect { x: close.at[0], y: close.at[1], w: size[0], h: size[1] };
        assert_eq!(run(&mut panel, &classic, centre(close_rect), None, false).0, Some(PanelEvent::Close));
        assert!(!panel.is_open());
        assert!(assets.missing.borrow().iter().all(|m| !m.to_ascii_lowercase().contains("inventory")), "{:?}", assets.missing.borrow());
    }

    #[test]
    fn socket_geometry_centers_one_through_six_sockets_inside_item_footprint() {
        let cell = 98.0;
        let sock = [cell, cell];
        let valid_cases: &[([u8; 2], usize)] = &[
            ([1, 1], 1),
            ([1, 2], 1), ([1, 2], 2),
            ([1, 3], 1), ([1, 3], 2), ([1, 3], 3),
            ([1, 4], 1), ([1, 4], 2), ([1, 4], 3), ([1, 4], 4),
            ([2, 1], 1), ([2, 1], 2),
            ([2, 2], 1), ([2, 2], 2), ([2, 2], 3), ([2, 2], 4),
            ([2, 3], 1), ([2, 3], 2), ([2, 3], 3), ([2, 3], 4), ([2, 3], 5), ([2, 3], 6),
            ([2, 4], 1), ([2, 4], 2), ([2, 4], 3), ([2, 4], 4), ([2, 4], 5), ([2, 4], 6),
        ];
        for &(size, count) in valid_cases {
            let area = LRect { x: 100.0, y: 200.0, w: f32::from(size[0]) * cell, h: f32::from(size[1]) * cell };
            let rects = socket_rects(area, size, count, sock)
                .unwrap_or_else(|| panic!("expected layout for size={size:?} count={count}"));
            assert_eq!(rects.len(), count);
            // Every socket stays inside the item footprint and has distinct center coordinates.
            for (i, r) in rects.iter().enumerate() {
                assert!(r.x >= area.x - 1e-3 && r.x + r.w <= area.x + area.w + 1e-3, "{size:?} {count} [{i}]: {r:?} in {area:?}");
                assert!(r.y >= area.y - 1e-3 && r.y + r.h <= area.y + area.h + 1e-3, "{size:?} {count} [{i}]: {r:?} in {area:?}");
                for (j, other) in rects.iter().enumerate().skip(i + 1) {
                    let dx = (r.x - other.x).abs();
                    let dy = (r.y - other.y).abs();
                    assert!(dx >= cell * 0.49 || dy >= cell * 0.49, "overlapping sockets {i}/{j} for {size:?} {count}");
                }
            }
            // Average X is always centered horizontally on the footprint.
            let mean_x = rects.iter().map(|r| r.x + r.w * 0.5).sum::<f32>() / rects.len() as f32;
            assert!((mean_x - (area.x + area.w * 0.5)).abs() < 1e-3, "{size:?} {count}: mean_x={mean_x}");
        }
        // Invalid socket counts return None.
        assert!(socket_rects(LRect { x: 0., y: 0., w: 98., h: 98. }, [1, 1], 0, sock).is_none());
        assert!(socket_rects(LRect { x: 0., y: 0., w: 98., h: 98. }, [1, 1], 2, sock).is_none());
        assert!(socket_rects(LRect { x: 0., y: 0., w: 196., h: 392. }, [2, 4], 7, sock).is_none());
    }

    #[test]
    fn ethereal_alpha_and_quantity_badge_rect_follow_configured_transparency() {
        use crate::assets::Assets;
        use crate::jsonc::Profile;

        let assets = Assets::synthetic(Profile::default(), vec![], Default::default());
        assert_eq!(ethereal_icon_alpha(&assets), 0.5, "default ethereal alpha matches globaldatahd.json");
        assert_eq!(item_icon_tint(&assets, ItemVisual { ethereal: false, quantity: None }), [1., 1., 1., 1.]);
        assert_eq!(item_icon_tint(&assets, ItemVisual { ethereal: true, quantity: Some(12) }), [1., 1., 1., 0.5]);

        assets.insert_layout(
            "globaldatahd.json",
            serde_json::json!({ "type": "GlobalData", "fields": { "etherealIconTransparency": 0.45 } }),
        );
        assert_eq!(ethereal_icon_alpha(&assets), 0.45);
        assert_eq!(item_icon_tint(&assets, ItemVisual { ethereal: true, quantity: None }), [1., 1., 1., 0.45]);

        let area = Rect::new(100., 200., 49., 98.);
        let badge = quantity_badge_rect(area, 0.5);
        assert_eq!(badge, Rect::new(100., 200., 48., 98.5));
    }

    #[test]
    fn cell_fills_choose_unusable_red_and_stored_blue_and_hover_green() {
        let mut pal = vec![0u8; 256 * 4];
        pal[0..4].copy_from_slice(&[0, 128, 0, 0]);
        pal[4..8].copy_from_slice(&[128, 128, 0, 0]);
        pal[8..12].copy_from_slice(&[128, 0, 0, 0]);
        pal[12..16].copy_from_slice(&[0, 0, 128, 0]);
        let fills = CellFills::from_palette(&pal).unwrap();
        assert!((fills.hover[1] - 128. / 255.).abs() < 1e-4 && fills.hover[0] == 0.);
        assert!((fills.unusable[0] - 128. / 255.).abs() < 1e-4 && fills.unusable[1] == 0.);
        assert!((fills.stored[2] - 128. / 255.).abs() < 1e-4 && fills.stored[0] == 0.);
        assert!((fills.unusable[3] - 63. / 255.).abs() < 1e-4);
    }

    #[test]
    fn hd_socket_hover_clamps_to_non_square_cell_and_aspect_fits_filler() {
        let spot = SocketArea {
            sheet: "PANEL/gemsocket",
            area: LRect { x: 100., y: 200., w: 196., h: 282. },
            size: [2, 3],
        };
        let clamped = socket_draw_size(spot, [98., 98.]).unwrap();
        assert_eq!(clamped, [98., 94.]);
        let rects = socket_rects(spot.area, spot.size, 6, clamped).unwrap();
        for rect in &rects {
            assert_eq!([rect.w, rect.h], [98., 94.]);
            assert!(rect.x >= spot.area.x && rect.x + rect.w <= spot.area.x + spot.area.w + 1e-3);
            assert!(rect.y >= spot.area.y && rect.y + rect.h <= spot.area.y + spot.area.h + 1e-3);
        }

        let cell_area = Rect::new(100., 200., 98., 94.);
        let square_filler = fit_socket_filler(cell_area, [98., 98.]);
        assert!((square_filler.w - 94.).abs() < 1e-3 && (square_filler.h - 94.).abs() < 1e-3);
        assert!((square_filler.x - 102.).abs() < 1e-3 && (square_filler.y - 200.).abs() < 1e-3);

        let wide_filler = fit_socket_filler(cell_area, [196., 98.]);
        assert!((wide_filler.w - 98.).abs() < 1e-3 && (wide_filler.h - 49.).abs() < 1e-3);
        assert!((wide_filler.x - 100.).abs() < 1e-3 && (wide_filler.y - 222.5).abs() < 1e-3);

        let small_filler = fit_socket_filler(cell_area, [64., 64.]);
        assert_eq!(small_filler, Rect::new(117., 215., 64., 64.));
    }
}

#[cfg(test)]
mod send_to_stash_tests {
    use super::*;
    use crate::{assets::{Assets, Sheet}, jsonc::Profile, text::Fonts, ui::{Input, LAYOUT_HEIGHT, UiState}};
    use crate::inventory_layout::GridLayout;

    /// A glyphless sfnt font: enough for [`Fonts::new`] without installed game files.
    fn blank_font() -> Vec<u8> {
        let be16 = |v: u16| v.to_be_bytes().to_vec();
        let be32 = |v: u32| v.to_be_bytes().to_vec();
        let mut head = [be32(0x0001_0000), be32(0), be32(0), be32(0x5F0F_3CF5), be16(0), be16(1000)].concat();
        head.extend([0u8; 16]);
        head.extend([0u8; 8]);
        head.extend([be16(0), be16(8), be16(2), be16(0), be16(0)].concat());
        let mut hhea = [be32(0x0001_0000), be16(800), be16(0xFF38), be16(0)].concat();
        hhea.extend([0u8; 24]);
        hhea.extend(be16(1));
        let maxp = [be32(0x0000_5000), be16(1)].concat();
        let hmtx = [be16(500), be16(0)].concat();
        let tables = [(*b"head", head), (*b"hhea", hhea), (*b"hmtx", hmtx), (*b"maxp", maxp)];
        let mut out = [be32(0x0001_0000), be16(4), be16(64), be16(2), be16(0)].concat();
        let mut offset = 12 + 16 * tables.len() as u32;
        for (tag, data) in &tables {
            out.extend(tag);
            out.extend(be32(0));
            out.extend(be32(offset));
            out.extend(be32(data.len() as u32));
            offset += (data.len() as u32).div_ceil(4) * 4;
        }
        for (_, data) in &tables {
            out.extend(data);
            out.resize(out.len().next_multiple_of(4), 0);
        }
        out
    }

    const SIZE: (u32, u32) = (1920, 1080);
    const GOLD_AMOUNT: LRect = LRect { x: 487., y: 1346., w: 249., h: 48. };
    const BUTTON_SIZE: f32 = 64.;

    fn layout() -> InventoryLayout {
        let style = crate::text::Style::new(crate::assets::Face::Exocet, 26., crate::style::WHITE);
        InventoryLayout {
            variant: Variant::Expansion,
            anchor: [0., 0.],
            panel_scale: 1.,
            rect: LRect { x: 0., y: 0., w: 1162., h: 1507. },
            click_catcher: LRect { x: 0., y: 0., w: 1162., h: 1507. },
            background: None,
            hinge: None,
            title: None,
            gold_amount: Some(TextLayout { rect: GOLD_AMOUNT, style, text: String::new() }),
            gold_button: Some(ButtonLayout {
                at: [429., 1347.],
                sheet: "GoldSheet".into(),
                hovered_frame: 3,
                tooltip: String::new(),
                sound: None,
                message: String::new(),
                fields: serde_json::Value::Null,
            }),
            send_stash_button: None,
            inv_tabs_button: None,
            close: None,
            grid: GridLayout { origin: [93., 897.], cells: [10, 4], cell: [98., 98.], scale: 1., gem_socket: None },
            slots: Vec::new(),
            swap: None,
        }
    }

    fn assets() -> Assets {
        let assets = Assets::synthetic(Profile::default(), vec![blank_font()], Default::default());
        assets.insert_sheet(SEND_BUTTON_SHEET, Sheet::solid("arrow", 64, 64, 4, [255; 4]));
        assets.insert_sheet("GoldSheet", Sheet::solid("gold", 40, 40, 4, [255; 4]));
        assets
    }

    fn bag(column: u8, row: u8) -> Location {
        Location::Bag { column, row }
    }

    const ITEMS: [Item<'static>; 2] = [
        Item { id: 21, label: "Ruby", size: [1, 1], location: Location::Bag { column: 2, row: 1 }, icon: None },
        Item { id: 22, label: "Rune", size: [1, 1], location: Location::Bag { column: 4, row: 1 }, icon: None },
    ];

    fn inventory() -> Inventory<'static> {
        Inventory { size: [10, 4], equipment: &BODY_SLOTS, items: &ITEMS }
    }

    fn cell_centre(layout: &InventoryLayout, column: u8, row: u8) -> [f32; 2] {
        let scale = SIZE.1 as f32 / LAYOUT_HEIGHT;
        grid_screen_rect([0., 0.], scale, layout.grid.footprint(column, row, [1, 1])).center()
    }

    fn button_centre(layout: &InventoryLayout) -> [f32; 2] {
        let at = layout.transform([SIZE.0 as f32, SIZE.1 as f32]).point([GOLD_AMOUNT.x + GOLD_AMOUNT.w + SEND_BUTTON_GAP, GOLD_AMOUNT.y + (GOLD_AMOUNT.h - BUTTON_SIZE) / 2.]);
        let half = BUTTON_SIZE * SIZE.1 as f32 / LAYOUT_HEIGHT / 2.;
        [at[0] + half, at[1] + half]
    }

    /// One frame; `Frame::click` runs a press frame then a release frame.
    struct Rig {
        assets: Assets,
        fonts: Fonts,
        state: UiState,
        layout: InventoryLayout,
    }

    struct Seen {
        event: Option<PanelEvent>,
        consumed: bool,
        quads: usize,
        over_button: bool,
    }

    impl Rig {
        fn new() -> Self {
            let assets = assets();
            let fonts = Fonts::new(&assets).expect("the blank font loads");
            Rig { assets, fonts, state: UiState::default(), layout: layout() }
        }

        fn frame(&mut self, panel: &mut InventoryPanel, input: Input, right: bool) -> Seen {
            let inventory = inventory();
            let frame = PanelFrame { inventory: &inventory, gold: None, weapon_set: None };
            let usable = |_: u32| true;
            let mut ui = Ui::new(&self.assets, &mut self.fonts, &input, &mut self.state, SIZE.0, SIZE.1);
            let event = panel.draw_with_input(&mut ui, &self.layout, &frame, PanelInput { secondary_pressed: right, usable: &usable });
            Seen { event, consumed: ui.consumed, quads: ui.mark(), over_button: ui.st.hovered == Some(id(&["inventory.send_to_stash"])) }
        }

        fn hover(&mut self, panel: &mut InventoryPanel, cursor: [f32; 2]) -> Seen {
            self.frame(panel, Input { cursor, ..Default::default() }, false)
        }

        fn right_click(&mut self, panel: &mut InventoryPanel, cursor: [f32; 2]) -> Seen {
            self.frame(panel, Input { cursor, ..Default::default() }, true)
        }

        fn click(&mut self, panel: &mut InventoryPanel, cursor: [f32; 2]) -> Option<PanelEvent> {
            self.frame(panel, Input { cursor, down: true, pressed: true, ..Default::default() }, false);
            self.frame(panel, Input { cursor, released: true, ..Default::default() }, false).event
        }
    }

    fn active_panel() -> InventoryPanel {
        let mut panel = InventoryPanel::default();
        panel.set_open(true);
        panel.set_send_to_stash_available(true);
        panel.set_stash_open(true);
        panel
    }

    #[test]
    fn the_send_is_active_whenever_the_feature_is_available() {
        let mut panel = InventoryPanel::default();
        assert!(!panel.send_to_stash_active());
        panel.set_send_to_stash_available(true);
        assert!(panel.send_to_stash_active(), "active even while stash is closed");
        panel.set_stash_open(true);
        assert!(panel.send_to_stash_active());
        panel.set_send_to_stash_available(false);
        assert!(!panel.send_to_stash_active(), "feature unavailable");
    }

    #[test]
    fn a_send_request_names_a_stored_bag_item_and_the_set_tab() {
        let inventory = inventory();
        let mut panel = active_panel();
        assert_eq!(panel.send_to_stash(&inventory, bag(2, 1)), Some(SendToStash { item: 21, tab: DEFAULT_SEND_TAB }));
        panel.set_send_to_stash_tab(Some(3));
        assert_eq!(panel.send_to_stash(&inventory, bag(4, 1)), Some(SendToStash { item: 22, tab: 3 }));
        panel.set_send_to_stash_tab(None);
        assert_eq!(panel.send_to_stash(&inventory, bag(4, 1)).map(|r| r.tab), Some(DEFAULT_SEND_TAB));
        assert_eq!(panel.send_to_stash(&inventory, bag(0, 0)), None, "empty cell");
        assert_eq!(panel.send_to_stash(&inventory, Location::Equipment(body_loc::HEAD)), None, "stored bag items only");
        panel.set_server_cursor(Some(ServerCursor { id: 30, size: None }));
        assert_eq!(panel.send_to_stash(&inventory, bag(2, 1)), None, "an item on the server cursor");
        panel.set_server_cursor(None);
        panel.block_input(true);
        assert_eq!(panel.send_to_stash(&inventory, bag(2, 1)), None, "modal over the panel");
    }

    #[test]
    fn the_button_hit_bulk_sends_when_empty_and_queues_the_carried_item_when_carrying() {
        let mut rig = Rig::new();
        let mut panel = active_panel();
        let at = button_centre(&rig.layout);
        assert!(rig.hover(&mut panel, at).over_button, "clickable with empty cursor for bulk send");
        assert_eq!(rig.click(&mut panel, at), None, "a click is never a panel event");
        assert!(panel.take_send_all_to_stash(), "empty cursor queues bulk send once");
        assert!(!panel.take_send_all_to_stash());
        assert_eq!(panel.take_send_to_stash(), None);
        panel.activate(&inventory(), bag(2, 1));
        assert!(rig.hover(&mut panel, at).over_button, "the button sits right of the gold amount");
        panel.set_send_to_stash_tab(Some(2));
        assert_eq!(rig.click(&mut panel, at), None);
        assert!(!panel.take_send_all_to_stash());
        assert_eq!(panel.take_send_to_stash(), Some(SendToStash { item: 21, tab: 2 }));
        assert_eq!(panel.take_send_to_stash(), None, "drained once");
        panel.clear_local_selection();
        panel.set_server_cursor(Some(ServerCursor { id: 30, size: None }));
        rig.click(&mut panel, at);
        assert_eq!(panel.take_send_to_stash(), Some(SendToStash { item: 30, tab: 2 }), "the server cursor item");
        assert_eq!(panel.take_send_to_stash(), None);
    }

    #[test]
    fn authored_send_button_renders_at_layout_rect_even_when_stash_is_closed() {
        let mut rig = Rig::new();
        rig.assets.insert_sheet("PANEL\\custom\\sendstash", Sheet::solid("authored_send", 104, 100, 4, [200, 180, 90, 255]));
        rig.layout.send_stash_button = Some(ButtonLayout {
            at: [70., 1350.],
            sheet: "PANEL\\custom\\sendstash".into(),
            hovered_frame: 1,
            tooltip: "Send storable items".into(),
            sound: None,
            message: "PanelManager:OpenPanel:pkg/SendStash".into(),
            fields: serde_json::json!({"normalFrame": 0, "hoveredFrame": 1, "pressedFrame": 2}),
        });
        let mut panel = InventoryPanel::default();
        panel.set_open(true);
        panel.set_send_to_stash_available(true);
        panel.set_stash_open(false);
        let at = rig.layout.transform([SIZE.0 as f32, SIZE.1 as f32]).point([70. + 52., 1350. + 50.]);
        assert!(rig.hover(&mut panel, at).over_button);
        rig.click(&mut panel, at);
        assert!(panel.take_send_all_to_stash());
    }

    #[test]
    fn ctrl_right_click_on_a_bag_item_queues_it_instead_of_a_use() {
        let mut rig = Rig::new();
        let mut panel = active_panel();
        let ruby = cell_centre(&rig.layout, 2, 1);
        let rune = cell_centre(&rig.layout, 4, 1);
        let seen = rig.right_click(&mut panel, ruby);
        assert_eq!((seen.event, seen.consumed), (Some(PanelEvent::Use(UseRequest { item_id: 21, from: bag(2, 1) })), true), "no Ctrl: the use");
        assert_eq!(panel.take_send_to_stash(), None);
        panel.set_ctrl(true);
        panel.set_send_to_stash_tab(Some(4));
        let seen = rig.right_click(&mut panel, rune);
        assert_eq!((seen.event, seen.consumed), (None, true), "Ctrl: no use, the press is taken");
        assert_eq!(panel.take_send_to_stash(), Some(SendToStash { item: 22, tab: 4 }));
        assert_eq!(panel.take_send_to_stash(), None, "drained once");
        rig.right_click(&mut panel, cell_centre(&rig.layout, 0, 0));
        assert_eq!(panel.take_send_to_stash(), None, "empty cell");
    }

    #[test]
    fn nothing_is_drawn_hit_or_queued_while_unavailable() {
        let mut rig = Rig::new();
        let mut shown = active_panel();
        shown.activate(&inventory(), bag(2, 1));
        let at = button_centre(&rig.layout);
        let with_button = rig.hover(&mut shown, at);
        assert!(with_button.over_button);
        let ruby = cell_centre(&rig.layout, 2, 1);
        for stash_open in [true, false] {
            let mut panel = InventoryPanel::default();
            panel.set_open(true);
            panel.set_send_to_stash_available(false);
            panel.set_stash_open(stash_open);
            panel.activate(&inventory(), bag(2, 1));
            let seen = rig.hover(&mut panel, at);
            assert!(!seen.over_button, "no hit (false, {stash_open})");
            assert_eq!(seen.quads + 1, with_button.quads, "no button drawn (false, {stash_open})");
            rig.click(&mut panel, at);
            assert_eq!(panel.take_send_to_stash(), None, "no button click (false, {stash_open})");
            assert!(!panel.take_send_all_to_stash());
            panel.clear_local_selection();
            panel.set_ctrl(true);
            let seen = rig.right_click(&mut panel, ruby);
            assert_eq!(seen.event, Some(PanelEvent::Use(UseRequest { item_id: 21, from: bag(2, 1) })), "Ctrl is the normal use (false, {stash_open})");
            assert_eq!(panel.take_send_to_stash(), None, "no Ctrl + right-click send (false, {stash_open})");
        }
    }

    #[test]
    fn a_request_does_not_outlive_the_panel_or_the_gate() {
        let mut panel = active_panel();
        panel.send_to_stash = Some(SendToStash { item: 21, tab: 0 });
        panel.send_all_to_stash = true;
        panel.set_send_to_stash_available(false);
        assert_eq!(panel.take_send_to_stash(), None, "feature disabled");
        assert!(!panel.take_send_all_to_stash());
        panel.set_send_to_stash_available(true);
        panel.send_to_stash = Some(SendToStash { item: 21, tab: 0 });
        panel.send_all_to_stash = true;
        panel.set_open(false);
        assert_eq!(panel.take_send_to_stash(), None, "panel closed");
        assert!(!panel.take_send_all_to_stash());
    }

    #[test]
    fn classic_inventory_renders_10x6_grid_swap_overlays_silhouettes_icons_and_3frame_vs_4frame_send_button() {
        use crate::assets::{Assets, Sheet, UiMode};
        use crate::draw::{Rect, Tex};
        use crate::jsonc::parse;

        let mut assets = Assets::synthetic(Profile::default(), vec![blank_font()], Default::default());
        assets.profile_sd = Profile::from_value(parse(r#"{
            "RightPanelAnchor": { "x": 0.5, "y": 0.5 },
            "ItemCellSize": { "x": 29, "y": 29 }
        }"#).unwrap());
        let orig_json = r#"{
            "type": "PlayerInventoryPanel", "name": "PlayerInventoryOriginalLayout",
            "fields": { "rect": { "x": 0, "y": -240, "width": 320, "height": 432 }, "anchor": "$RightPanelAnchor" },
            "children": [
                { "type": "ClickCatcherWidget", "name": "click_catcher", "fields": { "rect": { "width": 320, "height": 432 } } },
                { "type": "GridImageWidget", "name": "background", "fields": { "filename": "PANEL\\invchar6", "frame": 4, "frames": 4, "rows": 2 } },
                { "type": "TextBoxWidget", "name": "gold_amount", "fields": { "rect": { "x": 108, "y": 392 } } },
                { "type": "ButtonWidget", "name": "gold_button", "fields": { "rect": { "x": 84, "y": 391 }, "filename": "PANEL\\goldcoinbtn", "tooltipString": "Drop Gold", "onClickMessage": "PlayerInventoryPanelMessage:DropGold" } },
                { "type": "ButtonWidget", "name": "close", "fields": { "rect": { "x": 18, "y": 384 }, "filename": "PANEL\\buysellbtn", "normalFrame": 10, "pressedFrame": 11, "tooltipString": "Close", "onClickMessage": "PlayerInventoryPanelMessage:Close" } },
                { "type": "ButtonWidget", "name": "SendStashHidden", "fields": { "rect": { "x": 53, "y": 388, "width": 24, "height": 24 }, "filename": "PANEL\\custom_sendstash", "normalFrame": 2, "pressedFrame": 2, "onClickMessage": "PanelManager:OpenPanel:pkg/SendStash", "visible": false } },
                { "type": "ButtonWidget", "name": "SendStashActive", "fields": { "rect": { "x": 53, "y": 388, "width": 24, "height": 24 }, "filename": "PANEL\\custom_sendstash", "tooltipString": "Send to stash", "normalFrame": 0, "pressedFrame": 1, "onClickMessage": "PanelManager:OpenPanel:pkg/SendStash" } },
                { "type": "InventoryGridWidget", "name": "grid", "fields": { "rect": { "x": 19, "y": 212 }, "cellCount": { "x": 10, "y": 6 }, "cellSize": "$ItemCellSize", "gemSocketFilename": "PANEL\\gemsocket" } },
                { "type": "InventorySlotWidget", "name": "slot_head", "fields": { "rect": { "x": 135, "y": 8, "width": 54, "height": 51 }, "cellSize": "$ItemCellSize", "location": "head", "backgroundFilename": "PANEL\\inv_helm_glove", "backgroundFrame": 1, "backgroundOffset": { "x": 0, "y": -3 } } },
                { "type": "InventorySlotWidget", "name": "slot_gloves", "fields": { "rect": { "x": 21, "y": 153, "width": 54, "height": 53 }, "cellSize": "$ItemCellSize", "location": "gloves", "backgroundFilename": "PANEL\\inv_helm_glove", "backgroundOffset": { "x": -1, "y": -2 } } }
            ]
        }"#;
        let exp_json = r#"{
            "basedOn": "PlayerInventoryOriginalLayout.json",
            "type": "PlayerInventoryPanel", "name": "PlayerInventoryExpansionLayout",
            "children": [
                { "type": "ImageWidget", "name": "background_right_arm", "fields": { "rect": { "x": 15, "y": 6 }, "filename": "PANEL\\invchar6Tab", "frame": 1 } },
                { "type": "ImageWidget", "name": "background_left_arm", "fields": { "rect": { "x": 246, "y": 6 }, "filename": "PANEL\\invchar6Tab", "frame": 0 } },
                { "type": "FocusableWidget", "name": "weaponswap_right_arm", "fields": { "rect": { "x": 20, "y": 7, "width": 56, "height": 24 } } },
                { "type": "FocusableWidget", "name": "weaponswap_left_arm", "fields": { "rect": { "x": 251, "y": 7, "width": 56, "height": 24 } } }
            ]
        }"#;
        assets.insert_layout("playerinventoryoriginallayout.json", parse(orig_json).unwrap());
        assets.insert_layout("playerinventoryexpansionlayout.json", parse(exp_json).unwrap());

        let viewport = Rect::new(240., 0., 1440., 1080.);
        let mode = UiMode::classic(viewport, UiMode::CLASSIC_REF_SIZE);
        let scale = mode.scale();

        let mut bg = Sheet::solid("invchar6", 256, 256, 8, [180, 170, 160, 255]);
        bg.frame_rects = vec![
            [0, 0, 256, 256], [256, 0, 64, 256], [0, 256, 256, 176], [256, 256, 64, 176],
            [512, 0, 256, 256], [768, 0, 64, 256], [512, 256, 256, 176], [768, 256, 64, 176],
        ];
        assets.insert_sheet_for(mode, "PANEL\\invchar6", bg);
        assets.insert_sheet_for(mode, "PANEL\\invchar6Tab", Sheet::solid("invchar6Tab", 64, 28, 2, [210, 190, 120, 255]));
        assets.insert_sheet_for(mode, "PANEL\\inv_helm_glove", Sheet::solid("inv_helm_glove", 54, 51, 2, [130, 130, 130, 255]));
        assets.insert_sheet_for(mode, "PANEL\\goldcoinbtn", Sheet::solid("goldcoinbtn", 18, 18, 2, [240, 210, 80, 255]));
        assets.insert_sheet_for(mode, "PANEL\\buysellbtn", Sheet::solid("buysellbtn", 32, 32, 20, [190, 90, 90, 255]));
        assets.insert_sheet_for(mode, "PANEL\\custom_sendstash", Sheet::solid("custom_sendstash", 24, 24, 3, [100, 210, 140, 255]));
        assets.insert_sheet_for(mode, "data/global/items/invhax", Sheet::solid("invhax", 28, 84, 1, [140, 180, 255, 255]));
        assets.insert_sheet_for(mode, "data/global/items/invwide", Sheet::solid("invwide", 64, 32, 1, [255, 160, 120, 255]));

        let layout = InventoryLayout::load_for(&assets, Variant::Expansion, mode).unwrap();
        assert_eq!((layout.grid.origin, layout.grid.cells, layout.grid.cell), ([19., 212.], [10, 6], [29., 29.]));
        let send_btn = layout.send_stash_button.as_ref().expect("visible classic send button");
        assert_eq!(send_btn.at, [53., 388.]);

        let items = [
            Item { id: 1, label: "Axe", size: [1, 3], location: Location::Bag { column: 0, row: 3 }, icon: Some("data/global/items/invhax.dc6") },
            Item { id: 2, label: "Wide", size: [1, 1], location: Location::Bag { column: 9, row: 5 }, icon: Some("data/global/items/invwide") },
        ];
        let inv = Inventory { size: [10, 6], equipment: &BODY_SLOTS, items: &items };
        let mut panel = InventoryPanel::default();
        panel.set_open(true);
        panel.set_send_to_stash_available(true);
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let transform = layout.transform_in_mode(mode, [1920., 1080.]);

        let same_sheet = |q: &crate::draw::Quad, sheet: &crate::assets::SheetRef| {
            matches!(&q.tex, Tex::Sheet(s) if std::sync::Arc::ptr_eq(s, sheet))
        };

        // 1) Hover 3-frame Send-to-Stash button under Set One: must draw frame 0 (not disabled frame 2), no swap overlay.
        let send_pt = transform.point([53. + 12., 388. + 12.]);
        let hover = Input { cursor: send_pt, ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &hover, &mut state, 1920, 1080).with_mode(mode);
        let frame_one = PanelFrame { inventory: &inv, gold: Some(500), weapon_set: Some(WeaponSet::One) };
        assert_eq!(panel.draw(&mut ui, &layout, &frame_one), None);
        let quads_one = ui.finish().0.quads;

        let bg_sheet = assets.sheet_for(mode, "PANEL\\invchar6").unwrap();
        assert_eq!(quads_one.iter().filter(|q| same_sheet(q, &bg_sheet)).count(), 4);
        let tab_sheet = assets.sheet_for(mode, "PANEL\\invchar6Tab").unwrap();
        assert_eq!(quads_one.iter().filter(|q| same_sheet(q, &tab_sheet)).count(), 0, "Set One uses baked-in tab art");
        let send_sheet = assets.sheet_for(mode, "PANEL\\custom_sendstash").unwrap();
        let send_quad = quads_one.iter().find(|q| same_sheet(q, &send_sheet)).expect("3-frame send button drawn");
        assert!(send_quad.src[0].abs() < 1e-4, "3-frame classic send hover must stay on normal frame 0, src={:?}", send_quad.src);

        // Equipment silhouettes: head draws frame 1, gloves draws frame 0.
        let sil_sheet = assets.sheet_for(mode, "PANEL\\inv_helm_glove").unwrap();
        let sil_quads: Vec<_> = quads_one.iter().filter(|q| same_sheet(q, &sil_sheet)).collect();
        assert_eq!(sil_quads.len(), 2);
        assert!((sil_quads[0].src[0] - 54.).abs() < 1e-4, "head silhouette uses backgroundFrame 1");
        assert!(sil_quads[1].src[0].abs() < 1e-4, "gloves silhouette uses backgroundFrame 0");

        // Oversized 64x32 classic icon inside a 1x1 29px cell preserves 2:1 aspect ratio and stays inside the cell.
        let wide_sheet = assets.item_icon_for(mode, "data/global/items/invwide").unwrap();
        let wide_quad = quads_one.iter().find(|q| same_sheet(q, &wide_sheet)).expect("classic wide icon drawn");
        let wide_cell = transform.rect(layout.grid.footprint(9, 5, [1, 1]));
        assert!(wide_quad.dst[2] <= wide_cell.w + 0.01 && wide_quad.dst[3] <= wide_cell.h + 0.01);
        assert!((wide_quad.dst[2] / wide_quad.dst[3] - 2.0).abs() < 1e-3, "aspect ratio preserved");

        // 2) Set Two draws both PANEL\invchar6Tab overlays, and pressing 3-frame send button uses frame 1.
        let press_send = Input { cursor: send_pt, down: true, pressed: true, ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &press_send, &mut state, 1920, 1080).with_mode(mode);
        let frame_two = PanelFrame { inventory: &inv, gold: Some(500), weapon_set: Some(WeaponSet::Two) };
        assert_eq!(panel.draw(&mut ui, &layout, &frame_two), None);
        let quads_two = ui.finish().0.quads;
        assert_eq!(quads_two.iter().filter(|q| same_sheet(q, &tab_sheet)).count(), 2, "Set Two draws both swap overlays");
        let send_pressed = quads_two.iter().find(|q| same_sheet(q, &send_sheet)).expect("pressed send button");
        assert!((send_pressed.src[0] - 24.).abs() < 1e-4, "pressed 3-frame classic send uses frame 1");

        // Release send button -> queues bulk send.
        let release_send = Input { cursor: send_pt, released: true, ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &release_send, &mut state, 1920, 1080).with_mode(mode);
        assert_eq!(panel.draw(&mut ui, &layout, &frame_two), None);
        assert!(panel.take_send_all_to_stash());

        // 3) 4-frame HD Send-to-Stash button still resolves explicit hover=1, pressed=2, disabled=3.
        let hd_sheet = Sheet::solid("hd_send", 64, 64, 4, [200; 4]);
        let hd_btn = ButtonLayout {
            at: [70., 1350.],
            sheet: "hd_send".into(),
            hovered_frame: 1,
            tooltip: String::new(),
            sound: None,
            message: "PanelManager:OpenPanel:pkg/SendStash".into(),
            fields: serde_json::json!({"normalFrame": 0, "hoveredFrame": 1, "pressedFrame": 2}),
        };
        let hd_ui = Ui::new(&assets, &mut fonts, &hover, &mut state, 1920, 1080);
        assert_eq!(resolve_button_frames(&hd_ui, &hd_btn, &hd_sheet), Frames { normal: 0, pressed: 2, disabled: 3, hovered: 1 });
        drop(hd_ui);

        // 4) Clicking weapon swap focus rect, gold drop, close, and bag_target_at_in_mode in classic viewport.
        let mut click = |cursor: [f32; 2]| {
            let mut out = None;
            for input in [Input { cursor, down: true, pressed: true, ..Default::default() }, Input { cursor, released: true, ..Default::default() }] {
                let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode);
                out = out.or(panel.draw(&mut ui, &layout, &frame_one));
            }
            out
        };
        let swap_ii = transform.point([20. + 42., 7. + 12.]);
        assert_eq!(click(swap_ii), Some(PanelEvent::SelectWeaponSet(WeaponSet::Two)));
        let gold_pt = transform.point([84. + 9., 391. + 9.]);
        assert_eq!(click(gold_pt), Some(PanelEvent::DropGold));
        let bag_cell_9_5 = transform.rect(layout.grid.footprint(9, 5, [1, 1])).center();
        assert_eq!(layout.bag_target_at_in_mode(mode, [1920., 1080.], [10, 6], bag_cell_9_5, [1, 1]), Some((9, 5)));
        let _ = scale;
        let close_pt = transform.point([18. + 16., 384. + 16.]);
        assert_eq!(click(close_pt), Some(PanelEvent::Close));
        assert!(!panel.is_open());
    }

    #[test]
    fn installed_classic_inventory_draws_and_clicks_in_classic_mode() {
        use crate::assets::{GameReader, UiMode};
        use crate::draw::Rect;

        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let mode = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);
        let exp = InventoryLayout::load_for(&assets, Variant::Expansion, mode).unwrap();
        let items = [Item { id: 1, label: "Axe", size: [1, 3], location: Location::Bag { column: 0, row: 0 }, icon: Some("data/global/items/invhax.dc6") }];
        let inv = Inventory { size: exp.grid.cells, equipment: &BODY_SLOTS, items: &items };
        let frame = PanelFrame { inventory: &inv, gold: Some(777), weapon_set: Some(WeaponSet::Two) };
        let mut panel = InventoryPanel::default();
        panel.set_open(true);
        let input = Input::default();
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode);
        assert_eq!(panel.draw(&mut ui, &exp, &frame), None);
        assert!(ui.mark() > 10, "classic expansion panel draws tiles, silhouettes, swap overlays, and DC6 icon");
    }

    /// The Legacy picture of weapon set II includes the arm slots: a worn weapon is drawn after it.
    #[test]
    fn installed_classic_second_weapon_set_is_drawn_over_its_tab() {
        use std::sync::Arc;
        use crate::assets::{GameReader, UiMode};
        use crate::draw::{Rect, Tex};

        let assets = Assets::load(Box::new(GameReader::new().expect("the installed game files"))).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let mode = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);
        let layout = InventoryLayout::load_for(&assets, Variant::Expansion, mode).unwrap();
        let items = [Item { id: 1, label: "Axe", size: [1, 3], location: Location::Equipment(body_loc::RIGHT_ARM), icon: Some("data/global/items/invhax.dc6") }];
        let inv = Inventory { size: layout.grid.cells, equipment: &BODY_SLOTS, items: &items };
        let frame = PanelFrame { inventory: &inv, gold: None, weapon_set: Some(WeaponSet::Two) };
        let mut panel = InventoryPanel::default();
        panel.set_open(true);
        let input = Input::default();
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080).with_mode(mode);
        panel.draw(&mut ui, &layout, &frame);
        let tab = ui.sheet(&layout.swap.as_ref().unwrap().tabs[0].set_two.sheet).unwrap();
        let axe = ui.item_icon("data/global/items/invhax.dc6").unwrap();
        let last = |sheet: &crate::assets::SheetRef| ui.list.quads.iter().rposition(|q| matches!(&q.tex, Tex::Sheet(s) | Tex::SheetNearest(s) if Arc::ptr_eq(s, sheet))).expect("drawn");
        assert!(last(&tab) < last(&axe));
    }

    #[test]
    fn classic_button_tooltip_height_matches_hd_without_double_scaling() {
        use crate::assets::UiMode;
        use crate::draw::{Rect, Tex};

        let profile = Profile::from_value(serde_json::json!({
            "TooltipStyle": {
                "fontStyle": { "pointSize": 36 },
                "padding": [20, 12, 20, 12],
                "backgroundColor": { "r": 0, "g": 0, "b": 0, "a": 192 }
            }
        }));
        let assets = Assets::synthetic(profile, vec![blank_font()], Default::default());
        assets.insert_sheet("btn", Sheet::solid("btn", 32, 32, 4, [200; 4]));
        let classic_800 = UiMode::classic(Rect::new(0., 0., 800., 600.), UiMode::CLASSIC_REF_SIZE);
        let classic_pb = UiMode::classic(Rect::new(200., 0., 1200., 900.), UiMode::CLASSIC_REF_SIZE);
        assets.insert_sheet_for(classic_800, "btn", Sheet::solid("btn_c", 32, 32, 2, [200; 4]));
        let mut fonts = Fonts::new(&assets).unwrap();
        let btn = ButtonLayout {
            at: [100., 200.],
            sheet: "btn".into(),
            hovered_frame: 0,
            tooltip: "Close".into(),
            sound: None,
            message: String::new(),
            fields: serde_json::Value::Null,
        };

        let measure_tip_h = |fonts: &mut Fonts, mode: UiMode, w: u32, h: u32| -> f32 {
            let mut st = UiState::default();
            let pos = [300., 300.];
            let inp = Input { cursor: [pos[0] + 4., pos[1] + 4.], ..Default::default() };
            let mut ui = Ui::new(&assets, fonts, &inp, &mut st, w, h).with_mode(mode);
            let _ = button_enabled(&mut ui, "test.tip", &btn, pos, true);
            let quads = ui.finish().0.quads;
            quads.iter().find(|q| matches!(q.tex, Tex::White) && q.tint[0] == 0. && q.tint[3] > 0.5).expect("tooltip backdrop").dst[3]
        };

        for (mode, w, h) in [(classic_800, 800, 600), (classic_pb, 1600, 900)] {
            let hd_h = measure_tip_h(&mut fonts, UiMode::Hd, w, h);
            let cl_h = measure_tip_h(&mut fonts, mode, w, h);
            assert!((cl_h - hd_h).abs() < 0.5, "{w}x{h}: classic tooltip height {cl_h} should match HD {hd_h}");
            assert!(cl_h > 10. && cl_h < 60., "{w}x{h}: unexpected classic tooltip height {cl_h}");
        }
    }
}
