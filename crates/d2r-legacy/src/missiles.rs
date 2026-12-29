//! Classic Diablo II 2D table-driven skill & missile simulation and sprite emitter.
//!
//! Parses installed `data/global/excel/missiles.txt` and `data/global/excel/skills.txt`,
//! steps deterministic 25 Hz classic missile trajectories with smooth sub-frame interpolation,
//! spawns sub-missile trails and hit bursts (`CltSubMissile1..3`, `CltHitSubMissile1..4`,
//! `ExplosionMissile`), and resolves `data/global/missiles/{celfile}.{dcc,dc6}` sprites
//! into [`LegacyMissileDrawCall`] entries ready for the classic software compositor.

use crate::cache::LegacyAssetCache;
use crate::cof::{classic_dir_to_dcc, delta_to_dir64};
use crate::dc6::Dc6;
use crate::dcc::Dcc;
use crate::renderer::{
    LegacyActorSprite, LegacyBlendMode, LegacyLight, LegacyMissile, LegacyMissileSprite,
};
use crate::{LegacyError, Result};
use d2r_assets::gamefiles::GameFiles;
use std::collections::{HashMap, HashSet};
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

/// Classic Diablo II simulation tick frequency (25 Hz).
pub const LEGACY_TICK_HZ: f32 = 25.0;

/// Fixed duration of one classic simulation tick in seconds (`0.04 s`).
pub const LEGACY_TICK_DT: f32 = 1.0 / LEGACY_TICK_HZ;

/// Installed CASC path of `missiles.txt`.
pub const MISSILES_TXT_PATH: &str = "data/global/excel/missiles.txt";

/// Installed CASC path of `skills.txt`.
pub const SKILLS_TXT_PATH: &str = "data/global/excel/skills.txt";

/// Maximum simulation ticks stepped in a single [`LegacyMissileSim::update`] call
/// to guard against stalls or tab-switch hitches.
const MAX_TICKS_PER_UPDATE: u32 = 10;

/// Maximum live missile instances retained simultaneously in one simulation.
const MAX_ACTIVE_MISSILES: usize = 2048;

/// Unique monotonic identifier for a live simulated missile instance.
pub type MissileInstanceId = u64;

/// Parsed row from `data/global/excel/missiles.txt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyMissileDef {
    /// `*ID` column (numeric missile identifier).
    pub id: u16,
    /// `Missile` column (unique table key).
    pub name: String,
    /// Normalized `CelFile` relative path under `data/global/missiles/` (empty when `"null"`).
    pub cel_file: String,
    /// `AnimLen` column (frames per direction in the missile animation).
    pub anim_len: u16,
    /// `AnimSpeed` column (`16` = 1 frame per 25 Hz tick, `8` = 0.5 frames/tick).
    pub anim_speed: u16,
    /// `RandStart` column (random initial frame bound).
    pub rand_start: u16,
    /// `SubLoop` flag (enables looping within `sub_start..sub_stop`).
    pub sub_loop: bool,
    /// `SubStart` frame index.
    pub sub_start: u16,
    /// `SubStop` frame index.
    pub sub_stop: u16,
    /// `Dir` / `NumDirections` column (`1`, `4`, `8`, `16`, or `32`).
    pub dir: u8,
    /// `Vel` initial velocity in classic units.
    pub vel: i16,
    /// `MaxVel` velocity cap in classic units.
    pub max_vel: i16,
    /// `Accel` velocity delta applied every 5th tick in fixed-point units.
    pub accel: i16,
    /// Base `Range` lifetime in 25 Hz ticks.
    pub range: u16,
    /// Additional ticks per skill level beyond level 1 (`LevRange` or `(lvl * N)` formula).
    pub lev_range: u16,
    /// `Light` radius value from table (`0` = no dynamic light).
    pub light: u8,
    /// `Red` light channel (`0..=255`).
    pub red: u8,
    /// `Green` light channel (`0..=255`).
    pub green: u8,
    /// `Blue` light channel (`0..=255`).
    pub blue: u8,
    /// `InitSteps` initial fast-forward steps applied on spawn.
    pub init_steps: u16,
    /// `Activate` delay ticks before collision/activation triggers.
    pub activate: u16,
    /// `LoopAnim` flag (`true` loops full animation; `false` plays once and clamps).
    pub loop_anim: bool,
    /// `Trans` translucency mode (`0` = opaque, `1` = additive, `2` = alpha 50%, `3` = alpha 75%).
    pub trans: u8,
    /// `pCltDoFunc` / `CltDoFunc` client behavior handler id.
    pub clt_do_func: u16,
    /// `pCltHitFunc` / `CltHitFunc` client hit handler id.
    pub clt_hit_func: u16,
    /// `CltSubMissile1..3` child missile names spawned during flight.
    pub clt_sub_missiles: [Option<String>; 3],
    /// `CltHitSubMissile1..4` child missile names spawned on impact or expiry.
    pub clt_hit_sub_missiles: [Option<String>; 4],
    /// `ExplosionMissile` visual explosion spawned on impact when present.
    pub explosion_missile: Option<String>,
    /// `CltSrcTown` source town rendering/spawn flag.
    pub clt_src_town: u8,
    /// `ClientSend` synchronization flag.
    pub client_send: bool,
    /// `AlwaysExplode` flag (triggers hit burst at range expiry as well as contact).
    pub always_explode: bool,
}

impl LegacyMissileDef {
    /// Resolves `Trans` into a [`LegacyBlendMode`] for `pal.pl2` compositing.
    #[inline]
    pub fn blend_mode(&self) -> LegacyBlendMode {
        match self.trans {
            1 => LegacyBlendMode::Additive,
            2 => LegacyBlendMode::Alpha50,
            3 => LegacyBlendMode::Alpha75,
            4 => LegacyBlendMode::Alpha25,
            _ => LegacyBlendMode::Opaque,
        }
    }

    /// Returns `true` when the missile should render full-bright (ignoring ambient darkness).
    #[inline]
    pub fn full_bright(&self) -> bool {
        self.trans == 1 || self.light > 0
    }

    /// Dynamic radial light radius in subtiles (`0.0` when unlit).
    #[inline]
    pub fn light_radius_subtiles(&self) -> f32 {
        if self.light == 0 {
            0.0
        } else {
            (f32::from(self.light) * 1.15).clamp(2.0, 20.0)
        }
    }

    /// Normalized RGB light color tint in `[0.0, 1.0]` derived from `(Red, Green, Blue)`.
    #[inline]
    pub fn light_rgb_norm(&self) -> [f32; 3] {
        if self.red == 0 && self.green == 0 && self.blue == 0 {
            return [1.0, 1.0, 1.0];
        }
        [
            f32::from(self.red) / 255.0,
            f32::from(self.green) / 255.0,
            f32::from(self.blue) / 255.0,
        ]
    }

    /// Returns the effective lifetime in 25 Hz ticks for `skill_level` (1-based).
    #[inline]
    pub fn range_for_level(&self, skill_level: u16) -> u16 {
        let lvl_bonus = skill_level.saturating_sub(1);
        let total = self
            .range
            .saturating_add(self.lev_range.saturating_mul(lvl_bonus));
        if total > 0 {
            total
        } else if self.anim_len > 0 {
            self.anim_len
        } else {
            1
        }
    }

    /// Quantized direction count (`1`, `4`, `8`, `16`, or `32`).
    #[inline]
    pub fn normalized_dir_count(&self) -> usize {
        match self.dir {
            0 | 1 => 1,
            2..=4 => 4,
            5..=8 => 8,
            9..=16 => 16,
            _ => 32,
        }
    }

    /// Initial fixed-point path velocity `(Vel << 8) * 75 / 100`.
    #[inline]
    pub fn stored_vel_fp(&self) -> i32 {
        (i32::from(self.vel.max(0)) << 8) * 75 / 100
    }

    /// Maximum fixed-point path velocity `(max(Vel, MaxVel) << 8)`.
    #[inline]
    pub fn max_vel_fp(&self) -> i32 {
        i32::from(self.max_vel.max(self.vel).max(0)) << 8
    }

    /// Computes the active sprite frame index for a missile at interpolated age `age_ticks_f`.
    pub fn frame_for_tick(
        &self,
        age_ticks_f: f32,
        remaining_ticks: u32,
        start_frame: u16,
        sprite_frames: usize,
    ) -> usize {
        let max_frames = if sprite_frames == 0 {
            usize::from(self.anim_len.max(1))
        } else if self.anim_len > 0 {
            usize::from(self.anim_len).min(sprite_frames)
        } else {
            sprite_frames
        };
        if max_frames <= 1 {
            return 0;
        }
        let speed = if self.anim_speed == 0 {
            16.0
        } else {
            f32::from(self.anim_speed)
        };
        let raw_step = (age_ticks_f.max(0.0) * (speed / 16.0)).floor() as usize;
        let offset = usize::from(start_frame) % max_frames;

        if self.sub_loop {
            let sub_start = usize::from(self.sub_start).min(max_frames - 1);
            let sub_stop = usize::from(self.sub_stop)
                .clamp(sub_start + 1, max_frames);
            let tail_frames = max_frames.saturating_sub(sub_stop);
            if tail_frames > 0 && (remaining_ticks as usize) <= tail_frames {
                let tail_idx = sub_stop + tail_frames.saturating_sub(remaining_ticks as usize);
                return tail_idx.min(max_frames - 1);
            }
            let progressed = raw_step + offset;
            if progressed < sub_stop {
                progressed
            } else {
                let span = (sub_stop - sub_start).max(1);
                sub_start + ((progressed - sub_start) % span)
            }
        } else if self.loop_anim {
            (raw_step + offset) % max_frames
        } else {
            (raw_step + offset).min(max_frames - 1)
        }
    }
}

/// Parsed `missiles.txt` table indexed by numeric `*ID` and case-insensitive `Missile` name.
#[derive(Clone, Debug, Default)]
pub struct LegacyMissileTable {
    defs: Vec<LegacyMissileDef>,
    by_id: HashMap<u16, usize>,
    by_name: HashMap<String, usize>,
}

impl LegacyMissileTable {
    /// Parses a tab-separated `missiles.txt` string (both classic 1.14d and D2R layouts).
    pub fn from_tsv(text: &str) -> Self {
        let mut lines = text.lines();
        let Some(header) = lines.next() else {
            return Self::default();
        };
        let cols: Vec<&str> = header
            .trim_end_matches('\r')
            .split('\t')
            .map(str::trim)
            .collect();
        let find = |names: &[&str]| {
            names.iter().find_map(|target| {
                cols.iter()
                    .position(|h| h.eq_ignore_ascii_case(target))
            })
        };

        let c_id = find(&["*ID", "Id", "ID"]);
        let c_name = find(&["Missile"]);
        let c_cel = find(&["CelFile"]);
        let c_anim_len = find(&["AnimLen"]);
        let c_anim_speed = find(&["AnimSpeed"]);
        let c_rand_start = find(&["RandStart"]);
        let c_sub_loop = find(&["SubLoop"]);
        let c_sub_start = find(&["SubStart"]);
        let c_sub_stop = find(&["SubStop"]);
        let c_dir = find(&["NumDirections", "Dir"]);
        let c_vel = find(&["Vel"]);
        let c_max_vel = find(&["MaxVel"]);
        let c_accel = find(&["Accel"]);
        let c_range = find(&["Range"]);
        let c_lev_range = find(&["LevRange"]);
        let c_light = find(&["Light"]);
        let c_red = find(&["Red"]);
        let c_green = find(&["Green"]);
        let c_blue = find(&["Blue"]);
        let c_init_steps = find(&["InitSteps"]);
        let c_activate = find(&["Activate"]);
        let c_loop_anim = find(&["LoopAnim"]);
        let c_trans = find(&["Trans"]);
        let c_clt_do = find(&["pCltDoFunc", "CltDoFunc"]);
        let c_clt_hit = find(&["pCltHitFunc", "CltHitFunc"]);
        let c_sub1 = find(&["CltSubMissile1"]);
        let c_sub2 = find(&["CltSubMissile2"]);
        let c_sub3 = find(&["CltSubMissile3"]);
        let c_hsub1 = find(&["CltHitSubMissile1"]);
        let c_hsub2 = find(&["CltHitSubMissile2"]);
        let c_hsub3 = find(&["CltHitSubMissile3"]);
        let c_hsub4 = find(&["CltHitSubMissile4"]);
        let c_expl = find(&["ExplosionMissile"]);
        let c_clt_src_town = find(&["CltSrcTown"]);
        let c_client_send = find(&["ClientSend"]);
        let c_always_explode = find(&["AlwaysExplode"]);

        let mut table = Self::default();
        for line in lines {
            let trimmed = line.trim_end_matches('\r');
            if trimmed.is_empty() {
                continue;
            }
            let row: Vec<&str> = trimmed.split('\t').collect();
            let cell = |col: Option<usize>| -> &str {
                col.and_then(|i| row.get(i)).map_or("", |s| s.trim())
            };
            let Some(id) = cell(c_id).parse::<u16>().ok() else {
                continue;
            };
            let name = cell(c_name).to_owned();
            if name.is_empty() || name.eq_ignore_ascii_case("Expansion") {
                continue;
            }
            let cel_file = normalize_celfile(cell(c_cel));
            let (parsed_range, formula_lev_range) = parse_range_expr(cell(c_range));
            let explicit_lev_range = parse_u16_or(cell(c_lev_range), 0);
            let lev_range = if explicit_lev_range > 0 {
                explicit_lev_range
            } else {
                formula_lev_range
            };
            let vel = parse_i16_or(cell(c_vel), 0);
            let max_vel = parse_i16_or(cell(c_max_vel), vel);

            let def = LegacyMissileDef {
                id,
                name: name.clone(),
                cel_file,
                anim_len: parse_u16_or(cell(c_anim_len), 1),
                anim_speed: parse_u16_or(cell(c_anim_speed), 16),
                rand_start: parse_u16_or(cell(c_rand_start), 0),
                sub_loop: parse_bool_flag(cell(c_sub_loop)),
                sub_start: parse_u16_or(cell(c_sub_start), 0),
                sub_stop: parse_u16_or(cell(c_sub_stop), 0),
                dir: parse_u8_or(cell(c_dir), 1).max(1),
                vel,
                max_vel,
                accel: parse_i16_or(cell(c_accel), 0),
                range: parsed_range,
                lev_range,
                light: parse_u8_or(cell(c_light), 0),
                red: parse_u8_or(cell(c_red), 0),
                green: parse_u8_or(cell(c_green), 0),
                blue: parse_u8_or(cell(c_blue), 0),
                init_steps: parse_u16_or(cell(c_init_steps), 0),
                activate: parse_u16_or(cell(c_activate), 0),
                loop_anim: parse_bool_flag(cell(c_loop_anim)),
                trans: parse_u8_or(cell(c_trans), 0),
                clt_do_func: parse_u16_or(cell(c_clt_do), 0),
                clt_hit_func: parse_u16_or(cell(c_clt_hit), 0),
                clt_sub_missiles: [
                    parse_opt_name(cell(c_sub1)),
                    parse_opt_name(cell(c_sub2)),
                    parse_opt_name(cell(c_sub3)),
                ],
                clt_hit_sub_missiles: [
                    parse_opt_name(cell(c_hsub1)),
                    parse_opt_name(cell(c_hsub2)),
                    parse_opt_name(cell(c_hsub3)),
                    parse_opt_name(cell(c_hsub4)),
                ],
                explosion_missile: parse_opt_name(cell(c_expl)),
                clt_src_town: parse_u8_or(cell(c_clt_src_town), 0),
                client_send: parse_bool_flag(cell(c_client_send)),
                always_explode: parse_bool_flag(cell(c_always_explode)),
            };
            let idx = table.defs.len();
            table.by_id.insert(def.id, idx);
            table.by_name.insert(name.to_ascii_lowercase(), idx);
            table.defs.push(def);
        }
        table
    }

