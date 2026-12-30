//! skills: per-avatar skill lists, the selected skill and its original HD icon frame.
//!
//! Everything here is read from the installed game tables at start (the caller passes a reader
//! over `data/...` paths, normally `d2r_assets::gamefiles`); nothing game-derived is bundled.
//!
//! Source chain (CPU tests below; `wiki/Technical/Skill icon hotkeys.md`):
//! - `data/global/excel/skills.txt`: `skill`, `*Id`, `charclass`, `skilldesc`, `passive`.
//! - `data/global/excel/skilldesc.txt`: `IconCel` (frame of the class sheet), `str name`.
//! - `data/global/excel/playerclass.txt`: class code order (rows with an empty code skipped),
//!   which is the order of `SkillIconFilenames` in `data/global/ui/layouts/_profilehd.json`
//!   (8 class sheets, then a 9th `Spells/SubMenu/Skillicon`). A layout file name `F` is the
//!   installed file `data/hd/global/ui/F.sprite` (lower case): verified by presence.
//! - `data/global/excel/monstats.txt` row `diablo`: `Skill1..Skill8` = Diablo's skill list.
//! - `data/local/lng/strings/skills.json`: English display names (`enUS`) of `str name` keys.
//!
//! Sheet of a skill:
//! - class skill: the sheet of its `charclass` (source).
//! - classless skill (monster skills): HYPOTHESIS: the sheet of the
//!   class whose skill owns the same `skilldesc` row (monster skills reuse class rows, e.g.
//!   Tainted Fire Bolt -> `fire bolt`), else the 9th (SubMenu) sheet.
//! - Diablo boss skills: the ASSIGNED demo icons of wiki "First portable EXE demo acceptance"
//!   (section "Diablo skill source records and icon assignments"), labelled `Assigned`: display
//!   data only, they never select an animation, missile or effect. Skills with neither a source
//!   nor an assigned icon have `icon: Err(reason)` (HUD: ICON UNRESOLVED).
//!
//! AUTHORED (not game data): which avatars exist (Sorceress, Diablo), the stable list order
//! (table order), passives left out of the cycle (acceptance page), and the key semantics in
//! [`Key`] (bound to keys by the viewer, see `bin/map-viewer/skillbar.rs`).
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub const SKILLS_TXT: &str = "data/global/excel/skills.txt";
pub const SKILLDESC_TXT: &str = "data/global/excel/skilldesc.txt";
pub const PLAYERCLASS_TXT: &str = "data/global/excel/playerclass.txt";
pub const MONSTATS_TXT: &str = "data/global/excel/monstats.txt";
pub const PROFILE_HD: &str = "data/global/ui/layouts/_profilehd.json";
pub const HUDPANEL_HD: &str = "data/global/ui/layouts/hudpanelhd.json";
pub const SKILL_STRINGS: &str = "data/local/lng/strings/skills.json";

/// Every installed file this module reads (for the package input audit).
pub const INPUTS: [&str; 7] = [SKILLS_TXT, SKILLDESC_TXT, PLAYERCLASS_TXT, MONSTATS_TXT, PROFILE_HD, HUDPANEL_HD, SKILL_STRINGS];

/// Reader over original `data/...` paths.
pub type Read<'a> = &'a dyn Fn(&str) -> Result<Vec<u8>, String>;

// ---------------------------------------------------------------- tables

/// Shared rows of a parsed [`Tsv`] (O(1) clone via `Arc`, borrowed as `&[Vec<String>]`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TsvRows(Arc<Vec<Vec<String>>>);

impl std::ops::Deref for TsvRows {
    type Target = [Vec<String>];
    fn deref(&self) -> &[Vec<String>] {
        &self.0
    }
}

impl AsRef<[Vec<String>]> for TsvRows {
    fn as_ref(&self) -> &[Vec<String>] {
        &self.0
    }
}

impl<'a> IntoIterator for &'a TsvRows {
    type Item = &'a Vec<String>;
    type IntoIter = std::slice::Iter<'a, Vec<String>>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl IntoIterator for TsvRows {
    type Item = Vec<String>;
    type IntoIter = std::vec::IntoIter<Vec<String>>;
    fn into_iter(self) -> Self::IntoIter {
        Arc::try_unwrap(self.0).unwrap_or_else(|a| (*a).clone()).into_iter()
    }
}

/// loadperf build 58: share parsed `d2r_game::skills::Tsv` tables inside a [`TsvScope`]
/// (eliminates ~50+ redundant parses of `missiles.txt`/`skills.txt`/`monstats.txt`/`sounds.txt`
/// across `class_plans` and `cast` with zero extra threads). Off: `D2R_GAME_TSV_SHARE=0`.
pub const GAME_TSV_SHARE_ENV: &str = "D2R_GAME_TSV_SHARE";

fn game_tsv_share_on() -> bool {
    std::env::var(GAME_TSV_SHARE_ENV).map_or(true, |v| v.trim() != "0")
}

#[derive(Default)]
struct TsvCache {
    tables: HashMap<(usize, u64), Vec<(Box<[u8]>, Tsv)>>,
    parses: usize,
    hits: usize,
}

static TSV_ACTIVE: AtomicUsize = AtomicUsize::new(0);
static TSV_CACHE: Mutex<Option<TsvCache>> = Mutex::new(None);

fn tsv_cache() -> std::sync::MutexGuard<'static, Option<TsvCache>> {
    TSV_CACHE.lock().unwrap_or_else(|p| p.into_inner())
}

fn tsv_key(bytes: &[u8]) -> (usize, u64) {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    (bytes.len(), h.finish())
}

/// While one lives (on any thread), equal `Tsv::parse` byte slices share one `Arc`-backed [`Tsv`].
pub struct TsvScope(());

