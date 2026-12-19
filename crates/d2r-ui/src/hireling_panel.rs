//! The hireling (mercenary) inventory panel drawn from its installed HD layout, shared by offline and online games.
//! Display only: it shows what the product supplies about the hireling and never estimates a missing value.
//!
//! SOURCE (installed `data/global/ui/layouts/hirelinginventorypanelhd.json`, read through [`Assets::layout`] and
//! `_profilehd.json`; read on the frozen 3.3.93847 host, 18703 bytes):
//! - root `HirelingInventoryPanel`: `rect` `$LeftPanelRect`, `anchor` `$LeftPanelAnchor` (the left panel's place, like
//!   the character panel), `slotBackgroundFilename` `PANEL\Hireling\HireablePanel\Hireables_Paperdoll` and
//!   `slotBackgroundOverrides` (comment "limited to 20 overrides"): rows `monsterClass` / `rightBackgroundFrame` /
//!   `leftBackgroundFrame` 271 0/0, 338 1/1, 359 2/3, 560 4/4, 561 2/2.
//! - children in drawing order: `ImageWidget` `Background` (`\PANEL\Hireling\HirelingPanel`), a `ClickCatcherWidget`
//!   (`$PanelClickCatcherRect`), `ImageWidget` `LeftHinge`, `TextBoxWidget` `Title` (`@MiniPanelHireinv`
//!   "Mercenary"), four `InventorySlotWidget`s (`slot_head`, `slot_torso`, `slot_right_arm`, `slot_left_arm`; each
//!   with `location`, `backgroundFilename`, `gemSocketFilename`, `cellSize` and `isHireable` true), the empty value
//!   box `CharacterName`, `HPTitle` (`@strchrlif`) / `HPStat`, `HireTypeText` (`@strchrlvl` "Level", layout comment
//!   "Level"), `ExpBarWidget` `XpProgress` (`PANEL\Hireling\Hireling_ExpBar`, frame 0, `isHireling`, `hitMargin`),
//!   titles and value boxes for strength (`StrengthStat`), dexterity (`DexStat`), damage (group `Damage` >
//!   `DamageStat` / `DamageStatTop` / `DamageStatBottom`), defense (`ArmorClass`) and the four resistances
//!   (`FireText`, `ColdText`, `LightningText`, `PoisonText`), the `ButtonWidget`s `AdvancedStats`
//!   (`HirelingInventoryPanelMessage:ToggleAdvancedStats`) and `CloseButton` (`HirelingInventoryPanelMessage:Close`,
//!   sound `cursor_close_window_hd`), and three `HirelingSkillIconWidget`s `Skill0..2` (`rect` with `scale` 0.6,
//!   `skillIconFilename` `Spells/Hireables/HrSkillIcon`). The file also carries commented-out `NextLevelXP`,
//!   `ConnectorWord` and `CurrentXP` boxes; a comment is not a widget, so they are not drawn.
//! - Every placement, sprite, frame, style, string key, sound and click message comes from the layout. This module
//!   holds no panel geometry or artwork.
//! - STATIC (installed `hireling.txt`): the `Class` column is 271 (Rogue Scout), 338 (Desert Mercenary), 359
//!   (Eastern Sorceror) and 560 / 561 (Barbarian 1hs / 2hs), the same numbers as the layout's `monsterClass`
//!   overrides. So [`HirelingSheet::monster_class`] is the hireling row's `Class`.
//! - STATIC (installed `skilldesc.txt`): the column `HireableIconCel` is filled only for the hireling skills (fire
//!   arrow 1, inner sight 0, jab 5, ..., taunt 28), next to the player tree's `IconCel`. HYPOTHESIS: it is the frame
//!   of `HrSkillIcon` the skill icon widget draws; the product passes it in [`HirelingSheet::skill_icons`].
//!
//! Reused (equivalent drawing and formatting, no copies):
//! - [`crate::inventory::draw_item`]: an equipped item picture, centred in its slot rect (the inventory's HYPOTHESIS),
//!   or its label when the picture does not resolve; the slot's paperdoll background only while the slot is empty
//!   (the inventory's HYPOTHESIS).
//! - [`crate::character_panel`]: the layout tree flattening rule (child rects relative to the parent widget), the
//!   multi-line text drawing (`Fire\nResistance`), [`format_string`], the resistance string
//!   `@CharacterSheetResistanceStat` "%d%%" and the damage rule ([`Measured`]: one range in `DamageStat`, two in the
//!   `Top` / `Bottom` pair, written `min-max`), and [`CharacterSheet::level_progress`] for the experience bar (cut
//!   to the fraction of the current level, like the character panel's `ProgressBarWidget`).
//!
//! HYPOTHESIS:
//! - Value boxes are filled by name, as on the character panel. `HPStat` shows `current/maximum` life and only when
//!   both are known (the separator is not from an installed string).
//! - `HireTypeText` shows its layout label followed by the level ("Level 25") when the level is known, else the
//!   label alone. UNRESOLVED: whether the original adds the hireling type or another word there.
//! - Checked against every installed hireling inventory layout (HD, SD `hirelinginventorypanel.json` and
//!   `controller/hirelinginventorypanelhd.json`) and the installed strings; no source contradicts the two rules above
//!   and none fixes them:
//!   - `HPStat` has no `text` or format in any layout (HD: centred box 237x59; SD: left, 8pt, 80x20). The installed
//!     life formats are not tied to this box: `panelhealth` "Life: %d / %d" (with spaces) and
//!     `BeltQuantityFormatString` "%d/%d" belong to other widgets.
//!   - The level caption: SD has a separate caption `LevelTitle` (`@strchrlvl`) and value box `Level` (right
//!     aligned); HD merges them into the one box `HireTypeText` whose `text` is `@strchrlvl` "Level"; the controller
//!     layout's `HireTypeText` has no `text` (so the product writes the whole line there). The widget name and the
//!     installed `LevelAndClassDescription` "Level %d %s" keep the hireling type open (not tied to this box).
//! - The hireling's party class icon (installed `pettype.txt` `hireable` `micon#` / `baseicon`) is not part of this
//!   panel: no hireling inventory layout names it. It belongs to the `HireablesPanel` party frame portrait
//!   (`hireablespanelhd.json`: the `AbstractImageWidget` `Template` with `Name`, `Counter` and `Health`,
//!   `mercenaryIconTooltipMouseoverDelay`, commented `testPartyIcons`; tooltip strings `hireiconinfo1` "Drop Potion on
//!   Portrait to Heal" and `hireiconinfo2` "Right Click to Open Inventory (%s)"), so this panel does not draw it.
//! - An empty arm slot of a hireling whose `Class` has an override row draws `slotBackgroundFilename` with the
//!   override's frame (`rightBackgroundFrame` for `right_arm`, `leftBackgroundFrame` for `left_arm`) instead of the
//!   slot's own `backgroundFilename`. Head and torso keep their own background.
//! - Skill icons are drawn at the sprite frame size times the rect's `scale`, from the rect's top-left corner.
//!
//! Missing values: a value the product does not supply is left out (nothing is drawn in its box), never estimated.
//! The character panel's blank value (`@CharacterSheetBlankValue`) is not used here.
//!
//! UNRESOLVED, not drawn: the experience tooltip of `XpProgress` (`hitMargin`; its format is not installed text),
//! skill icon tooltips, socket pictures (`gemSocketFilename`), value colours for item-modified stats, the hireling's
//! advanced stats panel (the button only reports [`HirelingEvent::ToggleAdvancedStats`]), equipping or taking items
//! (a slot click is only reported; no request form is traced), the controller layout
//! (`controller/hirelinginventorypanelhd.json` was read for the field check above but is not drawn) and the key
//! that opens the panel (`Cfghireling`
//! "Mercenary Screen"; its command id is not in [`crate::bindings::game_keys`] yet).
use std::collections::BTreeMap;

