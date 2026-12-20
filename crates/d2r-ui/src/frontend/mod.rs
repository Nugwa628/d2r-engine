//! frontend: the realm screens of the connected client, drawn from the installed HD layouts
//! without the 3D scenes: character select, character create, the lobby with create game and join game, and the
//! confirmation modals. The host (`d2r-client realm`) owns the realm sessions and feeds these screens plain data;
//! the screens return events.
//!
//! SOURCE (installed layouts, 3.3.93847 frozen host; labels are `@` keys of the installed strings):
//! - `characterselectpanelhd.json`, `mainmenupanelhd.json` (Play and Lobby buttons), `deletecharactermodalhd.json`
//!   over `confirmationmodalhd.json`;
//! - `charactercreatepanelhd.json`;
//! - `lobbybackgroundpanelhd.json`, `creategamepanelhd.json`, `joingamepanelhd.json`;
//! - `gamequeuepanelhd.json` and `joingamemodalhd.json` (the create queue and the join waits, `waiting`).
//!
//! Hidden (D2R-only or out of this step): the 3D cameras, player loaders and figurines, the Warlock and the RotW
//! version, Toggle Legacy, the upsell, the loading logo, the online game settings cog, the chat gem and chat
//! arrows, Allow Battle.net Friends, Item Spacing, Desecrated (Terror) Zones, the ping and desecrated indicators,
//! the Ladder tab and the join list's difficulty filter (its background sprite is not named in the layout).
//! The sign-in screen has no installed layout (step 2 of the plan waits for the user's decision).

pub mod account; // The 1.14d account screens (no installed layout)
pub mod brand; // The optional backdrop and logo behind the sign-in and account screens
pub mod character_create;
pub mod character_select;
pub mod chat;
pub mod dropdown_list; // The open dropdown list measured on ref 11
pub mod game_chat; // The in-game chat window (refs 31 to 36)
pub mod friends;
pub mod ladder;
pub mod stage3d;
pub mod tcpip; // tcpip-ui: the offline TCP/IP host and join controls
pub mod lobby;
pub mod login; // The Battle.net sign-in screen (no installed layout)
pub mod modal;
pub mod play_difficulty;
pub mod text_input;
pub mod tree;
pub mod waiting;

use crate::assets::Assets;
use crate::jsonc;
use crate::text::Style;
use crate::ui::{ScrollParts, Ui};
use serde_json::Value;
use tree::{Node, Tree};

pub use text_input::{Charset, TextEvent, TextInput, TextKey};

/// MCP class order (Amazon = 0) and the installed class name keys.
pub const CLASS_KEYS: [&str; 8] = ["Amazon", "Sorceress", "Necromancer", "Paladin", "Barbarian", "Druid", "Assassin", "Warlock"];
/// Class description keys in the same order (installed strings).
pub const CLASS_DESCRIPTIONS: [&str; 8] = ["strAmazonDesc", "strSorcDesc", "strNecroDesc", "strPalDesc", "strBarbDesc", "strDruDesc", "strAssDesc", "strWarlockDesc"];
/// The create-game difficulty labels (`creategamepanelhd.json`, `joingamepanelhd.json` `difficultyLabels`).
pub const DIFFICULTY_KEYS: [&str; 3] = ["@strCreateGameNormalText", "@strCreateGameNightmareText", "@strCreateGameHellText"];

/// Every installed layout the realm screens read.
pub struct Layouts {
    pub select: Tree,
    pub menu: Tree,
    /// `mainmenubuttonribbonhd.json`: the left panel of character select (logo, Options, Cinematics, Credits, Exit)
    pub ribbon: Tree,
    pub delete: Tree,
    pub confirm: Tree,
    pub play_difficulty: Tree,
    pub create: Tree,
    pub lobby: Tree,
    pub create_game: Tree,
    pub join_game: Tree,
    pub queue: Tree,
    pub join_modal: Tree,
    pub chat: Tree,
    pub friends: Tree,
    pub add_friend: Tree,
    pub context_menu: Tree,
    pub ladder: Tree,
    /// tcpip-ui: `tcpippanelhd.json` (the join panel's close button and lecture), when installed
    pub tcpip: Option<Tree>,
}

