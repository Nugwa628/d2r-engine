//! The original lower HUD (keyboard and mouse): the installed `hudpanelhd.json` widgets drawn with their own
//! sprites at native size (layout units x `Ui::scale`, output height / 2160).
//!
//! SOURCE (installed `data/global/ui/layouts/hudpanelhd.json`, read through [`crate::assets::Assets::layout`]):
//! - `HUDPanel` anchor (0.5, 1), rect origin (-1454, -412), 2952 x 764. Every child rect is relative to that origin.
//! - Children in file order, which is the draw order here: `HealthBall`, `ManaBall` (AttributeBallWidget with
//!   `BallImage` and `EdgeImage`), `Overlay` (`PANEL/HUD_02/front_panel`), `ExpBar`, `MiniMenu` (seven
//!   MiniMenuButtonWidget), `RunButton`, `StaminaBar`, `LeftSkillButton`, `RightSkillButton`, `BeltPopupArrow`,
//!   `Belt`, `StatUp`, `SkillUp`, `QuestAlert`.
//! - Frame numbers: RunButton `inactive*` 0 / 1 / 2 and `active*` 3 / 4 / 5 (normal, pressed, hovered); mini menu
//!   `hoveredFrame` 2 and `statusUpdate*` 3 / 4 / 5; level-up buttons `hoveredFrame` 3, `disabledFrame` 2.
//! - Texts: strings `panelhealth` "Life: %d / %d", `panelmana` "Mana: %d / %d" (ui.json), the level-up `labels`
//!   (`@strlvlup`, `@strnewskl`, `@CfgQuestLog`), styles from the widgets and the HD profile.
//! - Bar tooltips: `panelstamina`, `TooltipHUDExperienceBar` and the bars' authored `hitMargin` fields.
//! - items, `PANEL/HUD_02/stamina_bar` (installed sprite, 3 frames of 433 x 17, read locally): frame 0 is the
//!   yellow bar (mean colour 237, 180, 72), frame 1 red (255, 89, 58), frame 2 blue (121, 113, 188). The
//!   `StaminaBarWidget` fields name no colour or frame (`rect`, `filename`, `hitMargin` and the two smoothing
//!   times), so the choice of frame is the client's. In retail the bar is reported to turn blue while a stamina
//!   potion lasts, so [`STAMINA_POTION_FRAME`] is drawn then (`LowerHud::stamina_potion`). The red frame's rule
//!   is UNRESOLVED (HYPOTHESIS: low stamina) and it is not drawn.
//! - The retail globe painter uses the source sheets directly for ordinary life. Poison applies its HSV vector
//!   to both life draws. Mana uses each child's own HSV vector. HSV follows sampling and ignores the fourth component.
//! - Potion preview (`potionPreviewTransparency`, 0.35 on `HealthBall` and 0.5 on `ManaBall`): when a pending target
//!   fill exceeds the current liquid level, `BallImage` is first drawn cropped to the upper band above the liquid
//!   surface using the globe's `potionPreviewTransparency` opacity and the same HSV transform, before the solid liquid
//!   and `EdgeImage` rim.
//!
//! HYPOTHESIS (each needs a retail capture):
//! - Globe fill: the `BallImage` frame is cut from the top so that `fraction x height` rows stay, with at least
//!   `minLiquidHeight` rows while the value is above zero. `EdgeImage` (scale 2) is centred on the liquid surface,
//!   moved by its rect y. The retail width frame mirrors about half fill. Frame 0 is transparent at both poles.
//! - Globe text: shown while the cursor is over the globe or when the caller asks for it always.
//! - Experience and stamina bars: the bar sprite cut from the right to `fraction x width`.
//! - Mini menu frames 0 / 1 / 2 = normal / pressed / hovered (the `statusUpdate*` trio has the same order).
//! - Level-up buttons: frame 0 normal, 1 pressed; label `labels[0]` centred above the button.
//! - Belt: the bottom row only; cell i at `cellOffsetInRow + i x (cellSize + cellPadding)`, the item at
//!   `itemOffsetInCell`, its hotkey label at the `HotkeyLabelTemplate` rect inside the cell.
//!
//! UNRESOLVED (left out, never approximated): value smoothing (`maxSmoothingSeconds`, `jumpSmoothingSeconds`),
//! the hot point animation, the experience flashes on level up,
//! the popped belt rows (`belt_popped_row` / `belt_popped_cap`), mini-menu and skill tooltips, the controller
//! layout (`controller/hudpanelhd.json` inherits this file; the merge is not implemented) and the bind row (see
//! [`crate::skill_binds`]).

use std::sync::Arc;

use serde_json::Value;

use super::Resource;
use crate::{
    assets::{Assets, Sheet, SheetRef, UiMode},
    belt_panel::{BeltLayout, COLUMNS},
    draw::{Rect, Tex},
    inventory_layout::PanelTransform,
    jsonc::{self, LRect, Profile},
    style::style_of,
    text::{HAlign, Style, VAlign},
    ui::{Ui, id},
};

/// Cache resolved `hudpanelhd.json` widgets, styles, and sheet handles on `Assets`
/// and reuse `Renderer` vertex/batch scratch buffers (`D2R_UI_HUD_CACHE=0`: resolve per frame).
pub fn ui_hud_cache_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_UI_HUD_CACHE").map_or(true, |v| v.trim() != "0"))
}

#[derive(Clone, Copy)]
pub(crate) struct TextSpec {
    anchor: [f32; 2],
    rect: jsonc::LRect,
    style: Style,
}

impl TextSpec {
    fn from_fields_in_mode(f: &Value, mode: UiMode) -> Self {
        let anchor = f.get("anchor");
        Self {
            anchor: [
                jsonc::num(anchor.and_then(|a| a.get("x"))).unwrap_or(0.),
                jsonc::num(anchor.and_then(|a| a.get("y"))).unwrap_or(0.),
            ],
            rect: jsonc::rect_of(f.get("rect")),
            style: crate::hud::widget_text_style(f, mode),
        }
    }

    fn from_quantity_in_mode(f: &Value, mode: UiMode) -> Self {
        let mut s = Self::from_fields_in_mode(f, mode);
        if s.rect.h <= 0. && f.pointer("/style/alignment/v").is_none() {
            s.style.v = VAlign::Top;
        }
        s
    }

    fn from_hotkey_in_mode(f: &Value, scale: f32, mode: UiMode) -> Self {
        let mut s = Self::from_fields_in_mode(f, mode);
        s.rect.x *= scale;
        s.rect.y *= scale;
        s.rect.w *= scale;
        s.rect.h *= scale;
        if f.pointer("/style/alignment/v").is_none() {
            s.style.v = VAlign::Top;
        }
        s
    }

    fn from_fields(f: &Value) -> Self {
        Self::from_fields_in_mode(f, UiMode::Hd)
    }

    fn from_quantity(f: &Value) -> Self {
        Self::from_quantity_in_mode(f, UiMode::Hd)
    }

    fn from_hotkey(f: &Value, scale: f32) -> Self {
        Self::from_hotkey_in_mode(f, scale, UiMode::Hd)
    }

    fn draw(self, ui: &mut Ui<'_>, text: &str, parent: Rect) {
        let x = parent.x + self.anchor[0] * parent.w + ui.px(self.rect.x);
        let y = parent.y + self.anchor[1] * parent.h + ui.px(self.rect.y);
        let (w, h) = (ui.px(self.rect.w), ui.px(self.rect.h));
        let room = ui.px(2000.);
        let (x, w) = if w > 0. {
            (x, w)
        } else {
            match self.style.h {
                HAlign::Center => (x - room * 0.5, room),
                HAlign::Right => (x - room, room),
                HAlign::Left => (x, room),
            }
        };
        let (y, h) = if h > 0. {
            (y, h)
        } else {
            match self.style.v {
                VAlign::Bottom => (y - room, room),
                VAlign::Center => (y - room * 0.5, room),
                VAlign::Top => (y, room),
            }
        };
        ui.text(text, &self.style, Rect::new(x, y, w, h));
    }
}

struct GlobeSpec {
    rect: jsonc::LRect,
    min_liquid_height: f32,
    potion_preview_transparency: f32,
    poison_hsv: Option<[f32; 3]>,
    ball_hsv: Option<[f32; 3]>,
    ball_sheet: Option<SheetRef>,
    ball_fps: f64,
    edge_sheet: Option<SheetRef>,
    edge_offset: [f32; 2],
    edge_scale: f32,
    edge_hsv: Option<[f32; 3]>,
    value_text: TextSpec,
}

struct BarSpec {
    sheet: Option<SheetRef>,
    offset: [f32; 2],
    scale: f32,
    margin: [f32; 4],
    raw_fields: Value,
}

struct MiniButton {
    name: String,
    kind: MiniMenu,
    sheet: SheetRef,
    offset: [f32; 2],
    scale: f32,
    normal_frames: [u32; 3],
    status_frames: Option<[u32; 3]>,
    /// The button's `tooltipOffset` (layout units).
    tooltip_offset: [f32; 2],
}

struct RunButton {
    sheet: SheetRef,
    offset: [f32; 2],
    scale: f32,
    margin: [f32; 4],
    inactive_frames: [u32; 3],
    active_frames: [u32; 3],
}

struct SkillButton {
    offset: [f32; 2],
    scale: f32,
    hotkey: TextSpec,
    quantity: TextSpec,
}

struct LevelUp {
    sheet: SheetRef,
    offset: [f32; 2],
    scale: f32,
    hovered_frame: u32,
    left_offset_x: Option<f32>,
    right_offset_x: Option<f32>,
    overlap_offset: [f32; 2],
    label_text: Option<String>,
    label_spec: TextSpec,
}

struct SkillBind {
    per_row: usize,
    offset: [f32; 2],
    scale: f32,
    hotkey: TextSpec,
    quantity: TextSpec,
}

pub(crate) struct LowerHudCache {
    pub(crate) panel: Option<Panel>,
    pub(crate) overlay: Option<(SheetRef, [f32; 2], f32)>,
    /// Per-column first opaque row (`u16::MAX` if column is fully transparent) for O(1) `hud_covers`.
    pub(crate) overlay_top_opaque: Vec<u16>,
    globes: [Option<GlobeSpec>; 2],
    exp_bar: BarSpec,
    stamina_bar: BarSpec,
    menu_offset: [f32; 2],
    mini_buttons: Vec<MiniButton>,
    run_button: Option<RunButton>,
    skill_buttons: [Option<SkillButton>; 2],
    belt_arrow: Option<(SheetRef, [f32; 2], f32)>,
    pub(crate) belt: Option<(BeltLayout, TextSpec)>,
    level_ups: [Option<LevelUp>; 3],
    skill_bind: Option<SkillBind>,
}

fn fields_assets(assets: &Assets, node: Option<&Value>) -> Value {
    node.and_then(|n| n.get("fields")).map_or(Value::Null, |f| assets.profile.resolve(f))
}

fn margin_of(m: Option<&Value>) -> [f32; 4] {
    let g = |k: &str| jsonc::num(m.and_then(|m| m.get(k))).unwrap_or(0.);
    [g("left"), g("top"), g("right"), g("bottom")]
}

fn grow_margin(r: Rect, ui: &Ui<'_>, m: [f32; 4]) -> Rect {
    let (l, t, ri, b) = (ui.px(m[0]), ui.px(m[1]), ui.px(m[2]), ui.px(m[3]));
    Rect::new(r.x - l, r.y - t, r.w + l + ri, r.h + t + b)
}

/// Lists every layout sprite filename referenced by the lower HUD panel (`HUDPanel`),
/// preserving draw priority order and removing duplicates so [`Assets::prefetch_sheets`]
/// can decode them off the main thread before the first uncovered frame.
pub fn sheet_files(assets: &Assets) -> Vec<String> {
    let hud = assets.layout(HUD_PANEL);
    let mut out: Vec<String> = Vec::new();
    let mut push = |f: Option<&str>| {
        if let Some(name) = f.filter(|s| !s.is_empty()) {
            if !out.iter().any(|existing| existing == name) {
                out.push(name.to_string());
            }
        }
    };
    push(fields_assets(assets, widget(&hud, &["Overlay"])).get("filename").and_then(Value::as_str));
    for (name, _) in GLOBES {
        push(fields_assets(assets, widget(&hud, &[name, "BallImage"])).get("filename").and_then(Value::as_str));
        push(fields_assets(assets, widget(&hud, &[name, "EdgeImage"])).get("filename").and_then(Value::as_str));
    }
    for name in ["ExpBar", "StaminaBar", "RunButton", "BeltPopupArrow", "StatUp", "SkillUp", "QuestAlert"] {
        push(fields_assets(assets, widget(&hud, &[name])).get("filename").and_then(Value::as_str));
    }
    if let Some(children) = widget(&hud, &["MiniMenu"]).and_then(|m| m.get("children")).and_then(Value::as_array) {
        for node in children {
            let f = fields_assets(assets, Some(node));
            push(f.get("filename").and_then(Value::as_str));
        }
    }
    out
}

impl LowerHudCache {
    pub(crate) fn get(assets: &Assets) -> Arc<Self> {
        if let Some(c) = assets.lower_hud.borrow().as_ref() {
            return c.clone();
        }
        let built = Arc::new(Self::build(assets));
        *assets.lower_hud.borrow_mut() = Some(built.clone());
        built
    }

    fn build(assets: &Assets) -> Self {
        let hud = assets.layout(HUD_PANEL);
        let panel = Panel::from_layout(&hud);
        let overlay_f = fields_assets(assets, widget(&hud, &["Overlay"]));
        let overlay = overlay_f
            .get("filename")
            .and_then(Value::as_str)
            .and_then(|f| assets.sheet(f))
            .map(|s| (s, offset(&overlay_f), rect_scale(&overlay_f)));
        let overlay_top_opaque = overlay
            .as_ref()
            .map(|(sheet, _, _)| overlay_top_opaque_rows(sheet))
            .unwrap_or_default();

        let globes = GLOBES.map(|(name, _)| {
            let ball = fields_assets(assets, widget(&hud, &[name]));
            if ball.is_null() {
                return None;
            }
            let img = fields_assets(assets, widget(&hud, &[name, "BallImage"]));
            let edge = fields_assets(assets, widget(&hud, &[name, "EdgeImage"]));
            let value_f = fields_assets(assets, widget(&hud, &[name, "ValueDisplay"]));
            Some(GlobeSpec {
                rect: jsonc::rect_of(ball.get("rect")),
                min_liquid_height: jsonc::num(ball.get("minLiquidHeight")).unwrap_or(0.),
                potion_preview_transparency: jsonc::num(ball.get("potionPreviewTransparency")).unwrap_or(0.).clamp(0., 1.),
                poison_hsv: hsv_of(&ball, "poisonHsvTransform"),
                ball_hsv: hsv_of(&img, "hsvTransform"),
                ball_sheet: img.get("filename").and_then(Value::as_str).and_then(|f| assets.sheet(f)),
                ball_fps: jsonc::num(img.get("fps")).unwrap_or(0.) as f64,
                edge_sheet: edge.get("filename").and_then(Value::as_str).and_then(|f| assets.sheet(f)),
                edge_offset: offset(&edge),
                edge_scale: rect_scale(&edge),
                edge_hsv: hsv_of(&edge, "hsvTransform"),
                value_text: TextSpec::from_fields(&value_f),
            })
        });

        let bar_spec = |name: &str| {
            let f = fields_assets(assets, widget(&hud, &[name]));
            let sheet = f.get("filename").and_then(Value::as_str).and_then(|file| assets.sheet(file));
            BarSpec {
                sheet,
                offset: offset(&f),
                scale: rect_scale(&f),
                margin: margin_of(f.get("hitMargin")),
                raw_fields: f,
            }
        };
        let exp_bar = bar_spec("ExpBar");
        let stamina_bar = bar_spec("StaminaBar");

        let menu = widget(&hud, &["MiniMenu"]);
        let menu_f = fields_assets(assets, menu);
        let menu_offset = offset(&menu_f);
        let mut mini_buttons = Vec::new();
        if let Some(children) = menu.and_then(|m| m.get("children")).and_then(Value::as_array) {
            for node in children {
                let f = fields_assets(assets, Some(node));
                let (Some(file), Some(kind)) = (
                    f.get("filename").and_then(Value::as_str),
                    f.get("menu").and_then(Value::as_str).and_then(MiniMenu::from_source),
                ) else {
                    continue;
                };
                let Some(sheet) = assets.sheet(file) else { continue };
                let normal_frames = [0, 1, frame_of(&f, "hoveredFrame", 2)];
                let status_frames = f.get("statusUpdateNormalFrame").map(|_| [
                    frame_of(&f, "statusUpdateNormalFrame", 3),
                    frame_of(&f, "statusUpdatePressedFrame", 4),
                    frame_of(&f, "statusUpdateHoveredFrame", 5),
                ]);
                mini_buttons.push(MiniButton {
                    name: node.get("name").and_then(Value::as_str).unwrap_or("MiniMenu").to_string(),
                    kind,
                    sheet,
                    offset: offset(&f),
                    scale: rect_scale(&f),
                    normal_frames,
                    status_frames,
                    tooltip_offset: xy(&f, "tooltipOffset"),
                });
            }
        }

        let run = fields_assets(assets, widget(&hud, &["RunButton"]));
        let run_button = run
            .get("filename")
            .and_then(Value::as_str)
            .and_then(|file| assets.sheet(file))
            .map(|sheet| RunButton {
                sheet,
                offset: offset(&run),
                scale: rect_scale(&run),
                margin: margin_of(run.get("hitMargin")),
                inactive_frames: [
                    frame_of(&run, "inactiveNormalFrame", 0),
                    frame_of(&run, "inactivePressedFrame", 1),
                    frame_of(&run, "inactiveHoveredFrame", 2),
                ],
                active_frames: [
                    frame_of(&run, "activeNormalFrame", 3),
                    frame_of(&run, "activePressedFrame", 4),
                    frame_of(&run, "activeHoveredFrame", 5),
                ],
            });

        let skill_buttons = ["LeftSkillButton", "RightSkillButton"].map(|name| {
            let f = fields_assets(assets, widget(&hud, &[name]));
            if f.is_null() {
                return None;
            }
            let scale = rect_scale(&f);
            let ht = fields_assets(assets, widget(&hud, &[name, "HotkeyText"]));
            let qt = fields_assets(assets, widget(&hud, &[name, "QuantityText"]));
            Some(SkillButton {
                offset: offset(&f),
                scale,
                hotkey: TextSpec::from_hotkey(&ht, scale),
                quantity: TextSpec::from_quantity(&qt),
            })
        });

        let arrow = fields_assets(assets, widget(&hud, &["BeltPopupArrow"]));
        let belt_arrow = arrow
            .get("filename")
            .and_then(Value::as_str)
            .and_then(|file| assets.sheet(file))
            .map(|s| (s, offset(&arrow), rect_scale(&arrow)));
        let belt = BeltLayout::from_layout(&hud, &assets.profile).map(|b| {
            let label = fields_assets(assets, widget(&hud, &["Belt", "HotkeyLabelTemplate"]));
            (b, TextSpec::from_hotkey(&label, 1.))
        });

        let level_ups = ["StatUp", "SkillUp", "QuestAlert"].map(|name| {
            let f = fields_assets(assets, widget(&hud, &[name]));
            let file = f.get("filename").and_then(Value::as_str)?;
            let sheet = assets.sheet(file)?;
            let label_text = f
                .get("labels")
                .and_then(Value::as_array)
                .and_then(|l| l.first())
                .and_then(Value::as_str)
                .map(|s| assets.text(s));
            let lf = fields_assets(assets, widget(&hud, &[name, "Label"]));
            Some(LevelUp {
                sheet,
                offset: offset(&f),
                scale: rect_scale(&f),
                hovered_frame: frame_of(&f, "hoveredFrame", 3),
                left_offset_x: f.get("leftPanelOffset").map(|_| xy(&f, "leftPanelOffset")[0]),
                right_offset_x: f.get("rightPanelOffset").map(|_| xy(&f, "rightPanelOffset")[0]),
                overlap_offset: xy(&f, "newStatsButtonOverlapOffset"),
                label_text,
                label_spec: TextSpec::from_fields(&lf),
            })
        });

        let per_row = hud["fields"]["skillsOnRow"].as_u64().filter(|&n| n > 0).unwrap_or(13) as usize;
        let sb_f = fields_assets(assets, widget(&hud, &["SkillBindTemplate"]));
        let skill_bind = if sb_f.is_null() {
            None
        } else {
            let scale = rect_scale(&sb_f);
            let ht = fields_assets(assets, widget(&hud, &["SkillBindTemplate", "HotkeyText"]));
            let qt = fields_assets(assets, widget(&hud, &["SkillBindTemplate", "QuantityText"]));
            Some(SkillBind {
                per_row,
                offset: offset(&sb_f),
                scale,
                hotkey: TextSpec::from_hotkey(&ht, scale),
                quantity: TextSpec::from_fields(&qt),
            })
        };

        Self {
            panel,
            overlay,
            overlay_top_opaque,
            globes,
            exp_bar,
            stamina_bar,
            menu_offset,
            mini_buttons,
            run_button,
            skill_buttons,
            belt_arrow,
            belt,
            level_ups,
            skill_bind,
        }
    }
}

