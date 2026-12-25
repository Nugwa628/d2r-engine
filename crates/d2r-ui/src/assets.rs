//! ui asset layer: the installed game's UI layouts, sprite sheets, fonts and strings, read at
//! run time (GameFiles when active, else the installed CASC storage; never copied, never packaged).
//!
//! Sheets are immutable and shared: one [`Sheet`] (`Arc`) per file, one GPU texture per sheet
//! (`gpu.rs`). Sources:
//! - sprite name `F` in a layout -> `data/hd/global/ui/<F lower case, '\' -> '/'>.sprite`
//!   (skills / load rule, SOURCE: every file named by the panels below exists).
//! - fonts: the layouts name three faces, `"fontFace": "Exocet" | "Formal" | "BlizzardGlobal"`
//!   ([`Face`]). The installed `globaldatahd.json` `LanguageFontRemapper` lists the fonts the game loads
//!   (`fontLoadingInfo`) and, per language, which loaded font draws a face (`fontRemapping`, e.g. Russian draws Formal
//!   with Philosopher). English has no remapping, so each face draws with its own font. Font name -> installed file
//!   ([`FONT_FILES`]): HYPOTHESIS by the files' own `name` table family names (wiki Technical/UI fonts per face).
//! - strings: `data/local/lng/strings/*.json`, `Key` -> `enUS` (SOURCE; `@Key` in a layout).
use crate::dc6_sheet::{self, BgrPalette};
use crate::draw::Rect;
use crate::jsonc::{self, Profile};
use crate::read_ahead::{Picture, Poll, ReadAhead};
use ab_glyph::FontArc;
use d2_mod::{HookPoint, HookRegistry, LocalizationResolve, LocalizationResolvePayload};
use serde_json::Value;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub const PROFILE_HD: &str = "data/global/ui/layouts/_profilehd.json";
pub const PROFILE_SD: &str = "data/global/ui/layouts/_profilesd.json";
/// Large Font Mode profile (`"basedOn": "HD"`; Settings.json "Low Vision Mode").
pub const PROFILE_LV: &str = "data/global/ui/layouts/_profilelv.json";
pub const LAYOUTS: &str = "data/global/ui/layouts/";
pub const FONT_EXOCET: &str = "data/hd/ui/fonts/exocetblizzardot-medium.otf";
pub const FONT_FORMAL: &str = "data/hd/ui/fonts/formal436bt.ttf";
pub const FONT_BLIZZARD_GLOBAL: &str = "data/hd/ui/fonts/blizzardglobal-v5_81.ttf";
/// The installed layout holding `LanguageFontRemapper` (SOURCE, frozen host 3.3.93847).
pub const GLOBAL_DATA: &str = "data/global/ui/layouts/globaldatahd.json";
/// The current UI language is English. A future Settings option passes another
/// `LanguageFontRemapper` language name to [`font_names`].
pub const FONT_LANGUAGE: &str = "English";
/// Every font name of the installed `fontLoadingInfo` -> installed file. Each file's `name` table family matches its
/// font name: `BlizzardGlobal` exactly; `Exocet Blizzard Mixed Caps`, `Formal BT`, `Philosopher`, `kodia`, `Iris`
/// (typographic family of `Iris L`), `SNReiIWA-HW-Md`, `TBPGothic-DB`, `AR FangXinShuH7C95U20 EB`,
/// `BlizzardGlobalJAP`, `BlizzardGlobalTCUnicode` (HYPOTHESIS).
pub const FONT_FILES: [(&str, &str); 11] = [
    ("Exocet", FONT_EXOCET),
    ("Formal", FONT_FORMAL),
    ("BlizzardGlobal", FONT_BLIZZARD_GLOBAL),
    ("Philosopher", "data/hd/ui/fonts/philosopher-bolditalic.ttf"),
    ("SNReilWA", "data/hd/ui/fonts/ik4ll3.ttf"),
    ("TB Gothic", "data/hd/ui/fonts/tbgdb_0pp.ttf"),
    ("KoDia", "data/hd/ui/fonts/kodia.ttf"),
    ("Iris", "data/hd/ui/fonts/irisl.ttf"),
    ("AR FangXinShuh", "data/hd/ui/fonts/arfangxinshuh7c95b5_eb_t.ttf"),
    ("BlizzardGlobalJapanese", "data/hd/ui/fonts/bljap_v8_3.ttf"),
    ("BlizzardGlobalTraditionalChinese", "data/hd/ui/fonts/blizzardglobaltcunicode.ttf"),
];

/// Installed file of the `fontLoadingInfo` font `name` (case-insensitive).
pub fn font_file(name: &str) -> Option<&'static str> {
    FONT_FILES.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, f)| *f)
}

/// The font that draws each [`Face`] in `language`: the installed `fontRemapping` row with that language and
/// `asFont` = the face, else the face's own font (SOURCE rows; HYPOTHESIS: a face without a row keeps its own font,
/// as English, which has no row, must).
pub fn font_names(remapper: Option<&Value>, language: &str) -> [String; Face::COUNT] {
    let rows = remapper.and_then(|r| r.get("fontRemapping")).and_then(Value::as_array);
    Face::ALL.map(|face| {
        rows.into_iter()
            .flatten()
            .find(|r| {
                r.get("inLanguage").and_then(Value::as_str) == Some(language)
                    && r.get("asFont").and_then(Value::as_str).is_some_and(|a| a.eq_ignore_ascii_case(face.name()))
            })
            .and_then(|r| r.get("useFont").and_then(Value::as_str))
            .unwrap_or(face.name())
            .to_string()
    })
}

/// The `LanguageFontRemapper` fields of the installed global data layout.
pub fn remapper_of(global: &Value) -> Option<&Value> {
    let mut stack = vec![global];
    while let Some(v) = stack.pop() {
        if v.get("type").and_then(Value::as_str) == Some("LanguageFontRemapper") {
            return v.get("fields");
        }
        stack.extend(v.get("children").and_then(Value::as_array).into_iter().flatten());
    }
    None
}
/// Read in order. The first table containing a key wins. Item and skill tables
/// provide localized titles and tab labels. Lobby command completion uses the final table.
pub const STRING_TABLES: [&str; 6] = [
    "data/local/lng/strings/ui.json",
    "data/local/lng/strings/keybinds.json",
    "data/local/lng/strings/ui-controller.json",
    "data/local/lng/strings/item-names.json",
    "data/local/lng/strings/skills.json",
    "data/local/lng/strings/commands.json",
];

/// Read only selected keys from additional tables, preserving earlier translations.
/// ItemStats1j is the presumed connector for the maximum-level CombinedXP line.
pub const STRING_KEYS: [(&str, &str); 1] = [("data/local/lng/strings/item-modifiers.json", "ItemStats1j")];

/// Original file reader (`data/...` path -> bytes).
pub trait Files {
    fn read(&self, rel: &str) -> Result<Vec<u8>, String>;
    /// `read` is GameFiles itself, so a helper thread may read the same bytes through
    /// `d2r_assets::gamefiles::active()` ([`Assets::prefetch_sheets`]).
    fn reads_game_files(&self) -> bool {
        false
    }
    /// The namespaced mod string files ([`d2r_assets::item_catalog::namespaced_string_files`]), lowest priority first.
    fn namespaced_strings(&self) -> Vec<String> {
        Vec::new()
    }
}

/// GameFiles when active, else CASC (`CascSource::locate`).
pub struct GameReader {
    casc: Mutex<Option<d2r_assets::casc::CascSource>>,
}

impl GameReader {
    pub fn new() -> Result<Self, String> {
        if d2r_assets::gamefiles::active().is_some() {
            return Ok(GameReader { casc: Mutex::new(None) });
        }
        let c = d2r_assets::casc::CascSource::locate().map_err(|e| e.0)?;
        Ok(GameReader { casc: Mutex::new(Some(c)) })
    }
    pub fn describe(&self) -> &'static str {
        if d2r_assets::gamefiles::active().is_some() { "GameFiles" } else { "CASC" }
    }
}

impl Files for GameReader {
    fn reads_game_files(&self) -> bool {
        d2r_assets::gamefiles::active().is_some()
    }
    fn namespaced_strings(&self) -> Vec<String> {
        d2r_assets::gamefiles::active().map(d2r_assets::item_catalog::overlay_string_files).unwrap_or_default()
    }
    fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
        if let Some(g) = d2r_assets::gamefiles::active() {
            return g.read(rel).map_err(|e| e.0);
        }
        let mut c = self.casc.lock().map_err(|_| "casc lock".to_string())?;
        match c.as_mut() {
            Some(c) => c.read_raw(rel).map_err(|e| e.0),
            None => Err(format!("{rel}: no game file source")),
        }
    }
}

/// Test / tool reader: a folder holding `data/...`.
pub struct DirReader(pub std::path::PathBuf);
impl Files for DirReader {
    fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
        std::fs::read(self.0.join(rel)).map_err(|e| format!("{rel}: {e}"))
    }
    fn namespaced_strings(&self) -> Vec<String> {
        let folder = d2r_assets::item_catalog::NAMESPACED_STRINGS;
        let listed = |dir: std::path::PathBuf| -> Vec<(String, bool)> {
            let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
            entries.flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().is_dir())).collect()
        };
        let mut paths = Vec::new();
        for (namespace, is_dir) in listed(self.0.join(folder)) {
            if is_dir {
                paths.extend(listed(self.0.join(folder).join(&namespace)).into_iter().map(|(file, _)| format!("{folder}{namespace}/{file}")));
            }
        }
        d2r_assets::item_catalog::namespaced_string_files(paths.iter().map(String::as_str))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum UiMode {
    #[default]
    Hd,
    Classic {
        viewport: Rect,
        ref_size: [f32; 2],
    },
}

impl UiMode {
    pub const CLASSIC_REF_SIZE: [f32; 2] = [800., 600.];

    pub const fn classic(viewport: Rect, ref_size: [f32; 2]) -> Self {
        Self::Classic { viewport, ref_size }
    }

    pub const fn is_classic(self) -> bool {
        matches!(self, Self::Classic { .. })
    }

    pub const fn is_hd(self) -> bool {
        matches!(self, Self::Hd)
    }

    pub fn is_classic_600p(self) -> bool {
        matches!(self, Self::Classic { ref_size, .. } if ref_size[1] >= 540.0)
    }

    pub fn classic_left_panel_anchor_x(self) -> f32 {
        match self {
            Self::Hd => 0.5,
            Self::Classic { ref_size, .. } => {
                let half_base = if ref_size[1] >= 540.0 { 400.0 } else { 320.0 };
                if ref_size[0] > half_base * 2.0 { half_base / ref_size[0] } else { 0.5 }
            }
        }
    }

    pub fn classic_right_panel_anchor_x(self) -> f32 {
        match self {
            Self::Hd => 0.5,
            Self::Classic { ref_size, .. } => {
                let half_base = if ref_size[1] >= 540.0 { 400.0 } else { 320.0 };
                if ref_size[0] > half_base * 2.0 { (ref_size[0] - half_base) / ref_size[0] } else { 0.5 }
            }
        }
    }