    /// Parses raw UTF-8/lossy bytes of `missiles.txt`.
    pub fn from_tsv_bytes(bytes: &[u8]) -> Self {
        let text = String::from_utf8_lossy(bytes);
        Self::from_tsv(&text)
    }

    /// Loads and parses `data/global/excel/missiles.txt` from installed CASC [`GameFiles`].
    pub fn from_game_files(gamefiles: &GameFiles) -> Result<Self> {
        let bytes = gamefiles
            .read(MISSILES_TXT_PATH)
            .map_err(|e| LegacyError::AssetLoad {
                path: MISSILES_TXT_PATH.to_owned(),
                detail: e.0,
            })?;
        Ok(Self::from_tsv_bytes(&bytes))
    }

    /// Looks up a missile definition by numeric `*ID`.
    #[inline]
    pub fn get_by_id(&self, id: u16) -> Option<&LegacyMissileDef> {
        self.by_id.get(&id).map(|&idx| &self.defs[idx])
    }

    /// Looks up a missile definition by case-insensitive `Missile` name.
    #[inline]
    pub fn get_by_name(&self, name: &str) -> Option<&LegacyMissileDef> {
        let key = name.trim().to_ascii_lowercase();
        self.by_name.get(&key).map(|&idx| &self.defs[idx])
    }

    /// Resolves a case-insensitive `Missile` name into its numeric `*ID`.
    #[inline]
    pub fn id_by_name(&self, name: &str) -> Option<u16> {
        self.get_by_name(name).map(|d| d.id)
    }

    /// Total number of parsed missile definitions.
    #[inline]
    pub fn len(&self) -> usize {
        self.defs.len()
    }

    /// Returns `true` if no missile rows were parsed.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }

    /// Iterates over every parsed missile definition in table order.
    pub fn iter(&self) -> impl Iterator<Item = &LegacyMissileDef> {
        self.defs.iter()
    }
}

/// Parsed cast-side missile descriptor from `data/global/excel/skills.txt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacySkillCastDef {
    /// `*Id` column.
    pub id: u16,
    /// `skill` display/internal key name.
    pub skill: String,
    /// `charclass` 3-letter class token (`ama`, `sor`, `nec`, `pal`, `bar`, `dru`, `ass`, or empty).
    pub char_class: String,
    /// `cltmissile` primary client missile name.
    pub clt_missile: Option<String>,
    /// `cltmissilea` secondary client missile name.
    pub clt_missile_a: Option<String>,
    /// `cltmissileb` secondary client missile name.
    pub clt_missile_b: Option<String>,
    /// `cltmissilec` secondary client missile name.
    pub clt_missile_c: Option<String>,
    /// `cltmissiled` secondary client missile name.
    pub clt_missile_d: Option<String>,
    /// `cltstfunc` client start handler id.
    pub clt_st_func: u16,
    /// `cltdofunc` client cast handler id.
    pub clt_do_func: u16,
    /// `cltcalc1..3` raw formula strings.
    pub clt_calc: [String; 3],
    /// `prgcalc1` raw formula string (used by `cltdofunc = 5` missile count).
    pub prg_calc1: String,
    /// `aurarangecalc` raw formula string (used by `cltdofunc = 5` scatter radius).
    pub aura_range_calc: String,
    /// `Param1..Param8` numeric skill parameters.
    pub params: [i32; 8],
    /// `srvmissile` server missile name (fallback when `cltmissile` is empty).
    pub srv_missile: Option<String>,
}

impl LegacySkillCastDef {
    /// Returns the primary missile name launched by this skill (`cltmissile`, then `cltmissilea`,
    /// then `srvmissile`).
    pub fn primary_missile_name(&self) -> Option<&str> {
        self.clt_missile
            .as_deref()
            .or(self.clt_missile_a.as_deref())
            .or(self.srv_missile.as_deref())
    }

    /// Returns `[cltmissilea, cltmissileb, cltmissilec, cltmissiled]`.
    #[inline]
    pub fn clt_missiles_ad(&self) -> [Option<&str>; 4] {
        [
            self.clt_missile_a.as_deref(),
            self.clt_missile_b.as_deref(),
            self.clt_missile_c.as_deref(),
            self.clt_missile_d.as_deref(),
        ]
    }
}

/// Parsed `skills.txt` cast table indexed by `*Id` and case-insensitive `skill` name.
#[derive(Clone, Debug, Default)]
pub struct LegacySkillCastTable {
    defs: Vec<LegacySkillCastDef>,
    by_id: HashMap<u16, usize>,
    by_name: HashMap<String, usize>,
}

impl LegacySkillCastTable {
    /// Parses a tab-separated `skills.txt` string.
    pub fn from_tsv(text: &str) -> Self {
        let mut lines = text.lines();
        let Some(header) = lines.next() else {
            return Self::default();
        };
        let cols: Vec<&str> = header
            .trim_end_matches('\r')
            .split('\t')
            .map(str::trim)
            .collect();
        let find = |names: &[&str]| {
            names.iter().find_map(|target| {
                cols.iter()
                    .position(|h| h.eq_ignore_ascii_case(target))
            })
        };

        let c_id = find(&["*Id", "Id", "*ID", "ID"]);
        let c_skill = find(&["skill"]);
        let c_class = find(&["charclass"]);
        let c_clt = find(&["cltmissile"]);
        let c_clt_a = find(&["cltmissilea"]);
        let c_clt_b = find(&["cltmissileb"]);
        let c_clt_c = find(&["cltmissilec"]);
        let c_clt_d = find(&["cltmissiled"]);
        let c_st = find(&["cltstfunc"]);
        let c_do = find(&["cltdofunc"]);
        let c_calc1 = find(&["cltcalc1"]);
        let c_calc2 = find(&["cltcalc2"]);
        let c_calc3 = find(&["cltcalc3"]);
        let c_prg_calc1 = find(&["prgcalc1"]);
        let c_aura_range = find(&["aurarangecalc"]);
        let c_params = [
            find(&["Param1"]),
            find(&["Param2"]),
            find(&["Param3"]),
            find(&["Param4"]),
            find(&["Param5"]),
            find(&["Param6"]),
            find(&["Param7"]),
            find(&["Param8"]),
        ];
        let c_srv = find(&["srvmissile"]);

        let mut table = Self::default();
        for line in lines {
            let trimmed = line.trim_end_matches('\r');
            if trimmed.is_empty() {
                continue;
            }
            let row: Vec<&str> = trimmed.split('\t').collect();
            let cell = |col: Option<usize>| -> &str {
                col.and_then(|i| row.get(i)).map_or("", |s| s.trim())
            };
            let Some(id) = cell(c_id).parse::<u16>().ok() else {
                continue;
            };
            let skill = cell(c_skill).to_owned();
            if skill.is_empty() || skill.eq_ignore_ascii_case("Expansion") {
                continue;
            }
            let def = LegacySkillCastDef {
                id,
                skill: skill.clone(),
                char_class: cell(c_class).to_ascii_lowercase(),
                clt_missile: parse_opt_name(cell(c_clt)),
                clt_missile_a: parse_opt_name(cell(c_clt_a)),
                clt_missile_b: parse_opt_name(cell(c_clt_b)),
                clt_missile_c: parse_opt_name(cell(c_clt_c)),
                clt_missile_d: parse_opt_name(cell(c_clt_d)),
                clt_st_func: parse_u16_or(cell(c_st), 0),
                clt_do_func: parse_u16_or(cell(c_do), 0),
                clt_calc: [
                    cell(c_calc1).to_owned(),
                    cell(c_calc2).to_owned(),
                    cell(c_calc3).to_owned(),
                ],
                prg_calc1: cell(c_prg_calc1).to_owned(),
                aura_range_calc: cell(c_aura_range).to_owned(),
                params: std::array::from_fn(|k| cell(c_params[k]).parse::<i32>().unwrap_or(0)),
                srv_missile: parse_opt_name(cell(c_srv)),
            };
            let idx = table.defs.len();
            table.by_id.insert(def.id, idx);
            table.by_name.insert(skill.to_ascii_lowercase(), idx);
            table.defs.push(def);
        }
        table
    }

    /// Parses raw UTF-8/lossy bytes of `skills.txt`.
    pub fn from_tsv_bytes(bytes: &[u8]) -> Self {
        let text = String::from_utf8_lossy(bytes);
        Self::from_tsv(&text)
    }

    /// Loads and parses `data/global/excel/skills.txt` from installed CASC [`GameFiles`].
    pub fn from_game_files(gamefiles: &GameFiles) -> Result<Self> {
        let bytes = gamefiles
            .read(SKILLS_TXT_PATH)
            .map_err(|e| LegacyError::AssetLoad {
                path: SKILLS_TXT_PATH.to_owned(),
                detail: e.0,
            })?;
        Ok(Self::from_tsv_bytes(&bytes))
    }

    /// Looks up a skill definition by numeric `*Id`.
    #[inline]
    pub fn get_by_id(&self, id: u16) -> Option<&LegacySkillCastDef> {
        self.by_id.get(&id).map(|&idx| &self.defs[idx])
    }

    /// Looks up a skill definition by case-insensitive `skill` name.
    #[inline]
    pub fn get_by_name(&self, name: &str) -> Option<&LegacySkillCastDef> {
        let key = name.trim().to_ascii_lowercase();
        self.by_name.get(&key).map(|&idx| &self.defs[idx])
    }

    /// Resolves a case-insensitive skill name into its numeric `*Id`.
    #[inline]
    pub fn id_by_name(&self, name: &str) -> Option<u16> {
        self.get_by_name(name).map(|d| d.id)
    }

    /// Total number of parsed skill definitions.
    #[inline]
    pub fn len(&self) -> usize {
        self.defs.len()
    }

    /// Returns `true` if no skill rows were parsed.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }

    /// Iterates over every parsed skill definition in table order.
    pub fn iter(&self) -> impl Iterator<Item = &LegacySkillCastDef> {
        self.defs.iter()
    }
}

/// Quantizes a 64-step Diablo II clockwise compass direction (`0 = South`) into the
/// interleaved `.dcc`/`.dc6` sprite direction index for `num_dirs` (`1`, `4`, `8`, `16`, or `32`).
#[inline]
pub fn quantize_dir64(dir64: u8, num_dirs: usize) -> usize {
    classic_dir_to_dcc(dir64, num_dirs)
}

/// Converts a world subtile delta `(dx, dy)` into `(dir64, sprite_dir_idx)` quantized to `num_dirs`.
#[inline]
pub fn delta_to_missile_dir(dx: f32, dy: f32, num_dirs: usize) -> (u8, usize) {
    let dir64 = delta_to_dir64(dx, dy);
    (dir64, classic_dir_to_dcc(dir64, num_dirs))
}

/// Converts a 64-step Diablo II clockwise compass direction (`0 = South (+x, +y)`) into a
/// normalized world subtile direction vector `[dx, dy]`.
#[inline]
pub fn dir64_to_unit_vec(dir64: u8) -> [f32; 2] {
    let angle = f32::from(dir64 & 63) * (TAU / 64.0);
    let sx = -angle.sin();
    let sy = angle.cos();
    let dx = 0.5 * (sy + sx);
    let dy = 0.5 * (sy - sx);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-6 {
        [std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2]
    } else {
        [dx / len, dy / len]
    }
}

