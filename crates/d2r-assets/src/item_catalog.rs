//! classes UI1 item catalog: packet base item code -> installed item row, localized display name,
//! inventory art and inventory size. Root binds it to the live client (d2gs.rs); this module reads tables
//! and checks storage paths only. It renders nothing and opens no network connection.
//!
//! SOURCE (installed tables, read by column name so the column order does not matter):
//! - `data/global/excel/weapons.txt`, `armor.txt`, `misc.txt`: `code`, `name`, `namestr`, `type`, `type2`,
//!   `invwidth`, `invheight`, `invfile`, `uniqueinvfile`, `setinvfile`, `normcode` / `ubercode` / `ultracode`.
//!   Header checks covered weapons.txt and armor.txt. The copy checked lacked misc.txt.
//! - `data/global/excel/itemtypes.txt`: `Code`, `Equiv1`, `Equiv2` (type chains), `VarInvGfx`, `InvGfx1`..`InvGfx6`
//!   (alternate inventory pictures).
//! - `data/global/excel/uniqueitems.txt` (`index`, `*ID`, `code`, `invfile`) and `setitems.txt` (`index`, `*ID`,
//!   `item`, `invfile`). The wire row id is the compiled record index (D2MOO 2eef3a65 `ITEMS_DecodeItemBitstreamComplete`
//!   checks it against the record count; `DATATBLS_LoadSetItemsTxt` sets `wSetItemId` to the record index). STATIC,
//!   installed tables: the `*ID` column equals the record index, and the `Expansion` separator rows are not records
//!   (installed `uniqueitems.bin` holds 438 records for 439 text rows, `setitems.bin` 140 for 141, one `Expansion`
//!   row each). Without `*ID` the record index is counted the same way.
//! - `data/local/lng/strings/item-*.json`: arrays of `{ "Key", "<language>" }`; the first entry of a key wins
//!   (the same rule as d2r-bestiary `Strings`). Unique and set names use the row `index` as key. Mod files from [`namespaced_string_files`] are read first.
//! - `data/hd/items/items.json`: an array of `{ "<code>": { "asset": "<dir>/<stem>" } }`
//!   (the d2r-render weaponcast reader).
//! - `data/hd/items/uniques.json` and `sets.json`: arrays of `{ "<key>": { "normal", "uber", "ultra": "<dir>/<stem>" } }`.
//!   The key is the row `index` in snake case ([`hd_quality_key`]: a break before an upper-case letter that follows
//!   a lower-case one and before a digit that follows a letter, apostrophes dropped, other non-alphanumerics to `_`).
//!   STATIC check against an installed copy matched all 140 set rows and every unique row with a code except
//!   new rows absent from that JSON copy. After resolving `..` segments, all 1630 normal/uber/ultra paths matched
//!   the inventory of installed UI assets. Lookups normalize keys case-insensitively and try [`hd_quality_key`],
//!   flat lowercase, and (for `<namespace>:<local>` tokens) the unprefixed local forms; rows without a stored
//!   JSON sprite fall back to the base item's HD chain when stored.
//!
//! Art paths:
//! - Classic: `data/global/items/<invfile>.dc6`, as in the installed `inv1x2.dc6`.
//! - HD: `data/hd/global/ui/items/<weapon|armor|misc>/<asset>.sprite`, plus `.lowend.sprite`, with the folder of
//!   the base row's table (also for unique and set assets; `..` segments are resolved and may not leave the items
//!   folder). Checked against installed data: the items.json assets `body_part/brain|eye|fang|flag` (codes brz, eyz,
//!   fng, flg) match the stored `data/hd/global/ui/items/misc/body_part/*.sprite` files.
//!   `circlet/circlet` (ci0) and `axe/hand_axe` (hax) match installed assets under `armor/circlet/` and
//!   `weapon/<dir>/` respectively. A candidate is kept only when the storage index holds it for that item.
//!   Otherwise the art is [`Art::Unresolved`] and records the candidate.
//! - HD alternate pictures: `<asset><n>` with n = graphic index + 1, the `InvGfx<n>` number. STATIC (prep,
//!   installed items.json / itemtypes.txt / storage index, 2026-11-27): every base row of a `VarInvGfx` type has
//!   exactly `<asset>1..<asset><VarInvGfx>` stored next to the unsuffixed asset and no `<asset><VarInvGfx + 1>`
//!   (amu, vip `amulet` / `viper_amulet` 3; rin `ring` 5; cm1 / cm2 / cm3 / cs2 `charm_*` 3; jew, cjw
//!   `perfect_diamond` 6), and the one unique whose `invfile` is an alternate, Seraph's Hymn (`invamu2` = `InvGfx2`),
//!   has the asset `amulet/amulet2`. HYPOTHESIS until a retail capture: the client picks the same file.
//! - Frames, stacks and body slots: every installed HD item sprite has one frame (frame 0 is drawn); no installed
//!   picture depends on the stack quantity (no quantity variant is stored; `ITEMS_GetVarInvGfxString` takes no
//!   quantity) or on the body slot (the slot widgets name only a background and `gemSocketFilename`).
//!
//! Picture of one item INSTANCE ([`ItemCatalog::packet_icon`], quality, row and graphic index are instance data from
//! the packet, never part of the base row):
//! - LEGACY order (classic): the unique / set row `invfile`, then the base `uniqueinvfile` / `setinvfile`, then the
//!   alternate picture by graphic index (`ITEMS_GetVarInvGfxString` clamps the index to `0..VarInvGfx`), then the base
//!   `invfile`.
//! - HD: an identified row takes its json asset for the base code's tier (normal / uber / ultra by `normcode` /
//!   `ubercode` / `ultracode`); a row without its own `invfile` whose asset is the base asset of an alternate-picture
//!   type uses the alternate by graphic index (Seraph's Hymn has `invfile` `invamu2` and asset `amulet/amulet2`, the
//!   other unique and set amulets have no `invfile` and asset `amulet/amulet`).
//! - When an identified unique / set record has no JSON entry, an unresolved tier, or an HD sprite absent from
//!   storage, HD falls back to the base item's HD chain (alternate by graphic index for `VarInvGfx` types, or the
//!   base `items.json` sprite when stored), covering records without unique overrides (including Sunder Charms
//!   426–437) generically.
//! - Without a row record (unidentified, `no row` 4095, or a row index outside the installed table) the client has
//!   only the base row: classic keeps the base `uniqueinvfile` / `setinvfile`, HD takes the base chain (the items.json
//!   asset, or the alternate by graphic index). Sources: the row is sent only for an identified item (D2MOO
//!   `ITEMS_DecodeItemBitstreamComplete` reads `dwFileIndex` only with `IFLAG_IDENTIFIED` or a save header, and sets
//!   an index outside the table to -1); the unique / set picture is client side and needs that record (community, The
//!   Phrozen Keep forum t=62301); `uniqueinvfile` / `setinvfile` are legacy-view columns whose HD use is only the
//!   uniques.json / sets.json entry of the row (community D2R data guide, locbones.github.io/D2R_DataGuide); STATIC:
//!   items.json is the only installed base-keyed HD picture map and no HD `*u` / `*s` sprite is stored. HYPOTHESIS
//!   until a retail capture of an unidentified unique / set item. Undecoded rows and rows of another base keep the
//!   HD picture UNRESOLVED (the real client would know the row).
//!
//! UNRESOLVED, kept as such, never guessed: a graphic index that was not decoded, an undecoded row or a row of
//! another base, and any item whose resolved and fallback HD sprites are absent from storage.
//!
//! Name of one item INSTANCE ([`ItemCatalog::instance_name`]; the ids are instance data from the packet):
//! - Magic affixes: `magicsuffix.txt`, `magicprefix.txt`, `automagic.txt` (`Name`), one record list in that order
//!   without the `Expansion` rows (D2MOO 2eef3a65 `ItemsTbls.cpp` magic affix loader; installed `.bin` record counts
//!   785 / 721 / 44 for 786 / 722 / 44 text rows). `DATATBLS_GetMagicAffixTxtRecord(n)` is record n-1. The item
//!   serializer writes the prefix minus the suffix count and the decoder adds it back (`Items.cpp`
//!   `ITEMS_DecodeItemBitstreamComplete`), so a wire prefix p is magicprefix record p-1 (past the prefixes: automagic,
//!   a wrong slot) and a wire suffix s is magicsuffix record s-1; 0 = none.
//! - Rare names: `raresuffix.txt` then `rareprefix.txt` (`name`), id n = record n-1 (`DATATBLS_GetRareAffixTxtRecord`),
//!   with no offset on the wire: a rare prefix id lies past the suffix records. Rare and crafted share the fields.
//! - Runewords: the 16-bit wire value is the runes.txt record's `wStringId`, the string index of its `Name` key
//!   (D2MOO `ItemsTbls.cpp` runes loader: `D2LANG_GetTblIndex(szName)`; `Items.cpp`: the serializer writes it in 16
//!   bits, the decoder reads it back). Stock string indices: string.tbl from 0, patchstring.tbl +10000,
//!   expansionstring.tbl +20000 (D2MOO `StringIds.h`, the classic index enum, highest index 22817). VERIFIED for the
//!   installed strings: 169 of the 181 runes.txt `Name` keys are in that enum with the same `id` as in item-runes.json
//!   (`Runeword1` 20507, `Runeword22` 10910, `Runeword170` 20675; no difference). The other 12 (`Runeword171` ..
//!   `Runeword182`, ids 27360..27367, 27650..27652, 27974) came after 1.14d: their id is the installed table's, with
//!   no stock evidence, so their name is PROVISIONAL ([`InstanceName::Provisional`]), never final. A capture of a
//!   runeword item is still pending.
//! - Low quality: `lowqualityitems.txt` record = the 3-bit file index, 0-based (`DATATBLS_GetLowQualityItemsTxtRecord`;
//!   HYPOTHESIS that the name uses this index). Superior: the `Hiquality` string.
//! - Strings: the item string files above, then `ui.json` and `monsters.json` for keys absent there (installed rare
//!   names `strap`, `crusher`, `scarab`, `GhoulRI`, `Wraithra`, `Fiendra` live only there). Keys match exactly: 8
//!   installed automagic names (`of Shadows`, ...) have no such key and stay UNRESOLVED (`Of Darkness` differs in case).
//! - Composition (`ui.json`): `MagicFormat` (prefix, base, suffix), `ItemNameMagicFormatPrefixOnly` (prefix, base),
//!   `ItemNameMagicFormatSuffixOnly` (base, suffix), `RareFormat` (prefix, suffix; the base name goes under it, as for
//!   a runeword), `HiqualityFormat` / `LowqualityFormat` (affix, base); placeholders `%0`..`%9`. The format keys
//!   have their stock ids (`StringIds.h` and installed json: `MagicFormat` 1714, `RareFormat` 1718, `HiqualityFormat`
//!   1711, `LowqualityFormat` 1712, `Hiquality` 1727; the two one-affix forms are D2R-only, 26775 / 26776).
//!   HYPOTHESIS: argument order from the enUS forms (`%0 %1 %2`) and the reordering of other languages
//!   (`a0n1:%1 %0 %2`).
//! - Owner names ([`ItemCatalog::ear_name`], [`ItemCatalog::personalized_name`]; the name bytes are the packet's ear
//!   or personalized name): the possessive `PlayerNameOnItemstring` (`%s's`, stock 10087) fills `%s` with the
//!   owner; `PlayerNameOnItemstringX` (`%s'`, stock 10088) is taken for a name ending in s, the apostrophe-only form
//!   of the installed enUS / deDE / esMX tables. That selection is not confirmed: such a name is PROVISIONAL, except
//!   where both forms are the same text (the other ten installed languages: `de %s`, `%sの`, ...). An ear is
//!   `PlayerBodyPartFormat` (stock 1717, `%0 %1`; frFR `a0n1:%1 %0`, "Oreille de ...") with the possessive and the
//!   base name. HYPOTHESIS from the key name, like the other formats. A personalized item puts the possessive with
//!   its own name line through the same format. No other owner format is installed, but no source names it, so a
//!   personalized name is always PROVISIONAL. UNRESOLVED: name bytes that are not text, empty or with format
//!   characters, a possessive without exactly one `%s`, a format not read.
//! - Owner shape: where the installed strings disagree with that composition, an otherwise final ear name is
//!   PROVISIONAL with a note. Three cases are in the installed tables:
//!   - a possessive with space around the owner (plPL ` (%s)` under `%0 %1`: " (Rival) Ucho");
//!   - a possessive that reads on the other side of its noun from where the format puts it (esMX `%s's` under
//!     `a0n1:%1 %0`: "Oreja Rival's");
//!   - a joint that doubles a character under a format without a space (jaJP `%sの` + `の耳` under `%0%1`:
//!     "Rivalのの耳").
//!
//!   enUS, deDE, esES, frFR, itIT, ptBR, ruRU (`<%s>`), koKR, zhCN and zhTW (`%0 %1`: "Rival的 耳朵") pass these checks.
//! - Gender agreement, NOT VERIFIED from a stock or public source: the local stock 1.14 installers are enUS (tables
//!   without agreement), D2MOO's D2Lang is a stub, and no public format document describes it. The rule is read from
//!   the installed tables, consistent in all eight languages that use it (deDE esES esMX frFR itIT plPL ptBR ruRU): a
//!   format header `a<A>n<N>:` makes argument A agree with argument N; a noun carries at most one marker, leading
//!   (`[fs]Handaxt`; rare suffixes are nouns: `[fs]Brut`), an adjective one variant per marker
//!   (`[ms]robuster[fs]robuste[ns]robustes`). The noun's marker picks the adjective's variant; both markers are
//!   dropped. A name that selects an adjective variant is PROVISIONAL. An invariant rare prefix with one marked
//!   noun in the installed `a0n1` format needs no selection (e.g. frFR `Morsure de la bête`). The separate rare,
//!   crafted and runeword base line likewise uses the sole visible form of a single-marked base name.
//!   UNRESOLVED: a marked adjective with an unmarked noun (installed
//!   deDE: 132 base names without a marker, `Kolossschwert`, ...) or without the noun's variant (16 plPL prefixes lack
//!   `[nl]`), markers outside the pair or under a format without a header, any other header form. esES
//!   `ItemNameMagicFormatSuffixOnly` (`a0n1:%1 %0`) makes the marked base agree with an unmarked suffix: UNRESOLVED.
//! - UNRESOLVED, never a base name passed off as final: a table, string or format not read, an id outside its
//!   table, a record of the wrong table in a slot, tempered names (their table is not identified).
//!
//! Fields after the name of one item INSTANCE ([`ItemCatalog::tail_tables`], [`ItemEntry::socket_total`]; the client
//! item parser decodes them with these facts):
//! - Writer order (D2MOO 2eef3a65 `Items.cpp` `ITEMS_SerializeItemComplete`, client form): type `armo` -> armor
//!   class, maximum durability, durability only when the maximum is not 0; else `weap` -> the two durabilities; else
//!   `gold` -> the amount; items table `stackable` (`ITEMS_CheckIfStackable`) -> 9-bit quantity; flag socketed ->
//!   socket count; then, identified only, the stat lists. A stat's width is its itemstatcost.txt `Save Bits`, its
//!   value is written plus `Save Add` (`armorclass` 31, `durability` 72, `maxdurability` 73, `item_numsockets` 194;
//!   looked up by `*ID` and checked against `Stat`). Installed: 11 / 10, 9 / 0, 8 / 0, 4 / 0.
//! - Socket total: the reader (`ITEMS_DecodeItemBitstreamComplete`) clamps the written count to 1 ..
//!   min(`invwidth` x `invheight`, 6, `ITEMS_GetMaxSockets`); an item with inventory area 0 keeps no socket stat (0).
//!   `ITEMS_GetMaxSockets`: the itemtypes row of `type` (not `type2`): its first maximum up to item level 25, the
//!   second up to 40, the third above (1.14d constants and columns `MaxSock1` / `MaxSock25` / `MaxSock40`; installed
//!   `MaxSockets1..3` with `MaxSocketsLevelThreshold1` / `2`, 25 / 40 on every row, used when present), capped by
//!   the items `gemsockets`.
//! - UNRESOLVED, never defaulted: a table, column or cell that is missing or not a number (an empty number cell is 0,
//!   as the game's table loader reads it, except a level threshold and `Save Bits`).
//! - Maxima for the tooltip ([`ItemEntry::durability_row`], [`ItemCatalog::stats_with_op_target`]):
//!   `ITEMS_HasDurability` needs items `nodurability` 0 and `durability` not 0, then a total maximum durability above
//!   0 and `item_indesctructible` at most 0. A stat's total (`STATLIST_GetTotalStatValue_Layer0`) also applies the
//!   `op` of every itemstatcost.txt row that names it in `op stat1`..`op stat3` (installed:
//!   `item_maxdurability_percent` -> `maxdurability`). `ITEMS_GetTotalMaxStack` = `maxstack` + `item_extra_stack`.

use std::collections::HashMap;

pub const WEAPONS: &str = "data/global/excel/weapons.txt";
pub const ARMOR: &str = "data/global/excel/armor.txt";
pub const MISC: &str = "data/global/excel/misc.txt";
pub const ITEMTYPES: &str = "data/global/excel/itemtypes.txt";
pub const UNIQUEITEMS: &str = "data/global/excel/uniqueitems.txt";
pub const SETITEMS: &str = "data/global/excel/setitems.txt";
pub const ITEMS_JSON: &str = "data/hd/items/items.json";
pub const UNIQUES_JSON: &str = "data/hd/items/uniques.json";
pub const SETS_JSON: &str = "data/hd/items/sets.json";
/// String tables searched in this order for an item's name key. Missing files are skipped and listed
/// in [`ItemCatalog::missing`].
pub const STRING_FILES: [&str; 3] = [
    "data/local/lng/strings/item-names.json",
    "data/local/lng/strings/item-runes.json",
    "data/local/lng/strings/item-nameaffixes.json",
];
pub const DEFAULT_LANGUAGE: &str = "enUS";
pub const MAGICSUFFIX: &str = "data/global/excel/magicsuffix.txt";
pub const MAGICPREFIX: &str = "data/global/excel/magicprefix.txt";
pub const AUTOMAGIC: &str = "data/global/excel/automagic.txt";
pub const RARESUFFIX: &str = "data/global/excel/raresuffix.txt";
pub const RAREPREFIX: &str = "data/global/excel/rareprefix.txt";
pub const LOWQUALITYITEMS: &str = "data/global/excel/lowqualityitems.txt";
pub const RUNES: &str = "data/global/excel/runes.txt";
pub const GEMS: &str = "data/global/excel/gems.txt";
pub const ITEMSTATCOST: &str = "data/global/excel/itemstatcost.txt";
/// itemstatcost.txt ids of the stats written between an item's name and its stat lists (D2MOO `STAT_*`).
pub const STAT_ARMORCLASS: u16 = 31;
pub const STAT_DURABILITY: u16 = 72;
pub const STAT_MAXDURABILITY: u16 = 73;
pub const STAT_ITEM_NUMSOCKETS: u16 = 194;
/// itemstatcost.txt ids of the stats the tooltip maxima read (D2MOO `STAT_ITEM_INDESCTRUCTIBLE`,
/// `STAT_ITEM_EXTRA_STACK`).
pub const STAT_ITEM_INDESCTRUCTIBLE: u16 = 152;
pub const STAT_ITEM_EXTRA_STACK: u16 = 254;
/// Compact item tail stat, sent when both items-table quest fields are set.
const STAT_QUESTITEMDIFFICULTY: u16 = 356;
/// (`*ID`, `Stat`) of the stats above.
const TAIL_STATS: [(u16, &str); 4] = [
    (STAT_ARMORCLASS, "armorclass"),
    (STAT_DURABILITY, "durability"),
    (STAT_MAXDURABILITY, "maxdurability"),
    (STAT_ITEM_NUMSOCKETS, "item_numsockets"),
];
/// `ITEMS_GetMaxSockets` item level bounds in 1.14d, used when itemtypes.txt has no threshold columns.
const SOCKET_LEVELS_114D: [u8; 2] = [25, 40];
/// Further string files, searched after [`STRING_FILES`] only for the keys the instance-name tables need (name
/// formats; rare names keyed into ui.json / monsters.json). Missing files are skipped and listed.
pub const NAME_STRING_FILES: [&str; 2] = ["data/local/lng/strings/ui.json", "data/local/lng/strings/monsters.json"];
const MAGIC_FORMAT: &str = "MagicFormat";
const MAGIC_PREFIX_ONLY: &str = "ItemNameMagicFormatPrefixOnly";
const MAGIC_SUFFIX_ONLY: &str = "ItemNameMagicFormatSuffixOnly";
const RARE_FORMAT: &str = "RareFormat";
const HIQUALITY_FORMAT: &str = "HiqualityFormat";
const LOWQUALITY_FORMAT: &str = "LowqualityFormat";
const HIQUALITY: &str = "Hiquality";
/// The highest string index of the stock string tables (D2MOO `StringIds.h`, module doc). A runeword string id
/// past it is not a stock 1.14d id.
const LAST_STOCK_STRING_ID: u16 = 22817;
/// An owner name in its possessive form (`%s`; stock 10087 / 10088, the second for a name ending in s).
const PLAYER_NAME_ON_ITEM: &str = "PlayerNameOnItemstring";
const PLAYER_NAME_ON_ITEM_X: &str = "PlayerNameOnItemstringX";
/// Owner possessive + body part (`%0 %1`, stock 1717): an ear.
const PLAYER_BODY_PART_FORMAT: &str = "PlayerBodyPartFormat";
const RUNE_QUOTE: &str = "RuneQuote";
const NAME_KEYS: [&str; 11] = [
    RUNE_QUOTE,
    MAGIC_FORMAT,
    MAGIC_PREFIX_ONLY,
    MAGIC_SUFFIX_ONLY,
    RARE_FORMAT,
    HIQUALITY_FORMAT,
    LOWQUALITY_FORMAT,
    HIQUALITY,
    PLAYER_NAME_ON_ITEM,
    PLAYER_NAME_ON_ITEM_X,
    PLAYER_BODY_PART_FORMAT,
];

/// The 3 or 4 character base item code from an item packet. This is the item TYPE, never one item.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemCode(String);

impl ItemCode {
    /// Packet bytes, space- or NUL-padded (`"hax "`). `None` when the code is empty or not ASCII.
    pub fn from_wire(bytes: &[u8]) -> Option<Self> {
        let s = std::str::from_utf8(bytes).ok()?;
        Self::new(s)
    }
    pub fn new(code: &str) -> Option<Self> {
        let t = code.trim_matches(|c: char| c == ' ' || c == '\0');
        (!t.is_empty() && t.len() <= 4 && t.bytes().all(|b| b.is_ascii_graphic())).then(|| Self(t.to_ascii_lowercase()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The server's instance id of one item unit (the packet unit GUID). Distinct from [`ItemCode`]: two
/// Hand Axes share the code `hax` and have different ids. The catalog never keys by it; the live client
/// keeps the id -> [`ItemCode`] map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ServerItemId(pub u32);

/// The unique or set row an item instance names on the wire. Instance data: never stored on [`ItemEntry`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WireRow {
    /// The field was not decoded (packet ended early, or quality not unique / set).
    #[default]
    NotDecoded,
    /// Not on the wire: the item is not identified.
    NotSent,
    /// The server sent "no row" (4095).
    NoRow,
    /// Record index in uniqueitems.txt (quality 7) or setitems.txt (quality 5).
    Row(u16),
}

/// Item packet fields the catalog consumes, all of one item INSTANCE. Each field that was not decoded stays
/// `None` / [`WireRow::NotDecoded`], and the catalog then reports UNRESOLVED for what depends on it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ItemWire {
    pub id: Option<ServerItemId>,
    pub code: Option<ItemCode>,
    /// Item quality (classic numbering: 1 low, 2 normal, 3 superior, 4 magic, 5 set, 6 rare, 7 unique,
    /// 8 crafted, 9 tempered).
    pub quality: Option<u8>,
    /// Alternate picture index (the wire's inventory graphic; 0-based into InvGfx1..).
    pub gfx_index: Option<u8>,
    pub row: WireRow,
}

/// Which installed table a name-part record belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AffixTable {
    MagicSuffix,
    MagicPrefix,
    AutoMagic,
    RareSuffix,
    RarePrefix,
    LowQuality,
}

/// One magic affix, rare name or low-quality record: the name part only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AffixEntry {
    pub table: AffixTable,
    /// Record index inside its own table (0-based; `Expansion` separator rows are not records).
    pub row: u16,
    /// `Name` (`name` in the rare tables): the string key.
    pub key: String,
    /// Localized text; `None` = UNRESOLVED (empty key, or the key is in no string file read).
    pub display_name: Option<String>,
}

/// One runes.txt record, found by the string id an item packet carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunewordEntry {
    /// The string-table `id` of the record's `Name` key: the 16-bit wire value.
    pub string_id: u16,
    /// runes.txt record index (0-based).
    pub row: u16,
    /// `Name` column (`Runeword1`, ...).
    pub key: String,
    pub display_name: Option<String>,
}

