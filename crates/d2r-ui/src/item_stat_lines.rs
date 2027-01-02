//! Item tooltip property lines from the decoded stat lists of an identified ordinary item
//! (`d2_items::item_stats`), worded with the installed `itemstatcost.txt` description columns and
//! `item-modifiers.json` strings. Formatting only: values the tables cannot word exactly stay [`StatLine::Unknown`]
//! with their raw id, param and value, and an incomplete stat list ends with [`StatLine::Incomplete`].
//!
//! Input: one [`StatValue`] per decoded stat, `value` in save units (`d2_items::item_stats::ItemStat::value`,
//! the client's `HoverStat::value`: the wire value minus `Save Add`, before `ValShift`, so `maxhp` is whole life
//! points; HYPOTHESIS: the tooltip shows the value as the item writer saves it). The caller passes the lists it shows
//! together (base and runeword lists); equal `(id, param)` pairs are summed and a sum of 0 gives no line (a stat list
//! keeps no zero stat, `STATLIST_SetStat` reconstruction; the item writer never writes 0).
//!
//! The hover path ([`property_lines`]) keeps the sources of unknown values apart:
//! - a stat the tables cannot word: [`StatLine::Unknown`] with its [`Why`] (drawn as its `Stat` name and value);
//! - the installed tables were not read: every stat [`StatLine::Unknown`] with [`Why::NoTables`] (drawn as
//!   `stat <id>` and value);
//! - decoding stopped inside a list: [`StatLine::Incomplete`] last (drawn `...`);
//! - the item has stat lists that were not decoded: [`StatLine::NotDecoded`] alone (drawn `?`).
//!
//! SOURCE (installed host tables, read locally 2026-11-27):
//! - `itemstatcost.txt` columns `Stat`, `*ID`, `Save Param Bits`, `op`, `descpriority`, `descfunc`,
//!   `descstrpos`, `descstrneg`, `descstr2`, `dgrp`, `dgrpfunc`, `dgrpstrpos`, `dgrpstrneg`, `dgrpstr2`. Installed
//!   descfuncs: 19 (165 rows), 17 / 18 (by time), 15 (6 procs), 29, 22, 12, 5, 11, 13, 14, 16, 23, 24, 27, 28.
//! - `charstats.txt` `StrAllSkills`, `StrSkillTab1..3`, `StrClassOnly` (keys into `item-modifiers.json`);
//!   `skills.txt` `*Id`, `charclass`, `skilldesc`; `skilldesc.txt` `str name` (keys into `skills.json`);
//!   `playerclass.txt` `Code` (class id order, [`crate::skill_tree_panel::class_index`]).
//! - `properties.txt`: `hit-skill` / `att-skill` / `gethit-skill` / `kill-skill` / `death-skill` / `levelup-skill`
//!   use property func 11, `charged` func 19, `skilltab` func 10, `skill` / `oskill` / `aura` func 22.
//!
//! SOURCE (D2MOO 2eef3a65 and its public `D2Common/src/Items/ItemMods.cpp`):
//! - property func 11 (procs): param = `(level & 63) + (skill << 6)`, value = the chance.
//! - property func 19 / `ITEMMODS_UpdateItemWithSkillCharges` (charges, D2Skills.cpp 1768, Skills.cpp 1145-1170):
//!   param = `(level & 63) + (skill << 6)`, value = `(max << 8) + current`.
//! - property func 10 (skill tab): param = `tab % 3 + 8 * (tab / 3)`; D2Skills.cpp 2013 reads it as
//!   `SkillPage + 8 * class - 1`, so class = param / 8 and `StrSkillTab{param % 8 + 1}`.
//! - `item_singleskill` / `item_nonclassskill` / `item_aura` param = skill id (D2Skills.cpp 2017-2054,
//!   Skills.cpp 2878, the aura value is its level); `item_addclassskills` param = class (D2Skills.cpp 2004).
//!
//! Public documentation (D2R Data Guide, corrected community edition, locbones.github.io/D2R_DataGuide,
//! `#ItemStatCost`, marked work in progress): descfunc 0 = not shown; 19 = sprintf of `descstrpos` (`descstrneg` for a
//! negative value) with `descstr2` added when not empty; 29 = the same with the absolute value; 13 = `StrAllSkills`;
//! 14 = `StrSkillTab#`; 15 = skill name, level and chance; 16 = skill name with the value as level; 24 = skill, level,
//! max and current charges; 27 = skill name + `StrClassOnly`, value as level; 28 = skill name; `descpriority` higher
//! sorts first, ties keep file order; `dgrp`: when every stat of the group is on the unit the group line replaces
//! the single lines.
//!
//! Rules here:
//! - descfunc 23 (reanimate): the value and the monstats name of the param (`*hcIdx`).
//! - Worded: descfunc 19 and 29 (through the existing [`format_value`]), 13 and 14 (charstats template +
//!   [`format_value`]), 15, 16, 24, 27, 28 ([`sprintf`], `%d` / `%+d` / `%u` / `%s` in order, every value used).
//! - Order: `descpriority` descending, then stat id ascending (= file order); a group line takes the highest member
//!   priority and the lowest member id (HYPOTHESIS: where the group line stands). Rows of one stat with several
//!   params run in descending param order: retail screenshot 08 of 2026-12-11 (item-tooltips 1212) lists Bloodletter's
//!   `item_singleskill` rows Whirlwind (151), Axe Mastery (128), Blade Mastery (127), while a 1.14d server writes the
//!   list in ascending (stat, param) order. Evidence covers `item_singleskill`; other stats follow the same rule
//!   (HYPOTHESIS).
//! - Group lines: only when every member is present with param 0 and the same value (HYPOTHESIS: one value fits the
//!   group string); otherwise the single lines.
//! - Not displayed: descfunc blank or 0 (e.g. `coldlength`, `poisonlength`, `item_levelreq`).
//! - items, by character level (`op` 2..5 with `op base` `level`): the shown value is
//!   `(value * level) >> op param`, worded by the row's own descfunc (installed: 19 with `descstr2` =
//!   "(Based on Character Level)"). `level` is the [`Viewer`]'s; without it, without an `op param` or with another
//!   `op base` the row stays [`Why::ByLevel`].
//!   - SOURCE (legacy code reconstruction, D2MOO `D2Common/src/D2StatList.cpp`, the op cases 2 to 5): the bonus
//!     is `(base >> ValShift) * value >> nOpParam` with base = the owner's `op base` stat.
//!   - Retail reference (Enigma): "+68 to
//!     Strength (Based on Character Level)" and "91% Better Chance of Getting Magic Items (Based on Character
//!     Level)". Enigma's rune word values are 6 and 8 in eighths per level; both lines fit level 91 and no other
//!     level (6 * 91 >> 3 = 68, 8 * 91 >> 3 = 91).
//!   - HYPOTHESIS: the percent ops 3 and 5 show the same shifted value (not on the reference); a result of 0
//!     keeps its line; a hireling's equipment takes the hireling's level (the host's choice of [`Viewer`]).
//!
//! UNRESOLVED (kept as [`StatLine::Unknown`], never guessed):
//! - A complete positive equal 17/18 pair uses the installed `strModEnhancedDamage` template.
//!   Blizzard's classic Insight listing documents a single Enhanced Damage modifier for this pair.
//! - Other damage pairs with both members present (including unequal 17/18): the installed
//!   `strModEnhancedDamage` / `strMod*DamageRange` strings exist but their selection rules are hardcoded in the client
//!   and not traced, so neither single line is printed. Poison damage (57, 58, 59) always: its values are frame-scaled
//!   and the length conversion is not traced.
//! - `op` 6 / 7 (by time, descfunc 17 / 18).
//! - descfunc 19 rows with param bits (including item_elemskill), and negative rows with distinct
//!   templates whose signed behavior is still untraced. The hpregen sign is evidenced by Blizzard's Honor
//!   and Malice listings and the installed ModStr2l / ModStr2w formats.
//! - descfuncs 5, 11, 12, 22 (value scaling / monster type not traced).
//! - descfunc 24 argument order current / maximum (HYPOTHESIS: the classic "(current/max Charges)").
//! - `descstr2` is joined with one space (HYPOTHESIS).
//! - With an incomplete list, every group or pair member becomes `ListIncomplete` (its partner may follow).
//! - Line colours of [`tooltip_lines`]: worded lines `MagicColor` (HYPOTHESIS: the classic blue properties); the
//!   visible markers for unknown values are the itemstatcost `Stat` name with param and value in red, not game text.
use std::collections::{BTreeMap, HashMap};

use crate::advanced_stats_panel::{ITEM_MODIFIERS, ITEMSTATCOST, format_value, strings_en};
use crate::item_tooltip::{Line, Tint};
use crate::skill_tree_panel::class_index;
use d2r_assets::monster_catalog;

pub const SKILLS: &str = "data/global/excel/skills.txt";
pub const SKILLDESC: &str = "data/global/excel/skilldesc.txt";
pub const PLAYERCLASS: &str = "data/global/excel/playerclass.txt";
pub const CHARSTATS: &str = "data/global/excel/charstats.txt";
pub const SKILL_STRINGS: &str = "data/local/lng/strings/skills.json";
pub const MONSTER_STRINGS: &str = "data/local/lng/strings/monsters.json";
pub const RUNE_STRINGS: &str = "data/local/lng/strings/item-runes.json";

/// Damage stat pairs whose combined wording is not traced (module note).
pub const DAMAGE_PAIRS: [(u16, u16); 7] = [(17, 18), (21, 22), (23, 24), (48, 49), (50, 51), (52, 53), (54, 55)];
/// Poison damage stats (module note).
pub const POISON: [u16; 3] = [57, 58, 59];
const STAT_LEVEL: u16 = 12;

/// The description columns of one `itemstatcost.txt` row with their `item-modifiers.json` strings. A string is
/// `None` when its key is blank or not installed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatTextRow {
    pub stat: String,
    /// `descpriority` (blank = 0)
    pub priority: i32,
    pub func: Option<u8>,
    pub desc_val: Option<u8>,
    pub op: Option<u8>,
    /// items: `op param` (`None`: no such column or a blank cell)
    pub op_param: Option<u8>,
    /// items: `op base` (`None`: no such column or a blank cell)
    pub op_base: Option<String>,
    pub param_bits: u8,
    pub pos_key: String,
    pub neg_key: String,
    pub str2_key: String,
    pub pos: Option<String>,
    pub neg: Option<String>,
    pub str2: Option<String>,
    pub group: Option<u16>,
    pub group_func: Option<u8>,
    pub group_val: Option<u8>,
    pub group_pos_key: String,
    pub group_neg_key: String,
    pub group_str2_key: String,
    pub group_pos: Option<String>,
    pub group_neg: Option<String>,
    pub group_str2: Option<String>,
}

/// `itemstatcost.txt` description rows by stat id (`*ID`, the row index without that column).
#[derive(Clone, Debug, Default)]
pub struct StatText {
    rows: BTreeMap<u16, StatTextRow>,
    stat_id_by_name: HashMap<String, u16>,
    enhanced_damage: Option<String>,
    socket_damage: HashMap<&'static str, String>,
    /// `ModStre9u` ("Repairs 1 durability in %d seconds") for `descfunc 11` when value < 100.
    repair_in_seconds: Option<String>,
}

const COLUMNS: [&str; 14] = [
    "Stat",
    "Save Param Bits",
    "op",
    "descpriority",
    "descfunc",
    "descstrpos",
    "descstrneg",
    "descstr2",
    "dgrp",
    "dgrpfunc",
    "dgrpstrpos",
    "dgrpstrneg",
    "dgrpstr2",
    "*ID",
];

fn header(text: &str) -> (Vec<&str>, impl Iterator<Item = Vec<&str>>) {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let head: Vec<&str> = lines.next().unwrap_or("").split('\t').map(str::trim).collect();
    let rows = lines.filter(|l| !l.trim().is_empty()).map(|l| l.split('\t').map(str::trim).collect());
    (head, rows)
}

fn cell<'a>(row: &[&'a str], col: usize) -> &'a str {
    row.get(col).copied().unwrap_or("")
}

impl StatText {
    /// `read` is any installed-file reader (`data/...` path -> bytes).
    pub fn load(read: impl Fn(&str) -> Result<Vec<u8>, String>) -> Result<Self, String> {
        let isc = read(ITEMSTATCOST).map_err(|e| format!("{ITEMSTATCOST}: {e}"))?;
        let mods = read(ITEM_MODIFIERS).map_err(|e| format!("{ITEM_MODIFIERS}: {e}"))?;
        let strings = strings_en(&String::from_utf8_lossy(&mods)).map_err(|e| format!("{ITEM_MODIFIERS}: {e}"))?;
        Self::parse(&String::from_utf8_lossy(&isc), &strings)
    }

    /// Every column of [`COLUMNS`] but `*ID` is required (a missing `op` would print by-level stats wrongly).
    pub fn parse(itemstatcost_txt: &str, strings: &HashMap<String, String>) -> Result<Self, String> {
        let (head, lines) = header(itemstatcost_txt);
        let pos = |name: &str| head.iter().position(|h| *h == name);
        let mut col = [0usize; COLUMNS.len() - 1];
        for (i, name) in COLUMNS[..COLUMNS.len() - 1].iter().enumerate() {
            col[i] = pos(name).ok_or_else(|| format!("itemstatcost.txt has no `{name}` column"))?;
        }
        let star = pos("*ID");
        // items: optional, a table without them words no by-level row
        let (op_param, op_base) = (pos("op param"), pos("op base"));
        let (desc_val, group_val) = (pos("descval"), pos("dgrpval"));
        let text = |k: &str| (!k.is_empty()).then(|| strings.get(k).cloned()).flatten();
        let mut rows = BTreeMap::new();
        let mut stat_id_by_name = HashMap::new();
        for (i, r) in lines.enumerate() {
            let c = |n: usize| cell(&r, col[n]);
            let id = match star.map(|s| cell(&r, s)).filter(|s| !s.is_empty()) {
                Some(s) => s.parse::<u16>().map_err(|_| format!("itemstatcost.txt row {i} has `*ID` {s}"))?,
                None => u16::try_from(i).map_err(|_| format!("itemstatcost.txt row {i}: too many rows"))?,
            };
            let stat = c(0).to_string();
            if !stat.is_empty() {
                stat_id_by_name.entry(stat.clone()).or_insert(id);
            }
            rows.insert(
                id,
                StatTextRow {
                    stat,
                    param_bits: c(1).parse().unwrap_or(0),
                    op: c(2).parse().ok(),
                    op_param: op_param.and_then(|col| cell(&r, col).parse().ok()),
                    op_base: op_base.map(|col| cell(&r, col)).filter(|s| !s.is_empty()).map(str::to_string),
                    priority: c(3).parse().unwrap_or(0),
                    func: c(4).parse().ok(),
                    desc_val: desc_val.and_then(|col| cell(&r, col).parse().ok()),
                    pos_key: c(5).to_string(),
                    neg_key: c(6).to_string(),
                    str2_key: c(7).to_string(),
                    pos: text(c(5)),
                    neg: text(c(6)),
                    str2: text(c(7)),
                    group: c(8).parse().ok().filter(|g| *g != 0),
                    group_func: c(9).parse().ok(),
                    group_val: group_val.and_then(|col| cell(&r, col).parse().ok()),
                    group_pos_key: c(10).to_string(),
                    group_neg_key: c(11).to_string(),
                    group_str2_key: c(12).to_string(),
                    group_pos: text(c(10)),
                    group_neg: text(c(11)),
                    group_str2: text(c(12)),
                },
            );
        }
        let socket_damage = SOCKET_TEMPLATES.into_iter().filter_map(|key| text(key).map(|value| (key, value))).collect();
        Ok(Self { rows, stat_id_by_name, enhanced_damage: text("strModEnhancedDamage"), socket_damage, repair_in_seconds: text("ModStre9u") })
    }

    pub fn get(&self, id: u16) -> Option<&StatTextRow> {
        self.rows.get(&id)
    }

    pub fn stat_id_by_name(&self, name: &str) -> Option<u16> {
        self.stat_id_by_name.get(name).copied()
    }

    /// Formats a single scalar character stat across `descfunc` 1..=5, 12, 19, 20, 21, and 29.
    pub fn format_stat_line(&self, stat: u16, value: i32) -> Option<String> {
        if value == 0 {
            return None;
        }
        let row = self.rows.get(&stat)?;
        if matches!(row.op, Some(2..=7)) || row.param_bits > 0 {
            return None;
        }
        let tmpl = if value < 0 { row.neg.as_deref()? } else { row.pos.as_deref()? };
        let line = match row.func? {
            f @ (1..=4 | 20 | 21) => return format_classic_or_printf(f, row.desc_val, tmpl, value),
            5 => {
                let pct = i32::try_from((i64::from(value) * 100) / 128).ok()?;
                format_descfunc_5(row.desc_val, tmpl, pct)?
            }
            12 => format_descfunc_12(tmpl, value)?,
            19 => format_value(tmpl, value)?,
            29 => format_value(tmpl, value.saturating_abs())?,
            _ => return None,
        };
        with_str2(&row.str2_key, row.str2.as_ref(), line).ok()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// One skill's localized name and class id (`None`: not a class skill or the class is not installed).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillName {
    pub name: Option<String>,
    pub class: Option<usize>,
}

/// One class's `charstats.txt` templates (`item-modifiers.json` text).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClassStrings {
    pub all_skills: Option<String>,
    /// `StrSkillTab1..3` (index = `SkillPage` - 1)
    pub tabs: [Option<String>; 3],
    pub only: Option<String>,
}

/// The names the skill and monster descfuncs fill in. Empty (`Default`) = every such line is unknown.
#[derive(Clone, Debug, Default)]
pub struct SkillNames {
    skills: BTreeMap<u16, SkillName>,
    classes: Vec<ClassStrings>,
    /// monstats.txt `*hcIdx` -> localized `NameStr`.
    monsters: HashMap<u32, String>,
}

