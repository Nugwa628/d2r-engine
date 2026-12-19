//! Conditional descriptions for catalog previews. Never fold these into the
//! item's base stats or infer equipped pieces from Chronicle discoveries.

use super::{HashMap, Key, Kind, Lines, Previews, Roll, Row, Tables, field, index, quality_row_id, rows};

const PIECE: u8 = 2;
const SET: u8 = 4;

pub(super) fn append(
    previews: &mut Previews,
    tables: &Tables<'_>,
    setitems: &str,
    sets: &str,
    names: &HashMap<String, String>,
    skills: &str,
) {
    // Preserve file order inside each set, including pieces omitted by catalog
    // filters. The companion slots use this order with the current piece removed.
    let mut groups: HashMap<_, Vec<(Option<u32>, Row<'_>)>> = HashMap::new();
    let mut record = 0u32;
    for row in rows(setitems) {
        if row.is_empty() || field(&row, "index") == "Expansion" {
            continue;
        }
        let id = quality_row_id(&row, record);
        record += 1;
        if let Some(&set) = row.get("set") {
            groups.entry(set).or_default().push((id, row));
        }
    }
    let definitions = index(sets, "index");
    let skill_ids: HashMap<_, _> = rows(skills)
        .filter_map(|row| Some((*row.get("skill")?, *row.get("*Id")?)))
        .collect();
    let bonuses = Bonuses { tables, skill_ids };
    for (set, members) in groups {
        let total = members.len();
        if !(2..=6).contains(&total) { continue; }
        let Some(definition) = definitions.get(set) else { continue };
        let mut shared = Lines::new();
        if let Some(name) = names.get(field(definition, "name")).filter(|s| !s.is_empty()) {
            for count in 2..=total.min(5) {
                for side in ['a', 'b'] {
                    let slot = format!("{count}{side}");
                    if let Some(text) = bonuses.line(definition, "P", &slot, SET) {
                        shared.push((format!("{text} ({count}/{total})"), SET));
                    }
                }
            }
            for slot in 1..=8 {
                if let Some(text) = bonuses.line(definition, "F", &slot.to_string(), SET) {
                    shared.push((format!("{text} ({total}/{total})"), SET));
                }
            }
            if !shared.is_empty() {
                shared.insert(0, (name.clone(), SET));
            }
        }

        for (own, (id, piece)) in members.iter().enumerate() {
            let Some(id) = *id else { continue };
            let Some(lines) = previews.get_mut(&Key { kind: Kind::Set, id }) else { continue };
            // Same indexing as the client's resistance_items::set_list_active.
            // A sparse list retains its original slot, even if prior slots are blank.
            for list in 0..total - 1 {
                let condition = match field(piece, "add func") {
                    "1" => {
                        let other = if list < own { list } else { list + 1 };
                        let key = field(&members[other].1, "index");
                        let Some(name) = names.get(key).filter(|s| !s.is_empty()) else { continue };
                        format!("+ {name}")
                    }
                    "2" => format!("{}/{total}", list + 2),
                    _ => break,
                };
                for side in ['a', 'b'] {
                    let slot = format!("{}{side}", list + 1);
                    if let Some(text) = bonuses.line(piece, "a", &slot, PIECE) {
                        lines.push((format!("{text} ({condition})"), PIECE));
                    }
                }
            }
            lines.extend_from_slice(&shared);
        }
    }
}

struct Bonuses<'a> {
    tables: &'a Tables<'a>,
    skill_ids: HashMap<&'a str, &'a str>,
}