/// One parsed `runes.txt` recipe row for socket-order matching without requiring a numeric string id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunewordRecipe {
    pub row: u16,
    pub key: String,
    pub display_name: Option<String>,
    pub complete: bool,
    pub itypes: Vec<String>,
    pub etypes: Vec<String>,
    pub runes: Vec<ItemCode>,
}

impl RunewordRecipe {
    pub fn display_name(&self) -> Option<&str> {
        self.display_name.as_deref()
    }
}

/// The name-bearing quality fields of one item INSTANCE, in wire numbering (decoded by the item packet reader).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WireNames {
    /// The quality data was not decoded (packet stopped before it, or no packet carried it yet).
    #[default]
    NotDecoded,
    /// Normal quality (or a compact item): no name ids; the base row's name is the item's name.
    Normal,
    /// Unique or set: named by its uniqueitems / setitems record ([`ItemCatalog::quality_row`]), not here.
    QualityRow,
    /// Magic, rare, crafted, tempered, unique or set quality without its ids: not identified.
    NotSent,
    /// Inferior (1) or superior (3): the 3-bit quality file index.
    FileIndex { quality: u8, index: u8 },
    /// Magic: the 11-bit prefix (counted from the first magicprefix record) and suffix; 0 = none.
    Magic { prefix: u16, suffix: u16 },
    /// Rare and crafted: the two rare name ids (1-based into raresuffix, then rareprefix).
    Rare { prefix: u16, suffix: u16 },
    /// Tempered: the two name ids (their table is not identified).
    Tempered { prefix: u16, suffix: u16 },
}

/// The runeword field of one item instance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WireRuneword {
    /// The flags are unknown, or the item has the runeword flag and the packet stopped before the id.
    #[default]
    NotDecoded,
    /// The item has no runeword flag.
    None,
    /// The 16-bit runeword string id.
    Id(u16),
}

/// The name of one item instance from its decoded fields ([`ItemCatalog::instance_name`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstanceName {
    /// A field that decides the name was not decoded: the base name is known, the final name is not.
    NotDecoded,
    /// The base row's name is the item's name (normal quality without a runeword).
    Base,
    /// Not identified: no name ids were sent; the client shows the base name with "Unidentified".
    Unidentified,
    /// The final name from installed tables. `base_name` is the localized base name drawn under it (rare,
    /// crafted, runeword); `None` when the name line contains the base name, or the base has no unambiguous text.
    Final { name: String, base_name: Option<String>, note: String },
    /// A name composed from installed tables by a rule without stock or public evidence (`note` says which: a runeword
    /// string id past the stock tables, gender agreement). Shown, but marked as not confirmed; never [`Self::Final`].
    Provisional { name: String, base_name: Option<String>, note: String },
    /// Identified, but a part did not resolve (named in the text). The base name is NOT the final name.
    Unresolved(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QualityKind {
    Unique,
    Set,
}

impl QualityKind {
    /// Classic quality number (7 unique, 5 set).
    pub fn quality(self) -> u8 {
        match self {
            Self::Unique => 7,
            Self::Set => 5,
        }
    }
    pub fn from_quality(quality: u8) -> Option<Self> {
        match quality {
            7 => Some(Self::Unique),
            5 => Some(Self::Set),
            _ => None,
        }
    }
    fn table(self) -> &'static str {
        match self {
            Self::Unique => UNIQUEITEMS,
            Self::Set => SETITEMS,
        }
    }
    fn json(self) -> &'static str {
        match self {
            Self::Unique => UNIQUES_JSON,
            Self::Set => SETS_JSON,
        }
    }
}

/// One uniqueitems.txt / setitems.txt record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QualityRowEntry {
    pub kind: QualityKind,
    /// Record index, the wire id.
    pub id: u16,
    /// `index` column; also the string key of the name.
    pub index: String,
    /// Localized name; `None` = UNRESOLVED.
    pub display_name: Option<String>,
    /// The base code the row applies to (`code` in uniqueitems, `item` in setitems); `None` for an empty cell.
    pub code: Option<ItemCode>,
    /// The row's own classic `invfile`; `None` for an empty cell.
    pub classic_icon: Option<Art>,
    /// uniques.json / sets.json key.
    pub hd_key: String,
    /// normal / uber / ultra; `None` when the json has no entry for the key.
    pub hd_tiers: Option<[TierArt; 3]>,
}

/// One json tier asset and its storage-checked sprites.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TierArt {
    pub asset: String,
    pub hd: Art,
    pub hd_lowend: Art,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemTable {
    Weapons,
    Armor,
    Misc,
}

impl ItemTable {
    pub fn path(self) -> &'static str {
        match self {
            Self::Weapons => WEAPONS,
            Self::Armor => ARMOR,
            Self::Misc => MISC,
        }
    }
    /// HD inventory sprite folder under `data/hd/global/ui/items/`.
    fn hd_dir(self) -> &'static str {
        match self {
            Self::Weapons => "weapon",
            Self::Armor => "armor",
            Self::Misc => "misc",
        }
    }
}

/// One inventory picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Art {
    /// The storage index holds `path`.
    Found { path: String },
    /// No usable picture. `candidate` is the path that was tried (absent from storage), `why` the reason.
    Unresolved { candidate: Option<String>, why: String },
}

impl Art {
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::Found { path } => Some(path),
            Self::Unresolved { .. } => None,
        }
    }
    fn unresolved(candidate: Option<String>, why: impl Into<String>) -> Self {
        Self::Unresolved { candidate, why: why.into() }
    }
}

/// HD and classic pictures of one item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Icon {
    /// The table field the picture came from (`invfile`, `uniqueinvfile`, `InvGfx2`, uniqueitems `invfile`, ...).
    pub source: String,
    pub classic: Art,
    pub hd: Art,
    pub hd_lowend: Art,
}

/// itemstatcost.txt `Save Bits` and `Save Add` of one stat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatSave {
    pub bits: u8,
    pub add: u32,
}

/// The save columns of one itemstatcost.txt row, for the client's stat list decoder
/// (`d2_items::item_stats::StatDef`). An empty number cell is 0 (`Save Bits` 0 = the stat is never saved);
/// a row with a cell that is not a number is left out (its stat stays unknown).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatDefRow {
    /// `*ID` (the row index when the table has no `*ID` column)
    pub id: u16,
    /// `Stat`
    pub name: String,
    pub save_bits: u8,
    pub save_add: i64,
    pub param_bits: u8,
    pub val_shift: u8,
}

/// The table facts of the fields between an item's name and its stat lists (module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TailTables {
    /// Type `armo`: armor class and durability.
    pub armor: bool,
    /// Type `weap` and not `armo`: durability.
    pub weapon: bool,
    /// Type `gold` and neither of the above: the amount.
    pub gold: bool,
    /// Items table `stackable`: the quantity.
    pub stackable: bool,
    pub armor_class: StatSave,
    pub max_durability: StatSave,
    pub durability: StatSave,
    pub sockets: StatSave,
}

/// itemtypes.txt socket maxima of one type row (by item level) and the item level bounds between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypeSockets {
    pub max: [u8; 3],
    pub levels: [u8; 2],
}

/// One resolved base item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemEntry {
    pub code: ItemCode,
    pub table: ItemTable,
    /// 0-based data row index in `table` (the header line is not counted).
    pub row: usize,
    pub type_code: String,
    pub type2_code: String,
    /// Every itemtypes.txt code reachable from `type` and `type2` through `Equiv1` / `Equiv2`, the two included
    /// (the `ITEMS_CheckItemTypeId` equivalence); empty when itemtypes.txt was not read.
    pub type_chain: Vec<String>,
    /// `name` column (the table's own English name).
    pub row_name: String,
    /// String key looked up: `namestr`, or `code` when `namestr` is empty.
    pub name_key: String,
    /// Localized name; `None` = UNRESOLVED (key absent from every loaded string table).
    pub display_name: Option<String>,
    /// Inventory cells (`invwidth` x `invheight`); `None` when a column is empty or not a number.
    pub inv_size: Option<(u8, u8)>,
    /// The row's `useable` flag (`ITEMS_CheckIfUseable` in D2MOO `source/D2Common/src/Items/Items.cpp` returns it;
    /// the server refuses the 0x20 use command without it). `None`: the table has no `useable` column or the cell
    /// is not a number. An empty cell is `Some(false)` (the game's table loader reads empty numbers as 0).
    pub useable: Option<bool>,
    /// The installed `hasinv` column that gates the socket rune description.
    pub has_inventory: Option<bool>,
    /// Localized `gems.txt letter` for this exact item code.
    pub rune_letter: Option<String>,
    /// Installed title condition for ordinary inventory hover.
    pub title_rule: ItemTitleRule,
    /// The installed row's `EventItem` flag. Missing column or invalid cell = unknown. An empty cell is false.
    pub event_item: Option<bool>,
    /// Items table `stackable` (`ITEMS_CheckIfStackable`): the wire carries a quantity. `None`: no column or not a
    /// number; an empty cell is `Some(false)`.
    pub stackable: Option<bool>,
    /// Items table `multibuy`: a Shift buy may ask the server to fill (C2S 0x32 bit 31). `None`: no column or not a
    /// number; an empty cell is `Some(false)`.
    pub multibuy: Option<bool>,
    /// Both `quest` and `questdiffcheck` are nonzero. `None` if presence cannot be determined.
    compact_quest_field: Option<bool>,
    /// `maxstack`, the quantity's base maximum. `None`: no column or not a number.
    pub max_stack: Option<u32>,
    /// `gemsockets`, the cap of `ITEMS_GetMaxSockets`. `None`: no column or not a number.
    pub gem_sockets: Option<u8>,
    /// The items-table half of `ITEMS_HasDurability`: `nodurability` is 0 and `durability` is not 0. `None`: a column
    /// is missing or not a number (an empty cell is 0).
    pub durability_row: Option<bool>,
    /// The itemtypes.txt socket columns of `type`; `None` when itemtypes.txt, the row or a cell is missing.
    pub type_sockets: Option<TypeSockets>,
    pub tier_codes: [String; 3],
    pub base_icon: Icon,
    /// `uniqueinvfile` / `setinvfile` of the base row (empty column = `None`).
    pub unique_icon: Option<Icon>,
    pub set_icon: Option<Icon>,
    /// itemtypes.txt `InvGfx1`..`InvGfx<VarInvGfx>` of this item's `type`; empty when VarInvGfx is 0. The HD side is
    /// the items.json asset with the suffix n (1-based), kept only when stored.
    pub alternates: Vec<Icon>,
    /// items.json `asset`; `None` when items.json has no entry for the code.
    pub hd_asset: Option<String>,
    /// The NPC item-service columns (D2Common `ITEMS_IsImbueable` / `ITEMS_IsPersonalizable`): items.txt `nameable`,
    /// `bitfield1`, `compactsave`, `quest` and the base type's itemtypes `Throwable`. None = the column is absent.
    pub services: ServiceColumns,
}

/// The items.txt / itemtypes.txt cells the NPC item services check (see [`ItemEntry::services`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServiceColumns {
    pub nameable: Option<bool>,
    pub bitfield1: Option<u32>,
    pub compact_save: Option<bool>,
    pub quest: Option<i64>,
    pub throwable: Option<bool>,
}

/// Title conditions from the installed item row. Unrecognized usage expressions select the default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ItemTitleRule {
    #[default]
    Default,
    Quest,
    QuestDifficulty { gold_on_match: bool },
    HellDesecrationRequired,
}

impl ItemEntry {
    /// Whether the item is of the itemtypes.txt code `code` (directly or through the equivalence chain).
    pub fn is_type(&self, code: &str) -> bool {
        self.type_chain.iter().any(|t| t == code)
    }

    /// `ITEMS_GetMaxSockets` at `item_level` (module doc); `None` when a table fact is missing.
    pub fn max_sockets(&self, item_level: u8) -> Option<u8> {
        let t = self.type_sockets?;
        let level = item_level.max(1);
        let by_level = if level > t.levels[1] {
            t.max[2]
        } else if level > t.levels[0] {
            t.max[1]
        } else {
            t.max[0]
        };
        Some(by_level.min(self.gem_sockets?))
    }

    /// The socket count the reader keeps for the written count `wire` (module doc): `Some(0)` for an item with
    /// inventory area 0 (no socket stat); `None` when a table fact is missing.
    pub fn socket_total(&self, wire: u8, item_level: u8) -> Option<u8> {
        let (w, h) = self.inv_size?;
        let area = u16::from(w) * u16::from(h);
        if area == 0 {
            return Some(0);
        }
        let cap = area.min(6).min(u16::from(self.max_sockets(item_level)?));
        Some(u16::from(wire).max(1).min(cap) as u8)
    }
}

/// The picture one item instance shows after quality, row and graphic index are applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PacketIcon {
    pub icon: Icon,
    /// What decided the picture, and what stayed UNRESOLVED.
    pub note: String,
    /// The unique / set record the picture came from.
    pub row: Option<(QualityKind, u16)>,
}

#[derive(Clone, Debug, Default)]
struct Tsv {
    cols: HashMap<String, usize>,
    rows: Vec<Vec<String>>,
}

impl Tsv {
    fn parse(bytes: &[u8]) -> Self {
        let text = String::from_utf8_lossy(bytes);
        let text = text.trim_start_matches('\u{feff}');
        let mut lines = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l));
        let mut cols = HashMap::new();
        for (i, c) in lines.next().unwrap_or("").split('\t').enumerate() {
            cols.entry(c.trim().to_string()).or_insert(i); // first column of a duplicated header wins
        }
        let rows = lines.filter(|l| !l.trim().is_empty()).map(|l| l.split('\t').map(|c| c.trim().to_string()).collect()).collect();
        Self { cols, rows }
    }
    fn get<'a>(&self, row: &'a [String], col: &str) -> &'a str {
        self.cols.get(col).and_then(|&i| row.get(i)).map(String::as_str).unwrap_or("")
    }
    fn has(&self, col: &str) -> bool {
        self.cols.contains_key(col)
    }
}

/// [`StatDefRow`]s of an itemstatcost.txt table; empty when a save column is missing.
fn stat_def_rows(t: &Tsv) -> Vec<StatDefRow> {
    if ["Stat", "Save Bits", "Save Add", "Save Param Bits", "ValShift"].iter().any(|c| !t.has(c)) {
        return Vec::new();
    }
    let with_id = t.has("*ID");
    let num = |r: &[String], col: &str| -> Option<i64> {
        match t.get(r, col) {
            "" => Some(0),
            v => v.parse::<i64>().ok(),
        }
    };
    let small = |r: &[String], col: &str| num(r, col).and_then(|v| u8::try_from(v).ok());
    t.rows
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            let r = r.as_slice();
            let id = if with_id { t.get(r, "*ID").parse::<u16>().ok()? } else { u16::try_from(i).ok()? };
            Some(StatDefRow {
                id,
                name: t.get(r, "Stat").to_owned(),
                save_bits: small(r, "Save Bits")?,
                save_add: num(r, "Save Add")?,
                param_bits: small(r, "Save Param Bits")?,
                val_shift: small(r, "ValShift")?,
            })
        })
        .collect()
}

/// (`*ID`, `op stat1`..`op stat3`) of every itemstatcost.txt row that names an op stat; `None` when an op stat column
/// is missing or such a row has no readable id (a target could be missed).
fn stat_op_rows(t: &Tsv) -> Option<Vec<(u16, [String; 3])>> {
    const COLS: [&str; 3] = ["op stat1", "op stat2", "op stat3"];
    if COLS.iter().any(|c| !t.has(c)) {
        return None;
    }
    let with_id = t.has("*ID");
    let mut out = Vec::new();
    for (i, r) in t.rows.iter().enumerate() {
        let targets = COLS.map(|c| t.get(r, c).to_owned());
        if targets.iter().all(String::is_empty) {
            continue;
        }
        let id = if with_id { t.get(r, "*ID").parse::<u16>().ok()? } else { u16::try_from(i).ok()? };
        out.push((id, targets));
    }
    Some(out)
}

/// The table adds stat 75 to the maximum durability as a percentage of the base maximum (`op` 1 or 13).
pub fn has_durability_percent_rule(bytes: &[u8]) -> bool {
    durability_percent_rule(&Tsv::parse(bytes))
}

fn durability_percent_rule(t: &Tsv) -> bool {
    const ROWS: [(u16, &str); 3] = [(73, "maxdurability"), (75, "item_maxdurability_percent"), (152, "item_indesctructible")];
    let id_col = if t.has("*ID") { "*ID" } else { "ID" };
    let columns = [id_col, "Stat", "op", "op stat1", "op stat2", "op stat3", "Save Param Bits", "ValShift"];
    let mut last_column = 0;
    for column in columns {
        let Some(&index) = t.cols.get(column) else { return false };
        last_column = last_column.max(index);
    }
    let mut seen = [false; 3];
    for row in &t.rows {
        if row.len() <= last_column { return false; }
        let cell = |c| t.get(row, c);
        let id = cell(id_col).parse::<u16>().ok();
        let targets = ["op stat1", "op stat2", "op stat3"].map(cell);
        if let Some(i) = ROWS.iter().position(|&(number, name)| id == Some(number) || cell("Stat") == name) {
            let (number, name) = ROWS[i];
            let number_cell = |col| match cell(col) {
                "" => Some(0),
                value => value.parse::<i32>().ok(),
            };
            if seen[i] || id != Some(number) || cell("Stat") != name
                || number_cell("Save Param Bits") != Some(0) || number_cell("ValShift") != Some(0)
            {
                return false;
            }
            if number == 75 {
                if !matches!(cell("op"), "1" | "13") || targets != ["maxdurability", "", ""] { return false; }
            } else if number_cell("op") != Some(0) || targets != ["", "", ""] {
                return false;
            }
            seen[i] = true;
        } else if targets.iter().any(|target| ROWS.iter().any(|(_, name)| target == name)) {
            // Another dependency on the writer can be absent from the installed table.
            return false;
        }
    }
    seen == [true; 3]
}

/// Packet base item code -> installed item rows, names and pictures. Built once per installed build.
pub struct ItemCatalog {
    entries: HashMap<ItemCode, ItemEntry>,
    uniques: HashMap<u16, QualityRowEntry>,
    sets: HashMap<u16, QualityRowEntry>,
    /// magicsuffix, magicprefix, automagic records in that order; empty unless all three were read.
    magic: Vec<AffixEntry>,
    /// The number of magicsuffix records (the wire offset of magic prefixes).
    magic_suffixes: usize,
    /// raresuffix then rareprefix records; empty unless both were read.
    rare: Vec<AffixEntry>,
    low_quality: Vec<AffixEntry>,
    runewords: HashMap<u16, RunewordEntry>,
    runeword_recipes: Vec<RunewordRecipe>,
    /// itemstatcost.txt save widths of [`TAIL_STATS`] that were found.
    stat_saves: HashMap<u16, StatSave>,
    /// Every readable itemstatcost.txt row's save columns ([`Self::stat_defs`]).
    stat_defs: Vec<StatDefRow>,
    /// (`*ID`, `op stat1`..`op stat3`) of every itemstatcost.txt row ([`Self::stats_with_op_target`]).
    stat_ops: Option<Vec<(u16, [String; 3])>>,
    /// The installed, unlayered maximum durability op 13 and its save units.
    pub durability_percent: bool,
    /// The name formats and the `Hiquality` string ([`NAME_KEYS`]) that were found.
    name_strings: HashMap<String, String>,
    /// Files that could not be read (path, error). A missing optional file is listed and skipped.
    missing: Vec<(String, String)>,
    language: String,
}

/// File access the catalog needs: read a storage file, and whether the storage index holds a path.
pub trait CatalogFiles {
    fn read(&self, rel: &str) -> Result<Vec<u8>, String>;
    fn contains(&self, rel: &str) -> bool;
    /// The namespaced string files ([`namespaced_string_files`]), lowest priority first; none without overlays.
    fn namespaced_strings(&self) -> Vec<String> {
        Vec::new()
    }
}

impl CatalogFiles for crate::gamefiles::GameFiles {
    fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
        crate::gamefiles::GameFiles::read(self, rel).map_err(|e| e.to_string())
    }
    fn contains(&self, rel: &str) -> bool {
        crate::gamefiles::GameFiles::contains(self, rel)
    }
    fn namespaced_strings(&self) -> Vec<String> {
        overlay_string_files(self)
    }
}

/// The folder whose subfolders hold a mod's own string files.
pub const NAMESPACED_STRINGS: &str = "data/local/lng/strings/";

/// The `data/local/lng/strings/<namespace>/<file>.json` paths among `paths`, sorted by lower-case path; a later file wins, as on the server.
pub fn namespaced_string_files<'a>(paths: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut files: Vec<String> = paths
        .into_iter()
        .map(|p| p.replace('\\', "/").to_ascii_lowercase())
        .filter(|p| {
            let Some(rest) = p.strip_prefix(NAMESPACED_STRINGS) else { return false };
            let mut parts = rest.split('/');
            matches!((parts.next(), parts.next(), parts.next()), (Some(ns), Some(file), None)
                if !ns.is_empty() && file.len() > 5 && file.ends_with(".json"))
        })
        .collect();
    files.sort_unstable();
    files.dedup();
    files
}

/// Extracts the lower-case `<namespace>` from `data/local/lng/strings/<namespace>/<file>.json`.
pub(crate) fn namespaced_string_namespace(path: &str) -> Option<String> {
    let normalized = path.replace('\\', "/").to_ascii_lowercase();
    let rest = normalized.strip_prefix(NAMESPACED_STRINGS)?;
    let (ns, file) = rest.split_once('/')?;
    (!ns.is_empty() && !file.contains('/') && !file.is_empty()).then(|| ns.to_string())
}

/// Strips an ASCII case-insensitive `d2r:` override prefix when a non-empty vanilla key follows.
pub(crate) fn strip_d2r_prefix(key: &str) -> Option<&str> {
    let (prefix, rest) = key.split_once(':')?;
    (prefix.eq_ignore_ascii_case("d2r") && !rest.is_empty()).then_some(rest)
}

/// Inserts a single namespaced record into a per-file map (first occurrence in the file wins).
pub(crate) fn insert_namespaced_key(dst: &mut HashMap<String, String>, ns: Option<&str>, key: &str, value: &str) {
    if let Some(plain) = strip_d2r_prefix(key) {
        dst.entry(plain.to_string()).or_insert_with(|| value.to_string());
        dst.entry(key.to_string()).or_insert_with(|| value.to_string());
    } else {
        dst.entry(key.to_string()).or_insert_with(|| value.to_string());
        if !key.contains(':')
            && let Some(ns) = ns
        {
            dst.entry(format!("{ns}:{key}")).or_insert_with(|| value.to_string());
        }
    }
}

/// Parses a namespaced mod string JSON file and overlays its keys onto `dst`, overwriting existing entries.
pub fn insert_namespaced_strings(dst: &mut HashMap<String, String>, path: &str, bytes: &[u8], language: &str) {
    let (entries, _) = parse_namespaced_strings(path, bytes, language);
    dst.extend(entries);
}

/// The namespaced string files the mounted overlays hold (storage keeps metadata folders there); overlays are already merged by priority.
pub fn overlay_string_files(files: &crate::gamefiles::GameFiles) -> Vec<String> {
    if !files.has_overlays() {
        return Vec::new();
    }
    namespaced_string_files(files.paths().filter(|p| files.overlay(p).is_some()))
}

impl ItemCatalog {
    /// The installed RuneQuote at both ends of a socket rune line. Some locales use an empty string.
    pub fn rune_quote(&self) -> Option<&str> {
        self.name_strings.get(RUNE_QUOTE).map(String::as_str)
    }

    /// Catalog of the active installed storage (`gamefiles::active()`), or `None` when no storage is open.
    pub fn from_active(language: &str) -> Option<Self> {
        crate::gamefiles::active().map(|g| Self::load(g, language))
    }