impl SkillNames {
    pub fn load(read: impl Fn(&str) -> Result<Vec<u8>, String>) -> Result<Self, String> {
        let text = |p: &str| read(p).map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(|e| format!("{p}: {e}"));
        let mut strings = strings_en(&text(ITEM_MODIFIERS)?).map_err(|e| format!("{ITEM_MODIFIERS}: {e}"))?;
        strings.extend(strings_en(&text(SKILL_STRINGS)?).map_err(|e| format!("{SKILL_STRINGS}: {e}"))?);
        add_runeword_strings(&mut strings, &text);
        let mut names = Self::parse(&text(SKILLS)?, &text(SKILLDESC)?, &text(PLAYERCLASS)?, &text(CHARSTATS)?, &strings)?;
        if let Ok(monstats) = text(monster_catalog::MONSTATS) {
            let monster_strings = load_monster_strings(&read);
            names.monsters = monster_names(&monstats, &monster_strings);
        }
        Ok(names)
    }

    pub fn load_from_files(files: &dyn crate::assets::Files) -> Result<Self, String> {
        let text = |p: &str| files.read(p).map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(|e| format!("{p}: {e}"));
        let mut strings = strings_en(&text(ITEM_MODIFIERS)?).map_err(|e| format!("{ITEM_MODIFIERS}: {e}"))?;
        strings.extend(strings_en(&text(SKILL_STRINGS)?).map_err(|e| format!("{SKILL_STRINGS}: {e}"))?);
        add_runeword_strings(&mut strings, &text);
        for rel in files.namespaced_strings() {
            if let Ok(bytes) = files.read(&rel) {
                d2r_assets::item_catalog::insert_namespaced_strings(&mut strings, &rel, &bytes, d2r_assets::item_catalog::DEFAULT_LANGUAGE);
            }
        }
        let mut names = Self::parse(&text(SKILLS)?, &text(SKILLDESC)?, &text(PLAYERCLASS)?, &text(CHARSTATS)?, &strings)?;
        if let Ok(monstats) = text(monster_catalog::MONSTATS) {
            let mut monster_strings = load_monster_strings(&|p| files.read(p));
            for (rel, bytes) in files.namespaced_strings().iter().filter_map(|rel| Some((rel, files.read(rel).ok()?))) {
                d2r_assets::item_catalog::insert_namespaced_strings(&mut monster_strings, rel, &bytes, d2r_assets::item_catalog::DEFAULT_LANGUAGE);
            }
            names.monsters = monster_names(&monstats, &monster_strings);
        }
        Ok(names)
    }

    /// `strings`: `item-modifiers.json` and `skills.json` text by key. charstats rows follow the playerclass order
    /// with the `Expansion` marker row skipped (HYPOTHESIS: the same marker rule as [`class_index`]).
    pub fn parse(skills_txt: &str, skilldesc_txt: &str, playerclass_txt: &str, charstats_txt: &str, strings: &HashMap<String, String>) -> Result<Self, String> {
        let text = |k: &str| (!k.is_empty()).then(|| strings.get(k).cloned()).flatten();
        let need = |head: &[&str], table: &str, name: &str| head.iter().position(|h| *h == name).ok_or_else(|| format!("{table} has no `{name}` column"));
        let (head, rows) = header(skilldesc_txt);
        let (dname, dstr) = (need(&head, "skilldesc.txt", "skilldesc")?, need(&head, "skilldesc.txt", "str name")?);
        let desc: HashMap<String, String> = rows.map(|r| (cell(&r, dname).to_string(), cell(&r, dstr).to_string())).collect();
        let (head, rows) = header(skills_txt);
        let sid = head.iter().position(|h| *h == "*Id" || *h == "Id").ok_or_else(|| "skills.txt has no `*Id` column".to_string())?;
        let (sclass, sdesc) = (need(&head, "skills.txt", "charclass")?, need(&head, "skills.txt", "skilldesc")?);
        let mut skills = BTreeMap::new();
        for r in rows {
            let Ok(id) = cell(&r, sid).parse::<u16>() else { continue };
            let class = Some(cell(&r, sclass)).filter(|c| !c.is_empty()).and_then(|c| class_index(playerclass_txt, c));
            let name = desc.get(cell(&r, sdesc)).and_then(|k| text(k));
            skills.insert(id, SkillName { name, class });
        }
        let (head, rows) = header(charstats_txt);
        let cols: Vec<usize> = ["StrAllSkills", "StrSkillTab1", "StrSkillTab2", "StrSkillTab3", "StrClassOnly"]
            .iter()
            .map(|n| need(&head, "charstats.txt", n))
            .collect::<Result<_, _>>()?;
        let classes = rows
            .filter(|r| cell(r, 0) != "Expansion")
            .map(|r| ClassStrings {
                all_skills: text(cell(&r, cols[0])),
                tabs: [text(cell(&r, cols[1])), text(cell(&r, cols[2])), text(cell(&r, cols[3]))],
                only: text(cell(&r, cols[4])),
            })
            .collect();
        Ok(Self { skills, classes, monsters: HashMap::new() })
    }

    pub fn skill(&self, id: u16) -> Option<&SkillName> {
        self.skills.get(&id)
    }

    pub fn class(&self, class: usize) -> Option<&ClassStrings> {
        self.classes.get(class)
    }

    pub fn monster(&self, id: u32) -> Option<&str> {
        self.monsters.get(&id).map(String::as_str)
    }
}

/// Some skilldesc rows name a runeword string key; an optional runes table must not make other skill names unavailable.
fn add_runeword_strings(strings: &mut HashMap<String, String>, text: &impl Fn(&str) -> Result<String, String>) {
    if let Ok(runes) = text(RUNE_STRINGS).and_then(|s| strings_en(&s)) {
        for (key, name) in runes {
            strings.entry(key).or_insert(name);
        }
    }
}

fn load_monster_strings(read: &impl Fn(&str) -> Result<Vec<u8>, String>) -> HashMap<String, String> {
    let mut strings = HashMap::new();
    for path in monster_catalog::STRING_FILES {
        let Ok(bytes) = read(path) else { continue };
        let Ok(parsed) = strings_en(&String::from_utf8_lossy(&bytes)) else { continue };
        for (k, v) in parsed {
            strings.entry(k).or_insert(v);
        }
    }
    strings
}

fn monster_names(monstats_txt: &str, strings: &HashMap<String, String>) -> HashMap<u32, String> {
    let (head, rows) = header(monstats_txt);
    let col = |name: &str| head.iter().position(|h| *h == name);
    let (Some(id), Some(name)) = (col("*hcIdx").or_else(|| col("hcIdx")), col("NameStr")) else { return HashMap::new() };
    rows.filter_map(|r| Some((cell(&r, id).parse().ok()?, strings.get(cell(&r, name))?.clone()))).collect()
}

/// One value for [`sprintf`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arg<'a> {
    Int(i64),
    Str(&'a str),
}

/// Formats an installed C format string with the given values in order: `%d` / `%i`, `%+d` / `%+i`, `%u`
/// (non-negative only), `%s` and `%%`. `None` for any other conversion, a type mismatch, or a value count that
/// differs from the conversions (not worded rather than guessed).
pub fn sprintf(template: &str, args: &[Arg<'_>]) -> Option<String> {
    let mut out = String::new();
    let mut next = args.iter();
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let plus = match chars.peek() {
            Some('%') => {
                chars.next();
                out.push('%');
                continue;
            }
            Some('+') => {
                chars.next();
                true
            }
            _ => false,
        };
        match (chars.next()?, next.next()?) {
            ('d' | 'i', Arg::Int(v)) if plus => out.push_str(&format!("{v:+}")),
            ('d' | 'i', Arg::Int(v)) => out.push_str(&v.to_string()),
            ('u', Arg::Int(v)) if !plus && *v >= 0 => out.push_str(&v.to_string()),
            ('s', Arg::Str(s)) if !plus => out.push_str(s),
            _ => return None,
        }
    }
    next.next().is_none().then_some(out)
}

/// One decoded stat (module note: `value` in save units).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatValue {
    pub id: u16,
    pub param: u32,
    pub value: i64,
}

/// Why a stat is not worded (module note).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Why {
    /// No `itemstatcost.txt` row for the id.
    NoRow,
    /// A parameterized descfunc 19 row, or a parameter on the scalar hpregen row.
    ParamNotWorded,
    /// A negative value with a different `descstrneg` key.
    NegativeWording,
    /// A template that is missing, not installed or not formattable with the values.
    Template,
    /// A skill name, class or charstats string that is not installed.
    NoName,
    /// `op` 2..5.
    ByLevel,
    /// `op` 6 / 7.
    ByTime,
    /// Both members of a damage pair.
    DamagePair,
    Poison,
    /// A descfunc this adapter does not word.
    Func(u8),
    /// A group or pair member in an incomplete list.
    ListIncomplete,
    /// A value outside the 32-bit range of the format.
    Range,
    /// The installed tables were not read ([`property_lines`] without a [`StatText`]).
    NoTables,
}

/// One tooltip property line, top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatLine {
    /// Worded from the stats `ids` (several for a group line).
    Text { ids: Vec<u16>, text: String },
    /// A stat the tables cannot word; its raw values are kept.
    Unknown { id: u16, param: u32, value: i64, why: Why },
    /// The stat list stopped before its end: more stats may follow (always last).
    Incomplete,
    /// The item has stat lists that were not decoded (or were read out of step): nothing of them is known.
    NotDecoded,
}

/// Where a hovered item's stats come from ([`property_lines`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatSource {
    /// The decoded stats of the lists shown together; `complete` = every list ended with its terminator.
    Lists { stats: Vec<StatValue>, complete: bool },
    /// Complete parent lists and independently qualified socket lists. Poison has a source count only when
    /// every contributor is attributable to a complete list or a fixed socket poison triplet.
    Socketed { stats: Vec<StatValue>, poison_sources: Option<usize> },
    /// The item has stat lists that were not decoded.
    NotDecoded,
}

/// items: whose values the by-character-level rows show (module note). `Default`: unknown, those rows stay
/// [`Why::ByLevel`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Viewer {
    /// the character level of the unit the item is shown for
    pub level: Option<u32>,
}

/// Unit stats available to `op` 2..=5 `op base` scaling: character level and optional full attribute map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatViewer<'a> {
    pub level: Option<u32>,
    pub attributes: Option<&'a BTreeMap<u16, u32>>,
    pub totals: Option<&'a [(u16, i32)]>,
}

impl<'a> StatViewer<'a> {
    pub fn from_level(level: Option<u32>) -> Self {
        Self { level, attributes: None, totals: None }
    }

    pub fn with_attributes(level: Option<u32>, attributes: &'a BTreeMap<u16, u32>) -> Self {
        Self { level, attributes: Some(attributes), totals: None }
    }

    pub fn with_totals(mut self, totals: &'a [(u16, i32)]) -> Self {
        if !totals.is_empty() {
            self.totals = Some(totals);
        }
        self
    }

    pub fn stat_value(&self, id: u16) -> Option<u32> {
        if id == STAT_LEVEL {
            return self.level.or_else(|| self.attributes.and_then(|attrs| attrs.get(&id).copied()));
        }
        if let Some(totals) = self.totals {
            if let Some(&(_, value)) = totals.iter().find(|&&(stat, _)| stat == id) {
                return Some(value.max(0) as u32);
            }
            return Some(self.attributes.and_then(|attrs| attrs.get(&id).copied()).unwrap_or(0));
        }
        self.attributes.map(|attrs| attrs.get(&id).copied().unwrap_or(0))
    }
}

impl From<Viewer> for StatViewer<'static> {
    fn from(viewer: Viewer) -> Self {
        Self::from_level(viewer.level)
    }
}

/// The hover path's property lines (module note: the unknown sources stay apart). `text` `None` = the installed
/// itemstatcost.txt / item-modifiers.json were not read.
pub fn property_lines(text: Option<&StatText>, names: &SkillNames, source: &StatSource) -> Vec<StatLine> {
    property_lines_inner(text, names, source, StatViewer::default(), false)
}

/// items: [`property_lines`] for `viewer` (the by-character-level rows).
pub fn property_lines_for(text: Option<&StatText>, names: &SkillNames, source: &StatSource, viewer: Viewer) -> Vec<StatLine> {
    property_lines_inner(text, names, source, viewer.into(), false)
}

/// Property lines with confirmed character level for `op` 2..=5 per-level stats,
/// `item_elemskill` (Fire Skills), `descfunc` 11 durability repair, and `(Class Only)` on `descfunc` 14 skill tabs.
pub fn property_lines_with_level(
    text: Option<&StatText>, names: &SkillNames, source: &StatSource, char_level: Option<u32>,
) -> Vec<StatLine> {
    property_lines_inner(text, names, source, StatViewer::from_level(char_level), true)
}

/// Property lines with full viewer stats for generalized `op` 2..=5 `op base` scaling and extended descfuncs.
pub fn property_lines_with_viewer(
    text: Option<&StatText>, names: &SkillNames, source: &StatSource, viewer: StatViewer<'_>,
) -> Vec<StatLine> {
    property_lines_inner(text, names, source, viewer, true)
}

fn property_lines_inner(
    text: Option<&StatText>, names: &SkillNames, source: &StatSource, viewer: StatViewer<'_>, extended: bool,
) -> Vec<StatLine> {
    match (source, text) {
        (StatSource::NotDecoded, _) => vec![StatLine::NotDecoded],
        (StatSource::Socketed { stats, poison_sources }, Some(text)) =>
            format_stat_lines_inner(text, names, stats, true, true, *poison_sources, viewer, extended),
        (StatSource::Socketed { stats, .. }, None) =>
            merge(stats).into_iter().map(|((id, param), value)| StatLine::Unknown { id, param, value, why: Why::NoTables }).collect(),
        (StatSource::Lists { stats, complete }, Some(text)) =>
            format_stat_lines_inner(text, names, stats, *complete, false, None, viewer, extended),
        (StatSource::Lists { stats, complete }, None) => {
            let mut out: Vec<StatLine> =
                merge(stats).into_iter().map(|((id, param), value)| StatLine::Unknown { id, param, value, why: Why::NoTables }).collect();
            if !complete {
                out.push(StatLine::Incomplete);
            }
            out
        }
    }
}

/// Equal `(id, param)` pairs summed, zero sums left out (module note).
fn merge(stats: &[StatValue]) -> BTreeMap<(u16, u32), i64> {
    let mut merged: BTreeMap<(u16, u32), i64> = BTreeMap::new();
    for s in stats {
        let v = merged.entry((s.id, s.param)).or_default();
        *v = v.saturating_add(s.value);
    }
    merged.retain(|_, v| *v != 0);
    merged
}

/// The property lines of the given stats (module note). `complete` = every passed list ended with its terminator.
pub fn stat_lines(text: &StatText, names: &SkillNames, stats: &[StatValue], complete: bool) -> Vec<StatLine> {
    format_stat_lines_inner(text, names, stats, complete, false, None, StatViewer::default(), false)
}

/// items: [`stat_lines`] for `viewer` (the by-character-level rows).
pub fn stat_lines_for(text: &StatText, names: &SkillNames, stats: &[StatValue], complete: bool, viewer: Viewer) -> Vec<StatLine> {
    format_stat_lines_inner(text, names, stats, complete, false, None, viewer.into(), false)
}

/// Property lines for the given stats with full viewer attributes and extended descfunc support.
pub fn stat_lines_with_viewer(text: &StatText, names: &SkillNames, stats: &[StatValue], complete: bool, viewer: StatViewer<'_>) -> Vec<StatLine> {
    format_stat_lines_inner(text, names, stats, complete, false, None, viewer, true)
}

