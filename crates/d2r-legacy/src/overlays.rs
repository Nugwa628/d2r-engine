//! Table-driven classic Diablo II 2D overlay, state, skill, shrine, and portal
//! metadata parsers (`overlay.txt`, `states.txt`, `skills.txt`) and cached
//! `.dcc`/`.dc6` sprite/layer/light resolver.

use crate::cache::LegacyAssetCache;
use crate::cof::{classic_dir_to_dcc, Component};
use crate::dc6::Dc6;
use crate::dcc::Dcc;
use crate::renderer::{LegacyActorSprite, LegacyBlendMode};
use crate::{LegacyError, Result};
use d2r_assets::gamefiles::GameFiles;
use std::collections::HashMap;
use std::sync::Arc;

/// Installed CASC path for classic `overlay.txt`.
pub const OVERLAY_TXT_PATH: &str = "data/global/excel/overlay.txt";

/// Installed CASC path for classic `states.txt`.
pub const STATES_TXT_PATH: &str = "data/global/excel/states.txt";

/// Installed CASC path for classic `skills.txt`.
pub const SKILLS_TXT_PATH: &str = "data/global/excel/skills.txt";

/// Asset directory prefix for classic overlay `.dcc` / `.dc6` sprites.
pub const OVERLAY_ASSET_PREFIX: &str = "data/global/overlays/";

/// Default overlay playback rate in frames per second when `AnimRate` is `0`.
pub const DEFAULT_OVERLAY_FPS: f32 = 16.0;

/// Classic Diablo II aura rotation interval in seconds when multiple aura states
/// are active on the same unit simultaneously (100 game frames at 25 Hz = 4.0 s).
pub const DEFAULT_AURA_ROTATION_SECS: f32 = 4.0;

/// Default portal playback rate (`FrameDelta = 200` in `objects.txt` -> `25 * 200 / 256`).
const DEFAULT_PORTAL_FPS: f32 = 25.0 * 200.0 / 256.0;

/// Parsed row from classic Diablo II `data/global/excel/overlay.txt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyOverlayDef {
    /// 0-based overlay ID (`*ID` column or sequential index skipping separator rows).
    pub id: u32,
    /// Overlay key name (`overlay` column, e.g. `"aura_might_front"`).
    pub name: String,
    /// Sprite stem relative to `data/global/overlays/` (`Filename` column, e.g. `"AuraMightFront"`).
    pub filename: String,
    /// `PreDraw` column: `true` draws behind the actor (back layer), `false` draws in front.
    pub pre_draw: bool,
    /// Raw `Trans` draw-mode code from `overlay.txt`.
    pub trans: u8,
    /// Resolved `pal.pl2` blend mode corresponding to `trans`.
    pub blend_mode: LegacyBlendMode,
    /// Initial radial light radius in subtiles (`InitRadius`).
    pub init_radius: u8,
    /// Steady-state radial light radius in subtiles (`Radius`).
    pub radius: u8,
    /// Light tint red channel (`Red`, `0..=255`).
    pub red: u8,
    /// Light tint green channel (`Green`, `0..=255`).
    pub green: u8,
    /// Light tint blue channel (`Blue`, `0..=255`).
    pub blue: u8,
    /// Horizontal screen-space pixel offset (`Xoffset`).
    pub x_offset: i32,
    /// Vertical screen-space pixel offset (`Yoffset`).
    pub y_offset: i32,
    /// Optional monster-size vertical height offsets (`Height1..=Height4`).
    pub heights: [i32; 4],
    /// Animation playback rate in frames per second (`AnimRate`; `0` falls back to [`DEFAULT_OVERLAY_FPS`]).
    pub anim_rate: u32,
    /// Pause duration between loop cycles in milliseconds (`LoopWaitTime`).
    pub loop_wait_time: u32,
    /// Optional facing direction override (`Dir` column when present; defaults to `0`).
    pub dir: i32,
    /// Number of sprite directions (`NumDirections`, at least `1`).
    pub num_directions: u8,
    /// Local blood tint flag (`LocalBlood`).
    pub local_blood: u8,
    /// Owner category tag (`Character`, e.g. `"paladin"`, `"common"`).
    pub character: String,
    /// Suppresses drawing when set (`NoDraw` column when present).
    pub no_draw: bool,
    /// Variant group count (`1ofN`, at least `1`; when `> 1`, selects among consecutive rows).
    pub one_of_n: u8,
}

impl LegacyOverlayDef {
    /// Converts a classic Diablo II `overlay.txt` `Trans` draw-mode code into a [`LegacyBlendMode`].
    ///
    /// Matches Diablo II's `D2C_DrawModes` table:
    /// - `0`: 25% alpha (`Alpha25`)
    /// - `1`: 50% alpha (`Alpha50`)
    /// - `2`: 75% alpha (`Alpha75`)
    /// - `3`: additive luminance glow (`Additive`)
    /// - `4`: burn / darken (`Multiplicative`)
    /// - `5`: normal solid sprite (`Opaque`)
    /// - `6 | 7 | 8`: highlight / max-component blend (`MaxComponent`)
    #[inline]
    pub const fn blend_from_trans(trans: u8) -> LegacyBlendMode {
        match trans {
            0 => LegacyBlendMode::Alpha25,
            1 => LegacyBlendMode::Alpha50,
            2 => LegacyBlendMode::Alpha75,
            3 => LegacyBlendMode::Additive,
            4 => LegacyBlendMode::Multiplicative,
            5 => LegacyBlendMode::Opaque,
            6..=8 => LegacyBlendMode::MaxComponent,
            _ => LegacyBlendMode::Additive,
        }
    }

    /// Returns `true` when this overlay references a real drawable sprite (not `NoDraw`, empty, or `"null"`).
    #[inline]
    pub fn is_drawable(&self) -> bool {
        !self.no_draw && !self.filename.is_empty() && !self.filename.eq_ignore_ascii_case("null")
    }

    /// Screen-space anchor offset `[x_offset, y_offset]`.
    #[inline]
    pub const fn offset(&self) -> [i32; 2] {
        [self.x_offset, self.y_offset]
    }

    /// Effective steady-state radial light radius in subtiles (`Radius`, falling back to `InitRadius`).
    #[inline]
    pub fn light_radius(&self) -> f32 {
        let r = if self.radius > 0 {
            self.radius
        } else {
            self.init_radius
        };
        f32::from(r)
    }

    /// Interpolates radial light radius from `InitRadius` to `Radius` for normalized `progress` in `0.0..=1.0`.
    #[inline]
    pub fn light_radius_at(&self, progress: f32) -> f32 {
        let t = progress.clamp(0.0, 1.0);
        let r0 = f32::from(self.init_radius);
        let r1 = f32::from(self.radius);
        r0 + (r1 - r0) * t
    }

    /// Normalized RGB light tint `[r, g, b]` in `0.0..=1.0`.
    #[inline]
    pub fn light_rgb(&self) -> [f32; 3] {
        [
            f32::from(self.red) / 255.0,
            f32::from(self.green) / 255.0,
            f32::from(self.blue) / 255.0,
        ]
    }

    /// Effective animation playback rate in frames per second.
    #[inline]
    pub fn fps(&self) -> f32 {
        if self.anim_rate == 0 {
            DEFAULT_OVERLAY_FPS
        } else {
            self.anim_rate as f32
        }
    }

    /// Computes the animation frame index at `elapsed_secs` for a sprite with `frame_count` frames.
    pub fn frame_index_at(&self, elapsed_secs: f32, frame_count: usize, looping: bool) -> usize {
        if frame_count <= 1 || !elapsed_secs.is_finite() || elapsed_secs <= 0.0 {
            return 0;
        }
        let fps = self.fps();
        if !looping {
            let idx = (elapsed_secs * fps).floor() as usize;
            return idx.min(frame_count - 1);
        }
        if self.loop_wait_time > 0 {
            let anim_secs = (frame_count as f32) / fps;
            let wait_secs = (self.loop_wait_time as f32) / 1000.0;
            let cycle_secs = anim_secs + wait_secs;
            if cycle_secs > 0.0 {
                let phase = elapsed_secs.rem_euclid(cycle_secs);
                if phase >= anim_secs {
                    return frame_count - 1;
                }
                return ((phase * fps).floor() as usize).min(frame_count - 1);
            }
        }
        ((elapsed_secs * fps).floor() as usize) % frame_count
    }