    pub const fn layout_height(self) -> f32 {
        match self {
            Self::Hd => crate::ui::LAYOUT_HEIGHT,
            Self::Classic { ref_size, .. } => ref_size[1],
        }
    }

    pub fn scale(self) -> f32 {
        match self {
            Self::Hd => 1.0,
            Self::Classic { viewport, ref_size } => {
                if ref_size[0] > 0. && ref_size[1] > 0. {
                    (viewport.h / ref_size[1]).min(viewport.w / ref_size[0])
                } else {
                    1.0
                }
            }
        }
    }

    pub fn scale_for(self, output_h: f32) -> f32 {
        match self {
            Self::Hd => output_h / crate::ui::LAYOUT_HEIGHT,
            Self::Classic { .. } => self.scale(),
        }
    }

    pub const fn origin(self) -> [f32; 2] {
        match self {
            Self::Hd => [0., 0.],
            Self::Classic { viewport, .. } => [viewport.x, viewport.y],
        }
    }

    pub const fn extent(self, output: [f32; 2]) -> [f32; 2] {
        match self {
            Self::Hd => output,
            Self::Classic { viewport, .. } => [viewport.w, viewport.h],
        }
    }
}

/// Layout sprite name -> installed file.
pub fn sprite_path(name: &str) -> String {
    let n = name.replace('\\', "/").to_ascii_lowercase();
    let n = n.trim_start_matches('/').trim_end_matches(".sprite");
    format!("data/hd/global/ui/{n}.sprite")
}

pub fn dc6_path(name: &str) -> String {
    let n = name.replace('\\', "/").to_ascii_lowercase();
    let n = n.trim_start_matches('/');
    let n = n.strip_suffix(".dc6").or_else(|| n.strip_suffix(".sprite")).unwrap_or(n);
    if n.starts_with("data/global/") {
        format!("{n}.dc6")
    } else {
        format!("data/global/ui/{n}.dc6")
    }
}

pub fn classic_item_icon_path(path: &str) -> Option<String> {
    let n = path.replace('\\', "/").to_ascii_lowercase();
    let n = n.trim_start_matches('/');
    if n.is_empty() || n.starts_with("data/hd/") || n.ends_with(".sprite") {
        return None;
    }
    let n = n.strip_suffix(".dc6").unwrap_or(n);
    if let Some(rest) = n.strip_prefix("data/global/items/") {
        (!rest.is_empty()).then(|| format!("data/global/items/{rest}.dc6"))
    } else if n.starts_with("data/global/") {
        None
    } else if let Some(rest) = n.strip_prefix("items/") {
        (!rest.is_empty() && !rest.contains('/')).then(|| format!("data/global/items/{rest}.dc6"))
    } else {
        (!n.contains('/')).then(|| format!("data/global/items/{n}.dc6"))
    }
}

/// One decoded `SpA1` strip or shelf-packed DC6 atlas (RGBA8 straight alpha).
#[derive(Debug)]
pub struct Sheet {
    pub name: String,
    pub frame_w: u32,
    pub h: u32,
    pub frames: u32,
    pub stride: u32,
    pub strip_w: u32,
    pub rgba: Vec<u8>,
    pub frame_rects: Vec<[u32; 4]>,
}

impl Sheet {
    pub fn decode(name: &str, bytes: &[u8]) -> Result<Self, String> {
        // Decode BC1 and BC3 strips from the HD loading panel to RGBA8 too.
        let (h, rgba) = d2r_assets::sprite::strip_rgba(bytes).map_err(|e| format!("{name}: {}", e.0))?;
        Ok(Sheet {
            name: name.to_string(),
            frame_w: h.frame_width,
            h: h.height,
            frames: h.frames,
            // This strip has a one-pixel gutter between frames and none after the last.
            stride: if name.ends_with("/creategame_advancedcheckbox.sprite")
                && u64::from(h.strip_width) + 1 == (u64::from(h.frame_width) + 1) * u64::from(h.frames)
            { h.frame_width + 1 } else { h.stride() },
            strip_w: h.strip_width,
            rgba,
            frame_rects: Vec::new(),
        })
    }
    /// Source rect (x, y, w, h) of frame `f` in the strip or atlas (clamped to the last frame).
    pub fn frame_rect(&self, f: u32) -> [u32; 4] {
        if !self.frame_rects.is_empty() {
            let idx = (f as usize).min(self.frame_rects.len() - 1);
            return self.frame_rects[idx];
        }
        let f = f.min(self.frames.saturating_sub(1));
        [f * self.stride, 0, self.frame_w, self.h]
    }
    pub fn frame_size(&self, frame: u32) -> (u32, u32) {
        let [_, _, w, h] = self.frame_rect(frame);
        (w, h)
    }
    /// Pixel-space source rect `[x, y, w, h]` for `DrawList::quad`.
    pub fn frame_uv(&self, frame: u32) -> [f32; 4] {
        let [x, y, w, h] = self.frame_rect(frame);
        [x as f32, y as f32, w as f32, h as f32]
    }
    pub fn size(&self) -> [f32; 2] {
        let (w, h) = self.frame_size(0);
        [w as f32, h as f32]
    }
    /// Wraps a packed single-image RGBA8 atlas (such as a classic DC6 sprite or bitmap font atlas).
    pub fn from_rgba_atlas(name: impl Into<String>, w: u32, h: u32, rgba: Vec<u8>) -> Self {
        debug_assert_eq!(rgba.len(), (w as usize) * (h as usize) * 4);
        Sheet {
            name: name.into(),
            frame_w: w,
            h,
            frames: 1,
            stride: w,
            strip_w: w,
            rgba,
            frame_rects: Vec::new(),
        }
    }
    /// Synthetic sheet for tests.
    pub fn solid(name: &str, w: u32, h: u32, frames: u32, rgba: [u8; 4]) -> Self {
        let strip_w = w * frames;
        Sheet {
            name: name.into(),
            frame_w: w,
            h,
            frames,
            stride: w,
            strip_w,
            rgba: rgba.repeat((strip_w * h) as usize),
            frame_rects: Vec::new(),
        }
    }
}

/// Embedded options overlays. Use [`Assets::layout`] to resolve the selected fields
/// from installed layouts before rendering. Row order and store bindings remain local.
pub const OWN_LAYOUTS: &[(&str, &str)] = &[
    ("settingspanel_hd.json", include_str!("../layouts/settingspanelhd.json")),
    ("videooptionspanel_hd.json", include_str!("../layouts/videooptionspanelhd.json")),
    ("gameplayoptionspanel_hd.json", include_str!("../layouts/gameplayoptionspanelhd.json")),
    ("vieweroptionspanel_hd.json", include_str!("../layouts/vieweroptionspanelhd.json")),
];

/// These messages are dispatched by options::frame. Never let a mismatched
/// installed button apply, discard or reset a different action.
fn valid_import(widget: &str, key: &str, value: &Value) -> bool {
    match key {
        "onClickMessage" => matches!(
            (widget, value.as_str()),
            ("AcceptButton", Some("OptionsPanelMessage:AcceptChanges"))
                | ("DefaultButton", Some("OptionsPanelMessage:ResetToDefaults"))
                | ("CancelButton", Some("OptionsPanelMessage:CancelChanges"))
        ),
        "tooltipString" => value.is_string() || value.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
        "rect" => value.is_object() || value.as_str().is_some_and(|s| s.starts_with('$')),
        "filename" => value.as_str().is_some_and(|s| !s.trim().is_empty()),
        _ => !value.is_null(),
    }
}

/// Resolve only fields selected by the embedded overlay. Match direct children within
/// their parent because names such as Background and Divider recur in different branches.
/// Both inputs have already passed through jsonc::parse, including repeated-key refinement.
/// Keep profile references unresolved so changing font size still affects cached layouts.
fn import_widget_fields(widget: &mut Value, source: Option<&Value>, calibration: &Value) -> Result<(), String> {
    let name = widget["name"].as_str().ok_or("unnamed overlay widget")?.to_owned();
    let obj = widget.as_object_mut().ok_or("invalid overlay widget")?;
    obj.remove("sourceName");
    obj.remove("sourceType");
    if let Some(keys) = obj.remove("importFields").or_else(|| obj.remove("calibrationFields")) {
        let donor = source.ok_or_else(|| format!("missing or ambiguous installed widget {name}"))?;
        let keys = keys.as_array().ok_or_else(|| format!("invalid field list for {name}"))?;
        let fields = obj.get_mut("fields").and_then(Value::as_object_mut).ok_or_else(|| format!("missing fields for {name}"))?;
        for key in keys {
            let key = key.as_str().ok_or_else(|| format!("invalid field name for {name}"))?;
            let value = donor["fields"].get(key).ok_or_else(|| format!("missing installed field {name}.{key}"))?;
            if !valid_import(&name, key, value) {
                return Err(format!("invalid installed field {name}.{key}"));
            }
            if fields.insert(key.to_owned(), value.clone()).is_some() {
                return Err(format!("duplicate overlay field {name}.{key}"));
            }
        }
    }
    if let Some(children) = obj.get_mut("children").and_then(Value::as_array_mut) {
        for child in children {
            let parent = if child.get("calibrationFields").is_some() { Some(calibration) } else { source };
            let matched = parent.and_then(|p| {
                let name = child.get("sourceName").unwrap_or(&child["name"]);
                let kind = child.get("sourceType").unwrap_or(&child["type"]);
                let mut matches = p["children"].as_array()?.iter().filter(|w| w["name"] == *name && w["type"] == *kind);
                let found = matches.next()?;
                matches.next().is_none().then_some(found)
            });
            import_widget_fields(child, matched, calibration)?;
        }
    }
    Ok(())
}

/// Everything the UI reads from the game, loaded once.
pub struct Assets {
    files: Box<dyn Files>,
    pub profile: Profile,
    pub profile_sd: Profile,
    units_palette: OnceCell<BgrPalette>,
    pub(crate) bestiary_title: Option<SheetRef>,
    pub(crate) bestiary_crystal: Option<SheetRef>,
    pub(crate) bestiary_rail: OnceCell<Option<crate::cinematic_chrome::RailArt>>,
    /// the HD profile while Large Font Mode is on ([`Assets::set_large_font`])
    hd_saved: Option<Profile>,
    layouts: RefCell<HashMap<String, Arc<Value>>>,
    sheets: RefCell<HashMap<String, Option<Arc<Sheet>>>>,
    /// Raw layout-name lookup cache avoiding per-frame `sprite_path` String allocation (`D2R_UI_HUD_CACHE=0` off).
    raw_sheets: RefCell<HashMap<String, Option<Arc<Sheet>>>>,
    /// Cached resolved lower HUD layout + sheets (`D2R_UI_HUD_CACHE=0` off).
    pub(crate) lower_hud: RefCell<Option<Arc<crate::playtest_hud::LowerHudCache>>>,
    /// The prefetch helpers' sheets; a finished one moves into `sheets` at its first use.
    prefetched: Arc<Mutex<Prefetched>>,
    pub strings: HashMap<String, String>,
    /// One parsed font per [`Face`] (`FontArc` shares its bytes: every [`crate::text::Fonts`] clones the handle).
    fonts: Vec<FontArc>,
    /// The `fontLoadingInfo` font name drawing each face ([`Assets::font_name`]).
    font_names: [String; Face::COUNT],
    read_ahead: ReadAhead,
    non_blocking_item_icons: Cell<bool>,
    legacy: crate::legacy_assets::LegacyUiAssets,
    pub missing: RefCell<Vec<String>>,
}

