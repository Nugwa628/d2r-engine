//! Merchant prices (classes): the classic table-driven transaction cost of one item at an NPC store, as an
//! optional feed for the vendor panel's price lines. Every result is a [`ComputedPrice`], the classic formula over
//! the installed tables and the caller's facts, never a server quote: the server decides every purchase, sale and
//! repair (the D2R server formula is UNRESOLVED; the classic client drew this same function's result in its store
//! tooltips). A price whose inputs are not known or whose rule is not ported is [`Unsupported`], never estimated.
//!
//! SOURCE (port, line numbers of the local D2MOO protocol-study checkout 2d43228, D2Common/src/Items/Items.cpp):
//! - `ITEMS_CalculateTransactionCost` 2061-2691 (the whole order below), `ITEMS_IsRepairable` 501-573,
//!   `ITEMS_CalculateAdditionalCostsForBonusStats` 1938-2055, `..ForItemSkill` 2695-2744, `..ForChargedSkills`
//!   1885-1934, `ITEMS_GetAllRepairCosts` 4397-4510 (repair all); D2StatList.cpp `STATLIST_GetUnitStatBonus`
//!   1459-1490 (full stats minus the item's base stats),
//!   `D2Common_CopyStats` 2340 (full stats); `ITEMS_HasUsedCharges` 4843-4880, `ITEMS_HasDurability`
//!   2978-2993.
//! - STATIC:
//!   Repair All adds every worn item with a used charge, whatever its durability (D2MOO's reconstruction of that
//!   loop drops the branch); the classic client's smith tooltip in repair cursor mode is [`RepairTip`].
//! - D2MOO public ItemsTbls.cpp `DATATBLS_GetMagicAffixTxtRecord` (1-based over the suffix, prefix and automagic
//!   blocks) and the item reader (Items.cpp 5260-5380: prefix and automagic ids carry their block offset): a wire
//!   affix id `w > 0` names record `w - 1` of its own table, 0 = none.
//!
//! Order (`ITEMS_CalculateTransactionCost`; D2MOO's `nSellCost` is the store's asking price = [`Transaction::Buy`],
//! `nBuyCost` the store's offer = [`Transaction::Sell`]):
//! 1. Repair of an item that is not repairable: 0. A start item: 1. Gamble: [`PriceTables::price`] gamble branch.
//! 2. Base: an ear `cost * ear level`; a body part `8 * monstats Level (difficulty) + cost`; a book
//!    `cost + quantity * books.txt CostPerCharge`; a quiver type `quantity * cost / 1024` (repair: the full stack);
//!    otherwise `cost`, and a stackable item divides its quality additions by its stack size (1..=511).
//! 3. Armor (`armo`) with `maxac`: `armor class * cost / maxac`.
//! 4. Qualities below magic: the item-skill addition. Identified items: the automagic term, then by quality rare /
//!    crafted (3 prefixes + 3 suffixes + bonus stats), unique (uniqueitems `cost add` / `cost mult`; without a row as
//!    magic), magic (prefix + suffix + bonus stats), superior / tempered (bonus stats), set (setitems costs),
//!    inferior (minus half); the sum divided by the stack divisor; magic and above then the item-skill addition.
//! 5. Socket fillers `cost / 2` each; ethereal and class-specific item types divide the offer by 4.
//! 6. Sell: an ethereal item at durability 0 is offered 0. Repair: the missing durability share.
//! 7. npc.txt `sell mult` / `buy mult` / `rep mult`, then each quest multiplier whose quest reward is granted or
//!    pending; quantity (stackable repairable items: offer = full stack minus the refill); repair adds the used
//!    charges; the offer is capped by `max buy` of the difficulty; buy and repair subtract the player's reduced
//!    prices percent (at most 99); at least 1.
//!
//! Arithmetic: the classic stages are 32-bit with a "large value" branch per stage (above 65535 it divides before
//! multiplying), ported branch by branch. Here every stage runs in i64 and is refused ([`Unsupported::Overflow`])
//! when it leaves the 32-bit range, and a negative term inside an unsigned classic sum (table DWORD fields, the
//! unsigned bonus sums) is refused ([`Unsupported::Unsigned`]): the wrap and sign behaviour is UNRESOLVED.
//!
//! Inputs ([`PriceItem`], [`PriceContext`]): only facts the caller holds; each one is read only where the formula
//! reads it, and a missing one gives [`Unsupported::Missing`]. `stats` are the item's attached stat lists (everything
//! its full stats hold beyond its own base list: the magic list, the runeword list, the socket fillers' and active
//! set lists), in stat list units (`ItemStat::internal`: the save value shifted by `ValShift`, what
//! `STATLIST_GetUnitStatBonus` reads); a caller that cannot fold socket fillers or set lists passes `None`.
//!
//! HYPOTHESIS (open):
//! - The D2R (3.x) server and client use this classic formula unchanged; prices are labelled computed for that reason.
//! - Affix tables: an `Expansion` separator row is not a record (the resistance_items PORT; the compiler's skip rule
//!   for these tables is not read).
//! - `itemtypes.txt` `StaffMods` / `Class`: the classic tests (`!= 7`, `< 7`) read as "column set" (a D2R Warlock
//!   code would be 7 in the classic numbering).
//! - npc.txt `npc` names a monstats `Id`; the store NPC's class is its monstats record index.
//! - books.txt record = the 5-bit scroll type; skill param packing `(skill << 6) | level`.
//! - `DATATBLS_ApplyRatio(n, pct, 100)` = `n * pct / 100` without overflow.
//! - The item's base list holds no stat its attached lists also carry (bonus = attached sum).
//!
//! Not ported ([`Unsupported`]): by-time bonus stats (encode 4, `ITEMMODS_GetByTimeAdjustment`).

use std::collections::HashMap;

pub const WEAPONS: &str = "data/global/excel/weapons.txt";
pub const ARMOR: &str = "data/global/excel/armor.txt";
pub const MISC: &str = "data/global/excel/misc.txt";
pub const ITEMTYPES: &str = "data/global/excel/itemtypes.txt";
pub const MAGICPREFIX: &str = "data/global/excel/magicprefix.txt";
pub const MAGICSUFFIX: &str = "data/global/excel/magicsuffix.txt";
pub const AUTOMAGIC: &str = "data/global/excel/automagic.txt";
pub const UNIQUEITEMS: &str = "data/global/excel/uniqueitems.txt";
pub const SETITEMS: &str = "data/global/excel/setitems.txt";
pub const SKILLS: &str = "data/global/excel/skills.txt";
pub const ITEMSTATCOST: &str = "data/global/excel/itemstatcost.txt";
pub const BOOKS: &str = "data/global/excel/books.txt";
pub const NPC: &str = "data/global/excel/npc.txt";
pub const MONSTATS: &str = "data/global/excel/monstats.txt";

/// The classic "large value" threshold of every stage (module note).
const BIG: i64 = 65535;

