//! The character select hero of a realm character, decoded from the statstring's 11 component bytes.
//!
//! SOURCES (legacy code reconstruction: D2MOO 2eef3a65, MIT, D2Common `D2Inventory.cpp`, `D2Composit.cpp`,
//! `Items/Items.cpp`, D2Game `GAME/Clients.cpp`; the functions are named as there):
//! - `CLIENTS_FillCharacterPreviewInfo` fills the 11 components with 0xFF, then `INVENTORY_GetItemSaveGfxInfo`
//!   writes each equipped item's component (the same bytes as the `.d2s` header appearance at offset 136).
//! - Armor (torso body location): every armor component (torso 1, legs 2, right arm 3, left arm 4, special1 8,
//!   special2 9) gets the table index of its `armtype.txt` token (`lit`, `med`, `hvy`; indices 1, 2, 3).
//! - Head, right arm and left arm body locations (not circlets): the item's table index, in component 5 (right hand)
//!   or 6 (left hand) when it is that composit item, else its own component (helm 0, shield 7). A crossbow repeats
//!   the right hand index in the left hand (hand component assignment).
//! - The table (`INVENTORY_InitializeComponentArray`): slots 1..3 `lit`, `med`, `hvy`; then every items.txt
//!   record (weapons, armor, misc) whose first type is a weapon, a body armor, a shield, or a helm and not a circlet,
//!   by its `alternategfx` (else `code`), once per code. A new code takes the first free slot from the running end
//!   that is not reserved by the static classic table [`STATIC_TYPES`] for its kind (a weapon skips static
//!   weapon slots, an armor skips static armor slots); past 255 it takes the running end.
//! - Weapon family (`COMPOSIT_GetWeaponClassCode` for a player in a non-death mode): a Barbarian with two weapons
//!   plays `1ss`/`1js`/`1jt`/`1st` by the primary and secondary `wclass`; an Assassin with two weapons `ht2`;
//!   otherwise the right hand item, else the left hand item, plays its `2handedwclass` when the wield type is two
//!   handed (`INVENTORY_GetWieldType`: one hand item that is `2handed`, or `1or2handed` for a Barbarian; with two
//!   hand items, `2handed` unless one is a Barbarian `1or2handed` item) and its `wclass` otherwise; no hand item
//!   plays the class `baseWClass` (charstats.txt).
//!
//! EVIDENCE: a level 1 Sorceress saved by the 1.14d engine (herotool game) stores right hand 0x25 = 37, and the
//! table built here from the 1.14d tables and from the installed D2R tables puts her Short Staff (`sst`, gfx `bst`)
//! at 37. The installed D2R tables give the 1.14d table plus three D2R items (`wa1`..`wa3`) in slots that 1.14d
//! leaves empty, so 1.14d statstrings decode alike (CPU test against the 1.14d table needs the classic archives).
//!
//! HYPOTHESES: the D2R client decodes the select hero the same way (no D2R capture of a geared character yet); a
//! 0xFF armor component shows `lit` (a fresh character's parts); the Barbarian primary weapon is the right hand (the
//! left hand weapon flag is not in the statstring); an item renders the HD unit of its gfx code
//! (`data/hd/items/items.json`, under the folder of the table that holds that code).
//! UNRESOLVED: component colours (palette transforms) are not applied; the helm is decoded but not drawn (no head
//! attachment in the hero renderer yet).

use super::{HeroSpec, Pose};
use d2r_assets::source::AssetSource;
use std::collections::BTreeMap;

/// Composit components of the statstring, in order.
pub const COMPONENTS: usize = 11;
/// The armor components in the order of [`super::PART_KEYS`] (torso, legs, rarm, larm, special1, special2).
pub const ARMOR_COMPONENTS: [usize; 6] = [1, 2, 3, 4, 8, 9];
/// Head, right hand, left hand and shield components.
pub const HEAD: usize = 0;
pub const RIGHT_HAND: usize = 5;
pub const LEFT_HAND: usize = 6;
pub const SHIELD: usize = 7;