pub type SheetRef = Arc<Sheet>;

#[derive(Default)]
struct Prefetched {
    done: HashMap<String, SheetRef>,
    /// Keys a helper has taken and not delivered; false once it could not read one.
    reading: HashMap<String, bool>,
}

/// What [`Assets::sheet_ready`] knows about a sheet without reading it.
#[derive(Debug, Clone)]
pub enum SheetState {
    Ready(SheetRef),
    /// A prefetch helper is on it.
    Reading,
    /// Read before and missing or unreadable.
    Absent,
    /// Nothing has asked for it.
    Unread,
}

/// Font faces of the layouts: every `fontFace` value of the installed layouts and profiles (SOURCE scan of
/// `data/global/ui/layouts/**`, frozen host 3.3.93847: BlizzardGlobal 69 uses in 36 files, Formal 76 in 18,
/// Exocet 5 in 4). They are also the three `asFont` targets of the installed `fontRemapping`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Face {
    /// also a style without `fontFace` (HYPOTHESIS: the HD default; `StyleSettingsNumeric` names it `Exocet`).
    Exocet = 0,
    /// `"fontFace": "Formal"` (Controls list, character stats, speech).
    Formal = 1,
    /// `"fontFace": "BlizzardGlobal"` (message log, chat, lobby, game lists, credits).
    BlizzardGlobal = 2,
}

impl Face {
    pub const COUNT: usize = 3;
    pub const ALL: [Face; Face::COUNT] = [Face::Exocet, Face::Formal, Face::BlizzardGlobal];

    /// The layout name of the face.
    pub fn name(self) -> &'static str {
        match self {
            Face::Exocet => "Exocet",
            Face::Formal => "Formal",
            Face::BlizzardGlobal => "BlizzardGlobal",
        }
    }

    /// A layout `fontFace`; none = Exocet. An unknown name draws in Exocet and is logged once per name.
    pub fn of(name: Option<&str>) -> Face {
        let Some(name) = name else { return Face::Exocet };
        match Face::ALL.into_iter().find(|f| f.name().eq_ignore_ascii_case(name)) {
            Some(f) => f,
            None => {
                static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
                let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
                if !seen.iter().any(|s| s == name) {
                    eprintln!("906 ui WARNING fontFace {name:?} is not a known face; drawn in Exocet");
                    seen.push(name.to_string());
                }
                Face::Exocet
            }
        }
    }
}

/// Parses each face's font. A face whose font is missing or unreadable draws with the first face's font and is
/// noted in `missing`. None when the first face (Exocet) itself has no font.
fn parse_faces(bytes: Vec<Result<Vec<u8>, String>>, names: &[String; Face::COUNT], missing: &mut Vec<String>) -> Option<Vec<FontArc>> {
    let mut out: Vec<FontArc> = Vec::with_capacity(Face::COUNT);
    for (i, b) in bytes.into_iter().enumerate().take(Face::COUNT) {
        match b.and_then(|b| FontArc::try_from_vec(b).map_err(|e| e.to_string())) {
            Ok(f) => out.push(f),
            Err(e) => {
                let first = out.first()?.clone();
                missing.push(format!("font {} ({}): {e}; drawn with {}", Face::ALL[i].name(), names[i], names[0]));
                out.push(first);
            }
        }
    }
    while out.len() < Face::COUNT {
        out.push(out.first()?.clone());
    }
    Some(out)
}

/// Loads vanilla [`STRING_TABLES`], overlays namespaced mod strings (later file wins), then fills missing [`STRING_KEYS`].
pub(crate) fn load_strings(files: &dyn Files) -> HashMap<String, String> {
    let mut strings = HashMap::new();
    for t in STRING_TABLES {
        match files.read(t) {
            Ok(b) => add_strings(&mut strings, &b),
            Err(e) => eprintln!("906 ui WARNING string table {t}: {e}"),
        }
    }
    for t in files.namespaced_strings() {
        match files.read(&t) {
            Ok(b) => d2r_assets::item_catalog::insert_namespaced_strings(&mut strings, &t, &b, d2r_assets::item_catalog::DEFAULT_LANGUAGE),
            Err(e) => eprintln!("906 ui WARNING string table {t}: {e}"),
        }
    }
    for (t, key) in STRING_KEYS {
        if strings.contains_key(key) {
            continue;
        }
        match files.read(t) {
            Ok(b) => {
                if let Ok(Value::Array(rows)) = serde_json::from_slice::<Value>(b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&b)) {
                    let row = rows.iter().find(|r| r.get("Key").and_then(Value::as_str) == Some(key));
                    if let Some(v) = row.and_then(|r| r.get("enUS")).and_then(Value::as_str) {
                        strings.insert(key.to_string(), v.to_string());
                    }
                }
            }
            Err(e) => eprintln!("906 ui WARNING string table {t}: {e}"),
        }
    }
    strings
}

/// The `Key` -> `enUS` pairs of a string table. A key already in `strings` stays, as does the first entry of a key.
fn add_strings(strings: &mut HashMap<String, String>, bytes: &[u8]) {
    if let Ok(Value::Array(rows)) = serde_json::from_slice::<Value>(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)) {
        for r in rows {
            if let (Some(k), Some(v)) = (r.get("Key").and_then(Value::as_str), r.get("enUS").and_then(Value::as_str)) {
                strings.entry(k.to_string()).or_insert_with(|| v.to_string());
            }
        }
    }
}

impl Assets {
    pub(crate) fn read_game_file(&self, path: &str) -> Result<Vec<u8>, String> {
        self.files.read(path)
    }

    /// Underlying game file reader (`data/...` -> bytes).
    pub fn files(&self) -> &dyn Files {
        self.files.as_ref()
    }

    /// Lazily populated classic legacy 2D UI asset cache (zero I/O until first use).
    pub fn legacy(&self) -> &crate::legacy_assets::LegacyUiAssets {
        &self.legacy
    }

    /// Sets the active Act (`1..=5`) palette for classic legacy 2D UI sprites.
    pub fn set_legacy_act(&self, act: u8) {
        self.legacy.set_act(act);
    }

    /// Loads or returns a cached classic legacy `.dc6` sprite atlas using the active Act palette.
    pub fn legacy_sprite(&self, path: &str) -> Option<Arc<crate::legacy_assets::LegacySprite>> {
        self.legacy.sprite(self.files.as_ref(), path)
    }

    /// Loads or returns a cached classic inventory item `.dc6` icon (`data/global/items/<invfile>.dc6`).
    pub fn legacy_item_sprite(&self, invfile: &str) -> Option<Arc<crate::legacy_assets::LegacySprite>> {
        self.legacy.item_sprite(self.files.as_ref(), invfile)
    }

    /// Loads or returns a cached classic class skill icon sheet (`0..=7` class, `8` shared).
    pub fn legacy_skill_icons(&self, class_id: u8) -> Option<Arc<crate::legacy_assets::LegacySprite>> {
        self.legacy.skill_icons(self.files.as_ref(), class_id)
    }

    /// Loads or returns a cached classic Latin bitmap font atlas.
    pub fn legacy_font(
        &self,
        id: d2r_legacy::ui_font::ClassicFontId,
    ) -> Option<Arc<crate::legacy_assets::LegacyFontSheet>> {
        self.legacy.font(self.files.as_ref(), id)
    }

    pub fn load(files: Box<dyn Files>) -> Result<Self, String> {
        let profile = Profile::from_value(jsonc::parse(&String::from_utf8_lossy(&files.read(PROFILE_HD)?))?);
        let mut missing = Vec::new();
        let profile_sd = match files.read(PROFILE_SD).and_then(|b| jsonc::parse(&String::from_utf8_lossy(&b))) {
            Ok(v) => Profile::from_value(v),
            Err(e) => {
                missing.push(format!("profile {PROFILE_SD}: {e}"));
                Profile::default()
            }
        };
        let strings = load_strings(files.as_ref());
        let global = files.read(GLOBAL_DATA).and_then(|b| jsonc::parse(&String::from_utf8_lossy(&b)));
        if let Err(e) = &global {
            eprintln!("906 ui WARNING {GLOBAL_DATA}: {e}; every face draws with its own font");
        }
        let font_names = font_names(global.as_ref().ok().and_then(remapper_of), FONT_LANGUAGE);
        let bytes = font_names
            .iter()
            .map(|n| font_file(n).ok_or_else(|| format!("no installed file for font {n:?}")).and_then(|path| files.read(path)))
            .collect();
        let fonts = parse_faces(bytes, &font_names, &mut missing).ok_or_else(|| format!("font Exocet ({}): unreadable", font_names[0]))?;
        for m in &missing {
            eprintln!("906 ui WARNING {m}");
        }
        let read_ahead = ReadAhead::default();
        let mut assets = Assets {
            files,
            profile,
            profile_sd,
            units_palette: OnceCell::new(),
            hd_saved: None,
            bestiary_title: None,
            bestiary_crystal: None,
            bestiary_rail: OnceCell::new(),
            layouts: RefCell::new(HashMap::new()),
            sheets: RefCell::new(HashMap::new()),
            raw_sheets: RefCell::new(HashMap::new()),
            lower_hud: RefCell::new(None),
            prefetched: Default::default(),
            strings,
            fonts,
            font_names,
            read_ahead: read_ahead.clone(),
            non_blocking_item_icons: Cell::new(false),
            legacy: crate::legacy_assets::LegacyUiAssets::with_read_ahead(read_ahead),
            missing: RefCell::new(missing),
        };
        use crate::bestiary::trial;
        assets.bestiary_title = assets.sheet(trial::TABS)
            .and_then(|tabs| trial::centered_title(&tabs)).map(Arc::new);
        assets.bestiary_crystal = assets.bestiary_title.as_deref().and_then(|title| {
            let lobby = assets.sheet("Lobby/Final/ChatGem")?;
            crate::title_crystal::pink_overlay(title, &lobby).map(Arc::new)
        });
        // Register the generated sheet, including a negative cache entry for incomplete installs.
        let badge = crate::town_portal_badge::load(assets.files.as_ref()).map(Arc::new);
        if let Err(reason) = &badge {
            assets.missing.borrow_mut().push(format!("Town Portal badge: {reason}"));
        }
        assets.sheets.get_mut().insert(sprite_path(crate::town_portal_badge::NAME), badge.ok());
        Ok(assets)
    }

