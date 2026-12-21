//! Character select's Play dialog uses the installed HD layout. The difficulty number is the suffix of each
//! button's CharacterSelect:LoadCharacter message.

use crate::assets::{Assets, Face};
use crate::draw::Rect;
use crate::text::{HAlign, Style, VAlign};
use crate::ui::Ui;

pub use super::RegionOption;
use super::text_input::TextKey;
use super::tree::{self, Tree};
use super::{draw_outline, region_dropdown, region_dropdown_id, selected_region_preference, update_region_list};

pub const FILE: &str = "characterdifficultymodalhd.json";
const CHOOSE: &str = "CharacterSelect:LoadCharacter:";
const REGION_SCOPE: &str = "frontend/play-difficulty";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayDifficultyState {
    pub regions: Vec<RegionOption>,
    pub selected_region: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayDifficultyChoice {
    pub difficulty: u8,
    pub preferred_region: Option<String>,
    pub allow_community: bool,
}

impl PlayDifficultyState {
    pub fn set_regions(&mut self, regions: Vec<RegionOption>) {
        update_region_list(&mut self.regions, &mut self.selected_region, regions);
    }

    pub fn selected_preference(&self) -> (Option<String>, bool) {
        selected_region_preference(&self.regions, self.selected_region)
    }

    pub fn choice(&self, difficulty: u8) -> PlayDifficultyChoice {
        let (preferred_region, allow_community) = self.selected_preference();
        PlayDifficultyChoice { difficulty, preferred_region, allow_community }
    }
}

pub fn eligible(difficulty: u8, max: u8) -> bool {
    difficulty <= 2 && difficulty <= max
}

/// Keyboard shortcuts for Character Select Difficulty Modal (`N` Normal, `M` Nightmare,
/// `H` Hell, `Enter` highest unlocked difficulty; `D2R_DIFFICULTY_KEYS=0` disables).
pub fn difficulty_keys_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_DIFFICULTY_KEYS").map_or(true, |v| v.trim() != "0"))
}

pub fn key_choice(keys: &[TextKey], max: u8) -> Option<u8> {
    if !difficulty_keys_on() {
        return None;
    }
    for k in keys {
        let want = match k {
            TextKey::Char('n' | 'N') => Some(0),
            TextKey::Char('m' | 'M') => Some(1),
            TextKey::Char('h' | 'H') => Some(2),
            TextKey::Enter => Some(max.min(2)),
            _ => None,
        };
        if let Some(d) = want.filter(|&d| eligible(d, max)) {
            return Some(d);
        }
    }
    None
}

pub(super) fn load(assets: &Assets) -> Result<Tree, String> {
    let mut layout = Tree::load(assets, FILE)?;
    let frame_index = layout.index("Frame").ok_or("difficulty modal has no frame")?;
    let frame = &layout.nodes[frame_index];
    let art = frame.str("filename").and_then(|path| assets.sheet(path)).ok_or("difficulty modal frame art is missing")?;
    let parent_anchor = frame.anchor;
    // The title and buttons are centred inside the frame in the field reference. Their own x=0.5
    // anchor is a fraction of that sprite's width, as with the settings cog under Play.
    for node in layout.nodes.iter_mut().filter(|n| n.parent == Some(frame_index)) {
        node.at[0] += (node.anchor[0] - parent_anchor[0]) * art.frame_w as f32;
        node.anchor[0] = parent_anchor[0];
    }
    Ok(layout)
}

/// Draws over character select. Escape and screen-level input blocking belong to the host.
pub fn draw(ui: &mut Ui<'_>, layout: &Tree, max: u8) -> Option<u8> {
    // The playtest reference shows the scene and controls darkened below the modal.
    // The installed layout has no dimmer value, so this is a presentation approximation.
    ui.fill(Rect::new(0., 0., ui.w, ui.h), [0., 0., 0., 0.5]);
    let mut chosen = None;
    for node in &layout.nodes {
        if let Some(difficulty) = node.str("onClickMessage").and_then(|msg| msg.strip_prefix(CHOOSE)).and_then(|value| value.parse::<u8>().ok()) {
            if tree::button(ui, "frontend/play-difficulty", node, [0., 0.], eligible(difficulty, max)) {
                chosen = Some(difficulty);
            }
        } else if node.name == "Prompt" {
            let text = node.str("text").map(|key| ui.assets.text(key)).unwrap_or_default();
            let style = node.style("style");
            ui.text(&text, &style.align(style.h, VAlign::Top), tree::rect(ui, node, [0., 0.]));
        } else {
            tree::draw_static(ui, node, [0., 0.]);
        }
    }
    chosen
}