    /// Returns `true` if a looping overlay with `LoopWaitTime > 0` is currently in its inter-loop pause.
    pub fn is_in_loop_wait(&self, elapsed_secs: f32, frame_count: usize) -> bool {
        if self.loop_wait_time == 0 || frame_count == 0 || !elapsed_secs.is_finite() || elapsed_secs < 0.0 {
            return false;
        }
        let anim_secs = (frame_count as f32) / self.fps();
        let wait_secs = (self.loop_wait_time as f32) / 1000.0;
        let cycle_secs = anim_secs + wait_secs;
        cycle_secs > 0.0 && elapsed_secs.rem_euclid(cycle_secs) >= anim_secs
    }

    /// Returns `true` once a non-looping (one-shot) overlay has played past its final frame.
    pub fn is_one_shot_finished(&self, elapsed_secs: f32, frame_count: usize) -> bool {
        if frame_count == 0 {
            return true;
        }
        if !elapsed_secs.is_finite() || elapsed_secs < 0.0 {
            return false;
        }
        elapsed_secs * self.fps() >= frame_count as f32
    }

    /// Returns normalized lowercase candidate CASC paths (`.dcc` then `.dc6`) for this overlay's sprite.
    pub fn sprite_candidates(&self) -> Vec<String> {
        if !self.is_drawable() {
            return Vec::new();
        }
        overlay_sprite_candidates(&self.filename)
    }
}

/// Builds normalized lowercase candidate CASC sprite paths (`.dcc` then `.dc6`) for a `Filename` cell.
pub fn overlay_sprite_candidates(filename: &str) -> Vec<String> {
    let trimmed = filename.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
        return Vec::new();
    }
    let normalized = trimmed
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_ascii_lowercase();

    let (prefix, rest) = if normalized.starts_with("data/") {
        ("", normalized.as_str())
    } else if let Some(stripped) = normalized.strip_prefix(OVERLAY_ASSET_PREFIX) {
        (OVERLAY_ASSET_PREFIX, stripped)
    } else {
        (OVERLAY_ASSET_PREFIX, normalized.as_str())
    };

    if let Some(stem) = rest.strip_suffix(".dcc") {
        vec![format!("{prefix}{stem}.dcc"), format!("{prefix}{stem}.dc6")]
    } else if let Some(stem) = rest.strip_suffix(".dc6") {
        vec![format!("{prefix}{stem}.dc6"), format!("{prefix}{stem}.dcc")]
    } else {
        vec![format!("{prefix}{rest}.dcc"), format!("{prefix}{rest}.dc6")]
    }
}

/// Parsed classic `overlay.txt` table indexed by both overlay ID and case-insensitive name.
#[derive(Clone, Debug, Default)]
pub struct LegacyOverlayTable {
    defs: Vec<LegacyOverlayDef>,
    by_name: HashMap<String, usize>,
    by_id: HashMap<u32, usize>,
}

impl LegacyOverlayTable {
    /// Parses `overlay.txt` from UTF-8 tab-separated text.
    pub fn from_tsv(tsv: &str) -> Result<Self> {
        let mut lines = tsv.lines();
        let header_line = lines.next().ok_or_else(|| LegacyError::InvalidHeader {
            format: "overlay.txt",
            detail: "empty TSV input".into(),
        })?;
        let headers = split_tsv_header(header_line);
        let col_overlay = find_col(&headers, "overlay").ok_or_else(|| LegacyError::InvalidHeader {
            format: "overlay.txt",
            detail: "missing required 'overlay' column".into(),
        })?;
        let col_filename =
            find_col(&headers, "Filename").ok_or_else(|| LegacyError::InvalidHeader {
                format: "overlay.txt",
                detail: "missing required 'Filename' column".into(),
            })?;

        let col_id = find_col(&headers, "*ID").or_else(|| find_col(&headers, "ID"));
        let col_predraw = find_col(&headers, "PreDraw");
        let col_trans = find_col(&headers, "Trans");
        let col_init_radius = find_col(&headers, "InitRadius");
        let col_radius = find_col(&headers, "Radius");
        let col_red = find_col(&headers, "Red");
        let col_green = find_col(&headers, "Green");
        let col_blue = find_col(&headers, "Blue");
        let col_xoff = find_col(&headers, "Xoffset");
        let col_yoff = find_col(&headers, "Yoffset");
        let col_h1 = find_col(&headers, "Height1");
        let col_h2 = find_col(&headers, "Height2");
        let col_h3 = find_col(&headers, "Height3");
        let col_h4 = find_col(&headers, "Height4");
        let col_anim_rate = find_col(&headers, "AnimRate");
        let col_loop_wait = find_col(&headers, "LoopWaitTime");
        let col_dir = find_col(&headers, "Dir");
        let col_num_dirs = find_col(&headers, "NumDirections");
        let col_local_blood = find_col(&headers, "LocalBlood");
        let col_character = find_col(&headers, "Character");
        let col_no_draw = find_col(&headers, "NoDraw");
        let col_one_of_n = find_col(&headers, "1ofN");

        let mut defs = Vec::new();
        let mut by_name = HashMap::new();
        let mut by_id = HashMap::new();
        let mut next_id = 0u32;

        for line in lines {
            if line.trim().is_empty() {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            let name = cell(&cols, col_overlay);
            if name.is_empty() {
                continue;
            }
            let filename = cell(&cols, col_filename);
            let raw_id = col_id.map(|c| cell(&cols, c)).unwrap_or("");
            // Skip classic Expansion separator rows (`overlay = "Expansion"`, `*ID = "xxx"`, empty `Filename`).
            if filename.is_empty()
                && (name.eq_ignore_ascii_case("Expansion")
                    || (!raw_id.is_empty() && raw_id.parse::<u32>().is_err()))
            {
                continue;
            }

            let id = raw_id.parse::<u32>().unwrap_or(next_id);
            next_id = id.saturating_add(1);

            let trans = opt_col_u8(&cols, col_trans, 3);
            let def = LegacyOverlayDef {
                id,
                name: name.to_owned(),
                filename: filename.to_owned(),
                pre_draw: opt_col_bool(&cols, col_predraw),
                trans,
                blend_mode: LegacyOverlayDef::blend_from_trans(trans),
                init_radius: opt_col_u8(&cols, col_init_radius, 0),
                radius: opt_col_u8(&cols, col_radius, 0),
                red: opt_col_u8(&cols, col_red, 255),
                green: opt_col_u8(&cols, col_green, 255),
                blue: opt_col_u8(&cols, col_blue, 255),
                x_offset: opt_col_i32(&cols, col_xoff, 0),
                y_offset: opt_col_i32(&cols, col_yoff, 0),
                heights: [
                    opt_col_i32(&cols, col_h1, 0),
                    opt_col_i32(&cols, col_h2, 0),
                    opt_col_i32(&cols, col_h3, 0),
                    opt_col_i32(&cols, col_h4, 0),
                ],
                anim_rate: opt_col_u32(&cols, col_anim_rate, 0),
                loop_wait_time: opt_col_u32(&cols, col_loop_wait, 0),
                dir: opt_col_i32(&cols, col_dir, 0),
                num_directions: opt_col_u8(&cols, col_num_dirs, 1).max(1),
                local_blood: opt_col_u8(&cols, col_local_blood, 0),
                character: col_character
                    .map(|c| cell(&cols, c).to_owned())
                    .unwrap_or_default(),
                no_draw: opt_col_bool(&cols, col_no_draw),
                one_of_n: opt_col_u8(&cols, col_one_of_n, 1).max(1),
            };

            let idx = defs.len();
            by_name.entry(def.name.to_ascii_lowercase()).or_insert(idx);
            by_id.entry(def.id).or_insert(idx);
            defs.push(def);
        }

        Ok(Self {
            defs,
            by_name,
            by_id,
        })
    }

    /// Parses `overlay.txt` from raw bytes (UTF-8 / Latin-1 lossy).
    pub fn from_tsv_bytes(bytes: &[u8]) -> Result<Self> {
        let text = String::from_utf8_lossy(bytes);
        Self::from_tsv(&text)
    }

    /// Reads and parses `data/global/excel/overlay.txt` from installed game files.
    pub fn from_game_files(gamefiles: &GameFiles) -> Result<Self> {
        let bytes = gamefiles
            .read(OVERLAY_TXT_PATH)
            .map_err(|e| LegacyError::AssetLoad {
                path: OVERLAY_TXT_PATH.to_owned(),
                detail: e.0,
            })?;
        Self::from_tsv_bytes(&bytes)
    }

    /// Number of parsed overlay definitions.
    #[inline]
    pub fn len(&self) -> usize {
        self.defs.len()
    }

    /// Returns `true` when the table contains no overlay definitions.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }

    /// Slice of all parsed overlay definitions in table order.
    #[inline]
    pub fn defs(&self) -> &[LegacyOverlayDef] {
        &self.defs
    }

    /// Looks up an overlay definition by case-insensitive `overlay` name.
    pub fn by_name(&self, name: &str) -> Option<&LegacyOverlayDef> {
        let idx = *self.by_name.get(&name.trim().to_ascii_lowercase())?;
        self.defs.get(idx)
    }

    /// Looks up an overlay definition by numeric `*ID`.
    pub fn by_id(&self, id: u32) -> Option<&LegacyOverlayDef> {
        let idx = *self.by_id.get(&id)?;
        self.defs.get(idx)
    }

    /// Resolves `name` and applies classic `1ofN` variant selection using `seed`
    /// (`row_index + (seed % one_of_n)`).
    pub fn resolve_one_of_n(&self, name: &str, seed: u64) -> Option<&LegacyOverlayDef> {
        let base_idx = *self.by_name.get(&name.trim().to_ascii_lowercase())?;
        let base = self.defs.get(base_idx)?;
        if base.one_of_n <= 1 {
            return Some(base);
        }
        let offset = (seed % u64::from(base.one_of_n)) as usize;
        self.defs.get(base_idx + offset).or(Some(base))
    }
}

/// Parsed row from classic Diablo II `data/global/excel/states.txt` mapping a state
/// to its sustained overlays, cast/removal overlays, category flags, and color shifts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyStateOverlayMap {
    /// 0-based state ID (`*ID` column).
    pub id: u32,
    /// State key name (`state` column, e.g. `"might"`, `"amplifydamage"`, `"shrine_armor"`).
    pub state: String,
    /// Sustained overlay slots (`overlay1..=overlay4`).
    pub overlays: [Option<String>; 4],
    /// One-shot overlay played when the state is applied (`castoverlay`).
    pub cast_overlay: Option<String>,
    /// One-shot overlay played when the state is removed (`removerlay`).
    pub rem_overlay: Option<String>,
    /// Progressive charge overlay (`pgsvoverlay`).
    pub pgsv_overlay: Option<String>,
    /// Rotating aura flag (`aura`).
    pub aura: bool,
    /// Curse / overhead shrine flag (`curse`).
    pub curse: bool,
    /// Blue stat-sheet indicator (`blue` column or any `*blue` stat flag in `states.txt`).
    pub blue: bool,
    /// Green poison indicator (`green`).
    pub green: bool,
    /// Frozen shatter-on-death flag (`shatter`).
    pub shatter: bool,
    /// Periodic active tick flag (`active`).
    pub active: bool,
    /// Server does not replicate this state over the wire (`nosend`).
    pub no_send: bool,
    /// Suppresses all state overlays (`nooverlays`).
    pub no_overlays: bool,
    /// Unit disguise / shapeshift flag (`disguise`).
    pub disguise: bool,
    /// Color transform token (`transformcolor` column or `itemtrans`, e.g. `"cred"` for Enchant).
    pub transform_color: Option<String>,
    /// Palette color-shift index (`colorshift`, e.g. `108` cold/freeze, `104` poison, `73` revive).
    pub color_shift: Option<u32>,
    /// Optional unit light tint (`light-r`, `light-g`, `light-b`).
    pub light_rgb: Option<[u8; 3]>,
}

