//! UI1 monster catalog: packet monster class id -> installed monstats row, localized display name and the
//! drawable HD token and entity file. Root binds it to the live client (d2gs.rs); this module reads tables
//! and checks storage paths only. It renders nothing and opens no network connection.
//!
//! SOURCE (installed tables, read by column name so the column order does not matter):
//! - `data/global/excel/monstats.txt`: `Id`, `*hcIdx` (older tables: `hcIdx`, the d2r-audio boss rule),
//!   `BaseId`, `NextInClass`, `NameStr`, `MonStatsEx`, `Code`, `enabled`.
//!   The class id is the `*hcIdx` cell, NOT the file row: the installed table has an `Expansion` separator row
//!   with an empty `*hcIdx`, so every row after it sits one line below its class id (installed build: 752 data
//!   lines, 751 classes 0..=750 with no gap or duplicate; 410 rows before the separator, 341 after it). A row
//!   with an empty or non-numeric `*hcIdx` has no class id and is skipped.
//! - `data/global/excel/monstats2.txt`: `Id`; the row is the one named by `MonStatsEx`, else by `Id`.
//! - `data/hd/character/monsters.json`: an object `{ "<monstats Id>": "<HD token>" }`, keyed by the row `Id`
//!   (lower case, as d2r-bestiary `tables.rs` loads it). The token is looked up by `Id`, never by `BaseId`:
//!   several ids share one token (`skeleton1`..`skeleton8` -> `skeleton1`, `fallen5` -> `fallen1`,
//!   `cr_archer6` -> `cr_archer1`), and a row can have its own token although its `BaseId` differs
//!   (`cowking` -> `cowking`, BaseId `hellbovine`). Installed build: 723 keys, all lower case; 720 match a
//!   monstats row, and 449 of those rows use a token other than their own `Id`. Every one of those 449 tokens
//!   is the row's `BaseId`. The 3 keys without a row are `colossalstatue1..3`, and `colossalstatue1` has no
//!   entity file. The catalog never reaches these keys.
//! - Entity file: `data/hd/character/enemy/<token>.json`, else `data/hd/character/npc/<token>.json`, the
//!   d2r-es viewer bestiary_view `source_parts_for` fallback. Kept only when the storage index holds it.
//!   Installed build: of 271 tokens with a row, 214 are enemy files and 57 npc-only, with none in both folders,
//!   so the order of the two folders decides nothing there. All 720 rows with a token have an entity.
//! - Names: `data/local/lng/strings/*.json`, arrays of `{ "Key", "<language>" }`; mod files from
//!   [`crate::item_catalog::namespaced_string_files`] are searched first; the first entry of a key in a
//!   file wins (d2r-bestiary `Strings`). The `NameStr` key is looked up in [`STRING_FILES`] order. The first
//!   three files are the Bestiary order (`monsters`, `npcs`, then `skills`: `catalog.rs` `monster_name`).
//!   The rest extend it because the installed build keeps some monster names elsewhere (`Ancient Statue 1` ->
//!   "Talic the Defender" and `Baal Tentacle` -> "Festering Appendages" in item-names; `Dummy` / `dummy` /
//!   `unused` -> "an evil force" in ui).
//!   HYPOTHESIS: the client looks keys up in one key space over all string files. On the installed build none
//!   of the 461 distinct monstats `NameStr` keys has two different values in these eight files, so the file
//!   order changes no installed monster name. Across all 20 installed string files, only `chinese-overlay.json`
//!   gives other values, for 19 keys (`Skeleton` -> "Undead", `Zombie` -> "Rotten One", `BloodGolem` ->
//!   "Dark Golem"). That file is not searched. HYPOTHESIS: it is a regional overlay that the catalog does not
//!   apply.
//!
//! UNRESOLVED, kept as such, never guessed:
//! - Names whose key is in no string file (installed: 10 keys and 18 classes; `a trap`, `Turret`, `Bunny`,
//!   `POW`, `Prison Door`, `Injured Barbarian 1..3`, `Worldstone Effect`, `compellingorb`): `name` is `None`
//!   and `name_key` is kept. None of these keys is in any of the 20 installed string files, in any letter case.
//! - Rows without a monsters.json key (installed: 31, none enabled; `chaoshorde1..4`, `darkguard1..5`,
//!   `bloodmage1..5`, `firebeast`, `iceglobe`, `lightningbeast`, `poisonorb`, `familiar`, `evilhole2..5`,
//!   `suckernest1..4`, `spiritmummy`, `wolfrider1..3`): `hd_token` is `None`, and [`MonsterCatalog::entity`]
//!   answers [`Unresolved::NoHdToken`]. No entity file is named after any of them either. `evilhole2..5` have a
//!   `BaseId` (`evilhole1`) that has a token. Every installed alias token equals its row's `BaseId`, but the
//!   catalog does not fall back to `BaseId`, because no installed table maps these ids (UNRESOLVED).
//! - Champion names, generated unique names and descriptor lines are built per unit by [`titles`] (see "Instance
//!   titles" below).
//! - Which packet field carries the class id is root's binding (d2gs.rs).
//!
//! Instance titles (bestiaryreuse audit, installed build):
//! - SOURCE `data/global/excel/superuniques.txt`: `Superunique`, `Name`, `Class`, `hcIdx`. The superunique id the
//!   server sends (d2-proto `d2_gs::monsters::UniqueInfo::superunique_id`, "superuniques.txt row (`hcIdx`)") is the `hcIdx`
//!   cell, not the file row: like monstats, an `Expansion` separator line has an empty `hcIdx` (installed: 67 data
//!   lines, 66 ids 0..=65 with no gap or duplicate, the separator at line 42). [`MonsterCatalog::superunique`]
//!   resolves an id to its row and localized `Name`, looked up like `NameStr` in [`STRING_FILES`] order
//!   (installed: 65 names in monsters.json and `Nihlathak` in npcs.json; every `Class` is a monstats `Id`).
//!   A superunique's hover title is its exact encounter row's
//!   `Name`, even when the base model is shared. The `Name` key is not the shown text: `Leatherarm` ->
//!   "Creeping Feature", `Web Mage the Burning` -> "Sszark the Burning", `Siege Boss` -> "Shenk the Overseer",
//!   `Baal Subject 5` -> "Lister the Tormentor"; deDE `Rakanishu` -> "Rakanischu". `chinese-overlay.json` has
//!   another value for `Sharp Tooth Sayer` and is not searched (the HYPOTHESIS above).
//! - The corpse title format (`MonsterCorpseNameFormat`, installed enUS "%s Corpse") is already read by
//!   d2r-ui `monster_target::TargetStrings`; it is not duplicated here.
//! - [`titles`] (bestiaryreuse title3..title5 probes; SOURCE Redivivus 1.14d client `DefineSuperMonster` /
//!   `MONSTER_BuildUniqueName`, D2MOO `D2Seed.h`): [`MonsterCatalog::instance_text`] builds a unit's name and its
//!   descriptor line from the unique flags, the modifier list and the 16-bit `name_seed`: the champion name
//!   (`strChampionFormatXp`), Blood Raven's and the boss classes' fixed names, the generated name from
//!   `uniqueprefix.txt` (53 rows), `uniquesuffix.txt` (69) and `uniqueappellation.txt` (25), and the
//!   "[Demon|Undead] <modifier words>" / "[type ]Minion" line. A minion keeps its class name. HYPOTHESIS: D2R builds
//!   them like the 1.14d client; UNRESOLVED: other languages' grammar markup (see [`titles`]).
//!
//! `0xAC` assignment widths (d2-proto `d2_gs::monsters::AssignTables`; bestiaryreuse assign1/assign2 probes):
//! - SOURCE D2MOO 2eef3a65 `Monsters.cpp` `D2COMMON_11068_GetCompInfo`: the component width input is the class's
//!   monstats2 `nComponentChoiceCounts[component]`, the record found through monstats `MonStatsEx` only
//!   (`UNITS_GetMonStats2TxtRecordFromMonsterId`; no `Id` fallback, unlike [`MonsterEntry::monstats2_row`]).
//!   `MonsterTbls.cpp` `DATATBLS_MonStats2CompositLinker` fills it from the 16 columns [`COMPONENT_COLUMNS`]:
//!   skip one leading `"`, cut at the next `"`, count comma-separated codes, stop at an empty code or one longer
//!   than 4 bytes, at most 12. A missing column counts 0. [`MonsterEntry::component_choices`] holds the 16 counts.
//!   Installed: every one of the 751 classes has a `MonStatsEx` that names a monstats2 row; counts span 0..=12,
//!   no code is longer than 4 bytes or cut by the cap, and one cell ends with a comma (`act2male` `S1v`, 9 codes).
//!   Examples: `skeleton1` [7, 3, 3, 3, 3, 10, 0, 5, 12, 12, 0 ...], `cowking` through `hellbovine`
//!   [0, 1, 0, 0, 0, 3, 0 ...].
//! - SOURCE D2MOO `SCmd.cpp` monster assignment writer: a stat is sent only when ItemStatCost `send other` is set
//!   and `send bits` is non-zero, as (stat: 9, param: `send param bits` when non-zero, value: `send bits`);
//!   `ItemsTbls.cpp` `DATATBLS_LoadItemStatCostTxt` binds the stat id to the row (`stat` NAMETOINDEX).
//!   [`MonsterCatalog::assign_stat_bits`] keys by data line, not by the `*ID` comment column: the installed
//!   `*ID` repeats 213 on line 212 and never says 212. Installed: 14 sendable stats (strength and dexterity 11
//!   bits, velocitypercent / attackrate / other_animrate 10, the five item_faster* rates 9, state 8 + 1,
//!   alignment 2, fade 7, armor_override_percent 8).
//! - HYPOTHESIS: the legacy server's tables give the same counts and bits as the installed build.
//!
//! Model part selection ([`parts`], bestiaryreuse parts1 probe): [`MonsterEntry::component_codes`] keeps the
//! linker's codes themselves, and [`MonsterCatalog::part_selection`] turns a unit's sent choices into the HD
//! part variants (D2MOO `D2Common_11069`, with its Act II tables).