    /// Installed dependencies use the same reader and cache as the options row ordering.
    /// Only embedded layouts may request imports. Installed documents cannot select files.
    fn own_layout(&self, name: &str, text: &str) -> Result<Value, String> {
        use crate::options::{GAMEPLAY, GAME_GAMEPLAY, GAME_VIDEO, SETTINGS, VIDEO, VIEWER};

        let mut overlay = jsonc::parse(text)?;
        let (base, calibration) = match name {
            SETTINGS => ("settingspanelhd.json", None),
            VIEWER => (GAME_VIDEO, None),
            VIDEO => (GAME_VIDEO, Some("gammacalibrationpanelhd.json")),
            GAMEPLAY => (GAME_GAMEPLAY, Some("colorblindcalibrationpanelhd.json")),
            _ => return Err(format!("unknown overlay {name}")),
        };
        let page = self.layout(base);
        let calibration = calibration.map(|file| self.layout(file));
        import_widget_fields(&mut overlay, Some(&page), calibration.as_deref().unwrap_or(&Value::Null))?;
        if name == SETTINGS {
            // Validate the hit area using the same profile and coordinate forms as options::frame.
            let tabs = jsonc::fields(&overlay, &self.profile, "OptionsTabs").ok_or("missing OptionsTabs")?;
            if !jsonc::xy_of(tabs.get("tabSize")).iter().all(|n| n.is_finite() && *n > 0.) {
                return Err("invalid installed field OptionsTabs.tabSize".into());
            }
        }
        Ok(overlay)
    }

    /// Layout file `name` (e.g. `pauselayouthd.json`), parsed once.
    pub fn layout(&self, name: &str) -> Arc<Value> {
        if let Some(v) = self.layouts.borrow().get(name) {
            return v.clone();
        }
        let parsed = match OWN_LAYOUTS.iter().find(|(n, _)| *n == name) {
            Some((_, text)) => self.own_layout(name, text),
            None => self.files.read(&format!("{LAYOUTS}{name}")).and_then(|b| jsonc::parse(&String::from_utf8_lossy(&b))),
        };
        let v = match parsed {
            Ok(v) => v,
            Err(e) => {
                self.missing.borrow_mut().push(format!("layout {name}: {e}"));
                Value::Null
            }
        };
        let v = Arc::new(v);
        self.layouts.borrow_mut().insert(name.to_string(), v.clone());
        v
    }

    /// Replaces the cached layout `name` (a game panel with its `basedOn` chain merged,
    /// `options::frame`).
    pub fn put_layout(&self, name: &str, v: Value) {
        self.layouts.borrow_mut().insert(name.to_string(), Arc::new(v));
        if name == crate::playtest_hud::HUD_PANEL {
            *self.lower_hud.borrow_mut() = None;
        }
    }

    /// Resolved fields of widget `widget` in layout `file`.
    pub fn fields(&self, file: &str, widget: &str) -> Value {
        jsonc::fields(&self.layout(file), &self.profile, widget).unwrap_or(Value::Null)
    }

    pub fn profile_for(&self, mode: UiMode) -> &Profile {
        match mode {
            UiMode::Hd => &self.profile,
            UiMode::Classic { .. } => &self.profile_sd,
        }
    }

    pub fn fields_for(&self, mode: UiMode, file: &str, widget: &str) -> Value {
        jsonc::fields(&self.layout(file), self.profile_for(mode), widget).unwrap_or(Value::Null)
    }

    /// Resolved profile value `$name`.
    pub fn var(&self, name: &str) -> Value {
        self.profile.resolve(&Value::String(format!("${name}")))
    }

    pub fn var_for(&self, mode: UiMode, name: &str) -> Value {
        self.profile_for(mode).resolve(&Value::String(format!("${name}")))
    }

    pub fn units_palette(&self) -> &BgrPalette {
        self.units_palette.get_or_init(|| {
            match self.files.read(dc6_sheet::UNITS_PALETTE).and_then(|b| BgrPalette::parse(&b)) {
                Ok(p) => p,
                Err(e) => {
                    self.missing.borrow_mut().push(format!("palette {}: {e}", dc6_sheet::UNITS_PALETTE));
                    BgrPalette::fallback()
                }
            }
        })
    }

    pub fn set_non_blocking_item_icons(&self, on: bool) {
        self.non_blocking_item_icons.set(on);
        self.legacy.set_non_blocking_item_icons(on);
    }

    pub fn sheet_for(&self, mode: UiMode, name: &str) -> Option<SheetRef> {
        match mode {
            UiMode::Hd => self.sheet(name),
            UiMode::Classic { .. } => self.dc6_sheet(&dc6_path(name)),
        }
    }

    fn hd_item_sheet_name(path: &str) -> Option<&str> {
        crate::inventory::icon_sheet(path).or_else(|| path.starts_with("items/").then_some(path))
    }

    fn item_sheet_state(&self, name: &str) -> Result<Option<SheetRef>, ()> {
        if !self.non_blocking_item_icons.get() {
            return Ok(self.sheet(name));
        }
        let fast = crate::playtest_hud::ui_hud_cache_on();
        if fast && let Some(s) = self.raw_sheets.borrow().get(name) {
            return Ok(s.clone());
        }
        let key = sprite_path(name);
        if let Some(s) = self.sheets.borrow().get(&key) {
            if fast {
                self.raw_sheets.borrow_mut().insert(name.to_string(), s.clone());
            }
            return Ok(s.clone());
        }
        if let Some(s) = self.prefetched.lock().unwrap_or_else(|e| e.into_inner()).done.remove(&key) {
            self.sheets.borrow_mut().insert(key, Some(s.clone()));
            if fast {
                self.raw_sheets.borrow_mut().insert(name.to_string(), Some(s.clone()));
            }
            return Ok(Some(s));
        }
        match self.read_ahead.poll_or_request(&key, || self.game_reader()) {
            Poll::Ready(Picture::Sheet(s)) => {
                self.sheets.borrow_mut().insert(key, Some(s.clone()));
                if fast {
                    self.raw_sheets.borrow_mut().insert(name.to_string(), Some(s.clone()));
                }
                Ok(Some(s))
            }
            Poll::Ready(Picture::Bytes(_)) | Poll::Unqueued => Ok(self.sheet(name)),
            Poll::Pending => Err(()),
            Poll::Failed(e) => {
                self.missing.borrow_mut().push(format!("sprite {name}: {e}"));
                self.sheets.borrow_mut().insert(key, None);
                if fast {
                    self.raw_sheets.borrow_mut().insert(name.to_string(), None);
                }
                Ok(None)
            }
        }
    }

    fn item_dc6_sheet(&self, key: &str) -> Result<Option<SheetRef>, ()> {
        if !self.non_blocking_item_icons.get() {
            return Ok(self.dc6_sheet(key));
        }
        if let Some(s) = self.sheets.borrow().get(key) {
            return Ok(s.clone());
        }
        match self.read_ahead.poll_or_request(key, || self.game_reader()) {
            Poll::Ready(Picture::Bytes(bytes)) => {
                let pal = self.units_palette();
                let s = match dc6_sheet::decode_dc6_sheet(key, &bytes, pal) {
                    Ok(s) => Some(Arc::new(s)),
                    Err(e) => {
                        self.missing.borrow_mut().push(format!("dc6 {key}: {e}"));
                        None
                    }
                };
                self.sheets.borrow_mut().insert(key.to_string(), s.clone());
                Ok(s)
            }
            Poll::Ready(Picture::Sheet(_)) | Poll::Unqueued => Ok(self.dc6_sheet(key)),
            Poll::Pending => Err(()),
            Poll::Failed(e) => {
                self.missing.borrow_mut().push(format!("dc6 {key}: {e}"));
                self.sheets.borrow_mut().insert(key.to_string(), None);
                Ok(None)
            }
        }
    }

    fn hd_item_icon_state(&self, path: &str) -> Result<Option<SheetRef>, ()> {
        match Self::hd_item_sheet_name(path) {
            Some(sheet_name) => self.item_sheet_state(sheet_name),
            None => Ok(None),
        }
    }

    fn item_icon_state(&self, mode: UiMode, path: &str) -> Result<Option<SheetRef>, ()> {
        match mode {
            UiMode::Hd => self.hd_item_icon_state(path),
            UiMode::Classic { .. } => match classic_item_icon_path(path) {
                Some(key) => match self.item_dc6_sheet(&key)? {
                    Some(s) => Ok(Some(s)),
                    None => self.hd_item_icon_state(path),
                },
                None => self.hd_item_icon_state(path),
            },
        }
    }

    pub fn item_icon_for(&self, mode: UiMode, path: &str) -> Option<SheetRef> {
        self.item_icon_state(mode, path).ok().flatten()
    }

    /// Resolves an item icon without falling back to a synchronous sheet read while the item icon is loading.
    pub fn item_icon_or_sheet_for(&self, mode: UiMode, path: &str) -> Option<SheetRef> {
        match self.item_icon_state(mode, path) {
            Ok(Some(s)) => Some(s),
            Err(()) => None,
            Ok(None) => self.sheet_for(mode, path),
        }
    }