impl LegacyStateOverlayMap {
    /// Returns all non-empty sustained overlay names (`overlay1..=overlay4`), including
    /// states with `nooverlays = 1` (such as `bonearmor`, `cyclonearmor`, `maul`, and
    /// `feralrage`) whose `states.txt` rows still declare their sprite overlay names.
    pub fn active_overlay_names(&self) -> Vec<&str> {
        self.overlays.iter().filter_map(|o| o.as_deref()).collect()
    }

    /// Returns sustained overlay names (`overlay1..=overlay4`) only when `no_overlays` is clear,
    /// matching classic generic state-overlay attachment (`STATES_AddStateOverlays`).
    pub fn generic_overlay_names(&self) -> Vec<&str> {
        if self.no_overlays {
            return Vec::new();
        }
        self.active_overlay_names()
    }

    /// Returns `true` when this state represents a Shrine buff (`shrine_*`).
    #[inline]
    pub fn is_shrine(&self) -> bool {
        self.state.to_ascii_lowercase().starts_with("shrine_")
    }

    /// Returns `true` when this state is a non-shrine curse (`curse == true && !is_shrine()`).
    #[inline]
    pub fn is_curse_non_shrine(&self) -> bool {
        self.curse && !self.is_shrine()
    }
}

/// Parsed classic `states.txt` table indexed by both state ID and case-insensitive state name.
#[derive(Clone, Debug, Default)]
pub struct LegacyStateTable {
    states: Vec<LegacyStateOverlayMap>,
    by_name: HashMap<String, usize>,
    by_id: HashMap<u32, usize>,
}

impl LegacyStateTable {
    /// Parses `states.txt` from UTF-8 tab-separated text.
    pub fn from_tsv(tsv: &str) -> Result<Self> {
        let mut lines = tsv.lines();
        let header_line = lines.next().ok_or_else(|| LegacyError::InvalidHeader {
            format: "states.txt",
            detail: "empty TSV input".into(),
        })?;
        let headers = split_tsv_header(header_line);
        let col_state = find_col(&headers, "state").ok_or_else(|| LegacyError::InvalidHeader {
            format: "states.txt",
            detail: "missing required 'state' column".into(),
        })?;
        let col_id = find_col(&headers, "*ID").or_else(|| find_col(&headers, "ID"));
        let col_ov = [
            find_col(&headers, "overlay1"),
            find_col(&headers, "overlay2"),
            find_col(&headers, "overlay3"),
            find_col(&headers, "overlay4"),
        ];
        let col_cast = find_col(&headers, "castoverlay");
        let col_rem = find_col(&headers, "removerlay");
        let col_pgsv = find_col(&headers, "pgsvoverlay");
        let col_aura = find_col(&headers, "aura");
        let col_curse = find_col(&headers, "curse");
        let col_blue = find_col(&headers, "blue");
        let col_stat_blues: Vec<usize> = [
            "attblue",
            "damblue",
            "armblue",
            "rfblue",
            "rlblue",
            "rcblue",
            "stambarblue",
            "rpblue",
        ]
        .iter()
        .filter_map(|name| find_col(&headers, name))
        .collect();
        let col_green = find_col(&headers, "green");
        let col_shatter = find_col(&headers, "shatter");
        let col_active = find_col(&headers, "active");
        let col_nosend = find_col(&headers, "nosend");
        let col_nooverlays = find_col(&headers, "nooverlays");
        let col_disguise = find_col(&headers, "disguise");
        let col_transform_color = find_col(&headers, "transformcolor");
        let col_itemtrans = find_col(&headers, "itemtrans");
        let col_colorshift = find_col(&headers, "colorshift");
        let col_light_r = find_col(&headers, "light-r");
        let col_light_g = find_col(&headers, "light-g");
        let col_light_b = find_col(&headers, "light-b");

        let mut states = Vec::new();
        let mut by_name = HashMap::new();
        let mut by_id = HashMap::new();
        let mut next_id = 0u32;

        for line in lines {
            if line.trim().is_empty() {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            let state = cell(&cols, col_state);
            if state.is_empty() {
                continue;
            }
            let raw_id = col_id.map(|c| cell(&cols, c)).unwrap_or("");
            if state.eq_ignore_ascii_case("Expansion")
                && !raw_id.is_empty()
                && raw_id.parse::<u32>().is_err()
            {
                continue;
            }
            let id = raw_id.parse::<u32>().unwrap_or(next_id);
            next_id = id.saturating_add(1);

            let blue = opt_col_bool(&cols, col_blue)
                || col_stat_blues.iter().any(|&c| parse_bool(cell(&cols, c)));
            let transform_color = opt_col_string(&cols, col_transform_color)
                .or_else(|| opt_col_string(&cols, col_itemtrans));
            let color_shift = col_colorshift
                .and_then(|c| cell(&cols, c).parse::<u32>().ok())
                .filter(|&v| v > 0);
            let light_rgb = match (
                col_light_r.and_then(|c| cell(&cols, c).parse::<u8>().ok()),
                col_light_g.and_then(|c| cell(&cols, c).parse::<u8>().ok()),
                col_light_b.and_then(|c| cell(&cols, c).parse::<u8>().ok()),
            ) {
                (Some(r), Some(g), Some(b)) if (r | g | b) != 0 => Some([r, g, b]),
                _ => None,
            };

            let entry = LegacyStateOverlayMap {
                id,
                state: state.to_owned(),
                overlays: [
                    opt_col_string(&cols, col_ov[0]),
                    opt_col_string(&cols, col_ov[1]),
                    opt_col_string(&cols, col_ov[2]),
                    opt_col_string(&cols, col_ov[3]),
                ],
                cast_overlay: opt_col_string(&cols, col_cast),
                rem_overlay: opt_col_string(&cols, col_rem),
                pgsv_overlay: opt_col_string(&cols, col_pgsv),
                aura: opt_col_bool(&cols, col_aura),
                curse: opt_col_bool(&cols, col_curse),
                blue,
                green: opt_col_bool(&cols, col_green),
                shatter: opt_col_bool(&cols, col_shatter),
                active: opt_col_bool(&cols, col_active),
                no_send: opt_col_bool(&cols, col_nosend),
                no_overlays: opt_col_bool(&cols, col_nooverlays),
                disguise: opt_col_bool(&cols, col_disguise),
                transform_color,
                color_shift,
                light_rgb,
            };

            let idx = states.len();
            by_name
                .entry(entry.state.to_ascii_lowercase())
                .or_insert(idx);
            by_id.entry(entry.id).or_insert(idx);
            states.push(entry);
        }

        Ok(Self {
            states,
            by_name,
            by_id,
        })
    }

    /// Parses `states.txt` from raw bytes (UTF-8 / Latin-1 lossy).
    pub fn from_tsv_bytes(bytes: &[u8]) -> Result<Self> {
        let text = String::from_utf8_lossy(bytes);
        Self::from_tsv(&text)
    }

    /// Reads and parses `data/global/excel/states.txt` from installed game files.
    pub fn from_game_files(gamefiles: &GameFiles) -> Result<Self> {
        let bytes = gamefiles
            .read(STATES_TXT_PATH)
            .map_err(|e| LegacyError::AssetLoad {
                path: STATES_TXT_PATH.to_owned(),
                detail: e.0,
            })?;
        Self::from_tsv_bytes(&bytes)
    }

    /// Number of parsed state entries.
    #[inline]
    pub fn len(&self) -> usize {
        self.states.len()
    }

    /// Returns `true` when the table contains no state entries.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.states.is_empty()
    }

