//! The character (stats) panel drawn from its installed HD layout, shared by offline and online games.
//!
//! SOURCE (installed `data/global/ui/layouts/characterstatspanelhd.json`, read through [`Assets::layout`] and
//! `_profilehd.json`):
//! - root `CharacterStatsPanel`: `rect` `$LeftPanelRect`, `anchor` `$LeftPanelAnchor`, `defaultTextColor`,
//!   `statPointsRemainingActiveFontColor`, `statPointsRemainingInactiveFontColor`.
//! - children in drawing order: a `ClickCatcherWidget`, `ImageWidget`s (`Background`, `LeftHinge`), `TextBoxWidget`s
//!   (static `@` labels and empty value boxes), the `ProgressBarWidget` `XpProgress` (`ExpBarFill`), nested `Widget`
//!   groups (`LeftSkillStats` / `RightSkillStats` > `Damage` / `Rating`), `FocusableWidget` `Tooltip` children with
//!   `fitToParent`, the `ButtonWidget`s `AdvancedStats` and `CloseButton`, and four
//!   `CharacterStatLevelUpButtonWidget`s with `statsIndex` 0..3 under `LevelUpInfo`.
//! - Every placement, sprite, frame, style, string key, sound and click message comes from the layout. Nothing in
//!   this module holds panel geometry or artwork; a changed installed layout moves the panel with it.
//! - Strings (installed `data/local/lng/strings/ui.json`): `LevelAndClassDescription` "Level %d %s", `panelexp`
//!   "Experience: %u / %u", `CharacterSheetResistanceStat` "%d%%", `CharacterSheetStatPointsRemainingSingular` /
//!   `...Plural`, `strchrskm` "Damage", `strchratr` "%s\nAttack Rating", `CharacterSheetBlankValue` "--".
//!
//! STATIC / HYPOTHESIS:
//! - Child rects are relative to their parent widget (the nested `Damage` / `Rating` groups only line up with the
//!   artwork that way); `fitToParent` gives a child its parent's rect.
//! - Value boxes the layout leaves empty are filled by name: `CharacterName`, `FullClassInfo`
//!   (`LevelAndClassDescription`), `CombinedXP` (`panelexp`: experience / next level total), the four `*Stat` boxes,
//!   `Current*` / `Max*`, `ArmorClass`, the four resistance boxes (`CharacterSheetResistanceStat`) and
//!   `CombinedPointsInfo`. The string chosen for each box is matched by name and format, not traced.
//! - `XpProgress` fills by the progress inside the current level (`ExpBarFill` cut to that fraction).
//! - Skill rows: one damage range (`min-max`) or rating uses `AttackDamageStat` / `AttackRatingStat`; two values (two
//!   weapons, or a weapon hit and attached elemental damage: [`attack::DamageLines`]) use the `...Top` / `...Bottom`
//!   pair. Titles: the damage title is the skill name over `strchrskm`, the rating title is `strchratr` with the skill
//!   name ("ATTACK\nAttack Rating" for the Attack skill: the installed format repeats the word, as retail does). The
//!   name is the caption upper-cased by [`sheet_caption`]. A row the skill does not draw ([`SkillStats::damage_row`] /
//!   [`SkillStats::rating_row`] `Some(false)`; classic `descdam` / `descatt` gates, [`attack`]) hides its value
//!   boxes; the damage title keeps only the name (classic draws `strchrskm` only with the row) and the rating title
//!   and its `Tooltip` are hidden. An unknown gate (`None`) draws the row, blank when no value is known.
//! - A Paladin with Blessed Hammer / Holy Shield shows "B. HAMMER\nDamage", "HOLY SHIELD" alone (`descdam` 0) and an
//!   empty left rating box (Blessed Hammer `descatt` 0). Hiding the rating `Tooltip` and the upper-cased name in the
//!   rating title are HYPOTHESIS.
//! - Level-up buttons show while unspent stat points are known to be above zero; `CombinedPointsInfo` uses the active
//!   colour above zero and the inactive colour at zero.
//! - A value the product does not know is drawn as `CharacterSheetBlankValue`, never estimated.
//! - Resistance boxes: signed values ("-100%") from [`resistance`] (legacy rule: penalty, cap, floor); a missing total
//!   stays blank.
//!
//! The supplied retail Character/Sigon frame draws raised primary attributes blue. Use the installed profile's
//! blue only with both a base and a higher effective total.
//!
//! UNRESOLVED: `truncateWithEllipsis`; other conditional value colours; the Advanced Stats panel the
//! `ToggleAdvancedStats` message opens; the controller layout (`controller/characterstatspanelhd.json`) is not read
//! (mouse panel only).
use std::collections::BTreeMap;

use serde_json::Value;

use crate::character_tooltips;
use crate::assets::{Assets, UiMode};
use crate::draw::Rect;
use crate::inventory_layout::{GridImageLayout, PanelBackground, PanelTransform};
use crate::jsonc::{self, LRect, Profile};
use crate::layout::WidgetNode;
use crate::style::{layout_text, style_of};
use crate::text::{Style, VAlign};
use crate::ui::{Frames, Id, Ui, id};

pub mod attack;
pub mod book;
pub mod resistance;
pub mod resistance_sources;
pub mod side_book;

pub use side_book::StatBookSidePanel;

use resistance::DamageRow;

pub const LAYOUT: &str = "characterstatspanelhd.json";
pub const LAYOUT_CLASSIC: &str = "characterstatspanel.json";
pub const SIDE_PANEL_LAYOUT: &str = "data/hd/global/ui/panel/statbook/sidepanelhd.json";
pub const SIDE_PANEL_LAYOUT_CLASSIC: &str = "data/hd/global/ui/panel/statbook/sidepanel.json";
/// Click message of the close button (SOURCE); the panel also closes itself.
pub const CLOSE_MESSAGE: &str = "CharacterStatsPanelMessage:Close";
pub const ADVANCED_MESSAGE: &str = "CharacterStatsPanelMessage:ToggleAdvancedStats";
const BLANK: &str = "@CharacterSheetBlankValue";

pub fn layout_file_for(mode: UiMode) -> &'static str {
    match mode {
        UiMode::Hd => LAYOUT,
        UiMode::Classic { .. } => LAYOUT_CLASSIC,
    }
}

pub fn side_panel_layout_file_for(mode: UiMode) -> &'static str {
    match mode {
        UiMode::Hd => SIDE_PANEL_LAYOUT,
        UiMode::Classic { .. } => SIDE_PANEL_LAYOUT_CLASSIC,
    }
}

/// Attach each stat value box's sibling title tooltip from the installed layout so hovering
/// the numeric value boxes (Strength, Dexterity, Vitality, Energy, Defense, Life, Mana, Stamina, Resistances,
/// Left/Right Skill Damage & Attack Rating) displays the installed stat description tooltip too
/// (`D2R_CHARSHEET_VALUE_TIPS=0` restores title-only tooltips).
pub fn charsheet_value_tips_on() -> bool {
    std::env::var("D2R_CHARSHEET_VALUE_TIPS").map_or(true, |v| v.trim() != "0")
}

/// The "Base Value: %d" tooltip on an attribute raised by items
/// (`D2R_CHARSHEET_BASE_VALUE_TIP=0` restores the description tooltip there).
pub fn charsheet_base_value_tip_on() -> bool {
    std::env::var("D2R_CHARSHEET_BASE_VALUE_TIP").map_or(true, |v| v.trim() != "0")
}

/// Color Character Sheet resistances Gold at/above cap (`min(75 + max_bonus, 95)`),
/// Red when negative (`< 0`), and White otherwise (`D2R_CHARSHEET_RESIST_COLOR=0` restores plain white).
pub fn charsheet_resist_color_on() -> bool {
    std::env::var("D2R_CHARSHEET_RESIST_COLOR").map_or(true, |v| v.trim() != "0")
}

/// Maps a stat value box's base path to its sibling FocusableWidget tooltip path in `characterstatspanelhd.json`
/// (and fallback installed `ui.json` key if a trimmed fixture omits the sibling widget).
fn value_box_tooltip_target(path: &str) -> Option<(&'static str, &'static str)> {
    match path {
        "StrengthStat" => Some(("StrengthTitle/Tooltip", "@CharacterStatsTooltipStrength")),
        "DexStat" => Some(("DexTitle/Tooltip", "@CharacterStatsTooltipDexterity")),
        "VitalityStat" => Some(("VitalityTitle/Tooltip", "@CharacterStatsTooltipVitality")),
        "EnergyStat" => Some(("EnergyTitle/Tooltip", "@CharacterStatsTooltipEnergy")),
        "ArmorClass" => Some(("ArmorClassTitle/Tooltip", "@CharacterStatsTooltipDefense")),
        "CurrentStamina" | "MaxStamina" => Some(("StaminaTitle/Tooltip", "@CharacterStatsTooltipStamina")),
        "CurrentHP" | "MaxHP" => Some(("HPTitle/Tooltip", "@CharacterStatsTooltipLife")),
        "CurrentMana" | "MaxMana" => Some(("ManaTitle/Tooltip", "@CharacterStatsTooltipMana")),
        "FireText" => Some(("FireResistanceTitle/Tooltip", "@CharacterStatsTooltipFireResistance")),
        "ColdText" => Some(("ColdResistanceTitle/Tooltip", "@CharacterStatsTooltipColdResistance")),
        "LightningText" => Some(("LightningResistanceTitle/Tooltip", "@CharacterStatsTooltipLightningResistance")),
        "PoisonText" => Some(("PoisonResistanceTitle/Tooltip", "@CharacterStatsTooltipPoisonResistance")),
        "LeftSkillStats/Damage/AttackDamageStat"
        | "LeftSkillStats/Damage/AttackDamageStatTop"
        | "LeftSkillStats/Damage/AttackDamageStatBottom" => {
            Some(("LeftSkillStats/Damage/AttackDamageTitle/Tooltip", "@CharacterStatsTooltipAttackDamage"))
        }
        "RightSkillStats/Damage/AttackDamageStat"
        | "RightSkillStats/Damage/AttackDamageStatTop"
        | "RightSkillStats/Damage/AttackDamageStatBottom" => {
            Some(("RightSkillStats/Damage/AttackDamageTitle/Tooltip", "@CharacterStatsTooltipAttackDamage"))
        }
        "LeftSkillStats/Rating/AttackRatingStat"
        | "LeftSkillStats/Rating/AttackRatingStatTop"
        | "LeftSkillStats/Rating/AttackRatingStatBottom" => {
            Some(("LeftSkillStats/Rating/AttackRatingTitle/Tooltip", "@CharacterStatsTooltipAttackRating"))
        }
        "RightSkillStats/Rating/AttackRatingStat"
        | "RightSkillStats/Rating/AttackRatingStatTop"
        | "RightSkillStats/Rating/AttackRatingStatBottom" => {
            Some(("RightSkillStats/Rating/AttackRatingTitle/Tooltip", "@CharacterStatsTooltipAttackRating"))
        }
        _ => None,
    }
}

/// The tooltip computed from the sheet for a value box; it replaces the description tooltip.
pub(crate) fn computed_value_tip(path: &str, sheet: &CharacterSheet<'_>, base_value_format: Option<&str>) -> Option<String> {
    let tips = &sheet.tooltips;
    let base_value = |current: Option<u32>, base: Option<u32>| {
        charsheet_base_value_tip_on().then_some(())?;
        character_tooltips::base_value_tooltip(current?, base?, base_value_format)
    };
    let text = match path {
        "ArmorClass" => tips.defense,
        "FireText" => tips.fire_resist,
        "ColdText" => tips.cold_resist,
        "LightningText" => tips.lightning_resist,
        "PoisonText" => tips.poison_resist,
        "MaxHP" => return base_value(sheet.life[1], tips.base_max_life),
        "MaxMana" => return base_value(sheet.mana[1], tips.base_max_mana),
        "MaxStamina" => return base_value(sheet.stamina[1], tips.base_max_stamina),
        other => match other.rsplit_once("/Rating/") {
            Some(("LeftSkillStats", "AttackRatingStat" | "AttackRatingStatTop" | "AttackRatingStatBottom")) => tips.left_attack_rating,
            Some(("RightSkillStats", "AttackRatingStat" | "AttackRatingStatTop" | "AttackRatingStatBottom")) => tips.right_attack_rating,
            _ => {
                let a = Attribute::ALL.iter().find(|a| a.value_box() == other)?;
                return base_value(sheet.attribute_totals[*a as usize], sheet.attributes[*a as usize]);
            }
        },
    };
    text.filter(|t| !t.is_empty()).map(str::to_string)
}

fn classic_title_tooltip_key(path: &str) -> Option<&'static str> {
    match path {
        "StrengthTitle" => Some("@CharacterStatsTooltipStrength"),
        "DexTitle" => Some("@CharacterStatsTooltipDexterity"),
        "VitalityTitle" => Some("@CharacterStatsTooltipVitality"),
        "EnergyTitle" => Some("@CharacterStatsTooltipEnergy"),
        "ArmorClassTitle" => Some("@CharacterStatsTooltipDefense"),
        "StaminaTitle" => Some("@CharacterStatsTooltipStamina"),
        "HPTitle" => Some("@CharacterStatsTooltipLife"),
        "ManaTitle" => Some("@CharacterStatsTooltipMana"),
        "FireResistanceTitle" => Some("@CharacterStatsTooltipFireResistance"),
        "ColdResistanceTitle" => Some("@CharacterStatsTooltipColdResistance"),
        "LightningResistanceTitle" => Some("@CharacterStatsTooltipLightningResistance"),
        "PoisonResistanceTitle" => Some("@CharacterStatsTooltipPoisonResistance"),
        "LeftSkillStats/Damage/AttackDamageTitle" | "RightSkillStats/Damage/AttackDamageTitle" => {
            Some("@CharacterStatsTooltipAttackDamage")
        }
        "LeftSkillStats/Rating/AttackRatingTitle" | "RightSkillStats/Rating/AttackRatingTitle" => {
            Some("@CharacterStatsTooltipAttackRating")
        }
        _ => None,
    }
}

fn classic_font_point_size(font_type: Option<&str>) -> f32 {
    match font_type.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("6pt") => 6.0,
        Some("8pt" | "8pte") => 7.5,
        Some("16pt") => 8.5,
        Some("24pt") => 12.0,
        Some("30pt") => 15.0,
        Some("42pt") => 21.0,
        _ => 8.5,
    }
}

/// A base attribute, in the layout's `statsIndex` order (SOURCE: `StrengthPointButton` 0, `DexPointButton` 1,
/// `VitalityPointButton` 2, `EnergyPointButton` 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Attribute {
    Strength,
    Dexterity,
    Vitality,
    Energy,
}

impl Attribute {
    pub const ALL: [Attribute; 4] = [Self::Strength, Self::Dexterity, Self::Vitality, Self::Energy];

    pub fn from_stats_index(index: u32) -> Option<Self> {
        Self::ALL.get(index as usize).copied()
    }

    /// `itemstatcost.txt` row of the stat (public table: strength 0, energy 1, dexterity 2, vitality 3); the id
    /// carried by the server's attribute updates and by a stat point request.
    pub fn stat_id(self) -> u16 {
        match self {
            Self::Strength => 0,
            Self::Energy => 1,
            Self::Dexterity => 2,
            Self::Vitality => 3,
        }
    }

    fn value_box(self) -> &'static str {
        match self {
            Self::Strength => "StrengthStat",
            Self::Dexterity => "DexStat",
            Self::Vitality => "VitalityStat",
            Self::Energy => "EnergyStat",
        }
    }
}

/// Zero, one or two values of a skill row (two: one per weapon).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Measured<T> {
    #[default]
    Missing,
    One(T),
    Two(T, T),
}

/// Damage and attack rating of the skill on one mouse button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkillStats<'a> {
    pub skill: Option<&'a str>,
    /// minimum, maximum; `Two` = top, bottom ([`attack::DamageLines::order`])
    pub damage: Measured<[u32; 2]>,
    pub rating: Measured<u32>,
    /// Whether the skill draws a damage row: `Some(false)` hides the value boxes and the `strchrskm` line. From
    /// [`attack::AttackDesc::damage_row`]; the publisher also sets `Some(false)` when the skill's handler produces
    /// nothing (missing item; [`attack`] module note). `None`: unknown, the row draws.
    pub damage_row: Option<bool>,
    /// Whether the skill draws an attack rating value ([`attack::AttackDesc::rating_row`]); `None`: unknown, drawn.
    pub rating_row: Option<bool>,
}

/// The block caption as the sheet draws it, upper-cased. A character changes only when it and its single upper-case
/// form are both below U+0100 ("kick target" -> "KICK TARGET", "ß" and "ÿ" stay).
pub fn sheet_caption(caption: &str) -> String {
    caption
        .chars()
        .map(|c| {
            let mut up = c.to_uppercase();
            match (up.next(), up.next()) {
                (Some(u), None) if u32::from(c) < 0x100 && u32::from(u) < 0x100 => u,
                _ => c,
            }
        })
        .collect()
}

impl SkillStats<'_> {
    /// The row gates of the skill's installed skilldesc.txt columns; a missing row leaves them unknown.
    pub fn gated(self, desc: Option<&attack::AttackDesc>) -> Self {
        Self { damage_row: desc.and_then(attack::AttackDesc::damage_row), rating_row: desc.and_then(attack::AttackDesc::rating_row), ..self }
    }
}

/// Hover texts and base figures only the host can compute ([`crate::character_tooltips`]); `None` shows no computed tip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CharacterSheetTooltips<'a> {
    pub left_attack_rating: Option<&'a str>,
    pub right_attack_rating: Option<&'a str>,
    pub defense: Option<&'a str>,
    pub fire_resist: Option<&'a str>,
    pub cold_resist: Option<&'a str>,
    pub lightning_resist: Option<&'a str>,
    pub poison_resist: Option<&'a str>,
    /// Maximum life, mana and stamina before item and skill bonuses.
    pub base_max_life: Option<u32>,
    pub base_max_mana: Option<u32>,
    pub base_max_stamina: Option<u32>,
}

