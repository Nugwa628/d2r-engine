//! Data-driven reference panel: a read-only browser over a tab-separated reference table (categories, entries with coloured detail lines, "see also" links).
//!
//! - **Table.** [`RefTable::parse`] reads the text table (`V`, `C`, `E`, `L`, `K` lines, see [`TABLE_FORMAT`]); it is built once, off the UI thread by the host, and shared as an `Arc`.
//! - **Search.** [`RefTable::search`] is a case-insensitive word search over the entries' search text, ranked name-prefix, then name, then the rest, optionally inside one category.
//! - **State.** [`RefPanelState`] holds the category, query, ranked results (a [`VirtualSearchList`], so a 90 000 entry table draws only the rows in view), the selected entry's wrapped detail lines, its scroll and the Back trail.
//! - **Draw.** [`RefPanelState::draw`] lays out, takes pointer input and paints; [`RefPanelState::snapshot`] gives the same view as plain data for another renderer.
use crate::assets::{Face, UiMode};
use crate::draw::Rect;
use crate::mod_panel::{ellipsized, paint_button_chrome, paint_close_chrome, paint_window_chrome, PanelScale, PanelTheme, CLASSIC_CLOSE_SHEET, CLASSIC_MAX_H, CLASSIC_MAX_W};
use crate::search_list::{Key, ListGeometry, SearchBox, VirtualSearchList};
use crate::text::{HAlign, Style, VAlign};
use crate::ui::{Frames, Input, Look, Ui};
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

/// The table format number of the `V` line.
pub const TABLE_FORMAT: u32 = 1;
/// Longest Back trail; the oldest visit is dropped when full.
pub const HISTORY_DEPTH: usize = 16;
/// Detail lines one wheel notch scrolls.
pub const WHEEL_LINES: i32 = 3;
/// Characters of the search box.
pub const QUERY_MAX_CHARS: usize = 64;
/// Label of the "every category" choice until [`RefPanelState::set_all_label`] changes it.
pub const DEFAULT_ALL_LABEL: &str = "All";
/// Most wrapped lines one entry shows; a longer entry ends in a truncation notice.
pub const MAX_DETAIL_LINES: usize = 1024;
/// The line that ends a truncated entry.
pub const TRUNCATION_NOTICE: &str = "[Entry truncated: display limit reached]";
/// Default category tab count used by [`RefPanelLayout::new`] and [`RefPanelLayout::new_in_mode`].
pub const DEFAULT_CATEGORY_SLOTS: usize = 11;
/// Wrapped entries the panel keeps by (entry, wrap width).
const WRAP_CACHE_ENTRIES: usize = 16;
/// Bytes counted for an entry, a line or a link beyond its text.
const ITEM_OVERHEAD: usize = 64;
/// First characters of a colour code in text: `ÿc` (as in the game's strings) or `§c`, then the code character.
const COLOUR_LEADS: [char; 2] = ['\u{ff}', '\u{a7}'];
const MATCH_LEAD: usize = 2;
const SEE_ALSO_HEADER: &str = "See also";
const DEFAULT_HINT: &str = "Click Search to type  |  Wheel or PgUp/PgDn to scroll  |  Esc to close";
const STASH_LEFT_ARROW: &str = "PANEL\\Stash\\Stash_LeftArrow";
const STASH_RIGHT_ARROW: &str = "PANEL\\Stash\\Stash_RightArrow";
const STASH_ARROW_FRAMES: Frames = Frames { normal: 0, hovered: 1, pressed: 2, disabled: 3 };
const SELECTED_ROW_COLOR: [f32; 4] = [1., 215. / 255., 80. / 255., 1.];
const PANE_FILL: [f32; 4] = [0., 0., 0., 0.55];
const PANE_BORDER: [f32; 4] = [90. / 255., 78. / 255., 48. / 255., 1.];

// Colours

/// A text colour, by the game's colour code characters `0`..`9`, `:` and `;`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RefColour {
    #[default]
    White,
    Red,
    Green,
    Blue,
    Gold,
    Grey,
    Black,
    Tan,
    Orange,
    Yellow,
    DarkGreen,
    Purple,
}

impl RefColour {
    const NAMES: [(&'static str, RefColour); 13] = [
        ("white", RefColour::White),
        ("red", RefColour::Red),
        ("green", RefColour::Green),
        ("blue", RefColour::Blue),
        ("gold", RefColour::Gold),
        ("grey", RefColour::Grey),
        ("gray", RefColour::Grey),
        ("black", RefColour::Black),
        ("tan", RefColour::Tan),
        ("orange", RefColour::Orange),
        ("yellow", RefColour::Yellow),
        ("darkgreen", RefColour::DarkGreen),
        ("purple", RefColour::Purple),
    ];

    /// A colour by its table name (ASCII case-insensitive).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::NAMES.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|&(_, c)| c)
    }

    /// A colour by its code character: `0` white, `1` red, `2` green, `3` blue, `4` gold, `5` grey, `6` black, `7` tan, `8` orange, `9` yellow, `:` dark green, `;` purple.
    pub fn from_code(c: char) -> Option<Self> {
        Some(match c {
            '0' => Self::White,
            '1' => Self::Red,
            '2' => Self::Green,
            '3' => Self::Blue,
            '4' => Self::Gold,
            '5' => Self::Grey,
            '6' => Self::Black,
            '7' => Self::Tan,
            '8' => Self::Orange,
            '9' => Self::Yellow,
            ':' => Self::DarkGreen,
            ';' => Self::Purple,
            _ => return None,
        })
    }

    pub fn code(self) -> char {
        match self {
            Self::White => '0',
            Self::Red => '1',
            Self::Green => '2',
            Self::Blue => '3',
            Self::Gold => '4',
            Self::Grey => '5',
            Self::Black => '6',
            Self::Tan => '7',
            Self::Orange => '8',
            Self::Yellow => '9',
            Self::DarkGreen => ':',
            Self::Purple => ';',
        }
    }

    pub fn rgba(self) -> [f32; 4] {
        let [r, g, b] = match self {
            Self::White => [240, 240, 240],
            Self::Red => [252, 70, 70],
            Self::Green => [0, 252, 0],
            Self::Blue => [110, 110, 255],
            Self::Gold => [199, 179, 119],
            Self::Grey => [148, 148, 148],
            Self::Black => [0x30, 0x30, 0x30],
            Self::Tan => [204, 195, 176],
            Self::Orange => [255, 168, 0],
            Self::Yellow => [255, 255, 100],
            Self::DarkGreen => [0x00, 0x90, 0x00],
            Self::Purple => [192, 128, 242],
        };
        [r as f32 / 255., g as f32 / 255., b as f32 / 255., 1.]
    }
}

/// A run of text in one colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefSpan {
    pub text: String,
    pub colour: RefColour,
}

/// `text` cut at its colour codes (`ÿc4`, `§c4`) into borrowed runs; `base` colours the text before the first code. A lead without a known code stays literal text.
fn colour_runs(text: &str, base: RefColour) -> Vec<(&str, RefColour)> {
    let mut runs = Vec::new();
    let (mut start, mut colour) = (0usize, base);
    let mut it = text.char_indices();
    while let Some((i, ch)) = it.next() {
        if !COLOUR_LEADS.contains(&ch) {
            continue;
        }
        let mut ahead = it.clone();
        if ahead.next().map(|(_, c)| c) != Some('c') {
            continue;
        }
        let Some((ci, code)) = ahead.next() else { continue };
        let Some(next) = RefColour::from_code(code) else { continue };
        if start < i {
            runs.push((&text[start..i], colour));
        }
        colour = next;
        start = ci + code.len_utf8();
        it = ahead;
    }
    if start < text.len() || runs.is_empty() {
        runs.push((&text[start..], colour));
    }
    runs
}

/// Splits `text` at its colour codes (`ÿc4`, `§c4`); `base` colours the text before the first code. A lead without a known code stays literal text.
pub fn colour_spans(text: &str, base: RefColour) -> Vec<RefSpan> {
    colour_runs(text, base).into_iter().map(|(t, colour)| RefSpan { text: t.to_owned(), colour }).collect()
}

// Table

/// One display line of an entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefLine {
    pub colour: RefColour,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefCategory {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefEntry {
    /// Index into [`RefTable::categories`].
    pub category: u32,
    pub name: String,
    pub subtitle: String,
    search: String,
    folded: String,
    pub lines: Vec<RefLine>,
    /// Names of the entries the "see also" links point to, in table order.
    pub links: Vec<String>,
}

impl RefEntry {
    /// The lower-case text the search looks in.
    pub fn search_text(&self) -> &str {
        &self.search
    }
}

/// What the parser skipped; the table is still usable.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableDiagnostics {
    pub unknown_kinds: u32,
    /// Lines skipped for a wrong field count, a `L` or `K` without an entry, an undeclared category and the like.
    pub bad_lines: u32,
    /// `L` lines whose colour was unknown (kept as white).
    pub unknown_colours: u32,
    /// `L` and `K` lines dropped for passing a per-entry limit ([`ParseLimits`]).
    pub limited_lines: u32,
    /// Why parsing stopped early at a table-wide limit ([`ParseLimits`]); the table holds what was read before.
    pub truncated: Option<String>,
    /// The first skipped line or unknown colour, as `line n: reason`.
    pub problem: Option<String>,
}

impl TableDiagnostics {
    fn note(&mut self, line_no: u32, reason: &str) {
        if self.problem.is_none() {
            self.problem = Some(format!("line {line_no}: {reason}"));
        }
    }
    fn bad(&mut self, line_no: u32, reason: &str) {
        self.bad_lines += 1;
        self.note(line_no, reason);
    }
    fn limited(&mut self, line_no: u32, reason: &str) {
        self.limited_lines += 1;
        self.note(line_no, reason);
    }
    fn stop(&mut self, line_no: u32, reason: &str) {
        self.truncated = Some(format!("line {line_no}: {reason}"));
        self.note(line_no, reason);
    }
}

/// The caps [`RefTable::parse_with`] keeps a table inside, so no input makes the parse allocate without bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParseLimits {
    pub max_categories: usize,
    pub max_entries: usize,
    /// Bytes of one entry's name, subtitle, search text, lines and links together.
    pub max_entry_bytes: usize,
    pub max_entry_lines: usize,
    pub max_entry_links: usize,
    /// Bytes the whole parsed table may hold (every retained string, with copies the lookups keep).
    pub max_total_bytes: usize,
}

impl Default for ParseLimits {
    fn default() -> Self {
        ParseLimits {
            max_categories: 512,
            max_entries: 200_000,
            max_entry_bytes: 128 * 1024,
            max_entry_lines: 1024,
            max_entry_links: 512,
            max_total_bytes: 48 * 1024 * 1024,
        }
    }
}

/// Why a table is unusable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TableError {
    NoFormatLine,
    UnknownFormat(String),
    NoCategories,
    NoEntries,
}

impl fmt::Display for TableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFormatLine => write!(f, "no format line"),
            Self::UnknownFormat(v) => write!(f, "unknown table format {v}"),
            Self::NoCategories => write!(f, "no categories"),
            Self::NoEntries => write!(f, "no entries"),
        }
    }
}

impl std::error::Error for TableError {}

/// A typed query: its lower-case words and the words joined by one space (for "name starts with").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RefQuery {
    pub words: Vec<String>,
    pub joined: String,
}

impl RefQuery {
    pub fn parse(q: &str) -> Self {
        let words: Vec<String> = q.split([' ', '\t']).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
        let joined = words.join(" ");
        RefQuery { words, joined }
    }
    /// Every word occurs in `text` (an empty query matches everything).
    pub fn has_all(&self, text: &str) -> bool {
        self.words.iter().all(|w| text.contains(w.as_str()))
    }
    /// Some word occurs in `text` (false for an empty query).
    pub fn has_any(&self, text: &str) -> bool {
        self.words.iter().any(|w| text.contains(w.as_str()))
    }
}

/// A parsed reference table with its lookups.
#[derive(Clone, Debug, Default)]
pub struct RefTable {
    pub categories: Vec<RefCategory>,
    pub entries: Vec<RefEntry>,
    pub diagnostics: TableDiagnostics,
    /// Bytes the parse counted against [`ParseLimits::max_total_bytes`]: what the table retains, for a host budgeting several tables.
    pub retained_bytes: usize,
    category_entries: Vec<Vec<u32>>,
    by_name: HashMap<String, u32>,
    by_folded: HashMap<String, u32>,
}

/// Up to six tab-separated fields of a line and the true field count.
fn fields(line: &str) -> ([&str; 6], usize) {
    let mut out = [""; 6];
    let mut n = 0;
    for part in line.split('\t') {
        if n < out.len() {
            out[n] = part;
        }
        n += 1;
    }
    (out, n)
}

impl RefTable {
    /// Parses the table text (UTF-8, LF; CRLF and a byte order mark are tolerated, blank lines ignored):
    ///
    /// ```text
    /// V <format>                                   first line
    /// C <category id> <label>                      one per category, before its entries
    /// E <category id> <name> <subtitle> <search>   starts an entry (search text lower case)
    /// L <colour> <text>                            a display line of the entry above; empty text is a blank line
    /// K <target name>                              a "see also" link of the entry above
    /// ```
    ///
    /// A bad line is skipped and counted in [`RefTable::diagnostics`]; the table is unusable without the format line, a category or an entry.
    /// Keeps to [`ParseLimits::default`] (past-cap lines dropped or the parse stopped, reported in the diagnostics).
    pub fn parse(text: &str) -> Result<Self, TableError> {
        Self::parse_with(text, &ParseLimits::default())
    }

    /// [`RefTable::parse`] with explicit [`ParseLimits`].
    pub fn parse_with(text: &str, limits: &ParseLimits) -> Result<Self, TableError> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut t = RefTable::default();
        let mut cat_ids: HashMap<String, u32> = HashMap::new();
        let mut header = false;
        let mut current: Option<usize> = None;
        let (mut total_bytes, mut entry_bytes) = (0usize, 0usize);
        let mut line_no = 0u32;
        for raw in text.split('\n') {
            line_no += 1;
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            if line.is_empty() {
                continue;
            }
            let (f, n) = fields(line);
            let kind = f[0];
            if !header {
                if kind != "V" || n != 2 {
                    return Err(TableError::NoFormatLine);
                }
                if f[1].parse::<u32>().ok() != Some(TABLE_FORMAT) {
                    return Err(TableError::UnknownFormat(f[1].to_owned()));
                }
                header = true;
                continue;
            }
            match kind {
                "C" => {
                    if n != 3 || f[1].is_empty() {
                        t.diagnostics.bad(line_no, "C needs an id and a label");
                    } else if cat_ids.contains_key(f[1]) {
                        t.diagnostics.bad(line_no, "category declared twice");
                    } else if t.categories.len() >= limits.max_categories {
                        t.diagnostics.limited(line_no, "too many categories");
                    } else if total_bytes + f[1].len() + f[2].len() + ITEM_OVERHEAD > limits.max_total_bytes {
                        t.diagnostics.stop(line_no, "table size limit reached");
                        break;
                    } else {
                        total_bytes += f[1].len() + f[2].len() + ITEM_OVERHEAD;
                        cat_ids.insert(f[1].to_owned(), t.categories.len() as u32);
                        t.categories.push(RefCategory { id: f[1].to_owned(), label: f[2].to_owned() });
                        t.category_entries.push(Vec::new());
                    }
                }
                "E" => {
                    current = None;
                    if n != 5 || f[2].is_empty() {
                        t.diagnostics.bad(line_no, "E needs a category, a name, a subtitle and a search text");
                        continue;
                    }
                    let Some(&category) = cat_ids.get(f[1]) else {
                        t.diagnostics.bad(line_no, "E with an undeclared category");
                        continue;
                    };
                    if t.entries.len() >= limits.max_entries {
                        t.diagnostics.stop(line_no, "entry count limit reached");
                        break;
                    }
                    let fixed = f[2].len() + f[3].len() + f[4].len();
                    if fixed > limits.max_entry_bytes {
                        t.diagnostics.limited(line_no, "E is larger than the entry size limit");
                        continue;
                    }
                    let cost = 4 * f[2].len() + f[3].len() + f[4].len() + ITEM_OVERHEAD;
                    if total_bytes + cost > limits.max_total_bytes {
                        t.diagnostics.stop(line_no, "table size limit reached");
                        break;
                    }
                    total_bytes += cost;
                    entry_bytes = fixed;
                    let id = t.entries.len() as u32;
                    let folded = f[2].to_lowercase();
                    t.by_name.entry(f[2].to_owned()).or_insert(id);
                    t.by_folded.entry(folded.clone()).or_insert(id);
                    t.category_entries[category as usize].push(id);
                    t.entries.push(RefEntry {
                        category,
                        name: f[2].to_owned(),
                        subtitle: f[3].to_owned(),
                        search: f[4].to_lowercase(),
                        folded,
                        lines: Vec::new(),
                        links: Vec::new(),
                    });
                    current = Some(id as usize);
                }
                "L" => match (n, current) {
                    (3, Some(e)) if t.entries[e].lines.len() >= limits.max_entry_lines || entry_bytes + f[2].len() > limits.max_entry_bytes => {
                        t.diagnostics.limited(line_no, "entry line limit reached");
                    }
                    (3, Some(_)) if total_bytes + f[2].len() + ITEM_OVERHEAD > limits.max_total_bytes => {
                        t.diagnostics.stop(line_no, "table size limit reached");
                        break;
                    }
                    (3, Some(e)) => {
                        total_bytes += f[2].len() + ITEM_OVERHEAD;
                        entry_bytes += f[2].len();
                        let colour = RefColour::from_name(f[1]).unwrap_or_else(|| {
                            t.diagnostics.unknown_colours += 1;
                            t.diagnostics.note(line_no, "unknown colour");
                            RefColour::White
                        });
                        t.entries[e].lines.push(RefLine { colour, text: f[2].to_owned() });
                    }
                    (3, None) => t.diagnostics.bad(line_no, "L without an entry"),
                    _ => t.diagnostics.bad(line_no, "L needs a colour and a text"),
                },
                "K" => match (n, current) {
                    (2, Some(e)) if !f[1].is_empty() && (t.entries[e].links.len() >= limits.max_entry_links || entry_bytes + f[1].len() > limits.max_entry_bytes) => {
                        t.diagnostics.limited(line_no, "entry link limit reached");
                    }
                    (2, Some(_)) if !f[1].is_empty() && total_bytes + f[1].len() + ITEM_OVERHEAD > limits.max_total_bytes => {
                        t.diagnostics.stop(line_no, "table size limit reached");
                        break;
                    }
                    (2, Some(e)) if !f[1].is_empty() => {
                        total_bytes += f[1].len() + ITEM_OVERHEAD;
                        entry_bytes += f[1].len();
                        t.entries[e].links.push(f[1].to_owned());
                    }
                    (2, None) => t.diagnostics.bad(line_no, "K without an entry"),
                    _ => t.diagnostics.bad(line_no, "K needs a target name"),
                },
                "V" => t.diagnostics.bad(line_no, "a second V line"),
                _ => {
                    t.diagnostics.unknown_kinds += 1;
                    t.diagnostics.note(line_no, "unknown line kind");
                }
            }
        }
        t.retained_bytes = total_bytes;
        if !header {
            Err(TableError::NoFormatLine)
        } else if t.categories.is_empty() {
            Err(TableError::NoCategories)
        } else if t.entries.is_empty() {
            Err(TableError::NoEntries)
        } else {
            Ok(t)
        }
    }

    pub fn entry(&self, index: u32) -> Option<&RefEntry> {
        self.entries.get(index as usize)
    }

    pub fn category_index(&self, id: &str) -> Option<usize> {
        self.categories.iter().position(|c| c.id == id)
    }

    /// Entries of one category, in table order.
    pub fn category_entries(&self, category: usize) -> &[u32] {
        self.category_entries.get(category).map_or(&[], Vec::as_slice)
    }

    /// The entry a link target names: the first exact name match, else the first case-insensitive one.
    pub fn find_entry(&self, name: &str) -> Option<u32> {
        self.by_name.get(name).or_else(|| self.by_folded.get(&name.to_lowercase())).copied()
    }

    /// The entries matching `query` (every word in the entry's search text), inside `category` or everywhere, ranked: names starting with the
    /// query, then names holding every word, then the rest, each in table order. An empty query lists the whole category in table order.
    pub fn search(&self, query: &str, category: Option<usize>) -> Vec<u32> {
        let q = RefQuery::parse(query);
        match category {
            Some(c) => self.rank(self.category_entries(c).iter().copied(), &q),
            None => self.rank(0..self.entries.len() as u32, &q),
        }
    }

    fn rank(&self, ids: impl Iterator<Item = u32>, q: &RefQuery) -> Vec<u32> {
        if q.words.is_empty() {
            return ids.collect();
        }
        let (mut starts, mut in_name, mut rest) = (Vec::new(), Vec::new(), Vec::new());
        for id in ids {
            let e = &self.entries[id as usize];
            if !q.has_all(&e.search) {
                continue;
            }
            if e.folded.starts_with(&q.joined) {
                starts.push(id);
            } else if q.has_all(&e.folded) {
                in_name.push(id);
            } else {
                rest.push(id);
            }
        }
        starts.extend(in_name);
        starts.extend(rest);
        starts
    }
}