/// D2MOO `gComponentItemTypeMap` (the classic static table) as item type codes: the 1.14d itemtypes.txt record of
/// each entry's type (`none` for the first four).
pub const STATIC_TYPES: [&str; 283] = [
    "none", "none", "none", "none", "helm", "helm", "helm", "helm", "helm", "helm", "helm", "tors",
    "tors", "tors", "tors", "tors", "tors", "tors", "tors", "tors", "tors", "tors", "tors", "tors",
    "tors", "tors", "tors", "shie", "shie", "shie", "shie", "glov", "glov", "glov", "boot", "boot",
    "boot", "belt", "belt", "belt", "helm", "shie", "shie", "wand", "wand", "wand", "club", "taxe",
    "swor", "swor", "mace", "axe", "swor", "swor", "mace", "hamm", "hamm", "swor", "swor", "tpot",
    "tpot", "tpot", "tpot", "knif", "knif", "knif", "knif", "spea", "spea", "spea", "swor", "swor",
    "spea", "spea", "spea", "spea", "bow", "bow", "bow", "bow", "staf", "staf", "staf", "staf",
    "axe", "pole", "axe", "axe", "pole", "hamm", "pole", "pole", "xbow", "xbow", "taxe", "club",
    "swor", "mace", "scep", "tpot", "tpot", "tkni", "knif", "swor", "swor", "swor", "spea", "bow",
    "bow", "bow", "bow", "staf", "axe", "pole", "axe", "xbow", "xbow", "none", "tors", "tors",
    "shie", "tors", "body", "body", "belt", "belt", "glov", "glov", "boot", "boot", "swor", "axe",
    "taxe", "club", "tors", "axe", "axe", "mace", "mace", "swor", "swor", "knif", "knif", "spea",
    "spea", "spea", "pole", "pole", "knif", "spea", "scep", "scep", "staf", "staf", "mace", "axe",
    "axe", "axe", "axe", "axe", "axe", "axe", "axe", "axe", "axe", "wand", "wand", "wand",
    "wand", "mace", "scep", "scep", "scep", "mace", "mace", "mace", "mace", "mace", "mace", "mace",
    "swor", "swor", "swor", "swor", "swor", "swor", "swor", "swor", "swor", "swor", "swor", "swor",
    "swor", "swor", "knif", "knif", "knif", "knif", "tkni", "taxe", "tkni", "taxe", "spea", "spea",
    "spea", "spea", "spea", "spea", "spea", "spea", "spea", "spea", "pole", "pole", "pole", "pole",
    "pole", "pole", "staf", "staf", "staf", "staf", "staf", "bow", "bow", "bow", "bow", "bow",
    "bow", "bow", "bow", "xbow", "xbow", "xbow", "xbow", "helm", "helm", "helm", "helm", "helm",
    "helm", "helm", "tors", "tors", "tors", "tors", "tors", "tors", "tors", "tors", "tors", "tors",
    "tors", "tors", "tors", "tors", "tors", "shie", "shie", "shie", "shie", "shie", "shie", "glov",
    "glov", "glov", "glov", "glov", "boot", "boot", "boot", "boot", "boot", "belt", "belt", "belt",
    "belt", "belt", "helm", "shie", "shie", "mace", "mace",
];

/// The items.txt part a record comes from (the compiled order: weapons, armor, misc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Table {
    Weapons,
    Armor,
    Misc,
}

impl Table {
    pub const ALL: [Table; 3] = [Table::Weapons, Table::Armor, Table::Misc];
    pub fn excel(self) -> &'static str {
        match self {
            Table::Weapons => "data/global/excel/weapons.txt",
            Table::Armor => "data/global/excel/armor.txt",
            Table::Misc => "data/global/excel/misc.txt",
        }
    }
    /// The folder of the HD item units.
    pub fn dir(self) -> &'static str {
        match self {
            Table::Weapons => "weapon",
            Table::Armor => "armor",
            Table::Misc => "misc",
        }
    }
}

/// One items.txt record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemRow {
    pub table: Table,
    pub code: String,
    /// `alternategfx`, else `code`.
    pub gfx: String,
    pub type_code: String,
    pub one_or_two: bool,
    pub two_handed: bool,
    pub wclass: String,
    pub wclass2: String,
    /// armor.txt `rArm`, `lArm`, `Torso`, `Legs`, `rSPad`, `lSPad` (items.txt `nArmorComp`): the armtype.txt row
    /// (0 `lit`, 1 `med`, 2 `hvy`) of each armor part; zero for records without the columns.
    pub armor_comp: [u8; 6],
    /// Items.txt `component` (weapons.txt: 5 right hand, 6 left hand: the bows), None without it.
    pub component: Option<u8>,
}