use serde_json::Value;

use crate::assets::Assets;
use crate::character_panel::{format_string, CharacterSheet, Measured};
use crate::draw::Rect;
use crate::inventory::{Item, Location};
use crate::inventory_layout::body_loc_of;
use crate::jsonc::{self, LRect, Profile};
use crate::layout::WidgetNode;
use crate::style::{layout_text, style_of};
use crate::text::Style;
use crate::ui::{Frames, Ui, id};

pub const LAYOUT: &str = "hirelinginventorypanelhd.json";
/// Click messages (SOURCE); the panel closes itself on close.
pub const CLOSE_MESSAGE: &str = "HirelingInventoryPanelMessage:Close";
pub const ADVANCED_MESSAGE: &str = "HirelingInventoryPanelMessage:ToggleAdvancedStats";
const RESISTANCE: &str = "@CharacterSheetResistanceStat";

/// What the product knows about its hireling. `None` (or [`Measured::Missing`]) leaves the box empty.
#[derive(Clone, Copy, Debug, Default)]
pub struct HirelingSheet<'a> {
    /// The localized name (the hireling row's `NameFirst..NameLast` string, e.g. `merc01`), resolved by the product.
    pub name: Option<&'a str>,
    /// The hireling row's `Class` (module note): selects the arm slot backgrounds.
    pub monster_class: Option<u32>,
    pub level: Option<u32>,
    pub experience: Option<u32>,
    /// Experience totals at the start of `level` and of the next level, from the product's tables.
    pub level_bounds: Option<[u32; 2]>,
    /// current, maximum
    pub life: [Option<u32>; 2],
    pub strength: Option<u32>,
    pub dexterity: Option<u32>,
    /// minimum, maximum per weapon
    pub damage: Measured<[u32; 2]>,
    pub defense: Option<i32>,
    /// The shown values, fire, cold, lightning, poison (penalty, cap and floor applied by the product, as for the
    /// character sheet).
    pub resistances: [Option<i32>; 4],
    /// `HrSkillIcon` frames of `Skill0..2` (module note: `skilldesc.txt` `HireableIconCel`).
    pub skill_icons: [Option<u32>; 3],
    /// Equipped items at [`Location::Equipment`] (`bodylocs.txt` row); items elsewhere are ignored.
    pub equipment: &'a [Item<'a>],
}