/// Motion controller assigned to each active missile instance.
#[derive(Clone, Debug, PartialEq)]
pub enum MissileMotionKind {
    /// Standard linear or accelerating/decelerating projectile (and stationary ground effects).
    Linear,
    /// Charged Bolt / Sentry Charged Bolt jittering heading changes.
    JitterBolt {
        jitter_interval: u16,
        jitter_radians: f32,
    },
    /// Lightning / Chain Lightning / Lightning Sentry linked segment beam.
    LightningChain {
        bounce_count: u8,
        segment_missile: Option<u16>,
    },
    /// Vertical/diagonal skyfall descent (Meteor, Meteor Tail, Blizzard shards, FoH strike, Armageddon).
    Skyfall {
        start_height_px: f32,
        fall_ticks: u32,
        drift_per_tick: [f32; 2],
    },
    /// Blizzard area controller periodically dropping falling ice shards.
    BlizzardController {
        radius_subtiles: f32,
        spawn_interval: u16,
    },
    /// Meteor target controller that spawns the falling meteor + tail, then impacts into ground fire.
    MeteorController {
        drop_delay_ticks: u32,
        dropped: bool,
    },
    /// Fire Wall / Wake of Fire / Molten Boulder trail maker dropping ground patches per step.
    WallMaker { spawn_interval: u16 },
    /// Blessed Hammer outward Archimedean spiral around caster origin.
    Spiral {
        origin: [f32; 2],
        angle_rad: f32,
        angular_vel_rad: f32,
        radius: f32,
        radial_vel: f32,
    },
    /// Hurricane circular orbital debris swirling around caster origin.
    Orbital {
        origin: [f32; 2],
        angle_rad: f32,
        angular_vel_rad: f32,
        radius: f32,
    },
    /// Frozen Orb core emitting rotating `frozenorbbolt` projectiles and bursting into a nova on end.
    FrozenOrbCore {
        spin_angle_rad: f32,
        spin_step_rad: f32,
        bolt_interval: u16,
    },
    /// Tornado / Twister wandering sinusoidal + perturbed trajectory.
    Wander {
        base_dir: [f32; 2],
        phase: f32,
        freq: f32,
        amp: f32,
    },
    /// Bone Spirit / Guided Arrow homing projectile steering smoothly toward a target point.
    Homing {
        target: [f32; 2],
        turn_rate_rad: f32,
    },
    /// Fist of the Heavens delay anchor that drops a lightning strike and fans out holy bolts.
    FohDelay { struck: bool },
    /// Volcano stationary fissure periodically erupting falling molten debris.
    VolcanoController {
        radius_subtiles: f32,
        spawn_interval: u16,
    },
    /// Parabolic lob trajectory from `start` to `landing` over `flight_ticks` ticks.
    Lob {
        start: [f32; 2],
        landing: [f32; 2],
        flight_ticks: u32,
        peak_height_px: f32,
    },
}

/// Live state of one simulated classic missile instance.
#[derive(Clone, Debug)]
pub struct LegacyMissileInstance {
    pub id: MissileInstanceId,
    pub missile_id: u16,
    /// Subtile position at the start of the current 25 Hz tick (for sub-frame interpolation).
    pub prev_subtile: [f32; 2],
    /// Subtile position at the end of the current 25 Hz tick.
    pub subtile: [f32; 2],
    /// Elevation in classic pixels at the start of the current 25 Hz tick.
    pub prev_height_px: f32,
    /// Elevation in classic pixels at the end of the current 25 Hz tick.
    pub height_px: f32,
    /// Unit travel direction in world subtile space.
    pub dir_unit: [f32; 2],
    /// Quantized 64-step Diablo II compass heading (`0 = South`, clockwise).
    pub dir64: u8,
    /// Current path velocity in fixed-point units (`stored_vel`).
    pub stored_vel_fp: i32,
    /// Maximum path velocity in fixed-point units.
    pub max_vel_fp: i32,
    /// Acceleration added every 5th tick in fixed-point units.
    pub accel_fp: i32,
    /// Tick modulo counter (`0..5`) for `Accel` application.
    pub accel_counter: u8,
    /// Elapsed 25 Hz ticks since spawn.
    pub age_ticks: u32,
    /// Total lifetime in 25 Hz ticks.
    pub range_ticks: u32,
    /// Delay ticks before collision/activation becomes live (`Activate`).
    pub activate_tick: u32,
    /// Initial frame offset (`RandStart`).
    pub start_frame: u16,
    /// Skill level used when spawning child missiles.
    pub skill_level: u16,
    /// Motion controller governing per-tick position updates and sub-missile emissions.
    pub motion: MissileMotionKind,
    /// Set when the missile has finished its lifetime or hit-exploded.
    pub expired: bool,
    /// Prevents duplicate hit bursts on the same missile instance.
    pub hit_triggered: bool,
}

impl LegacyMissileInstance {
    /// Returns the smoothly interpolated subtile position for sub-frame fraction `alpha` in `[0, 1]`.
    #[inline]
    pub fn interpolated_subtile(&self, alpha: f32) -> [f32; 2] {
        let t = alpha.clamp(0.0, 1.0);
        [
            self.prev_subtile[0] + (self.subtile[0] - self.prev_subtile[0]) * t,
            self.prev_subtile[1] + (self.subtile[1] - self.prev_subtile[1]) * t,
        ]
    }

    /// Returns the smoothly interpolated vertical height in classic pixels for `alpha` in `[0, 1]`.
    #[inline]
    pub fn interpolated_height_px(&self, alpha: f32) -> f32 {
        let t = alpha.clamp(0.0, 1.0);
        self.prev_height_px + (self.height_px - self.prev_height_px) * t
    }

    /// Returns `true` when the missile is live and past its `Activate` warm-up delay.
    #[inline]
    pub fn is_active_for_collision(&self) -> bool {
        !self.expired && self.age_ticks >= self.activate_tick
    }
}

/// Request describing a classic skill cast into [`LegacyMissileSim::cast_skill`].
#[derive(Clone, Copy, Debug)]
pub struct SkillCastRequest {
    /// `skills.txt` `*Id`.
    pub skill_id: u16,
    /// Caster world position in subtiles.
    pub caster_subtile: [f32; 2],
    /// Target world position in subtiles.
    pub target_subtile: [f32; 2],
    /// 1-based skill rank.
    pub skill_level: u16,
    /// Optional explicit 64-step facing direction (derived from `target - caster` when `None`).
    pub dir64: Option<u8>,
}

/// Deterministic 25 Hz classic missile simulator with smooth sub-frame interpolation.
#[derive(Clone, Debug)]
pub struct LegacyMissileSim {
    rng_state: u64,
    next_id: MissileInstanceId,
    tick_count: u64,
    accumulator_s: f32,
    instances: Vec<LegacyMissileInstance>,
}

impl Default for LegacyMissileSim {
    fn default() -> Self {
        Self::new(0xD2_51_4D_15_51_1E_0001)
    }
}

