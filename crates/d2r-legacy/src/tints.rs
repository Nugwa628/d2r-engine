//! Classic Diablo II palette tinting (`colors.txt`, `palshift.dat`, `randtransforms.dat`,
//! `pal.pl2`, `states.txt`) and live equipment / monster / hireling / summon / boss component
//! resolution (`weapons.txt`, `armor.txt`, `misc.txt`, `itemtypes.txt`, `monstats.txt`,
//! `monstats2.txt`, `superuniques.txt`).

use crate::anim_data::AnimDataTable;
use crate::cache::LegacyAssetCache;
use crate::cof::{Component, CompositeActor, LayerPalShift};
use crate::dc6::Dc6;
use crate::dcc::{Dcc, DccDirection, DccFrame};
use crate::palette::{PalShift, Pl2};
use crate::renderer::LegacyBlendMode;
use crate::{LegacyError, Result};
use d2r_assets::gamefiles::GameFiles;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Default CASC path of `colors.txt`.
pub const COLORS_TXT_PATH: &str = "data/global/excel/colors.txt";
/// Default CASC path of `randtransforms.dat` (30 × 256-byte elite monster transform tables).
pub const RAND_TRANSFORMS_PATH: &str = "data/global/monsters/randtransforms.dat";
/// Default CASC path of `states.txt`.
pub const STATES_TXT_PATH: &str = "data/global/excel/states.txt";
/// Default CASC path of `weapons.txt`.
pub const WEAPONS_TXT_PATH: &str = "data/global/excel/weapons.txt";
/// Default CASC path of `armor.txt`.
pub const ARMOR_TXT_PATH: &str = "data/global/excel/armor.txt";
/// Default CASC path of `misc.txt`.
pub const MISC_TXT_PATH: &str = "data/global/excel/misc.txt";
/// Default CASC path of `itemtypes.txt`.
pub const ITEMTYPES_TXT_PATH: &str = "data/global/excel/itemtypes.txt";
/// Default CASC path of `monstats.txt`.
pub const MONSTATS_TXT_PATH: &str = "data/global/excel/monstats.txt";
/// Default CASC path of `monstats2.txt`.
pub const MONSTATS2_TXT_PATH: &str = "data/global/excel/monstats2.txt";
/// Default CASC path of `superuniques.txt`.
pub const SUPERUNIQUES_TXT_PATH: &str = "data/global/excel/superuniques.txt";

/// Number of classic `colors.txt` entries (`0..=20`: `whit` through `bwht`).
pub const COLOR_COUNT: usize = 21;
/// Number of 256-byte transform tables in `randtransforms.dat`.
pub const RAND_TRANSFORM_COUNT: usize = 30;
/// Classic `Transform` / `InvTrans` item palette files (`1..=8`, each 21 × 256 = 5,376 bytes).
pub const ITEM_TRANSFORM_CLASSES: [&str; 8] = [
    "grey",
    "grey2",
    "gold",
    "brown",
    "greybrown",
    "invgrey",
    "invgrey2",
    "invgreybrown",
];

/// Classic death fall animation mode token (`DT`).
pub const MODE_DEATH: &str = "dt";
/// Classic resting corpse animation mode token (`DD`).
pub const MODE_DEAD: &str = "dd";

/// Classic `states.txt` 1-based `colorshift` for chilled / frozen units (blue tint).
pub const PL2_SHIFT_COLD: u8 = 108;
/// Classic `states.txt` 1-based `colorshift` for poisoned units (green tint).
pub const PL2_SHIFT_POISON: u8 = 104;
/// Classic `states.txt` 1-based `colorshift` for Fade / Shadow Warrior / Ghostly units.
pub const PL2_SHIFT_FADE: u8 = 73;
/// Classic `states.txt` 1-based `colorshift` for crimson/red combat states (Berserk / Red).
pub const PL2_SHIFT_RED: u8 = 100;
/// Classic `states.txt` 1-based `colorshift` for amber/gold aura states (Frenzy / Fanaticism tint).
pub const PL2_SHIFT_AMBER: u8 = 103;

/// Classic `colors.txt` index for Crystal Red (`cred`, Enchant weapon tint).
pub const COLOR_INDEX_CRYSTAL_RED: u8 = 9;
/// Classic `colors.txt` index for Crystal Green (`cgrn`, Venom weapon tint).
pub const COLOR_INDEX_CRYSTAL_GREEN: u8 = 12;

/// Classic `monstats2.txt` component variant column names in [`Component`] order (`0..=15`).
const MONSTATS2_COMPONENT_VAL_COLS: [&str; Component::COUNT] = [
    "HDv", "TRv", "LGv", "Rav", "Lav", "RHv", "LHv", "SHv", "S1v", "S2v", "S3v", "S4v", "S5v",
    "S6v", "S7v", "S8v",
];

/// Classic `monstats2.txt` component presence flag column names in [`Component`] order (`0..=15`).
const MONSTATS2_COMPONENT_FLAG_COLS: [&str; Component::COUNT] = [
    "HD", "TR", "LG", "RA", "LA", "RH", "LH", "SH", "S1", "S2", "S3", "S4", "S5", "S6", "S7", "S8",
];

/// Monster palette selector constants (classic `palshift.dat` + `randtransforms.dat`).
const MONSTER_BASE_SELECTOR: u8 = 2;
const MONSTER_LOCAL_LIMIT: u8 = 8;
const MONSTER_RANDOM_START: u8 = 9;
const MONSTER_SELECTOR_LIMIT: u8 = 30;
const MONSTER_RANDOM_FACES: u32 = 30;

/// Returns the CASC path of the classic item color-transform `.dat` file for `transform_class` (`1..=8`).
pub fn item_transform_palette_path(transform_class: u8) -> Option<String> {
    let idx = usize::from(transform_class.checked_sub(1)?);
    let stem = ITEM_TRANSFORM_CLASSES.get(idx)?;
    Some(format!("data/global/items/palette/{stem}.dat"))
}

/// Converts a classic armor tier value (`0 = lit`, `1 = med`, `2 = hvy`) to its 3-char DCC token.
#[inline]
pub const fn armor_tier_code(tier: u8) -> &'static str {
    match tier {
        1 => "med",
        2 => "hvy",
        _ => "lit",
    }
}

/// One row from `data/global/excel/colors.txt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorEntry {
    pub name: String,
    pub code: String,
    pub index: u8,
}

/// Parsed `colors.txt` (`Code` -> `0..=20`), `randtransforms.dat` (30 × 256-byte monster unique/champion
/// tables), and optional `data/global/items/palette/*.dat` item transform palettes (`1..=8`).
#[derive(Clone, Debug)]
pub struct LegacyColorTable {
    entries: Vec<ColorEntry>,
    code_to_index: HashMap<String, u8>,
    pub rand_transforms: Arc<PalShift>,
    item_palettes: [Option<Arc<PalShift>>; 8],
}

impl LegacyColorTable {
    /// Parses `colors.txt` and `randtransforms.dat` from raw byte slices.
    pub fn parse(colors_txt_bytes: &[u8], rand_transforms_bytes: &[u8]) -> Result<Self> {
        let entries = parse_colors_txt(colors_txt_bytes)?;
        let rand_transforms = Arc::new(PalShift::parse(rand_transforms_bytes)?);
        let mut code_to_index = HashMap::with_capacity(entries.len());
        for entry in &entries {
            code_to_index.insert(entry.code.clone(), entry.index);
        }
        Ok(Self {
            entries,
            code_to_index,
            rand_transforms,
            item_palettes: std::array::from_fn(|_| None),
        })
    }

    /// Loads `colors.txt`, `randtransforms.dat`, and all 8 `data/global/items/palette/*.dat` tables
    /// from installed CASC files via [`LegacyAssetCache`].
    pub fn load_from_gamefiles(cache: &LegacyAssetCache, gamefiles: &GameFiles) -> Result<Self> {
        let colors_bytes = gamefiles
            .read(COLORS_TXT_PATH)
            .map_err(|e| LegacyError::AssetLoad {
                path: COLORS_TXT_PATH.to_owned(),
                detail: e.0,
            })?;
        let entries = parse_colors_txt(&colors_bytes)?;
        let rand_transforms = cache.load_palshift(gamefiles, RAND_TRANSFORMS_PATH)?;
        let mut code_to_index = HashMap::with_capacity(entries.len());
        for entry in &entries {
            code_to_index.insert(entry.code.clone(), entry.index);
        }

        let item_palettes = std::array::from_fn(|i| {
            let path = item_transform_palette_path((i + 1) as u8)?;
            if gamefiles.contains(&path) {
                cache.load_palshift(gamefiles, &path).ok()
            } else {
                None
            }
        });

        Ok(Self {
            entries,
            code_to_index,
            rand_transforms,
            item_palettes,
        })
    }

    /// Creates a synthetic [`LegacyColorTable`] populated with the standard 21 classic `colors.txt`
    /// codes and 30 distinct 256-byte random transform tables for unit tests without CASC files.
    pub fn synthetic() -> Self {
        const STANDARD_COLORS: [(&str, &str); COLOR_COUNT] = [
            ("White", "whit"),
            ("Light Grey", "lgry"),
            ("Dark Grey", "dgry"),
            ("Black", "blac"),
            ("Light Blue", "lblu"),
            ("Dark Blue", "dblu"),
            ("Crystal Blue", "cblu"),
            ("Light Red", "lred"),
            ("Dark Red", "dred"),
            ("Crystal Red", "cred"),
            ("Light Green", "lgrn"),
            ("Dark Green", "dgrn"),
            ("Crystal Green", "cgrn"),
            ("Light Yellow", "lyel"),
            ("Dark Yellow", "dyel"),
            ("Light Gold", "lgld"),
            ("Dark Gold", "dgld"),
            ("Light Purple", "lpur"),
            ("Dark Purple", "dpur"),
            ("Orange", "oran"),
            ("Bright White", "bwht"),
        ];

        let mut entries = Vec::with_capacity(COLOR_COUNT);
        let mut code_to_index = HashMap::with_capacity(COLOR_COUNT);
        for (i, (name, code)) in STANDARD_COLORS.into_iter().enumerate() {
            entries.push(ColorEntry {
                name: name.to_owned(),
                code: code.to_owned(),
                index: i as u8,
            });
            code_to_index.insert(code.to_owned(), i as u8);
        }

        let mut tables = Vec::with_capacity(RAND_TRANSFORM_COUNT);
        for t in 0..RAND_TRANSFORM_COUNT {
            let mut tbl = [0u8; 256];
            for i in 1..256usize {
                tbl[i] = (((i + t * 7) % 255) + 1) as u8;
            }
            tables.push(tbl);
        }

        Self {
            entries,
            code_to_index,
            rand_transforms: Arc::new(PalShift { tables }),
            item_palettes: std::array::from_fn(|_| None),
        }
    }

    /// Attaches a parsed item palette `.dat` file for `transform_class` (`1..=8`).
    pub fn with_item_palette(mut self, transform_class: u8, palshift: Arc<PalShift>) -> Self {
        if let Some(idx) = transform_class.checked_sub(1).map(usize::from) {
            if idx < self.item_palettes.len() {
                self.item_palettes[idx] = Some(palshift);
            }
        }
        self
    }

    /// Returns all parsed `colors.txt` entries in row order.
    #[inline]
    pub fn entries(&self) -> &[ColorEntry] {
        &self.entries
    }

    /// Resolves a `colors.txt` code (case-insensitive, e.g. `"cblu"`, `"dpur"`) or numeric row
    /// string (e.g. `"9"`) to its `0..=20` color index.
    pub fn color_index(&self, code: &str) -> Option<u8> {
        let trimmed = code.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Ok(num) = trimmed.parse::<u8>() {
            return (usize::from(num) < self.entries.len()).then_some(num);
        }
        self.code_to_index
            .get(&trimmed.to_ascii_lowercase())
            .copied()
    }

    /// Returns the 4-character lowercase `colors.txt` code for `index` (`0..=20`).
    pub fn color_code(&self, index: u8) -> Option<&str> {
        self.entries.get(usize::from(index)).map(|e| e.code.as_str())
    }

    /// Returns a [`LayerPalShift`] referencing `randtransforms.dat` table `index` (`0..30`).
    pub fn rand_transform(&self, index: usize) -> Option<LayerPalShift> {
        (index < self.rand_transforms.tables.len()).then(|| LayerPalShift {
            palshift: Arc::clone(&self.rand_transforms),
            table_index: index,
        })
    }

    /// Returns the loaded item palette `.dat` (`1..=8`), if available.
    pub fn item_palette(&self, transform_class: u8) -> Option<&Arc<PalShift>> {
        let idx = usize::from(transform_class.checked_sub(1)?);
        self.item_palettes.get(idx)?.as_ref()
    }