    /// Reads every table through `files`. Never fails: an unreadable file is listed in
    /// [`Self::missing`], and whatever depends on it resolves as UNRESOLVED.
    pub fn load(files: &dyn CatalogFiles, language: &str) -> Self {
        let mut missing = Vec::new();
        let mut read = |rel: &str| match files.read(rel) {
            Ok(b) => Some(b),
            Err(e) => {
                missing.push((rel.to_string(), e));
                None
            }
        };
        let tables: Vec<(ItemTable, Tsv)> =
            [ItemTable::Weapons, ItemTable::Armor, ItemTable::Misc].into_iter().filter_map(|t| read(t.path()).map(|b| (t, Tsv::parse(&b)))).collect();
        let itemtypes = read(ITEMTYPES).map(|b| Tsv::parse(&b)).unwrap_or_default();
        let statcost = read(ITEMSTATCOST).map(|b| Tsv::parse(&b));
        let stat_defs = statcost.as_ref().map(stat_def_rows).unwrap_or_default();
        let stat_ops = statcost.as_ref().and_then(stat_op_rows);
        let durability_percent = statcost.as_ref().is_some_and(durability_percent_rule);
        let stat_saves: HashMap<u16, StatSave> = statcost
            .as_ref()
            .map(|t| {
                let with_id = t.has("*ID");
                t.rows
                    .iter()
                    .enumerate()
                    .filter_map(|(i, r)| {
                        let id = if with_id { t.get(r, "*ID").parse::<u16>().ok()? } else { u16::try_from(i).ok()? };
                        let &(_, stat) = TAIL_STATS.iter().find(|(s, _)| *s == id)?;
                        if t.get(r, "Stat") != stat {
                            return None;
                        }
                        let bits = t.get(r, "Save Bits").parse::<u8>().ok()?;
                        let add = match t.get(r, "Save Add") {
                            "" if t.has("Save Add") => 0,
                            v => v.parse::<u32>().ok()?,
                        };
                        Some((id, StatSave { bits, add }))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let uniques = read(UNIQUEITEMS).map(|b| Tsv::parse(&b));
        let sets = read(SETITEMS).map(|b| Tsv::parse(&b));
        let assets = read(ITEMS_JSON).map(|b| parse_items_json(&b)).unwrap_or_default();
        let unique_assets = read(UNIQUES_JSON).map(|b| parse_tier_json(&b)).unwrap_or_default();
        let set_assets = read(SETS_JSON).map(|b| parse_tier_json(&b)).unwrap_or_default();
        // Namespaced mod files come first (last sorted file wins), then retail string tables.
        let (strings, string_ids): (Vec<HashMap<String, String>>, Vec<HashMap<String, u32>>) = files
            .namespaced_strings()
            .iter()
            .rev()
            .map(|p| (p.as_str(), true))
            .chain(STRING_FILES.into_iter().map(|p| (p, false)))
            .filter_map(|(p, namespaced)| {
                read(p).map(|b| if namespaced { parse_namespaced_strings(p, &b, language) } else { parse_strings(&b, language) })
            })
            .unzip();
        let lookup = |key: &str| strings.iter().find_map(|s| s.get(key).cloned());
        let gem_letters: HashMap<ItemCode, String> = read(GEMS)
            .map(|bytes| {
                let gems = Tsv::parse(&bytes);
                gems.rows.iter().filter_map(|row| {
                    let code = ItemCode::new(gems.get(row, "code"))?;
                    let key = gems.get(row, "letter");
                    if key.is_empty() {
                        return None;
                    }
                    let letter = lookup(key).filter(|value| !value.is_empty())?;
                    Some((code, letter))
                }).collect()
            })
            .unwrap_or_default();
        // Instance-name tables. The further string files are kept only for the keys the name tables ask for.
        let name_tables: Vec<Option<Tsv>> = [MAGICSUFFIX, MAGICPREFIX, AUTOMAGIC, RARESUFFIX, RAREPREFIX, LOWQUALITYITEMS, RUNES]
            .iter()
            .map(|p| read(p).map(|b| Tsv::parse(&b)))
            .collect();
        let extra: Vec<HashMap<String, String>> = NAME_STRING_FILES.iter().filter_map(|p| read(p).map(|b| parse_strings(&b, language).0)).collect();
        let lookup_name = |key: &str| lookup(key).or_else(|| extra.iter().find_map(|s| s.get(key).cloned()));
        let records = |t: &Tsv, col: &str| -> Vec<(u16, String)> {
            t.rows
                .iter()
                .map(|r| t.get(r, col))
                .filter(|k| *k != "Expansion") // separator row, not a record
                .enumerate()
                .map(|(i, k)| (u16::try_from(i).unwrap_or(u16::MAX), k.to_string()))
                .collect()
        };
        let affixes = |t: Option<&Tsv>, table: AffixTable| -> Option<Vec<AffixEntry>> {
            let t = t?;
            let col = if t.has("Name") { "Name" } else { "name" };
            Some(
                records(t, col)
                    .into_iter()
                    .map(|(row, key)| {
                        let display_name = if key.is_empty() { None } else { lookup_name(&key) };
                        AffixEntry { table, row, key, display_name }
                    })
                    .collect(),
            )
        };
        let (magic, magic_suffixes) = match (
            affixes(name_tables[0].as_ref(), AffixTable::MagicSuffix),
            affixes(name_tables[1].as_ref(), AffixTable::MagicPrefix),
            affixes(name_tables[2].as_ref(), AffixTable::AutoMagic),
        ) {
            (Some(s), Some(p), Some(a)) => {
                let n = s.len();
                ([s, p, a].concat(), n)
            }
            _ => (Vec::new(), 0),
        };
        let rare = match (affixes(name_tables[3].as_ref(), AffixTable::RareSuffix), affixes(name_tables[4].as_ref(), AffixTable::RarePrefix)) {
            (Some(s), Some(p)) => [s, p].concat(),
            _ => Vec::new(),
        };
        let low_quality = affixes(name_tables[5].as_ref(), AffixTable::LowQuality).unwrap_or_default();
        let mut runewords = HashMap::new();
        let mut runeword_recipes = Vec::new();
        if let Some(t) = name_tables[6].as_ref() {
            let mut row_count = 0u32;
            for r in &t.rows {
                let raw_key = t.get(r, "Name");
                if raw_key == "Expansion" {
                    continue;
                }
                let row = u16::try_from(row_count).unwrap_or(u16::MAX);
                row_count += 1;
                let key = raw_key.to_string();
                let display_name = lookup(&key);
                let complete = t.get(r, "complete").parse::<i64>().unwrap_or(0) != 0;
                let itypes: Vec<String> = ["itype1", "itype2", "itype3", "itype4", "itype5", "itype6"]
                    .iter()
                    .map(|col| t.get(r, col))
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
                    .collect();
                let etypes: Vec<String> = ["etype1", "etype2", "etype3"]
                    .iter()
                    .map(|col| t.get(r, col))
                    .filter(|v| !v.is_empty())
                    .map(str::to_string)
                    .collect();
                let mut runes = Vec::new();
                let mut valid_runes = true;
                let mut ended = false;
                for col in ["Rune1", "Rune2", "Rune3", "Rune4", "Rune5", "Rune6"] {
                    let cell = t.get(r, col);
                    if cell.is_empty() {
                        ended = true;
                        continue;
                    }
                    if ended {
                        valid_runes = false;
                        break;
                    }
                    match ItemCode::new(cell) {
                        Some(code) => runes.push(code),
                        None => valid_runes = false,
                    }
                }
                if valid_runes && !runes.is_empty() {
                    runeword_recipes.push(RunewordRecipe {
                        row,
                        key: key.clone(),
                        display_name: display_name.clone(),
                        complete,
                        itypes,
                        etypes,
                        runes,
                    });
                }
                let Some(&id) = string_ids.iter().find_map(|m| m.get(&key)) else { continue };
                let Ok(string_id) = u16::try_from(id) else { continue };
                runewords.entry(string_id).or_insert(RunewordEntry { string_id, row, key, display_name });
            }
        }
        let name_strings: HashMap<String, String> = NAME_KEYS.iter().filter_map(|k| lookup_name(k).map(|v| (k.to_string(), v))).collect();

        let type_gfx: HashMap<String, Vec<String>> = itemtypes
            .rows
            .iter()
            .filter_map(|r| {
                let code = itemtypes.get(r, "Code");
                let n: usize = itemtypes.get(r, "VarInvGfx").parse().unwrap_or(0);
                (!code.is_empty() && n > 0).then(|| (code.to_string(), (1..=n.min(6)).map(|i| itemtypes.get(r, &format!("InvGfx{i}")).to_string()).collect()))
            })
            .collect();
        // Socket columns: installed names with level bounds, else the 1.14d names with the 1.14d bounds.
        let max_cols =
            if itemtypes.has("MaxSockets1") { ["MaxSockets1", "MaxSockets2", "MaxSockets3"] } else { ["MaxSock1", "MaxSock25", "MaxSock40"] };
        let level_cols = ["MaxSocketsLevelThreshold1", "MaxSocketsLevelThreshold2"];
        let type_sockets: HashMap<String, TypeSockets> = itemtypes
            .rows
            .iter()
            .filter_map(|r| {
                let code = itemtypes.get(r, "Code");
                let cell = |col: &str, empty: Option<u8>| -> Option<u8> {
                    match itemtypes.get(r, col) {
                        _ if !itemtypes.has(col) => None,
                        "" => empty,
                        v => v.parse().ok(),
                    }
                };
                let max = [cell(max_cols[0], Some(0))?, cell(max_cols[1], Some(0))?, cell(max_cols[2], Some(0))?];
                let levels = if level_cols.iter().any(|c| itemtypes.has(c)) {
                    [cell(level_cols[0], None)?, cell(level_cols[1], None)?]
                } else {
                    SOCKET_LEVELS_114D
                };
                (!code.is_empty()).then(|| (code.to_string(), TypeSockets { max, levels }))
            })
            .collect();
        let throwable: HashMap<String, bool> = if itemtypes.has("Throwable") {
            itemtypes
                .rows
                .iter()
                .filter_map(|r| {
                    let code = itemtypes.get(r, "Code");
                    (!code.is_empty()).then(|| (code.to_string(), itemtypes.get(r, "Throwable").parse::<i64>().unwrap_or(0) != 0))
                })
                .collect()
        } else {
            HashMap::new()
        };
        let equiv: HashMap<String, [String; 2]> = itemtypes
            .rows
            .iter()
            .filter_map(|r| {
                let code = itemtypes.get(r, "Code");
                (!code.is_empty()).then(|| (code.to_string(), [itemtypes.get(r, "Equiv1").to_string(), itemtypes.get(r, "Equiv2").to_string()]))
            })
            .collect();
        let chain = |start: [&str; 2]| -> Vec<String> {
            let mut out: Vec<String> = Vec::new();
            let mut todo: Vec<String> = start.iter().filter(|c| !c.is_empty()).map(|c| c.to_string()).collect();
            while let Some(c) = todo.pop() {
                if out.contains(&c) {
                    continue;
                }
                if let Some(next) = equiv.get(&c) {
                    todo.extend(next.iter().filter(|n| !n.is_empty()).cloned());
                }
                out.push(c);
            }
            out
        };

        let mut entries = HashMap::new();
        for (table, tsv) in &tables {
            for (row, cells) in tsv.rows.iter().enumerate() {
                let Some(code) = ItemCode::new(tsv.get(cells, "code")) else { continue };
                if entries.contains_key(&code) {
                    continue; // first row of a code wins (weapons, then armor, then misc)
                }
                let get = |c: &str| tsv.get(cells, c).to_string();
                let namestr = get("namestr");
                let name_key = if namestr.is_empty() { code.as_str().to_string() } else { namestr };
                let hd_asset = assets.get(code.as_str()).cloned();
                let base_icon = icon(files, "invfile", &get("invfile"), Some((*table, hd_asset.as_deref())));
                let opt = |col: &str| {
                    let f = get(col);
                    (!f.is_empty()).then(|| icon(files, col, &f, None))
                };
                let type_code = get("type");
                let alternates = type_gfx
                    .get(&type_code)
                    .map(|v| {
                        v.iter()
                            .enumerate()
                            .map(|(i, f)| {
                                let alt = hd_asset.as_deref().map(|a| format!("{a}{}", i + 1));
                                icon(files, &format!("InvGfx{}", i + 1), f, Some((*table, alt.as_deref())))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let type2_code = get("type2");
                let type_chain = if equiv.is_empty() { Vec::new() } else { chain([&type_code, &type2_code]) };
                let size = match (get("invwidth").parse::<u8>(), get("invheight").parse::<u8>()) {
                    (Ok(w), Ok(h)) => Some((w, h)),
                    _ => None,
                };
                let useable = tsv.has("useable").then(|| get("useable")).and_then(|v| match v.as_str() {
                    "" => Some(false),
                    v => v.parse::<i64>().ok().map(|n| n != 0),
                });
                // A number cell: absent column = None, empty = 0 (the game's table loader), else the parsed value.
                let num = |col: &str| -> Option<i64> {
                    tsv.has(col).then(|| get(col)).and_then(|v| if v.is_empty() { Some(0) } else { v.parse::<i64>().ok() })
                };
                let stackable = num("stackable").map(|n| n != 0);
                let compact_quest_field = match (num("quest"), num("questdiffcheck")) {
                    (Some(0), _) | (_, Some(0)) => Some(false),
                    (Some(quest), Some(check)) if quest > 0 && check > 0 => Some(true),
                    _ => None,
                };
                let max_stack = num("maxstack").and_then(|n| u32::try_from(n).ok());
                let gem_sockets = num("gemsockets").and_then(|n| u8::try_from(n).ok());
                let durability_row = num("nodurability").zip(num("durability")).map(|(no, d)| no == 0 && d != 0);
                let type_sockets = type_sockets.get(&type_code).copied();
                let services = ServiceColumns {
                    nameable: num("nameable").or_else(|| num("Nameable")).map(|n| n != 0),
                    bitfield1: num("bitfield1").or_else(|| num("BitField1")).and_then(|n| u32::try_from(n).ok()),
                    compact_save: num("compactsave").map(|n| n != 0),
                    quest: num("quest"),
                    throwable: throwable.get(&type_code).copied(),
                };
                let entry = ItemEntry {
                    code: code.clone(),
                    table: *table,
                    row,
                    type_code,
                    type2_code,
                    type_chain,
                    row_name: get("name"),
                    display_name: lookup(&name_key),
                    name_key,
                    inv_size: size,
                    useable,
                    has_inventory: num("hasinv").map(|value| value != 0),
                    rune_letter: gem_letters.get(&code).cloned(),
                    title_rule: match (num("quest"), compact_quest_field) {
                        (Some(quest), Some(false)) if quest > 0 && code.as_str() != "leg" => ItemTitleRule::Quest,
                        (Some(quest), Some(true)) if quest > 0 =>
                            ItemTitleRule::QuestDifficulty { gold_on_match: code.as_str() != "leg" },
                        _ if get("UsageConditionCalc").trim().trim_matches('"')
                            == "(cond('IsDesecratedZonesEnabled')?cond('Difficulty',hell):0)" =>
                            ItemTitleRule::HellDesecrationRequired,
                        _ => ItemTitleRule::Default,
                    },
                    event_item: num("EventItem").map(|n| n != 0),
                    stackable,
                    multibuy: num("multibuy").map(|n| n != 0),
                    compact_quest_field,
                    max_stack,
                    gem_sockets,
                    durability_row,
                    type_sockets,
                    tier_codes: [get("normcode"), get("ubercode"), get("ultracode")],
                    base_icon,
                    unique_icon: opt("uniqueinvfile"),
                    set_icon: opt("setinvfile"),
                    alternates,
                    hd_asset,
                    services,
                };
                entries.insert(code, entry);
            }
        }
        let quality_rows = |kind: QualityKind, entries: &HashMap<ItemCode, ItemEntry>| -> HashMap<u16, QualityRowEntry> {
            let (tsv, json, code_col) = match kind {
                QualityKind::Unique => (uniques.as_ref(), &unique_assets, "code"),
                QualityKind::Set => (sets.as_ref(), &set_assets, "item"),
            };
            let Some(t) = tsv else { return HashMap::new() };
            let with_id = t.has("*ID");
            let mut out = HashMap::new();
            let mut record = 0u32;
            for r in &t.rows {
                let index = t.get(r, "index");
                if index == "Expansion" {
                    continue; // separator row, not a record
                }
                let raw_id = if with_id { t.get(r, "*ID") } else { "" };
                let id = if raw_id.is_empty() { u16::try_from(record).ok() } else { raw_id.parse::<u16>().ok() };
                record += 1;
                let Some(id) = id else { continue };
                let code = ItemCode::new(t.get(r, code_col));
                let invfile = t.get(r, "invfile");
                let classic_icon = (!invfile.is_empty()).then(|| icon(files, "invfile", invfile, None).classic);
                let table = code.as_ref().and_then(|c| entries.get(c)).map(|e| e.table);
                let (hd_key, hd_tiers) = match lookup_quality_hd_tiers(json, index) {
                    Some((matched_key, assets)) => {
                        let tiers = assets.clone().map(|asset| {
                            let (hd, hd_lowend) = match table {
                                Some(table) => hd_art(files, table, &asset),
                                None => {
                                    let why = "row base code not in the item tables (HD folder unknown)";
                                    (Art::unresolved(None, why), Art::unresolved(None, why))
                                }
                            };
                            TierArt { asset, hd, hd_lowend }
                        });
                        (matched_key, Some(tiers))
                    }
                    None => (hd_quality_key(index), None),
                };
                out.entry(id).or_insert(QualityRowEntry {
                    kind,
                    id,
                    index: index.to_string(),
                    display_name: lookup(index),
                    code,
                    classic_icon,
                    hd_key,
                    hd_tiers,
                });
            }
            out
        };
        let uniques = quality_rows(QualityKind::Unique, &entries);
        let sets = quality_rows(QualityKind::Set, &entries);
        Self {
            uniques,
            sets,
            magic,
            magic_suffixes,
            rare,
            low_quality,
            runewords,
            runeword_recipes,
            stat_saves,
            stat_defs,
            stat_ops,
            durability_percent,
            name_strings,
            entries,
            missing,
            language: language.to_string(),
        }
    }

    pub fn resolve(&self, code: &ItemCode) -> Option<&ItemEntry> {
        self.entries.get(code)
    }
    pub fn resolve_wire(&self, wire_code: &[u8]) -> Option<&ItemEntry> {
        ItemCode::from_wire(wire_code).and_then(|c| self.entries.get(&c))
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    /// itemstatcost.txt `Save Bits` / `Save Add` of stat `id`; read for the four stats of the module doc only.
    pub fn stat_save(&self, id: u16) -> Option<StatSave> {
        self.stat_saves.get(&id).copied()
    }

    /// Every readable itemstatcost.txt row's save columns, for the stat lists of an identified item (empty when the
    /// table or one of its columns `Stat`, `Save Bits`, `Save Add`, `Save Param Bits`, `ValShift` is missing).
    pub fn stat_defs(&self) -> &[StatDefRow] {
        &self.stat_defs
    }

    /// The `*ID`s of the itemstatcost.txt rows that name `stat` in `op stat1`..`op stat3`: their `op` changes its
    /// total. `None`: the table or an op stat column is missing, or a row naming an op stat has no readable id.
    pub fn stats_with_op_target(&self, stat: &str) -> Option<Vec<u16>> {
        Some(self.stat_ops.as_ref()?.iter().filter(|(_, t)| t.iter().any(|s| s == stat)).map(|(id, _)| *id).collect())
    }

    /// The table facts the client item parser needs for the fields after an item's name (module doc). `Err`: what
    /// is missing; the fields stay UNRESOLVED.
    pub fn tail_tables(&self, entry: &ItemEntry) -> Result<TailTables, String> {
        if entry.type_chain.is_empty() {
            return Err("itemtypes.txt not read".to_owned());
        }
        let Some(stackable) = entry.stackable else {
            return Err(format!("{} has no readable stackable cell for {}", entry.table.path(), entry.code.as_str()));
        };
        let save = |id: u16| self.stat_save(id).ok_or_else(|| format!("{ITEMSTATCOST} stat {id}: no readable Save Bits"));
        let armor = entry.is_type("armo");
        let weapon = !armor && entry.is_type("weap");
        Ok(TailTables {
            armor,
            weapon,
            gold: !armor && !weapon && entry.is_type("gold"),
            stackable,
            armor_class: save(STAT_ARMORCLASS)?,
            max_durability: save(STAT_MAXDURABILITY)?,
            durability: save(STAT_DURABILITY)?,
            sockets: save(STAT_ITEM_NUMSOCKETS)?,
        })
    }

    /// Stat layout for the headerless compact quest field, when the packet is compact.
    /// `Ok(None)` is table-confirmed absence; `Err` leaves the field undecoded.
    /// The installed quest stat is unlayered and uses save units directly.
    pub fn compact_quest_save(&self, entry: &ItemEntry) -> Result<Option<StatSave>, &'static str> {
        match entry.compact_quest_field {
            Some(false) => return Ok(None),
            Some(true) => {}
            None => return Err("item quest / questdiffcheck unresolved"),
        }
        if entry.type_chain.is_empty() || entry.is_type("gold") {
            return Err("compact quest field requires a resolved non-gold item type");
        }
        let row = self.stat_defs.iter().find(|row| row.id == STAT_QUESTITEMDIFFICULTY)
            .filter(|row| {
                row.name == "questitemdifficulty" && row.param_bits == 0 && row.val_shift == 0
                    && (1..=32).contains(&row.save_bits)
            })
            .ok_or("itemstatcost.txt stat 356 layout unresolved")?;
        let add = u32::try_from(row.save_add).map_err(|_| "itemstatcost.txt stat 356 Save Add unresolved")?;
        Ok(Some(StatSave { bits: row.save_bits, add }))
    }

    pub fn missing(&self) -> &[(String, String)] {
        &self.missing
    }
    pub fn language(&self) -> &str {
        &self.language
    }

    /// A unique or set record by wire id.
    pub fn quality_row(&self, kind: QualityKind, id: u16) -> Option<&QualityRowEntry> {
        match kind {
            QualityKind::Unique => self.uniques.get(&id),
            QualityKind::Set => self.sets.get(&id),
        }
    }

    /// A magic affix record by its 1-based index into the magicsuffix, magicprefix and automagic records in that
    /// order (`DATATBLS_GetMagicAffixTxtRecord`); `None` for 0, past the end, or when one of the three was not read.
    pub fn magic_affix(&self, index: u16) -> Option<&AffixEntry> {
        usize::from(index).checked_sub(1).and_then(|i| self.magic.get(i))
    }

    /// The record a magic PREFIX field names: the wire value counts from the first magicprefix record (the
    /// serializer subtracts the suffix count, the decoder adds it back); 0 = no prefix.
    pub fn magic_prefix(&self, wire: u16) -> Option<&AffixEntry> {
        if wire == 0 || self.magic.is_empty() {
            return None;
        }
        self.magic.get(self.magic_suffixes + usize::from(wire) - 1)
    }

    /// The record a magic SUFFIX field names: the combined index itself (suffixes come first); 0 = no suffix.
    pub fn magic_suffix(&self, wire: u16) -> Option<&AffixEntry> {
        self.magic_affix(wire)
    }

    /// A rare name record by its 1-based id into the raresuffix, then rareprefix records
    /// (`DATATBLS_GetRareAffixTxtRecord`); `None` for 0, past the end, or when one of the two was not read.
    pub fn rare_affix(&self, id: u16) -> Option<&AffixEntry> {
        usize::from(id).checked_sub(1).and_then(|i| self.rare.get(i))
    }

    /// The runes.txt record whose `Name` key has the string id `string_id` (the item packet's runeword value).
    pub fn runeword(&self, string_id: u16) -> Option<&RunewordEntry> {
        self.runewords.get(&string_id)
    }

    /// Matches a socketed base item and ordered filler codes against `runes.txt` recipes.
    pub fn match_runeword(&self, entry: &ItemEntry, socket_total: u8, filler_codes: &[&ItemCode]) -> Option<&RunewordRecipe> {
        let count = usize::from(socket_total);
        if count == 0 || filler_codes.len() != count {
            return None;
        }
        self.runeword_recipes.iter().find(|recipe| {
            recipe.complete
                && recipe.runes.len() == count
                && recipe.runes.iter().zip(filler_codes).all(|(expected, actual)| expected == *actual)
                && !recipe.etypes.iter().any(|etype| entry.is_type(etype))
                && recipe.itypes.iter().any(|itype| entry.is_type(itype))
        })
    }

    /// The name of one item instance from its decoded fields (rules in the module doc). `entry` is the instance's
    /// base row. Unique and set names come from [`Self::quality_row`] / [`Self::packet_icon`] instead.
    pub fn instance_name(&self, entry: &ItemEntry, names: WireNames, runeword: WireRuneword) -> InstanceName {
        let base_line = || entry.display_name.as_deref().and_then(standalone_item_name).map(str::to_owned);
        match runeword {
            WireRuneword::Id(id) => {
                return match self.runeword(id) {
                    Some(r) => match r.display_name.as_deref() {
                        Some(n) if !has_grammar_markup(n) => {
                            let (name, base_name) = (n.to_string(), base_line());
                            let note = format!("runeword: runes.txt row {} ({})", r.row, r.key);
                            if id <= LAST_STOCK_STRING_ID {
                                InstanceName::Final { name, base_name, note }
                            } else {
                                let note = format!(
                                    "{note}; string id {id} is past the stock 1.14d string tables (highest {LAST_STOCK_STRING_ID}): the id is the installed table's, unconfirmed"
                                );
                                InstanceName::Provisional { name, base_name, note }
                            }
                        }
                        Some(_) => InstanceName::Unresolved(format!("runeword {}: grammar markup ({}) is not decoded", r.key, self.language)),
                        None => InstanceName::Unresolved(format!("runeword {}: no string", r.key)),
                    },
                    None => InstanceName::Unresolved(format!(
                        "runeword string id {id}: no runes.txt record has it (0 = no record on the server; or runes.txt / string ids not read)"
                    )),
                };
            }
            WireRuneword::NotDecoded => return InstanceName::NotDecoded,
            WireRuneword::None => {}
        }
        let base = || entry.display_name.as_deref().ok_or_else(|| format!("base name key {:?} has no string", entry.name_key));
        let done = |r: Result<(String, Option<String>), String>, base_name: Option<String>, note: String| match r {
            Ok((name, None)) => InstanceName::Final { name, base_name, note },
            Ok((name, Some(header))) => InstanceName::Provisional {
                name,
                base_name,
                note: format!("{note}; gender agreement {header} by the rule read from the installed tables, unconfirmed"),
            },
            Err(why) => InstanceName::Unresolved(why),
        };
        match names {
            WireNames::NotDecoded => InstanceName::NotDecoded,
            WireNames::Normal => InstanceName::Base,
            WireNames::NotSent => InstanceName::Unidentified,
            WireNames::QualityRow => InstanceName::Unresolved("unique / set: named by its uniqueitems / setitems record".into()),
            WireNames::Tempered { .. } => InstanceName::Unresolved("tempered name ids: their table is not identified".into()),
            WireNames::FileIndex { quality: 3, .. } => {
                let hi = self.name_strings.get(HIQUALITY).map(String::as_str).ok_or_else(|| format!("{HIQUALITY} has no string"));
                let r = hi.and_then(|hi| base().and_then(|b| self.compose(HIQUALITY_FORMAT, &[hi, b])));
                done(r, None, format!("superior: {HIQUALITY} + base ({HIQUALITY_FORMAT})"))
            }
            WireNames::FileIndex { quality: 1, index } => {
                let low = match self.low_quality.get(usize::from(index)) {
                    Some(row) => {
                        row.display_name.as_deref().ok_or_else(|| format!("low quality {index}: lowqualityitems key {:?} has no string", row.key))
                    }
                    None => Err(format!("low quality {index}: no lowqualityitems.txt record")),
                };
                let r = low.and_then(|low| base().and_then(|b| self.compose(LOWQUALITY_FORMAT, &[low, b])));
                done(r, None, format!("low quality: lowqualityitems row {index} + base ({LOWQUALITY_FORMAT})"))
            }
            WireNames::FileIndex { quality, .. } => InstanceName::Unresolved(format!("quality {quality} has no file-index name")),
            WireNames::Magic { prefix, suffix } => {
                let p = (prefix != 0).then(|| affix_part("magic prefix", prefix, self.magic_prefix(prefix), AffixTable::MagicPrefix));
                let s = (suffix != 0).then(|| affix_part("magic suffix", suffix, self.magic_suffix(suffix), AffixTable::MagicSuffix));
                let (r, format) = match (p, s) {
                    (None, None) => (Err("magic quality without prefix and suffix".to_string()), MAGIC_FORMAT),
                    (Some(p), Some(s)) => (p.and_then(|p| s.and_then(|s| base().and_then(|b| self.compose(MAGIC_FORMAT, &[p, b, s])))), MAGIC_FORMAT),
                    (Some(p), None) => (p.and_then(|p| base().and_then(|b| self.compose(MAGIC_PREFIX_ONLY, &[p, b]))), MAGIC_PREFIX_ONLY),
                    (None, Some(s)) => (s.and_then(|s| base().and_then(|b| self.compose(MAGIC_SUFFIX_ONLY, &[b, s]))), MAGIC_SUFFIX_ONLY),
                };
                done(r, None, format!("magic: prefix {prefix} / suffix {suffix} ({format})"))
            }
            WireNames::Rare { prefix, suffix } => {
                let p = affix_part("rare prefix", prefix, self.rare_affix(prefix), AffixTable::RarePrefix);
                let s = affix_part("rare suffix", suffix, self.rare_affix(suffix), AffixTable::RareSuffix);
                let r = p.and_then(|p| s.and_then(|s| self.compose(RARE_FORMAT, &[p, s])));
                done(r, base_line(), format!("rare / crafted: rare names {prefix} + {suffix} ({RARE_FORMAT})"))
            }
        }
    }

    /// An ear's name from its decoded owner name (rules in the module doc): the owner's possessive
    /// (`PlayerNameOnItemstring`) and the base name (`Ear`) through `PlayerBodyPartFormat`. `entry` is the ear's base
    /// row; `owner` the wire's name bytes.
    pub fn ear_name(&self, entry: &ItemEntry, owner: &[u8]) -> InstanceName {
        let possessive = match self.possessive(owner) {
            Ok(p) => p,
            Err(why) => return InstanceName::Unresolved(why),
        };
        let Some(base) = entry.display_name.as_deref() else {
            return InstanceName::Unresolved(format!("base name key {:?} has no string", entry.name_key));
        };
        let note = format!("ear: {} + base ({PLAYER_BODY_PART_FORMAT})", possessive.key);
        let shape = self.owner_shape(&possessive, base);
        match self.compose(PLAYER_BODY_PART_FORMAT, &[possessive.text.as_str(), base]) {
            Ok((name, None)) if possessive.settled && shape.is_empty() => InstanceName::Final { name, base_name: None, note },
            Ok((name, header)) => InstanceName::Provisional { name, base_name: None, note: possessive.provisional_note(note, header, &shape) },
            Err(why) => InstanceName::Unresolved(why),
        }
    }

    /// The name line of a personalized item: its owner's possessive (`PlayerNameOnItemstring`) and the instance's
    /// own name line (`name`: base, unique / set, magic, rare, runeword, ...) through `PlayerBodyPartFormat`, the one
    /// installed owner + noun format. Always PROVISIONAL: no stock or public source names the format the client uses
    /// for a personalized item. Returns the line and the note; UNRESOLVED (`Err`) for an owner name or format that
    /// does not resolve.
    pub fn personalized_name(&self, owner: &[u8], name: &str) -> Result<(String, String), String> {
        let possessive = self.possessive(owner)?;
        let (line, header) = self.compose(PLAYER_BODY_PART_FORMAT, &[possessive.text.as_str(), name])?;
        let note = format!(
            "personalized: {} + name ({PLAYER_BODY_PART_FORMAT}, the ear's owner + noun format; its use for a personalized item is unconfirmed)",
            possessive.key
        );
        let shape = self.owner_shape(&possessive, name);
        Ok((line, possessive.provisional_note(note, header, &shape)))
    }

    /// The owner name's possessive: the wire's name bytes (UTF-8, not empty, no format characters) through
    /// `PlayerNameOnItemstring`, or `PlayerNameOnItemstringX` for a name ending in s (the X form is the apostrophe-only
    /// possessive in the installed enUS / deDE / esMX tables; the selection rule is not confirmed, so not settled
    /// unless both forms are the same text, as in the other installed languages).
    fn possessive(&self, owner: &[u8]) -> Result<Possessive, String> {
        let text = std::str::from_utf8(owner).map_err(|_| format!("owner name bytes {owner:02x?} are not text"))?;
        if text.is_empty() || text.contains(['%', '[', ']']) {
            return Err(format!("owner name {text:?} is empty or has format characters"));
        }
        let x = text.ends_with(['s', 'S']);
        let key = if x { PLAYER_NAME_ON_ITEM_X } else { PLAYER_NAME_ON_ITEM };
        let format = self.name_strings.get(key).ok_or_else(|| format!("name format {key} not read"))?;
        let filled = match format.split_once("%s") {
            Some((before, after)) if !before.contains('%') && !after.contains('%') => format!("{before}{text}{after}"),
            _ => return Err(format!("{key} {format:?}: not one %s placeholder")),
        };
        let settled = !x || self.name_strings.get(PLAYER_NAME_ON_ITEM) == Some(format);
        Ok(Possessive { text: filled, form: format.clone(), key, settled })
    }

    /// Where the installed strings' own shape disagrees with the owner composition of [`Self::ear_name`] /
    /// [`Self::personalized_name`] (module doc): one note each, and an otherwise final name stays PROVISIONAL.
    /// `noun` is the base name or name line. Empty when nothing disagrees.
    fn owner_shape(&self, possessive: &Possessive, noun: &str) -> Vec<String> {
        let mut notes = Vec::new();
        let Some(format) = self.name_strings.get(PLAYER_BODY_PART_FORMAT) else { return notes };
        let body = if format_has_grammar(format) { format.split_once(':').map_or(format.as_str(), |(_, b)| b) } else { format.as_str() };
        let (key, form, language) = (possessive.key, possessive.form.as_str(), &self.language);
        if form.trim() != form {
            notes.push(format!("{key} {form:?} ({language}) has space around the owner: its place beside the noun is unconfirmed"));
        }
        let (owner_first, owner_last) = (form.starts_with("%s"), form.ends_with("%s"));
        if let (Some(owner_at), Some(noun_at)) = (body.find("%0"), body.find("%1")) {
            if owner_first && !owner_last && owner_at > noun_at {
                notes.push(format!("{key} {form:?} ({language}) reads before a noun, {PLAYER_BODY_PART_FORMAT} {format:?} puts it after"));
            }
            if owner_last && !owner_first && owner_at < noun_at {
                notes.push(format!("{key} {form:?} ({language}) reads after a noun, {PLAYER_BODY_PART_FORMAT} {format:?} puts it before"));
            }
        }
        let noun = match gender_variants(noun).as_deref() {
            Some([(_, text)]) => *text,
            _ => noun,
        };
        let doubled = if body.contains("%0%1") {
            possessive.text.chars().last().filter(|&c| noun.starts_with(c))
        } else if body.contains("%1%0") {
            possessive.text.chars().next().filter(|&c| noun.ends_with(c))
        } else {
            None
        };
        if let Some(c) = doubled {
            notes.push(format!(
                "{key} {form:?} and {noun:?} ({language}) meet as {c}{c} under {PLAYER_BODY_PART_FORMAT} {format:?}: the composition is unconfirmed"
            ));
        }
        notes
    }

    /// Fills the installed name format `key` with `args`, resolving an agreement header first ([`agree`]); the
    /// header (`a0n1`) comes back when it chose between gender markers (the name is then PROVISIONAL; without
    /// markers the header changes nothing and the name is final). A rare prefix with invariant text and a noun
    /// with one visible form also needs no variant selection. UNRESOLVED for a missing
    /// format, a placeholder without an argument, an agreement that does not resolve, or gender markers under a format
    /// without a header.
    fn compose(&self, key: &str, args: &[&str]) -> Result<(String, Option<String>), String> {
        let format = self.name_strings.get(key).ok_or_else(|| format!("name format {key} not read"))?;
        let (body, args, header) = if format_has_grammar(format) {
            let (head, body) = format.split_once(':').unwrap_or_default();
            let invariant_rare = key == RARE_FORMAT
                && head == "a0n1"
                && matches!(args, [prefix, suffix] if !has_grammar_markup(prefix) && standalone_item_name(suffix).is_some());
            let provisional = !invariant_rare && args.iter().any(|a| has_grammar_markup(a));
            let args = agree(head, args).map_err(|why| format!("{key} {format:?} ({}): {why}", self.language))?;
            (body, args, provisional.then(|| head.to_string()))
        } else if let Some(i) = args.iter().position(|a| has_grammar_markup(a)) {
            return Err(format!(
                "{key} {format:?} ({}): argument %{i} {:?} has gender markers but the format no agreement header",
                self.language, args[i]
            ));
        } else {
            (format.as_str(), args.iter().map(|a| a.to_string()).collect(), None)
        };
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let name = fill_format(body, &refs).ok_or_else(|| format!("{key} {format:?}: placeholder without an argument"))?;
        Ok((name, header))
    }

    /// The picture one item instance shows (order in the module doc). `entry` is the instance's base row.
    pub fn packet_icon(&self, entry: &ItemEntry, wire: &ItemWire) -> PacketIcon {
        let mut notes = Vec::new();
        if let Some(kind) = wire.quality.and_then(QualityKind::from_quality) {
            let what = match kind {
                QualityKind::Unique => "unique",
                QualityKind::Set => "set",
            };
            // The client holds no row record (module doc): only the base row's pictures apply.
            let mut rowless = true;
            match wire.row {
                WireRow::Row(id) => match self.quality_row(kind, id) {
                    Some(row) if row.code.as_ref() == Some(&entry.code) => return self.row_icon(entry, row, wire),
                    Some(row) => {
                        rowless = false;
                        notes.push(format!(
                            "{what} row {id} ({}) is for base {}, not {}; row not used",
                            row.index,
                            row.code.as_ref().map_or("(none)", ItemCode::as_str),
                            entry.code.as_str()
                        ))
                    }
                    None => notes.push(format!("{what} row {id} not in the installed {}", kind.table())),
                },
                WireRow::NotSent => notes.push(format!("{what} not identified: no row on the wire")),
                WireRow::NoRow => notes.push(format!("{what} without a row (4095)")),
                WireRow::NotDecoded => {
                    rowless = false;
                    notes.push(format!("{what} row not decoded"))
                }
            }
            let base = match kind {
                QualityKind::Unique => entry.unique_icon.as_ref(),
                QualityKind::Set => entry.set_icon.as_ref(),
            };
            if let Some(icon) = base {
                notes.push(format!("base {}", icon.source));
                let mut icon = icon.clone();
                if rowless {
                    // HD has no picture of its own for the base `uniqueinvfile` / `setinvfile`: the base chain.
                    let hd = self.base_chain(entry, wire.gfx_index, &mut notes);
                    icon.source = format!("{} / HD {}", icon.source, hd.source);
                    icon.hd = hd.hd;
                    icon.hd_lowend = hd.hd_lowend;
                }
                return PacketIcon { icon, note: notes.join("; "), row: None };
            }
        }
        let icon = self.base_chain(entry, wire.gfx_index, &mut notes);
        PacketIcon { icon, note: notes.join("; "), row: None }
    }

    fn row_icon(&self, entry: &ItemEntry, row: &QualityRowEntry, wire: &ItemWire) -> PacketIcon {
        let mut notes = vec![format!("{} row {} ({})", row.kind.table(), row.id, row.index)];
        let mut scratch = Vec::new();
        let classic = match &row.classic_icon {
            Some(art) => art.clone(),
            None => {
                let base = match row.kind {
                    QualityKind::Unique => entry.unique_icon.as_ref(),
                    QualityKind::Set => entry.set_icon.as_ref(),
                };
                match base {
                    Some(icon) => icon.classic.clone(),
                    None => self.base_chain(entry, wire.gfx_index, &mut scratch).classic,
                }
            }
        };
        let (hd, hd_lowend) = match &row.hd_tiers {
            None => {
                let why = format!("no {} entry {}", row.kind.json(), row.hd_key);
                if let Some(pair) = self.fallback_base_hd(entry, wire.gfx_index, &mut notes) {
                    notes.push(format!("{why}; base HD fallback"));
                    pair
                } else {
                    (Art::unresolved(None, why.clone()), Art::unresolved(None, why))
                }
            }
            Some(tiers) => {
                let tier = if tiers.iter().all(|t| t.asset == tiers[0].asset) {
                    Some(&tiers[0])
                } else {
                    entry.tier_codes.iter().position(|c| c == entry.code.as_str()).map(|t| &tiers[t])
                };
                match tier {
                    None => {
                        let why = format!("{}: tier of base {} UNRESOLVED (not in normcode/ubercode/ultracode)", row.hd_key, entry.code.as_str());
                        if let Some(pair) = self.fallback_base_hd(entry, wire.gfx_index, &mut notes) {
                            notes.push(format!("{why}; base HD fallback"));
                            pair
                        } else {
                            (Art::unresolved(None, why.clone()), Art::unresolved(None, why))
                        }
                    }
                    Some(t) if row.classic_icon.is_none() && !entry.alternates.is_empty() && entry.hd_asset.as_ref() == Some(&t.asset) => {
                        notes.push("base asset of an alternate-picture type: alternate by graphic index".into());
                        let icon = self.alternate(entry, wire.gfx_index, &mut notes);
                        if icon.hd.path().is_none() && wire.gfx_index.is_some() && t.hd.path().is_some() {
                            notes.push("alternate HD sprite not in storage; base HD fallback".into());
                            (t.hd.clone(), t.hd_lowend.clone())
                        } else {
                            (icon.hd, icon.hd_lowend)
                        }
                    }
                    Some(t) if t.hd.path().is_some() => (t.hd.clone(), t.hd_lowend.clone()),
                    Some(t) => {
                        if let Some(pair) = self.fallback_base_hd(entry, wire.gfx_index, &mut notes) {
                            let reason = match &t.hd {
                                Art::Unresolved { why, .. } => why.as_str(),
                                Art::Found { .. } => "unresolved",
                            };
                            notes.push(format!("{} asset {} ({reason}); base HD fallback", row.kind.json(), t.asset));
                            pair
                        } else {
                            (t.hd.clone(), t.hd_lowend.clone())
                        }
                    }
                }
            }
        };
        PacketIcon {
            icon: Icon { source: format!("{} invfile / {}", row.kind.table(), row.kind.json()), classic, hd, hd_lowend },
            note: notes.join("; "),
            row: Some((row.kind, row.id)),
        }
    }

    fn fallback_base_hd(&self, entry: &ItemEntry, gfx_index: Option<u8>, notes: &mut Vec<String>) -> Option<(Art, Art)> {
        let mut base_notes = Vec::new();
        let base = self.base_chain(entry, gfx_index, &mut base_notes);
        if base.hd.path().is_some() {
            notes.extend(base_notes);
            return Some((base.hd, base.hd_lowend));
        }
        if gfx_index.is_some() && entry.base_icon.hd.path().is_some() {
            notes.push("base invfile".into());
            return Some((entry.base_icon.hd.clone(), entry.base_icon.hd_lowend.clone()));
        }
        None
    }

    /// Alternate picture by graphic index, then the base picture.
    fn base_chain(&self, entry: &ItemEntry, gfx_index: Option<u8>, notes: &mut Vec<String>) -> Icon {
        if !entry.alternates.is_empty() {
            return self.alternate(entry, gfx_index, notes);
        }
        notes.push("base invfile".into());
        entry.base_icon.clone()
    }

    fn alternate(&self, entry: &ItemEntry, gfx_index: Option<u8>, notes: &mut Vec<String>) -> Icon {
        let n = entry.alternates.len();
        let Some(raw) = gfx_index else {
            notes.push("graphic index not decoded: alternate picture UNRESOLVED".into());
            let why = "graphic index not decoded";
            return Icon {
                source: "InvGfx?".into(),
                classic: Art::unresolved(None, why),
                hd: Art::unresolved(None, why),
                hd_lowend: Art::unresolved(None, why),
            };
        };
        let i = usize::from(raw).min(n - 1);
        if i == usize::from(raw) {
            notes.push(format!("itemtypes InvGfx{} by graphic index", i + 1));
        } else {
            notes.push(format!("itemtypes InvGfx{} by graphic index {raw} clamped to VarInvGfx {n}", i + 1));
        }
        entry.alternates[i].clone()
    }
}

/// uniques.json / sets.json key of a row `index` (see the module doc).
pub fn hd_quality_key(index: &str) -> String {
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for c in index.chars() {
        if let Some(p) = prev
            && ((p.is_ascii_lowercase() && c.is_ascii_uppercase()) || (p.is_ascii_alphabetic() && c.is_ascii_digit()))
        {
            out.push('_');
        }
        prev = Some(c);
        match c {
            '\'' => {}
            c if c.is_ascii_alphanumeric() => out.push(c.to_ascii_lowercase()),
            _ => out.push('_'),
        }
    }
    let mut collapsed = String::new();
    for c in out.chars() {
        if c != '_' || !collapsed.ends_with('_') {
            collapsed.push(c);
        }
    }
    collapsed.trim_matches('_').to_string()
}

fn hd_quality_key_flat(index: &str) -> String {
    let mut out = String::new();
    for c in index.chars() {
        match c {
            '\'' => {}
            c if c.is_ascii_alphanumeric() => out.push(c.to_ascii_lowercase()),
            _ => out.push('_'),
        }
    }
    let mut collapsed = String::new();
    for c in out.chars() {
        if c != '_' || !collapsed.ends_with('_') {
            collapsed.push(c);
        }
    }
    collapsed.trim_matches('_').to_string()
}

fn lookup_quality_hd_tiers<'a>(
    json: &'a HashMap<String, [String; 3]>,
    index: &str,
) -> Option<(String, &'a [String; 3])> {
    let try_key = |key: String| (!key.is_empty()).then(|| json.get(&key).map(|assets| (key, assets))).flatten();
    if let Some(hit) = try_key(hd_quality_key(index)).or_else(|| try_key(hd_quality_key_flat(index))) {
        return Some(hit);
    }
    if let Some((ns, local)) = index.split_once(':')
        && !ns.is_empty()
        && ns.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && !local.is_empty()
    {
        return try_key(hd_quality_key(local)).or_else(|| try_key(hd_quality_key_flat(local)));
    }
    None
}

/// `data/hd/global/ui/items/<table dir>/<asset>` with `.` / `..` segments resolved; `None` for an empty asset or when
/// `..` would leave the items folder.
fn hd_stem(table: ItemTable, asset: &str) -> Option<String> {
    if asset.trim().is_empty() {
        return None;
    }
    let mut parts: Vec<String> = vec![table.hd_dir().to_string()];
    for seg in asset.trim().to_ascii_lowercase().replace('\\', "/").split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s.to_string()),
        }
    }
    (!parts.is_empty()).then(|| format!("data/hd/global/ui/items/{}", parts.join("/")))
}

/// HD and low-end sprite of an asset, each kept only when stored.
fn hd_art(files: &dyn CatalogFiles, table: ItemTable, asset: &str) -> (Art, Art) {
    let Some(stem) = hd_stem(table, asset) else {
        let why = format!("asset {asset:?} is empty or leaves the items folder");
        return (Art::unresolved(None, why.clone()), Art::unresolved(None, why));
    };
    let check = |p: String, why: &str| if files.contains(&p) { Art::Found { path: p } } else { Art::unresolved(Some(p), why) };
    (check(format!("{stem}.sprite"), "HD sprite not in storage"), check(format!("{stem}.lowend.sprite"), "HD low-end sprite not in storage"))
}

/// Classic and HD pictures for `file`; HD only when `hd` names the table and an asset (base and alternates).
fn icon(files: &dyn CatalogFiles, source: &str, file: &str, hd: Option<(ItemTable, Option<&str>)>) -> Icon {
    let check = |p: String, why: &str| if files.contains(&p) { Art::Found { path: p } } else { Art::unresolved(Some(p), why) };
    let classic = if file.is_empty() {
        Art::unresolved(None, format!("empty {source}"))
    } else {
        check(format!("data/global/items/{}.dc6", file.to_ascii_lowercase()), "classic picture not in storage")
    };
    let (hd, hd_lowend) = match hd {
        Some((table, Some(asset))) => hd_art(files, table, asset),
        Some((_, None)) => (Art::unresolved(None, "no items.json asset"), Art::unresolved(None, "no items.json asset")),
        None => (Art::unresolved(None, "HD picture for this field UNRESOLVED"), Art::unresolved(None, "HD picture for this field UNRESOLVED")),
    };
    Icon { source: source.to_string(), classic, hd, hd_lowend }
}

/// items.json: array of `{ code: { "asset": ... } }`; the first entry of a code wins.
fn parse_items_json(bytes: &[u8]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let text = String::from_utf8_lossy(bytes);
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else { return out };
    for e in v.as_array().into_iter().flatten() {
        for (code, body) in e.as_object().into_iter().flatten() {
            if let Some(a) = body.get("asset").and_then(|a| a.as_str()) {
                out.entry(code.trim().to_ascii_lowercase()).or_insert_with(|| a.to_string());
            }
        }
    }
    out
}

/// uniques.json / sets.json: array of `{ key: { "normal", "uber", "ultra" } }`; the first entry of a key wins, an
/// entry without all three is skipped.
fn parse_tier_json(bytes: &[u8]) -> HashMap<String, [String; 3]> {
    let mut out = HashMap::new();
    let text = String::from_utf8_lossy(bytes);
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else { return out };
    for e in v.as_array().into_iter().flatten() {
        for (key, body) in e.as_object().into_iter().flatten() {
            let trimmed = key.trim();
            if trimmed.is_empty() {
                continue;
            }
            let tier = |t: &str| body.get(t).and_then(|a| a.as_str()).map(str::to_string);
            if let (Some(n), Some(u), Some(x)) = (tier("normal"), tier("uber"), tier("ultra")) {
                out.entry(trimmed.to_ascii_lowercase()).or_insert([n, u, x]);
            }
        }
    }
    out
}

/// The localized text of one name part, checked against the table its slot must use.
fn affix_part<'a>(slot: &str, wire: u16, record: Option<&'a AffixEntry>, table: AffixTable) -> Result<&'a str, String> {
    let r = record.ok_or_else(|| format!("{slot} {wire}: no record (table not read, or the id is past its end)"))?;
    if r.table != table {
        return Err(format!("{slot} {wire}: the record is {:?} row {}, not {table:?}", r.table, r.row));
    }
    r.display_name.as_deref().ok_or_else(|| format!("{slot} {wire}: {:?} row {} key {:?} has no string", r.table, r.row, r.key))
}

/// An owner name filled into its possessive format (`ItemCatalog::possessive`).
struct Possessive {
    text: String,
    /// The installed possessive form (`%s's`).
    form: String,
    key: &'static str,
    /// `false` when the form was picked by an unconfirmed rule (the X form for a name ending in s, when it differs).
    settled: bool,
}

impl Possessive {
    /// `note` with the unconfirmed rules that made the name: the X form, a gender agreement header, the shape notes
    /// of `ItemCatalog::owner_shape`.
    fn provisional_note(&self, mut note: String, header: Option<String>, shape: &[String]) -> String {
        if !self.settled {
            note += &format!("; {PLAYER_NAME_ON_ITEM_X} for a name ending in s by the installed enUS / deDE / esMX forms, unconfirmed");
        }
        if let Some(header) = header {
            note += &format!("; gender agreement {header} by the rule read from the installed tables, unconfirmed");
        }
        for s in shape {
            note += &format!("; {s}");
        }
        note
    }
}

/// A gender / number marker of the localized strings (`[ms]`, `[fs]`, `[ns]`, `[pl]`, `[mp]`, `[fp]`, ...).
fn has_grammar_markup(s: &str) -> bool {
    s.as_bytes().windows(4).any(|w| w[0] == b'[' && w[3] == b']' && w[1].is_ascii_lowercase() && w[2].is_ascii_lowercase())
}

/// A standalone name can use a literal or the sole visible form of a known installed noun marker.
fn standalone_item_name(name: &str) -> Option<&str> {
    if !has_grammar_markup(name) {
        return Some(name);
    }
    let variants = gender_variants(name)?;
    match variants.as_slice() {
        [(marker, text)] if matches!(*marker, "ms" | "fs" | "ns" | "mp" | "fp" | "nl" | "pl") && !text.trim().is_empty() => Some(*text),
        _ => None,
    }
}

/// A name format with an agreement header (`a0n1:%0 %1`: argument 0 agrees with noun 1).
fn format_has_grammar(format: &str) -> bool {
    format.split_once(':').is_some_and(|(head, _)| {
        !head.is_empty() && head.bytes().all(|b| b == b'a' || b == b'n' || b.is_ascii_digit()) && head.bytes().any(|b| b.is_ascii_digit())
    })
}

/// Resolves the agreement pair of a format header (`a<A>n<N>`: argument A agrees with noun N; rule and evidence in
/// the module doc). The noun has at most one marker, leading (`[fs]Handaxt`); its gender picks the adjective's
/// variant (`[ms]robuster[fs]robuste` -> `robuste`); both lose their markers; an adjective without markers stays.
/// UNRESOLVED: another header form, an index without an argument, a noun with text before its marker or with more
/// than one, a marked adjective with an unmarked noun or without the noun's variant, markers in another argument.
fn agree(head: &str, args: &[&str]) -> Result<Vec<String>, String> {
    let pair = head.strip_prefix('a').and_then(|h| h.split_once('n')).and_then(|(a, n)| Some((a.parse::<usize>().ok()?, n.parse::<usize>().ok()?)));
    let Some((adj, noun)) = pair.filter(|&(a, n)| a != n && a < args.len() && n < args.len()) else {
        return Err(format!("agreement header {head:?} is not one pair a<argument>n<argument> of {} arguments", args.len()));
    };
    let malformed = |what: &str, i: usize| format!("{what} %{i} {:?}: text before its first gender marker", args[i]);
    let (gender, noun_text) = match gender_variants(args[noun]).ok_or_else(|| malformed("noun", noun))?.as_slice() {
        [] => (None, args[noun]),
        [(g, t)] => (Some(*g), *t),
        _ => return Err(format!("noun %{noun} {:?}: more than one gender marker", args[noun])),
    };
    let variants = gender_variants(args[adj]).ok_or_else(|| malformed("adjective", adj))?;
    let adj_text = if variants.is_empty() {
        args[adj]
    } else {
        let g =
            gender.ok_or_else(|| format!("adjective %{adj} {:?} has gender variants, noun %{noun} {:?} no gender marker", args[adj], args[noun]))?;
        variants
            .iter()
            .find(|(v, _)| *v == g)
            .map(|(_, t)| *t)
            .ok_or_else(|| format!("adjective %{adj} {:?} has no [{g}] variant for noun %{noun} {:?}", args[adj], args[noun]))?
    };
    args.iter()
        .enumerate()
        .map(|(i, a)| match i {
            i if i == adj => Ok(adj_text.to_string()),
            i if i == noun => Ok(noun_text.to_string()),
            _ if has_grammar_markup(a) => Err(format!("argument %{i} {a:?} has gender markers outside the agreement pair")),
            _ => Ok(a.to_string()),
        })
        .collect()
}

/// `[g1]t1[g2]t2..` -> `[(g1, t1), (g2, t2), ..]`; empty for a text without markers; `None` for text before the
/// first marker.
fn gender_variants(s: &str) -> Option<Vec<(&str, &str)>> {
    let b = s.as_bytes();
    let at: Vec<usize> = (0..b.len().saturating_sub(3))
        .filter(|&i| b[i] == b'[' && b[i + 3] == b']' && b[i + 1].is_ascii_lowercase() && b[i + 2].is_ascii_lowercase())
        .collect();
    match at.first() {
        None => Some(Vec::new()),
        Some(&first) if first != 0 => None,
        Some(_) => Some(at.iter().enumerate().map(|(n, &i)| (&s[i + 1..i + 3], &s[i + 4..at.get(n + 1).copied().unwrap_or(s.len())])).collect()),
    }
}

/// `%0`..`%9` -> `args[n]`; `None` when a placeholder has no argument. Other text is copied.
fn fill_format(format: &str, args: &[&str]) -> Option<String> {
    let mut out = String::with_capacity(format.len() + args.iter().map(|a| a.len()).sum::<usize>());
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%'
            && let Some(n) = chars.peek().and_then(|d| d.to_digit(10))
        {
            chars.next();
            out.push_str(args.get(n as usize)?);
            continue;
        }
        out.push(c);
    }
    Some(out)
}

fn parse_namespaced_strings(path: &str, bytes: &[u8], language: &str) -> (HashMap<String, String>, HashMap<String, u32>) {
    let mut out = HashMap::new();
    let mut ids = HashMap::new();
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) else { return (out, ids) };
    let ns = namespaced_string_namespace(path);
    for e in v.as_array().into_iter().flatten() {
        let Some(k) = e.get("Key").and_then(|x| x.as_str()) else { continue };
        if let Some(id) = e.get("id").and_then(|x| x.as_u64()).and_then(|x| u32::try_from(x).ok()) {
            if let Some(plain) = strip_d2r_prefix(k) {
                ids.entry(plain.to_string()).or_insert(id);
                ids.entry(k.to_string()).or_insert(id);
            } else {
                ids.entry(k.to_string()).or_insert(id);
                if !k.contains(':')
                    && let Some(ns) = ns.as_deref()
                {
                    ids.entry(format!("{ns}:{k}")).or_insert(id);
                }
            }
        }
        let s = e.get(language).or_else(|| e.get(DEFAULT_LANGUAGE)).and_then(|x| x.as_str());
        if let Some(s) = s {
            insert_namespaced_key(&mut out, ns.as_deref(), k, s);
        }
    }
    (out, ids)
}