impl LegacyMissileSim {
    /// Creates a new deterministic simulator seeded with `seed`.
    pub fn new(seed: u64) -> Self {
        Self {
            rng_state: if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed },
            next_id: 1,
            tick_count: 0,
            accumulator_s: 0.0,
            instances: Vec::new(),
        }
    }

    /// Total number of 25 Hz simulation ticks executed.
    #[inline]
    pub fn tick_count(&self) -> u64 {
        self.tick_count
    }

    /// Sub-frame interpolation fraction in `[0.0, 1.0)` between the last and next 25 Hz tick.
    #[inline]
    pub fn alpha(&self) -> f32 {
        (self.accumulator_s / LEGACY_TICK_DT).clamp(0.0, 1.0)
    }

    /// Number of currently active missile instances.
    #[inline]
    pub fn active_count(&self) -> usize {
        self.instances.len()
    }

    /// Read-only slice of all active missile instances.
    #[inline]
    pub fn instances(&self) -> &[LegacyMissileInstance] {
        &self.instances
    }

    /// Looks up an active missile instance by its [`MissileInstanceId`].
    pub fn get(&self, id: MissileInstanceId) -> Option<&LegacyMissileInstance> {
        self.instances.iter().find(|m| m.id == id)
    }

    /// Clears all live missile instances without resetting the RNG seed or tick counter.
    pub fn clear(&mut self) {
        self.instances.clear();
        self.accumulator_s = 0.0;
    }

    /// Deterministic xorshift64* PRNG step.
    fn next_u64(&mut self) -> u64 {
        let mut x = self.rng_state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Deterministic float in `[0.0, 1.0)`.
    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
    }

    /// Deterministic signed float in `[-1.0, 1.0)`.
    fn next_signed_f32(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }

    /// Spawns a single missile by numeric `missiles.txt` `*ID`, choosing its default motion
    /// controller from `pCltDoFunc` and applying `InitSteps` and `RandStart`.
    pub fn spawn_missile(
        &mut self,
        table: &LegacyMissileTable,
        missile_id: u16,
        origin: [f32; 2],
        target: [f32; 2],
        skill_level: u16,
    ) -> Option<MissileInstanceId> {
        let def = table.get_by_id(missile_id)?;
        let dir_unit = normalize_delta(target[0] - origin[0], target[1] - origin[1]);
        let motion = default_motion_for_def(def, table, origin, target, dir_unit);
        self.spawn_with_motion(table, def, origin, dir_unit, 0.0, skill_level, motion, None)
    }

    /// Spawns a single missile by case-insensitive `Missile` name.
    pub fn spawn_missile_by_name(
        &mut self,
        table: &LegacyMissileTable,
        name: &str,
        origin: [f32; 2],
        target: [f32; 2],
        skill_level: u16,
    ) -> Option<MissileInstanceId> {
        let id = table.id_by_name(name)?;
        self.spawn_missile(table, id, origin, target, skill_level)
    }

    /// Spawns an evenly spaced 360-degree radial ring of `count` missiles (e.g. 16 or 32 for
    /// Nova, Frost Nova, Poison Nova, War Cry).
    pub fn spawn_radial_ring(
        &mut self,
        table: &LegacyMissileTable,
        missile_id: u16,
        origin: [f32; 2],
        count: usize,
        skill_level: u16,
    ) -> Vec<MissileInstanceId> {
        let Some(def) = table.get_by_id(missile_id) else {
            return Vec::new();
        };
        let n = count.clamp(1, 64);
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let dir64 = ((i * 64) / n) as u8;
            let dir_unit = dir64_to_unit_vec(dir64);
            if let Some(id) = self.spawn_with_motion(
                table,
                def,
                origin,
                dir_unit,
                0.0,
                skill_level,
                MissileMotionKind::Linear,
                None,
            ) {
                out.push(id);
            }
        }
        out
    }

    /// Casts a classic skill by case-insensitive `skills.txt` `skill` name.
    pub fn cast_skill_by_name(
        &mut self,
        skills: &LegacySkillCastTable,
        missiles: &LegacyMissileTable,
        skill_name: &str,
        caster: [f32; 2],
        target: [f32; 2],
        skill_level: u16,
    ) -> Vec<MissileInstanceId> {
        let Some(skill_id) = skills.id_by_name(skill_name) else {
            return Vec::new();
        };
        self.cast_skill(
            skills,
            missiles,
            SkillCastRequest {
                skill_id,
                caster_subtile: caster,
                target_subtile: target,
                skill_level: skill_level.max(1),
                dir64: None,
            },
        )
    }

    /// Casts a classic skill using `skills.txt` (`cltdofunc`, `cltmissile`, `cltmissilea..d`)
    /// and `missiles.txt` definitions, returning the IDs of all initially spawned missiles.
    pub fn cast_skill(
        &mut self,
        skills: &LegacySkillCastTable,
        missiles: &LegacyMissileTable,
        req: SkillCastRequest,
    ) -> Vec<MissileInstanceId> {
        let Some(skill) = skills.get_by_id(req.skill_id) else {
            return Vec::new();
        };
        let level = req.skill_level.max(1);
        let caster = req.caster_subtile;
        let target = req.target_subtile;
        let aim_dir = if let Some(d64) = req.dir64 {
            dir64_to_unit_vec(d64)
        } else {
            normalize_delta(target[0] - caster[0], target[1] - caster[1])
        };
        let skill_lower = skill.skill.to_ascii_lowercase();

        // Special class skill archetypes whose visual missile chains are well-defined in classic D2.
        match skill_lower.as_str() {
            "hurricane" => {
                return self.cast_hurricane(skill, missiles, caster, level);
            }
            "armageddon" => {
                return self.cast_armageddon(skill, missiles, caster, level);
            }
            "charged bolt sentry" => {
                return self.cast_sentry_charged_bolt(missiles, caster, aim_dir, level);
            }
            "wake of fire sentry" | "wake of fire" => {
                return self.cast_wake_of_fire(missiles, caster, aim_dir, level);
            }
            "lightning sentry" => {
                return self.cast_sentry_lightning(missiles, "sentrylightningbolt", caster, aim_dir, level);
            }
            "inferno sentry" => {
                return self.cast_stream_named(
                    missiles,
                    "inferno sentry 1",
                    Some("inferno sentry 2"),
                    caster,
                    aim_dir,
                    level,
                );
            }
            "death sentry" => {
                let mut ids = self.cast_sentry_lightning(
                    missiles,
                    "sentrylightningbolt2",
                    caster,
                    aim_dir,
                    level,
                );
                if let Some(id) = self.spawn_missile_by_name(
                    missiles,
                    "deathsentryexplode",
                    target,
                    target,
                    level,
                ) {
                    ids.push(id);
                }
                return ids;
            }
            _ => {}
        }

        // Dispatch on classic `skills.txt` `cltdofunc` families.
        match skill.clt_do_func {
            // Lobbed area/single-target missiles (`SKILLS_CreateMissilesAroundTarget`, dwFlags 0x420).
            5 => {
                let Some(m_name) = skill
                    .clt_missile_a
                    .as_deref()
                    .or_else(|| skill.primary_missile_name())
                else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let count = if skill.prg_calc1.trim().is_empty() {
                    1
                } else {
                    eval_legacy_skill_calc(&skill.prg_calc1, &skill.params, i32::from(level))
                };
                if count <= 0 {
                    return Vec::new();
                }
                let radius =
                    eval_legacy_skill_calc(&skill.aura_range_calc, &skill.params, i32::from(level))
                        .max(0);
                let mut targets = Vec::new();
                if count == 1 || radius < 2 {
                    targets.push(target);
                } else {
                    let span = u64::from(radius as u32).saturating_mul(2).max(1);
                    for _ in 0..count.min(128) {
                        let ox = (self.next_u64() % span) as i32 - radius;
                        let oy = (self.next_u64() % span) as i32 - radius;
                        let p = [target[0] + ox as f32, target[1] + oy as f32];
                        let dcx = p[0] - caster[0];
                        let dcy = p[1] - caster[1];
                        if dcx * dcx + dcy * dcy >= 4.0 {
                            targets.push(p);
                        }
                    }
                }
                let stored_vel_fp = def.stored_vel_fp();
                let mut out = Vec::with_capacity(targets.len());
                for p in targets {
                    let dx = p[0] - caster[0];
                    let dy = p[1] - caster[1];
                    let dist_subtiles = dx.hypot(dy);
                    let dir = if dist_subtiles > 1e-5 {
                        [dx / dist_subtiles, dy / dist_subtiles]
                    } else {
                        aim_dir
                    };
                    let (start, flight_ticks, peak_height_px) =
                        if stored_vel_fp <= 0 || dist_subtiles <= 1e-5 {
                            (p, 1u32, 0.0)
                        } else {
                            let frames =
                                ((dist_subtiles * 65536.0) / (16.0 * stored_vel_fp as f32)).max(1.0);
                            let ticks = (frames.round() as u32).max(1);
                            let peak = (dist_subtiles * 4.5).clamp(24.0, 96.0);
                            (caster, ticks, peak)
                        };
                    let motion = MissileMotionKind::Lob {
                        start,
                        landing: p,
                        flight_ticks,
                        peak_height_px,
                    };
                    if let Some(id) = self.spawn_with_motion(
                        missiles,
                        def,
                        start,
                        dir,
                        0.0,
                        level,
                        motion,
                        Some(flight_ticks),
                    ) {
                        out.push(id);
                    }
                }
                out
            }
            // Multiple Shot / Teeth / Strafe fan spread.
            17 | 20 => {
                let Some(m_name) = skill.primary_missile_name() else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let count = (2 + usize::from(level)).clamp(3, 24);
                let spread_rad = (0.35 + (count as f32) * 0.03).min(1.05);
                self.spawn_fan(missiles, def, caster, aim_dir, count, spread_rad, level)
            }
            // Homing projectiles: Guided Arrow, Bone Spirit.
            18 => {
                let Some(m_name) = skill.primary_missile_name() else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let motion = MissileMotionKind::Homing {
                    target,
                    turn_rate_rad: 0.22,
                };
                self.spawn_with_motion(missiles, def, caster, aim_dir, 0.0, level, motion, None)
                    .into_iter()
                    .collect()
            }
            // Charged Bolt jitter fan.
            23 => {
                let Some(m_name) = skill.primary_missile_name() else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let count = (2 + usize::from(level)).clamp(3, 24);
                let mut out = Vec::with_capacity(count);
                let spread = 0.65;
                for i in 0..count {
                    let frac = if count <= 1 {
                        0.0
                    } else {
                        (i as f32) / ((count - 1) as f32) - 0.5
                    };
                    let dir = rotate_vec2(aim_dir, frac * spread);
                    let motion = MissileMotionKind::JitterBolt {
                        jitter_interval: 3,
                        jitter_radians: 0.42,
                    };
                    if let Some(id) = self.spawn_with_motion(
                        missiles, def, caster, dir, 0.0, level, motion, None,
                    ) {
                        out.push(id);
                    }
                }
                out
            }
            // Continuous stream: Inferno, Arctic Blast.
            24 => {
                let m1 = skill.clt_missile_a.as_deref().or(skill.primary_missile_name());
                let m2 = skill.clt_missile_b.as_deref();
                if let Some(primary) = m1 {
                    self.cast_stream_named(missiles, primary, m2, caster, aim_dir, level)
                } else {
                    Vec::new()
                }
            }
            // 16 / 32-way radial rings: Nova, Frost Nova, Poison Nova, War Cry.
            25 => {
                let Some(m_name) = skill.primary_missile_name() else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let ring_count = def.normalized_dir_count().clamp(16, 32);
                self.spawn_radial_ring(missiles, def.id, caster, ring_count, level)
            }
            // Fire Wall perpendicular dual wall-makers at target.
            26 => {
                let Some(m_name) = skill.primary_missile_name() else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let perp_left = [-aim_dir[1], aim_dir[0]];
                let perp_right = [aim_dir[1], -aim_dir[0]];
                let mut out = Vec::with_capacity(3);
                // Center fire patch immediately at cast point.
                if let Some(sub_name) = def.clt_sub_missiles[0].as_deref() {
                    if let Some(id) =
                        self.spawn_missile_by_name(missiles, sub_name, target, target, level)
                    {
                        out.push(id);
                    }
                }
                for dir in [perp_left, perp_right] {
                    let motion = MissileMotionKind::WallMaker { spawn_interval: 2 };
                    if let Some(id) = self.spawn_with_motion(
                        missiles, def, target, dir, 0.0, level, motion, None,
                    ) {
                        out.push(id);
                    }
                }
                out
            }
            // Chain Lightning linked bouncing beam.
            27 => {
                let Some(m_name) = skill.primary_missile_name() else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let seg_id = def
                    .clt_sub_missiles[0]
                    .as_deref()
                    .and_then(|n| missiles.id_by_name(n));
                let bounces = (3 + level / 4).min(10) as u8;
                let motion = MissileMotionKind::LightningChain {
                    bounce_count: bounces,
                    segment_missile: seg_id,
                };
                self.spawn_with_motion(missiles, def, caster, aim_dir, 0.0, level, motion, None)
                    .into_iter()
                    .collect()
            }
            // Target-placed area controllers: Meteor, Blizzard.
            28 => {
                let Some(m_name) = skill.primary_missile_name() else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let motion = default_motion_for_def(def, missiles, target, target, aim_dir);
                self.spawn_with_motion(missiles, def, target, aim_dir, 0.0, level, motion, None)
                    .into_iter()
                    .collect()
            }
            // Frozen Orb core + spinning ice bolts + end nova.
            29 => {
                let Some(m_name) = skill.primary_missile_name() else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let motion = MissileMotionKind::FrozenOrbCore {
                    spin_angle_rad: 0.0,
                    spin_step_rad: TAU / 7.0,
                    bolt_interval: 2,
                };
                self.spawn_with_motion(missiles, def, caster, aim_dir, 0.0, level, motion, None)
                    .into_iter()
                    .collect()
            }
            // Corpse Explosion blood guts + fire explosion + red light flash.
            32 => {
                let mut out = Vec::new();
                for name in [
                    skill.clt_missile_a.as_deref(),
                    skill.clt_missile_b.as_deref(),
                    skill.clt_missile_c.as_deref(),
                ]
                .into_iter()
                .flatten()
                {
                    if let Some(id) =
                        self.spawn_missile_by_name(missiles, name, target, target, level)
                    {
                        out.push(id);
                    }
                }
                out
            }
            // Blessed Hammer outward Archimedean spiral around caster.
            35 => {
                let Some(m_name) = skill.primary_missile_name() else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let start_angle = aim_dir[1].atan2(aim_dir[0]);
                let motion = MissileMotionKind::Spiral {
                    origin: caster,
                    angle_rad: start_angle,
                    angular_vel_rad: 0.24,
                    radius: 0.75,
                    radial_vel: 0.14,
                };
                self.spawn_with_motion(missiles, def, caster, aim_dir, 0.0, level, motion, None)
                    .into_iter()
                    .collect()
            }
            // Fist of the Heavens sky bolt + radial holy bolt fan.
            36 => {
                let Some(m_name) = skill.primary_missile_name() else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let motion = MissileMotionKind::FohDelay { struck: false };
                self.spawn_with_motion(missiles, def, target, aim_dir, 0.0, level, motion, None)
                    .into_iter()
                    .collect()
            }
            // Twister: 3 diverging wandering vortices.
            68 => {
                let Some(m_name) = skill.primary_missile_name() else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let mut out = Vec::with_capacity(3);
                for (idx, offset) in [-0.28f32, 0.0, 0.28].into_iter().enumerate() {
                    let dir = rotate_vec2(aim_dir, offset);
                    let motion = MissileMotionKind::Wander {
                        base_dir: dir,
                        phase: idx as f32 * 2.1,
                        freq: 0.32,
                        amp: 0.45,
                    };
                    if let Some(id) = self.spawn_with_motion(
                        missiles, def, caster, dir, 0.0, level, motion, None,
                    ) {
                        out.push(id);
                    }
                }
                out
            }
            // Tornado: single wandering vortex.
            69 => {
                let Some(m_name) = skill.primary_missile_name() else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let phase = self.next_f32() * TAU;
                let motion = MissileMotionKind::Wander {
                    base_dir: aim_dir,
                    phase,
                    freq: 0.28,
                    amp: 0.52,
                };
                self.spawn_with_motion(missiles, def, caster, aim_dir, 0.0, level, motion, None)
                    .into_iter()
                    .collect()
            }
            // Wake of Destruction / Wake of Fire expanding V-wave maker.
            70 => {
                let Some(m_name) = skill.primary_missile_name() else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let motion = MissileMotionKind::WallMaker { spawn_interval: 3 };
                self.spawn_with_motion(missiles, def, caster, aim_dir, 0.0, level, motion, None)
                    .into_iter()
                    .collect()
            }
            // Volcano erupting ground controller at target.
            97 => {
                let Some(m_name) = skill.primary_missile_name() else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let motion = MissileMotionKind::VolcanoController {
                    radius_subtiles: 2.5,
                    spawn_interval: 5,
                };
                self.spawn_with_motion(missiles, def, target, aim_dir, 0.0, level, motion, None)
                    .into_iter()
                    .collect()
            }
            // Generic table-driven skill cast (Fire Bolt, Fire Ball, Ice Bolt, Ice Blast,
            // Glacial Spike, Blaze, Lightning, Bone Spear, Holy Bolt, Freezing Arrow, Lightning Fury).
            _ => {
                let Some(m_name) = skill.primary_missile_name() else {
                    return Vec::new();
                };
                let Some(def) = missiles.get_by_name(m_name) else {
                    return Vec::new();
                };
                let spawn_origin = if def.vel == 0 && def.clt_do_func != 5 {
                    target
                } else {
                    caster
                };
                let motion = default_motion_for_def(def, missiles, spawn_origin, target, aim_dir);
                self.spawn_with_motion(
                    missiles,
                    def,
                    spawn_origin,
                    aim_dir,
                    0.0,
                    level,
                    motion,
                    None,
                )
                .into_iter()
                .collect()
            }
        }
    }

    /// Triggers an impact burst (`CltHitFunc`, `CltHitSubMissile1..4`, `ExplosionMissile`)
    /// at the missile instance's current position and marks it expired.
    pub fn trigger_hit(
        &mut self,
        missiles: &LegacyMissileTable,
        instance_id: MissileInstanceId,
    ) -> Vec<MissileInstanceId> {
        let Some(pos_idx) = self.instances.iter().position(|m| m.id == instance_id) else {
            return Vec::new();
        };
        if self.instances[pos_idx].hit_triggered {
            return Vec::new();
        }
        let snapshot = self.instances[pos_idx].clone();
        self.instances[pos_idx].hit_triggered = true;
        self.instances[pos_idx].expired = true;
        let spawned = self.spawn_hit_burst(missiles, &snapshot);
        self.instances.retain(|m| !m.expired);
        spawned
    }

    /// Advances the fixed 25 Hz accumulator by `dt_s` seconds and steps as many 25 Hz ticks
    /// as elapsed (capped at [`MAX_TICKS_PER_UPDATE`]), returning the number of ticks stepped.
    pub fn update(&mut self, missiles: &LegacyMissileTable, dt_s: f32) -> u32 {
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return 0;
        }
        self.accumulator_s += dt_s;
        let mut stepped = 0u32;
        while self.accumulator_s >= LEGACY_TICK_DT && stepped < MAX_TICKS_PER_UPDATE {
            self.accumulator_s -= LEGACY_TICK_DT;
            self.step_tick(missiles);
            stepped += 1;
        }
        if stepped == MAX_TICKS_PER_UPDATE && self.accumulator_s >= LEGACY_TICK_DT {
            self.accumulator_s = self.accumulator_s % LEGACY_TICK_DT;
        }
        stepped
    }

    /// Steps every active missile forward by exactly one deterministic 25 Hz tick.
    pub fn step_tick(&mut self, missiles: &LegacyMissileTable) {
        self.tick_count = self.tick_count.saturating_add(1);
        let count = self.instances.len();
        let mut deferred_spawns: Vec<DeferredSpawn> = Vec::new();
        let mut expired_hits: Vec<LegacyMissileInstance> = Vec::new();

        for idx in 0..count {
            if self.instances[idx].expired {
                continue;
            }
            let missile_id = self.instances[idx].missile_id;
            let Some(def) = missiles.get_by_id(missile_id).cloned() else {
                self.instances[idx].expired = true;
                continue;
            };

            let inst = &mut self.instances[idx];
            inst.prev_subtile = inst.subtile;
            inst.prev_height_px = inst.height_px;
            inst.age_ticks = inst.age_ticks.saturating_add(1);

            // Apply classic every-5th-tick `Accel` clamped to `[0, max_vel_fp]`.
            if inst.accel_fp != 0 {
                inst.accel_counter = inst.accel_counter.saturating_add(1);
                if inst.accel_counter >= 5 {
                    inst.stored_vel_fp =
                        (inst.stored_vel_fp + inst.accel_fp).clamp(0, inst.max_vel_fp);
                    inst.accel_counter = 0;
                }
            }
            let step_subtiles = (inst.stored_vel_fp as f32) / 4096.0;

            match &mut inst.motion {
                MissileMotionKind::Linear => {
                    if step_subtiles > 0.0 {
                        inst.subtile[0] += inst.dir_unit[0] * step_subtiles;
                        inst.subtile[1] += inst.dir_unit[1] * step_subtiles;
                    }
                    // Bone Spear (`pCltDoFunc == 18`) drops `bonespeartrail` along its path.
                    if def.clt_do_func == 18 {
                        if let Some(sub_name) = def.clt_sub_missiles[0].as_deref() {
                            if let Some(sub_id) = missiles.id_by_name(sub_name) {
                                deferred_spawns.push(DeferredSpawn::linear(
                                    sub_id,
                                    inst.prev_subtile,
                                    inst.dir_unit,
                                    inst.skill_level,
                                ));
                            }
                        }
                    }
                }
                MissileMotionKind::JitterBolt {
                    jitter_interval,
                    jitter_radians,
                } => {
                    let interval = u32::from((*jitter_interval).max(1));
                    let jitter_amp = *jitter_radians;
                    if inst.age_ticks % interval == 0 {
                        // Deterministic pseudo-random angular perturbation from instance id & tick.
                        let h = splitmix64(inst.id ^ (inst.age_ticks as u64).wrapping_mul(0x9E37_79B9));
                        let u = ((h >> 40) as f32) / ((1u32 << 24) as f32) * 2.0 - 1.0;
                        inst.dir_unit = rotate_vec2(inst.dir_unit, u * jitter_amp);
                        inst.dir64 = delta_to_dir64(inst.dir_unit[0], inst.dir_unit[1]);
                    }
                    inst.subtile[0] += inst.dir_unit[0] * step_subtiles;
                    inst.subtile[1] += inst.dir_unit[1] * step_subtiles;
                }
                MissileMotionKind::LightningChain {
                    bounce_count,
                    segment_missile,
                } => {
                    // Emit contiguous `lightninghit` segments with subtle lateral zigzag.
                    let h = splitmix64(inst.id.wrapping_mul(31) ^ inst.age_ticks as u64);
                    let jitter = (((h >> 40) as f32) / ((1u32 << 24) as f32) - 0.5) * 0.35;
                    let perp = [-inst.dir_unit[1], inst.dir_unit[0]];
                    let seg_pos = [
                        inst.subtile[0] + perp[0] * jitter,
                        inst.subtile[1] + perp[1] * jitter,
                    ];
                    if let Some(seg_id) = *segment_missile {
                        deferred_spawns.push(DeferredSpawn::linear(
                            seg_id,
                            seg_pos,
                            inst.dir_unit,
                            inst.skill_level,
                        ));
                    }
                    inst.subtile[0] += inst.dir_unit[0] * step_subtiles;
                    inst.subtile[1] += inst.dir_unit[1] * step_subtiles;

                    // Chain Lightning bounces heading deterministically on midpoint ticks.
                    if *bounce_count > 0 && inst.age_ticks % 7 == 0 {
                        *bounce_count -= 1;
                        let turn = if (h & 1) == 0 { 0.72 } else { -0.72 };
                        inst.dir_unit = rotate_vec2(inst.dir_unit, turn);
                        inst.dir64 = delta_to_dir64(inst.dir_unit[0], inst.dir_unit[1]);
                    }
                }
                MissileMotionKind::Skyfall {
                    start_height_px,
                    fall_ticks,
                    drift_per_tick,
                } => {
                    let total = (*fall_ticks).max(1) as f32;
                    let progress = (inst.age_ticks as f32 / total).clamp(0.0, 1.0);
                    inst.height_px = *start_height_px * (1.0 - progress);
                    inst.subtile[0] += drift_per_tick[0];
                    inst.subtile[1] += drift_per_tick[1];
                }
                MissileMotionKind::BlizzardController {
                    radius_subtiles,
                    spawn_interval,
                } => {
                    let interval = u32::from((*spawn_interval).max(1));
                    if inst.age_ticks % interval == 0 {
                        let h = splitmix64(inst.id ^ (inst.age_ticks as u64).wrapping_mul(0x517C_C1B7));
                        let angle = (((h & 0xFFFF) as f32) / 65536.0) * TAU;
                        let rad = ((((h >> 16) & 0xFFFF) as f32) / 65536.0).sqrt() * *radius_subtiles;
                        let land = [
                            inst.subtile[0] + angle.cos() * rad,
                            inst.subtile[1] + angle.sin() * rad,
                        ];
                        let shard_name = if (h & (1 << 32)) == 0 {
                            def.clt_sub_missiles[0].as_deref().unwrap_or("blizzard1")
                        } else {
                            def.clt_sub_missiles[1].as_deref().unwrap_or("blizzard4")
                        };
                        if let Some(shard_id) = missiles.id_by_name(shard_name) {
                            let fall_ticks = missiles
                                .get_by_id(shard_id)
                                .map_or(9, |d| u32::from(d.range.max(6)));
                            let start_pos = [land[0] - 0.8, land[1] - 0.8];
                            let drift = [
                                (land[0] - start_pos[0]) / fall_ticks as f32,
                                (land[1] - start_pos[1]) / fall_ticks as f32,
                            ];
                            deferred_spawns.push(DeferredSpawn {
                                missile_id: shard_id,
                                origin: start_pos,
                                dir_unit: inst.dir_unit,
                                height_px: 240.0,
                                skill_level: inst.skill_level,
                                motion: MissileMotionKind::Skyfall {
                                    start_height_px: 240.0,
                                    fall_ticks,
                                    drift_per_tick: drift,
                                },
                                range_override: Some(fall_ticks),
                            });
                        }
                    }
                }
                MissileMotionKind::MeteorController {
                    drop_delay_ticks,
                    dropped,
                } => {
                    if !*dropped && inst.age_ticks >= *drop_delay_ticks {
                        *dropped = true;
                        let fall_ticks = inst.range_ticks.saturating_sub(inst.age_ticks).max(12);
                        let start_offset = [-3.0f32, -3.0f32];
                        let start_pos = [
                            inst.subtile[0] + start_offset[0],
                            inst.subtile[1] + start_offset[1],
                        ];
                        let drift = [
                            -start_offset[0] / fall_ticks as f32,
                            -start_offset[1] / fall_ticks as f32,
                        ];
                        for (sub_slot, height) in [(0usize, 360.0f32), (1usize, 384.0f32)] {
                            if let Some(sub_name) = def.clt_sub_missiles[sub_slot].as_deref() {
                                if let Some(sub_id) = missiles.id_by_name(sub_name) {
                                    deferred_spawns.push(DeferredSpawn {
                                        missile_id: sub_id,
                                        origin: start_pos,
                                        dir_unit: inst.dir_unit,
                                        height_px: height,
                                        skill_level: inst.skill_level,
                                        motion: MissileMotionKind::Skyfall {
                                            start_height_px: height,
                                            fall_ticks,
                                            drift_per_tick: drift,
                                        },
                                        range_override: Some(fall_ticks),
                                    });
                                }
                            }
                        }
                    }
                }
                MissileMotionKind::WallMaker { spawn_interval } => {
                    let interval = u32::from((*spawn_interval).max(1));
                    inst.subtile[0] += inst.dir_unit[0] * step_subtiles;
                    inst.subtile[1] += inst.dir_unit[1] * step_subtiles;
                    if inst.age_ticks % interval == 0 {
                        if let Some(sub_name) = def.clt_sub_missiles[0].as_deref() {
                            if let Some(sub_id) = missiles.id_by_name(sub_name) {
                                // Wake of Fire (`pCltDoFunc == 52`) spawns a widening V-wave of fire.
                                if def.clt_do_func == 52 {
                                    let perp = [-inst.dir_unit[1], inst.dir_unit[0]];
                                    let half_width = (inst.age_ticks as f32 * 0.22).min(3.5);
                                    for side in [-1.0f32, 0.0, 1.0] {
                                        let pos = [
                                            inst.subtile[0] + perp[0] * half_width * side,
                                            inst.subtile[1] + perp[1] * half_width * side,
                                        ];
                                        deferred_spawns.push(DeferredSpawn::linear(
                                            sub_id,
                                            pos,
                                            inst.dir_unit,
                                            inst.skill_level,
                                        ));
                                    }
                                } else {
                                    deferred_spawns.push(DeferredSpawn::linear(
                                        sub_id,
                                        inst.subtile,
                                        inst.dir_unit,
                                        inst.skill_level,
                                    ));
                                }
                            }
                        }
                    }
                }
                MissileMotionKind::Spiral {
                    origin,
                    angle_rad,
                    angular_vel_rad,
                    radius,
                    radial_vel,
                } => {
                    let speed_scale = if inst.stored_vel_fp > 0 {
                        (inst.stored_vel_fp as f32 / 3456.0).clamp(0.5, 2.0)
                    } else {
                        1.0
                    };
                    *angle_rad += *angular_vel_rad * speed_scale;
                    *radius += *radial_vel * speed_scale;
                    let next_x = origin[0] + angle_rad.cos() * *radius;
                    let next_y = origin[1] + angle_rad.sin() * *radius;
                    let dx = next_x - inst.subtile[0];
                    let dy = next_y - inst.subtile[1];
                    inst.subtile = [next_x, next_y];
                    inst.dir_unit = normalize_delta(dx, dy);
                    inst.dir64 = delta_to_dir64(dx, dy);
                }
                MissileMotionKind::Orbital {
                    origin,
                    angle_rad,
                    angular_vel_rad,
                    radius,
                } => {
                    *angle_rad += *angular_vel_rad;
                    let next_x = origin[0] + angle_rad.cos() * *radius;
                    let next_y = origin[1] + angle_rad.sin() * *radius;
                    let dx = next_x - inst.subtile[0];
                    let dy = next_y - inst.subtile[1];
                    inst.subtile = [next_x, next_y];
                    inst.dir_unit = normalize_delta(dx, dy);
                    inst.dir64 = delta_to_dir64(dx, dy);
                }
                MissileMotionKind::FrozenOrbCore {
                    spin_angle_rad,
                    spin_step_rad,
                    bolt_interval,
                } => {
                    inst.subtile[0] += inst.dir_unit[0] * step_subtiles;
                    inst.subtile[1] += inst.dir_unit[1] * step_subtiles;
                    let interval = u32::from((*bolt_interval).max(1));
                    if inst.age_ticks % interval == 0 {
                        *spin_angle_rad = (*spin_angle_rad + *spin_step_rad).rem_euclid(TAU);
                        let bolt_dir = [spin_angle_rad.cos(), spin_angle_rad.sin()];
                        if let Some(bolt_name) = def.clt_sub_missiles[0].as_deref() {
                            if let Some(bolt_id) = missiles.id_by_name(bolt_name) {
                                deferred_spawns.push(DeferredSpawn::linear(
                                    bolt_id,
                                    inst.subtile,
                                    bolt_dir,
                                    inst.skill_level,
                                ));
                            }
                        }
                    }
                }
                MissileMotionKind::Wander {
                    base_dir,
                    phase,
                    freq,
                    amp,
                } => {
                    let h = splitmix64(inst.id ^ (inst.age_ticks as u64).wrapping_mul(0xBF58_476D));
                    let noise = (((h >> 40) as f32) / ((1u32 << 24) as f32) - 0.5) * 0.25;
                    let wobble = (*phase + inst.age_ticks as f32 * *freq).sin() * *amp + noise;
                    inst.dir_unit = rotate_vec2(*base_dir, wobble);
                    inst.dir64 = delta_to_dir64(inst.dir_unit[0], inst.dir_unit[1]);
                    inst.subtile[0] += inst.dir_unit[0] * step_subtiles;
                    inst.subtile[1] += inst.dir_unit[1] * step_subtiles;
                }
                MissileMotionKind::Homing {
                    target,
                    turn_rate_rad,
                } => {
                    let to_x = target[0] - inst.subtile[0];
                    let to_y = target[1] - inst.subtile[1];
                    let dist = (to_x * to_x + to_y * to_y).sqrt();
                    if dist > 0.25 {
                        let desired_ang = to_y.atan2(to_x);
                        let cur_ang = inst.dir_unit[1].atan2(inst.dir_unit[0]);
                        let mut diff = (desired_ang - cur_ang + PI).rem_euclid(TAU) - PI;
                        diff = diff.clamp(-*turn_rate_rad, *turn_rate_rad);
                        inst.dir_unit = rotate_vec2(inst.dir_unit, diff);
                        inst.dir64 = delta_to_dir64(inst.dir_unit[0], inst.dir_unit[1]);
                    }
                    inst.subtile[0] += inst.dir_unit[0] * step_subtiles;
                    inst.subtile[1] += inst.dir_unit[1] * step_subtiles;
                }
                MissileMotionKind::FohDelay { struck } => {
                    if !*struck && inst.age_ticks >= 2 {
                        *struck = true;
                        // Sky lightning strike visual if `lightninghit` exists.
                        if let Some(strike_id) = missiles.id_by_name("lightninghit") {
                            deferred_spawns.push(DeferredSpawn {
                                missile_id: strike_id,
                                origin: inst.subtile,
                                dir_unit: [0.0, 1.0],
                                height_px: 220.0,
                                skill_level: inst.skill_level,
                                motion: MissileMotionKind::Skyfall {
                                    start_height_px: 220.0,
                                    fall_ticks: 6,
                                    drift_per_tick: [0.0, 0.0],
                                },
                                range_override: Some(8),
                            });
                        }
                    }
                }
                MissileMotionKind::VolcanoController {
                    radius_subtiles,
                    spawn_interval,
                } => {
                    let interval = u32::from((*spawn_interval).max(1));
                    if inst.age_ticks % interval == 0 {
                        if let Some(sub_name) = def.clt_sub_missiles[0].as_deref() {
                            if let Some(sub_id) = missiles.id_by_name(sub_name) {
                                let h = splitmix64(inst.id ^ inst.age_ticks as u64);
                                let angle = (((h & 0xFFFF) as f32) / 65536.0) * TAU;
                                let dir = [angle.cos(), angle.sin()];
                                let rad = *radius_subtiles * 0.35;
                                let pos = [
                                    inst.subtile[0] + dir[0] * rad,
                                    inst.subtile[1] + dir[1] * rad,
                                ];
                                deferred_spawns.push(DeferredSpawn::linear(
                                    sub_id,
                                    pos,
                                    dir,
                                    inst.skill_level,
                                ));
                            }
                        }
                    }
                }
                MissileMotionKind::Lob {
                    start,
                    landing,
                    flight_ticks,
                    peak_height_px,
                } => {
                    let total = (*flight_ticks).max(1) as f32;
                    let progress = (inst.age_ticks as f32 / total).clamp(0.0, 1.0);
                    inst.subtile[0] = start[0] + (landing[0] - start[0]) * progress;
                    inst.subtile[1] = start[1] + (landing[1] - start[1]) * progress;
                    inst.height_px = 4.0 * *peak_height_px * progress * (1.0 - progress);
                }
            }

            if inst.age_ticks >= inst.range_ticks {
                inst.expired = true;
                let should_explode_on_end = def.always_explode
                    || def.clt_hit_func != 0
                    || matches!(
                        inst.motion,
                        MissileMotionKind::MeteorController { .. }
                            | MissileMotionKind::FrozenOrbCore { .. }
                            | MissileMotionKind::FohDelay { .. }
                            | MissileMotionKind::Lob { .. }
                    )
                    || def.clt_hit_sub_missiles.iter().any(Option::is_some);
                if should_explode_on_end && !inst.hit_triggered {
                    inst.hit_triggered = true;
                    expired_hits.push(inst.clone());
                }
            }
        }

        // Prune expired missiles before appending newly spawned child bursts.
        self.instances.retain(|m| !m.expired);

        for spawn in deferred_spawns {
            if let Some(def) = missiles.get_by_id(spawn.missile_id) {
                self.spawn_with_motion(
                    missiles,
                    def,
                    spawn.origin,
                    spawn.dir_unit,
                    spawn.height_px,
                    spawn.skill_level,
                    spawn.motion,
                    spawn.range_override,
                );
            }
        }

        for ended in expired_hits {
            self.spawn_hit_burst(missiles, &ended);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_with_motion(
        &mut self,
        _table: &LegacyMissileTable,
        def: &LegacyMissileDef,
        origin: [f32; 2],
        dir_unit: [f32; 2],
        height_px: f32,
        skill_level: u16,
        motion: MissileMotionKind,
        range_override: Option<u32>,
    ) -> Option<MissileInstanceId> {
        if self.instances.len() >= MAX_ACTIVE_MISSILES {
            return None;
        }
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let dir64 = delta_to_dir64(dir_unit[0], dir_unit[1]);
        let stored_vel_fp = def.stored_vel_fp();
        let max_vel_fp = def.max_vel_fp();
        let range_ticks =
            range_override.unwrap_or_else(|| u32::from(def.range_for_level(skill_level)));
        let start_frame = if def.rand_start > 1 {
            (self.next_u64() % u64::from(def.rand_start)) as u16
        } else {
            0
        };

        // Apply `InitSteps` fast-forward displacement on linear/jitter/homing projectiles.
        let mut start_pos = origin;
        if def.init_steps > 0
            && stored_vel_fp > 0
            && matches!(
                motion,
                MissileMotionKind::Linear
                    | MissileMotionKind::JitterBolt { .. }
                    | MissileMotionKind::Homing { .. }
                    | MissileMotionKind::FrozenOrbCore { .. }
            )
        {
            let step = (stored_vel_fp as f32) / 4096.0 * f32::from(def.init_steps);
            start_pos[0] += dir_unit[0] * step;
            start_pos[1] += dir_unit[1] * step;
        }

        self.instances.push(LegacyMissileInstance {
            id,
            missile_id: def.id,
            prev_subtile: start_pos,
            subtile: start_pos,
            prev_height_px: height_px,
            height_px,
            dir_unit,
            dir64,
            stored_vel_fp,
            max_vel_fp,
            accel_fp: i32::from(def.accel),
            accel_counter: 0,
            age_ticks: 0,
            range_ticks: range_ticks.max(1),
            activate_tick: u32::from(def.activate),
            start_frame,
            skill_level: skill_level.max(1),
            motion,
            expired: false,
            hit_triggered: false,
        });
        Some(id)
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_fan(
        &mut self,
        missiles: &LegacyMissileTable,
        def: &LegacyMissileDef,
        origin: [f32; 2],
        aim_dir: [f32; 2],
        count: usize,
        spread_rad: f32,
        skill_level: u16,
    ) -> Vec<MissileInstanceId> {
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let frac = if count <= 1 {
                0.0
            } else {
                (i as f32) / ((count - 1) as f32) - 0.5
            };
            let dir = rotate_vec2(aim_dir, frac * spread_rad);
            if let Some(id) = self.spawn_with_motion(
                missiles,
                def,
                origin,
                dir,
                0.0,
                skill_level,
                MissileMotionKind::Linear,
                None,
            ) {
                out.push(id);
            }
        }
        out
    }

    fn cast_stream_named(
        &mut self,
        missiles: &LegacyMissileTable,
        primary: &str,
        secondary: Option<&str>,
        caster: [f32; 2],
        aim_dir: [f32; 2],
        skill_level: u16,
    ) -> Vec<MissileInstanceId> {
        let mut out = Vec::new();
        for i in 0..3usize {
            let chosen = if i % 2 == 1 {
                secondary.unwrap_or(primary)
            } else {
                primary
            };
            let Some(def) = missiles.get_by_name(chosen) else {
                continue;
            };
            let jitter = self.next_signed_f32() * 0.14;
            let dir = rotate_vec2(aim_dir, jitter);
            let stagger = [
                caster[0] + dir[0] * (i as f32 * 0.45),
                caster[1] + dir[1] * (i as f32 * 0.45),
            ];
            if let Some(id) = self.spawn_with_motion(
                missiles,
                def,
                stagger,
                dir,
                0.0,
                skill_level,
                MissileMotionKind::Linear,
                None,
            ) {
                out.push(id);
            }
        }
        out
    }

    fn cast_hurricane(
        &mut self,
        skill: &LegacySkillCastDef,
        missiles: &LegacyMissileTable,
        caster: [f32; 2],
        level: u16,
    ) -> Vec<MissileInstanceId> {
        let mut out = Vec::new();
        let names = [
            skill.clt_missile_a.as_deref().unwrap_or("hurricaneswoosh"),
            skill.clt_missile_b.as_deref().unwrap_or("hurricanerock"),
            skill.clt_missile_c.as_deref().unwrap_or("hurricanetree"),
        ];
        let radii = [2.4f32, 3.6, 4.5];
        for (slot, (name, radius)) in names.into_iter().zip(radii).enumerate() {
            let Some(def) = missiles.get_by_name(name) else {
                continue;
            };
            for copy in 0..2 {
                let angle = (slot as f32) * (TAU / 3.0) + (copy as f32) * PI;
                let pos = [caster[0] + angle.cos() * radius, caster[1] + angle.sin() * radius];
                let dir = [-angle.sin(), angle.cos()];
                let motion = MissileMotionKind::Orbital {
                    origin: caster,
                    angle_rad: angle,
                    angular_vel_rad: 0.22 + slot as f32 * 0.04,
                    radius,
                };
                if let Some(id) = self.spawn_with_motion(
                    missiles, def, pos, dir, 12.0, level, motion, None,
                ) {
                    out.push(id);
                }
            }
        }
        out
    }

    fn cast_armageddon(
        &mut self,
        skill: &LegacySkillCastDef,
        missiles: &LegacyMissileTable,
        caster: [f32; 2],
        level: u16,
    ) -> Vec<MissileInstanceId> {
        let mut out = Vec::new();
        let rock_name = skill.clt_missile_b.as_deref().unwrap_or("armageddonrock");
        let Some(def) = missiles.get_by_name(rock_name) else {
            return out;
        };
        for _ in 0..3 {
            let angle = self.next_f32() * TAU;
            let rad = 1.5 + self.next_f32() * 4.0;
            let land = [caster[0] + angle.cos() * rad, caster[1] + angle.sin() * rad];
            let start = [land[0] - 2.0, land[1] - 2.0];
            let fall_ticks = 14u32;
            let drift = [
                (land[0] - start[0]) / fall_ticks as f32,
                (land[1] - start[1]) / fall_ticks as f32,
            ];
            let motion = MissileMotionKind::Skyfall {
                start_height_px: 260.0,
                fall_ticks,
                drift_per_tick: drift,
            };
            if let Some(id) = self.spawn_with_motion(
                missiles,
                def,
                start,
                [1.0, 1.0],
                260.0,
                level,
                motion,
                Some(fall_ticks),
            ) {
                out.push(id);
            }
        }
        out
    }

    fn cast_sentry_charged_bolt(
        &mut self,
        missiles: &LegacyMissileTable,
        origin: [f32; 2],
        aim_dir: [f32; 2],
        level: u16,
    ) -> Vec<MissileInstanceId> {
        let Some(def) = missiles
            .get_by_name("sentrychargedbolt")
            .or_else(|| missiles.get_by_name("chargedbolt"))
        else {
            return Vec::new();
        };
        let count = 5usize;
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let frac = (i as f32) / ((count - 1) as f32) - 0.5;
            let dir = rotate_vec2(aim_dir, frac * 0.55);
            let motion = MissileMotionKind::JitterBolt {
                jitter_interval: 3,
                jitter_radians: 0.38,
            };
            if let Some(id) =
                self.spawn_with_motion(missiles, def, origin, dir, 0.0, level, motion, None)
            {
                out.push(id);
            }
        }
        out
    }

    fn cast_wake_of_fire(
        &mut self,
        missiles: &LegacyMissileTable,
        origin: [f32; 2],
        aim_dir: [f32; 2],
        level: u16,
    ) -> Vec<MissileInstanceId> {
        let Some(def) = missiles
            .get_by_name("wake of destruction maker")
            .or_else(|| missiles.get_by_name("firewallmaker"))
        else {
            return Vec::new();
        };
        let motion = MissileMotionKind::WallMaker { spawn_interval: 3 };
        self.spawn_with_motion(missiles, def, origin, aim_dir, 0.0, level, motion, None)
            .into_iter()
            .collect()
    }

    fn cast_sentry_lightning(
        &mut self,
        missiles: &LegacyMissileTable,
        bolt_name: &str,
        origin: [f32; 2],
        aim_dir: [f32; 2],
        level: u16,
    ) -> Vec<MissileInstanceId> {
        let Some(def) = missiles
            .get_by_name(bolt_name)
            .or_else(|| missiles.get_by_name("lightningbolt"))
        else {
            return Vec::new();
        };
        let seg_id = def
            .clt_sub_missiles[0]
            .as_deref()
            .and_then(|n| missiles.id_by_name(n));
        let motion = MissileMotionKind::LightningChain {
            bounce_count: 0,
            segment_missile: seg_id,
        };
        self.spawn_with_motion(missiles, def, origin, aim_dir, 0.0, level, motion, None)
            .into_iter()
            .collect()
    }

    fn spawn_hit_burst(
        &mut self,
        missiles: &LegacyMissileTable,
        parent: &LegacyMissileInstance,
    ) -> Vec<MissileInstanceId> {
        let Some(def) = missiles.get_by_id(parent.missile_id).cloned() else {
            return Vec::new();
        };
        let mut spawned = Vec::new();
        let pos = parent.subtile;
        let lvl = parent.skill_level;

        match def.clt_hit_func {
            // Frozen Orb burst: 16-way `frozenorbnova` + `frozenorbexplode`.
            30 => {
                if let Some(nova_name) = def.clt_hit_sub_missiles[0].as_deref() {
                    if let Some(nova_id) = missiles.id_by_name(nova_name) {
                        spawned.extend(self.spawn_radial_ring(missiles, nova_id, pos, 16, lvl));
                    }
                }
                if let Some(expl_id) = missiles.id_by_name("frozenorbexplode") {
                    if let Some(id) = self.spawn_missile(missiles, expl_id, pos, pos, lvl) {
                        spawned.push(id);
                    }
                }
                return spawned;
            }
            // Meteor impact: explosion + white flash + ring of `meteorfire` / `firemedium` ground fire.
            18 => {
                for slot in 0..2 {
                    if let Some(name) = def.clt_hit_sub_missiles[slot].as_deref() {
                        if let Some(id) = self.spawn_missile_by_name(missiles, name, pos, pos, lvl) {
                            spawned.push(id);
                        }
                    }
                }
                let fire_name = missiles
                    .id_by_name("meteorfire")
                    .map(|_| "meteorfire")
                    .or(def.clt_hit_sub_missiles[2].as_deref());
                if let Some(fname) = fire_name {
                    if let Some(fid) = missiles.id_by_name(fname) {
                        // Center + 6-point ring of ground fire patches.
                        if let Some(id) = self.spawn_missile(missiles, fid, pos, pos, lvl) {
                            spawned.push(id);
                        }
                        for i in 0..6 {
                            let angle = (i as f32) * (TAU / 6.0);
                            let p = [pos[0] + angle.cos() * 1.8, pos[1] + angle.sin() * 1.8];
                            if let Some(id) = self.spawn_missile(missiles, fid, p, p, lvl) {
                                spawned.push(id);
                            }
                        }
                    }
                }
                return spawned;
            }
            // Glacial Spike / Freezing Arrow: center freeze + 8-way ejecta.
            14 => {
                if let Some(name0) = def.clt_hit_sub_missiles[0].as_deref() {
                    if let Some(id) = self.spawn_missile_by_name(missiles, name0, pos, pos, lvl) {
                        spawned.push(id);
                    }
                }
                if let Some(name1) = def.clt_hit_sub_missiles[1].as_deref() {
                    if let Some(id1) = missiles.id_by_name(name1) {
                        spawned.extend(self.spawn_radial_ring(missiles, id1, pos, 8, lvl));
                    }
                }
                return spawned;
            }
            // Lightning Fury: radial bolts fanning outward on hit.
            25 => {
                if let Some(name0) = def.clt_hit_sub_missiles[0].as_deref() {
                    if let Some(id0) = missiles.id_by_name(name0) {
                        let count = (2 + usize::from(lvl)).clamp(4, 16);
                        spawned.extend(self.spawn_radial_ring(missiles, id0, pos, count, lvl));
                    }
                }
                return spawned;
            }
            // Blizzard shard landing impact: pick one of `blizzardexplode1..3`.
            19 => {
                let h = splitmix64(parent.id ^ u64::from(parent.age_ticks));
                let chosen = if (h & 1) == 0 {
                    def.clt_hit_sub_missiles[0].as_deref()
                } else {
                    def.clt_hit_sub_missiles[1]
                        .as_deref()
                        .or(def.clt_hit_sub_missiles[0].as_deref())
                };
                if let Some(name) = chosen {
                    if let Some(id) = self.spawn_missile_by_name(missiles, name, pos, pos, lvl) {
                        spawned.push(id);
                    }
                }
                return spawned;
            }
            // Ground landing spawn (e.g. lobbed carrier): CltHitSubMissile1 at landing position.
            44 => {
                if let Some(name) = def.clt_hit_sub_missiles[0].as_deref() {
                    if let Some(id) = self.spawn_missile_by_name(missiles, name, pos, pos, lvl) {
                        spawned.push(id);
                    }
                }
                if let Some(expl) = def.explosion_missile.as_deref() {
                    if let Some(id) = self.spawn_missile_by_name(missiles, expl, pos, pos, lvl) {
                        spawned.push(id);
                    }
                }
                return spawned;
            }
            _ => {}
        }

        // Fist of the Heavens delay expiry: fan out radial `fistoftheheavensbolt` Holy Bolts!
        if matches!(parent.motion, MissileMotionKind::FohDelay { .. }) {
            if let Some(bolt_name) = def.clt_hit_sub_missiles[0].as_deref() {
                if let Some(bolt_id) = missiles.id_by_name(bolt_name) {
                    spawned.extend(self.spawn_radial_ring(missiles, bolt_id, pos, 8, lvl));
                    return spawned;
                }
            }
        }

        // Default: spawn all populated `CltHitSubMissile1..4` and `ExplosionMissile`.
        for hit_sub in def.clt_hit_sub_missiles.iter().flatten() {
            if let Some(id) = self.spawn_missile_by_name(missiles, hit_sub, pos, pos, lvl) {
                spawned.push(id);
            }
        }
        if let Some(expl) = def.explosion_missile.as_deref() {
            if let Some(id) = self.spawn_missile_by_name(missiles, expl, pos, pos, lvl) {
                spawned.push(id);
            }
        }
        spawned
    }
}