    /// Resolves an equipped/inventory item [`LayerPalShift`] from `transform_class` (`1..=8`) and
    /// `color_index` (`0..=20`) using loaded `data/global/items/palette/*.dat` files.
    pub fn item_palshift_by_index(
        &self,
        transform_class: u8,
        color_index: u8,
    ) -> Option<LayerPalShift> {
        let palette = self.item_palette(transform_class)?;
        let table_index = usize::from(color_index);
        (table_index < palette.tables.len()).then(|| LayerPalShift {
            palshift: Arc::clone(palette),
            table_index,
        })
    }

    /// Resolves an item [`LayerPalShift`] from `transform_class` (`1..=8`) and a `colors.txt` code.
    pub fn item_palshift(
        &self,
        transform_class: u8,
        color_code: &str,
    ) -> Option<LayerPalShift> {
        let idx = self.color_index(color_code)?;
        self.item_palshift_by_index(transform_class, idx)
    }

    /// Resolves an item [`LayerPalShift`] using `data/global/items/palette/*.dat` when loaded,
    /// falling back to `pl2`'s color-variation table for `color_index` when `.dat` files are absent.
    pub fn item_palshift_or_pl2(
        &self,
        pl2: Option<&Pl2>,
        transform_class: u8,
        color_index: u8,
    ) -> Option<LayerPalShift> {
        if !(1..=8).contains(&transform_class) || usize::from(color_index) >= COLOR_COUNT {
            return None;
        }
        if let Some(ps) = self.item_palshift_by_index(transform_class, color_index) {
            return Some(ps);
        }
        let pl2 = pl2?;
        Some(Self::palshift_from_table(*Self::pl2_color_transform_table(
            pl2,
            color_index,
        )))
    }

    /// Indexes the 128 contiguous color-shift LUTs in `pal.pl2` using a 1-based `states.txt`
    /// `colorshift` selector (`1..=128`):
    /// - `1..=111` -> `pl2.hue_variations[shift - 1]`
    /// - `112` -> `pl2.red_tones`
    /// - `113` -> `pl2.green_tones`
    /// - `114` -> `pl2.blue_tones`
    /// - `115..=128` -> `pl2.extra_color_variations[shift - 115]`
    pub fn pl2_state_shift_table(pl2: &Pl2, colorshift_1based: u8) -> Option<&[u8; 256]> {
        match colorshift_1based {
            1..=111 => Some(&pl2.hue_variations[usize::from(colorshift_1based - 1)]),
            112 => Some(&pl2.red_tones),
            113 => Some(&pl2.green_tones),
            114 => Some(&pl2.blue_tones),
            115..=128 => Some(&pl2.extra_color_variations[usize::from(colorshift_1based - 115)]),
            _ => None,
        }
    }

    /// Maps a `colors.txt` index (`0..=20`) to a representative 256-byte `pal.pl2` color-transform table.
    pub fn pl2_color_transform_table(pl2: &Pl2, color_index: u8) -> &[u8; 256] {
        let idx = usize::from(color_index.min((COLOR_COUNT - 1) as u8));
        if idx < pl2.inv_color_variations.len() {
            &pl2.inv_color_variations[idx]
        } else {
            let extra = (idx - pl2.inv_color_variations.len())
                .min(pl2.extra_color_variations.len() - 1);
            &pl2.extra_color_variations[extra]
        }
    }

    /// Wraps a single 256-byte palette remap table into a [`LayerPalShift`].
    pub fn palshift_from_table(table: [u8; 256]) -> LayerPalShift {
        LayerPalShift {
            palshift: Arc::new(PalShift {
                tables: vec![table],
            }),
            table_index: 0,
        }
    }

    /// Composes two 256-byte palette remaps (`out[0] = 0`, `out[i] = second[first[i]]`).
    pub fn compose_tables(first: &[u8; 256], second: &[u8; 256]) -> [u8; 256] {
        let mut out = [0u8; 256];
        for i in 1..256usize {
            let mid = first[i];
            out[i] = if mid == 0 { 0 } else { second[usize::from(mid)] };
        }
        out
    }

    /// Composes an optional base [`LayerPalShift`] (e.g. monster rank or item color) with an optional
    /// overlay [`LayerPalShift`] (e.g. chilled blue or poisoned green).
    pub fn compose_layer_palshifts(
        base: Option<&LayerPalShift>,
        overlay: Option<&LayerPalShift>,
    ) -> Option<LayerPalShift> {
        match (base, overlay) {
            (None, None) => None,
            (Some(b), None) => Some(b.clone()),
            (None, Some(o)) => Some(o.clone()),
            (Some(b), Some(o)) => {
                let Some(first) = b.palshift.tables.get(b.table_index) else {
                    return Some(o.clone());
                };
                let Some(second) = o.palshift.tables.get(o.table_index) else {
                    return Some(b.clone());
                };
                Some(Self::palshift_from_table(Self::compose_tables(
                    first, second,
                )))
            }
        }
    }
}

/// One parsed color-relevant row from `data/global/excel/states.txt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateTintEntry {
    pub state_id: u32,
    pub name: String,
    pub color_priority: i32,
    pub color_shift: u8,
    pub item_type: String,
    pub item_trans_code: String,
    pub stay_on_death: bool,
}

/// Parsed `states.txt` color-shift and weapon-transform lookup table.
#[derive(Clone, Debug, Default)]
pub struct StateColorTable {
    by_id: HashMap<u32, StateTintEntry>,
    ordered: Vec<StateTintEntry>,
}

impl StateColorTable {
    /// Parses `data/global/excel/states.txt` bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let text = String::from_utf8_lossy(bytes);
        let mut lines = text.lines();
        let Some(header_line) = lines.next() else {
            return Err(LegacyError::InvalidHeader {
                format: "states.txt",
                detail: "empty table".into(),
            });
        };
        let headers = split_headers(header_line);
        let name_col = find_col(&headers, &["state"]).ok_or_else(|| LegacyError::InvalidHeader {
            format: "states.txt",
            detail: "missing state column".into(),
        })?;
        let id_col = find_col(&headers, &["*id", "id"]);
        let pri_col = find_col(&headers, &["colorpri"]);
        let shift_col = find_col(&headers, &["colorshift"]);
        let item_type_col = find_col(&headers, &["itemtype"]);
        let item_trans_col = find_col(&headers, &["itemtrans"]);
        let stay_death_col = find_col(&headers, &["monstaydeath"]);

        let mut by_id = HashMap::new();
        let mut ordered = Vec::new();
        let mut row_idx = 0u32;

        for line in lines {
            if line.trim().is_empty() {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            let name = cell(&cols, Some(name_col)).to_ascii_lowercase();
            if name.is_empty() || name == "expansion" {
                continue;
            }
            let state_id = cell(&cols, id_col)
                .parse::<u32>()
                .unwrap_or(row_idx);
            row_idx = row_idx.saturating_add(1);

            let color_priority = cell(&cols, pri_col).parse::<i32>().unwrap_or(0);
            let raw_shift = cell(&cols, shift_col).parse::<u32>().unwrap_or(0);
            let color_shift = if (1..=128).contains(&raw_shift) {
                raw_shift as u8
            } else {
                0
            };
            let item_type = cell(&cols, item_type_col).to_ascii_lowercase();
            let item_trans_code = cell(&cols, item_trans_col).to_ascii_lowercase();
            let stay_on_death = cell(&cols, stay_death_col) == "1";

            if color_shift > 0 || !item_trans_code.is_empty() {
                let entry = StateTintEntry {
                    state_id,
                    name,
                    color_priority,
                    color_shift,
                    item_type,
                    item_trans_code,
                    stay_on_death,
                };
                by_id.insert(state_id, entry.clone());
                ordered.push(entry);
            }
        }

        Ok(Self { by_id, ordered })
    }

    /// Loads `data/global/excel/states.txt` from installed CASC game files.
    pub fn load_from_gamefiles(gamefiles: &GameFiles) -> Result<Self> {
        let bytes = gamefiles
            .read(STATES_TXT_PATH)
            .map_err(|e| LegacyError::AssetLoad {
                path: STATES_TXT_PATH.to_owned(),
                detail: e.0,
            })?;
        Self::parse(&bytes)
    }

    /// Looks up a color-state entry by `states.txt` row ID.
    pub fn get(&self, state_id: u32) -> Option<&StateTintEntry> {
        self.by_id.get(&state_id)
    }

    /// Selects the highest-`colorpri` active body color state from `state_ids`.
    /// When `alive` is `false`, only states with `monstaydeath == 1` (such as `freeze`) persist.
    pub fn winning_body_state(&self, state_ids: &[u32], alive: bool) -> Option<&StateTintEntry> {
        let mut best: Option<&StateTintEntry> = None;
        for &id in state_ids {
            let Some(entry) = self.by_id.get(&id) else {
                continue;
            };
            if entry.color_shift == 0 || (!alive && !entry.stay_on_death) {
                continue;
            }
            if best.is_none_or(|b| {
                entry.color_priority > b.color_priority
                    || (entry.color_priority == b.color_priority && entry.state_id < b.state_id)
            }) {
                best = Some(entry);
            }
        }
        best
    }

    /// Resolves the first active weapon/item `itemtrans` color index (e.g. Enchant `cred`, Venom `cgrn`).
    pub fn weapon_color_for_states(
        &self,
        state_ids: &[u32],
        colors: &LegacyColorTable,
    ) -> Option<u8> {
        for entry in &self.ordered {
            if !entry.item_trans_code.is_empty() && state_ids.contains(&entry.state_id) {
                if let Some(idx) = colors.color_index(&entry.item_trans_code) {
                    return Some(idx);
                }
            }
        }
        None
    }
}

/// High-level elemental, combat, and translucency visual states for classic 2D actors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitVisualState {
    Normal,
    /// Chilled by cold damage (blue tint; cleared on death).
    Chilled,
    /// Frozen solid (blue tint; persists on death).
    Frozen,
    /// Poisoned (green tint; cleared on death).
    Poisoned,
    /// Assassin Fade / Shadow Warrior translucency (`Alpha50` + shift 73).
    Fade,
    /// Ghostly monster / champion translucency (`Alpha50` + shift 73).
    Ghostly,
    /// Ethereal item / ghostly translucency (`Alpha50`).
    Ethereal,
    /// Barbarian Berserk red combat tint (shift 100).
    Berserk,
    /// Barbarian Frenzy combat tint (warm red shift 100).
    Frenzy,
    /// Paladin Fanaticism aura combat tint (amber/gold shift 103).
    Fanaticism,
    /// Sorceress Enchant flaming weapon tint (`colors.txt` `cred` on weapon components).
    Enchant,
    /// Explicit `states.txt` 1-based `colorshift` (`1..=128`) and optional blend override.
    CustomShift {
        colorshift: u8,
        blend: Option<LegacyBlendMode>,
    },
}

impl UnitVisualState {
    /// Priority order matching classic `states.txt` `colorpri` (higher wins).
    #[inline]
    pub const fn priority(self) -> i32 {
        match self {
            Self::Frozen | Self::Chilled => 100,
            Self::Poisoned => 95,
            Self::Fanaticism => 85,
            Self::Fade | Self::Ghostly => 80,
            Self::Berserk | Self::Frenzy => 70,
            Self::CustomShift { .. } => 60,
            Self::Enchant => 40,
            Self::Ethereal => 20,
            Self::Normal => 0,
        }
    }

    /// Returns the classic 1-based `pal.pl2` `colorshift` table index (`1..=128`), if any.
    #[inline]
    pub const fn pl2_colorshift(self) -> Option<u8> {
        match self {
            Self::Chilled | Self::Frozen => Some(PL2_SHIFT_COLD),
            Self::Poisoned => Some(PL2_SHIFT_POISON),
            Self::Fade | Self::Ghostly => Some(PL2_SHIFT_FADE),
            Self::Berserk | Self::Frenzy => Some(PL2_SHIFT_RED),
            Self::Fanaticism => Some(PL2_SHIFT_AMBER),
            Self::CustomShift { colorshift, .. } if colorshift >= 1 && colorshift <= 128 => {
                Some(colorshift)
            }
            Self::Normal | Self::Ethereal | Self::Enchant | Self::CustomShift { .. } => None,
        }
    }

    /// Returns `true` when this state applies classic 50% alpha translucency.
    #[inline]
    pub const fn is_translucent(self) -> bool {
        matches!(
            self,
            Self::Fade
                | Self::Ghostly
                | Self::Ethereal
                | Self::CustomShift {
                    blend: Some(
                        LegacyBlendMode::Alpha25
                            | LegacyBlendMode::Alpha50
                            | LegacyBlendMode::Alpha75
                    ),
                    ..
                }
        )
    }
}

/// Classic Diablo II monster rank classification governing palette shift rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MonsterRank {
    Normal,
    Champion,
    Unique,
    SuperUnique,
    Minion,
}