impl HirelingSheet<'_> {
    /// Fraction of the current level reached; the character sheet's rule.
    pub fn level_progress(&self) -> Option<f32> {
        CharacterSheet { experience: self.experience, level_bounds: self.level_bounds, ..Default::default() }.level_progress()
    }

    fn equipped(&self, body_loc: u8) -> Option<&Item<'_>> {
        self.equipment.iter().find(|i| i.location == Location::Equipment(body_loc))
    }
}

/// An arm slot background override of the root (SOURCE `slotBackgroundOverrides`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotOverride {
    pub monster_class: u32,
    pub right_frame: u32,
    pub left_frame: u32,
}

/// The five hireling monster classes defined in installed `hireling.txt` and `hirelinginventorypanelhd.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HirelingClass {
    /// Act I Rogue Scout (`Class` 271): helm, armor, bow (including Amazon bows; no crossbows or off-hand).
    Act1Rogue,
    /// Act II Desert Mercenary (`Class` 338): helm, armor, polearm / spear / javelin (no off-hand).
    Act2Desert,
    /// Act III Iron Wolf (`Class` 359): helm, armor, 1-handed sword, shield.
    Act3IronWolf,
    /// Act V Barbarian Frenzy (`Class` 560): helm / barbarian helm, armor, dual 1-handed swords.
    Act5BarbarianFrenzy,
    /// Act V Barbarian Two-Handed (`Class` 561): helm / barbarian helm, armor, 1-handed or 2-handed sword (no off-hand).
    Act5BarbarianTwoHand,
}

impl HirelingClass {
    /// Resolves a `hireling.txt` `Class` column value to its mercenary archetype.
    pub const fn from_monster_class(class: u32) -> Option<Self> {
        match class {
            271 => Some(Self::Act1Rogue),
            338 => Some(Self::Act2Desert),
            359 => Some(Self::Act3IronWolf),
            560 => Some(Self::Act5BarbarianFrenzy),
            561 => Some(Self::Act5BarbarianTwoHand),
            _ => None,
        }
    }

    /// Returns the `hireling.txt` `Class` id for this archetype.
    pub const fn monster_class(self) -> u32 {
        match self {
            Self::Act1Rogue => 271,
            Self::Act2Desert => 338,
            Self::Act3IronWolf => 359,
            Self::Act5BarbarianFrenzy => 560,
            Self::Act5BarbarianTwoHand => 561,
        }
    }

    /// Whether this mercenary archetype can equip an item in `slot_left_arm` (`BodyLoc::LeftArm` = 5).
    pub const fn allows_offhand(self) -> bool {
        matches!(self, Self::Act3IronWolf | Self::Act5BarbarianFrenzy)
    }

    /// Whether this mercenary archetype can equip any item in the given `bodylocs.txt` slot.
    pub const fn accepts_body_loc(self, body_loc: u8) -> bool {
        use crate::inventory_layout::body_loc;
        match body_loc {
            body_loc::HEAD | body_loc::TORSO | body_loc::RIGHT_ARM => true,
            body_loc::LEFT_ARM => self.allows_offhand(),
            _ => false,
        }
    }