    /// Reads ahead what [`Assets::item_icon_for`] will need for `icons`, skipping what is cached (GameFiles only).
    pub fn read_ahead_item_icons<'a>(&self, mode: UiMode, icons: impl IntoIterator<Item = &'a str>) {
        let sheets = self.sheets.borrow();
        let keys = icons.into_iter().filter_map(|path| {
            let classic = matches!(mode, UiMode::Classic { .. }).then(|| classic_item_icon_path(path)).flatten();
            classic.or_else(|| crate::inventory::icon_sheet(path).or_else(|| path.starts_with("items/").then_some(path)).map(sprite_path))
        }).filter(|key| !sheets.contains_key(key)).collect();
        self.read_ahead.request(keys, || self.game_reader());
    }

    /// [`Assets::read_ahead_item_icons`] for the Legacy 2D panels, which draw `data/global/items/<invfile>.dc6`.
    pub fn read_ahead_legacy_items<'a>(&self, invfiles: impl IntoIterator<Item = &'a str>) {
        let keys = invfiles.into_iter()
            .map(crate::legacy_assets::paths::item_dc6_path)
            .filter(|key| !self.legacy.has_dc6(key))
            .collect();
        self.read_ahead.request(keys, || self.game_reader());
    }

    fn game_reader(&self) -> Option<crate::read_ahead::Reader> {
        let games = d2r_assets::gamefiles::active().filter(|_| self.files.reads_game_files())?;
        Some(Box::new(move |key: &str| games.read(key).map_err(|e| e.0)))
    }

    fn dc6_sheet(&self, key: &str) -> Option<SheetRef> {
        if let Some(s) = self.sheets.borrow().get(key) {
            return s.clone();
        }
        let pal = self.units_palette();
        let bytes = match self.read_ahead.take(key) {
            Some(Picture::Bytes(bytes)) => Ok(bytes),
            _ => self.files.read(key),
        };
        let s = match bytes.and_then(|b| dc6_sheet::decode_dc6_sheet(key, &b, pal)) {
            Ok(s) => Some(Arc::new(s)),
            Err(e) => {
                self.missing.borrow_mut().push(format!("dc6 {key}: {e}"));
                None
            }
        };
        self.sheets.borrow_mut().insert(key.to_string(), s.clone());
        s
    }

    /// Sprite sheet of a layout name (shared; `None` when the file is missing or unreadable).
    pub fn sheet(&self, name: &str) -> Option<SheetRef> {
        let fast = crate::playtest_hud::ui_hud_cache_on();
        if fast {
            if let Some(s) = self.raw_sheets.borrow().get(name) {
                return s.clone();
            }
        }
        let key = sprite_path(name);
        if let Some(s) = self.sheets.borrow().get(&key) {
            if fast {
                self.raw_sheets.borrow_mut().insert(name.to_string(), s.clone());
            }
            return s.clone();
        }
        if let Some(s) = self.prefetched.lock().unwrap_or_else(|e| e.into_inner()).done.remove(&key) {
            self.sheets.borrow_mut().insert(key, Some(s.clone()));
            if fast {
                self.raw_sheets.borrow_mut().insert(name.to_string(), Some(s.clone()));
            }
            return Some(s);
        }
        let ahead = match self.read_ahead.take(&key) {
            Some(Picture::Sheet(sheet)) => Some(sheet),
            _ => None,
        };
        let s = match ahead.map_or_else(|| self.files.read(&key).and_then(|b| Sheet::decode(&key, &b)).map(Arc::new), Ok) {
            Ok(s) => Some(s),
            Err(e) => {
                self.missing.borrow_mut().push(format!("sprite {name}: {e}"));
                None
            }
        };
        self.sheets.borrow_mut().insert(key, s.clone());
        if fast {
            self.raw_sheets.borrow_mut().insert(name.to_string(), s.clone());
        }
        s
    }

    /// Takes the decoded sheet of the layout sprite `name` out of the cache, so
    /// its pixels are freed once the renderer drops its texture too (`gpu::Renderer::forget_sheet`). A later
    /// [`Assets::sheet`] reads it again.
    pub fn forget_sheet(&self, name: &str) -> Option<SheetRef> {
        self.raw_sheets.borrow_mut().clear();
        *self.lower_hud.borrow_mut() = None;
        let key = sprite_path(name);
        self.prefetched.lock().unwrap_or_else(|e| e.into_inner()).done.remove(&key);
        self.sheets.borrow_mut().remove(&key).flatten()
    }

    /// The sheet of the layout sprite `name` if it is in memory. Never reads or decodes.
    pub fn sheet_ready(&self, name: &str) -> SheetState {
        let key = sprite_path(name);
        if let Some(held) = self.sheets.borrow().get(&key) {
            return held.clone().map_or(SheetState::Absent, SheetState::Ready);
        }
        let mut prefetched = self.prefetched.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = prefetched.done.remove(&key) {
            self.sheets.borrow_mut().insert(key, Some(s.clone()));
            return SheetState::Ready(s);
        }
        match prefetched.reading.get(&key) {
            Some(true) => SheetState::Reading,
            Some(false) => SheetState::Absent,
            None => SheetState::Unread,
        }
    }

    /// Read and decode the sheets of the layout sprite `names` on a helper thread, so that their
    /// first draw takes them from memory. Opening the Bestiary read 12 page sheets on the frame thread (a
    /// 131 ms frame: each first read of an installed file took 7 to 17 ms). The helper reads the same bytes as
    /// the frame would (GameFiles only; another reader keeps reading on first use). A sheet the helper has not
    /// finished yet, or failed to read, is read by the frame as before, which also records a failure.
    pub fn prefetch_sheets(&self, names: &[&str]) -> Option<std::thread::JoinHandle<()>> {
        let games = d2r_assets::gamefiles::active().filter(|_| self.files.reads_game_files())?;
        self.prefetch_with(names, move |key| games.read(key).map_err(|e| e.0))
    }

    /// [`Assets::prefetch_sheets`] over `read`; a sheet held or already being read is not read again.
    fn prefetch_with(&self, names: &[&str], read: impl Fn(&str) -> Result<Vec<u8>, String> + Send + 'static) -> Option<std::thread::JoinHandle<()>> {
        let keys: Vec<String> = {
            let mut prefetched = self.prefetched.lock().unwrap_or_else(|e| e.into_inner());
            let sheets = self.sheets.borrow();
            names.iter().map(|name| sprite_path(name))
                .filter(|key| !sheets.contains_key(key) && !prefetched.done.contains_key(key))
                .collect::<Vec<_>>().into_iter()
                .filter(|key| !prefetched.reading.contains_key(key) && prefetched.reading.insert(key.clone(), true).is_none())
                .collect()
        };
        let into = self.prefetched.clone();
        let taken = keys.clone();
        let helper = std::thread::Builder::new().name("ui sheet prefetch".into()).spawn(move || {
            for key in keys {
                let sheet = read(&key).and_then(|bytes| Sheet::decode(&key, &bytes));
                let mut prefetched = into.lock().unwrap_or_else(|e| e.into_inner());
                match sheet {
                    Ok(sheet) => {
                        prefetched.reading.remove(&key);
                        prefetched.done.insert(key, Arc::new(sheet));
                    }
                    Err(_) => {
                        prefetched.reading.insert(key, false);
                    }
                }
            }
        });
        if helper.is_err() {
            let mut prefetched = self.prefetched.lock().unwrap_or_else(|e| e.into_inner());
            taken.iter().for_each(|key| { prefetched.reading.remove(key); });
        }
        helper.ok()
    }

    /// Inserts a sheet directly (tests).
    pub fn insert_sheet(&self, name: &str, s: Sheet) {
        self.raw_sheets.borrow_mut().clear();
        *self.lower_hud.borrow_mut() = None;
        self.sheets.borrow_mut().insert(sprite_path(name), Some(Arc::new(s)));
    }

    pub fn insert_sheet_for(&self, mode: UiMode, name: &str, s: Sheet) {
        match mode {
            UiMode::Hd => self.insert_sheet(name, s),
            UiMode::Classic { .. } => {
                self.sheets.borrow_mut().insert(dc6_path(name), Some(Arc::new(s)));
            }
        }
    }

    /// `@Key` -> enUS text; other text unchanged; unknown keys keep the key (visible, never invented).
    /// A layout text: `@Key` from the strings, else the text as written. Leading spaces stay and the key after them
    /// is resolved (SOURCE `soundoptionspanelhd.json` indents the Sound Effects sub-rows: `"        @AdvancedUI"`).
    ///
    /// When mod hooks are active, key lookups pass through `localization.resolve` with zero
    /// overhead when unmodded (`d2_mod::has_global_hooks()`).
    pub fn text(&self, s: &str) -> String {
        if !d2_mod::has_global_hooks() {
            return self.text_unhooked(s);
        }
        self.text_with_hooks(d2_mod::global_hooks(), s)
    }

    /// A layout string key: as written, else `d2r:<Key>` as `<Key>`, else `<namespace>:<Key>` (namespace lower-cased) or `<Key>`.
    fn string_for(&self, key: &str) -> Option<&str> {
        if let Some(v) = self.strings.get(key) {
            return Some(v);
        }
        let (ns, plain) = key.split_once(':')?;
        self.strings.get(&format!("{}:{plain}", ns.to_ascii_lowercase())).or_else(|| self.strings.get(plain)).map(String::as_str)
    }

    fn text_unhooked(&self, s: &str) -> String {
        let body = s.trim_start_matches(' ');
        let lead = &s[..s.len() - body.len()];
        match body.strip_prefix('@') {
            Some(k) => format!("{lead}{}", self.string_for(k).unwrap_or(k)),
            None => s.to_string(),
        }
    }

    /// Resolves `@Key` layout text through an explicit [`HookRegistry`]'s `localization.resolve` hooks.
    pub fn text_with_hooks(&self, hooks: &HookRegistry, s: &str) -> String {
        let body = s.trim_start_matches(' ');
        let lead = &s[..s.len() - body.len()];
        match body.strip_prefix('@') {
            Some(k) => {
                let base = self.string_for(k);
                let resolved = resolve_localized_with(hooks, k, "enUS", base)
                    .unwrap_or_else(|| k.to_string());
                format!("{lead}{resolved}")
            }
            None => s.to_string(),
        }
    }

    /// The parsed font drawing face `f` (a shared handle); None for synthetic assets without fonts.
    pub fn font(&self, f: Face) -> Option<FontArc> {
        self.fonts.get(f as usize).cloned()
    }

    /// The `fontLoadingInfo` font name drawing face `f`.
    pub fn font_name(&self, f: Face) -> &str {
        &self.font_names[f as usize]
    }

    /// Diagnostics (`ui-font-faces --legacy`): the mapping before uifont, every face but Formal drawn with the
    /// Exocet font. Call before creating a [`crate::text::Fonts`].
    #[doc(hidden)]
    pub fn legacy_faces(&mut self) {
        if let Some(exocet) = self.fonts.first().cloned() {
            for f in Face::ALL.into_iter().filter(|f| *f != Face::Formal) {
                self.fonts[f as usize] = exocet.clone();
                self.font_names[f as usize] = Face::Exocet.name().to_string();
            }
        }
    }

    /// Test assets: no files; fonts are given in [`Face`] order (a face without one draws with the first font).
    pub fn synthetic(profile: Profile, fonts: Vec<Vec<u8>>, strings: HashMap<String, String>) -> Self {
        struct NoFiles;
        impl Files for NoFiles {
            fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
                Err(format!("{rel}: synthetic assets"))
            }
        }
        let read_ahead = ReadAhead::default();
        Assets {
            files: Box::new(NoFiles),
            profile,
            profile_sd: Profile::default(),
            units_palette: OnceCell::new(),
            hd_saved: None,
            bestiary_title: None,
            bestiary_crystal: None,
            bestiary_rail: OnceCell::new(),
            layouts: RefCell::new(HashMap::new()),
            sheets: RefCell::new(HashMap::new()),
            raw_sheets: RefCell::new(HashMap::new()),
            lower_hud: RefCell::new(None),
            prefetched: Default::default(),
            strings,
            fonts: if fonts.is_empty() {
                Vec::new()
            } else {
                parse_faces(fonts.into_iter().map(Ok).collect(), &Face::ALL.map(|f| f.name().to_string()), &mut Vec::new()).unwrap_or_default()
            },
            font_names: Face::ALL.map(|f| f.name().to_string()),
            read_ahead: read_ahead.clone(),
            non_blocking_item_icons: Cell::new(false),
            legacy: crate::legacy_assets::LegacyUiAssets::with_read_ahead(read_ahead),
            missing: RefCell::new(Vec::new()),
        }
    }
    /// Large Font Mode on / off (Gameplay page). On: the values of `_profilelv.json` replace the
    /// HD profile's values of the same name (SOURCE file, `"basedOn": "HD"`; HYPOTHESIS: the game merges per name,
    /// each value replaced whole). Every layout field is resolved per draw, so the change shows on the next frame.
    /// Off: the HD profile again. The LV file is read at each switch on.
    pub fn set_large_font(&mut self, on: bool) {
        if on == self.large_font() {
            return;
        }
        if !on {
            self.profile = self.hd_saved.take().unwrap_or_default();
            *self.lower_hud.borrow_mut() = None;
            return;
        }
        match self.files.read(PROFILE_LV).and_then(|b| jsonc::parse(&String::from_utf8_lossy(&b))) {
            Ok(lv) => self.apply_lv(lv),
            Err(e) => self.missing.borrow_mut().push(format!("Large Font Mode {PROFILE_LV}: {e}")),
        }
    }

    pub fn large_font(&self) -> bool {
        self.hd_saved.is_some()
    }

    /// The HD profile whether or not Large Font Mode is on: for text that Large Font Mode leaves at its HD size
    /// (in the game, the automap's unit labels keep their size).
    pub fn hd_profile(&self) -> &Profile {
        self.hd_saved.as_ref().unwrap_or(&self.profile)
    }

    fn apply_lv(&mut self, lv: Value) {
        let Value::Object(lv) = lv else { return };
        let mut p = self.profile.clone();
        for (k, v) in lv {
            if k != "basedOn" {
                p.vars.insert(k, v);
            }
        }
        self.hd_saved = Some(std::mem::replace(&mut self.profile, p));
        *self.lower_hud.borrow_mut() = None;
    }

    pub fn insert_layout(&self, name: &str, v: Value) {
        self.layouts.borrow_mut().insert(name.to_string(), Arc::new(v));
        if name == crate::playtest_hud::HUD_PANEL {
            *self.lower_hud.borrow_mut() = None;
        }
    }
}

