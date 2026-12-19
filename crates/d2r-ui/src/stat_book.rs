//! Scrollable stat book panel: a paged, scrollable view of character statistics and their breakdowns.
//!
//! The book is data: a `statbook.txt` (tab separated records) names pages, sections and rows, and an "All Stats" list.
//! The panel is a set of folder tabs over the character sheet: tab 0 is the host's own character sheet (see
//! `character_panel`), tabs `1..=pages` are the book's pages and the last tab is All Stats with a live search. This module
//! is pure CPU: it parses the book, fills rows from a [`StatProvider`], keeps the tab, scroll and search state, and
//! hands the host layout and render snapshots; the host draws them and feeds [`Input`] and [`Key`]s back.
//!
//! A plain game book is embedded ([`DEFAULT_BOOK`]); a mod supplies its own text through
//! [`StatBookState::from_mod_text`] or [`StatBookState::load_book_text`].
//!
//! Book format (one record per line, fields separated by a tab, lines starting with `#` are comments):
//!
//! ```text
//! statbook<TAB>1
//! page<TAB>id<TAB>Title
//! section<TAB>Heading
//! row<TAB>label<TAB>stat[,stat]<TAB>format<TAB>tone<TAB>cap<TAB>base[,base]<TAB>h|f
//! group<TAB>key<TAB>Heading
//! all<TAB>stat|range|value|avoid<TAB>stat[,stat[,stat]]<TAB>key<TAB>english
//! ```
use crate::draw::Rect;
use crate::search_list::{Key, ListEvent, ListGeometry, VirtualSearchList, WHEEL_ROWS};
use crate::ui::Input;
use std::collections::HashMap;
use std::fmt;

/// Pseudo stat id the host is asked for by a `block` row: the chance to block as the game rolls it, not a stat.
pub const BLOCK_RATE_STAT: u16 = 0xffff;
/// The All Stats search text is trimmed and cut to this many characters.
pub const MAX_QUERY_CHARS: usize = 32;
/// A `value` All Stats row keeps its stat as 100 plus the bonus: hidden at 0 and at this base.
pub const VALUE_BASE: i32 = 100;
/// Label of the first tab (the host's own character sheet) until [`StatBookState::set_labels`].
pub const SHEET_TAB_LABEL: &str = "Character";
/// Label of the last tab until [`StatBookState::set_labels`].
pub const ALL_STATS_TAB_LABEL: &str = "All Stats";

/// The embedded plain game book (pages, sections, rows and the All Stats groups).
pub const DEFAULT_BOOK: &str = r##"statbook	1
page	attributes	Attributes
section	Attributes
row	Strength	0	%d	w	-	-	h
row	Dexterity	2	%d	w	-	-	h
row	Vitality	3	%d	w	-	-	h
row	Energy	1	%d	w	-	-	h
section	Pools
row	Life	7	%d	r	-	-	h
row	Mana	9	%d	b	-	-	h
row	Stamina	11	%d	y	-	-	h
row	Defense	31	%d	w	-	-	h
page	offense	Offense
section	Damage
row	Enhanced Damage	17	%+d%%	w	-	-	h
row	Attack Rating	119	%+d%%	w	-	-	h
row	Adds Fire Damage	48,49	%d-%d	r	-	-	f
row	Adds Lightning Damage	50,51	%d-%d	y	-	-	f
row	Adds Cold Damage	54,55	%d-%d	b	-	-	f
row	Adds Poison Damage	57,58	%d-%d	p	-	-	f
row	Damage to Demons	121	%+d%%	w	-	-	h
row	Damage to Undead	122	%+d%%	w	-	-	h
section	Strikes
row	Crushing Blow	136	%d%%	w	-	-	h
row	Deadly Strike	141	%d%%	w	-	-	h
row	Open Wounds	135	%d%%	w	-	-	h
row	Piercing Attack	156	%d%%	w	-	-	h
row	Ignore Target's Defense	115	yesno	w	-	-	f
row	Target Defense	116	%d%%	w	-	-	h
section	On Hit
row	Slows Target by	150	%d%%	w	-	-	h
row	Hit Causes Monster to Flee	112	%d%%	w	-	-	f
row	Prevent Monster Heal	117	yesno	w	-	-	h
row	Hit Blinds Target	113	%+d	w	-	-	h
row	Freezes Target	134	%+d	b	-	-	h
section	Speed
row	Increased Attack Speed	93	%d%%	w	-	-	h
row	Attack Speed from Skills	68	%+d%%	gold	-	-100	f
page	spells	Spells
section	Spell Damage
row	Fire Spell Damage	329	%+d%%	r	-	-	h
row	Lightning Spell Damage	330	%+d%%	y	-	-	h
row	Cold Spell Damage	331	%+d%%	b	-	-	h
row	Poison Spell Damage	332	%+d%%	p	-	-	h
row	Physical/Magic Spell Damage	357	%+d%%	m	-	-	f
section	Enemy Resistance
row	Enemy Fire Resistance	333	-%d%%	r	-	-	h
row	Enemy Lightning Resistance	334	-%d%%	y	-	-	f
row	Enemy Cold Resistance	335	-%d%%	b	-	-	h
row	Enemy Poison Resistance	336	-%d%%	p	-	-	f
row	Enemy Physical/Magic Resistance	358	-%d%%	m	-	-	f
section	Casting
row	Faster Cast Rate	105	%d%%	w	-	-	h
page	defense	Defense
section	Avoidance
row	Chance to Avoid Damage	339	%d%%	w	-	-	h
row	Chance to Dodge Melee	338	%d%%	w	-	-	h
row	Chance to Evade Missiles	340	%d%%	w	-	-	f
row	Chance to Block	20	block	w	-	-	h
row	Faster Block Rate	102	%d%%	w	-	-	h
row	Faster Hit Recovery	99	%d%%	w	-	-	h
section	Armor
row	Enhanced Defense	16	%+d%%	w	-	-	h
row	Defense vs. Missile	32	%+d	w	-	-	h
row	Defense vs. Melee	33	%+d	w	-	-	h
row	Defense from Skills	171	%+d%%	w	-	-	h
section	Damage Taken
row	Physical Damage Reduced by	34	%d	w	-	-	f
row	Magic Damage Reduced by	35	%d	w	-	-	f
row	Cannot Be Frozen	153	yesno	b	-	-	h
row	Half Freeze Duration	118	yesno	b	-	-	h
section	Thorns
row	Attacker Takes Damage	78	%d	w	-	-	h
row	Attacker Takes Lightning Damage	128	%d	y	-	-	f
page	resist	Resistances
section	Resistances (before the difficulty penalty)
row	Fire Resistance	39,40	%d%% (max %d%%)	r	75+40<=95	0,75	f
row	Cold Resistance	43,44	%d%% (max %d%%)	b	75+44<=95	0,75	f
row	Lightning Resistance	41,42	%d%% (max %d%%)	y	75+42<=95	0,75	f
row	Poison Resistance	45,46	%d%% (max %d%%)	p	75+46<=95	0,75	f
row	Magic Resistance	37,38	%d%% (max %d%%)	m	75+38<=95	0,75	f
row	Physical Resistance	36	%d%% (max 50%%)	w	50	-	f
section	Absorb
row	Fire Absorb	142,143	%d%% / %d	r	-	-	f
row	Cold Absorb	148,149	%d%% / %d	b	-	-	f
row	Lightning Absorb	144,145	%d%% / %d	y	-	-	f
row	Magic Absorb	146,147	%d%% / %d	m	-	-	f
section	Other
row	Curse Resistance	109	%d%%	w	-	-	h
row	Poison Length Reduced by	110	%d%%	p	-	-	f
page	skills	Skills & Procs
section	Skill Levels
row	All Skills	127	%+d	blue	-	-	h
row	Class Skill Levels	83:c	%+d	blue	-	-	h
page	utility	Utility
section	Life & Mana
row	Life Stolen per Hit	60	%d%%	r	-	-	h
row	Mana Stolen per Hit	62	%d%%	b	-	-	h
row	Life after each Kill	86	%+d	w	-	-	h
row	Mana after each Kill	138	%+d	w	-	-	h
row	Replenish Life	74	%+d	w	-	-	h
row	Regenerate Mana	27	%d%%	w	-	-	h
row	Damage Taken Goes to Mana	114	%d%%	w	-	-	f
row	Maximum Life	76	%+d%%	w	-	-	h
section	Movement
row	Faster Run/Walk	96	%d%%	w	-	-	h
row	Movement Speed from Skills	67	%+d%%	gold	-	-100	f
section	Finding
row	Magic Find	80	%d%%	w	-	-	h
row	Gold Find	79	%d%%	w	-	-	h
row	Experience Gained	85	%+d%%	w	-	-	h
row	Light Radius	89	%+d	w	-	-	h
row	Reduced Vendor Prices	87	%d%%	w	-	-	h
group	AdvStatsGroupOffense	Offense
all	stat	25	-	-
all	stat	119	-	-
all	range	48,49	AdvStatsAddsFire	Adds %d-%d Fire Damage
all	range	50,51	AdvStatsAddsLightning	Adds %d-%d Lightning Damage
all	range	54,55	AdvStatsAddsCold	Adds %d-%d Cold Damage
all	range	52,53	AdvStatsAddsMagic	Adds %d-%d Magic Damage
all	stat	136	-	-
all	stat	141	-	-
all	stat	135	-	-
all	stat	156	-	-
all	stat	115	-	-
all	stat	116	-	-
all	stat	120	-	-
all	stat	121	-	-
all	stat	122	-	-
all	stat	81	-	-
all	stat	117	-	-
all	stat	108	-	-
all	stat	134	-	-
all	stat	150	-	-
all	stat	112	-	-
all	stat	113	-	-
all	stat	164	-	-
group	AdvStatsGroupSpell	Spell Damage
all	stat	329	-	-
all	stat	333	-	-
all	stat	330	-	-
all	stat	334	-	-
all	stat	331	-	-
all	stat	335	-	-
all	stat	332	-	-
all	stat	336	-	-
group	AdvStatsGroupDefense	Defense
all	avoid	338,339,340	-	-
all	stat	171	-	-
all	stat	33	-	-
all	stat	32	-	-
all	stat	182	-	-
all	stat	36	-	-
all	stat	34	-	-
all	stat	35	-	-
all	stat	109	-	-
all	stat	110	-	-
all	stat	153	-	-
all	stat	118	-	-
all	stat	131	-	-
all	stat	78	-	-
all	stat	128	-	-
group	AdvStatsGroupResist	Resistances
all	stat	39	-	-
all	stat	40	-	-
all	stat	41	-	-
all	stat	42	-	-
all	stat	43	-	-
all	stat	44	-	-
all	stat	45	-	-
all	stat	46	-	-
all	stat	37	-	-
all	stat	38	-	-
all	stat	142	-	-
all	stat	143	-	-
all	stat	144	-	-
all	stat	145	-	-
all	stat	148	-	-
all	stat	149	-	-
all	stat	146	-	-
all	stat	147	-	-
group	AdvStatsGroupSpeed	Speed
all	stat	93	-	-
all	value	68	AdvStatsSkillAttackSpeed	%+d%% Attack Speed from Skills
all	stat	105	-	-
all	stat	99	-	-
all	stat	102	-	-
all	stat	96	-	-
all	value	67	AdvStatsSkillMoveSpeed	%+d%% Movement Speed from Skills
group	AdvStatsGroupLifeMana	Life & Mana
all	stat	60	-	-
all	stat	62	-	-
all	stat	76	-	-
all	stat	77	-	-
all	stat	74	-	-
all	stat	27	-	-
all	stat	86	-	-
all	stat	139	-	-
all	stat	138	-	-
all	stat	114	-	-
all	stat	28	-	-
all	stat	154	-	-
group	AdvStatsGroupSkills	Skills
all	stat	127	-	-
group	AdvStatsGroupOther	Other
all	stat	80	-	-
all	stat	79	-	-
all	stat	85	-	-
all	stat	87	-	-
all	stat	89	-	-
"##;

// ---- data model -------------------------------------------------------------------------------------------------------

/// Colour class of a value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tone {
    #[default]
    White,
    Grey,
    Red,
    Blue,
    Yellow,
    Purple,
    Magic,
    Gold,
    ItemBlue,
    Green,
}

impl Tone {
    pub const ALL: [Tone; 10] =
        [Tone::White, Tone::Grey, Tone::Red, Tone::Blue, Tone::Yellow, Tone::Purple, Tone::Magic, Tone::Gold, Tone::ItemBlue, Tone::Green];

    /// The tone a book names with `code` (`w r b y p m gold blue green`); Grey is only ever computed, never named.
    pub fn from_code(code: &str) -> Option<Tone> {
        Some(match code {
            "w" => Tone::White,
            "r" => Tone::Red,
            "b" => Tone::Blue,
            "y" => Tone::Yellow,
            "p" => Tone::Purple,
            "m" => Tone::Magic,
            "gold" => Tone::Gold,
            "blue" => Tone::ItemBlue,
            "green" => Tone::Green,
            _ => return None,
        })
    }

    /// A default straight-alpha colour of the tone; the host may map tones to its own palette instead.
    pub fn rgba(self) -> [f32; 4] {
        match self {
            Tone::White => [1., 1., 1., 1.],
            Tone::Grey => [0.59, 0.59, 0.59, 1.],
            Tone::Red => [1., 0.25, 0.25, 1.],
            Tone::Blue => [0.45, 0.62, 1., 1.],
            Tone::Yellow => [1., 1., 0.39, 1.],
            Tone::Purple => [0.64, 0.13, 0.99, 1.],
            Tone::Magic => [1., 0.66, 0., 1.],
            Tone::Gold => [0.78, 0.70, 0.47, 1.],
            Tone::ItemBlue => [0.41, 0.41, 1., 1.],
            Tone::Green => [0., 0.78, 0., 1.],
        }
    }
}

/// A stat a row reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatRef {
    pub id: u16,
    /// the player's class id is the stat's parameter (a class skills stat)
    pub class_param: bool,
}

/// The cap of a row's first value: `base`, plus the value of `stat` (0: none) with the sum cut at `max`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cap {
    pub base: i32,
    pub stat: u16,
    pub max: i32,
}

/// One stat row of a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub label: String,
    pub stat: [StatRef; 2],
    /// how many of `stat` are used (1 or 2)
    pub stats: u8,
    /// `%d`, `%+d` and `%%` only, or `yesno` / `block`
    pub format: String,
    pub colour: Tone,
    pub cap: Option<Cap>,
    /// added to each value before it is formatted
    pub base: [i32; 2],
    /// the row takes half a line (two half rows share one)
    pub half: bool,
}