// Detail lines

/// One wrapped display line of the detail pane; a link line carries the index of its entry link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailLine {
    pub spans: Vec<RefSpan>,
    pub link: Option<u16>,
}

impl DetailLine {
    pub fn plain(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }
}

/// One space-free piece of a word, borrowed from the text; `glued` pieces continue the word before them (a colour code sat inside it).
struct Piece<'a> {
    text: &'a str,
    colour: RefColour,
    chars: usize,
    glued: bool,
}

/// The wrapped line being built: spans of equal colour merge, `chars` counts its characters.
#[derive(Default)]
struct LineBuf {
    spans: Vec<RefSpan>,
    chars: usize,
}

impl LineBuf {
    fn push(&mut self, text: &str, colour: RefColour, chars: usize) {
        match self.spans.last_mut() {
            Some(last) if last.colour == colour => last.text.push_str(text),
            _ => self.spans.push(RefSpan { text: text.to_owned(), colour }),
        }
        self.chars += chars;
    }

    fn finish(self) -> Vec<RefSpan> {
        if self.spans.is_empty() {
            vec![RefSpan { text: String::new(), colour: RefColour::White }]
        } else {
            self.spans
        }
    }
}

fn word_pieces(text: &str, base: RefColour) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let mut in_word = false;
    for (run, colour) in colour_runs(text, base) {
        for (n, part) in run.split(' ').enumerate() {
            if n > 0 {
                in_word = false;
            }
            if !part.is_empty() {
                pieces.push(Piece { text: part, colour, chars: part.chars().count(), glued: in_word });
                in_word = true;
            }
        }
    }
    pieces
}

/// Moves `n` characters off the front of `word` (from piece `*pi`, byte `*off` into it) onto `line`.
fn take_chars(word: &[Piece<'_>], pi: &mut usize, off: &mut usize, mut n: usize, line: &mut LineBuf) {
    while n > 0 && *pi < word.len() {
        let piece = &word[*pi];
        let rest = &piece.text[*off..];
        match rest.char_indices().nth(n) {
            Some((cut, _)) => {
                line.push(&rest[..cut], piece.colour, n);
                *off += cut;
                return;
            }
            None => {
                let have = rest.chars().count();
                line.push(rest, piece.colour, have);
                n -= have;
                *pi += 1;
                *off = 0;
            }
        }
    }
}

/// Wraps `text` to lines of at most `width` characters (0 reads as 1), keeping colour codes across the breaks. Breaks at spaces (runs fold into one); a word longer than a
/// line is split; an empty text stays one empty line.
pub fn wrap_line(text: &str, base: RefColour, width: usize) -> Vec<Vec<RefSpan>> {
    wrap_line_limited(text, base, width, usize::MAX).0
}

/// [`wrap_line`] stopping at `max_lines` lines; the flag says whether text was left out.
fn wrap_line_limited(text: &str, base: RefColour, width: usize, max_lines: usize) -> (Vec<Vec<RefSpan>>, bool) {
    let width = width.max(1);
    let pieces = word_pieces(text, base);
    let mut out: Vec<Vec<RefSpan>> = Vec::new();
    let mut cur = LineBuf::default();
    let mut a = 0;
    while a < pieces.len() {
        let mut b = a + 1;
        while b < pieces.len() && pieces[b].glued {
            b += 1;
        }
        let word = &pieces[a..b];
        a = b;
        let word_chars: usize = word.iter().map(|p| p.chars).sum();
        if cur.chars > 0 && cur.chars + 1 + word_chars <= width {
            cur.push(" ", word[0].colour, 1);
            for p in word {
                cur.push(p.text, p.colour, p.chars);
            }
            continue;
        }
        if cur.chars > 0 {
            if out.len() >= max_lines {
                return (out, true);
            }
            out.push(std::mem::take(&mut cur).finish());
        }
        let (mut pi, mut off, mut left) = (0, 0, word_chars);
        while left > width {
            if out.len() >= max_lines {
                return (out, true);
            }
            let mut chunk = LineBuf::default();
            take_chars(word, &mut pi, &mut off, width, &mut chunk);
            out.push(chunk.finish());
            left -= width;
        }
        take_chars(word, &mut pi, &mut off, left, &mut cur);
    }
    if cur.chars > 0 || out.is_empty() {
        if out.len() >= max_lines {
            return (out, true);
        }
        out.push(cur.finish());
    }
    (out, false)
}

fn blank_line() -> DetailLine {
    DetailLine { spans: vec![RefSpan { text: String::new(), colour: RefColour::White }], link: None }
}

fn cut_chars(text: &str, max_chars: usize) -> String {
    let max_chars = max_chars.max(1);
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    if max_chars <= 3 {
        return text.chars().take(max_chars).collect();
    }
    let keep: String = text.chars().take(max_chars - 3).collect();
    format!("{keep}...")
}

fn is_see_also_header(lines: &[DetailLine], i: usize) -> bool {
    lines.get(i).is_some_and(|l| {
        l.link.is_none()
            && l.spans.len() == 1
            && l.spans[0].colour == RefColour::Gold
            && l.spans[0].text == SEE_ALSO_HEADER
            && lines.get(i + 1).is_some_and(|next| next.link.is_some())
    })
}

/// An entry's lines wrapped to `width`, then a blank, gold "See also" header and one link line per link; capped at [`MAX_DETAIL_LINES`] with [`TRUNCATION_NOTICE`] after.
pub fn wrap_entry(e: &RefEntry, width: usize) -> Vec<DetailLine> {
    let mut out: Vec<DetailLine> = Vec::new();
    let mut truncated = false;
    if e.lines.is_empty() && !e.name.is_empty() {
        let (lines, cut) = wrap_line_limited(&e.name, RefColour::Gold, width, MAX_DETAIL_LINES);
        out.extend(lines.into_iter().map(|spans| DetailLine { spans, link: None }));
        truncated = cut;
    } else {
        for l in &e.lines {
            let (lines, cut) = wrap_line_limited(&l.text, l.colour, width, MAX_DETAIL_LINES - out.len());
            out.extend(lines.into_iter().map(|spans| DetailLine { spans, link: None }));
            if cut {
                truncated = true;
                break;
            }
        }
    }
    if !truncated && !e.links.is_empty() {
        if !out.is_empty() {
            if out.len() < MAX_DETAIL_LINES {
                out.push(blank_line());
            } else {
                truncated = true;
            }
        }
        if !truncated {
            if out.len() < MAX_DETAIL_LINES {
                out.push(DetailLine { spans: vec![RefSpan { text: SEE_ALSO_HEADER.to_owned(), colour: RefColour::Gold }], link: None });
            } else {
                truncated = true;
            }
        }
        for (i, name) in e.links.iter().enumerate() {
            if truncated || out.len() >= MAX_DETAIL_LINES {
                truncated = true;
                break;
            }
            out.push(DetailLine {
                spans: vec![RefSpan { text: cut_chars(name, width), colour: RefColour::White }],
                link: Some(i.min(u16::MAX as usize) as u16),
            });
        }
    }
    if truncated {
        out.push(DetailLine { spans: vec![RefSpan { text: TRUNCATION_NOTICE.to_owned(), colour: RefColour::Grey }], link: None });
    }
    out
}

/// First non-link body line holding every word of `q` (`true`), else the first holding any (`false`); None for an empty query or no hit.
pub fn first_matching_line_mode(lines: &[DetailLine], q: &RefQuery) -> Option<(usize, bool)> {
    if q.words.is_empty() {
        return None;
    }
    let mut any = None;
    for (i, l) in lines.iter().enumerate() {
        if l.link.is_some() || is_see_also_header(lines, i) {
            continue;
        }
        let text = l.plain().to_lowercase();
        if q.has_all(&text) {
            return Some((i, true));
        }
        if any.is_none() && q.has_any(&text) {
            any = Some((i, false));
        }
    }
    any
}

/// The first non-link body line holding every word of `q`, else the first holding any; None for an empty query or no hit.
pub fn first_matching_line(lines: &[DetailLine], q: &RefQuery) -> Option<usize> {
    first_matching_line_mode(lines, q).map(|(i, _)| i)
}

/// Whether `lines[index]` is a non-link body line matching `q` under `all` (every word) or any-word mode.
pub fn line_matches_query(lines: &[DetailLine], index: usize, q: &RefQuery, all: bool) -> bool {
    let Some(l) = lines.get(index) else { return false };
    if q.words.is_empty() || l.link.is_some() || is_see_also_header(lines, index) {
        return false;
    }
    let text = l.plain().to_lowercase();
    if all { q.has_all(&text) } else { q.has_any(&text) }
}

fn clamp_scroll(first: i64, total: usize, visible: usize) -> usize {
    first.clamp(0, total.saturating_sub(visible.max(1)) as i64) as usize
}

/// "Lines a-b of n" (one-based, inclusive); "Lines 0-0 of 0" for an entry without lines.
pub fn lines_text(first: usize, total: usize, visible: usize) -> String {
    if total == 0 {
        return "Lines 0-0 of 0".to_owned();
    }
    let first = clamp_scroll(first as i64, total, visible);
    format!("Lines {}-{} of {total}", first + 1, total.min(first + visible.max(1)))
}

// State

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Visit {
    entry: u32,
    scroll: usize,
}

/// What a followed link did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkOutcome {
    Followed,
    /// The link names no entry; the panel's [`RefPanelState::notice`] says so.
    NotFound,
    /// No selected entry, no such link, or the link points at the entry shown.
    Nothing,
}

/// The retained state of one reference panel.
#[derive(Clone, Debug)]
pub struct RefPanelState {
    title: String,
    all_label: String,
    table: Arc<RefTable>,
    open: bool,
    category: Option<usize>,
    search: SearchBox,
    results: Vec<u32>,
    list: VirtualSearchList,
    list_page: u32,
    rows_per_page: u32,
    hovered_row: Option<u32>,
    selected: Option<u32>,
    detail: Arc<Vec<DetailLine>>,
    wrapped: Vec<((u32, usize), Arc<Vec<DetailLine>>)>,
    scroll: usize,
    history: Vec<Visit>,
    wrap_width: usize,
    visible_lines: usize,
    notice: Option<String>,
    scale: PanelScale,
    theme: PanelTheme,
    press: Option<Press>,
    bar_grab: Option<f32>,
    captured: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    Close,
    CategoryTab(usize),
    Back,
    ListPrev,
    ListNext,
    DetailPrev,
    DetailNext,
    Link(usize),
}

impl RefPanelState {
    pub fn new(title: impl Into<String>, table: Arc<RefTable>) -> Self {
        let results = table.search("", None);
        RefPanelState {
            title: title.into(),
            all_label: DEFAULT_ALL_LABEL.to_owned(),
            open: false,
            category: None,
            search: SearchBox::new(QUERY_MAX_CHARS),
            list: VirtualSearchList::new(results.len() as u32, false),
            list_page: 0,
            rows_per_page: units::HD_ROWS as u32,
            hovered_row: None,
            results,
            table,
            selected: None,
            detail: Arc::default(),
            wrapped: Vec::new(),
            scroll: 0,
            history: Vec::new(),
            wrap_width: 79,
            visible_lines: units::HD_LINES,
            notice: None,
            scale: PanelScale::Hd,
            theme: PanelTheme::default(),
            press: None,
            bar_grab: None,
            captured: false,
        }
    }

    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn table(&self) -> &Arc<RefTable> {
        &self.table
    }
    pub fn is_open(&self) -> bool {
        self.open
    }
    fn landing_entry(&self) -> Option<u32> {
        if let Some(id) = self.table.find_entry("Welcome") {
            return Some(id);
        }
        if let Some(cat_idx) = self
            .table
            .categories
            .iter()
            .position(|c| c.id.eq_ignore_ascii_case("page") || c.label.eq_ignore_ascii_case("pages"))
            && let Some(&first) = self.table.category_entries(cat_idx).first()
        {
            return Some(first);
        }
        (!self.table.entries.is_empty()).then_some(0)
    }
    pub fn open(&mut self) {
        self.open = true;
        if self.search.text().is_empty() && self.selected.is_none()
            && let Some(entry) = self.landing_entry()
        {
            self.show(entry, 0);
            self.highlight(entry, true);
        }
    }
    pub fn close(&mut self) {
        self.open = false;
        self.search.blur();
        self.press = None;
        self.bar_grab = None;
        self.hovered_row = None;
        self.captured = false;
    }
    /// Opens a closed panel, closes an open one; returns whether it is open now.
    pub fn toggle(&mut self) -> bool {
        if self.open {
            self.close();
        } else {
            self.open();
        }
        self.open
    }
    pub fn set_all_label(&mut self, label: impl Into<String>) {
        self.all_label = label.into();
    }
    pub fn set_scale(&mut self, scale: PanelScale) {
        self.scale = scale;
    }
    pub fn set_theme(&mut self, theme: PanelTheme) {
        self.theme = theme;
    }
    /// Whether the keyboard belongs to the panel: it is open and the search box has focus.
    pub fn captures_keyboard(&self) -> bool {
        self.open && self.search.is_focused()
    }
    pub fn category(&self) -> Option<usize> {
        self.category
    }
    pub fn query(&self) -> &str {
        self.search.text()
    }
    pub fn results(&self) -> &[u32] {
        &self.results
    }
    pub fn list(&self) -> &VirtualSearchList {
        &self.list
    }
    pub fn search_box(&self) -> &SearchBox {
        &self.search
    }
    /// Zero-based index of the current result list page.
    pub fn list_page(&self) -> u32 {
        self.list_page.min(self.list_page_count().saturating_sub(1))
    }
    /// Total result list pages (at least one).
    pub fn list_page_count(&self) -> u32 {
        let per = self.rows_per_page.max(1);
        if self.results.is_empty() { 1 } else { (self.results.len() as u32).div_ceil(per) }
    }
    /// First result row index shown on the current page (`page * rows_per_page`).
    pub fn list_first_row(&self) -> u32 {
        self.list_page().saturating_mul(self.rows_per_page.max(1))
    }
    /// Turns the result list by `delta` pages, clamped. Returns whether the page changed.
    pub fn turn_list_page(&mut self, delta: i32) -> bool {
        let pages = self.list_page_count();
        let before = self.list_page();
        let next = (before as i64 + delta as i64).clamp(0, pages.saturating_sub(1) as i64) as u32;
        if next == before {
            return false;
        }
        self.list_page = next;
        self.sync_list_window();
        true
    }
    /// Left footer summary text (`"{scope}: {n} entry/entries. Page {p} of {pages}"` or `"{scope}: nothing found."`).
    pub fn list_page_text(&self) -> String {
        let scope = if self.search.text().is_empty() {
            self.category_label().to_owned()
        } else {
            format!("{}, \"{}\"", self.category_label(), self.search.text())
        };
        let total = self.results.len();
        if total == 0 {
            return format!("{scope}: nothing found.");
        }
        let word = if total == 1 { "entry" } else { "entries" };
        format!("{scope}: {total} {word}. Page {} of {}", self.list_page() + 1, self.list_page_count())
    }
    /// The entry shown in the detail pane.
    pub fn selected_entry(&self) -> Option<u32> {
        self.selected
    }
    pub fn detail(&self) -> &[DetailLine] {
        &self.detail
    }
    pub fn scroll(&self) -> usize {
        self.scroll
    }
    pub fn can_back(&self) -> bool {
        !self.history.is_empty()
    }
    /// The last followed link that named no entry, until the next action.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }
    pub fn category_label(&self) -> &str {
        match self.category {
            Some(c) => self.table.categories.get(c).map_or("", |c| c.label.as_str()),
            None => &self.all_label,
        }
    }
    fn tab_label(&self, slot: usize) -> &str {
        if slot == 0 {
            &self.all_label
        } else {
            self.table.categories.get(slot - 1).map_or("", |c| c.label.as_str())
        }
    }