/// What the product knows about the character. `None` stays visible as the installed blank value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CharacterSheet<'a> {
    pub name: Option<&'a str>,
    pub class_name: Option<&'a str>,
    pub level: Option<u32>,
    pub experience: Option<u32>,
    /// `experience.txt` totals at the start of `level` and of the next level.
    pub level_bounds: Option<[u32; 2]>,
    /// Whether the character has reached its class limit (`MaxLvl` in experience.txt). At that level,
    /// retail shows "3,520,485,254 of 0" in `CombinedXP` and a full `XpProgress` bar.
    pub max_level: bool,
    /// The published base attributes, in [`Attribute::ALL`] order.
    pub attributes: [Option<u32>; 4],
    /// Complete effective totals in the same order. Each is used only with its corresponding known base.
    pub attribute_totals: [Option<u32>; 4],
    pub stat_points: Option<u32>,
    /// current, maximum
    pub life: [Option<u32>; 2],
    pub mana: [Option<u32>; 2],
    pub stamina: [Option<u32>; 2],
    pub defense: Option<i32>,
    /// True while actively running (`Run` locomotion), replacing Defense with red `- -`.
    pub defense_zero_running: bool,
    /// The shown values, fire, cold, lightning, poison: [`resistance::ResistanceRules::sheet`] from explicit stat
    /// totals (difficulty penalty, cap and floor applied there); `None` stays blank.
    pub resistances: [Option<i32>; 4],
    /// Effective resistance cap per element (`min(75 + max_bonus, 95)`), used for gold color coding.
    pub resistance_caps: [Option<i32>; 4],
    /// Totals of stats 36, 37 and 38 (physical, magic, maximum magic resistance); `None` = unknown ([`resistance::DamageRow`]).
    pub damage_resists: [Option<i32>; 3],
    pub left: SkillStats<'a>,
    pub right: SkillStats<'a>,
    pub tooltips: CharacterSheetTooltips<'a>,
}

/// At maximum level, retail shows "/ 0" on the HUD, "of 0" on the panel and a full panel bar.
/// `D2R_MAX_LEVEL_EXP=0` restores the earlier blank display.
pub fn max_level_exp_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_MAX_LEVEL_EXP").map_or(true, |v| v.trim() != "0"))
}

/// Group digits by three with commas, as observed in retail enUS ("3,520,485,254").
/// Separators for other locales remain UNRESOLVED.
pub fn grouped_thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl CharacterSheet<'_> {
    /// Fraction of the current level reached (see the module note); `None` without the figures.
    pub fn level_progress(&self) -> Option<f32> {
        if self.max_level && max_level_exp_on() {
            return Some(1.);
        }
        let [start, next] = self.level_bounds?;
        let span = next.checked_sub(start).filter(|&s| s > 0)?;
        Some((self.experience?.saturating_sub(start) as f32 / span as f32).clamp(0., 1.))
    }
}

/// One widget of the installed layout, in panel layout units.
#[derive(Clone, Debug)]
pub struct PanelWidget {
    /// Names from the panel down, joined by `/`; an unnamed widget uses its type. A repeated path gets `#n`
    /// (n = earlier widgets with that path), e.g. the three `separator` boxes `separator`, `separator#1`, `separator#2`.
    pub path: String,
    pub kind: String,
    /// Relative to the panel origin (parent offsets applied).
    pub rect: LRect,
    pub fields: Value,
    pub style: Option<Style>,
    pub alt_style: Option<Style>,
    /// `spacing.leading` of `style` / `altStyle` (default 1)
    pub leading: [f32; 2],
    /// The layout's start state: the widget's own `visible` flag (default true) and those of the groups above it.
    pub visible: bool,
}

impl PanelWidget {
    pub(crate) fn str(&self, key: &str) -> Option<&str> {
        self.fields.get(key).and_then(Value::as_str)
    }
    pub(crate) fn num(&self, key: &str) -> Option<f32> {
        jsonc::num(self.fields.get(key))
    }
    /// The path with its `#n` suffix removed.
    pub fn base_path(&self) -> &str {
        self.path.split('#').next().unwrap_or(&self.path)
    }
    pub(crate) fn frames_for(&self, frame_count: u32) -> Frames {
        let d = Frames::default();
        let num = |k: &str| self.num(k).map(|f| f.max(0.) as u32);
        let explicit_normal = num("normalFrame").or_else(|| num("frame"));
        let normal = explicit_normal.unwrap_or(d.normal);
        let hovered = num("hoveredFrame").unwrap_or_else(|| {
            if (explicit_normal.is_some() && normal > 0) || frame_count <= 3 { normal } else { d.hovered }
        });
        let pressed = num("pressedFrame").unwrap_or_else(|| {
            if explicit_normal.is_some() {
                if normal + 1 < frame_count { normal + 1 } else { normal }
            } else if frame_count <= 1 {
                normal
            } else {
                d.pressed
            }
        });
        let disabled = num("disabledFrame").unwrap_or_else(|| {
            if (explicit_normal.is_some() && normal > 0) || frame_count <= 2 { normal } else { d.disabled }
        });
        Frames { normal, pressed, disabled, hovered }
    }
}

/// The installed panel, flattened in file (drawing) order.
#[derive(Clone, Debug)]
pub struct CharacterPanelLayout {
    pub classic: bool,
    pub anchor: [f32; 2],
    pub rect: LRect,
    pub panel_scale: f32,
    pub background: Option<PanelBackground>,
    pub default_color: [f32; 4],
    attribute_boost_color: Option<[f32; 4]>,
    defense_running_color: Option<[f32; 4]>,
    resistance_gold_color: Option<[f32; 4]>,
    resistance_red_color: Option<[f32; 4]>,
    pub points_active: Option<[f32; 4]>,
    pub points_inactive: Option<[f32; 4]>,
    pub widgets: Vec<PanelWidget>,
    /// Structural problems met while reading (the readable widgets are still kept).
    pub errors: Vec<String>,
}

/// Value boxes the panel fills (module note), listed for [`CharacterPanelLayout::missing_value_boxes`].
pub const VALUE_BOXES: &[&str] = &[
    "CharacterName", "FullClassInfo", "CombinedXP", "StrengthStat", "DexStat", "VitalityStat", "EnergyStat",
    "ArmorClass", "CurrentStamina", "MaxStamina", "CurrentHP", "MaxHP", "CurrentMana", "MaxMana", "FireText",
    "ColdText", "LightningText", "PoisonText", "CombinedPointsInfo",
    "LeftSkillStats/Damage/AttackDamageStat", "LeftSkillStats/Rating/AttackRatingStat",
    "RightSkillStats/Damage/AttackDamageStat", "RightSkillStats/Rating/AttackRatingStat",
];

pub const VALUE_BOXES_CLASSIC: &[&str] = &[
    "CharacterName", "ClassInfo", "Level", "CurrentXP", "NextLevelXP", "StrengthStat", "DexStat", "VitalityStat",
    "EnergyStat", "ArmorClass", "CurrentStamina", "MaxStamina", "CurrentHP", "MaxHP", "CurrentMana", "MaxMana",
    "FireText", "ColdText", "LightningText", "PoisonText", "LevelUpInfo/UnusedPoints",
    "LeftSkillStats/Damage/AttackDamageStat", "LeftSkillStats/Rating/AttackRatingStat",
    "RightSkillStats/Damage/AttackDamageStat", "RightSkillStats/Rating/AttackRatingStat",
];

impl CharacterPanelLayout {
    pub fn load(assets: &Assets) -> Result<Self, String> {
        Self::load_for(assets, UiMode::Hd)
    }

    pub fn load_for(assets: &Assets, mode: UiMode) -> Result<Self, String> {
        let file = layout_file_for(mode);
        Self::from_tree_for(&assets.layout(file), assets.profile_for(mode), mode)
    }

    pub fn load_side_panel_for(assets: &Assets, mode: UiMode) -> Result<Self, String> {
        let file = side_panel_layout_file_for(mode);
        let bytes = assets.read_game_file(file).map_err(|e| format!("{file}: {e}"))?;
        let tree = jsonc::parse(&String::from_utf8_lossy(&bytes)).map_err(|e| format!("{file}: {e}"))?;
        Self::from_side_panel_tree_for(&tree, assets.profile_for(mode), mode)
    }

    pub fn from_tree(tree: &Value, profile: &Profile) -> Result<Self, String> {
        Self::from_tree_for(tree, profile, UiMode::Hd)
    }

    pub fn from_tree_for(tree: &Value, profile: &Profile, mode: UiMode) -> Result<Self, String> {
        Self::parse_tree_for(layout_file_for(mode), "CharacterStatsPanel", tree, profile, mode)
    }

    pub fn from_side_panel_tree_for(tree: &Value, profile: &Profile, mode: UiMode) -> Result<Self, String> {
        Self::parse_tree_for(side_panel_layout_file_for(mode), "Panel", tree, profile, mode)
    }

    fn parse_tree_for(file: &str, expected_kind: &str, tree: &Value, profile: &Profile, mode: UiMode) -> Result<Self, String> {
        let root = WidgetNode::from_value(tree).map_err(|e| format!("{file}: {e}"))?;
        if root.kind() != expected_kind {
            return Err(format!("{file}: no {expected_kind}"));
        }
        let classic = mode.is_classic();
        let f = root.resolved_fields(profile).unwrap_or(Value::Null);
        let rect = jsonc::rect_of(f.get("rect"));
        let default_color = jsonc::color_of(f.get("defaultTextColor")).unwrap_or(crate::style::WHITE);
        let background = PanelBackground::find(tree, profile, "background")
            .or_else(|| PanelBackground::find(tree, profile, "Background"));
        let mut out = CharacterPanelLayout {
            classic,
            anchor: jsonc::xy_of(f.get("anchor")),
            rect,
            panel_scale: jsonc::rect_scale(f.get("rect")),
            background,
            default_color,
            attribute_boost_color: jsonc::color_of(Some(&profile.resolve(&Value::String("$FontColorBlue".into()))))
                .or_else(|| classic.then_some([110. / 255., 110. / 255., 1., 1.])),
            defense_running_color: jsonc::color_of(Some(&profile.resolve(&Value::String("$FontColorRed".into()))))
                .or_else(|| classic.then_some([1., 77. / 255., 77. / 255., 1.])),
            resistance_gold_color: jsonc::color_of(Some(&profile.resolve(&Value::String("$FontColorGoldYellow".into()))))
                .or_else(|| jsonc::color_of(Some(&profile.resolve(&Value::String("$FontColorGold".into())))))
                .or_else(|| classic.then_some([199. / 255., 179. / 255., 119. / 255., 1.])),
            resistance_red_color: jsonc::color_of(Some(&profile.resolve(&Value::String("$FontColorRed".into()))))
                .or_else(|| classic.then_some([1., 77. / 255., 77. / 255., 1.])),
            points_active: jsonc::color_of(f.get("statPointsRemainingActiveFontColor")),
            points_inactive: jsonc::color_of(f.get("statPointsRemainingInactiveFontColor")),
            widgets: Vec::new(),
            errors: Vec::new(),
        };
        let mut seen = BTreeMap::new();
        out.collect(root, "", LRect { x: 0., y: 0., w: rect.w, h: rect.h }, true, profile, &mut seen);
        Ok(out)
    }

    fn collect(&mut self, node: WidgetNode<'_>, prefix: &str, parent: LRect, parent_visible: bool, profile: &Profile, seen: &mut BTreeMap<String, usize>) {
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
            let style_value = |k: &str| fields.get(k).filter(|v| v.is_object());
            let font_type = fields.get("fontType").and_then(Value::as_str);
            let classic = self.classic;
            let styled = |v: &Value| {
                let mut s = style_of(v);
                if v.get("fontColor").is_none() {
                    s.color = self.default_color;
                }
                if classic {
                    s.size = classic_font_point_size(font_type);
                    if v.get("alignment").and_then(|a| a.get("v")).is_none() {
                        s.v = VAlign::Top;
                    }
                }
                s
            };
            let leading = |v: Option<&Value>| jsonc::num(v.and_then(|s| s.get("spacing")).and_then(|s| s.get("leading"))).unwrap_or(1.);
            let alt = (fields.get("useAltStyleIfDoesntFit").and_then(Value::as_bool) == Some(true)).then(|| style_value("altStyle")).flatten();
            let visible = parent_visible && fields.get("visible").and_then(Value::as_bool) != Some(false);
            let text_like = matches!(child.kind(), "TextBoxWidget" | "InputTextBoxWidget");
            let widget = PanelWidget {
                path: path.clone(),
                kind: child.kind().to_string(),
                rect,
                style: style_value("style").map(styled).or_else(|| text_like.then(|| styled(&Value::Null))),
                alt_style: alt.map(styled),
                leading: [leading(style_value("style")), leading(alt)],
                fields,
                visible,
            };
            self.widgets.push(widget);
            self.collect(child, &path, rect, visible, profile, seen);
        }
    }

    pub fn widget(&self, path: &str) -> Option<&PanelWidget> {
        self.widgets.iter().find(|w| w.path == path)
    }

    /// Value boxes this module fills that the installed layout does not have (a changed layout).
    pub fn missing_value_boxes(&self) -> Vec<&'static str> {
        let boxes = if self.classic { VALUE_BOXES_CLASSIC } else { VALUE_BOXES };
        boxes.iter().copied().filter(|p| self.widget(p).is_none()).collect()
    }
}

/// A request from the panel; the product validates it (a stat point request goes to the game server).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelAction {
    Close,
    SpendStatPoint(Attribute),
    ToggleAdvancedStats,
}

/// What a text box shows.
#[derive(Clone, Debug, PartialEq)]
enum Content {
    /// the layout's own `text` (resolved `@` key), or nothing
    Layout,
    Text(String, Option<[f32; 4]>),
    Hidden,
}

/// `%d` / `%i` / `%u` / `%s` (optional width digits) take the next argument; `%%` is a percent sign.
pub fn format_string(format: &str, args: &[String]) -> String {
    let mut out = String::new();
    let mut args = args.iter();
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        if chars.peek() == Some(&'%') {
            chars.next();
            out.push('%');
            continue;
        }
        let mut spec = String::from('%');
        let signed = chars.next_if_eq(&'+').is_some();
        if signed {
            spec.push('+');
        }
        while let Some(&d) = chars.peek().filter(|d| d.is_ascii_digit()) {
            spec.push(d);
            chars.next();
        }
        match chars.next() {
            Some('d' | 'i' | 'u' | 's') => {
                let arg = args.next().map_or("", String::as_str);
                if signed && !arg.is_empty() && !arg.starts_with('-') {
                    out.push('+');
                }
                out.push_str(arg);
            }
            Some(o) => {
                out.push_str(&spec);
                out.push(o);
            }
            None => out.push_str(&spec),
        }
    }
    out
}

/// A Physical or Magic Resistance value box, `<prefix>PhysicalText` or `<prefix>MagicText` plus `Capped` or `Negative`:
/// whether it is the physical one and its tone suffix.
fn damage_box(name: &str) -> Option<(bool, &str)> {
    [(true, "PhysicalText"), (false, "MagicText")].into_iter().find_map(|(physical, kind)| {
        let tail = &name[name.find(kind)? + kind.len()..];
        matches!(tail, "" | "Capped" | "Negative").then_some((physical, tail))
    })
}

fn content(path: &str, sheet: &CharacterSheet<'_>, layout: &CharacterPanelLayout, text: &dyn Fn(&str) -> String) -> Content {
    let blank = || text(BLANK);
    let show = |v: Option<String>| Content::Text(v.unwrap_or_else(blank), None);
    let n = |v: Option<u32>| show(v.map(|v| v.to_string()));
    let pair = |v: [Option<u32>; 2], max: bool| n(v[usize::from(max)]);
    let skill = |s: &SkillStats<'_>| s.skill.map(sheet_caption).unwrap_or_else(blank);
    let (side, rest) = match path.split_once('/') {
        Some((side @ ("LeftSkillStats" | "RightSkillStats"), rest)) => (Some(if side == "LeftSkillStats" { &sheet.left } else { &sheet.right }), rest),
        _ => (None, path),
    };
    if let Some(s) = side {
        let range = |d: [u32; 2]| format!("{}-{}", d[0], d[1]);
        let value_box = |r: &str| r.ends_with("Stat") || r.ends_with("Top") || r.ends_with("Bottom");
        let (no_damage, no_rating) = (s.damage_row == Some(false), s.rating_row == Some(false));
        return match (rest, s.damage, s.rating) {
            ("Damage/AttackDamageTitle", ..) if no_damage => Content::Text(skill(s), None),
            (r, ..) if value_box(r) && ((no_damage && r.starts_with("Damage/")) || (no_rating && r.starts_with("Rating/"))) => Content::Hidden,
            // A skill without a rating draws nothing in the rating box.
            ("Rating/AttackRatingTitle", ..) if no_rating => Content::Hidden,
            ("Damage/AttackDamageTitle", ..) => Content::Text(format!("{}\n{}", skill(s), text("@strchrskm")), None),
            ("Rating/AttackRatingTitle", ..) => Content::Text(format_string(&text("@strchratr"), &[skill(s)]), None),
            ("Damage/AttackDamageStat", Measured::One(d), _) => show(Some(range(d))),
            ("Damage/AttackDamageStat", Measured::Missing, _) => show(None),
            ("Damage/AttackDamageStatTop", Measured::Two(d, _), _) | ("Damage/AttackDamageStatBottom", Measured::Two(_, d), _) => show(Some(range(d))),
            ("Rating/AttackRatingStat", _, Measured::One(r)) => n(Some(r)),
            ("Rating/AttackRatingStat", _, Measured::Missing) => show(None),
            ("Rating/AttackRatingStatTop", _, Measured::Two(r, _)) | ("Rating/AttackRatingStatBottom", _, Measured::Two(_, r)) => n(Some(r)),
            (r, ..) if value_box(r) => Content::Hidden,
            _ => Content::Layout,
        };
    }
    let resist_color_on = charsheet_resist_color_on();
    let resistance = |i: usize| match sheet.resistances[i] {
        Some(r) => {
            let formatted = format_string(&text("@CharacterSheetResistanceStat"), &[r.to_string()]);
            let cap = sheet.resistance_caps[i].unwrap_or(resistance::BASE_MAX);
            let tint = if !resist_color_on {
                None
            } else if r < 0 {
                layout.resistance_red_color
            } else if r >= cap {
                layout.resistance_gold_color
            } else {
                None
            };
            Content::Text(formatted, tint)
        }
        None => show(None),
    };
    if let Some((physical, box_tone)) = damage_box(rest) {
        let [physical_total, magic, max_magic] = sheet.damage_resists;
        let row = if physical { DamageRow::physical(physical_total) } else { DamageRow::magic(magic, max_magic) };
        let wanted = match row.map(DamageRow::tone) {
            None | Some(resistance::Tone::Normal) => "",
            Some(resistance::Tone::Capped) => "Capped",
            Some(resistance::Tone::Negative) => "Negative",
        };
        return match row {
            _ if box_tone != wanted => Content::Hidden,
            Some(r) => Content::Text(format_string(&text("@CharacterSheetResistanceStat"), &[r.value.to_string()]), None),
            None => show(None),
        };
    }
    match rest {
        "CharacterName" => show(sheet.name.map(str::to_string)),
        "ClassInfo" => show(sheet.class_name.map(str::to_string)),
        "Level" => n(sheet.level),
        "CurrentXP" => show(sheet.experience.map(grouped_thousands)),
        "NextLevelXP" if sheet.max_level && max_level_exp_on() => Content::Text("0".into(), None),
        "NextLevelXP" => show(sheet.level_bounds.map(|b| grouped_thousands(b[1]))),
        "FullClassInfo" => Content::Text(
            format_string(&text("@LevelAndClassDescription"), &[sheet.level.map_or_else(blank, |l| l.to_string()), sheet.class_name.map_or_else(blank, str::to_string)]),
            None,
        ),
        // At maximum level retail shows "<experience> of 0" with grouped digits. Use the installed
        // `ItemStats1j` connector "of" (item-modifiers.json id 3463, HYPOTHESIS: no dedicated string).
        // Keep the installed `panelexp` below level 99, where the retail display has not been verified.
        "CombinedXP" if sheet.max_level && max_level_exp_on() => Content::Text(
            format!("{} {} 0", sheet.experience.map_or_else(blank, grouped_thousands), text("@ItemStats1j")),
            None,
        ),
        "CombinedXP" => Content::Text(
            format_string(&text("@panelexp"), &[sheet.experience.map_or_else(blank, |e| e.to_string()), sheet.level_bounds.map_or_else(blank, |b| b[1].to_string())]),
            None,
        ),
        "ArmorClass" => {
            if sheet.defense_zero_running {
                Content::Text("- -".into(), layout.defense_running_color)
            } else {
                show(sheet.defense.map(|d| d.to_string()))
            }
        }
        "CurrentStamina" => pair(sheet.stamina, false),
        "MaxStamina" => pair(sheet.stamina, true),
        "CurrentHP" => pair(sheet.life, false),
        "MaxHP" => pair(sheet.life, true),
        "CurrentMana" => pair(sheet.mana, false),
        "MaxMana" => pair(sheet.mana, true),
        "FireText" => resistance(0),
        "ColdText" => resistance(1),
        "LightningText" => resistance(2),
        "PoisonText" => resistance(3),
        "LevelUpInfo/UnusedPoints" | "UnusedPoints" => n(sheet.stat_points),
        "CombinedPointsInfo" => match sheet.stat_points {
            Some(p) => {
                let key = if p == 1 { "@CharacterSheetStatPointsRemainingSingular" } else { "@CharacterSheetStatPointsRemainingPlural" };
                Content::Text(format_string(&text(key), &[p.to_string()]), if p > 0 { layout.points_active } else { layout.points_inactive })
            }
            None => show(None),
        },
        other => match Attribute::ALL.iter().find(|a| a.value_box() == other) {
            Some(&a) => {
                let base = sheet.attributes[a as usize];
                match (base, sheet.attribute_totals[a as usize]) {
                    (Some(base), Some(total)) => {
                        let tint = if total > base { layout.attribute_boost_color } else { None };
                        Content::Text(total.to_string(), tint)
                    }
                    _ => n(base),
                }
            }
            None => Content::Layout,
        },
    }
}