impl Row {
    pub fn stat_refs(&self) -> &[StatRef] {
        &self.stat[..usize::from(self.stats).min(2)]
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Section {
    pub heading: String,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub id: String,
    pub title: String,
    pub sections: Vec<Section>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AllKind {
    /// one stat, the game's own line for it
    #[default]
    Stat,
    /// a minimum and a maximum stat: "Adds %d-%d Fire Damage"
    Range,
    /// a percent stat based on 100 (hidden at 0 and 100)
    Value,
    /// dodge / avoid / evade: one line when equal, else one line each
    Avoid,
}

/// One All Stats row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllRow {
    pub kind: AllKind,
    pub stat: [u16; 3],
    pub stats: u8,
    /// own text of a range / value row (`-`: none)
    pub key: String,
    pub english: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllGroup {
    pub key: String,
    pub heading: String,
    pub rows: Vec<AllRow>,
}

/// Where and why a book stopped parsing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// 1-based line
    pub line: usize,
    pub what: &'static str,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.what)
    }
}

impl std::error::Error for ParseError {}

/// A parsed book. A bad record stops the parse: `error` is set and what came before is kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Book {
    pub pages: Vec<Page>,
    pub all: Vec<AllGroup>,
    pub error: Option<ParseError>,
}

mod parse {
    pub fn int(s: &str) -> Option<i32> {
        let (neg, digits) = match s.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, s),
        };
        if digits.is_empty() {
            return None;
        }
        let mut n: i64 = 0;
        for b in digits.bytes() {
            if !b.is_ascii_digit() || n > 100_000_000 {
                return None;
            }
            n = n * 10 + i64::from(b - b'0');
        }
        let signed = if neg { -n } else { n };
        Some(signed as i32)
    }

    pub fn stat_id(s: &str) -> Option<u16> {
        int(s).and_then(|v| u16::try_from(v).ok())
    }
}

impl Book {
    /// Parses a book text (CRLF and LF lines, a leading byte order mark and `#` comment lines allowed).
    pub fn parse(text: &str) -> Book {
        let mut book = Book::default();
        let mut header = false;
        for (i, raw) in text.strip_prefix('\u{feff}').unwrap_or(text).split('\n').enumerate() {
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Err(what) = book.record(line, &mut header) {
                book.error = Some(ParseError { line: i + 1, what });
                break;
            }
        }
        book
    }

    /// The book of a mod's `statbook.txt` (a pure parse a host can run off the UI thread); a missing, unparsable or page-less text gives the plain book and the reason.
    pub fn from_mod_text(text: Option<&str>) -> (Book, Option<ParseError>) {
        let Some(text) = text else { return (Book::plain(), None) };
        match Book::parse_strict(text) {
            Ok(book) if !book.pages.is_empty() => (book, None),
            Ok(_) => (Book::plain(), Some(ParseError { line: 1, what: "the book has no page" })),
            Err(e) => (Book::plain(), Some(e)),
        }
    }

    /// The embedded plain game book.
    pub fn plain() -> Book {
        Book::parse(DEFAULT_BOOK)
    }

    /// Parses like [`Book::parse`] but hands back a book that parsed whole.
    pub fn parse_strict(text: &str) -> Result<Book, ParseError> {
        let mut book = Book::parse(text);
        match book.error.take() {
            Some(e) => Err(e),
            None => Ok(book),
        }
    }

    fn record(&mut self, line: &str, header: &mut bool) -> Result<(), &'static str> {
        let f: Vec<&str> = line.split('\t').collect();
        if !*header {
            if f.len() >= 2 && f[0] == "statbook" && f[1] == "1" {
                *header = true;
                return Ok(());
            }
            return Err("not a statbook 1 file");
        }
        match (f[0], f.len()) {
            ("page", 3) => self.pages.push(Page { id: f[1].into(), title: f[2].into(), sections: Vec::new() }),
            ("section", 2) => {
                let page = self.pages.last_mut().ok_or("section before a page")?;
                page.sections.push(Section { heading: f[1].into(), rows: Vec::new() });
            }
            ("row", 8) => {
                if self.pages.last().is_none_or(|p| p.sections.is_empty()) {
                    return Err("row before a section");
                }
                let row = Self::row(&f)?;
                if let Some(section) = self.pages.last_mut().and_then(|p| p.sections.last_mut()) {
                    section.rows.push(row);
                }
            }
            ("group", 3) => self.all.push(AllGroup { key: f[1].into(), heading: f[2].into(), rows: Vec::new() }),
            ("all", 5) => {
                let group = self.all.last_mut().ok_or("all row before a group")?;
                group.rows.push(Self::all_row(&f)?);
            }
            _ => return Err("unknown record"),
        }
        Ok(())
    }

    fn row(f: &[&str]) -> Result<Row, &'static str> {
        let ids: Vec<&str> = f[2].split(',').collect();
        if ids.len() > 2 {
            return Err("one or two stats");
        }
        let mut row = Row {
            label: f[1].into(),
            stat: [StatRef::default(); 2],
            stats: ids.len() as u8,
            format: f[3].into(),
            colour: Tone::White,
            cap: None,
            base: [0, 0],
            half: f[7] == "h",
        };
        for (k, &s) in ids.iter().enumerate() {
            let class_param = s.len() > 2 && s.ends_with(":c");
            let id = parse::stat_id(if class_param { &s[..s.len() - 2] } else { s }).ok_or("bad stat")?;
            row.stat[k] = StatRef { id, class_param };
        }
        row.colour = Tone::from_code(f[4]).ok_or("bad colour or cap")?;
        row.cap = Self::cap(f[5]).ok_or("bad colour or cap")?;
        if f[6] != "-" {
            let (first, second) = match f[6].split_once(',') {
                Some((a, b)) => (a, Some(b)),
                None => (f[6], None),
            };
            row.base[0] = parse::int(first).ok_or("bad base")?;
            if let Some(second) = second {
                row.base[1] = parse::int(second).ok_or("bad base")?;
            }
        }
        Ok(row)
    }

    /// `-` | `<n>` | `<n>+<id><=<max>`; the outer `None` is a bad text, the inner one no cap.
    fn cap(s: &str) -> Option<Option<Cap>> {
        if s == "-" {
            return Some(None);
        }
        let cap = match s.find('+') {
            None => Cap { base: parse::int(s)?, stat: 0, max: 0 },
            Some(plus) => {
                let le = s[plus..].find("<=")? + plus;
                let stat = parse::stat_id(&s[plus + 1..le]).filter(|&id| id > 0)?;
                Cap { base: parse::int(&s[..plus])?, stat, max: parse::int(&s[le + 2..])? }
            }
        };
        Some((cap.base >= 0).then_some(cap))
    }

    fn all_row(f: &[&str]) -> Result<AllRow, &'static str> {
        let mut row = AllRow {
            kind: match f[1] {
                "range" => AllKind::Range,
                "value" => AllKind::Value,
                "avoid" => AllKind::Avoid,
                _ => AllKind::Stat,
            },
            stat: [0; 3],
            stats: 0,
            key: f[3].into(),
            english: f[4].into(),
        };
        for piece in f[2].split(',') {
            if row.stats >= 3 {
                break;
            }
            row.stat[usize::from(row.stats)] = parse::stat_id(piece).ok_or("bad all stat")?;
            row.stats += 1;
        }
        Ok(row)
    }

    /// The tab (`page index + 1`) of the first themed page with a row of `stat`, if any.
    pub fn tab_of_stat(&self, stat: u16) -> Option<i32> {
        self.pages
            .iter()
            .position(|p| p.sections.iter().any(|s| s.rows.iter().any(|r| r.stat_refs().iter().any(|r| r.id == stat))))
            .map(|p| p as i32 + 1)
    }

    /// The first single-stat row that reads `stat`, whose label and format can describe it.
    pub fn row_of_stat(&self, stat: u16) -> Option<&Row> {
        self.pages
            .iter()
            .flat_map(|p| p.sections.iter())
            .flat_map(|s| s.rows.iter())
            .find(|r| r.stats == 1 && r.stat[0].id == stat && !r.stat[0].class_param)
    }

    /// The first multi-stat row referencing `stat` along with its slot index (`0` primary, `1` secondary).
    fn paired_row_of_stat(&self, stat: u16) -> Option<(&Row, usize)> {
        self.pages
            .iter()
            .flat_map(|p| p.sections.iter())
            .flat_map(|s| s.rows.iter())
            .find_map(|r| {
                (r.stats >= 2).then(|| {
                    r.stat_refs()
                        .iter()
                        .position(|s| s.id == stat && !s.class_param)
                        .map(|idx| (r, idx))
                })?
            })
    }
}

// ---- values -----------------------------------------------------------------------------------------------------------

/// Where the book gets its numbers and strings (the host's player, its string tables).
pub trait StatProvider {
    /// A stat as the character sheet reads it (shifted down already); `class_param` asks for the player's class parameter.
    /// The pseudo stat [`BLOCK_RATE_STAT`] asks for the chance to block.
    fn value(&self, stat: u16, class_param: bool) -> i32;

    /// The game's own item line for a stat with its value; `None` when the host has none.
    fn stat_text(&self, _stat: u16, _value: i32) -> Option<String> {
        None
    }

    /// The localized text for a string key, `english` when the host has none.
    fn text(&self, _key: &str, english: &str) -> String {
        english.to_string()
    }
}

impl<F: Fn(u16, bool) -> i32> StatProvider for F {
    fn value(&self, stat: u16, class_param: bool) -> i32 {
        self(stat, class_param)
    }
}

/// A plain map of values, stat lines and strings (tests, previews, offline tools).
#[derive(Clone, Debug, Default)]
pub struct StatMap {
    values: HashMap<(u16, bool), i32>,
    lines: HashMap<u16, String>,
    texts: HashMap<String, String>,
}

impl StatMap {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set(&mut self, stat: u16, value: i32) -> &mut Self {
        self.values.insert((stat, false), value);
        self
    }
    pub fn set_class(&mut self, stat: u16, value: i32) -> &mut Self {
        self.values.insert((stat, true), value);
        self
    }
    /// The finished line the game would show for `stat`.
    pub fn set_line(&mut self, stat: u16, line: &str) -> &mut Self {
        self.lines.insert(stat, line.to_string());
        self
    }
    pub fn set_text(&mut self, key: &str, text: &str) -> &mut Self {
        self.texts.insert(key.to_string(), text.to_string());
        self
    }
}

impl StatProvider for StatMap {
    fn value(&self, stat: u16, class_param: bool) -> i32 {
        self.values.get(&(stat, class_param)).copied().unwrap_or(0)
    }
    fn stat_text(&self, stat: u16, _value: i32) -> Option<String> {
        self.lines.get(&stat).cloned()
    }
    fn text(&self, key: &str, english: &str) -> String {
        self.texts.get(key).cloned().unwrap_or_else(|| english.to_string())
    }
}

// ---- filling rows and pages -------------------------------------------------------------------------------------------

/// printf-like fill of `pattern` with `values`: `%d`, `%+d` and `%%` only (the pattern comes from a data file, so it is
/// never a format string). A `%d` past the values prints 0; other `%` stay text.
pub fn fill(pattern: &str, values: &[i32]) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut next = 0;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '%' && chars.get(i + 1) == Some(&'%') {
            out.push('%');
            i += 2;
            continue;
        }
        let plus = c == '%' && chars.get(i + 1) == Some(&'+') && chars.get(i + 2) == Some(&'d');
        if plus || (c == '%' && chars.get(i + 1) == Some(&'d')) {
            let v = values.get(next).copied().unwrap_or(0);
            next += 1;
            if plus && v >= 0 {
                out.push('+');
            }
            out.push_str(&v.to_string());
            i += if plus { 3 } else { 2 };
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// One filled row: label, formatted value and its tone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    pub label: String,
    pub value: String,
    pub tone: Tone,
}

/// One row's value and tone.
pub fn fill_row<P: StatProvider + ?Sized>(row: &Row, values: &P) -> Cell {
    let mut raw = [0i32; 2];
    let mut v = [0i32; 2];
    for (k, s) in row.stat_refs().iter().enumerate() {
        raw[k] = values.value(s.id, s.class_param);
        v[k] = raw[k] + row.base[k];
    }
    let value = match row.format.as_str() {
        "yesno" => (if raw[0] != 0 { "yes" } else { "no" }).to_string(),
        "block" => format!("{}%", values.value(BLOCK_RATE_STAT, false)),
        pattern => fill(pattern, &v[..usize::from(row.stats).min(2)]),
    };
    let zero = raw[0] == 0 && (row.stats < 2 || raw[1] == 0);
    let tone = match row.cap {
        Some(cap) => {
            let mut limit = cap.base + if cap.stat != 0 { values.value(cap.stat, false) } else { 0 };
            if cap.stat != 0 && limit > cap.max {
                limit = cap.max;
            }
            if v[0] < 0 {
                Tone::Red
            } else if v[0] >= limit {
                Tone::Gold
            } else if zero {
                Tone::Grey
            } else {
                row.colour
            }
        }
        None if zero => Tone::Grey,
        None if v[0] < 0 => Tone::Red,
        None => row.colour,
    };
    Cell { label: row.label.clone(), value, tone }
}

/// A page laid out in lines: a heading, a full line of one row, or a line of two half rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Line {
    #[default]
    Empty,
    Heading(String),
    Full(Cell),
    Pair { left: Cell, right: Option<Cell> },
}

#[derive(Clone, Copy)]
enum Slot {
    Heading(usize),
    Full(usize, usize),
    Pair(usize, usize, Option<usize>),
}

fn page_layout(page: &Page) -> Vec<Slot> {
    let mut out = Vec::new();
    for (si, section) in page.sections.iter().enumerate() {
        out.push(Slot::Heading(si));
        let mut pending: Option<usize> = None;
        for (ri, row) in section.rows.iter().enumerate() {
            if row.half {
                match pending.take() {
                    Some(left) => out.push(Slot::Pair(si, left, Some(ri))),
                    None => pending = Some(ri),
                }
                continue;
            }
            if let Some(left) = pending.take() {
                out.push(Slot::Pair(si, left, None));
            }
            out.push(Slot::Full(si, ri));
        }
        if let Some(left) = pending {
            out.push(Slot::Pair(si, left, None));
        }
    }
    out
}

/// How many lines the page has (values do not change it).
pub fn page_line_count(page: &Page) -> usize {
    page_layout(page).len()
}

/// The lines of a page window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageView {
    /// the whole page's line count (for "more below")
    pub total: usize,
    pub first: usize,
    /// exactly the requested count, [`Line::Empty`] past the page
    pub lines: Vec<Line>,
}

