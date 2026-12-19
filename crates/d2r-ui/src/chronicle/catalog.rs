//! Installed Chronicle definitions. Discovery and reward state are supplied separately.
use super::model::{Entry, Group, Key, Kind, Tier};
use super::tooltip;
use crate::assets::Assets;
use d2r_assets::gamefiles::{self, GameFiles};
use d2r_assets::item_catalog::{
    self as items, ItemCatalog, ItemCode, ItemTable, ItemWire, QualityKind, WireRow,
};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

#[derive(Deserialize)]
struct Translation {
    id: u16,
    #[serde(rename = "Key")]
    key: String,
    #[serde(rename = "enUS")]
    text: String,
}

fn translations(files: &GameFiles, path: &str) -> Result<Vec<Translation>, String> {
    let bytes = files.read(path).map_err(|e| e.to_string())?;
    serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
        .map_err(|e| format!("{path}: {e}"))
}

/// Resolve the server's string ID directly, including localized unknown-source labels.
/// Lookups before installation is active must not poison the cache.
pub fn source_name(id: u16) -> Option<String> {
    static SOURCES: OnceLock<HashMap<u16, String>> = OnceLock::new();
    let files = gamefiles::active()?;
    SOURCES
        .get_or_init(|| {
            let mut names = HashMap::new();
            for table in [
                "monsters",
                "objects",
                "npcs",
                "levels",
                "ui",
                "item-names",
                "item-modifiers",
                "shrines",
                "skills",
            ] {
                let path = format!("data/local/lng/strings/{table}.json");
                if let Ok(rows) = translations(files, &path) {
                    for row in rows {
                        if !row.text.trim().is_empty() {
                            names.entry(row.id).or_insert(row.text);
                        }
                    }
                }
            }
            names
        })
        .get(&id)
        .cloned()
}

struct Row<'a> {
    columns: &'a HashMap<&'a str, usize>,
    cells: Vec<&'a str>,
}

impl Row<'_> {
    fn get(&self, key: &str) -> &str {
        self.columns
            .get(key)
            .and_then(|&i| self.cells.get(i))
            .copied()
            .unwrap_or("")
            .trim()
    }

    fn item_id(&self, kind: Kind, record: u32) -> Option<u16> {
        if matches!(self.get("index"), "" | "Expansion")
            || self.get("disabled") == "1"
            || self.get("disableChronicle") == "1"
            || (kind == Kind::Set && self.get("set").is_empty())
        {
            return None;
        }
        let raw = self.get("*ID");
        if raw.is_empty() {
            u16::try_from(record).ok()
        } else {
            raw.parse().ok()
        }
    }
}

