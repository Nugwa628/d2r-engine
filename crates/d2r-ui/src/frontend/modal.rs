//! The realm screens' confirmation modal: `confirmationmodalhd.json` (Frame `Panel\Modals\Modal_No_Title_BG`, Prompt,
//! Confirm and Dismiss `Panel\Modals\ModalButton`) and `deletecharactermodalhd.json` based on it.
//!
//! SOURCE: `strdeletecharmessage` reads "Press and hold to permanently delete all versions of this character.", so
//! the delete modal's Confirm is a press-and-hold button.
//! SOURCE (retail D2R capture): idle buttons read YES (`@strdeletecharok`) / NO (`@strdeletecharnot`); holding YES
//! counts down 5 -> 4 -> 3 -> 2 -> 1 in place of the YES label over 5.0 seconds, resets to YES if released early,
//! and deletes only after the full 5.0 seconds.
//! HYPOTHESIS: messages (realm errors) and the Convert to Expansion question use the same modal; the original's
//! convert modal layout was not read. With one button, Dismiss is hidden.

use super::tree::{self, Tree};
use crate::draw::Rect;
use crate::ui::Ui;

pub const CONFIRM_FILE: &str = "confirmationmodalhd.json";
pub const DELETE_FILE: &str = "deletecharactermodalhd.json";
pub const HOLD_S: f32 = 5.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Modal {
    pub prompt: String,
    /// label keys or text (`@` keys resolve)
    pub confirm: String,
    pub dismiss: Option<String>,
    /// seconds Confirm must be held; None: a click
    pub hold_s: Option<f32>,
    held: f32,
}

impl Modal {
    pub fn new(prompt: impl Into<String>, confirm: &str, dismiss: Option<&str>) -> Self {
        Self { prompt: prompt.into(), confirm: confirm.into(), dismiss: dismiss.map(str::to_string), hold_s: None, held: 0. }
    }

    /// The delete modal with its installed labels.
    pub fn delete(tree: &Tree) -> Self {
        let text = |name: &str, key: &str, d: &str| tree.get(name).and_then(|n| n.str(key)).unwrap_or(d).to_string();
        Self {
            prompt: text("Prompt", "text", "@strdeletecharmessage"),
            confirm: text("Confirm", "textString", "@strdeletecharok"),
            dismiss: Some(text("Dismiss", "textString", "@strdeletecharnot")),
            hold_s: Some(HOLD_S),
            held: 0.,
        }
    }

    /// A message with one OK button.
    pub fn message(text: impl Into<String>) -> Self {
        Self::new(text, "@strOk", None)
    }

    /// Draws the modal; Some(true) on Confirm (or Enter), Some(false) on Dismiss (or Escape).
    pub fn draw(&mut self, ui: &mut Ui<'_>, tree: &Tree, enter: bool, escape: bool) -> Option<bool> {
        self.draw_with_centered_ok(ui, tree, enter, escape, false)
    }

    fn centered_x(&self, origin: f32, width: f32, button: f32) -> Option<f32> {
        (self.dismiss.is_none() && self.hold_s.is_none()
            && origin.is_finite() && width.is_finite() && button > 0. && width >= button)
            .then(|| (origin + (width - button) * 0.5).round())
    }