/// String table: `Key` -> `language` (falls back to `enUS` for an entry without the language field), and
/// `Key` -> numeric `id` (the string index; first entry of a key wins for both).
fn parse_strings(bytes: &[u8], language: &str) -> (HashMap<String, String>, HashMap<String, u32>) {
    let mut out = HashMap::new();
    let mut ids = HashMap::new();
    let text = String::from_utf8_lossy(bytes);
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else { return (out, ids) };
    for e in v.as_array().into_iter().flatten() {
        let Some(k) = e.get("Key").and_then(|x| x.as_str()) else { continue };
        if let Some(id) = e.get("id").and_then(|x| x.as_u64()).and_then(|x| u32::try_from(x).ok()) {
            ids.entry(k.to_string()).or_insert(id);
        }
        let s = e.get(language).or_else(|| e.get(DEFAULT_LANGUAGE)).and_then(|x| x.as_str());
        if let Some(s) = s {
            out.entry(k.to_string()).or_insert_with(|| s.to_string());
        }
    }
    (out, ids)
}

#[cfg(test)]
mod tests {
    //! Synthetic fixtures in the installed column layout (no game data): shuffled column order, a BOM,
    //! CRLF lines, a duplicate code, a missing misc.txt, an absent HD sprite.
    use super::*;
    use std::collections::{HashMap, HashSet};