/// Parameters for resolving a monster's classic `palshift.dat` / `randtransforms.dat` selector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonsterTintRequest {
    pub rank: MonsterRank,
    /// `monstats.txt` `TransLvl` (`0..=7`).
    pub trans_lvl: u8,
    /// `monstats2.txt` `noUniqueShift == 1`.
    pub no_unique_shift: bool,
    /// Game difficulty (`0 = Normal`, `1 = Nightmare`, `2 = Hell`).
    pub difficulty: u8,
    /// `monstats2.txt` `[Utrans, Utrans(N), Utrans(H)]`.
    pub class_utrans: [u8; 3],
    /// Optional `superuniques.txt` `[Utrans, Utrans(N), Utrans(H)]` override.
    pub superunique_utrans: Option<[u8; 3]>,
    /// Monster unit ID (or class ID for deterministic preview) used by the elite color roll.
    pub unit_id: u32,
    /// Monster name seed from spawn packet (`0` for deterministic preview).
    pub name_seed: u16,
    /// True for the Ghostly Champion subtype (`Alpha50` translucency).
    pub ghostly_champion: bool,
}

impl Default for MonsterTintRequest {
    fn default() -> Self {
        Self {
            rank: MonsterRank::Normal,
            trans_lvl: 0,
            no_unique_shift: false,
            difficulty: 0,
            class_utrans: [0; 3],
            superunique_utrans: None,
            unit_id: 0,
            name_seed: 0,
            ghostly_champion: false,
        }
    }
}

/// Source table resolved for a monster's classic palette shift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonsterShiftSource {
    /// Local monster `palshift.dat` entry (`0..8`).
    LocalPalShift(usize),
    /// Global `randtransforms.dat` entry (`0..30`, corresponding to selectors `8..30`).
    RandTransform(usize),
    /// No palette shift applied (identity / unresolved relation-dependent summon).
    None,
}

/// Computes the classic Diablo II monster palette selector (`0..30`) and whether it addresses
/// local `palshift.dat` (`0..8`) or global `randtransforms.dat` (`selector - 8`).
pub fn resolve_monster_shift_source(req: &MonsterTintRequest) -> MonsterShiftSource {
    let diff = usize::from(req.difficulty.min(2));
    let named_override = req.superunique_utrans.map_or(0, |u| u[diff]);
    let class_override = req.class_utrans[diff];

    let fixed = if named_override != 0 {
        named_override
    } else {
        class_override
    };

    if fixed != 0 {
        if named_override == 0 && fixed == 255 {
            return MonsterShiftSource::None;
        }
        let clamped = if fixed < MONSTER_SELECTOR_LIMIT {
            fixed
        } else {
            MONSTER_BASE_SELECTOR
        };
        return selector_to_shift_source(clamped);
    }

    let elite = matches!(
        req.rank,
        MonsterRank::Champion | MonsterRank::Unique | MonsterRank::SuperUnique
    );
    if elite && !req.no_unique_shift {
        let rolled = roll_elite_selector(req.unit_id, req.name_seed);
        return selector_to_shift_source(rolled);
    }

    let base_selector = if req.trans_lvl < MONSTER_LOCAL_LIMIT {
        MONSTER_BASE_SELECTOR + req.trans_lvl
    } else {
        MONSTER_BASE_SELECTOR
    };
    selector_to_shift_source(base_selector)
}

#[inline]
fn selector_to_shift_source(selector: u8) -> MonsterShiftSource {
    if selector < MONSTER_LOCAL_LIMIT {
        MonsterShiftSource::LocalPalShift(usize::from(selector))
    } else if selector < MONSTER_SELECTOR_LIMIT {
        MonsterShiftSource::RandTransform(usize::from(selector - MONSTER_LOCAL_LIMIT))
    } else {
        MonsterShiftSource::LocalPalShift(usize::from(MONSTER_BASE_SELECTOR))
    }
}

/// Classic Diablo II elite (Champion / Unique) color roll (`9..39`, clamping `>= 30` to `2`).
#[inline]
pub fn roll_elite_selector(unit_id: u32, name_seed: u16) -> u8 {
    let advanced = unit_id
        .wrapping_add(u32::from(name_seed))
        .wrapping_mul(0x6ac6_90c5)
        .wrapping_add(666);
    let raw = (advanced % MONSTER_RANDOM_FACES) as u8 + MONSTER_RANDOM_START;
    if raw < MONSTER_SELECTOR_LIMIT {
        raw
    } else {
        MONSTER_BASE_SELECTOR
    }
}

/// Resolved classic 2D unit/component visual tint combining `LayerPalShift`, `pal.pl2` state shifts,
/// translucency blend overrides, and weapon color-state overlays.
#[derive(Clone, Debug, Default)]
pub struct UnitVisualTint {
    /// Resolved palette-shift binding for the actor or component layer.
    pub palshift: Option<LayerPalShift>,
    /// Optional blend override (e.g. [`LegacyBlendMode::Alpha50`] for Fade, Ghostly, or Ethereal).
    pub blend_override: Option<LegacyBlendMode>,
    /// True when the unit/component is rendered translucently (Fade, Ghostly, Ethereal).
    pub translucent: bool,
    /// Active 1-based `states.txt` `colorshift` (`1..=128`) applied from `pal.pl2`, if any.
    pub pl2_colorshift: Option<u8>,
    /// Optional `colors.txt` index (`0..=20`) applied to weapon components (e.g. Enchant `cred`).
    pub weapon_color_index: Option<u8>,
}

impl UnitVisualTint {
    /// Returns an untinted opaque visual state.
    pub fn none() -> Self {
        Self::default()
    }

    /// Resolves a [`UnitVisualTint`] for a single [`UnitVisualState`].
    pub fn from_state(pl2: &Pl2, state: UnitVisualState) -> Self {
        Self::from_states(pl2, &[state])
    }

    /// Resolves a [`UnitVisualTint`] from multiple concurrent [`UnitVisualState`] flags,
    /// selecting the highest-priority body tint while preserving translucency and Enchant weapon tint.
    pub fn from_states(pl2: &Pl2, states: &[UnitVisualState]) -> Self {
        let mut best_shift_state: Option<UnitVisualState> = None;
        let mut blend_override: Option<LegacyBlendMode> = None;
        let mut translucent = false;
        let mut weapon_color_index: Option<u8> = None;

        for &state in states {
            if state == UnitVisualState::Enchant {
                weapon_color_index = Some(COLOR_INDEX_CRYSTAL_RED);
            }
            if state.is_translucent() {
                translucent = true;
                blend_override = match state {
                    UnitVisualState::CustomShift {
                        blend: Some(b), ..
                    } => Some(b),
                    _ => blend_override.or(Some(LegacyBlendMode::Alpha50)),
                };
            } else if let UnitVisualState::CustomShift {
                blend: Some(b), ..
            } = state
            {
                blend_override = Some(b);
            }

            if state.pl2_colorshift().is_some()
                && best_shift_state.is_none_or(|b| state.priority() > b.priority())
            {
                best_shift_state = Some(state);
            }
        }

        let pl2_colorshift = best_shift_state.and_then(UnitVisualState::pl2_colorshift);
        let palshift = pl2_colorshift
            .and_then(|s| LegacyColorTable::pl2_state_shift_table(pl2, s))
            .map(|table| LegacyColorTable::palshift_from_table(*table));

        Self {
            palshift,
            blend_override,
            translucent,
            pl2_colorshift,
            weapon_color_index,
        }
    }

    /// Resolves a [`UnitVisualTint`] directly from live server state IDs using installed `states.txt`
    /// (`colorpri`, `colorshift`, `itemtrans`, `monstaydeath`).
    pub fn from_state_ids(
        pl2: &Pl2,
        state_table: &StateColorTable,
        colors: &LegacyColorTable,
        state_ids: &[u32],
        alive: bool,
    ) -> Self {
        let body = state_table.winning_body_state(state_ids, alive);
        let pl2_colorshift = body.map(|e| e.color_shift);
        let palshift = pl2_colorshift
            .and_then(|s| LegacyColorTable::pl2_state_shift_table(pl2, s))
            .map(|table| LegacyColorTable::palshift_from_table(*table));
        // Classic Fade (159) and Shadow Warrior (119) enable 50% alpha translucency.
        let translucent = alive && state_ids.iter().any(|&id| matches!(id, 119 | 159));
        let blend_override = translucent.then_some(LegacyBlendMode::Alpha50);
        let weapon_color_index = if alive {
            state_table.weapon_color_for_states(state_ids, colors)
        } else {
            None
        };

        Self {
            palshift,
            blend_override,
            translucent,
            pl2_colorshift,
            weapon_color_index,
        }
    }

    /// Resolves a complete monster [`UnitVisualTint`] combining monster rank (`Normal`, `Champion`,
    /// `Unique`, `SuperUnique`, `Minion`), `monstats.txt` `TransLvl`, `palshift.dat`,
    /// `randtransforms.dat`, Ghostly translucency, and any active elemental/combat states.
    pub fn for_monster(
        req: &MonsterTintRequest,
        palshift_dat: Option<&Arc<PalShift>>,
        colors: &LegacyColorTable,
        pl2: &Pl2,
        states: &[UnitVisualState],
    ) -> Self {
        let rank_shift = match resolve_monster_shift_source(req) {
            MonsterShiftSource::LocalPalShift(idx) => palshift_dat.and_then(|ps| {
                let clamped = idx.min(ps.tables.len().saturating_sub(1));
                (!ps.tables.is_empty()).then(|| LayerPalShift {
                    palshift: Arc::clone(ps),
                    table_index: clamped,
                })
            }),
            MonsterShiftSource::RandTransform(idx) => colors.rand_transform(idx),
            MonsterShiftSource::None => None,
        };

        let mut state_tint = Self::from_states(pl2, states);
        if req.ghostly_champion {
            state_tint.translucent = true;
            state_tint.blend_override.get_or_insert(LegacyBlendMode::Alpha50);
        }

        let palshift = LegacyColorTable::compose_layer_palshifts(
            rank_shift.as_ref(),
            state_tint.palshift.as_ref(),
        );

        Self {
            palshift,
            blend_override: state_tint.blend_override,
            translucent: state_tint.translucent,
            pl2_colorshift: state_tint.pl2_colorshift,
            weapon_color_index: state_tint.weapon_color_index,
        }
    }

    /// Resolves a per-component equipped or inventory item [`UnitVisualTint`] from `armor.txt` /
    /// `weapons.txt` `Transform` / `InvTrans` and a `colors.txt` code.
    pub fn for_item_component(
        colors: &LegacyColorTable,
        pl2: Option<&Pl2>,
        transform_class: u8,
        inv_trans_class: u8,
        color_code: Option<&str>,
        for_inventory: bool,
        ethereal: bool,
    ) -> Self {
        let class = if for_inventory {
            inv_trans_class
        } else {
            transform_class
        };
        let palshift = color_code
            .and_then(|c| colors.color_index(c))
            .and_then(|idx| colors.item_palshift_or_pl2(pl2, class, idx));

        Self {
            palshift,
            blend_override: ethereal.then_some(LegacyBlendMode::Alpha50),
            translucent: ethereal,
            pl2_colorshift: None,
            weapon_color_index: None,
        }
    }

    /// Adapts a living unit's tint for its resting corpse: clears transient states such as chill
    /// and poison, keeping frozen blue when `keep_frozen` is `true` (`monstaydeath == 1`).
    pub fn for_corpse(&self, keep_frozen: bool) -> Self {
        if keep_frozen && self.pl2_colorshift == Some(PL2_SHIFT_COLD) {
            Self {
                palshift: self.palshift.clone(),
                blend_override: None,
                translucent: false,
                pl2_colorshift: self.pl2_colorshift,
                weapon_color_index: None,
            }
        } else {
            Self::none()
        }
    }
}

/// All 7 classic Diablo II playable hero classes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClassicHeroClass {
    Amazon = 0,
    Sorceress = 1,
    Necromancer = 2,
    Paladin = 3,
    Barbarian = 4,
    Druid = 5,
    Assassin = 6,
}

impl ClassicHeroClass {
    /// All 7 classic playable classes in wire class-ID order (`0..=6`).
    pub const ALL: [Self; 7] = [
        Self::Amazon,
        Self::Sorceress,
        Self::Necromancer,
        Self::Paladin,
        Self::Barbarian,
        Self::Druid,
        Self::Assassin,
    ];

    /// Converts a classic Diablo II class ID (`0..=6`) to a [`ClassicHeroClass`].
    pub const fn from_class_id(id: u8) -> Option<Self> {
        Some(match id {
            0 => Self::Amazon,
            1 => Self::Sorceress,
            2 => Self::Necromancer,
            3 => Self::Paladin,
            4 => Self::Barbarian,
            5 => Self::Druid,
            6 => Self::Assassin,
            _ => return None,
        })
    }