/// The page's lines from `first` on, `count` of them, filled from `values`.
pub fn page_lines<P: StatProvider + ?Sized>(page: &Page, values: &P, first: usize, count: usize) -> PageView {
    let layout = page_layout(page);
    let cell = |s: usize, r: usize| fill_row(&page.sections[s].rows[r], values);
    let lines = (0..count)
        .map(|i| match first.checked_add(i).and_then(|at| layout.get(at)) {
            None => Line::Empty,
            Some(&Slot::Heading(s)) => Line::Heading(page.sections[s].heading.clone()),
            Some(&Slot::Full(s, r)) => Line::Full(cell(s, r)),
            Some(&Slot::Pair(s, l, r)) => Line::Pair { left: cell(s, l), right: r.map(|r| cell(s, r)) },
        })
        .collect();
    PageView { total: layout.len(), first, lines }
}

// ---- All Stats --------------------------------------------------------------------------------------------------------

/// An All Stats text as the list has it: a group heading or a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListLine {
    pub heading: bool,
    pub text: String,
}

/// The All Stats lines with the stat each row stands for (0 for headings).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllList {
    pub lines: Vec<ListLine>,
    pub stats: Vec<u16>,
}

impl AllList {
    /// Rows without headings: the "total" of "shown/total".
    pub fn row_count(&self) -> usize {
        self.lines.iter().filter(|l| !l.heading).count()
    }
}

const AVOID_TEXTS: [(&str, &str); 4] = [
    ("AdvStatsAvoidAll", "%d%% Chance to Avoid Damage"),
    ("AdvStatsDodge", "%d%% Chance to Dodge Melee Attacks"),
    ("AdvStatsAvoidMissile", "%d%% Chance to Avoid Missiles"),
    ("AdvStatsEvade", "%d%% Chance to Evade Attacks while Moving"),
];

/// A text without the game's colour codes (`ÿc` and one character) and with line breaks as spaces.
pub fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\u{ff}' => {
                let mut ahead = chars.clone();
                if ahead.next() == Some('c') {
                    ahead.next();
                    chars = ahead;
                } else {
                    out.push(c);
                }
            }
            '\n' | '\r' => out.push(' '),
            _ => out.push(c),
        }
    }
    out
}

fn stat_line<P: StatProvider + ?Sized>(book: &Book, stat: u16, value: i32, values: &P) -> String {
    let own = values.stat_text(stat, value).map(|t| plain(&t)).unwrap_or_default();
    if !own.is_empty() {
        return own;
    }
    match book.row_of_stat(stat) {
        Some(row) => {
            let shown = value + row.base[0];
            match row.format.as_str() {
                "yesno" => format!("{}: {}", row.label, if value != 0 { "yes" } else { "no" }),
                "block" => format!("{}: {value}%", row.label),
                pattern => format!("{} {}", fill(pattern, &[shown]), row.label),
            }
        }
        None => match book.paired_row_of_stat(stat) {
            Some((row, 0)) => {
                let shown = value + row.base[0];
                let pct = row.format.starts_with("%d%%") || row.format.starts_with("%+d%%");
                if pct {
                    format!("{shown:+}% {}", row.label)
                } else {
                    format!("{shown:+} {}", row.label)
                }
            }
            Some((row, 1)) => {
                if row.cap.is_some() || row.format.contains("max") {
                    format!("{value:+}% Maximum {}", row.label)
                } else {
                    format!("{value:+} {}", row.label)
                }
            }
            _ => format!("stat {stat}: {value}"),
        },
    }
}

/// The text lines of one All Stats row; none when its values are all 0 (the row is left out of the list).
pub fn all_row_texts<P: StatProvider + ?Sized>(book: &Book, row: &AllRow, values: &P) -> Vec<String> {
    let used = usize::from(row.stats).min(3);
    let mut v = [0i32; 3];
    for (k, slot) in v.iter_mut().enumerate().take(used) {
        *slot = values.value(row.stat[k], false);
    }
    let own = |key: &str, english: &str, shown: &[i32]| plain(&fill(&values.text(key, english), shown));
    let avoid = |part: usize, shown: &[i32]| own(AVOID_TEXTS[part].0, AVOID_TEXTS[part].1, shown);
    match row.kind {
        AllKind::Stat if v[..used].iter().any(|&x| x != 0) => vec![stat_line(book, row.stat[0], v[0], values)],
        AllKind::Range if v[..used].iter().any(|&x| x != 0) => vec![own(&row.key, &row.english, &v[..used])],
        AllKind::Value if v[0] != 0 && v[0] != VALUE_BASE => vec![own(&row.key, &row.english, &[v[0] - VALUE_BASE])],
        AllKind::Avoid if v[0] == v[1] && v[1] == v[2] => {
            if v[0] != 0 {
                vec![avoid(0, &v[..1])]
            } else {
                Vec::new()
            }
        }
        AllKind::Avoid => (0..3).filter(|&k| v[k] != 0).map(|k| avoid(k + 1, &v[k..=k])).collect(),
        _ => Vec::new(),
    }
}

/// The All Stats list for the current values: per group a heading and its rows with a non-zero value; an empty group is left out.
pub fn all_lines<P: StatProvider + ?Sized>(book: &Book, values: &P) -> AllList {
    let mut out = AllList::default();
    for group in &book.all {
        let head = out.lines.len();
        out.lines.push(ListLine { heading: true, text: values.text(&group.key, &group.heading) });
        out.stats.push(0);
        for row in &group.rows {
            for text in all_row_texts(book, row, values) {
                out.lines.push(ListLine { heading: false, text });
                out.stats.push(row.stat[0]);
            }
        }
        if out.lines.len() == head + 1 {
            out.lines.pop();
            out.stats.pop();
        }
    }
    out
}

/// Full searchable catalog built from the book's themed pages when no non-zero All Stats bonus rows exist yet.
pub fn all_catalog_lines<P: StatProvider + ?Sized>(book: &Book, values: &P) -> AllList {
    let mut out = AllList::default();
    for page in &book.pages {
        let head = out.lines.len();
        out.lines.push(ListLine { heading: true, text: page.title.clone() });
        out.stats.push(0);
        for section in &page.sections {
            for row in &section.rows {
                let cell = fill_row(row, values);
                out.lines.push(ListLine { heading: false, text: format!("{}: {}", cell.label, cell.value) });
                out.stats.push(row.stat[0].id);
            }
        }
        if out.lines.len() == head + 1 {
            out.lines.pop();
            out.stats.pop();
        }
    }
    out
}

/// Where `query` is in `text`, ignoring ASCII case; an empty query is at 0.
pub fn find(text: &str, query: &str) -> Option<usize> {
    let (t, q) = (text.as_bytes(), query.as_bytes());
    if q.is_empty() {
        return Some(0);
    }
    t.windows(q.len()).position(|w| w.eq_ignore_ascii_case(q))
}

/// One line the search keeps: its index into the [`ListLine`] list and the highlighted part (a byte range).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    pub index: usize,
    pub match_at: Option<usize>,
    pub length: usize,
}

/// The lines the search keeps: every row whose text holds the query, under its group's heading (a heading whose own text
/// holds it keeps its whole group); a group with nothing kept goes. Rows before any heading form a group of their own.
pub fn search(lines: &[ListLine], query: &str) -> Vec<Shown> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !lines[i].heading {
            if let Some(at) = find(&lines[i].text, query) {
                out.push(Shown { index: i, match_at: (!query.is_empty()).then_some(at), length: query.len() });
            }
            i += 1;
            continue;
        }
        let head = i;
        i += 1;
        let whole = !query.is_empty() && find(&lines[head].text, query).is_some();
        let head_at = out.len();
        out.push(Shown { index: head, match_at: None, length: 0 });
        let mut kept = 0;
        while i < lines.len() && !lines[i].heading {
            let at = find(&lines[i].text, query);
            if whole || at.is_some() {
                let match_at = if query.is_empty() { None } else { at };
                out.push(Shown { index: i, match_at, length: query.len() });
                kept += 1;
            }
            i += 1;
        }
        if kept == 0 {
            out.truncate(head_at);
        }
    }
    out
}

/// A search text as the list takes it: trimmed of spaces and tabs, at most [`MAX_QUERY_CHARS`] characters.
pub fn normalize_query(typed: &str) -> String {
    typed.trim_matches(|c| c == ' ' || c == '\t').chars().take(MAX_QUERY_CHARS).collect()
}

// ---- tabs -------------------------------------------------------------------------------------------------------------

/// What the current tab shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BookView {
    /// the host's own character sheet
    Sheet,
    /// the themed page with this index into [`Book::pages`]
    Page(usize),
    AllStats,
}

/// Tab 0 is the host's character sheet, `1..=pages` the themed pages, `pages + 1` All Stats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tabs {
    pub current: i32,
    pub pages: i32,
}

impl Tabs {
    pub fn count(&self) -> i32 {
        self.pages + 2
    }
    pub fn all_stats(&self) -> i32 {
        self.pages + 1
    }
    /// Selects `tab` when it exists; returns whether it did.
    pub fn select(&mut self, tab: i32) -> bool {
        let ok = (0..self.count()).contains(&tab);
        if ok {
            self.current = tab;
        }
        ok
    }
    /// Steps `by` tabs, wrapping round.
    pub fn step(&mut self, by: i32) {
        let n = self.count();
        self.current = (self.current + by).rem_euclid(n);
    }
    pub fn is_sheet(&self) -> bool {
        self.current == 0
    }
    pub fn page(&self) -> Option<usize> {
        (1..=self.pages).contains(&self.current).then(|| (self.current - 1) as usize)
    }
    pub fn view(&self) -> BookView {
        match self.page() {
            _ if self.is_sheet() => BookView::Sheet,
            Some(p) => BookView::Page(p),
            None => BookView::AllStats,
        }
    }
}

// ---- layout -----------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabsPlacement {
    #[default]
    Top,
    Side,
}

impl TabsPlacement {
    pub const fn toggled(self) -> Self {
        match self {
            Self::Top => Self::Side,
            Self::Side => Self::Top,
        }
    }
}

/// Output-pixel rectangles of the folder tabs and the body below them.
#[derive(Clone, Debug, PartialEq)]
pub struct StatBookLayout {
    pub panel: Rect,
    pub tab_strip: Rect,
    /// one rectangle per tab, side by side
    pub tabs: Vec<Rect>,
    pub body: Rect,
    pub line_h: f32,
    /// the All Stats search field, rows and scroll bar
    pub list: ListGeometry,
    /// The tabs and the body are the host's own themed art: it draws the tab labels and the page stone, the book only the rows.
    pub themed: bool,
    /// The themed panel's authored line and row slots ([`StatBookLayout::authored`]); `None` for the generated grid.
    pub slots: Option<crate::character_panel::book::BookSlots>,
    pub advanced: Option<Rect>,
    pub tabs_toggle: Option<Rect>,
}

impl StatBookLayout {
    pub fn new(panel: Rect, tab_count: usize, tab_h: f32, line_h: f32) -> Self {
        let tab_h = tab_h.clamp(0., panel.h);
        let n = tab_count.max(1);
        let w = panel.w / n as f32;
        let tabs = (0..tab_count).map(|i| Rect::new(panel.x + w * i as f32, panel.y, w, tab_h)).collect();
        let body = Rect::new(panel.x, panel.y + tab_h, panel.w, panel.h - tab_h);
        StatBookLayout {
            panel,
            tab_strip: Rect::new(panel.x, panel.y, panel.w, tab_h),
            tabs,
            body,
            line_h: line_h.max(1.),
            list: ListGeometry::new(body, line_h, true),
            themed: false,
            slots: None,
            advanced: None,
            tabs_toggle: None,
        }
    }

    /// The layout over a themed panel's own folder `tabs` and page `stone`: rows lie inside the stone, one frame margin in.
    pub fn themed(panel: Rect, tabs: Vec<Rect>, stone: Rect, line_h: f32) -> Self {
        let line_h = line_h.max(1.);
        let margin = (line_h * 0.6).min(stone.w * 0.25).min(stone.h * 0.25);
        let body = Rect::new(stone.x + margin, stone.y + margin, stone.w - 2. * margin, stone.h - 2. * margin);
        let tab_strip = tabs.iter().copied().filter(|r| r.w > 0. && r.h > 0.).reduce(|a, b| {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            Rect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
        });
        StatBookLayout {
            panel,
            tab_strip: tab_strip.unwrap_or(Rect::new(panel.x, panel.y, 0., 0.)),
            tabs,
            body,
            line_h,
            list: ListGeometry::new(body, line_h, true),
            themed: true,
            slots: None,
            advanced: None,
            tabs_toggle: None,
        }
    }

    pub fn with_controls(mut self, advanced: Option<Rect>, tabs_toggle: Option<Rect>) -> Self {
        self.advanced = advanced;
        self.tabs_toggle = tabs_toggle;
        self
    }

    /// The tab under `p`.
    pub fn tab_at(&self, p: [f32; 2]) -> Option<i32> {
        self.tabs.iter().position(|r| r.contains(p)).map(|i| i as i32)
    }

    /// Page lines that fit the body whole (at least one).
    pub fn line_capacity(&self) -> usize {
        match &self.slots {
            Some(slots) => slots.lines.len().max(1),
            None => ((self.body.h / self.line_h).floor() as usize).max(1),
        }
    }

    /// The rectangle of page line `slot` (0 = top).
    pub fn line_rect(&self, slot: usize) -> Rect {
        if let Some(line) = self.slots.as_ref().and_then(|s| s.lines.get(slot)) {
            return line.rect;
        }
        Rect::new(self.body.x, self.body.y + self.line_h * slot as f32, self.body.w, self.line_h)
    }

    /// The left and right half of page line `slot`.
    pub fn half_rects(&self, slot: usize) -> (Rect, Rect) {
        let r = self.line_rect(slot);
        let half = r.w * 0.5;
        (Rect::new(r.x, r.y, half, r.h), Rect::new(r.x + half, r.y, r.w - half, r.h))
    }
}