fn visit(text: &str, mut f: impl FnMut(Row<'_>)) {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let columns = lines
        .next()
        .unwrap_or("")
        .split('\t')
        .map(str::trim)
        .enumerate()
        .map(|(i, k)| (k, i))
        .collect();
    for line in lines.filter(|line| !line.trim().is_empty()) {
        f(Row {
            columns: &columns,
            cells: line.split('\t').collect(),
        });
    }
}

fn visit_records(text: &str, mut f: impl FnMut(u32, Row<'_>)) {
    let mut record = 0u32;
    visit(text, |row| {
        if row.get("index") == "Expansion" {
            return;
        }
        let id = record;
        record += 1;
        f(id, row);
    });
}

fn table(files: &GameFiles, path: &str) -> Result<String, String> {
    let bytes = files.read(path).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn tier(code: &str, codes: &[String; 3]) -> Option<Tier> {
    [Tier::Normal, Tier::Exceptional, Tier::Elite]
        .into_iter()
        .zip(codes)
        .find(|(_, candidate)| code == candidate.as_str())
        .map(|(t, _)| t)
}

fn sheet(path: Option<&str>) -> String {
    path.and_then(|s| s.strip_prefix("data/hd/global/ui/"))
        .and_then(|s| s.strip_suffix(".sprite"))
        .unwrap_or_default()
        .into()
}

#[derive(Default)]
struct Categories {
    groups: HashMap<String, Group>,
    set_classes: HashMap<String, String>,
    equipment: HashMap<String, String>,
    runewords: HashMap<String, Vec<String>>,
}

impl Categories {
    fn read(files: &GameFiles) -> Result<Self, String> {
        let mut result = Self::default();
        visit(
            &table(files, "data/global/excel/itemuicategories.txt")?,
            |row| {
                let group = match row.get("ParentCategory") {
                    "armo" => Group::Armor,
                    "weap" => Group::Weapons,
                    "acce" => Group::Accessories,
                    _ => return,
                };
                result.groups.insert(row.get("Name").into(), group);
            },
        );
        visit(&table(files, "data/global/excel/sets.txt")?, |row| {
            let key = match row.get("UIClass") {
                "" => "ChronicleGeneralClass".to_owned(),
                code => format!("partychar{code}"),
            };
            result.set_classes.insert(row.get("index").into(), key);
        });
        visit(&table(files, items::ITEMTYPES)?, |row| {
            let code = row.get("Code");
            let category = row.get("UICategory");
            if !category.is_empty() {
                result.equipment.insert(code.into(), category.into());
            }
            for column in ["RunewordCategory1", "RunewordCategory2"] {
                let key = row.get(column);
                if !key.is_empty() {
                    result.runewords.entry(code.into()).or_default().push(key.into());
                }
            }
        });
        Ok(result)
    }

    fn recipe(&self, row: &Row<'_>, assets: &Assets) -> (Group, Vec<String>) {
        let mut labels = Vec::new();
        let mut group = None;
        for column in ["itype1", "itype2", "itype3", "itype4", "itype5", "itype6"] {
            let Some(keys) = self.runewords.get(row.get(column)) else { continue };
            for key in keys {
                let Some(label) = assets.strings.get(key).filter(|s| !s.is_empty()) else { continue };
                if !labels.contains(label) {
                    group.get_or_insert(match key.as_str() {
                        "r_arm" | "r_hel" | "r_off" => Group::Armor,
                        _ => Group::Weapons,
                    });
                    labels.push(label.clone());
                }
            }
        }
        (group.unwrap_or(Group::Weapons), labels)
    }
}

// Use the ordered ingredients, including repetitions. Never show a partial recipe.
fn rune_line(catalog: &ItemCatalog, row: &Row<'_>) -> Option<String> {
    let quote = catalog.rune_quote()?;
    let mut letters = String::new();
    let mut ended = false;
    for column in ["Rune1", "Rune2", "Rune3", "Rune4", "Rune5", "Rune6"] {
        let code = row.get(column);
        if code.is_empty() {
            ended = true;
            continue;
        }
        if ended {
            return None;
        }
        let rune = catalog.resolve(&ItemCode::new(code)?)?;
        letters.push_str(rune.rune_letter.as_deref().filter(|s| !s.is_empty())?);
    }
    (!letters.is_empty()).then(|| format!("{quote}{letters}{quote}"))
}

pub fn load(assets: &Assets) -> Result<Vec<Entry>, String> {
    let files = gamefiles::active().ok_or("Chronicle requires active game files")?;
    let catalog = ItemCatalog::load(files, items::DEFAULT_LANGUAGE);
    let categories = Categories::read(files)?;
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for (path, kind, quality) in [
        (items::UNIQUEITEMS, Kind::Unique, QualityKind::Unique),
        (items::SETITEMS, Kind::Set, QualityKind::Set),
    ] {
        visit_records(&table(files, path)?, |record, row| {
            let Some(id) = row.item_id(kind, record) else { return };
            let Some(item) = catalog.quality_row(quality, id) else {
                return;
            };
            let Some(base) = item.code.as_ref().and_then(|code| catalog.resolve(code)) else {
                return;
            };
            if item.index != row.get("index")
                || (kind == Kind::Unique && base.services.quest.unwrap_or(0) != 0)
            {
                return;
            }
            let (Some(name), Some(label)) = (&item.display_name, &base.display_name) else {
                return;
            };
            let key = Key {
                kind,
                id: id.into(),
            };
            if name.trim().is_empty() || label.trim().is_empty() || !seen.insert(key) {
                return;
            }
            let ui_type = categories
                .equipment
                .get(&base.type_code)
                .map_or("", String::as_str);
            let group = categories
                .groups
                .get(ui_type)
                .copied()
                .unwrap_or(match base.table {
                    ItemTable::Armor => Group::Armor,
                    ItemTable::Weapons => Group::Weapons,
                    ItemTable::Misc => Group::Accessories,
                });
            let category = if kind == Kind::Set {
                let Some(class) = categories.set_classes.get(row.get("set")) else {
                    return;
                };
                class.as_str()
            } else {
                ui_type
            };
            // Catalogue entries have no rolled inventory graphic. Use the first installed variant.
            let wire = ItemWire {
                quality: Some(quality.quality()),
                row: WireRow::Row(id),
                gfx_index: Some(0),
                ..ItemWire::default()
            };
            let icon = catalog.packet_icon(base, &wire).icon;
            entries.push(Entry {
                key,
                name: name.clone(),
                base: label.clone(),
                icon: sheet(icon.hd.path().or_else(|| base.base_icon.hd.path())),
                tier: tier(base.code.as_str(), &base.tier_codes),
                group,
                category: assets.strings.get(category).cloned().unwrap_or_default(),
                additional_categories: Vec::new(),
                tooltip: tooltip::lines(assets, kind, key.id, base.code.as_str()),
            });
        });
    }

    let names: HashMap<_, _> = translations(files, "data/local/lng/strings/item-runes.json")?
        .into_iter()
        .map(|t| (t.key, (t.id, t.text)))
        .collect();
    visit(&table(files, items::RUNES)?, |row| {
        if row.get("complete") != "1" {
            return;
        }
        let Some((id, name)) = names.get(row.get("Name")) else {
            return;
        };
        let key = Key {
            kind: Kind::Runeword,
            id: u32::from(*id),
        };
        let Some(first) = ItemCode::new(row.get("Rune1")).and_then(|code| catalog.resolve(&code))
        else {
            return;
        };
        if name.trim().is_empty() || !seen.insert(key) {
            return;
        }
        let (group, labels) = categories.recipe(&row, assets);
        let base = labels.join(", ");
        let mut labels = labels.into_iter();
        let mut tooltip = tooltip::lines(assets, key.kind, key.id, "");
        if let Some(line) = rune_line(&catalog, &row) {
            // Same position and unique tint as the inventory socket line.
            tooltip.insert(0, (line, 4));
        }
        entries.push(Entry {
            key,
            name: name.clone(),
            base,
            // No single base item or tier exists for a recipe. Show its first ingredient.
            icon: sheet(first.base_icon.hd.path()),
            group,
            category: labels.next().unwrap_or_default(),
            additional_categories: labels.collect(),
            tier: None,
            tooltip,
        });
    });
    for kind in [Kind::Unique, Kind::Set, Kind::Runeword] {
        if !entries.iter().any(|entry| entry.key.kind == kind) {
            return Err(format!(
                "Chronicle: no eligible {kind:?} records. Missing tables: {:?}",
                catalog.missing()
            ));
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::GameReader;

    #[test]
    fn record_identity_survives_headers_gaps_and_exclusions() {
        let data = "\u{feff}index\t*ID\tspawnable\tdisabled\tdisableChronicle\tset\r\n\
                    A\t0\t1\t\t\tA\r\n\
                    Expansion\t1\t1\t\t\tA\r\n\
                    B\t3\t1\t1\t\tA\r\n\
                    C\t4\t1\t\t1\tA\r\n\
                    D\t5\t\t\t\tA\r\n\
                    E\tbad\t1\t\t\tA\r\n\
                    F\t19\t1\t\t\tA\r\n";
        let ids = |kind| {
            let mut out = vec![];
            visit_records(data, |record, row| out.extend(row.item_id(kind, record)));
            out
        };
        // Nonspawnable records still count unless explicitly excluded.
        assert_eq!(ids(Kind::Unique), [0, 5, 19]);
        assert_eq!(ids(Kind::Set), [0, 5, 19]);
    }

    #[test]
    fn blank_star_id_cells_resolve_by_sequential_record_index() {
        let data = " index \t *ID \tdisabled\tdisableChronicle\tset\n\
                    Alpha\t\t\t\tSetA\n\
                    \t\t\t\t\n\
                    Heading\t\t\t\t\n\
                    Expansion\t\t\t\tSetA\n\
                    Beta\t\t\t\tSetA\n\
                    Skipped\tbad\t\t\tSetA\n\
                    Gamma\t\t\t\tSetA\n";
        let ids = |kind| {
            let mut out = vec![];
            visit_records(data, |record, row| out.extend(row.item_id(kind, record)));
            out
        };
        assert_eq!(ids(Kind::Unique), [0, 1, 2, 4]);
        assert_eq!(ids(Kind::Set), [0, 2, 4]);
    }

    #[test]
    fn tiers_use_the_base_code_and_sheets_use_relative_paths() {
        let codes = ["abc".into(), "xyz".into(), "def".into()];
        assert_eq!(tier("abc", &codes), Some(Tier::Normal));
        assert_eq!(tier("xyz", &codes), Some(Tier::Exceptional));
        assert_eq!(tier("def", &codes), Some(Tier::Elite));
        assert_eq!(tier("uvw", &codes), None);
        assert_eq!(
            sheet(Some("data/hd/global/ui/items/armor/a.sprite")),
            "items/armor/a"
        );
        assert!(sheet(None).is_empty());
    }

    #[test]
    fn installed_chronicle_names_keys_and_counts() {
        gamefiles::require();
        let assets = Assets::load(Box::new(GameReader::new().unwrap())).unwrap();
        let rows = load(&assets).unwrap();
        let mut totals = [0; 3];
        let mut keys = HashSet::new();
        for row in &rows {
            assert!(keys.insert(row.key));
            assert!(!row.category.is_empty(), "{:?}", row.key);
            totals[row.key.kind.index()] += 1;
        }
        assert_eq!(totals, [403, 135, 99]);
        for id in 420..=425 {
            assert!(keys.contains(&Key { kind: Kind::Unique, id }));
        }
        let find = |kind, id| rows.iter().find(|row| row.key == Key { kind, id }).unwrap();
        let unique = find(Kind::Unique, 0);
        assert_eq!(unique.name, "The Gnasher");
        assert_eq!(unique.category, "Axes");
        assert_eq!(unique.group, Group::Weapons);
        assert!(!unique.icon.is_empty());
        assert_eq!(find(Kind::Unique, 345).tier, Some(Tier::Elite));
        assert_eq!(find(Kind::Set, 0).category, "General");
        let word = find(Kind::Runeword, 20507);
        assert_eq!(word.name, "Ancients' Pledge");
        assert_eq!(word.tier, None);
        assert!(!word.icon.is_empty());
        assert_eq!(word.tooltip.first().unwrap().0, "'RalOrtTal'");
        let recipes: Vec<_> = rows.iter().filter(|e| e.key.kind == Kind::Runeword).collect();
        assert_eq!(recipes.iter().filter(|e| e.categories().count() > 1).count(), 15);
        for (key, expected) in [("r_arm", 23), ("r_hel", 14), ("r_off", 10), ("r_mel", 49), ("r_mis", 20)] {
            let label = assets.strings[key].as_str();
            assert_eq!(recipes.iter().filter(|e| e.categories().any(|s| s == label)).count(), expected);
        }
        let phoenix = recipes.iter().find(|e| e.name == "Phoenix").unwrap();
        assert_eq!(phoenix.tooltip.first().unwrap().0, "'VexVexLoJah'");
        assert_eq!(source_name(3060).as_deref(), Some("Diablo"));
        assert_eq!(source_name(27774).as_deref(), Some("???"));
        assert_eq!(source_name(3255).as_deref(), Some("Shrine"));
        assert_eq!(source_name(3125).as_deref(), Some("Clay Golem"));
        assert_eq!(source_name(0), None);
        assert_eq!(source_name(u16::MAX), None);
    }
}