    /// Parses a class name or 2-character classic token (case-insensitive).
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "amazon" | "ama" | "am" => Some(Self::Amazon),
            "sorceress" | "sor" | "so" => Some(Self::Sorceress),
            "necromancer" | "nec" | "ne" => Some(Self::Necromancer),
            "paladin" | "pal" | "pa" => Some(Self::Paladin),
            "barbarian" | "bar" | "ba" => Some(Self::Barbarian),
            "druid" | "dru" | "dz" => Some(Self::Druid),
            "assassin" | "ass" | "ai" => Some(Self::Assassin),
            _ => None,
        }
    }

    /// Lowercase 2-character classic COF/DCC unit token under `data/global/chars/<token>/`.
    #[inline]
    pub const fn token(self) -> &'static str {
        match self {
            Self::Amazon => "am",
            Self::Sorceress => "so",
            Self::Necromancer => "ne",
            Self::Paladin => "pa",
            Self::Barbarian => "ba",
            Self::Druid => "dz",
            Self::Assassin => "ai",
        }
    }

    /// Base unarmed classic COF weapon class (`"hth"` for all 7 classic classes).
    #[inline]
    pub const fn base_weapon_class(self) -> &'static str {
        "hth"
    }
}

/// Classic Diablo II hireling archetypes (Acts 1, 2, 3, and 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HirelingKind {
    /// Act 1 Rogue Scout (`roguehire`, token `"rg"`).
    Act1Rogue,
    /// Act 2 Desert Guard (`act2hire`, token `"gu"`).
    Act2DesertGuard,
    /// Act 3 Iron Wolf (`act3hire`, token `"iw"`).
    Act3IronWolf,
    /// Act 5 Barbarian wielding a 1-handed sword (`act5hire1`).
    Act5Barbarian1H,
    /// Act 5 Barbarian wielding a 2-handed sword (`act5hire2`).
    Act5Barbarian2H,
}

impl HirelingKind {
    /// All classic hireling variants.
    pub const ALL: [Self; 5] = [
        Self::Act1Rogue,
        Self::Act2DesertGuard,
        Self::Act3IronWolf,
        Self::Act5Barbarian1H,
        Self::Act5Barbarian2H,
    ];

    /// Exact `monstats.txt` `Id` for this hireling.
    #[inline]
    pub const fn monstats_id(self) -> &'static str {
        match self {
            Self::Act1Rogue => "roguehire",
            Self::Act2DesertGuard => "act2hire",
            Self::Act3IronWolf => "act3hire",
            Self::Act5Barbarian1H => "act5hire1",
            Self::Act5Barbarian2H => "act5hire2",
        }
    }

    /// Fallback 2-character classic token if `monstats.txt` was not loaded.
    #[inline]
    pub const fn fallback_token(self) -> &'static str {
        match self {
            Self::Act1Rogue => "rg",
            Self::Act2DesertGuard => "gu",
            Self::Act3IronWolf => "iw",
            Self::Act5Barbarian1H | Self::Act5Barbarian2H => "5a",
        }
    }

    /// Fallback COF weapon class if `monstats2.txt` was not loaded.
    #[inline]
    pub const fn fallback_weapon_class(self) -> &'static str {
        match self {
            Self::Act1Rogue => "hth",
            Self::Act2DesertGuard => "hth",
            Self::Act3IronWolf => "hth",
            Self::Act5Barbarian1H => "1hs",
            Self::Act5Barbarian2H => "2hs",
        }
    }
}

/// Classic Diablo II player summons and companion creatures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SummonKind {
    Skeleton,
    SkeletonMage,
    ClayGolem,
    BloodGolem,
    IronGolem,
    FireGolem,
    SpiritWolf,
    DireWolf,
    Grizzly,
    Valkyrie,
    ShadowWarrior,
    ShadowMaster,
}

impl SummonKind {
    /// All classic summon archetypes.
    pub const ALL: [Self; 12] = [
        Self::Skeleton,
        Self::SkeletonMage,
        Self::ClayGolem,
        Self::BloodGolem,
        Self::IronGolem,
        Self::FireGolem,
        Self::SpiritWolf,
        Self::DireWolf,
        Self::Grizzly,
        Self::Valkyrie,
        Self::ShadowWarrior,
        Self::ShadowMaster,
    ];

    /// Exact `monstats.txt` `Id` for this summon.
    #[inline]
    pub const fn monstats_id(self) -> &'static str {
        match self {
            Self::Skeleton => "necroskeleton",
            Self::SkeletonMage => "necromage",
            Self::ClayGolem => "claygolem",
            Self::BloodGolem => "bloodgolem",
            Self::IronGolem => "irongolem",
            Self::FireGolem => "firegolem",
            Self::SpiritWolf => "druidwolf",
            Self::DireWolf => "druidfenris",
            Self::Grizzly => "druidbear",
            Self::Valkyrie => "valkyrie",
            Self::ShadowWarrior => "shadowwarrior",
            Self::ShadowMaster => "shadowmaster",
        }
    }

    /// Fallback 2-character classic token if `monstats.txt` was not loaded.
    #[inline]
    pub const fn fallback_token(self) -> &'static str {
        match self {
            Self::Skeleton => "sk",
            Self::SkeletonMage => "sm",
            Self::ClayGolem => "g1",
            Self::BloodGolem => "g2",
            Self::IronGolem => "g3",
            Self::FireGolem => "g4",
            Self::SpiritWolf => "40",
            Self::DireWolf => "41",
            Self::Grizzly => "42",
            Self::Valkyrie => "vk",
            Self::ShadowWarrior | Self::ShadowMaster => "ai",
        }
    }

    /// Returns `true` when this summon renders using a player character token under `data/global/chars/`.
    #[inline]
    pub const fn uses_player_category(self) -> bool {
        matches!(self, Self::ShadowWarrior | Self::ShadowMaster)
    }

    /// Returns `true` when this summon natively uses ghostly/shadow translucency (`Alpha50`).
    #[inline]
    pub const fn is_translucent(self) -> bool {
        matches!(self, Self::ShadowWarrior | Self::ShadowMaster)
    }
}

/// Source Excel table for a parsed item visual row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemTableKind {
    Weapons,
    Armor,
    Misc,
}

/// Parsed item visual descriptor from `weapons.txt`, `armor.txt`, or `misc.txt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemVisualRow {
    pub table: ItemTableKind,
    pub code: String,
    /// `Alternategfx` (lowercase), falling back to `code` when empty.
    pub alternate_gfx: String,
    pub item_type: String,
    pub item_type2: String,
    pub wclass: String,
    pub two_handed_wclass: String,
    pub two_handed: bool,
    pub one_or_two_handed: bool,
    pub component: Option<Component>,
    /// Armor visual tiers (`0 = lit, 1 = med, 2 = hvy`) in `[rArm, lArm, Torso, Legs, rSPad, lSPad]` order.
    pub armor_tiers: [u8; 6],
    /// Character worn color-transform class (`Transform`, `0..=8`).
    pub transform: u8,
    /// Inventory graphic color-transform class (`InvTrans`, `0..=8`).
    pub inv_trans: u8,
}

/// Parsed monster visual metadata combined from `monstats.txt` and `monstats2.txt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonsterVisualEntry {
    pub id: String,
    pub class_id: u32,
    pub base_id: String,
    pub monstats_ex: String,
    /// Lowercase 2-character classic token (`monstats.txt` `Code`, e.g. `"fa"`, `"sk"`, `"di"`).
    pub token: String,
    /// `monstats.txt` `TransLvl` (`0..=7`).
    pub trans_lvl: u8,
    /// Lowercase classic COF weapon class (`monstats2.txt` `BaseW`, e.g. `"hth"`, `"1hs"`).
    pub base_w: String,
    /// `monstats2.txt` `Shadow == 1`.
    pub shadow: bool,
    /// `monstats2.txt` `noUniqueShift == 1`.
    pub no_unique_shift: bool,
    /// `monstats2.txt` `[Utrans, Utrans(N), Utrans(H)]`.
    pub utrans: [u8; 3],
    /// `monstats2.txt` `mDT == 1` (has death fall animation).
    pub has_death_mode: bool,
    /// `monstats2.txt` `mDD == 1` (has resting corpse animation).
    pub has_dead_mode: bool,
    /// `monstats2.txt` `HD..S8 == 1` component presence flags.
    pub has_component: [bool; Component::COUNT],
    /// `monstats2.txt` `HDv..S8v` allowed 3-char DCC variant codes per component.
    pub component_codes: [Vec<String>; Component::COUNT],
}

impl MonsterVisualEntry {
    /// Returns `true` when `monstats2.txt` `Shadow == 1`.
    #[inline]
    pub const fn casts_shadow(&self) -> bool {
        self.shadow
    }

    /// Returns `"dd"` if this monster defines a dedicated resting corpse mode (`mDD == 1`),
    /// otherwise `"dt"` (hold final frame of death animation).
    #[inline]
    pub const fn corpse_mode(&self) -> &'static str {
        if self.has_dead_mode {
            MODE_DEAD
        } else {
            MODE_DEATH
        }
    }

    /// Resolves per-component `(Component, dcc_code)` overrides from `monstats2.txt` `HDv..S8v`
    /// using optional `0xAC` component choice indices (defaulting to choice `0`).
    /// `"nil"` choices produce an empty string `""` so [`CompositeActor::load_from_gamefiles`] omits them.
    pub fn resolve_components(&self, choices: Option<&[u8; Component::COUNT]>) -> Vec<(Component, String)> {
        let mut out = Vec::new();
        for idx in 0..Component::COUNT {
            let Some(comp) = Component::from_u8(idx as u8) else {
                continue;
            };
            let list = &self.component_codes[idx];
            if list.is_empty() {
                if self.has_component[idx] {
                    out.push((comp, "lit".to_owned()));
                }
                continue;
            }
            let choice = choices.map_or(0usize, |c| usize::from(c[idx]));
            let code = list
                .get(choice)
                .or_else(|| list.first())
                .map(String::as_str)
                .unwrap_or("lit");
            if code.eq_ignore_ascii_case("nil") {
                out.push((comp, String::new()));
            } else {
                out.push((comp, code.to_ascii_lowercase()));
            }
        }
        out
    }
}

/// Body equipment slot on a hero or hireling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EquipSlot {
    Head,
    Torso,
    RightArm,
    LeftArm,
}

/// One live equipped item input for [`HeroEquipmentResolver`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EquippedItem {
    pub slot: EquipSlot,
    /// Item base code from `weapons.txt` / `armor.txt` / `misc.txt` (e.g. `"qui"`, `"cap"`, `"sst"`).
    pub code: String,
    /// Optional `colors.txt` code (e.g. `"dpur"`, `"cblu"`, `"cred"`) or numeric index string.
    pub color_code: Option<String>,
    /// True when the item carries the ethereal flag.
    pub ethereal: bool,
}

impl EquippedItem {
    /// Creates a non-ethereal equipped item without a color override.
    pub fn new(slot: EquipSlot, code: impl Into<String>) -> Self {
        Self {
            slot,
            code: code.into(),
            color_code: None,
            ethereal: false,
        }
    }

    /// Attaches a `colors.txt` color code (e.g. `"dpur"`, `"cblu"`).
    pub fn with_color(mut self, color_code: impl Into<String>) -> Self {
        self.color_code = Some(color_code.into());
        self
    }

    /// Marks this equipped item as ethereal.
    pub fn with_ethereal(mut self, ethereal: bool) -> Self {
        self.ethereal = ethereal;
        self
    }
}

/// Resolved per-component DCC variant code and optional palette shift.
#[derive(Clone, Debug)]
pub struct ResolvedComponent {
    pub component: Component,
    /// 3-char classic DCC code (`"lit"`, `"med"`, `"hvy"`, `"bst"`, `"cap"`, ...), or `""` to hide.
    pub code: String,
    /// Per-layer palette shift (item color transform and/or composed state tint).
    pub palshift: Option<LayerPalShift>,
    /// True when the item occupying this component is ethereal.
    pub ethereal: bool,
}

/// Resolved hero equipment loadout: classic COF weapon class and per-component overrides.
#[derive(Clone, Debug)]
pub struct ResolvedEquipment {
    /// Classic COF weapon class (`hth`, `1hs`, `1ht`, `2hs`, `2ht`, `stf`, `bow`, `xbw`, `ht1`, `ht2`,
    /// or Barbarian dual-wield `1ss`, `1js`, `1jt`, `1st`).
    pub weapon_class: String,
    /// Resolved component overrides `(Component, code, Option<LayerPalShift>)`.
    pub components: Vec<ResolvedComponent>,
}

impl ResolvedEquipment {
    /// Looks up the resolved entry for `component`.
    pub fn component(&self, component: Component) -> Option<&ResolvedComponent> {
        self.components.iter().find(|c| c.component == component)
    }

    /// Returns `(Component, &str)` pairs suitable for [`CompositeActor::load_from_gamefiles`].
    pub fn component_pairs(&self) -> Vec<(Component, &str)> {
        self.components
            .iter()
            .map(|c| (c.component, c.code.as_str()))
            .collect()
    }