/// What the price is for. `Buy` = the store's asking price, `Sell` = the store's offer for the player's item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Transaction {
    Buy,
    Sell,
    Repair,
    Gamble,
}

/// A price computed from the installed tables with the classic formula (module note): NOT a server quote. Draw it
/// as computed; never treat it as what the server will charge or pay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComputedPrice {
    pub gold: u32,
    pub transaction: Transaction,
}

/// Why no price was computed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unsupported {
    /// The installed tables were not read (the reason).
    NoTables(String),
    /// No weapons / armor / misc row with this code.
    NoItemRow(String),
    /// No npc.txt row for this monstats class.
    NoNpcRow(u32),
    /// An input the formula reads is not known.
    Missing(&'static str),
    /// A record the formula needs is not in its table (table, index).
    NoRecord(&'static str, u32),
    /// A by-time bonus stat (encode 4): `ITEMMODS_GetByTimeAdjustment` is not ported.
    ByTime(u16),
    /// A negative term inside an unsigned classic sum (what).
    Unsigned(&'static str),
    /// A stage left the 32-bit range.
    Overflow,
}

/// The classic client's line for an item hovered in the smith's repair cursor mode ([`PriceTables::repair_tip`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepairTip {
    /// Not identified: installed `ui` string `strCannotDoThisToUnknown` (id 4022, "Cannot repair unidentified items").
    Unidentified,
    /// Needs a repair: installed `ui` string `Repair` (id 3330, "Repair Cost: %d") with this computed price.
    Cost(ComputedPrice),
    /// Nothing to repair: no line.
    NoLine,
}

/// The unique or set row an identified item names (`d2_items::items::QualityRow`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum QualityRow {
    #[default]
    Unknown,
    /// The server had no row (the item prices as magic, a set item adds nothing).
    NoRow,
    /// The table's `*ID`.
    Row(u16),
}

/// One stat of the item's attached lists, stat list units (`d2_items::item_stats::ItemStat::internal`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PriceStat {
    pub id: u16,
    pub param: u32,
    pub value: i64,
}

/// The item facts the formula reads (module note: inputs). Affix ids are wire ids, 0 = none.
#[derive(Clone, Debug, Default)]
pub struct PriceItem<'a> {
    /// The weapons / armor / misc `code`.
    pub code: &'a str,
    pub identified: bool,
    pub ethereal: bool,
    pub start_item: bool,
    /// Some for an ear (`IFLAG_ISEAR`): the ear's level.
    pub ear_level: Option<u8>,
    /// Classic quality numbering 1..=9.
    pub quality: Option<u8>,
    /// The item format (gamble only: 0 prices by `gamble cost`).
    pub format: Option<u16>,
    pub auto_affix: u16,
    pub prefixes: [u16; 3],
    pub suffixes: [u16; 3],
    pub quality_row: QualityRow,
    /// A body part's monstats record.
    pub monster_file: Option<u16>,
    /// A book's scroll type (books.txt record).
    pub scroll_type: Option<u8>,
    /// The `quantity` stat; None = the item has none (a stackable item must give it).
    pub quantity: Option<i64>,
    /// The base `armorclass` stat.
    pub armor_class: Option<i64>,
    /// Current and maximum durability (`STATLIST_GetMaxDurabilityFromUnit`: the final maximum).
    pub durability: Option<(i64, i64)>,
    /// The codes of the items in its sockets (empty: none).
    pub socket_fillers: Option<&'a [&'a str]>,
    /// The attached stat lists (module note).
    pub stats: Option<&'a [PriceStat]>,
}

/// The store and player facts.
pub struct PriceContext<'a> {
    /// The store NPC's monstats record (class id).
    pub npc_class: u32,
    /// 0 normal, 1 nightmare, 2 hell.
    pub difficulty: usize,
    /// The player's `level` (gamble).
    pub player_level: Option<i64>,
    /// The player's `item_reducedprices` total (buy, repair and gamble).
    pub reduced_prices: Option<i64>,
    /// npc.txt quest flag -> its reward is granted or pending (`QUESTRECORD_GetQuestState` bits 0 / 1); None = the
    /// quest record is not known.
    pub quest_reward: &'a dyn Fn(u16) -> Option<bool>,
}

#[derive(Clone, Debug, Default)]
struct ItemRow {
    code: String,
    cost: i64,
    gamble_cost: i64,
    min_ac: i64,
    max_ac: i64,
    durability: i64,
    no_durability: bool,
    level: i64,
    stackable: bool,
    min_stack: i64,
    max_stack: i64,
    types: [Option<usize>; 2],
    norm: String,
    uber: String,
    ultra: String,
}

#[derive(Clone, Debug, Default)]
struct ItemType {
    equiv: [Option<usize>; 2],
    code: String,
    repair: bool,
    quiver: bool,
    throwable: bool,
    staff_mods: bool,
    class: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct CostMod {
    add: i64,
    mult: i64,
}

#[derive(Clone, Copy, Debug, Default)]
struct SkillCost {
    add: i64,
    mult: i64,
    req_level: i64,
}

#[derive(Clone, Copy, Debug, Default)]
struct StatCost {
    encode: i64,
    add: i64,
    mult: i64,
}

#[derive(Clone, Copy, Debug, Default)]
struct NpcRow {
    buy: i64,
    sell: i64,
    rep: i64,
    /// (quest flag, buy, sell, rep) A..C
    quests: [(u16, i64, i64, i64); 3],
    max_buy: [i64; 3],
}

/// The stat ids the formula reads by name.
#[derive(Clone, Copy, Debug, Default)]
struct StatIds {
    single_skill: u16,
    charged_skill: u16,
    extra_stack: u16,
    indestructible: u16,
    replenish_durability: u16,
    replenish_quantity: u16,
}

/// The installed tables of the formula (module note).
#[derive(Clone, Debug, Default)]
pub struct PriceTables {
    items: HashMap<String, ItemRow>,
    types: Vec<ItemType>,
    prefixes: Vec<CostMod>,
    suffixes: Vec<CostMod>,
    automagic: Vec<CostMod>,
    uniques: HashMap<u16, CostMod>,
    sets: HashMap<u16, CostMod>,
    skills: HashMap<u16, SkillCost>,
    stats: HashMap<u16, StatCost>,
    ids: StatIds,
    books: Vec<i64>,
    npcs: HashMap<u32, NpcRow>,
    monster_levels: Vec<[i64; 3]>,
}

/// Store asking price, store offer and repair cost through the stages (`nSellCost`, `nBuyCost`, `nRepCost`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Costs {
    store: i64,
    offer: i64,
    repair: i64,
}

impl Costs {
    fn all(v: i64) -> Self {
        Costs { store: v, offer: v, repair: v }
    }
    fn add_div(&mut self, sum: Costs, divisor: i64) -> Result<(), Unsupported> {
        self.store = fit(self.store + sum.store / divisor)?;
        self.offer = fit(self.offer + sum.offer / divisor)?;
        self.repair = fit(self.repair + sum.repair / divisor)?;
        Ok(())
    }
}