impl TsvScope {
    pub fn enter() -> Self {
        if TSV_ACTIVE.fetch_add(1, Ordering::SeqCst) == 0 && game_tsv_share_on() {
            *tsv_cache() = Some(TsvCache::default());
        }
        Self(())
    }
}

impl Drop for TsvScope {
    fn drop(&mut self) {
        if TSV_ACTIVE.fetch_sub(1, Ordering::SeqCst) == 1 {
            if let Some(c) = tsv_cache().take() {
                let kb: usize = c.tables.values().flatten().map(|(b, _)| b.len()).sum::<usize>() / 1024;
                println!(
                    "906 tsv: {} game Tsv parses, {} shared ({} tables, {kb} KB of text); {GAME_TSV_SHARE_ENV}=0: parse each call",
                    c.parses,
                    c.hits,
                    c.tables.values().map(Vec::len).sum::<usize>()
                );
            }
        }
    }
}

/// Tab-separated original table (first row = column names; Latin-1 text).
#[derive(Clone)]
pub struct Tsv {
    cols: Arc<HashMap<String, usize>>,
    pub rows: TsvRows,
}

impl Tsv {
    fn parse_uncached(bytes: &[u8]) -> Self {
        let owned;
        let text: &str = if bytes.is_ascii() {
            // Fast path: ASCII bytes map 1:1 to Latin-1 chars without allocating a buffer copy.
            std::str::from_utf8(bytes).expect("ascii is valid utf8")
        } else {
            owned = bytes.iter().map(|&b| b as char).collect::<String>();
            &owned
        };
        let mut lines = text.lines();
        let cols: HashMap<String, usize> = lines
            .next()
            .unwrap_or("")
            .split('\t')
            .enumerate()
            .map(|(i, c)| (c.trim().to_owned(), i))
            .collect();
        let rows: Vec<Vec<String>> = lines
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.split('\t').map(|c| c.trim().to_owned()).collect())
            .collect();
        Tsv { cols: Arc::new(cols), rows: TsvRows(Arc::new(rows)) }
    }

    pub fn parse(bytes: &[u8]) -> Self {
        if TSV_ACTIVE.load(Ordering::SeqCst) == 0 {
            return Self::parse_uncached(bytes);
        }
        let key = tsv_key(bytes);
        {
            let mut g = tsv_cache();
            let Some(c) = g.as_mut() else {
                return Self::parse_uncached(bytes);
            };
            if let Some(t) = c
                .tables
                .get(&key)
                .and_then(|v| v.iter().find(|(b, _)| **b == *bytes))
                .map(|(_, t)| t.clone())
            {
                c.hits += 1;
                return t;
            }
        }
        let parsed = Self::parse_uncached(bytes);
        let mut g = tsv_cache();
        let Some(c) = g.as_mut() else {
            return parsed;
        };
        c.parses += 1;
        let slot = c.tables.entry(key).or_default();
        if let Some((_, t)) = slot.iter().find(|(b, _)| **b == *bytes) {
            return t.clone();
        }
        slot.push((bytes.into(), parsed.clone()));
        parsed
    }

    /// True when two `Tsv` instances share the same parsed row allocation.
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Arc::ptr_eq(&a.rows.0, &b.rows.0)
    }

    pub fn has(&self, col: &str) -> bool {
        self.cols.contains_key(col)
    }
    pub fn get<'r>(&self, row: &'r [String], col: &str) -> &'r str {
        self.cols.get(col).and_then(|&i| row.get(i)).map_or("", |s| s.as_str())
    }
}