/// Decoded missile sprite stored inside [`LegacyMissileSpriteCache`].
#[derive(Clone, Debug)]
pub enum CachedMissileSprite {
    Dcc(Arc<Dcc>),
    Dc6(Arc<Dc6>),
}

impl CachedMissileSprite {
    /// Number of facing directions encoded in this sprite archive.
    #[inline]
    pub fn direction_count(&self) -> usize {
        match self {
            Self::Dcc(d) => d.direction_count(),
            Self::Dc6(d) => d.directions as usize,
        }
    }

    /// Number of animation frames per direction.
    #[inline]
    pub fn frames_per_direction(&self) -> usize {
        match self {
            Self::Dcc(d) => d.frames_per_direction as usize,
            Self::Dc6(d) => d.frames_per_direction as usize,
        }
    }

    /// Wraps this sprite into a [`LegacyActorSprite`] at `(direction, frame)` with `blend`.
    pub fn to_actor_sprite(
        &self,
        direction: usize,
        frame: usize,
        blend: LegacyBlendMode,
    ) -> LegacyActorSprite {
        match self {
            Self::Dcc(sprite) => LegacyActorSprite::Dcc {
                sprite: Arc::clone(sprite),
                direction,
                frame,
                palshift: None,
                blend,
            },
            Self::Dc6(sprite) => LegacyActorSprite::Dc6 {
                sprite: Arc::clone(sprite),
                direction,
                frame,
                palshift: None,
                blend,
            },
        }
    }
}