    /// Validates whether an item with `itemtypes.txt` code `item_type` (and `two_handed` weapon flag)
    /// is equippable in `body_loc` by this mercenary archetype.
    pub fn accepts_item_type(self, body_loc: u8, item_type: &str, two_handed: bool) -> bool {
        use crate::inventory_layout::body_loc as loc;
        if !self.accepts_body_loc(body_loc) {
            return false;
        }
        match body_loc {
            loc::HEAD => match item_type {
                "helm" | "circ" => true,
                "phlm" => matches!(self, Self::Act5BarbarianFrenzy | Self::Act5BarbarianTwoHand),
                _ => false,
            },
            loc::TORSO => item_type == "tors",
            loc::RIGHT_ARM => match self {
                Self::Act1Rogue => matches!(item_type, "bow" | "abow"),
                Self::Act2Desert => matches!(item_type, "pole" | "spea" | "jave"),
                Self::Act3IronWolf | Self::Act5BarbarianFrenzy => item_type == "swor" && !two_handed,
                Self::Act5BarbarianTwoHand => item_type == "swor",
            },
            loc::LEFT_ARM => match self {
                Self::Act3IronWolf => item_type == "shie",
                Self::Act5BarbarianFrenzy => item_type == "swor" && !two_handed,
                _ => false,
            },
            _ => false,
        }
    }
}

/// One widget of the installed layout, in panel layout units (the character panel's flattening rule).
#[derive(Clone, Debug)]
pub struct HirelingWidget {
    /// Names from the panel down, joined by `/`; an unnamed widget uses its type; a repeated path gets `#n`.
    pub path: String,
    pub kind: String,
    /// Relative to the panel origin (parent offsets applied).
    pub rect: LRect,
    pub fields: Value,
    pub style: Option<Style>,
    /// `spacing.leading` of `style` (default 1)
    pub leading: f32,
}

impl HirelingWidget {
    fn str(&self, key: &str) -> Option<&str> {
        self.fields.get(key).and_then(Value::as_str)
    }
    fn num(&self, key: &str) -> Option<f32> {
        jsonc::num(self.fields.get(key))
    }
    fn base_path(&self) -> &str {
        self.path.split('#').next().unwrap_or(&self.path)
    }
    /// The `InventorySlotWidget`'s body location (`bodylocs.txt` row).
    pub fn body_loc(&self) -> Option<u8> {
        self.str("location").and_then(body_loc_of)
    }
}

/// The installed panel, flattened in file (drawing) order.
#[derive(Clone, Debug)]
pub struct HirelingLayout {
    pub anchor: [f32; 2],
    pub rect: LRect,
    pub panel_scale: f32,
    pub slot_sheet: Option<String>,
    pub overrides: Vec<SlotOverride>,
    pub widgets: Vec<HirelingWidget>,
    /// Structural problems met while reading (the readable widgets are still kept).
    pub errors: Vec<String>,
}

/// Value boxes the panel fills (module note), listed for [`HirelingLayout::missing_value_boxes`].
pub const VALUE_BOXES: &[&str] = &[
    "CharacterName", "HPStat", "HireTypeText", "StrengthStat", "DexStat", "Damage/DamageStat", "Damage/DamageStatTop",
    "Damage/DamageStatBottom", "ArmorClass", "FireText", "ColdText", "LightningText", "PoisonText",
];

impl HirelingLayout {
    pub fn load(assets: &Assets) -> Result<Self, String> {
        Self::from_tree(&assets.layout(LAYOUT), &assets.profile)
    }