    /// Applies all per-component [`LayerPalShift`] overrides onto `actor`.
    pub fn apply_palshifts(&self, actor: &mut CompositeActor) {
        for comp in &self.components {
            if let Some(ps) = &comp.palshift {
                actor.set_layer_palshift(comp.component, Arc::clone(&ps.palshift), ps.table_index);
            }
        }
    }
}

/// Complete classic 2D actor loading plan for heroes, hirelings, summons, monsters, and bosses.
#[derive(Clone, Debug)]
pub struct ResolvedActorPlan {
    /// Classic CASC directory category (`"chars"` or `"monsters"`).
    pub category: &'static str,
    /// Lowercase 2-character classic unit token (e.g. `"so"`, `"rg"`, `"fa"`, `"di"`).
    pub token: String,
    /// Lowercase classic COF weapon class (e.g. `"hth"`, `"stf"`, `"bow"`, `"1hs"`).
    pub weapon_class: String,
    /// Per-component DCC variant codes and optional layer palette shifts.
    pub components: Vec<ResolvedComponent>,
    /// Default actor-wide palette shift (monster rank or unit state).
    pub default_palshift: Option<LayerPalShift>,
    /// Optional translucency blend override (`Alpha50` for Fade / Ghostly / Ethereal / Shadow).
    pub blend_override: Option<LegacyBlendMode>,
    /// True when the unit casts a classic ground shadow (`monstats2.txt` `Shadow == 1` or hero).
    pub cast_shadow: bool,
    /// True when the unit defines a death fall animation (`DT`).
    pub has_death_mode: bool,
    /// True when the unit defines a resting corpse animation (`DD`).
    pub has_dead_mode: bool,
}

impl ResolvedActorPlan {
    /// Looks up the resolved entry for `component`.
    pub fn component(&self, component: Component) -> Option<&ResolvedComponent> {
        self.components.iter().find(|c| c.component == component)
    }

    /// Returns `(Component, &str)` pairs suitable for [`CompositeActor::load_from_gamefiles`].
    pub fn component_pairs(&self) -> Vec<(Component, &str)> {
        self.components
            .iter()
            .map(|c| (c.component, c.code.as_str()))
            .collect()
    }

    /// Returns the preferred resting corpse mode token (`"dd"` when supported, else `"dt"`).
    #[inline]
    pub const fn corpse_mode(&self) -> &'static str {
        if self.has_dead_mode {
            MODE_DEAD
        } else {
            MODE_DEATH
        }
    }

    /// Loads the [`CompositeActor`] for `mode` (e.g. `"tn"`, `"nu"`, `"wl"`, `"a1"`, `"dt"`, `"dd"`)
    /// from installed CASC files and applies all resolved per-layer and default palette shifts.
    ///
    /// Automatically falls back from `.dcc` to `.dc6` for monster/boss component layers authored as
    /// DC6 sprites in classic Diablo II (for example Mephisto `mp` layers and Diablo `di` death `dt`).
    pub fn load_actor(
        &self,
        cache: &LegacyAssetCache,
        gamefiles: &GameFiles,
        mode: &str,
    ) -> Result<CompositeActor> {
        let cat = self.category.to_ascii_lowercase();
        let tok = self.token.to_ascii_lowercase();
        let md = mode.to_ascii_lowercase();
        let wc = self.weapon_class.to_ascii_lowercase();

        let cof_path = format!("data/global/{cat}/{tok}/cof/{tok}{md}{wc}.cof");
        let cof = cache.load_cof(gamefiles, &cof_path)?;
        let mut actor = CompositeActor::new(Arc::clone(&cof));

        for layer in &cof.layers {
            let equip = self
                .components
                .iter()
                .find(|c| c.component == layer.component)
                .map(|c| c.code.to_ascii_lowercase())
                .unwrap_or_else(|| "lit".to_owned());
            if equip.is_empty() {
                continue;
            }
            let comp_code = layer.component.code();
            let layer_wc = if layer.weapon_class.is_empty() {
                wc.as_str()
            } else {
                layer.weapon_class.as_str()
            };
            let stem = format!(
                "data/global/{cat}/{tok}/{comp_code}/{tok}{comp_code}{equip}{md}{layer_wc}"
            );
            let dcc_path = format!("{stem}.dcc");
            if gamefiles.contains(&dcc_path) {
                let dcc = cache.load_dcc(gamefiles, &dcc_path)?;
                actor.set_component(layer.component, dcc);
            } else {
                let dc6_path = format!("{stem}.dc6");
                if gamefiles.contains(&dc6_path) {
                    let dcc = if let Some(cached) = cache.get_dcc(&dc6_path) {
                        cached
                    } else {
                        let dc6 = cache.load_dc6(gamefiles, &dc6_path)?;
                        cache.insert_dcc(&dc6_path, dc6_to_dcc(&dc6))
                    };
                    actor.set_component(layer.component, dcc);
                }
            }
        }

        if let Some(ps) = &self.default_palshift {
            actor.set_default_palshift(Arc::clone(&ps.palshift), ps.table_index);
        }
        for comp in &self.components {
            if let Some(ps) = &comp.palshift {
                actor.set_layer_palshift(comp.component, Arc::clone(&ps.palshift), ps.table_index);
            }
        }
        Ok(actor)
    }
}

/// Converts a decoded [`Dc6`] sprite archive into an equivalent [`Dcc`] container so classic
/// COF composite layers stored as `.dc6` (such as Mephisto and Diablo death layers) render
/// seamlessly through [`CompositeActor`].
pub fn dc6_to_dcc(dc6: &Dc6) -> Dcc {
    let dir_count = dc6.directions as usize;
    let fpd = dc6.frames_per_direction as usize;
    let mut directions = Vec::with_capacity(dir_count);

    for d in 0..dir_count {
        let mut frames = Vec::with_capacity(fpd);
        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;

        for f in 0..fpd {
            if let Some(src) = dc6.frame(d, f) {
                let (ox, oy) = src.draw_origin();
                if src.width > 0 && src.height > 0 {
                    min_x = min_x.min(ox);
                    min_y = min_y.min(oy);
                    max_x = max_x.max(ox + src.width as i32);
                    max_y = max_y.max(oy + src.height as i32);
                }
                frames.push(DccFrame {
                    width: src.width,
                    height: src.height,
                    offset_x: ox,
                    offset_y: oy,
                    bottom_up: !src.flip,
                    pixels: src.pixels.clone(),
                });
            }
        }

        let (box_min_x, box_min_y, box_width, box_height) = if min_x < max_x && min_y < max_y {
            (min_x, min_y, (max_x - min_x) as u32, (max_y - min_y) as u32)
        } else {
            (0, 0, 0, 0)
        };

        directions.push(DccDirection {
            compression_flag: 0,
            box_min_x,
            box_min_y,
            box_width,
            box_height,
            frames,
        });
    }

    Dcc {
        version: 6,
        directions,
        frames_per_direction: dc6.frames_per_direction,
    }
}

/// Resolved death / resting-corpse animation mode and frame index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CorpseAnimation {
    /// Playing the non-looping `DT` death fall animation.
    Dying {
        mode: &'static str,
        frame: usize,
        finished: bool,
    },
    /// Resting corpse (`DD` frame 0 when supported, otherwise final frame of `DT`).
    RestingCorpse { mode: &'static str, frame: usize },
}

impl CorpseAnimation {
    /// Returns the classic 2-character animation mode token (`"dt"` or `"dd"`).
    #[inline]
    pub const fn mode(self) -> &'static str {
        match self {
            Self::Dying { mode, .. } | Self::RestingCorpse { mode, .. } => mode,
        }
    }

    /// Returns the classic frame index within the mode.
    #[inline]
    pub const fn frame(self) -> usize {
        match self {
            Self::Dying { frame, .. } | Self::RestingCorpse { frame, .. } => frame,
        }
    }
}

/// Resolves the classic death (`DT`) -> resting corpse (`DD`) animation progression for a slain unit.
///
/// - While `elapsed_since_death_s` is within the `DT` cycle duration, plays `DT` non-looping.
/// - Once `DT` finishes: transitions to `DD` frame `0` when `has_dead_mode` is `true` and a `DD`
///   record exists in `anim_data`; otherwise holds the final frame of `DT`.
pub fn resolve_corpse_animation(
    anim_data: &AnimDataTable,
    token: &str,
    weapon_class: &str,
    has_dead_mode: bool,
    elapsed_since_death_s: f32,
) -> CorpseAnimation {
    let dt_rec = anim_data
        .get_unit(token, MODE_DEATH, weapon_class)
        .or_else(|| anim_data.get_unit(token, MODE_DEATH, "hth"));
    let dd_exists = has_dead_mode
        && (anim_data
            .get_unit(token, MODE_DEAD, weapon_class)
            .is_some()
            || anim_data.get_unit(token, MODE_DEAD, "hth").is_some());

    let Some(dt) = dt_rec else {
        return if dd_exists {
            CorpseAnimation::RestingCorpse {
                mode: MODE_DEAD,
                frame: 0,
            }
        } else {
            CorpseAnimation::RestingCorpse {
                mode: MODE_DEATH,
                frame: 0,
            }
        };
    };

    let duration = dt.duration_secs();
    let elapsed = if elapsed_since_death_s.is_finite() {
        elapsed_since_death_s.max(0.0)
    } else {
        duration
    };

    if duration > 0.0 && elapsed < duration {
        let frame = dt.advance_frame(elapsed, false);
        let last = (dt.frames_per_dir as usize).saturating_sub(1);
        CorpseAnimation::Dying {
            mode: MODE_DEATH,
            frame,
            finished: frame >= last,
        }
    } else if dd_exists {
        CorpseAnimation::RestingCorpse {
            mode: MODE_DEAD,
            frame: 0,
        }
    } else {
        CorpseAnimation::RestingCorpse {
            mode: MODE_DEATH,
            frame: (dt.frames_per_dir as usize).saturating_sub(1),
        }
    }
}

/// Live equipment, hireling, summon, monster, and multi-part boss resolver built from installed
/// classic Excel tables (`weapons.txt`, `armor.txt`, `misc.txt`, `itemtypes.txt`, `monstats.txt`,
/// `monstats2.txt`, `superuniques.txt`).
#[derive(Clone, Debug, Default)]
pub struct HeroEquipmentResolver {
    items: HashMap<String, ItemVisualRow>,
    type_parents: HashMap<String, [String; 2]>,
    monsters_by_id: HashMap<String, MonsterVisualEntry>,
    monsters_by_class: HashMap<u32, String>,
    superunique_utrans: HashMap<String, [u8; 3]>,
}

impl HeroEquipmentResolver {
    /// Parses item, item-type, monster, and superunique tables from raw TSV byte slices.
    pub fn parse(
        weapons_bytes: &[u8],
        armor_bytes: &[u8],
        misc_bytes: &[u8],
        itemtypes_bytes: Option<&[u8]>,
        monstats_bytes: Option<&[u8]>,
        monstats2_bytes: Option<&[u8]>,
        superuniques_bytes: Option<&[u8]>,
    ) -> Result<Self> {
        let mut items = HashMap::new();
        for (kind, bytes) in [
            (ItemTableKind::Weapons, weapons_bytes),
            (ItemTableKind::Armor, armor_bytes),
            (ItemTableKind::Misc, misc_bytes),
        ] {
            for row in parse_item_table(kind, bytes)? {
                items.insert(row.code.clone(), row);
            }
        }

        let type_parents = match itemtypes_bytes {
            Some(bytes) => parse_itemtypes_txt(bytes)?,
            None => HashMap::new(),
        };

        let (monsters_by_id, monsters_by_class) = match (monstats_bytes, monstats2_bytes) {
            (Some(ms), Some(ms2)) => parse_monster_tables(ms, ms2)?,
            _ => (HashMap::new(), HashMap::new()),
        };

        let superunique_utrans = match superuniques_bytes {
            Some(bytes) => parse_superuniques_utrans(bytes)?,
            None => HashMap::new(),
        };

        Ok(Self {
            items,
            type_parents,
            monsters_by_id,
            monsters_by_class,
            superunique_utrans,
        })
    }

    /// Loads all item, monster, and superunique tables from installed CASC game files.
    pub fn load_from_gamefiles(gamefiles: &GameFiles) -> Result<Self> {
        let read_req = |path: &str| -> Result<Vec<u8>> {
            gamefiles.read(path).map_err(|e| LegacyError::AssetLoad {
                path: path.to_owned(),
                detail: e.0,
            })
        };
        let weapons = read_req(WEAPONS_TXT_PATH)?;
        let armor = read_req(ARMOR_TXT_PATH)?;
        let misc = read_req(MISC_TXT_PATH)?;
        let itemtypes = gamefiles.read(ITEMTYPES_TXT_PATH).ok();
        let monstats = gamefiles.read(MONSTATS_TXT_PATH).ok();
        let monstats2 = gamefiles.read(MONSTATS2_TXT_PATH).ok();
        let superuniques = gamefiles.read(SUPERUNIQUES_TXT_PATH).ok();

        Self::parse(
            &weapons,
            &armor,
            &misc,
            itemtypes.as_deref(),
            monstats.as_deref(),
            monstats2.as_deref(),
            superuniques.as_deref(),
        )
    }