/// Ready-to-render classic missile draw call emitted by [`LegacyMissileSpriteCache`].
#[derive(Clone, Debug)]
pub struct LegacyMissileDrawCall {
    /// Interpolated world position in subtiles.
    pub subtile: [f32; 2],
    /// Interpolated vertical elevation above ground in classic pixels (positive = upward).
    pub height_px: f32,
    /// Decoded sprite reference (`Dcc` or `Dc6`) bound to `(dir_idx, frame_idx, blend)`.
    pub sprite: LegacyActorSprite,
    /// `pal.pl2` blend mode derived from `missiles.txt` `Trans`.
    pub blend: LegacyBlendMode,
    /// Dynamic radial light radius in subtiles (`0.0` when unlit).
    pub light_radius: f32,
    /// Normalized RGB light tint `[r, g, b]` in `[0.0, 1.0]`.
    pub light_rgb: [f32; 3],
    /// Resolved `.dcc` / `.dc6` direction index.
    pub dir_idx: usize,
    /// Resolved animation frame index.
    pub frame_idx: usize,
}

impl LegacyMissileDrawCall {
    /// Converts this draw call into a [`LegacyMissile`] consumable directly by `LegacyRenderer`.
    pub fn to_legacy_missile(&self, full_bright: bool) -> Option<LegacyMissile> {
        let sprite = match &self.sprite {
            LegacyActorSprite::Dcc {
                sprite,
                direction,
                frame,
                ..
            } => LegacyMissileSprite::Dcc {
                sprite: Arc::clone(sprite),
                direction: *direction,
                frame: *frame,
            },
            LegacyActorSprite::Dc6 {
                sprite,
                direction,
                frame,
                ..
            } => LegacyMissileSprite::Dc6 {
                sprite: Arc::clone(sprite),
                direction: *direction,
                frame: *frame,
            },
            LegacyActorSprite::Composite { .. } => return None,
        };
        Some(LegacyMissile {
            world_x: self.subtile[0],
            world_y: self.subtile[1],
            z_px: self.height_px.round() as i32,
            sprite,
            blend: self.blend,
            full_bright,
        })
    }