// ---- snapshots --------------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct TabSnapshot {
    pub label: String,
    pub rect: Rect,
    pub active: bool,
    pub hovered: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LineSnapshot {
    pub rect: Rect,
    pub line: Line,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageSnapshot {
    pub id: String,
    pub title: String,
    /// the visible lines from `first` on, none past the page
    pub lines: Vec<LineSnapshot>,
    pub first: usize,
    pub total: usize,
    pub more_below: bool,
}

/// One visible All Stats row.
#[derive(Clone, Debug, PartialEq)]
pub struct AllRowSnapshot {
    /// index into the shown list ([`StatBookState::shown`]) and into the [`VirtualSearchList`] rows
    pub index: u32,
    /// the visible slot the row is in (0 = top)
    pub slot: u32,
    pub rect: Rect,
    pub heading: bool,
    pub text: String,
    /// the stat the row stands for (0 for headings)
    pub stat: u16,
    /// byte range of the search match in `text`
    pub match_range: Option<(usize, usize)>,
    pub hovered: bool,
    pub selected: bool,
}

impl AllRowSnapshot {
    /// The text up to the end of the match: drawn gold over the white line.
    pub fn hit(&self) -> &str {
        self.match_range.and_then(|(at, len)| self.text.get(..at + len)).unwrap_or("")
    }
    /// The text before the match: drawn white over [`AllRowSnapshot::hit`]; empty at a match at 0.
    pub fn pre(&self) -> &str {
        self.match_range.and_then(|(at, _)| self.text.get(..at)).unwrap_or("")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AllStatsSnapshot {
    pub query: String,
    pub search_rect: Option<Rect>,
    pub search_focused: bool,
    pub rows: Vec<AllRowSnapshot>,
    /// stat rows kept by the search and all stat rows ("shown/total")
    pub shown_rows: usize,
    pub total_rows: usize,
    pub first_visible: u32,
    pub scroll_thumb: Option<Rect>,
}

impl AllStatsSnapshot {
    pub fn count_text(&self) -> String {
        format!("{}/{}", self.shown_rows, self.total_rows)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BodySnapshot {
    /// the host draws its own character sheet
    Sheet,
    Page(PageSnapshot),
    AllStats(AllStatsSnapshot),
}

#[derive(Clone, Debug, PartialEq)]
pub struct StatBookSnapshot {
    pub tabs: Vec<TabSnapshot>,
    pub body: BodySnapshot,
}

// ---- state ------------------------------------------------------------------------------------------------------------

/// Something the panel did that the host may want to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatBookEvent {
    TabChanged { tab: i32 },
    /// the All Stats search text changed (normalized)
    QueryChanged { query: String },
    TabsPlacementToggled { placement: TabsPlacement },
}

/// What one frame of pointer input did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerOutcome {
    /// the panel took the input (the pointer is over it, or a drag is running)
    pub taken: bool,
    pub tab_clicked: Option<i32>,
    /// an All Stats list row went down: the index into the shown list; [`StatBookState::go_to_row`] follows its stat
    pub row_pressed: Option<u32>,
    pub go_clicked: Option<u32>,
    pub advanced_clicked: bool,
    pub tabs_toggle_clicked: bool,
}

/// The stat book panel's state: the book, the tabs, the page scroll and the All Stats list with its search.
#[derive(Clone, Debug)]
pub struct StatBookState {
    book: Book,
    tabs: Tabs,
    tabs_placement: TabsPlacement,
    open: bool,
    sheet_label: String,
    all_label: String,
    page_scroll: usize,
    page_capacity: usize,
    hovered_tab: Option<i32>,
    list: VirtualSearchList,
    all: AllList,
    shown: Vec<Shown>,
    query: String,
    events: Vec<StatBookEvent>,
}

impl Default for StatBookState {
    fn default() -> Self {
        Self::plain()
    }
}

impl StatBookState {
    pub fn new(book: Book) -> Self {
        let pages = book.pages.len() as i32;
        StatBookState {
            book,
            tabs: Tabs { current: 0, pages },
            tabs_placement: TabsPlacement::Top,
            open: false,
            sheet_label: SHEET_TAB_LABEL.to_string(),
            all_label: ALL_STATS_TAB_LABEL.to_string(),
            page_scroll: 0,
            page_capacity: 20,
            hovered_tab: None,
            list: VirtualSearchList::new(0, true),
            all: AllList::default(),
            shown: Vec::new(),
            query: String::new(),
            events: Vec::new(),
        }
    }

    /// The panel over the embedded plain game book.
    pub fn plain() -> Self {
        Self::new(Book::plain())
    }

    /// The panel over a mod's `statbook.txt`; a missing, unparsable or page-less book gives the plain book and the reason.
    pub fn from_mod_text(text: Option<&str>) -> (Self, Option<ParseError>) {
        let (book, err) = Book::from_mod_text(text);
        (Self::new(book), err)
    }

    /// Replaces the book with a parsed text; on an error the current book stays.
    pub fn load_book_text(&mut self, text: &str) -> Result<(), ParseError> {
        self.set_book(Book::parse_strict(text)?);
        Ok(())
    }

    /// Replaces the book; the tab stays when it still exists, else the character sheet shows.
    pub fn set_book(&mut self, book: Book) {
        let was = self.tabs.current;
        self.tabs = Tabs { current: 0, pages: book.pages.len() as i32 };
        self.book = book;
        self.page_scroll = 0;
        self.all = AllList::default();
        self.shown.clear();
        if was != 0 && was <= self.tabs.pages {
            self.tabs.current = was;
        } else if self.tabs_placement == TabsPlacement::Side && self.tabs.count() > 1 {
            self.tabs.current = 1;
            if was != 1 {
                self.events.push(StatBookEvent::TabChanged { tab: 1 });
            }
        } else if was != 0 {
            self.events.push(StatBookEvent::TabChanged { tab: 0 });
        }
        self.apply_filter();
    }

    /// The labels of the first (character sheet) and last (All Stats) tab.
    pub fn set_labels(&mut self, sheet: &str, all_stats: &str) {
        self.sheet_label = sheet.to_string();
        self.all_label = all_stats.to_string();
    }

    pub fn book(&self) -> &Book {
        &self.book
    }
    pub fn tabs(&self) -> Tabs {
        self.tabs
    }
    pub fn tabs_placement(&self) -> TabsPlacement {
        self.tabs_placement
    }
    pub fn set_tabs_placement(&mut self, placement: TabsPlacement) {
        self.tabs_placement = placement;
        if placement == TabsPlacement::Side && self.tabs.count() > 1 && self.tabs.current < 1 {
            self.tabs.current = 1;
            self.page_scroll = 0;
        }
    }
    pub fn toggle_tabs_placement(&mut self) -> TabsPlacement {
        let next = self.tabs_placement.toggled();
        self.tabs_placement = next;
        if next == TabsPlacement::Side && self.tabs.count() > 1 && self.tabs.current < 1 {
            self.tabs.current = 1;
            self.changed_tab();
        }
        self.events.push(StatBookEvent::TabsPlacementToggled { placement: next });
        next
    }
    pub fn view(&self) -> BookView {
        self.tabs.view()
    }
    /// The selected tab and page body the themed character panel shows (see [`crate::character_panel::CharacterPanel::set_book_chrome`]).
    pub fn chrome(&self) -> crate::character_panel::BookChrome {
        let side_mode = self.tabs_placement == TabsPlacement::Side;
        crate::character_panel::BookChrome {
            selected_tab: self.tabs.current.max(0) as usize,
            page_body: !side_mode && self.view() != BookView::Sheet,
            side_mode,
        }
    }
    pub fn is_open(&self) -> bool {
        self.open
    }
    pub fn open(&mut self) {
        self.open = true;
    }
    pub fn close(&mut self) {
        self.open = false;
        self.list.blur_search();
    }
    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open();
        }
    }
    /// Whether typed keys belong to the panel's search box (the host must not treat them as hotkeys).
    pub fn captures_keyboard(&self) -> bool {
        self.open && self.list.search_focused()
    }
    pub fn take_events(&mut self) -> Vec<StatBookEvent> {
        std::mem::take(&mut self.events)
    }
    pub fn hovered_tab(&self) -> Option<i32> {
        self.hovered_tab
    }
    pub fn page_scroll(&self) -> usize {
        self.page_scroll
    }
    /// The All Stats list (selection, scroll, search box), to draw with [`VirtualSearchList::draw`] if the host prefers.
    pub fn list(&self) -> &VirtualSearchList {
        &self.list
    }
    /// The lines the All Stats search keeps, in list order (valid as of the last refresh).
    pub fn shown(&self) -> &[Shown] {
        &self.shown
    }
    /// The unfiltered All Stats lines of the last refresh.
    pub fn all_list(&self) -> &AllList {
        &self.all
    }
    pub fn query(&self) -> &str {
        &self.query
    }

    /// One label per tab: the sheet, the pages, All Stats.
    pub fn tab_labels(&self) -> Vec<String> {
        let mut labels = vec![self.sheet_label.clone()];
        labels.extend(self.book.pages.iter().map(|p| p.title.clone()));
        labels.push(self.all_label.clone());
        labels
    }

    /// The layout of the panel in `panel` for this book's tab count.
    pub fn layout(&self, panel: Rect, tab_h: f32, line_h: f32) -> StatBookLayout {
        StatBookLayout::new(panel, self.tabs.count() as usize, tab_h, line_h)
    }

    /// The layout over a themed panel's `tabs`, `stone` and authored `slots`; `None` when its tab count is not this book's.
    pub fn layout_authored(&self, panel: Rect, tabs: Vec<Rect>, stone: Rect, line_h: f32, slots: crate::character_panel::book::BookSlots) -> Option<StatBookLayout> {
        (tabs.len() == self.tabs.count() as usize).then(|| StatBookLayout::authored(panel, tabs, stone, line_h, slots))
    }

    /// The layout over a themed panel's folder `tabs` and page `stone`; `None` when the panel's tab count is not this book's.
    pub fn layout_themed(&self, panel: Rect, tabs: Vec<Rect>, stone: Rect, line_h: f32) -> Option<StatBookLayout> {
        (tabs.len() == self.tabs.count() as usize).then(|| StatBookLayout::themed(panel, tabs, stone, line_h))
    }

    // ---- tabs

    /// Shows `tab`; returns whether it exists. A change resets the page scroll and reports [`StatBookEvent::TabChanged`].
    pub fn select_tab(&mut self, tab: i32) -> bool {
        let was = self.tabs.current;
        let target = if self.tabs_placement == TabsPlacement::Side && tab == 0 && self.tabs.count() > 1 { 1 } else { tab };
        if !self.tabs.select(target) {
            return false;
        }
        if self.tabs.current != was {
            self.changed_tab();
        }
        true
    }

    pub fn step_tab(&mut self, by: i32) {
        let was = self.tabs.current;
        if self.tabs_placement == TabsPlacement::Side && self.tabs.count() > 1 {
            let n = self.tabs.count() - 1;
            if n > 0 {
                let i = self.tabs.current.max(1) - 1;
                self.tabs.current = (i + by).rem_euclid(n) + 1;
            }
        } else {
            self.tabs.step(by);
        }
        if self.tabs.current != was {
            self.changed_tab();
        }
    }

    fn changed_tab(&mut self) {
        self.page_scroll = 0;
        if self.tabs.view() != BookView::AllStats {
            self.list.blur_search();
        }
        self.events.push(StatBookEvent::TabChanged { tab: self.tabs.current });
    }

    /// Jumps to the themed page of the stat behind All Stats list row `row` (an index into [`StatBookState::shown`]).
    pub fn go_to_row(&mut self, row: u32) -> Option<i32> {
        let line = self.shown.get(row as usize)?.index;
        let stat = *self.all.stats.get(line)?;
        let tab = self.book.tab_of_stat(stat).filter(|_| !self.all.lines[line].heading)?;
        self.select_tab(tab).then_some(tab)
    }

    /// [`StatBookState::go_to_row`] for the selected All Stats row.
    pub fn go_to_selected(&mut self) -> Option<i32> {
        self.list.selected().and_then(|row| self.go_to_row(row))
    }

    // ---- page scroll

    fn page_total(&self) -> usize {
        self.tabs.page().map_or(0, |p| page_line_count(&self.book.pages[p]))
    }

    fn max_scroll(&self) -> usize {
        self.page_total().saturating_sub(self.page_capacity)
    }

    /// Scrolls the shown page by `lines` (+ = down), kept inside the page.
    pub fn scroll_page(&mut self, lines: i64) {
        let at = (self.page_scroll as i64 + lines).clamp(0, self.max_scroll() as i64);
        self.page_scroll = at as usize;
    }

    // ---- All Stats

    /// Rebuilds the All Stats lines from the current values and re-applies the search. Cheap enough for every frame while
    /// the tab shows; [`StatBookState::snapshot`] does it by itself.
    pub fn refresh<P: StatProvider + ?Sized>(&mut self, values: &P) {
        let active = all_lines(&self.book, values);
        self.all = if active.lines.is_empty() { all_catalog_lines(&self.book, values) } else { active };
        self.apply_filter();
    }

    /// Replaces the search text; returns whether it changed.
    pub fn set_query(&mut self, text: &str) -> bool {
        let changed = self.list.set_search_text(text);
        self.drain_list_events();
        changed
    }

    fn apply_filter(&mut self) {
        self.query = normalize_query(self.list.search_text());
        self.shown = search(&self.all.lines, &self.query);
        self.list.set_count(self.shown.len() as u32);
        self.list.take_events();
    }

    /// Takes the list's events: a changed search text re-filters and reports the new query when it differs.
    fn drain_list_events(&mut self) {
        if self.list.take_events().iter().any(|e| matches!(e, ListEvent::Filter { .. })) {
            let before = std::mem::take(&mut self.query);
            self.apply_filter();
            if self.query != before {
                self.events.push(StatBookEvent::QueryChanged { query: self.query.clone() });
            }
        }
    }

    // ---- input

    /// Routes a key; returns whether the panel took it. All Stats: the search box and list first; then `Left` / `Right`
    /// step the tabs, `Enter` follows the selected row, `Up` / `Down` / `PageUp` / `PageDown` / `Home` / `End` scroll a page.
    pub fn key(&mut self, key: &Key) -> bool {
        if self.tabs.view() == BookView::AllStats {
            let taken = self.list.key(key);
            self.drain_list_events();
            if taken {
                return true;
            }
        }
        match key {
            Key::Left => self.step_tab(-1),
            Key::Right => self.step_tab(1),
            Key::Enter if self.tabs.view() == BookView::AllStats => return self.go_to_selected().is_some(),
            Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End if self.tabs.page().is_some() => {
                let page = self.page_capacity.max(1) as i64;
                match key {
                    Key::Up => self.scroll_page(-1),
                    Key::Down => self.scroll_page(1),
                    Key::PageUp => self.scroll_page(-page),
                    Key::PageDown => self.scroll_page(page),
                    Key::Home => self.scroll_page(i64::MIN / 2),
                    _ => self.scroll_page(i64::MAX / 2),
                }
            }
            _ => return false,
        }
        true
    }

    /// One frame of pointer input: tab clicks, the All Stats list (search box, rows, wheel, scroll bar) and the page wheel.
    pub fn pointer(&mut self, layout: &StatBookLayout, input: &Input, now: f64, width_of: &dyn Fn(&str) -> f32) -> PointerOutcome {
        self.page_capacity = layout.line_capacity();
        let cursor = input.cursor;
        self.hovered_tab = layout.tab_at(cursor);
        let mut out = PointerOutcome { taken: layout.panel.contains(cursor), ..Default::default() };
        if input.pressed {
            if (self.tabs_placement == TabsPlacement::Side || self.tabs.view() != BookView::Sheet)
                && layout.tabs_toggle.is_some_and(|r| r.contains(cursor))
            {
                self.toggle_tabs_placement();
                out.taken = true;
                out.tabs_toggle_clicked = true;
                return out;
            }
            if let Some(tab) = self.hovered_tab {
                self.select_tab(tab);
                out.taken = true;
                out.tab_clicked = Some(tab);
                return out;
            }
            if self.tabs.view() == BookView::Sheet && layout.advanced.is_some_and(|r| r.contains(cursor)) {
                let all = self.tabs.all_stats();
                self.select_tab(all);
                out.taken = true;
                out.advanced_clicked = true;
                out.tab_clicked = Some(all);
                return out;
            }
        }
        match self.tabs.view() {
            BookView::AllStats => {
                if input.pressed
                    && let Some(slot) = layout.list.slot_at(cursor)
                {
                    let row = self.list.first_visible().saturating_add(slot);
                    let hit_go = row < self.list.count()
                        && layout
                            .slots
                            .as_ref()
                            .and_then(|s| s.all.as_ref())
                            .and_then(|a| a.rows.get(slot as usize))
                            .and_then(|r| r.go.as_ref())
                            .is_some_and(|g| g.rect.contains(cursor));
                    if hit_go && let Some(tab) = self.go_to_row(row) {
                        out.taken = true;
                        out.row_pressed = Some(row);
                        out.go_clicked = Some(row);
                        out.tab_clicked = Some(tab);
                        return out;
                    }
                }
                out.taken |= self.list.update(&layout.list, input, now, width_of);
                if input.pressed {
                    out.row_pressed = layout
                        .list
                        .slot_at(cursor)
                        .map(|slot| self.list.first_visible().saturating_add(slot))
                        .filter(|&row| row < self.list.count());
                }
                self.drain_list_events();
            }
            BookView::Page(_) if out.taken && input.wheel != 0 => self.scroll_page(-i64::from(input.wheel) * i64::from(WHEEL_ROWS)),
            _ => {}
        }
        out
    }

    // ---- render

    /// What the host draws this frame. `values` fills the page rows and the All Stats list.
    pub fn snapshot<P: StatProvider + ?Sized>(&mut self, layout: &StatBookLayout, values: &P) -> StatBookSnapshot {
        self.page_capacity = layout.line_capacity();
        let tabs = self
            .tab_labels()
            .into_iter()
            .enumerate()
            .map(|(i, label)| TabSnapshot {
                label,
                rect: layout.tabs.get(i).copied().unwrap_or(Rect::new(0., 0., 0., 0.)),
                active: i as i32 == self.tabs.current,
                hovered: self.hovered_tab == Some(i as i32),
            })
            .collect();
        let body = match self.tabs.view() {
            BookView::Sheet => BodySnapshot::Sheet,
            BookView::Page(p) => BodySnapshot::Page(self.page_snapshot(p, layout, values)),
            BookView::AllStats => BodySnapshot::AllStats(self.all_snapshot(layout, values)),
        };
        StatBookSnapshot { tabs, body }
    }

    fn page_snapshot<P: StatProvider + ?Sized>(&mut self, p: usize, layout: &StatBookLayout, values: &P) -> PageSnapshot {
        self.scroll_page(0);
        let page = &self.book.pages[p];
        let capacity = layout.line_capacity();
        let view = page_lines(page, values, self.page_scroll, capacity);
        let visible = view.total.saturating_sub(view.first);
        let lines = view
            .lines
            .into_iter()
            .take(visible)
            .enumerate()
            .map(|(slot, line)| LineSnapshot { rect: layout.line_rect(slot), line })
            .collect();
        PageSnapshot {
            id: page.id.clone(),
            title: page.title.clone(),
            lines,
            first: view.first,
            total: view.total,
            more_below: view.first + capacity < view.total,
        }
    }

    fn all_snapshot<P: StatProvider + ?Sized>(&mut self, layout: &StatBookLayout, values: &P) -> AllStatsSnapshot {
        self.refresh(values);
        self.list.resolve(&layout.list);
        let rows = self
            .list
            .window(&layout.list)
            .filter_map(|index| {
                let shown = self.shown.get(index as usize)?;
                let line = &self.all.lines[shown.index];
                Some(AllRowSnapshot {
                    index,
                    slot: index - self.list.first_visible(),
                    rect: layout.list.slot_rect(index - self.list.first_visible()),
                    heading: line.heading,
                    text: line.text.clone(),
                    stat: self.all.stats[shown.index],
                    match_range: shown.match_at.map(|at| (at, shown.length)),
                    hovered: self.list.hovered() == Some(index),
                    selected: self.list.selected() == Some(index),
                })
            })
            .collect();
        AllStatsSnapshot {
            query: self.query.clone(),
            search_rect: layout.list.search,
            search_focused: self.list.search_focused(),
            rows,
            shown_rows: self.shown.iter().filter(|s| !self.all.lines[s.index].heading).count(),
            total_rows: self.all.row_count(),
            first_visible: self.list.first_visible(),
            scroll_thumb: self.list.thumb(&layout.list),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "statbook\t1\n\
        page\toffense\tOffense\n\
        section\tDamage\n\
        row\tEnhanced Damage\t17\t%+d%%\tw\t-\t-\th\n\
        row\tAttack Rating\t119\t%+d%%\tw\t-\t-\th\n\
        row\tAdds Fire Damage\t48,49\t%d-%d\tr\t-\t-\tf\n\
        row\tCrushing Blow\t136\t%d%%\tw\t-\t-\th\n\
        section\tOther\n\
        row\tIgnore Target's Defense\t115\tyesno\tw\t-\t-\th\n\
        page\tresist\tResistances\n\
        section\tResistances\n\
        row\tFire Resistance\t39,40\t%d%% (max %d%%)\tr\t75+40<=95\t0,75\tf\n\
        row\tPhysical Resistance\t36\t%d%% (max 50%%)\tw\t50\t-\tf\n\
        row\tClass Skill Levels\t83:c\t%+d\tblue\t-\t-\th\n\
        group\tAdvStatsGroupOffense\tOffense\n\
        all\tstat\t17\t-\t-\n\
        all\trange\t48,49\tAdvStatsAddsFire\tAdds %d-%d Fire Damage\n\
        group\tAdvStatsGroupDefense\tDefense\n\
        all\tavoid\t338,339,340\t-\t-\n";

    fn sample() -> Book {
        Book::parse(SAMPLE)
    }

    fn no_text(_: &str) -> f32 {
        10.
    }

    fn press(p: [f32; 2]) -> Input {
        Input { cursor: p, down: true, pressed: true, dt: 1. / 60., ..Default::default() }
    }

    fn hover(p: [f32; 2]) -> Input {
        Input { cursor: p, dt: 1. / 60., ..Default::default() }
    }

    fn wheel(p: [f32; 2], notches: i32) -> Input {
        Input { cursor: p, wheel: notches, dt: 1. / 60., ..Default::default() }
    }

    fn center(r: Rect) -> [f32; 2] {
        r.center()
    }

    fn texts(state: &StatBookState) -> Vec<String> {
        state.shown().iter().map(|s| state.all_list().lines[s.index].text.clone()).collect()
    }

    fn rich_values() -> StatMap {
        let mut m = StatMap::new();
        m.set(119, 50).set(48, 1).set(49, 5).set(39, 30).set_line(39, "Fire Resist +30%").set(68, 120);
        m
    }

    #[test]
    fn parse_sample_pages_rows_and_all_groups() {
        let b = sample();
        assert_eq!(b.error, None);
        assert_eq!(b.pages.len(), 2);
        assert_eq!((b.pages[0].title.as_str(), b.pages[1].id.as_str()), ("Offense", "resist"));
        assert_eq!((b.pages[0].sections.len(), b.pages[0].sections[0].rows.len()), (2, 4));
        let fire = &b.pages[1].sections[0].rows[0];
        assert_eq!((fire.stats, fire.stat[0].id, fire.stat[1].id, fire.base[1]), (2, 39, 40, 75));
        assert_eq!(fire.cap, Some(Cap { base: 75, stat: 40, max: 95 }));
        assert!(b.pages[1].sections[0].rows[2].stat[0].class_param);
        assert_eq!(b.pages[1].sections[0].rows[2].colour, Tone::ItemBlue);
        assert_eq!(b.all.len(), 2);
        assert_eq!(b.all[0].rows.len(), 2);
        assert_eq!((b.all[1].rows[0].kind, b.all[1].rows[0].stats), (AllKind::Avoid, 3));
        assert_eq!(b.all[0].rows[1].key, "AdvStatsAddsFire");
    }

    #[test]
    fn parse_tones_and_caps() {
        for (code, tone) in [("w", Tone::White), ("r", Tone::Red), ("b", Tone::Blue), ("y", Tone::Yellow), ("p", Tone::Purple), ("m", Tone::Magic), ("gold", Tone::Gold), ("blue", Tone::ItemBlue), ("green", Tone::Green)] {
            assert_eq!(Tone::from_code(code), Some(tone));
        }
        assert_eq!(Tone::from_code("pink"), None);
        assert_eq!(Tone::from_code("grey"), None, "grey is computed, never named");
        assert!(Tone::ALL.iter().all(|t| t.rgba()[3] == 1.));
        assert_eq!(Book::cap("-"), Some(None));
        assert_eq!(Book::cap("50"), Some(Some(Cap { base: 50, stat: 0, max: 0 })));
        assert_eq!(Book::cap("-5"), Some(None), "a negative cap is no cap");
        assert_eq!(Book::cap("75+40<=95"), Some(Some(Cap { base: 75, stat: 40, max: 95 })));
        assert_eq!(Book::cap("75+0<=95"), None);
        assert_eq!(Book::cap("75+40"), None);
        assert_eq!(Book::cap("x"), None);
    }

    #[test]
    fn parse_comments_blank_lines_crlf_and_bom() {
        let text = "\u{feff}# a mod's book\r\n\r\nstatbook\t1\r\n# pages\r\npage\ta\tA\r\nsection\tS\r\n\r\nrow\tL\t1\t%d\tw\t-\t-\th\r\n";
        let b = Book::parse(text);
        assert_eq!(b.error, None);
        assert_eq!(b.pages[0].sections[0].rows.len(), 1);
        assert_eq!(b.pages[0].sections[0].rows[0].label, "L");
    }

    #[test]
    fn parse_empty_sections_pages_and_books() {
        let b = Book::parse("statbook\t1\npage\ta\tA\nsection\tEmpty\nsection\tNext\nrow\tL\t1\t%d\tw\t-\t-\tf\npage\tb\tB\n");
        assert_eq!(b.error, None);
        assert_eq!(b.pages.len(), 2);
        assert!(b.pages[0].sections[0].rows.is_empty());
        assert_eq!(page_line_count(&b.pages[0]), 3, "heading, heading, row");
        assert_eq!(page_line_count(&b.pages[1]), 0);
        let none = Book::parse("statbook\t1\n");
        assert_eq!((none.error, none.pages.len(), none.all.len()), (None, 0, 0));
    }

    #[test]
    fn parse_malformed_lines_stop_with_the_line_and_keep_what_came_before() {
        let cases: [(&str, usize, &str); 12] = [
            ("nope\n", 1, "not a statbook 1 file"),
            ("statbook\t2\n", 1, "not a statbook 1 file"),
            ("\n\nstatbook\n", 3, "not a statbook 1 file"),
            ("statbook\t1\nrow\ta\t1\t%d\tw\t-\t-\th\n", 2, "row before a section"),
            ("statbook\t1\nsection\tS\n", 2, "section before a page"),
            ("statbook\t1\npage\ta\tA\nsection\tS\nrow\ta\t1\t%d\tpink\t-\t-\th\n", 4, "bad colour or cap"),
            ("statbook\t1\npage\ta\tA\nsection\tS\nrow\ta\t1\t%d\tw\t5+x<=9\t-\th\n", 4, "bad colour or cap"),
            ("statbook\t1\npage\ta\tA\nsection\tS\nrow\ta\t1,2,3\t%d\tw\t-\t-\th\n", 4, "one or two stats"),
            ("statbook\t1\npage\ta\tA\nsection\tS\nrow\ta\t70000\t%d\tw\t-\t-\th\n", 4, "bad stat"),
            ("statbook\t1\npage\ta\tA\nsection\tS\nrow\ta\t1\t%d\tw\t-\t3,x\th\n", 4, "bad base"),
            ("statbook\t1\nall\tstat\t1\t-\t-\n", 2, "all row before a group"),
            ("statbook\t1\ngroup\tk\tG\nall\tstat\tz\t-\t-\nbogus\n", 3, "bad all stat"),
        ];
        for (text, line, what) in cases {
            let err = Book::parse(text).error.unwrap_or_else(|| panic!("{text:?} must fail"));
            assert_eq!((err.line, err.what), (line, what), "{text:?}");
        }
        let partial = Book::parse("statbook\t1\npage\ta\tA\nsection\tS\nrow\tgood\t1\t%d\tw\t-\t-\th\nrow\tbad\tx\t%d\tw\t-\t-\th\nrow\tlater\t2\t%d\tw\t-\t-\th\n");
        assert_eq!(partial.error.map(|e| e.line), Some(5));
        assert_eq!(partial.pages[0].sections[0].rows.len(), 1, "what came before is kept");
        assert_eq!(Book::parse("statbook\t1\nwhat\tever\n").error.unwrap().to_string(), "line 2: unknown record");
        assert!(Book::parse_strict("statbook\t1\nwhat\tever\n").is_err());
        assert!(Book::parse_strict(SAMPLE).is_ok());
    }

    #[test]
    fn parse_all_row_stat_lists() {
        let b = Book::parse("statbook\t1\ngroup\tk\tG\nall\trange\t1,2,3,4\tk\te\nall\tvalue\t68\tk\te\nall\tweird\t7\t-\t-\n");
        assert_eq!(b.error, None);
        assert_eq!((b.all[0].rows[0].stats, b.all[0].rows[0].stat), (3, [1, 2, 3]), "a fourth stat is ignored");
        assert_eq!(b.all[0].rows[1].kind, AllKind::Value);
        assert_eq!(b.all[0].rows[2].kind, AllKind::Stat, "an unknown kind is a plain stat");
    }

    #[test]
    fn fill_formats_numbers_like_the_data_files_expect() {
        let v = [12, -3];
        assert_eq!(fill("%+d%%", &v[..1]), "+12%");
        assert_eq!(fill("%d-%d", &v), "12--3");
        assert_eq!(fill("%+d", &v[1..]), "-3");
        assert_eq!(fill("%d %d", &v[..1]), "12 0");
        assert_eq!(fill("%s %x %", &v[..1]), "%s %x %");
        assert_eq!(fill("100%% sure", &[]), "100% sure");
    }

    #[test]
    fn rows_have_value_and_tone() {
        let b = sample();
        let mut s = StatMap::new();
        let ed = &b.pages[0].sections[0].rows[0];
        assert_eq!(fill_row(ed, &s), Cell { label: "Enhanced Damage".into(), value: "+0%".into(), tone: Tone::Grey });
        s.set(17, 486);
        assert_eq!((fill_row(ed, &s).value, fill_row(ed, &s).tone), ("+486%".to_string(), Tone::White));
        s.set(17, -20);
        assert_eq!(fill_row(ed, &s).tone, Tone::Red);
        let fire = &b.pages[1].sections[0].rows[0];
        s.set(39, 80);
        assert_eq!((fill_row(fire, &s).value, fill_row(fire, &s).tone), ("80% (max 75%)".to_string(), Tone::Gold));
        s.set(40, 10);
        assert_eq!((fill_row(fire, &s).value, fill_row(fire, &s).tone), ("80% (max 85%)".to_string(), Tone::Red));
        s.set(40, 40).set(39, 95);
        assert_eq!(fill_row(fire, &s).tone, Tone::Gold, "the raised cap stops at its maximum");
        let phys = &b.pages[1].sections[0].rows[1];
        s.set(36, 50);
        assert_eq!((fill_row(phys, &s).value, fill_row(phys, &s).tone), ("50% (max 50%)".to_string(), Tone::Gold));
        s.set(36, -5);
        assert_eq!(fill_row(phys, &s).tone, Tone::Red);
        let class = &b.pages[1].sections[0].rows[2];
        s.set_class(83, 2);
        assert_eq!((fill_row(class, &s).value, fill_row(class, &s).tone), ("+2".to_string(), Tone::ItemBlue));
        let yes = &b.pages[0].sections[1].rows[0];
        assert_eq!(fill_row(yes, &s).value, "no");
        s.set(115, 1);
        assert_eq!(fill_row(yes, &s).value, "yes");
    }

    #[test]
    fn block_rows_ask_the_host_for_the_block_rate() {
        let b = Book::parse("statbook\t1\npage\td\tD\nsection\tS\nrow\tChance to Block\t20\tblock\tw\t-\t-\th\n");
        let mut s = StatMap::new();
        s.set(20, 40).set(BLOCK_RATE_STAT, 61);
        assert_eq!(fill_row(&b.pages[0].sections[0].rows[0], &s).value, "61%");
    }

    #[test]
    fn closures_are_stat_providers() {
        let b = sample();
        let provider = |stat: u16, _class: bool| if stat == 17 { 7 } else { 0 };
        assert_eq!(fill_row(&b.pages[0].sections[0].rows[0], &provider).value, "+7%");
        let dynamic: &dyn StatProvider = &provider;
        assert_eq!(fill_row(&b.pages[0].sections[0].rows[0], dynamic).value, "+7%");
    }

    #[test]
    fn page_lines_pair_half_rows_and_scroll() {
        let b = sample();
        let s = StatMap::new();
        let view = page_lines(&b.pages[0], &s, 0, 20);
        assert_eq!(view.total, 6);
        assert_eq!(view.lines.len(), 20);
        assert_eq!(view.lines[0], Line::Heading("Damage".into()));
        match &view.lines[1] {
            Line::Pair { left, right: Some(right) } => assert_eq!((left.label.as_str(), right.label.as_str()), ("Enhanced Damage", "Attack Rating")),
            other => panic!("{other:?}"),
        }
        assert!(matches!(&view.lines[2], Line::Full(c) if c.label == "Adds Fire Damage"));
        assert!(matches!(&view.lines[3], Line::Pair { right: None, .. }), "a half row alone before a heading");
        assert_eq!(view.lines[6], Line::Empty);
        let two = page_lines(&b.pages[0], &s, 4, 2);
        assert_eq!((two.total, two.lines[0].clone()), (6, Line::Heading("Other".into())));
        assert_eq!(page_lines(&b.pages[0], &s, usize::MAX, 2).lines, vec![Line::Empty, Line::Empty]);
    }

    #[test]
    fn plain_strips_colour_codes_and_line_breaks() {
        assert_eq!(plain("\u{ff}c3+30% Fire\nResist\u{ff}c0"), "+30% Fire Resist");
        assert_eq!(plain("a\r\nb"), "a  b");
        assert_eq!(plain("\u{ff}x stays"), "\u{ff}x stays");
        assert_eq!(plain("trailing \u{ff}"), "trailing \u{ff}");
    }

    fn list(rows: &[(bool, &str)]) -> Vec<ListLine> {
        rows.iter().map(|&(heading, text)| ListLine { heading, text: text.into() }).collect()
    }

    fn sample_list() -> Vec<ListLine> {
        list(&[
            (true, "- Offense -"),
            (false, "+486% Enhanced Damage"),
            (false, "Adds 1-20 Fire Damage"),
            (true, "- Resistances -"),
            (false, "Fire Resist +40%"),
            (false, "Cold Resist +10%"),
            (true, "- Other -"),
            (false, "Magic Find 100%"),
        ])
    }

    #[test]
    fn search_keeps_matches_under_their_headings() {
        let l = sample_list();
        assert_eq!(search(&l, "").len(), l.len(), "an empty query keeps everything");
        let hits = search(&l, "FIRE");
        assert_eq!(hits.iter().map(|s| s.index).collect::<Vec<_>>(), [0, 2, 3, 4]);
        assert_eq!((hits[1].match_at, hits[1].length), (Some(10), 4), "position of a case-ignored match");
        assert_eq!(search(&l, "resist").iter().map(|s| s.index).collect::<Vec<_>>(), [3, 4, 5], "a group by its rows");
        let other = search(&l, "other");
        assert_eq!(other.iter().map(|s| s.index).collect::<Vec<_>>(), [6, 7], "a heading keeps its whole group");
        assert_eq!(other[1].match_at, None);
        assert!(search(&l, "zzz").is_empty());
        let loose = search(&list(&[(false, "Bare row"), (true, "H"), (false, "x")]), "row");
        assert_eq!(loose.iter().map(|s| s.index).collect::<Vec<_>>(), [0], "rows before a heading are a group of their own");
    }

    #[test]
    fn find_and_query_are_ascii_case_insensitive_and_trimmed() {
        assert_eq!(find("Hello World", "WORLD"), Some(6));
        assert_eq!(find("Hello", ""), Some(0));
        assert_eq!(find("Hi", "Hello"), None);
        assert_eq!(find("Résistance", "sist"), Some(3), "a byte offset: the é takes two");
        assert_eq!(normalize_query("  \tfire \t"), "fire");
        assert_eq!(normalize_query(&"x".repeat(40)).chars().count(), MAX_QUERY_CHARS);
    }

    #[test]
    fn tabs_wrap_and_ignore_unknown() {
        let mut t = Tabs { current: 0, pages: 6 };
        assert_eq!((t.count(), t.all_stats(), t.is_sheet(), t.page(), t.view()), (8, 7, true, None, BookView::Sheet));
        assert!(t.select(3));
        assert_eq!((t.page(), t.view()), (Some(2), BookView::Page(2)));
        t.step(5);
        assert_eq!(t.current, 0, "wraps forward");
        t.step(-1);
        assert_eq!((t.current, t.page(), t.view()), (7, None, BookView::AllStats), "wraps back to All Stats");
        assert!(!t.select(99));
        assert!(!t.select(-1));
        assert_eq!(t.current, 7);
    }

    #[test]
    fn plain_book_loads_with_pages_rows_and_all_groups() {
        let book = Book::plain();
        assert_eq!(book.error, None);
        assert!(book.pages.len() >= 6 && !book.all.is_empty());
        assert!(book.pages.iter().any(|p| p.id == "attributes"));
        let zero = StatMap::new();
        for page in &book.pages {
            assert!(page_line_count(page) > 0, "{}", page.id);
            for section in &page.sections {
                assert!(!section.rows.is_empty(), "{} / {}", page.id, section.heading);
                for row in &section.rows {
                    assert!(row.stat_refs().iter().all(|s| s.id < 359), "plain game stats only: {}", row.label);
                    let cell = fill_row(row, &zero);
                    assert!(!cell.value.is_empty() && !cell.label.is_empty());
                    assert_eq!(cell.tone, Tone::Grey, "a zero stat is grey: {}", row.label);
                }
            }
        }
        let labels: Vec<&str> = book.pages.iter().flat_map(|p| p.sections.iter()).flat_map(|s| s.rows.iter()).map(|r| r.label.as_str()).collect();
        for want in ["Strength", "Dexterity", "Vitality", "Energy", "Faster Cast Rate", "Faster Hit Recovery", "Increased Attack Speed", "Faster Run/Walk", "Magic Find", "Fire Resistance"] {
            assert!(labels.contains(&want), "{want}");
        }
        assert_eq!(book.tab_of_stat(0), Some(1));
        assert_eq!(book.tab_of_stat(60000), None);
    }

    #[test]
    fn plain_book_names_no_mod() {
        let lower = DEFAULT_BOOK.to_ascii_lowercase();
        assert!(!lower.contains(&["m", "xl"].concat()));
        assert!(!lower.contains(&["/ho", "me/"].concat()));
    }

    #[test]
    fn plain_book_values_show_in_their_rows() {
        let book = Book::plain();
        let mut s = StatMap::new();
        s.set(0, 156).set(105, 75).set(80, 200).set(39, 45).set(40, 15);
        let find_row = |label: &str| book.pages.iter().flat_map(|p| p.sections.iter()).flat_map(|x| x.rows.iter()).find(|r| r.label == label).unwrap().clone();
        assert_eq!(fill_row(&find_row("Strength"), &s).value, "156");
        assert_eq!(fill_row(&find_row("Faster Cast Rate"), &s).value, "75%");
        assert_eq!(fill_row(&find_row("Magic Find"), &s).value, "200%");
        let fire = fill_row(&find_row("Fire Resistance"), &s);
        assert_eq!((fire.value.as_str(), fire.tone), ("45% (max 90%)", Tone::Red));
    }

    #[test]
    fn all_stats_list_hides_zero_rows_and_describes_each_kind() {
        let book = Book::plain();
        assert!(all_lines(&book, &StatMap::new()).lines.is_empty(), "every group is empty at zero");
        let mut s = rich_values();
        s.set(338, 5).set(340, 7);
        let all = all_lines(&book, &s);
        let t: Vec<&str> = all.lines.iter().map(|l| l.text.as_str()).collect();
        assert!(t.contains(&"Offense") && t.contains(&"Resistances") && t.contains(&"Defense") && t.contains(&"Speed"));
        assert!(t.contains(&"+50% Attack Rating"), "described by the book's own row: {t:?}");
        assert!(t.contains(&"Adds 1-5 Fire Damage"));
        assert!(t.contains(&"Fire Resist +30%"), "the host's own line wins");
        assert!(t.contains(&"+20% Attack Speed from Skills"), "a value row is based on 100");
        assert!(t.contains(&"5% Chance to Dodge Melee Attacks") && t.contains(&"7% Chance to Evade Attacks while Moving"));
        assert!(!t.iter().any(|x| x.contains("Avoid Missiles")));
        assert_eq!(all.lines.len(), all.stats.len());
        let at = all.lines.iter().position(|l| l.text == "Fire Resist +30%").unwrap();
        assert_eq!(all.stats[at], 39);
        assert_eq!(all.stats[0], 0, "headings stand for no stat");
        assert_eq!(all.row_count(), all.lines.iter().filter(|l| !l.heading).count());
    }

    #[test]
    fn all_stats_value_rows_and_avoid_equal_rows() {
        let book = Book::plain();
        let mut s = StatMap::new();
        s.set(68, 100);
        assert!(all_lines(&book, &s).lines.is_empty(), "100 is no bonus");
        s.set(338, 10).set(339, 10).set(340, 10);
        let t: Vec<String> = all_lines(&book, &s).lines.into_iter().map(|l| l.text).collect();
        assert!(t.contains(&"10% Chance to Avoid Damage".to_string()), "{t:?}");
        let mut localized = StatMap::new();
        localized.set(338, 10).set(339, 10).set(340, 10).set_text("AdvStatsAvoidAll", "%d%% Schaden vermeiden").set_text("AdvStatsGroupDefense", "Abwehr");
        let t: Vec<String> = all_lines(&book, &localized).lines.into_iter().map(|l| l.text).collect();
        assert_eq!(t, ["Abwehr", "10% Schaden vermeiden"]);
    }

    #[test]
    fn all_stats_text_falls_back_to_a_generic_line() {
        let b = Book::parse("statbook\t1\ngroup\tg\tG\nall\tstat\t17\t-\t-\nall\tstat\t9000\t-\t-\n");
        let mut s = StatMap::new();
        s.set(17, 3).set(9000, 4);
        let t: Vec<String> = all_lines(&b, &s).lines.into_iter().map(|l| l.text).collect();
        assert_eq!(t, ["G", "stat 17: 3", "stat 9000: 4"]);
        s.set_line(17, "\u{ff}c3+3% Damage\u{ff}c0");
        assert_eq!(all_lines(&b, &s).lines[1].text, "+3% Damage");
    }

    #[test]
    fn state_switches_tabs_between_sheet_pages_and_all_stats() {
        let mut st = StatBookState::new(sample());
        assert_eq!((st.tabs().count(), st.view()), (4, BookView::Sheet));
        assert_eq!(st.tab_labels(), ["Character", "Offense", "Resistances", "All Stats"]);
        assert!(st.select_tab(2));
        assert_eq!(st.view(), BookView::Page(1));
        assert!(st.select_tab(3));
        assert_eq!(st.view(), BookView::AllStats);
        assert!(!st.select_tab(4));
        assert!(st.select_tab(0));
        assert_eq!(st.view(), BookView::Sheet);
        st.step_tab(-1);
        assert_eq!(st.view(), BookView::AllStats, "back from the sheet wraps to All Stats");
        st.step_tab(1);
        assert_eq!(st.view(), BookView::Sheet);
        assert_eq!(
            st.take_events(),
            [StatBookEvent::TabChanged { tab: 2 }, StatBookEvent::TabChanged { tab: 3 }, StatBookEvent::TabChanged { tab: 0 }, StatBookEvent::TabChanged { tab: 3 }, StatBookEvent::TabChanged { tab: 0 }]
        );
        assert!(st.select_tab(0) && st.take_events().is_empty(), "selecting the tab already shown is silent");
        st.set_labels("Sheet", "Everything");
        assert_eq!(st.tab_labels()[0], "Sheet");
        assert_eq!(st.tab_labels()[3], "Everything");
    }

    #[test]
    fn keyboard_steps_tabs_and_scrolls_pages() {
        let mut st = StatBookState::plain();
        let tabs = st.tabs().count();
        assert!(st.key(&Key::Right));
        assert_eq!(st.view(), BookView::Page(0));
        assert!(st.key(&Key::Left) && st.key(&Key::Left));
        assert_eq!(st.view(), BookView::AllStats, "the last tab is All Stats");
        assert_eq!(st.tabs().current, tabs - 1);
        assert!(!st.key(&Key::Escape) && !st.key(&Key::Char('x')), "the host keeps keys the panel has no use for");
        st.select_tab(2);
        let layout = st.layout(Rect::new(0., 0., 600., 200.), 20., 20.);
        st.pointer(&layout, &hover([-1., -1.]), 0., &no_text);
        let capacity = layout.line_capacity();
        assert_eq!(capacity, 9);
        let total = page_line_count(&st.book().pages[1]);
        assert!(total > 2 * capacity);
        assert!(st.key(&Key::Down) && st.page_scroll() == 1);
        assert!(st.key(&Key::PageDown) && st.page_scroll() == 1 + capacity);
        assert!(st.key(&Key::End));
        let end = st.page_scroll();
        assert_eq!(end, total - capacity);
        assert!(st.key(&Key::Down) && st.page_scroll() == end, "scroll stops at the last line");
        assert!(st.key(&Key::Home) && st.page_scroll() == 0);
        assert!(st.key(&Key::Up) && st.page_scroll() == 0);
        st.key(&Key::Down);
        st.select_tab(3);
        assert_eq!(st.page_scroll(), 0, "a tab change scrolls back to the top");
    }

    #[test]
    fn clicking_folder_tabs_selects_them() {
        let mut st = StatBookState::new(sample());
        let layout = st.layout(Rect::new(100., 50., 400., 300.), 30., 20.);
        assert_eq!(layout.tabs.len(), 4);
        assert_eq!(layout.tab_at([105., 60.]), Some(0));
        assert_eq!(layout.tab_at([495., 79.]), Some(3));
        assert_eq!(layout.tab_at([495., 81.]), None, "below the strip is the body");
        assert_eq!(layout.tab_at([99., 60.]), None);
        for want in [2, 0, 3, 1] {
            let out = st.pointer(&layout, &press(center(layout.tabs[want as usize])), 0., &no_text);
            assert_eq!((out.taken, out.tab_clicked, st.tabs().current), (true, Some(want), want));
        }
        let hover_out = st.pointer(&layout, &hover(center(layout.tabs[2])), 0., &no_text);
        assert_eq!((hover_out.tab_clicked, st.hovered_tab(), st.tabs().current), (None, Some(2), 1), "hovering does not select");
        let outside = st.pointer(&layout, &press([5., 5.]), 0., &no_text);
        assert!(!outside.taken && st.tabs().current == 1);
    }

    #[test]
    fn wheel_scrolls_a_page_only_over_the_panel() {
        let mut st = StatBookState::plain();
        st.select_tab(2);
        let layout = st.layout(Rect::new(0., 0., 600., 160.), 20., 20.);
        let inside = center(layout.body);
        assert_eq!(layout.line_capacity(), 7);
        let out = st.pointer(&layout, &wheel(inside, -1), 0., &no_text);
        assert!(out.taken);
        assert_eq!(st.page_scroll(), WHEEL_ROWS as usize, "a notch down scrolls a few lines");
        st.pointer(&layout, &wheel(inside, 1), 0., &no_text);
        assert_eq!(st.page_scroll(), 0);
        st.pointer(&layout, &wheel([900., 900.], -1), 0., &no_text);
        assert_eq!(st.page_scroll(), 0, "a wheel away from the panel does nothing");
        st.pointer(&layout, &wheel(inside, 1), 0., &no_text);
        assert_eq!(st.page_scroll(), 0, "no scrolling above the first line");
    }

    #[test]
    fn page_snapshot_clips_lines_to_the_body() {
        let mut st = StatBookState::new(sample());
        st.select_tab(1);
        let layout = st.layout(Rect::new(0., 0., 400., 100.), 20., 20.);
        let values = StatMap::new();
        let snap = st.snapshot(&layout, &values);
        assert_eq!(snap.tabs.len(), 4);
        assert!(snap.tabs[1].active && !snap.tabs[0].active);
        assert_eq!(snap.tabs[2].rect, layout.tabs[2]);
        let BodySnapshot::Page(page) = snap.body else { panic!() };
        assert_eq!((page.id.as_str(), page.title.as_str(), page.total, page.first), ("offense", "Offense", 6, 0));
        assert_eq!(page.lines.len(), 4, "four lines fit the 80 px body");
        assert!(page.more_below);
        assert_eq!(page.lines[1].rect, layout.line_rect(1));
        st.scroll_page(10);
        let BodySnapshot::Page(end) = st.snapshot(&layout, &values).body else { panic!() };
        assert_eq!((end.first, end.lines.len(), end.more_below), (2, 4, false));
        let tall = st.layout(Rect::new(0., 0., 400., 400.), 20., 20.);
        let BodySnapshot::Page(all) = st.snapshot(&tall, &values).body else { panic!() };
        assert_eq!((all.first, all.lines.len()), (0, 6), "lines past the page are not part of the snapshot");
        assert!(matches!(all.lines[3].line, Line::Pair { right: None, .. }));
        st.select_tab(0);
        assert_eq!(st.snapshot(&tall, &values).body, BodySnapshot::Sheet);
    }

    fn all_stats_state() -> (StatBookState, StatBookLayout, StatMap) {
        let mut st = StatBookState::plain();
        let all_tab = st.tabs().all_stats();
        st.select_tab(all_tab);
        let layout = st.layout(Rect::new(0., 0., 400., 300.), 20., 20.);
        (st, layout, rich_values())
    }

    fn type_into_search(st: &mut StatBookState, layout: &StatBookLayout, text: &str) {
        let search = layout.list.search.expect("a search field");
        st.pointer(layout, &press(center(search)), 0., &no_text);
        assert!(st.list().search_focused());
        for c in text.chars() {
            assert!(st.key(&Key::Char(c)));
        }
    }

    #[test]
    fn all_stats_snapshot_lists_groups_and_counts() {
        let (mut st, layout, values) = all_stats_state();
        let BodySnapshot::AllStats(snap) = st.snapshot(&layout, &values).body else { panic!() };
        assert_eq!(snap.query, "");
        assert_eq!(snap.search_rect, layout.list.search);
        assert!(snap.rows[0].heading && snap.rows[0].text == "Offense" && snap.rows[0].stat == 0);
        assert_eq!(snap.rows[0].rect, layout.list.slot_rect(0));
        assert_eq!(snap.total_rows, 4);
        assert_eq!(snap.count_text(), "4/4");
        assert!(snap.rows.iter().any(|r| r.text == "Adds 1-5 Fire Damage" && r.stat == 48));
        assert_eq!(snap.first_visible, 0);
        assert_eq!(snap.scroll_thumb, None, "everything fits");
    }

    #[test]
    fn all_stats_search_filters_live_while_typing() {
        let (mut st, layout, values) = all_stats_state();
        st.refresh(&values);
        st.open();
        type_into_search(&mut st, &layout, "FIRE");
        assert_eq!(st.query(), "FIRE");
        assert_eq!(texts(&st), ["Offense", "Adds 1-5 Fire Damage", "Resistances", "Fire Resist +30%"]);
        assert_eq!(st.take_events().last(), Some(&StatBookEvent::QueryChanged { query: "FIRE".into() }));
        let BodySnapshot::AllStats(snap) = st.snapshot(&layout, &values).body else { panic!() };
        assert_eq!((snap.shown_rows, snap.total_rows, snap.count_text().as_str()), (2, 4, "2/4"));
        assert!(snap.search_focused);
        let hit = snap.rows.iter().find(|r| r.text == "Adds 1-5 Fire Damage").unwrap();
        assert_eq!((hit.match_range, hit.hit(), hit.pre()), (Some((9, 4)), "Adds 1-5 Fire", "Adds 1-5 "));
        let head = &snap.rows[0];
        assert_eq!((head.match_range, head.hit(), head.pre()), (None, "", ""));
        assert!(st.key(&Key::Backspace) && st.key(&Key::Backspace));
        assert_eq!(st.query(), "FI");
        assert!(st.key(&Key::Escape));
        assert_eq!((st.query(), st.shown().len()), ("", 7), "Escape clears the search and shows everything");
        assert!(!st.captures_keyboard());
        assert_eq!(st.take_events().last(), Some(&StatBookEvent::QueryChanged { query: String::new() }));
    }

    #[test]
    fn set_query_filters_without_a_focused_box() {
        let (mut st, _layout, values) = all_stats_state();
        st.refresh(&values);
        assert!(st.set_query("  attack  "));
        assert_eq!(st.query(), "attack");
        assert_eq!(texts(&st), ["Offense", "+50% Attack Rating", "Speed", "+20% Attack Speed from Skills"]);
        assert!(!st.set_query("  attack  "));
        assert!(st.set_query("nothing like this"));
        assert!(st.shown().is_empty());
        assert!(st.set_query(""));
        assert_eq!(st.shown().len(), 7);
    }

    #[test]
    fn search_survives_refreshes_with_changing_values() {
        let (mut st, _layout, mut values) = all_stats_state();
        st.refresh(&values);
        st.set_query("fire");
        assert_eq!(st.shown().len(), 4);
        values.set(48, 0).set(49, 0);
        st.refresh(&values);
        assert_eq!(texts(&st), ["Resistances", "Fire Resist +30%"], "a stat that went to zero leaves the list");
        assert_eq!(st.list().count(), 2);
    }

    #[test]
    fn all_stats_rows_scroll_and_the_bar_appears() {
        let (mut st, _layout, mut values) = all_stats_state();
        for stat in [93u16, 105, 99, 102, 96, 60, 62, 76, 77, 74, 27, 86, 139, 138, 114, 28, 154, 127, 80, 79, 85, 87, 89] {
            values.set(stat, 3);
        }
        let layout = st.layout(Rect::new(0., 0., 400., 200.), 20., 20.);
        let BodySnapshot::AllStats(snap) = st.snapshot(&layout, &values).body else { panic!() };
        assert!(st.list().count() > st.list().page_rows());
        assert!(snap.scroll_thumb.is_some());
        let rows = snap.rows.len();
        assert!(rows >= st.list().page_rows() as usize && rows <= st.list().page_rows() as usize + 1, "only the rows in view are described");
        let inside = center(layout.list.view);
        st.pointer(&layout, &wheel(inside, -1), 0., &no_text);
        assert_eq!(st.list().first_visible(), WHEEL_ROWS);
        let BodySnapshot::AllStats(next) = st.snapshot(&layout, &values).body else { panic!() };
        assert_eq!(next.first_visible, WHEEL_ROWS);
        assert_eq!(next.rows[0].index, WHEEL_ROWS);
        assert_eq!(next.rows[0].rect, layout.list.slot_rect(0));
    }

    #[test]
    fn clicking_an_all_stats_row_selects_it_and_go_follows_its_stat() {
        let (mut st, layout, values) = all_stats_state();
        st.refresh(&values);
        let row = st.shown().iter().position(|s| st.all_list().lines[s.index].text == "+50% Attack Rating").unwrap() as u32;
        let slot = layout.list.slot_rect(row);
        let out = st.pointer(&layout, &press(center(slot)), 0., &no_text);
        assert_eq!(out.row_pressed, Some(row));
        assert_eq!(st.list().selected(), Some(row));
        assert_eq!(st.view(), BookView::AllStats, "a click selects only");
        assert!(st.key(&Key::Enter));
        let tab = st.book().tab_of_stat(119).unwrap();
        assert_eq!(st.tabs().current, tab);
        assert_eq!(st.view(), BookView::Page(st.book().pages.iter().position(|p| p.id == "offense").unwrap()));
        assert_eq!(st.take_events().last(), Some(&StatBookEvent::TabChanged { tab }));
        let none = st.pointer(&layout, &press(center(layout.list.view)), 0., &no_text);
        assert_eq!(none.row_pressed, None, "only the All Stats tab has rows");
    }

    #[test]
    fn go_to_row_ignores_headings_unknown_rows_and_missing_selection() {
        let (mut st, _layout, values) = all_stats_state();
        st.refresh(&values);
        assert_eq!(st.go_to_row(0), None, "a heading has no stat");
        assert_eq!(st.go_to_row(999), None);
        assert_eq!(st.go_to_selected(), None);
        assert!(!st.key(&Key::Enter), "Enter with nothing selected is not taken");
        assert_eq!(st.view(), BookView::AllStats);
        st.key(&Key::Down);
        assert!(st.list().selected().is_some(), "arrow keys move the list selection");
    }

    #[test]
    fn leaving_all_stats_drops_the_search_focus() {
        let (mut st, layout, values) = all_stats_state();
        st.open();
        st.refresh(&values);
        type_into_search(&mut st, &layout, "fi");
        assert!(st.captures_keyboard());
        assert!(st.key(&Key::Left), "a focused search box keeps Left for its caret");
        assert_eq!(st.view(), BookView::AllStats);
        st.select_tab(1);
        assert!(!st.captures_keyboard());
        st.close();
        assert!(!st.is_open() && !st.captures_keyboard());
        st.toggle();
        assert!(st.is_open());
    }

    #[test]
    fn mod_books_load_or_fall_back_with_the_reason() {
        let (st, err) = StatBookState::from_mod_text(None);
        assert_eq!((err, st.book().pages.len() >= 6), (None, true));
        let (st, err) = StatBookState::from_mod_text(Some(SAMPLE));
        assert_eq!((err, st.tabs().count()), (None, 4));
        let (st, err) = StatBookState::from_mod_text(Some("statbook\t1\npage\ta\tA\nbogus\n"));
        assert_eq!(err.map(|e| (e.line, e.what)), Some((3, "unknown record")));
        assert!(st.book().pages.len() >= 6, "the plain book stands in");
        let (_, err) = StatBookState::from_mod_text(Some("statbook\t1\n"));
        assert_eq!(err.map(|e| e.what), Some("the book has no page"));
    }

    #[test]
    fn loading_a_book_keeps_the_tab_when_it_still_exists() {
        let mut st = StatBookState::plain();
        st.select_tab(2);
        st.take_events();
        assert!(st.load_book_text("statbook\t1\nnope\n").is_err());
        assert!(st.book().pages.len() >= 6, "a bad text leaves the book alone");
        st.load_book_text(SAMPLE).unwrap();
        assert_eq!((st.tabs().count(), st.tabs().current), (4, 2));
        assert!(st.take_events().is_empty());
        st.select_tab(3);
        st.take_events();
        st.set_book(Book::parse("statbook\t1\npage\ta\tA\nsection\tS\nrow\tL\t1\t%d\tw\t-\t-\th\n"));
        assert_eq!((st.view(), st.tabs().count()), (BookView::Sheet, 3));
        assert_eq!(st.take_events(), [StatBookEvent::TabChanged { tab: 0 }]);
    }

    #[test]
    fn custom_book_all_stats_use_its_own_strings() {
        let book = Book::parse("statbook\t1\npage\ta\tA\nsection\tS\nrow\tHP\t7\t%d\tr\t-\t-\th\ngroup\tg\tVitals\nall\tstat\t7\t-\t-\n");
        let mut st = StatBookState::new(book);
        let mut s = StatMap::new();
        s.set(7, 120).set_text("g", "Lebenskraft");
        st.refresh(&s);
        assert_eq!(texts(&st), ["Lebenskraft", "120 HP"]);
    }

    #[test]
    fn a_themed_layout_takes_the_panels_own_tabs_and_keeps_the_rows_inside_the_stone() {
        let state = StatBookState::new(Book::parse(SAMPLE));
        let count = state.tabs().count() as usize;
        let tabs: Vec<Rect> = (0..count).map(|i| Rect::new(60. + 110. * i as f32, 20., 100., 40.)).collect();
        let stone = Rect::new(50., 300., 600., 400.);
        let panel = Rect::new(40., 0., 640., 720.);
        let layout = state.layout_themed(panel, tabs.clone(), stone, 20.).expect("one art tab per book tab");
        assert!(layout.themed && layout.tabs == tabs);
        assert_eq!(layout.tab_at([65., 30.]), Some(0));
        assert_eq!(layout.tab_at([60. + 110. * (count - 1) as f32 + 5., 30.]), Some(count as i32 - 1));
        assert_eq!(layout.tab_at([60. + 105., 30.]), None, "the gap between two tabs is no tab");
        assert!(layout.tab_strip.contains([65., 30.]) && layout.tab_strip.bottom() == 60.);
        let inner = layout.body;
        assert!(inner.x > stone.x && inner.y > stone.y && inner.right() < stone.right() && inner.bottom() < stone.bottom(), "{inner:?}");
        assert!(layout.line_capacity() >= 10 && layout.line_rect(0).y >= stone.y);
        assert!(state.layout_themed(panel, tabs[1..].to_vec(), stone, 20.).is_none(), "a tab count the book does not have falls back to its own strip");
        assert!(!state.layout(panel, 24., 20.).themed);
    }

    #[test]
    fn the_chrome_follows_the_tab_and_covers_the_sheet_only_off_the_sheet_tab() {
        let mut state = StatBookState::new(Book::parse(SAMPLE));
        assert_eq!((state.chrome().selected_tab, state.chrome().page_body), (0, false));
        state.select_tab(1);
        assert_eq!((state.chrome().selected_tab, state.chrome().page_body), (1, true));
        state.select_tab(state.tabs().all_stats());
        assert_eq!((state.chrome().selected_tab, state.chrome().page_body), (state.tabs().all_stats() as usize, true));
    }

    #[test]
    fn all_stats_populates_from_book_catalog_when_every_bonus_stat_is_zero() {
        let mut st = StatBookState::plain();
        st.select_tab(st.tabs().all_stats());
        let layout = st.layout(Rect::new(0., 0., 400., 300.), 20., 20.);
        let zero = StatMap::new();
        let BodySnapshot::AllStats(snap) = st.snapshot(&layout, &zero).body else { panic!() };
        assert!(snap.total_rows > 0 && snap.shown_rows == snap.total_rows, "expected catalog rows, got {}", snap.count_text());
        assert!(!snap.rows.is_empty());
        assert!(st.set_query("fire"));
        let BodySnapshot::AllStats(filtered) = st.snapshot(&layout, &zero).body else { panic!() };
        assert!(filtered.shown_rows > 0 && filtered.shown_rows < filtered.total_rows, "search filters catalog: {}", filtered.count_text());
        let first_stat = filtered.rows.iter().find(|r| !r.heading).expect("filtered stat row").index;
        assert!(st.go_to_row(first_stat).is_some(), "catalog rows navigate to their themed page");
    }

    #[test]
    fn all_stats_paired_resistance_and_absorb_rows_format_labels_without_stat_id_fallback() {
        let book = Book::parse(DEFAULT_BOOK);
        let mut p = StatMap::new();
        for (stat, value) in [(45, 50), (46, 5), (39, 30), (41, -10), (43, 25), (37, 15), (142, 12), (143, 8)] {
            p.values.insert((stat, false), value);
        }
        let list = all_lines(&book, &p);
        let texts: Vec<&str> = list.lines.iter().map(|l| l.text.as_str()).collect();
        assert!(texts.contains(&"+50% Poison Resistance"), "{texts:?}");
        assert!(texts.contains(&"+5% Maximum Poison Resistance"), "{texts:?}");
        assert!(texts.contains(&"+30% Fire Resistance"), "{texts:?}");
        assert!(texts.contains(&"-10% Lightning Resistance"), "{texts:?}");
        assert!(texts.contains(&"+25% Cold Resistance"), "{texts:?}");
        assert!(texts.contains(&"+15% Magic Resistance"), "{texts:?}");
        assert!(texts.contains(&"+12% Fire Absorb"), "{texts:?}");
        assert!(texts.contains(&"+8 Fire Absorb"), "{texts:?}");
        assert!(texts.iter().all(|t| !t.starts_with("stat ")), "{texts:?}");
    }

    #[test]
    fn classic_controls_handle_advanced_tabs_toggle_search_and_go_arrow() {
        use crate::character_panel::book::{BookAll, BookAllRow, BookCell, BookImage, BookLine, BookSlots};

        let mut st = StatBookState::new(sample());
        let s = 1.8f32;
        let ox = 240. + 80. * s;
        let oy = 60. * s;
        let panel = Rect::new(ox, oy, 320. * s, 432. * s);
        let stone = Rect::new(ox, oy + 69. * s, 320. * s, 363. * s);
        let tabs: Vec<Rect> = [45., 37., 45., 37.]
            .iter()
            .scan(ox, |x, &w| {
                let r = Rect::new(*x, oy, w * s, 18. * s);
                *x += w * s;
                Some(r)
            })
            .collect();
        let make_cell = |y: f32| BookCell {
            art: None,
            label: Rect::new(ox + 9. * s, y, 186. * s, 13. * s),
            value: Rect::new(ox + 200. * s, y, 110. * s, 13. * s),
        };
        let lines: Vec<BookLine> = (0..4)
            .map(|i| {
                let y = oy + (77. + 14. * i as f32) * s;
                BookLine {
                    rect: Rect::new(ox + 6. * s, y, 308. * s, 13. * s),
                    rule: None,
                    heading: Rect::new(ox + 6. * s, y, 308. * s, 13. * s),
                    full: make_cell(y),
                    left: make_cell(y),
                    right: make_cell(y),
                }
            })
            .collect();
        let all_rows: Vec<BookAllRow> = (0..5)
            .map(|i| {
                let y = oy + (93. + 14. * i as f32) * s;
                BookAllRow {
                    rule: None,
                    heading: Rect::new(ox + 6. * s, y, 308. * s, 13. * s),
                    art: None,
                    text: Rect::new(ox + 10. * s, y, 285. * s, 13. * s),
                    go: Some(BookImage {
                        sheet: "PANEL\\StatBook\\Go".into(),
                        frame: 0,
                        rect: Rect::new(ox + 299. * s, y, 13. * s, 13. * s),
                    }),
                }
            })
            .collect();
        let search_slot = Rect::new(ox + 150. * s, oy + 77. * s, 164. * s, 13. * s);
        let slots = BookSlots {
            scale: s,
            lines,
            all: Some(BookAll {
                label: None,
                slot: Some(BookImage { sheet: "PANEL\\StatBook\\Cells".into(), frame: 6, rect: search_slot }),
                input: Rect::new(ox + 153. * s, oy + 78. * s, 158. * s, 11. * s),
                count: Rect::new(ox + 8. * s, oy + 77. * s, 92. * s, 13. * s),
                rows: all_rows.clone(),
                track: None,
                thumb: None,
            }),
        };
        let adv = Rect::new(ox + 142. * s, oy + 340. * s, 23. * s, 26. * s);
        let toggle = Rect::new(ox + 296. * s, oy + 19. * s, 14. * s, 14. * s);
        let layout = st.layout_authored(panel, tabs, stone, 14. * s, slots).unwrap().with_controls(Some(adv), Some(toggle));
        let values = rich_values();
        st.open();
        st.refresh(&values);

        assert_eq!(st.view(), BookView::Sheet);
        assert_eq!(st.tabs_placement(), TabsPlacement::Top);
        let ignored_toggle = st.pointer(&layout, &press(center(toggle)), 0., &no_text);
        assert!(!ignored_toggle.tabs_toggle_clicked && st.tabs_placement() == TabsPlacement::Top);

        let open_all = st.pointer(&layout, &press(center(adv)), 0., &no_text);
        assert!(open_all.taken && open_all.advanced_clicked && st.view() == BookView::AllStats);

        let flip = st.pointer(&layout, &press(center(toggle)), 0., &no_text);
        assert!(flip.taken && flip.tabs_toggle_clicked && st.tabs_placement() == TabsPlacement::Side);
        assert_eq!(st.take_events().last(), Some(&StatBookEvent::TabsPlacementToggled { placement: TabsPlacement::Side }));
        let ignored_adv = st.pointer(&layout, &press(center(adv)), 0., &no_text);
        assert!(!ignored_adv.advanced_clicked);

        type_into_search(&mut st, &layout, "fire");
        assert_eq!(texts(&st), ["Offense", "Adds 1-5 Fire Damage"]);
        let text_click = st.pointer(&layout, &press(center(all_rows[1].text)), 0.5, &no_text);
        assert_eq!((text_click.row_pressed, text_click.go_clicked, st.view()), (Some(1), None, BookView::AllStats));
        let go_rect = all_rows[1].go.as_ref().unwrap().rect;
        let go_click = st.pointer(&layout, &press(center(go_rect)), 0.6, &no_text);
        assert_eq!((go_click.go_clicked, go_click.tab_clicked, st.view()), (Some(1), Some(1), BookView::Page(0)));

        st.pointer(&layout, &wheel(center(stone), -1), 0.7, &no_text);
        assert!(st.page_scroll() > 0, "classic themed page scrolls with mouse wheel");
        st.pointer(&layout, &wheel(center(stone), 1), 0.8, &no_text);
        assert_eq!(st.page_scroll(), 0);
    }

    #[test]
    fn side_placement_clamps_sheet_tab_steps_1_to_all_and_preserves_tab_on_toggle() {
        let mut st = StatBookState::new(sample());
        let all = st.tabs().all_stats();
        assert_eq!((st.tabs().current, st.tabs_placement(), st.chrome().side_mode), (0, TabsPlacement::Top, false));

        // Top tab 0 -> Side clamps to 1 and marks side_mode in chrome.
        assert_eq!(st.toggle_tabs_placement(), TabsPlacement::Side);
        assert_eq!((st.tabs().current, st.view(), st.chrome().side_mode, st.chrome().page_body), (1, BookView::Page(0), true, false));
        assert_eq!(
            st.take_events(),
            [StatBookEvent::TabChanged { tab: 1 }, StatBookEvent::TabsPlacementToggled { placement: TabsPlacement::Side }]
        );

        // Selecting tab 0 in Side mode clamps to 1; invalid tabs still fail.
        assert!(st.select_tab(2));
        st.take_events();
        assert!(st.select_tab(0));
        assert_eq!(st.tabs().current, 1);
        assert!(!st.select_tab(-1) && !st.select_tab(99));

        // step_tab in Side wraps across 1..=all_stats, never 0.
        st.step_tab(-1);
        assert_eq!(st.tabs().current, all, "step backward from 1 wraps to All Stats");
        st.step_tab(1);
        assert_eq!(st.tabs().current, 1, "step forward from All Stats wraps to 1, never 0");
        st.step_tab(1);
        assert_eq!(st.tabs().current, 2);

        // Side -> Top preserves active tab 1..=all_stats; Top tab 3 -> Side stays 3.
        st.select_tab(all);
        st.take_events();
        assert_eq!(st.toggle_tabs_placement(), TabsPlacement::Top);
        assert_eq!((st.tabs().current, st.chrome().side_mode, st.chrome().page_body), (all, false, true));
        assert_eq!(st.take_events(), [StatBookEvent::TabsPlacementToggled { placement: TabsPlacement::Top }]);
        assert_eq!(st.toggle_tabs_placement(), TabsPlacement::Side);
        assert_eq!(st.tabs().current, all, "entering Side from All Stats preserves tab");
        assert_eq!(st.take_events(), [StatBookEvent::TabsPlacementToggled { placement: TabsPlacement::Side }]);

        // set_tabs_placement clamps silently without emitting any event.
        st.set_tabs_placement(TabsPlacement::Top);
        assert!(st.take_events().is_empty());
        assert!(st.select_tab(0));
        st.take_events();
        st.set_tabs_placement(TabsPlacement::Side);
        assert_eq!((st.tabs_placement(), st.tabs().current), (TabsPlacement::Side, 1));
        assert!(st.take_events().is_empty(), "set_tabs_placement emits no event");

        // pointer() handles tabs_toggle in Side mode even with a zero tab[0] rect.
        let panel = Rect::new(200., 50., 400., 400.);
        let tabs = vec![
            Rect::new(0., 0., 0., 0.),
            Rect::new(210., 100., 50., 30.),
            Rect::new(210., 135., 50., 30.),
            Rect::new(210., 170., 50., 30.),
        ];
        let toggle = Rect::new(550., 60., 30., 30.);
        let layout = st.layout_themed(panel, tabs, Rect::new(270., 100., 300., 300.), 20.).unwrap().with_controls(None, Some(toggle));
        assert_eq!(layout.tab_at([0., 0.]), None, "zero-sized tab 0 is never hit");
        assert!(layout.tab_strip.x >= 210., "tab_strip ignores zero-sized tab 0");
        let hit = st.pointer(&layout, &press(center(toggle)), 0., &no_text);
        assert!(hit.taken && hit.tabs_toggle_clicked && st.tabs_placement() == TabsPlacement::Top);
        assert_eq!(st.tabs().current, 1);
    }
}