fn fit(v: i64) -> Result<i64, Unsupported> {
    if (i64::from(i32::MIN)..=i64::from(i32::MAX)).contains(&v) {
        Ok(v)
    } else {
        Err(Unsupported::Overflow)
    }
}

fn mul(a: i64, b: i64) -> Result<i64, Unsupported> {
    fit(a.checked_mul(b).ok_or(Unsupported::Overflow)?)
}

fn need<T>(v: Option<T>, what: &'static str) -> Result<T, Unsupported> {
    v.ok_or(Unsupported::Missing(what))
}

fn unsigned(v: i64, what: &'static str) -> Result<i64, Unsupported> {
    if v < 0 {
        Err(Unsupported::Unsigned(what))
    } else {
        Ok(v)
    }
}

/// `add + mult * (cost / 1024)` per cost when the asking price is above 65535 and `mult` is set, else
/// `add + cost * mult / 1024` (the affix, unique and set terms, Items.cpp 2244-2384).
fn cost_terms(c: Costs, m: CostMod) -> Result<Costs, Unsupported> {
    let (add, mult) = (unsigned(m.add, "table add")?, unsigned(m.mult, "table multiply")?);
    let big = c.store > BIG && mult != 0;
    let term = |x: i64| -> Result<i64, Unsupported> {
        if big {
            fit(add + mul(mult, x / 1024)?)
        } else {
            fit(add + mul(x, mult)? / 1024)
        }
    };
    Ok(Costs { store: term(c.store)?, offer: term(c.offer)?, repair: term(c.repair)? })
}

/// Equal `(id, param)` pairs summed, zero sums left out.
fn merged(stats: &[PriceStat]) -> Vec<((u16, u32), i64)> {
    let mut m: Vec<((u16, u32), i64)> = Vec::new();
    for s in stats {
        match m.iter_mut().find(|(k, _)| *k == (s.id, s.param)) {
            Some((_, v)) => *v = v.saturating_add(s.value),
            None => m.push(((s.id, s.param), s.value)),
        }
    }
    m.retain(|(_, v)| *v != 0);
    m.sort_by_key(|(k, _)| *k);
    m
}

impl PriceTables {
    /// `read`: any installed-file reader (`data/...` path -> bytes).
    pub fn load(read: impl Fn(&str) -> Result<Vec<u8>, String>) -> Result<Self, String> {
        let text = |p: &str| read(p).map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(|e| format!("{p}: {e}"));
        let at = |p: &'static str| move |e: String| format!("{p}: {e}");
        let mut t = PriceTables::default();

        let types_txt = text(ITEMTYPES)?;
        let types = Tsv::parse(&types_txt);
        let tc = |n: &str| types.col(n).map_err(at(ITEMTYPES));
        let (code, e1, e2, rep, quiver, throw, staff, class) =
            (tc("Code")?, tc("Equiv1")?, tc("Equiv2")?, tc("Repair")?, tc("Quiver")?, tc("Throwable")?, tc("StaffMods")?, tc("Class")?);
        let rows: Vec<&Vec<&str>> = types.records().collect();
        let index: HashMap<&str, usize> =
            rows.iter().enumerate().filter(|(_, r)| !cell(r, code).is_empty()).map(|(i, r)| (cell(r, code), i)).collect();
        let find = |c: &str| index.get(c).copied();
        t.types = rows
            .iter()
            .map(|r| ItemType {
                equiv: [find(cell(r, e1)), find(cell(r, e2))],
                code: cell(r, code).to_owned(),
                repair: int(cell(r, rep)) != 0,
                quiver: !cell(r, quiver).is_empty(),
                throwable: int(cell(r, throw)) != 0,
                staff_mods: !cell(r, staff).is_empty(),
                class: !cell(r, class).is_empty(),
            })
            .collect();

        for path in [WEAPONS, ARMOR, MISC] {
            let body = text(path)?;
            let tsv = Tsv::parse(&body);
            let c = |n: &str| tsv.col(n).map_err(|e| format!("{path}: {e}"));
            let o = |n: &str| tsv.col(n).ok();
            let (code, cost, gamble, nodur, level, stack, minst, maxst, ty1, ty2) = (
                c("code")?,
                c("cost")?,
                c("gamble cost")?,
                c("nodurability")?,
                c("level")?,
                c("stackable")?,
                c("minstack")?,
                c("maxstack")?,
                c("type")?,
                c("type2")?,
            );
            // misc.txt has no armor class, durability or grade columns
            let (minac, maxac, dur, norm, uber, ultra) = (o("minac"), o("maxac"), o("durability"), o("normcode"), o("ubercode"), o("ultracode"));
            let opt = |r: &[&str], i: Option<usize>| i.map_or(0, |i| int(cell(r, i)));
            let text_of = |r: &[&str], i: Option<usize>| i.map_or(String::new(), |i| cell(r, i).to_owned());
            for r in tsv.records() {
                if cell(r, code).is_empty() {
                    continue;
                }
                t.items.insert(
                    cell(r, code).to_owned(),
                    ItemRow {
                        code: cell(r, code).to_owned(),
                        cost: int(cell(r, cost)),
                        gamble_cost: int(cell(r, gamble)),
                        min_ac: opt(r, minac),
                        max_ac: opt(r, maxac),
                        durability: opt(r, dur),
                        no_durability: int(cell(r, nodur)) != 0,
                        level: int(cell(r, level)),
                        stackable: int(cell(r, stack)) != 0,
                        min_stack: int(cell(r, minst)),
                        max_stack: int(cell(r, maxst)),
                        types: [find(cell(r, ty1)), find(cell(r, ty2))],
                        norm: text_of(r, norm),
                        uber: text_of(r, uber),
                        ultra: text_of(r, ultra),
                    },
                );
            }
        }

        let affixes = |path: &'static str| -> Result<Vec<CostMod>, String> {
            let body = text(path)?;
            let tsv = Tsv::parse(&body);
            let (mult, add) = (tsv.col("multiply").map_err(at(path))?, tsv.col("add").map_err(at(path))?);
            Ok(tsv.records().map(|r| CostMod { add: int(cell(r, add)), mult: int(cell(r, mult)) }).collect())
        };
        t.prefixes = affixes(MAGICPREFIX)?;
        t.suffixes = affixes(MAGICSUFFIX)?;
        t.automagic = affixes(AUTOMAGIC)?;