/// Resolves a localization key through the process-wide `localization.resolve` hook.
///
/// Fast-paths immediately when no global hooks are registered (`d2_mod::has_global_hooks()`).
#[inline]
pub fn resolve_localized(key: &str, locale: &str, default_text: Option<&str>) -> Option<String> {
    if !d2_mod::has_global_hooks() {
        return default_text.map(str::to_owned);
    }
    resolve_localized_with(d2_mod::global_hooks(), key, locale, default_text)
}

/// Resolves a localization key through an explicit [`HookRegistry`]'s `localization.resolve` hooks.
pub fn resolve_localized_with(
    hooks: &HookRegistry,
    key: &str,
    locale: &str,
    default_text: Option<&str>,
) -> Option<String> {
    if !hooks.has_hooks(LocalizationResolve::ID) {
        return default_text.map(str::to_owned);
    }
    let mut payload = LocalizationResolvePayload {
        key: key.to_owned(),
        locale: locale.to_owned(),
        text: default_text.map(str::to_owned),
    };
    hooks.dispatch::<LocalizationResolve>(&mut payload);
    payload.text
}

#[cfg(test)]
mod item_read_ahead_tests;
#[cfg(test)]
mod overlay_tests;

#[cfg(test)]
mod tests {
    use super::*;

    struct MapFiles(HashMap<&'static str, Vec<u8>>);
    impl Files for MapFiles {
        fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
            self.0.get(rel).cloned().ok_or_else(|| format!("{rel}: not in the map"))
        }
        fn namespaced_strings(&self) -> Vec<String> {
            d2r_assets::item_catalog::namespaced_string_files(self.0.keys().copied())
        }
    }

    fn table(rows: &[(&str, &str)]) -> Vec<u8> {
        let rows: Vec<_> = rows.iter().map(|(k, v)| serde_json::json!({"Key": k, "enUS": v})).collect();
        let mut bytes = b"\xef\xbb\xbf".to_vec();
        bytes.extend(serde_json::to_vec(&rows).unwrap());
        bytes
    }

    fn retail() -> MapFiles {
        let mut files = HashMap::new();
        files.insert(STRING_TABLES[0], table(&[("AdvancedUI", "User Interface"), ("shared", "ui"), ("shared", "second")]));
        files.insert(STRING_TABLES[3], table(&[("shared", "item-names"), ("hax", "Hand Axe")]));
        MapFiles(files)
    }

    #[test]
    fn strings_without_namespaced_files_keep_the_table_order() {
        let mut files = retail();
        files.0.insert("data/local/lng/strings/top_level.json", table(&[("AdvancedUI", "no")]));
        let strings = load_strings(&files);
        assert!(files.namespaced_strings().is_empty());
        let get = |k: &str| strings.get(k).map(String::as_str);
        assert_eq!((get("AdvancedUI"), get("shared"), get("hax")), (Some("User Interface"), Some("ui"), Some("Hand Axe")));
    }

    #[test]
    fn namespaced_files_replace_retail_strings_last_sorted_file_first() {
        let mut files = retail();
        let ns = "data/local/lng/strings/sample_mod";
        files.0.insert("data/local/lng/strings/sample_mod/a.json", table(&[("AdvancedUI", "UI A"), ("only_a", "A"), ("shared", "A"), ("shared", "A2")]));
        files.0.insert("data/local/lng/strings/sample_mod/z_overrides.json", table(&[("AdvancedUI", "UI Z"), ("ItemStats1j", "and")]));
        files.0.insert("data/local/lng/strings/sample_mod/notes.txt", table(&[("hax", "no")]));
        files.0.insert("data/local/lng/strings/sample_mod/broken.json", b"[{".to_vec());
        let strings = load_strings(&files);
        let get = |k: &str| strings.get(k).map(String::as_str);
        assert_eq!(files.namespaced_strings().len(), 3, "{ns}");
        assert_eq!(get("AdvancedUI"), Some("UI Z"), "the later file wins");
        assert_eq!((get("only_a"), get("shared")), (Some("A"), Some("A")), "first entry of a key in a file");
        assert_eq!(get("hax"), Some("Hand Axe"), "a non-JSON file adds nothing");
        assert_eq!(get("ItemStats1j"), Some("and"), "a namespaced key stands in for the selected-key table");
    }

