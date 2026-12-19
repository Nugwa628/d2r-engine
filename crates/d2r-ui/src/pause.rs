//! ui pause menu, from the installed base `pauselayouthd.json`.
//! The garden layout supplies the divider and extra rows, followed by Bestiary.
//! The base layout supplies (SOURCE):
//! - `TransparentBG`: full-screen colour `[0, 0, 0, 0.5]` = the darkening of the game behind it.
//! - `LogoWidget` (anchor x 0.5): `FullGlow`, `Logo`, `BottomFlames` (`AnimatedImageWidget`,
//!   20 fps) and `ResurrectedText` at their rects (scale 1).
//! - `PauseText` `@Paused`, `$PanelTitleColor`, `$XExtraLargeFontSize`, centred on (x 0.5, y 628).
//! - `PauseTable` (anchor 0.5, 0.5; column 658, rows 140) of `PauseMenu\PauseButton` buttons centred
//!   in their rows: Options, Save and Exit, Return to Game; `defaultWidget` ReturnToGame.
//! Not drawn: `AgeDescriptorImage` / `ViolenceDescriptorImage` (rating images; the user's
//! screenshot shows none: when the game shows them is UNRESOLVED).
//! Viewer actions: Options -> options window, Save and Exit -> quit the viewer, Return to Game ->
//! close.
use crate::jsonc::{self, num, rect_of, xy_of};
use crate::style;
use crate::text::{HAlign, VAlign};
use crate::ui::{Frames, Ui};
use crate::draw::Rect;
use serde_json::Value;

pub const LAYOUT: &str = "pauselayouthd.json";
const GARDEN_LAYOUT: &str = "pauselayoutgardenhd.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Options,
    Exit,
    Close,
    /// The Bestiary row
    Bestiary,
}

/// One button row of the pause tables.
#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    pub message: String,
    pub fields: Value,
}

/// Optional host-owned children of Pause. The overlay stays on Pause while the host draws a child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GardenAction {
    LootFilter,
    Chronicle,
    Mods,
}