/// The UI layouts are JSON with `//` comments and trailing commas: strip both, then parse.
pub fn jsonc(text: &str) -> Result<serde_json::Value, String> {
    let text = text.trim_start_matches('\u{feff}');
    let mut out = String::with_capacity(text.len());
    let b: Vec<char> = text.chars().collect();
    let (mut i, mut in_str) = (0, false);
    while i < b.len() {
        let c = b[i];
        if in_str {
            out.push(c);
            if c == '\\' && i + 1 < b.len() {
                out.push(b[i + 1]);
                i += 1;
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
            out.push(c);
        } else if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            continue;
        } else if c == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            continue;
        } else if c == ',' {
            let mut j = i + 1;
            // look past whitespace and comments for a closing bracket
            loop {
                while j < b.len() && b[j].is_whitespace() {
                    j += 1;
                }
                if b.get(j) == Some(&'/') && b.get(j + 1) == Some(&'/') {
                    while j < b.len() && b[j] != '\n' {
                        j += 1;
                    }
                    continue;
                }
                if b.get(j) == Some(&'/') && b.get(j + 1) == Some(&'*') {
                    j += 2;
                    while j + 1 < b.len() && !(b[j] == '*' && b[j + 1] == '/') {
                        j += 1;
                    }
                    j += 2;
                    continue;
                }
                break;
            }
            if !matches!(b.get(j), Some('}') | Some(']')) {
                out.push(c);
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    serde_json::from_str(&out).map_err(|e| format!("jsonc: {e}"))
}

// ---------------------------------------------------------------- icons

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconSource {
    /// The skill's own `skilldesc` row and `charclass` sheet.
    Source,
    /// HYPOTHESIS: classless skill; sheet of the class skill `owner` that owns the same skilldesc row.
    Borrowed { owner: u16 },
    /// HYPOTHESIS: classless skilldesc row owned by no class skill: the 9th (SubMenu) sheet.
    General,
    /// AUTHORED demo assignment (acceptance page): the icon of class skill `from`.
    Assigned { from: u16 },
}

impl IconSource {
    pub fn label(&self) -> String {
        match self {
            IconSource::Source => "SOURCE".into(),
            IconSource::Borrowed { owner } => format!("HYPOTHESIS SKILLDESC OF {owner}"),
            IconSource::General => "HYPOTHESIS SUBMENU SHEET".into(),
            IconSource::Assigned { from } => format!("ASSIGNED ICON OF {from}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconRef {
    /// Installed sprite path, e.g. `data/hd/global/ui/spells/sorceress/soskillicon.sprite`.
    pub sheet: String,
    /// Frame index in the sheet = source `IconCel`.
    pub frame: u32,
    pub source: IconSource,
}

impl IconRef {
    pub fn sheet_file(&self) -> &str {
        self.sheet.rsplit('/').next().unwrap_or(&self.sheet)
    }
}

/// AUTHORED demo icon assignments for Diablo's boss skills, verbatim from wiki
/// "First portable EXE demo acceptance" (Diablo skill source records and icon assignments):
/// (boss skill id, class skill whose icon is shown).
pub const DIABLO_ASSIGNED: [(u16, u16); 3] = [
    (195, 394), // DiabFire (Flame Circle)  -> Warlock Ring of Fire 394, IconCel 42
    (197, 225), // DiabWall (Firestorm)     -> Druid Firestorm 225, IconCel 32
    (188, 51),  // PrimeFirewall (Fire Wall) -> Sorceress Fire Wall 51, IconCel 30
];

// ---------------------------------------------------------------- catalogue

#[derive(Clone, Debug)]
pub struct SkillRow {
    pub id: u16,
    /// `skills.txt` `skill` (internal name).
    pub name: String,
    pub charclass: String,
    pub skilldesc: String,
    pub passive: bool,
}

pub struct Catalogue {
    pub skills: Vec<SkillRow>,
    by_name: HashMap<String, usize>,
    by_id: HashMap<u16, usize>,
    /// skilldesc key -> (IconCel, `str name` key).
    desc: HashMap<String, (Option<u32>, String)>,
    /// Class codes in sheet order (`playerclass.txt`, empty codes skipped).
    pub class_codes: Vec<String>,
    /// `SkillIconFilenames` as installed paths (classes in order, then the SubMenu sheet).
    pub sheets: Vec<String>,
    /// `str name` key -> English name.
    names: HashMap<String, String>,
}

fn utf8(read: Read, rel: &str) -> Result<String, String> {
    let b = read(rel).map_err(|e| format!("{rel}: {e}"))?;
    Ok(String::from_utf8_lossy(&b).into_owned())
}

/// Layout filename (`Spells/Sorceress/SoSkillicon`) -> installed HD sprite path.
pub fn layout_sprite_path(name: &str) -> String {
    format!("data/hd/global/ui/{}.sprite", name.replace('\\', "/").to_ascii_lowercase())
}

impl Catalogue {
    pub fn load(read: Read) -> Result<Self, String> {
        let skills_t = Tsv::parse(&read(SKILLS_TXT).map_err(|e| format!("{SKILLS_TXT}: {e}"))?);
        let desc_t = Tsv::parse(&read(SKILLDESC_TXT).map_err(|e| format!("{SKILLDESC_TXT}: {e}"))?);
        let class_t = Tsv::parse(&read(PLAYERCLASS_TXT).map_err(|e| format!("{PLAYERCLASS_TXT}: {e}"))?);
        let profile = jsonc(&utf8(read, PROFILE_HD)?)?;
        let sheets: Vec<String> = profile["SkillIconFilenames"].as_array().ok_or(format!("{PROFILE_HD}: no SkillIconFilenames"))?.iter().filter_map(|v| v.as_str()).map(layout_sprite_path).collect();
        // English names are display text only: a missing strings file leaves internal names.
        let names = match read(SKILL_STRINGS) {
            Ok(b) => serde_json::from_str::<serde_json::Value>(String::from_utf8_lossy(&b).trim_start_matches('\u{feff}'))
                .ok()
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default()
                .iter()
                .filter_map(|e| Some((e["Key"].as_str()?.to_owned(), e["enUS"].as_str()?.to_owned())))
                .collect(),
            Err(e) => {
                eprintln!("skills: WARNING {SKILL_STRINGS}: {e}; internal skill names shown");
                HashMap::new()
            }
        };
        Self::from_tables(&skills_t, &desc_t, &class_t, sheets, names)
    }

    pub fn from_tables(skills_t: &Tsv, desc_t: &Tsv, class_t: &Tsv, sheets: Vec<String>, names: HashMap<String, String>) -> Result<Self, String> {
        for c in ["skill", "*Id", "charclass", "skilldesc", "passive"] {
            if !skills_t.has(c) {
                return Err(format!("{SKILLS_TXT}: column {c} missing"));
            }
        }
        let mut skills = Vec::new();
        for r in &skills_t.rows {
            let Ok(id) = skills_t.get(r, "*Id").parse::<u16>() else { continue };
            skills.push(SkillRow {
                id,
                name: skills_t.get(r, "skill").to_owned(),
                charclass: skills_t.get(r, "charclass").to_owned(),
                skilldesc: skills_t.get(r, "skilldesc").to_owned(),
                passive: !matches!(skills_t.get(r, "passive"), "" | "0"),
            });
        }
        let by_name = skills.iter().enumerate().map(|(i, s)| (s.name.clone(), i)).collect();
        let by_id = skills.iter().enumerate().map(|(i, s)| (s.id, i)).collect();
        let desc = desc_t.rows.iter().map(|r| (desc_t.get(r, "skilldesc").to_owned(), (desc_t.get(r, "IconCel").parse::<u32>().ok(), desc_t.get(r, "str name").to_owned()))).collect();
        let class_codes: Vec<String> = class_t.rows.iter().map(|r| class_t.get(r, "Code").to_owned()).filter(|c| !c.is_empty()).collect();
        if sheets.len() < class_codes.len() {
            eprintln!("skills: WARNING {} SkillIconFilenames for {} classes", sheets.len(), class_codes.len());
        }
        Ok(Catalogue { skills, by_name, by_id, desc, class_codes, sheets, names })
    }

    pub fn by_id(&self, id: u16) -> Option<&SkillRow> {
        self.by_id.get(&id).map(|&i| &self.skills[i])
    }
    pub fn by_name(&self, name: &str) -> Option<&SkillRow> {
        self.by_name.get(name).map(|&i| &self.skills[i])
    }

    fn class_sheet(&self, code: &str) -> Option<&String> {
        self.class_codes.iter().position(|c| c == code).and_then(|i| self.sheets.get(i))
    }

    /// Source-only icon of a skill (no assignment).
    pub fn source_icon(&self, s: &SkillRow) -> Result<IconRef, String> {
        if s.skilldesc.is_empty() {
            return Err(format!("{} ({}) has no skilldesc row", s.name, s.id));
        }
        let (cel, _) = self.desc.get(&s.skilldesc).ok_or(format!("skilldesc {:?} of {} not in {SKILLDESC_TXT}", s.skilldesc, s.id))?;
        let frame = cel.ok_or(format!("skilldesc {:?} has no IconCel", s.skilldesc))?;
        if !s.charclass.is_empty() {
            let sheet = self.class_sheet(&s.charclass).ok_or(format!("class {:?} has no SkillIconFilenames entry", s.charclass))?;
            return Ok(IconRef { sheet: sheet.clone(), frame, source: IconSource::Source });
        }
        // HYPOTHESIS: classless skill -> class of the class skill owning this skilldesc row.
        if let Some(owner) = self.skills.iter().find(|o| !o.charclass.is_empty() && o.skilldesc == s.skilldesc) {
            if let Some(sheet) = self.class_sheet(&owner.charclass) {
                return Ok(IconRef { sheet: sheet.clone(), frame, source: IconSource::Borrowed { owner: owner.id } });
            }
        }
        let sheet = self.sheets.get(self.class_codes.len()).ok_or("no SubMenu sheet after the class sheets")?;
        Ok(IconRef { sheet: sheet.clone(), frame, source: IconSource::General })
    }

    /// Icon shown for `s`: an AUTHORED assignment from `assigned` first, else the source icon.
    pub fn icon(&self, s: &SkillRow, assigned: &[(u16, u16)]) -> Result<IconRef, String> {
        if let Some(&(_, from)) = assigned.iter().find(|a| a.0 == s.id) {
            let f = self.by_id(from).ok_or(format!("assigned icon skill {from} not in {SKILLS_TXT}"))?;
            let mut icon = self.source_icon(f)?;
            icon.source = IconSource::Assigned { from };
            return Ok(icon);
        }
        self.source_icon(s)
    }

    /// English name of `s` (via skilldesc `str name`), else its internal name.
    pub fn display_name(&self, s: &SkillRow) -> String {
        self.desc.get(&s.skilldesc).and_then(|(_, k)| self.names.get(k)).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| s.name.clone())
    }
}

// ---------------------------------------------------------------- avatars and selection

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Avatar {
    Sorceress,
    Diablo,
}

impl Avatar {
    pub fn name(self) -> &'static str {
        match self {
            Avatar::Sorceress => "Sorceress",
            Avatar::Diablo => "Diablo",
        }
    }
    pub fn other(self) -> Self {
        match self {
            Avatar::Sorceress => Avatar::Diablo,
            Avatar::Diablo => Avatar::Sorceress,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SkillEntry {
    pub id: u16,
    /// Internal `skills.txt` name.
    pub internal: String,
    /// Display name (English string, else internal).
    pub name: String,
    pub icon: Result<IconRef, String>,
}

#[derive(Clone, Debug)]
pub struct AvatarSkills {
    pub avatar: Avatar,
    pub entries: Vec<SkillEntry>,
    pub selected: usize,
}

/// Sorceress: the active `sor` rows of skills.txt in table order (passives stay outside the
/// cycle: acceptance page).
pub fn sorceress(cat: &Catalogue) -> AvatarSkills {
    let entries = cat.skills.iter().filter(|s| s.charclass == "sor" && !s.passive).map(|s| SkillEntry { id: s.id, internal: s.name.clone(), name: cat.display_name(s), icon: cat.icon(s, &[]) }).collect();
    AvatarSkills { avatar: Avatar::Sorceress, entries, selected: 0 }
}

/// Diablo: `monstats.txt` row `diablo`, `Skill1..Skill8` in column order.
pub fn diablo(cat: &Catalogue, monstats: &Tsv) -> Result<AvatarSkills, String> {
    let row = monstats.rows.iter().find(|r| monstats.get(r, "Id").eq_ignore_ascii_case("diablo")).ok_or(format!("{MONSTATS_TXT}: no diablo row"))?;
    let mut entries = Vec::new();
    for n in 1..=8 {
        let name = monstats.get(row, &format!("Skill{n}"));
        if name.is_empty() {
            continue;
        }
        let Some(s) = cat.by_name(name) else {
            eprintln!("skills: WARNING diablo Skill{n} {name:?} not in {SKILLS_TXT}");
            continue;
        };
        entries.push(SkillEntry { id: s.id, internal: s.name.clone(), name: s.name.clone(), icon: cat.icon(s, &DIABLO_ASSIGNED) });
    }
    Ok(AvatarSkills { avatar: Avatar::Diablo, entries, selected: 0 })
}

#[derive(Clone, Debug, PartialEq)]
pub enum CastOutcome {
    Started,
    Withheld(String),
}

/// The actor side (diablo owns it): avatar switching and casts. skills owns input and
/// selection state and calls this; [`NoCasts`] stands in until the actor API lands.
pub trait AvatarCasts {
    /// Whether `skill` of `avatar` has a cast implementation.
    fn implemented(&self, avatar: Avatar, skill: u16) -> bool;
    /// `Some(missing item)` when `skill` of `avatar` does not cast (the greyed HUD slot and its line).
    fn withheld(&self, avatar: Avatar, skill: u16) -> Option<String> {
        (!self.implemented(avatar, skill)).then(|| "cast not implemented".to_string())
    }
    /// Cast `skill` from `origin` toward `target` (world, HD units).
    fn cast(&mut self, avatar: Avatar, skill: u16, origin: [f32; 3], target: [f32; 3]) -> CastOutcome;
    /// Make `to` the played actor. `Err` refuses: the current avatar and selection stay.
    fn switch(&mut self, to: Avatar) -> Result<(), String> {
        let _ = to;
        Ok(())
    }
}

/// Stub actor side: every switch accepted (state only), every cast withheld.
pub struct NoCasts;
impl AvatarCasts for NoCasts {
    fn implemented(&self, _: Avatar, _: u16) -> bool {
        false
    }
    fn cast(&mut self, _: Avatar, _: u16, _: [f32; 3], _: [f32; 3]) -> CastOutcome {
        CastOutcome::Withheld("cast not implemented".into())
    }
}

/// AUTHORED key semantics (keys bound by the viewer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Skill slot 1..=8 of the active avatar's list (game names "Skill 1".."Skill 8").
    Slot(u8),
    /// Previous / next skill (game names "Select Previous Skill" / "Select Next Skill").
    Prev,
    Next,
    ToggleAvatar,
}

pub struct SkillState {
    pub lists: Vec<AvatarSkills>,
    pub active: Avatar,
}

impl SkillState {
    pub fn load(read: Read) -> Result<Self, String> {
        let cat = Catalogue::load(read)?;
        let monstats = Tsv::parse(&read(MONSTATS_TXT).map_err(|e| format!("{MONSTATS_TXT}: {e}"))?);
        Ok(Self::new(sorceress(&cat), diablo(&cat, &monstats)?))
    }
    pub fn new(sorc: AvatarSkills, diab: AvatarSkills) -> Self {
        SkillState { lists: vec![sorc, diab], active: Avatar::Sorceress }
    }
    pub fn list(&self, a: Avatar) -> &AvatarSkills {
        self.lists.iter().find(|l| l.avatar == a).expect("both avatars listed")
    }
    fn list_mut(&mut self, a: Avatar) -> &mut AvatarSkills {
        self.lists.iter_mut().find(|l| l.avatar == a).expect("both avatars listed")
    }
    pub fn selected(&self) -> Option<&SkillEntry> {
        let l = self.list(self.active);
        l.entries.get(l.selected)
    }

    /// Console line for the current selection (and the WITHHELD notice when not castable).
    fn selection_lines(&self, casts: &dyn AvatarCasts) -> Vec<String> {
        let Some(e) = self.selected() else { return vec![format!("906 skill none ({} has no skills)", self.active.name())] };
        let icon = match &e.icon {
            Ok(i) => format!("icon {} frame {} [{}]", i.sheet_file(), i.frame, i.source.label()),
            Err(r) => format!("ICON UNRESOLVED ({r})"),
        };
        let mut v = vec![format!("906 skill {} ({}) selected for {}: {icon}", e.name, e.id, self.active.name())];
        if let Some(r) = casts.withheld(self.active, e.id) {
            v.push(format!("906 skill {} WITHHELD ({r})", e.name));
        }
        v
    }

    /// Apply one key; returns the console lines to print.
    pub fn key(&mut self, k: Key, casts: &mut dyn AvatarCasts) -> Vec<String> {
        match k {
            Key::ToggleAvatar => {
                let to = self.active.other();
                match casts.switch(to) {
                    Ok(()) => {
                        self.active = to;
                        let mut v = vec![format!("906 avatar {}", to.name())];
                        v.extend(self.selection_lines(casts));
                        v
                    }
                    Err(e) => vec![format!("906 avatar {} REFUSED ({e}); {} stays", to.name(), self.active.name())],
                }
            }
            Key::Slot(n) => {
                let a = self.active;
                let l = self.list_mut(a);
                let i = n.saturating_sub(1) as usize;
                if i >= l.entries.len() {
                    return vec![format!("906 skill slot F{n} empty ({} has {} skills)", a.name(), l.entries.len())];
                }
                l.selected = i;
                self.selection_lines(casts)
            }
            Key::Prev | Key::Next => {
                let a = self.active;
                let l = self.list_mut(a);
                let n = l.entries.len();
                if n == 0 {
                    return vec![];
                }
                l.selected = if k == Key::Next { (l.selected + 1) % n } else { (l.selected + n - 1) % n };
                self.selection_lines(casts)
            }
        }
    }

    /// Cast the selected skill of the active avatar (right mouse press on foot).
    pub fn cast(&mut self, casts: &mut dyn AvatarCasts, origin: [f32; 3], target: [f32; 3]) -> (CastOutcome, String) {
        let Some(e) = self.selected().cloned() else { return (CastOutcome::Withheld("no skill".into()), "906 cast: no skill selected".into()) };
        // The actor side is always asked: it may play the skill's clip even when it withholds the cast.
        let out = casts.cast(self.active, e.id, origin, target);
        let line = match &out {
            CastOutcome::Started => format!("906 cast {} ({}) by {} from {origin:?} to {target:?}", e.name, e.id, self.active.name()),
            CastOutcome::Withheld(r) => format!("906 skill {} WITHHELD ({r})", e.name),
        };
        (out, line)
    }

    /// The missing item of the selected skill, `None` when it casts (HUD slot greyed when `Some`).
    pub fn selected_withheld(&self, casts: &dyn AvatarCasts) -> Option<String> {
        self.selected().and_then(|e| casts.withheld(self.active, e.id))
    }

    /// One HUD text line (upper case is applied by the HUD font).
    pub fn hud_line(&self) -> String {
        let a = self.active.name();
        match self.selected() {
            Some(e) => {
                let icon = match &e.icon {
                    Ok(i) => format!("{} {} {}", i.sheet_file().trim_end_matches(".sprite"), i.frame, i.source.label()),
                    Err(_) => "ICON UNRESOLVED".into(),
                };
                format!("AVATAR {a} (V)  SKILL {} ({}) {}/{} (F1-F8 UP/DOWN)  {icon}  RMB CAST", e.name, e.id, self.list(self.active).selected + 1, self.list(self.active).entries.len())
            }
            None => format!("AVATAR {a} (V)  NO SKILLS"),
        }
    }
}

// ---------------------------------------------------------------- HUD placement

/// Skill button rectangle in output pixels `[x, y, size]`.
///
/// Source: `hudpanelhd.json` `HUDPanel` anchor and rect, the skill button child rect (layout
/// units), icon frame size from the sprite (130). Layout space height 2160: derived from
/// `_profilehd.json` `LeftSideCatcherRect` / `RightSideCatcherRect` (full-height side click
/// catchers, height 2160); scale = output height / 2160.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonPlacement {
    pub anchor: [f32; 2],
    /// HUDPanel rect origin + skill button rect origin (layout units).
    pub offset: [f32; 2],
    pub layout_height: f32,
}

impl ButtonPlacement {
    pub fn load(read: Read) -> Result<Self, String> {
        let hud = jsonc(&utf8(read, HUDPANEL_HD)?)?;
        let profile = jsonc(&utf8(read, PROFILE_HD)?)?;
        Self::from_layout(&hud, &profile)
    }
    pub fn from_layout(hud: &serde_json::Value, profile: &serde_json::Value) -> Result<Self, String> {
        Self::from_named_layout(hud, profile, "RightSkillButton")
    }

    pub fn load_left(read: Read) -> Result<Self, String> {
        let hud = jsonc(&utf8(read, HUDPANEL_HD)?)?;
        let profile = jsonc(&utf8(read, PROFILE_HD)?)?;
        Self::from_named_layout(&hud, &profile, "LeftSkillButton")
    }

    fn from_named_layout(hud: &serde_json::Value, profile: &serde_json::Value, button: &str) -> Result<Self, String> {
        let f = &hud["fields"];
        let anchor = [f["anchor"]["x"].as_f64().unwrap_or(0.) as f32, f["anchor"]["y"].as_f64().unwrap_or(0.) as f32];
        let prect = [f["rect"]["x"].as_f64().unwrap_or(0.) as f32, f["rect"]["y"].as_f64().unwrap_or(0.) as f32];
        let btn = hud["children"].as_array().and_then(|c| c.iter().find(|w| w["name"] == button)).ok_or_else(|| format!("{HUDPANEL_HD}: no {button}"))?;
        let brect = [btn["fields"]["rect"]["x"].as_f64().unwrap_or(0.) as f32, btn["fields"]["rect"]["y"].as_f64().unwrap_or(0.) as f32];
        let lh = ["LeftSideCatcherRect", "RightSideCatcherRect"].iter().filter_map(|k| profile[k]["height"].as_f64()).fold(0f64, f64::max);
        if lh <= 0. {
            return Err(format!("{PROFILE_HD}: no side catcher height for the layout space"));
        }
        Ok(ButtonPlacement { anchor, offset: [prect[0] + brect[0], prect[1] + brect[1]], layout_height: lh as f32 })
    }
    /// `[x, y, size]` in output pixels for an output of `w x h` and an icon frame of `frame_px` layout units.
    pub fn rect(&self, w: u32, h: u32, frame_px: u32) -> [f32; 3] {
        let s = h as f32 / self.layout_height;
        [self.anchor[0] * w as f32 + self.offset[0] * s, self.anchor[1] * h as f32 + self.offset[1] * s, frame_px as f32 * s]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKILLS: &str = "skill\t*Id\tcharclass\tskilldesc\tpassive\n\
        Attack\t0\t\tattack\t\n\
        Fire Bolt\t36\tsor\tfire bolt\t\n\
        Warmth\t37\tsor\twarmth\t1\n\
        Fire Ball\t47\tsor\tfire ball\t\n\
        Fire Wall\t51\tsor\tfire wall\t\n\
        Firestorm\t225\tdru\tfirestorm\t\n\
        Ring of Fire\t394\twar\tring of fire\t\n\
        DiabLight\t193\t\t\t\n\
        DiabFire\t195\t\t\t\n\
        DiabWall\t197\t\tfirestorm\t\n\
        PrimeFirewall\t188\t\t\t\n\
        Tainted Fire Bolt\t421\t\tfire bolt\t\n";
    const DESC: &str = "skilldesc\tSkillPage\tIconCel\tstr name\n\
        attack\t0\t2\tskillname0\n\
        fire bolt\t1\t0\tskillname36\n\
        warmth\t1\t2\tskillname37\n\
        fire ball\t1\t22\tskillname47\n\
        fire wall\t1\t30\tskillname51\n\
        firestorm\t1\t32\tskillname225\n\
        ring of fire\t1\t42\tskillname394\n";
    const CLASSES: &str = "Player Class\tCode\nAmazon\tama\nSorceress\tsor\nNecromancer\tnec\nPaladin\tpal\nBarbarian\tbar\nExpansion\t\nDruid\tdru\nAssassin\tass\nWarlock\twar\n";
    const PROFILE: &str = r#"{ // comment
        "SkillIconFilenames": [ "Spells/amazon/AmSkillicon", "Spells/Sorceress/SoSkillicon", "Spells/Necromancer/NeSkillicon",
            "Spells/paladin/PaSkillicon", "Spells/Barbarian/BaSkillicon", "Spells/Druid/DrSkillicon", "Spells/Assassin/AsSkillicon",
            "Spells/Warlock/WaSkillicon", "Spells/SubMenu/Skillicon" ],
        "LeftSideCatcherRect": { "x": 0, "y": 0, "width": 954, "height": 2160 },
    }"#;
    const MONSTATS: &str = "Id\t*hcIdx\tSkill1\tSkill2\tSkill3\tSkill4\tSkill5\tSkill6\tSkill7\tSkill8\n\
        zombie\t1\t\t\t\t\t\t\t\t\n\
        diablo\t243\tDiabLight\tDiabFire\tDiabWall\tPrimeFirewall\t\t\t\t\n";

    fn cat() -> Catalogue {
        cat_named(&[("skillname47", "Fire Ball")])
    }

    fn cat_named(names: &[(&str, &str)]) -> Catalogue {
        let sheets = jsonc(PROFILE).unwrap()["SkillIconFilenames"].as_array().unwrap().iter().map(|v| layout_sprite_path(v.as_str().unwrap())).collect();
        let names = names.iter().map(|&(k, v)| (k.to_string(), v.to_string())).collect();
        Catalogue::from_tables(&Tsv::parse(SKILLS.as_bytes()), &Tsv::parse(DESC.as_bytes()), &Tsv::parse(CLASSES.as_bytes()), sheets, names).unwrap()
    }

    #[test]
    fn jsonc_strips_comments_and_trailing_commas() {
        let v = jsonc("{ \"a\": [1, 2, ], // x\n \"b\": \"//not a comment\", /* c */ }").unwrap();
        assert_eq!(v["a"].as_array().unwrap().len(), 2);
        assert_eq!(v["b"], "//not a comment");
    }

    #[test]
    fn class_skill_icon_is_class_sheet_and_iconcel() {
        let c = cat();
        let i = c.source_icon(c.by_id(47).unwrap()).unwrap();
        assert_eq!((i.sheet.as_str(), i.frame, i.source), ("data/hd/global/ui/spells/sorceress/soskillicon.sprite", 22, IconSource::Source));
        assert_eq!(c.display_name(c.by_id(47).unwrap()), "Fire Ball");
    }

    #[test]
    fn classless_skill_uses_its_localized_name() {
        let c = cat_named(&[("skillname225", "Firestorm")]);
        assert_eq!(c.display_name(c.by_id(197).unwrap()), "Firestorm");
    }

    #[test]
    fn display_name_falls_back_to_internal_name() {
        let c = cat_named(&[("skillname225", "")]);
        for (id, internal) in [(193, "DiabLight"), (421, "Tainted Fire Bolt"), (197, "DiabWall")] {
            assert_eq!(c.display_name(c.by_id(id).unwrap()), internal);
        }
    }

    #[test]
    fn classless_skill_borrows_owner_class_sheet_host_rule() {
        let c = cat();
        let i = c.source_icon(c.by_id(421).unwrap()).unwrap();
        assert_eq!((i.sheet_file(), i.frame, &i.source), ("soskillicon.sprite", 0, &IconSource::Borrowed { owner: 36 }));
        let g = c.source_icon(c.by_id(0).unwrap()).unwrap();
        assert_eq!((g.sheet.as_str(), g.frame, g.source), ("data/hd/global/ui/spells/submenu/skillicon.sprite", 2, IconSource::General));
        assert!(c.source_icon(c.by_id(193).unwrap()).is_err());
    }

    #[test]
    fn sorceress_list_skips_passives_in_table_order() {
        let s = sorceress(&cat());
        assert_eq!(s.entries.iter().map(|e| e.id).collect::<Vec<_>>(), vec![36, 47, 51]);
    }

    #[test]
    fn diablo_list_and_assigned_icons() {
        let d = diablo(&cat(), &Tsv::parse(MONSTATS.as_bytes())).unwrap();
        assert_eq!(d.entries.iter().map(|e| e.id).collect::<Vec<_>>(), vec![193, 195, 197, 188]);
        assert!(d.entries[0].icon.is_err(), "DiabLight: no source, no assignment");
        let f = d.entries[1].icon.as_ref().unwrap();
        assert_eq!((f.sheet_file(), f.frame, &f.source), ("waskillicon.sprite", 42, &IconSource::Assigned { from: 394 }));
        let w = d.entries[2].icon.as_ref().unwrap();
        assert_eq!((w.sheet_file(), w.frame), ("drskillicon.sprite", 32));
        let p = d.entries[3].icon.as_ref().unwrap();
        assert_eq!((p.sheet_file(), p.frame), ("soskillicon.sprite", 30));
    }

    #[test]
    fn keys_select_per_avatar_and_toggle() {
        let c = cat();
        let mut st = SkillState::new(sorceress(&c), diablo(&c, &Tsv::parse(MONSTATS.as_bytes())).unwrap());
        let mut casts = NoCasts;
        let l = st.key(Key::Slot(2), &mut casts);
        assert_eq!(st.selected().unwrap().id, 47);
        assert!(l.iter().any(|x| x == "906 skill Fire Ball WITHHELD (cast not implemented)"), "{l:?}");
        st.key(Key::Prev, &mut casts);
        st.key(Key::Prev, &mut casts);
        assert_eq!(st.selected().unwrap().id, 51, "Prev wraps");
        let l = st.key(Key::ToggleAvatar, &mut casts);
        assert_eq!(l[0], "906 avatar Diablo");
        assert_eq!(st.selected().unwrap().id, 193);
        st.key(Key::Next, &mut casts);
        assert_eq!(st.selected().unwrap().id, 195);
        assert!(st.key(Key::Slot(8), &mut casts)[0].contains("empty"));
        st.key(Key::ToggleAvatar, &mut casts);
        assert_eq!(st.selected().unwrap().id, 51, "Sorceress keeps her selection");
        let (o, line) = st.cast(&mut casts, [0.; 3], [1., 0., 0.]);
        assert_eq!(o, CastOutcome::Withheld("cast not implemented".into()));
        assert_eq!(line, "906 skill Fire Wall WITHHELD (cast not implemented)");
    }

    #[test]
    fn withheld_slot_names_its_missing_item() {
        struct Named;
        impl AvatarCasts for Named {
            fn implemented(&self, _: Avatar, skill: u16) -> bool {
                skill == 36
            }
            fn withheld(&self, _: Avatar, skill: u16) -> Option<String> {
                (skill != 36).then(|| format!("item {skill}"))
            }
            fn cast(&mut self, _: Avatar, _: u16, _: [f32; 3], _: [f32; 3]) -> CastOutcome {
                CastOutcome::Started
            }
        }
        let c = cat();
        let mut st = SkillState::new(sorceress(&c), diablo(&c, &Tsv::parse(MONSTATS.as_bytes())).unwrap());
        assert_eq!(st.selected_withheld(&Named), None, "Fire Bolt casts");
        let l = st.key(Key::Slot(2), &mut Named);
        assert!(l.iter().any(|x| x == "906 skill Fire Ball WITHHELD (item 47)"), "{l:?}");
        assert_eq!(st.selected_withheld(&Named).as_deref(), Some("item 47"));
        assert_eq!(st.selected_withheld(&NoCasts).as_deref(), Some("cast not implemented"));
    }

    #[test]
    fn refused_switch_keeps_avatar() {
        struct Refuse;
        impl AvatarCasts for Refuse {
            fn implemented(&self, _: Avatar, _: u16) -> bool {
                true
            }
            fn cast(&mut self, _: Avatar, _: u16, _: [f32; 3], _: [f32; 3]) -> CastOutcome {
                CastOutcome::Started
            }
            fn switch(&mut self, _: Avatar) -> Result<(), String> {
                Err("in flight".into())
            }
        }
        let c = cat();
        let mut st = SkillState::new(sorceress(&c), diablo(&c, &Tsv::parse(MONSTATS.as_bytes())).unwrap());
        assert!(st.key(Key::ToggleAvatar, &mut Refuse)[0].contains("REFUSED"));
        assert_eq!(st.active, Avatar::Sorceress);
        assert_eq!(st.cast(&mut Refuse, [0.; 3], [0.; 3]).0, CastOutcome::Started);
    }

    #[test]
    fn right_button_placement_from_layout() {
        let hud = jsonc(r#"{ "fields": { "anchor": { "x": 0.5, "y": 1 }, "rect": { "x": -1454, "y": -412, "width": 2952, "height": 764 }, },
            "children": [ { "name": "LeftSkillButton", "fields": { "rect": { "x": 1257, "y": 271 } } },
                          { "name": "RightSkillButton", "fields": { "rect": { "x": 1528, "y": 271 }, } } ] }"#)
        .unwrap();
        let p = ButtonPlacement::from_layout(&hud, &jsonc(PROFILE).unwrap()).unwrap();
        assert_eq!(p.rect(1920, 1080, 130), [997., 1009.5, 65.]);
        assert_eq!(p.rect(3840, 2160, 130), [1994., 2019., 130.]);
    }

    /// Installed tables on the game files (`D2R_GAME_FILES`).
    #[test]
    fn installed_tables() {
        let game = d2r_assets::gamefiles::require();
        let read = |rel: &str| game.read(rel).map_err(|e| e.0);
        let st = SkillState::load(&read).unwrap();
        let s = st.list(Avatar::Sorceress);
        assert_eq!(s.entries.len(), 26);
        let fb = s.entries.iter().find(|e| e.id == 47).unwrap();
        assert_eq!(fb.name, "Fire Ball");
        let i = fb.icon.as_ref().unwrap();
        assert_eq!((i.sheet.as_str(), i.frame), ("data/hd/global/ui/spells/sorceress/soskillicon.sprite", 22));
        let d = st.list(Avatar::Diablo);
        assert_eq!(d.entries.iter().map(|e| e.id).collect::<Vec<_>>(), vec![193, 194, 195, 197, 198, 188, 199]);
        let by = |id: u16| d.entries.iter().find(|e| e.id == id).unwrap().icon.clone();
        assert_eq!(by(195).unwrap().frame, 42);
        assert_eq!(by(195).unwrap().sheet_file(), "waskillicon.sprite");
        assert_eq!((by(197).unwrap().sheet_file(), by(197).unwrap().frame), ("drskillicon.sprite", 32));
        assert_eq!((by(188).unwrap().sheet_file(), by(188).unwrap().frame), ("soskillicon.sprite", 30));
        for id in [193, 194, 198, 199] {
            assert!(by(id).is_err(), "{id} has no source or assigned icon");
        }
        let p = ButtonPlacement::load(&read).unwrap();
        assert_eq!(p.rect(1920, 1080, 130), [997., 1009.5, 65.]);
        for l in &st.lists {
            for e in &l.entries {
                if let Ok(i) = &e.icon {
                    assert!(game.contains(&i.sheet), "{} sheet {}", e.id, i.sheet);
                }
            }
        }
    }

    #[test]
    fn game_tsv_share_shares_equal_tables_inside_scope() {
        let _scope = TsvScope::enter();
        let a = Tsv::parse(b"ColA\tColB\n1\talpha\n2\tbeta\n");
        let b = Tsv::parse(b"ColA\tColB\n1\talpha\n2\tbeta\n");
        let c = Tsv::parse(b"ColA\tColB\n1\tgamma\n");
        let latin1 = Tsv::parse(b"ColA\tColB\n1\tcaf\xe9\n");
        assert!(Tsv::ptr_eq(&a, &b), "equal bytes share one Arc inside TsvScope");
        assert!(!Tsv::ptr_eq(&a, &c));
        assert_eq!(a.get(&a.rows[1], "ColB"), "beta");
        assert_eq!(latin1.get(&latin1.rows[0], "ColB"), "caf\u{00e9}");
    }
}