impl Bonuses<'_> {
    fn line(&self, row: &Row<'_>, prefix: &str, slot: &str, tint: u8) -> Option<String> {
        let [code, param, min, max] = if prefix == "a" {
            ["prop", "par", "min", "max"]
        } else {
            ["Code", "Param", "Min", "Max"]
        };
        let get = |column| field(row, &format!("{prefix}{column}{slot}"));
        let prop = self.tables.properties.get(get(code))?;
        // Never show poison rates as raw damage or expose internal state values.
        if matches!(field(prop, "stat1"), "poisonmindam" | "poisonmaxdam" | "poisonlength" | "state") {
            return None;
        }
        let lo = get(min).parse::<i32>().ok()?;
        let hi = get(max).parse::<i32>().ok()?;
        // Fixed freeze bonuses follow the inventory's descfunc 12 convention.
        // Leave variable rolls unresolved until their range format is known.
        if field(prop, "stat1") == "item_freeze" {
            let stat = self.tables.stats.get("item_freeze")?;
            if field(stat, "descfunc") != "12" || lo != hi || lo <= 0 {
                return None;
            }
            let text = self.tables.strings.get(field(stat, "descstrpos")).filter(|s| !s.is_empty())?;
            return if text.contains('%') {
                super::format_value(text, lo)
            } else if lo > 1 {
                Some(format!("{text} +{lo}"))
            } else {
                Some(text.clone())
            };
        }
        let mut arg = get(param);
        if matches!(field(prop, "func1"), "11" | "19" | "22") && arg.parse::<u16>().is_err() {
            arg = self.skill_ids.get(arg)?;
        }
        let (_, text) = self.tables.modifier(prop, arg, Roll(lo.into(), hi.into()))?;
        // ChronicleModifierRange restores magic blue on ordinary property lines.
        Some(text.replace("ÿc3", &format!("ÿc{tint}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item_stat_lines::SkillNames;

    #[test]
    fn separate_companion_count_and_complete_bonuses() {
        let tables = Tables {
            names: SkillNames::default(),
            strings: HashMap::from([
                ("Bonus".into(), "+%d".into()),
                ("ChronicleModifierRange".into(), "ÿcU(%s-%s)ÿc3".into()),
            ]),
            stats: index("Stat\tdescpriority\tdescfunc\tdescstrpos\nx\t4\t19\tBonus", "Stat"),
            properties: index("code\tfunc1\tstat1\np\t1\tx", "code"),
        };
        let items = "index\t*ID\tset\tadd func\taprop1a\tamin1a\tamax1a\taprop2b\tamin2b\tamax2b\n\
                     A\t4\tS\t2\t\t\t\tp\t5\t5\n\
                     B\t8\tS\t1\tp\t6\t7\tp\t8\t8\n\
                     C\t9\tS\t\tp\t9\t9";
        let sets = "index\tname\tPCode2b\tPMin2b\tPMax2b\tFCode1\tFMin1\tFMax1\n\
                    S\tGroup\tp\t10\t10\tp\t11\t11";
        let names = HashMap::from([
            ("Group".into(), "Collection".into()),
            ("A".into(), "First".into()),
            ("C".into(), "Third".into()),
        ]);
        let key = |id| Key { kind: Kind::Set, id };
        let mut previews = Previews::from([
            (key(4), vec![("Base".into(), 3)]),
            (key(8), vec![]),
            (key(9), vec![]),
        ]);
        append(&mut previews, &tables, items, sets, &names, "");
        let shared = vec![
            ("Collection".to_string(), SET),
            ("+10 (2/3)".to_string(), SET),
            ("+11 (3/3)".to_string(), SET),
        ];
        assert_eq!(previews[&key(9)], shared);
        assert_eq!(previews[&key(4)][0], ("Base".to_string(), 3));
        assert_eq!(previews[&key(4)][1], ("+5 (3/3)".to_string(), PIECE));
        assert_eq!(previews[&key(8)][0], ("+ÿcU(6-7)ÿc2 (+ First)".to_string(), PIECE));
        assert_eq!(previews[&key(8)][1], ("+8 (+ Third)".to_string(), PIECE));
        assert_eq!(&previews[&key(8)][2..], shared.as_slice());

        let mut missing = Previews::from([(key(8), vec![])]);
        append(&mut missing, &tables, items, sets, &HashMap::new(), "");
        assert!(missing[&key(8)].is_empty());

        let blank_id_items = "index\t*ID\tset\tadd func\taprop1a\tamin1a\tamax1a\n\
                              First\t\tS\t2\tp\t3\t3\n\
                              Heading\t\t\t\t\t\t\n\
                              Expansion\t\tS\t\t\t\t\n\
                              Second\t\tS\t\t\t\t";
        let mut blank_previews = Previews::from([(key(0), vec![]), (key(2), vec![])]);
        append(&mut blank_previews, &tables, blank_id_items, sets, &names, "");
        assert_eq!(blank_previews[&key(0)][0], ("+3 (2/2)".to_string(), PIECE));
        assert_eq!(blank_previews[&key(2)][0], ("Collection".to_string(), SET));
    }
}