    /// Converts this draw call's dynamic illumination into a [`LegacyLight`], if lit.
    pub fn to_legacy_light(&self) -> Option<LegacyLight> {
        if self.light_radius <= 0.0 {
            return None;
        }
        Some(LegacyLight {
            world_x: self.subtile[0],
            world_y: self.subtile[1],
            radius_subtiles: self.light_radius,
            intensity: 0.9,
            tint_rgb: [
                0.85 + 0.35 * self.light_rgb[0],
                0.85 + 0.35 * self.light_rgb[1],
                0.85 + 0.35 * self.light_rgb[2],
            ],
        })
    }
}

/// Immutable sprite cache resolving `data/global/missiles/{celfile}.{dcc,dc6}` via [`GameFiles`]
/// and emitting [`LegacyMissileDrawCall`] entries for active simulated missiles.
#[derive(Clone)]
pub struct LegacyMissileSpriteCache {
    assets: Arc<LegacyAssetCache>,
    sprites: HashMap<String, CachedMissileSprite>,
    missing: HashSet<String>,
}

impl Default for LegacyMissileSpriteCache {
    fn default() -> Self {
        Self::new()
    }
}

impl LegacyMissileSpriteCache {
    /// Creates a missile sprite cache backed by a fresh [`LegacyAssetCache`].
    pub fn new() -> Self {
        Self::with_asset_cache(Arc::new(LegacyAssetCache::new()))
    }

    /// Creates a missile sprite cache sharing an existing [`LegacyAssetCache`].
    pub fn with_asset_cache(assets: Arc<LegacyAssetCache>) -> Self {
        Self {
            assets,
            sprites: HashMap::new(),
            missing: HashSet::new(),
        }
    }

    /// Returns the underlying shared [`LegacyAssetCache`].
    #[inline]
    pub fn asset_cache(&self) -> &Arc<LegacyAssetCache> {
        &self.assets
    }

    /// Number of unique `celfile` entries currently cached.
    #[inline]
    pub fn loaded_count(&self) -> usize {
        self.sprites.len()
    }

    /// Inserts a pre-decoded [`Dcc`] sprite under `cel_file` (useful for unit tests and preloading).
    pub fn insert_dcc(&mut self, cel_file: &str, dcc: Arc<Dcc>) {
        let key = normalize_celfile(cel_file);
        if !key.is_empty() {
            self.missing.remove(&key);
            self.sprites.insert(key, CachedMissileSprite::Dcc(dcc));
        }
    }

    /// Inserts a pre-decoded [`Dc6`] sprite under `cel_file`.
    pub fn insert_dc6(&mut self, cel_file: &str, dc6: Arc<Dc6>) {
        let key = normalize_celfile(cel_file);
        if !key.is_empty() {
            self.missing.remove(&key);
            self.sprites.insert(key, CachedMissileSprite::Dc6(dc6));
        }
    }

    /// Returns a previously cached missile sprite without performing CASC I/O.
    pub fn get_cached(&self, cel_file: &str) -> Option<CachedMissileSprite> {
        let key = normalize_celfile(cel_file);
        if key.is_empty() {
            return None;
        }
        self.sprites.get(&key).cloned()
    }

    /// Resolves and caches `data/global/missiles/{celfile}.dcc` (falling back to `.dc6`)
    /// from installed CASC [`GameFiles`]. Missing paths are negatively cached.
    pub fn load_sprite(
        &mut self,
        gamefiles: &GameFiles,
        cel_file: &str,
    ) -> Option<CachedMissileSprite> {
        let key = normalize_celfile(cel_file);
        if key.is_empty() || self.missing.contains(&key) {
            return None;
        }
        if let Some(existing) = self.sprites.get(&key) {
            return Some(existing.clone());
        }

        let dcc_path = format!("data/global/missiles/{key}.dcc");
        if gamefiles.contains(&dcc_path) {
            if let Ok(dcc) = self.assets.load_dcc(gamefiles, &dcc_path) {
                let entry = CachedMissileSprite::Dcc(dcc);
                self.sprites.insert(key, entry.clone());
                return Some(entry);
            }
        }

        let dc6_path = format!("data/global/missiles/{key}.dc6");
        if gamefiles.contains(&dc6_path) {
            if let Ok(dc6) = self.assets.load_dc6(gamefiles, &dc6_path) {
                let entry = CachedMissileSprite::Dc6(dc6);
                self.sprites.insert(key, entry.clone());
                return Some(entry);
            }
        }

        self.missing.insert(key);
        None
    }

    /// Emits [`LegacyMissileDrawCall`] entries for every visible live missile in `sim`,
    /// lazily decoding and caching `.dcc` / `.dc6` sprites via `gamefiles`.
    pub fn collect_draw_calls(
        &mut self,
        sim: &LegacyMissileSim,
        missiles: &LegacyMissileTable,
        gamefiles: &GameFiles,
    ) -> Vec<LegacyMissileDrawCall> {
        let alpha = sim.alpha();
        let mut out = Vec::with_capacity(sim.active_count());
        for inst in sim.instances() {
            if inst.expired {
                continue;
            }
            let Some(def) = missiles.get_by_id(inst.missile_id) else {
                continue;
            };
            if def.cel_file.is_empty() {
                continue;
            }
            let Some(cached) = self.load_sprite(gamefiles, &def.cel_file) else {
                continue;
            };
            if let Some(call) = build_draw_call(inst, def, &cached, alpha) {
                out.push(call);
            }
        }
        out
    }

    /// Emits [`LegacyMissileDrawCall`] entries using only already-cached sprites (no CASC I/O).
    pub fn collect_draw_calls_from_cache(
        &self,
        sim: &LegacyMissileSim,
        missiles: &LegacyMissileTable,
    ) -> Vec<LegacyMissileDrawCall> {
        let alpha = sim.alpha();
        let mut out = Vec::with_capacity(sim.active_count());
        for inst in sim.instances() {
            if inst.expired {
                continue;
            }
            let Some(def) = missiles.get_by_id(inst.missile_id) else {
                continue;
            };
            if def.cel_file.is_empty() {
                continue;
            }
            let Some(cached) = self.get_cached(&def.cel_file) else {
                continue;
            };
            if let Some(call) = build_draw_call(inst, def, &cached, alpha) {
                out.push(call);
            }
        }
        out
    }
}

fn build_draw_call(
    inst: &LegacyMissileInstance,
    def: &LegacyMissileDef,
    cached: &CachedMissileSprite,
    alpha: f32,
) -> Option<LegacyMissileDrawCall> {
    let sprite_dirs = cached.direction_count();
    let sprite_frames = cached.frames_per_direction();
    if sprite_dirs == 0 || sprite_frames == 0 {
        return None;
    }
    let table_dirs = def.normalized_dir_count();
    let effective_dirs = if table_dirs <= 1 {
        1
    } else {
        sprite_dirs.min(table_dirs).max(1)
    };
    let dir_idx = quantize_dir64(inst.dir64, effective_dirs) % sprite_dirs;
    let remaining_ticks = inst.range_ticks.saturating_sub(inst.age_ticks);
    let age_f = inst.age_ticks as f32 + alpha;
    let frame_idx =
        def.frame_for_tick(age_f, remaining_ticks, inst.start_frame, sprite_frames) % sprite_frames;
    let blend = def.blend_mode();
    let sprite = cached.to_actor_sprite(dir_idx, frame_idx, blend);
    Some(LegacyMissileDrawCall {
        subtile: inst.interpolated_subtile(alpha),
        height_px: inst.interpolated_height_px(alpha),
        sprite,
        blend,
        light_radius: def.light_radius_subtiles(),
        light_rgb: def.light_rgb_norm(),
        dir_idx,
        frame_idx,
    })
}

struct DeferredSpawn {
    missile_id: u16,
    origin: [f32; 2],
    dir_unit: [f32; 2],
    height_px: f32,
    skill_level: u16,
    motion: MissileMotionKind,
    range_override: Option<u32>,
}

impl DeferredSpawn {
    fn linear(missile_id: u16, origin: [f32; 2], dir_unit: [f32; 2], skill_level: u16) -> Self {
        Self {
            missile_id,
            origin,
            dir_unit,
            height_px: 0.0,
            skill_level,
            motion: MissileMotionKind::Linear,
            range_override: None,
        }
    }
}

fn default_motion_for_def(
    def: &LegacyMissileDef,
    table: &LegacyMissileTable,
    origin: [f32; 2],
    target: [f32; 2],
    dir_unit: [f32; 2],
) -> MissileMotionKind {
    match def.clt_do_func {
        // Fire Wall / Wake of Fire / Molten Boulder trail makers.
        6 | 47 | 52 => MissileMotionKind::WallMaker {
            spawn_interval: if def.clt_do_func == 52 { 3 } else { 2 },
        },
        // Homing missiles: Guided Arrow, Bone Spirit.
        7 => MissileMotionKind::Homing {
            target,
            turn_rate_rad: 0.22,
        },
        // Lightning / Chain Lightning / Sentry Lightning beams.
        8 => {
            let seg_id = def
                .clt_sub_missiles[0]
                .as_deref()
                .and_then(|n| table.id_by_name(n));
            MissileMotionKind::LightningChain {
                bounce_count: 0,
                segment_missile: seg_id,
            }
        }
        // Meteor target controller.
        9 => MissileMotionKind::MeteorController {
            drop_delay_ticks: 20,
            dropped: false,
        },
        // Blizzard center controller.
        13 => MissileMotionKind::BlizzardController {
            radius_subtiles: 4.5,
            spawn_interval: 3,
        },
        // Frozen Orb core.
        19 => MissileMotionKind::FrozenOrbCore {
            spin_angle_rad: 0.0,
            spin_step_rad: TAU / 7.0,
            bolt_interval: 2,
        },
        // Volcano fissure.
        50 => MissileMotionKind::VolcanoController {
            radius_subtiles: 2.5,
            spawn_interval: 5,
        },
        // Hurricane orbital debris.
        60 => {
            let angle = dir_unit[1].atan2(dir_unit[0]);
            MissileMotionKind::Orbital {
                origin,
                angle_rad: angle,
                angular_vel_rad: 0.24,
                radius: 3.0,
            }
        }
        _ => MissileMotionKind::Linear,
    }
}

#[inline]
fn normalize_delta(dx: f32, dy: f32) -> [f32; 2] {
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-5 {
        [std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2]
    } else {
        [dx / len, dy / len]
    }
}