    struct Fixture {
        files: HashMap<&'static str, String>,
        stored: HashSet<String>,
    }

    impl CatalogFiles for Fixture {
        fn read(&self, rel: &str) -> Result<Vec<u8>, String> {
            self.files.get(rel).map(|s| s.as_bytes().to_vec()).ok_or_else(|| format!("{rel}: not found"))
        }
        fn contains(&self, rel: &str) -> bool {
            self.stored.contains(rel) || self.files.contains_key(rel)
        }
        fn namespaced_strings(&self) -> Vec<String> {
            namespaced_string_files(self.files.keys().copied())
        }
    }

    fn fixture() -> Fixture {
        let mut files = HashMap::new();
        files.insert(
            WEAPONS,
            "\u{feff}name\ttype\ttype2\tcode\tnamestr\tnormcode\tubercode\tultracode\tinvwidth\tinvheight\tinvfile\tuniqueinvfile\tsetinvfile\r\n\
             Hand Axe\taxe\t\thax\thax\thax\t9ha\t7ha\t1\t3\tinvhax\tinvhaxu\t\r\n\
             Short Bow\tbow\t\tsbw\t\tsbw\t8sb\t6sb\t2\t3\tinvsbw\t\tinvsbws\r\n"
                .to_string(),
        );
        files.insert(
            ARMOR,
            "type\tname\tcode\tnamestr\tinvwidth\tinvheight\tinvfile\tuniqueinvfile\tsetinvfile\tuseable\n\
             circ\tCirclet\tci0\tci0\t2\t2\tinvci0\t\t\t\n\
             axe\tDuplicate Axe\thax\thax\t9\t9\tinvdup\t\t\t1\n\
             book\tTest Book\ttbk\ttbk\t1\t2\tinvbk\t\t\t1\n\
             junk\tOdd Cell\tjnk\tjnk\t1\t1\tinvjnk\t\t\tyes\n\
             amul\tAmulet\tamu\tamu\t1\t1\tinvamu\t\t\t\n"
                .to_string(),
        );
        files.insert(
            ITEMTYPES,
            "ItemType\tCode\tEquiv1\tEquiv2\tVarInvGfx\tInvGfx1\tInvGfx2\tInvGfx3\tInvGfx4\tInvGfx5\tInvGfx6\n\
             Axe\taxe\tmele\t\t0\t\t\t\t\t\t\n\
             Melee\tmele\tweap\t\t0\t\t\t\t\t\t\n\
             Weapon\tweap\t\t\t0\t\t\t\t\t\t\n\
             Circlet\tcirc\thelm\t\t2\tinvci0a\tinvci0b\t\t\t\t\n\
             Helm\thelm\tarmo\t\t0\t\t\t\t\t\t\n\
             Book\tbook\tmisc\t\t0\t\t\t\t\t\t\n\
             Amulet\tamul\tmisc\t\t3\tinvamu1\tinvamu2\tinvamu3\t\t\t\n"
                .to_string(),
        );
        files.insert(
            UNIQUEITEMS,
            "index\t*ID\tcode\tinvfile\n\
             The Gnasher\t0\thax\tinvhaxgn\n\
             Empty Row\t1\thax\t\n\
             Expansion\t\t\t\n\
             Seraph's Hymn\t2\tamu\tinvamu2\n\
             McAuley's Riprap\t3\tamu\t\n\
             Giant Axe Thing\t4\thax\t\n\
             Circ Thing\t5\tci0\t\n"
                .to_string(),
        );
        // No *ID column: record index without the Expansion row.
        files.insert(SETITEMS, "index\titem\tinvfile\nCiverb's Ward\thax\t\nExpansion\t\t\nNatalya's Mark\tamu\t\n".to_string());
        files.insert(
            UNIQUES_JSON,
            r#"[{"the_gnasher":{"normal":"axe/the_gnasher","uber":"axe/the_gnasher","ultra":"axe/the_gnasher"}},
                {"seraphs_hymn":{"normal":"amulet/amulet2","uber":"amulet/amulet2","ultra":"amulet/amulet2"}},
                {"mc_auleys_riprap":{"normal":"amulet/amulet","uber":"amulet/amulet","ultra":"amulet/amulet"}},
                {"giant_axe_thing":{"normal":"axe/../axe/giant","uber":"axe/minotaur","ultra":"axe/giant"}},
                {"circ_thing":{"normal":"circlet/a","uber":"circlet/b","ultra":"circlet/c"}}]"#
                .to_string(),
        );
        files.insert(
            SETS_JSON,
            r#"[{"civerbs_ward":{"normal":"axe/civerb","uber":"axe/civerb","ultra":"axe/civerb"}},{"natalyas_mark":{"normal":"amulet/amulet","uber":"amulet/amulet","ultra":"amulet/amulet"}}]"#
                .to_string(),
        );
        files.insert(STRING_FILES[1], r#"[{"Key":"Seraph's Hymn","enUS":"Seraph's Hymn"}]"#.to_string());
        files.insert(ITEMS_JSON, r#"[{"hax":{"asset":"axe/hand_axe"}},{"sbw":{"asset":"bow/short_bow"}},{"amu":{"asset":"amulet/amulet"}},{"hax":{"asset":"axe/ignored"}}]"#.to_string());
        files.insert(
            STRING_FILES[0],
            "\u{feff}[{\"id\":1,\"Key\":\"hax\",\"enUS\":\"Hand Axe\",\"deDE\":\"Handaxt\"},{\"id\":2,\"Key\":\"hax\",\"enUS\":\"Second\"},{\"id\":3,\"Key\":\"ci0\",\"enUS\":\"Circlet\"}]".to_string(),
        );
        let stored = [
            "data/global/items/invhax.dc6",
            "data/global/items/invhaxu.dc6",
            "data/global/items/invhaxgn.dc6",
            "data/global/items/invci0a.dc6",
            "data/hd/global/ui/items/weapon/axe/hand_axe.sprite",
            "data/hd/global/ui/items/weapon/axe/hand_axe.lowend.sprite",
            "data/global/items/invsbw.dc6",
            "data/global/items/invamu2.dc6",
            "data/hd/global/ui/items/armor/amulet/amulet2.sprite",
            "data/hd/global/ui/items/weapon/axe/the_gnasher.sprite",
            "data/hd/global/ui/items/weapon/axe/giant.sprite",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        Fixture { files, stored }
    }

    #[test]
    fn rune_letter_and_quote_follow_installed_localization() {
        let mut f = fixture();
        f.files.insert(MISC, "code\tname\thasinv\nr07\tRune\t0\ngcv\tGem\t0\n".into());
        f.files.insert(GEMS, "code\tletter\nr07\tletterKey\ngcv\t\n".into());
        f.files.insert(STRING_FILES[1], r#"[{"Key":"letterKey","enUS":"A","frFR":"B"},{"Key":"RuneQuote","enUS":"'","frFR":""}]"#.into());
        let en = ItemCatalog::load(&f, "enUS");
        let fr = ItemCatalog::load(&f, "frFR");
        assert_eq!(en.resolve(&code("r07")).unwrap().rune_letter.as_deref(), Some("A"));
        assert_eq!(fr.resolve(&code("r07")).unwrap().rune_letter.as_deref(), Some("B"));
        assert_eq!(en.resolve(&code("r07")).unwrap().has_inventory, Some(false));
        assert_eq!(en.resolve(&code("gcv")).unwrap().rune_letter, None);
        assert_eq!(en.rune_quote(), Some("'"));
        assert_eq!(fr.rune_quote(), Some(""), "empty localized quote is a known value");
    }

    #[test]
    fn title_conditions_use_the_installed_quest_and_usage_columns() {
        let mut f = fixture();
        f.files.insert(MISC, concat!(
            "code\tname\tquest\tquestdiffcheck\tEventItem\tUsageConditionCalc\n",
            "box\tHoradric Cube\t10\t\t\t\n",
            "leg\tWirt's Leg\t1\t1\t\t\n",
            "bks\tScroll of Inifuss\t5\t1\t\t\n",
            "xa1\tShard\t\t\t1\t\"(cond('IsDesecratedZonesEnabled')?cond('Difficulty',hell):0)\"\n",
            "pk1\tEvent key\t\t\t1\t\n",
            "foo\tUnknown usage\t\t\t1\tcond('Unknown')\n",
        ).to_string());
        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        use ItemTitleRule::*;
        for (item, rule) in [
            ("box", Quest),
            ("leg", QuestDifficulty { gold_on_match: false }),
            ("bks", QuestDifficulty { gold_on_match: true }),
            ("xa1", HellDesecrationRequired),
            ("pk1", Default),
            ("foo", Default),
        ] {
            assert_eq!(cat.resolve(&code(item)).unwrap().title_rule, rule, "{item}");
        }
    }

    #[test]
    fn event_items_come_from_the_installed_column() {
        let mut f = fixture();
        f.files.insert(MISC, "code\tname\ttype\tEventItem\n\
             pk1\tKey of Terror\tques\t1\n\
             box\tHoradric Cube\tques\t0\n\
             key\tKey\tkey\t\n\
             bad\tInvalid flag\tques\tunknown\n".to_string());

        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        for (item, expected) in [("pk1", Some(true)), ("box", Some(false)), ("key", Some(false)), ("bad", None), ("hax", None)] {
            assert_eq!(cat.resolve(&code(item)).unwrap().event_item, expected, "{item}");
        }
    }

    fn code(s: &str) -> ItemCode {
        ItemCode::new(s).unwrap()
    }

    /// Weapons / armor / misc rows with the stack and socket columns, an itemtypes chain with socket columns and the
    /// four itemstatcost.txt rows (installed widths).
    fn tail_fixture(itemtypes: &str) -> Fixture {
        let mut files = HashMap::new();
        let head = "code\tname\ttype\tinvwidth\tinvheight\tstackable\tmaxstack\tgemsockets\n";
        files.insert(
            WEAPONS,
            format!("{head}hax\tHand Axe\taxe\t1\t3\t0\t0\t2\ntkf\tThrowing Knife\ttkni\t1\t2\t1\t160\t0\nodd\tOdd\taxe\t0\t0\tx\t\t\n"),
        );
        files.insert(ARMOR, format!("{head}cap\tCap\thelm\t2\t2\t\t\t2\nuap\tShako\thelm\t2\t2\t0\t0\t9\n"));
        files.insert(MISC, format!("{head}gld\tGold\tgold\t1\t1\t0\t0\t0\n"));
        files.insert(ITEMTYPES, itemtypes.to_string());
        files.insert(
            ITEMSTATCOST,
            "Stat\t*ID\tSave Bits\tSave Add\narmorclass\t31\t11\t10\ndurability\t72\t9\t0\nmaxdurability\t73\t8\t\nitem_numsockets\t194\t4\t0\n"
                .to_string(),
        );
        Fixture { files, stored: HashSet::new() }
    }

    #[test]
    fn stat_defs_keep_every_readable_row_with_blank_cells_as_zero() {
        let mut f = tail_fixture("Code\nhelm\n");
        f.files.insert(
            ITEMSTATCOST,
            "Stat\t*ID\tSave Bits\tSave Add\tSave Param Bits\tValShift\n\
             maxhp\t7\t9\t32\t\t8\nfireresist\t39\t9\t200\t\t\nitem_singleskill\t107\t3\t0\t9\t\n\
             poison_count\t326\t\t\t\t\nodd\t400\tx\t0\t0\t0\n"
                .to_string(),
        );
        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        let row = |id, name: &str, save_bits, save_add, param_bits, val_shift| StatDefRow { id, name: name.into(), save_bits, save_add, param_bits, val_shift };
        assert_eq!(
            cat.stat_defs(),
            [row(7, "maxhp", 9, 32, 0, 8), row(39, "fireresist", 9, 200, 0, 0), row(107, "item_singleskill", 3, 0, 9, 0), row(326, "poison_count", 0, 0, 0, 0)],
            "a non-number cell leaves its row out"
        );
        assert!(ItemCatalog::load(&tail_fixture("Code\nhelm\n"), DEFAULT_LANGUAGE).stat_defs().is_empty(), "no Save Param Bits / ValShift column");
    }

    #[test]
    fn tail_tables_and_socket_clamp_follow_the_installed_columns() {
        let types = "Code\tEquiv1\tMaxSockets1\tMaxSocketsLevelThreshold1\tMaxSockets2\tMaxSocketsLevelThreshold2\tMaxSockets3\n\
                     axe\tmele\t2\t25\t3\t40\t3\nmele\tweap\t0\t25\t0\t40\t0\nweap\t\t\t25\t\t40\t\n\
                     tkni\tthro\t0\t25\t0\t40\t0\nthro\tweap\t0\t25\t0\t40\t0\n\
                     helm\tarmo\t1\t25\t2\t40\t3\narmo\t\t\t25\t\t40\t\ngold\tmisc\t0\t25\t0\t40\t0\nmisc\t\t\t25\t\t40\t\n";
        let cat = ItemCatalog::load(&tail_fixture(types), DEFAULT_LANGUAGE);
        let e = |c: &str| cat.resolve(&code(c)).unwrap();
        let w = |bits, add| StatSave { bits, add };
        assert_eq!(
            cat.tail_tables(e("cap")),
            Ok(TailTables {
                armor: true,
                weapon: false,
                gold: false,
                stackable: false,
                armor_class: w(11, 10),
                max_durability: w(8, 0),
                durability: w(9, 0),
                sockets: w(4, 0),
            }),
            "an empty stackable cell is 0, an empty Save Add 0"
        );
        let kinds = |c: &str| cat.tail_tables(e(c)).map(|t| (t.armor, t.weapon, t.gold, t.stackable));
        assert_eq!(kinds("hax"), Ok((false, true, false, false)));
        assert_eq!(kinds("tkf"), Ok((false, true, false, true)), "weap through tkni -> thro");
        assert_eq!(kinds("gld"), Ok((false, false, true, false)));
        assert!(kinds("odd").unwrap_err().contains("stackable"));
        assert_eq!((e("tkf").max_stack, e("uap").gem_sockets), (Some(160), Some(9)));

        // Reader clamp: 1 .. min(area, 6, type maximum by item level, gemsockets).
        let total = |c: &str, wire, level| e(c).socket_total(wire, level);
        assert_eq!([total("cap", 3, 20), total("cap", 3, 30), total("cap", 3, 50), total("cap", 0, 50)], [Some(1), Some(2), Some(2), Some(1)]);
        assert_eq!([total("uap", 6, 25), total("uap", 6, 26), total("uap", 6, 40), total("uap", 6, 41)], [Some(1), Some(2), Some(2), Some(3)]);
        assert_eq!(total("hax", 6, 50), Some(2), "gemsockets 2 caps the type's 3");
        assert_eq!(total("odd", 3, 50), Some(0), "inventory area 0: no socket stat");

        // Without itemstatcost.txt the widths stay UNRESOLVED; without itemtypes.txt the types do.
        let mut f = tail_fixture(types);
        f.files.remove(ITEMSTATCOST);
        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        assert!(cat.tail_tables(cat.resolve(&code("cap")).unwrap()).unwrap_err().contains("itemstatcost"));
        let mut f = tail_fixture(types);
        f.files.remove(ITEMTYPES);
        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        let cap = cat.resolve(&code("cap")).unwrap();
        assert_eq!((cat.tail_tables(cap), cap.socket_total(2, 50)), (Err("itemtypes.txt not read".to_owned()), None));

        // 1.14d column names: the 1.14d level bounds.
        let old = "Code\tEquiv1\tMaxSock1\tMaxSock25\tMaxSock40\nhelm\tarmo\t1\t2\t3\narmo\t\t\t\t\n";
        let cat = ItemCatalog::load(&tail_fixture(old), DEFAULT_LANGUAGE);
        let uap = cat.resolve(&code("uap")).unwrap();
        assert_eq!(uap.type_sockets, Some(TypeSockets { max: [1, 2, 3], levels: [25, 40] }));
        assert_eq!([uap.socket_total(6, 25), uap.socket_total(6, 41)], [Some(1), Some(3)]);
    }

    #[test]
    fn durability_row_and_op_targets_follow_the_installed_columns() {
        let mut f = tail_fixture("Code\nhelm\n");
        f.files.insert(
            WEAPONS,
            "code\tname\ttype\tinvwidth\tinvheight\tnodurability\tdurability\n\
             hax\tHand Axe\taxe\t1\t3\t\t28\nsbw\tShort Bow\tbow\t2\t3\t1\t20\ntkf\tThrowing Knife\ttkni\t1\t2\t0\t\nodd\tOdd\taxe\t1\t1\tx\t5\n"
                .to_string(),
        );
        f.files.insert(
            ITEMSTATCOST,
            "Stat\t*ID\top\top stat1\top stat2\top stat3\nmaxdurability\t73\t\t\t\t\n\
             item_maxdurability_percent\t75\t13\tmaxdurability\t\t\nitem_extra_stack\t254\t\t\t\t\nodd\t300\t1\t\t\tmaxdurability\n"
                .to_string(),
        );
        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        let row = |c: &str| cat.resolve(&code(c)).unwrap().durability_row;
        assert_eq!([row("hax"), row("sbw"), row("tkf"), row("odd")], [Some(true), Some(false), Some(false), None]);
        assert_eq!(row("cap"), None, "the armor table has no nodurability column");
        assert_eq!(cat.stats_with_op_target("maxdurability"), Some(vec![75, 300]));
        assert_eq!(cat.stats_with_op_target("item_extra_stack"), Some(vec![]));
        let plain = ItemCatalog::load(&tail_fixture("Code\nhelm\n"), DEFAULT_LANGUAGE);
        assert_eq!(plain.stats_with_op_target("maxdurability"), None, "no op stat columns");
    }

    #[test]
    fn durability_percent_rule_takes_ops_1_and_13_at_any_width() {
        let rule = |op: &str, target: &str, bits: u8, add: u8| has_durability_percent_rule(format!(
            "Stat\t*ID\tSave Bits\tSave Add\tSave Param Bits\tValShift\top\top stat1\top stat2\top stat3\n\
             maxdurability\t73\t{bits}\t{add}\t\t\t\t\t\t\nitem_maxdurability_percent\t75\t{bits}\t{add}\t\t\t{op}\t{target}\t\t\n\
             item_indesctructible\t152\t1\t0\t\t\t\t\t\t\n").as_bytes());
        assert!(rule("13", "maxdurability", 8, 20) && rule("1", "maxdurability", 10, 100));
        assert!(!rule("4", "maxdurability", 8, 20) && !rule("1", "durability", 8, 20));
    }

    #[test]
    fn useable_keeps_absent_and_unknown_apart() {
        let cat = ItemCatalog::load(&fixture(), DEFAULT_LANGUAGE);
        let useable = |c: &str| cat.resolve(&code(c)).unwrap().useable;
        assert_eq!(useable("tbk"), Some(true));
        assert_eq!(useable("ci0"), Some(false), "an empty cell reads as 0");
        assert_eq!(useable("jnk"), None, "not a number");
        assert_eq!(useable("hax"), None, "the weapons row wins and its table has no useable column");
    }

    #[test]
    fn wire_code_is_trimmed_and_distinct_from_the_instance_id() {
        assert_eq!(ItemCode::from_wire(b"hax ").unwrap().as_str(), "hax");
        assert_eq!(ItemCode::from_wire(b"HAX\0").unwrap().as_str(), "hax");
        assert!(ItemCode::from_wire(b"    ").is_none());
        assert!(ItemCode::new("toolong").is_none());
        let a = ItemWire { id: Some(ServerItemId(7)), code: Some(code("hax")), ..Default::default() };
        let b = ItemWire { id: Some(ServerItemId(8)), code: Some(code("hax")), ..Default::default() };
        assert_eq!(a.code, b.code);
        assert_ne!(a.id, b.id);
    }

    #[test]
    fn resolves_row_name_size_and_art_by_column_name() {
        let cat = ItemCatalog::load(&fixture(), DEFAULT_LANGUAGE);
        let e = cat.resolve_wire(b"hax ").unwrap();
        assert_eq!((e.table, e.row), (ItemTable::Weapons, 0));
        assert_eq!(e.row_name, "Hand Axe");
        assert_eq!(e.display_name.as_deref(), Some("Hand Axe"), "first entry of a key wins");
        assert_eq!(e.inv_size, Some((1, 3)), "weapons row wins over the duplicate armor row");
        assert_eq!(e.tier_codes, ["hax".to_string(), "9ha".into(), "7ha".into()]);
        assert_eq!(e.hd_asset.as_deref(), Some("axe/hand_axe"));
        assert_eq!(e.base_icon.classic.path(), Some("data/global/items/invhax.dc6"));
        assert_eq!(e.base_icon.hd.path(), Some("data/hd/global/ui/items/weapon/axe/hand_axe.sprite"));
        assert_eq!(e.base_icon.hd_lowend.path(), Some("data/hd/global/ui/items/weapon/axe/hand_axe.lowend.sprite"));
        assert_eq!(e.unique_icon.as_ref().unwrap().classic.path(), Some("data/global/items/invhaxu.dc6"));
        assert!(e.set_icon.is_none());
        assert!(e.alternates.is_empty());
    }

    #[test]
    fn keeps_unknowns_unresolved() {
        let cat = ItemCatalog::load(&fixture(), DEFAULT_LANGUAGE);
        let bow = cat.resolve(&code("sbw")).unwrap();
        assert_eq!(bow.name_key, "sbw", "empty namestr falls back to the code");
        assert_eq!(bow.display_name, None, "no string entry: UNRESOLVED, no invented name");
        assert_eq!(
            bow.base_icon.hd,
            Art::Unresolved { candidate: Some("data/hd/global/ui/items/weapon/bow/short_bow.sprite".into()), why: "HD sprite not in storage".into() }
        );
        let set = bow.set_icon.as_ref().unwrap();
        assert!(matches!(set.classic, Art::Unresolved { candidate: Some(_), .. }));
        assert!(matches!(set.hd, Art::Unresolved { candidate: None, .. }));
        let circ = cat.resolve(&code("ci0")).unwrap();
        assert!(matches!(circ.base_icon.hd, Art::Unresolved { candidate: None, .. }), "no items.json asset");
        assert!(cat.resolve(&code("zzz")).is_none());
        assert!(cat.missing().iter().any(|(p, _)| p == MISC));
    }

    #[test]
    fn language_is_selectable_with_enus_fallback() {
        let cat = ItemCatalog::load(&fixture(), "deDE");
        assert_eq!(cat.resolve(&code("hax")).unwrap().display_name.as_deref(), Some("Handaxt"));
        assert_eq!(cat.resolve(&code("ci0")).unwrap().display_name.as_deref(), Some("Circlet"));
        assert_eq!(cat.language(), "deDE");
    }

    fn wire(quality: u8, row: WireRow, gfx: Option<u8>) -> ItemWire {
        ItemWire { quality: Some(quality), row, gfx_index: gfx, ..Default::default() }
    }

    #[test]
    fn packet_icon_applies_quality_row_and_graphic_index() {
        let cat = ItemCatalog::load(&fixture(), DEFAULT_LANGUAGE);
        let hax = cat.resolve(&code("hax")).unwrap();
        // Identified unique with its own invfile and json asset.
        let p = cat.packet_icon(hax, &wire(7, WireRow::Row(0), None));
        assert_eq!(p.icon.classic.path(), Some("data/global/items/invhaxgn.dc6"));
        assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/weapon/axe/the_gnasher.sprite"));
        assert_eq!(p.row, Some((QualityKind::Unique, 0)));
        // A row without invfile and without a json entry falls back to base HD art when stored.
        let p = cat.packet_icon(hax, &wire(7, WireRow::Row(1), None));
        assert_eq!(p.icon.classic.path(), Some("data/global/items/invhaxu.dc6"));
        assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/weapon/axe/hand_axe.sprite"));
        assert_eq!(p.icon.hd_lowend.path(), Some("data/hd/global/ui/items/weapon/axe/hand_axe.lowend.sprite"));
        assert!(p.note.contains("empty_row") && p.note.contains("base HD fallback"), "{p:?}");
        // Tiers differ: the base code's tier (hax = normcode) and `..` resolved inside the items folder.
        let p = cat.packet_icon(hax, &wire(7, WireRow::Row(4), None));
        assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/weapon/axe/giant.sprite"));
        // Unidentified, no row, not decoded, a row of another base, an unknown row: classic base uniqueinvfile. Without
        // a row record (unidentified, 4095, unknown index) HD takes the base items.json asset; an undecoded row or a
        // row of another base keeps HD UNRESOLVED.
        for (row, hd) in [
            (WireRow::NotSent, Some("data/hd/global/ui/items/weapon/axe/hand_axe.sprite")),
            (WireRow::NoRow, Some("data/hd/global/ui/items/weapon/axe/hand_axe.sprite")),
            (WireRow::NotDecoded, None),
            (WireRow::Row(2), None),
            (WireRow::Row(99), Some("data/hd/global/ui/items/weapon/axe/hand_axe.sprite")),
        ] {
            let p = cat.packet_icon(hax, &wire(7, row, None));
            assert_eq!((p.icon.classic.path(), p.row), (Some("data/global/items/invhaxu.dc6"), None), "{row:?}");
            assert_eq!(p.icon.hd.path(), hd, "{row:?}");
            assert_eq!(p.icon.hd_lowend.path().is_some(), hd.is_some(), "{row:?}");
        }
        // Identification resends the row: the same base then shows the record's picture (no state kept per item).
        let unid = cat.packet_icon(hax, &wire(7, WireRow::NotSent, None));
        let identified = cat.packet_icon(hax, &wire(7, WireRow::Row(0), None));
        assert_eq!(
            (unid.icon.hd.path(), identified.icon.hd.path()),
            (Some("data/hd/global/ui/items/weapon/axe/hand_axe.sprite"), Some("data/hd/global/ui/items/weapon/axe/the_gnasher.sprite"))
        );
        // An unidentified set item on a base with setinvfile: the base asset (short_bow is not stored here).
        let sbw = cat.resolve(&code("sbw")).unwrap();
        let p = cat.packet_icon(sbw, &wire(5, WireRow::NotSent, None));
        let short_bow = "data/hd/global/ui/items/weapon/bow/short_bow.sprite";
        assert_eq!(p.icon.hd, Art::Unresolved { candidate: Some(short_bow.into()), why: "HD sprite not in storage".into() });
        assert!(cat.packet_icon(hax, &wire(7, WireRow::Row(2), None)).note.contains("is for base amu"));
        assert!(cat.packet_icon(hax, &wire(7, WireRow::NotSent, None)).note.contains("not identified"));
        // Normal quality: the base picture.
        let p = cat.packet_icon(hax, &wire(2, WireRow::NotDecoded, None));
        assert_eq!((p.note.as_str(), p.icon.hd.path()), ("base invfile", Some("data/hd/global/ui/items/weapon/axe/hand_axe.sprite")));
        // Alternates: the index is clamped like ITEMS_GetVarInvGfxString; an undecoded index stays UNRESOLVED.
        let circ = cat.resolve(&code("ci0")).unwrap();
        assert_eq!(circ.alternates.len(), 2);
        let alt = cat.packet_icon(circ, &wire(2, WireRow::NotDecoded, Some(0)));
        assert_eq!(alt.icon.classic.path(), Some("data/global/items/invci0a.dc6"));
        let clamped = cat.packet_icon(circ, &wire(2, WireRow::NotDecoded, Some(5)));
        assert_eq!(clamped.icon.source, "InvGfx2");
        assert!(clamped.note.contains("clamped"));
        let unknown = cat.packet_icon(circ, &wire(2, WireRow::NotDecoded, None));
        assert!(unknown.icon.classic.path().is_none() && unknown.note.contains("not decoded"));
    }

    #[test]
    fn alternate_hd_pictures_and_rows_that_use_them() {
        let cat = ItemCatalog::load(&fixture(), DEFAULT_LANGUAGE);
        let amu = cat.resolve(&code("amu")).unwrap();
        assert_eq!(amu.alternates.len(), 3);
        // Magic amulet, graphic 1: InvGfx2 and `amulet2` (stored); graphic 2: `amulet3` is not stored.
        let p = cat.packet_icon(amu, &wire(4, WireRow::NotDecoded, Some(1)));
        assert_eq!(p.icon.classic.path(), Some("data/global/items/invamu2.dc6"));
        assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/armor/amulet/amulet2.sprite"));
        let p = cat.packet_icon(amu, &wire(4, WireRow::NotDecoded, Some(2)));
        assert_eq!(
            p.icon.hd,
            Art::Unresolved { candidate: Some("data/hd/global/ui/items/armor/amulet/amulet3.sprite".into()), why: "HD sprite not in storage".into() }
        );
        // Seraph's Hymn: its own invfile and asset, whatever the graphic index.
        let p = cat.packet_icon(amu, &wire(7, WireRow::Row(2), Some(0)));
        assert_eq!(p.icon.classic.path(), Some("data/global/items/invamu2.dc6"));
        assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/armor/amulet/amulet2.sprite"));
        // A unique and a set amulet without invfile whose asset is the base asset: alternate by graphic index.
        for (q, row) in [(7, 3), (5, 1)] {
            let p = cat.packet_icon(amu, &wire(q, WireRow::Row(row), Some(1)));
            assert_eq!(p.icon.classic.path(), Some("data/global/items/invamu2.dc6"), "{q} {row}");
            assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/armor/amulet/amulet2.sprite"), "{q} {row}");
            assert!(p.note.contains("alternate by graphic index"), "{}", p.note);
            assert_eq!(p.row.map(|r| r.1), Some(row));
        }
        // Unidentified unique / set amulet: no row record, the alternate by graphic index like any amulet.
        for q in [7, 5] {
            let p = cat.packet_icon(amu, &wire(q, WireRow::NotSent, Some(1)));
            assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/armor/amulet/amulet2.sprite"), "{q}");
            assert_eq!(p.row, None);
        }
        // Tiers differ and the base row has no tier codes or stored base HD art: UNRESOLVED.
        let circ = cat.resolve(&code("ci0")).unwrap();
        let p = cat.packet_icon(circ, &wire(7, WireRow::Row(5), Some(0)));
        assert!(matches!(&p.icon.hd, Art::Unresolved { why, .. } if why.contains("tier")), "{p:?}");
    }

    #[test]
    fn quality_hd_icons_match_namespaced_flat_keys_and_fall_back_to_base_art() {
        let mut f = fixture();
        f.files.insert(
            MISC,
            "code\tname\ttype\tinvwidth\tinvheight\tinvfile\n\
             rin\tRing\tring\t1\t1\tinvrin\n\
             t01\tScroll Tome\tbook\t1\t2\tinvtome\n\
             t02\tRelic Blade\tbook\t1\t2\tinvrelic\n"
                .to_string(),
        );
        f.files.get_mut(ITEMTYPES).unwrap().push_str("Ring\tring\tmisc\t\t3\tinvrin1\tinvrin2\tinvrin3\t\t\t\n");
        f.files.insert(
            ITEMS_JSON,
            r#"[
                {"hax":{"asset":"axe/hand_axe"}},
                {"sbw":{"asset":"bow/short_bow"}},
                {"rin":{"asset":"ring/ring"}},
                {"t01":{"asset":"custom/tome"}},
                {"t02":{"asset":"custom/relic"}}
            ]"#
            .to_string(),
        );
        f.files.insert(
            UNIQUEITEMS,
            "index\t*ID\tcode\tinvfile\n\
             pack:TomeOfSparks\t0\tt01\t\n\
             pack:ShadowBlade2\t1\tt02\t\n\
             pack:BandOfEchoesX\t2\trin\t\n\
             pack:The Gnasher\t3\thax\tinvhaxgn\n\
             pack:MissingAssetUnique\t4\thax\tinvcustom\n\
             pack:MissingJsonUnique\t5\trin\t\n\
             pack:MissingBothUnique\t6\tsbw\tinvcustom\n\
             pack:MissingTierUnique\t7\tt01\t\n\
             pack:PrefixedItem\t8\thax\t\n\
             CamelEdge\t9\thax\t\n\
             Chapter 1: The Gnasher\t10\thax\t\n\
             pack:---\t11\thax\t\n"
                .to_string(),
        );
        f.files.insert(
            SETITEMS,
            "index\t*ID\titem\tinvfile\n\
             pack:SetTomeAlpha\t0\tt01\t\n\
             pack:SetWithoutJson\t1\tt02\t\n\
             pack:SetMissingSprite\t2\thax\tinvcustom\n"
                .to_string(),
        );
        f.files.insert(
            UNIQUES_JSON,
            r#"[
                {"": {"normal":"axe/the_gnasher","uber":"axe/the_gnasher","ultra":"axe/the_gnasher"}},
                {"tomeofsparks":{"normal":"custom/tome","uber":"custom/tome","ultra":"custom/tome"}},
                {"ShadowBlade2":{"normal":"custom/relic_unique","uber":"custom/relic_unique","ultra":"custom/relic_unique"}},
                {"bandofechoesx":{"normal":"ring/ring","uber":"ring/ring","ultra":"ring/ring"}},
                {"the_gnasher":{"normal":"axe/the_gnasher","uber":"axe/the_gnasher","ultra":"axe/the_gnasher"}},
                {"missingassetunique":{"normal":"axe/not_stored","uber":"axe/not_stored","ultra":"axe/not_stored"}},
                {"missingbothunique":{"normal":"bow/not_stored","uber":"bow/not_stored","ultra":"bow/not_stored"}},
                {"missingtierunique":{"normal":"custom/a","uber":"custom/b","ultra":"custom/c"}},
                {"pack_prefixed_item":{"normal":"axe/giant","uber":"axe/giant","ultra":"axe/giant"}},
                {"prefixed_item":{"normal":"axe/the_gnasher","uber":"axe/the_gnasher","ultra":"axe/the_gnasher"}},
                {"camel_edge":{"normal":"axe/giant","uber":"axe/giant","ultra":"axe/giant"}},
                {"cameledge":{"normal":"axe/the_gnasher","uber":"axe/the_gnasher","ultra":"axe/the_gnasher"}}
            ]"#
            .to_string(),
        );
        f.files.insert(
            SETS_JSON,
            r#"[
                {"settomealpha":{"normal":"custom/tome_set","uber":"custom/tome_set","ultra":"custom/tome_set"}},
                {"setmissingsprite":{"normal":"axe/not_stored","uber":"axe/not_stored","ultra":"axe/not_stored"}}
            ]"#
            .to_string(),
        );
        for p in [
            "data/hd/global/ui/items/misc/custom/tome.sprite",
            "data/hd/global/ui/items/misc/custom/tome_set.sprite",
            "data/hd/global/ui/items/misc/custom/relic.sprite",
            "data/hd/global/ui/items/misc/custom/relic_unique.sprite",
            "data/hd/global/ui/items/misc/ring/ring.sprite",
            "data/hd/global/ui/items/misc/ring/ring1.sprite",
            "data/hd/global/ui/items/misc/ring/ring2.sprite",
        ] {
            f.stored.insert(p.to_string());
        }
        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        let hax = cat.resolve(&code("hax")).unwrap();
        let sbw = cat.resolve(&code("sbw")).unwrap();
        let rin = cat.resolve(&code("rin")).unwrap();
        let t01 = cat.resolve(&code("t01")).unwrap();
        let t02 = cat.resolve(&code("t02")).unwrap();

        // Namespaced flat CamelCase and digit keys resolve their exact JSON sprites.
        let p = cat.packet_icon(t01, &wire(7, WireRow::Row(0), None));
        assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/misc/custom/tome.sprite"));
        assert_eq!(cat.quality_row(QualityKind::Unique, 0).unwrap().hd_key, "tomeofsparks");
        let p = cat.packet_icon(t02, &wire(7, WireRow::Row(1), None));
        assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/misc/custom/relic_unique.sprite"));
        // Namespaced snake_case key matches retail-style uniques.json entry.
        let p = cat.packet_icon(hax, &wire(7, WireRow::Row(3), None));
        assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/weapon/axe/the_gnasher.sprite"));
        assert_eq!(cat.quality_row(QualityKind::Unique, 3).unwrap().hd_key, "the_gnasher");
        // Namespaced VarInvGfx unique matching base asset uses graphic index, or falls back to base sprite if that alternate is absent.
        let p = cat.packet_icon(rin, &wire(7, WireRow::Row(2), Some(1)));
        assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/misc/ring/ring2.sprite"));
        let p = cat.packet_icon(rin, &wire(7, WireRow::Row(2), Some(2)));
        assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/misc/ring/ring.sprite"));
        // Missing unique HD sprite in storage falls back cleanly to stored base HD sprite.
        let p = cat.packet_icon(hax, &wire(7, WireRow::Row(4), None));
        assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/weapon/axe/hand_axe.sprite"));
        assert!(p.note.contains("base HD fallback"), "{p:?}");
        // Missing uniques.json entry on a VarInvGfx base falls back to alternate by graphic index, or base sprite if that alternate is missing.
        let p = cat.packet_icon(rin, &wire(7, WireRow::Row(5), Some(0)));
        assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/misc/ring/ring1.sprite"));
        let p = cat.packet_icon(rin, &wire(7, WireRow::Row(5), Some(2)));
        assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/misc/ring/ring.sprite"));
        let p = cat.packet_icon(rin, &wire(7, WireRow::Row(5), None));
        assert!(p.icon.hd.path().is_none(), "undecoded graphic index stays unresolved");
        // When neither unique nor base HD sprite exists in storage, keep the missing unique candidate unresolved.
        let p = cat.packet_icon(sbw, &wire(7, WireRow::Row(6), None));
        assert_eq!(
            p.icon.hd,
            Art::Unresolved {
                candidate: Some("data/hd/global/ui/items/weapon/bow/not_stored.sprite".into()),
                why: "HD sprite not in storage".into(),
            }
        );
        // Unresolved tier falls back to stored base HD sprite when available.
        let p = cat.packet_icon(t01, &wire(7, WireRow::Row(7), None));
        assert_eq!(p.icon.hd.path(), Some("data/hd/global/ui/items/misc/custom/tome.sprite"));
        assert!(p.note.contains("base HD fallback"), "{p:?}");
        // Set items: namespaced flat key, missing sets.json entry, and missing custom HD sprite all resolve.
        assert_eq!(cat.packet_icon(t01, &wire(5, WireRow::Row(0), None)).icon.hd.path(), Some("data/hd/global/ui/items/misc/custom/tome_set.sprite"));
        assert_eq!(cat.packet_icon(t02, &wire(5, WireRow::Row(1), None)).icon.hd.path(), Some("data/hd/global/ui/items/misc/custom/relic.sprite"));
        assert_eq!(cat.packet_icon(hax, &wire(5, WireRow::Row(2), None)).icon.hd.path(), Some("data/hd/global/ui/items/weapon/axe/hand_axe.sprite"));
        // Precedence: prefixed key beats unprefixed local key, and snake_case beats flat.
        assert_eq!(cat.packet_icon(hax, &wire(7, WireRow::Row(8), None)).icon.hd.path(), Some("data/hd/global/ui/items/weapon/axe/giant.sprite"));
        assert_eq!(cat.quality_row(QualityKind::Unique, 8).unwrap().hd_key, "pack_prefixed_item");
        assert_eq!(cat.packet_icon(hax, &wire(7, WireRow::Row(9), None)).icon.hd.path(), Some("data/hd/global/ui/items/weapon/axe/giant.sprite"));
        assert_eq!(cat.quality_row(QualityKind::Unique, 9).unwrap().hd_key, "camel_edge");
        // Prose colon names do not strip a namespace prefix, and punctuation-only local keys do not match empty JSON entries.
        let prose = cat.packet_icon(hax, &wire(7, WireRow::Row(10), None));
        assert!(cat.quality_row(QualityKind::Unique, 10).unwrap().hd_tiers.is_none());
        assert_eq!(prose.icon.hd.path(), Some("data/hd/global/ui/items/weapon/axe/hand_axe.sprite"));
        let punct = cat.packet_icon(hax, &wire(7, WireRow::Row(11), None));
        assert!(cat.quality_row(QualityKind::Unique, 11).unwrap().hd_tiers.is_none());
        assert_eq!(punct.icon.hd.path(), Some("data/hd/global/ui/items/weapon/axe/hand_axe.sprite"));
    }