    pub fn from_tree(tree: &Value, profile: &Profile) -> Result<Self, String> {
        let root = WidgetNode::from_value(tree).map_err(|e| format!("{LAYOUT}: {e}"))?;
        if root.kind() != "HirelingInventoryPanel" {
            return Err(format!("{LAYOUT}: no HirelingInventoryPanel"));
        }
        let f = root.resolved_fields(profile).unwrap_or(Value::Null);
        let rect = jsonc::rect_of(f.get("rect"));
        let overrides = f
            .get("slotBackgroundOverrides")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|o| {
                let n = |k: &str| jsonc::num(o.get(k)).filter(|v| *v >= 0.).map(|v| v as u32);
                Some(SlotOverride { monster_class: n("monsterClass")?, right_frame: n("rightBackgroundFrame")?, left_frame: n("leftBackgroundFrame")? })
            })
            .collect();
        let mut out = HirelingLayout {
            anchor: jsonc::xy_of(f.get("anchor")),
            rect,
            panel_scale: jsonc::rect_scale(f.get("rect")),
            slot_sheet: f.get("slotBackgroundFilename").and_then(Value::as_str).map(str::to_string),
            overrides,
            widgets: Vec::new(),
            errors: Vec::new(),
        };
        let mut seen = BTreeMap::new();
        out.collect(root, "", LRect { x: 0., y: 0., w: rect.w, h: rect.h }, profile, &mut seen);
        Ok(out)
    }

    fn collect(&mut self, node: WidgetNode<'_>, prefix: &str, parent: LRect, profile: &Profile, seen: &mut BTreeMap<String, usize>) {
        for child in node.children() {
            let child = match child {
                Ok(c) => c,
                Err(e) => {
                    self.errors.push(format!("{prefix}: {e}"));
                    continue;
                }
            };
            let fields = child.resolved_fields(profile).unwrap_or(Value::Null);
            let rect = if fields.get("fitToParent").and_then(Value::as_bool) == Some(true) {
                parent
            } else {
                let r = jsonc::rect_of(fields.get("rect"));
                LRect { x: parent.x + r.x, y: parent.y + r.y, ..r }
            };
            let name = child.name().unwrap_or(child.kind());
            let base = if prefix.is_empty() { name.to_string() } else { format!("{prefix}/{name}") };
            let n = seen.entry(base.clone()).or_insert(0);
            let path = if *n == 0 { base.clone() } else { format!("{base}#{n}") };
            *n += 1;
            let style_value = fields.get("style").filter(|v| v.is_object());
            let widget = HirelingWidget {
                path: path.clone(),
                kind: child.kind().to_string(),
                rect,
                style: style_value.map(style_of).or_else(|| (child.kind() == "TextBoxWidget").then(|| style_of(&Value::Null))),
                leading: jsonc::num(style_value.and_then(|s| s.get("spacing")).and_then(|s| s.get("leading"))).unwrap_or(1.),
                fields,
            };
            self.widgets.push(widget);
            self.collect(child, &path, rect, profile, seen);
        }
    }

    pub fn widget(&self, path: &str) -> Option<&HirelingWidget> {
        self.widgets.iter().find(|w| w.path == path)
    }

    /// Value boxes this module fills that the installed layout does not have (a changed layout).
    pub fn missing_value_boxes(&self) -> Vec<&'static str> {
        VALUE_BOXES.iter().copied().filter(|p| self.widget(p).is_none()).collect()
    }

    /// The background of an empty slot (module HYPOTHESIS): the override sheet and frame for an arm of a hireling
    /// class with an override row, else the slot's own `backgroundFilename` (frame 0).
    pub fn slot_background<'l>(&'l self, slot: &'l HirelingWidget, monster_class: Option<u32>) -> Option<(&'l str, u32)> {
        let side = match slot.str("location") {
            Some("right_arm") => Some(true),
            Some("left_arm") => Some(false),
            _ => None,
        };
        let row = monster_class.and_then(|c| self.overrides.iter().find(|o| o.monster_class == c));
        match (side, row, self.slot_sheet.as_deref()) {
            (Some(right), Some(o), Some(sheet)) => Some((sheet, if right { o.right_frame } else { o.left_frame })),
            _ => slot.str("backgroundFilename").map(|b| (b, 0)),
        }
    }
}

/// A report from the panel; the product decides what follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HirelingEvent {
    /// The close button: the panel closed itself.
    Close,
    /// The Advanced Stats button (no hireling advanced stats panel yet).
    ToggleAdvancedStats,
    /// A click on a slot: its `bodylocs.txt` row and the item shown there. Nothing is requested (module note).
    Slot { body_loc: u8, item_id: Option<u32> },
}

/// What a text box shows.
#[derive(Clone, Debug, PartialEq)]
enum Content {
    /// the layout's own `text` (resolved `@` key), or nothing
    Layout,
    Text(String),
    Hidden,
}