    /// Live parity with the sorted-path rule; needs `D2R_GAME_FILES` and `D2R_MOD_DIR`.
    #[test]
    #[ignore = "needs an installed game and an exported package"]
    fn live_package_strings_resolve_like_the_sorted_path_rule() {
        let package = std::path::PathBuf::from(std::env::var_os("D2R_MOD_DIR").expect("D2R_MOD_DIR"));
        let game = d2r_assets::gamefiles::require();
        let manifest = d2_mod::ModManifest::load_from_file(&package.join("mod.toml")).unwrap();
        let roots = d2_mod::resolve_asset_overlays([(package.as_path(), &manifest)]).unwrap();
        game.mount_overlays(&roots).unwrap();
        let base = package.join(d2r_assets::item_catalog::NAMESPACED_STRINGS);
        let mut expected = Vec::new();
        for namespace in std::fs::read_dir(&base).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir()) {
            for file in std::fs::read_dir(&namespace).unwrap().map(|e| e.unwrap().path()) {
                let name = file.file_name().unwrap().to_string_lossy().to_ascii_lowercase();
                if name.ends_with(".json") {
                    let ns = namespace.file_name().unwrap().to_string_lossy().to_ascii_lowercase();
                    expected.push((format!("{}{ns}/{name}", d2r_assets::item_catalog::NAMESPACED_STRINGS), file));
                }
            }
        }
        expected.sort();
        let listed = d2r_assets::item_catalog::overlay_string_files(game);
        assert_eq!(listed, expected.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>());
        eprintln!("live namespaced files: {listed:?}");
        let mut winners = HashMap::new();
        for (_, file) in &expected {
            let mut file_strings = HashMap::new();
            add_strings(&mut file_strings, &std::fs::read(file).unwrap());
            winners.extend(file_strings);
        }
        assert!(!winners.is_empty());
        let reader = GameReader::new().unwrap();
        let strings = load_strings(&reader);
        for (key, text) in &winners {
            assert_eq!(strings.get(key), Some(text), "{key}");
        }
        eprintln!("live keys checked: {}", winners.len());
    }

    #[test]
    fn overlay_imports_only_selected_fields_in_the_correct_branch() {
        let source = jsonc::parse(r#"{
            "children": [
                {"type":"Box", "name":"Left", "children":[
                    {"type":"Label", "name":"Title", "fields":{"text":"@Left"}}
                ]},
                {"type":"Box", "name":"Right", "children":[
                    {"type":"Label", "name":"Title", "fields":{
                        "text":"@Right", "style":"$Heading", "style":{"weight":2}, "unused":1
                    }}
                ]}
            ]
        }"#).unwrap();
        let mut overlay = jsonc::parse(r#"{
            "name":"Test", "children":[
                {"type":"Box", "name":"Right", "children":[
                    {"type":"Caption", "name":"Heading", "sourceName":"Title", "sourceType":"Label",
                     "importFields":["style","text"], "fields":{"optionId":"test"}}
                ]},
                {"type":"Box", "name":"Local"}
            ]
        }"#).unwrap();
        import_widget_fields(&mut overlay, Some(&source), &Value::Null).unwrap();
        let heading = &overlay["children"][0]["children"][0];
        assert_eq!(*heading, serde_json::json!({
            "type":"Caption", "name":"Heading",
            "fields":{"optionId":"test", "text":"@Right", "style":{"$base":"$Heading", "weight":2}}
        }));
        assert_eq!(overlay["children"][1]["name"], "Local");
    }

    #[test]
    fn overlay_rejects_missing_or_ambiguous_calibration_inputs() {
        let overlay = serde_json::json!({"name":"Test", "children":[
            {"type":"Control", "name":"Dial", "calibrationFields":["rect"], "fields":{}}
        ]});
        let dial = serde_json::json!({"type":"Control", "name":"Dial", "fields":{"rect":"$Area"}});
        let page = serde_json::json!({"children":[dial]});
        let duplicate = serde_json::json!({"children":[dial, dial]});
        let missing = serde_json::json!({"children":[{"type":"Control", "name":"Dial", "fields":{}}]});
        for invalid in [&Value::Null, &duplicate, &missing] {
            assert!(import_widget_fields(&mut overlay.clone(), Some(&page), invalid).is_err());
        }
        let mut valid = overlay;
        import_widget_fields(&mut valid, None, &page).unwrap();
        assert_eq!(valid["children"][0]["fields"]["rect"], "$Area");
    }

    #[test]
    fn installed_options_overlays_resolve_and_share_the_cached_layout() {
        use crate::options::{self, Page};
        d2r_assets::gamefiles::require();
        let reader = GameReader::new().expect("installed game files");
        let assets = Assets::load(Box::new(reader)).expect("installed UI assets");
        for &(name, _) in OWN_LAYOUTS {
            let layout = assets.layout(name);
            assert!(layout.is_object(), "{name}: {:?}", assets.missing.borrow());
            assert!(Arc::ptr_eq(&layout, &assets.layout(name)));
        }
        let pages = [Page::Sound, Page::Video, Page::Gameplay, Page::KeyBindings, Page::Viewer, Page::About];
        assert_eq!(options::tab_count(&assets), pages.len());
        for (index, page) in pages.into_iter().enumerate() {
            assert_eq!(options::page(&assets, index), page);
        }
        let source = assets.layout(options::GAME_GAMEPLAY);
        let resolved = assets.layout(options::GAMEPLAY);
        let donor = jsonc::find(&source, "ChatFontSize").expect("installed chat carousel");
        let control = jsonc::find(&resolved, "ChatFontSize").expect("resolved chat carousel");
        assert!(!donor["fields"]["tooltipString"].is_null());
        assert_eq!(control["fields"]["tooltipString"], donor["fields"]["tooltipString"]);
        assert_eq!(control["fields"]["optionId"], options::store::gameplay::ids::CHAT_FONT_SIZE);
    }

    #[test]
    fn large_font_replaces_the_named_values_and_restores_hd() {
        let hd: Value = serde_json::json!({"MediumFontSize": 26, "SmallFontSize": 22, "FontColorWhite": [1, 1, 1, 1]});
        let mut a = Assets::synthetic(Profile::from_value(hd), Vec::new(), HashMap::new());
        a.apply_lv(serde_json::json!({"basedOn": "HD", "MediumFontSize": 32, "TooltipFontSize": 40}));
        assert!(a.large_font());
        assert_eq!((a.var("MediumFontSize"), a.var("SmallFontSize"), a.var("TooltipFontSize")), (32.into(), 22.into(), 40.into()));
        assert!(a.profile.vars.get("basedOn").is_none());
        a.set_large_font(false);
        assert!(!a.large_font());
        assert_eq!((a.var("MediumFontSize"), a.var("TooltipFontSize")), (26.into(), Value::String("$TooltipFontSize".into())));
        // a missing LV file keeps the HD profile and notes it once
        a.set_large_font(true);
        assert!(!a.large_font());
        assert_eq!(a.missing.borrow().len(), 1);
    }

    #[test]
    fn sprite_names() {
        assert_eq!(sprite_path("PauseMenu\\PauseButton"), "data/hd/global/ui/pausemenu/pausebutton.sprite");
        assert_eq!(sprite_path("\\PANEL\\Options\\FrontEndOptionsBG"), "data/hd/global/ui/panel/options/frontendoptionsbg.sprite");
        assert_eq!(sprite_path("FrontEnd/HD/Final/FrontEnd_ButtonSmall"), "data/hd/global/ui/frontend/hd/final/frontend_buttonsmall.sprite");
    }

    #[test]
    fn classic_dc6_and_item_icon_paths() {
        assert_eq!(dc6_path("PANEL\\invchar6"), "data/global/ui/panel/invchar6.dc6");
        assert_eq!(dc6_path("\\PANEL\\invchar6.dc6"), "data/global/ui/panel/invchar6.dc6");
        assert_eq!(dc6_path("PANEL\\gemsocket.sprite"), "data/global/ui/panel/gemsocket.dc6");
        assert_eq!(dc6_path("data/global/items/invhax"), "data/global/items/invhax.dc6");
        assert_eq!(dc6_path("data/global/items/invhax.dc6"), "data/global/items/invhax.dc6");

        assert_eq!(classic_item_icon_path("data/global/items/invhax.dc6").as_deref(), Some("data/global/items/invhax.dc6"));
        assert_eq!(classic_item_icon_path("data/global/items/invhax").as_deref(), Some("data/global/items/invhax.dc6"));
        assert_eq!(classic_item_icon_path("items/invhax").as_deref(), Some("data/global/items/invhax.dc6"));
        assert_eq!(classic_item_icon_path("invaxe").as_deref(), Some("data/global/items/invaxe.dc6"));
        assert_eq!(classic_item_icon_path("data/hd/global/ui/items/weapon/axe/hand_axe.sprite"), None);
        assert_eq!(classic_item_icon_path("items/weapon/axe/hand_axe"), None);
        assert_eq!(classic_item_icon_path("items/weapon/axe/hand_axe.sprite"), None);
        assert_eq!(classic_item_icon_path("data/global/ui/panel/invchar6.dc6"), None);
    }

    #[test]
    fn classic_item_icon_prefers_dc6_and_falls_back_cleanly_to_hd() {
        let assets = Assets::synthetic(Profile::default(), Vec::new(), HashMap::new());
        let classic = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);

        assets.insert_sheet_for(classic, "data/global/items/invhax", Sheet::solid("classic-axe", 28, 56, 1, [255, 0, 0, 255]));
        assets.insert_sheet("items/invhax", Sheet::solid("hd-axe-flat", 98, 196, 1, [0, 255, 0, 255]));
        assets.insert_sheet("items/weapon/axe/hand_axe", Sheet::solid("hd-axe", 98, 196, 1, [0, 0, 255, 255]));
        assets.insert_sheet("items/invcustom", Sheet::solid("hd-custom", 98, 98, 1, [255, 255, 0, 255]));

        assert_eq!(assets.item_icon_for(classic, "items/invhax").unwrap().name, "classic-axe");
        assert_eq!(assets.item_icon_for(classic, "data/global/items/invhax.dc6").unwrap().name, "classic-axe");
        assert_eq!(assets.item_icon_for(UiMode::Hd, "items/invhax").unwrap().name, "hd-axe-flat");

        assert_eq!(
            assets.item_icon_for(classic, "data/hd/global/ui/items/weapon/axe/hand_axe.sprite").unwrap().name,
            "hd-axe"
        );
        assert_eq!(assets.item_icon_for(classic, "items/weapon/axe/hand_axe").unwrap().name, "hd-axe");
        assert!(assets.missing.borrow().is_empty(), "HD fallback paths must not record missing DC6 noise: {:?}", assets.missing.borrow());

        assert_eq!(assets.item_icon_for(classic, "items/invcustom").unwrap().name, "hd-custom");
    }

    #[test]
    fn installed_profilesd_and_classic_dc6_assets_load() {
        let reader = GameReader::new().expect("installed game files");
        let assets = Assets::load(Box::new(reader)).expect("load UI assets");
        let classic = UiMode::classic(Rect::new(240., 0., 1440., 1080.), UiMode::CLASSIC_REF_SIZE);

        let cell = assets.var_for(classic, "ItemCellSize");
        assert_eq!(jsonc::xy_of(Some(&cell)), [29., 29.], "raw ItemCellSize={cell:?}");
        let left_anchor = assets.var_for(classic, "LeftPanelAnchor");
        assert_eq!(jsonc::xy_of(Some(&left_anchor)), [0.5, 0.5], "raw LeftPanelAnchor={left_anchor:?}");
        let right_anchor = assets.var_for(classic, "RightPanelAnchor");
        assert_eq!(jsonc::xy_of(Some(&right_anchor)), [0.5, 0.5], "raw RightPanelAnchor={right_anchor:?}");

        let inv = assets.sheet_for(classic, "PANEL\\invchar6").expect("installed invchar6.dc6");
        assert!(inv.frames >= 8, "invchar6 frames={}", inv.frames);
        assert_eq!(inv.frame_size(4), (256, 256));
        assert_eq!(inv.frame_size(5), (64, 256));
        assert_eq!(inv.frame_size(6), (256, 176));
        assert_eq!(inv.frame_size(7), (64, 176));

        let axe = assets.item_icon_for(classic, "data/global/items/invhax.dc6").expect("installed invhax.dc6");
        assert!(axe.frames >= 1 && axe.frame_size(0).0 > 0 && axe.frame_size(0).1 > 0);
        assert_eq!(crate::inventory::icon_sheet_for(classic, "data/global/items/invhax.dc6"), Some("data/global/items/invhax"));
        assert_eq!(crate::inventory::icon_sheet_for(UiMode::Hd, "data/global/items/invhax.dc6"), None);
        assert_eq!(
            crate::inventory::icon_sheet_for(UiMode::Hd, "data/hd/global/ui/items/weapon/axe/hand_axe.sprite"),
            Some("items/weapon/axe/hand_axe")
        );
    }
    #[test]
    fn frame_rects() {
        let s = Sheet::solid("x", 10, 4, 3, [1, 2, 3, 4]);
        assert_eq!(s.frame_rect(1), [10, 0, 10, 4]);
        assert_eq!(s.frame_rect(9), [20, 0, 10, 4]);
    }
    /// Every layout face resolves to itself; none is Exocet; an unknown name falls back to Exocet.
    #[test]
    fn layout_faces_resolve_by_name() {
        assert_eq!(Face::of(Some("BlizzardGlobal")), Face::BlizzardGlobal);
        assert_eq!(Face::of(Some("blizzardglobal")), Face::BlizzardGlobal);
        assert_eq!(Face::of(Some("Formal")), Face::Formal);
        assert_eq!(Face::of(Some("Exocet")), Face::Exocet);
        assert_eq!(Face::of(None), Face::Exocet);
        assert_eq!(Face::of(Some("NoSuchFace")), Face::Exocet);
        assert_eq!(Face::of(Some("NoSuchFace")), Face::Exocet, "logged once, still Exocet");
        for f in Face::ALL {
            assert_eq!(Face::of(Some(f.name())), f);
            assert!(font_file(f.name()).is_some(), "{f:?} has an installed file");
        }
    }

    /// AUTHORED fixture in the shape of the installed `LanguageFontRemapper` rows.
    #[test]
    fn font_remapping_per_language() {
        let r = serde_json::json!({ "fontRemapping": [
            { "inLanguage": "Russian", "useFont": "Philosopher", "asFont": "Formal" },
            { "inLanguage": "Japanese", "useFont": "SNReilWA", "asFont": "Exocet" },
            { "inLanguage": "Japanese", "useFont": "BlizzardGlobalJapanese", "asFont": "BlizzardGlobal" },
        ]});
        let names = |lang| font_names(Some(&r), lang);
        assert_eq!(names("English"), ["Exocet", "Formal", "BlizzardGlobal"]);
        assert_eq!(names("Russian"), ["Exocet", "Philosopher", "BlizzardGlobal"]);
        assert_eq!(names("Japanese"), ["SNReilWA", "Formal", "BlizzardGlobalJapanese"]);
        assert_eq!(font_names(None, "Russian"), ["Exocet", "Formal", "BlizzardGlobal"]);
        let global = serde_json::json!({ "type": "GlobalData", "children": [
            { "type": "SpriteColoringHelper" }, { "type": "LanguageFontRemapper", "fields": r.clone() } ] });
        assert_eq!(remapper_of(&global), Some(&r));
    }

    /// Fonts given for fewer faces: the others draw with the first font (synthetic test assets keep working).
    #[test]
    fn missing_face_fonts_fall_back_to_the_first() {
        let mut missing = Vec::new();
        let names = Face::ALL.map(|f| f.name().to_string());
        assert!(parse_faces(vec![Err("absent".into())], &names, &mut missing).is_none());
        assert!(parse_faces(vec![Ok(vec![0; 4])], &names, &mut missing).is_none(), "an unreadable Exocet font fails");
    }

    /// Installed check. English draws each face with its own installed font, the
    /// BlizzardGlobal face is not the Exocet font, and every installed `fontLoadingInfo` font has its file.
    #[test]
    fn installed_faces_load_their_own_fonts() {
        let reader = GameReader::new().expect("the installed game files");
        let global = reader.read(GLOBAL_DATA).and_then(|b| jsonc::parse(&String::from_utf8_lossy(&b))).unwrap();
        let remapper = remapper_of(&global).expect("LanguageFontRemapper");
        for row in remapper["fontLoadingInfo"].as_array().unwrap() {
            let name = row["loadFont"].as_str().unwrap();
            let file = font_file(name).unwrap_or_else(|| panic!("no file for {name}"));
            assert!(reader.read(file).is_ok_and(|b| FontArc::try_from_vec(b).is_ok()), "{name}: {file}");
        }
        assert_eq!(font_names(Some(remapper), "Russian")[1], "Philosopher");
        let a = Assets::load(Box::new(reader)).unwrap();
        assert_eq!(Face::ALL.map(|f| a.font_name(f).to_string()), ["Exocet", "Formal", "BlizzardGlobal"]);
        assert!(a.missing.borrow().iter().all(|m| !m.starts_with("font ")), "{:?}", a.missing.borrow());
        let fonts = crate::text::Fonts::new(&a).unwrap();
        let line = "Player has expressed hostility towards you.";
        let [e, f, b] = Face::ALL.map(|face| fonts.measure(face, 34.67, 1., line));
        assert!(b > 0. && (b - e).abs() > 10. && (b - f).abs() > 1., "widths exocet {e} formal {f} blizzardglobal {b}");
    }

    /// SOURCE soundoptionspanelhd.json indents sub-rows with spaces before the key.
    #[test]
    fn indented_keys_resolve() {
        let strings = HashMap::from([("AdvancedUI".to_string(), "User Interface".to_string())]);
        let a = Assets::synthetic(Profile::default(), Vec::new(), strings);
        assert_eq!(a.text("        @AdvancedUI"), "        User Interface");
        assert_eq!(a.text("@AdvancedUI"), "User Interface");
        assert_eq!(a.text("  plain"), "  plain");
        assert_eq!(a.text("@Missing"), "Missing");
    }

    #[test]
    fn namespaced_references_resolve_with_and_without_hooks() {
        let strings = HashMap::from([
            ("OptionsHD".to_string(), "Options".to_string()),
            ("customns:MenuCredit".to_string(), "Credits".to_string()),
            ("MenuCredit".to_string(), "Plain Credits".to_string()),
            ("OnlyNs".to_string(), "Only".to_string()),
        ]);
        let assets = Assets::synthetic(Profile::default(), Vec::new(), strings);
        let hooks = HookRegistry::new();
        for (text, want) in [
            ("@d2r:OptionsHD", "Options"),
            ("  @D2R:OptionsHD", "  Options"),
            ("@customns:MenuCredit", "Credits"),
            ("@CustomNS:MenuCredit", "Credits"),
            ("@othermod:MenuCredit", "Plain Credits"),
            ("@othermod:OnlyNs", "Only"),
            ("@OptionsHD", "Options"),
            ("@d2r:Unknown", "d2r:Unknown"),
            ("@customns:Unknown", "customns:Unknown"),
        ] {
            assert_eq!(assets.text_unhooked(text), want, "{text}");
            assert_eq!(assets.text_with_hooks(&hooks, text), want, "{text} (hooks)");
        }
    }

    #[test]
    fn namespaced_files_also_register_the_prefixed_keys() {
        let mut files = retail();
        files.0.insert("data/local/lng/strings/custom_ns/a.json", table(&[("MenuCredit", "Credits A"), ("MenuCredit", "dup"), ("OptionsHD", "Options")]));
        files.0.insert("data/local/lng/strings/custom_ns/z.json", table(&[("MenuCredit", "Credits Z")]));
        let strings = load_strings(&files);
        let get = |k: &str| strings.get(k).map(String::as_str);
        assert_eq!(get("custom_ns:MenuCredit"), Some("Credits Z"), "the later file wins");
        assert_eq!((get("custom_ns:OptionsHD"), get("OptionsHD")), (Some("Options"), Some("Options")));
        assert_eq!(get("MenuCredit"), Some("Credits Z"));
        assert_eq!(get("custom_ns:AdvancedUI"), None, "retail tables get no prefix");
        let assets = Assets::synthetic(Profile::default(), Vec::new(), strings);
        assert_eq!(assets.text_unhooked("@custom_ns:MenuCredit"), "Credits Z");
        assert_eq!(assets.text_unhooked("@d2r:OptionsHD"), "Options");
    }

    #[test]
    fn namespaced_d2r_prefix_overrides_vanilla_ui_strings() {
        let mut files = retail();
        files.0.insert(
            "data/local/lng/strings/custom_ns/overrides.json",
            table(&[("d2r:AdvancedUI", "Custom Interface"), ("D2R:hax", "Custom Axe"), ("d2r:ItemStats1j", "plus")]),
        );
        let strings = load_strings(&files);
        assert_eq!(strings.get("AdvancedUI").map(String::as_str), Some("Custom Interface"));
        assert_eq!(strings.get("hax").map(String::as_str), Some("Custom Axe"));
        assert_eq!(strings.get("ItemStats1j").map(String::as_str), Some("plus"));
        let assets = Assets::synthetic(Profile::default(), Vec::new(), strings);
        assert_eq!(assets.text_unhooked("@AdvancedUI"), "Custom Interface");
        assert_eq!(assets.text_unhooked("@d2r:AdvancedUI"), "Custom Interface");
        assert_eq!(assets.text_unhooked("@D2R:hax"), "Custom Axe");
    }

    #[test]
    fn localization_resolve_hook_overrides_and_restores_ui_strings() {
        use d2_mod::{HookFlow, ModManager, ModManifest, Phase};

        let strings = HashMap::from([
            ("AdvancedUI".to_string(), "User Interface".to_string()),
            ("hax".to_string(), "Hand Axe".to_string()),
        ]);
        let assets = Assets::synthetic(Profile::default(), Vec::new(), strings);
        let hooks = Arc::new(HookRegistry::new());

        // Zero-hook fast path preserves default behavior.
        assert_eq!(assets.text_with_hooks(&hooks, "  @AdvancedUI"), "  User Interface");
        assert_eq!(assets.text_with_hooks(&hooks, "@Missing"), "Missing");

        // Declarative mod.toml localization override + Rust After hook compose cleanly.
        let mut manager = ModManager::new(Arc::clone(&hooks));
        let manifest = ModManifest::parse_toml(
            r#"
id = "loc-override"
name = "Localization Override"
load_order = 10

[[localization_overrides]]
key = "AdvancedUI"
locale = "enUS"
text = "Modded UI"

[[localization_overrides]]
key = "Missing"
text = "Injected Label"
"#,
        )
        .expect("parse manifest");
        manager.register_manifest(manifest, None).unwrap();
        manager.enable_all().unwrap();

        let after_handle = hooks.register::<LocalizationResolve, _>(
            "loc-suffix",
            Phase::After,
            0,
            |payload| {
                if payload.key == "AdvancedUI" {
                    if let Some(t) = payload.text.as_mut() {
                        t.push_str(" [Ext]");
                    }
                }
                HookFlow::Continue
            },
        );

        assert_eq!(
            assets.text_with_hooks(&hooks, "  @AdvancedUI"),
            "  Modded UI [Ext]"
        );
        assert_eq!(assets.text_with_hooks(&hooks, "@Missing"), "Injected Label");
        assert_eq!(assets.text_with_hooks(&hooks, "@hax"), "Hand Axe");

        // Teardown cleanly restores default strings.
        assert_eq!(manager.disable_mod("loc-override").unwrap(), 1);
        assert!(hooks.deregister(after_handle));
        assert!(!hooks.has_any_hooks());
        assert_eq!(assets.text_with_hooks(&hooks, "  @AdvancedUI"), "  User Interface");
        assert_eq!(assets.text_with_hooks(&hooks, "@Missing"), "Missing");
    }

    #[test]
    fn classic_ui_mode_panel_anchor_helpers_cover_4x3_and_widescreen_resolutions() {
        let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-5, "{a} vs {b}");

        assert!(!UiMode::Hd.is_classic_600p());
        near(UiMode::Hd.classic_left_panel_anchor_x(), 0.5);
        near(UiMode::Hd.classic_right_panel_anchor_x(), 0.5);

        let cases = [
            ([800., 600.], true, 0.5, 0.5, 80., 400.),
            ([1066., 600.], true, 400. / 1066., 666. / 1066., 80., 666.),
            ([960., 600.], true, 400. / 960., 560. / 960., 80., 560.),
            ([640., 480.], false, 0.5, 0.5, 0., 320.),
            ([853., 480.], false, 320. / 853., 533. / 853., 0., 533.),
        ];
        for (ref_size, is_600p, want_l, want_r, want_left_x, want_right_x) in cases {
            let mode = UiMode::classic(Rect::new(0., 0., ref_size[0], ref_size[1]), ref_size);
            assert_eq!(mode.is_classic_600p(), is_600p, "{ref_size:?}");
            near(mode.classic_left_panel_anchor_x(), want_l);
            near(mode.classic_right_panel_anchor_x(), want_r);
            near(mode.classic_left_panel_anchor_x() * ref_size[0] - 320., want_left_x);
            near(mode.classic_right_panel_anchor_x() * ref_size[0], want_right_x);
        }
    }
}