    /// Slice of all parsed states in table order.
    #[inline]
    pub fn states(&self) -> &[LegacyStateOverlayMap] {
        &self.states
    }

    /// Looks up a state entry by numeric `*ID`.
    pub fn by_id(&self, id: u32) -> Option<&LegacyStateOverlayMap> {
        let idx = *self.by_id.get(&id)?;
        self.states.get(idx)
    }

    /// Looks up a state entry by case-insensitive `state` name.
    pub fn by_name(&self, name: &str) -> Option<&LegacyStateOverlayMap> {
        let idx = *self.by_name.get(&name.trim().to_ascii_lowercase())?;
        self.states.get(idx)
    }

    /// Iterates over all states marked with `aura == true`.
    pub fn aura_states(&self) -> impl Iterator<Item = &LegacyStateOverlayMap> {
        self.states.iter().filter(|s| s.aura)
    }

    /// Iterates over all non-shrine curse states (`curse == true && !is_shrine()`).
    pub fn curse_states(&self) -> impl Iterator<Item = &LegacyStateOverlayMap> {
        self.states.iter().filter(|s| s.is_curse_non_shrine())
    }

    /// Iterates over all shrine buff states (`shrine_*`).
    pub fn shrine_states(&self) -> impl Iterator<Item = &LegacyStateOverlayMap> {
        self.states.iter().filter(|s| s.is_shrine())
    }
}

/// Parsed overlay and state bindings for a single skill row in `data/global/excel/skills.txt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacySkillOverlayBinding {
    /// 0-based skill ID (`*Id` column).
    pub id: u32,
    /// Skill name (`skill` column, e.g. `"Might"`, `"Amplify Damage"`, `"Battle Orders"`).
    pub skill: String,
    /// One-shot overlay played on cast (`castoverlay`).
    pub cast_overlay: Option<String>,
    /// Caster/self state applied by this skill (`aurastate`).
    pub aura_state: Option<String>,
    /// Target state applied by this skill (`auratargetstate`).
    pub aura_target_state: Option<String>,
    /// Passive state granted by this skill (`passivestate`).
    pub passive_state: Option<String>,
    /// Server-side overlay trigger (`srvoverlay`).
    pub srv_overlay: Option<String>,
    /// Target hit overlay (`tgtoverlay`).
    pub tgt_overlay: Option<String>,
    /// Progressive charge overlay (`prgoverlay`).
    pub prg_overlay: Option<String>,
    /// Client auxiliary overlay A (`cltoverlaya`).
    pub clt_overlay_a: Option<String>,
    /// Client auxiliary overlay B (`cltoverlayb`).
    pub clt_overlay_b: Option<String>,
}

/// Parsed `skills.txt` overlay and state binding table indexed by skill ID and case-insensitive name.
#[derive(Clone, Debug, Default)]
pub struct LegacySkillOverlayMap {
    skills: Vec<LegacySkillOverlayBinding>,
    by_name: HashMap<String, usize>,
    by_id: HashMap<u32, usize>,
}

impl LegacySkillOverlayMap {
    /// Parses `skills.txt` overlay bindings from UTF-8 tab-separated text.
    pub fn from_tsv(tsv: &str) -> Result<Self> {
        let mut lines = tsv.lines();
        let header_line = lines.next().ok_or_else(|| LegacyError::InvalidHeader {
            format: "skills.txt",
            detail: "empty TSV input".into(),
        })?;
        let headers = split_tsv_header(header_line);
        let col_skill = find_col(&headers, "skill").ok_or_else(|| LegacyError::InvalidHeader {
            format: "skills.txt",
            detail: "missing required 'skill' column".into(),
        })?;
        let col_id = find_col(&headers, "*Id").or_else(|| find_col(&headers, "Id"));
        let col_cast = find_col(&headers, "castoverlay");
        let col_aura = find_col(&headers, "aurastate");
        let col_aura_target = find_col(&headers, "auratargetstate");
        let col_passive = find_col(&headers, "passivestate");
        let col_srv = find_col(&headers, "srvoverlay");
        let col_tgt = find_col(&headers, "tgtoverlay");
        let col_prg = find_col(&headers, "prgoverlay");
        let col_clt_a = find_col(&headers, "cltoverlaya");
        let col_clt_b = find_col(&headers, "cltoverlayb");

        let mut skills = Vec::new();
        let mut by_name = HashMap::new();
        let mut by_id = HashMap::new();
        let mut next_id = 0u32;

        for line in lines {
            if line.trim().is_empty() {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            let skill = cell(&cols, col_skill);
            if skill.is_empty() {
                continue;
            }
            let raw_id = col_id.map(|c| cell(&cols, c)).unwrap_or("");
            if skill.eq_ignore_ascii_case("Expansion")
                && !raw_id.is_empty()
                && raw_id.parse::<u32>().is_err()
            {
                continue;
            }
            let id = raw_id.parse::<u32>().unwrap_or(next_id);
            next_id = id.saturating_add(1);

            let binding = LegacySkillOverlayBinding {
                id,
                skill: skill.to_owned(),
                cast_overlay: opt_col_string(&cols, col_cast),
                aura_state: opt_col_string(&cols, col_aura),
                aura_target_state: opt_col_string(&cols, col_aura_target),
                passive_state: opt_col_string(&cols, col_passive),
                srv_overlay: opt_col_string(&cols, col_srv),
                tgt_overlay: opt_col_string(&cols, col_tgt),
                prg_overlay: opt_col_string(&cols, col_prg),
                clt_overlay_a: opt_col_string(&cols, col_clt_a),
                clt_overlay_b: opt_col_string(&cols, col_clt_b),
            };

            let idx = skills.len();
            by_name
                .entry(binding.skill.to_ascii_lowercase())
                .or_insert(idx);
            by_id.entry(binding.id).or_insert(idx);
            skills.push(binding);
        }

        Ok(Self {
            skills,
            by_name,
            by_id,
        })
    }

    /// Parses `skills.txt` overlay bindings from raw bytes (UTF-8 / Latin-1 lossy).
    pub fn from_tsv_bytes(bytes: &[u8]) -> Result<Self> {
        let text = String::from_utf8_lossy(bytes);
        Self::from_tsv(&text)
    }

    /// Reads and parses `data/global/excel/skills.txt` from installed game files.
    pub fn from_game_files(gamefiles: &GameFiles) -> Result<Self> {
        let bytes = gamefiles
            .read(SKILLS_TXT_PATH)
            .map_err(|e| LegacyError::AssetLoad {
                path: SKILLS_TXT_PATH.to_owned(),
                detail: e.0,
            })?;
        Self::from_tsv_bytes(&bytes)
    }

    /// Number of parsed skill overlay bindings.
    #[inline]
    pub fn len(&self) -> usize {
        self.skills.len()
    }

    /// Returns `true` when the map contains no skill rows.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty()
    }