    #[test]
    fn inventory_graphic_variants_select_files_at_each_resolution() {
        let mut f = fixture();
        f.files.insert(MISC,
            "code\tname\ttype\tinvwidth\tinvheight\tinvfile\n\
             rin\tRing\tring\t1\t1\tinvrin\n\
             cm3\tGrand Charm\tlcha\t1\t3\tinvcharm\n\
             jew\tJewel\tjewl\t1\t1\tinvjewel\n".to_owned());
        f.files.get_mut(ITEMTYPES).unwrap().push_str(
            "Ring\tring\tmisc\t\t5\tinvrin1\tinvrin2\tinvrin3\tinvrin4\tinvrin5\t\n\
             Grand Charm\tlcha\tmisc\t\t3\tinvcharm1\tinvcharm2\tinvcharm3\t\t\t\n\
             Jewel\tjewl\tmisc\t\t6\tinvjewel1\tinvjewel2\tinvjewel3\tinvjewel4\tinvjewel5\tinvjewel6\n");
        f.files.insert(ITEMS_JSON, r#"[{
            "rin":{"asset":"ring/ring"},
            "cm3":{"asset":"charm/charm_large"},
            "jew":{"asset":"gem/perfect_diamond"}
        }]"#.to_owned());

        let variants = [("rin", "ring/ring", 5), ("cm3", "charm/charm_large", 3), ("jew", "gem/perfect_diamond", 6)];
        let prefix = "data/hd/global/ui/items/misc/";
        let paths = |asset: &str, number: u8| (
            format!("{prefix}{asset}{number}.sprite"),
            format!("{prefix}{asset}{number}.lowend.sprite"),
        );
        for (item, asset, count) in variants {
            f.stored.insert(format!("{prefix}{asset}.sprite"));
            for number in 1..=count {
                let (hd, low) = paths(asset, number);
                f.stored.insert(hd);
                // A missing low-end asset must preserve the selected file's identity.
                if (item, number) != ("rin", 5) {
                    f.stored.insert(low);
                }
            }
        }
        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        for (item, asset, count) in variants {
            let entry = cat.resolve(&code(item)).unwrap();
            assert_eq!(entry.alternates.len(), usize::from(count));
            let unknown = cat.packet_icon(entry, &wire(4, WireRow::NotDecoded, None));
            assert!(unknown.icon.hd.path().is_none() && unknown.icon.hd_lowend.path().is_none());
            for gfx in 0..8 {
                let number = (gfx + 1).min(count);
                let (hd, low) = paths(asset, number);
                let picked = cat.packet_icon(entry, &wire(4, WireRow::NotDecoded, Some(gfx)));
                assert_eq!(picked.icon.hd.path(), Some(hd.as_str()), "{item}: {gfx}");
                if (item, number) == ("rin", 5) {
                    assert!(matches!(picked.icon.hd_lowend, Art::Unresolved { candidate: Some(path), .. } if path == low));
                } else {
                    assert_eq!(picked.icon.hd_lowend.path(), Some(low.as_str()), "{item}: {gfx}");
                }
            }
        }
    }

    #[test]
    fn quality_rows_ids_names_keys_and_type_chains() {
        let cat = ItemCatalog::load(&fixture(), DEFAULT_LANGUAGE);
        let hymn = cat.quality_row(QualityKind::Unique, 2).unwrap();
        assert_eq!(
            (hymn.index.as_str(), hymn.hd_key.as_str(), hymn.code.as_ref().map(ItemCode::as_str)),
            ("Seraph's Hymn", "seraphs_hymn", Some("amu"))
        );
        assert_eq!(hymn.display_name.as_deref(), Some("Seraph's Hymn"));
        assert_eq!(cat.quality_row(QualityKind::Unique, 1).unwrap().display_name, None, "no string: UNRESOLVED");
        let mark = cat.quality_row(QualityKind::Set, 1).unwrap();
        assert_eq!(mark.index, "Natalya's Mark", "record index without the Expansion row");
        assert!(cat.quality_row(QualityKind::Set, 2).is_none());
        for (index, key) in [
            ("The Gnasher", "the_gnasher"),
            ("McAuley's Paragon", "mc_auleys_paragon"),
            ("KhalimFlail", "khalim_flail"),
            ("Cutthroat1", "cutthroat_1"),
            ("Ars Al'Diablolos", "ars_aldiablolos"),
            ("Tal Rasha's Fire-Spun Cloth", "tal_rashas_fire_spun_cloth"),
            ("Que-Hegan's Wisdon", "que_hegans_wisdon"),
        ] {
            assert_eq!(hd_quality_key(index), key);
        }
        let hax = cat.resolve(&code("hax")).unwrap();
        assert!(hax.is_type("axe") && hax.is_type("mele") && hax.is_type("weap") && !hax.is_type("helm"));
        assert!(cat.resolve(&code("tbk")).unwrap().is_type("book"));
        assert_eq!(hd_stem(ItemTable::Misc, "../../x"), None);
        assert_eq!(
            hd_stem(ItemTable::Misc, "../misc/body_part/fragment_cold").as_deref(),
            Some("data/hd/global/ui/items/misc/body_part/fragment_cold")
        );
    }

    /// The name tables beside [`fixture`]: suffixes with an `Expansion` row, an empty prefix key, an automagic
    /// record, rare names (one only in ui.json), runes, low quality, and the name formats.
    fn names_fixture() -> Fixture {
        let mut f = fixture();
        let files = &mut f.files;
        files.insert(MAGICSUFFIX, "Name\tversion\nof Health\t0\nExpansion\t\nof Apocalypse\t100\n".to_string());
        files.insert(MAGICPREFIX, "Name\tversion\n\t0\nSturdy\t0\n".to_string());
        files.insert(AUTOMAGIC, "Name\tversion\nFletcher's\t0\n".to_string());
        files.insert(RARESUFFIX, "name\tversion\nbite\t0\nstrap\t0\n".to_string());
        files.insert(RAREPREFIX, "name\tversion\nBeast\t0\n".to_string());
        files.insert(
            RUNES,
            "Name\t*Rune Name\tcomplete\nRuneword1\tAncients' Pledge\t1\nRuneword2\tNo String\t1\nRuneword171\tBulwark\t1\n".to_string(),
        );
        files.insert(LOWQUALITYITEMS, "Name\nCrude\nCracked\n".to_string());
        files.insert(
            STRING_FILES[1],
            r#"[{"Key":"Seraph's Hymn","enUS":"Seraph's Hymn"},{"id":20507,"Key":"Runeword1","enUS":"Ancients' Pledge","deDE":"Schwur der Urahnen"},
                {"id":27360,"Key":"Runeword171","enUS":"Bulwark"}]"#
                .to_string(),
        );
        files.insert(
            STRING_FILES[2],
            r#"[{"id":1727,"Key":"Hiquality","enUS":"Superior","deDE":"[fs]gute[ms]guter"},
                {"id":2001,"Key":"of Health","enUS":"of Health","deDE":"der Gesundheit"},
                {"id":2002,"Key":"Sturdy","enUS":"Sturdy","deDE":"[ms]robuster[fs]robuste"},
                {"id":2325,"Key":"bite","enUS":"Bite"},{"id":2282,"Key":"Beast","enUS":"Beast"},
                {"id":20910,"Key":"Crude","enUS":"Crude"}]"#
                .to_string(),
        );
        files.insert(
            NAME_STRING_FILES[0],
            r#"[{"id":1714,"Key":"MagicFormat","enUS":"%0 %1 %2","deDE":"a0n1:%0 %1 %2"},
                {"Key":"ItemNameMagicFormatPrefixOnly","enUS":"%0 %1","deDE":"a0n1:%0 %1"},
                {"Key":"ItemNameMagicFormatSuffixOnly","enUS":"%0 %1","deDE":"a1n0:%0 %1"},
                {"Key":"RareFormat","enUS":"%0 %1"},{"Key":"HiqualityFormat","enUS":"%0 %1","deDE":"a0n1:%0 %1"},{"Key":"LowqualityFormat","enUS":"%0 %1"},
                {"id":1717,"Key":"PlayerBodyPartFormat","enUS":"%0 %1","deDE":"a0n1:%0 %1","frFR":"a0n1:%1 %0"},
                {"id":10087,"Key":"PlayerNameOnItemstring","enUS":"%s's","deDE":"%ss","frFR":"de %s"},
                {"id":10088,"Key":"PlayerNameOnItemstringX","enUS":"%s'","deDE":"%s'","frFR":"de %s"},
                {"id":2442,"Key":"strap","enUS":"Strap"},{"Key":"Unrelated","enUS":"not kept"}]"#
                .to_string(),
        );
        f
    }

    #[test]
    fn namespaced_string_files_are_one_folder_deep_json_in_sorted_order() {
        let paths = [
            "data/local/lng/strings/z_ns/b.json",
            r"Data\Local\Lng\Strings\Custom_Pack\Zed.JSON",
            "data/local/lng/strings/z_ns/a.json",
            "data/local/lng/strings/custom_pack/zed.json",
            "data/local/lng/strings/ui.json",
            "data/local/lng/strings/z_ns/notes.txt",
            "data/local/lng/strings/z_ns/deeper/c.json",
            "data/local/lng/strings/z_ns/.json",
            "data/local/lng/strings//d.json",
            "data/global/excel/z_ns/a.json",
        ];
        assert_eq!(
            namespaced_string_files(paths),
            [
                "data/local/lng/strings/custom_pack/zed.json",
                "data/local/lng/strings/z_ns/a.json",
                "data/local/lng/strings/z_ns/b.json",
            ]
        );
        assert!(namespaced_string_files(["data/local/lng/strings/ui.json"]).is_empty());
    }

    #[test]
    fn namespaced_string_files_replace_retail_names_last_sorted_file_first() {
        let retail = ItemCatalog::load(&names_fixture(), DEFAULT_LANGUAGE);
        let mut f = names_fixture();
        let ns = "data/local/lng/strings/sample_mod";
        f.files.insert(
            "data/local/lng/strings/sample_mod/a.json",
            "\u{feff}[{\"Key\":\"Beast\",\"enUS\":\"Beastly A\"},{\"Key\":\"Beast\",\"enUS\":\"second in file\"},\
             {\"Key\":\"strap\",\"enUS\":\"Strap A\"},{\"Key\":\"of Health\",\"deDE\":\"nur deutsch\"}]"
                .to_string(),
        );
        f.files.insert(
            "data/local/lng/strings/sample_mod/z_overrides.json",
            r#"[{"Key":"Beast","enUS":"Beastly Z"},{"id":20507,"Key":"Runeword1","enUS":"Pledge Z"}]"#.to_string(),
        );
        f.files.insert("data/local/lng/strings/sample_mod/broken.json", "[{".to_string());
        f.files.insert("data/local/lng/strings/sample_mod/readme.txt", r#"[{"Key":"bite","enUS":"no"}]"#.to_string());
        f.files.insert("data/local/lng/strings/loose.json", r#"[{"Key":"bite","enUS":"no"}]"#.to_string());
        assert_eq!(f.namespaced_strings().len(), 3, "{ns}");
        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        let name = |cat: &ItemCatalog, n: u16| cat.rare_affix(n).and_then(|e| e.display_name.clone());
        assert_eq!(name(&retail, 3).as_deref(), Some("Beast"));
        assert_eq!(name(&cat, 3).as_deref(), Some("Beastly Z"), "the later file wins, then the retail files");
        assert_eq!(name(&cat, 2).as_deref(), Some("Strap A"), "a key kept only in ui.json is replaced too");
        assert_eq!(name(&cat, 1).as_deref(), Some("Bite"), "a top-level file and a non-JSON file are not namespaced");
        assert_eq!(cat.magic_affix(1).and_then(|e| e.display_name.clone()).as_deref(), Some("of Health"), "no enUS fallback needed");
        assert_eq!(cat.runeword(20507).and_then(|r| r.display_name.as_deref()), Some("Pledge Z"));
        assert_eq!(retail.runeword(20507).and_then(|r| r.display_name.as_deref()), Some("Ancients' Pledge"));
        let german = ItemCatalog::load(&f, "deDE");
        assert_eq!(german.magic_affix(1).and_then(|e| e.display_name.clone()).as_deref(), Some("nur deutsch"));
    }

    #[test]
    fn namespaced_pack_keys_bare_gem_letters_and_d2r_overrides_resolve() {
        let mut f = fixture();
        f.files.insert(
            WEAPONS,
            "name\ttype\tcode\tnamestr\tinvwidth\tinvheight\tinvfile\n\
             Dagger\tknif\tdgr\tcustompack:142\t1\t2\tinvdgr\n"
                .to_string(),
        );
        f.files.insert(
            MISC,
            "code\tname\tnamestr\thasinv\n\
             rin\tRing\trin\t0\n\
             r13\tShael Rune\tr13\t0\n"
                .to_string(),
        );
        f.files.insert(GEMS, "code\tletter\nr13\tSha\n".to_string());
        f.files.insert(STRING_FILES[0], r#"[{"id":1,"Key":"rin","enUS":"Ring"}]"#.to_string());
        f.files.insert(
            "data/local/lng/strings/custompack/pack.json",
            r#"[{"Key":"142","enUS":"Dagger (1)"},{"Key":"142","enUS":"Dagger Duplicate"}]"#.to_string(),
        );
        f.files.insert(
            "data/local/lng/strings/custompack/overrides.json",
            r#"[{"Key":"d2r:rin","enUS":"Custom Ring"}]"#.to_string(),
        );
        f.files.insert(
            "data/local/lng/strings/otherpack/runes.json",
            r#"[{"Key":"Sha","enUS":"Shael"}]"#.to_string(),
        );
        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        assert_eq!(cat.resolve(&code("dgr")).unwrap().display_name.as_deref(), Some("Dagger (1)"));
        assert_eq!(cat.resolve(&code("r13")).unwrap().rune_letter.as_deref(), Some("Shael"));
        assert_eq!(cat.resolve(&code("rin")).unwrap().display_name.as_deref(), Some("Custom Ring"));

        let mut map = HashMap::from([("rin".to_string(), "Ring".to_string())]);
        insert_namespaced_strings(
            &mut map,
            "data/local/lng/strings/custompack/overrides.json",
            br#"[{"Key":"D2R:rin","enUS":"Upper Override"}]"#,
            DEFAULT_LANGUAGE,
        );
        assert_eq!(map.get("rin").map(String::as_str), Some("Upper Override"));
    }

    /// Live parity with the server order; needs `D2R_GAME_FILES` and `D2R_MOD_DIR`.
    #[test]
    #[ignore = "needs an installed game and an exported package"]
    fn live_package_namespaced_files_are_listed_in_the_server_order() {
        let package = std::path::PathBuf::from(std::env::var_os("D2R_MOD_DIR").expect("D2R_MOD_DIR"));
        let game = crate::gamefiles::require();
        let manifest = d2_mod::ModManifest::load_from_file(&package.join("mod.toml")).unwrap();
        let roots = d2_mod::resolve_asset_overlays([(package.as_path(), &manifest)]).unwrap();
        game.mount_overlays(&roots).unwrap();
        let mut expected = Vec::new();
        for namespace in std::fs::read_dir(package.join("data/local/lng/strings")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir()) {
            for file in std::fs::read_dir(&namespace).unwrap().map(|e| e.unwrap().path()) {
                let name = file.file_name().unwrap().to_string_lossy().to_ascii_lowercase();
                if name.ends_with(".json") {
                    expected.push(format!("{NAMESPACED_STRINGS}{}/{name}", namespace.file_name().unwrap().to_string_lossy().to_ascii_lowercase()));
                }
            }
        }
        expected.sort();
        assert!(!expected.is_empty());
        assert_eq!(overlay_string_files(game), expected);
        eprintln!("live namespaced files: {expected:?}");
        let items = ItemCatalog::load(game, DEFAULT_LANGUAGE);
        let monsters = crate::monster_catalog::MonsterCatalog::load(game, DEFAULT_LANGUAGE);
        for file in &expected {
            assert!(!items.missing().iter().any(|(p, _)| p == file), "{file}");
            assert!(!monsters.missing().iter().any(|(p, _)| p == file), "{file}");
        }
    }

    #[test]
    fn name_tables_follow_the_combined_record_order() {
        let cat = ItemCatalog::load(&names_fixture(), DEFAULT_LANGUAGE);
        let rec = |e: Option<&AffixEntry>| e.map(|e| (e.table, e.row, e.key.clone(), e.display_name.clone()));
        let s = |v: &str| Some(v.to_string());
        assert_eq!(rec(cat.magic_affix(1)), Some((AffixTable::MagicSuffix, 0, "of Health".into(), s("of Health"))));
        assert_eq!(rec(cat.magic_affix(2)), Some((AffixTable::MagicSuffix, 1, "of Apocalypse".into(), None)), "Expansion row skipped");
        assert_eq!(rec(cat.magic_suffix(2)), rec(cat.magic_affix(2)));
        assert_eq!(rec(cat.magic_prefix(1)), Some((AffixTable::MagicPrefix, 0, String::new(), None)), "empty key: no string");
        assert_eq!(rec(cat.magic_prefix(2)), Some((AffixTable::MagicPrefix, 1, "Sturdy".into(), s("Sturdy"))));
        assert_eq!(cat.magic_prefix(2), cat.magic_affix(4), "prefix counted from the first magicprefix record");
        assert_eq!(cat.magic_prefix(3).map(|e| e.table), Some(AffixTable::AutoMagic));
        assert!(cat.magic_prefix(0).is_none() && cat.magic_affix(0).is_none() && cat.magic_affix(6).is_none() && cat.magic_prefix(4).is_none());
        assert_eq!(rec(cat.rare_affix(1)), Some((AffixTable::RareSuffix, 0, "bite".into(), s("Bite"))));
        assert_eq!(rec(cat.rare_affix(2)), Some((AffixTable::RareSuffix, 1, "strap".into(), s("Strap"))), "key only in ui.json");
        assert_eq!(rec(cat.rare_affix(3)), Some((AffixTable::RarePrefix, 0, "Beast".into(), s("Beast"))));
        assert!(cat.rare_affix(0).is_none() && cat.rare_affix(4).is_none());
        let rw = cat.runeword(20507).unwrap();
        assert_eq!((rw.row, rw.key.as_str(), rw.display_name.as_deref()), (0, "Runeword1", Some("Ancients' Pledge")));
        assert!(cat.runeword(0).is_none(), "Runeword2 has no string id");
        assert!(cat.missing().iter().any(|(p, _)| p == NAME_STRING_FILES[1]));
        // Without magicsuffix.txt the prefix offset is unknown: no magic records at all.
        let mut f = names_fixture();
        f.files.remove(MAGICSUFFIX);
        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        assert!(cat.magic_prefix(2).is_none() && cat.magic_affix(1).is_none());
        assert!(cat.rare_affix(1).is_some());
    }

    #[test]
    fn instance_names_compose_only_resolved_parts() {
        let cat = ItemCatalog::load(&names_fixture(), DEFAULT_LANGUAGE);
        let hax = cat.resolve(&code("hax")).unwrap();
        let name = |names: WireNames, rw: WireRuneword| match cat.instance_name(hax, names, rw) {
            InstanceName::Final { name, base_name, .. } => Ok((name, base_name)),
            other => Err(other),
        };
        let none = WireRuneword::None;
        let fin = |n: &str, b: Option<&str>| -> Result<(String, Option<String>), InstanceName> { Ok((n.to_string(), b.map(str::to_string))) };
        assert_eq!(name(WireNames::Magic { prefix: 2, suffix: 1 }, none), fin("Sturdy Hand Axe of Health", None));
        assert_eq!(name(WireNames::Magic { prefix: 2, suffix: 0 }, none), fin("Sturdy Hand Axe", None));
        assert_eq!(name(WireNames::Magic { prefix: 0, suffix: 1 }, none), fin("Hand Axe of Health", None));
        assert_eq!(name(WireNames::Rare { prefix: 3, suffix: 1 }, none), fin("Beast Bite", Some("Hand Axe")));
        assert_eq!(name(WireNames::Rare { prefix: 3, suffix: 2 }, none), fin("Beast Strap", Some("Hand Axe")));
        assert_eq!(name(WireNames::FileIndex { quality: 3, index: 0 }, none), fin("Superior Hand Axe", None));
        assert_eq!(name(WireNames::FileIndex { quality: 1, index: 0 }, none), fin("Crude Hand Axe", None));
        // The runeword decides over the quality fields; the base name goes under it.
        assert_eq!(name(WireNames::Normal, WireRuneword::Id(20507)), fin("Ancients' Pledge", Some("Hand Axe")));
        // A runeword string id past the stock tables: shown, PROVISIONAL, never final.
        match cat.instance_name(hax, WireNames::Normal, WireRuneword::Id(27360)) {
            InstanceName::Provisional { name, base_name, note } => {
                assert_eq!((name.as_str(), base_name.as_deref()), ("Bulwark", Some("Hand Axe")));
                assert!(note.contains("past the stock 1.14d string tables"), "{note}");
            }
            other => panic!("{other:?}"),
        }
        let unresolved = |names: WireNames, rw: WireRuneword, part: &str| match cat.instance_name(hax, names, rw) {
            InstanceName::Unresolved(why) => assert!(why.contains(part), "{names:?}: {why}"),
            other => panic!("{names:?} {rw:?}: {other:?}"),
        };
        unresolved(WireNames::Magic { prefix: 0, suffix: 2 }, none, "\"of Apocalypse\" has no string");
        unresolved(WireNames::Magic { prefix: 1, suffix: 1 }, none, "has no string");
        unresolved(WireNames::Magic { prefix: 3, suffix: 0 }, none, "AutoMagic row 0, not MagicPrefix");
        unresolved(WireNames::Magic { prefix: 9, suffix: 0 }, none, "no record");
        unresolved(WireNames::Magic { prefix: 0, suffix: 0 }, none, "without prefix and suffix");
        unresolved(WireNames::Rare { prefix: 1, suffix: 3 }, none, "not RarePrefix");
        unresolved(WireNames::Rare { prefix: 0, suffix: 1 }, none, "no record");
        unresolved(WireNames::FileIndex { quality: 1, index: 1 }, none, "\"Cracked\" has no string");
        unresolved(WireNames::FileIndex { quality: 1, index: 7 }, none, "no lowqualityitems.txt record");
        unresolved(WireNames::Tempered { prefix: 1, suffix: 1 }, none, "not identified");
        unresolved(WireNames::QualityRow, none, "uniqueitems / setitems");
        unresolved(WireNames::Normal, WireRuneword::Id(9), "string id 9");
        assert_eq!(cat.instance_name(hax, WireNames::NotSent, none), InstanceName::Unidentified);
        assert_eq!(cat.instance_name(hax, WireNames::NotDecoded, none), InstanceName::NotDecoded);
        assert_eq!(cat.instance_name(hax, WireNames::Normal, WireRuneword::NotDecoded), InstanceName::NotDecoded);
        assert_eq!(cat.instance_name(hax, WireNames::Normal, none), InstanceName::Base);
        // A base without a string never yields a composed name.
        let bow = cat.resolve(&code("sbw")).unwrap();
        assert!(
            matches!(cat.instance_name(bow, WireNames::Magic { prefix: 2, suffix: 1 }, none), InstanceName::Unresolved(w) if w.contains("base name key"))
        );
        assert!(matches!(cat.instance_name(bow, WireNames::Rare { prefix: 3, suffix: 1 }, none), InstanceName::Final { base_name: None, .. }));
        // No formats read: UNRESOLVED.
        let mut f = names_fixture();
        f.files.remove(NAME_STRING_FILES[0]);
        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        let hax = cat.resolve(&code("hax")).unwrap();
        assert!(
            matches!(cat.instance_name(hax, WireNames::Magic { prefix: 2, suffix: 1 }, none), InstanceName::Unresolved(w) if w.contains("MagicFormat not read"))
        );
    }

    #[test]
    fn owner_names_take_the_possessive_and_the_owner_format_in_each_languages_order() {
        let load = |language: &str| {
            let mut f = names_fixture();
            f.files.insert(MISC, "name\ttype\tcode\tnamestr\tinvwidth\tinvheight\tinvfile\nEar\tplay\tear\tear\t1\t1\tinvear\n".to_string());
            let strings = f.files[STRING_FILES[1]].replacen("[{", r#"[{"Key":"ear","enUS":"Ear","deDE":"Ohr","frFR":"[fs]Oreille"},{"#, 1);
            f.files.insert(STRING_FILES[1], strings);
            ItemCatalog::load(&f, language)
        };
        let fin = |n: InstanceName| match n {
            InstanceName::Final { name, base_name: None, .. } => name,
            other => panic!("{other:?}"),
        };
        let prov = |n: InstanceName| match n {
            InstanceName::Provisional { name, base_name: None, note } => (name, note),
            other => panic!("{other:?}"),
        };
        let why = |n: InstanceName| match n {
            InstanceName::Unresolved(why) => why,
            other => panic!("{other:?}"),
        };
        let cat = load(DEFAULT_LANGUAGE);
        let ear = cat.resolve(&code("ear")).unwrap();
        assert_eq!(fin(cat.ear_name(ear, b"Rival")), "Rival's Ear");
        let (name, note) = prov(cat.ear_name(ear, b"Marcus"));
        assert_eq!(name, "Marcus' Ear");
        assert!(note.contains("PlayerNameOnItemstringX for a name ending in s"), "{note}");
        // A personalized item: the owner before its own name line, always PROVISIONAL.
        let (line, note) = cat.personalized_name(b"Bob", "Sturdy Hand Axe of Health").unwrap();
        assert_eq!(line, "Bob's Sturdy Hand Axe of Health");
        assert!(note.contains("unconfirmed"), "{note}");
        // Each language's order and possessive: deDE `%ss`, frFR `de %s` after the noun (its marker: agreement).
        let de = load("deDE");
        assert_eq!(fin(de.ear_name(de.resolve(&code("ear")).unwrap(), b"Rival")), "Rivals Ohr");
        let fr = load("frFR");
        let (name, note) = prov(fr.ear_name(fr.resolve(&code("ear")).unwrap(), b"Rival"));
        assert_eq!(name, "Oreille de Rival");
        assert!(note.contains("gender agreement a0n1"), "{note}");
        assert_eq!(fr.personalized_name(b"Bob", "Hache").unwrap().0, "Hache de Bob");
        // Owner bytes, base name or formats that do not resolve: UNRESOLVED.
        assert!(why(cat.ear_name(ear, b"")).contains("empty"));
        assert!(why(cat.ear_name(ear, &[0xff, 0x41])).contains("not text"));
        assert!(why(cat.ear_name(ear, b"50%")).contains("format characters"));
        assert!(cat.personalized_name(b"[ms]x", "Hand Axe").is_err());
        assert!(why(cat.ear_name(cat.resolve(&code("sbw")).unwrap(), b"Rival")).contains("base name key"));
        let mut f = names_fixture();
        f.files.remove(NAME_STRING_FILES[0]);
        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        assert!(cat.personalized_name(b"Bob", "Hand Axe").unwrap_err().contains("PlayerNameOnItemstring not read"));
    }

    #[test]
    fn owner_names_follow_the_shape_of_every_installed_language() {
        // The installed values of the three formats and `ear` in all thirteen languages (first entry of a key wins).
        const LANGUAGES: [&str; 13] = ["enUS", "zhTW", "deDE", "esES", "frFR", "itIT", "koKR", "plPL", "esMX", "jaJP", "ptBR", "ruRU", "zhCN"];
        let row = |id: u32, key: &str, values: &str| {
            let values: Vec<&str> = values.split('|').collect();
            assert_eq!(values.len(), LANGUAGES.len(), "{key}");
            let fields: Vec<String> = LANGUAGES.iter().zip(values).map(|(l, v)| format!("{l:?}:{v:?}")).collect();
            format!(r#"{{"id":{id},"Key":{key:?},{}}},"#, fields.join(","))
        };
        let body = "%0 %1|%0 %1|a0n1:%0 %1|a0n1:%1 %0|a0n1:%1 %0|a0n1:%1 %0|%0 %1|%0 %1|a0n1:%1 %0|%0%1|a0n1:%1 %0|%0 %1|%0%1";
        let plain = "%s's|%s的|%ss|de %s|de %s|di %s|%s의| (%s)|%s's|%sの|de %s|<%s>|%s的";
        let x = "%s'|%s的|%s'|de %s|de %s|di %s|%s의| (%s)|%s'|%sの|de %s|<%s>|%s的";
        let formats =
            row(1717, "PlayerBodyPartFormat", body) + &row(10087, "PlayerNameOnItemstring", plain) + &row(10088, "PlayerNameOnItemstringX", x);
        let ear = row(2235, "ear", "Ear|耳朵|Ohr|[fs]Oreja|[fs]Oreille|[ms]Orecchio|귀|Ucho|Oreja|の耳|Orelha|Ухо|耳朵");
        let fixture = |ear: &str| {
            let mut f = names_fixture();
            f.files.insert(MISC, "name\ttype\tcode\tnamestr\tinvwidth\tinvheight\tinvfile\nEar\tplay\tear\tear\t1\t1\tinvear\n".to_string());
            let strings = f.files[STRING_FILES[1]].replacen('[', &format!("[{ear}"), 1);
            f.files.insert(STRING_FILES[1], strings);
            let names = f.files[NAME_STRING_FILES[0]].replacen('[', &format!("[{formats}"), 1);
            f.files.insert(NAME_STRING_FILES[0], names);
            f
        };
        let f = fixture(&ear);
        let name = |language: &str, owner: &[u8]| {
            let cat = ItemCatalog::load(&f, language);
            cat.ear_name(cat.resolve(&code("ear")).unwrap(), owner)
        };
        let fin = |n: InstanceName| match n {
            InstanceName::Final { name, base_name: None, .. } => name,
            other => panic!("{other:?}"),
        };
        let prov = |n: InstanceName, why: &str| match n {
            InstanceName::Provisional { name, base_name: None, note } if note.contains(why) => name,
            other => panic!("{why}: {other:?}"),
        };
        // The order and possessive of each language; gendered nouns (esES, frFR, itIT) agree, so PROVISIONAL.
        for (language, ear) in [
            ("enUS", "Rival's Ear"),
            ("deDE", "Rivals Ohr"),
            ("ptBR", "Orelha de Rival"),
            ("ruRU", "<Rival> Ухо"),
            ("koKR", "Rival의 귀"),
            ("zhCN", "Rival的耳朵"),
            ("zhTW", "Rival的 耳朵"),
        ] {
            assert_eq!(fin(name(language, b"Rival")), ear, "{language}");
        }
        assert_eq!(prov(name("esES", b"Rival"), "gender agreement a0n1"), "Oreja de Rival");
        assert_eq!(prov(name("frFR", b"Rival"), "gender agreement a0n1"), "Oreille de Rival");
        assert_eq!(prov(name("itIT", b"Rival"), "gender agreement a0n1"), "Orecchio di Rival");
        // The shape of the installed strings disagrees with the composition: PROVISIONAL with a note.
        assert_eq!(prov(name("plPL", b"Rival"), "space around the owner"), " (Rival) Ucho");
        assert_eq!(prov(name("esMX", b"Rival"), "reads before a noun"), "Oreja Rival's");
        assert_eq!(prov(name("jaJP", b"Rival"), "meet as のの"), "Rivalのの耳");
        // A name ending in s: the X form is unconfirmed only where it differs from the plain form.
        assert_eq!(prov(name("enUS", b"Marcus"), "ending in s"), "Marcus' Ear");
        assert_eq!(prov(name("deDE", b"Marcus"), "ending in s"), "Marcus' Ohr");
        assert_eq!(fin(name("ptBR", b"Marcus")), "Orelha de Marcus");
        assert_eq!(fin(name("koKR", b"Marcus")), "Marcus의 귀");
        assert!(!matches!(name("frFR", b"Marcus"), InstanceName::Provisional { note, .. } if note.contains("ending in s")));
        // Personalized lines carry the same notes; gendered words were settled in the line already.
        let personal = |language: &str, line: &str| ItemCatalog::load(&f, language).personalized_name(b"Bob", line).unwrap();
        assert_eq!(personal("deDE", "robuste Handaxt").0, "Bobs robuste Handaxt");
        assert_eq!(personal("frFR", "Hache robuste").0, "Hache robuste de Bob");
        let (line, note) = personal("esMX", "Hacha");
        assert_eq!((line.as_str(), note.contains("reads before a noun")), ("Hacha Bob's", true));
        let (line, note) = personal("jaJP", "手斧");
        assert_eq!((line.as_str(), note.contains("meet as")), ("Bobの手斧", false));
        let (line, note) = personal("plPL", "Topór");
        assert_eq!((line.as_str(), note.contains("space around the owner")), (" (Bob) Topór", true));
        // Malformed strings: a marked noun under a format without a header, a noun with two markers.
        let f = fixture(&ear.replace("\"Ucho\"", "\"[ns]Ucho\"").replace("[ms]Orecchio", "[ms]Ore[fs]cchio"));
        let why = |language: &str| {
            let cat = ItemCatalog::load(&f, language);
            match cat.ear_name(cat.resolve(&code("ear")).unwrap(), b"Rival") {
                InstanceName::Unresolved(why) => why,
                other => panic!("{language}: {other:?}"),
            }
        };
        assert!(why("plPL").contains("no agreement header"));
        assert!(why("itIT").contains("more than one gender marker"));
        // The owner bytes stay UNRESOLVED in every language.
        assert!(matches!(ItemCatalog::load(&f, "jaJP").personalized_name(&[0xc3], "手斧"), Err(why) if why.contains("not text")));
    }

    #[test]
    #[ignore = "requires installed item names, affixes, formats and rune tables (D2R_GAME_FILES)"]
    fn installed_localized_rare_title_and_runeword_base_need_no_variant_selection() {
        let files = crate::gamefiles::require();
        let french = ItemCatalog::load(files, "frFR");
        let axe = french.resolve(&code("hax")).unwrap();
        let shield = french.resolve(&code("lrg")).unwrap();
        // raresuffix 1 bite, rareprefix 156 Beast; ui.json RareFormat a0n1:%1 %0.
        let rare = WireNames::Rare { prefix: 156, suffix: 1 };
        assert!(matches!(french.instance_name(axe, rare, WireRuneword::None),
            InstanceName::Final { name, base_name: Some(base), .. }
                if name == "Morsure de la bête" && base == "Hache de poing"));
        assert!(matches!(french.instance_name(shield, WireNames::Normal, WireRuneword::Id(20507)),
            InstanceName::Final { name, base_name: Some(base), .. }
                if name == "Anathème des Anciens" && base == "Grand bouclier"));

        // The same rare ids need a real adjective variant in Polish.
        let polish = ItemCatalog::load(files, "plPL");
        let axe = polish.resolve(&code("hax")).unwrap();
        assert!(matches!(polish.instance_name(axe, rare, WireRuneword::None),
            InstanceName::Provisional { name, .. } if name == "Bestialskie Ukąszenie"));
    }

    #[test]
    fn gender_agreement_is_provisional() {
        // The fixture's deDE base name has no marker: a marked adjective cannot agree with it.
        let cat = ItemCatalog::load(&names_fixture(), "deDE");
        let hax = cat.resolve(&code("hax")).unwrap();
        let none = WireRuneword::None;
        let why = |cat: &ItemCatalog, n: WireNames| match cat.instance_name(cat.resolve(&code("hax")).unwrap(), n, none) {
            InstanceName::Unresolved(w) => w,
            other => panic!("{n:?}: {other:?}"),
        };
        assert!(why(&cat, WireNames::Magic { prefix: 2, suffix: 1 }).contains("no gender marker"), "unmarked noun");
        assert!(why(&cat, WireNames::FileIndex { quality: 3, index: 0 }).contains("no gender marker"));
        assert_eq!(
            cat.instance_name(hax, WireNames::Magic { prefix: 0, suffix: 1 }, none),
            InstanceName::Final {
                name: "Handaxt der Gesundheit".into(),
                base_name: None,
                note: "magic: prefix 0 / suffix 1 (ItemNameMagicFormatSuffixOnly)".into()
            },
            "a header without markers in its arguments changes nothing: final"
        );
        assert!(
            matches!(cat.instance_name(hax, WireNames::Normal, WireRuneword::Id(20507)), InstanceName::Final { name, .. } if name == "Schwur der Urahnen")
        );
        // A feminine noun: the adjective's [fs] variant, PROVISIONAL.
        let with_base = |text: &str| {
            let mut f = names_fixture();
            let names = f.files.get_mut(STRING_FILES[0]).unwrap();
            *names = names.replace("\"deDE\":\"Handaxt\"", &format!("\"deDE\":\"{text}\""));
            ItemCatalog::load(&f, "deDE")
        };
        let cat = with_base("[fs]Handaxt");
        let hax = cat.resolve(&code("hax")).unwrap();
        let provisional = |n: WireNames| match cat.instance_name(hax, n, none) {
            InstanceName::Provisional { name, base_name: None, note } if note.contains("gender agreement") => name,
            other => panic!("{n:?}: {other:?}"),
        };
        assert_eq!(provisional(WireNames::Magic { prefix: 2, suffix: 1 }), "robuste Handaxt der Gesundheit");
        assert_eq!(provisional(WireNames::Magic { prefix: 2, suffix: 0 }), "robuste Handaxt");
        assert_eq!(provisional(WireNames::Magic { prefix: 0, suffix: 1 }), "Handaxt der Gesundheit", "a1n0: the base is the noun");
        assert_eq!(provisional(WireNames::FileIndex { quality: 3, index: 0 }), "gute Handaxt");
        // The rare format has no deDE form here: markers under a format without a header stay UNRESOLVED.
        assert!(why(&cat, WireNames::FileIndex { quality: 1, index: 0 }).contains("no agreement header"));
        // The runeword's separate base line needs no grammatical selection.
        assert!(matches!(cat.instance_name(hax, WireNames::Normal, WireRuneword::Id(20507)),
            InstanceName::Final { base_name: Some(base), .. } if base == "Handaxt"));
        assert_eq!(standalone_item_name("Handaxt"), Some("Handaxt"));
        assert_eq!(standalone_item_name("[fs]Handaxt"), Some("Handaxt"));
        for ambiguous in ["[fs]A[ms]B", "A[fs]B", "[zz]A", "[fs]"] {
            assert_eq!(standalone_item_name(ambiguous), None);
        }
        // A noun gender the adjective has no variant for.
        let cat = with_base("[ns]Handaxt");
        assert!(why(&cat, WireNames::Magic { prefix: 2, suffix: 0 }).contains("has no [ns] variant"));
        assert_eq!(agree("a0n1", &["[fs]a[ms]b", "[ms]Hammer", "x"]), Ok(vec!["b".to_string(), "Hammer".into(), "x".into()]));
        assert_eq!(agree("a0n1", &["neu", "Ding"]), Ok(vec!["neu".to_string(), "Ding".into()]), "nothing marked");
        assert!(agree("a0n1", &["[fs]a", "[fs]b[ms]c"]).unwrap_err().contains("more than one"));
        assert!(agree("a0n1", &["x[fs]a", "[fs]b"]).unwrap_err().contains("text before"));
        assert!(agree("a0n1", &["a", "[fs]b", "[ms]c"]).unwrap_err().contains("outside the agreement pair"));
        assert!(agree("a0n5", &["a", "b"]).is_err() && agree("a0n0", &["a"]).is_err() && agree("a0n1a2n3", &["a", "b", "c", "d"]).is_err());
        assert_eq!(gender_variants("[ms]er[fs]sie").unwrap(), vec![("ms", "er"), ("fs", "sie")]);
        assert_eq!(gender_variants("[fs]Handaxt").unwrap(), vec![("fs", "Handaxt")]);
        assert_eq!(gender_variants("plain [x] text").unwrap(), Vec::<(&str, &str)>::new());
        assert!(gender_variants("Kür[fs]x").is_none());
        assert!(has_grammar_markup("[fs]Handaxt") && !has_grammar_markup("[x] a") && !has_grammar_markup("Handaxt"));
        assert!(
            format_has_grammar("a0n1:%0 %1") && format_has_grammar("a1n0:%0 %1") && !format_has_grammar("%0 %1") && !format_has_grammar("Note: %0")
        );
        assert_eq!(fill_format("%1 %0 %2", &["a", "b", "c"]).as_deref(), Some("b a c"));
        assert_eq!(fill_format("100% %0", &["x"]).as_deref(), Some("100% x"));
        assert_eq!(fill_format("%0 %3", &["x"]), None);
    }

    #[test]
    fn warlock_grimoire_dagger_and_sunder_charm_icons_resolve() {
        let mut f = fixture();
        f.files.insert(
            WEAPONS,
            "name\ttype\ttype2\tcode\tnamestr\tnormcode\tubercode\tultracode\tinvwidth\tinvheight\tinvfile\tuniqueinvfile\tsetinvfile\n\
             Dagger\tknif\t\tdgr\tdgr\tdgr\t9dg\t7dg\t1\t2\tinvdgr\t\t\n"
                .to_string(),
        );
        f.files.insert(
            ARMOR,
            "name\ttype\ttype2\tcode\tnamestr\tnormcode\tubercode\tultracode\tinvwidth\tinvheight\tinvfile\tuniqueinvfile\tsetinvfile\n\
             Old Book\tgrim\t\twa1\twa1\twa1\twa6\twab\t2\t2\tinvbbb\t\t\n\
             Blasphemous Grimoire\tgrim\t\twaf\twaf\twa5\twaa\twaf\t2\t2\tinvbbb\t\t\n\
             Abyssal Grimoire\tqgrm\t\t@v5\t@v5\t@v5\t@v5\t@v5\t2\t2\tinvwa5\t\t\n"
                .to_string(),
        );
        f.files.insert(
            MISC,
            "type\tname\tcode\tnamestr\tinvwidth\tinvheight\tinvfile\tuniqueinvfile\tsetinvfile\n\
             lcha\tGrand Charm\tcm3\tcm3\t1\t3\tinvch7\t\t\n\
             lcha\tRenewed Sunder\tcs2\tcs2\t1\t3\tinvch7\t\t\n"
                .to_string(),
        );
        f.files.insert(
            ITEMTYPES,
            "Code\tEquiv1\tEquiv2\tVarInvGfx\tInvGfx1\tInvGfx2\tInvGfx3\n\
             knif\tweap\t\t0\t\t\t\n\
             grim\tarmo\t\t0\t\t\t\n\
             qgrm\tgrim\tct1a\t0\t\t\t\n\
             lcha\tchar\t\t3\tinvch7\tinvch8\tinvch9\n"
                .to_string(),
        );
        f.files.insert(
            UNIQUEITEMS,
            "index\t*ID\tcode\tinvfile\n\
             Ars Al'Diablolos\t408\twaf\tinvbbb\n\
             Ars Al'Diablolos Sacred\t409\t@v5\tinvarsaldiablolos\n\
             PreCrafted Cold Rupture\t426\tcm3\t\n\
             Crafted Cold Rupture\t427\tcs2\t\n"
                .to_string(),
        );
        f.files.insert(
            ITEMS_JSON,
            r#"[
                {"dgr": {"asset": "knife/dagger"}},
                {"wa1": {"asset": "grimoires/oldbook"}},
                {"waf": {"asset": "grimoires/grimoire"}},
                {"@v5": {"asset": "grimoires/grimoire"}},
                {"cm3": {"asset": "charm/charm_large"}},
                {"cs2": {"asset": "charm/charm_large"}}
            ]"#
            .to_string(),
        );
        f.files.insert(
            UNIQUES_JSON,
            r#"[{"ars_aldiablolos": {"normal": "grimoires/ars_aldiablolos", "uber": "grimoires/ars_aldiablolos", "ultra": "grimoires/ars_aldiablolos"}},{"ars_aldiablolos_sacred": {"normal": "grimoires/ars_aldiablolos", "uber": "grimoires/ars_aldiablolos", "ultra": "grimoires/ars_aldiablolos"}}]"#
                .to_string(),
        );
        for p in [
            "data/hd/global/ui/items/weapon/knife/dagger.sprite",
            "data/hd/global/ui/items/armor/grimoires/oldbook.sprite",
            "data/hd/global/ui/items/armor/grimoires/grimoire.sprite",
            "data/hd/global/ui/items/armor/grimoires/ars_aldiablolos.sprite",
            "data/hd/global/ui/items/misc/charm/charm_large.sprite",
            "data/hd/global/ui/items/misc/charm/charm_large1.sprite",
            "data/hd/global/ui/items/misc/charm/charm_large2.sprite",
            "data/hd/global/ui/items/misc/charm/charm_large3.sprite",
        ] {
            f.stored.insert(p.to_string());
        }
        assert_eq!(hd_quality_key("Ars Al'Diablolos"), "ars_aldiablolos");
        assert_eq!(hd_quality_key("Ars Tor'Baalos"), "ars_torbaalos");
        assert_eq!(hd_quality_key("Ars Dul'Mephistos"), "ars_dulmephistos");

        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        assert_eq!(
            cat.resolve(&code("dgr")).unwrap().base_icon.hd.path(),
            Some("data/hd/global/ui/items/weapon/knife/dagger.sprite")
        );
        assert_eq!(
            cat.resolve(&code("wa1")).unwrap().base_icon.hd.path(),
            Some("data/hd/global/ui/items/armor/grimoires/oldbook.sprite")
        );
        let waf = cat.resolve(&code("waf")).unwrap();
        let unique_grim = cat.packet_icon(
            waf,
            &ItemWire { id: None, code: Some(code("waf")), quality: Some(7), gfx_index: None, row: WireRow::Row(408) },
        );
        assert_eq!(
            unique_grim.icon.hd.path(),
            Some("data/hd/global/ui/items/armor/grimoires/ars_aldiablolos.sprite")
        );
        let qgrm = cat.resolve(&code("@v5")).unwrap();
        assert_eq!(
            qgrm.base_icon.hd.path(),
            Some("data/hd/global/ui/items/armor/grimoires/grimoire.sprite")
        );
        let sacred_unique = cat.packet_icon(
            qgrm,
            &ItemWire { id: None, code: Some(code("@v5")), quality: Some(7), gfx_index: None, row: WireRow::Row(409) },
        );
        assert_eq!(
            sacred_unique.icon.hd.path(),
            Some("data/hd/global/ui/items/armor/grimoires/ars_aldiablolos.sprite")
        );
        let cm3 = cat.resolve(&code("cm3")).unwrap();
        let latent = cat.packet_icon(
            cm3,
            &ItemWire { id: None, code: Some(code("cm3")), quality: Some(7), gfx_index: Some(1), row: WireRow::Row(426) },
        );
        assert_eq!(
            latent.icon.hd.path(),
            Some("data/hd/global/ui/items/misc/charm/charm_large2.sprite")
        );
        let cs2 = cat.resolve(&code("cs2")).unwrap();
        let renewed = cat.packet_icon(
            cs2,
            &ItemWire { id: None, code: Some(code("cs2")), quality: Some(7), gfx_index: Some(2), row: WireRow::Row(427) },
        );
        assert_eq!(
            renewed.icon.hd.path(),
            Some("data/hd/global/ui/items/misc/charm/charm_large3.sprite")
        );
    }

    #[test]
    fn blank_star_id_cells_fall_back_to_sequential_record_index() {
        let mut f = fixture();
        f.files.insert(
            UNIQUEITEMS,
            "index\t*ID\tcode\tinvfile\n\
             First Unique\t\thax\tinvhaxgn\n\
             Armor\t\t\t\n\
             Expansion\t\t\t\n\
             Second Unique\t\tamu\tinvamu2\n\
             Invalid Row\tbad\thax\t\n\
             Third Unique\t\tci0\t\n"
                .to_string(),
        );
        f.files.insert(
            SETITEMS,
            "index\t*ID\titem\tinvfile\n\
             Set First\t\thax\t\n\
             Category Header\t\t\t\n\
             Expansion\t\t\t\n\
             Set Second\t\tamu\t\n"
                .to_string(),
        );
        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        assert_eq!(cat.quality_row(QualityKind::Unique, 0).map(|r| r.index.as_str()), Some("First Unique"));
        assert_eq!(cat.quality_row(QualityKind::Unique, 1).map(|r| (r.index.as_str(), r.code.is_none())), Some(("Armor", true)));
        assert_eq!(cat.quality_row(QualityKind::Unique, 2).map(|r| r.index.as_str()), Some("Second Unique"));
        assert!(cat.quality_row(QualityKind::Unique, 3).is_none());
        assert_eq!(cat.quality_row(QualityKind::Unique, 4).map(|r| r.index.as_str()), Some("Third Unique"));
        assert_eq!(cat.quality_row(QualityKind::Set, 0).map(|r| r.index.as_str()), Some("Set First"));
        assert_eq!(cat.quality_row(QualityKind::Set, 1).map(|r| (r.index.as_str(), r.code.is_none())), Some(("Category Header", true)));
        assert_eq!(cat.quality_row(QualityKind::Set, 2).map(|r| r.index.as_str()), Some("Set Second"));
    }

    #[test]
    fn runeword_recipe_matching_works_for_idless_names_and_enforces_types_and_order() {
        let mut f = fixture();
        f.files.insert(
            RUNES,
            "Name\tcomplete\titype1\titype2\tetype1\tRune1\tRune2\tRune3\n\
             IncompleteWord\t0\tweap\t\t\tr01\tr02\t\n\
             Expansion\t\t\t\t\t\t\t\n\
             SparseWord\t1\tweap\t\t\tr01\t\tr02\n\
             ExcludedAxeWord\t1\tweap\t\taxe\tr01\tr02\t\n\
             MeleeWord\t1\tmele\tcirc\t\tr01\tr02\t\n\
             ThreeRuneWord\t1\tweap\t\t\tr01\tr02\tr03\n"
                .to_string(),
        );
        f.files.insert(
            STRING_FILES[1],
            r#"[{"Key":"SparseWord","enUS":"Sparse"},{"Key":"MeleeWord","enUS":"Iron Oath"},{"Key":"ExcludedAxeWord","enUS":"Not For Axes"},{"Key":"ThreeRuneWord","enUS":"Triple Edge"}]"#
                .to_string(),
        );
        let cat = ItemCatalog::load(&f, DEFAULT_LANGUAGE);
        let hax = cat.resolve(&code("hax")).unwrap();
        let ci0 = cat.resolve(&code("ci0")).unwrap();
        let amu = cat.resolve(&code("amu")).unwrap();
        let (r01, r02, r03) = (code("r01"), code("r02"), code("r03"));

        let matched = cat.match_runeword(hax, 2, &[&r01, &r02]).expect("skips incomplete and etype-excluded recipes");
        assert_eq!(matched.key, "MeleeWord");
        assert_eq!(matched.display_name(), Some("Iron Oath"));
        assert_eq!(cat.match_runeword(ci0, 2, &[&r01, &r02]).and_then(RunewordRecipe::display_name), Some("Iron Oath"));
        assert!(cat.match_runeword(hax, 2, &[&r02, &r01]).is_none(), "rune order matters");
        assert!(cat.match_runeword(hax, 3, &[&r01, &r02]).is_none(), "socket_total must equal filler count");
        assert!(cat.match_runeword(hax, 2, &[&r01, &r02, &r03]).is_none());
        assert!(cat.match_runeword(amu, 2, &[&r01, &r02]).is_none(), "itype must match");
        assert_eq!(cat.match_runeword(hax, 3, &[&r01, &r02, &r03]).and_then(RunewordRecipe::display_name), Some("Triple Edge"));
    }
}