fn garden_action(message: &str) -> Option<GardenAction> {
    match message {
        "PausePanelMessage:OpenLootFilter" => Some(GardenAction::LootFilter),
        "PanelManager:OpenPanel:ChroniclePanel" => Some(GardenAction::Chronicle),
        m if m == crate::mods_panel::OPEN_MESSAGE => Some(GardenAction::Mods),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct Garden {
    loot: bool,
    chronicle: bool,
    mods: bool,
    selected: Option<GardenAction>,
}

thread_local! {
    static GARDEN: std::cell::Cell<Option<Garden>> = const { std::cell::Cell::new(None) };
}

/// Scope the optional rows to this host frame, including the overlay's keyboard focus calculation.
/// Other viewers and other windows retain their original menus.
pub fn garden_frame<T>(loot: bool, chronicle: bool, frame: impl FnOnce() -> T) -> (T, Option<GardenAction>) {
    garden_frame_with_mods(loot, chronicle, false, frame)
}

/// Scope the optional host rows (including the Mods button) to this host frame.
pub fn garden_frame_with_mods<T>(
    loot: bool,
    chronicle: bool,
    mods: bool,
    frame: impl FnOnce() -> T,
) -> (T, Option<GardenAction>) {
    struct Restore(Option<Garden>);
    impl Drop for Restore {
        fn drop(&mut self) { GARDEN.set(self.0); }
    }
    let _restore = Restore(GARDEN.replace(Some(Garden { loot, chronicle, mods, selected: None })));
    let out = frame();
    (out, GARDEN.get().and_then(|state| state.selected))
}

pub fn action_of(message: &str) -> Option<Action> {
    match message {
        "PanelManager:OpenPanel:SettingsPanel" => Some(Action::Options),
        "PausePanelMessage:ExitGame" => Some(Action::Exit),
        "PausePanelMessage:Close" => Some(Action::Close),
        crate::bestiary::OPEN_MESSAGE => Some(Action::Bestiary),
        _ if GARDEN.get().is_some() && garden_action(message).is_some() => Some(Action::None),
        _ => None,
    }
}

pub fn layout_name(_ui: &Ui) -> &'static str {
    LAYOUT
}

/// Buttons of a table widget, in row order.
pub fn rows(ui: &Ui, file: &str, table: &str) -> Vec<Row> {
    let lay = ui.assets.layout(file);
    let Some(t) = jsonc::find(&lay, table) else { return Vec::new() };
    let mut out = Vec::new();
    for r in t.get("children").and_then(Value::as_array).into_iter().flatten() {
        for b in r.get("children").and_then(Value::as_array).into_iter().flatten() {
            let name = b.get("name").and_then(Value::as_str).unwrap_or("").to_string();
            let fields = ui.assets.profile.resolve(b.get("fields").unwrap_or(&Value::Null));
            let message = fields.get("onClickMessage").and_then(Value::as_str).unwrap_or("").to_string();
            out.push(Row { name, message, fields });
        }
    }
    out
}

/// Bestiary follows the visible layout rows and uses the
/// first row's button and text fields with its own label and message.
/// The host lists the Bestiary row (d2r-client turns it off with its bestiary module).
static BESTIARY_ROW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Show or hide the Bestiary row of the menu (process wide; default shown).
pub fn set_bestiary_row(on: bool) {
    BESTIARY_ROW.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn all_rows(ui: &Ui) -> Vec<Row> {
    let mut v = rows(ui, layout_name(ui), "PauseTable");
    if let Some(host) = GARDEN.get() {
        v.extend(rows(ui, GARDEN_LAYOUT, "PauseTableExtra").into_iter().filter(|row| match garden_action(&row.message) {
            Some(GardenAction::LootFilter) => host.loot,
            Some(GardenAction::Chronicle) => host.chronicle,
            Some(GardenAction::Mods) | None => false,
        }));
    }
    if BESTIARY_ROW.load(std::sync::atomic::Ordering::Relaxed) {
        if let Some(first) = v.first() {
            let mut fields = first.fields.clone();
            if let Some(m) = fields.as_object_mut() {
                m.insert("textString".into(), Value::from("Bestiary"));
                m.insert("onClickMessage".into(), Value::from(crate::bestiary::OPEN_MESSAGE));
            }
            v.push(Row { name: "Bestiary".into(), message: crate::bestiary::OPEN_MESSAGE.into(), fields });
        }
    }
    if GARDEN.get().is_some_and(|host| host.mods) {
        if let Some(first) = v.first() {
            let mut fields = first.fields.clone();
            if let Some(m) = fields.as_object_mut() {
                m.insert("textString".into(), Value::from("Mods"));
                m.insert("onClickMessage".into(), Value::from(crate::mods_panel::OPEN_MESSAGE));
            }
            v.push(Row { name: "Mods".into(), message: crate::mods_panel::OPEN_MESSAGE.into(), fields });
        }
    }
    v
}

/// Index of the layout's `defaultWidget` (ReturnToGame).
pub fn default_focus(ui: &Ui) -> usize {
    let f = layout_name(ui);
    let lay = ui.assets.layout(f);
    let def = lay.get("fields").and_then(|x| x.get("defaultWidget")).and_then(Value::as_str).unwrap_or("ReturnToGame").to_string();
    all_rows(ui).iter().position(|r| r.name == def).unwrap_or(0)
}

/// Darkening colour of the pause panel (`TransparentBG`).
pub fn darken(ui: &Ui) -> [f32; 4] {
    let f = ui.assets.fields(layout_name(ui), "TransparentBG");
    jsonc::color_of(f.get("color")).unwrap_or([0., 0., 0., 0.5])
}

/// Draws the menu; `focus` = keyboard focus row (hover moves it: `focusOnMouseOver`).
/// `activate` = Return pressed this frame. `time` drives the logo animation.
pub fn draw(ui: &mut Ui, focus: &mut usize, activate: bool, time: f64, darken_bg: bool) -> Action {
    let file = layout_name(ui);
    if darken_bg {
        let c = darken(ui);
        let (w, h) = (ui.w, ui.h);
        ui.fill(Rect::new(0., 0., w, h), c);
    }
    // logo
    let logo_anchor = xy_of(ui.assets.fields(file, "LogoWidget").get("anchor"));
    for name in ["FullGlow", "Logo", "ResurrectedText", "BottomFlames"] {
        let f = ui.assets.fields(file, name);
        let Some(fname) = f.get("filename").and_then(Value::as_str).map(str::to_string) else { continue };
        let r = rect_of(f.get("rect"));
        let at = ui.anchored(logo_anchor, [r.x, r.y]);
        let frame = match (num(f.get("fps")), ui.sheet(&fname)) {
            (Some(fps), Some(s)) => ((time * fps as f64).floor() as u64 % s.frames.max(1) as u64) as u32,
            _ => 0,
        };
        ui.image(&fname, frame, at, [1.; 4]);
    }
    // "Paused"
    let pf = ui.assets.fields(file, "PauseText");
    let st = style::style_of(pf.get("style").unwrap_or(&Value::Null));
    let pr = rect_of(pf.get("rect"));
    let c = ui.anchored(xy_of(pf.get("anchor")), [pr.x, pr.y]);
    let label = ui.assets.text(pf.get("text").and_then(Value::as_str).unwrap_or("@Paused"));
    ui.text(&label, &st.align(HAlign::Center, VAlign::Center), Rect::new(c[0] - 2000., c[1], 4000., 0.));
    // tables
    let mut action = Action::None;
    let mut idx = 0usize;
    for table in ["PauseTable"] {
        let tf = ui.assets.fields(file, table);
        let tr = rect_of(tf.get("rect"));
        let origin = ui.anchored(xy_of(tf.get("anchor")), [tr.x, tr.y]);
        let row_h = ui.px(num(tf.get("rowHeight")).unwrap_or(140.));
        let col_w = ui.px(tf.get("columns").and_then(|c| c.get(0)).and_then(|c| num(c.get("width"))).unwrap_or(658.));
        // The optional host rows and Bestiary share the extra table in focus order.
        let mut extra_index = 0;
        for (i, row) in all_rows(ui).into_iter().enumerate() {
            let sheet = row.fields.get("filename").and_then(Value::as_str).unwrap_or("PauseMenu\\PauseButton").to_string();
            let sz = ui.sheet_px(&sheet);
            let mut cell = Rect::new(origin[0], origin[1] + row_h * i as f32, col_w, row_h);
            let child = garden_action(&row.message);
            if child.is_some() || row.message == crate::bestiary::OPEN_MESSAGE {
                if extra_index == 0 {
                    let divider = ui.assets.fields(GARDEN_LAYOUT, "LootChron Separator");
                    if let Some(sheet) = divider.get("filename").and_then(Value::as_str) {
                        let r = rect_of(divider.get("rect"));
                        let at = ui.anchored(xy_of(divider.get("anchor")), [r.x, r.y]);
                        ui.image(sheet, 0, at, [1.; 4]);
                    }
                }
                let extra = ui.assets.fields(GARDEN_LAYOUT, "PauseTableExtra");
                if let Some(rect) = extra.get("rect") {
                    let r = rect_of(Some(rect));
                    let at = ui.anchored(xy_of(extra.get("anchor")), [r.x, r.y]);
                    let height = num(extra.get("rowHeight")).map_or(row_h, |h| ui.px(h));
                    let width = num(extra.pointer("/columns/0/width")).map_or(col_w, |w| ui.px(w));
                    cell = Rect::new(at[0], at[1] + height * extra_index as f32, width, height);
                }
                extra_index += 1;
            }
            let at = [cell.x + (cell.w - sz[0]) * 0.5, cell.y + (cell.h - sz[1]) * 0.5];
            let frames = Frames {
                hovered: num(row.fields.get("hoveredFrame")).map(|x| x as u32).unwrap_or(3),
                disabled: num(row.fields.get("disabledFrame")).map(|x| x as u32).unwrap_or(2),
                ..Default::default()
            };
            let label = ui.assets.text(row.fields.get("textString").and_then(Value::as_str).unwrap_or(""));
            let st = style::button_text(&row.fields);
            let act = action_of(&row.message);
            let enabled = act.is_some();
            let sound = row.fields.get("sound").and_then(Value::as_str).map(str::to_string);
            let resp = ui.button(&format!("pause/{}", row.name), &sheet, frames, at, &label, &st, enabled, *focus == idx, sound.as_deref());
            if resp.hovered {
                *focus = idx;
            }
            if resp.clicked || (activate && *focus == idx && enabled) {
                action = act.unwrap_or(Action::None);
                if let Some(mut host) = GARDEN.get() {
                    host.selected = child;
                    GARDEN.set(Some(host));
                }
            }
            idx += 1;
        }
    }
    action
}

/// Lists every sprite sheet referenced by the pause menu layout (animated logo parts, table
/// buttons, and garden divider) so the host can prefetch them off the main thread.
pub fn sheet_files(assets: &crate::assets::Assets) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in ["FullGlow", "Logo", "ResurrectedText", "BottomFlames"] {
        if let Some(f) = assets.fields(LAYOUT, name).get("filename").and_then(Value::as_str) {
            out.push(f.to_string());
        }
    }
    let lay = assets.layout(LAYOUT);
    if let Some(t) = jsonc::find(&lay, "PauseTable") {
        for r in t.get("children").and_then(Value::as_array).into_iter().flatten() {
            for b in r.get("children").and_then(Value::as_array).into_iter().flatten() {
                let fields = assets.profile.resolve(b.get("fields").unwrap_or(&Value::Null));
                let sheet = fields
                    .get("filename")
                    .and_then(Value::as_str)
                    .unwrap_or("PauseMenu\\PauseButton");
                out.push(sheet.to_string());
            }
        }
    } else {
        out.push("PauseMenu\\PauseButton".to_string());
    }
    if let Some(f) = assets.fields(GARDEN_LAYOUT, "LootChron Separator").get("filename").and_then(Value::as_str) {
        out.push(f.to_string());
    }
    out.retain(|f| !f.is_empty());
    out.sort_unstable();
    out.dedup();
    out
}