/// Precompute the first opaque row (`y`) per column `x` of an HUD overlay sprite
/// (`u16::MAX` when the column has no opaque pixels) so `hud_covers` is an O(1) lookup.
pub(crate) fn overlay_top_opaque_rows(sheet: &crate::assets::Sheet) -> Vec<u16> {
    let w = sheet.frame_w as usize;
    let h = sheet.h as usize;
    let strip_w = sheet.strip_w as usize;
    let mut top = vec![u16::MAX; w];
    for x in 0..w {
        for y in 0..h {
            if sheet.rgba[(y * strip_w + x) * 4 + 3] > 0 {
                top[x] = u16::try_from(y).unwrap_or(u16::MAX - 1);
                break;
            }
        }
    }
    top
}

/// The installed keyboard and mouse HUD layout.
pub const HUD_PANEL: &str = "hudpanelhd.json";

/// items: the blue frame of the installed stamina bar sprite (module note).
pub const STAMINA_POTION_FRAME: u32 = 2;

/// A skill icon: a sprite of `SkillIconFilenames` (layout name such as `Spells/Sorceress/SoSkillicon`, or the
/// installed path `data/hd/global/ui/spells/...sprite` that `d2r_game::skills` reports) and its `IconCel` frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Icon<'a> {
    pub sheet: &'a str,
    pub frame: u32,
}

/// A left or right skill button.
#[derive(Clone, Copy, Debug, Default)]
pub struct SkillSlot<'a> {
    pub icon: Option<Icon<'a>>,
    pub hotkey: Option<&'a str>,
    pub quantity: Option<u32>,
    /// The skill cannot be used here (the client's town rule): the icon draws with
    /// [`UNUSABLE_TINT`].
    pub unusable: bool,
}

/// The installed HUD layouts specify no tint for unusable skill icons. The red tint is the mean of three
/// per-channel multiplier fits to installed `soskillicon` frames in a 2000x1125 retail capture of a Sorceress
/// in the Rogue Encampment (two skill bar icons and the right skill button). RMSE was 24-28 out of 255.
/// A luminance model gave a worse fit.
pub const UNUSABLE_TINT: [f32; 4] = [0.924, 0.232, 0.232, 1.0];

/// The icon multiply of `slot`.
fn slot_tint(slot: &SkillSlot<'_>) -> [f32; 4] {
    if slot.unusable { UNUSABLE_TINT } else { [1.; 4] }
}

/// The mini menu buttons with a new-content state (`statusUpdate*` frames).
#[derive(Clone, Copy, Debug, Default)]
pub struct MenuStatus {
    pub character: bool,
    pub skill_tree: bool,
    pub quest_log: bool,
}

/// Everything the lower HUD shows; unknown values stay `None` and draw nothing.
#[derive(Clone, Copy, Debug, Default)]
pub struct LowerHud<'a> {
    pub life: Resource,
    pub mana: Resource,
    /// Pending target fill fraction (`0..=1`) above current life while a healing potion is active.
    pub life_preview: Option<f32>,
    /// Pending target fill fraction (`0..=1`) above current mana while a mana potion is active.
    pub mana_preview: Option<f32>,
    pub stamina: Resource,
    /// The live stamina ratio at wire precision, when available. The integer resource supplies the tooltip.
    pub stamina_fill: Option<f32>,
    /// items: the stamina potion's state is on (server-confirmed): the bar's blue frame (module note).
    pub stamina_potion: bool,
    /// progress into the current level, 0..1
    pub experience: Option<f32>,
    /// Total experience and the next level's total threshold, when both are known.
    pub experience_points: Option<[u32; 2]>,
    pub poisoned: bool,
    pub running: bool,
    pub left_skill: SkillSlot<'a>,
    pub right_skill: SkillSlot<'a>,
    /// bottom belt row, left to right (item inventory sprite and frame)
    pub belt: [Option<Icon<'a>>; 4],
    pub belt_hotkeys: [Option<&'a str>; 4],
    /// Stacked potion counts per belt column when > 1 (drawn bottom-right on the closed belt row).
    pub belt_counts: [Option<u8>; 4],
    pub status: MenuStatus,
    pub stat_points: bool,
    pub skill_points: bool,
    pub new_quest: bool,
    pub left_panel_open: bool,
    pub right_panel_open: bool,
    pub mini_menu_open: bool,
    pub always_show_values: bool,
    /// Always show Life orb text above the Life globe (`gameplay.show_life_orb_text`).
    pub always_show_life_value: bool,
    /// Always show Mana orb text above the Mana globe (`gameplay.show_mana_orb_text`).
    pub always_show_mana_value: bool,
    /// The key names bound to each mini menu command `[Key 1, Key 2]`, by [`MiniMenu::index`]; the
    /// buttons' hover tooltips name them ([`mini_menu_tip`]).
    pub menu_keys: [[Option<&'a str>; 2]; 7],
}

/// The `menu` field of a MiniMenuButtonWidget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MiniMenu {
    Character,
    Inventory,
    SkillTree,
    AutoMap,
    Party,
    QuestLog,
    PauseMenu,
}

impl MiniMenu {
    pub fn from_source(menu: &str) -> Option<Self> {
        Some(match menu {
            "character" => MiniMenu::Character,
            "inventory" => MiniMenu::Inventory,
            "skillTree" => MiniMenu::SkillTree,
            "autoMap" => MiniMenu::AutoMap,
            "party" => MiniMenu::Party,
            "questLog" => MiniMenu::QuestLog,
            "pauseMenu" => MiniMenu::PauseMenu,
            _ => return None,
        })
    }

    /// The slot of [`LowerHud::menu_keys`].
    pub fn index(self) -> usize {
        self as usize
    }

    pub const ALL: [MiniMenu; 7] = [
        MiniMenu::Character,
        MiniMenu::Inventory,
        MiniMenu::SkillTree,
        MiniMenu::AutoMap,
        MiniMenu::Party,
        MiniMenu::QuestLog,
        MiniMenu::PauseMenu,
    ];

    /// The key file command the button opens, as in the classic mini panel tooltip
    /// (SOURCE, Redivivus `MiniPanel.cpp` `MINIPANEL_ShowTooltip`: Character 0, Inventory 1, Skill Tree 0xC,
    /// Party 2, Automap 7, Quest Log 4); the game menu button names no command.
    pub fn command_id(self) -> Option<u32> {
        Some(match self {
            MiniMenu::Character => 0,
            MiniMenu::Inventory => 1,
            MiniMenu::SkillTree => 12,
            MiniMenu::Party => 2,
            MiniMenu::AutoMap => 7,
            MiniMenu::QuestLog => 4,
            MiniMenu::PauseMenu => return None,
        })
    }

    /// The tooltip's name string (`ui.json`; classic string ids 0x1049..0x1050).
    pub fn name_key(self) -> &'static str {
        match self {
            MiniMenu::Character => "minipanelchar",
            MiniMenu::Inventory => "minipanelinv",
            MiniMenu::SkillTree => "minipaneltree",
            MiniMenu::Party => "minipanelparty",
            MiniMenu::AutoMap => "minipanelautomap",
            MiniMenu::QuestLog => "minipanelquest",
            MiniMenu::PauseMenu => "minipanelmenubtn",
        }
    }
}

/// A mini menu tooltip shows the name string, then each bound key of the command in its own
/// `minipanelspecial` (" (%s)", classic id 0x1052) formatted with the key name; an unbound slot adds nothing.
/// Retail shows "Automap (Tab) (Mouse 3)", where Tab is `keys[0]` and
/// Mouse 3 (0x100) is `keys[1]` of the AutoMap defaults, so `keys[0]` comes first. Classic (Redivivus
/// `MINIPANEL_ShowTooltip`) asks Key 2 and then Key 1; which file slot D2R calls Key 1 is the `game_keys` HYPOTHESIS,
/// and the printed order follows the retail capture whichever way that is resolved.
pub fn mini_menu_tip(kind: MiniMenu, keys: [Option<&str>; 2], strings: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let mut text = strings(kind.name_key())?;
    if kind.command_id().is_some()
        && let Some(format) = strings("minipanelspecial")
    {
        for key in keys.into_iter().flatten().filter(|k| !k.trim().is_empty()) {
            text.push_str(&printf(&format, &[key.to_string()]));
        }
    }
    Some(text)
}

/// Draw the mini menu tooltip above the button's hover area `r` with the layout's `tooltipOffset`.
/// HYPOTHESIS: the offset moves the box from its default place (centred above the button).
fn mini_menu_tooltip(ui: &mut Ui<'_>, name: &str, kind: MiniMenu, r: Rect, offset: [f32; 2], hud_state: &LowerHud<'_>) {
    let wid = id(&["lower_hud", name, "tip"]);
    let text = {
        let strings = &ui.assets.strings;
        mini_menu_tip(kind, hud_state.menu_keys[kind.index()], &|k| strings.get(k).cloned())
    };
    match text.filter(|_| r.contains(ui.input.cursor)) {
        Some(text) => {
            let style = crate::options::tip_style(ui, &Value::Null);
            let px = [ui.px(offset[0]), ui.px(offset[1])];
            ui.tooltip_offset(wid, r, &text, &style, px);
        }
        None => {
            if ui.st.tip.is_some_and(|(hovered, _)| hovered == wid) {
                ui.st.tip = None;
            }
        }
    }
}

/// Click a Life or Mana globe to toggle its persistent value display (`D2R_HUD_GLOBE_PIN=0` disables this).
pub fn hud_globe_pin_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_HUD_GLOBE_PIN").map_or(true, |v| v.trim() != "0"))
}

/// Clicks taken by the HUD this frame; the host acts on them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HudEvents {
    pub menu: Option<MiniMenu>,
    pub mini_menu_toggle: bool,
    pub run_toggle: bool,
    pub left_skill: bool,
    pub right_skill: bool,
    pub belt_arrow: bool,
    /// The hovered left or right skill button and its drawn rect. The host draws the
    /// skill's tooltip over it.
    pub skill_hover: Option<(super::Side, Rect)>,
    pub stat_up: bool,
    pub skill_up: bool,
    pub quest_alert: bool,
    /// Clicked Life or Mana globe to toggle pinned permanent value readout.
    pub globe_toggle: bool,
    /// Clicked the Life globe specifically.
    pub life_globe_toggle: bool,
    /// Clicked the Mana globe specifically.
    pub mana_globe_toggle: bool,
}

pub(crate) fn classic_is_wide(mode: UiMode) -> bool {
    mode.is_classic_600p()
}

/// `HUDPanel` placement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panel {
    pub anchor: [f32; 2],
    pub rect: jsonc::LRect,
}

impl Panel {
    pub const HUD_PANEL_CLASSIC: &'static str = "hudpanel.json";

    pub fn layout_file_for(mode: UiMode) -> &'static str {
        match mode {
            UiMode::Hd => HUD_PANEL,
            UiMode::Classic { .. } => Self::HUD_PANEL_CLASSIC,
        }
    }

    pub fn from_layout(hud: &Value) -> Option<Self> {
        let f = jsonc::find(hud, "HUDPanel")?.get("fields")?;
        let a = f.get("anchor");
        Some(Panel {
            anchor: [jsonc::num(a.and_then(|a| a.get("x"))).unwrap_or(0.), jsonc::num(a.and_then(|a| a.get("y"))).unwrap_or(0.)],
            rect: jsonc::rect_of(f.get("rect")),
        })
    }

    pub fn from_layout_for_mode(hud: &Value, mode: UiMode) -> Option<Self> {
        match mode {
            UiMode::Hd => Self::from_layout(hud),
            UiMode::Classic { .. } => {
                let f = jsonc::find(hud, "HUDPanel")?.get("fields")?;
                let a = f.get("anchor");
                let anchor = [
                    jsonc::num(a.and_then(|a| a.get("x"))).unwrap_or(0.5),
                    jsonc::num(a.and_then(|a| a.get("y"))).unwrap_or(1.0),
                ];
                let r_val = f.get("rect");
                let mut rect = jsonc::rect_of(r_val);
                let wide = classic_is_wide(mode);
                if rect.w <= 0. {
                    rect.w = if wide { 800. } else { 640. };
                }
                if rect.h <= 0. {
                    rect.h = 104.;
                }
                if r_val.and_then(|r| r.get("x")).is_none() {
                    rect.x = -rect.w * 0.5;
                }
                if r_val.and_then(|r| r.get("y")).is_none() {
                    rect.y = -rect.h;
                }
                Some(Panel { anchor, rect })
            }
        }
    }

    pub fn transform_for_ui(&self, ui: &Ui<'_>) -> PanelTransform {
        PanelTransform::for_ui(ui, self.anchor, self.rect, 1.0)
    }

    pub fn origin_for_ui(&self, ui: &Ui<'_>) -> [f32; 2] {
        self.transform_for_ui(ui).origin
    }

    pub fn bounds_for_ui(&self, ui: &Ui<'_>) -> Rect {
        self.transform_for_ui(ui).rect(LRect { x: 0., y: 0., w: self.rect.w, h: self.rect.h })
    }

    /// Panel origin in output pixels for a `w x h` output at `scale` pixels per layout unit.
    pub fn origin(&self, w: f32, h: f32, scale: f32) -> [f32; 2] {
        [self.anchor[0] * w + self.rect.x * scale, self.anchor[1] * h + self.rect.y * scale]
    }
    pub fn bounds(&self, w: f32, h: f32, scale: f32) -> Rect {
        let o = self.origin(w, h, scale);
        Rect::new(o[0], o[1], self.rect.w * scale, self.rect.h * scale)
    }

    /// Lists every layout sprite filename referenced by the lower HUD panel (`HUDPanel`),
    /// preserving draw priority order and removing duplicates (`Assets::prefetch_sheets`).
    pub fn sheet_files(assets: &Assets) -> Vec<String> {
        sheet_files(assets)
    }
}

/// The widget at `path` (names, each searched depth first below the previous one).
pub fn widget<'a>(hud: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(hud, |node, name| jsonc::find(node, name))
}

/// Rect origin of a widget's fields (layout units, relative to its parent).
fn offset(f: &Value) -> [f32; 2] {
    let r = jsonc::rect_of(f.get("rect"));
    [r.x, r.y]
}

fn rect_scale(f: &Value) -> f32 {
    jsonc::num(f.get("rect").and_then(|r| r.get("scale"))).unwrap_or(1.)
}

fn xy(f: &Value, key: &str) -> [f32; 2] {
    jsonc::xy_of(f.get(key))
}

fn frame_of(f: &Value, key: &str, default: u32) -> u32 {
    f.get(key).and_then(Value::as_u64).map_or(default, |n| n as u32)
}

/// The visible part of a globe: (rows kept from the bottom) for a `fraction` of a `height` row frame.
pub fn liquid_rows(fraction: f32, height: f32, min_rows: f32) -> f32 {
    if fraction <= 0. {
        return 0.;
    }
    (fraction.min(1.) * height).max(min_rows.min(height))
}

/// Retail AttributeBallWidget indexes the width strip from its displayed fill, before the body minimum.
fn liquid_rim_frame(filled: f32, frames: u32) -> u32 {
    let lower_half = filled.min(1. - filled);
    ((2. * frames as f32 * lower_half) as u32).min(frames.saturating_sub(1))
}

/// The retail widget truncates the calculated local y, then adds EdgeImage's saved offset.
fn liquid_rim_y(filled: f32, globe_height: f32, rim_height: f32, offset_y: f32) -> f32 {
    (globe_height * (1. - filled) - rim_height * 0.5).trunc() + offset_y
}

fn hsv_of(f: &Value, key: &str) -> Option<[f32; 3]> {
    let a = f.get(key)?.as_array()?;
    Some([jsonc::num(a.first())?, jsonc::num(a.get(1))?, jsonc::num(a.get(2))?])
}

/// Installed skill or item sprite path -> layout sprite name (both forms are accepted).
pub(super) fn layout_name(s: &str) -> &str {
    s.strip_prefix("data/hd/global/ui/").unwrap_or(s)
}

fn fields(ui: &Ui<'_>, node: Option<&Value>) -> Value {
    node.and_then(|n| n.get("fields")).map_or(Value::Null, |f| ui.assets.profile.resolve(f))
}

/// `%d` / `%u` / `%s` in order.
pub(super) fn printf(fmt: &str, args: &[String]) -> String {
    let mut out = String::new();
    let mut args = args.iter();
    let mut it = fmt.chars().peekable();
    while let Some(c) = it.next() {
        if c == '%' && matches!(it.peek(), Some('d' | 'u' | 's')) {
            it.next();
            out.push_str(args.next().map_or("", String::as_str));
        } else {
            out.push(c);
        }
    }
    out
}

/// A text box with an anchor in its parent and a rect that may have no size: the text is aligned to that point.
pub(super) fn text_at(ui: &mut Ui<'_>, text: &str, f: &Value, parent: Rect) {
    let anchor = f.get("anchor");
    let ax = jsonc::num(anchor.and_then(|a| a.get("x"))).unwrap_or(0.);
    let ay = jsonc::num(anchor.and_then(|a| a.get("y"))).unwrap_or(0.);
    let r = jsonc::rect_of(f.get("rect"));
    let style = style_of(f.get("style").unwrap_or(&Value::Null));
    let x = parent.x + ax * parent.w + ui.px(r.x);
    let y = parent.y + ay * parent.h + ui.px(r.y);
    let (w, h) = (ui.px(r.w), ui.px(r.h));
    // a zero-size box: room around the point in the aligned direction (the text keeps its alignment)
    let room = ui.px(2000.);
    let (x, w) = if w > 0. { (x, w) } else {
        match style.h {
            HAlign::Center => (x - room * 0.5, room),
            HAlign::Right => (x - room, room),
            HAlign::Left => (x, room),
        }
    };
    let (y, h) = if h > 0. { (y, h) } else {
        match style.v {
            VAlign::Bottom => (y - room, room),
            VAlign::Center => (y - room * 0.5, room),
            VAlign::Top => (y, room),
        }
    };
    ui.text(text, &style, Rect::new(x, y, w, h));
}

/// A skill tile's `QuantityText` (`_profilehd.json` `SkillQuantityTextRect` { x 6, y 85 }, no size, style with no
/// vertical alignment): the line's top on the rect's y, the count at the tile's lower left (ref 28, HYPOTHESIS from
/// the capture: "75" / "2" sit below y 85 of the 130-unit tile; centring the line on y 85 drew them mid-left). The
/// shared [`text_at`] default (centre) stays for every other label. skillui.
pub(super) fn quantity_at(ui: &mut Ui<'_>, text: &str, f: &Value, parent: Rect) {
    let mut f = f.clone();
    if jsonc::rect_of(f.get("rect")).h <= 0.
        && f.pointer("/style/alignment/v").is_none()
        && let Some(style) = f.get_mut("style").and_then(Value::as_object_mut)
    {
        let align = style.entry("alignment").or_insert_with(|| Value::Object(Default::default()));
        if let Some(a) = align.as_object_mut() {
            a.insert("v".into(), Value::from("top"));
        }
    }
    text_at(ui, text, &f, parent);
}

/// A skill button's `HotkeyText` (`_profilehd.json` `SkillHotkeyTextRect` { x -4, y 3, w 132,
/// h 124 }, `SkillHotkeyTextStyle` right-aligned with no vertical alignment). The rect is the child of the button, so
/// it takes the button's `scale` (the bind template's 0.9: the box then ends at 115 of the 117-unit icon). The label
/// sits at the box's top, matching the measured top-right placement of key labels on retail icons.
/// The shared [`text_at`] default (centre) put them mid-right, past the icon's edge.
fn hotkey_at(ui: &mut Ui<'_>, text: &str, f: &Value, parent: Rect, scale: f32) {
    let mut f = f.clone();
    if let Some(rect) = f.get_mut("rect").and_then(Value::as_object_mut) {
        for k in ["x", "y", "width", "height"] {
            if let Some(v) = rect.get(k).and_then(Value::as_f64) {
                rect.insert(k.into(), Value::from(v * f64::from(scale)));
            }
        }
    }
    if f.pointer("/style/alignment/v").is_none()
        && let Some(style) = f.get_mut("style").and_then(Value::as_object_mut)
    {
        let align = style.entry("alignment").or_insert_with(|| Value::Object(Default::default()));
        if let Some(a) = align.as_object_mut() {
            a.insert("v".into(), Value::from("top"));
        }
    }
    text_at(ui, text, &f, parent);
}

