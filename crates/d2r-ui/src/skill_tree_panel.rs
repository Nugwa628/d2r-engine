//! The player skill tree panel drawn from its installed HD layout and the installed skill tables, shared by the
//! offline host and the live client. The panel never changes a skill: a click is a request the network owner sends
//! and the server validates.
//!
//! SOURCE (installed `data/global/ui/layouts/skillstreepanelhd.json` through [`Assets::layout`] and `_profilehd.json`,
//! host 3.3.93847):
//! - root `SkillsTreePanel`: `anchor` `$RightPanelAnchor`, `rect` `$RightPanelRect`, `skillRow` (6 y values),
//!   `skillColumn` (3 x values), `hoverButtonTint`, `activeTabFontColor`, `inactiveTabFontColor`,
//!   `skillChoicesRemainingActiveFontColor` / `...InactiveFontColor`, and per class (8 entries) `skillButtonFile`
//!   (icon sheets, 2 frames per skill), `skillBackgroundFile` (895 x 1169, 3 frames), `textTab0..2` (tab labels).
//! - children in drawing order: `ClickCatcher` (`$PanelClickCatcherRect`), `MainBackground` (`PANEL\PANEL_BG`),
//!   `TreeBackground` (`Spells\Skill_Trees\PANEL_SkillTreeBG` at 68, 145), `RightHinge` (`$RightHingeRect` /
//!   `$RightHingeSprite`), `Tab0..2` (`activationRect`, `onClickMessage` `SkillsTreePanelMessage:ActivateTab:n`, a
//!   `Background` ImageWidget at 132, 160 with `frame` n and no filename), `Title` (`@strpanel8`), `SkillCounter`
//!   (+ `Tooltip` `@SkillTreeTooltipSkillChoicesRemaining`), `CounterTemplate`, `Cancel` (`PANEL\closebtn_4x`,
//!   `hoveredFrame` 3, `@strClose`, sound `cursor_close_window_hd`, `SkillsTreePanelMessage:Close`), `TextTab0..2`.
//! - Class order of the per-class arrays = installed playerclass.txt rows without the `Expansion` marker (Amazon,
//!   Sorceress, Necromancer, Paladin, Barbarian, Druid, Assassin, Warlock): [`class_index`].
//! - Nodes: skills.txt (`*Id`, `charclass`, `skilldesc`, `reqlevel`, `maxlvl`, `reqskill1..3`) and skilldesc.txt
//!   (`SkillPage`, `SkillRow`, `SkillColumn`, `IconCel`): [`SkillTreeTable`]. A node sits at
//!   (`skillColumn[SkillColumn - 1]`, `skillRow[SkillRow - 1]`) and uses frame `IconCel` of the class icon sheet.
//! - STATIC (installed strings, `skills.json`): tab t shows `SkillPage` 3 - t ([`page_of_tab`]). Every class's
//!   `textTab0` label names its page 3 tree and `textTab2` its page 1 tree: Am1 "Javelin and Spear" (Jab, page 3),
//!   So1 "Cold Spells" (Ice Bolt, 3), Ne1 "Summoning" (Raise Skeleton, 3), Pa1 "Defensive Auras" (Prayer, 3),
//!   Ba1 "Warcries" (Howl, 3), Dr1 "Elemental" (Firestorm, 3), As1 "Martial Arts" (Tiger Strike, 3); Warlock's
//!   `textTab0` is Wa3 "Chaos" (Miasma Bolt, 3) and `textTab2` Wa1 "Demon" (Summon Goatman, 1).
//! - Strings (`ui.json`): `SkillTreeSkillChoicesRemainingSingular` "%d Skill Choice Remaining" / `...Plural`
//!   "%d Skill Choices Remaining".
//! - Requests (SOURCE D2MOO 2eef3a65, legacy code reconstruction; D2R parity is a hypothesis): client packet 0x3B
//!   carries the skill id; `D2GAME_PACKETCALLBACK_Rcv0x3B_AddSkillPoint` (PlrMsg.cpp 3036) checks the class skill,
//!   the required skills and attributes and the base level against `maxlvl` (0 = 20) before
//!   `SKILLS_TryIncreaseSkillLevel`. The panel only reports [`SkillTreeEvent::AddSkillPoint`].
//!
//! HYPOTHESIS:
//! - A tab's `Background` image (no filename in the layout) is the class `skillBackgroundFile` with the tab's frame;
//!   only the active tab's image is drawn.
//! - `skillColumn` / `skillRow` are the icon's top-left corner (the third column and sixth row then end inside the
//!   tree art: 775 + 130 + `CounterTemplate` 148 + 52 <= 132 + 895, 1190 + 130 <= 160 + 1169).
//! - `CounterTemplate` is placed relative to each icon's top-left and shows a rank only while the known base rank is
//!   above 0 (skillui, retail capture: a 0-point
//!   skill shows an empty counter box even with +2 to all skills). It shows the known effective (total) rank in
//!   `grantedColor` (102, 102, 255) when that differs from the base rank (the capture: 22 / 21 / 8 / 3 in blue on a
//!   +2 Sorceress; the captured tooltip on the 22 reads "Current Skill Level: 22 (Base: 20)"), else the base rank in the
//!   template's own colour (HYPOTHESIS for the equal case: the capture has no skill without a bonus).
//! - `SkillCounter` uses the active colour while known choices are above 0 and the inactive colour at 0 (the same rule
//!   as the character panel's stat points).
//! - The panel opens on tab 0.
//!
//! A skill that cannot take a point is dimmed by the classic passes ([`DISABLED_BUTTON_TINT`]); the sheet's second frame
//! per skill (`IconCel + 1`) is the classic pressed frame, not used here.
//!
//! UNRESOLVED, not drawn: skill tooltip content (the panel exposes the painted hover target to
//! the host; the client composes it from skilldesc.txt, skillui), the controller layout
//! (`controller/skillstreepanelhd.json`, `focusIndicatorFilename`), `cancelPositionX` / `cancelPositionCode`.
//! A rank the product does not supply stays unknown: no counter is drawn and nothing is estimated.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::assets::{Assets, UiMode};
use crate::draw::Rect;
use crate::inventory_layout::{GridImageLayout, PanelTransform};
use crate::jsonc::{self, LRect, Profile};
use crate::style::style_of;
use crate::text::Style;
use crate::ui::{Frames, Ui, id};

/// Installed layout name.
pub const LAYOUT: &str = "skillstreepanelhd.json";
pub const LAYOUT_CLASSIC: &str = "skillstreepanel.json";

pub fn layout_file_for(mode: UiMode) -> &'static str {
    match mode {
        UiMode::Hd => LAYOUT,
        UiMode::Classic { .. } => LAYOUT_CLASSIC,
    }
}
/// `disabledButtonTint` when the layout omits it: the colour of an icon that cannot take a point
/// ([`SkillTreeState::unavailable`]). STATIC (3.3.93847):
/// the `SkillsTreePanel` constructor writes (0.5, 0.5, 0.5, 1) and the installed layouts do not set it. Each update sets
/// the skill button's enabled tint to (1, 1, 1, 1) and its disabled tint to this, then disables the button by the
/// classic passes (with points: the prerequisite, `maxlvl` (20 when not positive), level and cost tests; with none:
/// enabled only with a total above 0). Two captures measure 0.40 of the sheet frame, about
/// 0.8 of this value: UNRESOLVED (capture or output processing); the source value is drawn.
pub const DISABLED_BUTTON_TINT: [f32; 4] = [0.5, 0.5, 0.5, 1.];