    /// Slice of all parsed skill overlay bindings.
    #[inline]
    pub fn skills(&self) -> &[LegacySkillOverlayBinding] {
        &self.skills
    }

    /// Looks up a skill binding by numeric `*Id`.
    pub fn by_id(&self, id: u32) -> Option<&LegacySkillOverlayBinding> {
        let idx = *self.by_id.get(&id)?;
        self.skills.get(idx)
    }

    /// Looks up a skill binding by case-insensitive `skill` name.
    pub fn by_name(&self, name: &str) -> Option<&LegacySkillOverlayBinding> {
        let idx = *self.by_name.get(&name.trim().to_ascii_lowercase())?;
        self.skills.get(idx)
    }

    /// Returns unique state names bound to a skill (`aurastate`, `auratargetstate`, `passivestate`).
    pub fn state_names_for_skill(&self, skill_name: &str) -> Vec<&str> {
        let Some(binding) = self.by_name(skill_name) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for name in [
            binding.aura_state.as_deref(),
            binding.aura_target_state.as_deref(),
            binding.passive_state.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if !out.iter().any(|existing: &&str| existing.eq_ignore_ascii_case(name)) {
                out.push(name);
            }
        }
        out
    }

    /// Resolves sustained caster overlay names (`aurastate` + `passivestate`) for `skill_name`.
    pub fn caster_overlay_names<'a>(
        &'a self,
        skill_name: &str,
        states: &'a LegacyStateTable,
    ) -> Vec<&'a str> {
        let Some(binding) = self.by_name(skill_name) else {
            return Vec::new();
        };
        collect_state_overlay_names(
            states,
            [
                binding.aura_state.as_deref(),
                binding.passive_state.as_deref(),
            ],
        )
    }

    /// Resolves sustained target overlay names (`auratargetstate`) for `skill_name`.
    pub fn target_overlay_names<'a>(
        &'a self,
        skill_name: &str,
        states: &'a LegacyStateTable,
    ) -> Vec<&'a str> {
        let Some(binding) = self.by_name(skill_name) else {
            return Vec::new();
        };
        collect_state_overlay_names(states, [binding.aura_target_state.as_deref()])
    }

    /// Resolves one-shot cast / trigger overlay names (`castoverlay`, `srvoverlay`, and state `castoverlay`)
    /// for `skill_name`.
    pub fn cast_overlay_names<'a>(
        &'a self,
        skill_name: &str,
        states: &'a LegacyStateTable,
    ) -> Vec<&'a str> {
        let Some(binding) = self.by_name(skill_name) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for ov in [
            binding.cast_overlay.as_deref(),
            binding.srv_overlay.as_deref(),
            binding.tgt_overlay.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            push_unique_ci(&mut out, ov);
        }
        for state_name in [
            binding.aura_state.as_deref(),
            binding.aura_target_state.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(st) = states.by_name(state_name) {
                if let Some(cast_ov) = st.cast_overlay.as_deref() {
                    push_unique_ci(&mut out, cast_ov);
                }
            }
        }
        out
    }
}

/// Classic Diablo II overhead Shrine buff types (`states.txt` IDs `128..=137`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LegacyShrineKind {
    Armor,
    Combat,
    ResistLightning,
    ResistFire,
    ResistCold,
    ResistPoison,
    Skill,
    ManaRegen,
    Stamina,
    Experience,
}

impl LegacyShrineKind {
    /// All 10 timed overhead Shrine buff kinds in `states.txt` order (`128..=137`).
    pub const ALL: [Self; 10] = [
        Self::Armor,
        Self::Combat,
        Self::ResistLightning,
        Self::ResistFire,
        Self::ResistCold,
        Self::ResistPoison,
        Self::Skill,
        Self::ManaRegen,
        Self::Stamina,
        Self::Experience,
    ];

    /// Corresponding `states.txt` `state` key name.
    #[inline]
    pub const fn state_name(self) -> &'static str {
        match self {
            Self::Armor => "shrine_armor",
            Self::Combat => "shrine_combat",
            Self::ResistLightning => "shrine_resist_lightning",
            Self::ResistFire => "shrine_resist_fire",
            Self::ResistCold => "shrine_resist_cold",
            Self::ResistPoison => "shrine_resist_poison",
            Self::Skill => "shrine_skill",
            Self::ManaRegen => "shrine_mana_regen",
            Self::Stamina => "shrine_stamina",
            Self::Experience => "shrine_experience",
        }
    }

    /// Corresponding classic `states.txt` `*ID`.
    #[inline]
    pub const fn state_id(self) -> u32 {
        match self {
            Self::Armor => 128,
            Self::Combat => 129,
            Self::ResistLightning => 130,
            Self::ResistFire => 131,
            Self::ResistCold => 132,
            Self::ResistPoison => 133,
            Self::Skill => 134,
            Self::ManaRegen => 135,
            Self::Stamina => 136,
            Self::Experience => 137,
        }
    }

    /// Resolves a shrine kind from its classic `states.txt` ID (`128..=137`).
    pub const fn from_state_id(id: u32) -> Option<Self> {
        match id {
            128 => Some(Self::Armor),
            129 => Some(Self::Combat),
            130 => Some(Self::ResistLightning),
            131 => Some(Self::ResistFire),
            132 => Some(Self::ResistCold),
            133 => Some(Self::ResistPoison),
            134 => Some(Self::Skill),
            135 => Some(Self::ManaRegen),
            136 => Some(Self::Stamina),
            137 => Some(Self::Experience),
            _ => None,
        }
    }

    /// Resolves a shrine kind from its `states.txt` `state` name (case-insensitive).
    pub fn from_state_name(name: &str) -> Option<Self> {
        let lower = name.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|kind| kind.state_name() == lower)
    }
}

/// Classic Diablo II portal kinds (`objects.txt` rows 59 and 60).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LegacyPortalKind {
    /// Blue Town Portal (`objects.txt` ID 59, token `TP`).
    TownPortal,
    /// Crimson Permanent / Red Portal (`objects.txt` ID 60, token `PP`).
    RedPortal,
}

impl LegacyPortalKind {
    /// Lowercase 2-character classic object token (`"tp"` or `"pp"`).
    #[inline]
    pub const fn token(self) -> &'static str {
        match self {
            Self::TownPortal => "tp",
            Self::RedPortal => "pp",
        }
    }

    /// Classic `objects.txt` row ID (`59` for Town Portal, `60` for Red Portal).
    #[inline]
    pub const fn object_id(self) -> u32 {
        match self {
            Self::TownPortal => 59,
            Self::RedPortal => 60,
        }
    }

    /// Portal radial light radius in subtiles (`Lit2 = 19` diameter in `objects.txt` -> `9.5` radius).
    #[inline]
    pub const fn light_radius(self) -> f32 {
        9.5
    }

    /// Normalized RGB portal light tint from `objects.txt` (`Red`/`Green`/`Blue`).
    #[inline]
    pub const fn light_rgb(self) -> [f32; 3] {
        match self {
            Self::TownPortal => [120.0 / 255.0, 120.0 / 255.0, 1.0],
            Self::RedPortal => [1.0, 120.0 / 255.0, 120.0 / 255.0],
        }
    }

    /// CASC path to the portal `.cof` definition for `phase`.
    pub fn cof_path(self, phase: LegacyPortalPhase) -> String {
        let tok = self.token();
        let mode = phase.mode_code();
        format!("data/global/objects/{tok}/cof/{tok}{mode}hth.cof")
    }

    /// CASC path to the portal's base vortex layer (`TR` component) for `phase`.
    pub fn body_dcc_path(self, phase: LegacyPortalPhase) -> String {
        let tok = self.token();
        let mode = phase.mode_code();
        format!("data/global/objects/{tok}/tr/{tok}trlit{mode}hth.dcc")
    }

    /// CASC path to the portal's glowing overlay layer (`HD` component) for `phase`.
    pub fn glow_dcc_path(self, phase: LegacyPortalPhase) -> String {
        let tok = self.token();
        let mode = phase.mode_code();
        format!("data/global/objects/{tok}/hd/{tok}hdlit{mode}hth.dcc")
    }
}

/// Classic Diablo II portal lifecycle phase (`objects.txt` modes 1, 2, and 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LegacyPortalPhase {
    /// Opening swirl (`op` mode, one-shot).
    Opening,
    /// Open active vortex (`on` mode, looping).
    Open,
    /// Closing collapse (`s1` mode, one-shot).
    Closing,
}