/// itemtypes.txt `Code` -> (`Equiv1`, `Equiv2`).
#[derive(Clone, Debug, Default)]
pub struct ItemTypes {
    equiv: BTreeMap<String, [String; 2]>,
}

impl ItemTypes {
    pub fn parse(text: &str) -> Result<Self, String> {
        let (head, rows) = table(text, "itemtypes.txt")?;
        let [code, e1, e2] = cols(&head, ["code", "equiv1", "equiv2"], "itemtypes.txt")?;
        let mut equiv = BTreeMap::new();
        for r in rows {
            let c = cell(&r, code);
            if !c.is_empty() {
                equiv.insert(c.to_string(), [cell(&r, e1).to_string(), cell(&r, e2).to_string()]);
            }
        }
        Ok(Self { equiv })
    }

    /// `ITEMS_CheckType`: `t` is `target` or reaches it through the equivalence chains.
    pub fn is(&self, t: &str, target: &str) -> bool {
        let mut seen = std::collections::BTreeSet::new();
        let mut stack = vec![t];
        while let Some(c) = stack.pop() {
            if c.is_empty() || !seen.insert(c) {
                continue;
            }
            if c == target {
                return true;
            }
            if let Some([a, b]) = self.equiv.get(c) {
                stack.push(a);
                stack.push(b);
            }
        }
        false
    }
}

/// A tab table: lower-case header and the data rows.
fn table<'a>(text: &'a str, what: &str) -> Result<(Vec<String>, Vec<Vec<&'a str>>), String> {
    let mut lines = text.lines();
    let head: Vec<String> = lines.next().ok_or_else(|| format!("{what}: empty"))?.split('\t').map(|c| c.trim().to_ascii_lowercase()).collect();
    Ok((head, lines.filter(|l| !l.is_empty()).map(|l| l.split('\t').collect()).collect()))
}

fn cols<const N: usize>(head: &[String], names: [&str; N], what: &str) -> Result<[usize; N], String> {
    let mut out = [0; N];
    for (o, n) in out.iter_mut().zip(names) {
        *o = head.iter().position(|h| h == n).ok_or_else(|| format!("{what}: no {n} column"))?;
    }
    Ok(out)
}

fn cell<'a>(row: &[&'a str], i: usize) -> &'a str {
    row.get(i).map_or("", |c| c.trim())
}

/// The records of one items.txt part (rows without a code, such as the `Expansion` separator, are not records).
pub fn parse_items(t: Table, text: &str) -> Result<Vec<ItemRow>, String> {
    let what = t.excel();
    let (head, rows) = table(text, what)?;
    let [code, ty] = cols(&head, ["code", "type"], what)?;
    let opt = |n: &str| head.iter().position(|h| h == n);
    let (alt, one_two, two, wc, wc2) = (opt("alternategfx"), opt("1or2handed"), opt("2handed"), opt("wclass"), opt("2handedwclass"));
    let get = |r: &[&str], i: Option<usize>| i.map_or(String::new(), |i| cell(r, i).to_string());
    let comp = ["rarm", "larm", "torso", "legs", "rspad", "lspad"].map(|n| opt(n));
    let component = opt("component");
    Ok(rows.iter().filter(|r| !cell(r, code).is_empty()).map(|r| {
        let c = cell(r, code).to_string();
        let a = get(r, alt);
        ItemRow {
            table: t,
            gfx: if a.is_empty() { c.clone() } else { a },
            code: c,
            type_code: cell(r, ty).to_string(),
            one_or_two: get(r, one_two) == "1",
            two_handed: get(r, two) == "1",
            wclass: get(r, wc),
            wclass2: get(r, wc2),
            armor_comp: comp.map(|i| get(r, i).parse().unwrap_or(0)),
            component: get(r, component).trim().parse().ok(),
        }
    }).collect())
}

/// Treat `0x00` as empty alongside `0xFF`, and ignore
/// `"lit"|"med"|"hvy"` armor-tier tokens in head/hand/shield slots (1.14d writes `"lit"` = 1 into right hand when
/// holding a bow). `D2R_STATSTRING_DECODE_FIX=0` restores legacy behavior.
pub fn statstring_decode_fix_on() -> bool {
    std::env::var("D2R_STATSTRING_DECODE_FIX").map_or(true, |v| v.trim() != "0")
}

