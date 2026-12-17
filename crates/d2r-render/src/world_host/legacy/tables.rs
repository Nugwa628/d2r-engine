use std::collections::{HashMap, HashSet};

use d2r_assets::gamefiles::GameFiles;
use d2r_legacy::animdata::AnimData;
use d2r_legacy::cof::Component;
use d2r_legacy::dt1::{parse_lvlprest_table, parse_lvltypes_table, LvlPrestEntry};
use d2r_legacy::palette::ColorMapTable;
use d2r_legacy::renderer::LegacyBlendMode;

pub const OBJECT_MODE_CODES: [&str; 8] = ["nu", "op", "on", "s1", "s2", "s3", "s4", "s5"];

/// Maps classic `objects.txt` mode (`0..=7`) to its 2-character asset code.
pub fn object_mode_code(mode: u8) -> &'static str {
    OBJECT_MODE_CODES
        .get(usize::from(mode))
        .copied()
        .unwrap_or("nu")
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ClassicLevelInfo {
    pub level_type: u32,
    pub act: u8,
    pub is_indoor: bool,
    pub ambient_light: u8,
    pub ambient_tint: [f32; 3],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ClassicMonsterDef {
    pub code: String,
    pub base_w: String,
    pub equipment: Vec<(Component, String)>,
    pub trans_lvl: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ClassicObjectMode {
    pub frame_delta: Option<u32>,
    pub cycle_anim: bool,
    pub start: usize,
    pub order_flag: u8,
    pub lit: Option<f32>,
}

impl Default for ClassicObjectMode {
    fn default() -> Self {
        Self {
            frame_delta: None,
            cycle_anim: true,
            start: 0,
            order_flag: 0,
            lit: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ClassicObjectDef {
    pub token: String,
    pub light_diameter: f32,
    pub light_rgb: [f32; 3],
    pub additive: bool,
    pub draw_under: u8,
    pub x_offset: i32,
    pub y_offset: i32,
    pub modes: [ClassicObjectMode; 8],
}

impl ClassicObjectDef {
    pub fn mode_def(&self, mode: u8) -> ClassicObjectMode {
        self.modes
            .get(usize::from(mode))
            .copied()
            .unwrap_or_default()
    }

    pub fn light_diameter_for_mode(&self, mode: u8) -> f32 {
        let m = self.mode_def(mode);
        let any_mode_lit = self.modes.iter().any(|md| md.lit.is_some_and(|v| v > 0.0));
        if any_mode_lit {
            m.lit.unwrap_or(0.0)
        } else {
            m.lit.filter(|&v| v > 0.0).unwrap_or(self.light_diameter)
        }
    }

    pub fn draw_under_for_mode(&self, mode: u8) -> bool {
        self.draw_under >= 2
            || (self.draw_under == 1 && mode >= 2)
            || self.mode_def(mode).order_flag == 1
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ClassicMissileDef {
    pub cel_file: String,
    pub light_diameter: f32,
    pub light_rgb: [f32; 3],
    pub blend: LegacyBlendMode,
    pub full_bright: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ClassicOverlayDef {
    pub key: String,
    pub filename: String,
    pub blend: LegacyBlendMode,
    pub x_offset: i32,
    pub y_offset: i32,
    pub pre_draw: bool,
    pub init_radius: f32,
    pub fps: f32,
    pub light_rgb: [f32; 3],
    pub num_directions: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ClassicQualityItemDef {
    pub flippyfile: Option<String>,
    pub inv_transform: Option<u8>,
    pub chr_transform: Option<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ClassicItemDef {
    pub code: String,
    pub gfx: String,
    pub type_code: String,
    pub is_weapon: bool,
    pub one_or_two: bool,
    pub two_handed: bool,
    pub wclass: String,
    pub wclass2: String,
    pub component: Option<u8>,
    pub armor_comp: Option<[u8; 6]>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ClassicItemTypes {
    equiv: HashMap<String, [String; 2]>,
}

impl ClassicItemTypes {
    pub fn is(&self, ty: &str, target: &str) -> bool {
        let mut seen = HashSet::new();
        let mut stack = vec![ty];
        while let Some(cur) = stack.pop() {
            if cur.is_empty() || !seen.insert(cur) {
                continue;
            }
            if cur.eq_ignore_ascii_case(target) {
                return true;
            }
            if let Some([e1, e2]) = self.equiv.get(cur) {
                if !e1.is_empty() {
                    stack.push(e1.as_str());
                }
                if !e2.is_empty() {
                    stack.push(e2.as_str());
                }
            }
        }
        false
    }
}

#[derive(Default)]
pub(crate) struct ClassicTables {
    pub levels: HashMap<u16, ClassicLevelInfo>,
    pub levels_by_name: HashMap<String, u16>,
    pub lvltypes: HashMap<u32, [Option<String>; 32]>,
    pub lvlprest: HashMap<u32, LvlPrestEntry>,
    pub monsters: HashMap<u32, ClassicMonsterDef>,
    pub objects: HashMap<i32, ClassicObjectDef>,
    pub missiles: HashMap<u16, ClassicMissileDef>,
    pub skills_missile: HashMap<u16, u16>,
    pub overlays: HashMap<u32, ClassicOverlayDef>,
    pub item_flippies: HashMap<String, String>,
    pub items: HashMap<String, ClassicItemDef>,
    pub item_types: ClassicItemTypes,
    pub colors: HashMap<String, u8>,
    pub unique_items: HashMap<u32, ClassicQualityItemDef>,
    pub set_items: HashMap<u32, ClassicQualityItemDef>,
    pub animdata: AnimData,
    pub item_colormaps: Option<ColorMapTable>,
}

impl ClassicTables {
    pub fn load(gf: &GameFiles) -> Self {
        let (levels, levels_by_name) = gf
            .read("data/global/excel/levels.txt")
            .map(|b| parse_levels_table(&String::from_utf8_lossy(&b)))
            .unwrap_or_default();

        let lvltypes = gf
            .read("data/global/excel/lvltypes.txt")
            .map(|b| parse_lvltypes_table(&b))
            .unwrap_or_default();
        let lvlprest = gf
            .read("data/global/excel/lvlprest.txt")
            .map(|b| parse_lvlprest_table(&b))
            .unwrap_or_default();

        let monstats2 = gf
            .read("data/global/excel/monstats2.txt")
            .map(|b| parse_monstats2_table(&String::from_utf8_lossy(&b)))
            .unwrap_or_default();
        let monsters = gf
            .read("data/global/excel/monstats.txt")
            .map(|b| parse_monstats_table(&String::from_utf8_lossy(&b), &monstats2))
            .unwrap_or_default();

        let objects = gf
            .read("data/global/excel/objects.txt")
            .map(|b| parse_objects_table(&String::from_utf8_lossy(&b)))
            .unwrap_or_default();

        let (missiles, missile_by_name) = gf
            .read("data/global/excel/missiles.txt")
            .map(|b| parse_missiles_table(&String::from_utf8_lossy(&b)))
            .unwrap_or_default();

        let skills_missile = gf
            .read("data/global/excel/skills.txt")
            .map(|b| parse_skills_missile_table(&String::from_utf8_lossy(&b), &missile_by_name))
            .unwrap_or_default();

        let overlays = gf
            .read("data/global/excel/overlay.txt")
            .map(|b| parse_overlay_table(&String::from_utf8_lossy(&b)))
            .unwrap_or_default();

        let colors = gf
            .read("data/global/excel/colors.txt")
            .map(|b| parse_colors_table(&String::from_utf8_lossy(&b)))
            .unwrap_or_default();

        let unique_items = gf
            .read("data/global/excel/uniqueitems.txt")
            .map(|b| parse_quality_items_table(&String::from_utf8_lossy(&b), &colors))
            .unwrap_or_default();
        let set_items = gf
            .read("data/global/excel/setitems.txt")
            .map(|b| parse_quality_items_table(&String::from_utf8_lossy(&b), &colors))
            .unwrap_or_default();

        let item_types = gf
            .read("data/global/excel/itemtypes.txt")
            .map(|b| parse_itemtypes_table(&String::from_utf8_lossy(&b)))
            .unwrap_or_default();

        let mut item_flippies = HashMap::new();
        let mut items = HashMap::new();
        for (table_path, is_weapon) in [
            ("data/global/excel/weapons.txt", true),
            ("data/global/excel/armor.txt", false),
            ("data/global/excel/misc.txt", false),
        ] {
            if let Ok(bytes) = gf.read(table_path) {
                parse_base_items_table(
                    &String::from_utf8_lossy(&bytes),
                    is_weapon,
                    &mut item_flippies,
                    &mut items,
                );
            }
        }

        let animdata = AnimData::load(gf).unwrap_or_default();
        let item_colormaps = [
            "data/global/items/palette/grey2.dat",
            "data/global/items/palette/invgrey2.dat",
        ]
        .into_iter()
        .find_map(|path| gf.read(path).ok().and_then(|b| ColorMapTable::parse(&b).ok()));

        Self {
            levels,
            levels_by_name,
            lvltypes,
            lvlprest,
            monsters,
            objects,
            missiles,
            skills_missile,
            overlays,
            item_flippies,
            items,
            item_types,
            colors,
            unique_items,
            set_items,
            animdata,
            item_colormaps,
        }
    }

    pub fn color_index(&self, code: &str) -> Option<u8> {
        resolve_color_index(code, &self.colors)
    }

    pub fn resolve_classic_worn_equipment(
        &self,
        class_id: u8,
        worn: &[(u8, String)],
    ) -> (String, Vec<(Component, String)>) {
        let mut head: Option<&ClassicItemDef> = None;
        let mut torso: Option<&ClassicItemDef> = None;
        let mut rarm_main: Option<&ClassicItemDef> = None;
        let mut larm_main: Option<&ClassicItemDef> = None;
        let mut rarm_alt: Option<&ClassicItemDef> = None;
        let mut larm_alt: Option<&ClassicItemDef> = None;

        for (body_loc, code) in worn {
            let code_lc = code.trim().to_ascii_lowercase();
            let Some(item) = self.items.get(&code_lc) else {
                continue;
            };
            match *body_loc {
                1 => head = Some(item),
                3 => torso = Some(item),
                4 => rarm_main = Some(item),
                5 => larm_main = Some(item),
                11 => rarm_alt = Some(item),
                12 => larm_alt = Some(item),
                _ => {}
            }
        }

        let (rarm, larm) = if rarm_main.is_some() || larm_main.is_some() {
            (rarm_main, larm_main)
        } else {
            (rarm_alt, larm_alt)
        };

        let mut equipment: Vec<(Component, String)> = Vec::new();
        let mut set_comp = |comp: Component, val: String| {
            if let Some((_, existing)) = equipment.iter_mut().find(|(c, _)| *c == comp) {
                *existing = val;
            } else {
                equipment.push((comp, val));
            }
        };

        if let Some(arm) = torso {
            if let Some(parts) = arm.armor_comp {
                const ARMOR_SLOTS: [Component; 6] = [
                    Component::Ra,
                    Component::La,
                    Component::Tr,
                    Component::Lg,
                    Component::S1,
                    Component::S2,
                ];
                for (slot, tier) in ARMOR_SLOTS.into_iter().zip(parts) {
                    let tok = match tier {
                        1 => "med",
                        2 => "hvy",
                        _ => "lit",
                    };
                    set_comp(slot, tok.to_owned());
                }
            }
        }

        if let Some(h) = head {
            let is_circlet = self.item_types.is(&h.type_code, "circ")
                || h.type_code.eq_ignore_ascii_case("circ");
            if !is_circlet && !h.gfx.is_empty() {
                set_comp(Component::Hd, h.gfx.clone());
            }
        }

        let is_weapon = |it: &ClassicItemDef| {
            it.is_weapon || self.item_types.is(&it.type_code, "weap")
        };
        let is_shield = |it: &ClassicItemDef| {
            !is_weapon(it)
                && (self.item_types.is(&it.type_code, "shld")
                    || matches!(it.type_code.as_str(), "shie" | "ashd" | "head"))
        };

        let dual_wield = rarm.is_some_and(is_weapon) && larm.is_some_and(is_weapon);
        let mut rh_item: Option<&ClassicItemDef> = None;
        let mut lh_item: Option<&ClassicItemDef> = None;
        let mut sh_item: Option<&ClassicItemDef> = None;

        for (is_left_slot, item_opt) in [(false, rarm), (true, larm)] {
            let Some(item) = item_opt else {
                continue;
            };
            if is_weapon(item) {
                let own = item
                    .component
                    .filter(|c| matches!(c, 5 | 6))
                    .filter(|_| !matches!(item.wclass.as_str(), "1hs" | "1ht" | "ht1"));
                let target = match own {
                    Some(6) => Component::Lh,
                    Some(5) => Component::Rh,
                    None if is_left_slot && dual_wield => Component::Lh,
                    _ => Component::Rh,
                };
                if !item.gfx.is_empty() {
                    set_comp(target, item.gfx.clone());
                }
                if target == Component::Lh {
                    lh_item = Some(item);
                } else {
                    rh_item = Some(item);
                    if item.wclass == "xbw" && !item.gfx.is_empty() {
                        set_comp(Component::Lh, item.gfx.clone());
                    }
                }
            } else if is_shield(item) {
                sh_item = Some(item);
                if !item.gfx.is_empty() {
                    set_comp(Component::Sh, item.gfx.clone());
                }
            }
        }

        let barbarian = class_id == 4;
        let assassin = class_id == 6;
        let mut family: Option<&str> = None;
        if let (Some(r), Some(l)) = (rh_item, lh_item) {
            if is_weapon(r) && is_weapon(l) {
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

        let weapon_class = match (family, rh_item.or(lh_item)) {
            (Some(f), _) => f.to_owned(),
            (None, None) => "hth".to_owned(),
            (None, Some(primary)) => {
                let hands: Vec<&ClassicItemDef> =
                    [rh_item, lh_item, sh_item].into_iter().flatten().collect();
                let one_two = |r: &&ClassicItemDef| barbarian && r.one_or_two;
                let two = if hands.len() == 1 {
                    primary.two_handed || (barbarian && primary.one_or_two)
                } else {
                    !hands.iter().any(one_two) && hands.iter().any(|r| r.two_handed)
                };
                let picked = if two && !primary.wclass2.is_empty() {
                    primary.wclass2.as_str()
                } else {
                    primary.wclass.as_str()
                };
                if picked.is_empty() {
                    "hth".to_owned()
                } else {
                    picked.to_owned()
                }
            }
        };

        (weapon_class, equipment)
    }
}

pub(crate) fn light_tint_from_rgb(lr: f32, lg: f32, lb: f32) -> [f32; 3] {
    let max_c = lr.max(lg).max(lb).max(1.0);
    [
        0.85 + 0.35 * (lr / max_c),
        0.85 + 0.35 * (lg / max_c),
        0.85 + 0.35 * (lb / max_c),
    ]
}

pub(crate) fn overlay_blend_from_trans(trans: u8) -> LegacyBlendMode {
    match trans {
        0 => LegacyBlendMode::Alpha25,
        1 => LegacyBlendMode::Alpha50,
        2 | 6 => LegacyBlendMode::Alpha75,
        3 | 4 => LegacyBlendMode::Additive,
        5 | 8 => LegacyBlendMode::Opaque,
        _ => LegacyBlendMode::Opaque,
    }
}

pub(crate) fn parse_levels_table(
    text: &str,
) -> (HashMap<u16, ClassicLevelInfo>, HashMap<String, u16>) {
    let mut levels = HashMap::new();
    let mut levels_by_name = HashMap::new();
    let mut lines = text.lines();
    let Some(hdr) = lines.next() else {
        return (levels, levels_by_name);
    };
    let cols: Vec<&str> = hdr.split('\t').collect();
    let find = |name: &str| cols.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let id_c = find("Id");
    let name_c = find("LevelName");
    let ltype_c = find("LevelType");
    let act_c = find("Act");
    let drlg_c = find("DrlgType");
    let rain_c = find("Rain");
    let inside_c = find("IsInside");
    let intensity_c = find("Intensity");
    let red_c = find("Red");
    let green_c = find("Green");
    let blue_c = find("Blue");

    for line in lines {
        let row: Vec<&str> = line.split('\t').collect();
        let Some(id) = id_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u16>().ok())
        else {
            continue;
        };
        let level_type = ltype_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(1);
        let act = act_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok())
            .unwrap_or(0);
        let drlg_type = drlg_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok())
            .unwrap_or(1);
        let rain = rain_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok())
            .unwrap_or(0);
        let is_inside_col = inside_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok());
        let intensity = intensity_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok());

        let is_town = matches!(id, 1 | 40 | 75 | 103 | 109);
        let is_indoor = match is_inside_col {
            Some(v) => !is_town && v != 0,
            None => !is_town && (drlg_type == 1 || (rain == 0 && intensity.unwrap_or(0) < 120)),
        };

        let ambient_light = if is_town {
            27
        } else if let Some(intens) = intensity {
            if is_indoor {
                if intens == 0 {
                    12
                } else {
                    (((u32::from(intens) * 31) + 127) / 255).clamp(8, 31) as u8
                }
            } else if intens == 0 {
                28
            } else {
                (((u32::from(intens) * 31) + 127) / 255).clamp(18, 31) as u8
            }
        } else if is_indoor {
            12
        } else {
            28
        };

        let r = red_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok())
            .unwrap_or(0);
        let g = green_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok())
            .unwrap_or(0);
        let b = blue_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok())
            .unwrap_or(0);
        let ambient_tint = if is_indoor && (r > 0 || g > 0 || b > 0) {
            let max_c = f32::from(r.max(g).max(b));
            [
                0.75 + 0.25 * (f32::from(r) / max_c),
                0.75 + 0.25 * (f32::from(g) / max_c),
                0.75 + 0.25 * (f32::from(b) / max_c),
            ]
        } else {
            [1.0, 1.0, 1.0]
        };

        if let Some(name) = name_c.and_then(|c| row.get(c)).map(|s| s.trim()) {
            if !name.is_empty() {
                levels_by_name.insert(name.to_owned(), id);
            }
        }
        levels.insert(
            id,
            ClassicLevelInfo {
                level_type,
                act,
                is_indoor,
                ambient_light,
                ambient_tint,
            },
        );
    }

    (levels, levels_by_name)
}

pub(crate) fn parse_monstats2_table(
    text: &str,
) -> HashMap<String, (String, Vec<(Component, String)>)> {
    let mut monstats2 = HashMap::new();
    let mut lines = text.lines();
    let Some(hdr) = lines.next() else {
        return monstats2;
    };
    let cols: Vec<&str> = hdr.split('\t').collect();
    let find = |name: &str| cols.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let id_c = find("Id");
    let basew_c = find("BaseW");
    const COMP_COLS: [(Component, &str); 16] = [
        (Component::Hd, "HDv"),
        (Component::Tr, "TRv"),
        (Component::Lg, "LGv"),
        (Component::Ra, "Rav"),
        (Component::La, "Lav"),
        (Component::Rh, "RHv"),
        (Component::Lh, "LHv"),
        (Component::Sh, "SHv"),
        (Component::S1, "S1v"),
        (Component::S2, "S2v"),
        (Component::S3, "S3v"),
        (Component::S4, "S4v"),
        (Component::S5, "S5v"),
        (Component::S6, "S6v"),
        (Component::S7, "S7v"),
        (Component::S8, "S8v"),
    ];
    let comp_idx: Vec<(Component, Option<usize>)> =
        COMP_COLS.iter().map(|&(c, name)| (c, find(name))).collect();
    for line in lines {
        let row: Vec<&str> = line.split('\t').collect();
        let Some(id) = id_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
        else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        let base_w = basew_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty() && s != "0")
            .unwrap_or_else(|| "hth".into());
        let mut equip = Vec::new();
        for &(comp, col_opt) in &comp_idx {
            let Some(col) = col_opt else { continue };
            let raw = row.get(col).copied().unwrap_or("").trim();
            if raw.is_empty() || raw == "0" {
                continue;
            }
            let chosen = raw
                .split(',')
                .map(|s| s.trim().trim_matches('"').to_ascii_lowercase())
                .find(|s| !s.is_empty() && s != "nil" && s != "0");
            if let Some(code) = chosen {
                equip.push((comp, code));
            }
        }
        monstats2.insert(id, (base_w, equip));
    }
    monstats2
}

pub(crate) fn parse_monstats_table(
    text: &str,
    monstats2: &HashMap<String, (String, Vec<(Component, String)>)>,
) -> HashMap<u32, ClassicMonsterDef> {
    let mut monsters = HashMap::new();
    let mut lines = text.lines();
    let Some(hdr) = lines.next() else {
        return monsters;
    };
    let cols: Vec<&str> = hdr.split('\t').collect();
    let find = |name: &str| cols.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let idx_c = find("*hcIdx").or_else(|| find("hcIdx"));
    let code_c = find("Code");
    let ex_c = find("MonStatsEx");
    let trans_lvl_c = find("TransLvl");

    for line in lines {
        let row: Vec<&str> = line.split('\t').collect();
        let Some(hc_idx) = idx_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u32>().ok())
        else {
            continue;
        };
        let code = code_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        if code.is_empty() {
            continue;
        }
        let ex = ex_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let trans_lvl = trans_lvl_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok())
            .unwrap_or(0);
        let (base_w, equipment) = monstats2
            .get(&ex)
            .cloned()
            .unwrap_or_else(|| ("hth".into(), Vec::new()));
        monsters.insert(
            hc_idx,
            ClassicMonsterDef {
                code,
                base_w,
                equipment,
                trans_lvl,
            },
        );
    }
    monsters
}

pub(crate) fn parse_objects_table(text: &str) -> HashMap<i32, ClassicObjectDef> {
    let mut objects = HashMap::new();
    let mut lines = text.lines();
    let Some(hdr) = lines.next() else {
        return objects;
    };
    let cols: Vec<&str> = hdr.split('\t').collect();
    let find = |name: &str| cols.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let id_c = find("*ID").or_else(|| find("Id"));
    let class_c = find("Class");
    let name_c = find("Name");
    let token_c = find("Token");
    let light_d_c = find("LightDiameter");
    let light_r_c = find("Red").or_else(|| find("LightR"));
    let light_g_c = find("Green").or_else(|| find("LightG"));
    let light_b_c = find("Blue").or_else(|| find("LightB"));
    let trans_c = find("Trans");
    let draw_under_c = find("DrawUnder");
    let xoff_c = find("Xoffset");
    let yoff_c = find("Yoffset");

    let frame_delta_c: [Option<usize>; 8] =
        std::array::from_fn(|m| find(&format!("FrameDelta{m}")));
    let cycle_anim_c: [Option<usize>; 8] =
        std::array::from_fn(|m| find(&format!("CycleAnim{m}")));
    let start_c: [Option<usize>; 8] = std::array::from_fn(|m| find(&format!("Start{m}")));
    let order_flag_c: [Option<usize>; 8] =
        std::array::from_fn(|m| find(&format!("OrderFlag{m}")));
    let lit_c: [Option<usize>; 8] = std::array::from_fn(|m| find(&format!("Lit{m}")));

    let mut seq_idx = 0i32;
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let row: Vec<&str> = line.split('\t').collect();
        let is_expansion_sep = class_c
            .and_then(|c| row.get(c))
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("Expansion"))
            || name_c
                .and_then(|c| row.get(c))
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("Expansion"));
        if is_expansion_sep {
            continue;
        }
        let record_idx = id_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(seq_idx);

        let token = token_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let light_diameter = light_d_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(0.0);
        let lr = light_r_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(255.0);
        let lg = light_g_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(220.0);
        let lb = light_b_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(180.0);
        let light_rgb = light_tint_from_rgb(lr, lg, lb);
        let trans = trans_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok())
            .unwrap_or(0);
        let additive = trans == 1 || matches!(token.as_str(), "fl" | "fc" | "bf" | "tp");
        let draw_under = draw_under_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok())
            .unwrap_or(0);
        let x_offset = xoff_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0);
        let y_offset = yoff_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0);

        let modes = std::array::from_fn(|m| {
            let frame_delta = frame_delta_c[m]
                .and_then(|c| row.get(c))
                .and_then(|s| s.trim().parse::<u32>().ok());
            let cycle_anim = cycle_anim_c[m]
                .and_then(|c| row.get(c))
                .and_then(|s| s.trim().parse::<u8>().ok())
                .map_or(true, |v| v != 0);
            let start = start_c[m]
                .and_then(|c| row.get(c))
                .and_then(|s| s.trim().parse::<usize>().ok())
                .unwrap_or(0);
            let order_flag = order_flag_c[m]
                .and_then(|c| row.get(c))
                .and_then(|s| s.trim().parse::<u8>().ok())
                .unwrap_or(0);
            let lit = lit_c[m]
                .and_then(|c| row.get(c))
                .and_then(|s| s.trim().parse::<f32>().ok());
            ClassicObjectMode {
                frame_delta,
                cycle_anim,
                start,
                order_flag,
                lit,
            }
        });

        objects.insert(
            record_idx,
            ClassicObjectDef {
                token,
                light_diameter,
                light_rgb,
                additive,
                draw_under,
                x_offset,
                y_offset,
                modes,
            },
        );
        seq_idx += 1;
    }

    objects
}