pub mod parts;
pub mod titles;

use std::collections::{HashMap, HashSet};

pub const MONSTATS: &str = "data/global/excel/monstats.txt";
pub const MONSTATS2: &str = "data/global/excel/monstats2.txt";
pub const HD_MONSTERS: &str = "data/hd/character/monsters.json";
pub const ENEMY_DIR: &str = "data/hd/character/enemy";
pub const NPC_DIR: &str = "data/hd/character/npc";
pub const SUPERUNIQUES: &str = "data/global/excel/superuniques.txt";
pub const ITEM_STAT_COST: &str = "data/global/excel/itemstatcost.txt";
/// monstats2 component columns in component order (D2MOO `DATATBLS_LoadMonStats2Txt`, offsets 0..16).
pub const COMPONENT_COLUMNS: [&str; 16] =
    ["HDv", "TRv", "LGv", "Rav", "Lav", "RHv", "LHv", "SHv", "S1v", "S2v", "S3v", "S4v", "S5v", "S6v", "S7v", "S8v"];
/// String files searched in this order for a `NameStr` key (see the module notes). Missing files are skipped
/// and listed in [`MonsterCatalog::missing`].
pub const STRING_FILES: [&str; 8] = [
    "data/local/lng/strings/monsters.json",
    "data/local/lng/strings/npcs.json",
    "data/local/lng/strings/skills.json",
    "data/local/lng/strings/item-names.json",
    "data/local/lng/strings/ui.json",
    "data/local/lng/strings/levels.json",
    "data/local/lng/strings/mercenaries.json",
    "data/local/lng/strings/quests.json",
];
pub const DEFAULT_LANGUAGE: &str = "enUS";

/// Monster class id as the packets carry it: the monstats `*hcIdx` value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MonsterClassId(pub u32);

/// HD entity folder a token's entity file was found in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityFolder {
    Enemy,
    Npc,
}

impl EntityFolder {
    pub fn dir(self) -> &'static str {
        match self {
            EntityFolder::Enemy => ENEMY_DIR,
            EntityFolder::Npc => NPC_DIR,
        }
    }
}

/// Drawable HD entity of a token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entity {
    pub folder: EntityFolder,
    /// Storage path, `data/hd/character/<enemy|npc>/<token>.json`.
    pub path: String,
}

/// Why a lookup has no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unresolved {
    /// No monstats row carries this class id.
    NoSuchClass(MonsterClassId),
    /// The row's `Id` has no monsters.json key.
    NoHdToken { class: MonsterClassId, id: String },
    /// The token has neither an enemy nor an npc entity in the storage index (both candidates kept).
    NoEntity { class: MonsterClassId, token: String, tried: [String; 2] },
}

impl std::fmt::Display for Unresolved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unresolved::NoSuchClass(c) => write!(f, "UNRESOLVED: no monstats row has class id {}", c.0),
            Unresolved::NoHdToken { class, id } => write!(f, "UNRESOLVED: monster class {} ({id}) has no {HD_MONSTERS} key", class.0),
            Unresolved::NoEntity { class, token, tried } => {
                write!(f, "UNRESOLVED: monster class {} token {token}: neither {} nor {} is in the storage", class.0, tried[0], tried[1])
            }
        }
    }
}

/// One monster class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonsterEntry {
    pub class: MonsterClassId,
    /// monstats.txt data line (0 = first line after the header). Differs from the class id after the
    /// separator row.
    pub row: usize,
    pub id: String,
    pub base_id: String,
    pub next_in_class: String,
    /// The `MonStatsEx` cell (empty when the table leaves it empty).
    pub monstats_ex: String,
    /// monstats2.txt data line selected by `MonStatsEx`, else `Id`; `None` when neither names a row.
    pub monstats2_row: Option<usize>,
    /// monstats2 component choice counts of the `MonStatsEx` row (module notes, `0xAC` widths); `None` when
    /// `MonStatsEx` is empty or names no row.
    pub component_choices: Option<[u8; 16]>,
    /// The codes those counts count, per component (same row and linker rule; `nil` kept). `None` as above.
    pub component_codes: Option<[Vec<String>; 16]>,
    /// Classic sprite token (`Code`, for example `SK`).
    pub code: String,
    pub enabled: bool,
    /// Installed MonStats `killable` flag.
    pub killable: bool,
    /// Installed MonStats2 `isSel` without `noSel`.
    pub selectable: bool,
    /// Installed MonStats NPC flag.
    pub npc: bool,
    /// Installed MonStats `interact` flag (the classic automap marks such
    /// units with the NPC cross and name: redivivus `UI/Automap.cpp` `AUTOMAP_GetUnitColor`, legacy code
    /// reconstruction).
    pub interact: bool,
    pub name_key: String,
    /// Localized class name; `None` when no string file holds `name_key` (UNRESOLVED).
    pub name: Option<String>,
    /// String file the name came from: one of [`STRING_FILES`], or a namespaced mod file.
    pub name_file: Option<String>,
    /// HD token from monsters.json (lower case); `None` when the row has no key (UNRESOLVED).
    pub hd_token: Option<String>,
    /// Monstats `Velocity` (the base walk speed, D2Common `UNITS_GetBaseVelocity`); `None` when
    /// the cell is empty or not a number.
    pub velocity: Option<i32>,
    /// Monstats2 `SizeX` of the `MonStatsEx` row (D2Common `UNITS_GetUnitSizeX` reads
    /// `UNITS_GetMonStats2TxtRecordFromMonsterId`, no `Id` fallback); `None` when there is no such row or number.
    pub size_x: Option<i32>,
    /// Monstats2 `mWL` of the `MonStatsEx` row (the class has a walk mode; D2Common
    /// `GetSomeMonsterStatFlag(class, 2)` reads mode bit 2 of that row). False when there is no such row.
    pub walk_mode: bool,
    /// The unit's collision pattern is the pet pattern: monstats (`npc` or `inTown`) and not
    /// `interact` (SOURCE: redivivus `D2Common/Path/Path.cpp` `GetInteractSize`, legacy code reconstruction). Such a
    /// unit marks its sub-tile with the pet bit 0x2000, which no player path reads; every other monster marks the
    /// unit presence bit 0x1000 of the player's walk mask 0x1c09.
    pub pet_pattern: bool,
    /// The class takes the pet presence (no `COLLIDE_UNIT_RELATED` cell): D2Common `GetInteractSize` turns
    /// a small / big unit presence into the pet one when `MONSTER_CanBeInTown` (monstats `npc` or `inTown`) holds and
    /// the class lacks `interact` (redivivus `D2Common/Path/Path.cpp`, legacy code reconstruction). The unit flag
    /// branch of `MONSTER_CanBeInTown` is not read (UNRESOLVED).
    pub pet_presence: bool,
    /// Monstats2 `SpawnUniqueMod == "hidedead"` (umod 37, e.g.
    /// `dopplezon`, `valkyrie`, `shadowwarrior`, `shadowmaster`, `hydra1..3`, Druid summons, `bonewall`).
    pub hidedead: bool,
    /// Installed monstats `primeevil` flag (Act Bosses, Diablo Clone, Baal Clone, Ubers, Colossal Ancients).
    pub prime_evil: bool,
    /// Installed `monstats.txt` base resistances per difficulty (`[Normal, Nightmare, Hell]`)
    /// in `[Fire, Cold, Lightning, Poison, Physical, Magic]` order matching `ui.json` `strScaryMonDesc1..=6`.
    pub resists: [[i16; 6]; 3],
}

/// Compute 6-bit monster immunity mask (bit 0 Fire, 1 Cold, 2 Lightning, 3 Poison,
/// 4 Physical, 5 Magic) from difficulty base resistances plus unique modifiers (`umods`, D2MOO `MonsterUnique.cpp`).
/// Enforces the classic 2-immunity cap for modifier-added immunities (base immunities already >= 100 are preserved).
/// This presentation estimate excludes live resistance changes and cannot establish a post-Sunder immunity.
pub fn monster_immunities_mask(base: [i16; 6], umods: &[u8]) -> u8 {
    let mut r = base;
    let count_imm = |arr: &[i16; 6]| arr.iter().filter(|&&v| v >= 100).count();
    let mut add_res = |idx: usize, bonus: i16| {
        if bonus == 0 || r[idx] >= 100 {
            return;
        }
        let next = r[idx].saturating_add(bonus);
        if next >= 100 && count_imm(&r) >= 2 {
            // Classic D2/D2R cap: unique modifiers never push a monster past 2 immunities.
            r[idx] = 99;
        } else {
            r[idx] = next;
        }
    };
    for &m in umods.iter().take(9) {
        match m {
            9 => add_res(0, 75), // Fire Enchanted
            18 => add_res(1, 75), // Cold Enchanted
            17 => add_res(2, 75), // Lightning Enchanted
            28 => add_res(4, 50), // Stone Skin (Physical)
            36 => add_res(4, 80), // Ghostly Champion (+80 Physical)
            8 => {
                // Magic Resistant (+40 Fire, Cold, Lightning)
                add_res(0, 40);
                add_res(1, 40);
                add_res(2, 40);
            }
            27 => {
                // Spectral Hit (+20 Fire, Cold, Lightning)
                add_res(0, 20);
                add_res(1, 20);
                add_res(2, 20);
            }
            25 => add_res(5, 20), // Mana Burn (+20 Magic)
            _ => {}
        }
    }
    let mut mask = 0u8;
    for (i, &v) in r.iter().enumerate() {
        if v >= 100 {
            mask |= 1u8 << i;
        }
    }
    mask
}

impl MonsterEntry {
    /// The name to show: the localized name, else the raw key, else the row id. The fallbacks are not the
    /// game's; they only keep a debug label readable.
    pub fn label(&self) -> &str {
        self.name.as_deref().filter(|s| !s.is_empty()).or((!self.name_key.is_empty()).then_some(self.name_key.as_str())).unwrap_or(&self.id)
    }
}