    /// Returns the parsed item visual row for `code` (case-insensitive).
    pub fn item(&self, code: &str) -> Option<&ItemVisualRow> {
        self.items.get(&code.trim().to_ascii_lowercase())
    }

    /// Returns the total number of parsed item records across weapons, armor, and misc.
    #[inline]
    pub fn item_count(&self) -> usize {
        self.items.len()
    }

    /// Returns the parsed monster visual entry by `monstats.txt` `Id` (case-insensitive).
    pub fn monster_by_id(&self, id: &str) -> Option<&MonsterVisualEntry> {
        self.monsters_by_id.get(&id.trim().to_ascii_lowercase())
    }

    /// Returns the parsed monster visual entry by `monstats.txt` `*hcIdx` class ID.
    pub fn monster_by_class_id(&self, class_id: u32) -> Option<&MonsterVisualEntry> {
        let id = self.monsters_by_class.get(&class_id)?;
        self.monsters_by_id.get(id)
    }

    /// Returns the total number of parsed monster records.
    #[inline]
    pub fn monster_count(&self) -> usize {
        self.monsters_by_id.len()
    }

    /// Looks up a SuperUnique's `[Utrans, Utrans(N), Utrans(H)]` override by `Superunique` name
    /// or `hcIdx` string.
    pub fn superunique_utrans(&self, key: &str) -> Option<[u8; 3]> {
        self.superunique_utrans
            .get(&key.trim().to_ascii_lowercase())
            .copied()
    }

    /// Returns `true` when monster `id` has `Shadow=1` in `monstats2.txt`.
    pub fn monster_casts_shadow(&self, id: &str) -> bool {
        self.monster_by_id(id).is_some_and(MonsterVisualEntry::casts_shadow)
    }

    /// Checks whether `item_type` matches `target` directly or through `itemtypes.txt` `Equiv1`/`Equiv2`.
    pub fn is_type(&self, item_type: &str, target: &str) -> bool {
        let start = item_type.trim().to_ascii_lowercase();
        let want = target.trim().to_ascii_lowercase();
        if start.is_empty() || want.is_empty() {
            return false;
        }
        if !self.type_parents.is_empty() {
            let mut seen = HashSet::new();
            let mut stack = vec![start.as_str()];
            while let Some(cur) = stack.pop() {
                if cur.is_empty() || !seen.insert(cur) {
                    continue;
                }
                if cur == want {
                    return true;
                }
                if let Some([p1, p2]) = self.type_parents.get(cur) {
                    if !p1.is_empty() {
                        stack.push(p1.as_str());
                    }
                    if !p2.is_empty() {
                        stack.push(p2.as_str());
                    }
                }
            }
            return false;
        }

        // Built-in equivalence fallback for minimal unit tests without itemtypes.txt.
        if start == want {
            return true;
        }
        match want.as_str() {
            "weap" => matches!(
                start.as_str(),
                "axe" | "swor" | "knif" | "mace" | "club" | "hamm" | "scep" | "wand" | "staf"
                    | "pole" | "spea" | "bow" | "xbow" | "jave" | "tkni" | "taxe" | "tpot"
                    | "h2h" | "h2h2" | "orb" | "abow" | "aspe" | "ajav"
            ),
            "shld" => matches!(start.as_str(), "shie" | "ashd" | "head"),
            "helm" => matches!(start.as_str(), "helm" | "phlm" | "pelt" | "circ"),
            "circ" => start == "circ",
            "tors" => start == "tors",
            _ => false,
        }
    }

    fn is_weapon(&self, row: &ItemVisualRow) -> bool {
        self.is_type(&row.item_type, "weap")
            || (!row.item_type2.is_empty() && self.is_type(&row.item_type2, "weap"))
            || (self.type_parents.is_empty() && row.table == ItemTableKind::Weapons)
    }

    fn is_shield(&self, row: &ItemVisualRow) -> bool {
        self.is_type(&row.item_type, "shld")
            || (!row.item_type2.is_empty() && self.is_type(&row.item_type2, "shld"))
            || row.component == Some(Component::Sh)
    }

    fn is_circlet(&self, row: &ItemVisualRow) -> bool {
        self.is_type(&row.item_type, "circ")
            || (!row.item_type2.is_empty() && self.is_type(&row.item_type2, "circ"))
    }

    fn is_helm(&self, row: &ItemVisualRow) -> bool {
        self.is_type(&row.item_type, "helm")
            || (!row.item_type2.is_empty() && self.is_type(&row.item_type2, "helm"))
            || row.component == Some(Component::Hd)
    }

    /// Resolves a classic hero's exact COF weapon class and per-component `(code, Option<LayerPalShift>)`
    /// overrides from live equipped items.
    pub fn resolve_hero(
        &self,
        class: ClassicHeroClass,
        equipped: &[EquippedItem],
        colors: &LegacyColorTable,
        pl2: Option<&Pl2>,
        unit_tint: Option<&UnitVisualTint>,
    ) -> ResolvedEquipment {
        let mut comp_map: [Option<ResolvedComponent>; Component::COUNT] =
            std::array::from_fn(|_| None);

        // Initialize the 6 classic body-armor slots to `"lit"` (unarmored base appearance).
        const ARMOR_SLOTS: [Component; 6] = [
            Component::Ra,
            Component::La,
            Component::Tr,
            Component::Lg,
            Component::S1,
            Component::S2,
        ];
        for comp in ARMOR_SLOTS {
            comp_map[comp as usize] = Some(ResolvedComponent {
                component: comp,
                code: "lit".to_owned(),
                palshift: unit_tint.and_then(|t| t.palshift.clone()),
                ethereal: false,
            });
        }
        // Default bare head layer (`lit`).
        comp_map[Component::Hd as usize] = Some(ResolvedComponent {
            component: Component::Hd,
            code: "lit".to_owned(),
            palshift: unit_tint.and_then(|t| t.palshift.clone()),
            ethereal: false,
        });

        let unit_state_shift = unit_tint.and_then(|t| t.palshift.as_ref());
        let weapon_state_color = unit_tint.and_then(|t| t.weapon_color_index);

        let resolve_item_shift = |row: &ItemVisualRow, eq: &EquippedItem, is_weap: bool| {
            let item_color_idx = if is_weap {
                weapon_state_color.or_else(|| {
                    eq.color_code
                        .as_deref()
                        .and_then(|c| colors.color_index(c))
                })
            } else {
                eq.color_code
                    .as_deref()
                    .and_then(|c| colors.color_index(c))
            };
            let item_ps = item_color_idx
                .and_then(|idx| colors.item_palshift_or_pl2(pl2, row.transform, idx));
            LegacyColorTable::compose_layer_palshifts(item_ps.as_ref(), unit_state_shift)
        };

        // Determine if both hands carry weapons (dual-wielding for Barbarian / Assassin).
        let is_weapon_in_slot = |slot: EquipSlot| -> bool {
            equipped.iter().any(|eq| {
                eq.slot == slot
                    && self
                        .item(&eq.code)
                        .is_some_and(|row| self.is_weapon(row))
            })
        };
        let dual_wield =
            is_weapon_in_slot(EquipSlot::RightArm) && is_weapon_in_slot(EquipSlot::LeftArm);

        let mut rh_weapon: Option<&ItemVisualRow> = None;
        let mut lh_weapon: Option<&ItemVisualRow> = None;
        let mut has_shield = false;

        for eq in equipped {
            let Some(row) = self.item(&eq.code) else {
                continue;
            };
            match eq.slot {
                EquipSlot::Torso => {
                    let ps = resolve_item_shift(row, eq, false);
                    for (tier_idx, comp) in ARMOR_SLOTS.into_iter().enumerate() {
                        comp_map[comp as usize] = Some(ResolvedComponent {
                            component: comp,
                            code: armor_tier_code(row.armor_tiers[tier_idx]).to_owned(),
                            palshift: ps.clone(),
                            ethereal: eq.ethereal,
                        });
                    }
                }
                EquipSlot::Head => {
                    if self.is_circlet(row) || !self.is_helm(row) {
                        continue;
                    }
                    let ps = resolve_item_shift(row, eq, false);
                    comp_map[Component::Hd as usize] = Some(ResolvedComponent {
                        component: Component::Hd,
                        code: row.alternate_gfx.clone(),
                        palshift: ps,
                        ethereal: eq.ethereal,
                    });
                }
                EquipSlot::RightArm | EquipSlot::LeftArm => {
                    if self.is_shield(row) {
                        has_shield = true;
                        let ps = resolve_item_shift(row, eq, false);
                        comp_map[Component::Sh as usize] = Some(ResolvedComponent {
                            component: Component::Sh,
                            code: row.alternate_gfx.clone(),
                            palshift: ps,
                            ethereal: eq.ethereal,
                        });
                    } else if self.is_weapon(row) {
                        let ps = resolve_item_shift(row, eq, true);
                        // Classic `INVENTORY_GetCompositItem`:
                        // - Weapons with explicit `component == 6` (bows) mount in `Lh` unless 1hs/1ht/ht1.
                        // - A lone 1H weapon in `LeftArm` (with shield or empty `RightArm`) mounts in `Rh`.
                        // - Dual-wielding places `RightArm` in `Rh` and `LeftArm` in `Lh`.
                        let own_lh = row.component == Some(Component::Lh)
                            && !matches!(row.wclass.as_str(), "1hs" | "1ht" | "ht1");
                        let target_comp = if own_lh || (eq.slot == EquipSlot::LeftArm && dual_wield)
                        {
                            Component::Lh
                        } else {
                            Component::Rh
                        };

                        if target_comp == Component::Rh {
                            rh_weapon = Some(row);
                        } else {
                            lh_weapon = Some(row);
                        }

                        comp_map[target_comp as usize] = Some(ResolvedComponent {
                            component: target_comp,
                            code: row.alternate_gfx.clone(),
                            palshift: ps.clone(),
                            ethereal: eq.ethereal,
                        });

                        // Classic crossbows repeat their right-hand graphic in left hand.
                        if row.wclass == "xbw" || row.two_handed_wclass == "xbw" {
                            comp_map[Component::Lh as usize] = Some(ResolvedComponent {
                                component: Component::Lh,
                                code: row.alternate_gfx.clone(),
                                palshift: ps,
                                ethereal: eq.ethereal,
                            });
                        }
                    }
                }
            }
        }

        // Compute exact classic COF weapon class (`COMPOSIT_GetWeaponClassCode`).
        let weapon_class = resolve_classic_weapon_class(class, rh_weapon, lh_weapon, has_shield);

        let components = comp_map.into_iter().flatten().collect();
        ResolvedEquipment {
            weapon_class,
            components,
        }
    }

    /// Resolves a complete [`ResolvedActorPlan`] for a classic playable hero class (`chars/<token>`).
    pub fn resolve_hero_plan(
        &self,
        class: ClassicHeroClass,
        equipped: &[EquippedItem],
        colors: &LegacyColorTable,
        pl2: Option<&Pl2>,
        unit_tint: Option<&UnitVisualTint>,
    ) -> ResolvedActorPlan {
        let equip = self.resolve_hero(class, equipped, colors, pl2, unit_tint);
        let any_ethereal_body = equipped
            .iter()
            .any(|e| e.slot == EquipSlot::Torso && e.ethereal);
        let blend_override = unit_tint
            .and_then(|t| t.blend_override)
            .or_else(|| any_ethereal_body.then_some(LegacyBlendMode::Alpha50));

        ResolvedActorPlan {
            category: "chars",
            token: class.token().to_owned(),
            weapon_class: equip.weapon_class,
            components: equip.components,
            default_palshift: unit_tint.and_then(|t| t.palshift.clone()),
            blend_override,
            cast_shadow: true,
            has_death_mode: true,
            has_dead_mode: true,
        }
    }