        let by_id = |path: &'static str| -> Result<HashMap<u16, CostMod>, String> {
            let body = text(path)?;
            let tsv = Tsv::parse(&body);
            let c = |n: &str| tsv.col(n).map_err(at(path));
            let (id, mult, add) = (tsv.col("*ID").ok(), c("cost mult")?, c("cost add")?);
            let index = tsv.col("index").ok();
            let mut out = HashMap::new();
            let mut record = 0u32;
            for r in &tsv.rows {
                let is_expansion = index.map_or_else(|| r.first() == Some(&"Expansion"), |col| cell(r, col) == "Expansion");
                if is_expansion {
                    continue;
                }
                let raw = id.map(|col| cell(r, col)).unwrap_or("");
                let row_id = if raw.is_empty() { u16::try_from(record).ok() } else { raw.parse::<u16>().ok() };
                record += 1;
                if let Some(i) = row_id {
                    out.insert(i, CostMod { add: int(cell(r, add)), mult: int(cell(r, mult)) });
                }
            }
            Ok(out)
        };
        t.uniques = by_id(UNIQUEITEMS)?;
        t.sets = by_id(SETITEMS)?;

        let body = text(SKILLS)?;
        let tsv = Tsv::parse(&body);
        let c = |n: &str| tsv.col(n).map_err(at(SKILLS));
        let (id, req, mult, add) = (c("*Id")?, c("reqlevel")?, c("cost mult")?, c("cost add")?);
        t.skills = tsv
            .records()
            .filter_map(|r| {
                let i = cell(r, id).parse::<u16>().ok()?;
                Some((i, SkillCost { add: int(cell(r, add)), mult: int(cell(r, mult)), req_level: int(cell(r, req)) }))
            })
            .collect();

        let body = text(ITEMSTATCOST)?;
        let tsv = Tsv::parse(&body);
        let c = |n: &str| tsv.col(n).map_err(at(ITEMSTATCOST));
        let (name, id, encode, add, mult) = (c("Stat")?, c("*ID")?, c("Encode")?, c("Add")?, c("Multiply")?);
        let mut names = HashMap::new();
        for (row, r) in tsv.records().enumerate() {
            let i = cell(r, id).parse::<u16>().unwrap_or(row as u16);
            names.insert(cell(r, name).to_owned(), i);
            t.stats.insert(i, StatCost { encode: int(cell(r, encode)), add: int(cell(r, add)), mult: int(cell(r, mult)) });
        }
        let named = |n: &str| names.get(n).copied().ok_or_else(|| format!("{ITEMSTATCOST}: no `{n}` row"));
        t.ids = StatIds {
            single_skill: named("item_singleskill")?,
            charged_skill: named("item_charged_skill")?,
            extra_stack: named("item_extra_stack")?,
            indestructible: named("item_indesctructible")?,
            replenish_durability: named("item_replenish_durability")?,
            replenish_quantity: named("item_replenish_quantity")?,
        };

        let body = text(BOOKS)?;
        let tsv = Tsv::parse(&body);
        let per = tsv.col("CostPerCharge").map_err(at(BOOKS))?;
        t.books = tsv.records().map(|r| int(cell(r, per))).collect();

        let body = text(MONSTATS)?;
        let tsv = Tsv::parse(&body);
        let c = |n: &str| tsv.col(n).map_err(at(MONSTATS));
        let (mid, l0, l1, l2) = (c("Id")?, c("Level")?, c("Level(N)")?, c("Level(H)")?);
        let mut classes = HashMap::new();
        for (i, r) in tsv.records().enumerate() {
            classes.insert(cell(r, mid).to_owned(), i as u32);
            t.monster_levels.push([int(cell(r, l0)), int(cell(r, l1)), int(cell(r, l2))]);
        }

        let body = text(NPC)?;
        let tsv = Tsv::parse(&body);
        let c = |n: &str| tsv.col(n).map_err(at(NPC));
        let (npc, buy, sell, rep) = (c("npc")?, c("buy mult")?, c("sell mult")?, c("rep mult")?);
        let mut quest = Vec::new();
        for l in ["A", "B", "C"] {
            quest.push((
                c(&format!("questflag {l}"))?,
                c(&format!("questbuymult {l}"))?,
                c(&format!("questsellmult {l}"))?,
                c(&format!("questrepmult {l}"))?,
            ));
        }
        let max = [c("max buy")?, c("max buy (N)")?, c("max buy (H)")?];
        for r in tsv.records() {
            let Some(&class) = classes.get(cell(r, npc)) else {
                continue;
            };
            let q = |i: usize| {
                let (f, b, s, p) = quest[i];
                (u16::try_from(int(cell(r, f))).unwrap_or(0), int(cell(r, b)), int(cell(r, s)), int(cell(r, p)))
            };
            t.npcs.insert(
                class,
                NpcRow {
                    buy: int(cell(r, buy)),
                    sell: int(cell(r, sell)),
                    rep: int(cell(r, rep)),
                    quests: [q(0), q(1), q(2)],
                    max_buy: max.map(|m| int(cell(r, m))),
                },
            );
        }
        Ok(t)
    }

    /// The classic price of `item` for `transaction` (module note), or why there is none.
    pub fn price(&self, item: &PriceItem, ctx: &PriceContext, transaction: Transaction) -> Result<ComputedPrice, Unsupported> {
        let row = self.item(item.code)?;
        let gold = if transaction == Transaction::Repair && !self.repairable(item, row)? {
            0
        } else if item.start_item {
            1
        } else if transaction == Transaction::Gamble {
            self.gamble(item, row, ctx)?
        } else {
            self.trade(item, row, ctx, transaction)?
        };
        Ok(ComputedPrice { gold: u32::try_from(gold).map_err(|_| Unsupported::Overflow)?, transaction })
    }

    /// `ITEMS_GetAllRepairCosts` (Items.cpp 4397-4510 and the classic client, module SOURCE): the sum of the
    /// repair costs of the player's items at every body location (`worn`, the caller's complete list) that need a
    /// repair: repairable and durable with current durability unlike the final maximum, or a non-ethereal stackable
    /// throwing item of a repair type below its full stack (511 at most), or any item with a used charge
    /// (`ITEMS_HasUsedCharges`). Each counted item adds its [`Transaction::Repair`] price (0 when not repairable; an
    /// ethereal item's charges are not added). The result is computed, not the server's charge.
    pub fn repair_all(&self, worn: &[PriceItem], ctx: &PriceContext) -> Result<ComputedPrice, Unsupported> {
        let mut total = 0;
        for item in worn {
            let row = self.item(item.code)?;
            let mut damaged = self.used_charges(item)?;
            if !damaged && self.repairable(item, row)? && self.durable(item, row)? {
                let (current, max) = need(item.durability, "durability")?;
                damaged = current < max;
            }
            if !damaged && self.first_type(row).is_some_and(|t| t.repair && t.throwable) && row.stackable && !item.ethereal {
                damaged = need(item.quantity, "quantity")? < self.stack_size(item, row)?.min(511);
            }
            if damaged {
                total = fit(total + i64::from(self.price(item, ctx, Transaction::Repair)?.gold))?;
            }
        }
        Ok(ComputedPrice { gold: u32::try_from(total).map_err(|_| Unsupported::Overflow)?, transaction: Transaction::Repair })
    }

    /// The classic client's line for `item` hovered while the smith's repair cursor is active (module SOURCE; the
    /// classic client draws it only at the smith NPC classes 154, 178, 253, 257 and 511):
    /// not identified [`RepairTip::Unidentified`]; an item of the `gold` type or not repairable (`ITEMS_IsRepairable`)
    /// no line; otherwise the [`Transaction::Repair`] price when it needs a repair, in this order: durable with current
    /// durability below the final maximum, stackable below its full stack (511 at most), a used charge; else no line.
    /// The price is computed, not the server's charge.
    pub fn repair_tip(&self, item: &PriceItem, ctx: &PriceContext) -> Result<RepairTip, Unsupported> {
        if !item.identified {
            return Ok(RepairTip::Unidentified);
        }
        let row = self.item(item.code)?;
        if self.first_type(row).is_some_and(|t| t.code == "gold") || !self.repairable(item, row)? {
            return Ok(RepairTip::NoLine);
        }
        let mut needs = false;
        if self.durable(item, row)? {
            let (current, max) = need(item.durability, "durability")?;
            needs = current < max;
        }
        if !needs && row.stackable {
            needs = need(item.quantity, "quantity")? < self.stack_size(item, row)?.min(511);
        }
        if !needs {
            needs = self.used_charges(item)?;
        }
        Ok(if needs { RepairTip::Cost(self.price(item, ctx, Transaction::Repair)?) } else { RepairTip::NoLine })
    }

    /// `ITEMS_HasUsedCharges` (Items.cpp 4843-4880): a charged skill below its maximum charges.
    fn used_charges(&self, item: &PriceItem) -> Result<bool, Unsupported> {
        let charged = self.ids.charged_skill;
        Ok(merged(self.attached(item)?).iter().any(|((i, _), v)| *i == charged && (v & 0xFF) < (v >> 8)))
    }

    fn item(&self, code: &str) -> Result<&ItemRow, Unsupported> {
        self.items.get(code).ok_or_else(|| Unsupported::NoItemRow(code.to_owned()))
    }

    fn first_type(&self, row: &ItemRow) -> Option<&ItemType> {
        row.types[0].and_then(|i| self.types.get(i))
    }

    /// `ITEMS_CheckItemTypeId`: `type` or `type2` is `code` or reaches it through the Equiv chains.
    fn is_a(&self, row: &ItemRow, code: &str) -> bool {
        let mut todo: Vec<usize> = row.types.iter().flatten().copied().collect();
        let mut seen = 0;
        while let Some(i) = todo.pop() {
            seen += 1;
            let Some(t) = self.types.get(i) else { continue };
            if t.code == code {
                return true;
            }
            if seen < 64 {
                todo.extend(t.equiv.iter().flatten());
            }
        }
        false
    }

    fn attached<'s>(&self, item: &PriceItem<'s>) -> Result<&'s [PriceStat], Unsupported> {
        need(item.stats, "stats")
    }

    /// `STATLIST_UnitGetStatValue(item, id, 0)` over the attached lists.
    fn total(&self, item: &PriceItem, id: u16) -> Result<i64, Unsupported> {
        Ok(merged(self.attached(item)?).iter().filter(|((i, p), _)| *i == id && *p == 0).map(|(_, v)| *v).sum())
    }

    fn stack_size(&self, item: &PriceItem, row: &ItemRow) -> Result<i64, Unsupported> {
        Ok(self.total(item, self.ids.extra_stack)? + row.max_stack)
    }

    /// No-durability flag clear, a durability column, a final maximum and not indestructible.
    fn durable(&self, item: &PriceItem, row: &ItemRow) -> Result<bool, Unsupported> {
        if row.no_durability || row.durability == 0 {
            return Ok(false);
        }
        let (_, max) = need(item.durability, "durability")?;
        Ok(max != 0 && self.total(item, self.ids.indestructible)? <= 0)
    }

    /// `ITEMS_IsRepairable` (Items.cpp 501-573).
    fn repairable(&self, item: &PriceItem, row: &ItemRow) -> Result<bool, Unsupported> {
        if !item.identified || item.ethereal {
            return Ok(false);
        }
        let charged = merged(self.attached(item)?).into_iter().filter(|((i, _), _)| *i == self.ids.charged_skill);
        if charged.into_iter().any(|(_, v)| (v & 0xFF) < (v >> 8)) {
            return Ok(true);
        }
        let Some(ty) = self.first_type(row) else { return Ok(false) };
        if !ty.repair {
            return Ok(false);
        }
        if ty.throwable && row.stackable {
            return Ok(true);
        }
        self.durable(item, row)
    }

    fn affix(table: &[CostMod], name: &'static str, wire: u16) -> Result<Option<CostMod>, Unsupported> {
        if wire == 0 {
            return Ok(None);
        }
        table.get(usize::from(wire) - 1).copied().map(Some).ok_or(Unsupported::NoRecord(name, u32::from(wire)))
    }

    fn trade(&self, item: &PriceItem, row: &ItemRow, ctx: &PriceContext, t: Transaction) -> Result<i64, Unsupported> {
        let quantity = match item.quantity {
            Some(q) => q.max(1),
            None if row.stackable => return Err(Unsupported::Missing("quantity")),
            None => 1,
        };
        let first = self.first_type(row);
        let quiver = first.is_some_and(|t| t.quiver);
        let book = self.is_a(row, "book");

        // 2. base
        let mut c = Costs::default();
        let mut divisor = 1;
        if let Some(level) = item.ear_level {
            c.store = mul(row.cost, i64::from(level))?;
            c.offer = c.store;
        } else if self.is_a(row, "body") {
            let file = need(item.monster_file, "monster row")?;
            let level = self.monster_levels.get(usize::from(file)).map_or(0, |l| l[ctx.difficulty.min(2)]);
            c.store = fit(mul(8, level)? + row.cost)?;
            c.offer = c.store;
        } else if book {
            let kind = need(item.scroll_type, "scroll type")?;
            let per = *self.books.get(usize::from(kind)).ok_or(Unsupported::NoRecord("books", u32::from(kind)))?;
            c.store = fit(row.cost + mul(quantity, per)?)?;
            c.offer = c.store;
        } else if quiver {
            c.store = mul(quantity, row.cost)? / 1024;
            c.offer = c.store;
            c.repair = mul(self.stack_size(item, row)?.min(511), row.cost)? / 1024;
        } else {
            c = Costs::all(row.cost);
            if row.stackable {
                divisor = self.stack_size(item, row)?.clamp(1, 511);
            }
        }

        // 3. armor class
        if self.is_a(row, "armo") && row.max_ac - row.min_ac != -1 && row.max_ac != 0 {
            let ac = need(item.armor_class, "armor class")?;
            c = Costs::all(mul(ac, row.cost)? / row.max_ac);
        }

        // 4. quality
        let quality = need(item.quality, "quality")?;
        let magic_or_above = (4..=9).contains(&quality);
        if !magic_or_above {
            self.item_skill(item, row, &mut c, divisor)?;
        }
        if item.identified {
            let mut sum = match Self::affix(&self.automagic, "automagic", item.auto_affix)? {
                Some(m) => cost_terms(c, m)?,
                None => Costs::default(),
            };
            let mut add = |sum: &mut Costs, m: Option<CostMod>, c: Costs| -> Result<(), Unsupported> {
                if let Some(m) = m {
                    let x = cost_terms(c, m)?;
                    *sum = Costs { store: fit(sum.store + x.store)?, offer: fit(sum.offer + x.offer)?, repair: fit(sum.repair + x.repair)? };
                }
                Ok(())
            };
            let magic = |sum: &mut Costs, c: &mut Costs, add: &mut dyn FnMut(&mut Costs, Option<CostMod>, Costs) -> Result<(), Unsupported>| {
                add(sum, Self::affix(&self.prefixes, "magicprefix", item.prefixes[0])?, *c)?;
                add(sum, Self::affix(&self.suffixes, "magicsuffix", item.suffixes[0])?, *c)?;
                self.bonus_stats(item, c, divisor)
            };
            match quality {
                6 | 8 => {
                    for i in 0..3 {
                        add(&mut sum, Self::affix(&self.prefixes, "magicprefix", item.prefixes[i])?, c)?;
                        add(&mut sum, Self::affix(&self.suffixes, "magicsuffix", item.suffixes[i])?, c)?;
                    }
                    self.bonus_stats(item, &mut c, divisor)?;
                }
                7 => match item.quality_row {
                    QualityRow::Unknown => return Err(Unsupported::Missing("unique row")),
                    QualityRow::Row(r) if self.uniques.contains_key(&r) => add(&mut sum, self.uniques.get(&r).copied(), c)?,
                    QualityRow::Row(_) | QualityRow::NoRow => magic(&mut sum, &mut c, &mut add)?,
                },
                4 => magic(&mut sum, &mut c, &mut add)?,
                3 | 9 => self.bonus_stats(item, &mut c, divisor)?,
                5 => match item.quality_row {
                    QualityRow::Unknown => return Err(Unsupported::Missing("set row")),
                    QualityRow::Row(r) => add(&mut sum, self.sets.get(&r).copied(), c)?,
                    QualityRow::NoRow => {}
                },
                1 => sum = Costs { store: c.store / -2, offer: c.offer / -2, repair: c.repair / -2 },
                _ => {}
            }
            c.add_div(sum, divisor)?;
            if magic_or_above {
                self.item_skill(item, row, &mut c, divisor)?;
            }
        }

        // 5. socket fillers, ethereal, class item types
        for code in need(item.socket_fillers, "socket fillers")? {
            let half = self.item(code)?.cost / 2;
            c = Costs { store: fit(c.store + half)?, offer: fit(c.offer + half)?, repair: fit(c.repair + half)? };
        }
        if item.ethereal {
            c.offer /= 4;
        }
        if first.is_some_and(|t| t.class) {
            c.offer /= 4;
        }

        // 6. durability
        match t {
            Transaction::Sell if item.ethereal && self.durable(item, row)? => {
                if need(item.durability, "durability")?.0 <= 0 {
                    c.offer = 0;
                }
            }
            Transaction::Repair if first.map_or(true, |t| !t.quiver && !t.throwable) && self.durable(item, row)? => {
                let (cur, max) = need(item.durability, "durability")?;
                c.repair = if cur < max {
                    let repaired = if self.total(item, self.ids.replenish_durability)? != 0 {
                        if cur < max - 1 { max - 1 } else { 0 }
                    } else {
                        max - cur
                    };
                    mul(unsigned(c.repair, "repair cost")?, repaired)? / max
                } else {
                    0
                };
            }
            _ => {}
        }

        // 7. store multipliers
        let npc = self.npcs.get(&ctx.npc_class).ok_or(Unsupported::NoNpcRow(ctx.npc_class))?;
        let (store, offer, repair) = (unsigned(c.store, "store price")?, unsigned(c.offer, "store offer")?, unsigned(c.repair, "repair cost")?);
        c.store = if store <= BIG || npc.sell == 0 { mul(store, npc.sell)? / 1024 } else { mul(npc.sell, store / 1024)? };
        // Classic: the offer's large branch tests the sell multiplier (D2MOO "copy-paste" note, kept).
        c.offer = if offer <= BIG || npc.sell == 0 { mul(offer, npc.buy)? / 1024 } else { mul(offer / 1024, npc.buy)? };
        c.repair = if repair <= BIG || npc.rep == 0 { mul(repair, npc.rep)? / 1024 } else { mul(npc.rep, repair / 1024)? };
        for (flag, buy, sell, rep) in npc.quests {
            if flag == 0 || !(ctx.quest_reward)(flag).ok_or(Unsupported::Missing("quest record"))? {
                continue;
            }
            let scale = |x: i64, m: i64| if x > BIG && m != 0 { mul(m, x / 1024) } else { mul(x, m).map(|v| v / 1024) };
            c.store = scale(c.store, sell)?;
            c.offer = scale(c.offer, buy)?;
            c.repair = scale(c.repair, rep)?;
        }
        if !book && !quiver {
            c.store = mul(c.store, quantity)?;
            if row.stackable && self.repairable(item, row)? {
                let full = self.stack_size(item, row)?.min(511);
                c.repair = if quantity < full && self.total(item, self.ids.replenish_quantity)? == 0 { mul(c.repair, full - quantity)? } else { 0 };
                c.offer = fit(mul(c.offer, full)? - c.repair)?;
            } else {
                c.offer = mul(c.offer, quantity)?;
            }
        }
        let mut cost = c.offer;
        if t == Transaction::Repair && !item.ethereal {
            c.repair = fit(c.repair + self.charged(item, 10000)?)?;
        }
        cost = cost.min(npc.max_buy[ctx.difficulty.min(2)]);
        let reduce = |x: i64| -> Result<i64, Unsupported> {
            let pct = need(ctx.reduced_prices, "reduced prices")?.min(99);
            Ok(x - x * pct / 100)
        };
        match t {
            Transaction::Repair => cost = reduce(c.repair)?,
            Transaction::Buy => cost = reduce(c.store)?,
            _ => {}
        }
        Ok(cost.max(1))
    }

    /// `ITEMS_CalculateAdditionalCostsForBonusStats` (Items.cpp 1938-2055) over the attached lists.
    fn bonus_stats(&self, item: &PriceItem, c: &mut Costs, divisor: i64) -> Result<(), Unsupported> {
        let mut sum = Costs::default();
        for ((id, param), value) in merged(self.attached(item)?) {
            let Some(row) = self.stats.get(&id) else { continue };
            let skill_terms = |sum: &mut Costs, n: i64, s: SkillCost| -> Result<(), Unsupported> {
                let (add, mult) = (unsigned(s.add, "skill cost add")?, unsigned(s.mult, "skill cost mult")?);
                if mult != 0 {
                    unsigned(n, "bonus value")?;
                }
                let big = mul(n, c.store)? > BIG && mult != 0;
                let x = if big {
                    Costs {
                        store: add + mul(mult, mul(n, c.store)? / 1024)?,
                        offer: add + mul(mult, mul(n, c.offer)? / 4096)?,
                        repair: add + mul(mult, mul(n, c.repair)? / 1024)?,
                    }
                } else {
                    Costs {
                        store: add + mul(mul(n, c.store)?, mult)? / 1024,
                        offer: add + mul(mul(n, mult)?, c.offer)? / 4096,
                        repair: add + mul(mul(n, mult)?, c.repair)? / 1024,
                    }
                };
                *sum = Costs { store: fit(sum.store + x.store)?, offer: fit(sum.offer + x.offer)?, repair: fit(sum.repair + x.repair)? };
                Ok(())
            };
            match row.encode {
                1 => {
                    if let Some(s) = u16::try_from(param).ok().and_then(|p| self.skills.get(&p)) {
                        skill_terms(&mut sum, value, *s)?;
                    }
                }
                2 | 3 => {
                    let skill = param >> 6;
                    let s = u16::try_from(skill).ok().and_then(|p| self.skills.get(&p)).ok_or(Unsupported::NoRecord("skills", skill))?;
                    skill_terms(&mut sum, i64::from(param & 63), *s)?;
                }
                4 => return Err(Unsupported::ByTime(id)),
                _ => {
                    let (add, mult) = (unsigned(row.add, "stat add")?, unsigned(row.mult, "stat multiply")?);
                    if mult != 0 {
                        unsigned(value, "bonus value")?;
                    }
                    let big = mul(value, c.store)? > BIG && mult != 0;
                    let term = |x: i64| -> Result<i64, Unsupported> {
                        if big {
                            fit(add + mul(mult, mul(value, x)? / 1024)?)
                        } else {
                            fit(add + mul(mul(value, x)?, mult)? / 1024)
                        }
                    };
                    let x = Costs { store: term(c.store)?, offer: term(c.offer)?, repair: term(c.repair)? };
                    sum = Costs { store: fit(sum.store + x.store)?, offer: fit(sum.offer + x.offer)?, repair: fit(sum.repair + x.repair)? };
                }
            }
        }
        c.add_div(sum, divisor)
    }

    /// `ITEMS_CalculateAdditionalCostsForItemSkill` (Items.cpp 2695-2744): single-skill stats on item types with
    /// staff mods, each `(2 * value - 1)` times its skill terms.
    fn item_skill(&self, item: &PriceItem, row: &ItemRow, c: &mut Costs, divisor: i64) -> Result<(), Unsupported> {
        if !self.first_type(row).is_some_and(|t| t.staff_mods) {
            return Ok(());
        }
        let mut sum = Costs::default();
        for ((id, param), value) in merged(self.attached(item)?) {
            if id != self.ids.single_skill {
                continue;
            }
            let Some(s) = u16::try_from(param).ok().and_then(|p| self.skills.get(&p)) else { continue };
            let k = unsigned(2 * value - 1, "single skill value")?;
            let (add, mult) = (unsigned(s.add, "skill cost add")?, unsigned(s.mult, "skill cost mult")?);
            let big = c.store > BIG && mult != 0;
            let x = if big {
                Costs {
                    store: mul(k, fit(add + mul(c.store, mult / 1024)?)?)?,
                    offer: mul(k, fit(add + mul(c.offer, mult / 4096)?)?)?,
                    repair: mul(k, fit(add + mul(c.repair, mult / 1024)?)?)?,
                }
            } else {
                Costs {
                    store: mul(k, fit(add + mul(mult, c.store)? / 1024)?)?,
                    offer: mul(k, fit(add + mul(mult, c.offer)? / 4096)?)?,
                    repair: mul(k, fit(add + mul(mult, c.repair)? / 1024)?)?,
                }
            };
            sum = Costs { store: fit(sum.store + x.store)?, offer: fit(sum.offer + x.offer)?, repair: fit(sum.repair + x.repair)? };
        }
        c.add_div(sum, divisor)
    }

    /// `ITEMS_CalculateAdditionalCostsForChargedSkills` (Items.cpp 1885-1934): the used share of every charged skill.
    fn charged(&self, item: &PriceItem, base: i64) -> Result<i64, Unsupported> {
        let mut cost = 0;
        for ((id, param), value) in merged(self.attached(item)?) {
            let (max, cur) = (value >> 8, value & 0xFF);
            if id != self.ids.charged_skill || max <= 0 || cur >= max {
                continue;
            }
            let Some(s) = u16::try_from(param >> 6).ok().and_then(|p| self.skills.get(&p)) else { continue };
            let n = mul(base, i64::from(param & 63) + 2 * (s.req_level / 6) + 2)?;
            let add = if n > BIG && s.mult != 0 { mul(s.mult, n / 1024)? } else { mul(n, s.mult)? / 1024 };
            cost = fit(cost + mul(fit(s.add + add)?, max - cur)? / max)?;
        }
        Ok(cost)
    }

    /// The gamble branch (Items.cpp 2617-2690) on the item's normal-grade row.
    fn gamble(&self, item: &PriceItem, row: &ItemRow, ctx: &PriceContext) -> Result<i64, Unsupported> {
        let row = self.item(if row.norm.is_empty() { &row.code } else { &row.norm })?;
        if need(item.format, "item format")? < 1 {
            return Ok(row.gamble_cost);
        }
        let player = need(ctx.player_level, "player level")?;
        let cost = if row.code == "rin" || row.code == "amu" {
            row.gamble_cost
        } else {
            let half = ((row.min_stack + row.max_stack) / 2).max(1);
            let grade = |code: &str, div: i64| match self.items.get(code).filter(|_| !code.is_empty() && code != "0") {
                Some(r) => ((100 * (player - r.level) / div + 1).max(0), r.cost),
                None => (0, 0),
            };
            let (uber_share, uber_cost) = grade(&row.uber, 2);
            let (ultra_share, ultra_cost) = grade(&row.ultra, 4);
            let base = fit(
                mul(uber_share, uber_cost)? + mul(ultra_share, ultra_cost)? + mul(mul(half, row.cost)?, 10000 - ultra_share - uber_share)?,
            )?;
            let level = player.max(5);
            let scale = (2 * level + 1) / 3 + 20;
            let value = base / 10000 + (250 * (level + (row.level - 45).max(0) - row.level / 2)) / 3;
            mul(scale, value)? / 15
        };
        let pct = need(ctx.reduced_prices, "reduced prices")?.min(99);
        Ok(cost - cost * pct / 100)
    }
}

