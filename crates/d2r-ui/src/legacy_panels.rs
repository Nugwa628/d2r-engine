//! Authentic Classic Diablo II `800x600` (and `640x480`) 2D Side Panels.
//!
//! Covers the classic stone side-panel borders (`800borderframe.dc6`) and all 11 gameplay
//! side panels:
//! - Left side (`x=80, y=60, 320x432`): Character Sheet, Quest Log, Waypoints, Stash,
//!   Horadric Cube, Vendor Shop, Player Trade, Mercenary Inventory, Party.
//! - Right side (`x=400, y=60, 320x432`): Inventory, Skill Tree.
//!
//! All coordinates follow the installed classic SD JSON layouts (`data/global/ui/layouts/*.json`)
//! and render strictly through [`crate::legacy_assets`] nearest-neighbor DC6 sprites and classic
//! bitmap fonts inside the shared [`DrawList`].

pub mod borders;
pub mod character;
pub mod containers;
pub mod inventory;
pub mod quest_waypoint;
pub mod social_merc;
pub mod skill_tree;

use crate::assets::Files;
use crate::character_panel::Attribute;
use crate::draw::{DrawList, Rect};
use crate::legacy_assets::{LegacyUiAssets, LegacyUiSpace};
use crate::skill_tree_panel::SkillHover;
use crate::ui::Input;

pub use borders::{
    draw_border_frame, panel_rect, side_frame_rect, LegacyGridItem, LegacyItemQuality, PanelSide,
    HUD_BAR_TOP_Y, HUD_ORB_TOP_Y, ITEM_CELL_SIZE, PANEL_H, PANEL_W,
};
pub use character::LegacyCharacterFrame;
pub use containers::{
    LegacyContainerItem, LegacyCubeFrame, LegacyStashFrame, LegacyTradeFrame, LegacyVendorFrame,
};
pub use inventory::{LegacyCarriedItem, LegacyInventoryFrame, LegacyInventoryItem};
pub use quest_waypoint::{
    LegacyQuestLogFrame, LegacyQuestSlot, LegacyWaypointRow, LegacyWaypointsFrame,
};
pub use skill_tree::LegacySkillTreeFrame;
pub use social_merc::{
    draw_classic_hireling_portrait, LegacyGoldModalFrame, LegacyMercItem, LegacyMercenaryFrame,
    LegacyPartyFrame, LegacyPartyRow,
};

/// All 11 classic gameplay side panels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LegacyPanelKind {
    Character,
    Inventory,
    SkillTree,
    QuestLog,
    Waypoints,
    Stash,
    Cube,
    Vendor,
    Trade,
    Mercenary,
    Party,
}

impl LegacyPanelKind {
    /// All 11 gameplay side panels in canonical order.
    pub const ALL: [Self; 11] = [
        Self::Character,
        Self::Inventory,
        Self::SkillTree,
        Self::QuestLog,
        Self::Waypoints,
        Self::Stash,
        Self::Cube,
        Self::Vendor,
        Self::Trade,
        Self::Mercenary,
        Self::Party,
    ];

    /// Classic `800x600` side occupied by this panel.
    pub const fn side(self) -> PanelSide {
        match self {
            Self::Inventory | Self::SkillTree => PanelSide::Right,
            Self::Character
            | Self::QuestLog
            | Self::Waypoints
            | Self::Stash
            | Self::Cube
            | Self::Vendor
            | Self::Trade
            | Self::Mercenary
            | Self::Party => PanelSide::Left,
        }
    }
}

/// Pointer and modifier state converted once into classic `800x600`/`640x480` coordinates.
#[derive(Clone, Copy, Debug, Default)]
pub struct LegacyPanelInput {
    /// Cursor position in classic framebuffer pixels (`None` inside pillarbox bars or blocked).
    pub cursor_legacy: Option<[f32; 2]>,
    /// Left mouse button currently held.
    pub down: bool,
    /// Left mouse button click edge (released or pressed depending on host convention).
    pub clicked: bool,
    /// Right mouse button click edge.
    pub secondary_clicked: bool,
    /// Shift modifier held.
    pub shift: bool,
    /// Ctrl modifier held.
    pub ctrl: bool,
}

impl LegacyPanelInput {
    /// Converts swapchain `Input` into classic coordinates through `space`.
    pub fn from_ui_input(
        space: &LegacyUiSpace,
        input: &Input,
        secondary_clicked: bool,
        shift: bool,
        ctrl: bool,
        blocked: bool,
    ) -> Self {
        if blocked {
            return Self::default();
        }
        Self {
            cursor_legacy: space.point_to_legacy(input.cursor),
            down: input.down,
            clicked: input.released,
            secondary_clicked,
            shift,
            ctrl,
        }
    }
}

/// Complete hit-testing result emitted by the classic side panels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyPanelsHit {
    Close(LegacyPanelKind),
    StatSpend {
        attr: Attribute,
        shift: bool,
        ctrl: bool,
    },
    InventoryCell {
        column: u8,
        row: u8,
        item_id: Option<u32>,
        secondary: bool,
        shift: bool,
        ctrl: bool,
    },
    EquipmentSlot {
        body_loc: u8,
        item_id: Option<u32>,
        secondary: bool,
    },
    WeaponSwap,
    DropGold,
    SkillTreeTab(u8),
    SkillTreeNode {
        skill_id: u16,
    },
    QuestTab(usize),
    QuestSelect(u8),
    QuestSpeech,
    WaypointTab(usize),
    WaypointSelect {
        waypoint: u8,
        level_id: u16,
    },
    StashTab(usize),
    StashPagePrev,
    StashPageNext,
    StashCell {
        column: u8,
        row: u8,
        item_id: Option<u32>,
        secondary: bool,
        shift: bool,
        ctrl: bool,
    },
    StashGoldWithdraw,
    CubeCell {
        column: u8,
        row: u8,
        item_id: Option<u32>,
        secondary: bool,
    },
    CubeTransmute,
    VendorTab(usize),
    VendorCell {
        tab: u8,
        column: u8,
        row: u8,
        item_id: Option<u32>,
        secondary: bool,
        shift: bool,
    },
    VendorBuyMode,
    VendorSellMode,
    VendorRepair,
    VendorRepairAll,
    VendorRefresh,
    TradeOfferCell {
        column: u8,
        row: u8,
        item_id: Option<u32>,
    },
    TradeAccept,
    TradeGoldClick,
    MercEquipmentSlot {
        body_loc: u8,
        item_id: Option<u32>,
    },
    PartyLeave,
    PartyInvite {
        member: usize,
    },
    PartyLoot {
        member: usize,
    },
    PartyHostile {
        member: usize,
    },
    PartySquelch {
        member: usize,
    },
    GoldModalConfirm,
    GoldModalCancel,
    GoldModalSpinUp,
    GoldModalSpinDown,
}