    fn row_of(&self, entry: u32) -> Option<u32> {
        self.results.iter().position(|&e| e == entry).map(|r| r as u32)
    }

    fn sync_list_window(&mut self) {
        self.list.set_first(self.list_first_row());
        self.list.take_events();
    }

    /// Re-runs the search for the current query and category; the list goes back to page 0, the shown entry stays highlighted when it still matches.
    fn refresh(&mut self) {
        self.results = self.table.search(self.search.text(), self.category);
        self.list_page = 0;
        self.list.clear_selection();
        self.list.set_count(self.results.len() as u32);
        self.list.set_first(0);
        if let Some(row) = self.selected.and_then(|e| self.row_of(e)) {
            self.list.select(row, false);
        }
        self.list.take_events();
    }

    /// A category (None = all); the query stays. Returns whether it changed.
    pub fn set_category(&mut self, category: Option<usize>) -> bool {
        if category.is_some_and(|c| c >= self.table.categories.len()) || category == self.category {
            return false;
        }
        self.category = category;
        self.notice = None;
        self.refresh();
        true
    }

    /// The next (or, with a negative `delta`, previous) category, wrapping through "all".
    pub fn step_category(&mut self, delta: i32) {
        let n = self.table.categories.len() as i64 + 1;
        let cur = self.category.map_or(0, |c| c as i64 + 1);
        let next = (cur + delta as i64).rem_euclid(n);
        self.set_category((next > 0).then(|| next as usize - 1));
    }

    /// Replaces the query text. Returns whether it changed.
    pub fn set_query(&mut self, query: &str) -> bool {
        let changed = self.search.set_text(query);
        if changed {
            self.notice = None;
            self.refresh();
        }
        changed
    }

    /// The detail pane's size: wrapped characters per line and visible lines. The shown entry is wrapped again when the width changed.
    pub fn set_layout(&mut self, wrap_width: usize, visible_lines: usize) {
        let (wrap_width, visible_lines) = (wrap_width.max(1), visible_lines.max(1));
        let rewrap = wrap_width != self.wrap_width;
        (self.wrap_width, self.visible_lines) = (wrap_width, visible_lines);
        if rewrap {
            self.detail = self.selected.map(|e| self.wrapped_detail(e)).unwrap_or_default();
        }
        self.scroll = clamp_scroll(self.scroll as i64, self.detail.len(), self.visible_lines);
    }

    /// The entry's lines wrapped to the current width, from the small cache keyed by (entry, width) so selection, Back and width changes do not wrap again.
    fn wrapped_detail(&mut self, entry: u32) -> Arc<Vec<DetailLine>> {
        let key = (entry, self.wrap_width);
        if let Some(pos) = self.wrapped.iter().position(|(k, _)| *k == key) {
            let hit = self.wrapped.remove(pos);
            let lines = Arc::clone(&hit.1);
            self.wrapped.push(hit);
            return lines;
        }
        let lines = Arc::new(self.table.entry(entry).map(|e| wrap_entry(e, key.1)).unwrap_or_default());
        if self.wrapped.len() >= WRAP_CACHE_ENTRIES {
            self.wrapped.remove(0);
        }
        self.wrapped.push((key, Arc::clone(&lines)));
        lines
    }

    fn show(&mut self, entry: u32, scroll: usize) {
        if self.selected != Some(entry) {
            self.selected = Some(entry);
            self.detail = self.wrapped_detail(entry);
        }
        self.scroll = clamp_scroll(scroll as i64, self.detail.len(), self.visible_lines);
    }

    fn jump_to_search_hit(&mut self) {
        let q = RefQuery::parse(self.search.text());
        if let Some((hit, _)) = first_matching_line_mode(&self.detail, &q)
            && hit >= self.visible_lines
        {
            let lead = MATCH_LEAD.min(self.visible_lines.saturating_sub(1));
            self.scroll = clamp_scroll(hit.saturating_sub(lead) as i64, self.detail.len(), self.visible_lines);
        }
    }

    /// Selects the result at `row`: the entry fills the detail pane (jumping to a search hit past page 1) and the Back trail starts over.
    pub fn select_row(&mut self, row: u32) {
        let Some(&entry) = self.results.get(row as usize) else { return };
        self.list.select(row, false);
        self.list.take_events();
        self.list_page = row / self.rows_per_page.max(1);
        self.sync_list_window();
        if self.selected == Some(entry) {
            if !self.search.is_empty() && self.scroll == 0 {
                self.jump_to_search_hit();
            }
            return;
        }
        self.notice = None;
        self.history.clear();
        self.show(entry, 0);
        self.jump_to_search_hit();
    }

    fn step_row_selection(&mut self, delta: i64) {
        if self.results.is_empty() {
            return;
        }
        let next = match self.list.selected() {
            Some(s) => (s as i64 + delta).clamp(0, self.results.len() as i64 - 1) as u32,
            None => self.list_first_row().min(self.results.len() as u32 - 1),
        };
        self.select_row(next);
    }

    fn select_edge_row(&mut self, end: bool) {
        if self.results.is_empty() {
            return;
        }
        let target = if end { self.results.len() as u32 - 1 } else { 0 };
        self.select_row(target);
    }

    /// Scrolls the detail pane by `lines` (negative = up), clamped.
    pub fn scroll_detail(&mut self, lines: i32) {
        self.scroll = clamp_scroll(self.scroll as i64 + lines as i64, self.detail.len(), self.visible_lines);
    }

    /// Scrolls the detail pane by `pages` visible pages, clamped.
    pub fn scroll_detail_pages(&mut self, pages: i32) {
        self.scroll_detail(pages.saturating_mul(self.visible_lines as i32));
    }

    /// Follows the selected entry's link `n`: the entry and scroll go on the Back trail and the target shows from its top.
    pub fn follow_link(&mut self, n: usize) -> LinkOutcome {
        let Some(sel) = self.selected else { return LinkOutcome::Nothing };
        let Some(name) = self.table.entry(sel).and_then(|e| e.links.get(n)).cloned() else { return LinkOutcome::Nothing };
        let Some(target) = self.table.find_entry(&name) else {
            self.notice = Some(name);
            return LinkOutcome::NotFound;
        };
        if target == sel {
            return LinkOutcome::Nothing;
        }
        self.notice = None;
        if self.history.len() == HISTORY_DEPTH {
            self.history.remove(0);
        }
        self.history.push(Visit { entry: sel, scroll: self.scroll });
        self.show(target, 0);
        self.highlight(target, false);
        LinkOutcome::Followed
    }

    /// Back: the entry before the last followed link, at its old scroll position.
    pub fn back(&mut self) -> bool {
        let Some(prev) = self.history.pop() else { return false };
        self.notice = None;
        self.show(prev.entry, prev.scroll);
        self.highlight(prev.entry, false);
        true
    }

    fn highlight(&mut self, entry: u32, keep_page: bool) {
        match self.row_of(entry) {
            Some(row) => {
                self.list.select(row, false);
                if !keep_page {
                    self.list_page = row / self.rows_per_page.max(1);
                    self.sync_list_window();
                }
            }
            None => self.list.clear_selection(),
        }
        self.list.take_events();
    }

    /// Routes a key; returns whether the panel took it (Escape closes while keeping query; unfocused plain chars pass through).
    pub fn key(&mut self, key: &Key) -> bool {
        if !self.open {
            return false;
        }
        if self.search.is_focused() {
            if matches!(key, Key::Escape) {
                self.close();
                return true;
            }
            let out = self.search.key(key);
            if out.changed {
                self.notice = None;
                self.refresh();
            }
            if !out.consumed {
                match key {
                    Key::Up => self.step_row_selection(-1),
                    Key::Down => self.step_row_selection(1),
                    Key::PageUp => self.scroll_detail_pages(-1),
                    Key::PageDown => self.scroll_detail_pages(1),
                    _ => {}
                }
            }
            return true;
        }
        match key {
            Key::Escape => self.close(),
            Key::Up => self.step_row_selection(-1),
            Key::Down => self.step_row_selection(1),
            Key::Home => self.select_edge_row(false),
            Key::End => self.select_edge_row(true),
            Key::PageUp => self.scroll_detail_pages(-1),
            Key::PageDown => self.scroll_detail_pages(1),
            Key::Left => self.step_category(-1),
            Key::Right => self.step_category(1),
            Key::Backspace => {
                self.back();
            }
            _ => return false,
        }
        true
    }

    /// One frame of pointer input over `layout`; returns whether the open panel took it (cursor over the window, a press that began there, a bar drag).
    pub fn pointer(&mut self, layout: &RefPanelLayout, input: &Input, now: f64, width_of: &dyn Fn(&str) -> f32) -> bool {
        if !self.open {
            return false;
        }
        let per_page = layout.list.page_rows();
        if per_page != self.rows_per_page {
            let old_first = self.list_first_row();
            self.rows_per_page = per_page;
            self.list_page = old_first / per_page.max(1);
            self.sync_list_window();
        }
        self.list.resolve(&layout.list);
        self.set_layout(layout.wrap_chars(width_of("0")), layout.visible_lines());
        let cur = input.cursor;
        let inside = layout.window.contains(cur);
        let hit = layout.hit(cur, self.scroll);
        if input.pressed {
            self.captured = inside;
            self.press = match hit {
                RefHit::Close => Some(Press::Close),
                RefHit::CategoryTab(i) => Some(Press::CategoryTab(i)),
                RefHit::Back => Some(Press::Back),
                RefHit::ListPrev => Some(Press::ListPrev),
                RefHit::ListNext => Some(Press::ListNext),
                RefHit::DetailPrev => Some(Press::DetailPrev),
                RefHit::DetailNext => Some(Press::DetailNext),
                RefHit::DetailLine(i) => self.detail.get(i).and_then(|l| l.link).map(|n| Press::Link(n as usize)),
                _ => None,
            };
            let inner = SearchBox::inner(layout.search);
            self.search.press(layout.search.contains(cur), now, cur[0] - inner.x + self.search.scroll_px(), width_of);
            if let RefHit::Row(slot) = hit {
                let row = self.list_first_row().saturating_add(slot);
                if (row as usize) < self.results.len() {
                    self.select_row(row);
                }
            }
            if hit == RefHit::DetailBar {
                if let Some(thumb) = self.detail_thumb(layout) {
                    let grab = if thumb.contains(cur) { cur[1] - thumb.y } else { thumb.h * 0.5 };
                    self.bar_grab = Some(grab);
                    self.drag_detail(layout, cur[1], grab);
                }
            }
        }
        if let Some(grab) = self.bar_grab {
            if input.down {
                self.drag_detail(layout, cur[1], grab);
            } else {
                self.bar_grab = None;
            }
        }
        self.hovered_row = match hit {
            RefHit::Row(slot) => {
                let row = self.list_first_row().saturating_add(slot);
                ((row as usize) < self.results.len()).then_some(row)
            }
            _ => None,
        };
        if inside && input.wheel != 0 {
            if matches!(hit, RefHit::ListPane | RefHit::Row(_)) {
                self.turn_list_page(-input.wheel);
            } else if matches!(hit, RefHit::Detail | RefHit::DetailLine(_) | RefHit::DetailBar) {
                self.scroll_detail(-input.wheel * WHEEL_LINES);
            }
        }
        if input.released {
            let press = self.press.take();
            match (press, hit) {
                (Some(Press::Close), RefHit::Close) => self.close(),
                (Some(Press::CategoryTab(i)), RefHit::CategoryTab(j)) if i == j => {
                    self.set_category(i.checked_sub(1));
                }
                (Some(Press::Back), RefHit::Back) => {
                    self.back();
                }
                (Some(Press::ListPrev), RefHit::ListPrev) => {
                    self.turn_list_page(-1);
                }
                (Some(Press::ListNext), RefHit::ListNext) => {
                    self.turn_list_page(1);
                }
                (Some(Press::DetailPrev), RefHit::DetailPrev) => {
                    self.scroll_detail_pages(-1);
                }
                (Some(Press::DetailNext), RefHit::DetailNext) => {
                    self.scroll_detail_pages(1);
                }
                (Some(Press::Link(n)), RefHit::DetailLine(i)) if self.detail.get(i).and_then(|l| l.link).is_some_and(|l| l as usize == n) => {
                    self.follow_link(n);
                }
                _ => {}
            }
        }
        let taken = inside || self.captured || self.bar_grab.is_some();
        if input.released || !(input.down || input.pressed) {
            self.captured = false;
        }
        taken
    }

    /// The scroll thumb of the detail pane inside `layout.detail_bar`; None when everything fits.
    pub fn detail_thumb(&self, layout: &RefPanelLayout) -> Option<Rect> {
        let (total, page) = (self.detail.len(), self.visible_lines);
        let bar = layout.detail_bar;
        if total <= page || bar.h <= 0. {
            return None;
        }
        let h = (bar.h * page as f32 / total as f32).max(bar.w.min(bar.h));
        let t = self.scroll as f64 / (total - page) as f64;
        Some(Rect::new(bar.x, bar.y + ((bar.h - h) as f64 * t) as f32, bar.w, h))
    }

    fn drag_detail(&mut self, layout: &RefPanelLayout, y: f32, grab: f32) {
        let Some(thumb) = self.detail_thumb(layout) else { return };
        let travel = (layout.detail_bar.h - thumb.h).max(1.);
        let t = ((y - grab - layout.detail_bar.y) / travel).clamp(0., 1.) as f64;
        let max = self.detail.len().saturating_sub(self.visible_lines);
        self.scroll = clamp_scroll((t * max as f64).round() as i64, self.detail.len(), self.visible_lines);
    }

    /// Lays out, takes pointer input and draws the panel; sets `ui.consumed` when it took the pointer.
    pub fn draw(&mut self, ui: &mut Ui) -> RefFrame {
        if !self.open {
            return RefFrame::default();
        }
        let theme = self.theme;
        let layout = RefPanelLayout::new_in_mode_with_categories(ui.mode, [ui.w, ui.h], self.scale, self.table.categories.len() + 1);
        let k = layout.k;
        let ui_scale = ui.scale.max(f32::EPSILON);
        let chrome_face = if ui.mode.is_classic() { Face::Formal } else { theme.face };
        let chrome_style = Style::new(chrome_face, units::TEXT_PT * k / ui_scale, theme.text);
        let body_style = Style::new(Face::Formal, units::TEXT_PT * k / ui_scale, theme.text);
        let input = ui.input;
        let now = ui.st.time;
        let consumed = self.pointer(&layout, input, now, &|s| ui.text_width(s, &body_style));
        self.paint(ui, &layout, &chrome_style, &body_style, input);
        ui.consumed |= consumed;
        RefFrame { consumed, window: Some(layout.window) }
    }