impl Layouts {
    pub fn load(assets: &Assets) -> Result<Self, String> {
        Ok(Self {
            select: Tree::load(assets, character_select::FILE)?,
            menu: character_select::online_play(Tree::load(assets, character_select::MENU_FILE)?),
            ribbon: Tree::load(assets, character_select::RIBBON_FILE)?,
            delete: Tree::load(assets, modal::DELETE_FILE)?,
            confirm: Tree::load(assets, modal::CONFIRM_FILE)?,
            play_difficulty: play_difficulty::load(assets)?,
            create: Tree::load(assets, character_create::FILE)?,
            lobby: Tree::load(assets, lobby::FILE)?,
            create_game: Tree::load(assets, lobby::CREATE_FILE)?,
            join_game: Tree::load(assets, lobby::JOIN_FILE)?,
            queue: Tree::load(assets, waiting::QUEUE_FILE)?,
            join_modal: Tree::load(assets, waiting::JOIN_MODAL_FILE)?,
            chat: Tree::load(assets, chat::FILE)?,
            friends: Tree::load(assets, friends::FILE)?,
            add_friend: Tree::load(assets, friends::ADD_FILE)?,
            context_menu: Tree::load(assets, friends::MENU_FILE)?,
            ladder: Tree::load(assets, ladder::FILE)?,
            tcpip: tcpip::load(assets),
        })
    }
}

/// The installed `PlayerTitle` key of a character (ui.json), or None before its first title.
///
/// SOURCE (public documentation, The Arreat Summit, and the installed keys): the title follows the finished
/// difficulties: classic Sir / Lord / Baron (female Dame / Lady / Baroness), hardcore Count / Duke / King (Countess /
/// Duchess / Queen); expansion Slayer / Champion / Patriarch (Matriarch), hardcore Destroyer / Conqueror / Guardian.
/// SOURCE (legacy code reconstruction, the statstring progression byte): one difficulty is 5 acts in the expansion
/// and 4 in classic, so the title index is `progression / 5` (or `/ 4`), at most 3.
/// The female classes are the Amazon, the Sorceress and the Assassin (MCP classes 0, 1 and 6).
pub fn title_key(class: u8, expansion: bool, hardcore: bool, progression: u8) -> Option<&'static str> {
    let index = (progression / if expansion { 5 } else { 4 }).min(3) as usize;
    if index == 0 {
        return None;
    }
    let female = matches!(class, 0 | 1 | 6);
    let keys: [&str; 3] = match (expansion, hardcore, female) {
        (true, false, false) => ["@MaleSlayerPlayerTitle", "@MaleChampionPlayerTitle", "@PatriarchPlayerTitle"],
        (true, false, true) => ["@FemaleSlayerPlayerTitle", "@FemaleChampionPlayerTitle", "@MatriarchPlayerTitle"],
        (true, true, false) => ["@MaleDestroyerPlayerTitle", "@MaleConquerorPlayerTitle", "@MaleGuardianPlayerTitle"],
        (true, true, true) => ["@FemaleDestroyerPlayerTitle", "@FemaleConquerorPlayerTitle", "@FemaleGuardianPlayerTitle"],
        (false, false, false) => ["@SirPlayerTitle", "@LordPlayerTitle", "@BaronPlayerTitle"],
        (false, false, true) => ["@DamePlayerTitle", "@LadyPlayerTitle", "@BaronessPlayerTitle"],
        (false, true, false) => ["@CountPlayerTitle", "@DukePlayerTitle", "@KingPlayerTitle"],
        (false, true, true) => ["@CountessPlayerTitle", "@DuchessPlayerTitle", "@QueenPlayerTitle"],
    };
    Some(keys[index - 1])
}

/// The text of a row title: an `@` key resolves through the installed strings without its `%s` name slot.
/// HYPOTHESIS (retail capture `ingame-ui-refs` 01): the Title box shows the title word alone ("Matriarch") above
/// the Name box, so the `%s` of the installed format is dropped there.
pub fn title_text(assets: &Assets, title: &str) -> String {
    if !title.starts_with('@') {
        return title.to_string();
    }
    assets.text(title).replace("%s", "").trim().to_string()
}