fn sprite_rect(ui: &Ui<'_>, s: &Sheet, at: [f32; 2], scale: f32) -> Rect {
    Rect::new(at[0], at[1], ui.px(s.frame_w as f32 * scale), ui.px(s.h as f32 * scale))
}

fn grow(r: Rect, ui: &Ui<'_>, m: Option<&Value>) -> Rect {
    let g = |k: &str| ui.px(jsonc::num(m.and_then(|m| m.get(k))).unwrap_or(0.));
    Rect::new(r.x - g("left"), r.y - g("top"), r.w + g("left") + g("right"), r.h + g("top") + g("bottom"))
}

fn bar_sprite(ui: &Ui<'_>, fields: &Value, origin: [f32; 2]) -> Option<(SheetRef, Rect)> {
    let sheet = ui.sheet(fields.get("filename")?.as_str()?)?;
    let rect = sprite_rect(ui, &sheet, at(ui, origin, offset(fields)), rect_scale(fields));
    Some((sheet, rect))
}

fn bar_fill(ui: &mut Ui<'_>, sheet: &SheetRef, rect: Rect, fraction: Option<f32>, frame: u32) {
    // Scale source and destination together so the sprite is cropped from the right without rescaling its details.
    // items: a frame the sheet does not have draws frame 0 (never another frame's pixels).
    let frame = if frame < sheet.frames { frame } else { 0 };
    if let Some(k) = fraction.filter(|k| k.is_finite() && *k > 0.).map(|k| k.min(1.)) {
        let (fw, fh) = sheet.frame_size(frame);
        ui.image_part(sheet, frame, [0., 0., fw as f32 * k, fh as f32], Rect::new(rect.x, rect.y, rect.w * k, rect.h), [1.; 4]);
    }
}

/// Draw the cropped fill and use the full sprite bounds for tooltip hit testing.
fn bar(ui: &mut Ui<'_>, f: &Value, o: [f32; 2], fraction: Option<f32>, key: &str, values: Option<[u32; 2]>, frame: u32) {
    let wid = id(&["lower_hud", key]);
    let Some((s, r)) = bar_sprite(ui, f, o) else {
        if ui.st.tip.is_some_and(|(hovered, _)| hovered == wid) {
            ui.st.tip = None;
        }
        return;
    };
    bar_fill(ui, &s, r, fraction, frame);

    // The installed margin applies to the whole bar, including the empty portion.
    let hit = grow(r, ui, f.get("hitMargin"));
    if let Some((values, format)) = values.zip(ui.assets.strings.get(key)).filter(|_| hit.contains(ui.input.cursor)) {
        // The installed `TooltipHUDExperienceBar` (ui.json id 26144, "Experience: %s / %s") and character
        // panel `panelexp` (id 4163, "Experience: %u / %u") both omit the percentage suffix. Retail groups
        // digits in the HUD tooltip ("Experience: 3,520,485,254 / 0"). At maximum level the client passes
        // [experience, 0].
        let text = bar_tip_text(format, key, values);
        let style = crate::options::tip_style(ui, f);
        ui.tooltip(wid, hit, &text, &style);
    } else if ui.st.tip.is_some_and(|(hovered, _)| hovered == wid) {
        ui.st.tip = None;
    }
}

/// Share `TooltipHUDExperienceBar` digit grouping between [`bar`] and cached HUD draws.
/// The cached path previously displayed "Experience: 3520485254 / 0" without separators.
pub(crate) fn bar_tip_text(format: &str, key: &str, values: [u32; 2]) -> String {
    if key == "TooltipHUDExperienceBar" && crate::character_panel::max_level_exp_on() {
        printf(format, &values.map(crate::character_panel::grouped_thousands))
    } else {
        printf(format, &values.map(|value| value.to_string()))
    }
}

/// A button sprite with normal / pressed / hovered frames; returns whether it was clicked.
fn button(ui: &mut Ui<'_>, wid: &str, s: &SheetRef, r: Rect, hit: Rect, frames: [u32; 3]) -> bool {
    let resp = ui.interact(id(&["lower_hud", wid]), hit, true);
    let frame = if resp.held { frames[1] } else if resp.hovered { frames[2] } else { frames[0] };
    ui.image_in(s, frame, r, [1.; 4]);
    resp.clicked
}

/// `off` layout units from `base` (pixels).
fn at(ui: &Ui<'_>, base: [f32; 2], off: [f32; 2]) -> [f32; 2] {
    [base[0] + ui.px(off[0]), base[1] + ui.px(off[1])]
}

/// The HUD panel bounds in output pixels (for placing panels above it), `None` without the layout.
pub fn panel_bounds(ui: &Ui<'_>) -> Option<Rect> {
    if ui.mode.is_classic() {
        let hud = ui.assets.layout(Panel::HUD_PANEL_CLASSIC);
        return Panel::from_layout_for_mode(&hud, ui.mode).map(|p| p.bounds_for_ui(ui));
    }
    if ui_hud_cache_on() {
        return LowerHudCache::get(ui.assets).panel.map(|p| p.bounds(ui.w, ui.h, ui.scale));
    }
    let hud = ui.assets.layout(HUD_PANEL);
    Panel::from_layout(&hud).map(|p| p.bounds(ui.w, ui.h, ui.scale))
}

const GLOBES: [(&str, &str); 2] = [("HealthBall", "panelhealth"), ("ManaBall", "panelmana")];

fn globe_rect(ui: &Ui<'_>, o: [f32; 2], r: jsonc::LRect) -> Rect {
    let [x, y] = at(ui, o, [r.x, r.y]);
    Rect::new(x, y, ui.px(r.w), ui.px(r.h))
}

#[allow(clippy::too_many_arguments)]
fn orb_image_tinted(
    ui: &mut Ui<'_>, sheet: SheetRef, frame: u32, top_rows: f32, band_rows: f32, dst: Rect, alpha: f32, hsv: Option<[f32; 3]>,
) {
    let [x, y, w, h] = sheet.frame_rect(frame).map(|n| n as f32);
    ui.list.quad_with_hsv(Tex::Sheet(sheet), [x, y + h - top_rows, w, band_rows], dst.arr(), [1., 1., 1., alpha], hsv);
}

fn orb_image(
    ui: &mut Ui<'_>, sheet: SheetRef, frame: u32, rows: f32, dst: Rect, hsv: Option<[f32; 3]>,
) {
    orb_image_tinted(ui, sheet, frame, rows, rows, dst, 1., hsv);
}

/// Draw the translucent upper pending-fill band for an active healing or mana potion using `BallImage`
/// with the widget's `potionPreviewTransparency`, before the solid liquid and rim.
#[allow(clippy::too_many_arguments)]
fn draw_orb_preview(
    ui: &mut Ui<'_>,
    sheet: &SheetRef,
    frame: u32,
    br: Rect,
    fraction: f32,
    preview: Option<f32>,
    min_liquid_height: f32,
    preview_alpha: f32,
    allow_empty_base: bool,
    transform: Option<[f32; 3]>,
) {
    if preview_alpha <= 0. || (!allow_empty_base && fraction <= 0.) {
        return;
    }
    let Some(target) = preview.filter(|p| p.is_finite()).map(|p| p.clamp(0., 1.)) else { return };
    if target <= fraction {
        return;
    }
    let fh = sheet.frame_size(frame).1 as f32;
    if fh <= 0. {
        return;
    }
    let cur_rows = liquid_rows(fraction, fh, min_liquid_height);
    let prev_rows = liquid_rows(target, fh, min_liquid_height);
    let band_rows = prev_rows - cur_rows;
    if band_rows <= 0. {
        return;
    }
    let top = br.bottom() - br.h * (prev_rows / fh);
    let bottom = br.bottom() - br.h * (cur_rows / fh);
    orb_image_tinted(ui, sheet.clone(), frame, prev_rows, band_rows, Rect::new(br.x, top, br.w, bottom - top), preview_alpha, transform);
}

fn draw_globe_liquids(
    ui: &mut Ui<'_>, hud: &Value, o: [f32; 2], life: Resource, mana: Resource, previews: [Option<f32>; 2], poisoned: bool,
) {
    for (idx, ((name, _), res)) in GLOBES.into_iter().zip([life, mana]).enumerate() {
        let Some(fraction) = res.fraction() else { continue };
        let ball = fields(ui, widget(hud, &[name]));
        if ball.is_null() {
            continue;
        }
        let lr = jsonc::rect_of(ball.get("rect"));
        let br = globe_rect(ui, o, lr);
        let img = fields(ui, widget(hud, &[name, "BallImage"]));
        let health = name == "HealthBall";
        let transform = if health {
            poisoned.then(|| hsv_of(&ball, "poisonHsvTransform")).flatten()
        } else {
            hsv_of(&img, "hsvTransform")
        };

        if let Some(file) = img.get("filename").and_then(Value::as_str)
            && let Some(s) = ui.sheet(file)
        {
            let fps = jsonc::num(img.get("fps")).unwrap_or(0.) as f64;
            let frame = if fps > 0. { ((ui.st.time * fps) as u64 % u64::from(s.frames.max(1))) as u32 } else { 0 };
            let min_height = jsonc::num(ball.get("minLiquidHeight")).unwrap_or(0.);
            let preview_alpha = jsonc::num(ball.get("potionPreviewTransparency")).unwrap_or(0.).clamp(0., 1.);
            draw_orb_preview(ui, &s, frame, br, fraction, previews[idx], min_height, preview_alpha, !health, transform);
            if fraction > 0. {
                let rows = liquid_rows(fraction, s.h as f32, min_height);
                let h = br.h * (rows / s.h as f32);
                orb_image(ui, s, frame, rows, Rect::new(br.x, br.bottom() - h, br.w, h), transform);
            }
        }

        let edge = fields(ui, widget(hud, &[name, "EdgeImage"]));
        let edge_t = if health { transform } else { hsv_of(&edge, "hsvTransform") };
        if let Some(file) = edge.get("filename").and_then(Value::as_str)
            && let Some(es) = ui.sheet(file)
        {
            let scale = rect_scale(&edge);
            let [x, y] = offset(&edge);
            let edge_y = liquid_rim_y(fraction, lr.h, es.h as f32 * scale, y);
            let er = sprite_rect(ui, &es, at(ui, [br.x, br.y], [x, edge_y]), scale);
            let frame = liquid_rim_frame(fraction, es.frames);
            let rows = es.h as f32;
            orb_image(ui, es, frame, rows, er, edge_t);
        }
    }
}

fn front_panel(ui: &Ui<'_>, hud: &Value, o: [f32; 2]) -> Option<(SheetRef, Rect)> {
    let overlay = fields(ui, widget(hud, &["Overlay"]));
    let s = ui.sheet(overlay.get("filename")?.as_str()?)?;
    let r = sprite_rect(ui, &s, at(ui, o, offset(&overlay)), rect_scale(&overlay));
    Some((s, r))
}

/// Paint the installed life and mana globes, including their front-panel glass and statues.
/// The two side wings end at the installed experience track so the viewer can keep its own center controls.
pub fn draw_orbs(ui: &mut Ui<'_>, life: Resource, mana: Resource) {
    draw_orbs_with_poison(ui, life, mana, None);
}

/// Paint the same orb wings with the current player's optional poison status.
pub fn draw_orbs_with_poison(ui: &mut Ui<'_>, life: Resource, mana: Resource, life_poisoned: Option<bool>) {
    if ui.mode.is_classic() {
        draw_classic_orbs(ui, life, mana, life_poisoned == Some(true));
        return;
    }
    let hud = ui.assets.layout(HUD_PANEL);
    let Some(panel) = Panel::from_layout(&hud) else { return };
    let o = panel.origin(ui.w, ui.h, ui.scale);
    draw_globe_liquids(ui, &hud, o, life, mana, [None, None], life_poisoned == Some(true));

    let Some((s, r)) = front_panel(ui, &hud, o) else { return };
    let exp = fields(ui, widget(&hud, &["ExpBar"]));
    let Some((_, xp_rect)) = bar_sprite(ui, &exp, o) else { return };
    for clip in [
        Rect::new(r.x, r.y, xp_rect.x - r.x, r.h),
        Rect::new(xp_rect.right(), r.y, r.right() - xp_rect.right(), r.h),
    ] {
        ui.push_clip(clip);
        ui.image_in(&s, 0, r, [1.; 4]);
        ui.pop_clip();
    }
}

/// Paint the viewer's installed experience and stamina tracks and optional fills. Use alongside [`draw_orbs`].
/// The tracks stay visible for unknown values. The two bar crops take no input and draw no center buttons.
pub fn draw_resource_bars(ui: &mut Ui<'_>, experience: Option<f32>, stamina: Resource) {
    if ui.mode.is_classic() {
        draw_classic_resource_bars(ui, experience, stamina);
        return;
    }
    let hud = ui.assets.layout(HUD_PANEL);
    let Some(panel) = Panel::from_layout(&hud) else { return };
    let origin = panel.origin(ui.w, ui.h, ui.scale);
    let Some((panel_sheet, panel_rect)) = front_panel(ui, &hud, origin) else { return };
    let xp = fields(ui, widget(&hud, &["ExpBar"]));
    let Some((xp_sheet, xp_rect)) = bar_sprite(ui, &xp, origin) else { return };
    let center = Rect::new(xp_rect.x, panel_rect.y, xp_rect.w, panel_rect.h);
    let run = fields(ui, widget(&hud, &["StaminaBar"]));
    let tracks = [Some((xp_sheet, xp_rect)), bar_sprite(ui, &run, origin)];
    for (track, fraction) in tracks.into_iter().zip([experience, stamina.fraction()]) {
        let Some((sheet, rect)) = track else { continue };
        ui.push_clip(rect.intersect(&center));
        ui.image_in(&panel_sheet, 0, panel_rect, [1.; 4]);
        bar_fill(ui, &sheet, rect, fraction, 0);
        ui.pop_clip();
    }
}

fn bar_cached(ui: &mut Ui<'_>, spec: &BarSpec, o: [f32; 2], fraction: Option<f32>, key: &str, values: Option<[u32; 2]>, frame: u32) {
    let wid = id(&["lower_hud", key]);
    let Some(s) = spec.sheet.as_ref() else {
        if ui.st.tip.is_some_and(|(hovered, _)| hovered == wid) {
            ui.st.tip = None;
        }
        return;
    };
    let r = sprite_rect(ui, s, at(ui, o, spec.offset), spec.scale);
    bar_fill(ui, s, r, fraction, frame);
    let hit = grow_margin(r, ui, spec.margin);
    if let Some((values, format)) = values.zip(ui.assets.strings.get(key)).filter(|_| hit.contains(ui.input.cursor)) {
        let text = bar_tip_text(format, key, values);
        let style = crate::options::tip_style(ui, &spec.raw_fields);
        ui.tooltip(wid, hit, &text, &style);
    } else if ui.st.tip.is_some_and(|(hovered, _)| hovered == wid) {
        ui.st.tip = None;
    }
}

fn draw_lower_cached(ui: &mut Ui<'_>, hud_state: &LowerHud<'_>) -> HudEvents {
    let cache = LowerHudCache::get(ui.assets);
    let mut ev = HudEvents::default();
    let Some(panel) = cache.panel else { return ev };
    let o = panel.origin(ui.w, ui.h, ui.scale);
    let mut late_texts: Vec<(String, TextSpec, Rect)> = Vec::new();

    for (idx, ((name, string_key), res)) in GLOBES.into_iter().zip([hud_state.life, hud_state.mana]).enumerate() {
        let Some(g) = cache.globes[idx].as_ref() else { continue };
        let br = globe_rect(ui, o, g.rect);
        if hud_globe_pin_on() {
            let resp = ui.interact(id(&["lower_hud", name]), br, true);
            if resp.clicked {
                ev.globe_toggle = true;
                if idx == 0 {
                    ev.life_globe_toggle = true;
                } else {
                    ev.mana_globe_toggle = true;
                }
            }
        }
        if let Some(fraction) = res.fraction() {
            let health = idx == 0;
            let preview = if health { hud_state.life_preview } else { hud_state.mana_preview };
            let transform = if health {
                hud_state.poisoned.then_some(g.poison_hsv).flatten()
            } else {
                g.ball_hsv
            };
            if let Some(s) = g.ball_sheet.as_ref() {
                let frame = if g.ball_fps > 0. { ((ui.st.time * g.ball_fps) as u64 % u64::from(s.frames.max(1))) as u32 } else { 0 };
                draw_orb_preview(ui, s, frame, br, fraction, preview, g.min_liquid_height, g.potion_preview_transparency, !health, transform);
                if fraction > 0. {
                    let rows = liquid_rows(fraction, s.h as f32, g.min_liquid_height);
                    let h = br.h * (rows / s.h as f32);
                    orb_image(ui, s.clone(), frame, rows, Rect::new(br.x, br.bottom() - h, br.w, h), transform);
                }
            }
            let edge_t = if health { transform } else { g.edge_hsv };
            if let Some(es) = g.edge_sheet.as_ref() {
                let edge_y = liquid_rim_y(fraction, g.rect.h, es.h as f32 * g.edge_scale, g.edge_offset[1]);
                let er = sprite_rect(ui, es, at(ui, [br.x, br.y], [g.edge_offset[0], edge_y]), g.edge_scale);
                let frame = liquid_rim_frame(fraction, es.frames);
                orb_image(ui, es.clone(), frame, es.h as f32, er, edge_t);
            }
        }
        let always_this = hud_state.always_show_values
            || if idx == 0 { hud_state.always_show_life_value } else { hud_state.always_show_mana_value };
        if (always_this || br.contains(ui.input.cursor))
            && let (Some(cur), Some(max)) = (res.current, res.maximum)
            && let Some(fmt) = ui.assets.strings.get(string_key).cloned()
        {
            late_texts.push((printf(&fmt, &[cur.to_string(), max.to_string()]), g.value_text, br));
        }
    }

    if let Some((s, off, scale)) = cache.overlay.as_ref() {
        let r = sprite_rect(ui, s, at(ui, o, *off), *scale);
        ui.image_in(s, 0, r, [1.; 4]);
    }

    bar_cached(ui, &cache.exp_bar, o, hud_state.experience, "TooltipHUDExperienceBar", hud_state.experience_points, 0);

    let menu_o = at(ui, o, cache.menu_offset);
    for b in &cache.mini_buttons {
        let lit = match b.kind {
            MiniMenu::Character => hud_state.status.character,
            MiniMenu::SkillTree => hud_state.status.skill_tree,
            MiniMenu::QuestLog => hud_state.status.quest_log,
            _ => false,
        };
        let frames = if lit { b.status_frames.unwrap_or(b.normal_frames) } else { b.normal_frames };
        let r = sprite_rect(ui, &b.sheet, at(ui, menu_o, b.offset), b.scale);
        if button(ui, &b.name, &b.sheet, r, r, frames) {
            ev.menu = Some(b.kind);
        }
        mini_menu_tooltip(ui, &b.name, b.kind, r, b.tooltip_offset, hud_state);
    }

    if let Some(run) = cache.run_button.as_ref() {
        let r = sprite_rect(ui, &run.sheet, at(ui, o, run.offset), run.scale);
        let frames = if hud_state.running { run.active_frames } else { run.inactive_frames };
        ev.run_toggle = button(ui, "RunButton", &run.sheet, r, grow_margin(r, ui, run.margin), frames);
    }

    let stamina_values = hud_state.stamina.current.zip(hud_state.stamina.maximum)
        .map(|(current, maximum)| [current, maximum.get()]);
    let stamina_fill = hud_state.stamina_fill.or_else(|| hud_state.stamina.fraction());
    let stamina_frame = if hud_state.stamina_potion { STAMINA_POTION_FRAME } else { 0 };
    bar_cached(ui, &cache.stamina_bar, o, stamina_fill, "panelstamina", stamina_values, stamina_frame);

    for (idx, (name, slot)) in [("LeftSkillButton", hud_state.left_skill), ("RightSkillButton", hud_state.right_skill)].into_iter().enumerate() {
        let Some(sb) = cache.skill_buttons[idx].as_ref() else { continue };
        let Some(icon) = slot.icon else { continue };
        let Some(s) = ui.sheet(layout_name(icon.sheet)) else { continue };
        let r = sprite_rect(ui, &s, at(ui, o, sb.offset), sb.scale);
        let resp = ui.interact(id(&["lower_hud", name]), r, true);
        ui.image_in(&s, icon.frame, r, slot_tint(&slot));
        if resp.clicked {
            if idx == 0 { ev.left_skill = true } else { ev.right_skill = true }
        }
        if resp.hovered {
            ev.skill_hover = Some((if idx == 0 { super::Side::Left } else { super::Side::Right }, r));
        }
        if let Some(key) = slot.hotkey.filter(|k| !k.trim().is_empty()) {
            sb.hotkey.draw(ui, key, r);
        }
        if let Some(q) = slot.quantity {
            sb.quantity.draw(ui, &q.to_string(), r);
        }
    }

    if let Some((s, off, scale)) = cache.belt_arrow.as_ref() {
        let r = sprite_rect(ui, s, at(ui, o, *off), *scale);
        let resp = ui.interact(id(&["lower_hud", "BeltPopupArrow"]), r, true);
        ui.image_in(s, 0, r, [1.; 4]);
        ev.belt_arrow = resp.clicked;
    }
    if let Some((belt, label_spec)) = cache.belt.as_ref() {
        for slot in 0..COLUMNS {
            let cell = belt.cell_rect(ui, slot);
            let i = usize::from(slot);
            if let Some(icon) = hud_state.belt[i]
                && let Some(s) = ui.sheet(layout_name(icon.sheet))
            {
                ui.image_in(&s, icon.frame, belt.item_rect(ui, cell, &s), [1.; 4]);
            }
            if let Some(key) = hud_state.belt_hotkeys[i].filter(|k| !k.trim().is_empty()) {
                let [x_pad, y_pad] = belt.cell_padding;
                ui.push_clip(Rect::new(cell.x, cell.y, cell.w + ui.px(x_pad), cell.h + ui.px(y_pad)));
                label_spec.draw(ui, key, cell);
                ui.pop_clip();
            }
            if let Some(count) = hud_state.belt_counts[i].filter(|&n| n > 1) {
                crate::inventory::draw_quantity_badge(ui, cell, u32::from(count));
            }
        }
    }

    for (idx, (name, shown)) in [("StatUp", hud_state.stat_points), ("SkillUp", hud_state.skill_points), ("QuestAlert", hud_state.new_quest)].into_iter().enumerate() {
        if !shown {
            continue;
        }
        let Some(lu) = cache.level_ups[idx].as_ref() else { continue };
        let mut off = lu.offset;
        if hud_state.left_panel_open && let Some(dx) = lu.left_offset_x {
            off[0] += dx;
        }
        if hud_state.right_panel_open && let Some(dx) = lu.right_offset_x {
            off[0] += dx;
        }
        if idx == 2 && hud_state.stat_points {
            off = [off[0] + lu.overlap_offset[0], off[1] + lu.overlap_offset[1]];
        }
        let r = sprite_rect(ui, &lu.sheet, at(ui, o, off), lu.scale);
        let clicked = button(ui, name, &lu.sheet, r, r, [0, 1, lu.hovered_frame]);
        match idx {
            0 => ev.stat_up = clicked,
            1 => ev.skill_up = clicked,
            _ => ev.quest_alert = clicked,
        }
        if let Some(text) = lu.label_text.as_ref() {
            late_texts.push((text.clone(), lu.label_spec, r));
        }
    }

    for (text, spec, parent) in late_texts {
        spec.draw(ui, &text, parent);
    }
    ev
}