/// The optional price feed: the tables read once at start; without them every price is
/// [`Unsupported::NoTables`] and the vendor panel draws no price line.
#[derive(Clone, Debug, Default)]
pub struct PriceFeed {
    tables: Option<PriceTables>,
    error: Option<String>,
}

impl PriceFeed {
    pub fn load(read: impl Fn(&str) -> Result<Vec<u8>, String>) -> Self {
        match PriceTables::load(read) {
            Ok(t) => PriceFeed { tables: Some(t), error: None },
            Err(e) => PriceFeed { tables: None, error: Some(e) },
        }
    }

    /// Why the tables are missing (for the caller's `missing` log).
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn price(&self, item: &PriceItem, ctx: &PriceContext, transaction: Transaction) -> Result<ComputedPrice, Unsupported> {
        match &self.tables {
            Some(t) => t.price(item, ctx, transaction),
            None => Err(Unsupported::NoTables(self.error.clone().unwrap_or_else(|| "not loaded".into()))),
        }
    }

    /// [`PriceTables::repair_tip`] (computed, not the server's charge).
    pub fn repair_tip(&self, item: &PriceItem, ctx: &PriceContext) -> Result<RepairTip, Unsupported> {
        match &self.tables {
            Some(t) => t.repair_tip(item, ctx),
            None => Err(Unsupported::NoTables(self.error.clone().unwrap_or_else(|| "not loaded".into()))),
        }
    }