/// One character of the realm account (MCP_CHARLIST2 and its statstring).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CharacterRow {
    pub name: String,
    /// MCP class, Amazon = 0
    pub class: u8,
    pub level: u8,
    pub hardcore: bool,
    pub dead: bool,
    pub expansion: bool,
    pub ladder: bool,
    /// the title the host derives from progress (an `@` key of [`title_key`] or plain text); `None` puts the name
    /// at `noTitleCharacterNamePosition`
    pub title: Option<String>,
}

/// The installed name of an MCP class (the key itself when out of range).
pub fn class_name(assets: &Assets, class: u8) -> String {
    CLASS_KEYS.get(class as usize).map_or_else(|| format!("class {class}"), |k| assets.text(&format!("@{k}")))
}

/// `LevelAndClassDescription` ("Level %d %s").
pub fn level_class(assets: &Assets, level: u8, class: u8) -> String {
    let fmt = assets.text("@LevelAndClassDescription");
    fmt.replacen("%d", &level.to_string(), 1).replacen("%s", &class_name(assets, class), 1)
}

/// A `ScrollControllerWidget`'s parts (the amounts as the other ui lists read them).
pub fn scroll_parts(n: &Node) -> ScrollParts {
    let s = |k: &str| n.str(k).unwrap_or("").to_string();
    ScrollParts {
        background: String::new(),
        up: s("upArrowFilepath"),
        down: s("downArrowFilepath"),
        thumb: s("barFilepath"),
        // HYPOTHESIS: the realm layouts name no amounts; one row per notch reads naturally, the arrows half a row
        wheel_amount: n.num("wheelScrollAmount").unwrap_or(90.),
        button_amount: n.num("buttonScrollAmount").unwrap_or(60.),
        button_delay_s: n.num("buttonScrollDelayMS").unwrap_or(100.) / 1000.,
        wheel_sound: n.str("wheelScrollSound").map(str::to_string),
        button_sound: n.str("buttonScrollSound").map(str::to_string),
    }
}

/// The `fontStyle` of an input field (falls back to `style`).
pub fn input_style(n: &Node) -> Style {
    let f = n.fields.get("fontStyle").filter(|v| v.is_object()).or_else(|| n.fields.get("style")).unwrap_or(&Value::Null);
    crate::style::style_of(f)
}

/// A `TextBoxWidget`'s `style`, or its `altStyle` when `useAltStyleIfDoesntFit` and the text is wider than the rect.
pub fn fitting_style(ui: &Ui<'_>, n: &Node, text: &str) -> Style {
    let style = n.style("style");
    if n.fields.get("useAltStyleIfDoesntFit").and_then(Value::as_bool) == Some(true) && n.size[0] > 0. && ui.text_width(text, &style) > ui.px(n.size[0]) {
        if let Some(alt) = n.fields.get("altStyle") {
            return crate::style::style_of(alt);
        }
    }
    style
}

/// A `TextBoxWidget` text in its rect, wrapped at the rect width when its style asks for `options.lineWrap`, the
/// lines from the rect top (the layouts' default vertical alignment).
/// HYPOTHESIS: greedy word wrap, lines 1.2 x the font size apart (the options window's wrap rule).
pub fn wrapped_label(ui: &mut Ui<'_>, n: &Node, offset: [f32; 2], text: &str) {
    let wrap = n.fields.get("style").and_then(|s| s.get("options")).and_then(|o| o.get("lineWrap")).and_then(Value::as_bool) == Some(true);
    let style = n.style("style");
    let r = tree::rect(ui, n, offset);
    if !wrap || r.w <= 0. || ui.text_width(text, &style) <= r.w {
        ui.text(text, &style, r);
        return;
    }
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(l) if ui.text_width(&format!("{l} {word}"), &style) <= r.w => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    let line_h = ui.px(style.size * crate::text::PX_PER_POINT * 1.2);
    let one = style.align(style.h, crate::text::VAlign::Center);
    for (k, l) in lines.iter().enumerate() {
        ui.text(l, &one, crate::draw::Rect::new(r.x, r.y + line_h * k as f32, r.w, line_h));
    }
}