/// Draw the lower HUD at its installed place; returns the clicks it took.
pub fn draw_lower(ui: &mut Ui<'_>, hud_state: &LowerHud<'_>) -> HudEvents {
    if ui.mode.is_classic() {
        return draw_lower_classic(ui, hud_state);
    }
    if ui_hud_cache_on() {
        return draw_lower_cached(ui, hud_state);
    }
    let hud: Arc<Value> = ui.assets.layout(HUD_PANEL);
    let mut ev = HudEvents::default();
    let Some(panel) = Panel::from_layout(&hud) else { return ev };
    let o = panel.origin(ui.w, ui.h, ui.scale);
    let mut late_texts: Vec<(String, Value, Rect)> = Vec::new();

    draw_globe_liquids(ui, &hud, o, hud_state.life, hud_state.mana, [hud_state.life_preview, hud_state.mana_preview], hud_state.poisoned);
    for (idx, ((name, string_key), res)) in GLOBES.into_iter().zip([hud_state.life, hud_state.mana]).enumerate() {
        let ball = fields(ui, widget(&hud, &[name]));
        if ball.is_null() {
            continue;
        }
        let lr = jsonc::rect_of(ball.get("rect"));
        let br = globe_rect(ui, o, lr);
        if hud_globe_pin_on() {
            let resp = ui.interact(id(&["lower_hud", name]), br, true);
            if resp.clicked {
                ev.globe_toggle = true;
                if idx == 0 {
                    ev.life_globe_toggle = true;
                } else {
                    ev.mana_globe_toggle = true;
                }
            }
        }
        let always_this = hud_state.always_show_values
            || if idx == 0 { hud_state.always_show_life_value } else { hud_state.always_show_mana_value };
        if (always_this || br.contains(ui.input.cursor))
            && let (Some(cur), Some(max)) = (res.current, res.maximum)
            && let Some(fmt) = ui.assets.strings.get(string_key).cloned()
        {
            let text_f = fields(ui, widget(&hud, &[name, "ValueDisplay"]));
            late_texts.push((printf(&fmt, &[cur.to_string(), max.to_string()]), text_f, br));
        }
    }

    if let Some((s, r)) = front_panel(ui, &hud, o) {
        ui.image_in(&s, 0, r, [1.; 4]);
    }

    // ---- experience bar
    let exp = fields(ui, widget(&hud, &["ExpBar"]));
    bar(ui, &exp, o, hud_state.experience, "TooltipHUDExperienceBar", hud_state.experience_points, 0);

    // ---- mini menu
    let menu = widget(&hud, &["MiniMenu"]);
    let menu_f = fields(ui, menu);
    let menu_o = at(ui, o, offset(&menu_f));
    let buttons: Vec<&Value> = menu.and_then(|m| m.get("children")).and_then(Value::as_array).map(|c| c.iter().collect()).unwrap_or_default();
    for node in buttons {
        let f = fields(ui, Some(node));
        let (Some(file), Some(kind)) = (f.get("filename").and_then(Value::as_str), f.get("menu").and_then(Value::as_str).and_then(MiniMenu::from_source)) else { continue };
        let Some(s) = ui.sheet(file) else { continue };
        let lit = match kind {
            MiniMenu::Character => hud_state.status.character,
            MiniMenu::SkillTree => hud_state.status.skill_tree,
            MiniMenu::QuestLog => hud_state.status.quest_log,
            _ => false,
        } && f.get("statusUpdateNormalFrame").is_some();
        let frames = if lit {
            [frame_of(&f, "statusUpdateNormalFrame", 3), frame_of(&f, "statusUpdatePressedFrame", 4), frame_of(&f, "statusUpdateHoveredFrame", 5)]
        } else {
            [0, 1, frame_of(&f, "hoveredFrame", 2)]
        };
        let r = sprite_rect(ui, &s, at(ui, menu_o, offset(&f)), rect_scale(&f));
        let name = node.get("name").and_then(Value::as_str).unwrap_or("MiniMenu");
        if button(ui, name, &s, r, r, frames) {
            ev.menu = Some(kind);
        }
        mini_menu_tooltip(ui, name, kind, r, xy(&f, "tooltipOffset"), hud_state);
    }

    // ---- run / walk and stamina
    let run = fields(ui, widget(&hud, &["RunButton"]));
    if let Some(file) = run.get("filename").and_then(Value::as_str)
        && let Some(s) = ui.sheet(file)
    {
        let r = sprite_rect(ui, &s, at(ui, o, offset(&run)), rect_scale(&run));
        let p = if hud_state.running { "active" } else { "inactive" };
        let base = if hud_state.running { 3 } else { 0 };
        let frames = [
            frame_of(&run, &format!("{p}NormalFrame"), base),
            frame_of(&run, &format!("{p}PressedFrame"), base + 1),
            frame_of(&run, &format!("{p}HoveredFrame"), base + 2),
        ];
        ev.run_toggle = button(ui, "RunButton", &s, r, grow(r, ui, run.get("hitMargin")), frames);
    }
    let stamina = fields(ui, widget(&hud, &["StaminaBar"]));
    let stamina_values = hud_state.stamina.current.zip(hud_state.stamina.maximum)
        .map(|(current, maximum)| [current, maximum.get()]);
    let stamina_fill = hud_state.stamina_fill.or_else(|| hud_state.stamina.fraction());
    let stamina_frame = if hud_state.stamina_potion { STAMINA_POTION_FRAME } else { 0 };
    bar(ui, &stamina, o, stamina_fill, "panelstamina", stamina_values, stamina_frame);

    // ---- skill buttons
    for (name, slot) in [("LeftSkillButton", hud_state.left_skill), ("RightSkillButton", hud_state.right_skill)] {
        let f = fields(ui, widget(&hud, &[name]));
        if f.is_null() {
            continue;
        }
        let p = at(ui, o, offset(&f));
        let Some(icon) = slot.icon else { continue };
        let Some(s) = ui.sheet(layout_name(icon.sheet)) else { continue };
        let r = sprite_rect(ui, &s, p, rect_scale(&f));
        let resp = ui.interact(id(&["lower_hud", name]), r, true);
        ui.image_in(&s, icon.frame, r, slot_tint(&slot)); // Red when unusable
        if resp.clicked {
            if name == "LeftSkillButton" { ev.left_skill = true } else { ev.right_skill = true }
        }
        if resp.hovered {
            ev.skill_hover = Some((if name == "LeftSkillButton" { super::Side::Left } else { super::Side::Right }, r));
        }
        if let Some(key) = slot.hotkey.filter(|k| !k.trim().is_empty()) {
            let t = fields(ui, widget(&hud, &[name, "HotkeyText"]));
            hotkey_at(ui, key, &t, r, rect_scale(&f)); // Top-right placement matches the retail skill bar.
        }
        if let Some(q) = slot.quantity {
            let t = fields(ui, widget(&hud, &[name, "QuantityText"]));
            quantity_at(ui, &q.to_string(), &t, r); // Line top on the rect's y (ref 28)
        }
    }

    // ---- belt
    let arrow = fields(ui, widget(&hud, &["BeltPopupArrow"]));
    if let Some(file) = arrow.get("filename").and_then(Value::as_str)
        && let Some(s) = ui.sheet(file)
    {
        let r = sprite_rect(ui, &s, at(ui, o, offset(&arrow)), rect_scale(&arrow));
        let resp = ui.interact(id(&["lower_hud", "BeltPopupArrow"]), r, true);
        ui.image_in(&s, 0, r, [1.; 4]);
        ev.belt_arrow = resp.clicked;
    }
    if let Some(belt) = BeltLayout::from_layout(&hud, &ui.assets.profile) {
        let label = fields(ui, widget(&hud, &["Belt", "HotkeyLabelTemplate"]));
        for slot in 0..COLUMNS {
            let cell = belt.cell_rect(ui, slot);
            let i = usize::from(slot);
            if let Some(icon) = hud_state.belt[i]
                && let Some(s) = ui.sheet(layout_name(icon.sheet))
            {
                ui.image_in(&s, icon.frame, belt.item_rect(ui, cell, &s), [1.; 4]);
            }
            if let Some(key) = hud_state.belt_hotkeys[i].filter(|k| !k.trim().is_empty()) {
                let [x_pad, y_pad] = belt.cell_padding;
                ui.push_clip(Rect::new(cell.x, cell.y, cell.w + ui.px(x_pad), cell.h + ui.px(y_pad)));
                // The installed belt template starts the label near the bottom-left of the cell.
                hotkey_at(ui, key, &label, cell, 1.);
                ui.pop_clip();
            }
            if let Some(count) = hud_state.belt_counts[i].filter(|&n| n > 1) {
                crate::inventory::draw_quantity_badge(ui, cell, u32::from(count));
            }
        }
    }

    // ---- level-up buttons
    for (name, shown) in [("StatUp", hud_state.stat_points), ("SkillUp", hud_state.skill_points), ("QuestAlert", hud_state.new_quest)] {
        if !shown {
            continue;
        }
        let f = fields(ui, widget(&hud, &[name]));
        let Some(file) = f.get("filename").and_then(Value::as_str) else { continue };
        let Some(s) = ui.sheet(file) else { continue };
        let mut off = offset(&f);
        if hud_state.left_panel_open && f.get("leftPanelOffset").is_some() {
            off[0] += xy(&f, "leftPanelOffset")[0];
        }
        if hud_state.right_panel_open && f.get("rightPanelOffset").is_some() {
            off[0] += xy(&f, "rightPanelOffset")[0];
        }
        if name == "QuestAlert" && hud_state.stat_points {
            let d = xy(&f, "newStatsButtonOverlapOffset");
            off = [off[0] + d[0], off[1] + d[1]];
        }
        let r = sprite_rect(ui, &s, at(ui, o, off), rect_scale(&f));
        let clicked = button(ui, name, &s, r, r, [0, 1, frame_of(&f, "hoveredFrame", 3)]);
        match name {
            "StatUp" => ev.stat_up = clicked,
            "SkillUp" => ev.skill_up = clicked,
            _ => ev.quest_alert = clicked,
        }
        if let Some(text) = f.get("labels").and_then(Value::as_array).and_then(|l| l.first()).and_then(Value::as_str) {
            let text = ui.assets.text(text);
            let lf = fields(ui, widget(&hud, &[name, "Label"]));
            late_texts.push((text, lf, r));
        }
    }

    for (text, f, parent) in late_texts {
        text_at(ui, &text, &f, parent);
    }
    ev
}

/// The Display Active Skill Bindings row (`SkillBindTemplate`, see [`crate::skill_binds`]) of the
/// bound skills in hotkey order, each with its key (`HotkeyText`) and quantity (`QuantityText`). Display only.
/// Placement (HYPOTHESIS, as in `skill_binds`): the template rect is the first button, the next ones follow at the
/// icon's drawn width without a gap, `skillsOnRow` per row, further rows stack upwards.
pub fn draw_skill_binds(ui: &mut Ui<'_>, binds: &[SkillSlot<'_>]) {
    if binds.is_empty() {
        return;
    }
    if ui.mode.is_classic() {
        let hud: Arc<Value> = ui.assets.layout(Panel::HUD_PANEL_CLASSIC);
        let Some(panel) = Panel::from_layout_for_mode(&hud, ui.mode) else { return };
        let Some(sb_node) = widget(&hud, &["SkillBindTemplate"]) else { return };
        let profile = ui.assets.profile_for(ui.mode);
        let f = fields_with(profile, Some(sb_node));
        if f.is_null() {
            return;
        }
        let transform = panel.transform_for_ui(ui);
        let per_row = hud["fields"]["skillsOnRow"].as_u64().filter(|&n| n > 0).unwrap_or(13) as usize;
        let sb_off = offset(&f);
        let scale = rect_scale(&f);
        let hotkey_spec = TextSpec::from_hotkey_in_mode(&fields_with(profile, widget(&hud, &["SkillBindTemplate", "HotkeyText"])), scale, ui.mode);
        let quantity_spec = TextSpec::from_quantity_in_mode(&fields_with(profile, widget(&hud, &["SkillBindTemplate", "QuantityText"])), ui.mode);
        let mut labels = Vec::with_capacity(binds.len());
        for (i, slot) in binds.iter().enumerate() {
            let Some(icon) = slot.icon else { continue };
            let Some(s) = resolve_classic_skill_sheet(ui, icon.sheet, &f) else { continue };
            let (fw, fh) = s.frame_size(icon.frame);
            let (col, row) = ((i % per_row) as f32, (i / per_row) as f32);
            let r = transform.rect(LRect {
                x: sb_off[0] + col * fw as f32 * scale,
                y: sb_off[1] - row * fh as f32 * scale,
                w: fw as f32 * scale,
                h: fh as f32 * scale,
            });
            ui.image_in(&s, icon.frame, r, slot_tint(slot));
            labels.push((slot, r));
        }
        for (slot, r) in labels {
            if let Some(key) = slot.hotkey.filter(|k| !k.trim().is_empty()) {
                hotkey_spec.draw(ui, key, r);
            }
            if let Some(q) = slot.quantity {
                quantity_spec.draw(ui, &q.to_string(), r);
            }
        }
        return;
    }
    if ui_hud_cache_on() {
        let cache = LowerHudCache::get(ui.assets);
        let (Some(panel), Some(sb)) = (cache.panel, cache.skill_bind.as_ref()) else { return };
        let o = panel.origin(ui.w, ui.h, ui.scale);
        let p = at(ui, o, sb.offset);
        let mut labels = Vec::with_capacity(binds.len());
        for (i, slot) in binds.iter().enumerate() {
            let Some(icon) = slot.icon else { continue };
            let Some(s) = ui.sheet(layout_name(icon.sheet)) else { continue };
            let first = sprite_rect(ui, &s, p, sb.scale);
            let (col, row) = ((i % sb.per_row) as f32, (i / sb.per_row) as f32);
            let r = Rect::new(first.x + col * first.w, first.y - row * first.h, first.w, first.h);
            ui.image_in(&s, icon.frame, r, slot_tint(slot));
            labels.push((slot, r));
        }
        for (slot, r) in labels {
            if let Some(key) = slot.hotkey.filter(|k| !k.trim().is_empty()) {
                sb.hotkey.draw(ui, key, r);
            }
            if let Some(q) = slot.quantity {
                sb.quantity.draw(ui, &q.to_string(), r);
            }
        }
        return;
    }
    let hud: Arc<Value> = ui.assets.layout(HUD_PANEL);
    let Some(panel) = Panel::from_layout(&hud) else { return };
    let o = panel.origin(ui.w, ui.h, ui.scale);
    let per_row = hud["fields"]["skillsOnRow"].as_u64().filter(|&n| n > 0).unwrap_or(13) as usize;
    let f = fields(ui, widget(&hud, &["SkillBindTemplate"]));
    if f.is_null() {
        return;
    }
    let p = at(ui, o, offset(&f));
    let (hotkey_f, quantity_f) = (fields(ui, widget(&hud, &["SkillBindTemplate", "HotkeyText"])), fields(ui, widget(&hud, &["SkillBindTemplate", "QuantityText"])));
    // Every icon first, then the labels, so the next button's icon does not cover a label that
    // reaches past its own button (observed in a GPU frame). The positions are unchanged.
    let mut labels = Vec::new();
    for (i, slot) in binds.iter().enumerate() {
        let Some(icon) = slot.icon else { continue };
        let Some(s) = ui.sheet(layout_name(icon.sheet)) else { continue };
        let first = sprite_rect(ui, &s, p, rect_scale(&f));
        let (col, row) = ((i % per_row) as f32, (i / per_row) as f32);
        let r = Rect::new(first.x + col * first.w, first.y - row * first.h, first.w, first.h);
        ui.image_in(&s, icon.frame, r, slot_tint(slot)); // Red when unusable
        labels.push((slot, r));
    }
    for (slot, r) in labels {
        if let Some(key) = slot.hotkey.filter(|k| !k.trim().is_empty()) {
            hotkey_at(ui, key, &hotkey_f, r, rect_scale(&f)); // Top-right placement matches the retail skill bar.
        }
        if let Some(q) = slot.quantity {
            text_at(ui, &q.to_string(), &quantity_f, r);
        }
    }
}

fn fields_with(profile: &Profile, node: Option<&Value>) -> Value {
    node.and_then(|n| n.get("fields")).map_or(Value::Null, |f| profile.resolve(f))
}

fn numbers_of(v: Option<&Value>) -> Vec<f32> {
    v.and_then(Value::as_array)
        .map_or_else(Vec::new, |a| a.iter().filter_map(|x| jsonc::num(Some(x))).collect())
}

fn path_stem_lower(path: &str) -> &str {
    let tail = path.rsplit(['/', '\\']).next().unwrap_or(path);
    tail.strip_suffix(".sprite")
        .or_else(|| tail.strip_suffix(".dc6"))
        .or_else(|| tail.strip_suffix(".SPRITE"))
        .or_else(|| tail.strip_suffix(".DC6"))
        .unwrap_or(tail)
}

pub(super) fn resolve_classic_skill_sheet(ui: &Ui<'_>, icon_sheet: &str, btn_f: &Value) -> Option<SheetRef> {
    if let Some(s) = ui.sheet(layout_name(icon_sheet)) {
        return Some(s);
    }
    let stem = path_stem_lower(icon_sheet);
    let from_btn = btn_f.get("skillIconFilenames").and_then(Value::as_array);
    let from_profile = ui.assets.var_for(ui.mode, "SkillIconFilenames");
    let candidates = from_btn.or_else(|| from_profile.as_array())?;
    for entry in candidates {
        if let Some(name) = entry.as_str()
            && path_stem_lower(name).eq_ignore_ascii_case(stem)
            && let Some(s) = ui.sheet(name)
        {
            return Some(s);
        }
    }
    None
}