/// `grantedButtonTint` when the layout omits it: the colour of a skill the player has only through item bonuses
/// ([`SkillTreeState::bonus_only`]; capture: such icons are blue). STATIC (same page): the constructor
/// writes (0.4, 0.4, 1, 1); not in the installed layouts. The update sets both of the button's tints to it while skill
/// points are left, the hard level is 0 and the bonus is not, so the blue holds over the disabled state (the capture:
/// Teleport and Thunder Storm without their prerequisites). The capture measures red and green at
/// 0.29-0.34 and blue at 0.95-1.04 of the sheet frame: the same 0.8 on red and green as [`DISABLED_BUTTON_TINT`]
/// (UNRESOLVED, the source value is drawn).
pub const GRANTED_BUTTON_TINT: [f32; 4] = [0.4, 0.4, 1., 1.];

/// `lockedColor` when the layout omits it: the counter colour of a total below the hard rank (a negative bonus).
/// STATIC (same page): the constructor writes (255, 0, 0, 255); the counter takes `grantedColor` for a bonus above 0
/// and this for one below 0. Classic 1.14d `SpellSel.cpp` also draws it red (colour 1).
pub const LOCKED_COLOR: [f32; 4] = [1., 0., 0., 1.];

/// Why a node cannot take a point, in the classic test order ([`DISABLED_BUTTON_TINT`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// `D2COMMON_SKILLS_CheckRequiredSkills`: a `reqskill` has hard rank 0
    Prerequisite,
    /// the hard rank reached skills.txt `maxlvl` (20 when not positive)
    Maxed,
    /// `D2COMMON_SKILLS_CheckRequiredAttributes`: `reqlevel` + hard rank above the character level
    LevelTooLow,
    /// no unspent points (`SKILLSTREE_DrawUnavailableSkills`) and the skill is not owned (total rank with bonuses 0)
    NotOwned,
}

/// Tabs (and skill pages) per class.
pub const TABS: u8 = 3;

/// The `SkillPage` shown on tab `tab` (0..3): STATIC 3 - tab (see the module doc).
pub fn page_of_tab(tab: u8) -> Option<u8> {
    (tab < TABS).then(|| TABS - tab)
}

/// The tab that shows `page` (1..=3).
pub fn tab_of_page(page: u8) -> Option<u8> {
    (1..=TABS).contains(&page).then(|| TABS - page)
}

fn cell<'a>(row: &[&'a str], i: usize) -> &'a str {
    row.get(i).copied().unwrap_or("")
}

fn columns<'a>(head: &'a str) -> impl Fn(&str) -> Option<usize> + 'a {
    move |name| head.split('\t').position(|h| h.trim() == name)
}

/// Index of a class code in the layout's per-class arrays: playerclass.txt rows in order, the `Expansion` marker row
/// skipped.
pub fn class_index(playerclass_txt: &str, code: &str) -> Option<usize> {
    let mut lines = playerclass_txt.lines();
    let col = columns(lines.next()?)("Code")?;
    lines
        .map(|l| l.split('\t').nth(col).unwrap_or("").trim())
        .filter(|c| !c.is_empty())
        .position(|c| c == code)
}

/// One skill tree node from the installed tables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeNode {
    /// skills.txt `*Id` (the id the add-skill request carries)
    pub skill_id: u16,
    pub name: String,
    /// skills.txt `charclass`
    pub class: String,
    /// skilldesc.txt `SkillPage` (1..=3), `SkillRow` (1..=6), `SkillColumn` (1..=3)
    pub page: u8,
    pub row: u8,
    pub column: u8,
    /// skilldesc.txt `IconCel`: frame in the class `skillButtonFile`
    pub icon_cel: u32,
    pub req_level: u8,
    /// skills.txt `maxlvl` (0 in the table = 20 on the server)
    pub max_level: u8,
    /// `reqskill1..3` as skill ids
    pub req_skills: Vec<u16>,
}

/// The class skill tree nodes of the installed skills.txt and skilldesc.txt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillTreeTable {
    pub nodes: Vec<TreeNode>,
}

impl SkillTreeTable {
    /// Rows with a `charclass` and a tree place (`SkillPage` 1..=3, `SkillRow` and `SkillColumn` above 0).
    pub fn parse(skills_txt: &str, skilldesc_txt: &str) -> Result<Self, String> {
        let mut desc_lines = skilldesc_txt.lines();
        let dcol = columns(desc_lines.next().ok_or("skilldesc.txt is empty")?);
        let need = |c: Option<usize>, n: &str| c.ok_or(format!("missing column `{n}`"));
        let (dname, dpage, drow, dcolumn, dicon) = (
            need(dcol("skilldesc"), "skilldesc")?,
            need(dcol("SkillPage"), "SkillPage")?,
            need(dcol("SkillRow"), "SkillRow")?,
            need(dcol("SkillColumn"), "SkillColumn")?,
            need(dcol("IconCel"), "IconCel")?,
        );
        let mut places = BTreeMap::new();
        for line in desc_lines {
            let c: Vec<&str> = line.split('\t').map(str::trim).collect();
            let n = |i: usize| c.get(i).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
            if let Some(name) = c.get(dname).filter(|s| !s.is_empty()) {
                places.insert(name.to_string(), (n(dpage), n(drow), n(dcolumn), n(dicon)));
            }
        }
        let mut lines = skills_txt.lines();
        let scol = columns(lines.next().ok_or("skills.txt is empty")?);
        let (sname, sid, sclass, sdesc, slevel, smax) = (
            need(scol("skill"), "skill")?,
            need(scol("*Id"), "*Id")?,
            need(scol("charclass"), "charclass")?,
            need(scol("skilldesc"), "skilldesc")?,
            need(scol("reqlevel"), "reqlevel")?,
            need(scol("maxlvl"), "maxlvl")?,
        );
        let sreq: Vec<usize> = (1..=3).filter_map(|i| scol(format!("reqskill{i}").as_str())).collect();
        let rows: Vec<Vec<&str>> = lines.map(|l| l.split('\t').map(str::trim).collect()).collect();
        let ids: BTreeMap<&str, u16> = rows.iter().filter_map(|r| Some((cell(r, sname), cell(r, sid).parse().ok()?))).collect();
        let mut nodes = Vec::new();
        for r in &rows {
            let class = cell(r, sclass);
            let Some(&(page, row, column, icon)) = places.get(cell(r, sdesc)) else { continue };
            if class.is_empty() || !(1..=u32::from(TABS)).contains(&page) || row == 0 || column == 0 {
                continue;
            }
            let Ok(skill_id) = cell(r, sid).parse() else { continue };
            nodes.push(TreeNode {
                skill_id,
                name: cell(r, sname).to_string(),
                class: class.to_string(),
                page: page as u8,
                row: row.min(255) as u8,
                column: column.min(255) as u8,
                icon_cel: icon,
                req_level: cell(r, slevel).parse().unwrap_or(0),
                max_level: cell(r, smax).parse().unwrap_or(0),
                req_skills: sreq.iter().filter_map(|&i| ids.get(cell(r, i)).copied()).collect(),
            });
        }
        Ok(SkillTreeTable { nodes })
    }