    /// [`PriceTables::repair_all`] (computed, not the server's charge).
    pub fn repair_all(&self, worn: &[PriceItem], ctx: &PriceContext) -> Result<ComputedPrice, Unsupported> {
        match &self.tables {
            Some(t) => t.repair_all(worn, ctx),
            None => Err(Unsupported::NoTables(self.error.clone().unwrap_or_else(|| "not loaded".into()))),
        }
    }
}

struct Tsv<'t> {
    head: Vec<&'t str>,
    rows: Vec<Vec<&'t str>>,
}

impl<'t> Tsv<'t> {
    fn parse(text: &'t str) -> Self {
        let mut lines = text.trim_start_matches('\u{feff}').lines();
        let split = |l: &'t str| l.split('\t').map(str::trim).collect::<Vec<_>>();
        let head = lines.next().map(split).unwrap_or_default();
        Tsv { head, rows: lines.filter(|l| !l.trim().is_empty()).map(split).collect() }
    }

    fn col(&self, name: &str) -> Result<usize, String> {
        self.head.iter().position(|h| h.eq_ignore_ascii_case(name)).ok_or_else(|| format!("no `{name}` column"))
    }

    /// Rows that are records (module HYPOTHESIS: an `Expansion` separator row is not).
    fn records(&self) -> impl Iterator<Item = &Vec<&'t str>> {
        self.rows.iter().filter(|r| r.first() != Some(&"Expansion"))
    }
}