fn content(path: &str, sheet: &HirelingSheet<'_>, text: &dyn Fn(&str) -> String) -> Content {
    let show = |v: Option<String>| v.map_or(Content::Hidden, Content::Text);
    let range = |d: [u32; 2]| format!("{}-{}", d[0], d[1]);
    let resistance = |i: usize| show(sheet.resistances[i].map(|r| format_string(&text(RESISTANCE), &[r.to_string()])));
    match (path, sheet.damage) {
        ("CharacterName", _) => show(sheet.name.map(str::to_string)),
        ("HPStat", _) => show(match sheet.life {
            [Some(c), Some(m)] => Some(format!("{c}/{m}")),
            _ => None,
        }),
        ("HireTypeText", _) => match sheet.level {
            Some(l) => Content::Text(format!("{} {l}", text("@strchrlvl"))),
            None => Content::Layout,
        },
        ("StrengthStat", _) => show(sheet.strength.map(|v| v.to_string())),
        ("DexStat", _) => show(sheet.dexterity.map(|v| v.to_string())),
        ("Damage/DamageStat", Measured::One(d)) => Content::Text(range(d)),
        ("Damage/DamageStatTop", Measured::Two(d, _)) | ("Damage/DamageStatBottom", Measured::Two(_, d)) => Content::Text(range(d)),
        ("Damage/DamageStat" | "Damage/DamageStatTop" | "Damage/DamageStatBottom", _) => Content::Hidden,
        ("ArmorClass", _) => show(sheet.defense.map(|v| v.to_string())),
        ("FireText", _) => resistance(0),
        ("ColdText", _) => resistance(1),
        ("LightningText", _) => resistance(2),
        ("PoisonText", _) => resistance(3),
        _ => Content::Layout,
    }
}