#[cfg(test)]
mod ready_lookup_tests {
    use super::*;
    use std::sync::mpsc;

    fn assets() -> Assets {
        Assets::synthetic(Profile::default(), Vec::new(), HashMap::new())
    }

    /// A 2 x 2 RGBA8 `SpA1` strip of one frame.
    fn sprite() -> Vec<u8> {
        let mut b = d2r_assets::sprite::MAGIC.to_le_bytes().to_vec();
        b.extend_from_slice(&31u16.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        for v in [2u32, 2, 0, 1, 0, 0, 16, 4] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&[255; 16]);
        b
    }

    #[test]
    fn a_sheet_being_read_is_reported_without_waiting_for_it_and_is_read_once() {
        let assets = assets();
        let (release, held) = mpsc::channel::<()>();
        let (reads_tx, reads) = mpsc::channel::<String>();
        assert!(matches!(assets.sheet_ready("Loading/one"), SheetState::Unread));
        let helper = assets.prefetch_with(&["Loading/one"], move |key| {
            reads_tx.send(key.to_string()).unwrap();
            held.recv().unwrap();
            Ok(sprite())
        }).expect("helper thread");
        reads.recv().unwrap();
        assert!(matches!(assets.sheet_ready("Loading/one"), SheetState::Reading), "the read is still held");
        let again = assets.prefetch_with(&["Loading/one"], |key| panic!("{key} read twice")).expect("helper thread");
        again.join().unwrap();
        release.send(()).unwrap();
        helper.join().unwrap();
        assert!(matches!(assets.sheet_ready("Loading/one"), SheetState::Ready(s) if s.frames == 1));
        assert!(assets.sheet("Loading/one").is_some(), "the draw takes the same sheet");
        assert!(assets.missing.borrow().is_empty());
    }

    #[test]
    fn an_unreadable_sheet_is_absent_and_forgetting_drops_an_undrawn_one() {
        let assets = assets();
        assets.prefetch_with(&["Loading/gone"], |_| Err("no such file".into())).unwrap().join().unwrap();
        assert!(matches!(assets.sheet_ready("Loading/gone"), SheetState::Absent));
        assets.prefetch_with(&["Loading/gone"], |key| panic!("{key} read again")).unwrap().join().unwrap();
        assets.prefetch_with(&["Loading/unused"], |_| Ok(sprite())).unwrap().join().unwrap();
        assets.forget_sheet("Loading/unused");
        assert!(matches!(assets.sheet_ready("Loading/unused"), SheetState::Unread));
    }
}