pub(crate) fn parse_missiles_table(
    text: &str,
) -> (HashMap<u16, ClassicMissileDef>, HashMap<String, u16>) {
    let mut missiles = HashMap::new();
    let mut missile_by_name = HashMap::new();
    let mut lines = text.lines();
    let Some(hdr) = lines.next() else {
        return (missiles, missile_by_name);
    };
    let cols: Vec<&str> = hdr.split('\t').collect();
    let find = |name: &str| cols.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let id_c = find("*ID").or_else(|| find("Id"));
    let name_c = find("Missile");
    let cel_c = find("CelFile");
    let light_c = find("Light");
    let lr_c = find("Red");
    let lg_c = find("Green");
    let lb_c = find("Blue");
    let trans_c = find("Trans");

    for line in lines {
        let row: Vec<&str> = line.split('\t').collect();
        let Some(id) = id_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u16>().ok())
        else {
            continue;
        };
        if let Some(name) = name_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
        {
            if !name.is_empty() {
                missile_by_name.insert(name, id);
            }
        }
        let cel_file = cel_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty() && s != "null" && s != "0")
            .unwrap_or_default();
        let light_diameter = light_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(0.0);
        let lr = lr_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(255.0);
        let lg = lg_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(200.0);
        let lb = lb_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(140.0);
        let light_rgb = light_tint_from_rgb(lr, lg, lb);
        let trans = trans_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok())
            .unwrap_or(0);
        let (blend, full_bright) = match trans {
            1 => (LegacyBlendMode::Additive, true),
            2 => (LegacyBlendMode::Alpha50, true),
            3 => (LegacyBlendMode::Alpha75, true),
            _ if light_diameter > 0.0 => (LegacyBlendMode::Additive, true),
            _ => (LegacyBlendMode::Opaque, false),
        };
        missiles.insert(
            id,
            ClassicMissileDef {
                cel_file,
                light_diameter,
                light_rgb,
                blend,
                full_bright,
            },
        );
    }

    (missiles, missile_by_name)
}