impl LegacyPortalPhase {
    /// 2-character classic animation mode code (`"op"`, `"on"`, `"s1"`).
    #[inline]
    pub const fn mode_code(self) -> &'static str {
        match self {
            Self::Opening => "op",
            Self::Open => "on",
            Self::Closing => "s1",
        }
    }

    /// Returns `true` when this portal phase loops continuously (`Open`).
    #[inline]
    pub const fn is_looping(self) -> bool {
        matches!(self, Self::Open)
    }
}

/// Decoded classic overlay sprite cached inside [`LegacyAssetCache`].
#[derive(Clone, Debug)]
pub enum OverlaySprite {
    Dcc(Arc<Dcc>),
    Dc6(Arc<Dc6>),
}

impl OverlaySprite {
    /// Number of facing directions encoded in this sprite.
    #[inline]
    pub fn direction_count(&self) -> usize {
        match self {
            Self::Dcc(dcc) => dcc.direction_count(),
            Self::Dc6(dc6) => dc6.directions as usize,
        }
    }

    /// Number of animation frames per direction encoded in this sprite.
    #[inline]
    pub fn frames_per_direction(&self) -> usize {
        match self {
            Self::Dcc(dcc) => dcc.frames_per_direction as usize,
            Self::Dc6(dc6) => dc6.frames_per_direction as usize,
        }
    }

    /// Wraps this cached sprite into a [`LegacyActorSprite`] ready for software compositing.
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

/// Ready-to-composite classic 2D overlay draw call produced by [`LegacyOverlayResolver`].
#[derive(Clone, Debug)]
pub struct OverlayDrawCall {
    /// `true` = back layer drawn behind the actor (`PreDraw = 1`);
    /// `false` = front layer drawn in front of the actor (`PreDraw = 0`).
    pub pre_draw: bool,
    /// Decoded sprite reference (`.dcc` or `.dc6`) with direction, frame, and blend mode populated.
    pub sprite: LegacyActorSprite,
    /// Classic screen-space pixel offset `[x, y]` relative to the anchor (`Xoffset`, `Yoffset`).
    pub offset: [i32; 2],
    /// Classic `pal.pl2` blend mode resolved from `overlay.txt` `Trans` (or portal COF layer).
    pub blend: LegacyBlendMode,
    /// Radial light radius in subtiles (`0.0` when the overlay emits no light).
    pub light_radius: f32,
    /// Normalized RGB light tint `[0.0..=1.0; 3]`.
    pub light_rgb: [f32; 3],
    /// Resolved animation frame index within the sprite's direction.
    pub frame_index: usize,
}

/// Table-driven classic 2D overlay, state, skill, shrine, and portal resolver.
///
/// Shares decoded `.dcc` / `.dc6` / `.cof` resources through [`LegacyAssetCache`] so
/// repeated queries hit immutable `Arc` allocations with zero re-decoding.
pub struct LegacyOverlayResolver {
    overlays: LegacyOverlayTable,
    states: LegacyStateTable,
    skills: LegacySkillOverlayMap,
    cache: Arc<LegacyAssetCache>,
}

impl LegacyOverlayResolver {
    /// Creates a resolver from pre-parsed tables with a fresh shared [`LegacyAssetCache`].
    pub fn new(
        overlays: LegacyOverlayTable,
        states: LegacyStateTable,
        skills: LegacySkillOverlayMap,
    ) -> Self {
        Self {
            overlays,
            states,
            skills,
            cache: Arc::new(LegacyAssetCache::new()),
        }
    }

    /// Creates a resolver from pre-parsed tables reusing an existing shared [`LegacyAssetCache`].
    pub fn with_cache(
        overlays: LegacyOverlayTable,
        states: LegacyStateTable,
        skills: LegacySkillOverlayMap,
        cache: Arc<LegacyAssetCache>,
    ) -> Self {
        Self {
            overlays,
            states,
            skills,
            cache,
        }
    }

    /// Loads `overlay.txt`, `states.txt`, and `skills.txt` from `gamefiles` with a fresh cache.
    pub fn from_game_files(gamefiles: &GameFiles) -> Result<Self> {
        Self::from_game_files_with_cache(gamefiles, Arc::new(LegacyAssetCache::new()))
    }

    /// Loads `overlay.txt`, `states.txt`, and `skills.txt` from `gamefiles` reusing `cache`.
    pub fn from_game_files_with_cache(
        gamefiles: &GameFiles,
        cache: Arc<LegacyAssetCache>,
    ) -> Result<Self> {
        let overlays = LegacyOverlayTable::from_game_files(gamefiles)?;
        let states = LegacyStateTable::from_game_files(gamefiles)?;
        let skills = LegacySkillOverlayMap::from_game_files(gamefiles)?;
        Ok(Self {
            overlays,
            states,
            skills,
            cache,
        })
    }

    /// Parsed `overlay.txt` table.
    #[inline]
    pub fn overlays(&self) -> &LegacyOverlayTable {
        &self.overlays
    }

    /// Parsed `states.txt` table.
    #[inline]
    pub fn states(&self) -> &LegacyStateTable {
        &self.states
    }

    /// Parsed `skills.txt` overlay bindings table.
    #[inline]
    pub fn skills(&self) -> &LegacySkillOverlayMap {
        &self.skills
    }

    /// Shared immutable asset cache backing decoded `.dcc` / `.dc6` / `.cof` sprites.
    #[inline]
    pub fn cache(&self) -> &Arc<LegacyAssetCache> {
        &self.cache
    }

    /// Looks up a previously cached sprite for `def` without touching `GameFiles`.
    pub fn load_overlay_sprite_cached(&self, def: &LegacyOverlayDef) -> Option<OverlaySprite> {
        for path in def.sprite_candidates() {
            if path.ends_with(".dcc") {
                if let Some(dcc) = self.cache.get_dcc(&path) {
                    return Some(OverlaySprite::Dcc(dcc));
                }
            } else if path.ends_with(".dc6") {
                if let Some(dc6) = self.cache.get_dc6(&path) {
                    return Some(OverlaySprite::Dc6(dc6));
                }
            }
        }
        None
    }

    /// Loads and caches the `.dcc` or `.dc6` sprite for `def` via `gamefiles`, trying
    /// `data/global/overlays/{filename}.dcc` then `.dc6` case-insensitively.
    pub fn load_overlay_sprite(
        &self,
        gamefiles: &GameFiles,
        def: &LegacyOverlayDef,
    ) -> Result<Option<OverlaySprite>> {
        if !def.is_drawable() {
            return Ok(None);
        }
        for path in def.sprite_candidates() {
            let is_dcc = path.ends_with(".dcc");
            if is_dcc {
                if let Some(dcc) = self.cache.get_dcc(&path) {
                    return Ok(Some(OverlaySprite::Dcc(dcc)));
                }
            } else if let Some(dc6) = self.cache.get_dc6(&path) {
                return Ok(Some(OverlaySprite::Dc6(dc6)));
            }
            if self.cache.is_known_missing(&path) {
                continue;
            }
            if !gamefiles.contains(&path) {
                self.cache.mark_missing(&path);
                continue;
            }
            if is_dcc {
                let dcc = self.cache.load_dcc(gamefiles, &path)?;
                return Ok(Some(OverlaySprite::Dcc(dcc)));
            } else {
                let dc6 = self.cache.load_dc6(gamefiles, &path)?;
                return Ok(Some(OverlaySprite::Dc6(dc6)));
            }
        }
        Ok(None)
    }

    /// Builds an [`OverlayDrawCall`] from a parsed [`LegacyOverlayDef`] and an already-loaded [`OverlaySprite`].
    pub fn build_draw_call(
        &self,
        def: &LegacyOverlayDef,
        sprite: &OverlaySprite,
        elapsed_secs: f32,
        direction_64: u8,
        looping: bool,
    ) -> OverlayDrawCall {
        let sprite_dirs = sprite.direction_count();
        let effective_dirs = if def.num_directions <= 1 || sprite_dirs <= 1 {
            1
        } else {
            usize::from(def.num_directions).min(sprite_dirs)
        };
        let direction = if effective_dirs <= 1 {
            0
        } else {
            classic_dir_to_dcc(direction_64, effective_dirs).min(sprite_dirs.saturating_sub(1))
        };
        let frame_count = sprite.frames_per_direction();
        let frame_index = def.frame_index_at(elapsed_secs, frame_count, looping);
        let blend = def.blend_mode;
        let actor_sprite = sprite.to_actor_sprite(direction, frame_index, blend);

        OverlayDrawCall {
            pre_draw: def.pre_draw,
            sprite: actor_sprite,
            offset: def.offset(),
            blend,
            light_radius: def.light_radius(),
            light_rgb: def.light_rgb(),
            frame_index,
        }
    }