    /// Opt in for notices. Preserve the layout for paired buttons and hold actions.
    pub fn draw_with_centered_ok(&mut self, ui: &mut Ui<'_>, tree: &Tree, enter: bool, escape: bool, center: bool) -> Option<bool> {
        // the modal takes the whole screen's clicks (HYPOTHESIS: the original dims nothing; ClickCatcher covers the
        // frame only, the panels below are blocked by the host while the modal is open)
        let mut out = None;
        for n in &tree.nodes {
            match n.name.as_str() {
                "Prompt" => {
                    let text = ui.assets.text(&self.prompt);
                    let mut style = n.style("style");
                    style.h = crate::text::HAlign::Center;
                    let r = tree::rect(ui, n, [0., 0.]);
                    draw_wrapped_prompt(ui, &text, &style, r);
                }
                "Confirm" => {
                    let sheet = n.str("filename").unwrap_or("");
                    let mut at = tree::origin(ui, n, [0., 0.]);
                    // Drawing and hit testing use this same origin.
                    if center && let Some(r) = Self::frame_rect(ui, tree)
                        && let Some(x) = self.centered_x(r.x, r.w, ui.sheet_px(sheet)[0])
                    {
                        at[0] = x;
                    }
                    let style = crate::style::button_text(&n.fields).align(crate::text::HAlign::Center, crate::text::VAlign::Center);
                    match self.hold_s {
                        Some(need) => {
                            let resp = ui.button("frontend/modal/confirm", sheet, n.frames(), at, "", &style, true, false, None);
                            let mut shown = ui.assets.text(&self.confirm);
                            if resp.held {
                                let dt = if ui.input.dt.is_finite() && ui.input.dt > 0. { ui.input.dt } else { 0. };
                                self.held += dt;
                                if self.held >= need {
                                    self.held = 0.;
                                    out = Some(true);
                                } else {
                                    shown = format!("{}", hold_countdown_seconds(need, self.held));
                                }
                            } else {
                                self.held = 0.;
                            }
                            if let Some(s) = ui.sheet(sheet) {
                                let r = Rect::new(at[0], at[1], ui.px(s.frame_w as f32), ui.px(s.h as f32));
                                ui.text(&shown, &style, r);
                            }
                        }
                        None => {
                            let label = ui.assets.text(&self.confirm);
                            if ui.button("frontend/modal/confirm", sheet, n.frames(), at, &label, &style, true, false, None).clicked {
                                out = Some(true);
                            }
                        }
                    }
                }
                "Dismiss" => {
                    let Some(key) = &self.dismiss else { continue };
                    let label = ui.assets.text(key);
                    let at = tree::origin(ui, n, [0., 0.]);
                    let style = crate::style::button_text(&n.fields).align(crate::text::HAlign::Center, crate::text::VAlign::Center);
                    if ui.button("frontend/modal/dismiss", n.str("filename").unwrap_or(""), n.frames(), at, &label, &style, true, false, None).clicked {
                        out = Some(false);
                    }
                }
                _ => tree::draw_static(ui, n, [0., 0.]),
            }
        }
        if enter && self.hold_s.is_none() {
            out = Some(true);
        }
        if escape {
            out = Some(false);
        }
        // the frame and everything outside it swallow the click
        if ui.input.pressed {
            ui.consumed = true;
        }
        out
    }

    /// The frame rect (for tests and click routing).
    pub fn frame_rect(ui: &Ui<'_>, tree: &Tree) -> Option<Rect> {
        tree.get("Frame").map(|n| tree::rect(ui, n, [0., 0.]))
    }
}

/// Displayed integer countdown seconds while holding a hold-to-confirm button (e.g. 5 -> 4 -> 3 -> 2 -> 1).
pub fn hold_countdown_seconds(need: f32, held: f32) -> u32 {
    let max_sec = (need.ceil() as u32).max(1);
    ((need - held).ceil() as u32).clamp(1, max_sec)
}