fn format_stat_lines_inner(
    text: &StatText, names: &SkillNames, stats: &[StatValue], complete: bool, socketed: bool,
    poison_sources: Option<usize>, viewer: StatViewer<'_>, extended: bool,
) -> Vec<StatLine> {
    let mut merged = merge(stats);
    let prio = |id: u16| text.get(id).map_or(0, |r| r.priority);
    let mut keyed: Vec<(i32, u16, StatLine)> = Vec::new();
    let unknown = |keyed: &mut Vec<(i32, u16, StatLine)>, (id, param): (u16, u32), value: i64, why: Why| {
        keyed.push((prio(id), id, StatLine::Unknown { id, param, value, why }));
    };
    for (a, b) in DAMAGE_PAIRS {
        let (va, vb) = (merged.get(&(a, 0)).copied(), merged.get(&(b, 0)).copied());
        if (a, b) == (17, 18)
            && complete
            && let (Some(max), Some(min)) = (va, vb)
            && max == min && max > 0
            && let Some(template) = text.enhanced_damage.as_deref()
            && let Some(line) = sprintf(template, &[Arg::Int(max)])
        {
            merged.remove(&(a, 0));
            merged.remove(&(b, 0));
            keyed.push((prio(a).max(prio(b)), a, StatLine::Text { ids: vec![a, b], text: line }));
            continue;
        }
        if (socketed || extended) && complete && (a, b) != (17, 18) && let (Some(min), Some(max)) = (va, vb) {
            match socket_pair(text, a, min, max) {
                PairLine::Combined(line) => {
                    merged.remove(&(a, 0));
                    merged.remove(&(b, 0));
                    // A weapon can grant the same physical range to both grips: one line, all contributing IDs.
                    let mut ids = vec![a, b];
                    if a == 21 && merged.get(&(23, 0)) == Some(&min) && merged.get(&(24, 0)) == Some(&max) {
                        merged.remove(&(23, 0));
                        merged.remove(&(24, 0));
                        ids.extend([23, 24]);
                    }
                    let priority = ids.iter().copied().map(prio).max().unwrap_or_default();
                    keyed.push((priority, a, StatLine::Text { ids, text: line }));
                    continue;
                }
                PairLine::Separate => continue,
                PairLine::MissingTemplate => {}
            }
        }
        let why = match (va, vb) {
            (Some(_), Some(_)) => Why::DamagePair,
            (Some(_), None) | (None, Some(_)) if !complete => Why::ListIncomplete,
            _ => continue,
        };
        for (id, v) in [(a, va), (b, vb)] {
            if let Some(v) = v {
                merged.remove(&(id, 0));
                unknown(&mut keyed, (id, 0), v, why);
            }
        }
    }
    if complete && let Some(line) = poison_sources.and_then(|count| socket_poison(text, &merged, count)) {
        for id in POISON { merged.remove(&(id, 0)); }
        keyed.push((prio(57).max(prio(58)), 57, StatLine::Text { ids: POISON.to_vec(), text: line }));
    }
    for id in POISON {
        let keys: Vec<(u16, u32)> = merged.range((id, 0)..=(id, u32::MAX)).map(|(k, _)| *k).collect();
        for k in keys {
            let v = merged.remove(&k).unwrap_or(0);
            unknown(&mut keyed, k, v, Why::Poison);
        }
    }
    let mut groups: BTreeMap<u16, Vec<u16>> = BTreeMap::new();
    for (&id, row) in &text.rows {
        if let Some(g) = row.group {
            groups.entry(g).or_default().push(id);
        }
    }
    for members in groups.values() {
        let values: Vec<Option<i64>> = members.iter().map(|m| merged.get(&(*m, 0)).copied()).collect();
        if values.iter().all(Option::is_none) {
            continue;
        }
        let take = |merged: &mut BTreeMap<(u16, u32), i64>, keyed: &mut Vec<(i32, u16, StatLine)>, why: Why| {
            for m in members {
                if let Some(v) = merged.remove(&(*m, 0)) {
                    unknown(keyed, (*m, 0), v, why);
                }
            }
        };
        if !complete {
            take(&mut merged, &mut keyed, Why::ListIncomplete);
            continue;
        }
        let Some(first) = values[0] else { continue };
        if values.iter().any(|v| *v != Some(first)) {
            continue;
        }
        // Without a group text the members keep their own lines.
        if let Ok(line) = group_line(text, members, first) {
            for m in members {
                merged.remove(&(*m, 0));
            }
            let top = members.iter().map(|m| prio(*m)).max().unwrap_or(0);
            let low = members.iter().copied().min().unwrap_or(0);
            keyed.push((top, low, StatLine::Text { ids: members.clone(), text: line }));
        }
    }
    // One stat's params in descending order (module note); the stable sort below keeps it.
    let mut rest: Vec<((u16, u32), i64)> = merged.into_iter().collect();
    rest.sort_by(|((a, pa), _), ((b, pb), _)| a.cmp(b).then(pb.cmp(pa)));
    for ((id, param), value) in rest {
        let Some(row) = text.get(id) else {
            unknown(&mut keyed, (id, param), value, Why::NoRow);
            continue;
        };
        if row.func.is_none_or(|f| f == 0) {
            continue;
        }
        match line(text, row, names, param, value, viewer, extended) {
            Ok(t) => keyed.push((row.priority, id, StatLine::Text { ids: vec![id], text: t })),
            Err(why) => unknown(&mut keyed, (id, param), value, why),
        }
    }
    keyed.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut out: Vec<StatLine> = keyed.into_iter().map(|k| k.2).collect();
    if !complete {
        out.push(StatLine::Incomplete);
    }
    out
}

const SOCKET_TEMPLATES: [&str; 11] = [
    "strModMinDamageRange", "strModFireDamage", "strModFireDamageRange", "strModLightningDamage",
    "strModLightningDamageRange", "strModMagicDamage", "strModMagicDamageRange", "strModColdDamage",
    "strModColdDamageRange", "strModPoisonDamage", "strModPoisonDamageRange",
];

enum PairLine {
    Combined(String),
    Separate,
    MissingTemplate,
}

fn socket_pair(text: &StatText, id: u16, min: i64, max: i64) -> PairLine {
    if min <= 0 || max <= 0 {
        return PairLine::Separate;
    }
    let (single, range) = match id {
        21 | 23 => {
            if min >= max {
                return PairLine::Separate;
            }
            (None, "strModMinDamageRange")
        }
        48 => (Some("strModFireDamage"), "strModFireDamageRange"),
        50 => (Some("strModLightningDamage"), "strModLightningDamageRange"),
        52 => (Some("strModMagicDamage"), "strModMagicDamageRange"),
        54 => (Some("strModColdDamage"), "strModColdDamageRange"),
        _ => return PairLine::MissingTemplate,
    };
    if max < min {
        return PairLine::Separate;
    }
    if min == max && let Some(single) = single {
        return text.socket_damage.get(single)
            .and_then(|t| sprintf(t, &[Arg::Int(min)]))
            .map_or(PairLine::MissingTemplate, PairLine::Combined);
    }
    text.socket_damage.get(range)
        .and_then(|t| sprintf(t, &[Arg::Int(min), Arg::Int(max)]))
        .map_or(PairLine::MissingTemplate, PairLine::Combined)
}

fn socket_poison(text: &StatText, stats: &BTreeMap<(u16, u32), i64>, count: usize) -> Option<String> {
    // The legacy item description divides summed frames by source count before either conversion.
    let frames = stats.get(&(59, 0))?.checked_div(i64::try_from(count).ok()?)?;
    if frames < 25 { return None; }
    let damage = |id| Some(stats.get(&(id, 0))?.checked_mul(frames)?.checked_add(128)? / 256);
    let min = damage(57)?;
    let max = damage(58)?;
    if min <= 0 || max < min { return None; }
    let seconds = Arg::Int(frames / 25);
    if min == max {
        sprintf(text.socket_damage.get("strModPoisonDamage")?, &[Arg::Int(min), seconds])
    } else {
        sprintf(text.socket_damage.get("strModPoisonDamageRange")?, &[Arg::Int(min), Arg::Int(max), seconds])
    }
}

fn int(v: i64) -> Result<i32, Why> {
    i32::try_from(v).map_err(|_| Why::Range)
}

fn with_str2(key: &str, str2: Option<&String>, line: String) -> Result<String, Why> {
    if key.is_empty() {
        return Ok(line);
    }
    Ok(format!("{line} {}", str2.ok_or(Why::Template)?))
}

/// The template for `value`: `descstrpos`, or `descstrneg` for a negative value; a negative value with a different
/// negative key is allowed when the caller has an evidenced value rule for it.
fn pick<'a>(
    pos_key: &str, neg_key: &str, pos: Option<&'a String>, neg: Option<&'a String>,
    value: i64, allow_distinct_negative: bool,
) -> Result<&'a str, Why> {
    let t = if value < 0 {
        if neg_key != pos_key && !allow_distinct_negative {
            return Err(Why::NegativeWording);
        }
        neg
    } else {
        pos
    };
    t.map(String::as_str).ok_or(Why::Template)
}

fn classic_value(func: u8, value: i32) -> Option<(String, bool)> {
    match func {
        1 => Some((format!("{value:+}"), false)),
        2 => Some((format!("{value}%"), false)),
        3 => Some((value.to_string(), false)),
        4 => Some((format!("{value:+}%"), false)),
        6 => Some((format!("{value:+}"), true)),
        7 => Some((format!("{value}%"), true)),
        8 => Some((format!("{value:+}%"), true)),
        9 => Some((value.to_string(), true)),
        20 => Some((format!("{}%", value.saturating_neg()), false)),
        21 => Some((value.saturating_neg().to_string(), false)),
        _ => None,
    }
}

fn format_classic(
    func: u8, desc_val: Option<u8>, template: &str, value: i32, str2_key: &str, str2: Option<&String>,
) -> Result<String, Why> {
    if template.is_empty() {
        return Err(Why::Template);
    }
    let (num, append_str2) = classic_value(func, value).ok_or(Why::Func(func))?;
    let body = match desc_val.unwrap_or(1) {
        0 => template.to_owned(),
        2 => format!("{template} {num}"),
        _ => format!("{num} {template}"),
    };
    if append_str2 { with_str2(str2_key, str2, body) } else { Ok(body) }
}