    fn paint(&mut self, ui: &mut Ui, layout: &RefPanelLayout, chrome: &Style, body: &Style, input: &Input) {
        let theme = self.theme;
        let cur = input.cursor;
        let k = layout.k;
        let gold = RefColour::Gold.rgba();
        paint_window_chrome(ui, layout.window, layout.title_bar, &theme, k);
        let title_mul = if ui.mode.is_classic() { 1.15 } else { units::TITLE_PT / units::TEXT_PT };
        let title_style = Style { size: chrome.size * title_mul, ..*chrome }.color(gold).align(HAlign::Center, VAlign::Center);
        let side_keep = (layout.window.right() - layout.close.x + layout.pad * 0.25).max(0.);
        let title_rect = Rect::new(layout.title_bar.x + side_keep, layout.title_bar.y, (layout.title_bar.w - 2. * side_keep).max(0.), layout.title_bar.h);
        ui.push_clip(title_rect);
        ui.text(&self.title, &title_style, title_rect);
        ui.pop_clip();
        let close_hot = layout.close.contains(cur);
        let close_pressed = self.press == Some(Press::Close) && close_hot && input.down;
        paint_close_chrome(ui, layout.close, close_hot, close_pressed, &theme, chrome);

        ui.text("Search", &chrome.color(gold).align(HAlign::Right, VAlign::Center), layout.search_label);
        self.search.draw(ui, layout.search, body, "Search", &theme.list.search);

        let center = chrome.align(HAlign::Center, VAlign::Center);
        let back_hot = layout.back.contains(cur);
        let back_pressed = self.press == Some(Press::Back) && back_hot && input.down;
        let back_fill = if !self.can_back() {
            theme.button_disabled
        } else if back_hot {
            theme.button_hover
        } else {
            theme.button
        };
        paint_button_chrome(ui, layout.back, self.can_back(), back_hot, back_pressed, false, back_fill);
        let back_color = if self.can_back() { [1., 1., 1., 1.] } else { [theme.text[0], theme.text[1], theme.text[2], 0.4] };
        ui.text("Back", &center.color(back_color), layout.back);

        let tab_scale = if ui.mode.is_classic() { 0.88 } else { units::CAT_PT / units::TEXT_PT };
        let tab_style = Style { size: chrome.size * tab_scale, ..*chrome }.align(HAlign::Center, VAlign::Center);
        let active_tab = self.category.map_or(0, |c| c + 1);
        let tab_pad = (layout.pad * 0.25).max(4.);
        for (slot, &rect) in layout.category_tabs.iter().enumerate() {
            let selected = slot == active_tab;
            let hot = rect.contains(cur);
            let down = self.press == Some(Press::CategoryTab(slot)) && hot && input.down;
            let fill = if selected {
                theme.tab_selected
            } else if hot {
                theme.button_hover
            } else {
                theme.tab
            };
            paint_button_chrome(ui, rect, true, hot, down, selected, fill);
            let label = ellipsized(self.tab_label(slot), (rect.w - 2. * tab_pad).max(0.), &|s| ui.text_width(s, &tab_style));
            let color = if selected { SELECTED_ROW_COLOR } else { [1., 1., 1., 1.] };
            ui.push_clip(rect);
            ui.text(&label, &tab_style.color(color), rect);
            ui.pop_clip();
        }

        self.paint_list(ui, layout, chrome, body, cur, input.down);
        self.paint_detail(ui, layout, chrome, body, cur, input.down);

        let status = match &self.notice {
            Some(name) => format!("Not found: {name}"),
            None => DEFAULT_HINT.to_owned(),
        };
        let status_style = if ui.mode.is_classic() { Style { size: chrome.size * 0.9, ..*chrome } } else { *chrome }
            .color(gold)
            .align(HAlign::Center, VAlign::Center);
        let status_fit = ellipsized(&status, layout.status.w, &|s| ui.text_width(s, &status_style));
        ui.push_clip(layout.status);
        ui.text(&status_fit, &status_style, layout.status);
        ui.pop_clip();
    }

    fn paint_list(&self, ui: &mut Ui, layout: &RefPanelLayout, chrome: &Style, body: &Style, cur: [f32; 2], down: bool) {
        let theme = self.theme;
        let pane_edge = if ui.mode.is_classic() { ui.mode.scale().round().max(1.) } else { (layout.k * 2.).round().max(1.) };
        ui.fill(layout.list_pane, PANE_FILL);
        fill_rect_border(ui, layout.list_pane, pane_edge, PANE_BORDER);

        let first = self.list_first_row();
        let per_page = layout.list.page_rows();
        let count = (self.results.len() as u32).saturating_sub(first).min(per_page);
        let name_normal = body.color([1., 1., 1., 1.]).align(HAlign::Left, VAlign::Center);
        let name_selected = body.color(SELECTED_ROW_COLOR).align(HAlign::Left, VAlign::Center);
        let sub_style = body.color(RefColour::Grey.rgba()).align(HAlign::Right, VAlign::Center);
        let row_pad_r = (layout.pad * 0.25).max(4.);
        let col_gap = (layout.pad * 0.35).max(6.);
        let arrow_sz = (layout.list.row_h * 0.78).round().max(8.);

        ui.push_clip(layout.list.view);
        for slot in 0..count {
            let idx = first + slot;
            let Some(&entry_id) = self.results.get(idx as usize) else { break };
            let Some(e) = self.table.entry(entry_id) else { continue };
            let r = layout.list.slot_rect(slot);
            let selected = self.selected == Some(entry_id);
            let hovered = self.hovered_row == Some(idx);
            if selected {
                ui.fill(r, [0.84, 0.73, 0.48, 0.16]);
            } else if hovered {
                ui.fill(r, theme.list.row_hover);
            }
            let arrow_r = Rect::new(r.x + (layout.list_gutter - arrow_sz) * 0.35, r.y + (r.h - arrow_sz) * 0.5, arrow_sz, arrow_sz);
            paint_arrow_chrome(ui, arrow_r, false, true, hovered || selected, false, false, &theme, body);

            let inner = Rect::new(r.x + layout.list_gutter, r.y, (r.w - layout.list_gutter - row_pad_r).max(0.), r.h);
            let cols = fit_list_row(&e.name, &e.subtitle, inner.w, col_gap, &|s| ui.text_width(s, &name_normal));
            let name_rect = Rect::new(inner.x, inner.y, cols.name_w, inner.h);
            ui.push_clip(name_rect);
            ui.text(&cols.name, if selected { &name_selected } else { &name_normal }, name_rect);
            ui.pop_clip();
            if !cols.subtitle.is_empty() && cols.sub_w > 0. {
                let sub_rect = Rect::new(inner.x + cols.sub_x, inner.y, cols.sub_w, inner.h);
                ui.push_clip(sub_rect);
                ui.text(&cols.subtitle, &sub_style, sub_rect);
                ui.pop_clip();
            }
        }
        ui.pop_clip();

        let page = self.list_page();
        let pages = self.list_page_count();
        let foot_style = if ui.mode.is_classic() { Style { size: chrome.size * 0.9, ..*chrome } } else { *chrome }
            .color(RefColour::Gold.rgba())
            .align(HAlign::Center, VAlign::Center);
        let page_text = ellipsized(&self.list_page_text(), layout.list_page.w, &|s| ui.text_width(s, &foot_style));
        ui.push_clip(layout.list_page);
        ui.text(&page_text, &foot_style, layout.list_page);
        ui.pop_clip();
        if pages > 1 {
            let prev_en = page > 0;
            let prev_hot = layout.list_prev.contains(cur);
            let prev_down = self.press == Some(Press::ListPrev) && prev_hot && down;
            paint_arrow_chrome(ui, layout.list_prev, true, prev_en, prev_hot, prev_down, true, &theme, chrome);

            let next_en = page + 1 < pages;
            let next_hot = layout.list_next.contains(cur);
            let next_down = self.press == Some(Press::ListNext) && next_hot && down;
            paint_arrow_chrome(ui, layout.list_next, false, next_en, next_hot, next_down, true, &theme, chrome);
        }
    }

    fn paint_detail(&self, ui: &mut Ui, layout: &RefPanelLayout, chrome: &Style, body: &Style, cur: [f32; 2], down: bool) {
        let theme = self.theme;
        let pane_edge = if ui.mode.is_classic() { ui.mode.scale().round().max(1.) } else { (layout.k * 2.).round().max(1.) };
        ui.fill(layout.detail_area, PANE_FILL);
        fill_rect_border(ui, layout.detail_area, pane_edge, PANE_BORDER);

        let left = body.align(HAlign::Left, VAlign::Center);
        let mark_style = body.color(RefColour::Gold.rgba()).align(HAlign::Center, VAlign::Center);
        let q = RefQuery::parse(self.search.text());
        let hit_mode = first_matching_line_mode(&self.detail, &q).map(|(_, all)| all);
        let arrow_sz = (layout.line_h * 0.82).round().max(8.);

        ui.push_clip(layout.detail);
        let first = self.scroll.min(self.detail.len());
        for (slot, line) in self.detail[first..].iter().take(layout.visible_lines()).enumerate() {
            let idx = first + slot;
            let y = layout.detail.y + layout.line_h * slot as f32;
            let row = Rect::new(layout.detail.x, y, layout.detail.w, layout.line_h);
            let hovered = row.contains(cur);
            if let Some(link_idx) = line.link {
                if hovered {
                    ui.fill(row, theme.list.row_hover);
                }
                let pressed = self.press == Some(Press::Link(link_idx as usize)) && hovered && down;
                let arrow_r = Rect::new(row.x + (layout.detail_gutter - arrow_sz) * 0.35, y + (layout.line_h - arrow_sz) * 0.5, arrow_sz, arrow_sz);
                paint_arrow_chrome(ui, arrow_r, false, true, hovered, pressed, false, &theme, body);
            } else if let Some(all) = hit_mode
                && line_matches_query(&self.detail, idx, &q, all)
            {
                let mark_r = Rect::new(row.x, y, layout.detail_gutter, layout.line_h);
                ui.text(">", &mark_style, mark_r);
            }
            let mut x = row.x + layout.detail_gutter;
            for span in &line.spans {
                ui.text(&span.text, &left.color(span.colour.rgba()), Rect::new(x, y, (row.right() - x).max(0.), layout.line_h));
                x += ui.text_width(&span.text, &left);
            }
        }
        ui.pop_clip();
        if let Some(thumb) = self.detail_thumb(layout) {
            ui.fill(layout.detail_bar, theme.list.bar_track);
            ui.fill(thumb, theme.list.bar_thumb);
        }

        if self.detail.len() > self.visible_lines {
            let foot_style = if ui.mode.is_classic() { Style { size: chrome.size * 0.9, ..*chrome } } else { *chrome }
                .color(RefColour::Gold.rgba())
                .align(HAlign::Center, VAlign::Center);
            let label = lines_text(self.scroll, self.detail.len(), self.visible_lines);
            ui.push_clip(layout.detail_page);
            ui.text(&label, &foot_style, layout.detail_page);
            ui.pop_clip();

            let up_en = self.scroll > 0;
            let up_hot = layout.detail_prev.contains(cur);
            let up_down = self.press == Some(Press::DetailPrev) && up_hot && down;
            paint_arrow_chrome(ui, layout.detail_prev, true, up_en, up_hot, up_down, true, &theme, chrome);

            let dn_en = self.scroll + self.visible_lines < self.detail.len();
            let dn_hot = layout.detail_next.contains(cur);
            let dn_down = self.press == Some(Press::DetailNext) && dn_hot && down;
            paint_arrow_chrome(ui, layout.detail_next, false, dn_en, dn_hot, dn_down, true, &theme, chrome);
        }
    }

    /// The current view as plain data for another renderer.
    pub fn snapshot(&self) -> RefSnapshot {
        let visible = self.detail.iter().skip(self.scroll).take(self.visible_lines).cloned().collect();
        RefSnapshot {
            title: self.title.clone(),
            open: self.open,
            category: self.category,
            category_label: self.category_label().to_owned(),
            category_count: self.table.categories.len(),
            query: self.search.text().to_owned(),
            search_focused: self.search.is_focused(),
            result_count: self.results.len() as u32,
            first_row: self.list_first_row(),
            selected_row: self.list.selected(),
            detail: self.selected.and_then(|i| self.table.entry(i)).map(|e| DetailSnapshot {
                name: e.name.clone(),
                subtitle: e.subtitle.clone(),
                lines: visible,
                first_line: self.scroll,
                total_lines: self.detail.len(),
                lines_text: lines_text(self.scroll, self.detail.len(), self.visible_lines),
            }),
            can_back: self.can_back(),
            notice: self.notice.clone(),
        }
    }

    /// The result at `row`, for a renderer drawing the rows in view.
    pub fn row(&self, row: u32) -> Option<RowView<'_>> {
        let entry = *self.results.get(row as usize)?;
        let e = self.table.entry(entry)?;
        Some(RowView { entry, name: &e.name, subtitle: &e.subtitle, category: self.table.categories.get(e.category as usize).map_or("", |c| c.label.as_str()) })
    }
}

fn fill_rect_border(ui: &mut Ui, rect: Rect, edge: f32, color: [f32; 4]) {
    let e = edge.max(1.).min(rect.w * 0.5).min(rect.h * 0.5);
    for b in [
        Rect::new(rect.x, rect.y, rect.w, e),
        Rect::new(rect.x, rect.bottom() - e, rect.w, e),
        Rect::new(rect.x, rect.y, e, rect.h),
        Rect::new(rect.right() - e, rect.y, e, rect.h),
    ] {
        ui.fill(b, color);
    }
}

fn paint_arrow_chrome(
    ui: &mut Ui, rect: Rect, left: bool, enabled: bool, hovered: bool, pressed: bool, button_bg: bool,
    theme: &PanelTheme, style: &Style,
) {
    let hd_sheet = if left { STASH_LEFT_ARROW } else { STASH_RIGHT_ARROW };
    if let Some(sheet) = ui.sheet(hd_sheet) {
        let look = if !enabled {
            Look::Disabled
        } else if pressed {
            Look::Pressed
        } else if hovered {
            Look::Hovered
        } else {
            Look::Normal
        };
        ui.image_in(&sheet, STASH_ARROW_FRAMES.of(look), rect, [1.; 4]);
        return;
    }
    if ui.mode.is_classic()
        && let Some(sheet) = ui.sheet(CLASSIC_CLOSE_SHEET)
    {
        let base = if left { 12 } else { 14 };
        let frame = if enabled && pressed { base + 1 } else { base };
        let tint = if enabled { [1.; 4] } else { [0.55, 0.55, 0.55, 0.7] };
        ui.image_in(&sheet, frame, rect, tint);
        return;
    }
    if button_bg {
        let fill = if !enabled {
            theme.button_disabled
        } else if pressed {
            theme.button_pressed
        } else if hovered {
            theme.button_hover
        } else {
            theme.button
        };
        ui.fill(rect, fill);
        fill_rect_border(ui, rect, 1., if enabled && hovered { RefColour::Gold.rgba() } else { PANE_BORDER });
    }
    let glyph = if left { "<" } else { ">" };
    let color = if !enabled {
        [theme.text[0], theme.text[1], theme.text[2], 0.35]
    } else if hovered {
        SELECTED_ROW_COLOR
    } else {
        RefColour::Gold.rgba()
    };
    ui.text(glyph, &style.align(HAlign::Center, VAlign::Center).color(color), rect);
}

#[derive(Clone, Debug, PartialEq)]
struct ListRowCols {
    name: String,
    name_w: f32,
    subtitle: String,
    sub_x: f32,
    sub_w: f32,
}

fn fit_list_row(name: &str, subtitle: &str, inner_w: f32, gap: f32, width: &dyn Fn(&str) -> f32) -> ListRowCols {
    let inner_w = inner_w.max(0.);
    if subtitle.is_empty() {
        return ListRowCols {
            name: ellipsized(name, inner_w, width),
            name_w: inner_w,
            subtitle: String::new(),
            sub_x: inner_w,
            sub_w: 0.,
        };
    }
    let gap = gap.max(0.).min(inner_w);
    let usable = (inner_w - gap).max(0.);
    let want_name = width(name);
    let want_sub = width(subtitle);
    let (name_w, sub_w) = if want_name + want_sub <= usable || want_name <= usable * 0.58 {
        (want_name, (usable - want_name).max(0.))
    } else if want_sub <= usable * 0.42 {
        ((usable - want_sub).max(0.), want_sub)
    } else {
        let nw = (usable * 0.58).floor();
        (nw, (usable - nw).max(0.))
    };
    ListRowCols {
        name: ellipsized(name, name_w, width),
        name_w,
        subtitle: ellipsized(subtitle, sub_w, width),
        sub_x: name_w + gap,
        sub_w,
    }
}

/// One result row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowView<'a> {
    pub entry: u32,
    pub name: &'a str,
    pub subtitle: &'a str,
    pub category: &'a str,
}

/// The detail pane's visible part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailSnapshot {
    pub name: String,
    pub subtitle: String,
    pub lines: Vec<DetailLine>,
    pub first_line: usize,
    pub total_lines: usize,
    pub lines_text: String,
}

/// A panel's view as plain data ([`RefPanelState::snapshot`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefSnapshot {
    pub title: String,
    pub open: bool,
    pub category: Option<usize>,
    pub category_label: String,
    pub category_count: usize,
    pub query: String,
    pub search_focused: bool,
    pub result_count: u32,
    pub first_row: u32,
    pub selected_row: Option<u32>,
    pub detail: Option<DetailSnapshot>,
    pub can_back: bool,
    pub notice: Option<String>,
}

/// What one drawn frame of a panel did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RefFrame {
    /// The open panel took this frame's pointer input (the host must not act on it).
    pub consumed: bool,
    pub window: Option<Rect>,
}

// Layout

mod units {
    pub const WIDTH: f32 = 2800.;
    pub const HEIGHT: f32 = 1660.;
    pub const PANEL_TOP: f32 = 80.;
    pub const MARGIN: f32 = 60.;
    pub const TITLE_H: f32 = 96.;
    pub const CLOSE_SZ: f32 = 76.;
    pub const CLOSE_INSET: f32 = 16.;
    pub const TOP_Y: f32 = 104.;
    pub const TOP_H: f32 = 82.;
    pub const SEARCH_LABEL_W: f32 = 180.;
    pub const SEARCH_W: f32 = 620.;
    pub const BACK_W: f32 = 308.;
    pub const GAP: f32 = 16.;
    pub const PANE_GAP: f32 = 20.;
    pub const CAT_Y: f32 = 216.;
    pub const CAT_H: f32 = 64.;
    pub const CAT_GAP: f32 = 8.;
    pub const CAT_MIN_W: f32 = 180.;
    pub const CAT_MAX_W: f32 = 242.;
    pub const PANE_PAD: f32 = 10.;
    pub const FOOT_H: f32 = 64.;
    pub const FOOT_GAP: f32 = 8.;
    pub const STATUS_H: f32 = 44.;
    pub const BOTTOM_MARGIN: f32 = 52.;
    pub const ROW_PITCH: f32 = 52.;
    pub const LINE_PITCH: f32 = 42.;
    pub const LIST_GUTTER: f32 = 60.;
    pub const DETAIL_GUTTER: f32 = 52.;
    pub const DETAIL_BAR_W: f32 = 12.;
    pub const TEXT_PT: f32 = 26.;
    pub const TITLE_PT: f32 = 34.;
    pub const CAT_PT: f32 = 21.;
    pub const HD_ROWS: usize = 22;
    pub const HD_LINES: usize = 27;
    pub const MAX_TABS_PER_ROW: usize = 11;
    pub const LIST_FRACTION: f32 = 1150. / (1150. + 1510.);
    pub const CLASSIC_K_SCALE: f32 = 0.36;
    pub const CLASSIC_OUTER_MARGIN: f32 = 8.;
    pub const CLASSIC_WIDE_MAX_W: f32 = 1026.;
}