    /// Resolves a single named overlay (applying `1ofN` selection with `seed`) into an [`OverlayDrawCall`].
    ///
    /// Returns `Ok(None)` when the overlay name is unknown, non-drawable (`null` / `NoDraw`),
    /// currently in a `LoopWaitTime` pause, or has no `.dcc`/`.dc6` asset in `gamefiles`.
    pub fn resolve_overlay(
        &self,
        gamefiles: &GameFiles,
        overlay_name: &str,
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
        looping: bool,
    ) -> Result<Option<OverlayDrawCall>> {
        let Some(def) = self.overlays.resolve_one_of_n(overlay_name, seed) else {
            return Ok(None);
        };
        self.resolve_overlay_def(gamefiles, def, elapsed_secs, direction_64, looping)
    }

    /// Resolves a single overlay by numeric `*ID` into an [`OverlayDrawCall`].
    pub fn resolve_overlay_by_id(
        &self,
        gamefiles: &GameFiles,
        overlay_id: u32,
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
        looping: bool,
    ) -> Result<Option<OverlayDrawCall>> {
        let Some(base) = self.overlays.by_id(overlay_id) else {
            return Ok(None);
        };
        let def = if base.one_of_n > 1 {
            self.overlays
                .resolve_one_of_n(&base.name, seed)
                .unwrap_or(base)
        } else {
            base
        };
        self.resolve_overlay_def(gamefiles, def, elapsed_secs, direction_64, looping)
    }

    /// Resolves an already-selected [`LegacyOverlayDef`] into an [`OverlayDrawCall`].
    pub fn resolve_overlay_def(
        &self,
        gamefiles: &GameFiles,
        def: &LegacyOverlayDef,
        elapsed_secs: f32,
        direction_64: u8,
        looping: bool,
    ) -> Result<Option<OverlayDrawCall>> {
        let Some(sprite) = self.load_overlay_sprite(gamefiles, def)? else {
            return Ok(None);
        };
        let frame_count = sprite.frames_per_direction();
        if frame_count == 0 {
            return Ok(None);
        }
        if looping && def.is_in_loop_wait(elapsed_secs, frame_count) {
            return Ok(None);
        }
        Ok(Some(self.build_draw_call(
            def,
            &sprite,
            elapsed_secs,
            direction_64,
            looping,
        )))
    }

    /// Resolves sustained overlays (`overlay1..=overlay4`) for a state ID from `states.txt`,
    /// ordered back (`pre_draw == true`) before front (`pre_draw == false`).
    pub fn resolve_state_overlays(
        &self,
        gamefiles: &GameFiles,
        state_id: u32,
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
    ) -> Result<Vec<OverlayDrawCall>> {
        let Some(state) = self.states.by_id(state_id) else {
            return Ok(Vec::new());
        };
        self.resolve_state_entry_overlays(gamefiles, state, elapsed_secs, direction_64, seed)
    }

    /// Resolves sustained overlays (`overlay1..=overlay4`) for a case-insensitive state name.
    pub fn resolve_state_by_name(
        &self,
        gamefiles: &GameFiles,
        state_name: &str,
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
    ) -> Result<Vec<OverlayDrawCall>> {
        let Some(state) = self.states.by_name(state_name) else {
            return Ok(Vec::new());
        };
        self.resolve_state_entry_overlays(gamefiles, state, elapsed_secs, direction_64, seed)
    }

    /// Resolves a state's one-shot `castoverlay` (for example `enchant` -> `FireEnchant`,
    /// `battleorders` -> `BattleOrdersStart`, `bonearmor` -> `bonearmor_cast`,
    /// `amplifydamage` -> `curse_hit`).
    pub fn resolve_state_cast_overlay(
        &self,
        gamefiles: &GameFiles,
        state_name: &str,
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
    ) -> Result<Option<OverlayDrawCall>> {
        let Some(state) = self.states.by_name(state_name) else {
            return Ok(None);
        };
        let Some(cast_name) = state.cast_overlay.as_deref() else {
            return Ok(None);
        };
        self.resolve_overlay(gamefiles, cast_name, elapsed_secs, direction_64, seed, false)
    }

    /// Resolves a state's one-shot removal overlay (`removerlay`).
    pub fn resolve_state_rem_overlay(
        &self,
        gamefiles: &GameFiles,
        state_name: &str,
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
    ) -> Result<Option<OverlayDrawCall>> {
        let Some(state) = self.states.by_name(state_name) else {
            return Ok(None);
        };
        let Some(rem_name) = state.rem_overlay.as_deref() else {
            return Ok(None);
        };
        self.resolve_overlay(gamefiles, rem_name, elapsed_secs, direction_64, seed, false)
    }

    /// Resolves all active states on a unit simultaneously, applying classic Diablo II aura rotation
    /// across active `aura == true` states using [`DEFAULT_AURA_ROTATION_SECS`].
    pub fn resolve_active_states(
        &self,
        gamefiles: &GameFiles,
        active_state_ids: &[u32],
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
    ) -> Result<Vec<OverlayDrawCall>> {
        self.resolve_active_states_with_aura_period(
            gamefiles,
            active_state_ids,
            elapsed_secs,
            direction_64,
            seed,
            DEFAULT_AURA_ROTATION_SECS,
        )
    }

    /// Like [`Self::resolve_active_states`] with an explicit aura rotation period in seconds.
    pub fn resolve_active_states_with_aura_period(
        &self,
        gamefiles: &GameFiles,
        active_state_ids: &[u32],
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
        aura_period_secs: f32,
    ) -> Result<Vec<OverlayDrawCall>> {
        let mut rotating_auras: Vec<&LegacyStateOverlayMap> = Vec::new();
        let mut always_on: Vec<&LegacyStateOverlayMap> = Vec::new();

        for &state_id in active_state_ids {
            let Some(st) = self.states.by_id(state_id) else {
                continue;
            };
            if st.aura && !st.no_overlays && !st.active_overlay_names().is_empty() {
                rotating_auras.push(st);
            } else {
                always_on.push(st);
            }
        }

        let mut calls = Vec::new();
        if !rotating_auras.is_empty() {
            let slot = if rotating_auras.len() == 1 || aura_period_secs <= 0.0 || !elapsed_secs.is_finite() {
                0
            } else {
                ((elapsed_secs.max(0.0) / aura_period_secs).floor() as usize) % rotating_auras.len()
            };
            let chosen = rotating_auras[slot];
            for ov_name in chosen.active_overlay_names() {
                if let Some(call) =
                    self.resolve_overlay(gamefiles, ov_name, elapsed_secs, direction_64, seed, true)?
                {
                    calls.push(call);
                }
            }
        }

        for st in always_on {
            for ov_name in st.active_overlay_names() {
                if let Some(call) =
                    self.resolve_overlay(gamefiles, ov_name, elapsed_secs, direction_64, seed, true)?
                {
                    calls.push(call);
                }
            }
        }

        sort_pre_draw_first(&mut calls);
        Ok(calls)
    }

    /// Resolves sustained caster overlays (`aurastate` + `passivestate`) for a skill by name.
    pub fn resolve_skill_caster_overlays(
        &self,
        gamefiles: &GameFiles,
        skill_name: &str,
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
    ) -> Result<Vec<OverlayDrawCall>> {
        let names = self.skills.caster_overlay_names(skill_name, &self.states);
        self.resolve_overlay_name_list(gamefiles, &names, elapsed_secs, direction_64, seed, true)
    }

    /// Resolves sustained caster overlays (`aurastate` + `passivestate`) for a skill by ID.
    pub fn resolve_skill_caster_overlays_by_id(
        &self,
        gamefiles: &GameFiles,
        skill_id: u32,
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
    ) -> Result<Vec<OverlayDrawCall>> {
        let Some(binding) = self.skills.by_id(skill_id) else {
            return Ok(Vec::new());
        };
        self.resolve_skill_caster_overlays(
            gamefiles,
            &binding.skill,
            elapsed_secs,
            direction_64,
            seed,
        )
    }

    /// Resolves sustained target overlays (`auratargetstate`) for a skill by name
    /// (for example curses like `"Amplify Damage"`, `"Decrepify"`, `"Lower Resist"`, `"Life Tap"`).
    pub fn resolve_skill_target_overlays(
        &self,
        gamefiles: &GameFiles,
        skill_name: &str,
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
    ) -> Result<Vec<OverlayDrawCall>> {
        let names = self.skills.target_overlay_names(skill_name, &self.states);
        self.resolve_overlay_name_list(gamefiles, &names, elapsed_secs, direction_64, seed, true)
    }