    /// Resolves a classic hireling (`Act1Rogue`, `Act2DesertGuard`, `Act3IronWolf`, `Act5Barbarian`)
    /// combining its `monstats.txt`/`monstats2.txt` component choices with equipped item tiers and tints.
    pub fn resolve_hireling(
        &self,
        kind: HirelingKind,
        equipped: &[EquippedItem],
        colors: &LegacyColorTable,
        pl2: Option<&Pl2>,
        unit_tint: Option<&UnitVisualTint>,
    ) -> ResolvedActorPlan {
        let entry = self.monster_by_id(kind.monstats_id());
        let token = entry
            .map(|e| e.token.clone())
            .unwrap_or_else(|| kind.fallback_token().to_owned());

        // Act 5 Barbarian switches between `1hs` and `2hs` based on the equipped sword.
        let mut weapon_class = entry
            .map(|e| e.base_w.clone())
            .filter(|w| !w.is_empty())
            .unwrap_or_else(|| kind.fallback_weapon_class().to_owned());

        if matches!(kind, HirelingKind::Act5Barbarian1H | HirelingKind::Act5Barbarian2H) {
            if let Some(weap) = equipped
                .iter()
                .filter(|e| matches!(e.slot, EquipSlot::RightArm | EquipSlot::LeftArm))
                .find_map(|e| self.item(&e.code).filter(|r| self.is_weapon(r)))
            {
                let has_shield = equipped
                    .iter()
                    .filter(|e| matches!(e.slot, EquipSlot::RightArm | EquipSlot::LeftArm))
                    .any(|e| self.item(&e.code).is_some_and(|r| self.is_shield(r)));
                if !has_shield && (weap.two_handed || weap.one_or_two_handed) {
                    weapon_class = "2hs".to_owned();
                } else {
                    weapon_class = "1hs".to_owned();
                }
            }
        }

        let unit_state_shift = unit_tint.and_then(|t| t.palshift.as_ref());
        let weapon_state_color = unit_tint.and_then(|t| t.weapon_color_index);

        let mut comp_map: [Option<ResolvedComponent>; Component::COUNT] =
            std::array::from_fn(|_| None);

        // Seed default components from `monstats2.txt` so every hireling layer resolves a valid DCC.
        if let Some(e) = entry {
            for (comp, code) in e.resolve_components(None) {
                comp_map[comp as usize] = Some(ResolvedComponent {
                    component: comp,
                    code,
                    palshift: unit_state_shift.cloned(),
                    ethereal: false,
                });
            }
        } else {
            comp_map[Component::Tr as usize] = Some(ResolvedComponent {
                component: Component::Tr,
                code: "lit".to_owned(),
                palshift: unit_state_shift.cloned(),
                ethereal: false,
            });
        }

        let pick_allowed_code = |comp: Component, preferred: &str| -> String {
            if let Some(e) = entry {
                let allowed = &e.component_codes[comp as usize];
                if !allowed.is_empty() {
                    if let Some(found) = allowed
                        .iter()
                        .find(|c| c.eq_ignore_ascii_case(preferred))
                    {
                        return found.to_ascii_lowercase();
                    }
                    // Keep the hireling's valid monstats2 default code when the item code has no monster DCC.
                    return allowed[0].to_ascii_lowercase();
                }
            }
            preferred.to_ascii_lowercase()
        };

        const ARMOR_SLOTS: [Component; 6] = [
            Component::Ra,
            Component::La,
            Component::Tr,
            Component::Lg,
            Component::S1,
            Component::S2,
        ];

        for eq in equipped {
            let Some(row) = self.item(&eq.code) else {
                continue;
            };
            let item_color_idx = if self.is_weapon(row) {
                weapon_state_color.or_else(|| {
                    eq.color_code
                        .as_deref()
                        .and_then(|c| colors.color_index(c))
                })
            } else {
                eq.color_code
                    .as_deref()
                    .and_then(|c| colors.color_index(c))
            };
            let item_ps = item_color_idx
                .and_then(|idx| colors.item_palshift_or_pl2(pl2, row.transform, idx));
            let combined_ps =
                LegacyColorTable::compose_layer_palshifts(item_ps.as_ref(), unit_state_shift);

            match eq.slot {
                EquipSlot::Torso => {
                    for (tier_idx, comp) in ARMOR_SLOTS.into_iter().enumerate() {
                        if comp_map[comp as usize].is_some()
                            || entry.is_some_and(|e| e.has_component[comp as usize])
                        {
                            let preferred = armor_tier_code(row.armor_tiers[tier_idx]);
                            let code = pick_allowed_code(comp, preferred);
                            comp_map[comp as usize] = Some(ResolvedComponent {
                                component: comp,
                                code,
                                palshift: combined_ps.clone(),
                                ethereal: eq.ethereal,
                            });
                        }
                    }
                }
                EquipSlot::Head => {
                    if self.is_helm(row) && !self.is_circlet(row) {
                        if comp_map[Component::Hd as usize].is_some()
                            || entry.is_some_and(|e| e.has_component[Component::Hd as usize])
                        {
                            let code = pick_allowed_code(Component::Hd, &row.alternate_gfx);
                            comp_map[Component::Hd as usize] = Some(ResolvedComponent {
                                component: Component::Hd,
                                code,
                                palshift: combined_ps,
                                ethereal: eq.ethereal,
                            });
                        }
                    }
                }
                EquipSlot::RightArm | EquipSlot::LeftArm => {
                    if self.is_shield(row) {
                        if comp_map[Component::Sh as usize].is_some()
                            || entry.is_some_and(|e| e.has_component[Component::Sh as usize])
                        {
                            let code = pick_allowed_code(Component::Sh, &row.alternate_gfx);
                            comp_map[Component::Sh as usize] = Some(ResolvedComponent {
                                component: Component::Sh,
                                code,
                                palshift: combined_ps,
                                ethereal: eq.ethereal,
                            });
                        }
                    } else if self.is_weapon(row) {
                        let target = if kind == HirelingKind::Act1Rogue
                            && entry.is_some_and(|e| e.has_component[Component::Lh as usize])
                        {
                            Component::Lh
                        } else {
                            Component::Rh
                        };
                        let code = pick_allowed_code(target, &row.alternate_gfx);
                        comp_map[target as usize] = Some(ResolvedComponent {
                            component: target,
                            code,
                            palshift: combined_ps,
                            ethereal: eq.ethereal,
                        });
                    }
                }
            }
        }

        ResolvedActorPlan {
            category: "monsters",
            token,
            weapon_class,
            components: comp_map.into_iter().flatten().collect(),
            default_palshift: unit_state_shift.cloned(),
            blend_override: unit_tint.and_then(|t| t.blend_override),
            cast_shadow: entry.map_or(true, MonsterVisualEntry::casts_shadow),
            has_death_mode: entry.map_or(true, |e| e.has_death_mode),
            has_dead_mode: entry.map_or(false, |e| e.has_dead_mode),
        }
    }

    /// Resolves a classic summon (Skeleton, Golems, Wolves, Grizzly, Valkyrie, Shadow Warrior/Master).
    pub fn resolve_summon(
        &self,
        kind: SummonKind,
        component_choices: Option<&[u8; Component::COUNT]>,
        colors: &LegacyColorTable,
        pl2: Option<&Pl2>,
        unit_tint: Option<&UnitVisualTint>,
    ) -> ResolvedActorPlan {
        let entry = self.monster_by_id(kind.monstats_id());
        let token = entry
            .map(|e| e.token.clone())
            .unwrap_or_else(|| kind.fallback_token().to_owned());
        let category = if ClassicHeroClass::from_name(&token).is_some() {
            "chars"
        } else {
            "monsters"
        };

        let weapon_class = entry
            .map(|e| e.base_w.clone())
            .filter(|w| !w.is_empty())
            .unwrap_or_else(|| {
                if matches!(kind, SummonKind::ShadowWarrior | SummonKind::ShadowMaster) {
                    "ht2".to_owned()
                } else {
                    "hth".to_owned()
                }
            });

        // Shadow Warrior / Shadow Master render with Fade shift (73) + 50% translucency by default.
        let native_shadow_tint = if kind.is_translucent() {
            pl2.map(|p| UnitVisualTint::from_state(p, UnitVisualState::Fade))
        } else {
            None
        };
        let effective_shift = LegacyColorTable::compose_layer_palshifts(
            native_shadow_tint
                .as_ref()
                .and_then(|t| t.palshift.as_ref()),
            unit_tint.and_then(|t| t.palshift.as_ref()),
        );
        let blend_override = unit_tint
            .and_then(|t| t.blend_override)
            .or_else(|| kind.is_translucent().then_some(LegacyBlendMode::Alpha50));

        let components: Vec<ResolvedComponent> = if let Some(e) = entry {
            e.resolve_components(component_choices)
                .into_iter()
                .map(|(component, code)| ResolvedComponent {
                    component,
                    code,
                    palshift: effective_shift.clone(),
                    ethereal: kind.is_translucent(),
                })
                .collect()
        } else {
            let _ = colors;
            vec![ResolvedComponent {
                component: Component::Tr,
                code: "lit".to_owned(),
                palshift: effective_shift.clone(),
                ethereal: kind.is_translucent(),
            }]
        };

        ResolvedActorPlan {
            category,
            token,
            weapon_class,
            components,
            default_palshift: effective_shift,
            blend_override,
            cast_shadow: entry.map_or(true, MonsterVisualEntry::casts_shadow),
            has_death_mode: entry.map_or(true, |e| e.has_death_mode),
            has_dead_mode: entry.map_or(false, |e| e.has_dead_mode),
        }
    }

    /// Resolves any monster or multi-part boss from `monstats.txt` / `monstats2.txt` with rank,
    /// difficulty, SuperUnique override, component choices, `Shadow=1`, corpse modes, and state tints.
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_monster(
        &self,
        id: &str,
        rank: MonsterRank,
        difficulty: u8,
        superunique_key: Option<&str>,
        unit_id: u32,
        name_seed: u16,
        ghostly_champion: bool,
        component_choices: Option<&[u8; Component::COUNT]>,
        palshift_dat: Option<&Arc<PalShift>>,
        colors: &LegacyColorTable,
        pl2: &Pl2,
        states: &[UnitVisualState],
    ) -> Option<ResolvedActorPlan> {
        let entry = self.monster_by_id(id)?;
        let su_utrans = superunique_key.and_then(|k| self.superunique_utrans(k));

        let req = MonsterTintRequest {
            rank,
            trans_lvl: entry.trans_lvl,
            no_unique_shift: entry.no_unique_shift,
            difficulty,
            class_utrans: entry.utrans,
            superunique_utrans: su_utrans,
            unit_id,
            name_seed,
            ghostly_champion,
        };
        let tint = UnitVisualTint::for_monster(&req, palshift_dat, colors, pl2, states);
        let components = entry
            .resolve_components(component_choices)
            .into_iter()
            .map(|(component, code)| ResolvedComponent {
                component,
                code,
                palshift: None,
                ethereal: tint.translucent,
            })
            .collect();

        let category = if ClassicHeroClass::from_name(&entry.token).is_some() {
            "chars"
        } else {
            "monsters"
        };

        Some(ResolvedActorPlan {
            category,
            token: entry.token.clone(),
            weapon_class: if entry.base_w.is_empty() {
                "hth".to_owned()
            } else {
                entry.base_w.clone()
            },
            components,
            default_palshift: tint.palshift,
            blend_override: tint.blend_override,
            cast_shadow: entry.casts_shadow(),
            has_death_mode: entry.has_death_mode,
            has_dead_mode: entry.has_dead_mode,
        })
    }
}

/// Classic `COMPOSIT_GetWeaponClassCode` weapon-class resolver across all 7 classic hero classes.
fn resolve_classic_weapon_class(
    class: ClassicHeroClass,
    rh: Option<&ItemVisualRow>,
    lh: Option<&ItemVisualRow>,
    has_shield: bool,
) -> String {
    if let (Some(r), Some(l)) = (rh, lh) {
        match class {
            ClassicHeroClass::Barbarian => {
                let dual = match (r.wclass.as_str(), l.wclass.as_str()) {
                    ("1hs", "1hs") => Some("1ss"),
                    ("1hs", "1ht") => Some("1js"),
                    ("1ht", "1ht") => Some("1jt"),
                    ("1ht", "1hs") => Some("1st"),
                    _ => None,
                };
                if let Some(wc) = dual {
                    return wc.to_owned();
                }
            }
            ClassicHeroClass::Assassin => {
                return "ht2".to_owned();
            }
            _ => {}
        }
    }

    let Some(primary) = rh.or(lh) else {
        return class.base_weapon_class().to_owned();
    };

    let occupied_hands = usize::from(rh.is_some())
        + usize::from(lh.is_some())
        + usize::from(has_shield);
    let barb_one_or_two = class == ClassicHeroClass::Barbarian && primary.one_or_two_handed;
    let use_two_handed = if occupied_hands <= 1 {
        primary.two_handed || barb_one_or_two
    } else {
        primary.two_handed && !barb_one_or_two
    };

    let chosen = if use_two_handed && !primary.two_handed_wclass.is_empty() {
        primary.two_handed_wclass.as_str()
    } else if !primary.wclass.is_empty() {
        primary.wclass.as_str()
    } else if !primary.two_handed_wclass.is_empty() {
        primary.two_handed_wclass.as_str()
    } else {
        class.base_weapon_class()
    };

    chosen.to_ascii_lowercase()
}

fn split_headers(header_line: &str) -> Vec<String> {
    header_line
        .trim_end_matches('\r')
        .split('\t')
        .map(|h| h.trim().to_ascii_lowercase())
        .collect()
}

fn find_col(headers: &[String], candidates: &[&str]) -> Option<usize> {
    for &name in candidates {
        if let Some(idx) = headers.iter().position(|h| h == name) {
            return Some(idx);
        }
    }
    None
}

fn cell<'a>(cols: &[&'a str], idx: Option<usize>) -> &'a str {
    idx.and_then(|i| cols.get(i))
        .map_or("", |s| s.trim())
}