fn is_component_type(types: &ItemTypes, t: &str) -> bool {
    types.is(t, "weap") || types.is(t, "tors") || types.is(t, "shld") || (types.is(t, "helm") && !types.is(t, "circ"))
}

/// `INVENTORY_InitializeComponentArray`: the 255 component codes ("" for a free slot).
/// IMPORTANT: must preserve 1.14d `D2Common` `slots[..current]` dedup (NOT `txt[..255]`) so every
/// statstring component index matches `d2r-server/src/character/appearance.rs:625` verbatim!
pub fn component_table(types: &ItemTypes, rows: &[ItemRow]) -> Vec<String> {
    let mut txt = vec![String::new(); 255];
    for (i, c) in ["lit", "med", "hvy"].into_iter().enumerate() {
        txt[i + 1] = c.to_string();
    }
    let mut current = 4;
    let stat = |i: usize| STATIC_TYPES.get(i).copied().unwrap_or("none");
    for r in rows {
        let t = r.type_code.as_str();
        let needed = is_component_type(types, t);
        if !needed || txt[..current].iter().any(|c| *c == r.gfx) {
            continue;
        }
        let (weapon, armor) = (types.is(t, "weap"), types.is(t, "armo"));
        let mut i = current;
        while i < 255 && ((types.is(stat(i), "weap") && weapon) || (types.is(stat(i), "armo") && armor) || !txt[i].is_empty()) {
            i += 1;
        }
        if i >= 255 {
            i = current;
        }
        if i >= 255 {
            continue;
        }
        txt[i] = r.gfx.clone();
        if i == current {
            current += 1;
        }
    }
    txt
}

/// The installed item tables the decoder needs.
#[derive(Clone, Debug)]
pub struct Items {
    pub types: ItemTypes,
    pub rows: Vec<ItemRow>,
    pub components: Vec<String>,
    /// items.json: code -> `<dir>/<stem>`.
    pub assets: BTreeMap<String, String>,
    /// charstats.txt `class` -> `baseWClass`.
    pub base_wclass: BTreeMap<String, String>,
    /// charstats.txt `class` -> starting items (`item<n>`, `item<n>loc`) worn on the head and arms.
    pub starting: BTreeMap<String, Vec<(String, String)>>,
}

impl Items {
    pub fn from_texts(itemtypes: &str, parts: [&str; 3], charstats: &str, items_json: &[u8]) -> Result<Self, String> {
        let types = ItemTypes::parse(itemtypes)?;
        let mut rows = Vec::new();
        for (t, text) in Table::ALL.into_iter().zip(parts) {
            rows.extend(parse_items(t, text)?);
        }
        let components = component_table(&types, &rows);
        let list: Vec<BTreeMap<String, serde_json::Value>> = serde_json::from_slice(items_json).map_err(|e| format!("items.json: {e}"))?;
        let mut assets = BTreeMap::new();
        for e in list {
            for (code, v) in e {
                if let Some(a) = v["asset"].as_str() {
                    assets.entry(code).or_insert_with(|| a.to_string());
                }
            }
        }
        let (head, cs) = table(charstats, "charstats.txt")?;
        let [class, base] = cols(&head, ["class", "basewclass"], "charstats.txt")?;
        let base_wclass = cs.iter().filter(|r| !cell(r, base).is_empty()).map(|r| (cell(r, class).to_ascii_lowercase(), cell(r, base).to_string())).collect();
        let mut starting = BTreeMap::new();
        for r in cs.iter().filter(|r| !cell(r, base).is_empty()) {
            let mut worn = Vec::new();
            for n in 1..=10 {
                let (Some(i), Some(l)) = (head.iter().position(|h| *h == format!("item{n}")), head.iter().position(|h| *h == format!("item{n}loc"))) else { break };
                let (code, loc) = (cell(r, i), cell(r, l));
                if !code.is_empty() && matches!(loc, "head" | "rarm" | "larm") {
                    worn.push((code.to_string(), loc.to_string()));
                }
            }
            starting.insert(cell(r, class).to_ascii_lowercase(), worn);
        }
        Ok(Self { types, rows, components, assets, base_wclass, starting })
    }