/// What is under a point of the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefHit {
    Close,
    CategoryTab(usize),
    Back,
    Search,
    ListPrev,
    ListNext,
    DetailPrev,
    DetailNext,
    /// A result row's view slot (0 = top).
    Row(u32),
    ListPane,
    /// The wrapped detail line index.
    DetailLine(usize),
    Detail,
    DetailBar,
    Window,
    None,
}

/// Output-pixel rectangles of one panel.
#[derive(Clone, Debug, PartialEq)]
pub struct RefPanelLayout {
    pub k: f32,
    pub pad: f32,
    pub window: Rect,
    pub title_bar: Rect,
    pub close: Rect,
    pub search_label: Rect,
    pub search: Rect,
    pub back: Rect,
    pub category_tabs: Vec<Rect>,
    pub list_pane: Rect,
    pub list: ListGeometry,
    pub list_gutter: f32,
    pub list_prev: Rect,
    pub list_page: Rect,
    pub list_next: Rect,
    pub detail_area: Rect,
    pub detail: Rect,
    pub detail_gutter: f32,
    pub detail_bar: Rect,
    pub detail_prev: Rect,
    pub detail_page: Rect,
    pub detail_next: Rect,
    pub status: Rect,
    pub line_h: f32,
}

fn layout_category_tabs(
    body: Rect, start_y: f32, count: usize, tab_h: f32, tab_gap: f32, min_tab_w: f32, max_tab_w: f32,
) -> (Vec<Rect>, f32, usize) {
    let count = count.max(1);
    let max_per_row = (((body.w + tab_gap) / (min_tab_w + tab_gap)).floor() as usize).clamp(1, units::MAX_TABS_PER_ROW);
    let rows = count.div_ceil(max_per_row);
    let max_cols = count.div_ceil(rows);
    let tab_w = (((body.w - tab_gap * max_cols.saturating_sub(1) as f32) / max_cols as f32).floor()).min(max_tab_w).max(1.);
    let base = count / rows;
    let extra = count % rows;
    let mut tabs = Vec::with_capacity(count);
    for row in 0..rows {
        let cols = base + usize::from(row < extra);
        let row_w = cols as f32 * tab_w + cols.saturating_sub(1) as f32 * tab_gap;
        let x0 = body.x + ((body.w - row_w) * 0.5).floor().max(0.);
        let y = start_y + row as f32 * (tab_h + tab_gap);
        for col in 0..cols {
            tabs.push(Rect::new(x0 + col as f32 * (tab_w + tab_gap), y, tab_w, tab_h));
        }
    }
    let total_h = rows as f32 * tab_h + rows.saturating_sub(1) as f32 * tab_gap;
    (tabs, total_h, rows)
}

impl RefPanelLayout {
    /// Outer window rectangle for `mode`, `screen`, and `scale` (independent of category count).
    pub fn window_rect(mode: UiMode, screen: [f32; 2], scale: PanelScale) -> Rect {
        match mode {
            UiMode::Hd => {
                let k = scale.px_per_unit(screen[1]);
                let w = (units::WIDTH * k).min(screen[0] * 0.94).round().max(1.);
                let h = (units::HEIGHT * k).min(screen[1] * 0.94).round().max(1.);
                let x = ((screen[0] - w) * 0.5).round().clamp(0., (screen[0] - w).max(0.));
                let y = (units::PANEL_TOP * k).round().min(((screen[1] - h) * 0.5).round()).clamp(0., (screen[1] - h).max(0.));
                Rect::new(x, y, w, h)
            }
            UiMode::Classic { viewport, ref_size } => {
                let vp_scale = mode.scale();
                let margin = (units::CLASSIC_OUTER_MARGIN * vp_scale).round().min((viewport.w * 0.04).round()).max(4.);
                let target_w_ref = if ref_size[0] > 800. {
                    (ref_size[0] - 40.).clamp(CLASSIC_MAX_W, units::CLASSIC_WIDE_MAX_W)
                } else {
                    CLASSIC_MAX_W
                };
                let max_w = (viewport.w - 2. * margin).max(1.);
                let max_h = (viewport.h - 2. * margin).max(1.);
                let w = (target_w_ref * vp_scale).min(max_w).round().max(1.);
                let h = (CLASSIC_MAX_H * vp_scale).min(max_h).round().max(1.);
                let x = (viewport.x + (viewport.w - w) * 0.5).round().clamp(viewport.x, (viewport.right() - w).max(viewport.x));
                let play_h = (CLASSIC_MAX_H * vp_scale).min(viewport.h);
                let y = (viewport.y + ((play_h - h) * 0.5).max(margin * 0.5)).round().clamp(viewport.y, (viewport.bottom() - h).max(viewport.y));
                Rect::new(x, y, w, h)
            }
        }
    }

    pub fn new(screen: [f32; 2], scale: PanelScale) -> Self {
        Self::new_in_mode_with_categories(UiMode::Hd, screen, scale, DEFAULT_CATEGORY_SLOTS)
    }

    /// Mode-aware layout: in [`UiMode::Classic`], scales for classic proportions and clamps cleanly inside the classic viewport.
    pub fn new_in_mode(mode: UiMode, screen: [f32; 2], scale: PanelScale) -> Self {
        Self::new_in_mode_with_categories(mode, screen, scale, DEFAULT_CATEGORY_SLOTS)
    }

    /// Mode-aware layout parameterized on the visible category tab count (including `"All"`).
    pub fn new_in_mode_with_categories(mode: UiMode, screen: [f32; 2], scale: PanelScale, category_count: usize) -> Self {
        let window = Self::window_rect(mode, screen, scale);
        if mode.is_classic() {
            Self::from_classic_window(window, mode.scale(), category_count)
        } else {
            Self::from_hd_window(window, scale.px_per_unit(screen[1]), category_count)
        }
    }

    /// Mode-aware layout for the active [`Ui`].
    pub fn for_ui(ui: &Ui, scale: PanelScale) -> Self {
        Self::new_in_mode(ui.mode, [ui.w, ui.h], scale)
    }

    /// Mode-aware layout for the active [`Ui`] with explicit category tab count (including `"All"`).
    pub fn for_ui_with_categories(ui: &Ui, scale: PanelScale, category_count: usize) -> Self {
        Self::new_in_mode_with_categories(ui.mode, [ui.w, ui.h], scale, category_count)
    }

    fn from_hd_window(window: Rect, k: f32, category_count: usize) -> Self {
        let u = |v: f32| (v * k).round().max(1.);
        let pad = u(units::MARGIN).min((window.w * 0.04).round());
        let gap = u(units::GAP);
        let pane_gap = u(units::PANE_GAP);
        let title_h = u(units::TITLE_H);
        let title_bar = Rect::new(window.x, window.y, window.w, title_h);
        let close_sz = u(units::CLOSE_SZ).min(title_h);
        let close = Rect::new(window.right() - close_sz - u(units::CLOSE_INSET), window.y + ((title_h - close_sz) * 0.5).round(), close_sz, close_sz);

        let body = Rect::new(window.x + pad, window.y, (window.w - 2. * pad).max(0.), window.h);
        let top_y = window.y + u(units::TOP_Y);
        let top_h = u(units::TOP_H);
        let back_w = u(units::BACK_W).min((body.w * 0.25).round());
        let back = Rect::new(body.right() - back_w, top_y, back_w, top_h);
        let label_w = u(units::SEARCH_LABEL_W).min((body.w * 0.16).round());
        let search_label = Rect::new(body.x, top_y, label_w, top_h);
        let search_x = search_label.right() + gap;
        let max_search_w = (back.x - gap - search_x).max(0.);
        let search = Rect::new(search_x, top_y, u(units::SEARCH_W).min(max_search_w), top_h);

        let cat_y = (window.y + u(units::CAT_Y)).max(search.bottom() + gap);
        let (category_tabs, tabs_h, tab_rows) =
            layout_category_tabs(body, cat_y, category_count, u(units::CAT_H), u(units::CAT_GAP), u(units::CAT_MIN_W), u(units::CAT_MAX_W));

        let foot_h = u(units::FOOT_H);
        let foot_gap = u(units::FOOT_GAP);
        let status_h = u(units::STATUS_H);
        let bottom_margin = u(units::BOTTOM_MARGIN);
        let status_y = (window.bottom() - bottom_margin - status_h).max(cat_y + tabs_h);
        let status = Rect::new(body.x, status_y, body.w, status_h);
        let foot_y = (status_y - foot_gap - foot_h).max(cat_y + tabs_h);

        let pane_y = cat_y + tabs_h + gap;
        let pane_h = (foot_y - foot_gap - pane_y).max(1.);
        let avail_w = (body.w - pane_gap).max(0.);
        let list_w = (avail_w * units::LIST_FRACTION).round();
        let detail_w = (avail_w - list_w).max(0.);
        let list_pane = Rect::new(body.x, pane_y, list_w, pane_h);
        let detail_area = Rect::new(list_pane.right() + pane_gap, pane_y, detail_w, pane_h);

        let inner_pad = u(units::PANE_PAD);
        let usable_h = (pane_h - 2. * inner_pad).max(1.);
        let full_hd_pane = tab_rows == 1 && window.h >= (units::HEIGHT * k).round() - 2.;
        let row_h = if full_hd_pane {
            u(units::ROW_PITCH).min((usable_h / units::HD_ROWS as f32).floor()).max(1.)
        } else {
            u(units::ROW_PITCH)
        };
        let rows = ((usable_h / row_h).floor() as usize).max(1);
        let rows = if full_hd_pane { rows.min(units::HD_ROWS) } else { rows };
        let list_view_h = (rows as f32 * row_h).min(usable_h);
        let list_view_y = list_pane.y + ((pane_h - list_view_h) * 0.5).floor();
        let list_rect = Rect::new(list_pane.x + inner_pad, list_view_y, (list_pane.w - 2. * inner_pad).max(0.), list_view_h);
        let list = ListGeometry { rect: list_rect, search: None, view: list_rect, bar: Rect::new(list_rect.right(), list_rect.y, 0., list_rect.h), row_h };

        let line_h = if full_hd_pane {
            u(units::LINE_PITCH).min((usable_h / units::HD_LINES as f32).floor()).max(1.)
        } else {
            u(units::LINE_PITCH)
        };
        let lines = ((usable_h / line_h).floor() as usize).max(1);
        let lines = if full_hd_pane { lines.min(units::HD_LINES) } else { lines };
        let detail_h = (lines as f32 * line_h).min(usable_h);
        let detail_y = detail_area.y + ((pane_h - detail_h) * 0.5).floor();
        let bar_w = u(units::DETAIL_BAR_W).max(6.).min(detail_area.w * 0.15);
        let bar_pad = (inner_pad * 0.4).round().max(2.);
        let detail_bar = Rect::new(detail_area.right() - bar_pad - bar_w, detail_y, bar_w, detail_h);
        let detail = Rect::new(detail_area.x + inner_pad, detail_y, (detail_bar.x - bar_pad - (detail_area.x + inner_pad)).max(0.), detail_h);

        let arrow_gap = (u(12.)).min(list_pane.w * 0.05);
        let list_prev = Rect::new(list_pane.x, foot_y, foot_h, foot_h);
        let list_next = Rect::new(list_pane.right() - foot_h, foot_y, foot_h, foot_h);
        let list_page = Rect::new(list_prev.right() + arrow_gap, foot_y, (list_next.x - arrow_gap - (list_prev.right() + arrow_gap)).max(0.), foot_h);

        let detail_prev = Rect::new(detail_area.x, foot_y, foot_h, foot_h);
        let detail_next = Rect::new(detail_area.right() - foot_h, foot_y, foot_h, foot_h);
        let detail_page = Rect::new(detail_prev.right() + arrow_gap, foot_y, (detail_next.x - arrow_gap - (detail_prev.right() + arrow_gap)).max(0.), foot_h);

        RefPanelLayout {
            k,
            pad,
            window,
            title_bar,
            close,
            search_label,
            search,
            back,
            category_tabs,
            list_pane,
            list,
            list_gutter: u(units::LIST_GUTTER),
            list_prev,
            list_page,
            list_next,
            detail_area,
            detail,
            detail_gutter: u(units::DETAIL_GUTTER),
            detail_bar,
            detail_prev,
            detail_page,
            detail_next,
            status,
            line_h,
        }
    }

    fn from_classic_window(window: Rect, vp_scale: f32, category_count: usize) -> Self {
        let k = units::CLASSIC_K_SCALE * vp_scale;
        let s = |v: f32| (v * vp_scale).round().max(1.);
        let pad = s(12.);
        let gap = s(6.);
        let pane_gap = s(8.);
        let title_h = s(28.);
        let title_bar = Rect::new(window.x, window.y, window.w, title_h);
        let close_sz = s(22.).min(title_h);
        let close = Rect::new(window.right() - close_sz - s(4.), window.y + ((title_h - close_sz) * 0.5).round(), close_sz, close_sz);

        let body = Rect::new(window.x + pad, window.y, (window.w - 2. * pad).max(0.), window.h);
        let top_y = title_bar.bottom() + s(4.);
        let top_h = s(24.);
        let back_w = s(84.).min((body.w * 0.22).round());
        let back = Rect::new(body.right() - back_w, top_y, back_w, top_h);
        let label_w = s(56.).min((body.w * 0.14).round());
        let search_label = Rect::new(body.x, top_y, label_w, top_h);
        let search_x = search_label.right() + gap;
        let want_search_w = if window.w > CLASSIC_MAX_W * vp_scale * 1.1 { s(320.) } else { s(240.) };
        let search = Rect::new(search_x, top_y, want_search_w.min((back.x - gap - search_x).max(0.)), top_h);

        let cat_y = search.bottom() + gap;
        let (category_tabs, tabs_h, _) =
            layout_category_tabs(body, cat_y, category_count, s(22.), s(4.), s(80.), s(124.));

        let bottom_margin = s(6.);
        let status_h = s(18.);
        let foot_gap = s(4.);
        let foot_h = s(24.);
        let status_y = (window.bottom() - bottom_margin - status_h).max(cat_y + tabs_h);
        let status = Rect::new(body.x, status_y, body.w, status_h);
        let foot_y = (status_y - foot_gap - foot_h).max(cat_y + tabs_h);

        let pane_y = cat_y + tabs_h + gap;
        let pane_h = (foot_y - gap - pane_y).max(1.);
        let avail_w = (body.w - pane_gap).max(0.);
        let list_w = (avail_w * units::LIST_FRACTION).round();
        let detail_w = (avail_w - list_w).max(0.);
        let list_pane = Rect::new(body.x, pane_y, list_w, pane_h);
        let detail_area = Rect::new(list_pane.right() + pane_gap, pane_y, detail_w, pane_h);

        let inner_pad = s(4.);
        let usable_h = (pane_h - 2. * inner_pad).max(1.);
        let row_h = s(19.);
        let rows = ((usable_h / row_h).floor() as usize).max(1);
        let list_view_h = (rows as f32 * row_h).min(usable_h);
        let list_view_y = list_pane.y + ((pane_h - list_view_h) * 0.5).floor();
        let list_rect = Rect::new(list_pane.x + inner_pad, list_view_y, (list_pane.w - 2. * inner_pad).max(0.), list_view_h);
        let list = ListGeometry { rect: list_rect, search: None, view: list_rect, bar: Rect::new(list_rect.right(), list_rect.y, 0., list_rect.h), row_h };

        let line_h = s(17.);
        let lines = ((usable_h / line_h).floor() as usize).max(1);
        let detail_h = (lines as f32 * line_h).min(usable_h);
        let detail_y = detail_area.y + ((pane_h - detail_h) * 0.5).floor();
        let bar_w = s(6.).max(6.).min(detail_area.w * 0.15);
        let bar_pad = s(2.);
        let detail_bar = Rect::new(detail_area.right() - bar_pad - bar_w, detail_y, bar_w, detail_h);
        let detail = Rect::new(detail_area.x + inner_pad, detail_y, (detail_bar.x - bar_pad - (detail_area.x + inner_pad)).max(0.), detail_h);

        let arrow_gap = s(4.);
        let list_prev = Rect::new(list_pane.x, foot_y, foot_h, foot_h);
        let list_next = Rect::new(list_pane.right() - foot_h, foot_y, foot_h, foot_h);
        let list_page = Rect::new(list_prev.right() + arrow_gap, foot_y, (list_next.x - arrow_gap - (list_prev.right() + arrow_gap)).max(0.), foot_h);

        let detail_prev = Rect::new(detail_area.x, foot_y, foot_h, foot_h);
        let detail_next = Rect::new(detail_area.right() - foot_h, foot_y, foot_h, foot_h);
        let detail_page = Rect::new(detail_prev.right() + arrow_gap, foot_y, (detail_next.x - arrow_gap - (detail_prev.right() + arrow_gap)).max(0.), foot_h);

        RefPanelLayout {
            k,
            pad,
            window,
            title_bar,
            close,
            search_label,
            search,
            back,
            category_tabs,
            list_pane,
            list,
            list_gutter: s(20.),
            list_prev,
            list_page,
            list_next,
            detail_area,
            detail,
            detail_gutter: s(18.),
            detail_bar,
            detail_prev,
            detail_page,
            detail_next,
            status,
            line_h,
        }
    }

    /// Detail lines that fit the pane (at least one).
    pub fn visible_lines(&self) -> usize {
        ((self.detail.h / self.line_h).floor() as usize).max(1)
    }