/// One superuniques.txt encounter row (see "Instance titles" in the module notes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuperUniqueEntry {
    /// The `hcIdx` cell: the id the server sends.
    pub id: u16,
    /// superuniques.txt data line (0 = first line after the header); differs from `id` after the separator.
    pub row: usize,
    /// The `Superunique` cell (internal row name).
    pub key: String,
    /// The `Name` cell: the string key of the title.
    pub name_key: String,
    /// Localized title; `None` when no string file holds `name_key` (UNRESOLVED).
    pub name: Option<String>,
    /// String file the name came from: one of [`STRING_FILES`], or a namespaced mod file.
    pub name_file: Option<String>,
    /// The `Class` cell: monstats `Id` of the encounter's monster.
    pub class_id: String,
    /// The class whose `Id` is `class_id` (case-insensitive); `None` when no monstats row has it.
    pub class: Option<MonsterClassId>,
}

/// File access the catalog needs: read a storage file, and whether the storage index holds a path.
pub trait MonsterFiles {
    fn read(&self, rel: &str) -> Result<Vec<u8>, String>;
    fn contains(&self, rel: &str) -> bool;
    /// The namespaced string files ([`crate::item_catalog::namespaced_string_files`]), lowest priority first.
    fn namespaced_strings(&self) -> Vec<String> {
        Vec::new()
    }
}

impl MonsterFiles for crate::gamefiles::GameFiles {
    fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
        crate::gamefiles::GameFiles::read(self, rel).map_err(|e| e.to_string())
    }
    fn contains(&self, rel: &str) -> bool {
        crate::gamefiles::GameFiles::contains(self, rel)
    }
    fn namespaced_strings(&self) -> Vec<String> {
        crate::item_catalog::overlay_string_files(self)
    }
}

/// Monster class id -> row, name, HD token and entity. Built once per installed build.
pub struct MonsterCatalog {
    entries: Vec<MonsterEntry>,
    by_class: HashMap<MonsterClassId, usize>,
    by_id: HashMap<String, usize>,
    /// token -> drawable entity (`None`: neither file exists). Checked once per token at load.
    entities: HashMap<String, Option<Entity>>,
    superuniques: Vec<SuperUniqueEntry>,
    by_superunique: HashMap<u16, usize>,
    /// stat id -> (send param bits, send bits), sendable stats only.
    assign_stats: HashMap<u16, (u8, u8)>,
    /// Instance name and descriptor tables ([`titles`]).
    titles: titles::TitleTables,
    /// Files that could not be read (path, error).
    missing: Vec<(String, String)>,
    language: String,
}

impl MonsterCatalog {
    /// Catalog of the active installed storage (`gamefiles::active()`), or `None` when no storage is open.
    pub fn from_active(language: &str) -> Option<Self> {
        crate::gamefiles::active().map(|g| Self::load(g, language))
    }

    /// Reads every table through `files`. Never fails: an unreadable file is listed in [`Self::missing`],
    /// and whatever depends on it resolves as UNRESOLVED.
    pub fn load(files: &dyn MonsterFiles, language: &str) -> Self {
        let mut missing = Vec::new();
        let mut read = |rel: &str| match files.read(rel) {
            Ok(b) => Some(b),
            Err(e) => {
                missing.push((rel.to_string(), e));
                None
            }
        };
        let monstats = read(MONSTATS).map(|b| Tsv::parse(&b)).unwrap_or_default();
        let monstats2 = read(MONSTATS2).map(|b| Tsv::parse(&b)).unwrap_or_default();
        let tokens = read(HD_MONSTERS).map(|b| parse_hd_monsters(&b)).unwrap_or_default();
        let superunique_table = read(SUPERUNIQUES).map(|b| Tsv::parse(&b)).unwrap_or_default();
        let stat_table = read(ITEM_STAT_COST).map(|b| Tsv::parse(&b)).unwrap_or_default();
        let wanted: HashSet<u32> = titles::WANTED_IDS.into_iter().collect();
        let mut title_strings = HashMap::new();
        let mut parse = |p: &str, b: Vec<u8>, namespaced: bool| {
            let (keys, ids) = parse_strings(namespaced.then_some(p), &b, language, &wanted);
            for (id, s) in ids {
                title_strings.entry(id).or_insert(s);
            }
            (p.to_string(), keys)
        };
        // The namespaced files come first, last file first: a key's first hit is then the file that wins.
        let namespaced = files.namespaced_strings();
        let overlay: Vec<(String, HashMap<String, String>)> =
            namespaced.iter().rev().filter_map(|p| read(p).map(|b| parse(p, b, true))).collect();
        let strings: Vec<(String, HashMap<String, String>)> =
            overlay.into_iter().chain(STRING_FILES.iter().filter_map(|p| read(p).map(|b| parse(p, b, false)))).collect();
        let title_files: Vec<(String, HashMap<String, String>)> =
            titles::TITLE_STRING_FILES.iter().filter_map(|p| read(p).map(|b| parse(p, b, false))).collect();
        let affixes = [titles::UNIQUE_PREFIX, titles::UNIQUE_SUFFIX, titles::UNIQUE_APPELLATION].map(|p| read(p).map(|b| Tsv::parse(&b)));

        let ms2: HashMap<String, usize> = monstats2
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                let id = monstats2.get(r, "Id");
                (!id.is_empty()).then(|| (id.to_ascii_lowercase(), i))
            })
            .collect();
        let codes: Vec<[Vec<String>; 16]> = monstats2
            .rows
            .iter()
            .map(|r| std::array::from_fn(|i| choice_codes(monstats2.get(r, COMPONENT_COLUMNS[i]))))
            .collect();
        let hc_col = if monstats.has("*hcIdx") { "*hcIdx" } else { "hcIdx" };

        let mut entries = Vec::new();
        let mut by_class = HashMap::new();
        let mut by_id = HashMap::new();
        for (row, cells) in monstats.rows.iter().enumerate() {
            let Ok(hc) = monstats.get(cells, hc_col).trim().parse::<u32>() else { continue };
            let class = MonsterClassId(hc);
            if by_class.contains_key(&class) {
                continue; // first row of a class id wins
            }
            let get = |c: &str| monstats.get(cells, c).to_string();
            let id = get("Id");
            let monstats_ex = get("MonStatsEx");
            let ex_key = if monstats_ex.is_empty() { &id } else { &monstats_ex };
            let name_key = get("NameStr");
            let (name_file, name) = lookup(&strings, &name_key);
            let component_codes = ms2.get(&monstats_ex.to_ascii_lowercase()).filter(|_| !monstats_ex.is_empty()).map(|&i| codes[i].clone());
            let component_choices = component_codes.as_ref().map(|c| std::array::from_fn(|i| c[i].len() as u8));
            // The unit size for the chase range (`monster_motion`).
            let size_x = ms2
                .get(&monstats_ex.to_ascii_lowercase())
                .filter(|_| !monstats_ex.is_empty())
                .and_then(|&i| monstats2.get(&monstats2.rows[i], "SizeX").trim().parse().ok());
            // The walk mode bit for the classic initial heading.
            let walk_mode = ms2
                .get(&monstats_ex.to_ascii_lowercase())
                .filter(|_| !monstats_ex.is_empty())
                .is_some_and(|&i| monstats2.get(&monstats2.rows[i], "mWL").trim() == "1");
            let monstats2_row = ms2.get(&ex_key.to_ascii_lowercase()).copied();
            let hidedead = monstats2_row.is_some_and(|i| {
                monstats2.get(&monstats2.rows[i], "SpawnUniqueMod").trim().eq_ignore_ascii_case("hidedead")
            });
            let killable_cell = monstats.get(cells, "killable").trim();
            let killable = !killable_cell.is_empty() && killable_cell != "0";
            let selectable = monstats2_row.is_some_and(|i| {
                let r = &monstats2.rows[i];
                monstats2.get(r, "isSel").trim() == "1" && monstats2.get(r, "noSel").trim() != "1"
            });
            let res_i16 = |c: &str| get(c).trim().parse::<i16>().unwrap_or(0);
            let resists = [
                [res_i16("ResFi"), res_i16("ResCo"), res_i16("ResLi"), res_i16("ResPo"), res_i16("ResDm"), res_i16("ResMa")],
                [res_i16("ResFi(N)"), res_i16("ResCo(N)"), res_i16("ResLi(N)"), res_i16("ResPo(N)"), res_i16("ResDm(N)"), res_i16("ResMa(N)")],
                [res_i16("ResFi(H)"), res_i16("ResCo(H)"), res_i16("ResLi(H)"), res_i16("ResPo(H)"), res_i16("ResDm(H)"), res_i16("ResMa(H)")],
            ];
            let entry = MonsterEntry {
                class,
                row,
                base_id: get("BaseId"),
                next_in_class: get("NextInClass"),
                monstats2_row,
                component_choices,
                component_codes,
                monstats_ex,
                code: get("Code"),
                enabled: get("enabled").trim() == "1",
                killable,
                selectable,
                npc: get("npc").trim() == "1",
                interact: get("interact").trim() == "1",
                name_key,
                name,
                name_file,
                hd_token: tokens.get(&id.to_ascii_lowercase()).cloned(),
                velocity: get("Velocity").trim().parse().ok(),
                size_x,
                walk_mode,
                pet_pattern: (get("npc").trim() == "1" || get("inTown").trim() == "1") && get("interact").trim() != "1",
                pet_presence: (get("npc").trim() == "1" || get("inTown").trim() == "1") && get("interact").trim() != "1",
                hidedead,
                prime_evil: get("primeevil").trim() == "1",
                resists,
                id,
            };
            by_class.insert(class, entries.len());
            by_id.entry(entry.id.to_ascii_lowercase()).or_insert(entries.len());
            entries.push(entry);
        }
        let mut entities = HashMap::new();
        for token in entries.iter().filter_map(|e| e.hd_token.clone()) {
            entities.entry(token.clone()).or_insert_with(|| {
                [EntityFolder::Enemy, EntityFolder::Npc].into_iter().map(|f| Entity { folder: f, path: entity_path(f, &token) }).find(|e| files.contains(&e.path))
            });
        }
        let su_hc = if superunique_table.has("hcIdx") { "hcIdx" } else { "*hcIdx" };
        let mut superuniques = Vec::new();
        let mut by_superunique = HashMap::new();
        for (row, cells) in superunique_table.rows.iter().enumerate() {
            let Ok(id) = superunique_table.get(cells, su_hc).trim().parse::<u16>() else { continue };
            if by_superunique.contains_key(&id) {
                continue; // first row of an id wins
            }
            let get = |c: &str| superunique_table.get(cells, c).to_string();
            let name_key = get("Name");
            let (name_file, name) = lookup(&strings, &name_key);
            let class_id = get("Class");
            let class = by_id.get(&class_id.to_ascii_lowercase()).map(|&i: &usize| entries[i].class);
            by_superunique.insert(id, superuniques.len());
            superuniques.push(SuperUniqueEntry { id, row, key: get("Superunique"), name_key, name, name_file, class_id, class });
        }
        let atoi = |v: &str| v.trim().parse::<i64>().unwrap_or(0);
        let assign_stats = stat_table
            .rows
            .iter()
            .enumerate()
            .filter_map(|(line, r)| {
                let stat = u16::try_from(line).ok()?;
                let send = atoi(stat_table.get(r, "Send Bits")) as u8;
                (atoi(stat_table.get(r, "Send Other")) != 0 && send != 0).then(|| (stat, (atoi(stat_table.get(r, "Send Param Bits")) as u8, send)))
            })
            .collect();
        let affix_key = |k: &str| title_files.iter().chain(strings.iter()).find_map(|(_, s)| s.get(k).cloned());
        let titles = titles::TitleTables::build(&monstats, hc_col, affixes, affix_key, title_strings);
        Self { entries, by_class, by_id, entities, superuniques, by_superunique, assign_stats, titles, missing, language: language.to_string() }
    }

    /// `(send param bits, send bits)` of a stat the monster assignment can carry (module notes); `None` for a
    /// stat the writer never sends.
    pub fn assign_stat_bits(&self, stat: u16) -> Option<(u8, u8)> {
        self.assign_stats.get(&stat).copied()
    }
    /// The stats [`Self::assign_stat_bits`] knows, ascending.
    pub fn assign_stat_ids(&self) -> Vec<u16> {
        let mut v: Vec<u16> = self.assign_stats.keys().copied().collect();
        v.sort_unstable();
        v
    }

    /// The HD part variants a unit of `class` chose with its `0xAC` component `choices` in the 0-based `act`
    /// ([`parts`] notes). `None` when the class is unknown or has no monstats2 lists (empty or dangling
    /// `MonStatsEx`): the choices cannot be read then.
    pub fn part_selection(&self, class: MonsterClassId, choices: &[u8; 16], act: Option<u8>) -> Option<parts::PartSelection> {
        let e = self.resolve(class).ok()?;
        Some(parts::PartSelection::resolve(e.component_codes.as_ref()?, choices, &e.base_id, act))
    }

    /// superuniques.txt row of a superunique id (the `hcIdx` cell); `None` for an id no row has.
    pub fn superunique(&self, id: u16) -> Option<&SuperUniqueEntry> {
        self.by_superunique.get(&id).map(|&i| &self.superuniques[i])
    }
    /// Every superunique row with an id, in file order.
    pub fn superuniques(&self) -> &[SuperUniqueEntry] {
        &self.superuniques
    }

    pub fn resolve(&self, class: MonsterClassId) -> Result<&MonsterEntry, Unresolved> {
        self.by_class.get(&class).map(|&i| &self.entries[i]).ok_or(Unresolved::NoSuchClass(class))
    }
    /// [`Self::resolve`] for the raw packet value.
    pub fn resolve_wire(&self, class_id: u32) -> Result<&MonsterEntry, Unresolved> {
        self.resolve(MonsterClassId(class_id))
    }
    /// Row by monstats `Id` (case-insensitive).
    pub fn by_id(&self, id: &str) -> Option<&MonsterEntry> {
        self.by_id.get(&id.to_ascii_lowercase()).map(|&i| &self.entries[i])
    }
    /// The class's `BaseId` row (itself when `BaseId` is empty or names itself).
    pub fn base<'a>(&'a self, entry: &'a MonsterEntry) -> Option<&'a MonsterEntry> {
        if entry.base_id.is_empty() { Some(entry) } else { self.by_id(&entry.base_id) }
    }
    /// The drawable HD entity of a class: the token's enemy file, else its npc file.
    pub fn entity(&self, class: MonsterClassId) -> Result<Entity, Unresolved> {
        let entry = self.resolve(class)?;
        let token = entry.hd_token.as_deref().ok_or_else(|| Unresolved::NoHdToken { class, id: entry.id.clone() })?;
        self.entities.get(token).cloned().flatten().ok_or_else(|| Unresolved::NoEntity {
            class,
            token: token.to_string(),
            tried: [entity_path(EntityFolder::Enemy, token), entity_path(EntityFolder::Npc, token)],
        })
    }
    /// Every class drawn with `token` (variant / shared-token rows), in class id order.
    pub fn classes_with_token(&self, token: &str) -> Vec<MonsterClassId> {
        let t = token.to_ascii_lowercase();
        let mut v: Vec<_> = self.entries.iter().filter(|e| e.hd_token.as_deref() == Some(t.as_str())).map(|e| e.class).collect();
        v.sort();
        v
    }
    pub fn entries(&self) -> &[MonsterEntry] {
        &self.entries
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn missing(&self) -> &[(String, String)] {
        &self.missing
    }
    pub fn language(&self) -> &str {
        &self.language
    }
}