    pub fn load(source: &mut dyn AssetSource) -> Result<Self, String> {
        let mut text = |p: &str| -> Result<String, String> {
            let b = source.read(p).map_err(|e| format!("{p}: {e}"))?;
            Ok(String::from_utf8_lossy(b.bytes()).into_owned())
        };
        let types = text("data/global/excel/itemtypes.txt")?;
        let parts = [text(Table::Weapons.excel())?, text(Table::Armor.excel())?, text(Table::Misc.excel())?];
        let charstats = text("data/global/excel/charstats.txt")?;
        let json = source.read("data/hd/items/items.json").map_err(|e| format!("data/hd/items/items.json: {e}"))?;
        Self::from_texts(&types, [&parts[0], &parts[1], &parts[2]], &charstats, json.bytes())
    }

    /// The code of a component byte (None for 0xFF, and 0x00 under `statstring_decode_fix_on`).
    pub fn component_code(&self, b: u8) -> Result<Option<&str>, String> {
        if b == 0xFF || (b == 0 && statstring_decode_fix_on()) {
            return Ok(None);
        }
        match self.components.get(usize::from(b)).map(String::as_str) {
            Some(c) if !c.is_empty() => Ok(Some(c)),
            _ => Err(format!("component index {b} names no item")),
        }
    }

    /// `INVENTORY_GetComponentArrayIndexFromItemsTxtRecord`: the first slot from 1 holding the record's
    /// `alternategfx` or `code`.
    pub fn component_index(&self, code: &str) -> Result<u8, String> {
        let row = self.row(code)?;
        (1..self.components.len()).find(|&i| self.components[i] == row.gfx || self.components[i] == row.code)
            .map(|i| i as u8).ok_or_else(|| format!("{code} has no component slot"))
    }

    /// A class's starting loadout as statstring components (`INVENTORY_GetItemSaveGfxInfo`): a weapon in the right
    /// arm in the right hand (5), in the left arm in the left hand (6), a crossbow in both; a shield in 7, a helm in
    /// 0; no body armor, so the armor parts stay 0xFF. A FIXTURE for headless batches (a fresh realm character has
    /// only 0xFF until a game saves it).
    pub fn starting_components(&self, class: &str) -> Result<[u8; COMPONENTS], String> {
        let worn = self.starting.get(&class.to_ascii_lowercase()).ok_or_else(|| format!("charstats.txt has no {class}"))?;
        self.worn_components(worn)
    }

    /// `INVENTORY_GetItemSaveGfxInfo` over worn items (`code`, body location `head`, `tors`, `rarm`, `larm`; other
    /// locations draw nothing): the head and hands as above; body armor fills the six armor parts with the armtype.txt
    /// token index of its `nArmorComp` (`COMPOSIT_GetArmorTypeFromComponent`: torso `Torso`, legs `Legs`, right arm
    /// `rArm`, left arm `lArm`, special1 `rSPad`, special2 `lSPad`). These are the bytes the game writes into the
    /// `.d2s` header on save. Item colours (the second 11 bytes) are not computed: UNRESOLVED here.
    pub fn worn_components(&self, worn: &[(String, String)]) -> Result<[u8; COMPONENTS], String> {
        let mut a = [0xFF; COMPONENTS];
        // only dual-wielding (a weapon in BOTH `rarm` and `larm`) mounts a 1H weapon in `LEFT_HAND` (6);
        // a lone weapon placed in the `larm` inventory box (with shield or empty `rarm`) mounts in `RIGHT_HAND`
        // (5) unless the item's own `component` is 6 (bows), preventing weapon-inside-shield left-hand overlap.
        let is_weap_at = |target_loc: &str| {
            worn.iter().any(|(c, l)| {
                l == target_loc
                    && self.row(c).is_ok_and(|r| self.types.is(&r.type_code, "weap"))
            })
        };
        let dual_wield = is_weap_at("rarm") && is_weap_at("larm");
        for (code, loc) in worn {
            let row = self.row(code)?;
            if loc == "tors" {
                const PART: [usize; 6] = [3, 4, 1, 2, 8, 9];
                for (k, t) in row.armor_comp.iter().enumerate() {
                    let token = ["lit", "med", "hvy"].get(usize::from(*t)).ok_or_else(|| format!("{code}: armor part {k} type {t}"))?;
                    a[PART[k]] = self.components.iter().position(|c| c == token).ok_or("no armtype slot")? as u8;
                }
                continue;
            }
            if !matches!(loc.as_str(), "head" | "rarm" | "larm") || self.types.is(&row.type_code, "circ") {
                continue;
            }
            // An item outside the component table leaves its component at 0xFF.
            let Ok(index) = self.component_index(code) else { continue };
            let t = row.type_code.as_str();
            let c = if self.types.is(t, "weap") {
                // `INVENTORY_GetCompositItem` (D2MOO, PUBLIC legacy code reconstruction): a weapon
                // outside 1hs / 1ht / ht1 is the composit item of its own items.txt `component` (a bow: 6, the left
                // hand); a one-handed weapon uses LEFT_HAND only when dual-wielding, else RIGHT_HAND.
                let own = row.component.filter(|c| matches!(c, 5 | 6)).filter(|_| !matches!(row.wclass.as_str(), "1hs" | "1ht" | "ht1"));
                match own {
                    Some(c) => usize::from(c),
                    None if loc == "larm" && dual_wield => LEFT_HAND,
                    None => RIGHT_HAND,
                }
            } else if self.types.is(t, "shld") {
                SHIELD
            } else if self.types.is(t, "helm") {
                HEAD
            } else {
                continue;
            };
            a[c] = index;
            if row.wclass == "xbw" {
                a[LEFT_HAND] = index;
            }
        }
        Ok(a)
    }