    /// Characters per detail line for a glyph `char_w` pixels wide.
    pub fn wrap_chars(&self, char_w: f32) -> usize {
        let right_pad = (self.pad * 0.16).max(2.);
        let text_w = (self.detail.w - self.detail_gutter - right_pad).max(1.);
        ((text_w / char_w.max(1.)).floor() as usize).max(1)
    }

    /// What is at `p`, the detail pane scrolled to line `first`.
    pub fn hit(&self, p: [f32; 2], first: usize) -> RefHit {
        if !self.window.contains(p) {
            return RefHit::None;
        }
        for (r, hit) in [
            (self.close, RefHit::Close),
            (self.back, RefHit::Back),
            (self.search, RefHit::Search),
            (self.list_prev, RefHit::ListPrev),
            (self.list_next, RefHit::ListNext),
            (self.detail_prev, RefHit::DetailPrev),
            (self.detail_next, RefHit::DetailNext),
            (self.detail_bar, RefHit::DetailBar),
        ] {
            if r.contains(p) {
                return hit;
            }
        }
        if let Some(i) = self.category_tabs.iter().position(|r| r.contains(p)) {
            return RefHit::CategoryTab(i);
        }
        if let Some(slot) = self.list.slot_at(p) {
            return RefHit::Row(slot);
        }
        if self.list_pane.contains(p) {
            return RefHit::ListPane;
        }
        if self.detail.contains(p) {
            return RefHit::DetailLine(first + ((p[1] - self.detail.y) / self.line_h) as usize);
        }
        if self.detail_area.contains(p) {
            return RefHit::Detail;
        }
        RefHit::Window
    }
}