    /// The nodes of class `code` on `page`.
    pub fn page<'a>(&'a self, code: &'a str, page: u8) -> impl Iterator<Item = &'a TreeNode> + 'a {
        self.nodes.iter().filter(move |n| n.class == code && n.page == page)
    }
}

/// A layout image: sprite, top-left (layout units, panel relative) and frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub file: String,
    pub at: [f32; 2],
    pub frame: u32,
}

/// A layout text box (resolved style).
#[derive(Clone, Debug, PartialEq)]
pub struct TextBox {
    pub rect: LRect,
    pub style: Value,
    pub text: String,
    pub font_type: Option<String>,
}

/// Multi-tile DC6 grid background (classic `GridImageWidget` without filename).
#[derive(Clone, Debug, PartialEq)]
pub struct TreeGridBackground {
    pub at: [f32; 2],
    pub start_frame: u32,
    pub frames: u32,
    pub rows: u32,
}

/// One tab: click area and the place of its background image.
#[derive(Clone, Debug, PartialEq)]
pub struct TabLayout {
    pub activation: LRect,
    pub background_at: [f32; 2],
    pub frame: u32,
    pub background_grid: Option<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CancelButton {
    pub file: String,
    pub at: [f32; 2],
    pub hovered_frame: u32,
    pub frames: Frames,
    pub tooltip: String,
    pub sound: Option<String>,
}

/// Everything the panel reads from the installed layout.
#[derive(Clone, Debug, PartialEq)]
pub struct SkillTreeLayout {
    pub anchor: [f32; 2],
    pub rect: LRect,
    pub panel_scale: f32,
    pub click_catcher: LRect,
    pub skill_rows: Vec<f32>,
    pub skill_columns: Vec<f32>,
    /// `hoverButtonTint` as written (values above 1 brighten)
    pub hover_tint: [f32; 4],
    pub active_tab_color: Option<[f32; 4]>,
    pub inactive_tab_color: Option<[f32; 4]>,
    pub remaining_active_color: Option<[f32; 4]>,
    pub remaining_inactive_color: Option<[f32; 4]>,
    pub button_files: Vec<String>,
    pub background_files: Vec<String>,
    /// `textTab0..2`, each per class
    pub tab_labels: Vec<Vec<String>>,
    /// `MainBackground`, `TreeBackground`, `RightHinge` (those with a file)
    pub images: Vec<Image>,
    /// Direct child `Background` (`GridImageWidget`) drawn with `skillBackgroundFile[class]` before the active tab.
    pub base_background: Option<TreeGridBackground>,
    pub tabs: Vec<TabLayout>,
    pub title: Option<TextBox>,
    pub remaining_label: Option<TextBox>,
    pub counter: Option<TextBox>,
    pub counter_tooltip: Option<Value>,
    pub rank_template: Option<TextBox>,
    /// `grantedColor`: the counter colour of a total rank above the hard rank
    pub granted_color: Option<[f32; 4]>,
    /// `lockedColor`, else [`LOCKED_COLOR`]: the counter colour of a total below the hard rank
    pub locked_color: [f32; 4],
    /// `disabledButtonTint`, else [`DISABLED_BUTTON_TINT`]
    pub disabled_tint: [f32; 4],
    /// `grantedButtonTint`, else [`GRANTED_BUTTON_TINT`]
    pub granted_tint: [f32; 4],
    pub tab_texts: Vec<TextBox>,
    pub cancel: Option<CancelButton>,
    pub cancel_position_x: Vec<f32>,
    pub cancel_position_code: Vec<u32>,
}

/// A `Color` field (`{r, g, b, a}` floats as written, a missing channel 1); None when absent.
fn tint_of(v: Option<&Value>) -> Option<[f32; 4]> {
    let v = v?.as_object()?;
    let c = |k: &str| v.get(k).and_then(Value::as_f64).map_or(1., |x| x as f32);
    Some([c("r"), c("g"), c("b"), c("a")])
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map_or_else(Vec::new, |a| a.iter().map(|s| s.as_str().unwrap_or("").to_string()).collect())
}

fn numbers(v: Option<&Value>) -> Vec<f32> {
    v.and_then(Value::as_array).map_or_else(Vec::new, |a| a.iter().filter_map(|x| jsonc::num(Some(x))).collect())
}

fn u32s(v: Option<&Value>) -> Vec<u32> {
    v.and_then(Value::as_array)
        .map_or_else(Vec::new, |a| a.iter().filter_map(|x| jsonc::num(Some(x)).map(|n| n.max(0.) as u32)).collect())
}

fn rect_xy(f: &Value) -> [f32; 2] {
    let r = jsonc::rect_of(f.get("rect"));
    [r.x, r.y]
}

fn text_box_style(tb: &TextBox, mode: UiMode) -> Style {
    crate::hud::text_style_in_mode(&tb.style, tb.font_type.as_deref(), mode)
}

// Inset the classic remaining label from the stone bevel borders so text clears both edges.
fn classic_remaining_label_rect(area: Rect, scale: f32) -> Rect {
    if area.w <= 0. {
        return area;
    }
    let left = (4.0 * scale).min(area.w * 0.2);
    let right = (8.0 * scale).min(area.w * 0.2);
    Rect::new(area.x + left, area.y, (area.w - left - right).max(1.0), area.h)
}

// Shrink a classic text style until every wrapped line fits inside `area` without overhanging.
fn fit_classic_text_style(ui: &Ui<'_>, text: &str, style: Style, area: Rect) -> Style {
    if area.w <= 0. || text.trim().is_empty() {
        return style;
    }
    let min_size = (style.size * 0.4).max(4.0);
    let mut fitted = style;
    let fits = |st: &Style| {
        let lines = ui
            .wrap_lines(text, st, area.w)
            .unwrap_or_else(|| text.split('\n').map(str::to_string).collect());
        if lines.iter().any(|l| ui.text_width(l, st) > area.w) {
            return false;
        }
        if area.h > 0. {
            let total_h = if lines.len() == 1 {
                ui.line_h(st)
            } else {
                ((ui.line_h(st) * st.leading * 64.).trunc() / 64.) * lines.len() as f32
            };
            if total_h > area.h {
                return false;
            }
        }
        true
    };
    while !fits(&fitted) && fitted.size > min_size {
        fitted.size = (fitted.size - 0.25).max(min_size);
    }
    fitted
}

fn resolve_text_tokens(assets: &Assets, raw: &str) -> String {
    if raw.contains(" @") {
        raw.split_whitespace().map(|tok| assets.text(tok)).collect::<Vec<_>>().join(" ")
    } else {
        assets.text(raw)
    }
}

impl SkillTreeLayout {
    pub fn layout_file_for(mode: UiMode) -> &'static str {
        layout_file_for(mode)
    }

