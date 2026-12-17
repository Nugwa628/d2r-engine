//! Live classic Diablo II 2D legacy world view for `d2r-render`.
//!
//! Bridges the active `d2r-map` placement plan (`MapPlan`), installed classic CASC
//! assets (`pal.pl2`, `.dt1`, `.ds1`, `.cof`, `.dcc`, `.dc6`, `palshift.dat`, Excel
//! tables), `d2r-legacy`'s spatially-chunked software compositor, and `LegacyBlitPass`
//! GPU presentation so switching between 3D HD and classic 2D happens instantaneously
//! without dropping the warm 3D `WorldScene`.

use std::collections::HashMap;
use std::sync::Arc;

use d2r_assets::gamefiles::{self, GameFiles};
use d2r_legacy::blit::{LegacyAspectMode, LegacyBlitPass, LegacyEmulation};
use d2r_legacy::cache::LegacyAssetCache;
use d2r_legacy::cof::{classic_dir_to_dcc, Component, CompositeActor};
use d2r_legacy::dc6::Dc6;
use d2r_legacy::dcc::Dcc;
use d2r_legacy::dt1::{
    parse_lvlprest_table, parse_lvltypes_table, select_lvltype_dt1s, Dt1Library, LvlPrestEntry,
};
use d2r_legacy::palette::Pl2;
use d2r_legacy::renderer::{
    LegacyActor, LegacyActorSprite, LegacyBlendMode, LegacyLight, LegacyMissile,
    LegacyMissileSprite, LegacyRenderConfig, LegacyRenderer, LegacyTileMap, LegacyVideoOptions,
    LegacyViewport,
};
use d2r_map::generation::outdoor_official::out_room_dt1_mask;
use d2r_map::placement::MapPlan;

/// Classic hero animation mode mapped from client locomotion / cast / life state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LegacyHeroMode {
    TownNeutral,
    Neutral,
    Walk,
    Run,
    Attack,
    Cast,
    Death,
    Dead,
}

impl LegacyHeroMode {
    pub const fn code(self) -> &'static str {
        match self {
            Self::TownNeutral => "tn",
            Self::Neutral => "nu",
            Self::Walk => "wl",
            Self::Run => "rn",
            Self::Attack => "a1",
            Self::Cast => "sc",
            Self::Death => "dt",
            Self::Dead => "dd",
        }
    }
}

/// Live local hero state supplied per frame by the client.
#[derive(Clone, Debug)]
pub struct LegacyHeroInput {
    /// Character class index (`0=am, 1=so, 2=ne, 3=pa, 4=ba, 5=dz, 6=ai, 7+=fallback`).
    pub class: u8,
    /// Hero world position in act subtiles.
    pub subtile: [f32; 2],
    /// Classic 64-step facing direction (`0 = South`, clockwise).
    pub dir64: u8,
    pub mode: LegacyHeroMode,
    /// Classic 3-char weapon class (`"hth"`, `"1hs"`, `"stf"`, `"bow"`, etc.).
    pub weapon_class: String,
    /// Optional explicit component armor/weapon overrides (`(Component, code)`).
    pub equipment: Vec<(Component, String)>,
    /// Elapsed animation time in seconds.
    pub anim_time_s: f32,
}

/// Live monster or town NPC state supplied per frame.
#[derive(Clone, Debug)]
pub struct LegacyMonsterInput {
    pub supplier_key: u64,
    /// `monstats.txt` `*hcIdx`.
    pub class_id: u32,
    /// World position in act subtiles.
    pub subtile: [f32; 2],
    /// Classic 64-step facing direction (`0 = South`, clockwise).
    pub dir64: u8,
    /// `monmode.txt` row (`0..=15`).
    pub mode: u8,
    /// Elapsed animation time in seconds for the current mode.
    pub anim_time_s: f32,
    /// Optional `palshift.dat` table index (champion/unique/elemental tint).
    pub palshift: Option<usize>,
    /// True when hovered/targeted so classic `selected_unit_shift` highlights the sprite.
    pub selected: bool,
    pub is_npc: bool,
}

/// Live world object state supplied per frame.
#[derive(Clone, Debug)]
pub struct LegacyObjectInput {
    pub supplier_key: u64,
    /// `objects.txt` record index.
    pub objects_record: i32,
    /// World position in act subtiles.
    pub subtile: [f32; 2],
    /// Object mode (`0 = NU`, `1 = OP`, `2 = ON`).
    pub mode: u8,
    pub anim_time_s: f32,
    pub selected: bool,
}

/// Live ground item supplied per frame.
#[derive(Clone, Debug)]
pub struct LegacyGroundItemInput {
    pub supplier_key: u64,
    /// 3-character item type code (`weapons.txt` / `armor.txt` / `misc.txt`).
    pub code: String,
    pub subtile: [f32; 2],
    pub is_gold: bool,
}

/// Live other-player unit supplied per frame.
#[derive(Clone, Debug)]
pub struct LegacyOtherPlayerInput {
    pub player_id: u32,
    pub class: u8,
    pub subtile: [f32; 2],
    pub dir64: u8,
    pub mode: LegacyHeroMode,
    pub anim_time_s: f32,
}

/// Live classic 2D missile or spell projectile supplied per frame.
#[derive(Clone, Debug)]
pub struct LegacyMissileInput {
    pub missile_id: u16,
    pub subtile: [f32; 2],
    pub dir64: u8,
    pub anim_time_s: f32,
    pub z_px: i32,
}

/// Complete per-frame live input to [`LegacyWorldView::render_and_present`].
#[derive(Clone, Debug)]
pub struct LegacyFrameInput {
    /// Active act index (`0..=4` for Acts I–V).
    pub act: u8,
    /// Confirmed current `levels.txt` Id (used for indoor/outdoor ambient darkness).
    pub level_id: Option<u16>,
    /// Camera center in act subtiles (includes any side-panel viewport shift).
    pub camera_subtile: [f32; 2],
    /// Global animation clock in seconds (drives campfires, torches, shrines).
    pub time_s: f32,
    pub hero: Option<LegacyHeroInput>,
    pub monsters: Vec<LegacyMonsterInput>,
    pub objects: Vec<LegacyObjectInput>,
    pub ground_items: Vec<LegacyGroundItemInput>,
    pub other_players: Vec<LegacyOtherPlayerInput>,
    pub missiles: Vec<LegacyMissileInput>,
}

/// Screen-space interactive picking bounds and anchors produced by one Legacy frame.
#[derive(Clone, Debug)]
pub struct LegacyFrameOutput {
    pub viewport: LegacyViewport,
    pub unit_bounds: Vec<(u64, [f32; 4])>,
    pub unit_name_anchors: Vec<(u64, [f32; 2])>,
    pub object_bounds: Vec<(u64, [f32; 4])>,
    pub object_roots: Vec<(u64, [f32; 2])>,
    pub stash_root: Option<(u64, [f32; 2])>,
    pub item_bounds: Vec<(u64, [f32; 4])>,
    pub player_bounds: Vec<(u32, [f32; 4])>,
}

#[derive(Clone, Debug)]
struct ClassicLevelInfo {
    level_type: u32,
    act: u8,
    is_indoor: bool,
    ambient_light: u8,
}

#[derive(Clone, Debug)]
struct ClassicMonsterDef {
    code: String,
    base_w: String,
    equipment: Vec<(Component, String)>,
}