#[inline]
fn rotate_vec2(v: [f32; 2], rad: f32) -> [f32; 2] {
    let (s, c) = rad.sin_cos();
    let nx = v[0] * c - v[1] * s;
    let ny = v[0] * s + v[1] * c;
    normalize_delta(nx, ny)
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn normalize_celfile(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") || trimmed == "0" {
        return String::new();
    }
    let mut s = trimmed.replace('\\', "/").to_ascii_lowercase();
    if let Some(stripped) = s.strip_prefix("data/global/missiles/") {
        s = stripped.to_owned();
    }
    if let Some(stripped) = s.strip_suffix(".dcc") {
        s = stripped.to_owned();
    } else if let Some(stripped) = s.strip_suffix(".dc6") {
        s = stripped.to_owned();
    }
    s
}

fn parse_opt_name(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("null") || s == "0" {
        None
    } else {
        Some(s.to_owned())
    }
}

fn parse_bool_flag(raw: &str) -> bool {
    matches!(raw.trim(), "1" | "true" | "TRUE" | "yes" | "YES")
}

fn parse_u8_or(raw: &str, default: u8) -> u8 {
    raw.trim()
        .parse::<i32>()
        .ok()
        .map_or(default, |v| v.clamp(0, 255) as u8)
}

fn parse_u16_or(raw: &str, default: u16) -> u16 {
    raw.trim()
        .parse::<i32>()
        .ok()
        .map_or(default, |v| v.clamp(0, i32::from(u16::MAX)) as u16)
}

fn parse_i16_or(raw: &str, default: i16) -> i16 {
    raw.trim()
        .parse::<i32>()
        .ok()
        .map_or(default, |v| v.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16)
}

/// Parses either a plain integer `Range` (`"50"`) or a D2R linear formula (`"90 + (lvl * 25)"`)
/// into `(base_range, per_level_range)`.
fn parse_range_expr(raw: &str) -> (u16, u16) {
    let s = raw.trim();
    if s.is_empty() {
        return (0, 0);
    }
    if let Ok(v) = s.parse::<i32>() {
        return (v.clamp(0, i32::from(u16::MAX)) as u16, 0);
    }
    let lower = s.to_ascii_lowercase();
    let base = lower
        .split('+')
        .next()
        .and_then(|part| part.trim().parse::<i32>().ok())
        .map_or(0, |v| v.clamp(0, i32::from(u16::MAX)) as u16);
    let per_lvl = lower
        .find("lvl")
        .and_then(|pos| {
            let after = &lower[pos + 3..];
            let mul_pos = after.find('*')?;
            let num_part = after[mul_pos + 1..].trim_start();
            let digits: String = num_part
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            digits.parse::<u16>().ok()
        })
        .unwrap_or(0);
    (base, per_lvl)
}

fn eval_legacy_skill_calc(formula: &str, params: &[i32; 8], lvl: i32) -> i32 {
    struct Parser<'a> {
        bytes: &'a [u8],
        pos: usize,
        params: &'a [i32; 8],
        lvl: i32,
    }
    impl<'a> Parser<'a> {
        fn skip_ws(&mut self) {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
        }
        fn peek(&mut self) -> Option<u8> {
            self.skip_ws();
            self.bytes.get(self.pos).copied()
        }
        fn parse_expr(&mut self) -> i32 {
            let mut acc = self.parse_term();
            loop {
                match self.peek() {
                    Some(b'+') => {
                        self.pos += 1;
                        acc = acc.saturating_add(self.parse_term());
                    }
                    Some(b'-') => {
                        self.pos += 1;
                        acc = acc.saturating_sub(self.parse_term());
                    }
                    _ => break,
                }
            }
            acc
        }
        fn parse_term(&mut self) -> i32 {
            let mut acc = self.parse_unary();
            loop {
                match self.peek() {
                    Some(b'*') => {
                        self.pos += 1;
                        acc = acc.saturating_mul(self.parse_unary());
                    }
                    Some(b'/') => {
                        self.pos += 1;
                        let rhs = self.parse_unary();
                        acc = if rhs == 0 { 0 } else { acc.saturating_div(rhs) };
                    }
                    _ => break,
                }
            }
            acc
        }
        fn parse_unary(&mut self) -> i32 {
            match self.peek() {
                Some(b'-') => {
                    self.pos += 1;
                    self.parse_unary().saturating_neg()
                }
                Some(b'+') => {
                    self.pos += 1;
                    self.parse_unary()
                }
                _ => self.parse_primary(),
            }
        }
        fn skip_parens(&mut self) {
            if self.peek() != Some(b'(') {
                return;
            }
            self.pos += 1;
            let mut depth = 1usize;
            while self.pos < self.bytes.len() && depth > 0 {
                match self.bytes[self.pos] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                self.pos += 1;
            }
        }
        fn parse_primary(&mut self) -> i32 {
            match self.peek() {
                Some(b'(') => {
                    self.pos += 1;
                    let v = self.parse_expr();
                    if self.peek() == Some(b')') {
                        self.pos += 1;
                    }
                    v
                }
                Some(b) if b.is_ascii_digit() => {
                    let start = self.pos;
                    while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                        self.pos += 1;
                    }
                    std::str::from_utf8(&self.bytes[start..self.pos])
                        .ok()
                        .and_then(|s| s.parse::<i32>().ok())
                        .unwrap_or(0)
                }
                Some(b) if b.is_ascii_alphabetic() || b == b'_' => {
                    let start = self.pos;
                    while self.pos < self.bytes.len()
                        && (self.bytes[self.pos].is_ascii_alphanumeric()
                            || self.bytes[self.pos] == b'_')
                    {
                        self.pos += 1;
                    }
                    let ident = std::str::from_utf8(&self.bytes[start..self.pos])
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if self.peek() == Some(b'(') {
                        if ident == "min" || ident == "max" {
                            self.pos += 1;
                            let a = self.parse_expr();
                            let b = if self.peek() == Some(b',') {
                                self.pos += 1;
                                self.parse_expr()
                            } else {
                                a
                            };
                            if self.peek() == Some(b')') {
                                self.pos += 1;
                            }
                            return if ident == "min" { a.min(b) } else { a.max(b) };
                        }
                        self.skip_parens();
                        return 0;
                    }
                    let linear = |a: usize, b: usize| {
                        self.params[a]
                            .saturating_add((self.lvl - 1).saturating_mul(self.params[b]))
                    };
                    match ident.as_str() {
                        "lvl" | "blvl" | "ulvl" => self.lvl,
                        "par1" => self.params[0],
                        "par2" => self.params[1],
                        "par3" => self.params[2],
                        "par4" => self.params[3],
                        "par5" => self.params[4],
                        "par6" => self.params[5],
                        "par7" => self.params[6],
                        "par8" => self.params[7],
                        "ln12" => linear(0, 1),
                        "ln34" => linear(2, 3),
                        "ln56" => linear(4, 5),
                        "ln78" => linear(6, 7),
                        _ => 0,
                    }
                }
                _ => 0,
            }
        }
    }
    let trimmed = formula.trim().trim_matches('"');
    if trimmed.is_empty() {
        return 0;
    }
    let mut p = Parser {
        bytes: trimmed.as_bytes(),
        pos: 0,
        params,
        lvl: lvl.max(1),
    };
    p.parse_expr()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area_fixture() -> (LegacyMissileTable, LegacySkillCastTable) {
        let missiles = concat!(
            "Missile\t*ID\tpCltDoFunc\tpCltHitFunc\tVel\tMaxVel\tAccel\tRange\tLevRange\tCelFile\tAnimLen\tAnimSpeed\tNumDirections\tCltHitSubMissile1\n",
            "air_carrier\t1\t1\t44\t24\t24\t0\t40\t0\tnull\t1\t16\t1\tground_unit\n",
            "static_carrier\t2\t1\t44\t0\t0\t0\t10\t0\tnull\t1\t16\t1\tground_unit\n",
            "ground_unit\t3\t1\t0\t0\t0\t0\t200\t0\tgroundsprite\t8\t16\t1\t\n",
        );
        let skills = concat!(
            "skill\t*Id\tcharclass\tcltdofunc\tcltmissilea\tprgcalc1\taurarangecalc\tParam1\tParam2\n",
            "area_single\t501\tass\t5\tair_carrier\t1\t20\t\t\n",
            "area_multi\t502\tass\t5\tair_carrier\tpar1\tpar2\t3\t20\n",
            "area_small_r\t503\tass\t5\tair_carrier\t3\t1\t\t\n",
            "area_zero_count\t504\tass\t5\tair_carrier\t0\t20\t\t\n",
            "area_zero_vel\t505\tass\t5\tstatic_carrier\t1\t20\t\t\n",
        );
        (
            LegacyMissileTable::from_tsv(missiles),
            LegacySkillCastTable::from_tsv(skills),
        )
    }

    #[test]
    fn cltdofunc_5_single_point_lobs_and_spawns_hit44_at_target() {
        let (missiles, skills) = area_fixture();
        let caster = [10.0, 10.0];
        let target = [20.0, 10.0];
        for skill_id in [501u16, 503u16] {
            let mut sim = LegacyMissileSim::new(7);
            let ids = sim.cast_skill(
                &skills,
                &missiles,
                SkillCastRequest {
                    skill_id,
                    caster_subtile: caster,
                    target_subtile: target,
                    skill_level: 1,
                    dir64: None,
                },
            );
            assert_eq!(ids.len(), 1);
            let inst = sim.get(ids[0]).unwrap();
            assert_eq!(inst.subtile, caster);
            let expected_ticks = (((10.0 * 65536.0) / (16.0 * 4608.0_f32)).max(1.0).round() as u32).max(1);
            assert_eq!(inst.range_ticks, expected_ticks);
            assert!(matches!(inst.motion, MissileMotionKind::Lob { landing, .. } if landing == target));

            // Mid-flight rises in a parabolic arc above ground.
            for _ in 0..(expected_ticks / 2) {
                sim.step_tick(&missiles);
            }
            assert!(sim.get(ids[0]).unwrap().height_px > 0.0);

            // Remaining ticks complete flight and spawn CltHitSubMissile1 right at `target`.
            for _ in (expected_ticks / 2)..expected_ticks {
                sim.step_tick(&missiles);
            }
            assert!(sim.get(ids[0]).is_none(), "carrier expired at landing");
            assert_eq!(sim.active_count(), 1);
            let child = &sim.instances()[0];
            assert_eq!(child.missile_id, 3);
            assert!((child.subtile[0] - target[0]).abs() < 1e-4 && (child.subtile[1] - target[1]).abs() < 1e-4);
        }
    }

    #[test]
    fn cltdofunc_5_multi_point_scatters_and_lands_children_at_scattered_points() {
        let (missiles, skills) = area_fixture();
        let caster = [10.0, 10.0];
        let target = [30.0, 10.0];
        let mut sim = LegacyMissileSim::new(42);
        let ids = sim.cast_skill(
            &skills,
            &missiles,
            SkillCastRequest {
                skill_id: 502,
                caster_subtile: caster,
                target_subtile: target,
                skill_level: 1,
                dir64: None,
            },
        );
        assert!(!ids.is_empty() && ids.len() <= 3);
        let mut landings = Vec::new();
        let mut max_ticks = 0u32;
        for id in &ids {
            let inst = sim.get(*id).unwrap();
            assert_eq!(inst.subtile, caster);
            let MissileMotionKind::Lob { landing, flight_ticks, .. } = inst.motion else {
                panic!("expected Lob motion");
            };
            assert!((landing[0] - target[0]).abs() <= 20.0 && (landing[1] - target[1]).abs() <= 20.0);
            let dcx = landing[0] - caster[0];
            let dcy = landing[1] - caster[1];
            assert!(dcx * dcx + dcy * dcy >= 4.0, "must skip within 2 subtiles of caster");
            let dist = dcx.hypot(dcy);
            let expected_ticks = (((dist * 65536.0) / (16.0 * 4608.0_f32)).max(1.0).round() as u32).max(1);
            assert_eq!(flight_ticks, expected_ticks);
            landings.push(landing);
            max_ticks = max_ticks.max(flight_ticks);
        }
        for _ in 0..max_ticks {
            sim.step_tick(&missiles);
        }
        assert_eq!(sim.active_count(), landings.len());
        for landing in &landings {
            assert!(sim.instances().iter().any(|m| {
                m.missile_id == 3
                    && (m.subtile[0] - landing[0]).abs() < 1e-4
                    && (m.subtile[1] - landing[1]).abs() < 1e-4
            }));
        }
    }

    #[test]
    fn cltdofunc_5_guards_zero_count_zero_velocity_and_coincident_target() {
        let (missiles, skills) = area_fixture();
        let mut sim = LegacyMissileSim::new(9);
        assert!(sim
            .cast_skill(
                &skills,
                &missiles,
                SkillCastRequest {
                    skill_id: 504,
                    caster_subtile: [10.0, 10.0],
                    target_subtile: [20.0, 10.0],
                    skill_level: 1,
                    dir64: None,
                },
            )
            .is_empty());

        for (skill_id, target) in [(505u16, [20.0, 10.0]), (501u16, [10.0, 10.0])] {
            let mut s = LegacyMissileSim::new(9);
            let ids = s.cast_skill(
                &skills,
                &missiles,
                SkillCastRequest {
                    skill_id,
                    caster_subtile: [10.0, 10.0],
                    target_subtile: target,
                    skill_level: 1,
                    dir64: None,
                },
            );
            assert_eq!(ids.len(), 1);
            s.step_tick(&missiles);
            assert_eq!(s.active_count(), 1);
            let child = &s.instances()[0];
            assert_eq!(child.missile_id, 3);
            assert_eq!(child.subtile, target);
            assert!(child.subtile[0].is_finite() && child.subtile[1].is_finite());
        }
    }

    #[test]
    fn legacy_skill_calc_evaluates_params_and_formulas() {
        let p = [3, 2, 10, 5, 0, 0, 0, 0];
        assert_eq!(eval_legacy_skill_calc("par1 + (lvl - 1) * par2", &p, 4), 9);
        assert_eq!(eval_legacy_skill_calc("min(ln12, par3)", &p, 8), 10);
        assert_eq!(eval_legacy_skill_calc("par1 + lvl / par2 + skill('other'.blvl) / 3", &p, 6), 6);
        assert_eq!(eval_legacy_skill_calc("", &p, 1), 0);
    }
}