    pub fn load(assets: &Assets) -> Result<Self, String> {
        Self::load_for(assets, UiMode::Hd)
    }

    pub fn load_for(assets: &Assets, mode: UiMode) -> Result<Self, String> {
        Self::from_tree(&assets.layout(Self::layout_file_for(mode)), assets.profile_for(mode))
    }

    pub fn from_tree(tree: &Value, profile: &Profile) -> Result<Self, String> {
        let root_node = jsonc::find(tree, "SkillsTreePanel").ok_or("no SkillsTreePanel")?;
        let root = root_node.get("fields").map(|f| profile.resolve(f)).unwrap_or(Value::Null);
        let child_node = |path: &[&str]| -> Option<&Value> {
            path.iter().try_fold(root_node, |node, name| jsonc::find(node, name))
        };
        let child = |path: &[&str]| -> Option<Value> {
            child_node(path)?.get("fields").map(|f| profile.resolve(f))
        };
        let direct_child = |name: &str| -> Option<&Value> {
            root_node
                .get("children")?
                .as_array()?
                .iter()
                .find(|c| c.get("name").and_then(Value::as_str) == Some(name))
        };
        let image = |name: &str| {
            let f = child(&[name])?;
            let file = f.get("filename")?.as_str()?.to_string();
            Some(Image { file, at: rect_xy(&f), frame: f.get("frame").and_then(Value::as_u64).unwrap_or(0) as u32 })
        };
        let base_background = direct_child("Background").and_then(|node| {
            (node.get("type").and_then(Value::as_str) == Some("GridImageWidget")).then(|| {
                let f = profile.resolve(node.get("fields").unwrap_or(&Value::Null));
                TreeGridBackground {
                    at: rect_xy(&f),
                    start_frame: f.get("frame").and_then(Value::as_u64).unwrap_or(0) as u32,
                    frames: f.get("frames").and_then(Value::as_u64).unwrap_or(1).max(1) as u32,
                    rows: f.get("rows").and_then(Value::as_u64).unwrap_or(1).max(1) as u32,
                }
            })
        });
        let text_box = |path: &[&str]| {
            let f = child(path)?;
            Some(TextBox {
                rect: jsonc::rect_of(f.get("rect")),
                style: f.get("style").cloned().unwrap_or(Value::Null),
                text: f.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
                font_type: f.get("fontType").and_then(Value::as_str).map(str::to_string),
            })
        };
        let tint = root.get("hoverButtonTint");
        let t = |k: &str, d: f32| jsonc::num(tint.and_then(|v| v.get(k))).unwrap_or(d);
        let tabs = (0..TABS)
            .filter_map(|i| {
                let name = format!("Tab{i}");
                let tab_node = child_node(&[name.as_str()])?;
                let tab = tab_node.get("fields").map(|f| profile.resolve(f)).unwrap_or(Value::Null);
                let bg_node = jsonc::find(tab_node, "Background");
                let bg = bg_node.and_then(|n| n.get("fields")).map(|f| profile.resolve(f)).unwrap_or(Value::Null);
                let background_grid = bg_node
                    .filter(|n| n.get("type").and_then(Value::as_str) == Some("GridImageWidget"))
                    .map(|_| {
                        (
                            bg.get("frames").and_then(Value::as_u64).unwrap_or(1).max(1) as u32,
                            bg.get("rows").and_then(Value::as_u64).unwrap_or(1).max(1) as u32,
                        )
                    });
                Some(TabLayout {
                    activation: jsonc::rect_of(tab.get("activationRect")),
                    background_at: rect_xy(&bg),
                    frame: bg.get("frame").and_then(Value::as_u64).unwrap_or(u64::from(i)) as u32,
                    background_grid,
                })
            })
            .collect();
        let cancel = child(&["Cancel"]).and_then(|f| {
            let u32_f = |k: &str| f.get(k).and_then(Value::as_u64).map(|n| n as u32);
            let explicit_normal = u32_f("normalFrame");
            let normal = explicit_normal.unwrap_or(0);
            let hovered = u32_f("hoveredFrame").unwrap_or_else(|| {
                if explicit_normal.is_some() && normal > 0 { normal } else { 3 }
            });
            let pressed = u32_f("pressedFrame").unwrap_or(if hovered == 1 { 2 } else { normal + 1 });
            let disabled = u32_f("disabledFrame").unwrap_or_else(|| {
                if explicit_normal.is_some() && normal > 0 {
                    normal
                } else if hovered == 1 && pressed == 2 {
                    3
                } else {
                    2
                }
            });
            Some(CancelButton {
                file: f.get("filename")?.as_str()?.to_string(),
                at: rect_xy(&f),
                hovered_frame: hovered,
                frames: Frames { normal, pressed, disabled, hovered },
                tooltip: f.get("tooltipString").and_then(Value::as_str).unwrap_or("").to_string(),
                sound: f.get("sound").and_then(Value::as_str).map(str::to_string),
            })
        });
        Ok(SkillTreeLayout {
            anchor: jsonc::xy_of(root.get("anchor")),
            rect: jsonc::rect_of(root.get("rect")),
            panel_scale: jsonc::rect_scale(root.get("rect")),
            click_catcher: child(&["ClickCatcher"]).map(|f| jsonc::rect_of(f.get("rect"))).unwrap_or_default(),
            skill_rows: numbers(root.get("skillRow")),
            skill_columns: numbers(root.get("skillColumn")),
            hover_tint: [t("r", 1.), t("g", 1.), t("b", 1.), t("a", 1.)],
            active_tab_color: jsonc::color_of(root.get("activeTabFontColor")),
            inactive_tab_color: jsonc::color_of(root.get("inactiveTabFontColor")),
            remaining_active_color: jsonc::color_of(root.get("skillChoicesRemainingActiveFontColor")),
            remaining_inactive_color: jsonc::color_of(root.get("skillChoicesRemainingInactiveFontColor")),
            button_files: strings(root.get("skillButtonFile")),
            background_files: strings(root.get("skillBackgroundFile")),
            tab_labels: (0..TABS).map(|i| strings(root.get(format!("textTab{i}").as_str()))).collect(),
            images: ["MainBackground", "TreeBackground", "RightHinge"].into_iter().filter_map(image).collect(),
            base_background,
            tabs,
            title: text_box(&["Title"]),
            remaining_label: text_box(&["SkillChoicesRemaining"]),
            counter: text_box(&["SkillCounter"]),
            counter_tooltip: child(&["SkillCounter", "Tooltip"]),
            rank_template: text_box(&["CounterTemplate"]),
            granted_color: jsonc::color_of(root.get("grantedColor")),
            locked_color: jsonc::color_of(root.get("lockedColor")).unwrap_or(LOCKED_COLOR),
            disabled_tint: tint_of(root.get("disabledButtonTint")).unwrap_or(DISABLED_BUTTON_TINT),
            granted_tint: tint_of(root.get("grantedButtonTint")).unwrap_or(GRANTED_BUTTON_TINT),
            tab_texts: (0..TABS).filter_map(|i| text_box(&[format!("TextTab{i}").as_str()])).collect(),
            cancel,
            cancel_position_x: numbers(root.get("cancelPositionX")),
            cancel_position_code: u32s(root.get("cancelPositionCode")),
        })
    }