/// Mouse capture and hover belong to the displayed instance of a panel.
#[derive(Default)]
pub(crate) struct PanelPointer {
    projection: Option<([f32; 2], Rect, bool)>,
    active: Option<Id>,
    tip: Option<Id>,
}

pub(crate) struct PointerBefore {
    active: Option<Id>,
    tip: Option<(Id, f64)>,
}

impl PanelPointer {
    pub(crate) fn invalidate(&mut self) {
        self.projection = None;
    }

    pub(crate) fn begin(&mut self, ui: &mut Ui<'_>, bounds: Option<Rect>) -> PointerBefore {
        let projection = bounds.map(|r| ([ui.w, ui.h], r, ui.assets.large_font()));
        if projection.is_none() || projection != self.projection {
            if self.active.is_some() && ui.st.active == self.active {
                ui.st.active = None;
            }
            if ui.st.tip.is_some_and(|(wid, _)| self.tip == Some(wid)) {
                ui.st.tip = None;
            }
            self.active = None;
            self.tip = None;
            self.projection = projection;
        }
        PointerBefore { active: ui.st.active, tip: ui.st.tip }
    }

    pub(crate) fn finish(&mut self, ui: &Ui<'_>, before: PointerBefore) {
        // A panel can set or clear only its own widget IDs.
        if ui.st.active != before.active {
            self.active = ui.st.active;
        }
        if ui.st.tip != before.tip {
            self.tip = ui.st.tip.map(|(wid, _)| wid);
        }
    }
}

/// What the stat book changes in the installed layout's widgets while its tabs are shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BookChrome {
    /// The folder tab whose selected-tab gem and label show (0 = the sheet).
    pub selected_tab: usize,
    /// Whether the page body (`SbPageBody`) covers the sheet: a themed page or All Stats is showing.
    pub page_body: bool,
    /// Whether the stat book is shown as a side panel beside the character sheet.
    pub side_mode: bool,
}

/// The stat book's places in the installed layout, in output pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct BookArt {
    /// One rectangle per `SbTab<i>` folder tab.
    pub tabs: Vec<Rect>,
    /// The stone page body under the header.
    pub body: Rect,
    /// The authored page line and All Stats row slots; `None` when the layout has none.
    pub slots: Option<book::BookSlots>,
}

pub(crate) const PAGE_BODY: &str = "SbPageBody";

/// The top-level widgets kept under a stat book folder tab; every other widget is the sheet's and neither draws nor takes the pointer.
const BOOK_CHROME: &[&str] = &[
    "ClickCatcherWidget", "Background", "background", "LeftHinge", "SbHead", "StatsPanelTitle", "CharacterName",
    "FullClassInfo", "ClassInfo", "LevelTitle", "Level", "XpProgress", "CombinedXP", "CurrentXPTitle", "CurrentXP",
    "NextLevelXPText", "NextLevelXP", "StatBookMarker", "SbLegacyMarker", "StatBookTabs", PAGE_BODY, "SbTabsToggle",
    "CloseButton",
];

/// The tab index of a selected-tab overlay (`SbTab<i>Selected`, `SbTab<i>SelectedLabel`), by widget name.
pub(crate) fn selected_tab_overlay(name: &str) -> Option<usize> {
    let rest = name.strip_prefix("SbTab")?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let (index, tail) = rest.split_at(digits);
    matches!(tail, "Selected" | "SelectedLabel").then(|| index.parse().ok()).flatten()
}