pub fn entity_path(folder: EntityFolder, token: &str) -> String {
    format!("{}/{}.json", folder.dir(), token.to_ascii_lowercase())
}

/// Tab-separated table with a header line; tolerates a UTF-8 BOM and CRLF line ends.
#[derive(Default)]
struct Tsv {
    cols: HashMap<String, usize>,
    rows: Vec<Vec<String>>,
}

impl Tsv {
    fn parse(bytes: &[u8]) -> Self {
        let text = String::from_utf8_lossy(bytes);
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let mut lines = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l));
        let Some(header) = lines.next() else { return Self::default() };
        let mut cols = HashMap::new();
        for (i, c) in header.split('\t').enumerate() {
            cols.entry(c.to_string()).or_insert(i);
        }
        let rows = lines.filter(|l| !l.is_empty()).map(|l| l.split('\t').map(str::to_string).collect()).collect();
        Self { cols, rows }
    }
    fn get<'a>(&self, row: &'a [String], col: &str) -> &'a str {
        self.cols.get(col).and_then(|&i| row.get(i)).map_or("", String::as_str)
    }
    fn has(&self, col: &str) -> bool {
        self.cols.contains_key(col)
    }
}

/// monsters.json: `{ "<Id>": "<token>" }`; keys and tokens lower case. Unparsable input gives an empty map.
fn parse_hd_monsters(bytes: &[u8]) -> HashMap<String, String> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let Ok(serde_json::Value::Object(map)) = serde_json::from_slice::<serde_json::Value>(bytes) else { return HashMap::new() };
    map.into_iter().filter_map(|(k, v)| v.as_str().filter(|s| !s.is_empty()).map(|s| (k.to_ascii_lowercase(), s.to_ascii_lowercase()))).collect()
}

/// D2MOO `DATATBLS_MonStats2CompositLinker` codes of one component cell (module notes), at most 12.
fn choice_codes(cell: &str) -> Vec<String> {
    let cell = cell.strip_prefix('"').unwrap_or(cell);
    let cell = cell.split('"').next().unwrap_or("");
    cell.split(',').take_while(|code| !code.is_empty() && code.len() <= 4).take(12).map(str::to_owned).collect()
}

/// The choice count of one component cell: the number of [`choice_codes`].
#[cfg(test)]
fn choice_count(cell: &str) -> u8 {
    choice_codes(cell).len() as u8
}

/// A string key in search order, namespaced mod files first: (file, localized text).
fn lookup(strings: &[(String, HashMap<String, String>)], key: &str) -> (Option<String>, Option<String>) {
    match strings.iter().find_map(|(p, s)| s.get(key).map(|v| (p.clone(), v.clone()))) {
        Some((p, v)) => (Some(p), Some(v)),
        None => (None, None),
    }
}