pub(crate) fn parse_skills_missile_table(
    text: &str,
    missile_by_name: &HashMap<String, u16>,
) -> HashMap<u16, u16> {
    let mut skills_missile = HashMap::new();
    let mut lines = text.lines();
    let Some(hdr) = lines.next() else {
        return skills_missile;
    };
    let cols: Vec<&str> = hdr.split('\t').collect();
    let find = |name: &str| cols.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let id_c = find("*Id").or_else(|| find("Id"));
    let clt_c = find("cltmissile").or_else(|| find("cltmissilea"));
    let srv_c = find("srvmissile").or_else(|| find("srvmissilea"));

    for line in lines {
        let row: Vec<&str> = line.split('\t').collect();
        let Some(id) = id_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u16>().ok())
        else {
            continue;
        };
        let mname = clt_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                srv_c
                    .and_then(|c| row.get(c))
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
            });
        if let Some(name) = mname {
            if let Some(&mid) = missile_by_name.get(&name) {
                skills_missile.insert(id, mid);
            }
        }
    }

    skills_missile
}

pub(crate) fn parse_overlay_table(text: &str) -> HashMap<u32, ClassicOverlayDef> {
    let mut overlays = HashMap::new();
    let mut lines = text.lines();
    let Some(hdr) = lines.next() else {
        return overlays;
    };
    let cols: Vec<&str> = hdr.split('\t').collect();
    let find = |name: &str| cols.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let id_c = find("*ID").or_else(|| find("Id"));
    let key_c = find("overlay");
    let file_c = find("Filename");
    let trans_c = find("Trans");
    let xoff_c = find("Xoffset");
    let yoff_c = find("Yoffset");
    let predraw_c = find("PreDraw");
    let init_radius_c = find("InitRadius");
    let radius_c = find("Radius");
    let animrate_c = find("AnimRate");
    let red_c = find("Red");
    let green_c = find("Green");
    let blue_c = find("Blue");
    let num_dirs_c = find("NumDirections");

    let mut row_idx = 0u32;
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let row: Vec<&str> = line.split('\t').collect();
        let key = key_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_owned())
            .unwrap_or_default();
        if key.eq_ignore_ascii_case("Expansion") {
            continue;
        }
        let id = id_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(row_idx);

        let raw_file = file_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().replace('\\', "/").to_ascii_lowercase())
            .unwrap_or_default();
        let filename = raw_file
            .strip_suffix(".dcc")
            .or_else(|| raw_file.strip_suffix(".dc6"))
            .unwrap_or(raw_file.as_str())
            .trim_start_matches('/')
            .to_owned();

        let blend = trans_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok())
            .map_or(LegacyBlendMode::Opaque, overlay_blend_from_trans);
        let x_offset = xoff_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0);
        let y_offset = yoff_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0);
        let pre_draw = predraw_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok())
            .is_some_and(|v| v == 1);
        let init_r = init_radius_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(0.0);
        let max_r = radius_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(0.0);
        let init_radius = init_r.max(max_r);
        // Classic overlay AnimRate advances Q8 frame by AnimRate << 4 per 25 Hz tick.
        let fps = animrate_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .map_or(16.0, |rate| 25.0 * rate / 16.0);
        let r = red_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(0.0);
        let g = green_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(0.0);
        let b = blue_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(0.0);
        let light_rgb = if r > 0.0 || g > 0.0 || b > 0.0 {
            light_tint_from_rgb(r, g, b)
        } else {
            [1.0, 1.0, 1.0]
        };
        let num_directions = num_dirs_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(1);

        overlays.insert(
            id,
            ClassicOverlayDef {
                key,
                filename,
                blend,
                x_offset,
                y_offset,
                pre_draw,
                init_radius,
                fps,
                light_rgb,
                num_directions,
            },
        );
        row_idx += 1;
    }

    overlays
}

