use std::collections::HashMap;

use d2r_assets::gamefiles::GameFiles;
use d2r_legacy::dt1::{parse_lvlprest_table, parse_lvltypes_table, LvlPrestEntry};
use d2r_legacy::tints::LegacyColorTable;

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
    #[allow(dead_code)]
    pub act: u8,
    #[allow(dead_code)]
    pub is_indoor: bool,
    pub ambient_light: u8,
    pub ambient_tint: [f32; 3],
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ClassicQualityItemDef {
    pub flippyfile: Option<String>,
    pub inv_transform: Option<u8>,
    pub chr_transform: Option<u8>,
}

#[derive(Default)]
pub(crate) struct ClassicTables {
    pub levels: HashMap<u16, ClassicLevelInfo>,
    pub levels_by_name: HashMap<String, u16>,
    pub lvltypes: HashMap<u32, [Option<String>; 32]>,
    pub lvlprest: HashMap<u32, LvlPrestEntry>,
    pub objects: HashMap<i32, ClassicObjectDef>,
    pub item_flippies: HashMap<String, String>,
    pub unique_items: HashMap<u32, ClassicQualityItemDef>,
    pub set_items: HashMap<u32, ClassicQualityItemDef>,
}

impl ClassicTables {
    pub fn load(gf: &GameFiles, colors: &LegacyColorTable) -> Self {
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

        let objects = gf
            .read("data/global/excel/objects.txt")
            .map(|b| parse_objects_table(&String::from_utf8_lossy(&b)))
            .unwrap_or_default();

        let unique_items = gf
            .read("data/global/excel/uniqueitems.txt")
            .map(|b| parse_quality_items_table(&String::from_utf8_lossy(&b), colors))
            .unwrap_or_default();
        let set_items = gf
            .read("data/global/excel/setitems.txt")
            .map(|b| parse_quality_items_table(&String::from_utf8_lossy(&b), colors))
            .unwrap_or_default();

        let mut item_flippies = HashMap::new();
        for table_path in [
            "data/global/excel/weapons.txt",
            "data/global/excel/armor.txt",
            "data/global/excel/misc.txt",
        ] {
            if let Ok(bytes) = gf.read(table_path) {
                parse_item_flippies(&String::from_utf8_lossy(&bytes), &mut item_flippies);
            }
        }

        Self {
            levels,
            levels_by_name,
            lvltypes,
            lvlprest,
            objects,
            item_flippies,
            unique_items,
            set_items,
        }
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
            .unwrap_or(0.0);
        let lg = light_g_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(0.0);
        let lb = light_b_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<f32>().ok())
            .unwrap_or(0.0);
        let light_rgb = if lr > 0.0 || lg > 0.0 || lb > 0.0 {
            [
                (lr / 255.0).clamp(0.0, 1.0),
                (lg / 255.0).clamp(0.0, 1.0),
                (lb / 255.0).clamp(0.0, 1.0),
            ]
        } else if matches!(
            token.as_str(),
            "fl" | "fc" | "bf" | "br" | "to" | "rb" | "t1" | "t2" | "fx" | "fy" | "fz" | "fb" | "jt"
        ) {
            [1.0, 0.78, 0.45]
        } else {
            [1.0, 1.0, 1.0]
        };
        let trans = trans_c
            .and_then(|c| row.get(c))
            .and_then(|s| s.trim().parse::<u8>().ok())
            .unwrap_or(0);
        let additive = trans == 1 || matches!(token.as_str(), "fl" | "fc" | "bf" | "tp" | "pp");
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

pub(crate) fn parse_quality_items_table(
    text: &str,
    colors: &LegacyColorTable,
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
            .and_then(|s| colors.color_index(s));
        let chr_transform = chr_c
            .and_then(|c| row.get(c))
            .and_then(|s| colors.color_index(s));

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

pub(crate) fn parse_item_flippies(text: &str, out_flippies: &mut HashMap<String, String>) {
    let mut lines = text.lines();
    let Some(hdr) = lines.next() else {
        return;
    };
    let cols: Vec<&str> = hdr.split('\t').collect();
    let find = |name: &str| cols.iter().position(|h| h.trim().eq_ignore_ascii_case(name));
    let Some(code_c) = find("code") else {
        return;
    };
    let Some(flip_c) = find("flippyfile") else {
        return;
    };

    for line in lines {
        let row: Vec<&str> = line.split('\t').collect();
        let Some(code) = row
            .get(code_c)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if let Some(flip) = row
            .get(flip_c)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty() && s != "0")
        {
            out_flippies.insert(code, flip);
        }
    }
}
