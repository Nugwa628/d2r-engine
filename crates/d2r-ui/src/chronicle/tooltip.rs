//! Chronicle previews describe possible rolls, independent of any particular drop.
//! Keep the installed range color escapes in the text for the panel's run renderer.

mod set_bonus;

use super::model::{Key, Kind};
use crate::advanced_stats_panel::{format_value, strings_en};
use crate::assets::Assets;
use crate::item_stat_lines::{Arg::{Int, Str}, SkillNames, sprintf};
use std::collections::HashMap;
use std::sync::OnceLock;

type Lines = Vec<(String, u8)>;
type Previews = HashMap<Key, Lines>;
type Row<'a> = HashMap<&'a str, &'a str>;

pub(super) fn lines(assets: &Assets, kind: Kind, id: u32, _base_code: &str) -> Lines {
    // The active installation is immutable for the process. Resolve the base from the
    // same TXT row as the properties (a runeword has no single base).
    static CACHE: OnceLock<Previews> = OnceLock::new();
    CACHE.get_or_init(|| build(|path| assets.read_game_file(path)))
        .get(&Key { kind, id }).cloned().unwrap_or_default()
}

fn rows(text: &str) -> impl Iterator<Item = Row<'_>> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let header = lines.next().unwrap_or_default().split('\t').map(str::trim);
    lines.map(move |line| header.clone().zip(line.split('\t').map(str::trim))
        .filter(|(_, value)| !value.is_empty()).collect())
}

fn field<'a>(row: &Row<'a>, key: &str) -> &'a str {
    row.get(key).copied().unwrap_or_default()
}

fn quality_row_id(row: &Row<'_>, record: u32) -> Option<u32> {
    let raw = field(row, "*ID");
    if raw.is_empty() {
        u16::try_from(record).ok().map(u32::from)
    } else {
        raw.parse().ok()
    }
}

fn index<'a>(text: &'a str, key: &str) -> HashMap<&'a str, Row<'a>> {
    rows(text).filter_map(|row| Some((*row.get(key)?, row))).collect()
}

struct Tables<'a> {
    strings: HashMap<String, String>,
    names: SkillNames,
    stats: HashMap<&'a str, Row<'a>>,
    properties: HashMap<&'a str, Row<'a>>,
}