pub(crate) fn parse_colors_table(text: &str) -> HashMap<String, u8> {
    let mut colors = HashMap::new();
    let mut lines = text.lines();
    let Some(hdr) = lines.next() else {
        return colors;
    };
    let cols: Vec<&str> = hdr.split('\t').collect();
    let Some(code_c) = cols.iter().position(|h| h.trim().eq_ignore_ascii_case("Code")) else {
        return colors;
    };
    let mut idx = 0u8;
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let row: Vec<&str> = line.split('\t').collect();
        if let Some(code) = row
            .get(code_c)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
        {
            colors.insert(code, idx);
        }
        idx = idx.saturating_add(1);
    }
    colors
}

fn resolve_color_index(raw: &str, colors: &HashMap<String, u8>) -> Option<u8> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return None;
    }
    trimmed
        .parse::<u8>()
        .ok()
        .filter(|&v| v <= 20)
        .or_else(|| colors.get(&trimmed).copied())
}

pub(crate) fn parse_quality_items_table(
    text: &str,
    colors: &HashMap<String, u8>,
) -> HashMap<u32, ClassicQualityItemDef> {
    let mut out = HashMap::new();
    let mut lines = text.lines();
    let Some(hdr) = lines.next() else {
        return out;
    };
    let cols: Vec<&str> = hdr.split('\t').collect();
    let find = |name: &str| cols.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let id_c = find("*ID").or_else(|| find("Id"));
    let index_c = find("index");
    let flip_c = find("flippyfile");
    let inv_c = find("invtransform");
    let chr_c = find("chrtransform");

    let mut seq_id = 0u32;
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let row: Vec<&str> = line.split('\t').collect();
        let is_expansion = index_c
            .and_then(|c| row.get(c))
            .or_else(|| row.first())
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("Expansion"));
        if is_expansion {
            continue;
        }
        let id = id_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(seq_id);

        let flippyfile = flip_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty() && s != "0");
        let inv_transform = inv_c
            .and_then(|c| row.get(c))
            .and_then(|s| resolve_color_index(s, colors));
        let chr_transform = chr_c
            .and_then(|c| row.get(c))
            .and_then(|s| resolve_color_index(s, colors));

        if flippyfile.is_some() || inv_transform.is_some() || chr_transform.is_some() {
            out.insert(
                id,
                ClassicQualityItemDef {
                    flippyfile,
                    inv_transform,
                    chr_transform,
                },
            );
        }
        seq_id += 1;
    }

    out
}