impl Default for RefPanelLayout {
    fn default() -> Self {
        Self::new([1920., 1080.], PanelScale::Hd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search_list::test_support::*;
    use std::time::Instant;

    fn sample() -> String {
        [
            "V\t1",
            "C\tfoods\tFoods",
            "C\ttools\tTools",
            "E\tfoods\tApple\tfruit\tapple fruit red sweet",
            "L\tgold\tAn apple a day",
            "L\twhite\t",
            "L\tgrey\tgrows on trees and is rather red and sweet and crisp and so on and so on",
            "K\tPear",
            "K\tmissing thing",
            "E\tfoods\tPear\tfruit\tpear fruit green",
            "L\tgreen\tA pear",
            "K\tApple",
            "E\ttools\tHammer\tblunt\thammer tool apple",
            "L\tred\tHits things",
            "E\ttools\tPineapple Slicer\tkitchen\tpineapple slicer tool",
            "L\twhite\tSlices",
        ]
        .join("\n")
            + "\n"
    }

    fn table() -> Arc<RefTable> {
        Arc::new(RefTable::parse(&sample()).expect("sample parses"))
    }

    fn names(t: &RefTable, ids: &[u32]) -> Vec<String> {
        ids.iter().map(|&i| t.entries[i as usize].name.clone()).collect()
    }

    fn panel() -> RefPanelState {
        let mut p = RefPanelState::new("Reference", table());
        p.open();
        p
    }

    #[test]
    fn parses_categories_entries_lines_and_links() {
        let t = RefTable::parse(&sample()).unwrap();
        assert_eq!(t.categories.len(), 2);
        assert_eq!(t.entries.len(), 4);
        assert_eq!(t.entries[0].lines.len(), 3);
        assert_eq!(t.entries[0].lines[0], RefLine { colour: RefColour::Gold, text: "An apple a day".into() });
        assert_eq!(t.entries[0].lines[1].text, "");
        assert_eq!(t.entries[0].links, ["Pear", "missing thing"]);
        assert_eq!(t.category_entries(1), &[2, 3]);
        assert_eq!(t.diagnostics, TableDiagnostics::default());
        assert!(t.retained_bytes > 0 && t.retained_bytes < 2048, "the parse reports what it retains");
    }

    #[test]
    fn unusable_tables_say_why() {
        assert_eq!(RefTable::parse("").unwrap_err(), TableError::NoFormatLine);
        assert_eq!(RefTable::parse("C\ta\tb\n").unwrap_err(), TableError::NoFormatLine);
        assert_eq!(RefTable::parse("V\t2\n").unwrap_err(), TableError::UnknownFormat("2".into()));
        assert_eq!(RefTable::parse("V\t1\n").unwrap_err(), TableError::NoCategories);
        assert_eq!(RefTable::parse("V\t1\nC\ta\tA\n").unwrap_err(), TableError::NoEntries);
        assert_eq!(TableError::UnknownFormat("2".into()).to_string(), "unknown table format 2");
    }

    #[test]
    fn crlf_bom_and_blank_lines_are_tolerated() {
        let text = format!("\u{feff}{}", sample().replace('\n', "\r\n\r\n"));
        let t = RefTable::parse(&text).unwrap();
        assert_eq!(t.entries.len(), 4);
        assert_eq!(t.entries[0].name, "Apple");
        assert_eq!(t.diagnostics.bad_lines, 0);
    }

    #[test]
    fn bad_lines_are_skipped_and_counted_with_the_first_problem() {
        let text = "V\t1\nC\ta\tA\nC\ta\tAgain\nL\twhite\torphan\nE\tnope\tX\ts\tx\nE\ta\tOne\ts\tone\nL\tchartreuse\ttext\nK\t\nQ\twhat\nV\t1\nE\ta\tshort\n";
        let t = RefTable::parse(text).unwrap();
        assert_eq!(t.entries.len(), 1);
        assert_eq!(t.entries[0].lines[0].colour, RefColour::White);
        assert_eq!(t.diagnostics.unknown_colours, 1);
        assert_eq!(t.diagnostics.unknown_kinds, 1);
        assert_eq!(t.diagnostics.bad_lines, 6);
        assert_eq!(t.diagnostics.problem.as_deref(), Some("line 3: category declared twice"));
    }

    #[test]
    fn colour_names_and_codes() {
        assert_eq!(RefColour::from_name("Gold"), Some(RefColour::Gold));
        assert_eq!(RefColour::from_name("gray"), Some(RefColour::Grey));
        assert_eq!(RefColour::from_name("nope"), None);
        for c in "0123456789:;".chars() {
            assert_eq!(RefColour::from_code(c).unwrap().code(), c);
        }
        assert_eq!(RefColour::from_code('z'), None);
        assert_ne!(RefColour::Red.rgba(), RefColour::Blue.rgba());
    }

    #[test]
    fn colour_spans_split_at_codes() {
        let spans = colour_spans("plain \u{ff}c1red \u{a7}c4gold\u{ff}c0 end", RefColour::Grey);
        let got: Vec<(&str, RefColour)> = spans.iter().map(|s| (s.text.as_str(), s.colour)).collect();
        assert_eq!(got, [("plain ", RefColour::Grey), ("red ", RefColour::Red), ("gold", RefColour::Gold), (" end", RefColour::White)]);
        let literal = colour_spans("a \u{ff}cz b \u{ff}", RefColour::White);
        assert_eq!(literal.len(), 1);
        assert_eq!(literal[0].text, "a \u{ff}cz b \u{ff}");
        assert_eq!(colour_spans("", RefColour::Red), [RefSpan { text: String::new(), colour: RefColour::Red }]);
    }

    #[test]
    fn search_ranks_prefix_then_name_then_rest() {
        let t = table();
        assert_eq!(names(&t, &t.search("apple", None)), ["Apple", "Pineapple Slicer", "Hammer"]);
        assert_eq!(names(&t, &t.search("", None)), ["Apple", "Pear", "Hammer", "Pineapple Slicer"]);
        assert_eq!(names(&t, &t.search("", Some(1))), ["Hammer", "Pineapple Slicer"]);
        assert_eq!(names(&t, &t.search("APPLE", Some(1))), ["Pineapple Slicer", "Hammer"]);
        assert_eq!(names(&t, &t.search("fruit  RED", None)), ["Apple"]);
        assert!(t.search("zzz", None).is_empty());
        assert!(t.search("apple", Some(9)).is_empty());
    }

    #[test]
    fn find_entry_prefers_exact_then_folded() {
        let t = table();
        assert_eq!(t.find_entry("Pear"), Some(1));
        assert_eq!(t.find_entry("pEaR"), Some(1));
        assert_eq!(t.find_entry("nothing"), None);
    }

    #[test]
    fn wrapping_folds_spaces_splits_long_words_and_keeps_colour() {
        let plain = |t: &str, w| wrap_line(t, RefColour::White, w).into_iter().map(|l| l.into_iter().map(|s| s.text).collect::<String>()).collect::<Vec<_>>();
        assert_eq!(plain("aaa bbb  ccc", 7), ["aaa bbb", "ccc"]);
        assert_eq!(plain("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(plain("", 5), [""]);
        assert_eq!(plain("   ", 5), [""]);
        assert_eq!(plain("a b", 0), ["a", "b"]);
        let coloured = wrap_line("\u{ff}c1red words \u{ff}c2green words", RefColour::White, 9);
        assert_eq!(coloured.len(), 3);
        assert_eq!(coloured[0][0].colour, RefColour::Red);
        assert_eq!(coloured[1][0].colour, RefColour::Green);
        assert_eq!(coloured[2][0].colour, RefColour::Green);
    }

    #[test]
    fn entry_detail_ends_with_link_lines() {
        let t = table();
        let lines = wrap_entry(&t.entries[0], 20);
        let links: Vec<_> = lines.iter().filter_map(|l| l.link.map(|n| (n, l.plain(), l.spans[0].colour))).collect();
        assert_eq!(links, [(0, "Pear".to_owned(), RefColour::White), (1, "missing thing".to_owned(), RefColour::White)]);
        assert_eq!(lines[lines.len() - 3].plain(), SEE_ALSO_HEADER);
        assert_eq!(lines[lines.len() - 3].spans[0].colour, RefColour::Gold);
        assert_eq!(lines[lines.len() - 3].link, None);
        assert_eq!(lines[lines.len() - 4].plain(), "");
    }

    #[test]
    fn first_matching_line_prefers_all_words() {
        let t = table();
        let lines = wrap_entry(&t.entries[0], 24);
        let q = RefQuery::parse("red sweet");
        let hit = first_matching_line(&lines, &q).unwrap();
        assert!(lines[hit].plain().contains("sweet"));
        let any = first_matching_line(&lines, &RefQuery::parse("day zzz")).unwrap();
        assert_eq!(lines[any].plain(), "An apple a day");
        assert!(first_matching_line(&lines, &RefQuery::parse("")).is_none());
        assert!(first_matching_line(&lines, &RefQuery::parse("zzz")).is_none());
    }

    #[test]
    fn lines_text_matches_the_scroll() {
        assert_eq!(lines_text(0, 0, 10), "Lines 0-0 of 0");
        assert_eq!(lines_text(0, 25, 10), "Lines 1-10 of 25");
        assert_eq!(lines_text(99, 25, 10), "Lines 16-25 of 25");
    }

    #[test]
    fn category_and_query_filter_the_results() {
        let mut p = panel();
        assert_eq!(p.results().len(), 4);
        assert!(p.set_category(Some(1)));
        assert!(!p.set_category(Some(1)));
        assert!(!p.set_category(Some(7)));
        assert_eq!(p.results(), &[2, 3]);
        assert_eq!(p.category_label(), "Tools");
        assert!(p.set_query("slicer"));
        assert_eq!(p.results(), &[3]);
        assert!(!p.set_query("slicer"));
        assert_eq!(p.list().count(), 1);
        p.set_category(None);
        assert_eq!(p.category_label(), "All");
        p.set_query("");
        assert_eq!(p.results().len(), 4);
    }

    #[test]
    fn step_category_wraps_through_all() {
        let mut p = panel();
        p.step_category(1);
        assert_eq!(p.category(), Some(0));
        p.step_category(1);
        p.step_category(1);
        assert_eq!(p.category(), None);
        p.step_category(-1);
        assert_eq!(p.category(), Some(1));
    }

    #[test]
    fn selecting_a_row_shows_the_entry_and_starts_a_new_trail() {
        let mut p = panel();
        p.set_layout(30, 4);
        p.select_row(0);
        assert_eq!(p.selected_entry(), Some(0));
        assert!(p.detail().len() > 4);
        assert_eq!(p.follow_link(0), LinkOutcome::Followed);
        assert_eq!(p.selected_entry(), Some(1));
        assert!(p.can_back());
        p.select_row(2);
        assert_eq!(p.selected_entry(), Some(2));
        assert!(!p.can_back(), "a row click starts a new trail");
    }

    #[test]
    fn links_back_and_missing_targets() {
        let mut p = panel();
        p.set_layout(20, 3);
        p.select_row(0);
        p.scroll_detail(2);
        let scroll = p.scroll();
        assert_eq!(p.follow_link(1), LinkOutcome::NotFound);
        assert_eq!(p.notice(), Some("missing thing"));
        assert_eq!(p.selected_entry(), Some(0));
        assert_eq!(p.follow_link(5), LinkOutcome::Nothing);
        assert_eq!(p.follow_link(0), LinkOutcome::Followed);
        assert_eq!(p.notice(), None);
        assert_eq!(p.scroll(), 0);
        assert_eq!(p.list().selected(), Some(1), "the linked entry's row is highlighted");
        assert!(p.back());
        assert_eq!((p.selected_entry(), p.scroll()), (Some(0), scroll));
        assert!(!p.back());
    }

    #[test]
    fn history_is_bounded() {
        let mut text = String::from("V\t1\nC\tc\tC\n");
        for i in 0..30 {
            text.push_str(&format!("E\tc\tn{i}\ts\tn{i}\nL\twhite\tx\nK\tn{}\n", (i + 1) % 30));
        }
        let mut p = RefPanelState::new("t", Arc::new(RefTable::parse(&text).unwrap()));
        p.select_row(0);
        for _ in 0..25 {
            assert_eq!(p.follow_link(0), LinkOutcome::Followed);
        }
        let mut depth = 0;
        while p.back() {
            depth += 1;
        }
        assert_eq!(depth, HISTORY_DEPTH);
    }

    #[test]
    fn detail_scroll_clamps_and_pages() {
        let mut p = panel();
        p.set_layout(20, 3);
        p.select_row(0);
        let total = p.detail().len();
        p.scroll_detail(-5);
        assert_eq!(p.scroll(), 0);
        p.scroll_detail_pages(1);
        assert_eq!(p.scroll(), 3);
        p.scroll_detail(1000);
        assert_eq!(p.scroll(), total - 3);
        p.scroll_detail_pages(-1);
        assert_eq!(p.scroll(), total - 6);
    }

    #[test]
    fn layout_change_rewraps_and_clamps() {
        let mut p = panel();
        p.set_layout(12, 3);
        p.select_row(0);
        let narrow = p.detail().len();
        p.scroll_detail(1000);
        p.set_layout(80, 3);
        assert!(p.detail().len() < narrow);
        assert!(p.scroll() <= p.detail().len().saturating_sub(3));
    }

    #[test]
    fn opening_an_entry_from_a_query_scrolls_to_the_match() {
        let mut p = panel();
        p.set_layout(24, 2);
        p.set_query("sweet");
        p.select_row(0);
        assert!(p.scroll() > 0);
        let visible_slice = &p.detail()[p.scroll()..(p.scroll() + 2).min(p.detail().len())];
        assert!(visible_slice.iter().any(|l| l.plain().contains("sweet")));
    }

    #[test]
    fn keys_type_navigate_and_close() {
        let mut p = panel();
        p.set_layout(30, 5);
        assert!(!p.captures_keyboard());
        assert!(!p.key(&Key::Char('j')), "unfocused plain chars pass through for host toggle hotkeys");
        assert!(!p.captures_keyboard());
        let layout = RefPanelLayout::new_in_mode_with_categories(UiMode::Hd, [1920., 1080.], PanelScale::Hd, p.table().categories.len() + 1);
        let width_of: &dyn Fn(&str) -> f32 = &|s| s.chars().count() as f32 * 6.;
        p.pointer(&layout, &press_at(layout.search.center()), 0., width_of);
        assert!(p.captures_keyboard(), "clicking search focuses it");
        assert!(p.key(&Key::Char('p')));
        assert!(p.key(&Key::Char('e')));
        assert_eq!(p.query(), "pe");
        assert_eq!(p.results(), &[1]);
        assert!(p.key(&Key::Down), "arrows move the selection from the focused box");
        assert_eq!(p.selected_entry(), Some(1));
        assert!(p.key(&Key::Escape));
        assert!(!p.is_open(), "Escape closes panel directly even while search is focused");
        assert!(!p.captures_keyboard());
        assert_eq!(p.query(), "pe", "query text is preserved across Escape close");
        p.open();
        assert!(p.is_open());
        assert_eq!(p.query(), "pe");
        p.set_query("");
        assert_eq!(p.results().len(), 4);
        assert!(p.key(&Key::Right));
        assert_eq!(p.category(), Some(0));
        assert!(p.key(&Key::Escape));
        assert!(!p.is_open());
        assert!(!p.key(&Key::Char('a')), "a closed panel takes nothing");
    }

    #[test]
    fn backspace_goes_back_and_page_keys_scroll() {
        let mut p = panel();
        p.set_layout(20, 3);
        p.select_row(0);
        p.follow_link(0);
        assert!(p.key(&Key::Backspace));
        assert_eq!(p.selected_entry(), Some(0));
        assert!(p.key(&Key::PageDown));
        assert_eq!(p.scroll(), 3);
        assert!(p.key(&Key::PageUp));
        assert_eq!(p.scroll(), 0);
        assert!(!p.key(&Key::Enter));
    }

    #[test]
    fn pointer_clicks_rows_buttons_links_and_the_wheel() {
        let mut p = panel();
        let screen = [1920., 1080.];
        let layout = RefPanelLayout::new_in_mode_with_categories(UiMode::Hd, screen, PanelScale::Hd, p.table().categories.len() + 1);
        let width_of: &dyn Fn(&str) -> f32 = &|s| s.chars().count() as f32 * 6.;
        let click = |p: &mut RefPanelState, at: [f32; 2], t: f64| {
            p.pointer(&layout, &press_at(at), t, width_of);
            p.pointer(&layout, &release_at(at), t + 0.01, width_of)
        };
        let row1 = layout.list.slot_rect(1).center();
        assert!(click(&mut p, row1, 0.));
        assert_eq!(p.selected_entry(), Some(1));
        click(&mut p, layout.category_tabs[1].center(), 1.);
        assert_eq!(p.category(), Some(0));
        click(&mut p, layout.category_tabs[2].center(), 2.);
        assert_eq!(p.category(), Some(1));
        click(&mut p, layout.category_tabs[0].center(), 3.);
        assert_eq!(p.category(), None);
        let row0 = layout.list.slot_rect(0).center();
        click(&mut p, row0, 4.);
        assert_eq!(p.selected_entry(), Some(0));
        let link_line = p.detail().iter().position(|l| l.link == Some(0)).unwrap();
        assert_eq!(p.scroll(), 0);
        let at = [layout.detail.x + 10., layout.detail.y + layout.line_h * (link_line as f32 + 0.5)];
        click(&mut p, at, 5.);
        assert_eq!(p.selected_entry(), Some(1));
        click(&mut p, layout.back.center(), 6.);
        assert_eq!(p.selected_entry(), Some(0));
        let wheel = Input { cursor: layout.detail.center(), wheel: -1, dt: 0.016, ..Default::default() };
        let before = p.scroll();
        p.pointer(&layout, &wheel, 7., width_of);
        assert!(p.scroll() >= before);
        click(&mut p, layout.close.center(), 8.);
        assert!(!p.is_open());
    }

    #[test]
    fn pointer_focuses_the_search_box_and_taking_is_reported() {
        let mut p = panel();
        let layout = RefPanelLayout::default();
        let width_of: &dyn Fn(&str) -> f32 = &|s| s.chars().count() as f32 * 6.;
        let outside = Input { cursor: [1., 1.], ..Default::default() };
        assert!(!p.pointer(&layout, &outside, 0., width_of));
        p.pointer(&layout, &press_at(layout.search.center()), 1., width_of);
        assert!(p.captures_keyboard());
        p.pointer(&layout, &press_at(layout.window.center()), 2., width_of);
        assert!(!p.captures_keyboard(), "a press elsewhere blurs the box");
        let hover = Input { cursor: layout.window.center(), ..Default::default() };
        assert!(p.pointer(&layout, &hover, 3., width_of));
    }

    #[test]
    fn detail_bar_drag_scrolls() {
        let mut text = String::from("V\t1\nC\tc\tCat\nE\tc\tLong\tsub\tlong\n");
        for i in 0..100 {
            text.push_str(&format!("L\twhite\tline {i}\n"));
        }
        let mut p = RefPanelState::new("t", Arc::new(RefTable::parse(&text).unwrap()));
        p.open();
        let layout = RefPanelLayout::default();
        let width_of: &dyn Fn(&str) -> f32 = &|s| s.chars().count() as f32 * 6.;
        p.pointer(&layout, &Input::default(), 0., width_of);
        p.select_row(0);
        assert!(p.detail().len() > layout.visible_lines());
        let thumb = p.detail_thumb(&layout).expect("long entry has a thumb");
        let bottom = [thumb.center()[0], layout.detail_bar.bottom() - 1.];
        p.pointer(&layout, &press_at(thumb.center()), 1., width_of);
        p.pointer(&layout, &Input { cursor: bottom, down: true, dt: 0.016, ..Default::default() }, 1.1, width_of);
        assert!(p.scroll() > 0);
    }

    #[test]
    fn snapshot_and_rows_describe_the_view() {
        let mut p = panel();
        p.set_layout(30, 4);
        let s = p.snapshot();
        assert_eq!((s.result_count, s.category_label.as_str()), (4, "All"));
        assert_eq!(s.detail.as_ref().map(|d| d.name.as_str()), Some("Apple"));
        p.select_row(1);
        let s = p.snapshot();
        let d = s.detail.unwrap();
        assert_eq!((d.name.as_str(), d.subtitle.as_str()), ("Pear", "fruit"));
        assert_eq!(s.selected_row, Some(1));
        assert_eq!(d.lines_text, lines_text(0, d.total_lines, 4));
        let row = p.row(3).unwrap();
        assert_eq!((row.name, row.category), ("Pineapple Slicer", "Tools"));
        assert!(p.row(4).is_none());
    }

    #[test]
    fn toggle_closes_and_blurs() {
        let mut p = RefPanelState::new("t", table());
        assert!(p.toggle());
        let layout = RefPanelLayout::default();
        let width_of: &dyn Fn(&str) -> f32 = &|s| s.chars().count() as f32 * 6.;
        p.pointer(&layout, &press_at(layout.search.center()), 0., width_of);
        assert!(p.captures_keyboard());
        assert!(!p.toggle());
        assert!(!p.captures_keyboard());
    }

    #[test]
    fn draws_only_the_rows_in_view_and_paints_the_detail() {
        let mut text = String::from("V\t1\nC\tc\tCat\n");
        for i in 0..90_000 {
            text.push_str(&format!("E\tc\tentry {i}\tsub {i}\tentry {i} common\nL\twhite\tline of entry {i}\n"));
        }
        let mut p = RefPanelState::new("Big", Arc::new(RefTable::parse(&text).unwrap()));
        p.open();
        let mut h = Harness::new();
        let list = h.frame(&idle(), 1920, 1080, |ui| {
            let f = p.draw(ui);
            assert!(f.window.is_some());
        });
        assert!(!list.quads.is_empty());
        assert!(p.list().window(&RefPanelLayout::default().list).len() < 60);
        p.select_row(5);
        let list = h.frame(&idle(), 1920, 1080, |ui| {
            p.draw(ui);
        });
        assert!(!list.quads.is_empty());
        let closed = {
            p.close();
            h.frame(&idle(), 1920, 1080, |ui| {
                assert_eq!(p.draw(ui), RefFrame::default());
            })
        };
        assert!(closed.quads.is_empty());
    }

    fn limited(extra: &str, limits: ParseLimits) -> RefTable {
        RefTable::parse_with(&format!("V\t1\nC\tc\tCat\n{extra}"), &limits).expect("parses")
    }

    #[test]
    fn entry_count_limit_stops_the_parse_cleanly() {
        let text: String = (0..10).map(|i| format!("E\tc\tn{i}\ts\tn{i}\nL\twhite\tx\n")).collect();
        let t = limited(&text, ParseLimits { max_entries: 4, ..ParseLimits::default() });
        assert_eq!(t.entries.len(), 4);
        assert!(t.diagnostics.truncated.as_deref().is_some_and(|m| m.contains("entry count limit")));
    }

    #[test]
    fn per_entry_limits_drop_lines_and_links() {
        let mut text = String::from("E\tc\tBig\ts\tbig\n");
        for i in 0..10 {
            text.push_str(&format!("L\twhite\tline {i}\nK\ttarget {i}\n"));
        }
        text.push_str("E\tc\tNext\ts\tnext\nL\twhite\tfine\n");
        let t = limited(&text, ParseLimits { max_entry_lines: 3, max_entry_links: 2, ..ParseLimits::default() });
        assert_eq!((t.entries[0].lines.len(), t.entries[0].links.len()), (3, 2));
        assert_eq!(t.diagnostics.limited_lines, 7 + 8);
        assert_eq!(t.entries[1].lines.len(), 1, "the next entry starts with fresh caps");
        assert!(t.diagnostics.truncated.is_none());
    }

    #[test]
    fn entry_byte_limit_drops_oversized_text() {
        let big = "x".repeat(200);
        let text = format!("E\tc\tHuge\ts\t{big}\nE\tc\tOk\ts\tok\nL\twhite\t{big}\nL\twhite\tshort\n");
        let t = limited(&text, ParseLimits { max_entry_bytes: 100, ..ParseLimits::default() });
        assert_eq!(t.entries.len(), 1, "an entry whose own fields pass the cap is skipped");
        assert_eq!(t.entries[0].name, "Ok");
        assert_eq!(t.entries[0].lines.len(), 1);
        assert_eq!(t.entries[0].lines[0].text, "short");
        assert_eq!(t.diagnostics.limited_lines, 2);
    }

    #[test]
    fn total_byte_limit_stops_the_parse() {
        let text: String = (0..100).map(|i| format!("E\tc\tn{i}\ts\tn{i}\nL\twhite\t{}\n", "y".repeat(50))).collect();
        let t = limited(&text, ParseLimits { max_total_bytes: 2000, ..ParseLimits::default() });
        assert!(!t.entries.is_empty() && t.entries.len() < 100);
        assert!(t.diagnostics.truncated.as_deref().is_some_and(|m| m.contains("size limit")));
    }

    #[test]
    fn category_limit_skips_extra_categories() {
        let t = RefTable::parse_with("V\t1\nC\ta\tA\nC\tb\tB\nE\ta\tX\ts\tx\nE\tb\tY\ts\ty\n", &ParseLimits { max_categories: 1, ..ParseLimits::default() }).unwrap();
        assert_eq!((t.categories.len(), t.entries.len()), (1, 1));
        assert_eq!(t.diagnostics.limited_lines, 1);
        assert_eq!(t.diagnostics.bad_lines, 1);
    }

    #[test]
    fn long_entries_end_in_a_truncation_notice() {
        let mut text = String::from("E\tc\tLong\ts\tlong\n");
        for i in 0..(MAX_DETAIL_LINES + 50) {
            text.push_str(&format!("L\twhite\tl{i}\n"));
        }
        text.push_str("K\tLong\n");
        let t = limited(&text, ParseLimits { max_entry_lines: usize::MAX, max_entry_bytes: usize::MAX, ..ParseLimits::default() });
        let lines = wrap_entry(&t.entries[0], 40);
        assert_eq!(lines.len(), MAX_DETAIL_LINES + 1);
        assert_eq!(lines.last().unwrap().plain(), TRUNCATION_NOTICE);
        assert!(lines.iter().all(|l| l.link.is_none()), "the links were cut off with the lines");
        let exact = wrap_line("a b c d", RefColour::White, 1);
        assert_eq!(exact.len(), 4);
        let (cut, flag) = wrap_line_limited("a b c d", RefColour::White, 1, 2);
        assert_eq!((cut.len(), flag), (2, true));
        let (whole, flag) = wrap_line_limited("a b", RefColour::White, 1, 2);
        assert_eq!((whole.len(), flag), (2, false));
    }

    #[test]
    fn wrapping_splits_multibyte_words_and_colours_inside_a_word() {
        let plain = |t: &str, w| wrap_line(t, RefColour::White, w).into_iter().map(|l| l.into_iter().map(|s| s.text).collect::<String>()).collect::<Vec<_>>();
        assert_eq!(plain("\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}", 2), ["\u{e9}\u{e9}", "\u{e9}\u{e9}", "\u{e9}"]);
        let l = wrap_line("ab\u{ff}c1cd ef", RefColour::White, 3);
        assert_eq!(l.len(), 3);
        assert_eq!(l[0], [RefSpan { text: "ab".into(), colour: RefColour::White }, RefSpan { text: "c".into(), colour: RefColour::Red }]);
        assert_eq!(l[1], [RefSpan { text: "d".into(), colour: RefColour::Red }]);
        assert_eq!(l[2], [RefSpan { text: "ef".into(), colour: RefColour::Red }]);
    }

    #[test]
    fn wrapped_entries_are_cached_by_entry_and_width() {
        let mut p = panel();
        p.set_layout(20, 3);
        p.select_row(0);
        let first = Arc::clone(&p.detail);
        p.follow_link(0);
        assert!(p.back());
        assert!(Arc::ptr_eq(&first, &p.detail), "going back reuses the wrapped lines");
        p.set_layout(30, 3);
        assert!(!Arc::ptr_eq(&first, &p.detail));
        p.set_layout(20, 3);
        assert!(Arc::ptr_eq(&first, &p.detail), "a width seen before is not wrapped again");
        for w in 5..40 {
            p.set_layout(w, 3);
        }
        assert!(p.wrapped.len() <= WRAP_CACHE_ENTRIES);
    }

    #[test]
    fn ninety_thousand_entries_parse_and_search() {
        let mut text = String::with_capacity(14_000_000);
        text.push_str("V\t1\nC\ta\tAlpha\nC\tb\tBeta\n");
        for i in 0..90_000u32 {
            let cat = if i % 3 == 0 { "a" } else { "b" };
            text.push_str(&format!("E\t{cat}\tItem {i:05}\tgeneric subtitle {i}\titem {i:05} generic subtitle {i} token{}\n", i % 1000));
            text.push_str("L\tgrey\tA description line that is long enough to need wrapping when the detail pane is narrow\n");
            text.push_str("L\tgold\tA second line\nK\tItem 00000\n");
        }
        let start = Instant::now();
        let t = RefTable::parse(&text).unwrap();
        let parsed = start.elapsed();
        assert_eq!(t.entries.len(), 90_000);
        let start = Instant::now();
        let all = t.search("", None);
        let hits = t.search("token999", None);
        let words = t.search("generic 04242", Some(0));
        let searched = start.elapsed();
        assert_eq!(all.len(), 90_000);
        assert_eq!(hits.len(), 90);
        assert_eq!(words.len(), 1);
        assert_eq!(t.find_entry("item 00007"), Some(7));
        eprintln!("ref_panel 90k entries ({} bytes): parse {parsed:?}, three searches {searched:?}", text.len());
    }

    #[test]
    fn list_row_columns_fit_long_titles_and_subtitles_without_overlap() {
        let w = |s: &str| s.chars().count() as f32 * 8.;
        let row_w = 360.;
        let gap = 10.;
        for (name, subtitle) in [
            ("Albrecht's Revenge", "Unique Chain Mail, level 4"),
            ("Aerin Nexus", "Unique Gnarled Staff, level 100"),
            ("An Extremely Long Unique Item Name That Exceeds Half The Row", "Unique Ceremonial Two-Handed Battle Axe, level 120"),
            ("Short", "Unique Very Long Base Item Class Description, level 99"),
            ("Very Long Entry Title With Tiny Subtitle", "Tier 1"),
            ("Short", "Brief"),
        ] {
            let cols = fit_list_row(name, subtitle, row_w, gap, &w);
            let name_px = w(&cols.name);
            let sub_px = w(&cols.subtitle);
            assert!(name_px <= cols.name_w, "{name:?}: {name_px} > {}", cols.name_w);
            assert!(sub_px <= cols.sub_w, "{subtitle:?}: {sub_px} > {}", cols.sub_w);
            assert!(cols.name_w + gap <= cols.sub_x + 0.01, "gap preserved");
            assert!(cols.sub_x + cols.sub_w <= row_w + 0.01, "row width respected");
            let sub_left = cols.sub_x + (cols.sub_w - sub_px);
            assert!(name_px + gap <= sub_left + 0.01, "{name:?} / {subtitle:?}: {name_px} + {gap} > {sub_left}");
        }
        let no_sub = fit_list_row("Only A Very Long Title Without Any Subtitle At All", "", row_w, gap, &w);
        assert!(no_sub.subtitle.is_empty());
        assert!(w(&no_sub.name) <= row_w);
    }

    #[test]
    fn classic_ui_mode_clamps_ref_panel_inside_800x600_and_pillarboxed_1600x900() {
        for (output, vp, expect_size) in [
            ([800., 600.], Rect::new(0., 0., 800., 600.), [CLASSIC_MAX_W, CLASSIC_MAX_H]),
            ([1600., 900.], Rect::new(200., 0., 1200., 900.), [CLASSIC_MAX_W * 1.5, CLASSIC_MAX_H * 1.5]),
        ] {
            let mode = UiMode::classic(vp, UiMode::CLASSIC_REF_SIZE);
            let l = RefPanelLayout::new_in_mode(mode, output, PanelScale::Hd);
            assert_eq!(RefPanelLayout::window_rect(mode, output, PanelScale::Hd), l.window);
            assert!(l.window.x >= vp.x && l.window.right() <= vp.right(), "{output:?}: {:?} outside {vp:?}", l.window);
            assert!(l.window.y >= vp.y && l.window.bottom() <= vp.bottom(), "{output:?}: {:?} outside {vp:?}", l.window);
            assert_eq!((l.window.w, l.window.h), (expect_size[0], expect_size[1]));
            let em = crate::text::em_px(units::TEXT_PT * l.k / mode.scale(), mode.scale());
            assert!(em >= 12., "legible classic em {em} at {output:?}");
            for r in [
                l.title_bar, l.close, l.search_label, l.search, l.back, l.list_pane, l.list.rect,
                l.list_prev, l.list_page, l.list_next, l.detail_area, l.detail, l.detail_bar,
                l.detail_prev, l.detail_page, l.detail_next, l.status,
            ] {
                assert!(r.x >= l.window.x && r.right() <= l.window.right() + 0.01 && r.y >= l.window.y && r.bottom() <= l.window.bottom() + 0.01, "{r:?} outside {:?}", l.window);
            }
            for &tab in &l.category_tabs {
                assert!(tab.x >= l.window.x && tab.right() <= l.window.right() + 0.01 && tab.y >= l.window.y && tab.bottom() <= l.window.bottom() + 0.01);
            }
            assert!(l.visible_lines() >= 17, "enough visible detail lines in classic: {}", l.visible_lines());
        }
    }

    #[test]
    fn classic_ui_mode_draws_vector_chrome_and_handles_clicks_inside_pillarboxed_viewport() {
        let mut h = Harness::new();
        h.assets.insert_sheet(crate::mod_panel::CHROME_WINDOW_SHEET, crate::assets::Sheet::solid("hd_window", 256, 256, 1, [90, 80, 70, 255]));
        let vp = Rect::new(200., 0., 1200., 900.);
        let classic = UiMode::classic(vp, UiMode::CLASSIC_REF_SIZE);
        let mut p = panel();
        let l = RefPanelLayout::new_in_mode_with_categories(classic, [1200., 900.], PanelScale::Hd, p.table().categories.len() + 1);

        let mut draw_classic = |p: &mut RefPanelState, inp: &Input| -> (crate::draw::DrawList, RefFrame, bool) {
            let mut f = RefFrame::default();
            let mut consumed = false;
            let list = h.frame(inp, 1600, 900, |ui| {
                ui.set_mode(classic);
                f = p.draw(ui);
                consumed = ui.consumed;
            });
            (list, f, consumed)
        };

        let (list, f, _) = draw_classic(&mut p, &idle());
        assert_eq!(f.window, Some(l.window));
        assert!(
            list.quads.iter().all(|q| !matches!(&q.tex, crate::draw::Tex::Sheet(s) if s.name == "hd_window")),
            "classic ref panel uses vector chrome fallback when HD sprite is absent in classic mode"
        );
        assert!(list.quads.iter().any(|q| q.tint == p.theme.border), "gold border drawn");

        let row1 = l.list.slot_rect(1).center();
        let (_, f1, c1) = draw_classic(&mut p, &press_at(row1));
        let (_, f2, c2) = draw_classic(&mut p, &release_at(row1));
        assert!(f1.consumed && f2.consumed && c1 && c2);
        assert_eq!(p.selected_entry(), Some(1));

        let tab1 = l.category_tabs[1].center();
        draw_classic(&mut p, &press_at(tab1));
        draw_classic(&mut p, &release_at(tab1));
        assert_eq!(p.category(), Some(0));

        let (_, f_out, c_out) = draw_classic(&mut p, &Input { cursor: [40., 450.], ..Default::default() });
        assert!(!f_out.consumed && !c_out);

        draw_classic(&mut p, &press_at(l.close.center()));
        draw_classic(&mut p, &release_at(l.close.center()));
        assert!(!p.is_open());
    }

    fn rects_overlap(a: Rect, b: Rect) -> bool {
        a.x < b.right() - 0.01 && b.x < a.right() - 0.01 && a.y < b.bottom() - 0.01 && b.y < a.bottom() - 0.01
    }

    fn assert_layout_non_overlapping(l: &RefPanelLayout) {
        let mut boxes = vec![
            ("close", l.close),
            ("search_label", l.search_label),
            ("search", l.search),
            ("back", l.back),
            ("list_pane", l.list_pane),
            ("detail_area", l.detail_area),
            ("list_prev", l.list_prev),
            ("list_page", l.list_page),
            ("list_next", l.list_next),
            ("detail_prev", l.detail_prev),
            ("detail_page", l.detail_page),
            ("detail_next", l.detail_next),
            ("status", l.status),
        ];
        for (i, &tab) in l.category_tabs.iter().enumerate() {
            boxes.push((if i == 0 { "tab_all" } else { "tab" }, tab));
        }
        for (_, r) in &boxes {
            assert!(r.w > 0. && r.h > 0., "non-empty rect {r:?}");
            assert!(
                r.x >= l.window.x - 0.01 && r.right() <= l.window.right() + 0.01 && r.y >= l.window.y - 0.01 && r.bottom() <= l.window.bottom() + 0.01,
                "{r:?} outside {:?}", l.window
            );
        }
        for i in 0..boxes.len() {
            for j in (i + 1)..boxes.len() {
                assert!(!rects_overlap(boxes[i].1, boxes[j].1), "{} {:?} overlaps {} {:?}", boxes[i].0, boxes[i].1, boxes[j].0, boxes[j].1);
            }
        }
        assert!(!rects_overlap(l.detail, l.detail_bar), "detail overlaps detail_bar");
    }

    #[test]
    fn hd_layout_matches_canonical_dimensions_rows_lines_and_single_tab_row() {
        for (screen, expect_w, expect_h, expect_y) in [
            ([3840., 2160.], 2800., 1660., 80.),
            ([1920., 1080.], 1400., 830., 40.),
        ] {
            let l = RefPanelLayout::new_in_mode_with_categories(UiMode::Hd, screen, PanelScale::Hd, 11);
            assert_eq!(RefPanelLayout::window_rect(UiMode::Hd, screen, PanelScale::Hd), l.window);
            assert_eq!((l.window.w, l.window.h, l.window.y), (expect_w, expect_h, expect_y));
            assert_eq!(l.list.page_rows(), 22, "22 list rows at {screen:?}");
            assert_eq!(l.list.drawn_rows(), 22, "exact 22 drawn rows at {screen:?}");
            assert_eq!(l.visible_lines(), 27, "27 detail lines at {screen:?}");
            assert_eq!(l.category_tabs.len(), 11);
            assert!(l.category_tabs.iter().all(|t| (t.y - l.category_tabs[0].y).abs() < 0.01), "11 tabs fit on 1 row in HD");
            assert!(l.back.x > l.search.right() && (l.back.y - l.search.y).abs() < 0.01, "Back is top-right across from Search");
            assert_layout_non_overlapping(&l);
        }
    }

    #[test]
    fn classic_16x9_widescreen_and_4x3_layouts_scale_and_wrap_tabs_cleanly() {
        for (vp, ref_sz, expect_rows_in_tabs) in [
            (Rect::new(0., 0., 1066., 600.), [1066., 600.], 1usize),
            (Rect::new(0., 0., 1920., 1080.), [1066., 600.], 1usize),
            (Rect::new(0., 0., 800., 600.), [800., 600.], 2usize),
            (Rect::new(200., 0., 1200., 900.), [800., 600.], 2usize),
        ] {
            let mode = UiMode::classic(vp, ref_sz);
            let l = RefPanelLayout::new_in_mode_with_categories(mode, [vp.w, vp.h], PanelScale::Hd, 11);
            assert_eq!(RefPanelLayout::window_rect(mode, [vp.w, vp.h], PanelScale::Hd), l.window);
            assert!(l.window.x >= vp.x && l.window.right() <= vp.right() && l.window.y >= vp.y && l.window.bottom() <= vp.bottom());
            if ref_sz[0] > 800. {
                assert!(l.window.w > CLASSIC_MAX_W * mode.scale(), "widescreen classic expands beyond 760 ref-px");
            }
            let mut ys: Vec<i32> = l.category_tabs.iter().map(|t| t.y.round() as i32).collect();
            ys.sort();
            ys.dedup();
            assert_eq!(ys.len(), expect_rows_in_tabs, "tab row count for {ref_sz:?} in {vp:?}");
            if expect_rows_in_tabs == 2 {
                let row0_count = l.category_tabs.iter().filter(|t| t.y.round() as i32 == ys[0]).count();
                let row1_count = l.category_tabs.iter().filter(|t| t.y.round() as i32 == ys[1]).count();
                assert_eq!((row0_count, row1_count), (6, 5), "balanced 6+5 wrap for 11 tabs");
            }
            assert!((15..=18).contains(&l.list.page_rows()), "classic list rows: {}", l.list.page_rows());
            assert!((17..=20).contains(&l.visible_lines()), "classic detail lines: {}", l.visible_lines());
            let em = crate::text::em_px(units::TEXT_PT * l.k / mode.scale(), mode.scale());
            assert!(em >= 12., "legible classic em {em}");
            assert_layout_non_overlapping(&l);
            assert_eq!(l.hit([vp.x - 10., vp.y + 10.], 0), RefHit::None);
            assert_eq!(l.hit(l.category_tabs[3].center(), 0), RefHit::CategoryTab(3));
        }
    }

    #[test]
    fn auto_open_welcome_pages_fallback_and_state_preservation() {
        let with_welcome = RefTable::parse("V\t1\nC\titems\tItems\nC\tpage\tPages\nE\titems\tSword\tweapon\tsword\nL\tgold\tSword\nE\tpage\twElCoMe\tguide\twelcome\nL\tgold\tWelcome\nK\tSword\n").unwrap();
        let mut p = RefPanelState::new("Guide", Arc::new(with_welcome));
        p.open();
        assert_eq!(p.selected_entry(), Some(1), "auto-selects case-insensitive Welcome");
        assert_eq!(p.scroll(), 0);
        assert_eq!(p.list().selected(), Some(1));

        let with_pages = RefTable::parse("V\t1\nC\titems\tItems\nC\tpage\tPages\nE\titems\tSword\tweapon\tsword\nL\tgold\tSword\nE\tpage\tOverview\tguide\toverview\nL\tgold\tOverview\n").unwrap();
        let mut p2 = RefPanelState::new("Guide", Arc::new(with_pages));
        p2.open();
        assert_eq!(p2.selected_entry(), Some(1), "falls back to first entry in Pages category");

        let plain = RefTable::parse("V\t1\nC\titems\tItems\nE\titems\tAlpha\tsub\talpha\nL\tgold\tAlpha\nE\titems\tBeta\tsub\tbeta\nL\tgold\tBeta\n").unwrap();
        let mut p3 = RefPanelState::new("Guide", Arc::new(plain));
        p3.open();
        assert_eq!(p3.selected_entry(), Some(0), "falls back to entry 0");

        let mut text = String::from("V\t1\nC\ta\tAlpha\nC\tb\tBeta\n");
        for i in 0..50 {
            text.push_str(&format!("E\ta\tItem {i}\tsub\titem {i} common\n"));
            for l in 0..40 {
                text.push_str(&format!("L\twhite\tline {l} of item {i}\n"));
            }
            text.push_str(&format!("K\tItem {}\n", (i + 1) % 50));
        }
        let mut state = RefPanelState::new("Ref", Arc::new(RefTable::parse(&text).unwrap()));
        state.open();
        state.set_layout(60, 10);
        state.set_category(Some(0));
        state.set_query("common");
        assert!(state.turn_list_page(1));
        state.select_row(22);
        state.scroll_detail(7);
        assert_eq!(state.follow_link(0), LinkOutcome::Followed);
        state.scroll_detail(5);
        state.close();
        state.open();
        assert_eq!(state.category(), Some(0));
        assert_eq!(state.query(), "common");
        assert_eq!(state.selected_entry(), Some(23));
        assert_eq!(state.scroll(), 5);
        assert_eq!(state.list_page(), 1);
        assert!(state.can_back());
        assert!(state.back());
        assert_eq!((state.selected_entry(), state.scroll()), (Some(22), 7));
    }

    #[test]
    fn search_hit_jump_and_gutter_marker_skip_links_and_header() {
        let mut text = String::from("V\t1\nC\tc\tCat\nE\tc\tLong\tsub\tlong alpha beta see also target\n");
        for i in 0..40 {
            let body = match i {
                3 => "early alpha only",
                25 => "deep alpha and beta together",
                _ => "filler text",
            };
            text.push_str(&format!("L\twhite\t{body}\n"));
        }
        text.push_str("K\tTarget alpha beta\nE\tc\tTarget alpha beta\tsub\ttarget\nL\twhite\tSee also target\n");
        let mut p = RefPanelState::new("Ref", Arc::new(RefTable::parse(&text).unwrap()));
        p.open();
        p.set_layout(80, 10);

        p.set_query("early");
        p.select_row(0);
        assert_eq!(p.scroll(), 0, "hit < visible_lines stays at scroll 0");

        p.set_query("alpha beta");
        p.select_row(0);
        let q = RefQuery::parse("alpha beta");
        assert_eq!(first_matching_line_mode(p.detail(), &q), Some((25, true)));
        assert_eq!(p.scroll(), 23, "hit >= visible_lines jumps to hit - 2");
        assert!(!line_matches_query(p.detail(), 3, &q, true), "all-word mode skips single-word line");
        assert!(line_matches_query(p.detail(), 25, &q, true));

        let link_idx = p.detail().iter().position(|l| l.link.is_some()).unwrap();
        let header_idx = link_idx - 1;
        assert_eq!(p.detail()[header_idx].plain(), SEE_ALSO_HEADER);
        assert!(!line_matches_query(p.detail(), link_idx, &q, true), "link line never gets search marker");
        assert!(!line_matches_query(p.detail(), header_idx, &RefQuery::parse("see also"), true), "See also header never gets search marker");
        assert_eq!(first_matching_line_mode(p.detail(), &RefQuery::parse("see also")), None);

        let any_q = RefQuery::parse("early nonexistent");
        assert_eq!(first_matching_line_mode(p.detail(), &any_q), Some((3, false)));
        assert!(line_matches_query(p.detail(), 3, &any_q, false));
    }

    #[test]
    fn dual_pagination_footers_and_wheel_semantics() {
        let mut text = String::from("V\t1\nC\tc\tCat\n");
        for i in 0..60 {
            text.push_str(&format!("E\tc\tEntry {i:02}\tsub {i}\tentry {i:02}\n"));
            for l in 0..80 {
                text.push_str(&format!("L\twhite\tline {l} of {i}\n"));
            }
        }
        let mut p = RefPanelState::new("Ref", Arc::new(RefTable::parse(&text).unwrap()));
        p.open();
        let layout = RefPanelLayout::new_in_mode_with_categories(UiMode::Hd, [1920., 1080.], PanelScale::Hd, 2);
        let width_of: &dyn Fn(&str) -> f32 = &|s| s.chars().count() as f32 * 9.;
        let click = |p: &mut RefPanelState, at: [f32; 2], t: f64| {
            p.pointer(&layout, &press_at(at), t, width_of);
            p.pointer(&layout, &release_at(at), t + 0.01, width_of)
        };
        p.pointer(&layout, &idle(), 0., width_of);
        assert_eq!(p.list_page_text(), "All: 60 entries. Page 1 of 3");
        assert_eq!(p.list_first_row(), 0);

        click(&mut p, layout.list_next.center(), 1.);
        assert_eq!((p.list_page(), p.list_first_row()), (1, 22));
        click(&mut p, layout.list_next.center(), 2.);
        assert_eq!((p.list_page(), p.list_first_row()), (2, 44));
        assert_eq!(p.list_page_text(), "All: 60 entries. Page 3 of 3");
        click(&mut p, layout.list_prev.center(), 3.);
        assert_eq!((p.list_page(), p.list_first_row()), (1, 22));

        let list_wheel_up = Input { cursor: layout.list_pane.center(), wheel: 1, dt: 0.016, ..Default::default() };
        assert!(p.pointer(&layout, &list_wheel_up, 4., width_of));
        assert_eq!((p.list_page(), p.list_first_row()), (0, 0));

        let detail_wheel_dn = Input { cursor: layout.detail.center(), wheel: -1, dt: 0.016, ..Default::default() };
        assert!(p.pointer(&layout, &detail_wheel_dn, 5., width_of));
        assert_eq!(p.scroll(), WHEEL_LINES as usize);

        click(&mut p, layout.detail_next.center(), 6.);
        assert_eq!(p.scroll(), WHEEL_LINES as usize + layout.visible_lines());
        click(&mut p, layout.detail_prev.center(), 7.);
        assert_eq!(p.scroll(), WHEEL_LINES as usize);

        let chrome_wheel = Input { cursor: layout.title_bar.center(), wheel: -2, dt: 0.016, ..Default::default() };
        let (page_before, scroll_before) = (p.list_page(), p.scroll());
        assert!(p.pointer(&layout, &chrome_wheel, 8., width_of), "wheel on chrome is consumed");
        assert_eq!((p.list_page(), p.scroll()), (page_before, scroll_before));

        let outside_wheel = Input { cursor: [2., 2.], wheel: -1, dt: 0.016, ..Default::default() };
        assert!(!p.pointer(&layout, &outside_wheel, 9., width_of));

        p.set_query("entry 00");
        assert_eq!(p.list_page_text(), "All, \"entry 00\": 1 entry. Page 1 of 1");
        p.set_query("nomatchxyz");
        assert_eq!(p.list_page_text(), "All, \"nomatchxyz\": nothing found.");
    }

    #[test]
    fn default_parse_limits_handle_large_entries_without_dropping() {
        let mut text = String::from("V\t1\nC\tc\tCat\nE\tc\tLarge\tsub\tlarge\n");
        let line_payload = "x".repeat(80);
        for _ in 0..512 {
            text.push_str(&format!("L\twhite\t{line_payload}\n"));
        }
        for i in 0..150 {
            text.push_str(&format!("K\tTarget {i}\n"));
        }
        let t = RefTable::parse(&text).expect("large entry parses");
        assert_eq!(t.diagnostics.limited_lines, 0);
        assert_eq!(t.entries[0].lines.len(), 512);
        assert_eq!(t.entries[0].links.len(), 150);
    }

    #[test]
    fn canonical_colour_palette_matches_hd_tooltips() {
        let rgb = |c: RefColour| -> [u8; 3] {
            let rgba = c.rgba();
            [(rgba[0] * 255.).round() as u8, (rgba[1] * 255.).round() as u8, (rgba[2] * 255.).round() as u8]
        };
        assert_eq!(rgb(RefColour::White), [240, 240, 240]);
        assert_eq!(rgb(RefColour::Green), [0, 252, 0]);
        assert_eq!(rgb(RefColour::Grey), [148, 148, 148]);
        assert_eq!(rgb(RefColour::Blue), [110, 110, 255]);
        assert_eq!(rgb(RefColour::Red), [252, 70, 70]);
        assert_eq!(rgb(RefColour::Purple), [192, 128, 242]);
        assert_eq!(rgb(RefColour::Tan), [204, 195, 176]);
        assert_eq!(rgb(RefColour::Gold), [199, 179, 119]);
        assert_eq!(rgb(RefColour::Orange), [255, 168, 0]);
        assert_eq!(rgb(RefColour::Yellow), [255, 255, 100]);
        assert_eq!(
            [(SELECTED_ROW_COLOR[0] * 255.).round() as u8, (SELECTED_ROW_COLOR[1] * 255.).round() as u8, (SELECTED_ROW_COLOR[2] * 255.).round() as u8],
            [255, 215, 80]
        );
    }
}