fn classic_bar_spec(root_f: &Value, wide: bool) -> (Option<&str>, Vec<f32>) {
    let (bg_key, off_key) = if wide {
        ("background800", "background800Offsets")
    } else {
        ("background640", "background640Offsets")
    };
    (root_f.get(bg_key).and_then(Value::as_str), numbers_of(root_f.get(off_key)))
}

fn classic_container_widths(hud: &Value, profile: &Profile) -> (f32, f32, f32) {
    let width_of = |name: &str, fallback: f32| {
        let w = jsonc::rect_of(fields_with(profile, widget(hud, &[name])).get("rect")).w;
        if w > 0. { w } else { fallback }
    };
    (width_of("Left", 165.), width_of("Middle", 310.), width_of("Right", 165.))
}

fn classic_draw_bar(
    ui: &mut Ui<'_>,
    f: &Value,
    transform: PanelTransform,
    container_x: f32,
    fraction: Option<f32>,
    key: &str,
    values: Option<[u32; 2]>,
    frame: u32,
    fill_color: [f32; 4],
) {
    let wid = id(&["lower_hud", key]);
    let lr = jsonc::rect_of(f.get("rect"));
    let scale = rect_scale(f);
    let sheet = f.get("filename").and_then(Value::as_str).and_then(|file| ui.sheet(file));
    let (bw, bh) = if let Some(s) = sheet.as_ref() {
        let (fw, fh) = s.frame_size(frame.min(s.frames.saturating_sub(1)));
        (fw as f32 * scale, fh as f32 * scale)
    } else {
        (lr.w * scale, lr.h * scale)
    };
    if bw <= 0. || bh <= 0. {
        if ui.st.tip.is_some_and(|(hovered, _)| hovered == wid) {
            ui.st.tip = None;
        }
        return;
    }
    let r = transform.rect(LRect { x: container_x + lr.x, y: lr.y, w: bw, h: bh });
    if let Some(s) = sheet.as_ref() {
        bar_fill(ui, s, r, fraction, frame);
    } else if let Some(k) = fraction.filter(|k| k.is_finite() && *k > 0.).map(|k| k.min(1.)) {
        ui.fill(Rect::new(r.x, r.y, r.w * k, r.h), fill_color);
    }
    let hit = grow(r, ui, f.get("hitMargin"));
    if let Some((values, format)) = values.zip(ui.assets.strings.get(key)).filter(|_| hit.contains(ui.input.cursor)) {
        let text = bar_tip_text(format, key, values);
        let style = crate::options::tip_style(ui, f);
        ui.tooltip(wid, hit, &text, &style);
    } else if ui.st.tip.is_some_and(|(hovered, _)| hovered == wid) {
        ui.st.tip = None;
    }
}

fn classic_orb_frame(is_health: bool, poisoned: bool, frames: u32) -> u32 {
    if is_health {
        if poisoned && frames > 2 { 2 } else { 0 }
    } else if frames > 1 {
        1
    } else {
        0
    }
}

fn draw_classic_globe(
    ui: &mut Ui<'_>,
    profile: &Profile,
    ball_node: Option<&Value>,
    overlay_name: &str,
    transform: PanelTransform,
    container_x: f32,
    is_health: bool,
    res: Resource,
    preview: Option<f32>,
    poisoned: bool,
) -> Option<(Rect, Value)> {
    let ball_f = fields_with(profile, ball_node);
    if ball_f.is_null() {
        return None;
    }
    let ball_off = offset(&ball_f);
    let raw_r = jsonc::rect_of(ball_f.get("rect"));
    let ball_sheet = ball_f.get("filename").and_then(Value::as_str).and_then(|f| ui.sheet(f));
    let frame = ball_sheet
        .as_ref()
        .map_or(0, |s| classic_orb_frame(is_health, poisoned, s.frames));
    let (bw, bh) = if raw_r.w > 0. && raw_r.h > 0. {
        (raw_r.w, raw_r.h)
    } else if let Some(s) = ball_sheet.as_ref() {
        let (fw, fh) = s.frame_size(frame);
        (fw as f32, fh as f32)
    } else {
        (80., 80.)
    };
    let bx = container_x + ball_off[0];
    let by = ball_off[1];
    let br = transform.rect(LRect { x: bx, y: by, w: bw, h: bh });

    if let (Some(fraction), Some(s)) = (res.fraction(), ball_sheet.as_ref()) {
        let min_h = jsonc::num(ball_f.get("minLiquidHeight")).unwrap_or(0.);
        let default_alpha = if is_health { 0.35 } else { 0.5 };
        let preview_alpha = jsonc::num(ball_f.get("potionPreviewTransparency")).unwrap_or(default_alpha).clamp(0., 1.);
        draw_orb_preview(ui, s, frame, br, fraction, preview, min_h, preview_alpha, !is_health, None);
        let fh = s.frame_size(frame).1 as f32;
        if fraction > 0. && fh > 0. {
            let rows = liquid_rows(fraction, fh, min_h);
            let h = br.h * (rows / fh);
            orb_image(ui, s.clone(), frame, rows, Rect::new(br.x, br.bottom() - h, br.w, h), None);
        }
    }

    let ov_f = fields_with(profile, ball_node.and_then(|b| widget(b, &[overlay_name])));
    if let Some(ov_sheet) = ov_f.get("filename").and_then(Value::as_str).and_then(|f| ui.sheet(f)) {
        let ov_frame = frame_of(&ov_f, "frame", u32::from(!is_health));
        let ov_off = offset(&ov_f);
        let (ow, oh) = ov_sheet.frame_size(ov_frame);
        let ov_rect = transform.rect(LRect { x: bx + ov_off[0], y: by + ov_off[1], w: ow as f32, h: oh as f32 });
        ui.image_in(&ov_sheet, ov_frame, ov_rect, [1.; 4]);
    }
    Some((br, ball_f))
}

fn draw_classic_orbs(ui: &mut Ui<'_>, life: Resource, mana: Resource, poisoned: bool) {
    let hud: Arc<Value> = ui.assets.layout(Panel::HUD_PANEL_CLASSIC);
    let Some(panel) = Panel::from_layout_for_mode(&hud, ui.mode) else { return };
    let profile = ui.assets.profile_for(ui.mode);
    let root_f = fields_with(profile, widget(&hud, &["HUDPanel"]));
    let transform = panel.transform_for_ui(ui);
    let wide = classic_is_wide(ui.mode);
    let (bg_name, offsets) = classic_bar_spec(&root_f, wide);
    if let Some(sheet) = bg_name.and_then(|n| ui.sheet(n)) {
        for idx in [0usize, offsets.len().saturating_sub(1)] {
            if let Some(&x_off) = offsets.get(idx) {
                let (fw, fh) = sheet.frame_size(idx as u32);
                let r = transform.rect(LRect { x: x_off, y: panel.rect.h - fh as f32, w: fw as f32, h: fh as f32 });
                ui.image_in(&sheet, idx as u32, r, [1.; 4]);
            }
        }
    }
    let (_, _, right_w) = classic_container_widths(&hud, profile);
    let left_node = widget(&hud, &["Left"]);
    let right_node = widget(&hud, &["Right"]);
    let right_x = panel.rect.w - right_w;
    let health_node = left_node.and_then(|c| widget(c, &["HealthBall"])).or_else(|| widget(&hud, &["HealthBall"]));
    let mana_node = right_node.and_then(|c| widget(c, &["ManaBall"])).or_else(|| widget(&hud, &["ManaBall"]));
    let _ = draw_classic_globe(ui, profile, health_node, "HealthBallOverlay", transform, 0., true, life, None, poisoned);
    let _ = draw_classic_globe(ui, profile, mana_node, "ManaBallOverlay", transform, right_x, false, mana, None, false);
}

fn draw_classic_resource_bars(ui: &mut Ui<'_>, experience: Option<f32>, stamina: Resource) {
    let hud: Arc<Value> = ui.assets.layout(Panel::HUD_PANEL_CLASSIC);
    let Some(panel) = Panel::from_layout_for_mode(&hud, ui.mode) else { return };
    let profile = ui.assets.profile_for(ui.mode);
    let transform = panel.transform_for_ui(ui);
    let (_, middle_w, _) = classic_container_widths(&hud, profile);
    let middle_node = widget(&hud, &["Middle"]);
    let middle_x = if middle_node.is_some() { (panel.rect.w - middle_w) * 0.5 } else { 0. };
    let exp_f = fields_with(profile, middle_node.and_then(|m| widget(m, &["ExpBar"])).or_else(|| widget(&hud, &["ExpBar"])));
    let stam_f = fields_with(profile, middle_node.and_then(|m| widget(m, &["StaminaBar"])).or_else(|| widget(&hud, &["StaminaBar"])));
    let stam_alpha = jsonc::num(stam_f.get("transparency")).unwrap_or(0.75).clamp(0., 1.);
    classic_draw_bar(ui, &exp_f, transform, middle_x, experience, "TooltipHUDExperienceBar", None, 0, [1., 1., 1., 1.]);
    classic_draw_bar(ui, &stam_f, transform, middle_x, stamina.fraction(), "panelstamina", None, 0, [0.78, 0.65, 0.22, stam_alpha]);
}

/// Match an optional right-bottom belt count overlay widget inside `Middle` for belt column `slot` by geometry.
fn classic_belt_counter_overlay(middle_node: Option<&Value>, profile: &Profile, cell_x: f32, cell_y: f32, mode: UiMode) -> Option<(LRect, Style)> {
    let children = middle_node?.get("children")?.as_array()?;
    let mut fallback = None;
    for child in children {
        if child.get("type").and_then(Value::as_str) != Some("TextBoxWidget") {
            continue;
        }
        let f = fields_with(profile, Some(child));
        let r = jsonc::rect_of(f.get("rect"));
        if (r.x - cell_x).abs() > 2. || (r.y - cell_y).abs() > 2. || r.w <= 0. || r.h <= 0. {
            continue;
        }
        let style = crate::hud::widget_text_style(&f, mode);
        if style.h == HAlign::Right && style.v == VAlign::Bottom {
            let bright_neutral = style.color[0] > 0.9 && style.color[1] > 0.9 && style.color[2] > 0.9;
            if bright_neutral {
                return Some((r, style));
            }
            if fallback.is_none() {
                fallback = Some((r, style));
            }
        }
    }
    fallback
}

fn draw_lower_classic(ui: &mut Ui<'_>, hud_state: &LowerHud<'_>) -> HudEvents {
    let hud: Arc<Value> = ui.assets.layout(Panel::HUD_PANEL_CLASSIC);
    let mut ev = HudEvents::default();
    let Some(panel) = Panel::from_layout_for_mode(&hud, ui.mode) else { return ev };
    let profile = ui.assets.profile_for(ui.mode);
    let root_f = fields_with(profile, widget(&hud, &["HUDPanel"]));
    let transform = panel.transform_for_ui(ui);
    let wide = classic_is_wide(ui.mode);
    let bar_w = panel.rect.w;
    let bar_h = panel.rect.h;
    let mut late_texts: Vec<(String, TextSpec, Rect)> = Vec::new();

    // Solid black backing behind the lower classic bar.
    let solid_h = jsonc::num(root_f.get("solidFillHeight")).unwrap_or(0.);
    if solid_h > 0. {
        ui.fill(transform.rect(LRect { x: 0., y: bar_h - solid_h, w: bar_w, h: solid_h }), [0., 0., 0., 1.]);
    }

    // Consume dead-space clicks on the lower bar before interactive widgets claim priority.
    let catcher_f = fields_with(profile, widget(&hud, &["BGClickCatcher"]));
    if !catcher_f.is_null() {
        let cr = jsonc::rect_of(catcher_f.get("rect"));
        let clamped = LRect { x: 0., y: cr.y, w: bar_w, h: (bar_h - cr.y).max(0.) };
        let _ = ui.interact(id(&["lower_hud", "BGClickCatcher"]), transform.rect(clamped), true);
    }

    // Multi-piece resolution-switched DC6 bar (`PANEL/800ctrlpnl7` or `PANEL/ctrlpnl7`).
    let (bg_name, offsets) = classic_bar_spec(&root_f, wide);
    if let Some(sheet) = bg_name.and_then(|n| ui.sheet(n)) {
        for (idx, &x_off) in offsets.iter().enumerate() {
            let (fw, fh) = sheet.frame_size(idx as u32);
            let piece = LRect { x: x_off, y: bar_h - fh as f32, w: fw as f32, h: fh as f32 };
            ui.image_in(&sheet, idx as u32, transform.rect(piece), [1.; 4]);
        }
    }

    let (_, middle_w, right_w) = classic_container_widths(&hud, profile);
    let left_node = widget(&hud, &["Left"]);
    let middle_node = widget(&hud, &["Middle"]);
    let right_node = widget(&hud, &["Right"]);
    let left_x = 0.0f32;
    let middle_x = if middle_node.is_some() { (bar_w - middle_w) * 0.5 } else { 0. };
    let right_x = if right_node.is_some() { bar_w - right_w } else { 0. };

    // Classic Health & Mana orbs (`PANEL/hlthmana` + `PANEL/overlap`).
    let health_node = left_node.and_then(|c| widget(c, &["HealthBall"])).or_else(|| widget(&hud, &["HealthBall"]));
    let mana_node = right_node.and_then(|c| widget(c, &["ManaBall"])).or_else(|| widget(&hud, &["ManaBall"]));
    for (idx, (node, cx, name, overlay_name, string_key, res, preview)) in [
        (health_node, left_x, "HealthBall", "HealthBallOverlay", "panelhealth", hud_state.life, hud_state.life_preview),
        (mana_node, right_x, "ManaBall", "ManaBallOverlay", "panelmana", hud_state.mana, hud_state.mana_preview),
    ]
    .into_iter()
    .enumerate()
    {
        let Some((br, _)) = draw_classic_globe(ui, profile, node, overlay_name, transform, cx, idx == 0, res, preview, hud_state.poisoned) else {
            continue;
        };
        if hud_globe_pin_on() {
            let resp = ui.interact(id(&["lower_hud", name]), br, true);
            if resp.clicked {
                ev.globe_toggle = true;
                if idx == 0 {
                    ev.life_globe_toggle = true;
                } else {
                    ev.mana_globe_toggle = true;
                }
            }
        }
        let always_this = hud_state.always_show_values
            || if idx == 0 { hud_state.always_show_life_value } else { hud_state.always_show_mana_value };
        if (always_this || br.contains(ui.input.cursor))
            && let (Some(cur), Some(max)) = (res.current, res.maximum)
            && let Some(fmt) = ui.assets.strings.get(string_key).cloned()
        {
            let val_f = fields_with(profile, node.and_then(|n| widget(n, &["ValueDisplay"])));
            late_texts.push((printf(&fmt, &[cur.to_string(), max.to_string()]), TextSpec::from_fields_in_mode(&val_f, ui.mode), br));
        }
    }

    // Left & Right classic 48x48 skill buttons (`$SkillIconFilenames`).
    let left_skill_node = left_node.and_then(|c| widget(c, &["LeftSkillButton"])).or_else(|| widget(&hud, &["LeftSkillButton"]));
    let right_skill_node = right_node.and_then(|c| widget(c, &["RightSkillButton"])).or_else(|| widget(&hud, &["RightSkillButton"]));
    for (idx, (node, cx, name, slot)) in [
        (left_skill_node, left_x, "LeftSkillButton", hud_state.left_skill),
        (right_skill_node, right_x, "RightSkillButton", hud_state.right_skill),
    ]
    .into_iter()
    .enumerate()
    {
        let f = fields_with(profile, node);
        if f.is_null() {
            continue;
        }
        let Some(icon) = slot.icon else { continue };
        let Some(s) = resolve_classic_skill_sheet(ui, icon.sheet, &f) else { continue };
        let off = offset(&f);
        let scale = rect_scale(&f);
        let (fw, fh) = s.frame_size(icon.frame);
        let r = transform.rect(LRect { x: cx + off[0], y: off[1], w: fw as f32 * scale, h: fh as f32 * scale });
        let resp = ui.interact(id(&["lower_hud", name]), r, true);
        ui.image_in(&s, icon.frame, r, slot_tint(&slot));
        if resp.clicked {
            if idx == 0 { ev.left_skill = true } else { ev.right_skill = true }
        }
        if resp.hovered {
            ev.skill_hover = Some((if idx == 0 { super::Side::Left } else { super::Side::Right }, r));
        }
        if let Some(key) = slot.hotkey.filter(|k| !k.trim().is_empty()) {
            let ht = fields_with(profile, node.and_then(|n| widget(n, &["HotkeyText"])));
            TextSpec::from_hotkey_in_mode(&ht, scale, ui.mode).draw(ui, key, r);
        }
        if let Some(q) = slot.quantity {
            let qt = fields_with(profile, node.and_then(|n| widget(n, &["QuantityText"])));
            TextSpec::from_quantity_in_mode(&qt, ui.mode).draw(ui, &q.to_string(), r);
        }
    }

    // Middle widgets: ExpBar, RunButton, StaminaBar, MiniMenuToggle, Belt.
    let mid_child = |name: &str| middle_node.and_then(|m| widget(m, &[name])).or_else(|| widget(&hud, &[name]));

    let exp_f = fields_with(profile, mid_child("ExpBar"));
    classic_draw_bar(ui, &exp_f, transform, middle_x, hud_state.experience, "TooltipHUDExperienceBar", hud_state.experience_points, 0, [1., 1., 1., 1.]);

    let run_f = fields_with(profile, mid_child("RunButton"));
    if let Some(file) = run_f.get("filename").and_then(Value::as_str)
        && let Some(s) = ui.sheet(file)
    {
        let off = offset(&run_f);
        let scale = rect_scale(&run_f);
        let frames = if run_f.get("activeNormalFrame").is_some() {
            let p = if hud_state.running { "active" } else { "inactive" };
            let base = if hud_state.running { 3 } else { 0 };
            [
                frame_of(&run_f, &format!("{p}NormalFrame"), base),
                frame_of(&run_f, &format!("{p}PressedFrame"), base + 1),
                frame_of(&run_f, &format!("{p}HoveredFrame"), base + 2),
            ]
        } else if hud_state.running {
            [2, 3, 2]
        } else {
            [0, 1, 0]
        };
        let (fw, fh) = s.frame_size(frames[0]);
        let r = transform.rect(LRect { x: middle_x + off[0], y: off[1], w: fw as f32 * scale, h: fh as f32 * scale });
        ev.run_toggle = button(ui, "RunButton", &s, r, grow(r, ui, run_f.get("hitMargin")), frames);
    }

    let stam_f = fields_with(profile, mid_child("StaminaBar"));
    let stamina_values = hud_state.stamina.current.zip(hud_state.stamina.maximum).map(|(c, m)| [c, m.get()]);
    let stamina_fill = hud_state.stamina_fill.or_else(|| hud_state.stamina.fraction());
    let stamina_frame = if hud_state.stamina_potion { STAMINA_POTION_FRAME } else { 0 };
    let stam_alpha = jsonc::num(stam_f.get("transparency")).unwrap_or(0.75).clamp(0., 1.);
    let stam_color = if hud_state.stamina_potion { [0.35, 0.48, 0.90, stam_alpha] } else { [0.78, 0.65, 0.22, stam_alpha] };
    classic_draw_bar(ui, &stam_f, transform, middle_x, stamina_fill, "panelstamina", stamina_values, stamina_frame, stam_color);

    let mm_f = fields_with(profile, mid_child("MiniMenuToggle"));
    if let Some(file) = mm_f.get("filename").and_then(Value::as_str)
        && let Some(s) = ui.sheet(file)
    {
        let off = offset(&mm_f);
        let scale = rect_scale(&mm_f);
        let frames = if hud_state.mini_menu_open { [2, 3, 2] } else { [0, 1, 0] };
        let (fw, fh) = s.frame_size(frames[0]);
        let r = transform.rect(LRect { x: middle_x + off[0], y: off[1], w: fw as f32 * scale, h: fh as f32 * scale });
        ev.mini_menu_toggle = button(ui, "MiniMenuToggle", &s, r, r, frames);
        let tip_key = if hud_state.mini_menu_open { "openedTooltip" } else { "closedTooltip" };
        let wid = id(&["lower_hud", "MiniMenuToggle", "tip"]);
        if r.contains(ui.input.cursor)
            && let Some(raw) = mm_f.get(tip_key).and_then(Value::as_str)
        {
            let text = ui.assets.text(raw);
            let style = crate::options::tip_style(ui, &mm_f);
            ui.tooltip(wid, r, &text, &style);
        } else if ui.st.tip.is_some_and(|(hovered, _)| hovered == wid) {
            ui.st.tip = None;
        }
    }

    let belt_node = mid_child("Belt");
    if let Some(belt) = BeltLayout::from_layout_for_mode(&hud, profile, ui.mode) {
        let label_f = fields_with(profile, belt_node.and_then(|b| widget(b, &["HotkeyLabelTemplate"])));
        let label_spec = TextSpec::from_hotkey_in_mode(&label_f, 1., ui.mode);
        for slot in 0..COLUMNS {
            let i = usize::from(slot);
            let cell_local = belt.cell(slot);
            let cell = belt.cell_rect_raw(ui, slot);
            if let Some(icon) = hud_state.belt[i]
                && let Some(s) = ui.item_icon_or_sheet(icon.sheet).or_else(|| {
                    let trimmed = layout_name(icon.sheet);
                    (trimmed != icon.sheet && !trimmed.starts_with("items/")).then(|| ui.sheet(trimmed)).flatten()
                })
            {
                let (fw, fh) = s.frame_size(icon.frame);
                let dst = Rect::new(
                    cell.x + ui.px(belt.item_offset[0]),
                    cell.y + ui.px(belt.item_offset[1]),
                    ui.px(fw as f32),
                    ui.px(fh as f32),
                );
                ui.image_in(&s, icon.frame, dst, [1.; 4]);
            }
            if let Some(key) = hud_state.belt_hotkeys[i].filter(|k| !k.trim().is_empty()) {
                ui.push_clip(Rect::new(cell.x, cell.y, cell.w + ui.px(belt.cell_padding[0]), cell.h + ui.px(belt.cell_padding[1])));
                label_spec.draw(ui, key, cell);
                ui.pop_clip();
            }
            if let Some(count) = hud_state.belt_counts[i].filter(|&n| n > 1) {
                let local_x = cell_local[0] - middle_x;
                let local_y = cell_local[1];
                if let Some((ov_lr, ov_style)) = classic_belt_counter_overlay(middle_node, profile, local_x, local_y, ui.mode) {
                    let ov_r = transform.rect(LRect { x: middle_x + ov_lr.x, y: ov_lr.y, w: ov_lr.w, h: ov_lr.h });
                    ui.push_clip(ov_r);
                    ui.text(&count.to_string(), &ov_style, ov_r);
                    ui.pop_clip();
                } else {
                    let mut style = Style::new(crate::assets::Face::Exocet, 8.0, crate::style::WHITE)
                        .align(HAlign::Right, VAlign::Bottom);
                    style.shadow = Some(([0., 0., 0., 220. / 255.], [1., 1.]));
                    ui.push_clip(cell);
                    ui.text(&count.to_string(), &style, cell);
                    ui.pop_clip();
                }
            }
        }
    }

    // Level-up buttons (`PANEL/levelsocket` + `PANEL/level`).
    for (name, shown) in [("StatUp", hud_state.stat_points), ("SkillUp", hud_state.skill_points), ("QuestAlert", hud_state.new_quest)] {
        if !shown {
            continue;
        }
        let node = widget(&hud, &[name]);
        let f = fields_with(profile, node);
        let Some(file) = f.get("filename").and_then(Value::as_str) else { continue };
        let Some(s) = ui.sheet(file) else { continue };
        let mut off = match name {
            "StatUp" if !wide && root_f.get("statUpFloatingPos").is_some() => xy(&root_f, "statUpFloatingPos"),
            "SkillUp" if !wide && root_f.get("skillUpFloatingPos").is_some() => xy(&root_f, "skillUpFloatingPos"),
            "QuestAlert" => {
                let mut p = offset(&f);
                if wide && root_f.get("questAlert800Offset").is_some() {
                    let d = xy(&root_f, "questAlert800Offset");
                    p = [p[0] + d[0], p[1] + d[1]];
                }
                p
            }
            _ => offset(&f),
        };
        let is_floating = f.get("isFloating").and_then(Value::as_bool).unwrap_or(false)
            || (!wide && matches!(name, "StatUp" | "SkillUp"));
        if is_floating {
            if hud_state.left_panel_open && f.get("leftPanelOffset").is_some() {
                off[0] += xy(&f, "leftPanelOffset")[0];
                if wide && f.get("leftPanel800BonusOffset").is_some() {
                    off[0] += xy(&f, "leftPanel800BonusOffset")[0];
                }
            }
            if hud_state.right_panel_open && f.get("rightPanelOffset").is_some() {
                off[0] += xy(&f, "rightPanelOffset")[0];
            }
        }
        let scale = rect_scale(&f);
        if let Some(sock_file) = f.get("socketFilename").and_then(Value::as_str)
            && let Some(sock) = ui.sheet(sock_file)
        {
            let sock_off = xy(&f, "socketOffset");
            let (sw, sh) = sock.frame_size(0);
            let sr = transform.rect(LRect {
                x: off[0] + sock_off[0],
                y: off[1] + sock_off[1],
                w: sw as f32 * scale,
                h: sh as f32 * scale,
            });
            ui.image_in(&sock, 0, sr, [1.; 4]);
        }
        let (bw, bh) = s.frame_size(0);
        let r = transform.rect(LRect { x: off[0], y: off[1], w: bw as f32 * scale, h: bh as f32 * scale });
        let clicked = button(ui, name, &s, r, r, [0, 1, frame_of(&f, "hoveredFrame", 0)]);
        match name {
            "StatUp" => ev.stat_up = clicked,
            "SkillUp" => ev.skill_up = clicked,
            _ => ev.quest_alert = clicked,
        }
        if let Some(raw_label) = f.get("labels").and_then(Value::as_array).and_then(|l| l.first()).and_then(Value::as_str) {
            let text = ui.assets.text(raw_label);
            let lf = fields_with(profile, node.and_then(|n| widget(n, &["Label"])));
            late_texts.push((text, TextSpec::from_fields_in_mode(&lf, ui.mode), r));
        }
    }

    for (text, spec, parent) in late_texts {
        spec.draw(ui, &text, parent);
    }
    ev
}