impl CharacterPanelLayout {
    /// Lists every sprite sheet referenced by the character panel layout so the host can
    /// prefetch them off the main thread (`Assets::prefetch_sheets`).
    pub fn sheet_files(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self
            .widgets
            .iter()
            .filter_map(|w| w.str("filename"))
            .filter(|f| !f.is_empty())
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// Open state of the panel (the product decides when it opens: the game's character panel key).
#[derive(Default)]
pub struct CharacterPanel {
    open: bool,
    pointer: PanelPointer,
    chrome: Option<BookChrome>,
}

impl CharacterPanel {
    pub fn is_open(&self) -> bool {
        self.open
    }
    pub fn set_open(&mut self, open: bool) {
        if self.open != open {
            self.cancel_pointer();
            self.open = open;
        }
    }
    pub fn toggle(&mut self) {
        self.set_open(!self.open);
    }

    /// Sets which stat book widgets show (`None`: the layout's own start state, the sheet).
    pub fn set_book_chrome(&mut self, chrome: Option<BookChrome>) {
        self.chrome = chrome;
    }

    /// Whether `w` is drawn: the layout's `visible` flags (groups included), with the stat book's selected tab and page body on top.
    fn shows(&self, w: &PanelWidget) -> bool {
        let Some(chrome) = self.chrome else { return w.visible };
        let base = w.base_path();
        let top = base.split('/').next().unwrap_or_default();
        let name = base.rsplit('/').next().unwrap_or_default();
        if chrome.side_mode {
            if matches!(top, "StatBookTabs" | PAGE_BODY | "StatBookPage" | "StatBookAll" | "SbTabsToggle")
                || name == PAGE_BODY
                || name == "SbTabsToggle"
                || selected_tab_overlay(name).is_some()
            {
                return false;
            }
            return w.visible;
        }
        if chrome.selected_tab != 0 && !BOOK_CHROME.contains(&top) {
            return false;
        }
        if name == PAGE_BODY || base.starts_with("SbPageBody/") || base.contains("/SbPageBody/") {
            return chrome.page_body;
        }
        if name == "SbTabsToggle" {
            return chrome.page_body;
        }
        selected_tab_overlay(name).map_or(w.visible, |tab| tab == chrome.selected_tab)
    }

    pub fn transform(ui: &Ui<'_>, layout: &CharacterPanelLayout) -> PanelTransform {
        PanelTransform::for_ui(ui, layout.anchor, layout.rect, layout.panel_scale)
    }

    pub(crate) fn widget_button_rect(ui: &Ui<'_>, layout: &CharacterPanelLayout, path: &str) -> Option<Rect> {
        let w = layout.widget(path)?;
        let transform = Self::transform(ui, layout);
        let at = transform.point([w.rect.x, w.rect.y]);
        let s = transform.scale();
        if let Some(sh) = w.str("filename").and_then(|f| ui.sheet(f)) {
            let frames = w.frames_for(sh.frames);
            let (fw, fh) = sh.frame_size(frames.normal);
            return Some(Rect::new(at[0], at[1], fw as f32 * s, fh as f32 * s));
        }
        if w.rect.w > 0. && w.rect.h > 0. {
            return Some(transform.rect(w.rect));
        }
        if w.base_path() == "SbTabsToggle" {
            let [fw, fh] = if layout.classic { [14., 14.] } else { [69., 69.] };
            return Some(Rect::new(at[0], at[1], fw * s, fh * s));
        }
        None
    }

    pub fn advanced_button_rect(ui: &Ui<'_>, layout: &CharacterPanelLayout) -> Option<Rect> {
        Self::widget_button_rect(ui, layout, "SbAdvanced")
            .or_else(|| Self::widget_button_rect(ui, layout, "AdvancedStats"))
    }

    pub fn tabs_toggle_rect(ui: &Ui<'_>, layout: &CharacterPanelLayout) -> Option<Rect> {
        Self::widget_button_rect(ui, layout, "SbTabsToggle")
    }

    pub fn stat_book_layout(
        ui: &Ui<'_>,
        layout: &CharacterPanelLayout,
        book: &crate::stat_book::StatBookState,
        line_h: f32,
    ) -> Option<crate::stat_book::StatBookLayout> {
        let BookArt { tabs, body, slots } = Self::book_art(ui, layout)?;
        let panel = Self::bounds(ui, layout);
        let authored = slots.and_then(|slots| book.layout_authored(panel, tabs.clone(), body, line_h, slots));
        let mut book_layout = authored.or_else(|| book.layout_themed(panel, tabs, body, line_h))?;
        book_layout = book_layout.with_controls(
            Self::advanced_button_rect(ui, layout),
            Self::tabs_toggle_rect(ui, layout),
        );
        Some(book_layout)
    }

    /// The folder tabs and page body the installed layout draws for the stat book; `None` when the layout has no
    /// `SbTab0` or its page body sprite is missing (the plain game sheet).
    pub fn book_art(ui: &Ui<'_>, layout: &CharacterPanelLayout) -> Option<BookArt> {
        let transform = Self::transform(ui, layout);
        let o = transform.origin;
        let s = transform.scale();
        let px = |r: LRect| transform.rect(r);
        let mut tabs = Vec::new();
        loop {
            let i = tabs.len();
            let label = layout.widget(&format!("StatBookTabs/SbTab{i}SelectedLabel"));
            let selected = layout.widget(&format!("StatBookTabs/SbTab{i}Selected"));
            let button = layout.widget(&format!("StatBookTabs/SbTab{i}"));
            if label.is_none() && selected.is_none() && button.is_none() {
                break;
            }
            let rect = if let Some(l) = label.filter(|w| w.rect.w > 0. && w.rect.h > 0.) {
                px(l.rect)
            } else if let Some(sel) = selected
                && let Some(sh) = sel.str("filename").and_then(|f| ui.sheet(f))
            {
                let frame = sel.num("frame").unwrap_or(0.).max(0.) as u32;
                let (fw, fh) = sh.frame_size(frame);
                let at = transform.point([sel.rect.x, sel.rect.y]);
                Rect::new(at[0], at[1], fw as f32 * s, fh as f32 * s)
            } else if let Some(btn) = button
                && let Some(sh) = btn.str("filename").and_then(|f| ui.sheet(f))
            {
                let frames = btn.frames_for(sh.frames);
                let (fw, fh) = sh.frame_size(frames.normal);
                let at = transform.point([btn.rect.x, btn.rect.y]);
                Rect::new(at[0], at[1], fw as f32 * s, fh as f32 * s)
            } else if let Some(b) = button.filter(|w| w.rect.w > 0. && w.rect.h > 0.) {
                px(b.rect)
            } else {
                break;
            };
            tabs.push(rect);
        }
        let body_widget = layout.widget(&format!("StatBookTabs/{PAGE_BODY}")).or_else(|| layout.widget(PAGE_BODY))?;
        let body = if let Some(name) = body_widget.str("filename") {
            let sheet = ui.sheet(name)?;
            let frame = body_widget.num("frame").unwrap_or(0.).max(0.) as u32;
            let (fw, fh) = sheet.frame_size(frame);
            let at = transform.point([body_widget.rect.x, body_widget.rect.y]);
            Rect::new(at[0], at[1], fw as f32 * s, fh as f32 * s)
        } else {
            let prefix = format!("{}/", body_widget.path);
            layout
                .widgets
                .iter()
                .filter(|w| w.kind == "ImageWidget" && w.path.starts_with(&prefix))
                .filter_map(|tile| {
                    let sheet = ui.sheet(tile.str("filename")?)?;
                    let frame = tile.num("frame").unwrap_or(0.).max(0.) as u32;
                    let (fw, fh) = sheet.frame_size(frame);
                    let at = transform.point([tile.rect.x, tile.rect.y]);
                    Some(Rect::new(at[0], at[1], fw as f32 * s, fh as f32 * s))
                })
                .reduce(|a, b| {
                    let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
                    Rect::new(x0, y0, a.right().max(b.right()) - x0, a.bottom().max(b.bottom()) - y0)
                })?
        };
        let slots = book::BookSlots::read(ui, layout, o, s);
        (!tabs.is_empty()).then(|| BookArt { tabs, body, slots })
    }

    /// Disarm the previous gesture and hover before the next draw, while keeping the panel open.
    pub fn cancel_pointer(&mut self) {
        self.pointer.invalidate();
    }

    /// Panel origin in output pixels: the layout anchor (fraction of the output) plus the rect offset.
    pub fn origin(ui: &Ui<'_>, layout: &CharacterPanelLayout) -> [f32; 2] {
        Self::transform(ui, layout).origin
    }

    /// The installed click catcher in output pixels for world-pointer routing.
    pub fn bounds(ui: &Ui<'_>, layout: &CharacterPanelLayout) -> Rect {
        let transform = Self::transform(ui, layout);
        let c = layout
            .widgets
            .iter()
            .find(|w| w.kind == "ClickCatcherWidget" && w.rect.w > 0. && w.rect.h > 0.)
            .map_or(LRect { x: 0., y: 0., w: layout.rect.w, h: layout.rect.h }, |w| w.rect);
        transform.rect(c)
    }

    /// Draws the open panel at its installed place and returns the clicked request.
    pub fn draw(&mut self, ui: &mut Ui<'_>, layout: &CharacterPanelLayout, sheet: &CharacterSheet<'_>) -> Option<PanelAction> {
        self.draw_with_stat_spending(ui, layout, sheet, |_| true)
    }

    /// Draws the panel with the host's per-attribute spending permissions. The points label
    /// still reflects the sheet, and denied buttons use their disabled frame.
    pub fn draw_with_stat_spending(
        &mut self,
        ui: &mut Ui<'_>,
        layout: &CharacterPanelLayout,
        sheet: &CharacterSheet<'_>,
        can_spend: impl Fn(Attribute) -> bool,
    ) -> Option<PanelAction> {
        let bounds = self.open.then(|| Self::bounds(ui, layout));
        let pointer_before = self.pointer.begin(ui, bounds);
        if !self.open {
            return None;
        }
        let transform = Self::transform(ui, layout);
        let output_scale = ui.scale;
        ui.scale = transform.scale();
        let px = |r: LRect| transform.rect(r);
        let assets = ui.assets;
        let text = |k: &str| assets.text(k);
        let mut action = None;
        let mut tips: Vec<(String, Rect, String, Value)> = Vec::new();
        let mut value_tips: Vec<(String, Rect, String, Value)> = Vec::new();
        let mut computed_tips: Vec<(String, Rect, String, Value)> = Vec::new();
        let value_tips_on = charsheet_value_tips_on();
        let level_up = sheet.stat_points.is_some_and(|p| p > 0);
        for w in &layout.widgets {
            if !self.shows(w) {
                continue;
            }
            if !level_up && w.base_path().starts_with("LevelUpInfo/") {
                continue;
            }
            let r = px(w.rect);
            let wid = id(&["character_panel", &w.path]);
            match w.kind.as_str() {
                "ClickCatcherWidget" => {
                    ui.interact(wid, r, true);
                }
                "GridImageWidget" => {
                    if let Some(mut grid) = GridImageLayout::from_fields(&w.fields) {
                        grid.at = [w.rect.x, w.rect.y];
                        ui.grid_image(&grid, transform, [1.; 4]);
                    }
                }
                "ImageWidget" => {
                    if let Some(sheet_name) = w.str("filename") {
                        ui.image(sheet_name, w.num("frame").unwrap_or(0.) as u32, [r.x, r.y], [1.; 4]);
                    }
                }
                "ProgressBarWidget" => {
                    let frame = w.num("frame").unwrap_or(0.) as u32;
                    if let (Some(name), Some(fraction)) = (w.str("filename"), sheet.level_progress())
                        && let Some(sh) = ui.sheet(name)
                    {
                        let (fw, fh) = sh.frame_size(frame);
                        let [fw, fh] = [fw as f32, fh as f32];
                        let dst = Rect::new(r.x, r.y, ui.px(fw) * fraction, ui.px(fh));
                        ui.image_part(&sh, frame, [0., 0., fw * fraction, fh], dst, [1.; 4]);
                    }
                }
                "TextBoxWidget" => {
                    if let Some(style) = w.style {
                        let mut style = style;
                        let (shown, color) = match content(w.base_path(), sheet, layout, &text) {
                            Content::Layout => {
                                let source = w.str("text");
                                let restored = self.chrome.is_some_and(|c| c.side_mode)
                                    && w.base_path() == "StatsPanelTitle"
                                    && source.is_none_or(|t| t.trim().is_empty());
                                let shown = if restored {
                                    Some(side_mode_sheet_title(assets))
                                } else {
                                    source.map(|source| layout_text(ui, source, &w.fields, &style, r.w))
                                };
                                let literal = !restored && source.is_some_and(|source| !source.trim_start().starts_with('@'));
                                let (shown, fitted) = match shown {
                                    Some(shown) if literal && shown.contains('\n') && !layout.classic => fit_literal(ui, &shown, style, w.leading[0], r),
                                    shown => (shown.unwrap_or_default(), style),
                                };
                                style = fitted;
                                (shown, None)
                            }
                            Content::Text(t, c) => (t, c),
                            Content::Hidden => continue,
                        };
                        let style = color.map_or(style, |c| style.color(c));
                        let alt = w.alt_style.map(|a| color.map_or(a, |c| a.color(c)));
                        if layout.classic {
                            let classic_r = px(classic_text_rect(layout, w.base_path(), w.rect));
                            draw_text_classic(ui, &shown, style, w.leading[0], classic_r);
                        } else {
                            draw_text(ui, &shown, style, w.leading[0], alt.map(|a| (a, w.leading[1])), r);
                        }
                        let base_value_format = assets.text("@TooltipBaseValue");
                        let computed = (value_tips_on && r.w > 0. && r.h > 0.)
                            .then(|| computed_value_tip(w.base_path(), sheet, Some(&base_value_format)))
                            .flatten();
                        if let Some(tip) = computed {
                            let fields = value_box_tooltip_target(w.base_path())
                                .and_then(|(sibling_path, _)| layout.widget(sibling_path))
                                .map_or(Value::Null, |s| s.fields.clone());
                            computed_tips.push((format!("{}/ValueTip", w.path), r, tip, fields));
                        } else if value_tips_on && r.w > 0. && r.h > 0.
                            && let Some((sibling_path, fallback_key)) = value_box_tooltip_target(w.base_path())
                        {
                            let sibling = layout.widget(sibling_path);
                            let key = sibling.and_then(|s| s.str("tooltipString")).unwrap_or(fallback_key);
                            let resolved = assets.text(key);
                            if !resolved.is_empty() && resolved != key && !resolved.starts_with('@') {
                                let fields = sibling.map_or(Value::Null, |s| s.fields.clone());
                                value_tips.push((format!("{}/ValueTip", w.path), r, resolved, fields));
                            }
                        } else if layout.classic && value_tips_on && r.w > 0. && r.h > 0.
                            && let Some(key) = classic_title_tooltip_key(w.base_path())
                        {
                            let resolved = assets.text(key);
                            if !resolved.is_empty() && resolved != key && !resolved.starts_with('@') {
                                value_tips.push((format!("{}/TitleTip", w.path), r, resolved, Value::Null));
                            }
                        }
                    }
                }
                "ButtonWidget" | "CharacterStatLevelUpButtonWidget" => {
                    let stat = w.num("statsIndex").and_then(|i| Attribute::from_stats_index(i as u32));
                    if w.kind == "CharacterStatLevelUpButtonWidget" && (!level_up || stat.is_none()) {
                        continue;
                    }
                    let enabled = stat.is_none_or(&can_spend);
                    let (r, resp) = if let Some(sh) = w.str("filename").and_then(|f| ui.sheet(f)) {
                        let frames = w.frames_for(sh.frames);
                        let (fw, fh) = sh.frame_size(frames.normal);
                        let r = Rect::new(r.x, r.y, ui.px(fw as f32), ui.px(fh as f32));
                        let resp = ui.interact(wid, r, enabled);
                        let frame = if !enabled { frames.disabled } else if resp.held { frames.pressed } else if resp.hovered { frames.hovered } else { frames.normal };
                        ui.image_in(&sh, frame, r, [1.; 4]);
                        (r, resp)
                    } else if w.base_path() == "SbTabsToggle" {
                        let [fw, fh] = if w.rect.w > 0. && w.rect.h > 0. {
                            [w.rect.w, w.rect.h]
                        } else if layout.classic {
                            [14., 14.]
                        } else {
                            [69., 69.]
                        };
                        let r = Rect::new(r.x, r.y, ui.px(fw), ui.px(fh));
                        let resp = ui.interact(wid, r, enabled);
                        side_book::draw_tabs_toggle_fallback(ui, r, resp.hovered, resp.held, true);
                        (r, resp)
                    } else {
                        continue;
                    };
                    // An inactive stat book folder tab writes its own `textString`; the selected one has its overlay label.
                    if let Some(label) = w.str("textString").filter(|t| !t.is_empty())
                        && let Some(slot) = layout.widget(&format!("{}SelectedLabel", w.path))
                        && let Some(style) = slot.style
                        && !layout.widget(&format!("{}Selected", w.path)).is_some_and(|gem| self.shows(gem))
                    {
                        let style = jsonc::color_of(w.fields.get("textColor")).map_or(style, |c| style.color(c));
                        ui.text(&assets.text(label), &style, px(slot.rect));
                    }
                    if enabled {
                        let tip = w.str("tooltipString").or_else(|| (w.base_path() == "SbTabsToggle").then_some("Tabs: Top / Side"));
                        if let Some(t) = tip {
                            tips.push((w.path.clone(), r, assets.text(t), w.fields.clone()));
                        }
                    }
                    if resp.clicked {
                        if let Some(snd) = w.str("sound").filter(|s| *s != "none") {
                            ui.sounds.push(snd.to_string());
                        }
                        action = match (stat, w.str("onClickMessage"), w.base_path()) {
                            (Some(a), _, _) => Some(PanelAction::SpendStatPoint(a)),
                            (None, Some(CLOSE_MESSAGE), _) => Some(PanelAction::Close),
                            (None, Some(ADVANCED_MESSAGE), _) | (None, _, "SbAdvanced") => {
                                Some(PanelAction::ToggleAdvancedStats)
                            }
                            _ => action,
                        };
                    }
                }
                "FocusableWidget" => {
                    // The tooltip of a hidden title (a skill without a rating) goes with it (HYPOTHESIS).
                    let parent = w.base_path().rsplit_once('/').map(|(p, _)| p);
                    if parent.is_some_and(|p| content(p, sheet, layout, &text) == Content::Hidden) {
                        continue;
                    }
                    if let Some(t) = w.str("tooltipString") {
                        tips.push((w.path.clone(), r, assets.text(t), w.fields.clone()));
                    }
                }
                _ => {}
            }
        }
        ui.scale = output_scale;
        // A computed value tip wins over a title box overlapping it; descriptions on values yield to titles.
        let cursor = ui.input.cursor;
        let hit = |list: &[(String, Rect, String, Value)]| list.iter().any(|(_, r, _, _)| r.contains(cursor));
        let computed_hit = hit(&computed_tips);
        if computed_hit {
            tips.clear();
            value_tips.clear();
        } else if hit(&tips) {
            value_tips.clear();
        }
        for (path, r, t, fields) in computed_tips.into_iter().chain(tips).chain(value_tips) {
            let style = crate::options::tip_style(ui, &fields);
            ui.tooltip(id(&["character_panel", &path, "tip"]), r, &t, &style);
        }
        self.pointer.finish(ui, pointer_before);
        if action == Some(PanelAction::Close) {
            self.set_open(false);
        }
        action
    }
}

fn side_mode_sheet_title(assets: &Assets) -> String {
    let resolved = assets.text("@minipanelchar");
    if resolved.is_empty() || resolved == "minipanelchar" || resolved == "@minipanelchar" {
        "Character".to_string()
    } else {
        resolved
    }
}

// Shift classic header name/class boxes below their top gold frame border into the box interior.
fn classic_text_rect(layout: &CharacterPanelLayout, path: &str, rect: LRect) -> LRect {
    if !layout.classic || !matches!(path, "CharacterName" | "ClassInfo") {
        return rect;
    }
    let min_y = if layout.widget("SbHead").is_some() { 19.0 } else { 10.0 };
    if rect.y < min_y {
        LRect { y: min_y, ..rect }
    } else {
        rect
    }
}

pub(crate) fn draw_text_classic(ui: &mut Ui<'_>, text: &str, mut style: Style, leading: f32, area: Rect) {
    if text.is_empty() || area.w <= 0. || area.h <= 0. {
        return;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let max_w = lines.iter().map(|l| ui.text_width(l, &style)).fold(0f32, f32::max);
    let mut shrink = if max_w > area.w { area.w / max_w } else { 1.0 };
    let total_h = if lines.len() == 1 {
        ui.line_h(&style)
    } else {
        ((ui.line_h(&style) * leading * 64.).trunc() / 64.) * lines.len() as f32
    };
    if total_h > area.h {
        shrink = shrink.min(area.h / total_h);
    }
    if shrink < 1.0 {
        style.size *= shrink.max(0.5);
    }
    ui.push_clip(area);
    draw_text(ui, text, style, leading, None, area);
    ui.pop_clip();
}

/// A literal multiline label in `area`: one line when it fits, else the largest size that fits the width and height.
pub(crate) fn fit_literal(ui: &Ui<'_>, text: &str, style: Style, leading: f32, area: Rect) -> (String, Style) {
    if area.w <= 0. || area.h <= 0. {
        return (text.to_string(), style);
    }
    let single = text.replace('\n', " ");
    if ui.text_width(&single, &style) <= area.w && ui.line_h(&style) <= area.h {
        return (single, style);
    }
    let lines = text.split('\n').count() as f32;
    let fits = |st: &Style| text.split('\n').map(|l| ui.text_width(l, st)).fold(0f32, f32::max) <= area.w && ui.line_h(st) * leading * lines <= area.h;
    let mut fitted = style;
    while !fits(&fitted) && fitted.size > style.size * 0.4 {
        fitted.size *= 0.94;
    }
    (text.to_string(), fitted)
}

/// Lines of `text` (`\n`, standard order) stacked in `area`; the alternative style when a line does not fit. Shared
/// with `hireling_panel` (player-companions HOOK).
pub(crate) fn draw_text(ui: &mut Ui<'_>, text: &str, style: Style, leading: f32, alt: Option<(Style, f32)>, area: Rect) {
    if text.is_empty() {
        return;
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let widest = |st: &Style| lines.iter().map(|l| ui.text_width(l, st)).fold(0f32, f32::max);
    let (style, leading) = match alt {
        Some(a) if area.w > 0. && widest(&style) > area.w => a,
        _ => (style, leading),
    };
    if lines.len() == 1 {
        ui.text(text, &style, area);
        return;
    }
    // The game advances lines by FreeType's face height at the output em times the
    // style's leading, truncated in 26.6 (wiki Technical/UI font point size rule; was (ascent - descent) x leading).
    let line_h = (ui.line_h(&style) * leading * 64.).trunc() / 64.;
    let total = line_h * lines.len() as f32;
    let top = match style.v {
        VAlign::Top => area.y,
        VAlign::Center => area.y + (area.h - total) * 0.5,
        VAlign::Bottom => area.bottom() - total,
    };
    let line_style = style.align(style.h, VAlign::Center);
    for (i, line) in lines.iter().enumerate() {
        ui.text(line, &line_style, Rect::new(area.x, top + line_h * i as f32, area.w, line_h));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn layout() -> CharacterPanelLayout {
        let rect = |x, y, w, h| json!({"x": x, "y": y, "width": w, "height": h});
        let rgb = |r, g, b| json!({"r": r, "g": g, "b": b, "a": 255});
        let profile = Profile::from_value(json!({
            "bounds": rect(236, -651, 1162, 1507), "pin": {"x": 0, "y": 0.397}, "sprite": "joint",
            "ink": rgb(240, 240, 240), "FontColorRed": rgb(252, 70, 70), "muted": rgb(125, 141, 144),
            "off": "$muted", "size": 26, "caption": "$size", "small": 22
        }));
        let node = |kind: &str, name: &str, fields: Value| json!({"type": kind, "name": name, "fields": fields});
        let label = |name: &str, fields| node("TextBoxWidget", name, fields);
        let mut title = label("StrengthTitle", json!({"rect": rect(7, 9, 40, 20), "style": {"pointSize": "$caption"}}));
        title["children"] = json!([node("FocusableWidget", "Tooltip", json!({"fitToParent": true}))]);
        let mut damage = node("Widget", "Damage", json!({"rect": rect(-19, -101, 0, 0)}));
        damage["children"] = json!([
            label("AttackDamageStat", json!({"rect": rect(315, -2, 225, 86)})),
            label("AttackDamageTitle", json!({
                "useAltStyleIfDoesntFit": true, "style": {"pointSize": "$small", "spacing": {"leading": 1.0}},
                "altStyle": {"spacing": {"leading": 0.75, "kerning": 0.87}}
            }))
        ]);
        let mut side = node("Widget", "LeftSkillStats", json!({"rect": rect(547, 433, 0, 0)}));
        side["children"] = json!([damage]);
        let mut buttons = node("Widget", "LevelUpInfo", json!({}));
        buttons["children"] = json!([node("CharacterStatLevelUpButtonWidget", "DexPointButton",
            json!({"statsIndex": 1, "pressedFrame": 2, "hoveredFrame": 1}))]);
        let tree = json!({
            "type": "CharacterStatsPanel",
            "fields": {"anchor": "$pin", "rect": "$bounds", "defaultTextColor": "$ink",
                "statPointsRemainingInactiveFontColor": "$off", "statPointsRemainingActiveFontColor": "$FontColorRed"},
            "children": [
                side, title, buttons, label("separator", json!({})), label("StrengthStat", json!({})),
                label("CurrentHP", json!({})), label("separator", json!({})), label("MaxHP", json!({})),
                label("CombinedPointsInfo", json!({})), node("ButtonWidget", "CloseButton", json!({"hoveredFrame": 3})),
                node("ImageWidget", "LeftHinge", json!({"filename": "$sprite", "rect": {"x": -236}})),
                {"type": "ClickCatcherWidget", "fields": {"rect": rect(0, 0, 1162, 1507)}}
            ]
        });
        CharacterPanelLayout::from_tree(&tree, &profile).unwrap()
    }

    fn sample_text(key: &str) -> String {
        match key {
            "@CharacterSheetBlankValue" => "?",
            "@LevelAndClassDescription" => "tier %d [%s]",
            "@panelexp" => "xp %u -> %u",
            "@ItemStats1j" => "to",
            "@CharacterSheetResistanceStat" => "%d%%",
            "@CharacterSheetStatPointsRemainingSingular" => "%d token",
            "@CharacterSheetStatPointsRemainingPlural" => "%d tokens",
            "@strchrskm" => "Impact",
            "@strchratr" => "%s\nAim",
            _ => panic!("unexpected localization key {key}"),
        }.to_owned()
    }

    fn check_geometry(l: &CharacterPanelLayout) {
        assert_eq!((l.anchor, l.rect), ([0., 0.397], LRect { x: 236., y: -651., w: 1162., h: 1507. }));
        assert_eq!(l.points_active, Some([252. / 255., 70. / 255., 70. / 255., 1.]));
        assert!(l.errors.is_empty());
        assert_eq!(l.widget("ClickCatcherWidget").unwrap().rect, LRect { x: 0., y: 0., w: 1162., h: 1507. });
        assert_eq!(l.widget("LeftHinge").unwrap().rect.x, -236.);
        // LeftSkillStats (547, 433) + Damage (-19, -101) + AttackDamageStat (315, -2)
        assert_eq!(l.widget("LeftSkillStats/Damage/AttackDamageStat").unwrap().rect, LRect { x: 843., y: 330., w: 225., h: 86. });
        let tip = l.widget("StrengthTitle/Tooltip").unwrap();
        assert_eq!(tip.rect, l.widget("StrengthTitle").unwrap().rect, "fitToParent");
        // a text box without its own colour takes the panel's defaultTextColor; the alt style keeps its leading
        let title = l.widget("LeftSkillStats/Damage/AttackDamageTitle").unwrap();
        assert_eq!((title.leading, title.alt_style.unwrap().kerning), ([1., 0.75], 0.87));
        assert_eq!(l.widget("CurrentHP").unwrap().style.unwrap().color, l.default_color);
        let dex = l.widget("LevelUpInfo/DexPointButton").unwrap();
        assert_eq!((dex.frames_for(4).hovered, dex.frames_for(4).pressed, dex.num("statsIndex")), (1, 2, Some(1.)));
        assert_eq!(l.widget("CloseButton").unwrap().frames_for(4).hovered, 3);
    }

    #[test]
    fn sample_tree_flattens_with_parent_offsets_and_unique_paths() {
        let l = layout();
        check_geometry(&l);
        assert_eq!(l.points_inactive, Some([125. / 255., 141. / 255., 144. / 255., 1.]));
        assert_eq!(l.widget("LeftHinge").unwrap().str("filename"), Some("joint"));
        assert_eq!(l.widget("StrengthTitle").unwrap().style.unwrap().size, 26.);
        assert_eq!(l.widget("LeftSkillStats/Damage/AttackDamageTitle").unwrap().style.unwrap().size, 22.);
        let paths: Vec<&str> = l.widgets.iter().filter(|w| w.base_path() == "separator").map(|w| w.path.as_str()).collect();
        assert_eq!(paths, ["separator", "separator#1"]);
        let missing = l.missing_value_boxes();
        assert!(missing.contains(&"FireText") && !missing.contains(&"StrengthStat") && !missing.contains(&"CurrentHP"));
    }

    fn book_layout_tree() -> CharacterPanelLayout {
        let rect = |x, y, w, h| json!({"x": x, "y": y, "width": w, "height": h});
        let node = |kind: &str, name: &str, fields: Value, children: Vec<Value>| json!({"type": kind, "name": name, "fields": fields, "children": children});
        let tab = |i: usize, selected: bool| vec![
            node("ImageWidget", &format!("SbTab{i}Selected"), json!({"rect": rect(60 * i, 10, 0, 0), "filename": "gem", "visible": selected}), vec![]),
            node("TextBoxWidget", &format!("SbTab{i}SelectedLabel"), json!({"rect": rect(60 * i, 10, 50, 20), "text": "T", "visible": selected}), vec![]),
        ];
        let tabs: Vec<Value> = [tab(0, true), tab(1, false)].concat();
        let tree = json!({
            "type": "CharacterStatsPanel",
            "fields": {"anchor": {"x": 0, "y": 0}, "rect": rect(0, 0, 400, 400)},
            "children": [
                node("TextBoxWidget", "CharacterName", json!({}), vec![]),
                node("TextBoxWidget", "StrengthStat", json!({}), vec![]),
                node("ButtonWidget", "AdvancedStats", json!({}), vec![]),
                node("ButtonWidget", "CloseButton", json!({}), vec![]),
                node("Widget", "StatBookTabs", json!({"rect": rect(0, 0, 0, 0)}), tabs),
                node("ImageWidget", "SbPageBody", json!({"rect": rect(5, 100, 0, 0), "filename": "stone", "visible": false}), vec![]),
                node("Widget", "StatBookAll", json!({"visible": false}), vec![node("TextBoxWidget", "SbSearchLabel", json!({"visible": true}), vec![])]),
            ]
        });
        CharacterPanelLayout::from_tree(&tree, &Profile::from_value(json!({}))).unwrap()
    }

    #[test]
    fn a_widget_is_visible_unless_it_or_a_group_above_it_says_otherwise() {
        let l = book_layout_tree();
        let visible = |path: &str| l.widget(path).unwrap().visible;
        assert!(visible("CharacterName") && visible("StatBookTabs") && visible("StatBookTabs/SbTab0Selected"));
        assert!(!visible("StatBookTabs/SbTab1Selected") && !visible("SbPageBody") && !visible("StatBookAll"));
        assert!(!visible("StatBookAll/SbSearchLabel"), "a child of a hidden group stays hidden whatever its own flag says");
    }

    #[test]
    fn the_stat_book_chrome_picks_the_selected_tab_and_the_page_body() {
        let l = book_layout_tree();
        let mut panel = CharacterPanel::default();
        let shown = |panel: &CharacterPanel| -> Vec<&str> { l.widgets.iter().filter(|w| panel.shows(w)).map(|w| w.path.as_str()).collect() };
        let start = shown(&panel);
        assert!(start.contains(&"StatBookTabs/SbTab0Selected") && !start.contains(&"StatBookTabs/SbTab1SelectedLabel") && !start.contains(&"SbPageBody"), "{start:?}");
        panel.set_book_chrome(Some(BookChrome { selected_tab: 1, page_body: true, side_mode: false }));
        let page = shown(&panel);
        assert!(page.contains(&"StatBookTabs/SbTab1Selected") && page.contains(&"StatBookTabs/SbTab1SelectedLabel"), "{page:?}");
        assert!(!page.contains(&"StatBookTabs/SbTab0Selected") && !page.contains(&"StatBookTabs/SbTab0SelectedLabel"), "{page:?}");
        assert!(page.contains(&"SbPageBody") && !page.contains(&"StatBookAll/SbSearchLabel"), "{page:?}");
        assert!(!page.contains(&"StrengthStat") && !page.contains(&"AdvancedStats"), "sheet widgets neither draw nor take the pointer under a book tab: {page:?}");
        assert!(page.contains(&"CharacterName") && page.contains(&"CloseButton"), "the frame, header and close button stay on every tab: {page:?}");
        panel.set_book_chrome(Some(BookChrome { selected_tab: 0, page_body: false, side_mode: false }));
        let sheet = shown(&panel);
        assert!(!sheet.contains(&"SbPageBody") && sheet.contains(&"StrengthStat") && sheet.contains(&"AdvancedStats"), "{sheet:?}");
    }

    #[test]
    fn side_mode_hides_sheet_tabs_and_toggle_and_restores_character_title() {
        use crate::assets::GameReader;
        use crate::draw::Tex;
        use crate::text::Fonts;
        use crate::ui::{Input, UiState};

        let rect = |x, y, w, h| json!({"x": x, "y": y, "width": w, "height": h});
        let node = |kind: &str, name: &str, fields: Value, children: Vec<Value>| {
            json!({"type": kind, "name": name, "fields": fields, "children": children})
        };
        let tree = json!({
            "type": "CharacterStatsPanel",
            "fields": {"anchor": {"x": 0.0, "y": 0.397}, "rect": rect(236, -651, 1162, 1507)},
            "children": [
                node("TextBoxWidget", "StatsPanelTitle", json!({"rect": rect(120, 48, 920, 72), "text": "", "style": {"pointSize": 24, "alignment": {"h": "center", "v": "center"}}}), vec![]),
                node("TextBoxWidget", "StrengthStat", json!({"rect": rect(100, 300, 80, 40)}), vec![]),
                node("Widget", "LevelUpInfo", json!({}), vec![
                    node("CharacterStatLevelUpButtonWidget", "StrengthPointButton", json!({"statsIndex": 0, "rect": rect(200, 300, 40, 40)}), vec![]),
                ]),
                node("ButtonWidget", "AdvancedStats", json!({"rect": rect(500, 300, 40, 40)}), vec![]),
                node("Widget", "StatBookTabs", json!({"rect": rect(0, 0, 0, 0)}), vec![
                    node("ButtonWidget", "SbTab0", json!({"rect": rect(0, 0, 100, 40), "visible": true}), vec![]),
                    node("ImageWidget", "SbTab0Selected", json!({"rect": rect(0, 0, 100, 40), "visible": true}), vec![]),
                    node("TextBoxWidget", "SbTab0SelectedLabel", json!({"rect": rect(0, 0, 100, 40), "text": "Char", "visible": true}), vec![]),
                    node("ButtonWidget", "SbTab1", json!({"rect": rect(100, 0, 100, 40), "visible": true}), vec![]),
                ]),
                node("ImageWidget", "SbPageBody", json!({"rect": rect(50, 200, 1000, 1000), "visible": false}), vec![]),
                node("Widget", "StatBookPage", json!({"visible": false}), vec![
                    node("Widget", "SbLine00Heading", json!({"visible": true}), vec![]),
                ]),
                node("Widget", "StatBookAll", json!({"visible": false}), vec![
                    node("TextBoxWidget", "SbSearchLabel", json!({"visible": true}), vec![]),
                ]),
                node("ButtonWidget", "SbTabsToggle", json!({"rect": rect(1039, 294, 0, 0), "tooltipString": "Tabs: Top / Side", "visible": false}), vec![]),
            ]
        });
        let layout = CharacterPanelLayout::from_tree(&tree, &Profile::from_value(json!({}))).unwrap();
        let mut panel = CharacterPanel { open: true, ..Default::default() };
        panel.set_book_chrome(Some(BookChrome { selected_tab: 2, page_body: false, side_mode: true }));
        let shown: Vec<&str> = layout.widgets.iter().filter(|w| panel.shows(w)).map(|w| w.path.as_str()).collect();
        for hidden in [
            "StatBookTabs",
            "StatBookTabs/SbTab0",
            "StatBookTabs/SbTab0Selected",
            "StatBookTabs/SbTab0SelectedLabel",
            "StatBookTabs/SbTab1",
            "SbPageBody",
            "StatBookPage",
            "StatBookPage/SbLine00Heading",
            "StatBookAll",
            "StatBookAll/SbSearchLabel",
            "SbTabsToggle",
        ] {
            assert!(!shown.contains(&hidden), "{hidden} must be hidden in side_mode: {shown:?}");
        }
        for kept in ["StatsPanelTitle", "StrengthStat", "LevelUpInfo", "LevelUpInfo/StrengthPointButton", "AdvancedStats"] {
            assert!(shown.contains(&kept), "{kept} must stay visible in side_mode: {shown:?}");
        }

        d2r_assets::gamefiles::require();
        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let (mut state, input) = (UiState::default(), Input::default());
        let sheet = CharacterSheet::default();
        let title_rect = CharacterPanel::transform(&Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080), &layout)
            .rect(layout.widget("StatsPanelTitle").unwrap().rect);
        let in_title = |q: &crate::draw::Quad| {
            matches!(q.tex, Tex::Glyphs)
                && q.dst[0] >= title_rect.x - 1.
                && q.dst[0] <= title_rect.right() + 1.
                && q.dst[1] >= title_rect.y - 1.
                && q.dst[1] <= title_rect.bottom() + 1.
        };

        // Top mode keeps authored empty StatsPanelTitle blank.
        panel.set_book_chrome(Some(BookChrome { selected_tab: 0, page_body: false, side_mode: false }));
        let mut top_ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        panel.draw(&mut top_ui, &layout, &sheet);
        assert_eq!(top_ui.list.quads.iter().filter(|q| in_title(q)).count(), 0, "Top mode keeps empty StatsPanelTitle blank");

        // Top mode on a book page draws fallback SbTabsToggle + tooltip when sprite is absent.
        let toggle_rect = CharacterPanel::tabs_toggle_rect(&top_ui, &layout).expect("Top-mode SbTabsToggle fallback rect");
        panel.set_book_chrome(Some(BookChrome { selected_tab: 1, page_body: true, side_mode: false }));
        let hover_toggle = Input { cursor: toggle_rect.center(), ..Default::default() };
        let mut toggle_ui = Ui::new(&assets, &mut fonts, &hover_toggle, &mut state, 1920, 1080);
        panel.draw(&mut toggle_ui, &layout, &sheet);
        let toggle_quads = toggle_ui
            .list
            .quads
            .iter()
            .filter(|q| matches!(q.tex, Tex::White) && q.dst[0] >= toggle_rect.x - 1. && q.dst[0] <= toggle_rect.right() + 1. && q.dst[1] >= toggle_rect.y - 1. && q.dst[1] <= toggle_rect.bottom() + 1.)
            .count();
        assert!(toggle_quads >= 5, "Top mode draws fallback SbTabsToggle icon");
        assert!(toggle_ui.top.quads.iter().any(|q| matches!(q.tex, Tex::White)), "Top mode SbTabsToggle shows tooltip");

        // Side mode restores @minipanelchar ("Character") into the empty StatsPanelTitle.
        panel.set_book_chrome(Some(BookChrome { selected_tab: 2, page_body: false, side_mode: true }));
        let mut side_ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        panel.draw(&mut side_ui, &layout, &sheet);
        assert!(side_ui.list.quads.iter().filter(|q| in_title(q)).count() > 0, "Side mode renders @minipanelchar in StatsPanelTitle");
    }

    #[test]
    fn selected_tab_overlays_are_found_by_name() {
        assert_eq!(selected_tab_overlay("SbTab0Selected"), Some(0));
        assert_eq!(selected_tab_overlay("SbTab12SelectedLabel"), Some(12));
        assert_eq!(selected_tab_overlay("SbTab3"), None);
        assert_eq!(selected_tab_overlay("SbTabSelected"), None);
        assert_eq!(selected_tab_overlay("SbPageBody"), None);
    }

    #[test]
    fn installed_tree_flattens_with_parent_offsets_and_unique_paths() {
        d2r_assets::gamefiles::require();
        let assets = Assets::load(Box::new(crate::assets::GameReader::new().unwrap())).unwrap();
        let l = CharacterPanelLayout::load(&assets).unwrap();
        check_geometry(&l);
        assert_eq!(l.widget("LeftHinge").unwrap().str("filename"), Some("PANEL\\Docking_Bar\\SidePanel_Hinge_L"));
        assert!(l.widget("separator#1").is_some());
        assert!(l.missing_value_boxes().is_empty());
    }

    #[test]
    fn unknown_values_stay_blank_and_known_values_use_the_installed_formats() {
        d2r_assets::gamefiles::require();
        let assets = Assets::load(Box::new(crate::assets::GameReader::new().unwrap())).unwrap();
        let l = CharacterPanelLayout::load(&assets).unwrap();
        let t = |key: &str| assets.text(key);
        assert_eq!(format_string(&t("@LevelAndClassDescription"), &["3".into()]), "Level 3 ");
        check_values(&l, t, ["--", "Level -- --", "Level 12 Paladin", "Experience: 70000 / 76560",
            "1 Stat Point Remaining", "0 Stat Points Remaining", "ZEAL\nAttack Rating", "--\nDamage", "3,520,485,254 of 0"]);
        check_skill_rows(&l, t, "Damage", "--");
        check_titles(&l, t, "Damage", "Attack Rating", "--");
    }

    #[test]
    fn unknown_values_stay_blank_and_known_values_use_the_selected_formats() {
        check_values(&layout(), sample_text, ["?", "tier ? [?]", "tier 12 [Paladin]", "xp 70000 -> 76560",
            "1 token", "0 tokens", "ZEAL\nAim", "?\nImpact", "3,520,485,254 to 0"]);
    }

    fn check_values(l: &CharacterPanelLayout, t: impl Fn(&str) -> String, expected: [&str; 9]) {
        let [empty, missing_class, class, xp, singular, plural, rating, damage, max_xp] = expected;
        let get = |path: &str, sheet: &CharacterSheet<'_>| content(path, sheet, l, &t);
        let blank = CharacterSheet::default();
        for path in ["CharacterName", "StrengthStat", "CurrentHP", "MaxMana", "ArmorClass", "FireText", "CombinedPointsInfo", "LeftSkillStats/Damage/AttackDamageStat"] {
            assert_eq!(get(path, &blank), Content::Text(empty.into(), None), "{path}");
        }
        assert_eq!(get("FullClassInfo", &blank), Content::Text(missing_class.into(), None));
        assert_eq!(get("StrengthTitle", &blank), Content::Layout);
        assert_eq!(get("separator", &blank), Content::Layout);

        let sheet = CharacterSheet {
            name: Some("Sage"),
            class_name: Some("Paladin"),
            level: Some(12),
            experience: Some(70_000),
            level_bounds: Some([55_810, 76_560]),
            attributes: [Some(45), Some(30), Some(60), Some(15)],
            stat_points: Some(1),
            life: [Some(40), Some(55)],
            resistances: [Some(-20), None, Some(75), Some(0)],
            left: SkillStats { skill: Some("Zeal"), damage: Measured::Two([2, 8], [3, 9]), rating: Measured::One(215), ..Default::default() },
            ..Default::default()
        };
        assert_eq!(get("FullClassInfo", &sheet), Content::Text(class.into(), None));
        assert_eq!(get("CombinedXP", &sheet), Content::Text(xp.into(), None));
        assert_eq!(get("DexStat", &sheet), Content::Text("30".into(), None));
        assert_eq!((get("CurrentHP", &sheet), get("MaxHP", &sheet)), (Content::Text("40".into(), None), Content::Text("55".into(), None)));
        assert_eq!(get("FireText", &sheet), Content::Text("-20%".into(), l.resistance_red_color));
        assert_eq!(get("ColdText", &sheet), Content::Text(empty.into(), None));
        assert_eq!(get("LightningText", &sheet), Content::Text("75%".into(), l.resistance_gold_color));
        assert_eq!(get("PoisonText", &sheet), Content::Text("0%".into(), None));
        assert_eq!(get("CombinedPointsInfo", &sheet), Content::Text(singular.into(), l.points_active));
        let none_left = CharacterSheet { stat_points: Some(0), ..sheet };
        assert_eq!(get("CombinedPointsInfo", &none_left), Content::Text(plural.into(), l.points_inactive));
        assert_eq!(get("LeftSkillStats/Damage/AttackDamageStat", &sheet), Content::Hidden, "two ranges use the top / bottom pair");
        assert_eq!(get("LeftSkillStats/Damage/AttackDamageStatBottom", &sheet), Content::Text("3-9".into(), None));
        assert_eq!(get("LeftSkillStats/Rating/AttackRatingStat", &sheet), Content::Text("215".into(), None));
        assert_eq!(get("LeftSkillStats/Rating/AttackRatingStatTop", &sheet), Content::Hidden);
        assert_eq!(get("LeftSkillStats/Rating/AttackRatingTitle", &sheet), Content::Text(rating.into(), None));
        assert_eq!(get("RightSkillStats/Damage/AttackDamageTitle", &sheet), Content::Text(damage.into(), None));
        assert_eq!(sheet.level_progress(), Some((70_000. - 55_810.) / (76_560. - 55_810.)));
        assert_eq!(CharacterSheet { experience: None, ..sheet }.level_progress(), None);
        assert_eq!(CharacterSheet { experience: Some(90_000), ..sheet }.level_progress(), Some(1.));
        // At level 99 retail shows "3,520,485,254 of 0" with a full bar.
        let top = CharacterSheet { level: Some(99), experience: Some(3_520_485_254), level_bounds: None, max_level: true, ..sheet };
        assert_eq!(get("CombinedXP", &top), Content::Text(max_xp.into(), None));
        assert_eq!(top.level_progress(), Some(1.));
        assert_eq!([0, 999, 1000, 76_560, 1_000_000].map(grouped_thousands), ["0", "999", "1,000", "76,560", "1,000,000"]);
    }

    #[test]
    fn skill_rows_follow_the_skilldesc_gates_and_keep_blanks_for_unknown_values() {
        check_skill_rows(&layout(), sample_text, "Impact", "?");
    }

    fn check_skill_rows(l: &CharacterPanelLayout, t: impl Fn(&str) -> String, damage: &str, blank: &str) {
        let get = |path: &str, sheet: &CharacterSheet<'_>| content(path, sheet, l, &t);
        let side = |left: SkillStats<'static>| CharacterSheet { left, ..Default::default() };
        let kick = attack::AttackDesc { descdam: 2, descatt: 0, ..Default::default() };
        let aura = attack::AttackDesc { descdam: 0, descatt: 0, ..Default::default() };
        let d2r_only = attack::AttackDesc { descdam: 25, descatt: 0, ..Default::default() };

        // Kick: damage known, no attack rating (descatt 0): the rating box is empty, title included (retail).
        let s = side(SkillStats { skill: Some("kick target"), damage: Measured::One([0, 1]), ..Default::default() }.gated(Some(&kick)));
        assert_eq!(get("LeftSkillStats/Damage/AttackDamageTitle", &s), Content::Text(format!("KICK TARGET\n{damage}"), None));
        assert_eq!(get("LeftSkillStats/Damage/AttackDamageStat", &s), Content::Text("0-1".into(), None));
        assert_eq!(get("LeftSkillStats/Rating/AttackRatingStat", &s), Content::Hidden);
        assert_eq!(get("LeftSkillStats/Rating/AttackRatingTitle", &s), Content::Hidden);

        // An aura (descdam 0): name only, no damage boxes, even with a stale value.
        let s = side(SkillStats { skill: Some("Might"), damage: Measured::Two([1, 2], [3, 4]), ..Default::default() }.gated(Some(&aura)));
        assert_eq!(get("LeftSkillStats/Damage/AttackDamageTitle", &s), Content::Text("MIGHT".into(), None));
        for path in ["Damage/AttackDamageStat", "Damage/AttackDamageStatTop", "Damage/AttackDamageStatBottom", "Rating/AttackRatingStat"] {
            assert_eq!(get(&format!("LeftSkillStats/{path}"), &s), Content::Hidden, "{path}");
        }

        // Unknown gate (D2R-only descdam 25, or no skilldesc row) and unknown value: the blank value.
        for desc in [Some(&d2r_only), None] {
            let s = side(SkillStats { skill: Some("Holy Fire"), ..Default::default() }.gated(desc));
            assert_eq!(get("LeftSkillStats/Damage/AttackDamageStat", &s), Content::Text(blank.into(), None));
            assert_eq!(get("LeftSkillStats/Damage/AttackDamageTitle", &s), Content::Text(format!("HOLY FIRE\n{damage}"), None));
        }

        // Charged Strike (descdam 17): the elemental range on top, the weapon hit below; the right hand is separate.
        let lines = attack::DamageLines::of(17).unwrap();
        let right = SkillStats { skill: Some("Charged Strike"), damage: lines.order([4, 9], [1, 40]), rating: Measured::Missing, ..Default::default() };
        let s = CharacterSheet { right, ..Default::default() };
        assert_eq!(get("RightSkillStats/Damage/AttackDamageStatTop", &s), Content::Text("1-40".into(), None));
        assert_eq!(get("RightSkillStats/Damage/AttackDamageStatBottom", &s), Content::Text("4-9".into(), None));
        assert_eq!(get("RightSkillStats/Rating/AttackRatingStat", &s), Content::Text(blank.into(), None));
        assert_eq!(get("LeftSkillStats/Damage/AttackDamageStatTop", &s), Content::Hidden);
    }

    #[test]
    fn skill_titles_per_case_follow_retail() {
        check_titles(&layout(), sample_text, "Impact", "Aim", "?");
    }

    // Left and right damage, then left and right rating. A missing title is hidden.
    fn check_titles(l: &CharacterPanelLayout, t: impl Fn(&str) -> String, damage: &str, rating: &str, blank: &str) {
        let titles = |sheet: &CharacterSheet<'_>| {
            ["LeftSkillStats/Damage/AttackDamageTitle", "RightSkillStats/Damage/AttackDamageTitle", "LeftSkillStats/Rating/AttackRatingTitle", "RightSkillStats/Rating/AttackRatingTitle"]
                .map(|p| match content(p, sheet, l, &t) {
                    Content::Text(s, _) => Some(s),
                    Content::Hidden => None,
                    Content::Layout => Some("<layout>".to_owned()),
                })
        };
        let hit = |name: &str| Some(format!("{name}\n{damage}"));
        let aim = |name: &str| Some(format!("{name}\n{rating}"));
        let desc = |descdam, descatt| attack::AttackDesc { descdam, descatt, ..Default::default() };
        let (attack, kick, throw, bash, double_swing) = (desc(1, 2), desc(2, 0), desc(3, 3), desc(7, 1), desc(19, 2));
        let (hammer, aura, fire_bolt, swing) = (desc(12, 0), desc(0, 0), desc(5, 0), desc(0, 0));
        let hand = |skill, desc: &attack::AttackDesc, damage, rating| SkillStats { skill: Some(skill), damage, rating, ..Default::default() }.gated(Some(desc));
        let sheet = |left, right| CharacterSheet { left, right, ..Default::default() };

        // The rating caption repeats the skill name for the default attack in English.
        let unarmed = sheet(hand("Attack", &attack, Measured::One([1, 2]), Measured::One(25)), hand("Attack", &attack, Measured::One([1, 2]), Measured::One(25)));
        let attack_titles = [hit("ATTACK"), hit("ATTACK"), aim("ATTACK"), aim("ATTACK")];
        assert_eq!(titles(&unarmed), attack_titles, "unarmed");
        // One weapon, unknown values, and a weapon switch (other values for the same skills): the same titles.
        let armed = sheet(hand("Attack", &attack, Measured::One([30, 61]), Measured::One(485)), hand("Attack", &attack, Measured::Missing, Measured::Missing));
        assert_eq!(titles(&armed), attack_titles, "one weapon / switch");
        // Two weapons (Double Swing, descdam 19, one range and one rating per weapon) next to Bash.
        let dual = sheet(
            hand("Double Swing", &double_swing, Measured::Two([3, 9], [2, 8]), Measured::Two(300, 280)),
            hand("Bash", &bash, Measured::One([5, 12]), Measured::One(320)),
        );
        assert_eq!(titles(&dual), [hit("DOUBLE SWING"), hit("BASH"), aim("DOUBLE SWING"), aim("BASH")]);
        assert_eq!(content("LeftSkillStats/Rating/AttackRatingStatBottom", &dual, l, &t), Content::Text("280".into(), None));
        // Paladin: B. Hammer (descatt 0) and Holy Shield (descdam 0, descatt 0).
        let paladin = sheet(hand("B. Hammer", &hammer, Measured::One([2336, 2362]), Measured::Missing), hand("Holy Shield", &aura, Measured::Missing, Measured::Missing));
        assert_eq!(titles(&paladin), [hit("B. HAMMER"), Some("HOLY SHIELD".to_owned()), None, None]);
        // Assassin Kick (`skillan1` "kick target"), Amazon Throw, Sorceress Fire Bolt, Left Swing (no item: descdam 0).
        let a = sheet(hand("kick target", &kick, Measured::One([0, 1]), Measured::Missing), hand("Throw", &throw, Measured::One([4, 9]), Measured::One(90)));
        assert_eq!(titles(&a), [hit("KICK TARGET"), hit("THROW"), None, aim("THROW")]);
        let s = sheet(hand("Fire Bolt", &fire_bolt, Measured::One([3, 6]), Measured::Missing), hand("Left Swing", &swing, Measured::Missing, Measured::Missing));
        assert_eq!(titles(&s), [hit("FIRE BOLT"), Some("LEFT SWING".to_owned()), None, None]);
        // No skill known yet, or no skilldesc row (gates unknown): the blank name, both rows drawn.
        let unknown = CharacterSheet { right: SkillStats { skill: Some("Abyss"), ..Default::default() }, ..Default::default() };
        assert_eq!(titles(&unknown), [hit(blank), hit("ABYSS"), aim(blank), aim("ABYSS")]);
        // Upper-casing: Latin-1 only, single-character forms only.
        assert_eq!(["Attack", "kick target", "B. Hammer", "Éclair", "Straße", "ÿ", "Удар", "--"].map(sheet_caption), ["ATTACK", "KICK TARGET", "B. HAMMER", "ÉCLAIR", "STRAßE", "ÿ", "Удар", "--"]);
    }

    #[test]
    fn installed_stat_buttons_require_host_permission_but_advanced_stats_still_opens() {
        use crate::{assets::GameReader, text::Fonts, ui::{Input, UiState}};
        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let layout = CharacterPanelLayout::load(&assets).unwrap();
        let sheet = CharacterSheet { stat_points: Some(2), ..Default::default() };
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut button = |path: &str, can_spend: bool| {
            let mut state = UiState::default();
            let mut panel = CharacterPanel { open: true, ..Default::default() };
            let r = layout.widget(path).unwrap().rect;
            let no_input = Input::default();
            let view = Ui::new(&assets, &mut fonts, &no_input, &mut state, 1920, 1080);
            let [x, y] = CharacterPanel::origin(&view, &layout);
            let cursor = [x + (r.x + 4.) * view.scale, y + (r.y + 4.) * view.scale];
            let press = Input { cursor, pressed: true, down: true, ..Default::default() };
            let mut u = Ui::new(&assets, &mut fonts, &press, &mut state, 1920, 1080);
            assert_eq!(panel.draw_with_stat_spending(&mut u, &layout, &sheet, |_| can_spend), None);
            let release = Input { cursor, released: true, ..Default::default() };
            let mut u = Ui::new(&assets, &mut fonts, &release, &mut state, 1920, 1080);
            panel.draw_with_stat_spending(&mut u, &layout, &sheet, |_| can_spend)
        };
        assert_eq!(button("LevelUpInfo/DexPointButton", false), None);
        assert_eq!(button("LevelUpInfo/DexPointButton", true), Some(PanelAction::SpendStatPoint(Attribute::Dexterity)));
        assert_eq!(button("AdvancedStats", false), Some(PanelAction::ToggleAdvancedStats));
    }

    #[test]
    fn installed_sheet_value_roles_in_hd_and_large_font() {
        use crate::{assets::GameReader, draw::Tex, text::Fonts, ui::{Input, UiState}};
        let reader = GameReader::new().expect("the installed game files");
        let mut assets = Assets::load(Box::new(reader)).unwrap();
        let rgba = |r: u8, g: u8, b: u8| [r, g, b, 255].map(|v| f32::from(v) / 255.);
        let white = rgba(240, 240, 240);
        let blue = rgba(110, 110, 255);
        // The displayed values match the reference primary rows. The bases are authored inputs.
        let sheet = CharacterSheet {
            name: Some("Paladin"),
            class_name: Some("Paladin"),
            level: Some(38),
            experience: Some(14_949_417),
            level_bounds: Some([14_000_000, 15_468_534]),
            max_level: false,
            attributes: [Some(70), Some(51), Some(134), Some(15)],
            attribute_totals: [Some(70), Some(61), Some(144), Some(25)],
            stat_points: Some(50),
            defense: Some(362),
            defense_zero_running: false,
            stamina: [Some(305), Some(305)],
            life: [Some(597), Some(597)],
            mana: [Some(283), Some(283)],
            resistances: [Some(26), Some(75), Some(75), Some(74)],
            resistance_caps: [Some(75), Some(75), Some(75), Some(75)],
            damage_resists: [None; 3],
            left: SkillStats { skill: Some("B. Hammer"), damage: Measured::One([826, 837]), rating_row: Some(false), ..Default::default() },
            right: SkillStats { skill: Some("Attack"), damage: Measured::Two([4, 8], [2, 3]), rating: Measured::Two(30, 60), ..Default::default() },
            tooltips: Default::default(),
        };
        let incomplete = CharacterSheet {
            attributes: [None, Some(61), Some(145), Some(0)],
            attribute_totals: [Some(70), None, Some(144), Some(0)],
            stat_points: Some(0),
            ..Default::default()
        };

        for large_font in [false, true] {
            assets.set_large_font(large_font);
            assert_eq!(assets.large_font(), large_font);
            let layout = CharacterPanelLayout::load(&assets).unwrap();
            assert!(layout.missing_value_boxes().is_empty());
            assert_eq!(layout.default_color, white);
            assert_eq!(layout.attribute_boost_color, Some(blue));
            let text = |key: &str| assets.text(key);
            let check = |sheet: &CharacterSheet<'_>, path, value: &str, color| {
                assert_eq!(content(path, sheet, &layout, &text), Content::Text(value.into(), color), "{path}, Large Font {large_font}");
            };
            for (path, value, color) in [
                ("StrengthStat", "70", None), ("DexStat", "61", Some(blue)),
                ("VitalityStat", "144", Some(blue)), ("EnergyStat", "25", Some(blue)),
                ("ArmorClass", "362", None), ("CurrentStamina", "305", None), ("MaxStamina", "305", None),
                ("CurrentHP", "597", None), ("MaxHP", "597", None), ("CurrentMana", "283", None), ("MaxMana", "283", None),
                ("FireText", "26%", None), ("ColdText", "75%", layout.resistance_gold_color), ("LightningText", "75%", layout.resistance_gold_color), ("PoisonText", "74%", None),
                ("LeftSkillStats/Damage/AttackDamageStat", "826-837", None),
                ("RightSkillStats/Damage/AttackDamageStatTop", "4-8", None),
                ("RightSkillStats/Damage/AttackDamageStatBottom", "2-3", None),
                ("RightSkillStats/Rating/AttackRatingStatTop", "30", None),
                ("RightSkillStats/Rating/AttackRatingStatBottom", "60", None),
            ] {
                check(&sheet, path, value, color);
            }
            for path in ["CharacterName", "FullClassInfo", "CombinedXP", "LeftSkillStats/Damage/AttackDamageTitle", "RightSkillStats/Rating/AttackRatingTitle"] {
                assert!(matches!(content(path, &sheet, &layout, &text), Content::Text(_, None)), "{path}");
            }
            for path in ["LeftSkillStats/Rating/AttackRatingStat", "RightSkillStats/Damage/AttackDamageStat", "RightSkillStats/Rating/AttackRatingStat"] {
                assert_eq!(content(path, &sheet, &layout, &text), Content::Hidden, "{path}");
            }
            assert!(matches!(content("CombinedPointsInfo", &sheet, &layout, &text), Content::Text(_, c) if c == layout.points_active));
            let running = CharacterSheet { defense_zero_running: true, ..sheet };
            check(&running, "ArmorClass", "- -", layout.defense_running_color);
            assert!(matches!(content("CombinedPointsInfo", &incomplete, &layout, &text), Content::Text(_, c) if c == layout.points_inactive));
            for (path, value) in [("StrengthStat", "--"), ("DexStat", "61"), ("VitalityStat", "144"), ("EnergyStat", "0")] {
                check(&incomplete, path, value, None);
            }
            for path in ["CurrentHP", "MaxMana", "ArmorClass", "FireText", "LeftSkillStats/Rating/AttackRatingStat"] {
                check(&incomplete, path, "--", None);
            }

            let mut fonts = Fonts::new(&assets).unwrap();
            let mut state = UiState::default();
            let input = Input { cursor: [960., 540.], ..Default::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            let mut panel = CharacterPanel { open: true, ..Default::default() };
            assert_eq!(panel.draw(&mut ui, &layout, &sheet), None);
            let [x, y] = CharacterPanel::origin(&ui, &layout);
            for (attribute, tint) in Attribute::ALL.into_iter().zip([white, blue, blue, blue]) {
                let r = layout.widget(attribute.value_box()).unwrap().rect;
                let scale = ui.scale * layout.panel_scale;
                let bbox = Rect::new(x + r.x * scale, y + r.y * scale, r.w * scale, r.h * scale);
                assert!(ui.list.quads.iter().any(|q| {
                    let [x, y, w, h] = q.dst;
                    matches!(q.tex, Tex::Glyphs) && bbox.contains([x + w * 0.5, y + h * 0.5]) && q.tint == tint
                }), "{attribute:?}, Large Font {large_font}");
            }
        }
    }

    #[test]
    fn stat_buttons_map_to_server_stat_ids_and_formats_take_arguments() {
        let ids: Vec<u16> = (0..4).map(|i| Attribute::from_stats_index(i).unwrap().stat_id()).collect();
        assert_eq!(ids, [0, 2, 3, 1]);
        assert_eq!(Attribute::from_stats_index(4), None);
        assert_eq!(format_string("%d%%", &["75".into()]), "75%");
        assert_eq!(format_string("slot %d %s", &["3".into()]), "slot 3 ");
        assert_eq!(format_string("%x %", &[]), "%x %");
    }

    #[test]
    fn installed_layout_text_prefers_one_line_and_keeps_explicit_breaks() {
        use crate::{
            assets::GameReader,
            draw::Tex,
            hireling_panel::{HirelingLayout, HirelingPanel, HirelingSheet},
            text::Fonts,
            ui::{Input, UiState},
        };
        use serde_json::json;

        let reader = GameReader::new().expect("the installed game files");
        let mut assets = Assets::load(Box::new(reader)).unwrap();
        for (key, text) in [
            ("GermanFixture", "Feuer-\nWiderstand"),
            ("FrenchFixture", "RÃ©sistance\nau Feu"),
            ("ParagraphFixture", "First\n\nSecond"),
        ] {
            assets.strings.insert(key.into(), text.into());
        }
        let mut fonts = Fonts::new(&assets).unwrap();
        let input = Input::default();
        for large in [false, true] {
            assets.set_large_font(large);
            assert_eq!(assets.large_font(), large);
            let layout = CharacterPanelLayout::load(&assets).unwrap();
            let hireling_layout = HirelingLayout::load(&assets).unwrap();
            let mut state = UiState::default();
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            let labels = ["FireResistanceTitle", "ColdResistanceTitle", "LightningResistanceTitle", "PoisonResistanceTitle"];
            for path in labels {
                let w = layout.widget(path).unwrap();
                let style = w.style.unwrap();
                let source = w.str("text").unwrap();
                let supplied = assets.text(source);
                let one_line = supplied.replace('\n', " ");
                let ink_width = ui.text_width(&one_line, &style);
                let line_width = ui.px(w.rect.w);
                let narrow = supplied.split('\n').map(|line| ui.text_width(line, &style)).fold(0., f32::max);
                assert!(supplied.contains('\n') && narrow < ink_width && ink_width <= line_width, "{path}");
                assert_eq!(layout_text(&ui, source, &w.fields, &style, line_width), one_line);
                assert_eq!(layout_text(&ui, source, &w.fields, &style, narrow), supplied);
                eprintln!("Large Font {large}, {path}: advance {ink_width:.2} px, field {line_width:.2} px");
            }

            let style = layout.widget("FireResistanceTitle").unwrap().style.unwrap();
            for (source, options, expected) in [
                ("@GermanFixture", json!({}), "Feuer- Widerstand"),
                ("@FrenchFixture", json!({}), "RÃ©sistance au Feu"),
                ("@GermanFixture", json!({"newlineHandling": "standard"}), "Feuer-\nWiderstand"),
                ("@FrenchFixture", json!({"newlineHandling": "reversed"}), "RÃ©sistance\nau Feu"),
                ("@ParagraphFixture", json!({}), "First\n\nSecond"),
                ("First\nSecond", json!({}), "First\nSecond"),
            ] {
                let fields = json!({"style": {"options": options}});
                assert_eq!(layout_text(&ui, source, &fields, &style, 500.), expected);
            }
            let sheet = CharacterSheet { left: SkillStats { skill: Some("B. Hammer"), ..Default::default() }, ..Default::default() };
            let text = |key: &str| assets.text(key);
            assert_eq!(
                content("LeftSkillStats/Damage/AttackDamageTitle", &sheet, &layout, &text),
                Content::Text("B. HAMMER\nDamage".into(), None)
            );
            let mut character = CharacterPanel::default();
            character.set_open(true);
            character.draw(&mut ui, &layout, &sheet);
            let character_quads = std::mem::take(&mut ui.list.quads);
            let mut hireling = HirelingPanel::default();
            hireling.set_open(true);
            hireling.draw(&mut ui, &hireling_layout, &HirelingSheet::default());
            let hireling_quads = std::mem::take(&mut ui.list.quads);

            let character_origin = CharacterPanel::origin(&ui, &layout);
            let hireling_origin = HirelingPanel::origin(&ui, &hireling_layout);
            let glyphs = |quads: &[crate::draw::Quad], area: Rect| {
                quads.iter().filter_map(|q| {
                    let [x, y, w, h] = q.dst;
                    (matches!(q.tex, Tex::Glyphs) && area.contains([x + w / 2., y + h / 2.])).then_some(q.dst)
                }).collect::<Vec<_>>()
            };
            for path in labels {
                let w = layout.widget(path).unwrap();
                let h = hireling_layout.widget(path).unwrap();
                let expected = assets.text(w.str("text").unwrap()).replace('\n', " ");
                for ([x, y], rect, style, panel_scale, actual) in [
                    (character_origin, w.rect, w.style.unwrap(), layout.panel_scale, character_quads.as_slice()),
                    (hireling_origin, h.rect, h.style.unwrap(), hireling_layout.panel_scale, hireling_quads.as_slice()),
                ] {
                    let output_scale = ui.scale;
                    ui.scale *= panel_scale;
                    let area = Rect::new(x + ui.px(rect.x), y + ui.px(rect.y), ui.px(rect.w), ui.px(rect.h));
                    ui.text(&expected, &style, area);
                    ui.scale = output_scale;
                    let reference = glyphs(&ui.list.quads, area);
                    assert!(!reference.is_empty());
                    assert_eq!(glyphs(actual, area), reference, "{path}, Large Font {large}");
                    ui.list.quads.clear();
                }
            }
        }
    }

    #[test]
    fn installed_value_boxes_show_stat_tooltips_without_shadowing_titles() {
        use crate::assets::GameReader;
        use crate::draw::Tex;
        use crate::text::Fonts;
        use crate::ui::{Input, UiState};

        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let layout = CharacterPanelLayout::load(&assets).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut panel = CharacterPanel::default();
        panel.set_open(true);
        let sheet = CharacterSheet {
            attributes: [Some(156), Some(75), Some(320), Some(35)],
            defense: Some(1420),
            life: [Some(1200), Some(1200)],
            mana: [Some(650), Some(650)],
            stamina: [Some(400), Some(400)],
            resistances: [Some(75), Some(75), Some(75), Some(75)],
            left: SkillStats { skill: Some("Fire Ball"), damage: Measured::One([3200, 3550]), rating: Measured::Missing, damage_row: Some(true), rating_row: Some(false) },
            right: SkillStats { skill: Some("Blizzard"), damage: Measured::One([4100, 4400]), rating: Measured::Missing, damage_row: Some(true), rating_row: Some(false) },
            ..Default::default()
        };
        let s = 1080. / 2160. * layout.panel_scale;
        let mut state = UiState::default();
        let origin = {
            let input = Input::default();
            let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            CharacterPanel::origin(&ui, &layout)
        };
        for path in ["StrengthStat", "DexStat", "VitalityStat", "EnergyStat", "ArmorClass", "CurrentHP", "MaxMana", "FireText", "LeftSkillStats/Damage/AttackDamageStat"] {
            let w = layout.widget(path).unwrap_or_else(|| panic!("missing {path}"));
            let target = Rect::new(origin[0] + w.rect.x * s, origin[1] + w.rect.y * s, w.rect.w * s, w.rect.h * s);
            let input = Input { cursor: target.center(), ..Input::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            assert_eq!(panel.draw(&mut ui, &layout, &sheet), None);
            assert!(
                ui.top.quads.iter().any(|q| matches!(q.tex, Tex::White)),
                "expected tooltip box when hovering value widget {path}"
            );
        }
        // Hidden rating box (rating_row = Some(false)) must NOT emit a phantom tooltip.
        let hidden = layout.widget("LeftSkillStats/Rating/AttackRatingStat").unwrap();
        let target = Rect::new(origin[0] + hidden.rect.x * s, origin[1] + hidden.rect.y * s, hidden.rect.w * s, hidden.rect.h * s);
        let input = Input { cursor: target.center(), ..Input::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        assert_eq!(panel.draw(&mut ui, &layout, &sheet), None);
        assert!(
            ui.top.quads.iter().all(|q| !matches!(q.tex, Tex::White)),
            "hidden AttackRatingStat should not emit a tooltip"
        );
    }

    /// In retail, a blue (item-raised) attribute value shows "Base Value: N" and
    /// an unraised one keeps the installed description.
    #[test]
    fn installed_raised_attribute_value_shows_base_value_tooltip() {
        use crate::assets::GameReader;
        use crate::draw::Tex;
        use crate::text::Fonts;
        use crate::ui::{Input, UiState};

        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let layout = CharacterPanelLayout::load(&assets).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut panel = CharacterPanel::default();
        panel.set_open(true);
        let raised = CharacterSheet {
            attributes: [Some(156), Some(75), Some(393), Some(35)],
            attribute_totals: [Some(156), Some(75), Some(413), Some(35)],
            ..Default::default()
        };
        let plain = CharacterSheet { attribute_totals: [Some(156), Some(75), Some(393), Some(35)], ..raised.clone() };
        let s = 1080. / 2160. * layout.panel_scale;
        let mut state = UiState::default();
        let origin = {
            let input = Input::default();
            let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            CharacterPanel::origin(&ui, &layout)
        };
        let w = layout.widget("VitalityStat").unwrap();
        let target = Rect::new(origin[0] + w.rect.x * s, origin[1] + w.rect.y * s, w.rect.w * s, w.rect.h * s);
        let input = Input { cursor: target.center(), ..Input::default() };
        let fields = layout.widget("VitalityTitle/Tooltip").map_or(Value::Null, |t| t.fields.clone());
        let mut box_w = |sheet: &CharacterSheet| {
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            assert_eq!(panel.draw(&mut ui, &layout, sheet), None);
            ui.top.quads.iter().find(|q| matches!(q.tex, Tex::White)).map(|q| q.dst[2]).expect("a tooltip box")
        };
        let raised_w = box_w(&raised);
        let plain_w = box_w(&plain);
        let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
        let style = crate::options::tip_style(&ui, &fields);
        let text = format_string(&assets.text("@TooltipBaseValue"), &["393".into()]);
        assert_eq!(text, "Base Value: 393");
        let [pl, _, pr, _] = style.padding.map(|p| ui.px(p));
        let expected = ui.text_width(&text, &style.font) + pl + pr;
        assert!((raised_w - expected).abs() < 0.5, "raised box {raised_w} fits {text:?} ({expected})");
        assert!((plain_w - expected).abs() > 1., "an unraised value keeps the description ({plain_w})");
    }

    fn sheet_with_computed_tips() -> CharacterSheet<'static> {
        CharacterSheet {
            attributes: [Some(100); 4],
            attribute_totals: [Some(100); 4],
            life: [Some(900), Some(900)],
            mana: [Some(300), Some(300)],
            stamina: [Some(200), Some(200)],
            defense: Some(500),
            resistances: [Some(75); 4],
            left: SkillStats { skill: Some("Attack"), rating: Measured::One(1234), ..Default::default() },
            right: SkillStats { skill: Some("Attack"), rating: Measured::One(1234), ..Default::default() },
            tooltips: CharacterSheetTooltips {
                left_attack_rating: Some("left rating tip"),
                right_attack_rating: Some("right rating tip"),
                defense: Some("defense tip"),
                fire_resist: Some("fire tip"),
                cold_resist: Some("cold tip"),
                lightning_resist: Some("lightning tip"),
                poison_resist: Some("poison tip"),
                base_max_life: Some(800),
                base_max_mana: Some(250),
                base_max_stamina: Some(150),
            },
            ..Default::default()
        }
    }

    #[test]
    fn computed_value_tips_by_box() {
        let sheet = sheet_with_computed_tips();
        let tip = |path| computed_value_tip(path, &sheet, None);
        assert_eq!(tip("LeftSkillStats/Rating/AttackRatingStat").as_deref(), Some("left rating tip"));
        assert_eq!(tip("RightSkillStats/Rating/AttackRatingStatBottom").as_deref(), Some("right rating tip"));
        assert_eq!(tip("ArmorClass").as_deref(), Some("defense tip"));
        assert_eq!(tip("PoisonText").as_deref(), Some("poison tip"));
        assert_eq!(tip("MaxHP").as_deref(), Some("Base Value: 800"));
        assert_eq!(tip("MaxMana").as_deref(), Some("Base Value: 250"));
        assert_eq!(tip("MaxStamina").as_deref(), Some("Base Value: 150"));
        assert_eq!(tip("CurrentHP"), None);
        assert_eq!(tip("StrengthStat"), None, "an unraised attribute");
        assert_eq!(computed_value_tip("ArmorClass", &CharacterSheet::default(), None), None);
    }

    #[test]
    fn installed_value_boxes_show_computed_tooltips() {
        use crate::assets::GameReader;
        use crate::draw::Tex;
        use crate::text::Fonts;
        use crate::ui::{Input, UiState};

        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let layout = CharacterPanelLayout::load(&assets).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut panel = CharacterPanel::default();
        panel.set_open(true);
        let sheet = sheet_with_computed_tips();
        let s = 1080. / 2160. * layout.panel_scale;
        let mut state = UiState::default();
        let origin = {
            let input = Input::default();
            let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            CharacterPanel::origin(&ui, &layout)
        };
        for path in [
            "LeftSkillStats/Rating/AttackRatingStat", "RightSkillStats/Rating/AttackRatingStat", "ArmorClass",
            "FireText", "ColdText", "LightningText", "PoisonText", "MaxHP", "MaxMana", "MaxStamina",
        ] {
            let w = layout.widget(path).unwrap_or_else(|| panic!("missing {path}"));
            let target = Rect::new(origin[0] + w.rect.x * s, origin[1] + w.rect.y * s, w.rect.w * s, w.rect.h * s);
            let input = Input { cursor: target.center(), ..Input::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1920, 1080);
            assert_eq!(panel.draw(&mut ui, &layout, &sheet), None);
            let text = computed_value_tip(path, &sheet, Some(&assets.text("@TooltipBaseValue"))).expect("a tip");
            let fields = value_box_tooltip_target(path).and_then(|(p, _)| layout.widget(p)).map_or(Value::Null, |t| t.fields.clone());
            let style = crate::options::tip_style(&ui, &fields);
            let [pl, _, pr, _] = style.padding.map(|p| ui.px(p));
            let expected = text.split('\n').map(|l| ui.text_width(l, &style.font)).fold(0f32, f32::max) + pl + pr;
            let widths: Vec<f32> = ui.top.quads.iter().filter(|q| matches!(q.tex, Tex::White)).map(|q| q.dst[2]).collect();
            assert_eq!(widths.len(), 1, "one tooltip box on {path}");
            assert!((widths[0] - expected).abs() < 0.5, "{path}: box {} fits {text:?} ({expected})", widths[0]);
        }
    }

    #[test]
    fn resistance_color_coding_gold_red_white_and_caps() {
        let mut l = layout();
        let gold = [0.78, 0.70, 0.47, 1.0];
        let red = [1.0, 0.30, 0.30, 1.0];
        l.resistance_gold_color = Some(gold);
        l.resistance_red_color = Some(red);
        let t = sample_text;
        let sheet = CharacterSheet {
            // Fire: negative (-40%), Cold: below raised cap (75% vs 80% cap -> White),
            // Lightning: at raised cap (80% vs 80% cap -> Gold), Poison: capped at 95% -> Gold.
            resistances: [Some(-40), Some(75), Some(80), Some(95)],
            resistance_caps: [Some(75), Some(80), Some(80), Some(95)],
            ..Default::default()
        };
        assert_eq!(content("FireText", &sheet, &l, &t), Content::Text("-40%".into(), Some(red)));
        assert_eq!(content("ColdText", &sheet, &l, &t), Content::Text("75%".into(), None), "75% below 80% cap stays white");
        assert_eq!(content("LightningText", &sheet, &l, &t), Content::Text("80%".into(), Some(gold)), "80% at 80% cap turns gold");
        assert_eq!(content("PoisonText", &sheet, &l, &t), Content::Text("95%".into(), Some(gold)), "95% at 95% cap turns gold");
    }

    #[test]
    fn physical_and_magic_rows_fill_only_the_box_of_their_colour() {
        let l = layout();
        let boxes = |name: &str, sheet: &CharacterSheet<'_>| {
            ["", "Capped", "Negative"].map(|tone| content(&format!("Ext{name}Text{tone}"), sheet, &l, &sample_text))
        };
        let text = |t: &str| Content::Text(t.into(), None);
        assert_eq!([damage_box("PhysicalTextCapped"), damage_box("xMagicText"), damage_box("FireText"), damage_box("MagicTextX")], [Some((true, "Capped")), Some((false, "")), None, None]);
        // Physical: stat 36 held to 50; Magic: stat 37 held to min(95, 75 + stat 38).
        let sheet = |damage_resists| CharacterSheet { damage_resists, ..Default::default() };
        assert_eq!(boxes("Physical", &sheet([Some(20), Some(0), Some(0)])), [text("20%"), Content::Hidden, Content::Hidden]);
        assert_eq!(boxes("Physical", &sheet([Some(80), Some(0), Some(0)])), [Content::Hidden, text("50%"), Content::Hidden]);
        assert_eq!(boxes("Physical", &sheet([Some(-30), Some(0), Some(0)])), [Content::Hidden, Content::Hidden, text("-30%")]);
        assert_eq!(boxes("Magic", &sheet([Some(0), Some(60), Some(10)])), [text("60%"), Content::Hidden, Content::Hidden]);
        assert_eq!(boxes("Magic", &sheet([Some(0), Some(90), Some(10)])), [Content::Hidden, text("85%"), Content::Hidden]);
        assert_eq!(boxes("Magic", &sheet([Some(0), Some(-250), Some(0)])), [Content::Hidden, Content::Hidden, text("-100%")]);
        // An incomplete total keeps the blank value in the neutral box only.
        assert_eq!(boxes("Magic", &sheet([Some(0), Some(60), None])), [text("?"), Content::Hidden, Content::Hidden]);
        assert_eq!(boxes("Physical", &CharacterSheet::default()), [text("?"), Content::Hidden, Content::Hidden]);
    }

    #[test]
    fn a_literal_multiline_label_fits_one_line_or_shrinks_into_its_box() {
        use crate::{assets::GameReader, text::Fonts, ui::{Input, UiState}};
        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let input = Input::default();
        let ui = Ui::new(&assets, &mut fonts, &input, &mut state, 1600, 900);
        let style = Style::new(crate::assets::Face::Formal, 20., crate::style::WHITE);
        let one_line = ui.text_width("Fire Resist", &style);
        let roomy = Rect::new(0., 0., one_line + 4., ui.line_h(&style) + 2.);
        let (shown, kept) = fit_literal(&ui, "Fire\nResist", style, 1., roomy);
        assert_eq!((shown.as_str(), kept.size), ("Fire Resist", style.size), "a label that fits on one line becomes one line");
        let narrow = Rect::new(0., 0., ui.text_width("Resist", &style) * 0.7, ui.line_h(&style) * 1.3);
        let (shown, fitted) = fit_literal(&ui, "Fire\nResist", style, 1., narrow);
        assert_eq!(shown, "Fire\nResist");
        assert!(fitted.size < style.size, "the stack shrinks until both lines fit");
        let widest = ui.text_width("Resist", &fitted);
        assert!(widest <= narrow.w + 0.01, "width {widest} fits {}", narrow.w);
        assert!(ui.line_h(&fitted) * 2. <= narrow.h + 0.01, "height fits {}", narrow.h);
        let (_, same) = fit_literal(&ui, "Fire\nResist", style, 1., Rect::new(0., 0., 0., 0.));
        assert_eq!(same.size, style.size, "an empty box is left alone");
    }

    #[test]
    fn installed_value_box_tooltip_targets_match_layout_widgets() {
        use crate::assets::GameReader;

        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let layout = CharacterPanelLayout::load(&assets).unwrap();
        for box_path in [
            "StrengthStat",
            "DexStat",
            "VitalityStat",
            "EnergyStat",
            "ArmorClass",
            "CurrentStamina",
            "MaxStamina",
            "CurrentHP",
            "MaxHP",
            "CurrentMana",
            "MaxMana",
            "FireText",
            "ColdText",
            "LightningText",
            "PoisonText",
            "LeftSkillStats/Damage/AttackDamageStat",
            "LeftSkillStats/Rating/AttackRatingStat",
            "RightSkillStats/Damage/AttackDamageStat",
            "RightSkillStats/Rating/AttackRatingStat",
        ] {
            let (sibling_path, fallback_key) = value_box_tooltip_target(box_path)
                .unwrap_or_else(|| panic!("missing tooltip mapping for {box_path}"));
            let widget = layout
                .widget(sibling_path)
                .unwrap_or_else(|| panic!("value box {box_path} references missing widget {sibling_path}"));
            assert_eq!(widget.kind, "FocusableWidget", "{sibling_path}");
            assert_eq!(widget.str("tooltipString"), Some(fallback_key), "{sibling_path}");
        }
    }

    #[test]
    fn installed_classic_character_sheet_loads_grid_background_hit_tests_and_tooltips() {
        use crate::assets::GameReader;
        use crate::draw::Tex;
        use crate::text::Fonts;
        use crate::ui::{Input, UiState};

        d2r_assets::gamefiles::require();
        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let pillarbox = Rect::new(240., 0., 1440., 1080.);
        let classic = UiMode::classic(pillarbox, UiMode::CLASSIC_REF_SIZE);
        let layout = CharacterPanelLayout::load_for(&assets, classic).expect("classic characterstatspanel.json");
        assert!(layout.classic);
        assert_eq!(layout.anchor, [0.5, 0.5]);
        assert_eq!(layout.rect, LRect { x: -320., y: -240., w: 320., h: 432. });
        assert!(layout.missing_value_boxes().is_empty(), "missing: {:?}", layout.missing_value_boxes());
        match layout.background.as_ref() {
            Some(PanelBackground::Grid(grid)) => {
                assert_eq!(grid.at, [0., 0.]);
                assert_eq!((grid.start_frame, grid.frames, grid.rows), (0, 4, 2));
                assert_eq!(crate::assets::dc6_path(&grid.sheet), "data/global/ui/panel/invchar6.dc6");
            }
            other => panic!("expected 4-tile GridImageWidget background, got {other:?}"),
        }
        assert_eq!(layout.widget("StrengthTitle").unwrap().style.unwrap().size, 6.0);
        assert_eq!(layout.widget("StrengthStat").unwrap().style.unwrap().size, 8.5);
        assert_eq!(layout.widget("LevelTitle").unwrap().style.unwrap().v, VAlign::Top);
        assert_eq!(
            layout.widget("CloseButton").unwrap().frames_for(4),
            Frames { normal: 10, pressed: 11, disabled: 10, hovered: 10 }
        );

        let sheet = CharacterSheet {
            name: Some("Paladin"),
            class_name: Some("Paladin"),
            level: Some(42),
            experience: Some(1_234_567),
            level_bounds: Some([1_000_000, 1_500_000]),
            attributes: [Some(75), Some(50), Some(110), Some(20)],
            attribute_totals: [Some(75), Some(65), Some(110), Some(20)],
            stat_points: Some(5),
            defense: Some(412),
            stamina: [Some(280), Some(280)],
            life: [Some(510), Some(510)],
            mana: [Some(195), Some(195)],
            resistances: [Some(75), Some(40), Some(-10), Some(0)],
            resistance_caps: [Some(75); 4],
            left: SkillStats { skill: Some("Zeal"), damage: Measured::One([45, 92]), rating: Measured::One(1250), ..Default::default() },
            right: SkillStats { skill: Some("Smite"), damage: Measured::One([30, 50]), rating_row: Some(false), ..Default::default() },
            ..Default::default()
        };
        let t = |key: &str| assets.text(key);
        assert_eq!(content("ClassInfo", &sheet, &layout, &t), Content::Text("Paladin".into(), None));
        assert_eq!(content("Level", &sheet, &layout, &t), Content::Text("42".into(), None));
        assert_eq!(content("CurrentXP", &sheet, &layout, &t), Content::Text("1,234,567".into(), None));
        assert_eq!(content("NextLevelXP", &sheet, &layout, &t), Content::Text("1,500,000".into(), None));
        assert_eq!(content("LevelUpInfo/UnusedPoints", &sheet, &layout, &t), Content::Text("5".into(), None));

        let mut fonts = Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let mut panel = CharacterPanel { open: true, ..Default::default() };
        let idle = Input::default();
        let mut ui = Ui::new(&assets, &mut fonts, &idle, &mut state, 1920, 1080).with_mode(classic);
        assert_eq!(panel.draw(&mut ui, &layout, &sheet), None);
        let bounds = CharacterPanel::bounds(&ui, &layout);
        assert!((bounds.x - (240. + 80. * 1.8)).abs() < 0.01 && (bounds.w - 320. * 1.8).abs() < 0.01 && (bounds.h - 432. * 1.8).abs() < 0.01);
        let bg_quads = ui
            .list
            .quads
            .iter()
            .filter(|q| matches!(&q.tex, Tex::Sheet(s) if s.name.ends_with("invchar6.dc6")))
            .count();
        assert_eq!(bg_quads, 4, "classic background draws all 4 DC6 tiles");

        let transform = CharacterPanel::transform(&ui, &layout);
        let str_btn = layout.widget("LevelUpInfo/StrengthPointButton").unwrap();
        let btn_pt = transform.point([str_btn.rect.x + 4., str_btn.rect.y + 4.]);
        let click = |cursor: [f32; 2], allow: bool, sheet_ref: &CharacterSheet<'_>, p: &mut CharacterPanel, f: &mut Fonts| {
            let mut st = UiState::default();
            let press = Input { cursor, pressed: true, down: true, ..Default::default() };
            let mut u = Ui::new(&assets, f, &press, &mut st, 1920, 1080).with_mode(classic);
            assert_eq!(p.draw_with_stat_spending(&mut u, &layout, sheet_ref, |_| allow), None);
            let release = Input { cursor, released: true, ..Default::default() };
            let mut u = Ui::new(&assets, f, &release, &mut st, 1920, 1080).with_mode(classic);
            p.draw_with_stat_spending(&mut u, &layout, sheet_ref, |_| allow)
        };
        assert_eq!(click(btn_pt, false, &sheet, &mut panel, &mut fonts), None);
        assert_eq!(click(btn_pt, true, &sheet, &mut panel, &mut fonts), Some(PanelAction::SpendStatPoint(Attribute::Strength)));
        let spent = CharacterSheet { stat_points: Some(0), ..sheet };
        assert_eq!(click(btn_pt, true, &spent, &mut panel, &mut fonts), None, "stat spend hidden at zero unspent points");

        let dex_box = transform.rect(layout.widget("DexStat").unwrap().rect);
        let hover = Input { cursor: dex_box.center(), ..Default::default() };
        let mut tip_state = UiState::default();
        let mut tip_ui = Ui::new(&assets, &mut fonts, &hover, &mut tip_state, 1920, 1080).with_mode(classic);
        assert_eq!(panel.draw(&mut tip_ui, &layout, &sheet), None);
        let tip_box = tip_ui.top.quads.iter().find(|q| matches!(q.tex, Tex::White)).expect("classic raised-attribute tooltip");
        assert!(tip_box.dst[3] < 60., "classic tooltip height {} stays scaled to classic proportions", tip_box.dst[3]);

        let close = layout.widget("CloseButton").unwrap();
        let close_pt = transform.point([close.rect.x + 8., close.rect.y + 8.]);
        assert_eq!(click(close_pt, true, &sheet, &mut panel, &mut fonts), Some(PanelAction::Close));
        assert!(!panel.is_open());
    }

    #[test]
    fn classic_synthetic_stat_book_layout_renders_head_4tile_body_variable_tabs_six_resists_and_controls() {
        use crate::assets::{GameReader, Sheet};
        use crate::dc6_sheet::{BgrPalette, decode_dc6_sheet, encode_dc6_for_test};
        use crate::draw::Tex;
        use crate::text::Fonts;
        use crate::ui::{Input, UiState};

        d2r_assets::gamefiles::require();
        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let classic = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);
        let mut pal_bytes = vec![0u8; 768];
        pal_bytes[3..6].copy_from_slice(&[200, 180, 160]);
        let pal = BgrPalette::parse(&pal_bytes).unwrap();
        let make_dc6 = |name: &str, specs: &[(u32, u32)]| -> Sheet {
            let bufs: Vec<Vec<u8>> = specs.iter().map(|&(w, h)| vec![1u8; (w * h) as usize]).collect();
            let frames: Vec<(u32, u32, &[u8])> = specs.iter().zip(&bufs).map(|(&(w, h), b)| (w, h, b.as_slice())).collect();
            decode_dc6_sheet(name, &encode_dc6_for_test(&frames), &pal).unwrap()
        };

        let tab_widths: [u32; 8] = [45, 37, 45, 37, 36, 44, 40, 36];
        let tabs_frames: Vec<(u32, u32)> = tab_widths.iter().flat_map(|&w| [(w, 18), (w, 18)]).collect();
        let sel_frames: Vec<(u32, u32)> = tab_widths.iter().map(|&w| (w, 18)).collect();
        assets.insert_sheet_for(classic, "PANEL\\StatBook\\Head", make_dc6("head", &[(256, 33), (64, 33)]));
        assets.insert_sheet_for(classic, "PANEL\\StatBook\\Body", make_dc6("body", &[(256, 256), (64, 256)]));
        assets.insert_sheet_for(classic, "PANEL\\StatBook\\BodyLow", make_dc6("bodylow", &[(256, 107), (64, 107)]));
        assets.insert_sheet_for(classic, "PANEL\\StatBook\\Tabs", make_dc6("tabs", &tabs_frames));
        assets.insert_sheet_for(classic, "PANEL\\StatBook\\TabsSelected", make_dc6("tabssel", &sel_frames));
        assets.insert_sheet_for(classic, "PANEL\\StatBook\\TabsToggle", make_dc6("toggle", &[(14, 14), (14, 14)]));
        assets.insert_sheet_for(classic, "PANEL\\StatBook\\Advanced", make_dc6("adv", &[(23, 26), (23, 26)]));

        let mut tab_children = Vec::new();
        let mut x = 0i32;
        for (i, &w) in tab_widths.iter().enumerate() {
            tab_children.push(json!({
                "type": "ButtonWidget", "name": format!("SbTab{i}"),
                "fields": {"rect": {"x": x, "y": 0}, "filename": "PANEL\\StatBook\\Tabs", "normalFrame": 2 * i, "hoveredFrame": 2 * i, "pressedFrame": 2 * i + 1, "disabledFrame": 2 * i, "tooltipString": format!("Tab {i}"), "visible": true}
            }));
            tab_children.push(json!({
                "type": "ImageWidget", "name": format!("SbTab{i}Selected"),
                "fields": {"rect": {"x": x, "y": 0}, "filename": "PANEL\\StatBook\\TabsSelected", "frame": i, "visible": i == 0}
            }));
            tab_children.push(json!({
                "type": "Widget", "name": format!("SbTab{i}SelectedLabel"),
                "fields": {"rect": {"x": x, "y": 0}, "visible": i == 0}
            }));
            x += w as i32;
        }
        let tree = json!({
            "type": "CharacterStatsPanel",
            "fields": {"rect": {"x": -320, "y": -240, "width": 320, "height": 432}, "anchor": "$LeftPanelAnchor"},
            "children": [
                {"type": "ClickCatcherWidget", "fields": {"rect": {"width": 320, "height": 432}}},
                {"type": "GridImageWidget", "name": "background", "fields": {"filename": "$CharacterStatsBackground", "frames": 4, "rows": 2}},
                {"type": "Widget", "name": "SbHead", "fields": {"rect": {"x": 0, "y": 0}}, "children": [
                    {"type": "ImageWidget", "name": "SbHead0", "fields": {"rect": {"x": 0, "y": 0}, "filename": "PANEL\\StatBook\\Head", "frame": 0}},
                    {"type": "ImageWidget", "name": "SbHead1", "fields": {"rect": {"x": 256, "y": 0}, "filename": "PANEL\\StatBook\\Head", "frame": 1}}
                ]},
                {"type": "TextBoxWidget", "name": "CharacterName", "fields": {"rect": {"x": 10, "y": 16, "width": 171, "height": 14}, "fontType": "8pt"}},
                {"type": "TextBoxWidget", "name": "ClassInfo", "fields": {"rect": {"x": 194, "y": 16, "width": 98, "height": 14}, "fontType": "8pt"}},
                {"type": "TextBoxWidget", "name": "StrengthStat", "fields": {"rect": {"x": 75, "y": 83, "width": 40, "height": 19}, "fontType": "16pt"}},
                {"type": "TextBoxWidget", "name": "ExtMagicText", "fields": {"rect": {"x": 81, "y": 378, "width": 42, "height": 19}, "fontType": "16pt"}},
                {"type": "TextBoxWidget", "name": "ExtMagicTextCapped", "fields": {"rect": {"x": 81, "y": 378, "width": 42, "height": 19}, "fontType": "16pt"}},
                {"type": "TextBoxWidget", "name": "ExtPhysicalText", "fields": {"rect": {"x": 81, "y": 402, "width": 42, "height": 19}, "fontType": "16pt"}},
                {"type": "TextBoxWidget", "name": "ExtPhysicalTextCapped", "fields": {"rect": {"x": 81, "y": 402, "width": 42, "height": 19}, "fontType": "16pt"}},
                {"type": "Widget", "name": "StatBookTabs", "fields": {"rect": {"x": 0, "y": 0}}, "children": tab_children},
                {"type": "Widget", "name": "SbPageBody", "fields": {"rect": {"x": 0, "y": 69}, "visible": false}, "children": [
                    {"type": "ImageWidget", "name": "SbPageBody0", "fields": {"rect": {"x": 0, "y": 0}, "filename": "PANEL\\StatBook\\Body", "frame": 0, "visible": false}},
                    {"type": "ImageWidget", "name": "SbPageBody1", "fields": {"rect": {"x": 256, "y": 0}, "filename": "PANEL\\StatBook\\Body", "frame": 1, "visible": false}},
                    {"type": "ImageWidget", "name": "SbPageBody2", "fields": {"rect": {"x": 0, "y": 256}, "filename": "PANEL\\StatBook\\BodyLow", "frame": 0, "visible": false}},
                    {"type": "ImageWidget", "name": "SbPageBody3", "fields": {"rect": {"x": 256, "y": 256}, "filename": "PANEL\\StatBook\\BodyLow", "frame": 1, "visible": false}}
                ]},
                {"type": "ButtonWidget", "name": "SbTabsToggle", "fields": {"rect": {"x": 296, "y": 19}, "filename": "PANEL\\StatBook\\TabsToggle", "normalFrame": 0, "hoveredFrame": 0, "pressedFrame": 1, "disabledFrame": 0, "tooltipString": "Tabs: Top / Side", "visible": false}},
                {"type": "ButtonWidget", "name": "SbAdvanced", "fields": {"rect": {"x": 142, "y": 340}, "filename": "PANEL\\StatBook\\Advanced", "normalFrame": 0, "hoveredFrame": 0, "pressedFrame": 1, "disabledFrame": 0, "tooltipString": "Advanced Stats"}},
                {"type": "ButtonWidget", "name": "CloseButton", "fields": {"rect": {"x": 128, "y": 388}, "filename": "PANEL\\buysellbtn", "normalFrame": 10, "pressedFrame": 11, "onClickMessage": "CharacterStatsPanelMessage:Close"}}
            ]
        });

        let layout = CharacterPanelLayout::from_tree_for(&tree, assets.profile_for(classic), classic).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let idle = Input::default();
        let ui = Ui::new(&assets, &mut fonts, &idle, &mut state, 1920, 1080).with_mode(classic);
        let art = CharacterPanel::book_art(&ui, &layout).expect("classic book art");
        let s = classic.scale();
        assert_eq!(art.tabs.len(), 8);
        for (i, &w) in tab_widths.iter().enumerate() {
            assert!((art.tabs[i].w - w as f32 * s).abs() < 0.01, "tab {i} width");
            assert!((art.tabs[i].h - 18. * s).abs() < 0.01, "tab {i} height");
        }
        assert!((art.body.w - 320. * s).abs() < 0.01 && (art.body.h - 363. * s).abs() < 0.01, "4-tile body: {:?}", art.body);
        let adv_rect = CharacterPanel::advanced_button_rect(&ui, &layout).expect("SbAdvanced rect");
        let toggle_rect = CharacterPanel::tabs_toggle_rect(&ui, &layout).expect("SbTabsToggle rect");
        assert!((adv_rect.w - 23. * s).abs() < 0.01 && (adv_rect.h - 26. * s).abs() < 0.01);
        assert!((toggle_rect.w - 14. * s).abs() < 0.01 && (toggle_rect.h - 14. * s).abs() < 0.01);

        let sheet = CharacterSheet { damage_resists: [Some(60), Some(35), Some(0)], ..Default::default() };
        let t = |key: &str| assets.text(key);
        assert_eq!(content("ExtPhysicalTextCapped", &sheet, &layout, &t), Content::Text("50%".into(), None));
        assert_eq!(content("ExtMagicText", &sheet, &layout, &t), Content::Text("35%".into(), None));

        let mut panel = CharacterPanel { open: true, ..Default::default() };
        panel.set_book_chrome(Some(BookChrome { selected_tab: 0, page_body: false, side_mode: false }));
        let press = Input { cursor: adv_rect.center(), pressed: true, down: true, ..Default::default() };
        let mut u = Ui::new(&assets, &mut fonts, &press, &mut state, 1920, 1080).with_mode(classic);
        assert_eq!(panel.draw(&mut u, &layout, &sheet), None);
        let release = Input { cursor: adv_rect.center(), released: true, ..Default::default() };
        let mut u = Ui::new(&assets, &mut fonts, &release, &mut state, 1920, 1080).with_mode(classic);
        assert_eq!(panel.draw(&mut u, &layout, &sheet), Some(PanelAction::ToggleAdvancedStats));

        panel.set_book_chrome(Some(BookChrome { selected_tab: 1, page_body: true, side_mode: false }));
        let mut u = Ui::new(&assets, &mut fonts, &idle, &mut state, 1920, 1080).with_mode(classic);
        assert_eq!(panel.draw(&mut u, &layout, &sheet), None);
        let count_sheet = |suffix: &str| {
            u.list.quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(sh) if sh.name == suffix)).count()
        };
        assert_eq!(count_sheet("head"), 2, "2-tile SbHead drawn");
        assert_eq!(count_sheet("body"), 2, "upper 2 stone body tiles drawn");
        assert_eq!(count_sheet("bodylow"), 2, "lower 2 stone body tiles drawn");
        assert_eq!(count_sheet("tabssel"), 1, "only selected tab overlay drawn");
        assert_eq!(count_sheet("toggle"), 1, "SbTabsToggle shown on book page");
        assert_eq!(count_sheet("adv"), 0, "SbAdvanced hidden on book page");
    }

    #[test]
    fn classic_header_name_and_class_clear_top_gold_border_with_and_without_stat_book_head() {
        use crate::assets::GameReader;
        use crate::draw::Tex;
        use crate::text::Fonts;
        use crate::ui::{Input, UiState};

        let assets = Assets::load(Box::new(GameReader::new().expect("installed game files"))).unwrap();
        let classic = UiMode::classic(Rect::new(200., 0., 1200., 900.), UiMode::CLASSIC_REF_SIZE);
        let scale = classic.scale();

        let vanilla = CharacterPanelLayout::load_for(&assets, classic).unwrap();
        let v_name = vanilla.widget("CharacterName").unwrap().rect;
        assert_eq!(classic_text_rect(&vanilla, "CharacterName", v_name).y, 10.0);
        assert_eq!(classic_text_rect(&vanilla, "StrengthStat", LRect { x: 75., y: 83., w: 40., h: 19. }).y, 83.0);

        let hd = CharacterPanelLayout::load(&assets).unwrap();
        let hd_name = hd.widget("CharacterName").unwrap().rect;
        assert_eq!(classic_text_rect(&hd, "CharacterName", hd_name), hd_name);

        let tree = json!({
            "type": "CharacterStatsPanel",
            "fields": {"rect": {"x": -320, "y": -240, "width": 320, "height": 432}, "anchor": "$LeftPanelAnchor"},
            "children": [
                {"type": "Widget", "name": "SbHead", "fields": {"rect": {"x": 0, "y": 0}}},
                {"type": "TextBoxWidget", "name": "CharacterName", "fields": {
                    "rect": {"x": 10, "y": 16, "width": 171, "height": 14},
                    "style": {"alignment": {"h": "center", "v": "center"}},
                    "fontType": "8pt"
                }},
                {"type": "TextBoxWidget", "name": "ClassInfo", "fields": {
                    "rect": {"x": 194, "y": 16, "width": 98, "height": 14},
                    "style": {"alignment": {"h": "center", "v": "center"}},
                    "fontType": "8pt"
                }}
            ]
        });
        let sb = CharacterPanelLayout::from_tree_for(&tree, assets.profile_for(classic), classic).unwrap();
        let sb_name = sb.widget("CharacterName").unwrap().rect;
        let sb_class = sb.widget("ClassInfo").unwrap().rect;
        assert_eq!(classic_text_rect(&sb, "CharacterName", sb_name).y, 19.0);
        assert_eq!(classic_text_rect(&sb, "ClassInfo", sb_class).y, 19.0);
        assert_eq!(classic_text_rect(&sb, "CharacterName", LRect { y: 21.0, ..sb_name }).y, 21.0);

        let mut fonts = Fonts::new(&assets).unwrap();
        let mut state = UiState::default();
        let idle = Input::default();
        let mut panel = CharacterPanel { open: true, ..Default::default() };
        let sheet = CharacterSheet { name: Some("Hero"), class_name: Some("Sorceress"), ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &idle, &mut state, 1600, 900).with_mode(classic);
        assert_eq!(panel.draw(&mut ui, &sb, &sheet), None);
        let origin = CharacterPanel::origin(&ui, &sb);
        for (path, rect) in [("CharacterName", sb_name), ("ClassInfo", sb_class)] {
            let x0 = origin[0] + rect.x * scale;
            let x1 = x0 + rect.w * scale;
            let glyphs: Vec<[f32; 4]> = ui
                .list
                .quads
                .iter()
                .filter(|q| matches!(q.tex, Tex::Glyphs) && q.dst[0] >= x0 - 1. && q.dst[0] + q.dst[2] <= x1 + 1.)
                .map(|q| q.dst)
                .collect();
            assert!(!glyphs.is_empty(), "{path} must draw glyphs");
            let min_y_classic = glyphs.iter().map(|d| (d[1] - origin[1]) / scale).fold(f32::INFINITY, f32::min);
            let max_y_classic = glyphs.iter().map(|d| (d[1] + d[3] - origin[1]) / scale).fold(f32::NEG_INFINITY, f32::max);
            assert!(
                min_y_classic >= 21.5 && max_y_classic <= 31.0,
                "{path} glyphs [{min_y_classic:.2}..{max_y_classic:.2}] must sit inside header interior [21..31] below y=20 gold border"
            );
        }
    }
}