/// Renders a modal prompt preserving explicit line breaks (`\n`), greedy-wrapping each paragraph to `r.w`,
/// and clipping to `r` so long server/error messages stay cleanly inside the modal frame.
fn draw_wrapped_prompt(ui: &mut Ui<'_>, text: &str, style: &crate::text::Style, r: Rect) {
    if r.w <= 0. || (!text.contains('\n') && ui.text_width(text, style) <= r.w) {
        ui.push_clip(r);
        ui.text(text, style, r);
        ui.pop_clip();
        return;
    }
    let mut lines: Vec<String> = Vec::new();
    for para in text.split('\n') {
        let para = para.trim_end_matches('\r');
        if para.trim().is_empty() {
            lines.push(String::new());
            continue;
        }
        let start = lines.len();
        for word in para.split_whitespace() {
            let has_line = lines.len() > start;
            match lines.last_mut().filter(|_| has_line) {
                Some(line) if ui.text_width(&format!("{line} {word}"), style) <= r.w => {
                    line.push(' ');
                    line.push_str(word);
                }
                _ => lines.push(word.to_string()),
            }
        }
    }
    let line_h = ui.px(style.size * crate::text::PX_PER_POINT * 1.2);
    let total_h = line_h * lines.len() as f32;
    let top = match style.v {
        crate::text::VAlign::Center if total_h <= r.h => r.y + (r.h - total_h) * 0.5,
        _ => r.y,
    };
    let one = style.clone().align(style.h, crate::text::VAlign::Center);
    ui.push_clip(r);
    for (k, line) in lines.iter().enumerate() {
        if !line.is_empty() {
            ui.text(line, &one, Rect::new(r.x, top + line_h * k as f32, r.w, line_h));
        }
    }
    ui.pop_clip();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_ok_uses_frame_center_and_keeps_other_layouts() {
        let mut m = Modal::message("Notice");
        assert_eq!(m.centered_x(15., 201., 60.), Some(86.));
        assert_eq!(m.centered_x(15., 201., 0.), None);
        assert_eq!(m.centered_x(15., 50., 60.), None);
        m.hold_s = Some(5.);
        assert_eq!(m.centered_x(15., 201., 60.), None);
        m.hold_s = None;
        m.dismiss = Some("Back".into());
        assert_eq!(m.centered_x(15., 201., 60.), None);
    }

    #[test]
    fn delete_hold_countdown_runs_five_to_one() {
        assert_eq!(HOLD_S, 5.0);
        assert_eq!(hold_countdown_seconds(HOLD_S, 0.01), 5);
        assert_eq!(hold_countdown_seconds(HOLD_S, 0.99), 5);
        assert_eq!(hold_countdown_seconds(HOLD_S, 1.01), 4);
        assert_eq!(hold_countdown_seconds(HOLD_S, 2.01), 3);
        assert_eq!(hold_countdown_seconds(HOLD_S, 3.01), 2);
        assert_eq!(hold_countdown_seconds(HOLD_S, 4.01), 1);
        assert_eq!(hold_countdown_seconds(HOLD_S, 4.99), 1);
    }

    #[test]
    fn installed_modal_enter_escape_and_hold_safety() {
        use crate::frontend::testing::{frames, idle, installed};
        use crate::ui::UiState;

        let (assets, mut fonts) = installed();
        let confirm_tree = Tree::load(&assets, CONFIRM_FILE).expect("confirm modal layout");
        let delete_tree = Tree::load(&assets, DELETE_FILE).expect("delete modal layout");
        let mut st = UiState::default();

        // Single-button error modal dismisses on both Enter (true) and Escape (false), preserving newlines.
        let mut err_modal = Modal::message("Failed to join game.\nThe game name was not found.");
        let mut res = None;
        frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, _| {
            res = err_modal.draw(ui, &confirm_tree, true, false);
        });
        assert_eq!(res, Some(true));

        let mut res = None;
        frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, _| {
            res = err_modal.draw(ui, &confirm_tree, false, true);
        });
        assert_eq!(res, Some(false));

        // Hold-to-confirm delete modal never confirms on Enter, but cancels cleanly on Escape.
        let mut del_modal = Modal::delete(&delete_tree);
        let mut res = None;
        frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, _| {
            res = del_modal.draw(ui, &delete_tree, true, false);
        });
        assert_eq!(res, None, "Enter must never bypass 5-second delete hold");

        let mut res = None;
        frames(&assets, &mut fonts, &mut st, &[idle()], 1920, 1080, |ui, _| {
            res = del_modal.draw(ui, &delete_tree, false, true);
        });
        assert_eq!(res, Some(false), "Escape cancels hold modal");
    }
}