#[derive(Clone, Debug)]
struct ClassicObjectDef {
    token: String,
    light_diameter: f32,
    light_rgb: [f32; 3],
    additive: bool,
}

#[derive(Clone, Debug)]
struct ClassicMissileDef {
    cel_file: String,
    light_diameter: f32,
    light_rgb: [f32; 3],
    blend: LegacyBlendMode,
    full_bright: bool,
}

#[derive(Clone, Debug)]
enum CachedSprite {
    Dcc(Arc<Dcc>),
    Dc6(Arc<Dc6>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CompositeCacheKey {
    category: &'static str,
    token: String,
    mode: String,
    weapon_class: String,
    equip_sig: String,
    palshift: Option<usize>,
}

#[derive(Clone, Debug)]
struct PresetAmbientObject {
    subtile: [f32; 2],
    objects_record: i32,
    token: String,
    additive: bool,
}

struct ClassicTables {
    levels: HashMap<u16, ClassicLevelInfo>,
    levels_by_name: HashMap<String, u16>,
    lvltypes: HashMap<u32, [Option<String>; 32]>,
    lvlprest: HashMap<u32, LvlPrestEntry>,
    monsters: HashMap<u32, ClassicMonsterDef>,
    objects: HashMap<i32, ClassicObjectDef>,
    missiles: HashMap<u16, ClassicMissileDef>,
    skills_missile: HashMap<u16, u16>,
    item_flippies: HashMap<String, String>,
}

impl ClassicTables {
    fn load(gf: &GameFiles) -> Self {
        let mut levels = HashMap::new();
        let mut levels_by_name = HashMap::new();
        if let Ok(bytes) = gf.read("data/global/excel/levels.txt") {
            let text = String::from_utf8_lossy(&bytes);
            let mut lines = text.lines();
            if let Some(hdr) = lines.next() {
                let cols: Vec<&str> = hdr.split('\t').collect();
                let find = |name: &str| cols.iter().position(|h| h.eq_ignore_ascii_case(name));
                let id_c = find("Id");
                let name_c = find("LevelName");
                let ltype_c = find("LevelType");
                let act_c = find("Act");
                let drlg_c = find("DrlgType");
                let rain_c = find("Rain");
                let intensity_c = find("Intensity");
                for line in lines {
                    let row: Vec<&str> = line.split('\t').collect();
                    let Some(id) = id_c.and_then(|c| row.get(c)).and_then(|s| s.trim().parse::<u16>().ok()) else {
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
                    let intensity = intensity_c
                        .and_then(|c| row.get(c))
                        .and_then(|s| s.trim().parse::<u8>().ok())
                        .unwrap_or(0);
                    // Maze dungeons (DrlgType == 1) and dark indoor presets without outdoor rain use low ambient.
                    let is_town = matches!(id, 1 | 40 | 75 | 103 | 109);
                    let is_indoor = !is_town && (drlg_type == 1 || (rain == 0 && intensity < 120));
                    let ambient_light = if is_town {
                        27
                    } else if is_indoor {
                        12
                    } else {
                        28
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
                        },
                    );
                }
            }
        }

        let lvltypes = gf
            .read("data/global/excel/lvltypes.txt")
            .map(|b| parse_lvltypes_table(&b))
            .unwrap_or_default();
        let lvlprest = gf
            .read("data/global/excel/lvlprest.txt")
            .map(|b| parse_lvlprest_table(&b))
            .unwrap_or_default();

        // Parse monstats2.txt (Id -> base_w + component default equipment codes).
        let mut monstats2: HashMap<String, (String, Vec<(Component, String)>)> = HashMap::new();
        if let Ok(bytes) = gf.read("data/global/excel/monstats2.txt") {
            let text = String::from_utf8_lossy(&bytes);
            let mut lines = text.lines();
            if let Some(hdr) = lines.next() {
                let cols: Vec<&str> = hdr.split('\t').collect();
                let find = |name: &str| cols.iter().position(|h| h.eq_ignore_ascii_case(name));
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
                    let Some(id) = id_c.and_then(|c| row.get(c)).map(|s| s.trim().to_ascii_lowercase()) else {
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
                        // Take first non-"nil" variant from comma-separated list (e.g. "axe,swd,clb").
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
            }
        }

        // Parse monstats.txt (*hcIdx -> Code + monstats2 linkage).
        let mut monsters = HashMap::new();
        if let Ok(bytes) = gf.read("data/global/excel/monstats.txt") {
            let text = String::from_utf8_lossy(&bytes);
            let mut lines = text.lines();
            if let Some(hdr) = lines.next() {
                let cols: Vec<&str> = hdr.split('\t').collect();
                let find = |name: &str| cols.iter().position(|h| h.eq_ignore_ascii_case(name));
                let idx_c = find("*hcIdx").or_else(|| find("hcIdx"));
                let code_c = find("Code");
                let ex_c = find("MonStatsEx");
                for line in lines {
                    let row: Vec<&str> = line.split('\t').collect();
                    let Some(hc_idx) = idx_c.and_then(|c| row.get(c)).and_then(|s| s.trim().parse::<u32>().ok()) else {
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
                        },
                    );
                }
            }
        }

        // Parse objects.txt (compiled record index -> Token + light properties).
        let mut objects = HashMap::new();
        if let Ok(bytes) = gf.read("data/global/excel/objects.txt") {
            let text = String::from_utf8_lossy(&bytes);
            let mut lines = text.lines();
            if let Some(hdr) = lines.next() {
                let cols: Vec<&str> = hdr.split('\t').collect();
                let find = |name: &str| cols.iter().position(|h| h.eq_ignore_ascii_case(name));
                let class_c = find("Class");
                let token_c = find("Token");
                let light_d_c = find("LightDiameter");
                let light_r_c = find("LightR");
                let light_g_c = find("LightG");
                let light_b_c = find("LightB");
                let trans_c = find("Trans");
                let mut record_idx = 0i32;
                for line in lines {
                    if line.trim().is_empty() {
                        continue;
                    }
                    let row: Vec<&str> = line.split('\t').collect();
                    if class_c
                        .and_then(|c| row.get(c))
                        .is_some_and(|s| s.trim().eq_ignore_ascii_case("Expansion"))
                    {
                        continue;
                    }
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
                    let max_c = lr.max(lg).max(lb).max(1.0);
                    let light_rgb = [
                        0.85 + 0.35 * (lr / max_c),
                        0.85 + 0.35 * (lg / max_c),
                        0.85 + 0.35 * (lb / max_c),
                    ];
                    let trans = trans_c
                        .and_then(|c| row.get(c))
                        .and_then(|s| s.trim().parse::<u8>().ok())
                        .unwrap_or(0);
                    let additive = trans == 1 || matches!(token.as_str(), "fl" | "fc" | "bf" | "tp");
                    objects.insert(
                        record_idx,
                        ClassicObjectDef {
                            token,
                            light_diameter,
                            light_rgb,
                            additive,
                        },
                    );
                    record_idx += 1;
                }
            }
        }

        // Parse missiles.txt (*ID -> CelFile, light, blend) + name -> id for skills.txt lookup.
        let mut missiles = HashMap::new();
        let mut missile_by_name: HashMap<String, u16> = HashMap::new();
        if let Ok(bytes) = gf.read("data/global/excel/missiles.txt") {
            let text = String::from_utf8_lossy(&bytes);
            let mut lines = text.lines();
            if let Some(hdr) = lines.next() {
                let cols: Vec<&str> = hdr.split('\t').collect();
                let find = |name: &str| cols.iter().position(|h| h.eq_ignore_ascii_case(name));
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
                    let Some(id) = id_c.and_then(|c| row.get(c)).and_then(|s| s.trim().parse::<u16>().ok()) else {
                        continue;
                    };
                    if let Some(name) = name_c.and_then(|c| row.get(c)).map(|s| s.trim().to_ascii_lowercase()) {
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
                    let max_c = lr.max(lg).max(lb).max(1.0);
                    let light_rgb = [
                        0.85 + 0.35 * (lr / max_c),
                        0.85 + 0.35 * (lg / max_c),
                        0.85 + 0.35 * (lb / max_c),
                    ];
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
            }
        }

        // Parse skills.txt (*Id -> cltmissile / srvmissile -> missile id) for live cast projectiles.
        let mut skills_missile = HashMap::new();
        if let Ok(bytes) = gf.read("data/global/excel/skills.txt") {
            let text = String::from_utf8_lossy(&bytes);
            let mut lines = text.lines();
            if let Some(hdr) = lines.next() {
                let cols: Vec<&str> = hdr.split('\t').collect();
                let find = |name: &str| cols.iter().position(|h| h.eq_ignore_ascii_case(name));
                let id_c = find("*Id").or_else(|| find("Id"));
                let clt_c = find("cltmissile").or_else(|| find("cltmissilea"));
                let srv_c = find("srvmissile").or_else(|| find("srvmissilea"));
                for line in lines {
                    let row: Vec<&str> = line.split('\t').collect();
                    let Some(id) = id_c.and_then(|c| row.get(c)).and_then(|s| s.trim().parse::<u16>().ok()) else {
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
            }
        }

        // Parse weapons.txt, armor.txt, misc.txt (code -> flippyfile) for ground item DC6 sprites.
        let mut item_flippies = HashMap::new();
        for table_path in [
            "data/global/excel/weapons.txt",
            "data/global/excel/armor.txt",
            "data/global/excel/misc.txt",
        ] {
            if let Ok(bytes) = gf.read(table_path) {
                let text = String::from_utf8_lossy(&bytes);
                let mut lines = text.lines();
                if let Some(hdr) = lines.next() {
                    let cols: Vec<&str> = hdr.split('\t').collect();
                    let find = |name: &str| cols.iter().position(|h| h.eq_ignore_ascii_case(name));
                    let code_c = find("code");
                    let flip_c = find("flippyfile");
                    for line in lines {
                        let row: Vec<&str> = line.split('\t').collect();
                        let Some(code) = code_c.and_then(|c| row.get(c)).map(|s| s.trim().to_ascii_lowercase()) else {
                            continue;
                        };
                        let Some(flip) = flip_c.and_then(|c| row.get(c)).map(|s| s.trim().to_ascii_lowercase()) else {
                            continue;
                        };
                        if !code.is_empty() && !flip.is_empty() && flip != "0" {
                            item_flippies.insert(code, flip);
                        }
                    }
                }
            }
        }

        Self {
            levels,
            levels_by_name,
            lvltypes,
            lvlprest,
            monsters,
            objects,
            missiles,
            skills_missile,
            item_flippies,
        }
    }
}

/// Resolves the classic 2-character hero class token (`am`, `so`, `ne`, `pa`, `ba`, `dz`, `ai`).
/// Classes without classic COF assets (such as Warlock) gracefully map to `ne`.
pub fn hero_class_token(class: u8) -> &'static str {
    match class {
        0 => "am",
        1 => "so",
        2 => "ne",
        3 => "pa",
        4 => "ba",
        5 => "dz",
        6 => "ai",
        _ => "ne",
    }
}

/// Resolves default classic weapon class and starting equipment codes for a hero class.
pub fn hero_default_weapon(class: u8) -> (&'static str, &'static [(Component, &'static str)]) {
    match class {
        1 => ("stf", &[(Component::Rh, "sst")]),
        3 => ("1hs", &[(Component::Rh, "ssd"), (Component::Sh, "buc")]),
        4 => ("1hs", &[(Component::Rh, "hax")]),
        _ => ("hth", &[]),
    }
}

/// Maps `monmode.txt` row (`0..=15`) to its 2-character classic COF mode code.
pub fn monmode_code(mode: u8) -> &'static str {
    match mode {
        0 => "dt",
        1 => "nu",
        2 => "wl",
        3 => "gh",
        4 => "a1",
        5 => "a2",
        6 => "bl",
        7 => "sc",
        8 => "s1",
        9 => "s2",
        10 => "s3",
        11 => "s4",
        12 => "dd",
        13 => "kb",
        14 => "sq",
        15 => "rn",
        _ => "nu",
    }
}

/// Live classic Diablo II 2D world renderer and GPU presentation owner.
pub struct LegacyWorldView {
    gamefiles: &'static GameFiles,
    cache: Arc<LegacyAssetCache>,
    tables: ClassicTables,
    dt1_libraries: HashMap<(u32, u32), Arc<Dt1Library>>,
    composites: HashMap<CompositeCacheKey, Option<CompositeActor>>,
    sprites: HashMap<String, Option<CachedSprite>>,
    tile_map: LegacyTileMap,
    preset_lights: Vec<LegacyLight>,
    preset_ambient_objects: Vec<PresetAmbientObject>,
    loaded_plan_id: usize,
    loaded_act: Option<u8>,
    pl2: Option<Arc<Pl2>>,
    renderer: LegacyRenderer,
    emulation: LegacyEmulation,
    aspect: LegacyAspectMode,
    blit: Option<(wgpu::TextureFormat, LegacyBlitPass)>,
    last_viewport: Option<LegacyViewport>,
}

impl LegacyWorldView {
    /// Initializes a live legacy world view backed by the active installed D2R `GameFiles`.
    pub fn open(options: &LegacyVideoOptions) -> Result<Self, String> {
        let gf = gamefiles::active()
            .or_else(|| gamefiles::init_from_env().ok().flatten())
            .ok_or_else(|| "D2R game files are not initialized for legacy 2D rendering".to_owned())?;
        let tables = ClassicTables::load(gf);
        let config = LegacyRenderConfig::from_options(options);
        let clamped = options.clone().clamped();
        let emulation = LegacyEmulation::from_option_str(&clamped.emulation);
        let aspect = aspect_from_env();
        Ok(Self {
            gamefiles: gf,
            cache: Arc::new(LegacyAssetCache::new()),
            tables,
            dt1_libraries: HashMap::new(),
            composites: HashMap::new(),
            sprites: HashMap::new(),
            tile_map: LegacyTileMap::new(),
            preset_lights: Vec::new(),
            preset_ambient_objects: Vec::new(),
            loaded_plan_id: 0,
            loaded_act: None,
            pl2: None,
            renderer: LegacyRenderer::new(config),
            emulation,
            aspect,
            blit: None,
            last_viewport: None,
        })
    }

    /// Applies updated `LegacyVideoOptions` live on the next frame with zero reload.
    pub fn apply_options(&mut self, options: &LegacyVideoOptions) {
        let clamped = options.clone().clamped();
        let cfg = LegacyRenderConfig::from_options(&clamped);
        self.renderer.set_config(cfg);
        self.emulation = LegacyEmulation::from_option_str(&clamped.emulation);
        self.aspect = aspect_from_env();
    }

    /// Returns the most recently presented [`LegacyViewport`] for interactive 2D cursor picking.
    pub fn last_viewport(&self) -> Option<LegacyViewport> {
        self.last_viewport
    }

    /// Computes a [`LegacyViewport`] for the active classic resolution and given swapchain extent.
    pub fn viewport_for(&self, dst_size: (u32, u32), camera_subtile: [f32; 2]) -> LegacyViewport {
        let src_size = self.renderer.config().resolution.dimensions();
        LegacyViewport::new(
            src_size,
            dst_size,
            self.aspect,
            (camera_subtile[0], camera_subtile[1]),
        )
    }

    /// Resolves a skill id to its primary classic missile id from `skills.txt` / `missiles.txt`.
    pub fn missile_for_skill(&self, skill_id: u16) -> Option<u16> {
        self.tables.skills_missile.get(&skill_id).copied()
    }

    /// Number of tiles currently indexed in the spatially-chunked tile map.
    pub fn loaded_tile_count(&self) -> usize {
        self.tile_map.tile_count()
    }

    /// Ensures the active act palette (`act1..act5/pal.pl2`) is loaded and cached.
    fn ensure_act_palette(&mut self, act: u8) -> Result<Arc<Pl2>, String> {
        let act_clamped = act.min(4);
        if self.loaded_act == Some(act_clamped) {
            if let Some(pl2) = &self.pl2 {
                return Ok(Arc::clone(pl2));
            }
        }
        let path = format!("data/global/palette/act{}/pal.pl2", act_clamped + 1);
        let pl2 = self
            .cache
            .load_pl2(self.gamefiles, &path)
            .map_err(|e| format!("legacy palette {path}: {e}"))?;
        self.loaded_act = Some(act_clamped);
        self.pl2 = Some(Arc::clone(&pl2));
        Ok(pl2)
    }

    fn dt1_library(&mut self, level_type: u32, dt1_mask: u32) -> Arc<Dt1Library> {
        let key = (level_type, dt1_mask);
        if let Some(lib) = self.dt1_libraries.get(&key) {
            return Arc::clone(lib);
        }
        let mut lib = Dt1Library::new();
        let mut paths = select_lvltype_dt1s(&self.tables.lvltypes, level_type, dt1_mask);
        if paths.is_empty() && dt1_mask != 0 {
            paths = select_lvltype_dt1s(&self.tables.lvltypes, level_type, 0);
        }
        for path in paths {
            if self.cache.is_known_missing(&path) {
                continue;
            }
            if !self.gamefiles.contains(&path) {
                self.cache.mark_missing(&path);
                continue;
            }
            if let Ok(dt1) = self.cache.load_dt1(self.gamefiles, &path) {
                lib.add_dt1(dt1);
            }
        }
        let arc = Arc::new(lib);
        self.dt1_libraries.insert(key, Arc::clone(&arc));
        arc
    }

    /// Syncs the spatially-chunked tile map against the engine's currently open `MapPlan`.
    pub fn sync_active_plan(&mut self) {
        let pid = crate::world_host::generated::plan_id();
        if pid == 0 || pid == self.loaded_plan_id {
            return;
        }
        let plan_opt = crate::world_host::generated::with_plan(|plan| plan.clone());
        let plan_levels = crate::world_host::generated::plan_levels();
        if let Some(plan) = plan_opt {
            self.load_map_plan(&plan, plan_levels);
            self.loaded_plan_id = pid;
        }
    }

    /// Loads every preset DS1 room and wilderness outdoor room of `plan` into the spatial chunk
    /// store at exact act tile coordinates.
    pub fn load_map_plan(&mut self, plan: &MapPlan, plan_levels: &[(String, [i64; 4])]) {
        let t0 = std::time::Instant::now();
        self.tile_map.clear();
        self.preset_lights.clear();
        self.preset_ambient_objects.clear();

        let origin = plan.origin_tiles;
        let default_ltype = plan
            .level_type
            .map(|v| v.max(1) as u32)
            .or_else(|| self.tables.levels.get(&plan.level).map(|l| l.level_type))
            .unwrap_or(1);
        let base_seed = u64::from(plan.map_seed.unwrap_or(plan.seed));

        let level_rects: Vec<([i64; 4], u32)> = plan_levels
            .iter()
            .filter_map(|(name, r)| {
                let lid = *self.tables.levels_by_name.get(name)?;
                let info = self.tables.levels.get(&lid)?;
                Some((*r, info.level_type))
            })
            .collect();
        let level_type_at = |plan_tx: i32, plan_ty: i32| -> u32 {
            for &(r, lt) in &level_rects {
                if (plan_tx as i64) >= r[0]
                    && (plan_tx as i64) < r[0] + r[2]
                    && (plan_ty as i64) >= r[1]
                    && (plan_ty as i64) < r[1] + r[3]
                {
                    return lt;
                }
            }
            default_ltype
        };

        // 1. Preset DS1 pieces (towns, shrines, waypoints, quest areas, mazes).
        for (piece_idx, piece) in plan.pieces.iter().enumerate() {
            let def = u32::from(piece.def);
            let Some(entry) = self.tables.lvlprest.get(&def).cloned() else {
                continue;
            };
            let Some(ds1_path) = entry.files.get(usize::from(piece.file)).and_then(|o| o.clone()) else {
                continue;
            };
            if self.cache.is_known_missing(&ds1_path) {
                continue;
            }
            if !self.gamefiles.contains(&ds1_path) {
                self.cache.mark_missing(&ds1_path);
                continue;
            }
            let Ok(room) = self.cache.load_ds1(self.gamefiles, &ds1_path) else {
                continue;
            };
            let [px, py] = piece.tile_origin();
            let ltype = piece
                .level_type
                .map(|v| v.max(1) as u32)
                .or_else(|| {
                    piece
                        .level_id
                        .and_then(|id| self.tables.levels.get(&id))
                        .map(|info| info.level_type)
                })
                .unwrap_or_else(|| level_type_at(px, py));
            let lib = self.dt1_library(ltype, entry.dt1_mask);
            let seed = base_seed ^ (piece_idx as u64).wrapping_mul(0x9E37_79B9);
            self.tile_map
                .add_ds1_room(&room, &lib, origin[0] + px, origin[1] + py, seed);
        }

        // 2. Wilderness / outdoor rooms (8x8 owned tiles inside 9x9 grids).
        for (ri, room) in plan.wild.rooms.iter().enumerate() {
            if room.floor.len() != 81 || room.wall.len() != 81 || room.tile_type.len() != 81 {
                continue;
            }
            let plan_ox = room.x * 8;
            let plan_oy = room.y * 8;
            let ltype = level_type_at(plan_ox, plan_oy);
            let dt1_mask = room
                .dt1_mask
                .unwrap_or_else(|| out_room_dt1_mask(ltype as i32));
            let lib = self.dt1_library(ltype, dt1_mask);
            let seed = base_seed
                ^ u64::from(room.init_seed)
                ^ (ri as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);

            for z in 0..8usize {
                for x in 0..8usize {
                    let idx = z * 9 + x;
                    let act_tx = origin[0] + plan_ox + x as i32;
                    let act_ty = origin[1] + plan_oy + z as i32;
                    let floor_word = room.floor[idx];
                    if (floor_word & 2) != 0 {
                        self.tile_map
                            .add_packed_tile(act_tx, act_ty, 0, floor_word, &lib, seed);
                    }
                    let wall_word = room.wall[idx];
                    if (wall_word & 0xFF) != 0 {
                        let ori = room.tile_type[idx] as i32;
                        if ori != 0 {
                            self.tile_map
                                .add_packed_tile(act_tx, act_ty, ori, wall_word, &lib, seed);
                        }
                    }
                }
            }
        }

        // 3. Static preset lights & ambient town flames/braziers from DS1 preset units.
        for unit in &plan.preset_units {
            if unit.unit_type != 2 {
                continue;
            }
            let Some(rec) = unit.objects_record else {
                continue;
            };
            let Some(obj_def) = self.tables.objects.get(&rec) else {
                continue;
            };
            let act_sx = (origin[0] * 5 + unit.subtile[0]) as f32;
            let act_sy = (origin[1] * 5 + unit.subtile[1]) as f32;
            if obj_def.light_diameter > 0.0 {
                self.preset_lights.push(LegacyLight {
                    world_x: act_sx,
                    world_y: act_sy,
                    radius_subtiles: (obj_def.light_diameter * 0.9).clamp(6.0, 24.0),
                    intensity: 0.95,
                    tint_rgb: obj_def.light_rgb,
                });
            }
            if matches!(obj_def.token.as_str(), "fl" | "fc" | "bf" | "br" | "to") {
                self.preset_ambient_objects.push(PresetAmbientObject {
                    subtile: [act_sx, act_sy],
                    objects_record: rec,
                    token: obj_def.token.clone(),
                    additive: obj_def.additive,
                });
            }
        }

        eprintln!(
            "d2r-legacy: loaded plan level={} act={} ({} pieces, {} wild rooms -> {} tiles in {} chunks, {} preset lights) in {:.1} ms",
            plan.level,
            plan.act + 1,
            plan.pieces.len(),
            plan.wild.rooms.len(),
            self.tile_map.tile_count(),
            self.tile_map.chunk_count(),
            self.preset_lights.len(),
            t0.elapsed().as_secs_f64() * 1e3,
        );
    }

    fn load_composite_cached(
        &mut self,
        category: &'static str,
        token: &str,
        mode: &str,
        weapon_class: &str,
        equipment: &[(Component, String)],
        palshift: Option<usize>,
    ) -> Option<CompositeActor> {
        let mut equip_sig = String::new();
        for (c, code) in equipment {
            equip_sig.push_str(c.code());
            equip_sig.push(':');
            equip_sig.push_str(code);
            equip_sig.push(';');
        }
        let key = CompositeCacheKey {
            category,
            token: token.to_ascii_lowercase(),
            mode: mode.to_ascii_lowercase(),
            weapon_class: weapon_class.to_ascii_lowercase(),
            equip_sig,
            palshift,
        };
        if let Some(cached) = self.composites.get(&key) {
            return cached.clone();
        }
        let loaded = self.load_composite_uncached(
            category,
            &key.token,
            &key.mode,
            &key.weapon_class,
            equipment,
            palshift,
        );
        self.composites.insert(key, loaded.clone());
        loaded
    }

    fn load_composite_uncached(
        &self,
        category: &str,
        token: &str,
        mode: &str,
        weapon_class: &str,
        equipment: &[(Component, String)],
        palshift: Option<usize>,
    ) -> Option<CompositeActor> {
        // Fallback chain of (mode, weapon_class) pairs so missing animation variants still render cleanly.
        let candidates: [(&str, &str); 5] = [
            (mode, weapon_class),
            (mode, "hth"),
            ("nu", weapon_class),
            ("nu", "hth"),
            ("tn", "hth"),
        ];
        let mut resolved = None;
        for &(md, wc) in &candidates {
            let cof_path = format!("data/global/{category}/{token}/cof/{token}{md}{wc}.cof");
            if self.cache.is_known_missing(&cof_path) {
                continue;
            }
            if !self.gamefiles.contains(&cof_path) {
                self.cache.mark_missing(&cof_path);
                continue;
            }
            if let Ok(cof) = self.cache.load_cof(self.gamefiles, &cof_path) {
                resolved = Some((cof, md, wc));
                break;
            }
        }
        let (cof, md, wc) = resolved?;
        let mut actor = CompositeActor::new(Arc::clone(&cof));

        for layer in &cof.layers {
            let requested = equipment
                .iter()
                .find(|(c, _)| *c == layer.component)
                .map(|(_, code)| code.as_str())
                .unwrap_or("lit");
            let comp_code = layer.component.code();
            let layer_wc = if layer.weapon_class.is_empty() {
                wc
            } else {
                layer.weapon_class.as_str()
            };
            let try_codes: [&str; 2] = if requested.eq_ignore_ascii_case("lit") {
                ["lit", ""]
            } else {
                [requested, "lit"]
            };
            for equip_code in try_codes {
                if equip_code.is_empty() {
                    continue;
                }
                let dcc_path = format!(
                    "data/global/{category}/{token}/{comp_code}/{token}{comp_code}{equip_code}{md}{layer_wc}.dcc"
                );
                if self.cache.is_known_missing(&dcc_path) {
                    continue;
                }
                if !self.gamefiles.contains(&dcc_path) {
                    self.cache.mark_missing(&dcc_path);
                    continue;
                }
                if let Ok(dcc) = self.cache.load_dcc(self.gamefiles, &dcc_path) {
                    actor.set_component(layer.component, dcc);
                    break;
                }
            }
        }

        if actor.attached_layer_count() == 0 {
            return None;
        }

        if let Some(table_index) = palshift {
            let ps_path = format!("data/global/{category}/{token}/cof/palshift.dat");
            if !self.cache.is_known_missing(&ps_path) {
                if self.gamefiles.contains(&ps_path) {
                    if let Ok(ps) = self.cache.load_palshift(self.gamefiles, &ps_path) {
                        actor.set_default_palshift(ps, table_index);
                    }
                } else {
                    self.cache.mark_missing(&ps_path);
                }
            }
        }
        Some(actor)
    }

    fn load_sprite_cached(&mut self, path: &str) -> Option<CachedSprite> {
        let key = path.to_ascii_lowercase();
        if let Some(existing) = self.sprites.get(&key) {
            return existing.clone();
        }
        let result = if self.cache.is_known_missing(&key) {
            None
        } else if !self.gamefiles.contains(&key) {
            self.cache.mark_missing(&key);
            None
        } else if key.ends_with(".dcc") {
            self.cache.load_dcc(self.gamefiles, &key).ok().map(CachedSprite::Dcc)
        } else {
            self.cache.load_dc6(self.gamefiles, &key).ok().map(CachedSprite::Dc6)
        };
        self.sprites.insert(key, result.clone());
        result
    }

    fn resolve_object_sprite(&mut self, token: &str, mode: u8, additive: bool) -> Option<LegacyActorSprite> {
        if token.is_empty() {
            return None;
        }
        let md = match mode {
            1 => "op",
            2 => "on",
            _ => "nu",
        };
        // First try full COF composite under data/global/objects/<tok>/.
        if let Some(comp) = self.load_composite_cached("objects", token, md, "hth", &[], None) {
            return Some(LegacyActorSprite::Composite {
                actor: comp,
                direction: 0,
                frame: 0,
            });
        }
        // Fallback: single-layer TR DCC (e.g. campfire flame fltrlitnuhth.dcc).
        for try_md in [md, "nu", "on"] {
            let dcc_path = format!("data/global/objects/{token}/tr/{token}trlit{try_md}hth.dcc");
            if let Some(CachedSprite::Dcc(dcc)) = self.load_sprite_cached(&dcc_path) {
                return Some(LegacyActorSprite::Dcc {
                    sprite: dcc,
                    direction: 0,
                    frame: 0,
                    palshift: None,
                    blend: if additive {
                        LegacyBlendMode::Additive
                    } else {
                        LegacyBlendMode::Opaque
                    },
                });
            }
        }
        None
    }

    fn resolve_missile_sprite(&mut self, cel_file: &str) -> Option<CachedSprite> {
        if cel_file.is_empty() {
            return None;
        }
        let dcc_path = format!("data/global/missiles/{cel_file}.dcc");
        if let Some(s) = self.load_sprite_cached(&dcc_path) {
            return Some(s);
        }
        let dc6_path = format!("data/global/missiles/{cel_file}.dc6");
        self.load_sprite_cached(&dc6_path)
    }

    fn resolve_ground_item_sprite(&mut self, code: &str, is_gold: bool) -> Option<Arc<Dc6>> {
        let code_lc = code.to_ascii_lowercase();
        let flip = self
            .tables
            .item_flippies
            .get(&code_lc)
            .cloned()
            .unwrap_or_else(|| if is_gold { "flpgld".into() } else { "flpbox".into() });
        let path = format!("data/global/items/{flip}.dc6");
        if let Some(CachedSprite::Dc6(dc6)) = self.load_sprite_cached(&path) {
            return Some(dc6);
        }
        let fallback = if is_gold {
            "data/global/items/flpgld.dc6"
        } else {
            "data/global/items/flpbox.dc6"
        };
        match self.load_sprite_cached(fallback) {
            Some(CachedSprite::Dc6(dc6)) => Some(dc6),
            _ => None,
        }
    }

    /// Renders one complete classic 2D frame on CPU and presents it onto `swap` via [`LegacyBlitPass`].
    pub fn render_and_present(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        swap: &wgpu::Texture,
        input: &LegacyFrameInput,
    ) -> Result<LegacyFrameOutput, String> {
        self.sync_active_plan();
        let pl2 = self.ensure_act_palette(input.act)?;

        let swap_size = (swap.width(), swap.height());
        let viewport = self.viewport_for(swap_size, input.camera_subtile);
        self.last_viewport = Some(viewport);

        let ambient_light = input
            .level_id
            .and_then(|id| self.tables.levels.get(&id))
            .map_or(22, |info| info.ambient_light);

        let mut actors: Vec<LegacyActor> = Vec::with_capacity(
            1 + input.monsters.len() + input.objects.len() + input.ground_items.len() + input.other_players.len(),
        );
        let mut missiles: Vec<LegacyMissile> = Vec::with_capacity(input.missiles.len() + 8);
        let mut lights: Vec<LegacyLight> = Vec::with_capacity(self.preset_lights.len() + 8);
        lights.extend_from_slice(&self.preset_lights);

        let mut unit_bounds = Vec::with_capacity(input.monsters.len());
        let mut unit_name_anchors = Vec::with_capacity(input.monsters.len());
        let mut object_bounds = Vec::with_capacity(input.objects.len());
        let mut object_roots = Vec::with_capacity(input.objects.len());
        let mut stash_root = None;
        let mut item_bounds = Vec::with_capacity(input.ground_items.len());
        let mut player_bounds = Vec::with_capacity(input.other_players.len());

        // 1. Local hero + player light radius.
        let mut hero_pos = None;
        if let Some(hero) = &input.hero {
            hero_pos = Some((hero.subtile[0], hero.subtile[1]));
            lights.push(LegacyLight {
                world_x: hero.subtile[0],
                world_y: hero.subtile[1],
                radius_subtiles: 15.0,
                intensity: 0.85,
                tint_rgb: [1.03, 1.02, 1.00],
            });
            let tok = hero_class_token(hero.class);
            let (def_wc, def_eq) = hero_default_weapon(hero.class);
            let wc = if hero.weapon_class.is_empty() {
                def_wc
            } else {
                hero.weapon_class.as_str()
            };
            let equip: Vec<(Component, String)> = if hero.equipment.is_empty() {
                def_eq.iter().map(|&(c, s)| (c, s.to_owned())).collect()
            } else {
                hero.equipment.clone()
            };
            if let Some(comp) = self.load_composite_cached("chars", tok, hero.mode.code(), wc, &equip, None) {
                let dir = classic_dir_to_dcc(hero.dir64, comp.cof.directions);
                let fpd = comp.cof.frames_per_direction.max(1);
                let frame = ((hero.anim_time_s.max(0.0) * comp.cof.fps()) as usize) % fpd;
                actors.push(LegacyActor {
                    world_x: hero.subtile[0],
                    world_y: hero.subtile[1],
                    sprite: LegacyActorSprite::Composite {
                        actor: comp,
                        direction: dir,
                        frame,
                    },
                    cast_shadow: !matches!(hero.mode, LegacyHeroMode::Dead),
                    selected: false,
                });
            }
        }

        // 2. Other players.
        for peer in &input.other_players {
            let tok = hero_class_token(peer.class);
            let (def_wc, def_eq) = hero_default_weapon(peer.class);
            let equip: Vec<(Component, String)> = def_eq.iter().map(|&(c, s)| (c, s.to_owned())).collect();
            if let Some(comp) = self.load_composite_cached("chars", tok, peer.mode.code(), def_wc, &equip, None) {
                let dir = classic_dir_to_dcc(peer.dir64, comp.cof.directions);
                let fpd = comp.cof.frames_per_direction.max(1);
                let frame = ((peer.anim_time_s.max(0.0) * comp.cof.fps()) as usize) % fpd;
                let sprite = LegacyActorSprite::Composite {
                    actor: comp,
                    direction: dir,
                    frame,
                };
                if let Some(rel) = sprite.sprite_bounds() {
                    player_bounds.push((
                        peer.player_id,
                        viewport.world_box_to_screen(peer.subtile[0], peer.subtile[1], rel),
                    ));
                }
                actors.push(LegacyActor {
                    world_x: peer.subtile[0],
                    world_y: peer.subtile[1],
                    sprite,
                    cast_shadow: !matches!(peer.mode, LegacyHeroMode::Dead),
                    selected: false,
                });
            }
        }

        // 3. Monsters & Town NPCs.
        for mob in &input.monsters {
            let Some(def) = self.tables.monsters.get(&mob.class_id).cloned() else {
                continue;
            };
            let md = monmode_code(mob.mode);
            if let Some(comp) = self.load_composite_cached(
                "monsters",
                &def.code,
                md,
                &def.base_w,
                &def.equipment,
                mob.palshift,
            ) {
                let dir = classic_dir_to_dcc(mob.dir64, comp.cof.directions);
                let fpd = comp.cof.frames_per_direction.max(1);
                let frame = if mob.mode == 12 {
                    fpd.saturating_sub(1)
                } else if mob.mode == 0 {
                    ((mob.anim_time_s.max(0.0) * comp.cof.fps()) as usize).min(fpd - 1)
                } else {
                    ((mob.anim_time_s.max(0.0) * comp.cof.fps()) as usize) % fpd
                };
                let sprite = LegacyActorSprite::Composite {
                    actor: comp,
                    direction: dir,
                    frame,
                };
                let rel = sprite.sprite_bounds().unwrap_or([-18, -56, 18, 4]);
                let rect = viewport.world_box_to_screen(mob.subtile[0], mob.subtile[1], rel);
                unit_bounds.push((mob.supplier_key, rect));
                unit_name_anchors.push((
                    mob.supplier_key,
                    [rect[0] + rect[2] * 0.5, rect[1]],
                ));
                actors.push(LegacyActor {
                    world_x: mob.subtile[0],
                    world_y: mob.subtile[1],
                    sprite,
                    cast_shadow: mob.mode != 12,
                    selected: mob.selected,
                });
            }
        }

        // 4. Server Objects (stash, waypoint, chests, shrines, doors, portals, campfires).
        for obj in &input.objects {
            let Some(def) = self.tables.objects.get(&obj.objects_record).cloned() else {
                continue;
            };
            if def.light_diameter > 0.0 {
                lights.push(LegacyLight {
                    world_x: obj.subtile[0],
                    world_y: obj.subtile[1],
                    radius_subtiles: (def.light_diameter * 0.9).clamp(6.0, 24.0),
                    intensity: 0.95,
                    tint_rgb: def.light_rgb,
                });
            }
            let (root_x, root_y) = viewport.world_to_screen(obj.subtile[0], obj.subtile[1]);
            object_roots.push((obj.supplier_key, [root_x, root_y]));
            if obj.objects_record == 267 {
                stash_root = Some((obj.supplier_key, [root_x, root_y]));
            }
            if let Some(mut sprite) = self.resolve_object_sprite(&def.token, obj.mode, def.additive) {
                match &mut sprite {
                    LegacyActorSprite::Composite { actor, frame, .. } => {
                        let fpd = actor.cof.frames_per_direction.max(1);
                        *frame = ((obj.anim_time_s.max(0.0) * actor.cof.fps()) as usize) % fpd;
                    }
                    LegacyActorSprite::Dcc { sprite: dcc, frame, .. } => {
                        let fpd = (dcc.frames_per_direction as usize).max(1);
                        *frame = ((obj.anim_time_s.max(0.0) * 16.0) as usize) % fpd;
                    }
                    LegacyActorSprite::Dc6 { sprite: dc6, frame, .. } => {
                        let fpd = (dc6.frames_per_direction as usize).max(1);
                        *frame = ((obj.anim_time_s.max(0.0) * 16.0) as usize) % fpd;
                    }
                }
                let rel = sprite.sprite_bounds().unwrap_or([-24, -48, 24, 12]);
                object_bounds.push((
                    obj.supplier_key,
                    viewport.world_box_to_screen(obj.subtile[0], obj.subtile[1], rel),
                ));
                if def.additive {
                    if let LegacyActorSprite::Dcc { sprite: dcc, direction, frame, .. } = sprite {
                        missiles.push(LegacyMissile {
                            world_x: obj.subtile[0],
                            world_y: obj.subtile[1],
                            z_px: 0,
                            sprite: LegacyMissileSprite::Dcc {
                                sprite: dcc,
                                direction,
                                frame,
                            },
                            blend: LegacyBlendMode::Additive,
                            full_bright: true,
                        });
                        continue;
                    }
                }
                actors.push(LegacyActor {
                    world_x: obj.subtile[0],
                    world_y: obj.subtile[1],
                    sprite,
                    cast_shadow: !def.additive,
                    selected: obj.selected,
                });
            } else {
                // Still publish pickable object bounds even for light-only / tile-baked objects (e.g. town waypoint pad).
                object_bounds.push((
                    obj.supplier_key,
                    viewport.world_box_to_screen(obj.subtile[0], obj.subtile[1], [-24, -36, 24, 12]),
                ));
            }
        }

        // 4b. Static ambient preset flames (campfires/braziers) not already provided as live server objects.
        let preset_ambients = self.preset_ambient_objects.clone();
        for amb in &preset_ambients {
            let duplicated = input.objects.iter().any(|o| {
                (o.subtile[0] - amb.subtile[0]).abs() <= 2.5
                    && (o.subtile[1] - amb.subtile[1]).abs() <= 2.5
                    && o.objects_record == amb.objects_record
            });
            if duplicated {
                continue;
            }
            if let Some(mut sprite) = self.resolve_object_sprite(&amb.token, 0, amb.additive) {
                match &mut sprite {
                    LegacyActorSprite::Dcc { sprite: dcc, frame, .. } => {
                        let fpd = (dcc.frames_per_direction as usize).max(1);
                        *frame = ((input.time_s.max(0.0) * 16.0) as usize) % fpd;
                        if amb.additive {
                            missiles.push(LegacyMissile {
                                world_x: amb.subtile[0],
                                world_y: amb.subtile[1],
                                z_px: 0,
                                sprite: LegacyMissileSprite::Dcc {
                                    sprite: Arc::clone(dcc),
                                    direction: 0,
                                    frame: *frame,
                                },
                                blend: LegacyBlendMode::Additive,
                                full_bright: true,
                            });
                            continue;
                        }
                    }
                    LegacyActorSprite::Composite { actor, frame, .. } => {
                        let fpd = actor.cof.frames_per_direction.max(1);
                        *frame = ((input.time_s.max(0.0) * actor.cof.fps()) as usize) % fpd;
                    }
                    _ => {}
                }
                actors.push(LegacyActor {
                    world_x: amb.subtile[0],
                    world_y: amb.subtile[1],
                    sprite,
                    cast_shadow: false,
                    selected: false,
                });
            }
        }

        // 5. Ground items.
        for item in &input.ground_items {
            if let Some(dc6) = self.resolve_ground_item_sprite(&item.code, item.is_gold) {
                let frame = (dc6.frames_per_direction as usize).saturating_sub(1);
                let sprite = LegacyActorSprite::Dc6 {
                    sprite: dc6,
                    direction: 0,
                    frame,
                    palshift: None,
                    blend: LegacyBlendMode::Opaque,
                };
                let rel = sprite.sprite_bounds().unwrap_or([-12, -16, 12, 4]);
                item_bounds.push((
                    item.supplier_key,
                    viewport.world_box_to_screen(item.subtile[0], item.subtile[1], rel),
                ));
                actors.push(LegacyActor {
                    world_x: item.subtile[0],
                    world_y: item.subtile[1],
                    sprite,
                    cast_shadow: false,
                    selected: false,
                });
            } else {
                item_bounds.push((
                    item.supplier_key,
                    viewport.world_box_to_screen(item.subtile[0], item.subtile[1], [-12, -16, 12, 4]),
                ));
            }
        }

        // 6. Active missiles & spells.
        for mis in &input.missiles {
            let Some(def) = self.tables.missiles.get(&mis.missile_id).cloned() else {
                continue;
            };
            if def.light_diameter > 0.0 {
                lights.push(LegacyLight {
                    world_x: mis.subtile[0],
                    world_y: mis.subtile[1],
                    radius_subtiles: (def.light_diameter * 0.85).clamp(4.0, 18.0),
                    intensity: 0.9,
                    tint_rgb: def.light_rgb,
                });
            }
            if let Some(cached) = self.resolve_missile_sprite(&def.cel_file) {
                let sprite = match cached {
                    CachedSprite::Dcc(dcc) => {
                        let dir = classic_dir_to_dcc(mis.dir64, dcc.direction_count());
                        let fpd = (dcc.frames_per_direction as usize).max(1);
                        let frame = ((mis.anim_time_s.max(0.0) * 20.0) as usize) % fpd;
                        LegacyMissileSprite::Dcc {
                            sprite: dcc,
                            direction: dir,
                            frame,
                        }
                    }
                    CachedSprite::Dc6(dc6) => {
                        let dir = classic_dir_to_dcc(mis.dir64, dc6.directions as usize);
                        let fpd = (dc6.frames_per_direction as usize).max(1);
                        let frame = ((mis.anim_time_s.max(0.0) * 20.0) as usize) % fpd;
                        LegacyMissileSprite::Dc6 {
                            sprite: dc6,
                            direction: dir,
                            frame,
                        }
                    }
                };
                missiles.push(LegacyMissile {
                    world_x: mis.subtile[0],
                    world_y: mis.subtile[1],
                    z_px: mis.z_px,
                    sprite,
                    blend: def.blend,
                    full_bright: def.full_bright,
                });
            }
        }

        // 7. Software render classic 2D frame.
        let resolution = self.renderer.config().resolution;
        let frame = self.renderer.render_with_tile_map(
            &self.tile_map,
            &actors,
            &missiles,
            &lights,
            ambient_light,
            hero_pos,
            3,
            &pl2,
            input.camera_subtile[0],
            input.camera_subtile[1],
        );

        // 8. Upload RGBA8 framebuffer and draw fullscreen pillarboxed/widescreen blit onto `swap`.
        let swap_format = swap.format();
        if self.blit.as_ref().is_none_or(|(fmt, _)| *fmt != swap_format) {
            let pass = LegacyBlitPass::new(device, swap_format, resolution);
            self.blit = Some((swap_format, pass));
        }
        let (_, blit) = self.blit.as_mut().expect("blit initialized");
        blit.upload_frame(device, queue, frame.width, frame.height, &frame.rgba);

        let view = swap.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("d2r-legacy-present-encoder"),
        });
        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("d2r-legacy-present-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            blit.draw(queue, &mut rpass, swap_size, self.emulation, self.aspect);
        }
        queue.submit(Some(encoder.finish()));

        Ok(LegacyFrameOutput {
            viewport,
            unit_bounds,
            unit_name_anchors,
            object_bounds,
            object_roots,
            stash_root,
            item_bounds,
            player_bounds,
        })
    }
}

fn aspect_from_env() -> LegacyAspectMode {
    match std::env::var("D2R_LEGACY_ASPECT").ok().as_deref() {
        Some("widescreen" | "stretch" | "fit") => LegacyAspectMode::WidescreenFit,
        _ => LegacyAspectMode::Pillarbox4x3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2r_legacy::cof::{classic_dir_to_dcc, delta_to_dir64};
    use d2r_legacy::dt1::Dt1;
    use d2r_legacy::palette::{Palette, Pl2};

    #[test]
    fn hero_tokens_and_monmode_codes_cover_all_classes() {
        assert_eq!(hero_class_token(0), "am");
        assert_eq!(hero_class_token(1), "so");
        assert_eq!(hero_class_token(2), "ne");
        assert_eq!(hero_class_token(3), "pa");
        assert_eq!(hero_class_token(4), "ba");
        assert_eq!(hero_class_token(5), "dz");
        assert_eq!(hero_class_token(6), "ai");
        // Warlock falls back cleanly to classic Necromancer token.
        assert_eq!(hero_class_token(7), "ne");

        assert_eq!(monmode_code(0), "dt");
        assert_eq!(monmode_code(1), "nu");
        assert_eq!(monmode_code(2), "wl");
        assert_eq!(monmode_code(4), "a1");
        assert_eq!(monmode_code(12), "dd");
        assert_eq!(monmode_code(15), "rn");
    }

    #[test]
    fn viewport_roundtrip_and_direction_mapping_in_render_host() {
        for src in [(640, 480), (800, 600)] {
            for aspect in [LegacyAspectMode::Pillarbox4x3, LegacyAspectMode::WidescreenFit] {
                let vp = LegacyViewport::new(src, (1920, 1080), aspect, (157.0, 82.0));
                let (sx, sy) = vp.world_to_screen(160.5, 79.5);
                let (wx, wy) = vp.screen_to_world(sx, sy).expect("in viewport");
                assert!((wx - 160.5).abs() < 1e-3 && (wy - 79.5).abs() < 1e-3);
            }
        }
        assert_eq!(classic_dir_to_dcc(delta_to_dir64(1.0, 1.0), 8), 4);
        assert_eq!(classic_dir_to_dcc(delta_to_dir64(0.0, -1.0), 8), 2);
    }

    #[test]
    fn tile_map_culling_bounds_stay_compact() {
        let (min_tx, max_tx, min_ty, max_ty) =
            LegacyTileMap::visible_tile_bounds(157.0, 82.0, 800, 600, 3);
        assert!(max_tx - min_tx < 40);
        assert!(max_ty - min_ty < 40);
        let pl2 = Pl2::synthetic_from_palette(Palette::grayscale());
        let mut renderer = LegacyRenderer::new(LegacyRenderConfig::default());
        let map = LegacyTileMap::new();
        let frame = renderer.render_with_tile_map(&map, &[], &[], &[], 20, None, 3, &pl2, 157.0, 82.0);
        assert_eq!((frame.width, frame.height), (800, 600));
        let _ = std::mem::size_of::<Dt1>();
    }

    #[test]
    #[ignore = "requires installed D2R game files"]
    fn casc_legacy_world_view_tables_and_palettes_load() {
        let _ = gamefiles::require();
        let opts = LegacyVideoOptions::default();
        let mut view = LegacyWorldView::open(&opts).expect("open LegacyWorldView");
        for act in 0..5u8 {
            let pl2 = view.ensure_act_palette(act).expect("load act pal.pl2");
            assert_eq!(pl2.apply_light(128, 31), 128);
        }
        for tok in ["am", "so", "ne", "pa", "ba", "dz", "ai"] {
            let comp = view
                .load_composite_cached("chars", tok, "tn", "hth", &[], None)
                .unwrap_or_else(|| panic!("expected hero {tok} composite"));
            assert!(comp.attached_layer_count() >= 4);
        }
        // Verify Act 1 Fallen & Akara / Charsi / Campfire resolve via tables.
        assert!(view.tables.monsters.contains_key(&19), "Fallen row 19");
        assert!(view.tables.monsters.contains_key(&148), "Akara row 148");
        assert!(view.resolve_object_sprite("fl", 0, true).is_some(), "campfire flame");
        assert!(view.missile_for_skill(36).is_some(), "Fire Bolt missile");
    }
}