/// `text` in `r`, greedy-wrapped at the rect width when it does not fit on one line (the
/// [`wrapped_label`] rule, without its `lineWrap` switch: for texts whose layout is not installed). The block is
/// centred vertically for a centred style, else it starts at the rect top.
pub fn wrapped_text(ui: &mut Ui<'_>, text: &str, style: &crate::text::Style, r: crate::draw::Rect) {
    if r.w <= 0. || ui.text_width(text, style) <= r.w {
        ui.text(text, style, r);
        return;
    }
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(l) if ui.text_width(&format!("{l} {word}"), style) <= r.w => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    let line_h = ui.px(style.size * crate::text::PX_PER_POINT * 1.2);
    let top = match style.v {
        crate::text::VAlign::Center => r.y + (r.h - line_h * lines.len() as f32) * 0.5,
        _ => r.y,
    };
    let one = style.align(style.h, crate::text::VAlign::Center);
    for (k, l) in lines.iter().enumerate() {
        ui.text(l, &one, crate::draw::Rect::new(r.x, top + line_h * k as f32, r.w, line_h));
    }
}

/// Draws the static widgets of `tree` in order (images and labelled text boxes) except the hidden ones, list
/// templates and the ones `own` draws itself (it returns true for those).
pub fn walk(ui: &mut Ui<'_>, tree: &Tree, offset: [f32; 2], hidden: &[&str], mut own: impl FnMut(&mut Ui<'_>, usize, &Node) -> bool) {
    let mut skip_below: Option<usize> = None;
    for (i, n) in tree.nodes.iter().enumerate() {
        if let Some(d) = skip_below {
            if n.depth > d {
                continue;
            }
            skip_below = None;
        }
        if hidden.contains(&n.name.as_str()) || tree.in_list(i) {
            skip_below = Some(n.depth);
            continue;
        }
        if own(ui, i, n) {
            continue;
        }
        tree::draw_static(ui, n, offset);
    }
}

/// Seconds as H:MM:SS (HYPOTHESIS: the installed strings have no elapsed-time format; the logon queue's
/// `LogonQueueEstimatedQueueTimeHMS` uses `%d:%02d:%02d`).
pub fn hms(seconds: u32) -> String {
    format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

pub(crate) fn num_or(v: Option<&Value>, d: f32) -> f32 {
    jsonc::num(v).unwrap_or(d)
}

/// Rasterizes a realm screen's draw list over the dark backdrop and writes it as an RGBA PNG (headless checks).
pub fn write_png(path: &std::path::Path, list: &crate::draw::DrawList, atlas: &crate::text::Atlas, w: u32, h: u32) -> std::io::Result<()> {
    write_png_over(path, list, atlas, w, h, false)
}

/// [`write_png`]; `layer`: no backdrop, the RGB premultiplied by the coverage in alpha (to lay over a 3D frame:
/// out = rgb + frame x (1 - alpha)).
pub fn write_png_over(path: &std::path::Path, list: &crate::draw::DrawList, atlas: &crate::text::Atlas, w: u32, h: u32, layer: bool) -> std::io::Result<()> {
    let mut px = vec![0u8; (w * h * 4) as usize];
    if !layer {
        for p in px.chunks_mut(4) {
            p.copy_from_slice(&[16, 14, 12, 255]);
        }
    }
    crate::draw::raster(list, atlas, &mut px, w, h);
    if !layer {
        for p in px.chunks_mut(4) {
            p[3] = 255;
        }
    }
    let file = std::fs::File::create(path)?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut wr| wr.write_image_data(&px)).map_err(std::io::Error::other)
}

#[cfg(test)]
pub(crate) mod testing {
    use crate::assets::{Assets, GameReader};
    use crate::text::Fonts;
    use crate::ui::{Input, Ui, UiState};

    /// The installed assets and fonts; a test that calls this fails without the installed game files.
    pub fn installed() -> (Assets, Fonts) {
        let reader = GameReader::new().unwrap_or_else(|e| panic!("the installed game files: {e}"));
        let assets = Assets::load(Box::new(reader)).unwrap_or_else(|e| panic!("installed UI assets: {e}"));
        let fonts = Fonts::new(&assets).unwrap_or_else(|e| panic!("installed fonts: {e}"));
        (assets, fonts)
    }