fn group_line(text: &StatText, members: &[u16], value: i64) -> Result<String, Why> {
    let rows: Vec<&StatTextRow> = members.iter().filter_map(|m| text.get(*m)).collect();
    let first = rows.first().ok_or(Why::NoRow)?;
    // Compare the wording used by this value; a mod may omit the unused sign.
    if rows.iter().any(|r| {
        let same_key = if value < 0 { r.group_neg_key == first.group_neg_key } else { r.group_pos_key == first.group_pos_key };
        !same_key || r.group_func != first.group_func || r.group_val != first.group_val || r.group_str2_key != first.group_str2_key
    }) {
        return Err(Why::Template);
    }
    match first.group_func {
        Some(f @ (1..=4 | 6..=9 | 20 | 21)) => {
            let t = pick(&first.group_pos_key, &first.group_neg_key, first.group_pos.as_ref(), first.group_neg.as_ref(), value, true)?;
            format_classic(f, first.group_val, t, int(value)?, &first.group_str2_key, first.group_str2.as_ref())
        }
        Some(19) => {
            if value < 0 && rows.iter().any(|r| r.group_neg_key != r.group_pos_key) {
                return Err(Why::NegativeWording);
            }
            let t = pick(&first.group_pos_key, &first.group_neg_key, first.group_pos.as_ref(), first.group_neg.as_ref(), value, false)?;
            let line = format_value(t, int(value)?).ok_or(Why::Template)?;
            with_str2(&first.group_str2_key, first.group_str2.as_ref(), line)
        }
        Some(29) => {
            let t = pick(&first.group_pos_key, &first.group_neg_key, first.group_pos.as_ref(), first.group_neg.as_ref(), value, true)?;
            let line = format_value(t, int(value.saturating_abs())?).ok_or(Why::Template)?;
            with_str2(&first.group_str2_key, first.group_str2.as_ref(), line)
        }
        Some(f) => Err(Why::Func(f)),
        None => Err(Why::Template),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrintfSpec {
    None,
    Int,
    Other,
}

fn scan_printf_spec(tmpl: &str) -> PrintfSpec {
    let mut chars = tmpl.chars().peekable();
    let mut has_int = false;
    while let Some(c) = chars.next() {
        if c != '%' {
            continue;
        }
        match chars.peek().copied() {
            Some('%') => {
                chars.next();
            }
            Some('+') => {
                chars.next();
                match chars.peek().copied() {
                    Some('d' | 'i') => {
                        chars.next();
                        has_int = true;
                    }
                    Some(next) if next.is_ascii_alphabetic() => return PrintfSpec::Other,
                    _ => {}
                }
            }
            Some('d' | 'i' | 'u') => {
                chars.next();
                has_int = true;
            }
            Some(next) if next.is_ascii_alphabetic() => return PrintfSpec::Other,
            _ => {}
        }
    }
    if has_int { PrintfSpec::Int } else { PrintfSpec::None }
}

fn format_classic_or_printf(func: u8, desc_val: Option<u8>, tmpl: &str, value: i32) -> Option<String> {
    if tmpl.is_empty() {
        return None;
    }
    match scan_printf_spec(tmpl) {
        PrintfSpec::Int => {
            let shown = if matches!(func, 20 | 21) { value.saturating_neg() } else { value };
            format_value(tmpl, shown)
        }
        PrintfSpec::None => format_classic(func, desc_val, tmpl, value, "", None).ok(),
        PrintfSpec::Other => None,
    }
}

fn format_descfunc_5(desc_val: Option<u8>, tmpl: &str, pct: i32) -> Option<String> {
    if tmpl.is_empty() {
        return None;
    }
    match scan_printf_spec(tmpl) {
        PrintfSpec::Int => format_value(tmpl, pct),
        PrintfSpec::None => format_classic(2, desc_val, tmpl, pct, "", None).ok(),
        PrintfSpec::Other => None,
    }
}

fn format_descfunc_12(tmpl: &str, value: i32) -> Option<String> {
    if tmpl.is_empty() {
        return None;
    }
    match scan_printf_spec(tmpl) {
        PrintfSpec::Int => format_value(tmpl, value),
        PrintfSpec::None => {
            if value > 1 {
                Some(format!("{tmpl} +{value}"))
            } else {
                Some(tmpl.to_string())
            }
        }
        PrintfSpec::Other => None,
    }
}

fn by_op_base(text: &StatText, row: &StatTextRow, value: i64, viewer: StatViewer<'_>, extended: bool) -> Result<i64, Why> {
    let (base_name, shift) = if extended {
        (row.op_base.as_deref().unwrap_or("level"), row.op_param.unwrap_or(0))
    } else {
        let (Some(shift), Some(base_name)) = (row.op_param, row.op_base.as_deref()) else {
            return Err(Why::ByLevel);
        };
        (base_name, shift)
    };
    if shift >= 32 {
        return Err(Why::ByLevel);
    }
    let base_val = if base_name == "level" {
        let level_id = text.stat_id_by_name.get("level").copied().unwrap_or(STAT_LEVEL);
        viewer.level.or_else(|| viewer.stat_value(level_id))
    } else {
        let &base_id = text.stat_id_by_name.get(base_name).ok_or(Why::ByLevel)?;
        viewer.stat_value(base_id)
    }
    .ok_or(Why::ByLevel)?;
    Ok(value.checked_mul(i64::from(base_val)).ok_or(Why::Range)? >> shift)
}

fn line(text: &StatText, row: &StatTextRow, names: &SkillNames, param: u32, value: i64, viewer: StatViewer<'_>, extended: bool) -> Result<String, Why> {
    let value = match row.op {
        Some(2..=5) => by_op_base(text, row, value, viewer, extended)?,
        Some(6 | 7) => return Err(Why::ByTime),
        _ => value,
    };
    let template = |allow_distinct_negative| {
        pick(&row.pos_key, &row.neg_key, row.pos.as_ref(), row.neg.as_ref(), value, allow_distinct_negative)
    };
    let skill = |id: u32| u16::try_from(id).ok().and_then(|id| names.skill(id));
    let skill_name = |id: u32| skill(id).and_then(|s| s.name.as_deref()).ok_or(Why::NoName);
    let class = |c: u32| usize::try_from(c).ok().and_then(|c| names.class(c)).ok_or(Why::NoName);
    let charstats = |t: Option<&String>| -> Result<String, Why> {
        format_value(t.ok_or(Why::NoName)?, int(value)?).ok_or(Why::Template)
    };
    match row.func {
        Some(f @ (1..=4 | 6..=9 | 20 | 21)) => {
            // A text that shows no number (`descval` 0) loses nothing without the param.
            if row.param_bits > 0 && row.desc_val != Some(0) {
                return Err(Why::ParamNotWorded);
            }
            format_classic(f, row.desc_val, template(true)?, int(value)?, &row.str2_key, row.str2.as_ref())
        }
        Some(5) if extended => {
            if row.param_bits > 0 {
                return Err(Why::ParamNotWorded);
            }
            let pct = int(value.checked_mul(100).ok_or(Why::Range)? / 128)?;
            let line = format_descfunc_5(row.desc_val, template(false)?, pct).ok_or(Why::Template)?;
            with_str2(&row.str2_key, row.str2.as_ref(), line)
        }
        Some(11) if extended && value > 0 => {
            if row.param_bits > 0 {
                return Err(Why::ParamNotWorded);
            }
            // D2MOO D2Client: value < 100 prints "Repairs 1 durability in (100 / value) seconds" (`ModStre9u`),
            // value >= 100 prints "Repairs (value / 100) durability per second" (`ModStre9t` / descstrpos).
            // Installed D2R `ModStre9u` has two `%d` placeholders ("Repairs %d durability in %d seconds").
            if value < 100 {
                let secs = int(100 / value)?;
                let tmpl = text.repair_in_seconds.as_deref().unwrap_or(template(false)?);
                sprintf(tmpl, &[Arg::Int(1), Arg::Int(i64::from(secs))])
                    .or_else(|| format_value(tmpl, secs))
                    .ok_or(Why::Template)
            } else {
                let per_sec = int(value / 100)?;
                let tmpl = template(false)?;
                sprintf(tmpl, &[Arg::Int(i64::from(per_sec)), Arg::Int(1)])
                    .or_else(|| format_value(tmpl, per_sec))
                    .ok_or(Why::Template)
            }
        }
        Some(12) if extended => {
            if row.param_bits > 0 {
                return Err(Why::ParamNotWorded);
            }
            let line = format_descfunc_12(template(false)?, int(value)?).ok_or(Why::Template)?;
            with_str2(&row.str2_key, row.str2.as_ref(), line)
        }
        Some(19) => {
            // Installed hpregen has a signed drain format. The Malice runeword is a
            // source example of the minus sign surviving the choice of negative key.
            let life_regeneration = row.stat == "hpregen";
            let fire_elem_skill = extended && row.stat == "item_elemskill" && param == 1;
            if (row.param_bits > 0 && !fire_elem_skill) || (life_regeneration && param != 0) {
                return Err(Why::ParamNotWorded);
            }
            let line = format_value(template(life_regeneration)?, int(value)?).ok_or(Why::Template)?;
            with_str2(&row.str2_key, row.str2.as_ref(), line)
        }
        Some(29) => {
            if row.param_bits > 0 {
                return Err(Why::ParamNotWorded);
            }
            let line = format_value(template(true)?, int(value.saturating_abs())?).ok_or(Why::Template)?;
            with_str2(&row.str2_key, row.str2.as_ref(), line)
        }
        Some(13) => charstats(class(param)?.all_skills.as_ref()),
        Some(14) => {
            let tab = usize::try_from(param % 8).unwrap_or(usize::MAX);
            let cls = class(param / 8)?;
            let mut text = charstats(cls.tabs.get(tab).and_then(Option::as_ref))?;
            if extended
                && let Some(only) = cls.only.as_deref().filter(|o| !o.is_empty())
                && !text.contains(only)
            {
                text.push(' ');
                text.push_str(only);
            }
            Ok(text)
        }
        Some(15) => {
            let (id, level) = (param >> 6, i64::from(param & 63));
            sprintf(template(false)?, &[Arg::Int(value), Arg::Int(level), Arg::Str(skill_name(id)?)]).ok_or(Why::Template)
        }
        Some(16) => sprintf(template(false)?, &[Arg::Int(value), Arg::Str(skill_name(param)?)]).ok_or(Why::Template),
        Some(23) => {
            let monster = names.monster(param).ok_or(Why::NoName)?;
            let tmpl = template(false)?;
            if tmpl.contains("%0") || tmpl.contains("%1") {
                return if tmpl.contains("%0") && tmpl.contains("%1") {
                    Ok(tmpl.replace("%0", &value.to_string()).replace("%1", monster).replace("%%", "%"))
                } else {
                    Err(Why::Template)
                };
            }
            if !tmpl.is_empty() && !tmpl.contains('%') {
                return match row.desc_val.unwrap_or(1) {
                    0 => Ok(format!("{tmpl} {monster}")),
                    1 => Ok(format!("{value}% {tmpl} {monster}")),
                    _ => Err(Why::Template),
                };
            }
            sprintf(tmpl, &[Arg::Int(value), Arg::Str(monster)]).ok_or(Why::Template)
        }
        Some(24) => {
            let (id, level) = (param >> 6, i64::from(param & 63));
            let (max, current) = ((value >> 8) & 0xFF, value & 0xFF);
            sprintf(template(false)?, &[Arg::Int(level), Arg::Str(skill_name(id)?), Arg::Int(current), Arg::Int(max)]).ok_or(Why::Template)
        }
        Some(27) => {
            let only = skill(param).and_then(|s| s.class).and_then(|c| names.class(c)).and_then(|c| c.only.as_deref()).ok_or(Why::NoName)?;
            let tmpl = if row.pos_key.is_empty() && row.neg_key.is_empty() { "%+d to %s %s" } else { template(false)? };
            sprintf(tmpl, &[Arg::Int(value), Arg::Str(skill_name(param)?), Arg::Str(only)]).ok_or(Why::Template)
        }
        Some(28) => {
            let tmpl = if row.pos_key.is_empty() && row.neg_key.is_empty() { "%+d to %s" } else { template(false)? };
            sprintf(tmpl, &[Arg::Int(value), Arg::Str(skill_name(param)?)]).ok_or(Why::Template)
        }
        Some(f) => Err(Why::Func(f)),
        None => Err(Why::Template),
    }
}

/// The visible marker of an unknown value: the itemstatcost `Stat` name (`stat <id>` without a row or without the
/// table), the param when not 0 and the raw value (module note: not game text).
pub fn unknown_marker(text: Option<&StatText>, id: u16, param: u32, value: i64) -> String {
    let stat = text.and_then(|t| t.get(id)).map_or_else(|| format!("stat {id}"), |r| r.stat.clone());
    if param == 0 { format!("{stat} {value}") } else { format!("{stat}[{param}] {value}") }
}

/// [`crate::item_tooltip::ItemFacts::properties`] lines: worded lines in `MagicColor`; unknown values, the
/// incomplete marker (`...`) and the not-decoded marker (`?`) in red (HYPOTHESIS colours, module note).
pub fn tooltip_lines(text: Option<&StatText>, lines: &[StatLine]) -> Vec<Line<'static>> {
    lines
        .iter()
        .map(|l| match l {
            StatLine::Text { text, .. } => Line::new(text.clone(), Tint::Magic),
            StatLine::Unknown { id, param, value, .. } => Line::new(unknown_marker(text, *id, *param, *value), Tint::Red),
            StatLine::Incomplete => Line::new("...", Tint::Red),
            StatLine::NotDecoded => Line::new("?", Tint::Red),
        })
        .collect()
}

/// A plain text snapshot of the lines (tests and integration notes): worded text as is, `?<marker> (<why>)` for an
/// unknown value, `?incomplete` last for an incomplete list, `?not decoded` for lists that were not decoded.
pub fn snapshot(text: Option<&StatText>, lines: &[StatLine]) -> Vec<String> {
    lines
        .iter()
        .map(|l| match l {
            StatLine::Text { text, .. } => text.clone(),
            StatLine::Unknown { id, param, value, why } => format!("?{} ({why:?})", unknown_marker(text, *id, *param, *value)),
            StatLine::Incomplete => "?incomplete".to_string(),
            StatLine::NotDecoded => "?not decoded".to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    //! AUTHORED offline rows and strings shaped like the installed tables (no game data).
    use super::*;

    const ISC: &str = "Stat\t*ID\tSave Param Bits\top\top param\tdescpriority\tdescfunc\tdescval\tdescstrpos\tdescstrneg\tdescstr2\tdgrp\tdgrpfunc\tdgrpval\tdgrpstrpos\tdgrpstrneg\tdgrpstr2
strength\t0\t\t\t\t67\t19\t\tStr\tStr\t\t1\t19\t\tAllAttr\tAllAttr\t
energy\t1\t\t8\t\t61\t19\t\tEne\tEne\t\t1\t19\t\tAllAttr\tAllAttr\t
dexterity\t2\t\t\t\t65\t19\t\tDex\tDex\t\t1\t19\t\tAllAttr\tAllAttr\t
vitality\t3\t\t9\t\t63\t19\t\tVit\tVit\t\t1\t19\t\tAllAttr\tAllAttr\t
maxhp\t7\t\t\t\t59\t19\t\tLife\tLife\t\t\t\t\t\t\t
item_maxdamage_percent\t17\t\t13\t\t129\t19\t\tMaxPct\tMaxPct\t\t\t\t\t\t\t
item_mindamage_percent\t18\t\t13\t\t130\t19\t\tMinPct\tMinPct\t\t\t\t\t\t\t
damageresist\t36\t\t\t\t22\t29\t\tDrPos\tDrNeg\t\t\t\t\t\t\t
fireresist\t39\t\t\t\t36\t19\t\tFireRes\tFireRes\t\t2\t19\t\tAllRes\tAllRes\t
maxfireresist\t40\t\t\t\t42\t19\t\tMaxFire\tMaxFire\t\t\t\t\t\t\t
lightresist\t41\t\t\t\t38\t19\t\tLightRes\tLightRes\t\t2\t19\t\tAllRes\tAllRes\t
coldresist\t43\t\t\t\t40\t19\t\tColdRes\tColdRes\t\t2\t19\t\tAllRes\tAllRes\t
poisonresist\t45\t\t\t\t34\t19\t\tPoisRes\tPoisRes\t\t2\t19\t\tAllRes\tAllRes\t
poisonmindam\t57\t\t\t\t92\t19\t\tPoisMin\tPoisMin\t\t\t\t\t\t\t
hpregen\t74\t\t\t\t56\t19\t\tRegen\tDrain\t\t\t\t\t\t\t
item_addclassskills\t83\t3\t\t\t150\t13\t\tClassSk\tClassSk\t\t\t\t\t\t\t
item_levelreq\t92\t\t\t\t\t\t\t\t\t\t\t\t\t\t\t
item_nonclassskill\t97\t9\t\t\t81\t28\t\tOSkill\tOSkill\t\t\t\t\t\t\t
item_singleskill\t107\t9\t\t\t81\t27\t\tSkill\tSkill\t\t\t\t\t\t\t
item_stupidity\t113\t\t\t\t\t12\t2\tBlind\tBlind\t\t\t\t\t\t\t
item_elemskill\t126\t3\t\t\t157\t19\t\tElem\tElem\t\t\t\t\t\t\t
item_aura\t151\t9\t\t\t159\t16\t0\tAura\tAura\t\t\t\t\t\t\t
item_addskill_tab\t188\t16\t\t\t151\t14\t\tTabSk\tTabSk\t\t\t\t\t\t\t
item_skillonhit\t198\t16\t\t\t160\t15\t\tOnHit\tOnHit\t\t\t\t\t\t\t
item_charged_skill\t204\t16\t\t\t1\t24\t\tCharged\tCharged\t\t\t\t\t\t\t
item_hp_perlevel\t216\t\t2\t3\t59\t19\t\tLife\tLife\tPerLvl\t\t\t\t\t\t
item_hp_bytime\t270\t\t6\t\t59\t17\t\tLife\tLife\t\t\t\t\t\t\t
";

    fn strings() -> HashMap<String, String> {
        [
            ("Str", "%+d to Strength"),
            ("Ene", "%+d to Energy"),
            ("Dex", "%+d to Dexterity"),
            ("Vit", "%+d to Vitality"),
            ("AllAttr", "%+d to all Attributes"),
            ("Life", "%+d to Life"),
            ("MaxPct", "%+d%% Enhanced Maximum Damage"),
            ("MinPct", "%+d%% Enhanced Minimum Damage"),
            ("DrPos", "Damage Reduced by %d%%"),
            ("DrNeg", "Damage Increased by %d%%"),
            ("FireRes", "Fire Resist %+d%%"),
            ("LightRes", "Lightning Resist %+d%%"),
            ("ColdRes", "Cold Resist %+d%%"),
            ("PoisRes", "Poison Resist %+d%%"),
            ("AllRes", "All Resistances %+d"),
            ("MaxFire", "%+d%% to Maximum Fire Resist"),
            ("PoisMin", "%+d to Minimum Poison Damage"),
            ("Regen", "Replenish Life %+d"),
            ("Drain", "Drain Life %d"),
            ("ClassSk", "%+d to Amazon Skill Levels"),
            ("OSkill", "%+d to %s"),
            ("Skill", "%+d to %s %s"),
            ("Blind", "Hit Blinds Target"),
            ("Elem", "%+d to Fire Skills"),
            ("Aura", "Level %d %s Aura When Equipped"),
            ("TabSk", "%+d to Javelin and Spear Skills"),
            ("OnHit", "%d%% Chance to cast level %d %s on striking"),
            ("Charged", "Level %d %s (%d/%d Charges)"),
            ("PerLvl", "(Based on Character Level)"),
            ("AmaAll", "%+d to Amazon Skill Levels"),
            ("SorAll", "%+d to Sorceress Skill Levels"),
            ("SorT1", "%+d to Fire Skills"),
            ("SorT2", "%+d to Lightning Skills"),
            ("SorOnly", "(Sorceress Only)"),
            ("AmaOnly", "(Amazon Only)"),
            ("SkFireBolt", "Fire Bolt"),
            ("SkTeleport", "Teleport"),
            ("SkMight", "Might"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
    }

    fn text() -> StatText {
        StatText::parse(ISC, &strings()).unwrap()
    }

    fn names() -> SkillNames {
        names_with(&strings())
    }

    fn names_with(strings: &HashMap<String, String>) -> SkillNames {
        SkillNames::parse(
            "skill\t*Id\tcharclass\tskilldesc\nFire Bolt\t36\tsor\tfire bolt\nTeleport\t54\tsor\tteleport\nMight\t98\tpal\tmight\nNo Name\t99\tsor\tmissing\n",
            "skilldesc\tstr name\nfire bolt\tSkFireBolt\nteleport\tSkTeleport\nmight\tSkMight\n",
            "Player Class\tCode\nAmazon\tama\nSorceress\tsor\nExpansion\t\nDruid\tdru\n",
            "class\tStrAllSkills\tStrSkillTab1\tStrSkillTab2\tStrSkillTab3\tStrClassOnly\nAmazon\tAmaAll\t\t\t\tAmaOnly\nSorceress\tSorAll\tSorT1\tSorT2\t\tSorOnly\nExpansion\t\t\t\t\t\nDruid\t\t\t\t\t\n",
            strings,
        )
        .map(|names| SkillNames { monsters: monster_names("Id\t*hcIdx\tNameStr\nskeleton\t0\tMissing\nzombie\t12\tFxZombie\n", &HashMap::from([("FxZombie".into(), "Zombie".into())])), ..names })
        .unwrap()
    }

    fn s(id: u16, param: u32, value: i64) -> StatValue {
        StatValue { id, param, value }
    }

    fn snap(stats: &[StatValue], complete: bool) -> Vec<String> {
        let t = text();
        snapshot(Some(&t), &stat_lines(&t, &names(), stats, complete))
    }

    #[test]
    fn sprintf_matches_format_value_and_refuses_mismatches() {
        for (t, v) in [("%+d%% Faster Cast Rate", 20), ("Drain Life %d", -3), ("Replenishes quantity", 1), ("%u", 7)] {
            if t.contains('%') {
                assert_eq!(sprintf(t, &[Arg::Int(v.into())]), format_value(t, v), "{t}");
            }
        }
        assert_eq!(sprintf("%+d to %s %s", &[Arg::Int(2), Arg::Str("Teleport"), Arg::Str("(Sorceress Only)")]).as_deref(), Some("+2 to Teleport (Sorceress Only)"));
        assert_eq!(sprintf("%d %s", &[Arg::Int(1)]), None, "too few values");
        assert_eq!(sprintf("%d", &[Arg::Int(1), Arg::Int(2)]), None, "a value left over");
        assert_eq!(sprintf("%s", &[Arg::Int(1)]), None, "type mismatch");
        assert_eq!(sprintf("%0%% Reanimate as: %1", &[Arg::Int(1), Arg::Str("x")]), None, "positional form");
    }

    #[test]
    fn resistances_maximum_resistances_and_unrelated_stats() {
        assert_eq!(
            snap(&[s(39, 0, 30), s(41, 0, 25), s(40, 0, 5), s(0, 0, 10), s(7, 0, 20), s(36, 0, -10), s(36, 0, 0), s(92, 0, 9)], true),
            ["+10 to Strength", "+20 to Life", "+5% to Maximum Fire Resist", "Lightning Resist +25%", "Fire Resist +30%", "Damage Increased by 10%"],
            "descpriority order, save units as given (maxhp), descfunc 29 absolute value with descstrneg, item_levelreq not shown"
        );
        assert_eq!(snap(&[s(39, 0, 10), s(39, 0, 10), s(41, 0, 4), s(41, 0, -4)], true), ["Fire Resist +20%"], "equal stats summed, a zero sum gives no line");
        assert_eq!(snap(&[s(36, 0, 15), s(39, 0, -20)], true), ["Fire Resist -20%", "Damage Reduced by 15%"]);
    }

    #[test]
    fn life_regeneration_uses_the_signed_localized_key_in_priority_order() {
        let names = names();
        let text = text();
        for (value, expected) in [(10, "Replenish Life +10"), (-5, "Drain Life -5"), (-30, "Drain Life -30")] {
            let input = StatSource::Lists { stats: vec![s(39, 0, 30), s(74, 0, value), s(7, 0, 20)], complete: true };
            let lines = property_lines(Some(&text), &names, &input);
            assert_eq!(snapshot(Some(&text), &lines), ["+20 to Life", expected, "Fire Resist +30%"]);
            let tooltip = tooltip_lines(Some(&text), &lines);
            assert_eq!((tooltip[1].text.as_ref(), tooltip[1].tint), (expected, Tint::Magic));
        }
    }

    #[test]
    fn life_regeneration_selects_the_template_after_combining_stats() {
        assert_eq!(snap(&[s(74, 0, 10), s(74, 0, -15)], true), ["Drain Life -5"]);
        assert_eq!(snap(&[s(74, 0, -5), s(74, 0, 15)], true), ["Replenish Life +10"]);
        assert!(snap(&[s(74, 0, 5), s(74, 0, -5)], true).is_empty());
        let localized = HashMap::from([("Regen".to_owned(), "%+d fixture-positive".to_owned()), ("Drain".to_owned(), "%d fixture-negative".to_owned())]);
        let alternate = StatText::parse(ISC, &localized).unwrap();
        for (value, expected) in [(10, "+10 fixture-positive"), (-5, "-5 fixture-negative")] {
            assert_eq!(snapshot(Some(&alternate), &stat_lines(&alternate, &names(), &[s(74, 0, value)], true)), [expected]);
        }
        let missing = StatText::parse(ISC, &HashMap::new()).unwrap();
        assert_eq!(stat_lines(&missing, &names(), &[s(74, 0, -5)], true),
                   [StatLine::Unknown { id: 74, param: 0, value: -5, why: Why::Template }]);
        let mut untraced = text();
        untraced.rows.get_mut(&74).unwrap().stat = "fixture_untraced".into();
        assert_eq!(stat_lines(&untraced, &names(), &[s(74, 0, -5)], true),
                   [StatLine::Unknown { id: 74, param: 0, value: -5, why: Why::NegativeWording }]);
    }

    #[test]
    fn installed_life_regeneration_wording_and_priority() {
        use crate::assets::Files;
        let reader = crate::assets::GameReader::new().expect("the installed game files");
        let text = StatText::load(|path| reader.read(path)).unwrap();
        let row = text.get(74).unwrap();
        assert_eq!((row.stat.as_str(), row.func, row.priority), ("hpregen", Some(19), 56));
        assert_eq!((row.pos_key.as_str(), row.neg_key.as_str()), ("ModStr2l", "ModStr2w"));
        for (value, expected) in [(10, "Replenish Life +10"), (-5, "Drain Life -5")] {
            let values = [s(39, 0, 30), s(74, 0, value), s(105, 0, 20)];
            let lines = stat_lines(&text, &SkillNames::default(), &values, true);
            assert_eq!(snapshot(Some(&text), &lines), ["+20% Faster Cast Rate", expected, "Fire Resist +30%"]);
        }
    }

    /// items: by-character-level rows (`op` 2..5, `op base` `level`) show `(value * level) >> op param` with the
    /// row's own wording; the values are the retail reference's (Enigma at level 91, module note). No level, no
    /// `op param`, another `op base` or a table without those columns: the row stays unknown.
    #[test]
    fn by_level_rows_take_the_viewers_level() {
        const T: &str = "Stat\t*ID\tSave Param Bits\top\top param\top base\tdescpriority\tdescfunc\tdescstrpos\tdescstrneg\tdescstr2\tdgrp\tdgrpfunc\tdgrpstrpos\tdgrpstrneg\tdgrpstr2
\
item_strength_perlevel\t220\t\t2\t3\tlevel\t66\t19\tStr\tStr\tPerLvl\t\t\t\t\t
\
item_find_magic_perlevel\t240\t\t2\t3\tlevel\t7\t19\tMf\tMf\tPerLvl\t\t\t\t\t
\
item_armorpercent_perlevel\t215\t\t5\t3\tlevel\t73\t19\tEd\tEd\tPerLvl\t\t\t\t\t
\
no_param\t300\t\t2\t\tlevel\t5\t19\tStr\tStr\tPerLvl\t\t\t\t\t
\
other_base\t301\t\t2\t3\tvitality\t4\t19\tStr\tStr\tPerLvl\t\t\t\t\t
";
        let mut strings = strings();
        strings.extend([("Mf", "%d%% Better Chance of Getting Magic Items"), ("Ed", "%+d%% Enhanced Defense")].map(|(k, v)| (k.to_string(), v.to_string())));
        let t = StatText::parse(T, &strings).unwrap();
        assert_eq!((t.get(220).unwrap().op_param, t.get(220).unwrap().op_base.as_deref()), (Some(3), Some("level")));
        let stats = [s(220, 0, 6), s(240, 0, 8), s(215, 0, 12), s(300, 0, 6), s(301, 0, 6)];
        let at = |level| snapshot(Some(&t), &stat_lines_for(&t, &names(), &stats, true, Viewer { level }));
        assert_eq!(
            at(Some(91)),
            [
                "+136% Enhanced Defense (Based on Character Level)",
                "+68 to Strength (Based on Character Level)",
                "91% Better Chance of Getting Magic Items (Based on Character Level)",
                "?no_param 6 (ByLevel)",
                "?other_base 6 (ByLevel)",
            ]
        );
        assert_eq!(at(Some(90))[1..3], ["+67 to Strength (Based on Character Level)", "90% Better Chance of Getting Magic Items (Based on Character Level)"]);
        assert_eq!(at(Some(1))[1], "+0 to Strength (Based on Character Level)", "HYPOTHESIS: a result of 0 keeps its line");
        assert_eq!(at(None)[1], "?item_strength_perlevel 6 (ByLevel)", "no level: unknown");
        assert_eq!(snapshot(Some(&t), &stat_lines(&t, &names(), &stats, true))[1], "?item_strength_perlevel 6 (ByLevel)");
        // the hover path passes the viewer on; a table without `op base` words no by-level row
        let source = StatSource::Lists { stats: stats[..2].to_vec(), complete: true };
        assert_eq!(
            snapshot(Some(&t), &property_lines_for(Some(&t), &names(), &source, Viewer { level: Some(91) })),
            ["+68 to Strength (Based on Character Level)", "91% Better Chance of Getting Magic Items (Based on Character Level)"]
        );
        let old = text();
        assert_eq!(snapshot(Some(&old), &stat_lines_for(&old, &names(), &[s(216, 0, 8)], true, Viewer { level: Some(91) })), ["?item_hp_perlevel 8 (ByLevel)"]);
    }

    /// items, installed check: every `op` 2..5 row of the installed
    /// itemstatcost.txt has `op base` `level` and an `op param`, and the installed wording of the retail
    /// reference's two lines (Enigma at level 91, module note) is exact.
    #[test]
    fn installed_by_level_rows_match_the_retail_reference() {
        use crate::assets::Files;
        let reader = crate::assets::GameReader::new().expect("the installed game files");
        let text = StatText::load(|path| reader.read(path)).unwrap();
        let by_level: Vec<&StatTextRow> = text.rows.values().filter(|r| matches!(r.op, Some(2..=5))).collect();
        assert!(!by_level.is_empty());
        for r in &by_level {
            assert_eq!((r.op_base.as_deref(), r.op_param.is_some()), (Some("level"), true), "{}", r.stat);
        }
        eprintln!("item_stat_lines by-level: {} installed rows, descfuncs {:?}", by_level.len(),
            by_level.iter().map(|r| r.func).collect::<std::collections::BTreeSet<_>>());
        let id = |stat: &str| *text.rows.iter().find(|(_, r)| r.stat == stat).unwrap_or_else(|| panic!("{stat}")).0;
        let stats = [s(id("item_strength_perlevel"), 0, 6), s(id("item_find_magic_perlevel"), 0, 8)];
        let lines = stat_lines_for(&text, &SkillNames::default(), &stats, true, Viewer { level: Some(91) });
        assert_eq!(
            snapshot(Some(&text), &lines),
            ["+68 to Strength (Based on Character Level)", "91% Better Chance of Getting Magic Items (Based on Character Level)"]
        );
    }

    #[test]
    fn group_keys_follow_the_displayed_sign_and_check_every_signed_member() {
        let ids = [39, 41, 43, 45];
        let lines = |bank: &StatText, value| {
            stat_lines(bank, &names(), &ids.map(|id| s(id, 0, value)), true)
        };
        let unknown = |bank: &StatText, value, why| {
            assert_eq!(group_line(bank, &ids, value), Err(why));
            let got = lines(bank, value);
            assert_eq!(got.len(), ids.len(), "{got:?}");
        };
        let grouped = |bank: &StatText, value, label: &str| {
            assert_eq!(lines(bank, value), [StatLine::Text { ids: ids.to_vec(), text: label.into() }]);
        };
        grouped(&text(), -15, "All Resistances -15");
        let parsed = StatText::parse(&ISC.replacen("AllRes\tAllRes", "AllRes\t", 1), &strings()).unwrap();
        grouped(&parsed, 15, "All Resistances +15");
        unknown(&parsed, -15, Why::Template);
        for id in [39, 45] {
            let mut bank = text();
            let row = bank.rows.get_mut(&id).unwrap();
            row.group_neg_key.clear();
            row.group_neg = None;
            grouped(&bank, 15, "All Resistances +15");
            unknown(&bank, -15, Why::Template);
            for member in ids {
                bank.rows.get_mut(&member).unwrap().group_func = Some(29);
            }
            grouped(&bank, 15, "All Resistances +15");

            let mut bank = text();
            let row = bank.rows.get_mut(&id).unwrap();
            row.group_pos_key.clear();
            row.group_pos = None;
            unknown(&bank, -15, Why::NegativeWording);
            unknown(&bank, 15, Why::Template);
            for member in ids {
                let row = bank.rows.get_mut(&member).unwrap();
                row.group_func = Some(29);
                row.group_neg_key = "Penalty".into();
                row.group_neg = Some("Penalty %d".into());
            }
            grouped(&bank, -15, "Penalty 15");
        }
        let mut bank = text();
        bank.rows.get_mut(&45).unwrap().group_func = Some(29);
        unknown(&bank, 15, Why::Template);
        let mut bank = text();
        bank.rows.get_mut(&45).unwrap().group_str2_key = "suffix".into();
        unknown(&bank, 15, Why::Template);
    }

    #[test]
    fn group_lines_need_every_member_with_one_value() {
        assert_eq!(snap(&[s(39, 0, 15), s(41, 0, 15), s(43, 0, 15), s(45, 0, 15), s(40, 0, 5)], true), ["+5% to Maximum Fire Resist", "All Resistances +15"]);
        assert_eq!(
            snap(&[s(39, 0, 15), s(41, 0, 15), s(43, 0, 15), s(45, 0, 10)], true),
            ["Cold Resist +15%", "Lightning Resist +15%", "Fire Resist +15%", "Poison Resist +10%"]
        );
        assert_eq!(snap(&[s(0, 0, 5), s(1, 0, 5), s(2, 0, 5), s(3, 0, 5)], true), ["+5 to all Attributes"]);
        assert_eq!(snap(&[s(0, 0, 5), s(2, 0, 5), s(3, 0, 5)], true), ["+5 to Strength", "+5 to Dexterity", "+5 to Vitality"]);
    }

    #[test]
    fn incomplete_lists_keep_their_prefix_and_unknown_partners() {
        assert_eq!(
            snap(&[s(7, 0, 20), s(39, 0, 30), s(17, 0, 50)], false),
            ["?item_maxdamage_percent 50 (ListIncomplete)", "+20 to Life", "?fireresist 30 (ListIncomplete)", "?incomplete"]
        );
        assert_eq!(snap(&[], false), ["?incomplete"]);
    }

    /// Retail 08 (item-tooltips 1212): Bloodletter's single skills, written in ascending param order, read Whirlwind,
    /// Axe Mastery, Blade Mastery.
    #[test]
    fn one_stats_params_run_in_descending_order() {
        assert_eq!(
            snap(&[s(107, 54, 2), s(107, 98, 1)], true),
            ["?item_singleskill[98] 1 (NoName)", "+2 to Teleport (Sorceress Only)"],
            "the higher param first"
        );
    }

    #[test]
    fn skill_lines_use_the_installed_names_and_param_packing() {
        let charged = s(204, (36 << 6) | 3, (20 << 8) | 17);
        assert_eq!(
            snap(&[s(83, 1, 2), s(188, 8, 3), s(188, 9, 1), s(107, 54, 2), s(97, 54, 1), s(151, 98, 8), s(198, (54 << 6) | 7, 10), charged], true),
            [
                "10% Chance to cast level 7 Teleport on striking",
                "Level 8 Might Aura When Equipped",
                "+1 to Lightning Skills",
                "+3 to Fire Skills",
                "+2 to Sorceress Skill Levels",
                "+1 to Teleport",
                "+2 to Teleport (Sorceress Only)",
                "Level 3 Fire Bolt (17/20 Charges)",
            ]
        );
        assert_eq!(
            snap(&[s(107, 98, 1), s(97, 99, 1), s(188, 10, 1), s(83, 3, 1)], true),
            ["?item_addskill_tab[10] 1 (NoName)", "?item_addclassskills[3] 1 (NoName)", "?item_nonclassskill[99] 1 (NoName)", "?item_singleskill[98] 1 (NoName)"],
            "no class-only string for a class not installed, no skill name, no tab 3 string, no Druid templates"
        );
    }

    #[test]
    fn untraced_rules_stay_unknown() {
        assert_eq!(
            snap(&[s(17, 0, 50), s(18, 0, 50), s(57, 0, 256), s(74, 1, 5), s(126, 1, 1), s(216, 0, 8), s(270, 0, 9), s(113, 0, 1), s(300, 0, 4)], true),
            [
                "?item_elemskill[1] 1 (ParamNotWorded)",
                "?item_mindamage_percent 50 (DamagePair)",
                "?item_maxdamage_percent 50 (DamagePair)",
                "?poisonmindam 256 (Poison)",
                "?item_hp_perlevel 8 (ByLevel)",
                "?item_hp_bytime 9 (ByTime)",
                "?hpregen[1] 5 (ParamNotWorded)",
                "?item_stupidity 1 (Func(12))",
                "?stat 300 4 (NoRow)",
            ]
        );
        assert_eq!(snap(&[s(17, 0, 30)], true), ["+30% Enhanced Maximum Damage"], "a pair member alone keeps its own line");
    }

    #[test]
    fn tooltip_lines_colour_worded_and_unknown_values() {
        let t = text();
        let lines = stat_lines(&t, &names(), &[s(39, 0, 30), s(57, 0, 1)], false);
        let shown: Vec<(String, Tint)> = tooltip_lines(Some(&t), &lines).iter().map(|l| (l.text.to_string(), l.tint)).collect();
        assert_eq!(
            shown,
            [("poisonmindam 1".to_string(), Tint::Red), ("fireresist 30".to_string(), Tint::Red), ("...".to_string(), Tint::Red)],
            "in an incomplete list the group member is unknown too"
        );
        let lines = stat_lines(&t, &names(), &[s(39, 0, 30)], true);
        assert_eq!(tooltip_lines(Some(&t), &lines).iter().map(|l| (l.text.to_string(), l.tint)).collect::<Vec<_>>(), [("Fire Resist +30%".to_string(), Tint::Magic)]);
    }

    #[test]
    fn hover_sources_of_unknown_values_stay_apart() {
        let t = text();
        let n = names();
        let lists = |stats: Vec<StatValue>, complete| StatSource::Lists { stats, complete };
        let shown = |text: Option<&StatText>, source: &StatSource| snapshot(text, &property_lines(text, &n, source));
        assert_eq!(shown(Some(&t), &lists(vec![s(39, 0, 30), s(126, 1, 1)], true)), ["?item_elemskill[1] 1 (ParamNotWorded)", "Fire Resist +30%"], "wording");
        assert_eq!(shown(None, &lists(vec![s(39, 0, 30), s(39, 0, 5), s(7, 0, 0)], true)), ["?stat 39 35 (NoTables)"], "no tables: values kept");
        assert_eq!(shown(None, &lists(vec![s(7, 0, 20)], false)), ["?stat 7 20 (NoTables)", "?incomplete"]);
        assert_eq!(shown(Some(&t), &lists(vec![s(7, 0, 20)], false)), ["+20 to Life", "?incomplete"], "decoding stopped");
        assert_eq!(shown(Some(&t), &StatSource::NotDecoded), ["?not decoded"]);
        assert_eq!(shown(None, &StatSource::NotDecoded), ["?not decoded"]);
        assert!(shown(Some(&t), &lists(Vec::new(), true)).is_empty(), "no modifiers");
        assert!(shown(None, &lists(Vec::new(), true)).is_empty(), "no modifiers needs no table");
        let drawn: Vec<(String, Tint)> =
            tooltip_lines(None, &property_lines(None, &n, &lists(vec![s(39, 0, 30)], false))).iter().map(|l| (l.text.to_string(), l.tint)).collect();
        assert_eq!(drawn, [("stat 39 30".to_string(), Tint::Red), ("...".to_string(), Tint::Red)]);
        assert_eq!(tooltip_lines(Some(&t), &[StatLine::NotDecoded])[0].text, "?");
    }

    #[test]
    fn missing_columns_are_refused() {
        let no_op = ISC.lines().next().unwrap().replace("\top\t", "\tx\t");
        assert!(StatText::parse(&no_op, &strings()).unwrap_err().contains("`op`"));
        assert_eq!(text().get(36).map(|r| (r.func, r.priority)), Some((Some(29), 22)));
        assert_eq!(names().skill(98), Some(&SkillName { name: Some("Might".into()), class: None }), "pal is not in the authored playerclass");
        assert_eq!(names().class(2), Some(&ClassStrings::default()), "Druid after the Expansion marker");
    }

    #[test]
    fn per_level_elemskill_repair_and_tab_class_only() {
        let mut isc = ISC.to_string();
        isc.push_str("item_howl\t112\t\t\t\t10\t5\t\tHowl\tHowl\t\t\t\t\t\t\t\n");
        isc.push_str("item_replenish_durability\t252\t\t\t\t1\t11\t\tRepair\tRepair\t\t\t\t\t\t\t\n");
        let mut strs = strings();
        strs.insert("Howl".into(), "Hit Causes Monster to Flee %d%%".into());
        strs.insert("Repair".into(), "Repairs %d durability per second".into());
        strs.insert("ModStre9u".into(), "Repairs %d durability in %d seconds".into());
        strs.insert("strModFireDamageRange".into(), "Adds %d-%d Fire Damage".into());
        let t = StatText::parse(&isc, &strs).unwrap();
        let n = names();
        // Level 99 Shako hp_perlevel (12 * 99 >> 3 = 148), Magefist item_elemskill Fire (param 1) + Fire Damage 1-6,
        // Sorceress Fire tab (param 8) with (Sorceress Only), Sandstorm Trek 2-arg ModStre9u repair (100 / 5 = 20 s),
        // item_howl (64 * 100 / 128 = 50%), item_stupidity (1 -> plain, 3 -> +3).
        let src = StatSource::Lists {
            stats: vec![
                s(216, 0, 12),
                s(126, 1, 1),
                s(48, 0, 1),
                s(49, 0, 6),
                s(188, 8, 1),
                s(252, 0, 5),
                s(112, 0, 64),
                s(113, 0, 3),
            ],
            complete: true,
        };
        let got = snapshot(Some(&t), &property_lines_with_level(Some(&t), &n, &src, Some(99)));
        assert_eq!(
            got,
            [
                "+1 to Fire Skills",
                "+1 to Fire Skills (Sorceress Only)",
                "+148 to Life (Based on Character Level)",
                "Hit Causes Monster to Flee 50%",
                "Repairs 1 durability in 20 seconds",
                "Adds 1-6 Fire Damage",
                "Hit Blinds Target +3",
            ]
        );
        // Single-placeholder ModStre9u fallback still works
        strs.insert("ModStre9u".into(), "Repairs 1 durability in %d seconds".into());
        let t1 = StatText::parse(&isc, &strs).unwrap();
        let got1 = snapshot(Some(&t1), &property_lines_with_level(Some(&t1), &n, &StatSource::Lists { stats: vec![s(252, 0, 5), s(113, 0, 1)], complete: true }, Some(99)));
        assert_eq!(got1, ["Repairs 1 durability in 20 seconds", "Hit Blinds Target"]);
    }

    #[test]
    fn physical_damage_only_groups_matching_complete_ranges() {
        let mut t = text();
        t.socket_damage.insert("strModMinDamageRange", "Adds %d-%d damage".into());
        let lines = |max, complete| {
            let source = StatSource::Lists { stats: vec![s(21, 0, 2), s(22, 0, 3), s(23, 0, 2), s(24, 0, max)], complete };
            property_lines_with_level(Some(&t), &names(), &source, None)
        };
        assert_eq!(lines(3, true), [StatLine::Text { ids: vec![21, 22, 23, 24], text: "Adds 2-3 damage".into() }]);
        let distinct = snapshot(Some(&t), &lines(5, true));
        assert_eq!(distinct.len(), 2);
        assert!(distinct.iter().any(|s| s == "Adds 2-3 damage"));
        assert!(distinct.iter().any(|s| s == "Adds 2-5 damage"));
        assert!(!lines(3, false).iter().any(|l| matches!(l, StatLine::Text { .. })));
    }

    #[test]
    fn installed_runeword_property_lines() {
        use crate::assets::{Files, GameReader};
        let reader = GameReader::new().expect("installed files");
        let text = StatText::load(|p| reader.read(p)).unwrap();
        let names = SkillNames::load(|p| reader.read(p)).unwrap();
        let lines = |stats| {
            let source = StatSource::Lists { stats, complete: true };
            property_lines_with_level(Some(&text), &names, &source, Some(65))
        };
        let show = |stats| snapshot(Some(&text), &lines(stats));
        assert_eq!(show(vec![s(201, 22450, 1)]), ["1% Chance to cast level 50 Delirium when struck"]);
        assert_eq!(show(vec![s(155, 1, 10)]), ["10% Reanimate as: Returned"]);
        assert!(matches!(lines(vec![s(155, u32::MAX, 10)]).as_slice(), [StatLine::Unknown { why: Why::NoName, .. }]));
        assert_eq!(show(vec![s(21, 0, 3), s(22, 0, 4), s(23, 0, 3), s(24, 0, 4)]), ["Adds 3-4 damage"]);
    }

    #[test]
    fn installed_special_descfunc_templates() {
        use crate::assets::{Files, GameReader};
        let reader = GameReader::new().expect("the installed game files");
        let text = StatText::load(|p| reader.read(p)).expect("installed itemstatcost/item-modifiers");
        let names = SkillNames::load(|p| reader.read(p)).expect("installed skills");
        // Audit all key special stats against the real installed D2R tables:
        // 81=knockback, 112=howl (df5), 113=stupidity (df12), 134=freeze (df12), 150=slow, 152=indestructible,
        // 195=skillonattack (df15), 198=skillonhit (df15), 201=skillongethit (df15), 204=charged_skill (df24),
        // 252=replenish_durability (df11), 253=replenish_quantity.
        let sample = [
            s(81, 0, 1),
            s(112, 0, 64),
            s(113, 0, 1),
            s(134, 0, 3),
            s(150, 0, 25),
            s(152, 0, 1),
            s(195, (36 << 6) | 5, 10),
            s(198, (36 << 6) | 10, 25),
            s(201, (54 << 6) | 3, 5),
            s(204, (54 << 6) | 1, (25 << 8) | 20),
            s(252, 0, 5),
            s(253, 0, 5),
        ];
        for st in sample {
            let row = text.get(st.id).unwrap_or_else(|| panic!("missing row {}", st.id));
            let out = snapshot(Some(&text), &property_lines_with_level(Some(&text), &names, &StatSource::Lists { stats: vec![st], complete: true }, Some(99)));
            println!("stat {} ({}, df={:?}, pos={:?}): {:?}", st.id, row.stat, row.func, row.pos, out);
            assert_eq!(out.len(), 1, "stat {} ({}): {out:?}", st.id, row.stat);
            assert!(!out[0].starts_with('?'), "stat {} ({}) fell back to unknown: {out:?}", st.id, row.stat);
            assert!(!out[0].contains("%d") && !out[0].contains("%s") && !out[0].contains("%+d"), "raw placeholder in stat {} ({}): {out:?}", st.id, row.stat);
        }
        // Also verify Sandstorm Trek repair_in_seconds text explicitly
        let trek = snapshot(Some(&text), &property_lines_with_level(Some(&text), &names, &StatSource::Lists { stats: vec![s(252, 0, 5)], complete: true }, Some(99)));
        assert_eq!(trek, ["Repairs 1 durability in 20 seconds"]);
    }

    /// Authored rows for the descfuncs the native Ctrl range line has no case for (5, 10, 11, 17, 18, 22, 23).
    fn ranged_fixture() -> StatText {
        let row = |stat: &str, id: u16, op: &str, func: u8, key: &str| format!("{stat}\t{id}\t\t{op}\t\t10\t{func}\t\t{key}\t{key}\t\t\t\t\t\t\t\n");
        let mut isc = format!("{}\n", ISC.lines().next().unwrap());
        for r in [
            row("item_howl", 112, "", 5, "FxFlee"),
            row("item_replenish_durability", 252, "", 11, "FxRepair"),
            row("fx_ten", 300, "", 10, "FxTen"),
            row("fx_time17", 301, "6", 17, "FxTime"),
            row("fx_time18", 302, "7", 18, "FxTime"),
            row("fx_plain17", 303, "", 17, "FxTime"),
            row("fx_plain18", 304, "", 18, "FxTime"),
            row("fx_montype", 305, "", 22, "FxType"),
            row("item_reanimate", 306, "", 23, "FxReanimate"),
        ] {
            isc.push_str(&r);
        }
        let mut strs = strings();
        for (k, v) in [
            ("FxFlee", "Hit Causes Monster to Flee %d%%"),
            ("FxRepair", "Repairs %d durability per second"),
            ("ModStre9u", "Repairs %d durability in %d seconds"),
            ("FxTen", "%d%% Fixture Ten"),
            ("FxTime", "%+d Fixture Time"),
            ("FxType", "%d%% Fixture Type %s"),
            ("FxReanimate", "%d%% Reanimate as: %s"),
        ] {
            strs.insert(k.into(), v.into());
        }
        StatText::parse(&isc, &strs).unwrap()
    }

    /// Hover lines of single stats at level 99: `extended` = the confirmed-level path, else the plain path.
    fn ranged_line(t: &StatText, stat: StatValue, extended: bool) -> Vec<String> {
        let src = StatSource::Lists { stats: vec![stat], complete: true };
        let lines = if extended { property_lines_with_level(Some(t), &names(), &src, Some(99)) } else { property_lines(Some(t), &names(), &src) };
        snapshot(Some(t), &lines)
    }

    /// The text with every digit run replaced by `#`: what a min / max line pair must share for a range merge.
    fn skeleton(line: &str) -> String {
        let mut out = String::new();
        for c in line.chars() {
            if !c.is_ascii_digit() || !out.ends_with('#') {
                out.push(if c.is_ascii_digit() { '#' } else { c });
            }
        }
        out
    }

    /// descfunc 5 (value * 100 / 128): the min and the max line are both worded and differ only in numbers, so a range
    /// merge of the pair is possible; min == max gives identical lines (no range).
    #[test]
    fn descfunc_5_scales_by_100_over_128_and_pairs_merge_by_digits() {
        let t = ranged_fixture();
        for (value, expected) in [
            (64, "Hit Causes Monster to Flee 50%"),
            (128, "Hit Causes Monster to Flee 100%"),
            (1, "Hit Causes Monster to Flee 0%"),
            (127, "Hit Causes Monster to Flee 99%"),
            (255, "Hit Causes Monster to Flee 199%"),
            (-64, "Hit Causes Monster to Flee -50%"),
        ] {
            assert_eq!(ranged_line(&t, s(112, 0, value), true), [expected], "value {value}");
        }
        assert_eq!(ranged_line(&t, s(112, 0, 64), false), ["?item_howl 64 (Func(5))"], "not scaled without the confirmed-level path");
        let (lo, hi) = (ranged_line(&t, s(112, 0, 64), true).remove(0), ranged_line(&t, s(112, 0, 128), true).remove(0));
        assert_eq!(skeleton(&lo), skeleton(&hi));
        assert_ne!(lo, hi);
        assert_eq!(ranged_line(&t, s(112, 0, 90), true), ranged_line(&t, s(112, 0, 90), true), "min == max: one line");
    }

    /// descfunc 11 (repair): below 100 "1 durability in 100 / value seconds", from 100 "value / 100 per second"; a
    /// non-positive value and the plain path stay unknown.
    #[test]
    fn descfunc_11_switches_between_seconds_and_per_second_at_100() {
        let t = ranged_fixture();
        for (value, expected) in [
            (1, "Repairs 1 durability in 100 seconds"),
            (3, "Repairs 1 durability in 33 seconds"),
            (50, "Repairs 1 durability in 2 seconds"),
            (99, "Repairs 1 durability in 1 seconds"),
            (100, "Repairs 1 durability per second"),
            (199, "Repairs 1 durability per second"),
            (250, "Repairs 2 durability per second"),
        ] {
            assert_eq!(ranged_line(&t, s(252, 0, value), true), [expected], "value {value}");
        }
        assert_eq!(ranged_line(&t, s(252, 0, -5), true), ["?item_replenish_durability -5 (Func(11))"]);
        assert_eq!(ranged_line(&t, s(252, 0, 5), false), ["?item_replenish_durability 5 (Func(11))"]);
        let line = |v| ranged_line(&t, s(252, 0, v), true).remove(0);
        assert_eq!(skeleton(&line(3)), skeleton(&line(50)), "both below 100: mergeable pair");
        assert_ne!(skeleton(&line(50)), skeleton(&line(250)), "across 100 the texts differ: no merge");
        assert_eq!(line(50), line(50), "min == max: one line");
    }

    /// descfuncs 10 and 22, and 23 without the monster's name, are not worded (module note): never a blank or half-formatted line, the raw stat is kept.
    #[test]
    fn descfuncs_10_22_and_a_nameless_23_stay_unknown_never_blank() {
        let t = ranged_fixture();
        for (id, param, value, expected) in [
            (300, 0, 7, "?fx_ten 7 (Func(10))"),
            (300, 0, -7, "?fx_ten -7 (Func(10))"),
            (305, 0, 20, "?fx_montype 20 (Func(22))"),
            (305, 5, 20, "?fx_montype[5] 20 (Func(22))"),
            (306, 0, 5, "?item_reanimate 5 (NoName)"),
            (306, 13, 5, "?item_reanimate[13] 5 (NoName)"),
        ] {
            for extended in [false, true] {
                let out = ranged_line(&t, s(id, param, value), extended);
                assert_eq!(out, [expected], "stat {id} param {param} value {value} extended {extended}");
                assert!(!out[0].trim().is_empty() && !out[0].contains("%d") && !out[0].contains("%s"));
            }
        }
        let src = StatSource::Lists { stats: vec![s(306, 12, 5), s(306, 12, 3)], complete: true };
        assert_eq!(snapshot(Some(&t), &property_lines(Some(&t), &names(), &src)), ["8% Reanimate as: Zombie"], "equal (id, param) summed");
    }

    #[test]
    fn reanimate_takes_the_installed_positional_text() {
        let mut t = ranged_fixture();
        let row = t.rows.get_mut(&306).unwrap();
        row.pos = Some("%0%% Reanimate as: %1".into());
        assert_eq!(ranged_line(&t, s(306, 12, 5), true), ["5% Reanimate as: Zombie"]);
        // A positional template missing %1 must fail rather than drop the monster name.
        t.rows.get_mut(&306).unwrap().pos = Some("%0%% Reanimate".into());
        assert_eq!(ranged_line(&t, s(306, 12, 5), true), ["?item_reanimate[12] 5 (Template)"]);
        // Classic plain text ("Reanimate as:") with descval 1 -> "10% Reanimate as: Zombie".
        let row = t.rows.get_mut(&306).unwrap();
        row.pos = Some("Reanimate as:".into());
        row.desc_val = Some(1);
        assert_eq!(ranged_line(&t, s(306, 12, 10), false), ["10% Reanimate as: Zombie"]);
        t.rows.get_mut(&306).unwrap().desc_val = Some(0);
        assert_eq!(ranged_line(&t, s(306, 12, 10), false), ["Reanimate as: Zombie"]);
        t.rows.get_mut(&306).unwrap().desc_val = Some(2);
        assert_eq!(ranged_line(&t, s(306, 12, 10), false), ["?item_reanimate[12] 10 (Template)"]);
    }

    #[test]
    fn skill_names_load_reads_hcidx_and_all_monster_string_files() {
        let files: HashMap<&str, &[u8]> = HashMap::from([
            (ITEM_MODIFIERS, br#"[]"# as &[u8]),
            (SKILL_STRINGS, br#"[]"#),
            (SKILLS, b"*Id\tcharclass\tskilldesc\n"),
            (SKILLDESC, b"skilldesc\tstr name\n"),
            (PLAYERCLASS, b"Code\n"),
            (CHARSTATS, b"StrAllSkills\tStrSkillTab1\tStrSkillTab2\tStrSkillTab3\tStrClassOnly\n"),
            (monster_catalog::MONSTATS, b"Id\thcIdx\tNameStr\nzombie\t1\tZombie\nstatue\t2\tAncient Statue 1\ndummy\t3\tDummy\n"),
            ("data/local/lng/strings/monsters.json", br#"[{"Key":"Zombie","enUS":"Zombie"}]"#),
            ("data/local/lng/strings/item-names.json", br#"[{"Key":"Ancient Statue 1","enUS":"Talic the Defender"}]"#),
            ("data/local/lng/strings/ui.json", br#"[{"Key":"Dummy","enUS":"an evil force"}]"#),
        ]);
        let names = SkillNames::load(|p| files.get(p).map(|b| b.to_vec()).ok_or_else(|| "missing".into())).unwrap();
        assert_eq!(names.monster(1), Some("Zombie"));
        assert_eq!(names.monster(2), Some("Talic the Defender"));
        assert_eq!(names.monster(3), Some("an evil force"));
    }

    #[test]
    fn a_text_without_a_number_ignores_the_param() {
        let mut t = ranged_fixture();
        let row = t.rows.get_mut(&300).unwrap();
        (row.func, row.desc_val, row.param_bits, row.pos) = (Some(3), Some(0), 17, Some("Mega Impact".into()));
        assert_eq!(ranged_line(&t, s(300, 9345, 25), true), ["Mega Impact"]);
        t.rows.get_mut(&300).unwrap().desc_val = Some(1);
        assert_eq!(ranged_line(&t, s(300, 9345, 25), true), ["?fx_ten[9345] 25 (ParamNotWorded)"]);
    }

    /// descfuncs 17 and 18: the by-time ops (6, 7) are untraced; without such an op the descfunc itself is not worded.
    #[test]
    fn descfuncs_17_18_stay_unknown_by_time_or_by_func() {
        let t = ranged_fixture();
        for extended in [false, true] {
            for (id, value, expected) in [
                (301, 4, "?fx_time17 4 (ByTime)"),
                (301, -4, "?fx_time17 -4 (ByTime)"),
                (302, 9, "?fx_time18 9 (ByTime)"),
                (303, 4, "?fx_plain17 4 (Func(17))"),
                (303, -4, "?fx_plain17 -4 (Func(17))"),
                (304, 9, "?fx_plain18 9 (Func(18))"),
            ] {
                assert_eq!(ranged_line(&t, s(id, 0, value), extended), [expected], "stat {id} value {value} extended {extended}");
            }
        }
    }

    /// All seven descfuncs together, the order follows `descpriority` then id; none produces an empty line.
    #[test]
    fn all_ranged_descfuncs_in_one_list_keep_one_line_each() {
        let t = ranged_fixture();
        let stats = vec![s(306, 1, 5), s(305, 1, 5), s(304, 0, 5), s(303, 0, 5), s(302, 0, 5), s(301, 0, 5), s(300, 0, 5), s(252, 0, 5), s(112, 0, 64)];
        let src = StatSource::Lists { stats, complete: true };
        let out = snapshot(Some(&t), &property_lines_with_level(Some(&t), &names(), &src, Some(99)));
        assert_eq!(
            out,
            [
                "Hit Causes Monster to Flee 50%",
                "Repairs 1 durability in 20 seconds",
                "?fx_ten 5 (Func(10))",
                "?fx_time17 5 (ByTime)",
                "?fx_time18 5 (ByTime)",
                "?fx_plain17 5 (Func(17))",
                "?fx_plain18 5 (Func(18))",
                "?fx_montype[1] 5 (Func(22))",
                "?item_reanimate[1] 5 (NoName)",
            ]
        );
        assert!(out.iter().all(|l| !l.trim().is_empty()));
    }

    /// Class skills, skill tabs, single and non-class skills, auras, charges and procs: the wording takes the value,
    /// the packed param, the skill name and the class-only text in the traced argument order.
    #[test]
    fn skill_labels_take_value_param_name_and_class_text() {
        let t = text();
        let line = |stat: StatValue, extended: bool| {
            let src = StatSource::Lists { stats: vec![stat], complete: true };
            let lines = if extended { property_lines_with_level(Some(&t), &names(), &src, Some(99)) } else { property_lines(Some(&t), &names(), &src) };
            snapshot(Some(&t), &lines)
        };
        // class skills (13): param = class, value signed
        assert_eq!(line(s(83, 1, 2), false), ["+2 to Sorceress Skill Levels"]);
        assert_eq!(line(s(83, 1, -1), false), ["-1 to Sorceress Skill Levels"]);
        assert_eq!(line(s(83, 2, 1), false), ["?item_addclassskills[2] 1 (NoName)"], "class without an all-skills string");
        assert_eq!(line(s(83, 9, 1), false), ["?item_addclassskills[9] 1 (NoName)"], "class not installed");
        // skill tabs (14): class = param / 8, tab = param % 8; the class-only text is added on the confirmed path only
        assert_eq!(line(s(188, 8, 3), false), ["+3 to Fire Skills"]);
        assert_eq!(line(s(188, 8, 3), true), ["+3 to Fire Skills (Sorceress Only)"]);
        assert_eq!(line(s(188, 9, 1), true), ["+1 to Lightning Skills (Sorceress Only)"]);
        assert_eq!(line(s(188, 10, 1), true), ["?item_addskill_tab[10] 1 (NoName)"], "tab 3 has no string");
        assert_eq!(line(s(188, 0, 1), true), ["?item_addskill_tab 1 (NoName)"], "class without tab strings");
        let mut own = strings();
        own.insert("SorT1".into(), "%+d to Fire Skills (Sorceress Only)".into());
        let named = names_with(&own);
        let src = StatSource::Lists { stats: vec![s(188, 8, 1)], complete: true };
        assert_eq!(
            snapshot(Some(&t), &property_lines_with_level(Some(&t), &named, &src, Some(99))),
            ["+1 to Fire Skills (Sorceress Only)"],
            "a tab string that already names the class is not doubled"
        );
        // single skill (27): the skill's class text; non-class skill (28): the name alone; both signed
        assert_eq!(line(s(107, 54, 2), false), ["+2 to Teleport (Sorceress Only)"]);
        assert_eq!(line(s(107, 54, -1), false), ["-1 to Teleport (Sorceress Only)"]);
        assert_eq!(line(s(107, 98, 1), false), ["?item_singleskill[98] 1 (NoName)"], "skill without an installed class");
        assert_eq!(line(s(107, 99, 1), false), ["?item_singleskill[99] 1 (NoName)"], "skill without a name");
        assert_eq!(line(s(97, 36, 3), false), ["+3 to Fire Bolt"]);
        assert_eq!(line(s(97, 99, 1), false), ["?item_nonclassskill[99] 1 (NoName)"]);
        assert_eq!(line(s(97, 70_000, 1), false), ["?item_nonclassskill[70000] 1 (NoName)"], "skill id beyond u16");
        // aura (16): the value is the level, the name needs no class
        assert_eq!(line(s(151, 98, 8), false), ["Level 8 Might Aura When Equipped"]);
    }

    #[test]
    fn aura_charge_and_proc_labels_use_the_traced_argument_order() {
        let t = text();
        let line = |stat: StatValue| snapshot(Some(&t), &stat_lines(&t, &names(), &[stat], true));
        assert_eq!(line(s(151, 36, 8)), ["Level 8 Fire Bolt Aura When Equipped"], "value = level, param = skill");
        assert_eq!(line(s(151, 99, 8)), ["?item_aura[99] 8 (NoName)"]);
        // charged (24): param = (skill << 6) + level, value = (max << 8) + current
        assert_eq!(line(s(204, (36 << 6) | 3, (20 << 8) | 17)), ["Level 3 Fire Bolt (17/20 Charges)"]);
        assert_eq!(line(s(204, (54 << 6) | 63, (30 << 8) | 7)), ["Level 63 Teleport (7/30 Charges)"], "level uses the low 6 bits");
        assert_eq!(line(s(204, (54 << 6) | 1, (255 << 8) | 255)), ["Level 1 Teleport (255/255 Charges)"]);
        assert_eq!(line(s(204, (99 << 6) | 1, (5 << 8) | 5)), ["?item_charged_skill[6337] 1285 (NoName)"]);
        // procs (15): param = (skill << 6) + level, value = chance
        assert_eq!(line(s(198, (54 << 6) | 7, 10)), ["10% Chance to cast level 7 Teleport on striking"]);
        assert_eq!(line(s(198, (36 << 6) | 63, 100)), ["100% Chance to cast level 63 Fire Bolt on striking"]);
        assert_eq!(line(s(198, (99 << 6) | 7, 10)), ["?item_skillonhit[6343] 10 (NoName)"]);
    }

    /// The legacy skill tooltip bug (raw printf labels shown next to their numbers) cannot happen here: a template that
    /// the values do not fill exactly is not worded, never printed raw.
    #[test]
    fn raw_printf_labels_never_reach_a_line() {
        assert_eq!(sprintf("Fire Damage: %d-%d", &[Arg::Int(12), Arg::Int(15)]).as_deref(), Some("Fire Damage: 12-15"));
        assert_eq!(sprintf("Fire Damage: %d-%d", &[Arg::Int(12)]), None);
        assert_eq!(sprintf("Mana Cost: %d per second", &[Arg::Int(2)]).as_deref(), Some("Mana Cost: 2 per second"));
        assert_eq!(sprintf("Radius: %d yards", &[]), None);
        assert_eq!(sprintf("100%% Done", &[]).as_deref(), Some("100% Done"));
        assert_eq!(format_value("Fire Damage: %d-%d", 12), None);
        let mut isc = format!("{}\n", ISC.lines().next().unwrap());
        isc.push_str("fx_label\t310\t\t\t\t10\t19\t\tFxLabel\tFxLabel\t\t\t\t\t\t\t\n");
        let mut strs = strings();
        strs.insert("FxLabel".into(), "Fire Damage: %d-%d".into());
        let t = StatText::parse(&isc, &strs).unwrap();
        assert_eq!(snapshot(Some(&t), &stat_lines(&t, &names(), &[s(310, 0, 12)], true)), ["?fx_label 12 (Template)"]);
        // a proc whose skill name is missing never prints the raw `%s`
        let lines = snapshot(Some(&text()), &stat_lines(&text(), &names(), &[s(198, (99 << 6) | 7, 10)], true));
        assert!(lines.iter().all(|l| l.starts_with('?') && !l.contains("%s")));
    }

    #[test]
    fn classic_descfuncs_format_with_descval_and_groups() {
        const CLASSIC: &str = "Stat\t*ID\tSave Param Bits\top\top param\top base\tdescpriority\tdescfunc\tdescval\tdescstrpos\tdescstrneg\tdescstr2\tdgrp\tdgrpfunc\tdgrpval\tdgrpstrpos\tdgrpstrneg\tdgrpstr2
item_lightradius\t89\t\t\t\t\t6\t1\t1\tLight\tLight\t\t\t\t\t\t\t
game_craftpoints\t368\t\t\t\t\t175\t1\t1\tCraft\tCraft\t\t\t\t\t\t\t
item_addexperience\t85\t\t\t\t\t11\t4\t1\tExp\tExp\t\t\t\t\t\t\t
fireresist\t39\t\t\t\t\t36\t4\t2\tFire\tFire\t\t2\t4\t2\tAllRes\tAllRes\t
poisonresist\t45\t\t\t\t\t34\t4\t2\tPois\tPois\t\t2\t4\t2\tAllRes\tAllRes\t
item_indesctructible\t152\t\t\t\t\t1\t3\t0\tIndest\tIndest\t\t\t\t\t\t\t
enemy_res\t333\t\t\t\t\t20\t20\t1\tEnemyFire\tEnemyFire\t\t\t\t\t\t\t
pois_perlevel\t233\t\t2\t3\tlevel\t33\t7\t2\tPois\tPois\tPerLvl\t\t\t\t\t\t
";
        let strs: HashMap<String, String> = [
            ("Light", "to Light Radius"),
            ("Craft", "Crafting Points"),
            ("Exp", "to Experience Gained"),
            ("Fire", "Fire Resist"),
            ("Pois", "Poison Resist"),
            ("AllRes", "All Resists"),
            ("Indest", "Indestructible"),
            ("EnemyFire", "to Enemy Fire Resistance"),
            ("PerLvl", "(Based on Character Level)"),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
        let t = StatText::parse(CLASSIC, &strs).unwrap();
        let src = StatSource::Lists {
            stats: vec![s(368, 0, 200), s(89, 0, 2), s(85, 0, 5), s(45, 0, 50), s(152, 0, 1), s(333, 0, 15), s(233, 0, 4)],
            complete: true,
        };
        let got = snapshot(Some(&t), &property_lines_with_level(Some(&t), &SkillNames::default(), &src, Some(60)));
        assert_eq!(
            got,
            [
                "+200 Crafting Points",
                "Poison Resist +50%",
                "Poison Resist 30% (Based on Character Level)",
                "-15% to Enemy Fire Resistance",
                "+5% to Experience Gained",
                "+2 to Light Radius",
                "Indestructible",
            ]
        );
        let group_src = StatSource::Lists { stats: vec![s(39, 0, 25), s(45, 0, 25)], complete: true };
        assert_eq!(
            snapshot(Some(&t), &property_lines_with_level(Some(&t), &SkillNames::default(), &group_src, Some(60))),
            ["All Resists +25%"]
        );
        // One member without the text of negative values: positive ones still share their line.
        let t = StatText::parse(&CLASSIC.replacen("AllRes\tAllRes", "AllRes\t", 1), &strs).unwrap();
        let shown = |value| {
            let source = StatSource::Lists { stats: vec![s(39, 0, value), s(45, 0, value)], complete: true };
            snapshot(Some(&t), &property_lines_with_level(Some(&t), &SkillNames::default(), &source, Some(60)))
        };
        assert_eq!(shown(25), ["All Resists +25%"]);
        assert_eq!(shown(-25), ["Fire Resist -25%", "Poison Resist -25%"], "no shared text: each member keeps its own");
    }

    #[test]
    fn op_base_scales_by_viewer_attributes_and_descfunc_5_plain_template_keeps_percent() {
        const TABLE: &str = "Stat\t*ID\tSave Param Bits\top\top param\top base\tdescpriority\tdescfunc\tdescval\tdescstrpos\tdescstrneg\tdescstr2\tdgrp\tdgrpfunc\tdgrpstrpos\tdgrpstrneg\tdgrpstr2
strength\t0\t\t\t\t\t67\t1\t1\tStrLabel\tStrLabel\t\t\t\t\t\t
dexterity\t2\t\t\t\t\t65\t1\t1\tDexLabel\tDexLabel\t\t\t\t\t\t
custom_pool\t350\t\t\t\t\t50\t3\t2\tPoolLabel\tPoolLabel\t\t\t\t\t\t
ar_per_dex\t351\t\t2\t8\tdexterity\t60\t2\t2\tDexBonus\tDexBonus\t\t\t\t\t\t
dmg_per_str\t352\t\t2\t8\tstrength\t59\t2\t2\tStrBonus\tStrBonus\t\t\t\t\t\t
bonus_per_pool\t353\t\t2\t8\tcustom_pool\t58\t2\t2\tPoolBonus\tPoolBonus\t\t\t\t\t\t
item_howl\t112\t\t\t\t\t10\t5\t2\tPlainFlee\tPlainFlee\t\t\t\t\t\t
";
        let strs: HashMap<String, String> = [
            ("StrLabel", "to Strength"),
            ("DexLabel", "to Dexterity"),
            ("PoolLabel", "Pool"),
            ("DexBonus", "Attack Rating Bonus"),
            ("StrBonus", "Damage Bonus"),
            ("PoolBonus", "Pool Scaling"),
            ("PlainFlee", "Hit Causes Monster to Flee"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let text = StatText::parse(TABLE, &strs).unwrap();
        assert_eq!(text.stat_id_by_name("dexterity"), Some(2));
        assert_eq!(text.stat_id_by_name("custom_pool"), Some(350));

        let attrs = BTreeMap::from([(0, 512), (2, 768), (350, 256)]);
        let viewer = StatViewer::with_attributes(Some(50), &attrs);
        let src = StatSource::Lists {
            stats: vec![s(351, 0, 10), s(352, 0, 12), s(353, 0, 15), s(112, 0, 64)],
            complete: true,
        };
        assert_eq!(
            snapshot(Some(&text), &property_lines_with_viewer(Some(&text), &SkillNames::default(), &src, viewer)),
            [
                "Attack Rating Bonus 30%",
                "Damage Bonus 24%",
                "Pool Scaling 15%",
                "Hit Causes Monster to Flee 50%",
            ]
        );
        let level_only = StatViewer::from_level(Some(50));
        assert_eq!(
            snapshot(Some(&text), &stat_lines_with_viewer(&text, &SkillNames::default(), &[s(351, 0, 10)], true, level_only)),
            ["?ar_per_dex 10 (ByLevel)"]
        );
        assert_eq!(
            snapshot(Some(&text), &stat_lines_with_viewer(&text, &SkillNames::default(), &[s(112, 0, i64::MAX)], true, level_only)),
            [format!("?item_howl {} (Range)", i64::MAX)]
        );
        let empty_attrs = BTreeMap::new();
        let zero_viewer = StatViewer::with_attributes(Some(50), &empty_attrs);
        assert_eq!(
            snapshot(Some(&text), &property_lines_with_viewer(Some(&text), &SkillNames::default(), &StatSource::Lists { stats: vec![s(353, 0, 15)], complete: true }, zero_viewer)),
            ["Pool Scaling 0%"]
        );
        let totals = [(350u16, 512i32)];
        let totals_viewer = StatViewer::with_attributes(Some(50), &empty_attrs).with_totals(&totals);
        assert_eq!(
            snapshot(Some(&text), &property_lines_with_viewer(Some(&text), &SkillNames::default(), &StatSource::Lists { stats: vec![s(353, 0, 15)], complete: true }, totals_viewer)),
            ["Pool Scaling 30%"]
        );
    }

    #[test]
    fn damage_pairs_with_min_not_below_max_fall_back_to_separate_or_single_lines() {
        const TABLE: &str = "Stat\t*ID\tSave Param Bits\top\tdescpriority\tdescfunc\tdescval\tdescstrpos\tdescstrneg\tdescstr2\tdgrp\tdgrpfunc\tdgrpstrpos\tdgrpstrneg\tdgrpstr2\n\
            mindamage\t21\t\t\t127\t1\t1\tMinDmg\tMinDmg\t\t\t\t\t\t\n\
            maxdamage\t22\t\t\t126\t1\t1\tMaxDmg\tMaxDmg\t\t\t\t\t\t\n\
            coldmindam\t54\t\t\t96\t1\t1\tColdMin\tColdMin\t\t\t\t\t\t\n\
            coldmaxdam\t55\t\t\t95\t1\t1\tColdMax\tColdMax\t\t\t\t\t\t\n";
        let strs: HashMap<String, String> = [
            ("MinDmg", "to Minimum Damage"),
            ("MaxDmg", "to Maximum Damage"),
            ("ColdMin", "to Minimum Cold Damage"),
            ("ColdMax", "to Maximum Cold Damage"),
            ("strModMinDamageRange", "Adds %d-%d Damage"),
            ("strModColdDamage", "Adds %d Cold Damage"),
            ("strModColdDamageRange", "Adds %d-%d Cold Damage"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let text = StatText::parse(TABLE, &strs).unwrap();
        let lines = |stats: Vec<StatValue>| {
            snapshot(Some(&text), &property_lines_with_level(Some(&text), &SkillNames::default(), &StatSource::Lists { stats, complete: true }, Some(99)))
        };
        assert_eq!(lines(vec![s(21, 0, 93), s(22, 0, 2)]), ["+93 to Minimum Damage", "+2 to Maximum Damage"]);
        assert_eq!(lines(vec![s(21, 0, 20), s(22, 0, 20)]), ["+20 to Minimum Damage", "+20 to Maximum Damage"]);
        assert_eq!(lines(vec![s(21, 0, 5), s(22, 0, 12)]), ["Adds 5-12 Damage"]);
        assert_eq!(lines(vec![s(54, 0, 600), s(55, 0, 587)]), ["+600 to Minimum Cold Damage", "+587 to Maximum Cold Damage"]);
        assert_eq!(lines(vec![s(54, 0, 50), s(55, 0, 50)]), ["Adds 50 Cold Damage"]);
        assert_eq!(lines(vec![s(54, 0, 10), s(55, 0, 25)]), ["Adds 10-25 Cold Damage"]);
    }

    #[test]
    fn matching_one_and_two_handed_physical_ranges_share_one_line() {
        const TABLE: &str = "Stat\t*ID\tSave Param Bits\top\tdescpriority\tdescfunc\tdescval\tdescstrpos\tdescstrneg\tdescstr2\tdgrp\tdgrpfunc\tdgrpstrpos\tdgrpstrneg\tdgrpstr2\n\
            mindamage\t21\t\t\t127\t1\t1\tMinDmg\tMinDmg\t\t\t\t\t\t\n\
            maxdamage\t22\t\t\t126\t1\t1\tMaxDmg\tMaxDmg\t\t\t\t\t\t\n\
            secondary_mindamage\t23\t\t\t125\t1\t1\tMinDmg\tMinDmg\t\t\t\t\t\t\n\
            secondary_maxdamage\t24\t\t\t124\t1\t1\tMaxDmg\tMaxDmg\t\t\t\t\t\t\n";
        let strs: HashMap<String, String> =
            [("MinDmg", "to Minimum Damage"), ("MaxDmg", "to Maximum Damage"), ("strModMinDamageRange", "Adds %d-%d Damage")]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
        let text = StatText::parse(TABLE, &strs).unwrap();
        let lines = |stats: Vec<StatValue>, complete| {
            property_lines_with_level(Some(&text), &SkillNames::default(), &StatSource::Lists { stats, complete }, Some(99))
        };
        let both = lines(vec![s(21, 0, 3), s(22, 0, 5), s(23, 0, 3), s(24, 0, 5)], true);
        assert_eq!(both, [StatLine::Text { ids: vec![21, 22, 23, 24], text: "Adds 3-5 Damage".into() }]);
        let differing = snapshot(Some(&text), &lines(vec![s(21, 0, 3), s(22, 0, 5), s(23, 0, 3), s(24, 0, 7)], true));
        assert_eq!(differing, ["Adds 3-5 Damage", "Adds 3-7 Damage"]);
        let only_one_hand = snapshot(Some(&text), &lines(vec![s(21, 0, 3), s(22, 0, 5)], true));
        assert_eq!(only_one_hand, ["Adds 3-5 Damage"]);
        let only_two_hand = snapshot(Some(&text), &lines(vec![s(23, 0, 3), s(24, 0, 5)], true));
        assert_eq!(only_two_hand, ["Adds 3-5 Damage"]);
        assert!(!lines(vec![s(21, 0, 3), s(22, 0, 5), s(23, 0, 3), s(24, 0, 5)], false).iter().any(|l| matches!(l, StatLine::Text { .. })));
        let non_increasing = snapshot(Some(&text), &lines(vec![s(21, 0, 20), s(22, 0, 20), s(23, 0, 20), s(24, 0, 20)], true));
        assert_eq!(
            non_increasing,
            ["+20 to Minimum Damage", "+20 to Maximum Damage", "+20 to Minimum Damage", "+20 to Maximum Damage"]
        );
        let mixed = snapshot(Some(&text), &lines(vec![s(21, 0, 3), s(22, 0, 5), s(23, 0, 93), s(24, 0, 2)], true));
        assert_eq!(mixed, ["Adds 3-5 Damage", "+93 to Minimum Damage", "+2 to Maximum Damage"]);
    }

    #[test]
    fn skill_names_load_falls_back_to_runeword_strings_and_keeps_monster_names() {
        let load = |runes: Option<&[u8]>, skilldesc: &[u8]| {
            let mut files: HashMap<&str, Vec<u8>> = HashMap::from([
                (ITEM_MODIFIERS, br#"[{"Key":"SkShared","enUS":"Modifier Name"}]"#.to_vec()),
                (SKILL_STRINGS, br#"[]"#.to_vec()),
                (SKILLS, b"*Id\tcharclass\tskilldesc\n7\t\tword_skill\n8\t\tshared_skill\n".to_vec()),
                (SKILLDESC, skilldesc.to_vec()),
                (PLAYERCLASS, b"Code\n".to_vec()),
                (CHARSTATS, b"StrAllSkills\tStrSkillTab1\tStrSkillTab2\tStrSkillTab3\tStrClassOnly\n".to_vec()),
                (monster_catalog::MONSTATS, b"Id\thcIdx\tNameStr\nzombie\t1\tZombie\n".to_vec()),
                (MONSTER_STRINGS, br#"[{"Key":"Zombie","enUS":"Zombie"}]"#.to_vec()),
            ]);
            if let Some(runes) = runes {
                files.insert(RUNE_STRINGS, runes.to_vec());
            }
            SkillNames::load(|p| files.get(p).cloned().ok_or_else(|| "missing".into())).unwrap()
        };
        let skilldesc = b"skilldesc\tstr name\nword_skill\tRunewordName\nshared_skill\tSkShared\n";
        let runes = br#"[{"Key":"RunewordName","enUS":"Rune Word"},{"Key":"SkShared","enUS":"Runes Table Name"}]"#;
        let names = load(Some(runes), skilldesc);
        assert_eq!(names.skill(7).and_then(|s| s.name.as_deref()), Some("Rune Word"));
        assert_eq!(names.skill(8).and_then(|s| s.name.as_deref()), Some("Modifier Name"));
        assert_eq!(names.monster(1), Some("Zombie"));
        let without = load(None, skilldesc);
        assert_eq!(without.skill(7).and_then(|s| s.name.as_deref()), None);
        assert_eq!(without.skill(8).and_then(|s| s.name.as_deref()), Some("Modifier Name"));
        assert_eq!(without.monster(1), Some("Zombie"));
        let malformed = load(Some(b"not json"), skilldesc);
        assert_eq!(malformed.skill(8).and_then(|s| s.name.as_deref()), Some("Modifier Name"));
        assert_eq!(malformed.monster(1), Some("Zombie"));
    }

    #[test]
    fn nonclassskill_and_singleskill_support_extended_ids_namespaced_strings_and_classic_blank_keys() {
        struct MemFiles {
            files: HashMap<&'static str, Vec<u8>>,
            namespaced: Vec<String>,
        }
        impl crate::assets::Files for MemFiles {
            fn read(&self, path: &str) -> Result<Vec<u8>, String> {
                self.files.get(path).cloned().ok_or_else(|| format!("missing {path}"))
            }
            fn namespaced_strings(&self) -> Vec<String> {
                self.namespaced.clone()
            }
        }

        let ns_path = "data/local/lng/strings/custompack/pack.json";
        let files = MemFiles {
            files: HashMap::from([
                (ITEM_MODIFIERS, br#"[{"Key":"ItemModifierNonClassSkill","enUS":"%+d to %s"},{"Key":"ItemModifierClassSkill","enUS":"%+d to %s %s"},{"Key":"SorOnly","enUS":"(Sorceress Only)"}]"#.to_vec()),
                (SKILL_STRINGS, br#"[{"Key":"SkTeleport","enUS":"Teleport"}]"#.to_vec()),
                (ns_path, br#"[{"Key":"SkillnameDarkSummon","enUS":"Dark Summoning"},{"Key":"SkillnameArcaneSurge","enUS":"Arcane Surge"}]"#.to_vec()),
                (SKILLS, b"skill\t*Id\tcharclass\tskilldesc\nTeleport\t54\tsor\tteleport\nSummon Quest\t596\t\tquest_summon\nArcane Surge\t612\tsor\tarcane_surge\n".to_vec()),
                (SKILLDESC, b"skilldesc\tstr name\nteleport\tSkTeleport\nquest_summon\tcustompack:SkillnameDarkSummon\narcane_surge\tcustompack:SkillnameArcaneSurge\n".to_vec()),
                (PLAYERCLASS, b"Player Class\tCode\nAmazon\tama\nSorceress\tsor\n".to_vec()),
                (CHARSTATS, b"class\tStrAllSkills\tStrSkillTab1\tStrSkillTab2\tStrSkillTab3\tStrClassOnly\nAmazon\t\t\t\t\t\nSorceress\t\t\t\t\tSorOnly\n".to_vec()),
            ]),
            namespaced: vec![ns_path.to_string()],
        };
        let names = SkillNames::load_from_files(&files).unwrap();
        assert_eq!(names.skill(596).and_then(|s| s.name.as_deref()), Some("Dark Summoning"));
        assert_eq!(names.skill(612).and_then(|s| s.name.as_deref()), Some("Arcane Surge"));

        let isc_with_keys = "Stat\t*ID\tSave Param Bits\top\tdescpriority\tdescfunc\tdescstrpos\tdescstrneg\tdescstr2\tdgrp\tdgrpfunc\tdgrpstrpos\tdgrpstrneg\tdgrpstr2\n\
            item_nonclassskill\t97\t11\t\t81\t28\tItemModifierNonClassSkill\tItemModifierNonClassSkill\t\t\t\t\t\t\n\
            item_singleskill\t107\t11\t\t81\t27\tItemModifierClassSkill\tItemModifierClassSkill\t\t\t\t\t\t\n";
        let mod_strings = HashMap::from([
            ("ItemModifierNonClassSkill".into(), "%+d to %s".into()),
            ("ItemModifierClassSkill".into(), "%+d to %s %s".into()),
        ]);
        let stat_text = StatText::parse(isc_with_keys, &mod_strings).unwrap();
        let src = StatSource::Lists { stats: vec![s(97, 596, 1), s(107, 612, 2)], complete: true };
        let lines = property_lines_with_level(Some(&stat_text), &names, &src, Some(99));
        let rendered: Vec<(String, Tint)> = tooltip_lines(Some(&stat_text), &lines).into_iter().map(|l| (l.text.into_owned(), l.tint)).collect();
        assert_eq!(
            rendered,
            [
                ("+1 to Dark Summoning".to_string(), Tint::Magic),
                ("+2 to Arcane Surge (Sorceress Only)".to_string(), Tint::Magic),
            ]
        );

        let isc_blank_keys = "Stat\t*ID\tSave Param Bits\top\tdescpriority\tdescfunc\tdescstrpos\tdescstrneg\tdescstr2\tdgrp\tdgrpfunc\tdgrpstrpos\tdgrpstrneg\tdgrpstr2\n\
            item_nonclassskill\t97\t11\t\t81\t28\t\t\t\t\t\t\t\t\n\
            item_singleskill\t107\t11\t\t81\t27\t\t\t\t\t\t\t\t\n";
        let classic_text = StatText::parse(isc_blank_keys, &HashMap::new()).unwrap();
        let classic_lines = property_lines_with_level(Some(&classic_text), &names, &src, Some(99));
        let classic_rendered: Vec<(String, Tint)> = tooltip_lines(Some(&classic_text), &classic_lines).into_iter().map(|l| (l.text.into_owned(), l.tint)).collect();
        assert_eq!(
            classic_rendered,
            [
                ("+1 to Dark Summoning".to_string(), Tint::Magic),
                ("+2 to Arcane Surge (Sorceress Only)".to_string(), Tint::Magic),
            ]
        );
    }

    #[test]
    fn skill_names_load_from_files_applies_d2r_prefix_overrides() {
        struct MemFiles {
            files: HashMap<&'static str, Vec<u8>>,
            namespaced: Vec<String>,
        }
        impl crate::assets::Files for MemFiles {
            fn read(&self, path: &str) -> Result<Vec<u8>, String> {
                self.files.get(path).cloned().ok_or_else(|| format!("missing {path}"))
            }
            fn namespaced_strings(&self) -> Vec<String> {
                self.namespaced.clone()
            }
        }

        let overrides = "data/local/lng/strings/custompack/overrides.json";
        let files = MemFiles {
            files: HashMap::from([
                (ITEM_MODIFIERS, br#"[{"Key":"SorOnly","enUS":"(Sorceress Only)"}]"#.to_vec()),
                (SKILL_STRINGS, br#"[{"Key":"SkTeleport","enUS":"Teleport"}]"#.to_vec()),
                (overrides, br#"[{"Key":"d2r:SkTeleport","enUS":"Blink"},{"Key":"D2R:SorOnly","enUS":"(Mage Only)"}]"#.to_vec()),
                (SKILLS, b"skill\t*Id\tcharclass\tskilldesc\nTeleport\t54\tsor\tteleport\n".to_vec()),
                (SKILLDESC, b"skilldesc\tstr name\nteleport\tSkTeleport\n".to_vec()),
                (PLAYERCLASS, b"Player Class\tCode\nSorceress\tsor\n".to_vec()),
                (CHARSTATS, b"class\tStrAllSkills\tStrSkillTab1\tStrSkillTab2\tStrSkillTab3\tStrClassOnly\nSorceress\t\t\t\t\tSorOnly\n".to_vec()),
            ]),
            namespaced: vec![overrides.to_string()],
        };
        let names = SkillNames::load_from_files(&files).unwrap();
        assert_eq!(names.skill(54).and_then(|s| s.name.as_deref()), Some("Blink"));
        assert_eq!(names.class(0).and_then(|c| c.only.as_deref()), Some("(Mage Only)"));
    }

    #[test]
    fn format_stat_line_supports_scalar_descfuncs_and_filters_invalid_rows() {
        const TABLE: &str = "Stat\t*ID\tSave Param Bits\top\top param\top base\tdescpriority\tdescfunc\tdescval\tdescstrpos\tdescstrneg\tdescstr2\tdgrp\tdgrpfunc\tdgrpstrpos\tdgrpstrneg\tdgrpstr2
df1_before\t1\t\t\t\t\t10\t1\t1\tToStr\tToStr\t\t\t\t\t\t
df1_zero\t2\t\t\t\t\t10\t1\t0\tNoVal\tNoVal\t\t\t\t\t\t
df2_after\t3\t\t\t\t\t10\t2\t2\tPctAfter\tPctAfter\t\t\t\t\t\t
df3_plain\t4\t\t\t\t\t10\t3\t2\tPlainAfter\tPlainAfter\t\t\t\t\t\t
df4_signed_pct\t5\t\t\t\t\t10\t4\t1\tSignedPct\tSignedPct\t\t\t\t\t\t
df5_plain\t6\t\t\t\t\t10\t5\t2\tFleePlain\tFleePlain\t\t\t\t\t\t
df5_fmt\t7\t\t\t\t\t10\t5\t2\tFleeFmt\tFleeFmt\t\t\t\t\t\t
df12_blind\t8\t\t\t\t\t10\t12\t2\tBlind\tBlind\t\t\t\t\t\t
df19_fmt\t9\t\t\t\t\t10\t19\t\tFcrFmt\tFcrFmt\t\t\t\t\t\t
df20_neg_pct\t10\t\t\t\t\t10\t20\t1\tPierce\tPierce\t\t\t\t\t\t
df21_neg_flat\t11\t\t\t\t\t10\t21\t1\tDefDrop\tDefDrop\t\t\t\t\t\t
df29_abs\t12\t\t\t\t\t10\t29\t\tDrPos\tDrNeg\t\t\t\t\t\t
missing_key\t13\t\t\t\t\t10\t19\t\tAbsent\tAbsent\t\t\t\t\t\t
op_scaled\t14\t\t2\t3\tlevel\t10\t19\t\tFcrFmt\tFcrFmt\t\t\t\t\t\t
op_bytime\t15\t\t6\t\t\t10\t19\t\tFcrFmt\tFcrFmt\t\t\t\t\t\t
param_classic\t16\t3\t\t\t\t10\t1\t1\tToStr\tToStr\t\t\t\t\t\t
lit_pct\t17\t\t\t\t\t10\t1\t1\tLitPct\tLitPct\t\t\t\t\t\t
dbl_pct\t18\t\t\t\t\t10\t5\t2\tDblPct\tDblPct\t\t\t\t\t\t
lit_pct_df12\t19\t\t\t\t\t10\t12\t2\tLitPct\tLitPct\t\t\t\t\t\t
blank_tmpl\t20\t\t\t\t\t10\t1\t1\tBlankTmpl\tBlankTmpl\t\t\t\t\t\t
default_descval\t21\t\t\t\t\t10\t1\t\tToStr\tToStr\t\t\t\t\t\t
non_int_spec\t22\t\t\t\t\t10\t1\t1\tNonIntSpec\tNonIntSpec\t\t\t\t\t\t
plus_u_spec\t23\t\t\t\t\t10\t1\t1\tPlusUSpec\tPlusUSpec\t\t\t\t\t\t
param_df5\t24\t3\t\t\t\t10\t5\t2\tFleePlain\tFleePlain\t\t\t\t\t\t
";
        let strs: HashMap<String, String> = [
            ("ToStr", "to Strength"),
            ("NoVal", "Cannot Be Frozen"),
            ("PctAfter", "Enhanced Chance"),
            ("PlainAfter", "Damage Reduced by"),
            ("SignedPct", "Faster Cast Rate"),
            ("FleePlain", "Hit Causes Monster to Flee"),
            ("FleeFmt", "Hit Causes Monster to Flee %d%%"),
            ("Blind", "Hit Blinds Target"),
            ("FcrFmt", "%+d%% Faster Cast Rate"),
            ("Pierce", "to Enemy Fire Resistance"),
            ("DefDrop", "to Monster Defense Per Hit"),
            ("DrPos", "Damage Reduced by %d%%"),
            ("DrNeg", "Damage Increased by %d%%"),
            ("LitPct", "Damage (10% cap)"),
            ("DblPct", "100%% Chance to Flee"),
            ("BlankTmpl", ""),
            ("NonIntSpec", "to %s"),
            ("PlusUSpec", "%+u Bonus"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let text = StatText::parse(TABLE, &strs).unwrap();

        assert_eq!(text.format_stat_line(1, 15).as_deref(), Some("+15 to Strength"));
        assert_eq!(text.format_stat_line(1, -4).as_deref(), Some("-4 to Strength"));
        assert_eq!(text.format_stat_line(2, 1).as_deref(), Some("Cannot Be Frozen"));
        assert_eq!(text.format_stat_line(3, 25).as_deref(), Some("Enhanced Chance 25%"));
        assert_eq!(text.format_stat_line(4, 12).as_deref(), Some("Damage Reduced by 12"));
        assert_eq!(text.format_stat_line(5, 20).as_deref(), Some("+20% Faster Cast Rate"));
        assert_eq!(text.format_stat_line(6, 64).as_deref(), Some("Hit Causes Monster to Flee 50%"));
        assert_eq!(text.format_stat_line(7, 64).as_deref(), Some("Hit Causes Monster to Flee 50%"));
        assert_eq!(text.format_stat_line(8, 1).as_deref(), Some("Hit Blinds Target"));
        assert_eq!(text.format_stat_line(8, 3).as_deref(), Some("Hit Blinds Target +3"));
        assert_eq!(text.format_stat_line(9, 30).as_deref(), Some("+30% Faster Cast Rate"));
        assert_eq!(text.format_stat_line(10, 15).as_deref(), Some("-15% to Enemy Fire Resistance"));
        assert_eq!(text.format_stat_line(11, 50).as_deref(), Some("-50 to Monster Defense Per Hit"));
        assert_eq!(text.format_stat_line(12, 10).as_deref(), Some("Damage Reduced by 10%"));
        assert_eq!(text.format_stat_line(12, -10).as_deref(), Some("Damage Increased by 10%"));
        assert_eq!(text.format_stat_line(17, 5).as_deref(), Some("+5 Damage (10% cap)"));
        assert_eq!(text.format_stat_line(18, 64).as_deref(), Some("100%% Chance to Flee 50%"));
        assert_eq!(text.format_stat_line(19, 2).as_deref(), Some("Damage (10% cap) +2"));
        assert_eq!(text.format_stat_line(20, 5), None);
        assert_eq!(text.format_stat_line(21, 5).as_deref(), Some("+5 to Strength"));
        assert_eq!(text.format_stat_line(22, 5), None);
        assert_eq!(text.format_stat_line(23, 5), None);
        assert_eq!(scan_printf_spec("%+%d"), PrintfSpec::Int);
        assert_eq!(text.format_stat_line(1, 0), None);
        assert_eq!(text.format_stat_line(13, 5), None);
        assert_eq!(text.format_stat_line(14, 8), None);
        assert_eq!(text.format_stat_line(15, 8), None);
        assert_eq!(text.format_stat_line(16, 5), None);
        assert_eq!(text.format_stat_line(999, 5), None);
        assert_eq!(
            snapshot(Some(&text), &stat_lines(&text, &SkillNames::default(), &[s(16, 1, 5)], true)),
            ["?param_classic[1] 5 (ParamNotWorded)"]
        );
        let df5_src = StatSource::Lists { stats: vec![s(24, 1, 64)], complete: true };
        assert_eq!(
            snapshot(Some(&text), &property_lines_with_level(Some(&text), &SkillNames::default(), &df5_src, Some(60))),
            ["?param_df5[1] 64 (ParamNotWorded)"]
        );
    }
}