fn cell<'t>(row: &[&'t str], col: usize) -> &'t str {
    row.get(col).copied().unwrap_or("")
}

/// A table number (`atoi`-like: empty or text = 0).
fn int(s: &str) -> i64 {
    s.parse().unwrap_or(0)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod blank_id_tests {
    use super::*;

    #[test]
    fn blank_star_id_cells_in_unique_and_set_tables_use_sequential_record_index() {
        let files: Vec<(&str, &str)> = vec![
            (ITEMTYPES, "ItemType\tCode\tEquiv1\tEquiv2\tRepair\tQuiver\tThrowable\tStaffMods\tClass\nWeapon\tweap\t\t\t1\t\t0\t\t\n"),
            (WEAPONS, "name\ttype\ttype2\tcode\tdurability\tnodurability\tlevel\tcost\tgamble cost\tnormcode\tubercode\tultracode\tstackable\tminstack\tmaxstack\nSword\tweap\t\twpn\t30\t0\t10\t1000\t0\t\t\t\t0\t0\t0\n"),
            (ARMOR, "name\tminac\tmaxac\tdurability\tnodurability\tlevel\tcost\tgamble cost\tcode\tnormcode\tubercode\tultracode\tstackable\tminstack\tmaxstack\ttype\ttype2\n"),
            (MISC, "name\tlevel\tnodurability\tcost\tgamble cost\tcode\ttype\ttype2\tstackable\tminstack\tmaxstack\n"),
            (MAGICPREFIX, "Name\tmultiply\tadd\n"),
            (MAGICSUFFIX, "Name\tmultiply\tadd\n"),
            (AUTOMAGIC, "Name\tmultiply\tadd\n"),
            (UNIQUEITEMS, "index\t*ID\tcost mult\tcost add\nFirst\t\t1024\t100\nHeading\t\t\t\nExpansion\t\t9999\t9999\nSecond\t\t2048\t500\n"),
            (SETITEMS, "index\t*ID\tcost mult\tcost add\nSetFirst\t\t512\t50\nExpansion\t\t9999\t9999\nSetHeading\t\t\t\nSetSecond\t\t1024\t200\n"),
            (SKILLS, "skill\t*Id\treqlevel\tcost mult\tcost add\n"),
            (ITEMSTATCOST, "Stat\t*ID\tEncode\tAdd\tMultiply\nitem_singleskill\t107\t1\t0\t0\nitem_indesctructible\t152\t\t\t\nitem_charged_skill\t204\t3\t0\t0\nitem_replenish_durability\t252\t\t\t\nitem_replenish_quantity\t253\t\t\t\nitem_extra_stack\t254\t\t\t\n"),
            (BOOKS, "Name\tCostPerCharge\n"),
            (MONSTATS, "Id\tLevel\tLevel(N)\tLevel(H)\ntester\t1\t1\t1\n"),
            (NPC, "npc\tbuy mult\tsell mult\trep mult\tquestflag A\tquestbuymult A\tquestsellmult A\tquestrepmult A\tquestflag B\tquestbuymult B\tquestsellmult B\tquestrepmult B\tquestflag C\tquestbuymult C\tquestsellmult C\tquestrepmult C\tmax buy\tmax buy (N)\tmax buy (H)\ntester\t512\t1024\t128\t0\t0\t0\t0\t0\t0\t0\t0\t0\t0\t0\t0\t5000\t30000\t35000\n"),
        ];
        let tables = PriceTables::load(|p| {
            files.iter().find(|(k, _)| *k == p).map(|(_, v)| v.as_bytes().to_vec()).ok_or_else(|| format!("missing {p}"))
        }).unwrap();
        let no_quest = |_: u16| Some(false);
        let ctx = PriceContext { npc_class: 0, difficulty: 0, player_level: Some(10), reduced_prices: Some(0), quest_reward: &no_quest };
        let base = PriceItem { code: "wpn", identified: true, durability: Some((30, 30)), socket_fillers: Some(&[]), stats: Some(&[]), ..Default::default() };

        // Unique record 2 (after record 0 First, record 1 Heading, skipped Expansion): 1000 + 500 + 1000 * 2048 / 1024 = 3500.
        let uniq = PriceItem { quality: Some(7), quality_row: QualityRow::Row(2), ..base.clone() };
        assert_eq!(tables.price(&uniq, &ctx, Transaction::Buy).unwrap().gold, 3500);
        // Set record 2 (after record 0 SetFirst, skipped Expansion, record 1 SetHeading): 1000 + 200 + 1000 * 1024 / 1024 = 2200.
        let set_item = PriceItem { quality: Some(5), quality_row: QualityRow::Row(2), ..base };
        assert_eq!(tables.price(&set_item, &ctx, Transaction::Buy).unwrap().gold, 2200);
    }
}