/// Item hovered inside any open classic side panel, with its swapchain tooltip anchor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LegacyHoveredItem {
    pub item_id: u32,
    pub anchor_screen: Rect,
}

/// Active left-side panel payload.
#[derive(Clone, Debug)]
pub enum LegacyLeftPanel<'a> {
    Character(LegacyCharacterFrame<'a>),
    QuestLog(LegacyQuestLogFrame<'a>),
    Waypoints(LegacyWaypointsFrame<'a>),
    Stash(LegacyStashFrame<'a>),
    Cube(LegacyCubeFrame<'a>),
    Vendor(LegacyVendorFrame<'a>),
    Trade(LegacyTradeFrame<'a>),
    Mercenary(LegacyMercenaryFrame<'a>),
    Party(LegacyPartyFrame<'a>),
}

impl LegacyLeftPanel<'_> {
    pub const fn kind(&self) -> LegacyPanelKind {
        match self {
            Self::Character(_) => LegacyPanelKind::Character,
            Self::QuestLog(_) => LegacyPanelKind::QuestLog,
            Self::Waypoints(_) => LegacyPanelKind::Waypoints,
            Self::Stash(_) => LegacyPanelKind::Stash,
            Self::Cube(_) => LegacyPanelKind::Cube,
            Self::Vendor(_) => LegacyPanelKind::Vendor,
            Self::Trade(_) => LegacyPanelKind::Trade,
            Self::Mercenary(_) => LegacyPanelKind::Mercenary,
            Self::Party(_) => LegacyPanelKind::Party,
        }
    }
}

/// Active right-side panel payload.
#[derive(Clone, Debug)]
pub enum LegacyRightPanel<'a> {
    Inventory(LegacyInventoryFrame<'a>),
    SkillTree(LegacySkillTreeFrame<'a>),
}

impl LegacyRightPanel<'_> {
    pub const fn kind(&self) -> LegacyPanelKind {
        match self {
            Self::Inventory(_) => LegacyPanelKind::Inventory,
            Self::SkillTree(_) => LegacyPanelKind::SkillTree,
        }
    }
}

/// Complete frame description for all open classic side panels, optional top-left
/// hireling portrait, drop-gold modal, and cursor-carried item preview.
#[derive(Clone, Debug, Default)]
pub struct LegacyPanelsFrame<'a> {
    pub left: Option<LegacyLeftPanel<'a>>,
    pub right: Option<LegacyRightPanel<'a>>,
    /// Top-left classic hireling portrait drawn when a living mercenary exists.
    pub hireling_portrait: Option<LegacyMercenaryFrame<'a>>,
    /// Active Drop / Stash / Trade Gold modal drawn above open side panels.
    pub gold_modal: Option<LegacyGoldModalFrame<'a>>,
    /// Carried item preview drawn at the cursor above every panel.
    pub carried: Option<LegacyCarriedItem<'a>>,
}

/// Output produced by one frame of [`draw_legacy_panels`].
#[derive(Clone, Debug, Default)]
pub struct LegacyPanelsOutput {
    /// Interactive click hits fired this frame.
    pub hits: Vec<LegacyPanelsHit>,
    /// Swapchain-pixel occlusion rectangles covering all drawn panels, borders, and modals.
    pub covered: Vec<Rect>,
    /// Hovered item inside an open classic side panel (for tooltip rendering).
    pub hovered_item: Option<LegacyHoveredItem>,
    /// Hovered skill tree node (for skill tooltip rendering).
    pub hovered_skill: Option<SkillHover>,
}

/// Renders the active classic side panels, `800borderframe.dc6` stone chrome, optional
/// top-left hireling portrait, optional Drop Gold modal, and carried item preview into `list`.
pub fn draw_legacy_panels(
    list: &mut DrawList,
    space: &LegacyUiSpace,
    assets: &LegacyUiAssets,
    files: &dyn Files,
    frame: &LegacyPanelsFrame<'_>,
    input: &LegacyPanelInput,
) -> LegacyPanelsOutput {
    let mut out = LegacyPanelsOutput::default();

    // Top-left classic hireling portrait sits under open side panels.
    if let Some(ref merc) = frame.hireling_portrait {
        let p_rect = social_merc::draw_classic_hireling_portrait(list, space, assets, files, merc);
        out.covered.push(space.rect_to_screen(p_rect));
    }

    let left_open = frame.left.is_some();
    let right_open = frame.right.is_some();
    if left_open || right_open {
        let border_catchers =
            borders::draw_border_frame(list, space, assets, files, left_open, right_open);
        out.covered.extend(border_catchers);
    }

    // Modal blocks underlying side panel input while open.
    let panel_input = if frame.gold_modal.is_some() {
        LegacyPanelInput::default()
    } else {
        *input
    };

    // Left panel
    if let Some(ref left) = frame.left {
        match left {
            LegacyLeftPanel::Character(f) => {
                let (rect, hit) =
                    character::draw_character_panel(list, space, assets, files, f, &panel_input);
                out.covered.push(space.rect_to_screen(rect));
                out.hits.extend(hit);
            }
            LegacyLeftPanel::QuestLog(f) => {
                let (rect, hit) = quest_waypoint::draw_quest_log_panel(
                    list,
                    space,
                    assets,
                    files,
                    f,
                    &panel_input,
                );
                out.covered.push(space.rect_to_screen(rect));
                out.hits.extend(hit);
            }
            LegacyLeftPanel::Waypoints(f) => {
                let (rect, hit) = quest_waypoint::draw_waypoints_panel(
                    list,
                    space,
                    assets,
                    files,
                    f,
                    &panel_input,
                );
                out.covered.push(space.rect_to_screen(rect));
                out.hits.extend(hit);
            }
            LegacyLeftPanel::Stash(f) => {
                let (rect, hit, hover) =
                    containers::draw_stash_panel(list, space, assets, files, f, &panel_input);
                out.covered.push(space.rect_to_screen(rect));
                out.hits.extend(hit);
                if hover.is_some() {
                    out.hovered_item = hover;
                }
            }
            LegacyLeftPanel::Cube(f) => {
                let (rect, hit, hover) =
                    containers::draw_cube_panel(list, space, assets, files, f, &panel_input);
                out.covered.push(space.rect_to_screen(rect));
                out.hits.extend(hit);
                if hover.is_some() {
                    out.hovered_item = hover;
                }
            }
            LegacyLeftPanel::Vendor(f) => {
                let (rect, hit, hover) =
                    containers::draw_vendor_panel(list, space, assets, files, f, &panel_input);
                out.covered.push(space.rect_to_screen(rect));
                out.hits.extend(hit);
                if hover.is_some() {
                    out.hovered_item = hover;
                }
            }
            LegacyLeftPanel::Trade(f) => {
                let (rect, hit, hover) =
                    containers::draw_trade_panel(list, space, assets, files, f, &panel_input);
                out.covered.push(space.rect_to_screen(rect));
                out.hits.extend(hit);
                if hover.is_some() {
                    out.hovered_item = hover;
                }
            }
            LegacyLeftPanel::Mercenary(f) => {
                let (rect, hit, hover) =
                    social_merc::draw_mercenary_panel(list, space, assets, files, f, &panel_input);
                out.covered.push(space.rect_to_screen(rect));
                out.hits.extend(hit);
                if hover.is_some() {
                    out.hovered_item = hover;
                }
            }
            LegacyLeftPanel::Party(f) => {
                let (rect, hit) =
                    social_merc::draw_party_panel(list, space, assets, files, f, &panel_input);
                out.covered.push(space.rect_to_screen(rect));
                out.hits.extend(hit);
            }
        }
    }

    // Right panel
    if let Some(ref right) = frame.right {
        match right {
            LegacyRightPanel::Inventory(f) => {
                let (rect, hit, hover) =
                    inventory::draw_inventory_panel(list, space, assets, files, f, &panel_input);
                out.covered.push(space.rect_to_screen(rect));
                out.hits.extend(hit);
                if hover.is_some() {
                    out.hovered_item = hover;
                }
            }
            LegacyRightPanel::SkillTree(f) => {
                let (rect, hit, hover) =
                    skill_tree::draw_skill_tree_panel(list, space, assets, files, f, &panel_input);
                out.covered.push(space.rect_to_screen(rect));
                out.hits.extend(hit);
                out.hovered_skill = hover;
            }
        }
    }

    if let Some(LegacyLeftPanel::Character(ref f)) = frame.left {
        character::draw_character_tooltip(list, space, assets, files, f, &panel_input);
    }

    // Classic Drop / Stash / Trade Gold modal above panels
    if let Some(ref modal) = frame.gold_modal {
        let (rect, hit) = social_merc::draw_gold_modal(list, space, assets, files, modal, input);
        out.covered.push(space.rect_to_screen(rect));
        out.hits.extend(hit);
    }

    // Cursor-carried item preview drawn last above every panel (suppressed when modal open)
    if frame.gold_modal.is_none() {
        let carried = frame.carried.as_ref().or_else(|| {
            frame.right.as_ref().and_then(|r| match r {
                LegacyRightPanel::Inventory(inv) => inv.carried.as_ref(),
                LegacyRightPanel::SkillTree(_) => None,
            })
        });
        if let (Some(item), Some(cursor)) = (carried, input.cursor_legacy) {
            inventory::draw_carried_item_preview(list, space, assets, files, item, cursor);
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::character_panel::CharacterSheet;
    use crate::inventory::{body_loc, Location, WeaponSet};
    use crate::legacy_assets::{LegacyAspectMode, LegacyUiRect};
    use crate::skill_tree_panel::{SkillTreeState, SkillTreeTable, TreeNode};
    use crate::vendor_panel::VendorMode;
    use crate::waypoints_panel::WaypointState;

    struct EmptyFiles;
    impl Files for EmptyFiles {
        fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
            Err(format!("not found: {rel}"))
        }
    }

    fn space_800() -> LegacyUiSpace {
        LegacyUiSpace::from_sizes((800, 600), (800, 600), LegacyAspectMode::Pillarbox4x3)
    }

    fn click_at(p: [f32; 2]) -> LegacyPanelInput {
        LegacyPanelInput {
            cursor_legacy: Some(p),
            down: false,
            clicked: true,
            secondary_clicked: false,
            shift: false,
            ctrl: false,
        }
    }

    fn sample_skill_table() -> SkillTreeTable {
        SkillTreeTable {
            nodes: vec![
                TreeNode {
                    skill_id: 96,
                    name: "Sacrifice".into(),
                    class: "pal".into(),
                    page: 1,
                    row: 1,
                    column: 1,
                    icon_cel: 0,
                    req_level: 1,
                    max_level: 20,
                    req_skills: vec![],
                },
                TreeNode {
                    skill_id: 97,
                    name: "Smite".into(),
                    class: "pal".into(),
                    page: 1,
                    row: 1,
                    column: 3,
                    icon_cel: 2,
                    req_level: 1,
                    max_level: 20,
                    req_skills: vec![],
                },
                TreeNode {
                    skill_id: 98,
                    name: "Might".into(),
                    class: "pal".into(),
                    page: 2,
                    row: 1,
                    column: 1,
                    icon_cel: 4,
                    req_level: 1,
                    max_level: 20,
                    req_skills: vec![],
                },
                TreeNode {
                    skill_id: 99,
                    name: "Prayer".into(),
                    class: "pal".into(),
                    page: 3,
                    row: 1,
                    column: 1,
                    icon_cel: 6,
                    req_level: 1,
                    max_level: 20,
                    req_skills: vec![],
                },
            ],
        }
    }

    #[test]
    fn all_eleven_panels_align_to_400x600_halves_and_clear_bottom_hud() {
        let space = space_800();
        let left_frame = side_frame_rect(&space, PanelSide::Left);
        let right_frame = side_frame_rect(&space, PanelSide::Right);
        assert_eq!(left_frame, LegacyUiRect::new(0.0, 0.0, 400.0, HUD_BAR_TOP_Y));
        assert_eq!(right_frame, LegacyUiRect::new(400.0, 0.0, 400.0, HUD_BAR_TOP_Y));
        // Halves meet cleanly at x = 400 with zero overlap and stop above HUD_BAR_TOP_Y.
        assert_eq!(left_frame.right(), right_frame.x);
        assert!(left_frame.bottom() <= HUD_BAR_TOP_Y);
        assert!(right_frame.bottom() <= HUD_BAR_TOP_Y);

        let left_panel = panel_rect(&space, PanelSide::Left);
        let right_panel = panel_rect(&space, PanelSide::Right);
        assert_eq!(left_panel, LegacyUiRect::new(80.0, 60.0, 320.0, 432.0));
        assert_eq!(right_panel, LegacyUiRect::new(400.0, 60.0, 320.0, 432.0));
        // Both content panels sit strictly above both the bottom HUD bar (545) and orbs (496).
        assert!(left_panel.bottom() <= HUD_ORB_TOP_Y);
        assert!(right_panel.bottom() <= HUD_ORB_TOP_Y);
        assert!(left_panel.bottom() <= HUD_BAR_TOP_Y);
        assert!(right_panel.bottom() <= HUD_BAR_TOP_Y);

        // Verify all 11 panel kinds draw cleanly inside their 400px half with zero HUD overlap.
        let assets = LegacyUiAssets::new();
        let files = EmptyFiles;
        let table = sample_skill_table();
        let empty_input = LegacyPanelInput::default();

        assert_eq!(LegacyPanelKind::ALL.len(), 11);
        for kind in LegacyPanelKind::ALL {
            let mut list = DrawList::new();
            let frame = match kind {
                LegacyPanelKind::Character => LegacyPanelsFrame {
                    left: Some(LegacyLeftPanel::Character(LegacyCharacterFrame::default())),
                    ..Default::default()
                },
                LegacyPanelKind::Inventory => LegacyPanelsFrame {
                    right: Some(LegacyRightPanel::Inventory(LegacyInventoryFrame {
                        expansion: true,
                        bag_size: [10, 4],
                        ..Default::default()
                    })),
                    ..Default::default()
                },
                LegacyPanelKind::SkillTree => LegacyPanelsFrame {
                    right: Some(LegacyRightPanel::SkillTree(LegacySkillTreeFrame {
                        active_tab: 0,
                        tab_labels: ["Defensive", "Offensive", "Combat"],
                        table: &table,
                        state: SkillTreeState {
                            class_code: "pal",
                            class_index: 3,
                            ranks: &[(99, 1)],
                            effective: &[(99, 1)],
                            remaining: Some(1),
                            requests: true,
                            level: Some(12),
                            ranks_complete: true,
                        },
                    })),
                    ..Default::default()
                },
                LegacyPanelKind::QuestLog => LegacyPanelsFrame {
                    left: Some(LegacyLeftPanel::QuestLog(LegacyQuestLogFrame {
                        expansion: true,
                        ..Default::default()
                    })),
                    ..Default::default()
                },
                LegacyPanelKind::Waypoints => LegacyPanelsFrame {
                    left: Some(LegacyLeftPanel::Waypoints(LegacyWaypointsFrame {
                        expansion: true,
                        ..Default::default()
                    })),
                    ..Default::default()
                },
                LegacyPanelKind::Stash => LegacyPanelsFrame {
                    left: Some(LegacyLeftPanel::Stash(LegacyStashFrame {
                        expansion: true,
                        grid_size: [10, 10],
                        ..Default::default()
                    })),
                    ..Default::default()
                },
                LegacyPanelKind::Cube => LegacyPanelsFrame {
                    left: Some(LegacyLeftPanel::Cube(LegacyCubeFrame::default())),
                    ..Default::default()
                },
                LegacyPanelKind::Vendor => LegacyPanelsFrame {
                    left: Some(LegacyLeftPanel::Vendor(LegacyVendorFrame::default())),
                    ..Default::default()
                },
                LegacyPanelKind::Trade => LegacyPanelsFrame {
                    left: Some(LegacyLeftPanel::Trade(LegacyTradeFrame::default())),
                    ..Default::default()
                },
                LegacyPanelKind::Mercenary => LegacyPanelsFrame {
                    left: Some(LegacyLeftPanel::Mercenary(LegacyMercenaryFrame::default())),
                    ..Default::default()
                },
                LegacyPanelKind::Party => LegacyPanelsFrame {
                    left: Some(LegacyLeftPanel::Party(LegacyPartyFrame::default())),
                    ..Default::default()
                },
            };
            let out = draw_legacy_panels(&mut list, &space, &assets, &files, &frame, &empty_input);
            assert!(
                !list.quads.is_empty(),
                "panel {kind:?} must emit draw commands"
            );
            assert!(
                !out.covered.is_empty(),
                "panel {kind:?} must emit occlusion catchers"
            );
            for r in &out.covered {
                assert!(
                    r.y + r.h <= HUD_BAR_TOP_Y + 0.01,
                    "panel {kind:?} catcher {r:?} overlaps bottom HUD bar (y >= {HUD_BAR_TOP_Y})"
                );
                match kind.side() {
                    PanelSide::Left => assert!(
                        r.x >= 0.0 && r.x + r.w <= 400.01,
                        "left panel {kind:?} rect {r:?} escaped left 400px half"
                    ),
                    PanelSide::Right => assert!(
                        r.x >= 399.99 && r.x + r.w <= 800.01,
                        "right panel {kind:?} rect {r:?} escaped right 400px half"
                    ),
                }
            }
        }
    }

    #[test]
    fn inventory_10x4_cell_and_equipment_hit_testing() {
        let space = space_800();
        let assets = LegacyUiAssets::new();
        let files = EmptyFiles;
        let panel = panel_rect(&space, PanelSide::Right);

        let items = [
            LegacyInventoryItem {
                item: LegacyGridItem {
                    id: 101,
                    label: "Short Sword",
                    size: [1, 3],
                    invfile: Some("invssd"),
                    quality: LegacyItemQuality::Magic,
                    ethereal: false,
                    unusable: false,
                    socketed: true,
                    quantity: None,
                },
                location: Location::Bag { column: 2, row: 1 },
            },
            LegacyInventoryItem {
                item: LegacyGridItem {
                    id: 202,
                    label: "Cap",
                    size: [2, 2],
                    invfile: Some("invcap"),
                    quality: LegacyItemQuality::Unique,
                    ethereal: false,
                    unusable: false,
                    socketed: false,
                    quantity: None,
                },
                location: Location::Equipment(body_loc::HEAD),
            },
        ];

        let inv_frame = LegacyInventoryFrame {
            expansion: true,
            bag_size: [10, 4],
            items: &items,
            gold: Some(12345),
            weapon_set: Some(WeaponSet::One),
            carried: None,
        };

        // Click every corner cell of 10x4 grid and verify exact (col, row) and item hit
        for (col, row, expected_id) in [
            (0, 0, None),
            (9, 3, None),
            (2, 1, Some(101)),
            (2, 3, Some(101)),
            (3, 1, None),
        ] {
            let cell = inventory::bag_cell_rect(panel, col, row);
            let mut list = DrawList::new();
            let (_, hit, hover) = inventory::draw_inventory_panel(
                &mut list,
                &space,
                &assets,
                &files,
                &inv_frame,
                &click_at(cell.center()),
            );
            assert_eq!(
                hit,
                Some(LegacyPanelsHit::InventoryCell {
                    column: col,
                    row,
                    item_id: expected_id,
                    secondary: false,
                    shift: false,
                    ctrl: false,
                })
            );
            assert_eq!(hover.map(|h| h.item_id), expected_id);
        }

        // Equipment head slot click hits item 202
        let head = inventory::paperdoll_slot_rect(panel, body_loc::HEAD).unwrap();
        let mut list = DrawList::new();
        let (_, hit, hover) = inventory::draw_inventory_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &inv_frame,
            &click_at(head.center()),
        );
        assert_eq!(
            hit,
            Some(LegacyPanelsHit::EquipmentSlot {
                body_loc: body_loc::HEAD,
                item_id: Some(202),
                secondary: false,
            })
        );
        assert_eq!(hover.map(|h| h.item_id), Some(202));

        // Close button hit
        let close = inventory::close_button_rect(panel);
        let mut list = DrawList::new();
        let (_, hit, _) = inventory::draw_inventory_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &inv_frame,
            &click_at(close.center()),
        );
        assert_eq!(hit, Some(LegacyPanelsHit::Close(LegacyPanelKind::Inventory)));
    }

    #[test]
    fn waypoint_rows_and_act_tabs_hit_test_accurately() {
        let space = space_800();
        let assets = LegacyUiAssets::new();
        let files = EmptyFiles;
        let panel = panel_rect(&space, PanelSide::Left);

        let rows = [
            LegacyWaypointRow {
                waypoint: 0,
                level_id: 1,
                name: "Rogue Encampment",
                state: WaypointState::Current,
                terrorized: false,
            },
            LegacyWaypointRow {
                waypoint: 1,
                level_id: 3,
                name: "Cold Plains",
                state: WaypointState::Unlocked,
                terrorized: true,
            },
            LegacyWaypointRow {
                waypoint: 2,
                level_id: 4,
                name: "Stony Field",
                state: WaypointState::Locked,
                terrorized: false,
            },
        ];
        let wp_frame = LegacyWaypointsFrame {
            expansion: true,
            active_tab: 0,
            title: "Waypoints",
            rows: &rows,
        };

        // Row 0 (Current) is not clickable
        let mut list = DrawList::new();
        let (_, hit0) = quest_waypoint::draw_waypoints_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &wp_frame,
            &click_at(quest_waypoint::waypoint_row_rect(panel, 0).center()),
        );
        assert_eq!(hit0, None);

        // Row 1 (Unlocked) emits WaypointSelect
        let mut list = DrawList::new();
        let (_, hit1) = quest_waypoint::draw_waypoints_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &wp_frame,
            &click_at(quest_waypoint::waypoint_row_rect(panel, 1).center()),
        );
        assert_eq!(
            hit1,
            Some(LegacyPanelsHit::WaypointSelect {
                waypoint: 1,
                level_id: 3,
            })
        );

        // Row 2 (Locked) is not clickable
        let mut list = DrawList::new();
        let (_, hit2) = quest_waypoint::draw_waypoints_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &wp_frame,
            &click_at(quest_waypoint::waypoint_row_rect(panel, 2).center()),
        );
        assert_eq!(hit2, None);

        // Act IV tab click emits WaypointTab(3)
        let tab3 = quest_waypoint::waypoint_tab_rect(panel, 3, true);
        let mut list = DrawList::new();
        let (_, tab_hit) = quest_waypoint::draw_waypoints_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &wp_frame,
            &click_at(tab3.center()),
        );
        assert_eq!(tab_hit, Some(LegacyPanelsHit::WaypointTab(3)));

        // All 9 waypoint rows stay inside panel bounds and strictly above the close button
        let row8 = quest_waypoint::waypoint_row_rect(panel, 8);
        let close = quest_waypoint::waypoint_close_rect(panel);
        assert!(row8.bottom() <= close.y);
    }

    #[test]
    fn skill_tree_tab_and_node_hit_testing() {
        let space = space_800();
        let assets = LegacyUiAssets::new();
        let files = EmptyFiles;
        let panel = panel_rect(&space, PanelSide::Right);
        let table = sample_skill_table();

        // Tab 2 shows page 1 (Sacrifice at col=1,row=1; Smite at col=3,row=1)
        let frame = LegacySkillTreeFrame {
            active_tab: 2,
            tab_labels: ["Defensive", "Offensive", "Combat"],
            table: &table,
            state: SkillTreeState {
                class_code: "pal",
                class_index: 3,
                ranks: &[(96, 1), (97, 0)],
                effective: &[(96, 3), (97, 0)],
                remaining: Some(2),
                requests: true,
                level: Some(12),
                ranks_complete: true,
            },
        };

        // Click tab 0 on right edge
        let tab0 = skill_tree::tab_rect(panel, 0).unwrap();
        let mut list = DrawList::new();
        let (_, hit, _) = skill_tree::draw_skill_tree_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &frame,
            &click_at(tab0.center()),
        );
        assert_eq!(hit, Some(LegacyPanelsHit::SkillTreeTab(0)));

        // Click Smite node at (col 3, row 1) -> emits SkillTreeNode { skill_id: 97 }
        let smite_rect = skill_tree::skill_node_rect(panel, 3, 1).unwrap();
        let mut list = DrawList::new();
        let (_, hit, hover) = skill_tree::draw_skill_tree_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &frame,
            &click_at(smite_rect.center()),
        );
        assert_eq!(hit, Some(LegacyPanelsHit::SkillTreeNode { skill_id: 97 }));
        assert_eq!(hover.map(|h| h.skill_id), Some(97));
    }

    #[test]
    fn character_value_boxes_show_computed_tooltips() {
        use crate::character_panel::{CharacterSheetTooltips, SkillStats};
        let space = space_800();
        let assets = LegacyUiAssets::new();
        let left = panel_rect(&space, PanelSide::Left);
        let sheet = CharacterSheet {
            attributes: [Some(40), Some(30), Some(50), Some(15)],
            attribute_totals: [Some(45), Some(30), Some(50), Some(15)],
            life: [Some(90), Some(120)],
            mana: [Some(40), Some(60)],
            stamina: [Some(80), Some(100)],
            tooltips: CharacterSheetTooltips {
                left_attack_rating: Some("left rating tip"),
                right_attack_rating: Some("right rating tip"),
                defense: Some("defense tip\nsecond line"),
                fire_resist: Some("fire tip"),
                cold_resist: Some("cold tip"),
                lightning_resist: Some("lightning tip"),
                poison_resist: Some("poison tip"),
                base_max_life: Some(100),
                base_max_mana: Some(50),
                base_max_stamina: Some(100),
            },
            ..Default::default()
        };
        let at = |x: f32, y: f32| Some([left.x + x, left.y + y]);
        let tip = |sheet: &CharacterSheet<'_>, cursor| character::hovered_value_tip(left, sheet, cursor).map(|(_, t)| t);
        for (x, y, text) in [
            (95.0, 90.0, "Base Value: 40"),
            (290.0, 155.0, "left rating tip"),
            (290.0, 177.0, "right rating tip"),
            (290.0, 200.0, "defense tip\nsecond line"),
            (252.0, 263.0, "Base Value: 100"),
            (252.0, 300.0, "Base Value: 50"),
            (290.0, 340.0, "fire tip"),
            (290.0, 364.0, "cold tip"),
            (290.0, 388.0, "lightning tip"),
            (290.0, 412.0, "poison tip"),
        ] {
            assert_eq!(tip(&sheet, at(x, y)).as_deref(), Some(text), "at {x},{y}");
        }
        assert_eq!(tip(&sheet, at(95.0, 150.0)), None, "an unraised attribute");
        assert_eq!(tip(&sheet, at(252.0, 239.0)), None, "unbuffed stamina");
        assert_eq!(tip(&sheet, at(10.0, 10.0)), None);
        assert_eq!(tip(&sheet, None), None);
        let hidden = CharacterSheet { left: SkillStats { rating_row: Some(false), ..Default::default() }, ..sheet };
        assert_eq!(tip(&hidden, at(290.0, 155.0)), None, "a hidden rating box");

        let draw = |cursor| {
            let frame = LegacyPanelsFrame {
                left: Some(LegacyLeftPanel::Character(LegacyCharacterFrame { sheet, can_spend: [false; 4] })),
                ..Default::default()
            };
            let input = LegacyPanelInput { cursor_legacy: cursor, ..Default::default() };
            let mut list = DrawList::new();
            draw_legacy_panels(&mut list, &space, &assets, &EmptyFiles, &frame, &input);
            list.quads.len()
        };
        assert!(draw(at(290.0, 200.0)) > draw(at(10.0, 10.0)), "the hovered box draws a tooltip");
    }

    #[test]
    fn character_stat_spend_and_container_social_hits() {
        let space = space_800();
        let assets = LegacyUiAssets::new();
        let files = EmptyFiles;
        let left = panel_rect(&space, PanelSide::Left);

        // Character Sheet `+` Strength button
        let char_frame = LegacyCharacterFrame {
            sheet: CharacterSheet {
                name: Some("Paladin"),
                class_name: Some("Paladin"),
                level: Some(25),
                stat_points: Some(5),
                attributes: [Some(40), Some(30), Some(50), Some(15)],
                attribute_totals: [Some(45), Some(30), Some(50), Some(15)],
                resistances: [Some(75), Some(40), Some(75), Some(-10)],
                resistance_caps: [Some(75), Some(75), Some(75), Some(75)],
                ..Default::default()
            },
            can_spend: [true, true, true, true],
        };
        let str_btn = character::stat_button_rect(left, Attribute::Strength);
        let mut list = DrawList::new();
        let mut shift_click = click_at(str_btn.center());
        shift_click.shift = true;
        let (_, hit) = character::draw_character_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &char_frame,
            &shift_click,
        );
        assert_eq!(
            hit,
            Some(LegacyPanelsHit::StatSpend {
                attr: Attribute::Strength,
                shift: true,
                ctrl: false,
            })
        );

        // Cube Transmute button
        let cube_frame = LegacyCubeFrame {
            items: &[],
            transmute_ready: true,
        };
        let mut list = DrawList::new();
        let (_, hit, _) = containers::draw_cube_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &cube_frame,
            &click_at(containers::cube_transmute_rect(left).center()),
        );
        assert_eq!(hit, Some(LegacyPanelsHit::CubeTransmute));

        // Vendor Repair All button in smith mode
        let vendor_frame = LegacyVendorFrame {
            mode: VendorMode::Repair,
            ..Default::default()
        };
        let repair_all_rect = LegacyUiRect::new(
            left.x + containers::VENDOR_REPAIR_ALL_X,
            left.y + containers::VENDOR_BTN_Y,
            borders::BUYSELL_BTN_SIZE,
            borders::BUYSELL_BTN_SIZE,
        );
        let mut list = DrawList::new();
        let (_, hit, _) = containers::draw_vendor_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &vendor_frame,
            &click_at(repair_all_rect.center()),
        );
        assert_eq!(hit, Some(LegacyPanelsHit::VendorRepairAll));

        // Party Invite button on row 0
        let party_rows = [LegacyPartyRow {
            name: "Sorceress",
            class_name: "Sorceress",
            level: Some(30),
            area: "Rogue Encampment",
            is_local: false,
            in_party: false,
            invite_label: Some("Invite"),
            can_invite_or_accept: true,
            loot_allowed: false,
            hardcore: true,
            hostile: false,
            squelched: false,
        }];
        let party_frame = LegacyPartyFrame {
            local_name: "Paladin",
            in_party: false,
            rows: &party_rows,
        };
        let row0 = social_merc::party_row_rect(left, 0);
        let invite_pt = [row0.x + 190.0, row0.y + 10.0];
        let mut list = DrawList::new();
        let (_, hit) = social_merc::draw_party_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &party_frame,
            &click_at(invite_pt),
        );
        assert_eq!(hit, Some(LegacyPanelsHit::PartyInvite { member: 0 }));

        // Quest Log icon click on slot 0
        let quests = [LegacyQuestSlot {
            log_index: 0,
            act: 1,
            icon_number: 1,
            slot: 0,
            title: "Den of Evil",
            frame: 0,
            completed: false,
        }];
        let quest_frame = LegacyQuestLogFrame {
            expansion: true,
            active_tab: 0,
            selected_quest: None,
            quests: &quests,
            short_description: "Den of Evil",
            long_description: "Clear the Den of Evil.",
            speech_available: true,
        };
        let slot0 = quest_waypoint::quest_slot_rect(left, 0).unwrap();
        let mut list = DrawList::new();
        let (_, hit) = quest_waypoint::draw_quest_log_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &quest_frame,
            &click_at(slot0.center()),
        );
        assert_eq!(hit, Some(LegacyPanelsHit::QuestSelect(0)));
    }

    #[test]
    fn pillarbox_1080p_and_640x480_alignment_and_modal_blocks_panels() {
        // 800x600 inside 1920x1080 Pillarbox4x3 (x in [240..1680], scale 1.8)
        let space_1080 =
            LegacyUiSpace::from_sizes((800, 600), (1920, 1080), LegacyAspectMode::Pillarbox4x3);
        let ui_in_bar = Input {
            cursor: [100.0, 300.0],
            released: true,
            ..Input::default()
        };
        let converted =
            LegacyPanelInput::from_ui_input(&space_1080, &ui_in_bar, false, false, false, false);
        assert_eq!(converted.cursor_legacy, None);

        // 640x480 mode places left at (0, 0) and right at (320, 0), both clearing HUD (y <= 432)
        let space_640 =
            LegacyUiSpace::from_sizes((640, 480), (640, 480), LegacyAspectMode::Pillarbox4x3);
        assert_eq!(
            panel_rect(&space_640, PanelSide::Left),
            LegacyUiRect::new(0.0, 0.0, 320.0, 432.0)
        );
        assert_eq!(
            panel_rect(&space_640, PanelSide::Right),
            LegacyUiRect::new(320.0, 0.0, 320.0, 432.0)
        );

        // Widescreen 1066x600 and 853x480 anchor left/right panels and stone borders to outer edges.
        let space_wide_600 =
            LegacyUiSpace::from_sizes((1066, 600), (1920, 1080), LegacyAspectMode::WidescreenFit);
        assert!(!space_wide_600.is_640());
        assert_eq!(panel_rect(&space_wide_600, PanelSide::Left), LegacyUiRect::new(80.0, 60.0, 320.0, 432.0));
        assert_eq!(panel_rect(&space_wide_600, PanelSide::Right), LegacyUiRect::new(666.0, 60.0, 320.0, 432.0));
        assert_eq!(side_frame_rect(&space_wide_600, PanelSide::Left), LegacyUiRect::new(0.0, 0.0, 400.0, HUD_BAR_TOP_Y));
        assert_eq!(side_frame_rect(&space_wide_600, PanelSide::Right), LegacyUiRect::new(666.0, 0.0, 400.0, HUD_BAR_TOP_Y));

        let space_wide_480 =
            LegacyUiSpace::from_sizes((853, 480), (1920, 1080), LegacyAspectMode::WidescreenFit);
        assert!(space_wide_480.is_640());
        assert_eq!(panel_rect(&space_wide_480, PanelSide::Left), LegacyUiRect::new(0.0, 0.0, 320.0, 432.0));
        assert_eq!(panel_rect(&space_wide_480, PanelSide::Right), LegacyUiRect::new(533.0, 0.0, 320.0, 432.0));

        // Open Drop Gold modal blocks underlying panel clicks and catches its own Confirm button
        let space = space_800();
        let assets = LegacyUiAssets::new();
        let files = EmptyFiles;
        let left = panel_rect(&space, PanelSide::Left);
        let modal_rect = social_merc::gold_modal_rect(&space);
        let confirm_center = [modal_rect.x + 35.0 + 16.0, modal_rect.y + 115.0 + 16.0];
        let close_center = character::close_button_rect(left).center();

        let frame = LegacyPanelsFrame {
            left: Some(LegacyLeftPanel::Character(LegacyCharacterFrame::default())),
            gold_modal: Some(LegacyGoldModalFrame {
                title: "Drop Gold",
                amount_text: "500",
                confirm_enabled: true,
            }),
            ..Default::default()
        };

        // Clicking Character close button while modal is open does NOT fire Close(Character)
        let mut list = DrawList::new();
        let out_blocked =
            draw_legacy_panels(&mut list, &space, &assets, &files, &frame, &click_at(close_center));
        assert!(out_blocked.hits.is_empty());

        // Clicking modal Confirm fires GoldModalConfirm
        let mut list = DrawList::new();
        let out_ok = draw_legacy_panels(
            &mut list,
            &space,
            &assets,
            &files,
            &frame,
            &click_at(confirm_center),
        );
        assert_eq!(out_ok.hits, vec![LegacyPanelsHit::GoldModalConfirm]);
    }

    #[test]
    fn stash_trade_merc_and_carried_preview_interactions() {
        let space = space_800();
        let assets = LegacyUiAssets::new();
        let files = EmptyFiles;
        let left = panel_rect(&space, PanelSide::Left);
        let right = panel_rect(&space, PanelSide::Right);

        // Stash 10x10 cell click + page next arrow
        let stash_items = [LegacyContainerItem {
            item: LegacyGridItem {
                id: 77,
                label: "El Rune",
                size: [1, 1],
                invfile: Some("invr01"),
                quality: LegacyItemQuality::Crafted,
                ethereal: false,
                unusable: false,
                socketed: false,
                quantity: None,
            },
            column: 4,
            row: 5,
        }];
        let stash_frame = LegacyStashFrame {
            expansion: true,
            grid_size: [10, 10],
            tab_labels: &["Personal", "Shared I"],
            active_tab: 0,
            show_page_nav: true,
            page_label: "Page 1",
            gold_bank: Some(50_000),
            gold_max_label: "Max Gold: 2,500,000",
            items: &stash_items,
        };
        let stash_origin = containers::stash_grid_origin(left, true, [10, 10]);
        let cell_4_5 = borders::grid_item_rect(stash_origin, 4, 5, [1, 1]);
        let mut list = DrawList::new();
        let (_, hit, hover) = containers::draw_stash_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &stash_frame,
            &click_at(cell_4_5.center()),
        );
        assert_eq!(
            hit,
            Some(LegacyPanelsHit::StashCell {
                column: 4,
                row: 5,
                item_id: Some(77),
                secondary: false,
                shift: false,
                ctrl: false,
            })
        );
        assert_eq!(hover.map(|h| h.item_id), Some(77));

        // Player Trade: locked Accept button ignores click; unlocked fires TradeAccept
        let mut trade_frame = LegacyTradeFrame {
            partner_name: "Partner",
            local_name: "Hero",
            accept_locked: true,
            ..Default::default()
        };
        let accept_pt = [
            left.x + containers::TRADE_READY_US_POS[0] + 16.0,
            left.y + containers::TRADE_READY_US_POS[1] + 16.0,
        ];
        let mut list = DrawList::new();
        let (_, hit_locked, _) = containers::draw_trade_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &trade_frame,
            &click_at(accept_pt),
        );
        assert_eq!(hit_locked, None);
        trade_frame.accept_locked = false;
        let mut list = DrawList::new();
        let (_, hit_open, _) = containers::draw_trade_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &trade_frame,
            &click_at(accept_pt),
        );
        assert_eq!(hit_open, Some(LegacyPanelsHit::TradeAccept));

        // Mercenary equipment slot click + carried preview
        let merc_items = [LegacyMercItem {
            body_loc: body_loc::TORSO,
            item: LegacyGridItem {
                id: 303,
                label: "Quilted Armor",
                size: [2, 3],
                invfile: Some("invqui"),
                quality: LegacyItemQuality::Rare,
                ethereal: true,
                unusable: false,
                socketed: false,
                quantity: None,
            },
        }];
        let merc_frame = LegacyMercenaryFrame {
            name: "Emilio",
            portrait_icon: Some("act2hireableicon"),
            level: Some(45),
            life_percent: Some(80),
            equipment: &merc_items,
            ..Default::default()
        };
        let torso_slot = &social_merc::MERC_SLOTS[1];
        let torso_center = [
            left.x + torso_slot.rect[0] + torso_slot.rect[2] * 0.5,
            left.y + torso_slot.rect[1] + torso_slot.rect[3] * 0.5,
        ];
        let mut list = DrawList::new();
        let (_, hit_merc, hover_merc) = social_merc::draw_mercenary_panel(
            &mut list,
            &space,
            &assets,
            &files,
            &merc_frame,
            &click_at(torso_center),
        );
        assert_eq!(
            hit_merc,
            Some(LegacyPanelsHit::MercEquipmentSlot {
                body_loc: body_loc::TORSO,
                item_id: Some(303),
            })
        );
        assert_eq!(hover_merc.map(|h| h.item_id), Some(303));

        // Weapon swap tab & carried item preview render cleanly on right Inventory panel
        let inv_frame = LegacyInventoryFrame {
            expansion: true,
            bag_size: [10, 4],
            carried: Some(LegacyCarriedItem {
                id: 505,
                label: "Grand Charm",
                size: [1, 3],
                invfile: Some("invch3"),
                ethereal: false,
            }),
            ..Default::default()
        };
        let swap_pt = [
            right.x + inventory::SWAP_RIGHT_ARM_RECT[0] + 20.0,
            right.y + inventory::SWAP_RIGHT_ARM_RECT[1] + 10.0,
        ];
        let full = LegacyPanelsFrame {
            right: Some(LegacyRightPanel::Inventory(inv_frame)),
            ..Default::default()
        };
        let mut list = DrawList::new();
        let out = draw_legacy_panels(&mut list, &space, &assets, &files, &full, &click_at(swap_pt));
        assert_eq!(out.hits, vec![LegacyPanelsHit::WeaponSwap]);
        assert!(!list.quads.is_empty());
    }
}