impl HirelingLayout {
    /// Lists every sprite sheet referenced by the hireling panel (slot silhouettes, widget
    /// backgrounds, buttons, skill icons, and socket rings) so the host can prefetch them off
    /// the main thread (`Assets::prefetch_sheets`).
    pub fn sheet_files(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        if let Some(slot) = &self.slot_sheet {
            out.push(slot);
        }
        for w in &self.widgets {
            for key in ["filename", "skillIconFilename", "gemSocketFilename", "backgroundFilename"] {
                if let Some(f) = w.str(key) {
                    out.push(f);
                }
            }
        }
        out.retain(|f| !f.is_empty());
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// Lists every sprite sheet referenced by the installed hireling panel layout.
pub fn sheet_files(assets: &Assets) -> Vec<String> {
    HirelingLayout::load(assets)
        .map(|l| l.sheet_files().into_iter().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// Open state of the panel (the product decides when it opens: only while it has a hireling to show).
#[derive(Default)]
pub struct HirelingPanel {
    open: bool,
    hovered: Option<(u32, Rect)>,
    /// a modal over the panel takes the input; the panel is still drawn
    blocked: bool,
    /// Broken or unmet-requirement merc equipment item ids tinted with the retail crimson slot backdrop.
    red_items: Vec<u32>,
    /// The act palette's unusable fill ([`crate::inventory::CellFills`]); `None` draws none.
    unusable_fill: Option<[f32; 4]>,
    /// Per-item ethereal translucency and quantity badges for hireling equipment.
    item_visuals: crate::inventory::ItemVisuals,
}

impl HirelingPanel {
    pub fn set_red_items(&mut self, ids: Vec<u32>) {
        self.red_items = ids;
    }
    /// The fill behind an unusable or broken equipped item (the inventory's act palette fill).
    pub fn set_unusable_fill(&mut self, fill: Option<[f32; 4]>) {
        self.unusable_fill = fill;
    }
    /// Per-item ethereal alpha and quantity badges for hireling equipment this frame.
    pub fn set_item_visuals(&mut self, visuals: crate::inventory::ItemVisuals) {
        self.item_visuals = visuals;
    }
    pub fn is_open(&self) -> bool {
        self.open
    }
    pub fn set_open(&mut self, open: bool) {
        self.open = open;
        if !open {
            self.hovered = None;
        }
    }
    pub fn toggle(&mut self) {
        self.set_open(!self.open);
    }
    pub fn block_input(&mut self, blocked: bool) {
        self.blocked = blocked;
    }
    /// The equipped item under the cursor in the last drawn frame (for the item description box).
    pub fn hovered_item(&self) -> Option<u32> {
        self.hovered.map(|(id, _)| id)
    }

    /// Screen footprint of the hovered equipment slot from the last drawn frame.
    pub fn hovered_tooltip_anchor(&self, item_id: u32) -> Option<Rect> {
        let (id, area) = self.hovered?;
        (id == item_id).then_some(area)
    }

    /// Panel origin in output pixels: the layout anchor plus the rect offset.
    pub fn origin(ui: &Ui<'_>, layout: &HirelingLayout) -> [f32; 2] {
        ui.anchored(layout.anchor, [layout.rect.x, layout.rect.y])
    }

    /// The panel's screen rect (for world click routing; the click catcher covers it).
    pub fn bounds(ui: &Ui<'_>, layout: &HirelingLayout) -> Rect {
        let o = Self::origin(ui, layout);
        let scale = ui.scale * layout.panel_scale;
        Rect::new(o[0], o[1], layout.rect.w * scale, layout.rect.h * scale)
    }

    pub fn draw(&mut self, ui: &mut Ui<'_>, layout: &HirelingLayout, sheet: &HirelingSheet<'_>) -> Option<HirelingEvent> {
        let was = ui.blocked;
        ui.blocked |= self.blocked;
        let event = self.draw_panel(ui, layout, sheet);
        ui.blocked = was;
        if self.blocked {
            self.hovered = None;
        }
        event
    }

    fn draw_panel(&mut self, ui: &mut Ui<'_>, layout: &HirelingLayout, sheet: &HirelingSheet<'_>) -> Option<HirelingEvent> {
        self.hovered = None;
        if !self.open {
            return None;
        }
        let o = Self::origin(ui, layout);
        let output_scale = ui.scale;
        let s = output_scale * layout.panel_scale;
        ui.scale = s;
        let px = |r: LRect| Rect::new(o[0] + r.x * s, o[1] + r.y * s, r.w * s, r.h * s);
        let assets = ui.assets;
        let text = |k: &str| assets.text(k);
        let mut event = None;
        let mut tips: Vec<(String, Rect, String, Value)> = Vec::new();
        for w in &layout.widgets {
            let r = px(w.rect);
            let wid = id(&["hireling_panel", &w.path]);
            match w.kind.as_str() {
                "ClickCatcherWidget" => {
                    ui.interact(wid, r, true);
                }
                "ImageWidget" => {
                    if let Some(name) = w.str("filename") {
                        ui.image(name, w.num("frame").unwrap_or(0.) as u32, [r.x, r.y], [1.; 4]);
                    }
                }
                "ExpBarWidget" => {
                    if let (Some(name), Some(fraction)) = (w.str("filename"), sheet.level_progress())
                        && let Some(sh) = ui.sheet(name)
                    {
                        let [fw, fh] = [sh.frame_w as f32, sh.h as f32];
                        let dst = Rect::new(r.x, r.y, ui.px(fw) * fraction, ui.px(fh));
                        ui.image_part(&sh, w.num("frame").unwrap_or(0.) as u32, [0., 0., fw * fraction, fh], dst, [1.; 4]);
                    }
                }
                "InventorySlotWidget" => {
                    let Some(loc) = w.body_loc() else { continue };
                    match sheet.equipped(loc) {
                        Some(item) => {
                            if self.red_items.contains(&item.id)
                                && let Some(fill) = self.unusable_fill
                            {
                                ui.fill(r, fill);
                            }
                            let visual = self.item_visuals.get(&item.id).copied().unwrap_or_default();
                            crate::inventory::draw_item_styled(ui, item, r, true, visual);
                            if r.contains(ui.input.cursor) && !ui.blocked {
                                self.hovered = Some((item.id, r));
                            }
                        }
                        None => {
                            if let Some((bg, frame)) = layout.slot_background(w, sheet.monster_class) {
                                ui.image(bg, frame, [r.x, r.y], [1.; 4]);
                            }
                        }
                    }
                    if ui.interact(wid, r, true).clicked {
                        event = Some(HirelingEvent::Slot { body_loc: loc, item_id: sheet.equipped(loc).map(|i| i.id) });
                    }
                }
                "HirelingSkillIconWidget" => {
                    let index = w.path.strip_prefix("Skill").and_then(|n| n.parse::<usize>().ok());
                    let frame = index.and_then(|i| sheet.skill_icons.get(i).copied().flatten());
                    if let (Some(frame), Some(sh)) = (frame, w.str("skillIconFilename").and_then(|f| ui.sheet(f))) {
                        let scale = jsonc::num(w.fields.get("rect").and_then(|r| r.get("scale"))).unwrap_or(1.);
                        let dst = Rect::new(r.x, r.y, ui.px(sh.frame_w as f32 * scale), ui.px(sh.h as f32 * scale));
                        ui.image_in(&sh, frame, dst, [1.; 4]);
                    }
                }
                "TextBoxWidget" => {
                    if let Some(style) = w.style {
                        let shown = match content(w.base_path(), sheet, &text) {
                            Content::Layout => w.str("text").map(|source| layout_text(ui, source, &w.fields, &style, r.w)).unwrap_or_default(),
                            Content::Text(t) => t,
                            Content::Hidden => continue,
                        };
                        crate::character_panel::draw_text(ui, &shown, style, w.leading, None, r);
                    }
                }
                "ButtonWidget" => {
                    let Some(sh) = w.str("filename").and_then(|f| ui.sheet(f)) else { continue };
                    let r = Rect::new(r.x, r.y, ui.px(sh.frame_w as f32), ui.px(sh.h as f32));
                    let resp = ui.interact(wid, r, true);
                    let d = Frames::default();
                    let frame_of = |k: &str, v: u32| w.num(k).map_or(v, |f| f as u32);
                    let frame = if resp.held {
                        frame_of("pressedFrame", d.pressed)
                    } else if resp.hovered {
                        frame_of("hoveredFrame", d.hovered)
                    } else {
                        frame_of("frame", d.normal)
                    };
                    ui.image_in(&sh, frame, r, [1.; 4]);
                    if let Some(t) = w.str("tooltipString") {
                        tips.push((w.path.clone(), r, assets.text(t), w.fields.clone()));
                    }
                    if resp.clicked {
                        if let Some(snd) = w.str("sound").filter(|s| *s != "none") {
                            ui.sounds.push(snd.to_string());
                        }
                        event = match w.str("onClickMessage") {
                            Some(CLOSE_MESSAGE) => Some(HirelingEvent::Close),
                            Some(ADVANCED_MESSAGE) => Some(HirelingEvent::ToggleAdvancedStats),
                            _ => event,
                        };
                    }
                }
                _ => {}
            }
        }
        ui.scale = output_scale;
        for (path, r, t, fields) in tips {
            let style = crate::options::tip_style(ui, &fields);
            ui.tooltip(id(&["hireling_panel", &path, "tip"]), r, &t, &style);
        }
        if event == Some(HirelingEvent::Close) {
            self.set_open(false);
        }
        event
    }
}

impl HirelingPanel {
    /// Where the panel draws the socket pictures of equipped item `item_id` now
    /// ([`crate::inventory::SocketArea`]): the item shown in an `InventorySlotWidget` with `gemSocketFilename`, its
    /// cells (the slot's `cellSize`) centred in the slot (HYPOTHESIS, `inventory` module note).
    pub fn socket_area<'l>(&self, layout: &'l HirelingLayout, equipment: &[Item<'_>], item_id: u32) -> Option<crate::inventory::SocketArea<'l>> {
        if !self.open {
            return None;
        }
        let item = equipment.iter().find(|i| i.id == item_id)?;
        let Location::Equipment(loc) = item.location else { return None };
        // The panel shows the first item at a body location (`HirelingSheet::equipped`).
        if equipment.iter().find(|i| i.location == item.location).map(|i| i.id) != Some(item_id) {
            return None;
        }
        let slot = layout.widgets.iter().find(|w| w.kind == "InventorySlotWidget" && w.body_loc() == Some(loc))?;
        let area = crate::inventory::slot_footprint(slot.rect, item.size, jsonc::xy_of(slot.fields.get("cellSize")))?;
        Some(crate::inventory::SocketArea { sheet: slot.str("gemSocketFilename")?, area, size: item.size })
    }

    /// Draws the socket pictures of equipped item `item_id` over the panel drawn this frame
    /// ([`crate::inventory::draw_socket_area`]); the host calls it after [`HirelingPanel::draw`] for
    /// [`HirelingPanel::hovered_item`]. Returns the pictures drawn.
    pub fn draw_sockets(
        &self,
        ui: &mut Ui<'_>,
        layout: &HirelingLayout,
        equipment: &[Item<'_>],
        item_id: u32,
        pictures: &[crate::inventory::SocketPicture<'_>],
    ) -> usize {
        let Some(at) = self.socket_area(layout, equipment, item_id) else { return 0 };
        let origin = Self::origin(ui, layout);
        let output_scale = ui.scale;
        ui.scale *= layout.panel_scale;
        let drawn = crate::inventory::draw_socket_area(ui, origin, at, 1., pictures);
        ui.scale = output_scale;
        drawn
    }
}

#[cfg(test)]
mod tests;