pub(crate) fn parse_itemtypes_table(text: &str) -> ClassicItemTypes {
    let mut equiv = HashMap::new();
    let mut lines = text.lines();
    let Some(hdr) = lines.next() else {
        return ClassicItemTypes { equiv };
    };
    let cols: Vec<&str> = hdr.split('\t').collect();
    let find = |name: &str| cols.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let Some(code_c) = find("Code") else {
        return ClassicItemTypes { equiv };
    };
    let e1_c = find("Equiv1");
    let e2_c = find("Equiv2");
    for line in lines {
        let row: Vec<&str> = line.split('\t').collect();
        let Some(code) = row
            .get(code_c)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let e1 = e1_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let e2 = e2_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        equiv.insert(code, [e1, e2]);
    }
    ClassicItemTypes { equiv }
}

pub(crate) fn parse_base_items_table(
    text: &str,
    is_weapon: bool,
    out_flippies: &mut HashMap<String, String>,
    out_items: &mut HashMap<String, ClassicItemDef>,
) {
    let mut lines = text.lines();
    let Some(hdr) = lines.next() else {
        return;
    };
    let cols: Vec<&str> = hdr.split('\t').collect();
    let find = |name: &str| cols.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let Some(code_c) = find("code") else {
        return;
    };
    let flip_c = find("flippyfile");
    let type_c = find("type");
    let alt_c = find("alternategfx");
    let one_two_c = find("1or2handed");
    let two_c = find("2handed");
    let wc_c = find("wclass");
    let wc2_c = find("2handedwclass");
    let comp_c = find("component");
    let armor_cols: [Option<usize>; 6] = [
        find("rArm"),
        find("lArm"),
        find("Torso"),
        find("Legs"),
        find("rSPad"),
        find("lSPad"),
    ];
    let has_armor_cols = armor_cols.iter().any(Option::is_some);

    for line in lines {
        let row: Vec<&str> = line.split('\t').collect();
        let Some(code) = row
            .get(code_c)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if let Some(flip) = flip_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty() && s != "0")
        {
            out_flippies.insert(code.clone(), flip);
        }
        let alt = alt_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty() && s != "0");
        let gfx = alt.unwrap_or_else(|| code.clone());
        let type_code = type_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let one_or_two = one_two_c
            .and_then(|c| row.get(c))
            .is_some_and(|s| s.trim() == "1");
        let two_handed = two_c
            .and_then(|c| row.get(c))
            .is_some_and(|s| s.trim() == "1");
        let wclass = wc_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| s != "0")
            .unwrap_or_default();
        let wclass2 = wc2_c
            .and_then(|c| row.get(c))
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| s != "0")
            .unwrap_or_default();
        let component = comp_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok());
        let armor_comp = has_armor_cols.then(|| {
            std::array::from_fn(|i| {
                armor_cols[i]
                    .and_then(|c| row.get(c))
                    .and_then(|s| s.trim().parse::<u8>().ok())
                    .unwrap_or(0)
            })
        });

        out_items.insert(
            code.clone(),
            ClassicItemDef {
                code,
                gfx,
                type_code,
                is_weapon,
                one_or_two,
                two_handed,
                wclass,
                wclass2,
                component,
                armor_comp,
            },
        );
    }
}