    /// Icon top-left of a node (layout units, panel relative); `None` outside the layout's rows / columns.
    pub fn node_at(&self, node: &TreeNode) -> Option<[f32; 2]> {
        let x = *self.skill_columns.get(usize::from(node.column).checked_sub(1)?)?;
        let y = *self.skill_rows.get(usize::from(node.row).checked_sub(1)?)?;
        Some([x, y])
    }

    /// Tab label string key of `class` (layout class index) on `tab`.
    pub fn tab_label(&self, class: usize, tab: u8) -> Option<&str> {
        self.tab_labels.get(usize::from(tab))?.get(class).map(String::as_str)
    }

    /// Cancel button position (layout units, panel relative), honoring `cancelPositionX` + `cancelPositionCode` (ones=tab0/page3, tens=tab1/page2, hundreds=tab2/page1).
    pub fn cancel_at(&self, class: usize, tab: u8) -> Option<[f32; 2]> {
        let cancel = self.cancel.as_ref()?;
        let mut pos = cancel.at;
        if tab < TABS
            && let Some(&code) = self.cancel_position_code.get(class)
        {
            let divisor = 10u32.pow(u32::from(tab));
            let digit = (code / divisor) % 10;
            if let Some(slot) = digit.checked_sub(1)
                && let Some(&x) = self.cancel_position_x.get(slot as usize)
            {
                pos[0] = x;
            }
        }
        Some(pos)
    }
}

/// One frame's published state.
#[derive(Clone, Copy, Debug)]
pub struct SkillTreeState<'a> {
    /// skills.txt `charclass` code and its layout class index ([`class_index`])
    pub class_code: &'a str,
    pub class_index: usize,
    /// known base ranks by skill id; a skill not listed has an unknown rank
    pub ranks: &'a [(u16, u8)],
    /// known effective (total, with bonuses) ranks by skill id; a skill not listed shows its base rank
    pub effective: &'a [(u16, u16)],
    /// unspent skill points; `None` = not known
    pub remaining: Option<u32>,
    /// a network owner validates add-skill requests; `false` = presentation only
    pub requests: bool,
    /// the confirmed character level (stat 12); `None` = not known
    pub level: Option<u32>,
    /// `ranks` is the server's whole skill list, so an unlisted skill has hard rank 0
    pub ranks_complete: bool,
}

impl SkillTreeState<'_> {
    pub fn rank(&self, skill_id: u16) -> Option<u8> {
        self.ranks.iter().find(|(id, _)| *id == skill_id).map(|&(_, r)| r)
    }

    /// The hard rank, 0 for a skill missing from a complete list; None while unknown.
    fn hard(&self, skill_id: u16) -> Option<u8> {
        self.rank(skill_id).or(self.ranks_complete.then_some(0))
    }

    /// Why the node is drawn in the classic "cannot take a point" state (module note on [`DISABLED_BUTTON_TINT`]); None
    /// when it is drawn normally, or when an input the test needs is unknown (nothing is dimmed on a guess).
    pub fn unavailable(&self, node: &TreeNode) -> Option<Unavailable> {
        if self.remaining? == 0 {
            // `SKILLSTREE_DrawUnavailableSkills`: only an owned skill (`GetSkillLevel` with bonuses above 0) is normal.
            let total = match self.effective.iter().find(|(id, _)| *id == node.skill_id) {
                Some(&(_, e)) => e,
                None => u16::from(self.hard(node.skill_id)?),
            };
            return (total == 0).then_some(Unavailable::NotOwned);
        }
        // `skpoints` is empty for every installed class skill (cost 1), so the cost test passes with any point.
        if node.req_skills.iter().any(|&req| self.hard(req) == Some(0)) {
            return Some(Unavailable::Prerequisite);
        }
        let hard = self.hard(node.skill_id)?;
        let max = if node.max_level == 0 { 20 } else { node.max_level };
        if hard >= max {
            return Some(Unavailable::Maxed);
        }
        if self.level.is_some_and(|level| u32::from(node.req_level) + u32::from(hard) > level) {
            return Some(Unavailable::LevelTooLow);
        }
        None
    }

    /// True only when the player has unspent skill points (`remaining > 0`) AND
    /// the node passes prerequisite, max-level, and character-level checks (`unavailable(node).is_none()`).
    pub fn can_spend(&self, node: &TreeNode) -> bool {
        self.remaining.is_some_and(|r| r > 0) && self.unavailable(node).is_none()
    }

    fn effective_rank(&self, skill_id: u16) -> Option<u16> {
        self.effective.iter().find(|(id, _)| *id == skill_id).map(|&(_, e)| e)
    }

    /// The icon takes `grantedButtonTint` ([`GRANTED_BUTTON_TINT`]): skill points are left, the server lists the skill
    /// with hard rank 0 and its total is above 0 (the player has it only through item bonuses). STATIC: the D2R update
    /// tests the points, the hard level and the bonus of the unit's own entry. A skill missing from the list has no
    /// entry, so an all-skills bonus does not make it blue (capture with +2 to all skills). With no points left the button
    /// is enabled by its total and drawn normally.
    pub fn bonus_only(&self, skill_id: u16) -> bool {
        self.remaining.is_some_and(|r| r > 0) && self.rank(skill_id) == Some(0) && self.effective_rank(skill_id).is_some_and(|e| e > 0)
    }

    /// The counter of a node: the rank to show (the total when known, else the hard rank) and its bonus sign
    /// (`Greater`: `grantedColor`, `Less`: `lockedColor`, `Equal`: the template colour); None for a skill not in the
    /// list, or when both the total and the hard rank are 0 (skillui, module note).
    ///
    /// STATIC (D2R): the update writes `%d` of the total (hard plus
    /// bonus, at least 0) when the total or the hard level is not 0, else an empty text; the colour is the template's,
    /// `grantedColor` for a bonus above 0 and `lockedColor` for one below 0. Classic 1.14d `SpellSel.cpp` draws blue and
    /// red the same way. Capture: the number is blue with at least +1 from gear.
    pub fn counter(&self, skill_id: u16) -> Option<(u16, std::cmp::Ordering)> {
        let base = u16::from(self.rank(skill_id)?);
        let shown = self.effective_rank(skill_id).unwrap_or(base);
        (shown > 0 || base > 0).then_some((shown, shown.cmp(&base)))
    }
}

/// What the panel asks the product to do. No rank has changed here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillTreeEvent {
    /// Send the add-skill request (classic packet 0x3B) for this skill; the server validates it.
    AddSkillPoint { skill_id: u16 },
    /// `SkillsTreePanelMessage:Close` (the panel is already closed locally).
    Close,
}

/// The skill icon under the pointer in this draw, with its painted pixel bounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkillHover {
    pub skill_id: u16,
    pub icon: Rect,
}