/// String file: `[{ "id": .., "Key": .., "<language>": .. }]`; the first entry of a key (or id) wins. Returns every
/// key, and the entries whose `id` is in `ids` ([`titles`] reads those strings by classic id).
fn parse_strings(namespaced_path: Option<&str>, bytes: &[u8], language: &str, ids: &HashSet<u32>) -> (HashMap<String, String>, HashMap<u32, String>) {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let (mut out, mut by_id) = (HashMap::new(), HashMap::new());
    let Ok(serde_json::Value::Array(items)) = serde_json::from_slice::<serde_json::Value>(bytes) else { return (out, by_id) };
    let ns = namespaced_path.and_then(crate::item_catalog::namespaced_string_namespace);
    for item in &items {
        let Some(s) = item.get(language).or_else(|| namespaced_path.and_then(|_| item.get(DEFAULT_LANGUAGE))).and_then(|v| v.as_str()) else {
            continue;
        };
        if let Some(k) = item.get("Key").and_then(|v| v.as_str()) {
            if namespaced_path.is_some() {
                crate::item_catalog::insert_namespaced_key(&mut out, ns.as_deref(), k, s);
            } else {
                out.entry(k.to_string()).or_insert_with(|| s.to_string());
            }
        }
        if let Some(id) = item.get("id").and_then(|v| v.as_u64()).and_then(|v| u32::try_from(v).ok()).filter(|id| ids.contains(id)) {
            by_id.entry(id).or_insert_with(|| s.to_string());
        }
    }
    (out, by_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    struct Fake {
        files: HashMap<&'static str, Vec<u8>>,
        exists: HashSet<String>,
    }
    impl MonsterFiles for Fake {
        fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
            self.files.get(rel).cloned().ok_or_else(|| format!("{rel}: not in the fake storage"))
        }
        fn contains(&self, rel: &str) -> bool {
            self.exists.contains(rel)
        }
        fn namespaced_strings(&self) -> Vec<String> {
            crate::item_catalog::namespaced_string_files(self.files.keys().copied())
        }
    }

    /// Mirrors the installed shapes: BOM + CRLF, the separator row, shared tokens, a row whose own token differs
    /// from its BaseId's, names from several files, an unresolved key, a row without a token.
    fn fake() -> Fake {
        let monstats = "\u{feff}Id\t*hcIdx\tBaseId\tNextInClass\tNameStr\tMonStatsEx\tCode\tenabled\r\n\
            skeleton1\t0\tskeleton1\tskeleton2\tSkeleton\tskeleton1\tSK\t1\r\n\
            skeleton2\t1\tskeleton1\t\tReturned\tskeleton2\tSK\t1\r\n\
            cain1\t2\t\t\tDeckardCain\t\tDC\t1\r\n\
            hydra1\t3\t\t\tHydra\t\tHX\t1\r\n\
            rogue1\t4\t\t\tDummy\t\tRG\t1\r\n\
            Expansion\t\t\t\t\t\t\t\r\n\
            chaoshorde1\t5\t\t\tunused\t\tCH\t\r\n\
            cowking\t6\thellbovine\t\tHell Bovine\thellbovine\tEC\t1\r\n\
            hellbovine\t7\thellbovine\t\tHell Bovine\t\tEC\t1\r\n\
            trap-firebolt\t8\t\t\ta trap\t\t9A\t1\r\n\
            ghost1\t9\t\t\tGhost\t\tGH\t1\r\n";
        let monstats2 = "Id\t*hcIdx\tHDv\tTRv\tS1v\r\n\
            skeleton1\t0\t\"cap,skp,hlm\"\tlit\t\"lit,nil,nil,fez,nil,nil,rol,nil,nil,\"\r\n\
            skeleton2\t1\t\t\t\r\n\
            hellbovine\t2\t\tlit\t\"axe,toolong,lit\"\r\n";
        let stats = "Stat\t*ID\tSend Other\tSend Bits\tSend Param Bits\r\n\
            strength\t0\t1\t11\t\r\n\
            energy\t1\t\t\t\r\n\
            state\t2\t1\t1\t8\r\n\
            unsent\t2\t1\t0\t\r\n";
        let hd = br#"{"skeleton1":"skeleton1","Skeleton2":"skeleton1","cain1":"cain1","hydra1":"hydra1","rogue1":"rogue1","cowking":"cowking","hellbovine":"hellbovine","trap-firebolt":"trap-firebolt","ghost1":"ghost1"}"#;
        let strs = |pairs: &[(&str, &str)]| {
            let v: Vec<_> = pairs.iter().map(|(k, s)| serde_json::json!({"id": 1, "Key": k, "enUS": s, "deDE": format!("de {s}")})).collect();
            let mut b = b"\xEF\xBB\xBF".to_vec();
            b.extend(serde_json::to_vec(&v).unwrap());
            b
        };
        let mut files = HashMap::new();
        files.insert(MONSTATS, monstats.as_bytes().to_vec());
        files.insert(MONSTATS2, monstats2.as_bytes().to_vec());
        files.insert(ITEM_STAT_COST, stats.as_bytes().to_vec());
        files.insert(HD_MONSTERS, hd.to_vec());
        // Installed shapes: the separator line, a Name key that differs from the shown text, a name from npcs,
        // an unresolved key, a Class that is no monstats Id.
        let superuniques = "\u{feff}Superunique\tName\tClass\thcIdx\tMonSound\r\n\
            Bonebreak\tBonebreak\tskeleton1\t0\t\r\n\
            The Cow King\tThe Cow King\tCowKing\t1\t\r\n\
            Expansion\t\t\t\t\r\n\
            Nihlathak Boss\tNihlathak\tcain1\t2\t\r\n\
            Ghost Boss\tNo Such Key\tghost9\t3\t\r\n";
        files.insert(SUPERUNIQUES, superuniques.as_bytes().to_vec());
        files.insert(STRING_FILES[0], strs(&[("Skeleton", "Skeleton"), ("Returned", "Returned"), ("Hell Bovine", "Hell Bovine"), ("Skeleton", "second wins not"), ("Bonebreak", "Bonebreaker"), ("The Cow King", "The Cow King")]));
        files.insert(STRING_FILES[1], strs(&[("DeckardCain", "Deckard Cain"), ("Nihlathak", "Nihlathak")]));
        files.insert(STRING_FILES[2], strs(&[("Hydra", "Hydra")]));
        files.insert(STRING_FILES[4], strs(&[("Dummy", "an evil force"), ("unused", "an evil force")]));
        let exists = ["skeleton1", "hydra1", "cowking", "hellbovine", "trap-firebolt"]
            .iter()
            .map(|t| entity_path(EntityFolder::Enemy, t))
            .chain(["cain1", "rogue1"].iter().map(|t| entity_path(EntityFolder::Npc, t)))
            .collect();
        Fake { files, exists }
    }

    #[test]
    fn class_id_is_hcidx_not_the_file_row() {
        let c = MonsterCatalog::load(&fake(), DEFAULT_LANGUAGE);
        assert_eq!(c.len(), 10, "the separator row has no class id");
        let horde = c.resolve_wire(5).unwrap();
        assert_eq!((horde.id.as_str(), horde.row), ("chaoshorde1", 6));
        assert_eq!(c.resolve_wire(9).unwrap().row, 10);
        assert_eq!(c.resolve_wire(10), Err(Unresolved::NoSuchClass(MonsterClassId(10))));
        assert_eq!(c.resolve_wire(u32::MAX), Err(Unresolved::NoSuchClass(MonsterClassId(u32::MAX))));
    }

    #[test]
    fn shared_and_own_tokens() {
        let c = MonsterCatalog::load(&fake(), DEFAULT_LANGUAGE);
        let s2 = c.resolve_wire(1).unwrap();
        assert_eq!(s2.hd_token.as_deref(), Some("skeleton1"), "mixed-case monsters.json key, shared token");
        assert_eq!(c.entity(MonsterClassId(1)).unwrap().path, "data/hd/character/enemy/skeleton1.json");
        assert_eq!(c.classes_with_token("Skeleton1"), vec![MonsterClassId(0), MonsterClassId(1)]);
        assert_eq!(s2.monstats2_row, Some(1));
        assert_eq!(c.base(s2).unwrap().id, "skeleton1");
        let king = c.resolve_wire(6).unwrap();
        assert_eq!(king.hd_token.as_deref(), Some("cowking"), "token by Id, not BaseId");
        assert_eq!(king.base_id, "hellbovine");
        assert_eq!(king.monstats2_row, Some(2), "monstats2 row by MonStatsEx");
        assert_eq!(c.entity(MonsterClassId(6)).unwrap().path, "data/hd/character/enemy/cowking.json");
    }

    #[test]
    fn names_follow_the_string_file_order() {
        let c = MonsterCatalog::load(&fake(), DEFAULT_LANGUAGE);
        let name = |id| {
            let e = c.resolve_wire(id).unwrap();
            (e.name.clone(), e.name_file.clone())
        };
        assert_eq!(name(0), (Some("Skeleton".into()), Some(STRING_FILES[0].into())), "first entry of a key wins");
        assert_eq!(name(2), (Some("Deckard Cain".into()), Some(STRING_FILES[1].into())));
        assert_eq!(name(3), (Some("Hydra".into()), Some(STRING_FILES[2].into())));
        assert_eq!(name(4), (Some("an evil force".into()), Some(STRING_FILES[4].into())));
        let trap = c.resolve_wire(8).unwrap();
        assert_eq!((trap.name.as_deref(), trap.name_key.as_str(), trap.label()), (None, "a trap", "a trap"));
        let de = MonsterCatalog::load(&fake(), "deDE");
        assert_eq!(de.resolve_wire(2).unwrap().name.as_deref(), Some("de Deckard Cain"));
        assert_eq!(de.language(), "deDE");
    }

    #[test]
    fn entity_folders_and_unresolved_cases() {
        let c = MonsterCatalog::load(&fake(), DEFAULT_LANGUAGE);
        let cain = c.entity(MonsterClassId(2)).unwrap();
        assert_eq!((cain.folder, cain.path.as_str()), (EntityFolder::Npc, "data/hd/character/npc/cain1.json"));
        assert_eq!(c.entity(MonsterClassId(5)), Err(Unresolved::NoHdToken { class: MonsterClassId(5), id: "chaoshorde1".into() }));
        let Err(Unresolved::NoEntity { token, tried, .. }) = c.entity(MonsterClassId(9)) else { panic!("ghost1 has no entity file") };
        assert_eq!(token, "ghost1");
        assert_eq!(tried, [entity_path(EntityFolder::Enemy, "ghost1"), entity_path(EntityFolder::Npc, "ghost1")]);
        assert!(!c.resolve_wire(5).unwrap().enabled);
    }

    #[test]
    fn namespaced_string_files_replace_the_retail_names_and_report_their_file() {
        let retail = MonsterCatalog::load(&fake(), DEFAULT_LANGUAGE);
        let mut f = fake();
        let (a, z) = ("data/local/lng/strings/sample_mod/a.json", "data/local/lng/strings/sample_mod/z_overrides.json");
        let strs = |pairs: &[(&str, &str)]| {
            let v: Vec<_> = pairs.iter().map(|(k, s)| serde_json::json!({"Key": k, "enUS": s})).collect();
            let mut b = b"\xEF\xBB\xBF".to_vec();
            b.extend(serde_json::to_vec(&v).unwrap());
            b
        };
        f.files.insert(a, strs(&[("Skeleton", "Bone A"), ("Hydra", "Hydra A"), ("Bonebreak", "Breaker A"), ("Skeleton", "second wins not")]));
        f.files.insert(z, strs(&[("Skeleton", "Bone Z"), ("Bonebreak", "Breaker Z")]));
        f.files.insert("data/local/lng/strings/sample_mod/notes.txt", strs(&[("Hydra", "no")]));
        f.files.insert("data/local/lng/strings/top.json", strs(&[("Hydra", "no")]));
        let c = MonsterCatalog::load(&f, DEFAULT_LANGUAGE);
        let name = |c: &MonsterCatalog, class| {
            let e = c.resolve_wire(class).unwrap();
            (e.name.clone(), e.name_file.clone())
        };
        assert_eq!(name(&retail, 3).0.as_deref(), Some("Hydra"));
        assert_eq!(name(&c, 0), (Some("Bone Z".into()), Some(z.into())), "the later file wins over the earlier and the retail files");
        assert_eq!(name(&c, 3), (Some("Hydra A".into()), Some(a.into())), "only the namespaced file has the key");
        assert_eq!(name(&c, 2), (Some("Deckard Cain".into()), Some(STRING_FILES[1].into())), "keys they lack stay retail");
        let bone = c.superunique(0).unwrap();
        assert_eq!((bone.name.as_deref(), bone.name_file.as_deref()), (Some("Breaker Z"), Some(z)));
    }

    #[test]
    fn namespaced_monster_keys_and_d2r_overrides_resolve() {
        let mut f = fake();
        let monstats = "\u{feff}Id\t*hcIdx\tBaseId\tNextInClass\tNameStr\tMonStatsEx\tCode\tenabled\r\n\
            skeleton1\t0\tskeleton1\t\tSkeleton\tskeleton1\tSK\t1\r\n\
            custom1\t1\tcustom1\t\tcustompack:MonsterKey\tcustom1\tSK\t1\r\n";
        f.files.insert(MONSTATS, monstats.as_bytes().to_vec());
        let pack = "data/local/lng/strings/custompack/pack.json";
        let overrides = "data/local/lng/strings/custompack/overrides.json";
        f.files.insert(pack, br#"[{"Key":"MonsterKey","enUS":"Custom Fiend"}]"#.to_vec());
        f.files.insert(overrides, br#"[{"Key":"d2r:Skeleton","enUS":"Risen Bone"},{"Key":"D2R:Bonebreak","enUS":"Bone Shatterer"}]"#.to_vec());
        let c = MonsterCatalog::load(&f, DEFAULT_LANGUAGE);
        let skel = c.resolve_wire(0).unwrap();
        assert_eq!((skel.name.as_deref(), skel.name_file.as_deref()), (Some("Risen Bone"), Some(overrides)));
        let custom = c.resolve_wire(1).unwrap();
        assert_eq!((custom.name.as_deref(), custom.name_file.as_deref()), (Some("Custom Fiend"), Some(pack)));
        let bone = c.superunique(0).unwrap();
        assert_eq!((bone.name.as_deref(), bone.name_file.as_deref()), (Some("Bone Shatterer"), Some(overrides)));
    }

    #[test]
    fn superunique_ids_are_hcidx_with_localized_names() {
        let c = MonsterCatalog::load(&fake(), DEFAULT_LANGUAGE);
        assert_eq!(c.superuniques().len(), 4, "the separator line has no id");
        let bone = c.superunique(0).unwrap();
        assert_eq!((bone.key.as_str(), bone.name_key.as_str(), bone.name.as_deref()), ("Bonebreak", "Bonebreak", Some("Bonebreaker")));
        assert_eq!((bone.class, bone.name_file.as_deref()), (Some(MonsterClassId(0)), Some(STRING_FILES[0])));
        assert_eq!(c.superunique(1).unwrap().class, Some(MonsterClassId(6)), "Class matches the monstats Id case-insensitively");
        let nihl = c.superunique(2).unwrap();
        assert_eq!((nihl.row, nihl.name.as_deref(), nihl.name_file.as_deref()), (3, Some("Nihlathak"), Some(STRING_FILES[1])));
        let ghost = c.superunique(3).unwrap();
        assert_eq!((ghost.name.as_deref(), ghost.name_key.as_str(), ghost.class), (None, "No Such Key", None));
        assert_eq!(c.superunique(4), None);
        let de = MonsterCatalog::load(&fake(), "deDE");
        assert_eq!(de.superunique(0).unwrap().name.as_deref(), Some("de Bonebreaker"));
    }

    #[test]
    fn component_choice_counts_follow_the_composit_linker() {
        assert_eq!(choice_count(""), 0);
        assert_eq!(choice_count("\"\""), 0);
        assert_eq!(choice_count("lit"), 1);
        assert_eq!(choice_count("\"nil,lit\""), 2);
        assert_eq!(choice_count("\"lit,nil,\""), 2, "a trailing comma ends the list");
        assert_eq!(choice_count("axe,toolong,lit"), 1, "a code over 4 bytes ends the list");
        assert_eq!(choice_count("a,,b"), 1, "an empty code ends the list");
        assert_eq!(choice_count("a,b,c,d,e,f,g,h,i,j,k,l,m,n"), 12, "at most 12");
        assert_eq!(choice_count("ab\"cd,ef"), 1, "cut at an inner quote");

        let c = MonsterCatalog::load(&fake(), DEFAULT_LANGUAGE);
        let counts = |class| c.resolve_wire(class).unwrap().component_choices;
        let mut skeleton = [0u8; 16];
        skeleton[..2].copy_from_slice(&[3, 1]);
        skeleton[8] = 9;
        assert_eq!(counts(0), Some(skeleton));
        assert_eq!(counts(1), Some([0; 16]), "empty cells count 0");
        let mut bovine = [0u8; 16];
        bovine[1] = 1;
        bovine[8] = 1;
        assert_eq!(counts(6), Some(bovine), "cowking through MonStatsEx hellbovine");
        assert_eq!(counts(7), None, "empty MonStatsEx: no Id fallback for the widths");
        assert_eq!(c.resolve_wire(7).unwrap().monstats2_row, Some(2), "although the viewer row falls back to Id");
        assert_eq!(counts(2), None);

        let codes = |class| c.resolve_wire(class).unwrap().component_codes.clone();
        let sk = codes(0).unwrap();
        assert_eq!((sk[0].join(","), sk[1].join(","), sk[8].join(",")), ("cap,skp,hlm".into(), "lit".into(), "lit,nil,nil,fez,nil,nil,rol,nil,nil".into()));
        assert_eq!(codes(6).unwrap()[8], vec!["axe".to_string()], "a code over 4 bytes ends the list");
        assert_eq!((codes(7), codes(2)), (None, None));
    }

    #[test]
    fn part_selection_reads_the_class_lists() {
        let c = MonsterCatalog::load(&fake(), DEFAULT_LANGUAGE);
        let mut choices = [0u8; 16];
        choices[0] = 2;
        choices[8] = 3;
        let s = c.part_selection(MonsterClassId(0), &choices, Some(0)).unwrap();
        assert_eq!((s.code("head"), s.code("torso"), s.code("special1"), s.code("legs")), (Some("hlm"), Some("lit"), Some("fez"), None));
        // skeleton1 is its own BaseId: Act II tables. head choice 2 -> des, special1 choice 3 -> blank.
        let s = c.part_selection(MonsterClassId(0), &choices, Some(parts::ACT_II)).unwrap();
        assert_eq!((s.code("head"), &s.parts[8]), (Some("des"), &parts::PartChoice::Blank));
        assert_eq!(c.part_selection(MonsterClassId(0), &choices, None).unwrap().parts[0], parts::PartChoice::ActUnknown { choice: 2 });
        // skeleton2 (BaseId skeleton1) has only empty lists.
        let s = c.part_selection(MonsterClassId(1), &choices, Some(parts::ACT_II)).unwrap();
        assert!(s.parts.iter().all(|p| *p == parts::PartChoice::Unlisted));
        // cowking through hellbovine; out of range; no lists; no class.
        let s = c.part_selection(MonsterClassId(6), &[1; 16], Some(parts::ACT_II)).unwrap();
        assert_eq!((&s.parts[1], &s.parts[0]), (&parts::PartChoice::OutOfRange { choice: 1, count: 1 }, &parts::PartChoice::Unlisted));
        assert_eq!(c.part_selection(MonsterClassId(6), &[0; 16], None).unwrap().code("special1"), Some("axe"));
        assert_eq!(c.part_selection(MonsterClassId(7), &[0; 16], Some(0)), None, "empty MonStatsEx");
        assert_eq!(c.part_selection(MonsterClassId(99), &[0; 16], Some(0)), None);
    }

    #[test]
    fn assign_stat_bits_need_send_other_and_send_bits() {
        let c = MonsterCatalog::load(&fake(), DEFAULT_LANGUAGE);
        assert_eq!(c.assign_stat_bits(0), Some((0, 11)));
        assert_eq!(c.assign_stat_bits(1), None, "send other clear");
        assert_eq!(c.assign_stat_bits(2), Some((8, 1)), "keyed by data line");
        assert_eq!(c.assign_stat_bits(3), None, "send bits 0");
        assert_eq!(c.assign_stat_ids(), vec![0, 2]);
    }

    #[test]
    fn missing_files_are_listed_not_fatal() {
        let mut f = fake();
        f.files.remove(HD_MONSTERS);
        f.files.remove(STRING_FILES[1]);
        f.files.remove(SUPERUNIQUES);
        f.files.remove(ITEM_STAT_COST);
        let c = MonsterCatalog::load(&f, DEFAULT_LANGUAGE);
        assert_eq!(c.len(), 10);
        assert!(c.missing().iter().any(|(p, _)| p == ITEM_STAT_COST));
        assert_eq!((c.assign_stat_bits(0), c.resolve_wire(0).unwrap().component_choices.map(|x| x[0])), (None, Some(3)));
        assert!(c.missing().iter().any(|(p, _)| p == SUPERUNIQUES));
        assert_eq!((c.superunique(0), c.superuniques().len()), (None, 0));
        assert!(c.missing().iter().any(|(p, _)| p == HD_MONSTERS));
        assert!(c.missing().iter().any(|(p, _)| p == STRING_FILES[1]));
        assert_eq!(c.resolve_wire(2).unwrap().name, None);
        assert!(matches!(c.entity(MonsterClassId(0)), Err(Unresolved::NoHdToken { .. })));
        let empty = MonsterCatalog::load(&Fake { files: HashMap::new(), exists: HashSet::new() }, DEFAULT_LANGUAGE);
        assert!(empty.is_empty());
    }

    /// Representative installed classes (values read from the installed build's tables).
    #[test]
    #[ignore = "requires installed D2R game files (D2R_GAME_FILES)"]
    fn installed_representative_classes() {
        let game = crate::gamefiles::require();
        let c = MonsterCatalog::load(game, DEFAULT_LANGUAGE);
        assert!(c.missing().is_empty(), "{:?}", c.missing());
        assert_eq!(c.len(), 751);
        // (class, Id, name, name file index, token, entity folder)
        let cases: &[(u32, &str, Option<&str>, Option<usize>, Option<&str>, Option<EntityFolder>)] = &[
            (0, "skeleton1", Some("Skeleton"), Some(0), Some("skeleton1"), Some(EntityFolder::Enemy)),
            (5, "zombie1", Some("Zombie"), Some(0), Some("zombie1"), Some(EntityFolder::Enemy)),
            (23, "fallen5", Some("Warped One"), Some(0), Some("fallen1"), Some(EntityFolder::Enemy)),
            (146, "cain1", Some("Deckard Cain"), Some(1), Some("cain1"), Some(EntityFolder::Npc)),
            (152, "rogue1", Some("an evil force"), Some(4), Some("rogue1"), Some(EntityFolder::Npc)),
            (156, "andariel", Some("Andariel"), Some(0), Some("andariel"), Some(EntityFolder::Enemy)),
            (250, "summoner", Some("The Summoner"), Some(0), Some("summoner"), Some(EntityFolder::Enemy)),
            (326, "trap-firebolt", None, None, Some("trap-firebolt"), Some(EntityFolder::Enemy)),
            (351, "hydra1", Some("Hydra"), Some(2), Some("hydra1"), Some(EntityFolder::Enemy)),
            (363, "necroskeleton", Some("Skeleton"), Some(0), Some("necroskeleton"), Some(EntityFolder::Enemy)),
            (537, "ancientstatue1", Some("Talic the Defender"), Some(3), Some("ancientstatue1"), Some(EntityFolder::Npc)),
            (562, "baaltentacle1", Some("Festering Appendages"), Some(3), Some("baaltentacle1"), Some(EntityFolder::Enemy)),
            (613, "cr_archer6", Some("Vile Archer"), Some(0), Some("cr_archer1"), Some(EntityFolder::Enemy)),
            (735, "cowking", Some("Hell Bovine"), Some(0), Some("cowking"), Some(EntityFolder::Enemy)),
            (750, "colbarbfrenzy", Some("Protector Spirit"), Some(0), Some("colbarbfrenzy"), Some(EntityFolder::Enemy)),
            (106, "chaoshorde1", Some("an evil force"), Some(4), None, None),
            (293, "familiar", Some("an evil force"), Some(4), None, None),
        ];
        for &(class, id, name, file, token, folder) in cases {
            let e = c.resolve_wire(class).unwrap();
            assert_eq!(e.id, id, "class {class}");
            assert_eq!(e.name.as_deref(), name, "{id}");
            assert_eq!(e.name_file.as_deref(), file.map(|i| STRING_FILES[i]), "{id}");
            assert_eq!(e.hd_token.as_deref(), token, "{id}");
            assert_eq!(c.entity(e.class).ok().map(|x| x.folder), folder, "{id}");
        }
        // Separator row: every class after it sits one data line lower.
        assert_eq!(c.resolve_wire(613).unwrap().row, 614);
        // Shared tokens and own tokens.
        assert_eq!(c.classes_with_token("skeleton1").len(), 8);
        assert_eq!(c.resolve_wire(613).unwrap().base_id, "cr_archer1");
        assert_eq!(c.resolve_wire(735).unwrap().base_id, "hellbovine");
        // No token: chaoshorde1 (106), familiar (293).
        assert!(matches!(c.entity(MonsterClassId(106)), Err(Unresolved::NoHdToken { .. })));
        assert!(matches!(c.entity(MonsterClassId(293)), Err(Unresolved::NoHdToken { .. })));
        // Unknown class ids.
        assert_eq!(c.resolve_wire(751), Err(Unresolved::NoSuchClass(MonsterClassId(751))));
        assert_eq!(c.resolve_wire(9999), Err(Unresolved::NoSuchClass(MonsterClassId(9999))));
        // Every row with a token has a drawable entity on the installed build.
        for e in c.entries().iter().filter(|e| e.hd_token.is_some()) {
            assert!(c.entity(e.class).is_ok(), "{:?}", c.entity(e.class));
        }
        // Coverage of the installed build (read-only audit, bestiaryreuse moncat9 probe).
        let count = |f: fn(&MonsterEntry) -> bool| c.entries().iter().filter(|e| f(e)).count();
        assert_eq!(count(|e| e.hd_token.is_some()), 720);
        assert_eq!(count(|e| e.hd_token.is_none() && !e.enabled), 31, "no enabled row lacks a token");
        assert_eq!(count(|e| e.name.is_some()), 733);
        assert_eq!(count(|e| e.monstats2_row.is_some()), 751);
        assert_eq!(count(|e| e.hd_token.as_deref().is_some_and(|t| t != e.id.to_ascii_lowercase())), 449);
        assert_eq!(count(|e| e.hd_token.as_deref().is_some_and(|t| t != e.id.to_ascii_lowercase() && t != e.base_id.to_ascii_lowercase())), 0,
            "every alias token is the row's BaseId");
        assert!(c.entries().iter().filter(|e| e.row >= 410).all(|e| e.row == e.class.0 as usize + 1));
        for (class, id) in [(400, "fetishblow5"), (600, "sandraider7"), (700, "dkfig2")] {
            assert_eq!(c.resolve_wire(class).unwrap().id, id);
        }
        assert_eq!(c.resolve_wire(700).unwrap().hd_token.as_deref(), Some("doomknight1"));
        assert_eq!(c.resolve_wire(520).unwrap().name.as_deref(), Some("Deckard Cain"));
        assert!(matches!(c.entity(MonsterClassId(322)), Err(Unresolved::NoHdToken { .. })), "evilhole2: no BaseId fallback");
        // Superuniques (bestiaryreuse title2 probe): 66 ids 0..=65, separator at line 42, every name and
        // class resolved; the Name key is not the shown text.
        assert_eq!(c.superuniques().len(), 66);
        assert!(c.superuniques().iter().all(|s| s.name.is_some() && s.class.is_some()));
        assert!((0..66).all(|id| c.superunique(id).is_some()) && c.superunique(66).is_none());
        // (id, data line, Name key, name, name file index, class)
        let su: &[(u16, usize, &str, &str, usize, u32)] = &[
            (0, 0, "Bishibosh", "Bishibosh", 0, 58),
            (3, 3, "Rakanishu", "Rakanishu", 0, 20),
            (14, 14, "Leatherarm", "Creeping Feature", 0, 97),
            (21, 21, "Web Mage the Burning", "Sszark the Burning", 0, 125),
            (39, 39, "The Cow King", "The Cow King", 0, 735),
            (42, 43, "Siege Boss", "Shenk the Overseer", 0, 479),
            (60, 61, "Nihlathak", "Nihlathak", 1, 526),
            (65, 66, "Baal Subject 5", "Lister the Tormentor", 0, 571),
        ];
        for &(id, row, key, name, file, class) in su {
            let s = c.superunique(id).unwrap();
            assert_eq!((s.row, s.name_key.as_str(), s.name.as_deref(), s.name_file.as_deref(), s.class), (row, key, Some(name), Some(STRING_FILES[file]), Some(MonsterClassId(class))), "{id}");
        }
        // 0xAC widths (bestiaryreuse assign1/assign2 probes).
        assert!(c.entries().iter().all(|e| e.component_choices.is_some()), "every MonStatsEx names a row");
        assert!(c.entries().iter().all(|e| e.component_choices.unwrap().iter().all(|&n| n <= 12)));
        let choices = |class: u32| c.resolve_wire(class).unwrap().component_choices.unwrap();
        assert_eq!(choices(0), [7, 3, 3, 3, 3, 10, 0, 5, 12, 12, 0, 0, 0, 0, 0, 0], "skeleton1");
        assert_eq!(choices(19), [0, 1, 0, 0, 0, 3, 0, 4, 2, 1, 0, 0, 0, 0, 0, 1], "fallen1");
        assert_eq!(choices(45), [3, 3, 3, 3, 3, 11, 0, 4, 3, 3, 3, 0, 0, 0, 0, 0], "corruptrogue3 (The Countess)");
        assert_eq!(choices(735), [0, 1, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], "cowking through hellbovine");
        assert_eq!(choices(522), [2, 3, 0, 0, 0, 2, 2, 0, 2, 2, 0, 0, 0, 0, 0, 0], "act5barb1");
        assert_eq!(c.assign_stat_ids(), vec![0, 2, 67, 68, 69, 93, 96, 98, 99, 102, 105, 172, 181, 182]);
        for (stat, bits) in [(0, (0, 11)), (67, (0, 10)), (93, (0, 9)), (98, (8, 1)), (172, (0, 2)), (181, (0, 7)), (182, (0, 8))] {
            assert_eq!(c.assign_stat_bits(stat), Some(bits), "stat {stat}");
        }
        assert_eq!(c.assign_stat_bits(1), None, "energy is not sent");
        // Part selection (bestiaryreuse parts1 probe): codes behind the counts, all lower case.
        assert!(c.entries().iter().all(|e| {
            let (n, codes) = (e.component_choices.unwrap(), e.component_codes.as_ref().unwrap());
            (0..16).all(|i| usize::from(n[i]) == codes[i].len() && codes[i].iter().all(|k| *k == k.to_ascii_lowercase()))
        }));
        let pick = |class: u32, sent: &[(usize, u8)], act: u8| {
            let mut ch = [0u8; 16];
            sent.iter().for_each(|&(i, v)| ch[i] = v);
            c.part_selection(MonsterClassId(class), &ch, Some(act)).unwrap()
        };
        // fallen1: rhand ssd/clb/axe, shield nil/sml/buc/tch, special1 lit/med.
        let f = pick(19, &[(5, 2), (7, 3), (8, 1)], 0);
        assert_eq!((f.code("torso"), f.code("rhand"), f.code("shield"), f.code("special1"), f.code("head")), (Some("lit"), Some("axe"), Some("tch"), Some("med"), None));
        assert_eq!(pick(19, &[(7, 0)], 0).code("shield"), Some("nil"));
        // skeleton1 head 2 / rhand 2 / shield 1: Act I lists lit / hax / buc, Act II tables des / fla / buc.
        let sent = [(0, 2), (5, 2), (7, 1)];
        let (a1, a2) = (pick(0, &sent, 0), pick(0, &sent, parts::ACT_II));
        assert_eq!((a1.code("head"), a1.code("rhand"), a1.code("shield")), (Some("lit"), Some("hax"), Some("buc")));
        assert_eq!((a2.code("head"), a2.code("rhand"), a2.code("shield")), (Some("des"), Some("fla"), Some("buc")));
        // skeleton2 shares skeleton1's lists and BaseId; sk_archer1 (170) lhand sbw in both acts.
        assert_eq!(pick(1, &sent, parts::ACT_II).code("head"), Some("des"));
        assert_eq!((pick(170, &[], 0).code("lhand"), pick(170, &[(0, 1)], parts::ACT_II).code("head")), (Some("sbw"), Some("des")));
    }

    #[test]
    fn monster_immunities_mask_applies_umods_and_two_immunity_cap() {
        // Base Hell Fallen: 100 Fire -> bit 0 (Fire).
        assert_eq!(monster_immunities_mask([100, 0, 0, 0, 0, 0], &[]), 0b00_0001);
        // Base 33 Cold + Cold Enchanted (umod 18, +75) -> 108 Cold -> Cold immune.
        assert_eq!(monster_immunities_mask([0, 33, 0, 0, 0, 0], &[18]), 0b00_0010);
        // Base 50 Physical + Stone Skin (umod 28, +50) -> 100 Physical -> Physical immune.
        assert_eq!(monster_immunities_mask([0, 0, 0, 0, 50, 0], &[28]), 0b01_0000);
        // Two-immunity cap: Base 70 Fire/Cold/Light + Magic Resistant (8, +40 each) -> only Fire + Cold reach 100.
        assert_eq!(monster_immunities_mask([70, 70, 70, 0, 0, 0], &[8]), 0b00_0011);
        assert_eq!(monster_immunities_mask([0; 6], &[9]), 0);
        assert_eq!(monster_immunities_mask([24, 0, 0, 0, 0, 0], &[9]), 0);
        assert_eq!(monster_immunities_mask([25, 0, 0, 0, 0, 0], &[9]), 1);
        assert_eq!(monster_immunities_mask([99; 6], &[19]), 0, "hireable grants no resistance");
        assert_eq!(monster_immunities_mask([0, 0, 25, 0, 0, 0], &[17]), 4, "Lightning Enchanted");
        assert_eq!(monster_immunities_mask([0, 0, 0, 0, 0, 80], &[25]), 32, "Mana Burn");
        assert_eq!(monster_immunities_mask([80, 79, 80, 0, 0, 0], &[27]), 5, "Spectral Hit");
        assert_eq!(monster_immunities_mask([25, 100, 100, 0, 0, 0], &[9]), 6, "two base immunities");
        assert_eq!(monster_immunities_mask([100, 100, 100, 0, 0, 0], &[9]), 7, "preserve all base immunities");
        // Ghostly Champion (umod 36, +80 Physical) grants Physical Immunity from 20% base Physical resist,
        // and respects the 2-immunity cap when two base immunities already exist.
        assert_eq!(monster_immunities_mask([0, 0, 0, 0, 19, 0], &[36]), 0, "Ghostly below 100");
        assert_eq!(monster_immunities_mask([0, 0, 0, 0, 20, 0], &[36]), 0b01_0000, "Ghostly Physical immune");
        assert_eq!(monster_immunities_mask([100, 100, 0, 0, 20, 0], &[36]), 0b00_0011, "Ghostly capped at 2 immunities");
    }

    #[test]
    fn countess_fire_estimate_requires_the_reported_modifier() {
        let hell = [33, 130, 33, 20, 20, 20];
        assert_eq!(monster_immunities_mask(hell, &[]), 0b10);
        assert_eq!(monster_immunities_mask(hell, &[19]), 0b10);
        assert_eq!(monster_immunities_mask(hell, &[9]), 0b11);
        assert_eq!(monster_immunities_mask(hell, &[17, 9]), 0b110, "first added immunity fills the cap");
        assert_eq!(monster_immunities_mask(hell, &[9, 17]), 0b011);
        assert_eq!(monster_immunities_mask(hell, &[1, 1, 1, 1, 1, 1, 1, 1, 9]), 0b11);
        assert_eq!(monster_immunities_mask(hell, &[1, 1, 1, 1, 1, 1, 1, 1, 1, 9]), 0b10);
    }

    #[test]
    #[ignore = "requires installed D2R game files (D2R_GAME_FILES)"]
    fn installed_countess_and_immunity_modifier_ids() {
        let game = crate::gamefiles::require();
        let mods = Tsv::parse(&game.read("data/global/excel/monumod.txt").unwrap());
        for (id, name, descriptor) in [
            (8usize, "resist", 3208u32),
            (9, "fire", 3209),
            (17, "lightning", 3211),
            (18, "cold", 3210),
            (19, "hireable", 0),
            (25, "manahit", 3212),
            (27, "spectralhit", 3213),
            (28, "stoneskin", 3215),
        ] {
            let row = mods.rows.iter().find(|r| mods.get(r, "uniquemod") == name).unwrap();
            assert_eq!(mods.get(row, "id").parse::<usize>().unwrap(), id, "{name}");
            assert_eq!(titles::DESCRIPTOR_STRINGS[id], descriptor, "{name}");
        }

        // Exercise the installed encounter as an example input. Live callers use only the spawn's own modifiers.
        let catalog = MonsterCatalog::load(game, DEFAULT_LANGUAGE);
        let boss = catalog.superunique(6).unwrap();
        assert_eq!(boss.name_key, "The Countess");
        assert_eq!(boss.class, Some(MonsterClassId(45)));
        let class = catalog.resolve(boss.class.unwrap()).unwrap();
        assert_eq!(class.id, "corruptrogue3");
        let encounters = Tsv::parse(&game.read(SUPERUNIQUES).unwrap());
        let row = &encounters.rows[boss.row];
        let fire = encounters.get(row, "Mod1").parse::<u8>().unwrap();
        assert_eq!(fire, 9);
        let flags = titles::TitleFlags { unique: true, superunique: true, ..Default::default() };
        let text = catalog.instance_text(class.class, flags, &[fire], 0);
        assert_eq!(text.name, titles::InstanceName::SuperUnique);
        let label = catalog.titles().string(3209).unwrap();
        assert!(!label.is_empty() && text.descriptor.as_deref().unwrap().ends_with(label));
        let base = class.resists;
        assert_eq!(base[2], [33, 130, 33, 20, 20, 20]);
        assert_eq!(base.map(|r| monster_immunities_mask(r, &[])), [0, 0, 2]);
        assert_eq!(base.map(|r| monster_immunities_mask(r, &[fire])), [0, 0, 3]);
        assert_eq!(base.map(|r| monster_immunities_mask(r, &[19])), [0, 0, 2]);
    }

    #[test]
    fn killable_and_selectable_flags_distinguish_combat_and_dummy_entries() {
        let monstats = "Id\t*hcIdx\tMonStatsEx\tenabled\tkillable\r\n\
            combat1\t0\tcombat1\t1\t1\r\n\
            emitter1\t1\temitter1\t1\t\r\n\
            immortal1\t2\timmortal1\t1\t0\r\n\
            blocked1\t3\tblocked1\t1\t1\r\n\
            no_ms2\t4\t\t1\t1\r\n";
        let monstats2 = "Id\tisSel\tnoSel\r\n\
            combat1\t1\t\r\n\
            emitter1\t\t\r\n\
            immortal1\t1\t0\r\n\
            blocked1\t1\t1\r\n";
        let mut files = HashMap::new();
        files.insert(MONSTATS, monstats.as_bytes().to_vec());
        files.insert(MONSTATS2, monstats2.as_bytes().to_vec());
        let c = MonsterCatalog::load(&Fake { files: files.clone(), exists: HashSet::new() }, DEFAULT_LANGUAGE);
        let combat = c.resolve_wire(0).unwrap();
        assert!((combat.killable, combat.selectable) == (true, true));
        let emitter = c.resolve_wire(1).unwrap();
        assert!((emitter.killable, emitter.selectable) == (false, false));
        let immortal = c.resolve_wire(2).unwrap();
        assert!((immortal.killable, immortal.selectable) == (false, true));
        let blocked = c.resolve_wire(3).unwrap();
        assert!((blocked.killable, blocked.selectable) == (true, false));
        let no_ms2 = c.resolve_wire(4).unwrap();
        assert!((no_ms2.killable, no_ms2.selectable) == (true, false));

        files.remove(MONSTATS2);
        let without_ms2 = MonsterCatalog::load(&Fake { files, exists: HashSet::new() }, DEFAULT_LANGUAGE);
        assert!(without_ms2.resolve_wire(0).unwrap().killable);
        assert!(!without_ms2.resolve_wire(0).unwrap().selectable);
    }
}