fn parse_colors_txt(bytes: &[u8]) -> Result<Vec<ColorEntry>> {
    let text = String::from_utf8_lossy(bytes);
    let mut lines = text.lines();
    let Some(header_line) = lines.next() else {
        return Err(LegacyError::InvalidHeader {
            format: "colors.txt",
            detail: "empty table".into(),
        });
    };
    let headers = split_headers(header_line);
    let code_col = find_col(&headers, &["code"]).ok_or_else(|| LegacyError::InvalidHeader {
        format: "colors.txt",
        detail: "missing Code column".into(),
    })?;
    let name_col = find_col(&headers, &["transform", "name"]);

    let mut entries = Vec::new();
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let code = cell(&cols, Some(code_col)).to_ascii_lowercase();
        if code.is_empty() {
            continue;
        }
        let name = cell(&cols, name_col).to_owned();
        let index = entries.len() as u8;
        entries.push(ColorEntry { name, code, index });
    }
    if entries.is_empty() {
        return Err(LegacyError::CorruptPayload {
            format: "colors.txt",
            detail: "no color entries parsed".into(),
        });
    }
    Ok(entries)
}

fn parse_item_table(kind: ItemTableKind, bytes: &[u8]) -> Result<Vec<ItemVisualRow>> {
    let format = match kind {
        ItemTableKind::Weapons => "weapons.txt",
        ItemTableKind::Armor => "armor.txt",
        ItemTableKind::Misc => "misc.txt",
    };
    let text = String::from_utf8_lossy(bytes);
    let mut lines = text.lines();
    let Some(header_line) = lines.next() else {
        return Err(LegacyError::InvalidHeader {
            format,
            detail: "empty table".into(),
        });
    };
    let headers = split_headers(header_line);
    let code_col = find_col(&headers, &["code"]).ok_or_else(|| LegacyError::InvalidHeader {
        format,
        detail: "missing code column".into(),
    })?;
    let alt_col = find_col(&headers, &["alternategfx"]);
    let type_col = find_col(&headers, &["type"]);
    let type2_col = find_col(&headers, &["type2"]);
    let wclass_col = find_col(&headers, &["wclass"]);
    let wclass2_col = find_col(&headers, &["2handedwclass"]);
    let two_handed_col = find_col(&headers, &["2handed"]);
    let one_or_two_col = find_col(&headers, &["1or2handed"]);
    let comp_col = find_col(&headers, &["component"]);
    let trans_col = find_col(&headers, &["transform"]);
    let inv_trans_col = find_col(&headers, &["invtrans"]);
    let armor_cols: [Option<usize>; 6] = [
        find_col(&headers, &["rarm"]),
        find_col(&headers, &["larm"]),
        find_col(&headers, &["torso"]),
        find_col(&headers, &["legs"]),
        find_col(&headers, &["rspad"]),
        find_col(&headers, &["lspad"]),
    ];

    let mut rows = Vec::new();
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let code = cell(&cols, Some(code_col)).to_ascii_lowercase();
        if code.is_empty() || code == "expansion" {
            continue;
        }
        let alt = cell(&cols, alt_col).to_ascii_lowercase();
        let alternate_gfx = if alt.is_empty() { code.clone() } else { alt };
        let component = cell(&cols, comp_col)
            .parse::<u8>()
            .ok()
            .and_then(Component::from_u8);
        let armor_tiers = armor_cols.map(|c| cell(&cols, c).parse::<u8>().unwrap_or(0));

        rows.push(ItemVisualRow {
            table: kind,
            code,
            alternate_gfx,
            item_type: cell(&cols, type_col).to_ascii_lowercase(),
            item_type2: cell(&cols, type2_col).to_ascii_lowercase(),
            wclass: cell(&cols, wclass_col).to_ascii_lowercase(),
            two_handed_wclass: cell(&cols, wclass2_col).to_ascii_lowercase(),
            two_handed: cell(&cols, two_handed_col) == "1",
            one_or_two_handed: cell(&cols, one_or_two_col) == "1",
            component,
            armor_tiers,
            transform: cell(&cols, trans_col).parse::<u8>().unwrap_or(0),
            inv_trans: cell(&cols, inv_trans_col).parse::<u8>().unwrap_or(0),
        });
    }
    Ok(rows)
}

fn parse_itemtypes_txt(bytes: &[u8]) -> Result<HashMap<String, [String; 2]>> {
    let text = String::from_utf8_lossy(bytes);
    let mut lines = text.lines();
    let Some(header_line) = lines.next() else {
        return Ok(HashMap::new());
    };
    let headers = split_headers(header_line);
    let Some(code_col) = find_col(&headers, &["code"]) else {
        return Ok(HashMap::new());
    };
    let e1_col = find_col(&headers, &["equiv1"]);
    let e2_col = find_col(&headers, &["equiv2"]);

    let mut out = HashMap::new();
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let code = cell(&cols, Some(code_col)).to_ascii_lowercase();
        if code.is_empty() {
            continue;
        }
        out.insert(
            code,
            [
                cell(&cols, e1_col).to_ascii_lowercase(),
                cell(&cols, e2_col).to_ascii_lowercase(),
            ],
        );
    }
    Ok(out)
}

struct MonStats2Row {
    base_w: String,
    shadow: bool,
    no_unique_shift: bool,
    utrans: [u8; 3],
    has_death_mode: bool,
    has_dead_mode: bool,
    has_component: [bool; Component::COUNT],
    component_codes: [Vec<String>; Component::COUNT],
}

fn parse_monstats2_component_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let unquoted = trimmed
        .strip_prefix('"')
        .map_or(trimmed, |rest| rest.split('"').next().unwrap_or(rest));
    let mut out = Vec::new();
    for part in unquoted.split(',') {
        let tok = part.trim().to_ascii_lowercase();
        if tok.is_empty() || tok.len() > 4 || out.len() >= 12 {
            break;
        }
        out.push(tok);
    }
    out
}

fn parse_monster_tables(
    monstats_bytes: &[u8],
    monstats2_bytes: &[u8],
) -> Result<(HashMap<String, MonsterVisualEntry>, HashMap<u32, String>)> {
    // First index `monstats2.txt` by lowercase `Id`.
    let ms2_text = String::from_utf8_lossy(monstats2_bytes);
    let mut ms2_lines = ms2_text.lines();
    let Some(ms2_header_line) = ms2_lines.next() else {
        return Err(LegacyError::InvalidHeader {
            format: "monstats2.txt",
            detail: "empty table".into(),
        });
    };
    let ms2_headers = split_headers(ms2_header_line);
    let ms2_id_col = find_col(&ms2_headers, &["id"]).ok_or_else(|| LegacyError::InvalidHeader {
        format: "monstats2.txt",
        detail: "missing Id column".into(),
    })?;
    let base_w_col = find_col(&ms2_headers, &["basew"]);
    let shadow_col = find_col(&ms2_headers, &["shadow"]);
    let no_unique_col = find_col(&ms2_headers, &["nouniqueshift"]);
    let utrans_cols = [
        find_col(&ms2_headers, &["utrans"]),
        find_col(&ms2_headers, &["utrans(n)"]),
        find_col(&ms2_headers, &["utrans(h)"]),
    ];
    let mdt_col = find_col(&ms2_headers, &["mdt"]);
    let mdd_col = find_col(&ms2_headers, &["mdd"]);
    let comp_flag_cols: [Option<usize>; Component::COUNT] = std::array::from_fn(|i| {
        let name = MONSTATS2_COMPONENT_FLAG_COLS[i].to_ascii_lowercase();
        find_col(&ms2_headers, &[name.as_str()])
    });
    let comp_val_cols: [Option<usize>; Component::COUNT] = std::array::from_fn(|i| {
        let name = MONSTATS2_COMPONENT_VAL_COLS[i].to_ascii_lowercase();
        find_col(&ms2_headers, &[name.as_str()])
    });

    let mut ms2_map: HashMap<String, MonStats2Row> = HashMap::new();
    for line in ms2_lines {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let id = cell(&cols, Some(ms2_id_col)).to_ascii_lowercase();
        if id.is_empty() || id == "expansion" {
            continue;
        }
        let has_component = comp_flag_cols.map(|c| cell(&cols, c) == "1");
        let component_codes =
            comp_val_cols.map(|c| parse_monstats2_component_list(cell(&cols, c)));
        ms2_map.insert(
            id,
            MonStats2Row {
                base_w: cell(&cols, base_w_col).to_ascii_lowercase(),
                shadow: cell(&cols, shadow_col) == "1",
                no_unique_shift: cell(&cols, no_unique_col) == "1",
                utrans: utrans_cols.map(|c| cell(&cols, c).parse::<u8>().unwrap_or(0)),
                has_death_mode: cell(&cols, mdt_col) == "1",
                has_dead_mode: cell(&cols, mdd_col) == "1",
                has_component,
                component_codes,
            },
        );
    }

    // Now join `monstats.txt` rows onto `monstats2.txt`.
    let ms_text = String::from_utf8_lossy(monstats_bytes);
    let mut ms_lines = ms_text.lines();
    let Some(ms_header_line) = ms_lines.next() else {
        return Err(LegacyError::InvalidHeader {
            format: "monstats.txt",
            detail: "empty table".into(),
        });
    };
    let ms_headers = split_headers(ms_header_line);
    let ms_id_col = find_col(&ms_headers, &["id"]).ok_or_else(|| LegacyError::InvalidHeader {
        format: "monstats.txt",
        detail: "missing Id column".into(),
    })?;
    let hcidx_col = find_col(&ms_headers, &["*hcidx", "hcidx"]);
    let base_id_col = find_col(&ms_headers, &["baseid"]);
    let ex_col = find_col(&ms_headers, &["monstatsex"]);
    let code_col = find_col(&ms_headers, &["code"]);
    let trans_lvl_col = find_col(&ms_headers, &["translvl"]);

    let mut by_id = HashMap::new();
    let mut by_class = HashMap::new();

    for line in ms_lines {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let id = cell(&cols, Some(ms_id_col)).to_ascii_lowercase();
        if id.is_empty() || id == "expansion" {
            continue;
        }
        let Ok(class_id) = cell(&cols, hcidx_col).parse::<u32>() else {
            continue;
        };
        let base_id = cell(&cols, base_id_col).to_ascii_lowercase();
        let ex_raw = cell(&cols, ex_col).to_ascii_lowercase();
        let monstats_ex = if ex_raw.is_empty() {
            id.clone()
        } else {
            ex_raw
        };
        let token = cell(&cols, code_col).to_ascii_lowercase();
        let trans_lvl = cell(&cols, trans_lvl_col).parse::<u8>().unwrap_or(0);

        let ms2 = ms2_map.get(&monstats_ex).or_else(|| ms2_map.get(&id));
        let entry = MonsterVisualEntry {
            id: id.clone(),
            class_id,
            base_id,
            monstats_ex,
            token,
            trans_lvl,
            base_w: ms2.map_or_else(|| "hth".to_owned(), |m| m.base_w.clone()),
            shadow: ms2.is_some_and(|m| m.shadow),
            no_unique_shift: ms2.is_some_and(|m| m.no_unique_shift),
            utrans: ms2.map_or([0; 3], |m| m.utrans),
            has_death_mode: ms2.is_some_and(|m| m.has_death_mode),
            has_dead_mode: ms2.is_some_and(|m| m.has_dead_mode),
            has_component: ms2.map_or([false; Component::COUNT], |m| m.has_component),
            component_codes: ms2.map_or_else(
                || std::array::from_fn(|_| Vec::new()),
                |m| m.component_codes.clone(),
            ),
        };
        by_class.insert(class_id, id.clone());
        by_id.insert(id, entry);
    }

    Ok((by_id, by_class))
}

fn parse_superuniques_utrans(bytes: &[u8]) -> Result<HashMap<String, [u8; 3]>> {
    let text = String::from_utf8_lossy(bytes);
    let mut lines = text.lines();
    let Some(header_line) = lines.next() else {
        return Ok(HashMap::new());
    };
    let headers = split_headers(header_line);
    let name_col = find_col(&headers, &["superunique"]);
    let id_col = find_col(&headers, &["hcidx", "*hcidx"]);
    let utrans_cols = [
        find_col(&headers, &["utrans"]),
        find_col(&headers, &["utrans(n)"]),
        find_col(&headers, &["utrans(h)"]),
    ];

    let mut out = HashMap::new();
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let name = cell(&cols, name_col).to_ascii_lowercase();
        if name.is_empty() || name == "expansion" {
            continue;
        }
        let utrans = utrans_cols.map(|c| cell(&cols, c).parse::<u8>().unwrap_or(0));
        out.insert(name, utrans);
        let id = cell(&cols, id_col);
        if !id.is_empty() && id.parse::<u32>().is_ok() {
            out.insert(id.to_owned(), utrans);
        }
    }
    Ok(out)
}