impl SkillTreeLayout {
    /// Lists every sprite sheet referenced by the skill tree panel (frame images, cancel button,
    /// per-class backgrounds, and per-class skill icon sheets) so the host can prefetch them off
    /// the main thread (`Assets::prefetch_sheets`).
    pub fn sheet_files(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self.images.iter().map(|i| i.file.as_str()).collect();
        if let Some(cancel) = &self.cancel {
            out.push(&cancel.file);
        }
        out.extend(self.background_files.iter().map(String::as_str));
        out.extend(self.button_files.iter().map(String::as_str));
        out.retain(|f| !f.is_empty());
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Lists the class-specific tree background and skill-icon sheets for `class_index`.
    pub fn class_sheet_files(&self, class_index: usize) -> Vec<&str> {
        let mut out: Vec<&str> = [
            self.background_files.get(class_index).map(String::as_str),
            self.button_files.get(class_index).map(String::as_str),
        ]
        .into_iter()
        .flatten()
        .filter(|f| !f.is_empty())
        .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// Local UI state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SkillTreePanel {
    pub open: bool,
    /// active tab 0..3 (`SkillsTreePanelMessage:ActivateTab:n`)
    pub tab: u8,
    hovered: Option<u16>,
}

impl SkillTreePanel {
    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    /// The skill under the cursor in the last drawn frame (for a tooltip owner).
    pub fn hovered(&self) -> Option<u16> {
        self.hovered.filter(|_| self.open)
    }

    /// The panel origin in pixels.
    pub fn origin(ui: &Ui<'_>, layout: &SkillTreeLayout) -> [f32; 2] {
        PanelTransform::for_ui(ui, layout.anchor, layout.rect, layout.panel_scale).origin
    }

    /// The panel's screen rect (world click routing).
    pub fn bounds(ui: &Ui<'_>, layout: &SkillTreeLayout) -> Rect {
        PanelTransform::for_ui(ui, layout.anchor, layout.rect, layout.panel_scale).bounds(layout.rect, layout.click_catcher)
    }

    pub fn draw(&mut self, ui: &mut Ui<'_>, layout: &SkillTreeLayout, table: &SkillTreeTable, state: &SkillTreeState<'_>) -> Option<SkillTreeEvent> {
        self.draw_with_hover(ui, layout, table, state).0
    }

    /// Returns a fresh tooltip target only from the icons that take this frame's pointer.
    pub fn draw_with_hover(
        &mut self,
        ui: &mut Ui<'_>,
        layout: &SkillTreeLayout,
        table: &SkillTreeTable,
        state: &SkillTreeState<'_>,
    ) -> (Option<SkillTreeEvent>, Option<SkillHover>) {
        self.hovered = None;
        if !self.open {
            return (None, None);
        }
        let transform = PanelTransform::for_ui(ui, layout.anchor, layout.rect, layout.panel_scale);
        let output_scale = ui.scale;
        let scale = transform.scale();
        ui.scale = scale;
        let at = |p: [f32; 2]| transform.point(p);
        let rect = |r: LRect| transform.rect(r);
        let mut event = None;
        let mut hover = None;
        let viewport = ui.viewport();
        let _ = ui.interact(id(&["skill_tree", "click_catcher"]), rect(layout.click_catcher), true);
        for img in &layout.images {
            if let Some(s) = ui.sheet(&img.file) {
                let p = at(img.at);
                let (fw, fh) = s.frame_size(img.frame);
                ui.image_in(&s, img.frame, Rect::new(p[0], p[1], ui.px(fw as f32), ui.px(fh as f32)), [1.; 4]);
            }
        }
        if let (Some(base), Some(file)) = (&layout.base_background, layout.background_files.get(state.class_index)) {
            let grid = GridImageLayout {
                at: base.at,
                sheet: file.clone(),
                start_frame: base.start_frame,
                frames: base.frames,
                rows: base.rows,
            };
            ui.grid_image(&grid, transform, [1.; 4]);
        }
        // tabs: click areas, then the active tab's background (class tree art, frame = tab)
        for (i, tab) in layout.tabs.iter().enumerate() {
            let key = i.to_string();
            if ui.interact(id(&["skill_tree", "tab", key.as_str()]), rect(tab.activation), true).clicked {
                self.tab = i as u8;
            }
        }
        if let (Some(tab), Some(file)) = (layout.tabs.get(usize::from(self.tab)), layout.background_files.get(state.class_index)) {
            if let Some((frames, rows)) = tab.background_grid {
                let grid = GridImageLayout {
                    at: tab.background_at,
                    sheet: file.clone(),
                    start_frame: tab.frame,
                    frames,
                    rows,
                };
                ui.grid_image(&grid, transform, [1.; 4]);
            } else if let Some(s) = ui.sheet(file) {
                let p = at(tab.background_at);
                let (fw, fh) = s.frame_size(tab.frame);
                ui.image_in(&s, tab.frame, Rect::new(p[0], p[1], ui.px(fw as f32), ui.px(fh as f32)), [1.; 4]);
            }
        }
        if let Some(t) = &layout.title {
            let text = ui.assets.text(&t.text);
            ui.text(&text, &text_box_style(t, ui.mode), rect(t.rect));
        }
        if let Some(label) = &layout.remaining_label {
            let text = resolve_text_tokens(ui.assets, &label.text);
            if !text.trim().is_empty() {
                let mut area = rect(label.rect);
                let mut style = text_box_style(label, ui.mode);
                if ui.mode.is_classic() {
                    area = classic_remaining_label_rect(area, scale);
                    style = fit_classic_text_style(ui, &text, style, area);
                }
                ui.text(&text, &style, area);
            }
        }
        let mut counter_tip = None;
        if let Some(c) = &layout.counter {
            let mut r = rect(c.rect);
            if let Some(n) = state.remaining {
                let text = if layout.remaining_label.is_some() {
                    n.to_string()
                } else {
                    let key = if n == 1 { "@SkillTreeSkillChoicesRemainingSingular" } else { "@SkillTreeSkillChoicesRemainingPlural" };
                    ui.assets.text(key).replacen("%d", &n.to_string(), 1)
                };
                let mut style = text_box_style(c, ui.mode);
                if ui.mode.is_classic() && layout.remaining_label.is_none() && r.w > 0. {
                    style = fit_classic_text_style(ui, &text, style, r);
                }
                if let Some(color) = if n > 0 { layout.remaining_active_color } else { layout.remaining_inactive_color } {
                    style.color = color;
                }
                if r.h <= 0. {
                    r.h = ui.line_h(&style);
                }
                ui.text(&text, &style, r);
            }
            if let Some(tip) = &layout.counter_tooltip
                && let Some(key) = tip.get("tooltipString").and_then(Value::as_str)
            {
                counter_tip = Some((r, key, tip));
            }
        }
        // nodes of the active tab's page
        let icons = layout.button_files.get(state.class_index).and_then(|f| ui.sheet(f));
        if let (Some(page), Some(icons)) = (page_of_tab(self.tab), icons) {
            for node in table.page(state.class_code, page) {
                let Some(p) = layout.node_at(node) else { continue };
                let p = at(p);
                let (fw, fh) = icons.frame_size(node.icon_cel);
                let r = Rect::new(p[0], p[1], ui.px(fw as f32), ui.px(fh as f32));
                let key = node.skill_id.to_string();
                let resp = ui.interact(id(&["skill_tree", "node", key.as_str()]), r.intersect(&viewport), true);
                if resp.hovered {
                    hover = Some(SkillHover { skill_id: node.skill_id, icon: r });
                }
                let spend_allowed = !skill_tree_spend_guard_on() || state.can_spend(node);
                if resp.clicked && state.requests && spend_allowed {
                    event = Some(SkillTreeEvent::AddSkillPoint { skill_id: node.skill_id });
                }
                // STATIC (D2R update), in this order: a hovered button
                // takes `hoverButtonTint` as both its enabled and disabled tint, so the hover replaces the blue and the
                // dim; else a bonus-only skill with points left takes `grantedButtonTint` as both; else the enabled tint
                // is white and the disabled one `disabledButtonTint`, chosen by the classic passes.
                let tint = if resp.hovered {
                    layout.hover_tint
                } else if state.bonus_only(node.skill_id) {
                    layout.granted_tint
                } else if state.unavailable(node).is_some() {
                    layout.disabled_tint
                } else {
                    [1.; 4]
                };
                ui.image_in(&icons, node.icon_cel, r, tint);
                if let (Some((rank, bonus)), Some(t)) = (state.counter(node.skill_id), &layout.rank_template) {
                    let mut style = text_box_style(t, ui.mode);
                    match bonus {
                        std::cmp::Ordering::Greater => {
                            if let Some(color) = layout.granted_color {
                                style.color = color;
                            }
                        }
                        std::cmp::Ordering::Less => style.color = layout.locked_color,
                        std::cmp::Ordering::Equal => {}
                    }
                    let ch = if t.rect.h > 0. { t.rect.h * scale } else { ui.line_h(&style) };
                    let cr = Rect::new(r.x + t.rect.x * scale, r.y + t.rect.y * scale, t.rect.w * scale, ch);
                    ui.text(&rank.to_string(), &style, cr);
                }
            }
        }
        for (i, t) in layout.tab_texts.iter().enumerate() {
            let Some(key) = layout.tab_label(state.class_index, i as u8) else { continue };
            if key.trim().is_empty() {
                continue;
            }
            let text = ui.assets.text(key);
            if text.trim().is_empty() {
                continue;
            }
            let mut style: Style = text_box_style(t, ui.mode);
            if let Some(color) = if i == usize::from(self.tab) { layout.active_tab_color } else { layout.inactive_tab_color } {
                style.color = color;
            }
            // `$StyleSkillTreeTabs` `options.lineWrap` (installed _profilehd.json): wrapped in the box width by the
            // game's rule ([`game_wrap_lines`]), the lines centred as a block (capture: "Lightning / Spells" on two
            // lines, "Cold Spells" on one).
            let area = rect(t.rect);
            let lines = game_wrap_lines(ui, &text, &style, area.w);
            let line_h = ui.line_h(&style);
            let top = area.y + (area.h - line_h * lines.len() as f32) * 0.5;
            let one = style.align(style.h, crate::text::VAlign::Center);
            for (k, l) in lines.iter().enumerate() {
                ui.text(l, &one, Rect::new(area.x, top + line_h * k as f32, area.w, line_h));
            }
        }
        let mut cancel_tip = None;
        if let Some(c) = &layout.cancel
            && let Some(pos) = layout.cancel_at(state.class_index, self.tab)
            && let Some(s) = ui.sheet(&c.file)
        {
            let p = at(pos);
            let resp = ui.button("skill_tree_cancel", &c.file, c.frames, p, "", &style_of(&Value::Null), true, false, c.sound.as_deref());
            if !c.tooltip.is_empty() {
                let (cw, ch) = s.frame_size(c.frames.normal);
                let area = Rect::new(p[0], p[1], ui.px(cw as f32), ui.px(ch as f32));
                cancel_tip = Some((area, &c.tooltip));
            }
            if resp.clicked {
                self.open = false;
                event = Some(SkillTreeEvent::Close);
            }
        }
        ui.scale = output_scale;
        if let Some((area, key, fields)) = counter_tip {
            let text = ui.assets.text(key);
            let style = crate::options::tip_style(ui, fields);
            ui.tooltip(id(&["skill_tree", "counter_tip"]), area, &text, &style);
        }
        if let Some((area, key)) = cancel_tip {
            let text = ui.assets.text(key);
            let style = crate::options::tip_style(ui, &Value::Null);
            ui.tooltip(id(&["skill_tree", "cancel_tip"]), area, &text, &style);
        }
        let hover = hover.filter(|_| self.open);
        self.hovered = hover.map(|target| target.skill_id);
        (event, hover)
    }
}

/// `FT_MulFix(a, b)`: `a × b / 0x10000`, rounded half away from zero (FreeType's sign-magnitude rounding).
fn ft_mul_fix(a: i64, b: i64) -> i64 {
    let v = ((a * b).abs() + 0x8000) >> 16;
    if (a < 0) != (b < 0) { -v } else { v }
}

/// The game's width of one line of `text`, in 26.6 output pixels. STATIC (wiki Technical/UI font point size rule):
/// the layout sums, per glyph, the cached `FT_Glyph_Metrics.horiAdvance` of `FT_LOAD_RENDER` (default hinting) at
/// the integer output em, times the style's kerning float and truncated, plus `FT_Get_Kerning` (the TrueType `kern`
/// table only) times the same float. Hinting leaves a CFF advance at `FT_PIX_ROUND(FT_MulFix(advance,
/// FT_DivFix(em << 6, upem)))`: CPU test against FreeType 2.13.2 on the installed Exocet, every glyph up to U+024F at
/// em 8..79, 0 of 21240 differ. HYPOTHESIS: the game's FreeType build rounds the same (version not identified), and the
/// kerning mode rounds to whole pixels (the mode argument was not traced; Exocet has no `kern` table).
pub fn game_line_width_26_6(font: &ab_glyph::FontArc, em: f32, kerning: f32, text: &str) -> i64 {
    use ab_glyph::Font;
    let em = em.max(1.) as i64;
    let upem = font.units_per_em().unwrap_or(1000.).round().max(1.) as i64;
    let x_scale = ((em << 22) + upem / 2) / upem; // FT_DivFix(em << 6, upem)
    let pix_round = |v: i64| (v + 32) & !63;
    let mut w = 0;
    let mut prev = None;
    for ch in text.chars() {
        let g = font.glyph_id(ch);
        if let Some(p) = prev {
            let k = font.kern_unscaled(p, g).round() as i64;
            if k != 0 {
                w += (pix_round(ft_mul_fix(k, x_scale)) as f32 * kerning) as i64;
            }
        }
        let advance = font.h_advance_unscaled(g).round() as i64;
        w += (pix_round(ft_mul_fix(advance, x_scale)) as f32 * kerning) as i64;
        prev = Some(g);
    }
    w
}

/// Greedy word wrap by the game's rule, for a box `w` output pixels wide. STATIC (wiki Technical/UI font point size
/// rule): the box width is `trunc(layout width × scale)` in 26.6, the line widths are [`game_line_width_26_6`] at the
/// integer output em, and a line breaks only when its width is greater than the box (`jle` keeps the glyph): equal fits.
/// So "Lightning Spells" (130 px hinted at em 15) stays on one line in the 130 px box at 1080 and wraps at 1125 and
/// 2160. A word wider than the box keeps its own line. Without the font, the ui measure is used.
pub fn game_wrap_lines(ui: &Ui, text: &str, st: &Style, w: f32) -> Vec<String> {
    let Some(font) = ui.assets.font(st.face) else { return crate::options::wrap_lines(ui, text, st, w) };
    let em = crate::text::em_px(st.size, ui.scale);
    let limit = (w.max(0.) as i64) << 6;
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(l) if game_line_width_26_6(&font, em, st.kerning, &format!("{l} {word}")) <= limit => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines
}

#[cfg(test)]
mod tests;

/// Prevent SkillTreePanel from emitting `AddSkillPoint` (`0x3B`) on locked,
/// 0-point, maxed, level-too-low, or prerequisite-unmet skill nodes (`D2R_SKILL_TREE_SPEND_GUARD=0` disables).
fn skill_tree_spend_guard_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_SKILL_TREE_SPEND_GUARD").map_or(true, |v| v.trim() != "0"))
}

#[cfg(test)]
mod spend_guard_tests {
    use super::*;