    /// Resolves sustained target overlays (`auratargetstate`) for a skill by ID.
    pub fn resolve_skill_target_overlays_by_id(
        &self,
        gamefiles: &GameFiles,
        skill_id: u32,
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
    ) -> Result<Vec<OverlayDrawCall>> {
        let Some(binding) = self.skills.by_id(skill_id) else {
            return Ok(Vec::new());
        };
        self.resolve_skill_target_overlays(
            gamefiles,
            &binding.skill,
            elapsed_secs,
            direction_64,
            seed,
        )
    }

    /// Resolves one-shot cast / trigger overlays (`castoverlay`, `srvoverlay`, and state `castoverlay`)
    /// for a skill by name (for example `"Enchant"`, `"Teleport"`, `"Battle Orders"`).
    pub fn resolve_skill_cast_overlays(
        &self,
        gamefiles: &GameFiles,
        skill_name: &str,
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
    ) -> Result<Vec<OverlayDrawCall>> {
        let names = self.skills.cast_overlay_names(skill_name, &self.states);
        self.resolve_overlay_name_list(gamefiles, &names, elapsed_secs, direction_64, seed, false)
    }

    /// Resolves one-shot cast / trigger overlays for a skill by ID.
    pub fn resolve_skill_cast_overlays_by_id(
        &self,
        gamefiles: &GameFiles,
        skill_id: u32,
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
    ) -> Result<Vec<OverlayDrawCall>> {
        let Some(binding) = self.skills.by_id(skill_id) else {
            return Ok(Vec::new());
        };
        self.resolve_skill_cast_overlays(
            gamefiles,
            &binding.skill,
            elapsed_secs,
            direction_64,
            seed,
        )
    }

    /// Resolves overhead flying-head icon and shimmer sparkle overlays for a classic Shrine buff.
    pub fn resolve_shrine(
        &self,
        gamefiles: &GameFiles,
        shrine: LegacyShrineKind,
        elapsed_secs: f32,
        seed: u64,
    ) -> Result<Vec<OverlayDrawCall>> {
        self.resolve_state_by_name(gamefiles, shrine.state_name(), elapsed_secs, 0, seed)
    }

    /// Resolves classic Town Portal (`TP`) or Red Portal (`PP`) sprite layers (`tr` base vortex
    /// and `hd` glowing overlay) for `phase` (`Opening`, `Open`, `Closing`), reading blend modes
    /// and playback speed from the portal `.cof` when present.
    pub fn resolve_portal(
        &self,
        gamefiles: &GameFiles,
        kind: LegacyPortalKind,
        phase: LegacyPortalPhase,
        elapsed_secs: f32,
    ) -> Result<Vec<OverlayDrawCall>> {
        let cof_path = kind.cof_path(phase);
        let cof = if !self.cache.is_known_missing(&cof_path) && gamefiles.contains(&cof_path) {
            Some(self.cache.load_cof(gamefiles, &cof_path)?)
        } else {
            self.cache.mark_missing(&cof_path);
            None
        };

        let fps = cof.as_ref().map_or(DEFAULT_PORTAL_FPS, |c| c.fps());
        let tr_blend = cof
            .as_ref()
            .and_then(|c| c.layer(Component::Tr))
            .map_or(LegacyBlendMode::Opaque, |l| {
                LegacyBlendMode::from_cof_effect(l.draw_effect())
            });
        let hd_blend = cof
            .as_ref()
            .and_then(|c| c.layer(Component::Hd))
            .map_or(LegacyBlendMode::Additive, |l| {
                LegacyBlendMode::from_cof_effect(l.draw_effect())
            });

        let looping = phase.is_looping();
        let light_radius = kind.light_radius();
        let light_rgb = kind.light_rgb();

        let layers = [
            (kind.body_dcc_path(phase), tr_blend),
            (kind.glow_dcc_path(phase), hd_blend),
        ];

        let mut calls = Vec::with_capacity(2);
        for (path, blend) in layers {
            let dcc = if let Some(cached) = self.cache.get_dcc(&path) {
                cached
            } else if self.cache.is_known_missing(&path) || !gamefiles.contains(&path) {
                self.cache.mark_missing(&path);
                continue;
            } else {
                self.cache.load_dcc(gamefiles, &path)?
            };
            let frame_count = dcc.frames_per_direction as usize;
            if frame_count == 0 {
                continue;
            }
            let frame_index = if !elapsed_secs.is_finite() || elapsed_secs <= 0.0 {
                0
            } else if looping {
                ((elapsed_secs * fps).floor() as usize) % frame_count
            } else {
                ((elapsed_secs * fps).floor() as usize).min(frame_count - 1)
            };
            calls.push(OverlayDrawCall {
                pre_draw: false,
                sprite: LegacyActorSprite::Dcc {
                    sprite: dcc,
                    direction: 0,
                    frame: frame_index,
                    palshift: None,
                    blend,
                },
                offset: [0, 0],
                blend,
                light_radius,
                light_rgb,
                frame_index,
            });
        }
        Ok(calls)
    }

    fn resolve_state_entry_overlays(
        &self,
        gamefiles: &GameFiles,
        state: &LegacyStateOverlayMap,
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
    ) -> Result<Vec<OverlayDrawCall>> {
        let names = state.active_overlay_names();
        self.resolve_overlay_name_list(gamefiles, &names, elapsed_secs, direction_64, seed, true)
    }

    fn resolve_overlay_name_list(
        &self,
        gamefiles: &GameFiles,
        names: &[&str],
        elapsed_secs: f32,
        direction_64: u8,
        seed: u64,
        looping: bool,
    ) -> Result<Vec<OverlayDrawCall>> {
        let mut calls = Vec::with_capacity(names.len());
        for &ov_name in names {
            if let Some(call) =
                self.resolve_overlay(gamefiles, ov_name, elapsed_secs, direction_64, seed, looping)?
            {
                calls.push(call);
            }
        }
        sort_pre_draw_first(&mut calls);
        Ok(calls)
    }
}

fn sort_pre_draw_first(calls: &mut [OverlayDrawCall]) {
    // Stable sort placing back-layer (`pre_draw == true`) draw calls ahead of front-layer calls.
    calls.sort_by_key(|c| !c.pre_draw);
}

fn collect_state_overlay_names<'a, const N: usize>(
    states: &'a LegacyStateTable,
    state_names: [Option<&'a str>; N],
) -> Vec<&'a str> {
    let mut out = Vec::new();
    for state_name in state_names.into_iter().flatten() {
        if let Some(st) = states.by_name(state_name) {
            for ov in st.active_overlay_names() {
                push_unique_ci(&mut out, ov);
            }
        }
    }
    out
}

fn push_unique_ci<'a>(out: &mut Vec<&'a str>, value: &'a str) {
    if !out
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(value))
    {
        out.push(value);
    }
}

fn split_tsv_header(header_line: &str) -> Vec<&str> {
    let stripped = header_line.strip_prefix('\u{feff}').unwrap_or(header_line);
    stripped.split('\t').map(str::trim).collect()
}

fn find_col(headers: &[&str], name: &str) -> Option<usize> {
    headers.iter().position(|&h| h.eq_ignore_ascii_case(name))
}

#[inline]
fn cell<'a>(cols: &[&'a str], idx: usize) -> &'a str {
    cols.get(idx).copied().unwrap_or("").trim()
}

fn opt_col_string(cols: &[&str], col: Option<usize>) -> Option<String> {
    let raw = cell(cols, col?);
    if raw.is_empty() {
        None
    } else {
        Some(raw.to_owned())
    }
}

fn parse_bool(raw: &str) -> bool {
    if raw.is_empty() {
        return false;
    }
    if let Ok(n) = raw.parse::<i32>() {
        n != 0
    } else {
        raw.eq_ignore_ascii_case("true")
    }
}

fn opt_col_bool(cols: &[&str], col: Option<usize>) -> bool {
    col.is_some_and(|c| parse_bool(cell(cols, c)))
}

fn opt_col_u8(cols: &[&str], col: Option<usize>, default: u8) -> u8 {
    let Some(c) = col else {
        return default;
    };
    let raw = cell(cols, c);
    if raw.is_empty() {
        default
    } else {
        raw.parse::<i32>()
            .map(|v| v.clamp(0, 255) as u8)
            .unwrap_or(default)
    }
}

fn opt_col_u32(cols: &[&str], col: Option<usize>, default: u32) -> u32 {
    let Some(c) = col else {
        return default;
    };
    let raw = cell(cols, c);
    if raw.is_empty() {
        default
    } else {
        raw.parse::<u32>().unwrap_or(default)
    }
}

fn opt_col_i32(cols: &[&str], col: Option<usize>, default: i32) -> i32 {
    let Some(c) = col else {
        return default;
    };
    let raw = cell(cols, c);
    if raw.is_empty() {
        default
    } else {
        raw.parse::<i32>().unwrap_or(default)
    }
}