fn region_panel_rects(ui: &Ui<'_>, layout: &Tree) -> (Rect, Rect, Rect) {
    let frame = layout
        .get("Frame")
        .map(|n| tree::rect(ui, n, [0., 0.]))
        .filter(|r| r.w > 0. && r.h > 0.)
        .unwrap_or_else(|| Rect::new(ui.w * 0.5 - ui.px(272.), ui.h * 0.5 - ui.px(270.), ui.px(544.), ui.px(540.)));
    let panel_w = frame.w.max(ui.px(480.));
    let panel_h = ui.px(124.);
    let panel_x = frame.x + (frame.w - panel_w) * 0.5;
    let panel_y = frame.bottom() + ui.px(12.);
    let panel = Rect::new(panel_x, panel_y, panel_w, panel_h);
    let pad = ui.px(24.);
    let label = Rect::new(panel.x + pad, panel.y + ui.px(10.), (panel.w - pad * 2.).max(0.), ui.px(32.));
    let field = Rect::new(panel.x + pad, panel.y + ui.px(46.), (panel.w - pad * 2.).max(0.), ui.px(62.));
    (panel, label, field)
}

pub fn draw_with_regions(ui: &mut Ui<'_>, layout: &Tree, max: u8, state: &mut PlayDifficultyState) -> Option<PlayDifficultyChoice> {
    let did = region_dropdown_id(REGION_SCOPE);
    if state.regions.is_empty() {
        if ui.st.open_dropdown == Some(did) {
            ui.st.open_dropdown = None;
            ui.st.scroll.remove(&did);
        }
        return draw(ui, layout, max).map(|difficulty| state.choice(difficulty));
    }
    let dropdown_open = !ui.pointer_blocked() && ui.st.open_dropdown == Some(did);
    let chosen = ui.with_pointer_blocked(dropdown_open, |ui| draw(ui, layout, max));
    let (panel, label_rect, field_rect) = region_panel_rects(ui, layout);
    ui.fill(panel, [0.06, 0.05, 0.05, 0.92]);
    draw_outline(ui, panel, ui.px(2.), [0.52, 0.44, 0.28, 0.9]);
    let gold = crate::jsonc::color_of(Some(&ui.assets.var("FontColorGoldYellow"))).unwrap_or([0.78, 0.70, 0.47, 1.]);
    let label_st = Style::new(Face::Exocet, 22., gold).align(HAlign::Left, VAlign::Center);
    ui.text("Region", &label_st, label_rect);
    region_dropdown(ui, REGION_SCOPE, field_rect, &mut state.selected_region, &state.regions, true, false);
    if chosen.is_some() && ui.st.open_dropdown == Some(did) {
        ui.st.open_dropdown = None;
        ui.st.scroll.remove(&did);
    }
    chosen.map(|difficulty| state.choice(difficulty))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn difficulty_modal_keyboard_shortcuts_respect_unlocked_max() {
        assert!(difficulty_keys_on());
        // Normal-only character (max = 0): N and Enter choose Normal (0); M and H are blocked.
        assert_eq!(key_choice(&[TextKey::Char('n')], 0), Some(0));
        assert_eq!(key_choice(&[TextKey::Char('N')], 0), Some(0));
        assert_eq!(key_choice(&[TextKey::Char('m')], 0), None);
        assert_eq!(key_choice(&[TextKey::Char('h')], 0), None);
        assert_eq!(key_choice(&[TextKey::Enter], 0), Some(0));

        // Nightmare character (max = 1): N=0, M=1, Enter=1; H blocked.
        assert_eq!(key_choice(&[TextKey::Char('n')], 1), Some(0));
        assert_eq!(key_choice(&[TextKey::Char('M')], 1), Some(1));
        assert_eq!(key_choice(&[TextKey::Char('h')], 1), None);
        assert_eq!(key_choice(&[TextKey::Enter], 1), Some(1));

        // Hell character (max = 2): N=0, M=1, H=2, Enter=2.
        assert_eq!(key_choice(&[TextKey::Char('n')], 2), Some(0));
        assert_eq!(key_choice(&[TextKey::Char('m')], 2), Some(1));
        assert_eq!(key_choice(&[TextKey::Char('H')], 2), Some(2));
        assert_eq!(key_choice(&[TextKey::Enter], 2), Some(2));
        assert_eq!(key_choice(&[TextKey::Escape], 2), None);
    }

    #[test]
    fn play_difficulty_state_regions_and_preferences() {
        let mut state = PlayDifficultyState::default();
        assert_eq!(state.selected_preference(), (None, false));
        assert_eq!(
            state.choice(1),
            PlayDifficultyChoice { difficulty: 1, preferred_region: None, allow_community: false }
        );

        let us = RegionOption { id: Some("us-east".into()), label: "US East".into(), rtt_ms: Some(25), player_hosted: false, host_name: String::new(), free_seats: 50 };
        let comm = RegionOption { id: Some("comm-42".into()), label: "NA".into(), rtt_ms: Some(60), player_hosted: true, host_name: "Charsi".into(), free_seats: 6 };
        state.set_regions(vec![RegionOption::auto(), us.clone(), comm.clone()]);
        assert_eq!(state.selected_region, 0);
        assert_eq!(state.choice(2), PlayDifficultyChoice { difficulty: 2, preferred_region: None, allow_community: false });

        state.selected_region = 1;
        assert_eq!(
            state.choice(0),
            PlayDifficultyChoice { difficulty: 0, preferred_region: Some("us-east".into()), allow_community: false }
        );

        state.selected_region = 2;
        assert_eq!(
            state.choice(2),
            PlayDifficultyChoice { difficulty: 2, preferred_region: Some("comm-42".into()), allow_community: true }
        );

        // Reorder preserves selection by id; removal falls back to 0 (Auto).
        state.set_regions(vec![RegionOption::auto(), comm, us.clone()]);
        assert_eq!(state.selected_region, 1);
        assert_eq!(state.selected_preference(), (Some("comm-42".into()), true));

        state.set_regions(vec![RegionOption::auto(), us]);
        assert_eq!(state.selected_region, 0);
        assert_eq!(state.selected_preference(), (None, false));
    }

    #[test]
    fn installed_play_difficulty_draw_with_regions_blocks_underlying_clicks() {
        use super::super::testing::{click, dump, frames, idle, installed};
        use crate::ui::UiState;

        let (assets, mut fonts) = installed();
        let layout = load(&assets).expect("installed play_difficulty layout");
        let (w, h) = (1920, 1080);
        let mut st = UiState::default();

        // Empty regions renders identically to draw and returns default preference.
        let mut empty_state = PlayDifficultyState::default();
        let mut normal_center = [0.; 2];
        let mut empty_choice = None;
        frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| {
            normal_center = tree::rect(ui, layout.get("Normal").unwrap(), [0., 0.]).center();
            let _ = draw_with_regions(ui, &layout, 2, &mut empty_state);
        });
        frames(&assets, &mut fonts, &mut st, &click(normal_center), w, h, |ui, _| {
            if let Some(c) = draw_with_regions(ui, &layout, 2, &mut empty_state) {
                empty_choice = Some(c);
            }
        });
        assert_eq!(
            empty_choice,
            Some(PlayDifficultyChoice { difficulty: 0, preferred_region: None, allow_community: false })
        );

        // Non-empty regions: open dropdown blocks clicks on difficulty buttons, selects region, then propagates on difficulty click.
        let mut state = PlayDifficultyState::default();
        state.set_regions(vec![
            RegionOption::auto(),
            RegionOption { id: Some("eu-west".into()), label: "EU West".into(), rtt_ms: Some(44), player_hosted: false, host_name: String::new(), free_seats: 32 },
            RegionOption { id: Some("comm-charsi".into()), label: "EU".into(), rtt_ms: Some(71), player_hosted: true, host_name: "Charsi".into(), free_seats: 8 },
        ]);
        let mut field_rect = Rect::new(0., 0., 0., 0.);
        let closed = frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| {
            field_rect = region_panel_rects(ui, &layout).2;
            let _ = draw_with_regions(ui, &layout, 2, &mut state);
        });
        let _ = dump("play-difficulty-regions-closed.png", &closed, &fonts, w, h);

        frames(&assets, &mut fonts, &mut st, &click(field_rect.center()), w, h, |ui, _| {
            let _ = draw_with_regions(ui, &layout, 2, &mut state);
        });
        assert_eq!(st.open_dropdown, Some(region_dropdown_id(REGION_SCOPE)));
        let open = frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| {
            let _ = draw_with_regions(ui, &layout, 2, &mut state);
        });
        let _ = dump("play-difficulty-regions-open.png", &open, &fonts, w, h);

        // Clicking Normal while dropdown is open closes the dropdown without selecting Normal.
        let mut accidental = None;
        frames(&assets, &mut fonts, &mut st, &click(normal_center), w, h, |ui, _| {
            if let Some(c) = draw_with_regions(ui, &layout, 2, &mut state) {
                accidental = Some(c);
            }
        });
        assert_eq!(accidental, None, "open dropdown must capture clicks before difficulty buttons");
        assert_eq!(st.open_dropdown, None);

        // Re-open dropdown and pick row 2 (community host), then click Hell.
        frames(&assets, &mut fonts, &mut st, &click(field_rect.center()), w, h, |ui, _| {
            let _ = draw_with_regions(ui, &layout, 2, &mut state);
        });
        let row2 = super::super::dropdown_list::row_rect(field_rect, 2, state.regions.len(), false);
        frames(&assets, &mut fonts, &mut st, &click(row2.center()), w, h, |ui, _| {
            let _ = draw_with_regions(ui, &layout, 2, &mut state);
        });
        assert_eq!(state.selected_region, 2);
        assert_eq!(st.open_dropdown, None);

        let mut hell_center = [0.; 2];
        frames(&assets, &mut fonts, &mut st, &[idle()], w, h, |ui, _| {
            hell_center = tree::rect(ui, layout.get("Hell").unwrap(), [0., 0.]).center();
            let _ = draw_with_regions(ui, &layout, 2, &mut state);
        });
        let mut chosen = None;
        frames(&assets, &mut fonts, &mut st, &click(hell_center), w, h, |ui, _| {
            if let Some(c) = draw_with_regions(ui, &layout, 2, &mut state) {
                chosen = Some(c);
            }
        });
        assert_eq!(
            chosen,
            Some(PlayDifficultyChoice {
                difficulty: 2,
                preferred_region: Some("comm-charsi".into()),
                allow_community: true,
            })
        );
    }
}