    /// Runs `f` for one frame per input and returns the last frame's draw list.
    pub fn frames(assets: &Assets, fonts: &mut Fonts, st: &mut UiState, inputs: &[Input], w: u32, h: u32, mut f: impl FnMut(&mut Ui<'_>, usize)) -> crate::draw::DrawList {
        let mut last = None;
        for (i, input) in inputs.iter().enumerate() {
            let mut ui = Ui::new(assets, fonts, input, st, w, h);
            f(&mut ui, i);
            last = Some(ui.finish().0);
        }
        last.expect("one input at least")
    }

    /// A left click at `p`: the press frame and the release frame.
    pub fn click(p: [f32; 2]) -> [Input; 2] {
        [Input { cursor: p, down: true, pressed: true, dt: 1. / 60., ..Default::default() }, Input { cursor: p, released: true, dt: 1. / 60., ..Default::default() }]
    }

    pub fn idle() -> Input {
        Input { cursor: [-1., -1.], dt: 1. / 60., ..Default::default() }
    }

    /// Writes a 1920x1080 frame dump next to the test binary's target dir (`D2R_UI_DUMP_DIR` overrides).
    pub fn dump(name: &str, list: &crate::draw::DrawList, fonts: &Fonts, w: u32, h: u32) -> std::path::PathBuf {
        let dir = std::env::var_os("D2R_UI_DUMP_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("frontend"));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(name);
        super::write_png(&path, list, &fonts.atlas, w, h).expect("png");
        // `D2R_UI_DUMP_LAYER=1`: also `<name>-layer.png` (no backdrop) to lay over a 3D frame
        if std::env::var("D2R_UI_DUMP_LAYER").is_ok_and(|v| v == "1") {
            let layer = dir.join(name.replace(".png", "-layer.png"));
            super::write_png_over(&layer, list, &fonts.atlas, w, h, true).expect("png");
        }
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_follow_difficulty_mode_and_sex() {
        assert_eq!(title_key(1, true, false, 4), None);
        assert_eq!(title_key(1, true, false, 5), Some("@FemaleSlayerPlayerTitle"));
        assert_eq!(title_key(3, true, false, 15), Some("@PatriarchPlayerTitle"));
        assert_eq!(title_key(6, true, false, 15), Some("@MatriarchPlayerTitle"));
        assert_eq!(title_key(4, true, true, 10), Some("@MaleConquerorPlayerTitle"));
        assert_eq!(title_key(4, true, true, 13), Some("@MaleConquerorPlayerTitle"));
        assert_eq!(title_key(2, false, false, 4), Some("@SirPlayerTitle"));
        assert_eq!(title_key(0, false, true, 12), Some("@QueenPlayerTitle"));
        assert_eq!(title_key(5, true, true, 255), Some("@MaleGuardianPlayerTitle"));
    }

    #[test]
    fn hms_formats() {
        assert_eq!(hms(0), "0:00:00");
        assert_eq!(hms(3725), "1:02:05");
    }

    /// Local research aid: writes installed layouts to `D2R_REALM_LAYOUT_DUMP` (a local directory, never
    /// committed) so the screens they describe can be read. Prints each file's size or its read error.
    #[test]
    #[ignore = "writes installed layouts to a local directory (D2R_REALM_LAYOUT_DUMP)"]
    fn dump_installed_layouts() {
        let Some(dir) = std::env::var_os("D2R_REALM_LAYOUT_DUMP") else { return };
        use crate::assets::{Files, GameReader};
        let reader = GameReader::new().expect("the installed game files");
        let names = std::env::var("D2R_REALM_LAYOUT_NAMES").unwrap_or_default();
        std::fs::create_dir_all(&dir).unwrap();
        for name in names.split(',').filter(|n| !n.is_empty()) {
            match reader.read(&format!("data/global/ui/layouts/{name}")) {
                Ok(bytes) => {
                    std::fs::write(std::path::Path::new(&dir).join(name), &bytes).unwrap();
                    println!("layout {name}: {} bytes", bytes.len());
                }
                Err(e) => println!("layout {name}: {e}"),
            }
        }
    }
}