    pub fn is_component_row(&self, row: &ItemRow) -> bool {
        is_component_type(&self.types, &row.type_code)
    }

    /// The record whose own code is the gfx code.
    pub fn row(&self, code: &str) -> Result<&ItemRow, String> {
        self.rows.iter().find(|r| r.code == code).ok_or_else(|| format!("no items.txt record {code}"))
    }

    pub fn component_row(&self, gfx_code: &str) -> Result<&ItemRow, String> {
        self.rows
            .iter()
            .find(|r| r.code == gfx_code && self.is_component_row(r))
            .or_else(|| {
                self.rows
                    .iter()
                    .find(|r| r.gfx == gfx_code && self.is_component_row(r) && self.assets.contains_key(&r.code))
            })
            .or_else(|| self.rows.iter().find(|r| r.gfx == gfx_code && self.is_component_row(r)))
            .ok_or_else(|| format!("no items.txt record {gfx_code}"))
    }

    /// The HD item unit of a gfx code.
    pub fn unit_path(&self, code: &str) -> Result<String, String> {
        let row = self.row(code)?;
        let asset = self.assets.get(code).ok_or_else(|| format!("items.json has no {code}"))?;
        Ok(format!("data/hd/items/{}/{asset}.json", row.table.dir()))
    }

    pub fn component_unit_path(&self, gfx_code: &str) -> Result<String, String> {
        let row = self.component_row(gfx_code)?;
        self.unit_path(&row.code)
    }
}

/// The decoded select hero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Appearance {
    pub variants: [String; 6],
    /// The helm's HD unit (decoded, not drawn: UNRESOLVED).
    pub head: Option<String>,
    /// HD units by composit slot (5 right hand, 6 left hand, 7 shield).
    pub held: Vec<(u32, String)>,
    pub family: String,
}