    fn node(id: u16, req_level: u8, max_level: u8, req_skills: Vec<u16>) -> TreeNode {
        TreeNode {
            skill_id: id,
            name: format!("Skill{id}"),
            class: "sor".into(),
            page: 1,
            row: 1,
            column: 1,
            icon_cel: 0,
            req_level,
            max_level,
            req_skills,
        }
    }

    #[test]
    fn skill_tree_spend_guard_blocks_locked_zero_point_maxed_and_prereq_unmet() {
        let fire_bolt = node(36, 1, 20, vec![]);
        let fire_ball = node(47, 12, 20, vec![36]);

        // 0 remaining points -> blocked even for Fire Bolt.
        let zero_pts = SkillTreeState {
            class_code: "sor",
            class_index: 1,
            ranks: &[(36, 1)],
            effective: &[(36, 1)],
            remaining: Some(0),
            requests: true,
            level: Some(20),
            ranks_complete: true,
        };
        assert!(!zero_pts.can_spend(&fire_bolt));

        // 1 point left, Fire Bolt rank 0 -> Fire Ball prerequisite unmet -> blocked; Fire Bolt allowed.
        let prereq_unmet = SkillTreeState {
            ranks: &[],
            effective: &[],
            remaining: Some(1),
            level: Some(20),
            ..zero_pts
        };
        assert!(prereq_unmet.can_spend(&fire_bolt));
        assert!(!prereq_unmet.can_spend(&fire_ball));

        // Level too low (lvl 6 < req 12) -> Fire Ball blocked.
        let low_lvl = SkillTreeState {
            ranks: &[(36, 1)],
            effective: &[(36, 1)],
            remaining: Some(1),
            level: Some(6),
            ..zero_pts
        };
        assert!(!low_lvl.can_spend(&fire_ball));

        // Maxed skill (20/20) -> Fire Bolt blocked; Fire Ball allowed at lvl 20 with Fire Bolt rank 20.
        let maxed = SkillTreeState {
            ranks: &[(36, 20), (47, 5)],
            effective: &[(36, 22), (47, 7)],
            remaining: Some(1),
            level: Some(20),
            ..zero_pts
        };
        assert!(!maxed.can_spend(&fire_bolt));
        assert!(maxed.can_spend(&fire_ball));
    }