fn build(read: impl Fn(&str) -> Result<Vec<u8>, String>) -> Previews {
    let text = |path: &str| read(path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let excel = |name: &str| text(&format!("data/global/excel/{name}.txt"));
    let stats = excel("itemstatcost");
    let properties = excel("properties");
    let skills = excel("skills");
    let tables = Tables {
        strings: strings_en(&text("data/local/lng/strings/item-modifiers.json")).unwrap_or_default(),
        names: SkillNames::load(|path| {
            if path == crate::item_stat_lines::SKILLS {
                Ok(skills.as_bytes().to_vec())
            } else {
                read(path)
            }
        }).unwrap_or_default(),
        stats: index(&stats, "Stat"),
        properties: index(&properties, "code"),
    };
    let weapons = excel("weapons");
    let weapons = index(&weapons, "code");
    let bases = ["armor", "misc"].map(&excel);
    let bases: HashMap<_, _> = bases.iter().flat_map(|src| index(src, "code")).collect();
    let types = excel("itemtypes");
    let types = index(&types, "Code");
    let mut previews = Previews::new();
    for (kind, table, column) in [(Kind::Unique, "uniqueitems", "code"), (Kind::Set, "setitems", "item")] {
        let source = excel(table);
        let mut record = 0u32;
        for row in rows(&source) {
            if row.is_empty() || field(&row, "index") == "Expansion" {
                continue;
            }
            let row_record = record;
            record += 1;
            let Some(id) = quality_row_id(&row, row_record) else { continue };
            let code = field(&row, column);
            let weapon = weapons.get(code);
            let Some(base) = weapon.or_else(|| bases.get(code)) else { continue };
            let charm = types.get(field(base, "type")).is_some_and(|ty| field(ty, "Equiv1") == "char");
            previews.insert(Key { kind, id }, tables.preview(&row, Some(base), charm, weapon.is_some()));
        }
        if kind == Kind::Set {
            let names = strings_en(&text("data/local/lng/strings/item-names.json")).unwrap_or_default();
            set_bonus::append(&mut previews, &tables, &source, &excel("sets"), &names, &skills);
        }
    }

    #[derive(serde::Deserialize)]
    struct RuneName {
        #[serde(rename = "Key")]
        key: String,
        id: u32,
    }
    let json = text("data/local/lng/strings/item-runes.json");
    let ids: HashMap<_, _> = serde_json::from_str::<Vec<RuneName>>(json.trim_start_matches('\u{feff}'))
        .unwrap_or_default().into_iter().map(|r| (r.key, r.id)).collect();
    for row in rows(&excel("runes")) {
        if field(&row, "complete") == "1"
            && let Some(&id) = ids.get(field(&row, "Name"))
        {
            previews.insert(Key { kind: Kind::Runeword, id }, tables.preview(&row, None, false, false));
        }
    }
    previews
}

#[derive(Clone, Copy, Default)]
struct Roll(i64, i64);

// Static, unconditional physical damage only. A pair of roll endpoints is
// independent of the two ends of the weapon's damage interval.
#[derive(Default)]
struct WeaponDamage {
    percent: Roll,
    minimum: Roll,
    maximum: Roll,
    unresolved: bool,
}

impl WeaponDamage {
    fn include(&mut self, prop: &Row<'_>, roll: Option<Roll>) {
        let function = field(prop, "func1");
        let stat = field(prop, "stat1");
        match (function, stat) {
            ("23", _) | (_, "item_maxdamage_perlevel" | "item_maxdamage_percent_perlevel"
                | "item_maxdamage_bytime" | "item_maxdamage_percent_bytime" | "item_normaldamage") => {
                // No viewer level/time or verified special damage treatment here.
                self.unresolved = true;
            }
            ("5" | "6" | "7", _) | ("15", "mindamage") => {
                let Some(Roll(lo, hi)) = roll.filter(|r| r.0 >= 0 && r.0 <= r.1) else {
                    self.unresolved = true;
                    return;
                };
                match function {
                    "5" => self.minimum.add(lo, hi),
                    "6" => self.maximum.add(lo, hi),
                    "7" => self.percent.add(lo, hi),
                    // A paired property adds two constants, not two random rolls.
                    _ if field(prop, "func2") == "16" && field(prop, "stat2") == "maxdamage" => {
                        self.minimum.add(lo, lo);
                        self.maximum.add(hi, hi);
                    }
                    _ => self.unresolved = true,
                }
            }
            _ => {}
        }
    }

    fn endpoints(&self, base: i64, flat: Roll) -> Roll {
        // itemstatcost op 13 targets primary, secondary and throw damage.
        // Truncate each scaled base before adding its flat bonus.
        Roll(
            base * (100 + self.percent.0) / 100 + flat.0,
            base * (100 + self.percent.1) / 100 + flat.1,
        )
    }
}

impl Roll {
    fn add(&mut self, lo: i64, hi: i64) {
        self.0 += lo;
        self.1 += hi;
    }
}

impl Tables<'_> {
    fn weapon_lines(&self, base: &Row<'_>, damage: &WeaponDamage, out: &mut Lines) {
        if damage.unresolved {
            return;
        }
        let number = |key| field(base, key).parse::<u16>().ok().filter(|n| *n > 0).map(i64::from);
        let value = |roll: Roll, original: i64| -> Option<String> {
            if roll.0 != roll.1 {
                let range = self.scalar("%d", roll)?;
                // The installed range normally restores magic blue. The separator
                // and any unmodified endpoint on a summary line are white.
                return Some(range.replace("ÿc3", "ÿc0"));
            }
            Some(if roll.0 == original { original.to_string() } else { format!("ÿc3{}ÿc0", roll.0) })
        };
        for (key, min, max) in [
            ("strItemStatThrowDamageRange", "minmisdam", "maxmisdam"),
            ("ItemStats1l", "mindam", "maxdam"),
            ("ItemStats1m", "2handmindam", "2handmaxdam"),
        ] {
            let (Some(low), Some(high)) = (number(min), number(max)) else { continue };
            let left = damage.endpoints(low, damage.minimum);
            let right = damage.endpoints(high, damage.maximum);
            // Do not infer a maximum-damage correction for inverted endpoints.
            if left.0 > right.0 || left.1 > right.1 { continue; }
            let Some(template) = self.strings.get(key) else { continue };
            let (Some(a), Some(b)) = (value(left, low), value(right, high)) else { continue };
            if let Some(line) = sprintf(&template.replace("%d", "%s"), &[Str(&a), Str(&b)]) {
                out.push((line, 0));
            }
        }
    }

    fn preview(&self, row: &Row<'_>, base: Option<&Row<'_>>, charm: bool, weapon: bool) -> Lines {
        let mut damage = WeaponDamage::default();
        let mut mods = Vec::new();
        let mut enhanced = Roll::default();
        let mut flat = Roll::default();
        let mut ease = 0;
        let mut ethereal = false;
        let mut sockets: Option<Roll> = None;
        let [code, param, min, max] = if base.is_some() {
            ["prop", "par", "min", "max"]
        } else {
            ["T1Code", "T1Param", "T1Min", "T1Max"]
        };
        for slot in 1..=12 {
            let get = |key: &str| field(row, &format!("{key}{slot}"));
            let Some(prop) = self.properties.get(get(code)) else { continue };
            let function = field(prop, "func1");
            if function == "23" {
                ethereal = true;
                continue;
            }
            let stat = field(prop, "stat1");
            let parsed = get(min).parse::<i32>().ok().zip(get(max).parse::<i32>().ok())
                .map(|(lo, hi)| Roll(i64::from(lo), i64::from(hi)));
            let roll = parsed.or_else(|| match function {
                "14" | "17" => get(param).parse::<i32>().ok().map(|v| Roll(i64::from(v), i64::from(v))),
                "20" => Some(Roll(1, 1)),
                _ => None,
            });
            if function == "14" {
                if let Some(mut roll) = roll.filter(|r| r.0 > 0 && r.0 <= r.1) {
                    if let Some(max_sockets) = base
                        .and_then(|b| field(b, "gemsockets").parse::<i64>().ok())
                        .filter(|&cap| cap > 0)
                    {
                        roll.0 = roll.0.min(max_sockets);
                        roll.1 = roll.1.min(max_sockets);
                    }
                    sockets = Some(roll);
                }
                continue;
            }
            if weapon { damage.include(prop, roll); }
            let Some(roll) = roll else { continue };
            match stat {
                "item_armor_percent" => enhanced = roll,
                "armorclass" => flat = roll,
                "item_req_percent" if roll.0 == roll.1 => ease = roll.0,
                _ => {}
            }
            if let Some(line) = self.modifier(prop, get(param), roll) {
                mods.push(line);
            }
        }
        let mut out = Vec::new();
        if let Some(base) = base {
            let number = |name| i64::from(field(base, name).parse::<i32>().unwrap_or_default());
            if charm && let Some(label) = self.strings.get("Charmdes") {
                out.push((label.clone(), 0));
            }
            if weapon {
                self.weapon_lines(base, &damage, &mut out);
            }
            let max_ac = number("maxac");
            if max_ac > 0 {
                // Innate enhanced defense fixes the underlying armor roll at max + 1.
                let (low, high) = if enhanced.1 > 0 {
                    let ac = max_ac + 1;
                    (ac * (100 + enhanced.0) / 100, ac * (100 + enhanced.1) / 100)
                } else {
                    (number("minac"), max_ac)
                };
                let (low, high) = (low + flat.0, high + flat.1);
                let defense = if low == high {
                    self.strings.get("ItemStats1h").and_then(|t| sprintf(t, &[Int(low)]))
                } else {
                    self.strings.get("ItemStats1hRange").and_then(|t| sprintf(t, &[Int(low), Int(high)]))
                };
                if let Some(line) = defense { out.push((line, 0)); }
            }
            let requirement = |n: i64| n + n * ease / 100;
            let level = field(row, "lvl req").parse::<i64>().unwrap_or_default().max(number("levelreq"));
            for (key, value) in [
                ("ItemStats1f", requirement(number("reqdex"))),
                ("ItemStats1e", requirement(number("reqstr"))),
                ("ItemStats1p", level),
            ] {
                if value > 0 && let Some(line) = self.strings.get(key).and_then(|t| sprintf(t, &[Int(value)])) {
                    out.push((line, 0));
                }
            }
        }
        mods.sort_by_key(|(priority, _)| std::cmp::Reverse(*priority));
        out.extend(mods.into_iter().map(|(_, text)| (text, 3)));
        let footer = match (ethereal, sockets) {
            (true, Some(sock)) => self
                .strings
                .get("strItemModEtherealSocketed")
                .and_then(|t| self.scalar(t, sock)),
            (true, None) => self.strings.get("strethereal").cloned(),
            (false, Some(sock)) => self.strings.get("Socketable").and_then(|t| self.scalar(t, sock)),
            (false, None) => None,
        };
        if let Some(line) = footer {
            out.push((line, 3));
        }
        out
    }

    fn modifier(&self, prop: &Row<'_>, param: &str, roll: Roll) -> Option<(i32, String)> {
        let Roll(lo, hi) = roll;
        let function = field(prop, "func1");
        let stat = match function {
            "5" => "mindamage",
            "6" => "maxdamage",
            "7" => "item_mindamage_percent",
            "20" => "item_indesctructible",
            _ => field(prop, "stat1"),
        };
        let row = self.stats.get(stat)?;
        if matches!(field(row, "op"), "2" | "3" | "4" | "5" | "6" | "7") {
            return None;
        }
        let priority = field(row, "descpriority").parse().ok()?;
        let group = field(prop, "func2") == "3";
        let func = field(row, if group { "dgrpfunc" } else { "descfunc" });
        let key = match (group, lo < 0) {
            (true, true) => "dgrpstrneg",
            (true, false) => "dgrpstrpos",
            (false, true) => "descstrneg",
            (false, false) => "descstrpos",
        };
        let template = || self.strings.get(field(row, key)).map(String::as_str);
        let skill = || self.names.skill(param.parse().ok()?);
        let name = || skill()?.name.as_deref();
        let line = match (function, func) {
            ("7", _) => self.scalar(self.strings.get("strModEnhancedDamage")?, roll)?,
            ("15", _) if field(prop, "func2") == "16" => {
                let key = match stat {
                    "mindamage" => "strModMinDamageRange",
                    "firemindam" => "strModFireDamageRange",
                    "lightmindam" => "strModLightningDamageRange",
                    "magicmindam" => "strModMagicDamageRange",
                    "coldmindam" => "strModColdDamageRange",
                    _ => return None,
                };
                sprintf(self.strings.get(key)?, &[Int(lo), Int(hi)])?
            }
            // These columns encode chance/level or total charges/level, never a roll.
            ("11", "15") if hi > 0 => sprintf(template()?, &[Int(lo), Int(hi), Str(name()?)])?,
            ("19", "24") if hi > 0 && lo > 0 => {
                sprintf(template()?, &[Int(hi), Str(name()?), Int(lo), Int(lo)])?
            }
            (_, "5") => self.scalar(template()?, Roll(lo * 100 / 128, hi * 100 / 128))?,
            (_, "11") if lo == hi && lo > 0 => {
                if lo < 100 {
                    let secs = 100 / lo;
                    let tmpl = self.strings.get("ModStre9u").map(String::as_str).or_else(template)?;
                    sprintf(tmpl, &[Int(1), Int(secs)])
                        .or_else(|| format_value(tmpl, secs.try_into().ok()?))?
                } else {
                    let per_sec = lo / 100;
                    let tmpl = template()?;
                    sprintf(tmpl, &[Int(per_sec), Int(1)])
                        .or_else(|| format_value(tmpl, per_sec.try_into().ok()?))?
                }
            }
            (_, "12") if lo == hi && lo > 0 => {
                let tmpl = template()?;
                if tmpl.contains('%') {
                    format_value(tmpl, lo.try_into().ok()?)?
                } else if lo > 1 {
                    format!("{tmpl} +{lo}")
                } else {
                    tmpl.to_owned()
                }
            }
            (_, "13") => {
                let class = self.names.class(field(prop, "val1").parse().ok()?)?;
                self.scalar(class.all_skills.as_deref()?, roll)?
            }
            (_, "14") => {
                let tab = param.parse::<usize>().ok()?;
                let class = self.names.class(tab / 3)?;
                let mut text = self.scalar(class.tabs[tab % 3].as_deref()?, roll)?;
                if let Some(only) = class.only.as_deref().filter(|s| !s.is_empty() && !text.contains(*s)) {
                    text.push(' ');
                    text.push_str(only);
                }
                text
            }
            (_, "16" | "28") => self.scalar(&template()?.replacen("%s", name()?, 1), roll)?,
            (_, "27") => {
                let only = self.names.class(skill()?.class?)?.only.as_deref()?;
                self.scalar(&template()?.replacen("%s", name()?, 1).replacen("%s", only, 1), roll)?
            }
            (_, "19") => self.scalar(template()?, roll)?,
            // A penalty uses the negative description and absolute endpoints, in TXT order.
            (_, "29") => self.scalar(template()?, Roll(lo.checked_abs()?, hi.checked_abs()?))?,
            _ => return None,
        };
        Some((priority, line))
    }

    fn scalar(&self, template: &str, Roll(lo, hi): Roll) -> Option<String> {
        if lo == hi {
            return format_value(template, lo.try_into().ok()?);
        }
        let range = sprintf(self.strings.get("ChronicleModifierRange")?,
            &[Str(&lo.to_string()), Str(&hi.to_string())])?;
        // A signed positive conversion keeps its plus outside the colored range.
        for conversion in ["%+d", "%+i", "%d", "%i", "%u"] {
            if template.contains(conversion) {
                let replacement = if conversion.starts_with("%+") && lo >= 0 { "+%s" } else { "%s" };
                return sprintf(&template.replacen(conversion, replacement, 1), &[Str(&range)]);
            }
        }
        sprintf(template, &[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::{Files, GameReader};

    #[test]
    fn weapon_modes_scale_before_flat_bonuses_and_keep_rolls_separate() {
        let tables = Tables {
            strings: HashMap::from([
                ("ChronicleModifierRange".into(), "ÿcU(%s-%s)ÿc3".into()),
                ("strItemStatThrowDamageRange".into(), "T %d to %d".into()),
                ("ItemStats1l".into(), "A %d to %d".into()),
                ("ItemStats1m".into(), "B %d to %d".into()),
            ]),
            names: SkillNames::default(),
            stats: HashMap::new(),
            properties: HashMap::new(),
        };
        let base = Row::from([
            ("minmisdam", "5"), ("maxmisdam", "9"),
            ("mindam", "4"), ("maxdam", "8"),
            ("2handmindam", "7"), ("2handmaxdam", "13"),
        ]);
        let mut damage = WeaponDamage::default();
        let mut lines = Vec::new();
        tables.weapon_lines(&base, &damage, &mut lines);
        assert_eq!(lines[2], ("B 7 to 13".into(), 0));
        damage.include(&Row::from([("func1", "7")]), Some(Roll(50, 100)));
        damage.include(&Row::from([
            ("func1", "15"), ("stat1", "mindamage"), ("func2", "16"), ("stat2", "maxdamage"),
        ]), Some(Roll(2, 6)));
        lines.clear();
        tables.weapon_lines(&base, &damage, &mut lines);
        assert_eq!(lines, vec![
            ("T ÿcU(9-12)ÿc0 to ÿcU(19-24)ÿc0".to_owned(), 0),
            ("A ÿcU(8-10)ÿc0 to ÿcU(18-22)ÿc0".to_owned(), 0),
            ("B ÿcU(12-16)ÿc0 to ÿcU(25-32)ÿc0".to_owned(), 0),
        ]);
        damage.include(&Row::from([("stat1", "item_maxdamage_perlevel")]), None);
        lines.clear();
        tables.weapon_lines(&base, &damage, &mut lines);
        assert!(lines.is_empty());
    }

    #[test]
    fn scalar_keeps_signs_outside_positive_ranges_and_skips_unknown_formats() {
        let tables = Tables {
            strings: HashMap::from([("ChronicleModifierRange".into(), "<%s~%s>".into())]),
            names: SkillNames::default(),
            stats: HashMap::new(),
            properties: HashMap::new(),
        };
        let roll = Roll(2, 5);
        assert_eq!(tables.scalar("%+i%%", roll).as_deref(), Some("+<2~5>%"));
        assert_eq!(tables.scalar("%+d", Roll(-5, -2)).as_deref(), Some("<-5~-2>"));
        assert_eq!(tables.scalar("%+d", Roll(-5, -5)).as_deref(), Some("-5"));
        assert_eq!(tables.scalar("%d %d", roll), None);
        assert_eq!(tables.scalar("%s", roll), None);
    }

    #[test]
    fn installed_chronicle_ranges_and_skill_parameters() {
        let reader = GameReader::new().expect("installed game files");
        let previews = build(|p| reader.read(p));
        let check = |id, expected: &[(&str, u8)]| {
            let actual = &previews[&Key { kind: Kind::Unique, id }];
            assert_eq!(actual.iter().map(|(s, color)| (s.as_str(), *color)).collect::<Vec<_>>(), expected);
        };
        check(345, &[
            ("Defense: ÿcU(310-387)ÿc3", 0),
            ("Required Strength: 102", 0),
            ("Required Level: 83", 0),
            ("15% Chance to cast level 15 Poison Nova when struck", 3),
            ("+2 to All Skills", 3),
            ("+20% Increased Attack Speed", 3),
            ("ÿcU(8-10)ÿc3% Life stolen per hit", 3),
            ("+ÿcU(100-150)ÿc3% Enhanced Defense", 3),
            ("+ÿcU(25-30)ÿc3 to Strength", 3),
            ("+10% to Maximum Poison Resist", 3),
            ("Fire Resist -30%", 3),
            ("Poison Resist +70%", 3),
            ("Level 3 Venom (20/20 Charges)", 3),
        ]);
        check(431, &[
            ("Keep in Inventory to Gain Bonus", 0),
            ("Required Level: 75", 0),
            ("Monster Physical Immunity is Sundered", 3),
            ("Physical Damage Received Increased by ÿcU(20-10)ÿc3%", 3),
        ]);
        // A named companion, a count-based item bonus and complete set bonuses.
        let piece = |id| &previews[&Key { kind: Kind::Set, id }];
        assert!(piece(0).iter().any(|(s, color)| *color == 2 && s.contains("(+ ") && s.contains("ÿc2")));
        assert!(piece(1).iter().any(|(s, color)| *color == 2 && s.ends_with("(2/3)")));
        assert!(piece(1).iter().any(|(s, color)| *color == 4 && s.ends_with("(3/3)")));
        assert!(!piece(2).iter().any(|(_, color)| *color == 2));
        // Fixed freeze bonuses use the inventory's plain description at one
        // and a strength suffix above one. Neither is a variable roll.
        for (id, expected) in [(17, "Freezes target (4/4)"), (73, "Freezes target +2 (6/6)")] {
            assert!(piece(id).iter().any(|(line, _)| line == expected), "set piece {id} missing {expected}");
        }
        for kind in [Kind::Set, Kind::Runeword] {
            assert!(previews.iter().any(|(key, lines)| key.kind == kind && lines.iter().any(|(_, color)| *color == 3)));
        }
        let has_line = |id, expected: &str| {
            previews[&Key { kind: Kind::Unique, id }]
                .iter()
                .any(|(line, color)| *color == 3 && line == expected)
        };
        assert!(has_line(253, "Indestructible"), "Stormshield");
        assert!(has_line(217, "Repairs 1 durability in 5 seconds"), "Skullder's Ire");
        assert!(has_line(281, "Replenishes quantity"), "Titan's Revenge");
        assert!(has_line(13, "Hit Causes Monster to Flee +50%"), "Ume's Lament");
        assert!(has_line(87, "Freezes target"), "Iceblink");
        assert!(has_line(198, "Freezes target +3"), "Buriza-Do Kyanon");
        assert!(has_line(1, "Hit Blinds Target"), "Deathspade");
        assert!(has_line(3, "Hit Blinds Target +2"), "Mindrend");
        assert!(has_line(157, "Socketed (2)"), "Blade of Ali Baba");
        assert!(has_line(371, "Socketed (ÿcU(1-2)ÿc3)"), "Heaven's Light");
        assert!(has_line(298, "Socketed (ÿcU(1-3)ÿc3)"), "Tomb Reaver");
        assert!(has_line(324, "Ethereal (Cannot be Repaired)"), "Ethereal Edge");
    }
}