/// Decode the statstring components of a `class` (playerclass / charstats class name).
pub fn decode_appearance(items: &Items, class: &str, appearance: &[u8; COMPONENTS]) -> Result<Appearance, String> {
    let mut variants: [String; 6] = Default::default();
    for (v, c) in variants.iter_mut().zip(ARMOR_COMPONENTS) {
        *v = match items.component_code(appearance[c])? {
            None => "lit".to_string(),
            Some(t @ ("lit" | "med" | "hvy")) => t.to_string(),
            Some(t) => return Err(format!("armor component {c} names {t}")),
        };
    }
    let tier = |c: &str| matches!(c, "lit" | "med" | "hvy");
    let fix = statstring_decode_fix_on();
    let head = items
        .component_code(appearance[HEAD])?
        .filter(|c| !(fix && tier(c)))
        .map(|c| items.component_unit_path(c))
        .transpose()?;
    let hand = |c: usize| -> Result<Option<&ItemRow>, String> {
        items
            .component_code(appearance[c])?
            .filter(|code| !(fix && tier(code)))
            .map(|code| items.component_row(code))
            .transpose()
    };
    let (rh, mut lh, sh) = (hand(RIGHT_HAND)?, hand(LEFT_HAND)?, hand(SHIELD)?);
    // Hand component assignment: a crossbow (`xbw`) repeats the right hand index in the left hand; two equal weapons of
    // another class are a real pair.
    if let (Some(r), Some(l)) = (rh, lh) {
        if r.code == l.code && r.wclass == "xbw" {
            lh = None;
        }
    }
    let lower = class.to_ascii_lowercase();
    let (barbarian, assassin) = (lower == "barbarian", lower == "assassin");
    let weapon = |r: &ItemRow| items.types.is(&r.type_code, "weap");
    let mut family = None;
    if let (Some(r), Some(l)) = (rh, lh) {
        if weapon(r) && weapon(l) {
            if barbarian {
                family = match (r.wclass.as_str(), l.wclass.as_str()) {
                    ("1hs", "1hs") => Some("1ss"),
                    ("1hs", "1ht") => Some("1js"),
                    ("1ht", "1ht") => Some("1jt"),
                    ("1ht", "1hs") => Some("1st"),
                    _ => None,
                };
            } else if assassin {
                family = Some("ht2");
            }
        }
    }
    let family = match (family, rh.or(lh)) {
        (Some(f), _) => f.to_string(),
        (None, None) => items.base_wclass.get(&lower).cloned().ok_or_else(|| format!("charstats.txt has no {class}"))?,
        (None, Some(p)) => {
            let hands: Vec<&ItemRow> = [rh, lh, sh].into_iter().flatten().collect();
            let one_two = |r: &ItemRow| barbarian && r.one_or_two;
            let two = if hands.len() == 1 { p.two_handed || one_two(p) } else { !hands.iter().any(|r| one_two(r)) && hands.iter().any(|r| r.two_handed) };
            let f = if two { &p.wclass2 } else { &p.wclass };
            if f.is_empty() {
                return Err(format!("{} has no weapon class", p.code));
            }
            f.clone()
        }
    };
    let mut held = Vec::new();
    for (slot, r) in [(5, rh), (6, lh), (7, sh)] {
        if let Some(r) = r {
            held.push((slot, items.unit_path(&r.code)?));
        }
    }
    Ok(Appearance { variants, head, held, family })
}

/// The select spec of a decoded hero.
pub fn spec_from_appearance(class: &str, a: &Appearance) -> HeroSpec {
    HeroSpec { class: class.to_string(), variants: a.variants.clone(), held: a.held.clone(), pose: Pose::Select { family: a.family.clone() } }
}

/// Decodes one 1.14d statstring appearance color byte (`PALETTE_GetItemPalette(bTransform, color)` + 1,
/// `d2r-server/src/character/appearance.rs:788-793, 1064-1090`) into an `(itemtransforms class 1..=8, colors.txt row 0..21)`
/// selector.
///
/// `0xFF` and `0x00` mean no color transform. Because `(8u8 << 5)` wraps to `0` mod 256 and `Transform` is always
/// `1..=8`, `raw >> 5 == 0` maps back to class `8` (e.g. Tal Rasha's Guardianship `0x13` -> `(8, 18)`).
pub fn decode_statstring_color(byte: u8) -> Option<(u32, u32)> {
    if byte == 0xFF || byte == 0x00 {
        return None;
    }
    let raw = byte.wrapping_sub(1);
    let color = u32::from(raw & 0x1F);
    if color >= crate::equip::colour::COLORS as u32 {
        return None;
    }
    let class = match raw >> 5 {
        0 => 8,
        c => u32::from(c),
    };
    (1..crate::equip::colour::CLASSES as u32)
        .contains(&class)
        .then_some((class, color))
}

/// Decodes all 11 statstring color bytes into composit-slot selectors compatible with
/// `equip::tint` (`0 = head`, `1/2/3/4/8/9 = armor parts`, `5/6/7 = hands & shield`).
pub fn decode_statstring_colors(colors: &[u8; COMPONENTS]) -> BTreeMap<u32, crate::equip::tint::Selector> {
    let mut out = BTreeMap::new();
    for (slot, &byte) in colors.iter().enumerate() {
        if let Some((class, color)) = decode_statstring_color(byte) {
            out.insert(slot as u32, (class, color, "statstring color", format!("slot{slot}")));
        }
    }
    out
}

#[cfg(test)]
#[path = "gfx_tests.rs"]
mod tests;