    #[test]
    fn classic_remaining_label_fits_inside_stone_box_for_singular_and_plural() {
        use crate::assets::{Assets, GameReader, UiMode};
        use crate::draw::Tex;
        use crate::text::Fonts;
        use crate::ui::{Input, UiState};

        let table = SkillTreeTable::default();
        let assets = Assets::load(Box::new(GameReader::new().expect("installed game files"))).unwrap();
        let mut fonts = Fonts::new(&assets).unwrap();
        let input = Input { cursor: [-1., -1.], ..Default::default() };

        let mode = UiMode::classic(Rect::new(200., 0., 1200., 900.), UiMode::CLASSIC_REF_SIZE);
        let scale = mode.scale();
        let layout = SkillTreeLayout::load_for(&assets, mode).unwrap();
        let label = layout.remaining_label.as_ref().expect("classic SkillChoicesRemaining");

        let mut st = UiState::default();
        let ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1600, 900).with_mode(mode);
        let transform = PanelTransform::for_ui(&ui, layout.anchor, layout.rect, layout.panel_scale);
        let raw_area = transform.rect(label.rect);
        let inner = classic_remaining_label_rect(raw_area, scale);
        let base_style = text_box_style(label, mode);
        assert!(ui.text_width("Remaining", &base_style) > inner.w, "unfitted classic 16pt overflows stone box");

        for text in [
            "Skill Choices Remaining",
            "Skill Choice Remaining",
            "1 Skill Choice Remaining",
            "5 Skill Choices Remaining",
        ] {
            let fitted = fit_classic_text_style(&ui, text, base_style, inner);
            assert!(fitted.size < base_style.size, "{text:?} should shrink below {}", base_style.size);
            let lines = ui.wrap_lines(text, &fitted, inner.w).unwrap_or_else(|| vec![text.to_string()]);
            for line in &lines {
                let w = ui.text_width(line, &fitted);
                assert!(w <= inner.w + 0.01, "{text:?} line {line:?} width {w:.2} exceeds inner {:.2}", inner.w);
            }
        }

        // Verify actual rendered glyphs in the stone box stay comfortably inside both left and right edges.
        let mut clean_layout = layout.clone();
        clean_layout.tab_labels = vec![vec!["".into(); 8]; 3];
        clean_layout.counter = None;
        clean_layout.rank_template = None;
        let state = SkillTreeState {
            class_code: "sor",
            class_index: 1,
            ranks: &[],
            effective: &[],
            remaining: Some(0),
            requests: false,
            level: Some(1),
            ranks_complete: true,
        };
        let mut panel = SkillTreePanel { open: true, tab: 0, ..Default::default() };
        let mut st = UiState::default();
        let mut ui = Ui::new(&assets, &mut fonts, &input, &mut st, 1600, 900).with_mode(mode);
        let _ = panel.draw(&mut ui, &clean_layout, &table, &state);
        let (list, _, _) = ui.finish();
        let glyphs: Vec<[f32; 4]> = list
            .quads
            .iter()
            .filter(|q| matches!(q.tex, Tex::Glyphs))
            .map(|q| q.dst)
            .collect();
        assert!(!glyphs.is_empty(), "remaining label must draw glyphs");
        let min_x = glyphs.iter().map(|d| d[0]).fold(f32::INFINITY, f32::min);
        let max_x = glyphs.iter().map(|d| d[0] + d[2]).fold(f32::NEG_INFINITY, f32::max);
        assert!(
            min_x >= raw_area.x + 3.0 * scale && max_x <= raw_area.right() - 6.0 * scale,
            "glyph span [{min_x:.1}..{max_x:.1}] must stay inside stone box [{:.1}..{:.1}] with margin",
            raw_area.x,
            raw_area.right()
        );
    }
}