#[cfg(test)]
mod liquid_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn test_hud() -> Value {
        use serde_json::json;
        // Both parents have a BallImage. Only one image has a sheet, the other supplies a tint.
        let globe = |name: &str, x: i32, image: Value| json!({
            "name": name, "fields": {"rect": {"x": x, "y": 10, "width": 348, "height": 350}},
            "children": [{"name": "BallImage", "fields": image}]
        });
        let mut life = globe("HealthBall", 10, json!({"fps": 24, "filename": "test_globe"}));
        life["fields"]["minLiquidHeight"] = json!(2);
        let mana = globe("ManaBall", 410, json!({"fps": 20, "hsvTransform": [-0.3333, -0.05, -0.05, 0.0]}));
        let menu = json!({
            "name": "MiniMenu", "fields": {"rect": {"x": 40, "y": 50}},
            "children": [{"name": "MiniMenuInventory", "fields": {"menu": "inventory", "rect": {"x": 212, "y": -6}}}]
        });
        let tree = json!({
            "name": "HUDPanel", "children": [life, mana, menu],
            "fields": {"rect": {"width": 2952, "height": 764, "x": -1454, "y": -412}, "anchor": {"x": 0.5, "y": 1}}
        });
        jsonc::parse(&tree.to_string()).unwrap()
    }

    #[test]
    fn panel_and_widget_offsets_follow_the_installed_layout() {
        let hud = test_hud();
        let p = Panel::from_layout(&hud).unwrap();
        // 1080p: half a layout unit per pixel
        assert_eq!(p.origin(1920., 1080., 0.5), [960. - 727., 1080. - 206.]);
        assert_eq!(p.bounds(3840., 2160., 1.), Rect::new(1920. - 1454., 2160. - 412., 2952., 764.));
        let inv = widget(&hud, &["MiniMenu", "MiniMenuInventory"]).unwrap();
        assert_eq!(offset(&inv["fields"]), [212., -6.]);
        // the second BallImage is the mana one (lookup below its own globe)
        assert_eq!(widget(&hud, &["ManaBall", "BallImage"]).unwrap()["fields"]["fps"], 20);
        assert_eq!(hsv_of(&widget(&hud, &["ManaBall", "BallImage"]).unwrap()["fields"], "hsvTransform"), Some([-0.3333, -0.05, -0.05]));
        assert_eq!(MiniMenu::from_source("questLog"), Some(MiniMenu::QuestLog));
        assert_eq!(MiniMenu::from_source("shop"), None);
    }

    #[test]
    fn globe_keeps_rows_from_the_bottom_with_the_minimum_height() {
        assert_eq!(liquid_rows(0.5, 350., 2.), 175.);
        assert_eq!(liquid_rows(0.001, 350., 2.), 2., "minLiquidHeight while above zero");
        assert_eq!(liquid_rows(0., 350., 2.), 0.);
        assert_eq!(liquid_rows(1.5, 350., 2.), 350.);
    }

    #[test]
    fn bar_tip_groups_the_exp_digits_on_every_path() {
        assert_eq!(bar_tip_text("Experience: %s / %s", "TooltipHUDExperienceBar", [3_520_485_254, 0]), "Experience: 3,520,485,254 / 0");
        assert_eq!(bar_tip_text("Stamina: %d / %d", "panelstamina", [1500, 2000]), "Stamina: 1500 / 2000");
    }

    #[test]
    fn printf_fills_the_game_strings() {
        assert_eq!(printf("Life: %d / %d", &["36".into(), "52".into()]), "Life: 36 / 52");
        assert_eq!(printf("Stamina: %d / %d", &["0".into(), "100".into()]), "Stamina: 0 / 100");
        assert_eq!(printf("Experience: %s / %s", &["750".into(), "1500".into()]), "Experience: 750 / 1500");
        assert_eq!(printf("100%", &[]), "100%");
    }

    /// The installed layout and sprites: every element resolves and draws inside the panel at 1080p.
    #[test]
    fn installed_lower_hud_draws_every_supported_part() {
        use crate::{assets::{Assets, GameReader}, text::Fonts, ui::{Input, UiState}};
        let reader = GameReader::new().expect("the installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mut st = UiState::default();
        let input = Input::default();
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080);
        let bounds = panel_bounds(&ui).expect("installed HUD panel");
        let state = LowerHud {
            life: Resource { current: Some(36), maximum: std::num::NonZeroU32::new(52) },
            mana: Resource { current: Some(18), maximum: std::num::NonZeroU32::new(36) },
            stamina: Resource { current: Some(80), maximum: std::num::NonZeroU32::new(100) },
            experience: Some(0.4),
            stat_points: true,
            always_show_values: true,
            belt_hotkeys: [Some("1"), Some("2"), Some("3"), Some("4")],
            ..Default::default()
        };
        let ev = draw_lower(&mut ui, &state);
        assert_eq!(ev, HudEvents::default());
        let (list, _, _) = ui.finish();
        // D2R_LOWER_HUD_DUMP=<file.png>: the CPU raster of this frame on dark grey (evidence image)
        if let Ok(out) = std::env::var("D2R_LOWER_HUD_DUMP") {
            let mut px = [64u8, 64, 64, 255].repeat(1920 * 1080);
            crate::draw::raster(&list, &fonts.atlas, &mut px, 1920, 1080);
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&out).unwrap()), 1920, 1080);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&px).unwrap();
        }
        let missing = assets.missing.borrow().clone();
        assert!(missing.iter().all(|m| !m.contains("HUD_02") && !m.contains("hudpanelhd")), "{missing:?}");
        // 2 globes + 2 edges + front panel + exp + 7 menu + run + stamina + arrow + StatUp at least
        assert!(list.quads.len() >= 17, "{}", list.quads.len());
        for q in &list.quads {
            let [x, _, w, _] = q.dst;
            assert!(x >= bounds.x - 1. && x + w <= bounds.right() + 1., "{:?} outside {bounds:?}", q.dst);
        }

        check_bar_tooltips_and_globe_reset(&assets, &mut fonts, &mut st);
        check_progress_bar_crops(&assets, &mut fonts, &mut st);
        check_viewer_resource_bar_seam(&assets, &mut fonts, &mut st);
    }

    fn check_viewer_resource_bar_seam(assets: &crate::assets::Assets, fonts: &mut crate::text::Fonts, st: &mut crate::ui::UiState) {
        use crate::{draw::Tex, ui::Input};
        let input = Input::default();
        let mut frame = |experience, stamina| {
            let mut ui = Ui::new(assets, fonts, &input, st, 1920, 1080);
            draw_orbs(&mut ui, Resource::default(), Resource::default());
            draw_resource_bars(&mut ui, experience, stamina);
            ui.finish().0
        };
        let named = |quad: &crate::draw::Quad, file: &str| matches!(&quad.tex, Tex::Sheet(s) if s.name.ends_with(file));
        let empty = frame(None, Resource::default());
        assert_eq!(empty.quads.len(), 4, "two wings and two tracks");
        assert!(empty.quads.iter().all(|q| named(q, "/front_panel.sprite")));
        let [_, _, xp, run] = empty.quads.as_slice() else { unreachable!() };
        assert_eq!(xp.dst, [580., 991., 764., 10.]);
        assert_eq!(run.dst, [615.5, 1020., 216.5, 8.5]);
        for (i, a) in empty.quads.iter().enumerate() {
            let a = Rect::new(a.dst[0], a.dst[1], a.dst[2], a.dst[3]);
            for b in &empty.quads[..i] {
                let overlap = a.intersect(&Rect::new(b.dst[0], b.dst[1], b.dst[2], b.dst[3]));
                assert!(overlap.w == 0. || overlap.h == 0., "the two painters share no front-panel area");
            }
        }
        let stamina = Resource { current: Some(75), maximum: std::num::NonZeroU32::new(100) };
        let filled = frame(Some(0.25), stamina);
        assert_eq!(filled.quads.len(), 6, "two original fills and nothing interactive");
        let xp = filled.quads.iter().find(|q| named(q, "/experience_bar.sprite")).unwrap();
        let stamina = filled.quads.iter().find(|q| named(q, "/stamina_bar.sprite")).unwrap();
        assert_eq!(xp.src, [0., 0., 382., 20.]);
        assert_eq!(xp.dst[2], 191.);
        assert_eq!(stamina.src, [0., 0., 324.75, 17.]);
        assert_eq!(stamina.dst[2], 162.375);
    }

    fn check_progress_bar_crops(assets: &crate::assets::Assets, fonts: &mut crate::text::Fonts, st: &mut crate::ui::UiState) {
        use crate::{draw::Tex, ui::Input};

        let layout = assets.layout(HUD_PANEL);
        let [x, y] = Panel::from_layout(&layout).unwrap().origin(1920., 1080., 0.5);
        let cases = [
            (None, None, 0., 0.),
            (Some(0.), Some(0.), 0., 0.),
            (Some(0.25), Some(0.25), 0.25, 0.25),
            (Some(0.50), Some(0.50), 0.50, 0.50),
            (Some(0.75), Some(0.75), 0.75, 0.75),
            (Some(1.), Some(1.), 1., 1.),
            (Some(0.25), Some(0.75), 0.25, 0.75),
            (Some(1.5), Some(f32::NAN), 1., 0.),
        ];
        let mut original_track = None;
        for (experience, stamina_fill, xp, stamina) in cases {
            for (left_panel_open, right_panel_open) in [(false, false), (true, true)] {
                let input = Input { cursor: [-1., -1.], ..Default::default() };
                let mut ui = Ui::new(assets, fonts, &input, st, 1920, 1080);
                draw_lower(&mut ui, &LowerHud { experience, stamina_fill, left_panel_open, right_panel_open, ..Default::default() });
                let (list, _, _) = ui.finish();
                let mut bars = list.quads.iter().enumerate().filter_map(|(i, quad)| match &quad.tex {
                    Tex::Sheet(sheet) => Some((i, sheet.name.as_str(), quad)),
                    _ => None,
                });
                let (track, _, panel) = bars.find(|(_, name, _)| name.ends_with("/front_panel.sprite")).unwrap();
                assert_eq!(panel.tint, [1.; 4]);
                assert_eq!(panel.dst, *original_track.get_or_insert(panel.dst));
                for (name, width, height, dx, dy, fraction) in [
                    ("/experience_bar.sprite", 1528., 20., 694., 234., xp),
                    ("/stamina_bar.sprite", 433., 17., 765., 292., stamina),
                ] {
                    let fill = list.quads.iter().enumerate().find(|(_, quad)| {
                        matches!(&quad.tex, Tex::Sheet(sheet) if sheet.name.ends_with(name))
                    });
                    if fraction == 0. {
                        assert!(fill.is_none(), "{name}: the original empty track remains");
                    } else {
                        let (i, fill) = fill.unwrap();
                        assert!(i > track);
                        assert_eq!(fill.src, [0., 0., width * fraction, height]);
                        assert_eq!(fill.dst, [x + 0.5 * dx, y + 0.5 * dy, 0.5 * width * fraction, 0.5 * height]);
                    }
                }
            }
        }
        // items: the stamina potion's state draws the installed sprite's blue frame, same crop and place; the
        // experience bar keeps frame 0
        let input = Input { cursor: [-1., -1.], ..Default::default() };
        let mut ui = Ui::new(assets, fonts, &input, st, 1920, 1080);
        draw_lower(&mut ui, &LowerHud { experience: Some(0.5), stamina_fill: Some(0.5), stamina_potion: true, ..Default::default() });
        let (list, _, _) = ui.finish();
        let quad = |name: &str| list.quads.iter().find_map(|quad| match &quad.tex {
            Tex::Sheet(sheet) if sheet.name.ends_with(name) => Some((sheet.clone(), quad)),
            _ => None,
        }).unwrap();
        let (sheet, fill) = quad("/stamina_bar.sprite");
        assert_eq!((sheet.frames, sheet.frame_w, sheet.h), (3, 433, 17), "installed stamina bar: yellow, red, blue");
        let blue = sheet.frame_rect(STAMINA_POTION_FRAME);
        assert!(blue[0] >= 2 * 433);
        assert_eq!(fill.src, [blue[0] as f32, 0., 433. * 0.5, 17.]);
        assert_eq!(fill.dst, [x + 0.5 * 765., y + 0.5 * 292., 0.5 * 433. * 0.5, 0.5 * 17.]);
        // the frame's mean colour is blue (module note), the first frame's yellow
        let mean = |frame: u32| {
            let r = sheet.frame_rect(frame);
            let (mut sum, mut n) = ([0u64; 3], 0u64);
            for py in 0..r[3] {
                for px in r[0]..r[0] + r[2] {
                    let o = ((py * sheet.strip_w + px) * 4) as usize;
                    if sheet.rgba[o + 3] > 200 {
                        for k in 0..3 {
                            sum[k] += u64::from(sheet.rgba[o + k]);
                        }
                        n += 1;
                    }
                }
            }
            sum.map(|s| s / n.max(1))
        };
        let (yellow, blue) = (mean(0), mean(STAMINA_POTION_FRAME));
        assert!(yellow[0] > yellow[2] + 100 && blue[2] > blue[0] + 40 && blue[2] > blue[1] + 40, "{yellow:?} {blue:?}");
        assert_eq!(quad("/experience_bar.sprite").1.src[0], 0.);
    }

    fn check_bar_tooltips_and_globe_reset(assets: &crate::assets::Assets, fonts: &mut crate::text::Fonts, st: &mut crate::ui::UiState) {
        use crate::{draw::{DrawList, Tex}, ui::Input};

        let layout = assets.layout(HUD_PANEL);
        let [x, y] = Panel::from_layout(&layout).unwrap().origin(1920., 1080., 0.5);
        // The sample points are above the filled sprites but inside their installed top margins.
        let exp = [x + (694. + 1000.) * 0.5, y + (234. - 10.) * 0.5];
        let stamina = [x + (765. + 400.) * 0.5, y + (292. - 10.) * 0.5];
        let resource = |current, maximum| Resource { current: Some(current), maximum: std::num::NonZeroU32::new(maximum) };
        let known = LowerHud {
            life: resource(50, 100),
            mana: resource(25, 100),
            stamina: resource(0, 100),
            experience: Some(0.25),
            experience_points: Some([750, 1500]),
            ..Default::default()
        };
        let mut frame = |cursor, snapshot: LowerHud<'_>| {
            let input = Input { cursor, ..Default::default() };
            let mut ui = Ui::new(assets, fonts, &input, st, 1920, 1080);
            assert_eq!(draw_lower(&mut ui, &snapshot), HudEvents::default());
            let tip = ui.st.tip.map(|(wid, _)| wid);
            let (list, _, consumed) = ui.finish();
            assert!(!consumed);
            assert_eq!(list.quads.iter().any(|q| matches!(q.tex, Tex::Glyphs)), tip.is_some());
            (tip, list)
        };
        let globe_rows = |list: &DrawList| list.quads.iter().filter_map(|q| match &q.tex {
            Tex::Sheet(s) if s.name.contains("globe_health_man_idle") => Some(q.src[3]),
            _ => None,
        }).collect::<Vec<_>>();

        let (tip, partial) = frame(exp, known);
        assert_eq!(tip, Some(id(&["lower_hud", "TooltipHUDExperienceBar"])));
        assert_eq!(globe_rows(&partial), [175., 87.5]);
        // The experience fraction alone cannot recover the two displayed totals.
        assert_eq!(frame(exp, LowerHud { experience_points: None, ..known }).0, None);
        assert_eq!(frame([exp[0], exp[1] - 6.], known).0, None);
        // A zero stamina fill still has a tooltip in the full hover area.
        assert_eq!(frame(stamina, known).0, Some(id(&["lower_hud", "panelstamina"])));
        let partial_snapshot = LowerHud {
            stamina: Resource { maximum: None, ..known.stamina },
            mana: Resource { current: None, ..known.mana },
            ..known
        };
        let (tip, partial) = frame(stamina, partial_snapshot);
        assert_eq!(tip, None);
        assert_eq!(globe_rows(&partial), [175.]);
        let (tip, reset) = frame(stamina, LowerHud::default());
        assert_eq!(tip, None);
        assert!(globe_rows(&reset).is_empty());
        let restored = LowerHud { life: resource(0, 120), mana: resource(75, 75), ..known };
        assert_eq!(globe_rows(&frame([-1., -1.], restored).1), [350.]);
        let updated = LowerHud { life: resource(30, 120), mana: resource(75, 150), ..known };
        assert_eq!(globe_rows(&frame([-1., -1.], updated).1), [87.5, 175.]);
    }

    #[test]
    fn cached_lower_hud_matches_uncached() {
        use crate::{assets::{Assets, Sheet}, jsonc::Profile};
        let assets = Assets::synthetic(Profile::default(), vec![], Default::default());
        let parsed = test_hud();
        assets.insert_layout(HUD_PANEL, parsed.clone());
        assets.insert_sheet("test_globe", Sheet::solid("globe", 348, 350, 2, [255, 0, 0, 255]));
        let c1 = LowerHudCache::get(&assets);
        let c2 = LowerHudCache::get(&assets);
        assert!(Arc::ptr_eq(&c1, &c2), "second call reuses cached Arc");
        assert_eq!(c1.panel, Panel::from_layout(&parsed));
        assert_eq!(c1.globes[0].as_ref().map(|g| g.min_liquid_height), Some(2.));
        assert_eq!(c1.globes[1].as_ref().and_then(|g| g.ball_hsv), Some([-0.3333, -0.05, -0.05]));
        assert_eq!(c1.mini_buttons.len(), 0);
        // Layout replacement invalidates the cache.
        assets.insert_layout(HUD_PANEL, parsed);
        let c3 = LowerHudCache::get(&assets);
        assert!(!Arc::ptr_eq(&c1, &c3), "insert_layout invalidates LowerHudCache");
    }

    #[test]
    fn globe_click_toggles_pin_and_exp_tooltip_is_the_installed_string() {
        assert!(hud_globe_pin_on());
        assert_eq!(MiniMenu::from_source("pauseMenu"), Some(MiniMenu::PauseMenu));
        assert_eq!(MiniMenu::from_source("character"), Some(MiniMenu::Character));
        assert_eq!(MiniMenu::from_source("skillTree"), Some(MiniMenu::SkillTree));
        assert_eq!(MiniMenu::from_source("questLog"), Some(MiniMenu::QuestLog));
        assert_eq!(MiniMenu::from_source("party"), Some(MiniMenu::Party));
        assert_eq!(MiniMenu::from_source("autoMap"), Some(MiniMenu::AutoMap));
        assert_eq!(MiniMenu::from_source("inventory"), Some(MiniMenu::Inventory));
        assert_eq!(printf("Experience: %s / %s", &["750".into(), "1500".into()]), "Experience: 750 / 1500", "the installed format omits percentages");
    }

    /// The retail mini menu tooltip names the action, then each bound key in parentheses, Key 1 first.
    #[test]
    fn mini_menu_tooltips_name_the_action_and_the_bound_keys() {
        let strings = |k: &str| -> Option<String> {
            Some(match k {
                "minipanelchar" => "Character",
                "minipanelparty" => "Party Screen",
                "minipanelautomap" => "Automap",
                "minipanelmenubtn" => "Game Menu (Esc)",
                "minipanelspecial" => " (%s)",
                _ => return None,
            }.to_string())
        };
        assert_eq!(mini_menu_tip(MiniMenu::Character, [Some("C"), None], &strings).as_deref(), Some("Character (C)"));
        assert_eq!(mini_menu_tip(MiniMenu::Party, [Some("P"), Some("F9")], &strings).as_deref(), Some("Party Screen (P) (F9)"));
        assert_eq!(mini_menu_tip(MiniMenu::AutoMap, [Some("Tab"), Some("Mouse 3")], &strings).as_deref(), Some("Automap (Tab) (Mouse 3)"), "the retail tooltip lists Tab before Mouse 3");
        assert_eq!(mini_menu_tip(MiniMenu::AutoMap, [None, Some("Mouse 3")], &strings).as_deref(), Some("Automap (Mouse 3)"), "an unbound slot adds no parentheses");
        assert_eq!(mini_menu_tip(MiniMenu::Character, [None, None], &strings).as_deref(), Some("Character"), "an unbound command names no key");
        assert_eq!(mini_menu_tip(MiniMenu::PauseMenu, [Some("X"), None], &strings).as_deref(), Some("Game Menu (Esc)"));
        assert_eq!(mini_menu_tip(MiniMenu::Inventory, [Some("I"), None], &strings), None, "no name string, no tooltip");
        assert_eq!(MiniMenu::ALL.map(MiniMenu::index), [0, 1, 2, 3, 4, 5, 6]);
        assert_eq!(MiniMenu::ALL.map(MiniMenu::command_id), [Some(0), Some(1), Some(12), Some(7), Some(2), Some(4), None]);
    }

    #[test]
    fn installed_classic_lower_hud_renders_800_and_640_bars_and_hit_tests() {
        use crate::{
            assets::{Assets, GameReader, UiMode},
            draw::Tex,
            text::Fonts,
            ui::{Input, UiState},
        };
        let reader = GameReader::new().expect("installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();

        let mode_800 = UiMode::classic(Rect::new(240., 0., 1440., 1080.), [800., 600.]);
        let scale = 1.8f32;
        let state = LowerHud {
            life: Resource { current: Some(45), maximum: std::num::NonZeroU32::new(60) },
            mana: Resource { current: Some(20), maximum: std::num::NonZeroU32::new(40) },
            stamina: Resource { current: Some(75), maximum: std::num::NonZeroU32::new(100) },
            experience: Some(0.5),
            experience_points: Some([500, 1000]),
            running: true,
            left_skill: SkillSlot {
                icon: Some(Icon { sheet: "SPELLS/AmSkillicon", frame: 0 }),
                hotkey: Some("F1"),
                ..Default::default()
            },
            right_skill: SkillSlot {
                icon: Some(Icon { sheet: "data/hd/global/ui/spells/sorceress/soskillicon.sprite", frame: 2 }),
                hotkey: Some("F2"),
                quantity: Some(12),
                ..Default::default()
            },
            belt: [Some(Icon { sheet: "data/global/items/invhax.dc6", frame: 0 }), None, None, None],
            belt_hotkeys: [Some("1"), Some("2"), Some("3"), Some("4")],
            belt_counts: [Some(4), None, None, None],
            stat_points: true,
            skill_points: true,
            new_quest: true,
            always_show_values: true,
            ..Default::default()
        };

        let mut st = UiState::default();
        let input = Input { cursor: [-1., -1.], ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080).with_mode(mode_800);
        let bounds = panel_bounds(&ui).expect("classic 800 HUD bounds");
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-2, "{a} vs {b}");
        near(bounds.x, 240.);
        near(bounds.y, 1080. - 104. * scale);
        near(bounds.w, 800. * scale);
        near(bounds.h, 104. * scale);

        let ev = draw_lower(&mut ui, &state);
        assert_eq!(ev, HudEvents::default());
        let (list, _, _) = ui.finish();

        // 800-wide bar uses 6 pieces of PANEL/800ctrlpnl7.dc6 at offsets [0, 165, 293, 421, 549, 683].
        let bar_quads: Vec<_> = list
            .quads
            .iter()
            .filter(|q| matches!(&q.tex, Tex::Sheet(s) if s.name.ends_with("/800ctrlpnl7.dc6")))
            .collect();
        assert_eq!(bar_quads.len(), 6);
        let expected_bar_x = [0., 165., 293., 421., 549., 683.];
        let expected_bar_w = [117., 128., 128., 128., 86., 117.];
        for i in 0..6 {
            near(bar_quads[i].dst[0], 240. + expected_bar_x[i] * scale);
            near(bar_quads[i].dst[2], expected_bar_w[i] * scale);
        }

        // Both skill icons resolve to 48x48 classic DC6s (including HD-path stem fallback for RightSkillButton).
        let left_icon = list
            .quads
            .iter()
            .find(|q| matches!(&q.tex, Tex::Sheet(s) if s.name.ends_with("/amskillicon.dc6")))
            .expect("left classic skill icon");
        let right_icon = list
            .quads
            .iter()
            .find(|q| matches!(&q.tex, Tex::Sheet(s) if s.name.ends_with("/soskillicon.dc6")))
            .expect("right classic skill icon");
        near(left_icon.dst[0], 240. + 117. * scale);
        near(left_icon.dst[2], 48. * scale);
        near(left_icon.dst[3], 48. * scale);
        near(right_icon.dst[0], 240. + 635. * scale);
        near(right_icon.dst[2], 48. * scale);

        // Level-up buttons draw PANEL/levelsocket behind PANEL/level.
        let sockets: Vec<_> = list
            .quads
            .iter()
            .enumerate()
            .filter(|(_, q)| matches!(&q.tex, Tex::Sheet(s) if s.name.ends_with("/levelsocket.dc6")))
            .collect();
        let levels: Vec<_> = list
            .quads
            .iter()
            .enumerate()
            .filter(|(_, q)| matches!(&q.tex, Tex::Sheet(s) if s.name.ends_with("/level.dc6")))
            .collect();
        assert_eq!((sockets.len(), levels.len()), (3, 3));
        assert!(sockets[0].0 < levels[0].0);

        // Belt item draws at Middle(245) + Belt(176) + cellOffset(1) + itemOffset(1) = 423.
        let belt_item = list
            .quads
            .iter()
            .find(|q| matches!(&q.tex, Tex::Sheet(s) if s.name.ends_with("/invhax.dc6")))
            .expect("classic belt item");
        near(belt_item.dst[0], 240. + 423. * scale);

        // Click hit-testing inside letterboxed classic viewport: RunButton, MiniMenuToggle, LeftSkill, StatUp.
        let mut click = |cursor: [f32; 2], hud_state: &LowerHud<'_>| -> HudEvents {
            let mut s = UiState::default();
            let press = Input { cursor, down: true, pressed: true, ..Default::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &press, &mut s, 1920, 1080).with_mode(mode_800);
            let _ = draw_lower(&mut ui, hud_state);
            let release = Input { cursor, released: true, ..Default::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &release, &mut s, 1920, 1080).with_mode(mode_800);
            draw_lower(&mut ui, hud_state)
        };
        let bar_y = bounds.y;
        assert!(click([240. + (245. + 18.) * scale, bar_y + 84. * scale], &state).run_toggle);
        assert!(click([240. + (245. + 154.) * scale, bar_y + 76. * scale], &state).mini_menu_toggle);
        assert!(click([240. + 140. * scale, bar_y + 80. * scale], &state).left_skill);
        assert!(click([240. + 659. * scale, bar_y + 80. * scale], &state).right_skill);
        assert!(click([240. + 220. * scale, bar_y + 80. * scale], &state).stat_up);
        assert!(click([240. + 577. * scale, bar_y + 80. * scale], &state).skill_up);
        assert!(click([240. + 69. * scale, bar_y + 51. * scale], &state).life_globe_toggle);
        assert!(click([240. + 729. * scale, bar_y + 51. * scale], &state).mana_globe_toggle);

        // 640x480 classic mode switches to PANEL/ctrlpnl7 (5 pieces) and floating StatUp/SkillUp positions.
        let mode_640 = UiMode::classic(Rect::new(0., 0., 640., 480.), [640., 480.]);
        let mut st640 = UiState::default();
        let mut ui640 = Ui::new(&assets, &mut fonts, &input, &mut st640, 640, 480).with_mode(mode_640);
        let bounds_640 = panel_bounds(&ui640).expect("classic 640 HUD bounds");
        assert_eq!(bounds_640, Rect::new(0., 376., 640., 104.));
        let _ = draw_lower(&mut ui640, &state);
        let (list640, _, _) = ui640.finish();
        let bar640: Vec<_> = list640
            .quads
            .iter()
            .filter(|q| matches!(&q.tex, Tex::Sheet(s) if s.name.ends_with("/ctrlpnl7.dc6")))
            .collect();
        assert_eq!(bar640.len(), 5);
        for (i, &x) in [0., 165., 293., 421., 523.].iter().enumerate() {
            near(bar640[i].dst[0], x);
        }
        let stat_640 = list640
            .quads
            .iter()
            .find(|q| matches!(&q.tex, Tex::Sheet(s) if s.name.ends_with("/level.dc6")))
            .expect("floating StatUp in 640");
        near(stat_640.dst[0], 43.);
        near(stat_640.dst[1], 376. - 40.);
    }

    #[test]
    fn classic_lower_hud_bars_tooltips_mini_menu_overlay_and_quest_offsets() {
        use crate::{
            assets::{Assets, GameReader, Sheet, UiMode},
            draw::Tex,
            jsonc::Profile,
            text::Fonts,
            ui::{Input, UiState},
        };
        use serde_json::json;

        let reader = GameReader::new().expect("installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mode_800 = UiMode::classic(Rect::new(0., 0., 800., 600.), [800., 600.]);
        let input_none = Input { cursor: [-1., -1.], ..Default::default() };

        // Verify ExpBar + StaminaBar solid fills, potion blue tint, tooltips, and MiniMenuToggle open/closed frames.
        let hud_state = LowerHud {
            experience: Some(0.5),
            experience_points: Some([500, 1000]),
            stamina: Resource { current: Some(40), maximum: std::num::NonZeroU32::new(100) },
            stamina_potion: true,
            mini_menu_open: true,
            new_quest: true,
            left_panel_open: true,
            ..Default::default()
        };
        let mut st = UiState::default();
        let mut ui = Ui::new(&assets, &mut fonts, &input_none, &mut st, 800, 600).with_mode(mode_800);
        let _ = draw_lower(&mut ui, &hud_state);
        let (list, _, _) = ui.finish();

        // ExpBar at Middle(245) + 11 = 256, y = 496 + 65 = 561, half width = 59.5, height = 2.
        assert!(list.quads.iter().any(|q| matches!(q.tex, Tex::White) && (q.dst[0] - 256.).abs() < 0.1 && (q.dst[2] - 59.5).abs() < 0.1 && (q.dst[3] - 2.).abs() < 0.1));
        // StaminaBar potion fill is blue-dominant at Middle(245) + 28 = 273, width = 40.8, alpha = 0.75.
        assert!(list.quads.iter().any(|q| matches!(q.tex, Tex::White) && (q.dst[0] - 273.).abs() < 0.1 && (q.dst[2] - 40.8).abs() < 0.1 && q.tint[2] > q.tint[0] && (q.tint[3] - 0.75).abs() < 0.01));
        // MiniMenuToggle open draws frame 2 of PANEL/menubutton.
        let mm_sheet = assets.sheet_for(mode_800, "PANEL/menubutton").unwrap();
        let mm_quad = list.quads.iter().find(|q| matches!(&q.tex, Tex::Sheet(s) if s.name.ends_with("/menubutton.dc6"))).unwrap();
        assert_eq!(mm_quad.src, mm_sheet.frame_uv(2));
        // QuestAlert in 800-wide with left_panel_open: x = 43 + 320 + 80 = 443, y = 496 - 95 + 55 = 456.
        let quest_quad = list.quads.iter().find(|q| matches!(&q.tex, Tex::Sheet(s) if s.name.ends_with("/level.dc6"))).unwrap();
        assert!((quest_quad.dst[0] - 443.).abs() < 0.1 && (quest_quad.dst[1] - 456.).abs() < 0.1, "{:?}", quest_quad.dst);

        // Hovering ExpBar, StaminaBar, and MiniMenuToggle activates their tooltips.
        for (cursor, expected_wid) in [
            ([260., 496. + 65.], id(&["lower_hud", "TooltipHUDExperienceBar"])),
            ([280., 496. + 80.], id(&["lower_hud", "panelstamina"])),
            ([245. + 150., 496. + 70.], id(&["lower_hud", "MiniMenuToggle", "tip"])),
        ] {
            let mut s = UiState::default();
            let inp = Input { cursor, ..Default::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &inp, &mut s, 800, 600).with_mode(mode_800);
            let _ = draw_lower(&mut ui, &hud_state);
            assert_eq!(ui.st.tip.map(|(w, _)| w), Some(expected_wid), "cursor={cursor:?}");
        }

        // Synthetic classic layout with generic belt counter overlay TextBoxWidget inside Middle.
        let synth_profile = Profile::from_value(json!({ "ItemCellSize": { "x": 29, "y": 29 } }));
        let mut synth_assets = Assets::synthetic(synth_profile, Vec::new(), Default::default());
        synth_assets.profile_sd = Profile::from_value(json!({ "ItemCellSize": { "x": 29, "y": 29 } }));
        synth_assets.insert_layout(
            Panel::HUD_PANEL_CLASSIC,
            json!({
                "type": "SDHeadsUpPanel", "name": "HUDPanel",
                "fields": { "anchor": { "x": 0.5, "y": 1 }, "rect": { "y": -104, "height": 104 } },
                "children": [{
                    "type": "Widget", "name": "Middle",
                    "fields": { "rect": { "width": 310, "height": 104 } },
                    "children": [
                        {
                            "type": "BeltWidget", "name": "Belt",
                            "fields": {
                                "rect": { "x": 176, "y": 63 },
                                "cellOffsetInRow": { "x": 1, "y": 2 },
                                "itemOffsetInCell": { "x": 1, "y": 1 },
                                "cellPadding": { "x": 2, "y": 3 },
                                "cellSize": "$ItemCellSize"
                            }
                        },
                        {
                            "type": "TextBoxWidget", "name": "BeltCountOverlay0",
                            "fields": {
                                "text": "",
                                "rect": { "x": 177, "y": 65, "width": 27, "height": 28 },
                                "style": {
                                    "fontColor": { "r": 255, "g": 255, "b": 255, "a": 255 },
                                    "alignment": { "h": "right", "v": "bottom" }
                                }
                            }
                        }
                    ]
                }]
            }),
        );
        synth_assets.insert_sheet_for(mode_800, "pot", Sheet::solid("pot", 28, 28, 1, [200, 40, 40, 255]));
        let synth_layout = synth_assets.layout(Panel::HUD_PANEL_CLASSIC);
        let middle = widget(&synth_layout, &["Middle"]);
        let overlay = classic_belt_counter_overlay(middle, synth_assets.profile_for(mode_800), 177., 65., mode_800);
        assert!(overlay.is_some(), "generic right-bottom belt count overlay matches slot 0");
        assert!(classic_belt_counter_overlay(middle, synth_assets.profile_for(mode_800), 208., 65., mode_800).is_none());
    }

    #[test]
    fn classic_level_up_floating_offsets_and_compact_tooltip_height() {
        use crate::{
            assets::{Assets, GameReader, UiMode},
            draw::Tex,
            text::Fonts,
            ui::{Input, UiState},
        };
        let reader = GameReader::new().expect("installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let input_none = Input { cursor: [-1., -1.], ..Default::default() };

        let level_quads = |mode: UiMode, w: u32, h: u32, left_open: bool, right_open: bool, new_quest: bool, fonts: &mut Fonts| {
            let mut st = UiState::default();
            let mut ui = Ui::new(&assets, fonts, &input_none, &mut st, w, h).with_mode(mode);
            let _ = draw_lower(
                &mut ui,
                &LowerHud {
                    stat_points: true,
                    skill_points: true,
                    new_quest,
                    left_panel_open: left_open,
                    right_panel_open: right_open,
                    ..Default::default()
                },
            );
            let (list, _, _) = ui.finish();
            list.quads
                .into_iter()
                .filter(|q| matches!(&q.tex, Tex::Sheet(s) if s.name.ends_with("/level.dc6")))
                .map(|q| [q.dst[0], q.dst[1]])
                .collect::<Vec<_>>()
        };

        // 800x600: StatUp and SkillUp stay docked when side panels open while floating QuestAlert shifts.
        let mode_800 = UiMode::classic(Rect::new(0., 0., 800., 600.), [800., 600.]);
        let closed_800 = level_quads(mode_800, 800, 600, false, false, true, &mut fonts);
        let open_800 = level_quads(mode_800, 800, 600, true, true, true, &mut fonts);
        assert_eq!(closed_800.len(), 3);
        assert_eq!(open_800.len(), 3);
        assert_eq!(open_800[0], closed_800[0], "800x600 StatUp remains docked");
        assert_eq!(open_800[1], closed_800[1], "800x600 SkillUp remains docked");
        assert!(open_800[2][0] > closed_800[2][0] + 300., "800x600 QuestAlert shifts right: {:?} vs {:?}", open_800[2], closed_800[2]);

        // 640x480: StatUp and SkillUp float above the bar and shift when side panels open.
        let mode_640 = UiMode::classic(Rect::new(0., 0., 640., 480.), [640., 480.]);
        let closed_640 = level_quads(mode_640, 640, 480, false, false, false, &mut fonts);
        let open_640 = level_quads(mode_640, 640, 480, true, true, false, &mut fonts);
        assert_eq!(closed_640.len(), 2);
        assert_eq!(open_640.len(), 2);
        assert!(open_640[0][0] > closed_640[0][0] + 200., "640x480 floating StatUp shifts right: {:?} vs {:?}", open_640[0], closed_640[0]);
        assert!(open_640[1][0] < closed_640[1][0] - 200., "640x480 floating SkillUp shifts left: {:?} vs {:?}", open_640[1], closed_640[1]);

        // Classic tooltip box renders at compact classic height (not unscaled 2160p HD height).
        let mut st = UiState::default();
        let inp = Input { cursor: [260., 496. + 65.], ..Default::default() };
        let mut ui = Ui::new(&assets, &mut fonts, &inp, &mut st, 800, 600).with_mode(mode_800);
        let _ = draw_lower(
            &mut ui,
            &LowerHud { experience: Some(0.5), experience_points: Some([500, 1000]), ..Default::default() },
        );
        let (list, _, _) = ui.finish();
        let tip_bg = list.quads.iter().rev().find(|q| matches!(q.tex, Tex::White) && q.dst[3] > 4.).expect("classic exp tooltip box");
        assert!(tip_bg.dst[3] > 8. && tip_bg.dst[3] < 32., "classic tooltip height should be compact, got {:?}", tip_bg.dst);
    }

    #[test]
    fn classic_orbs_emit_only_expected_dc6_sheets_and_no_white_quads_at_full_or_zero_hp() {
        use crate::{
            assets::{Assets, GameReader, UiMode},
            draw::Tex,
            text::Fonts,
            ui::{Input, UiState},
        };
        let reader = GameReader::new().expect("installed game files");
        let assets = Assets::load(Box::new(reader)).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let mode = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);
        let scale = mode.scale();
        let input = Input { cursor: [-1., -1.], ..Default::default() };

        let overlap = assets.sheet_for(mode, "PANEL/overlap").expect("overlap.dc6");
        for frame in 0..overlap.frames {
            let [fx, fy, fw, fh] = overlap.frame_rect(frame);
            for y in 0..fh {
                for x in 0..fw {
                    let o = (((fy + y) * overlap.strip_w + (fx + x)) * 4) as usize;
                    let [r, g, b, a] = [overlap.rgba[o], overlap.rgba[o + 1], overlap.rgba[o + 2], overlap.rgba[o + 3]];
                    assert!(!(a > 0 && r > 180 && g > 180 && b > 180), "overlap frame {frame} pixel ({x},{y}) unexpectedly bright");
                }
            }
        }

        let bar_y = 1080. - 104. * scale;
        let life_globe = Rect::new(240. + 29. * scale, bar_y + 11. * scale, 80. * scale, 80. * scale);
        let mana_globe = Rect::new(240. + (800. - 165. + 54.) * scale, bar_y + 11. * scale, 80. * scale, 80. * scale);
        let life_center = Rect::new(life_globe.x + 20. * scale, life_globe.y + 15. * scale, 40. * scale, 25. * scale);
        let mana_center = Rect::new(mana_globe.x + 20. * scale, mana_globe.y + 15. * scale, 40. * scale, 25. * scale);
        let overlaps = |dst: [f32; 4], area: Rect| {
            let i = Rect::new(dst[0], dst[1], dst[2], dst[3]).intersect(&area);
            i.w > 0. && i.h > 0.
        };

        for (life_cur, mana_cur, expect_life_liquid) in [(85, 80, true), (0, 40, false)] {
            let mut st = UiState::default();
            let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1920, 1080).with_mode(mode);
            let hud = LowerHud {
                life: Resource { current: Some(life_cur), maximum: std::num::NonZeroU32::new(85) },
                mana: Resource { current: Some(mana_cur), maximum: std::num::NonZeroU32::new(80) },
                always_show_life_value: true,
                ..Default::default()
            };
            let _ = draw_lower(&mut ui, &hud);
            let (list, _, _) = ui.finish();

            let mut life_liquid = 0usize;
            let mut life_overlap = 0usize;
            let mut mana_overlap = 0usize;
            for q in &list.quads {
                if matches!(q.tex, Tex::White) && (overlaps(q.dst, life_globe) || overlaps(q.dst, mana_globe)) {
                    assert_eq!(q.tint, [0., 0., 0., 1.], "only solid black bar backing may intersect classic globes: {:?}", q);
                }
                if overlaps(q.dst, life_center) || overlaps(q.dst, mana_center) {
                    assert!(
                        !matches!(q.tex, Tex::White),
                        "stray untextured white quad {:?} over classic orb center (hp={life_cur})",
                        q.dst
                    );
                    match &q.tex {
                        Tex::Sheet(s) | Tex::SheetNearest(s) => {
                            let ok = s.name.ends_with("/800ctrlpnl7.dc6")
                                || s.name.ends_with("/hlthmana.dc6")
                                || s.name.ends_with("/overlap.dc6");
                            assert!(ok, "unexpected sheet {} over classic orb center", s.name);
                            if overlaps(q.dst, life_center) && s.name.ends_with("/hlthmana.dc6") {
                                life_liquid += 1;
                            }
                            if overlaps(q.dst, life_center) && s.name.ends_with("/overlap.dc6") {
                                life_overlap += 1;
                            }
                            if overlaps(q.dst, mana_center) && s.name.ends_with("/overlap.dc6") {
                                mana_overlap += 1;
                            }
                        }
                        Tex::White | Tex::Glyphs => {
                            panic!("unexpected non-sheet quad {:?} over classic orb center", q.dst);
                        }
                    }
                }
            }
            assert_eq!(life_liquid > 0, expect_life_liquid, "hp={life_cur}");
            assert_eq!((life_overlap, mana_overlap), (1, 1), "hp={life_cur}");
        }
    }

    #[test]
    fn classic_widescreen_hud_bar_uses_height_class_centers_globes_and_leaves_wings_open() {
        use crate::{
            assets::{Assets, Sheet, UiMode},
            draw::Tex,
            jsonc::Profile,
            text::Fonts,
            ui::{Input, UiState},
        };
        use serde_json::json;
        use std::collections::HashMap;

        let mut strings = HashMap::new();
        strings.insert("panelhealth".into(), "Life: %d / %d".into());
        strings.insert("panelmana".into(), "Mana: %d / %d".into());
        let mut assets = Assets::synthetic(
            Profile::default(),
            vec![crate::search_list::test_support::box_font()],
            strings,
        );
        assets.profile_sd = Profile::from_value(json!({ "ItemCellSize": { "x": 29, "y": 29 } }));
        assets.insert_layout(
            Panel::HUD_PANEL_CLASSIC,
            json!({
                "type": "SDHeadsUpPanel",
                "name": "HUDPanel",
                "fields": {
                    "anchor": { "x": 0.5, "y": 1 },
                    "rect": { "y": -104, "height": 104 },
                    "background640": "PANEL/ctrlpnl7",
                    "background640Offsets": [0, 165, 293, 421, 523],
                    "background800": "PANEL/800ctrlpnl7",
                    "background800Offsets": [0, 165, 293, 421, 549, 683],
                    "solidFillHeight": 48,
                    "statUpFloatingPos": { "x": 43, "y": -40 },
                    "skillUpFloatingPos": { "x": 570, "y": -40 }
                },
                "children": [
                    { "type": "ClickCatcherWidget", "name": "BGClickCatcher", "fields": { "rect": { "y": 55, "width": 10000, "height": 100 } } },
                    {
                        "type": "Widget", "name": "Left", "fields": { "rect": { "width": 165, "height": 104 } },
                        "children": [
                            {
                                "type": "AttributeBallWidget", "name": "HealthBall",
                                "fields": { "rect": { "x": 29, "y": 11 }, "filename": "PANEL/hlthmana" },
                                "children": [
                                    { "type": "TextBoxWidget", "name": "ValueDisplay", "fields": { "rect": { "x": 36, "y": -2 }, "fontType": "16pt", "style": { "alignment": { "v": "bottom", "h": "center" } } } }
                                ]
                            },
                            { "type": "SkillSelectButtonWidget", "name": "LeftSkillButton", "fields": { "rect": { "x": 117, "y": 56 } } }
                        ]
                    },
                    {
                        "type": "Widget", "name": "Middle", "fields": { "rect": { "width": 310, "height": 104 } },
                        "children": [
                            {
                                "type": "BeltWidget", "name": "Belt",
                                "fields": {
                                    "rect": { "x": 176, "y": 63 },
                                    "cellOffsetInRow": { "x": 1, "y": 2 },
                                    "itemOffsetInCell": { "x": 1, "y": 1 },
                                    "cellPadding": { "x": 2, "y": 3 },
                                    "cellSize": "$ItemCellSize"
                                }
                            }
                        ]
                    },
                    {
                        "type": "Widget", "name": "Right", "fields": { "rect": { "width": 165, "height": 104 } },
                        "children": [
                            {
                                "type": "AttributeBallWidget", "name": "ManaBall",
                                "fields": { "rect": { "x": 54, "y": 11 }, "filename": "PANEL/hlthmana" },
                                "children": [
                                    { "type": "TextBoxWidget", "name": "ValueDisplay", "fields": { "rect": { "x": 31, "y": -2 }, "fontType": "16pt", "style": { "alignment": { "v": "bottom", "h": "center" } } } }
                                ]
                            },
                            { "type": "SkillSelectButtonWidget", "name": "RightSkillButton", "fields": { "rect": { "x": 0, "y": 56 } } }
                        ]
                    },
                    { "type": "LevelUpButtonWidget", "name": "StatUp", "fields": { "rect": { "x": 206, "y": 66 }, "filename": "PANEL/level" } }
                ]
            }),
        );

        let mode_800 = UiMode::classic(Rect::new(0., 0., 800., 600.), [800., 600.]);
        let mode_1066 = UiMode::classic(Rect::new(0., 0., 1066., 600.), [1066., 600.]);
        let mode_853 = UiMode::classic(Rect::new(0., 0., 853., 480.), [853., 480.]);
        assets.insert_sheet_for(mode_1066, "PANEL/800ctrlpnl7", Sheet::solid("800ctrlpnl7", 117, 48, 6, [120, 120, 120, 255]));
        assets.insert_sheet_for(mode_853, "PANEL/ctrlpnl7", Sheet::solid("ctrlpnl7", 117, 48, 5, [100, 100, 100, 255]));
        assets.insert_sheet_for(mode_1066, "PANEL/hlthmana", Sheet::solid("hlthmana", 80, 80, 3, [200, 20, 20, 255]));
        assets.insert_sheet_for(mode_1066, "PANEL/level", Sheet::solid("level", 30, 30, 2, [220, 200, 80, 255]));
        assets.insert_sheet_for(mode_1066, "SPELLS/TestSkill", Sheet::solid("testskill", 48, 48, 1, [80, 160, 220, 255]));

        let hud_layout = assets.layout(Panel::HUD_PANEL_CLASSIC);
        let p_1066 = Panel::from_layout_for_mode(&hud_layout, mode_1066).unwrap();
        assert_eq!((p_1066.rect.x, p_1066.rect.w), (-400., 800.));
        let p_853 = Panel::from_layout_for_mode(&hud_layout, mode_853).unwrap();
        assert_eq!((p_853.rect.x, p_853.rect.w), (-320., 640.), "853x480 must use 640px bar");
        let p_800 = Panel::from_layout_for_mode(&hud_layout, mode_800).unwrap();
        assert_eq!((p_800.rect.x, p_800.rect.w), (-400., 800.));

        let mut fonts = Fonts::new(&assets).unwrap();
        let hud_state = LowerHud {
            life: Resource { current: Some(45), maximum: std::num::NonZeroU32::new(60) },
            mana: Resource { current: Some(20), maximum: std::num::NonZeroU32::new(40) },
            left_skill: SkillSlot { icon: Some(Icon { sheet: "SPELLS/TestSkill", frame: 0 }), ..Default::default() },
            right_skill: SkillSlot { icon: Some(Icon { sheet: "SPELLS/TestSkill", frame: 0 }), ..Default::default() },
            stat_points: true,
            always_show_values: true,
            ..Default::default()
        };
        let input_idle = Input { cursor: [-1., -1.], ..Default::default() };

        let render = |mode: UiMode, w: u32, h: u32, fonts: &mut Fonts| {
            let mut st = UiState::default();
            let mut ui = Ui::new(&assets, fonts, &input_idle, &mut st, w, h).with_mode(mode);
            let bounds = panel_bounds(&ui).unwrap();
            let _ = draw_lower(&mut ui, &hud_state);
            let (list, _, _) = ui.finish();
            (bounds, list)
        };

        let (bounds_800, list_800) = render(mode_800, 800, 600, &mut fonts);
        let (bounds_1066, list_1066) = render(mode_1066, 1066, 600, &mut fonts);
        let (bounds_853, list_853) = render(mode_853, 853, 480, &mut fonts);

        assert_eq!(bounds_800, Rect::new(0., 496., 800., 104.));
        assert_eq!(bounds_1066, Rect::new(133., 496., 800., 104.));
        assert_eq!(bounds_853, Rect::new(106.5, 376., 640., 104.));

        // 1066x600 uses 800ctrlpnl7 (6 pieces), 853x480 uses ctrlpnl7 (5 pieces) and floating StatUp.
        assert_eq!(list_1066.quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(s) if s.name == "800ctrlpnl7")).count(), 6);
        assert_eq!(list_1066.quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(s) if s.name == "ctrlpnl7")).count(), 0);
        assert_eq!(list_853.quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(s) if s.name == "ctrlpnl7")).count(), 5);
        assert_eq!(list_853.quads.iter().filter(|q| matches!(&q.tex, Tex::Sheet(s) if s.name == "800ctrlpnl7")).count(), 0);
        let stat_853 = list_853.quads.iter().find(|q| matches!(&q.tex, Tex::Sheet(s) if s.name == "level")).unwrap();
        assert!((stat_853.dst[0] - (106.5 + 43.)).abs() < 0.01 && (stat_853.dst[1] - (376. - 40.)).abs() < 0.01);

        // Non-glyph quads stay strictly inside the centered 800px / 640px bar (widescreen wings clear).
        for q in list_1066.quads.iter().filter(|q| !matches!(q.tex, Tex::Glyphs)) {
            assert!(q.dst[0] >= 132.9 && q.dst[0] + q.dst[2] <= 933.1, "1066 quad leaked into wings: {:?}", q.dst);
        }
        for q in list_853.quads.iter().filter(|q| !matches!(q.tex, Tex::Glyphs)) {
            assert!(q.dst[0] >= 106.4 && q.dst[0] + q.dst[2] <= 746.6, "853 quad leaked into wings: {:?}", q.dst);
        }

        // ValueDisplay life/mana labels shift by +133 from 800x600 to 1066x600 and sit above globes.
        let glyph_centers = |list: &crate::draw::DrawList, split_x: f32| {
            let mut left = (f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
            let mut right = (f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
            for q in list.quads.iter().filter(|q| matches!(q.tex, Tex::Glyphs)) {
                let target = if q.dst[0] < split_x { &mut left } else { &mut right };
                target.0 = target.0.min(q.dst[0]);
                target.1 = target.1.max(q.dst[0] + q.dst[2]);
                target.2 = target.2.max(q.dst[1] + q.dst[3]);
            }
            ((left.0 + left.1) * 0.5, left.2, (right.0 + right.1) * 0.5, right.2)
        };
        let (life_x_800, life_bot_800, mana_x_800, mana_bot_800) = glyph_centers(&list_800, 400.);
        let (life_x_1066, life_bot_1066, mana_x_1066, mana_bot_1066) = glyph_centers(&list_1066, 533.);
        assert!((life_x_1066 - (life_x_800 + 133.)).abs() < 0.5, "life label shift: {life_x_800} -> {life_x_1066}");
        assert!((mana_x_1066 - (mana_x_800 + 133.)).abs() < 0.5, "mana label shift: {mana_x_800} -> {mana_x_1066}");
        assert!(life_bot_800 <= 507. && life_bot_1066 <= 507., "life label above globe top");
        assert!(mana_bot_800 <= 507. && mana_bot_1066 <= 507., "mana label above globe top");

        // Clicks in the bottom widescreen wings are not consumed by BGClickCatcher.
        for (mode, w, h, wing_pt) in [
            (mode_1066, 1066, 600, [50., 575.]),
            (mode_1066, 1066, 600, [1000., 575.]),
            (mode_853, 853, 480, [50., 460.]),
            (mode_853, 853, 480, [800., 460.]),
        ] {
            let mut st = UiState::default();
            let press = Input { cursor: wing_pt, down: true, pressed: true, ..Default::default() };
            let mut ui = Ui::new(&assets, &mut fonts, &press, &mut st, w, h).with_mode(mode);
            let _ = draw_lower(&mut ui, &hud_state);
            let (_, _, consumed) = ui.finish();
            assert!(!consumed, "wing click {wing_pt:?} must reach the world");
        }
    }

    #[test]
    fn lower_hud_sheet_files_collects_and_deduplicates_sprites() {
        let mut a = Assets::synthetic(crate::jsonc::Profile::default(), Vec::new(), Default::default());
        let layout = jsonc::parse(
            r#"{
                "type": "HUDPanel", "name": "HUDPanel",
                "fields": { "rect": { "x": 0, "y": 0, "width": 100, "height": 100 } },
                "children": [
                    { "type": "ImageWidget", "name": "Overlay", "fields": { "filename": "HUD/Overlay" } },
                    { "type": "Widget", "name": "HealthBall", "children": [
                        { "type": "ImageWidget", "name": "BallImage", "fields": { "filename": "HUD/Globe" } },
                        { "type": "ImageWidget", "name": "EdgeImage", "fields": { "filename": "HUD/Edge" } }
                    ] },
                    { "type": "Widget", "name": "ManaBall", "children": [
                        { "type": "ImageWidget", "name": "BallImage", "fields": { "filename": "HUD/Globe" } },
                        { "type": "ImageWidget", "name": "EdgeImage", "fields": { "filename": "HUD/Edge" } }
                    ] },
                    { "type": "ImageWidget", "name": "ExpBar", "fields": { "filename": "HUD/Exp" } },
                    { "type": "ImageWidget", "name": "StaminaBar", "fields": { "filename": "HUD/Stamina" } },
                    { "type": "ButtonWidget", "name": "RunButton", "fields": { "filename": "HUD/Run" } },
                    { "type": "ButtonWidget", "name": "BeltPopupArrow", "fields": { "filename": "HUD/Arrow" } },
                    { "type": "ButtonWidget", "name": "StatUp", "fields": { "filename": "HUD/StatUp" } },
                    { "type": "Widget", "name": "MiniMenu", "children": [
                        { "type": "ButtonWidget", "name": "Char", "fields": { "filename": "HUD/MiniChar", "menu": "character" } },
                        { "type": "ButtonWidget", "name": "Inv", "fields": { "filename": "HUD/MiniInv", "menu": "inventory" } }
                    ] }
                ]
            }"#,
        )
        .unwrap();
        a.insert_layout(HUD_PANEL, layout);
        assert_eq!(
            sheet_files(&a),
            vec![
                "HUD/Overlay",
                "HUD/Globe",
                "HUD/Edge",
                "HUD/Exp",
                "HUD/Stamina",
                "HUD/Run",
                "HUD/Arrow",
                "HUD/StatUp",
                "HUD/MiniChar",
                "HUD/MiniInv",
            ]
        );
    }
}
