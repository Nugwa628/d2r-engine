//! Classic Diablo II 2D isometric software compositor.
//!
//! Renders an authentic indexed-color + RGBA classic frame at `640x480` or `800x600`
//! directly from decoded DT1 tiles, COF+DCC composite actors, DC6/DCC sprites/missiles,
//! and `pal.pl2` 32-level lightmaps & blend tables.

use crate::blit::{
    compute_present_rect, compute_present_uv, GpuLegacyLight, LegacyAspectMode,
    LegacyGpuLighting, LegacyIndexedFrame,
};
use crate::cof::{CofDrawEffect, CompositeActor, LayerPalShift};
use crate::dc6::{Dc6, Dc6Frame};
use crate::dcc::{Dcc, DccFrame};
use crate::dt1::{
    dt1_anim_frame_index, Ds1Room, Dt1Library, Dt1Tile, Dt1TileKey, Dt1TileRef, DT1_ANIM_FPS,
};
use crate::palette::{gamma_contrast_lut, Pl2, PL2_LIGHT_LEVELS};
pub use d2r_options::display::LegacyVideoOptions;
use d2r_options::display::{LEGACY_CONTRAST_DEFAULT, LEGACY_GAMMA_DEFAULT};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

/// Classic Diablo II internal framebuffer resolution (`display.legacy_resolution`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyResolution {
    Res640x480,
    Res800x600,
}

impl LegacyResolution {
    /// Parses `d2r_options::display::ids::LEGACY_RESOLUTION` values (`"640x480"`, `"800x600"`).
    pub fn from_option_str(word: &str) -> Self {
        match word {
            "640x480" => Self::Res640x480,
            _ => Self::Res800x600,
        }
    }

    /// Returns `(width, height)` in pixels.
    #[inline]
    pub const fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Res640x480 => (640, 480),
            Self::Res800x600 => (800, 600),
        }
    }

    /// Returns the effective classic framebuffer size for `dst_size` and `aspect`.
    pub fn effective_size(self, dst_size: (u32, u32), aspect: LegacyAspectMode) -> (u32, u32) {
        let (base_w, base_h) = self.dimensions();
        let (dst_w, dst_h) = dst_size;
        if aspect == LegacyAspectMode::Pillarbox4x3 || dst_w == 0 || dst_h == 0 {
            return (base_w, base_h);
        }
        let max_w = (base_h * 16) / 9;
        let dw = u64::from(dst_w);
        let dh = u64::from(dst_h);
        let width = if dw * 9 >= dh * 16 {
            max_w
        } else if dw * 3 <= dh * 4 {
            base_w
        } else {
            ((u64::from(base_h) * dw) / dh) as u32
        };
        (width.clamp(base_w, max_w), base_h)
    }
}

/// Classic 2D radial lighting quality (`display.legacy_lighting_quality`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyLightingQuality {
    Low,
    Medium,
    High,
}

impl LegacyLightingQuality {
    /// Parses `d2r_options::display::ids::LEGACY_LIGHTING_QUALITY` values (`"low"`, `"medium"`, `"high"`).
    pub fn from_option_str(word: &str) -> Self {
        match word {
            "low" => Self::Low,
            "medium" => Self::Medium,
            _ => Self::High,
        }
    }
}

/// Classic `pal.pl2` indexed blending mode for sprites, overlays, shadows, and missiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyBlendMode {
    Opaque,
    Alpha25,
    Alpha50,
    Alpha75,
    Additive,
    Multiplicative,
    MaxComponent,
    Darken,
}

impl LegacyBlendMode {
    /// Converts a COF layer draw effect into a renderer blend mode.
    pub fn from_cof_effect(effect: CofDrawEffect) -> Self {
        match effect {
            CofDrawEffect::Opaque => Self::Opaque,
            CofDrawEffect::Alpha75 | CofDrawEffect::BrightAlpha => Self::Alpha75,
            CofDrawEffect::Alpha50 => Self::Alpha50,
            CofDrawEffect::Alpha25 => Self::Alpha25,
            CofDrawEffect::Additive | CofDrawEffect::Luminance => Self::Additive,
            CofDrawEffect::Darken => Self::Darken,
        }
    }
}

/// Classic Diablo II isometric projection from world subtile coordinates `(tx, ty)`
/// to screen-space pixel offsets (`160x80` diamond per 5×5 tile, `32x16` per subtile).
#[inline]
pub fn iso_project(subtile_x: f32, subtile_y: f32) -> (f32, f32) {
    ((subtile_x - subtile_y) * 16.0, (subtile_x + subtile_y) * 8.0)
}

/// Vector variant of [`iso_project`] operating on [`glam::Vec2`].
#[inline]
pub fn iso_project_vec2(subtile: glam::Vec2) -> glam::Vec2 {
    let (x, y) = iso_project(subtile.x, subtile.y);
    glam::Vec2::new(x, y)
}

/// Inverse classic Diablo II isometric projection from pixel offsets back to subtiles.
#[inline]
pub fn iso_unproject(iso_x: f32, iso_y: f32) -> (f32, f32) {
    (iso_x / 32.0 + iso_y / 16.0, iso_y / 16.0 - iso_x / 32.0)
}

/// Vector variant of [`iso_unproject`] operating on [`glam::Vec2`].
#[inline]
pub fn iso_unproject_vec2(iso: glam::Vec2) -> glam::Vec2 {
    let (x, y) = iso_unproject(iso.x, iso.y);
    glam::Vec2::new(x, y)
}

/// A placed DT1 tile belonging to a map layer (floor, shadow, lower wall, upper wall, or roof).
#[derive(Clone, Debug)]
pub struct PlacedDt1Tile {
    /// Map tile grid coordinates (each map tile spans 5×5 subtiles).
    pub tile_x: i32,
    pub tile_y: i32,
    pub tile: Dt1Tile,
}

/// Borrowed classic sprite frame unifying `.dcc` and `.dc6` draw metrics and pixel buffers.
#[derive(Clone, Copy, Debug)]
pub enum LegacySpriteFrame<'a> {
    Dcc(&'a DccFrame),
    Dc6(&'a Dc6Frame),
}

impl<'a> From<&'a DccFrame> for LegacySpriteFrame<'a> {
    fn from(frame: &'a DccFrame) -> Self {
        Self::Dcc(frame)
    }
}

impl<'a> From<&'a Dc6Frame> for LegacySpriteFrame<'a> {
    fn from(frame: &'a Dc6Frame) -> Self {
        Self::Dc6(frame)
    }
}

impl<'a> LegacySpriteFrame<'a> {
    #[inline]
    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Dcc(f) => (f.width, f.height),
            Self::Dc6(f) => (f.width, f.height),
        }
    }

    #[inline]
    pub fn draw_origin(self) -> (i32, i32) {
        match self {
            Self::Dcc(f) => (f.offset_x, f.offset_y),
            Self::Dc6(f) => f.draw_origin(),
        }
    }

    #[inline]
    pub fn pixels(self) -> &'a [u8] {
        match self {
            Self::Dcc(f) => &f.pixels,
            Self::Dc6(f) => &f.pixels,
        }
    }

    pub fn bounds(self) -> Option<[i32; 4]> {
        let (w, h) = self.dimensions();
        if w == 0 || h == 0 {
            return None;
        }
        let (ox, oy) = self.draw_origin();
        Some([ox, oy, ox + w as i32, oy + h as i32])
    }
}

/// Sprite source attached to an actor in a [`LegacyScene`].
#[derive(Clone, Debug)]
pub enum LegacyActorSprite {
    Composite {
        actor: CompositeActor,
        direction: usize,
        frame: usize,
    },
    Dc6 {
        sprite: Arc<Dc6>,
        direction: usize,
        frame: usize,
        palshift: Option<LayerPalShift>,
        blend: LegacyBlendMode,
    },
    Dcc {
        sprite: Arc<Dcc>,
        direction: usize,
        frame: usize,
        palshift: Option<LayerPalShift>,
        blend: LegacyBlendMode,
    },
}

impl LegacyActorSprite {
    /// Returns the sprite's classic-pixel bounding box `[min_x, min_y, max_x, max_y]` relative
    /// to its ground anchor `(0, 0)`.
    pub fn sprite_bounds(&self) -> Option<[i32; 4]> {
        match self {
            Self::Composite {
                actor,
                direction,
                frame,
            } => actor.sprite_bounds(*direction, *frame),
            Self::Dc6 {
                sprite,
                direction,
                frame,
                ..
            } => sprite
                .frame(*direction, *frame)
                .and_then(|f| LegacySpriteFrame::Dc6(f).bounds()),
            Self::Dcc {
                sprite,
                direction,
                frame,
                ..
            } => sprite
                .frame(*direction, *frame)
                .and_then(|f| LegacySpriteFrame::Dcc(f).bounds()),
        }
    }
}

/// An entity (hero, monster, NPC, object, ground item) rendered in the Y-sorted world pass.
#[derive(Clone, Debug)]
pub struct LegacyActor {
    /// World position in subtiles (`tile * 5.0`).
    pub world_x: f32,
    pub world_y: f32,
    pub sprite: LegacyActorSprite,
    pub cast_shadow: bool,
    pub selected: bool,
    /// When `true`, draws beneath normal actors and walls at the same isometric depth.
    pub draw_under: bool,
    /// Optional 256-entry palette remap applied after `palshift` (e.g. `Pl2` tints or item colors).
    pub color_map: Option<[u8; 256]>,
}

impl LegacyActor {
    /// Creates an actor with default shadow, selection, draw-order, and colormap settings.
    pub fn new(world_x: f32, world_y: f32, sprite: LegacyActorSprite) -> Self {
        Self {
            world_x,
            world_y,
            sprite,
            cast_shadow: true,
            selected: false,
            draw_under: false,
            color_map: None,
        }
    }
}

/// A world-anchored spell, aura, curse, shrine, or state overlay sprite drawn cleanly
/// in either the back pass (`pre_draw = true`, before actors at the same depth)
/// or front pass (`pre_draw = false`, after actors at the same depth).
#[derive(Clone, Debug)]
pub struct LegacyOverlaySprite {
    /// When `true`, draws before actors at the same depth (e.g. ground auras, shrine back glow).
    /// When `false`, draws after actors at the same depth (e.g. front spell shells, curses, buffs).
    pub pre_draw: bool,
    /// World position in subtiles `[world_x, world_y]`.
    pub subtile: [f32; 2],
    /// Classic-pixel screen offset `[dx, dy]` applied after projecting `subtile`.
    pub pixel_offset: [i32; 2],
    /// Sprite source (Composite, DC6, or DCC).
    pub sprite: LegacyActorSprite,
    /// `pal.pl2` blend mode used to composite the overlay.
    pub blend: LegacyBlendMode,
}

/// Sprite source for a classic 2D missile or spell effect.
#[derive(Clone, Debug)]
pub enum LegacyMissileSprite {
    Dc6 {
        sprite: Arc<Dc6>,
        direction: usize,
        frame: usize,
    },
    Dcc {
        sprite: Arc<Dcc>,
        direction: usize,
        frame: usize,
    },
}

/// A missile or spell overlay rendered with `pal.pl2` blending in the Y-sorted pass.
#[derive(Clone, Debug)]
pub struct LegacyMissile {
    /// World position in subtiles.
    pub world_x: f32,
    pub world_y: f32,
    /// Vertical elevation above ground in classic pixels (positive = upward).
    pub z_px: i32,
    pub sprite: LegacyMissileSprite,
    pub blend: LegacyBlendMode,
    /// When `true`, skips ambient darkness attenuation so fiery/arcane spells glow cleanly.
    pub full_bright: bool,
}

/// A 2D radial light source (player light radius, campfire, torch, glowing missile).
#[derive(Clone, Copy, Debug)]
pub struct LegacyLight {
    /// World position in subtiles.
    pub world_x: f32,
    pub world_y: f32,
    /// Light falloff radius in subtiles.
    pub radius_subtiles: f32,
    /// Peak intensity (`0.0..=1.0`), mapped to `0..=31` `pal.pl2` light levels.
    pub intensity: f32,
    /// RGB warm/colored light tint applied in [`LegacyLightingQuality::High`].
    pub tint_rgb: [f32; 3],
}

impl LegacyLight {
    /// Creates a neutral white radial light source.
    pub fn neutral(world_x: f32, world_y: f32, radius_subtiles: f32, intensity: f32) -> Self {
        Self {
            world_x,
            world_y,
            radius_subtiles,
            intensity,
            tint_rgb: [1.0, 1.0, 1.0],
        }
    }

    /// Creates a colored radial light source with linear RGB tint `[r, g, b]`.
    pub fn colored(
        world_x: f32,
        world_y: f32,
        radius_subtiles: f32,
        intensity: f32,
        rgb: [f32; 3],
    ) -> Self {
        Self {
            world_x,
            world_y,
            radius_subtiles,
            intensity,
            tint_rgb: rgb,
        }
    }

    /// Creates a colored radial light source from 8-bit RGB channels `[r, g, b]` (`0..=255`).
    pub fn from_rgb8(
        world_x: f32,
        world_y: f32,
        radius_subtiles: f32,
        intensity: f32,
        rgb: [u8; 3],
    ) -> Self {
        Self {
            world_x,
            world_y,
            radius_subtiles,
            intensity,
            tint_rgb: [
                f32::from(rgb[0]) / 255.0,
                f32::from(rgb[1]) / 255.0,
                f32::from(rgb[2]) / 255.0,
            ],
        }
    }

    /// Returns the light's RGB color tint `[r, g, b]`.
    #[inline]
    pub fn rgb(&self) -> [f32; 3] {
        self.tint_rgb
    }
}

/// Returns the 4-connected cluster of roof tile coordinates `(tile_x, tile_y)` covering
/// `focus_subtile`, or an empty set if `focus_subtile` is not underneath a roof tile.
pub fn compute_covered_roof_cluster(
    roof_coords: &HashSet<(i32, i32)>,
    focus_subtile: (f32, f32),
) -> HashSet<(i32, i32)> {
    let start = (
        (focus_subtile.0 / 5.0).floor() as i32,
        (focus_subtile.1 / 5.0).floor() as i32,
    );
    if !roof_coords.contains(&start) {
        return HashSet::new();
    }
    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    visited.insert(start);
    queue.push_back(start);
    while let Some((tx, ty)) = queue.pop_front() {
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let next = (tx + dx, ty + dy);
            if roof_coords.contains(&next) && visited.insert(next) {
                queue.push_back(next);
            }
        }
    }
    visited
}

/// Complete classic 2D scene passed to [`LegacyRenderer::render`].
#[derive(Clone, Debug)]
pub struct LegacyScene {
    pub floors: Vec<PlacedDt1Tile>,
    pub shadows: Vec<PlacedDt1Tile>,
    pub lower_walls: Vec<PlacedDt1Tile>,
    pub upper_walls: Vec<PlacedDt1Tile>,
    pub roofs: Vec<PlacedDt1Tile>,
    pub actors: Vec<LegacyActor>,
    pub overlays: Vec<LegacyOverlaySprite>,
    pub missiles: Vec<LegacyMissile>,
    pub lights: Vec<LegacyLight>,
    /// Base ambient light level (`0..=31`, where `31` is full daylight).
    pub ambient_light: u8,
    /// Level ambient RGB tint multiplier applied in [`LegacyLightingQuality::Medium`] and [`LegacyLightingQuality::High`].
    pub ambient_tint: [f32; 3],
    /// Optional hero subtile position used for indoor roof cutaway.
    pub hero_pos: Option<(f32, f32)>,
    /// Optional hero subtile position `[x, y]` for indoor roof fade (takes precedence over `hero_pos`).
    pub hero_subtile: Option<[f32; 2]>,
    /// Cutaway radius in full tiles (retained for compatibility; connected roof clusters use flood fill).
    pub roof_cutaway_radius_tiles: i32,
    /// Optional explicit opacity (`0.0..=1.0`) for the connected roof cluster covering the hero.
    /// When `None`, fades smoothly over `anim_time_s` (or hides immediately when time does not advance).
    pub roof_fade_alpha: Option<f32>,
    /// Elapsed animation time in seconds used to advance animated DT1 water/lava/wall tiles and smooth roof fades.
    pub anim_time_s: f32,
    /// Playback speed in frames per second for animated DT1 tiles (default [`DT1_ANIM_FPS`]).
    pub dt1_anim_fps: f32,
    /// Animated DT1 frame sequences keyed by `(orientation, main_index, sub_index)`.
    /// Populated automatically by [`Self::add_ds1_room`] and [`Self::register_dt1_animations`].
    pub animated_sequences: HashMap<Dt1TileKey, Arc<[Dt1TileRef]>>,
}

impl Default for LegacyScene {
    fn default() -> Self {
        Self {
            floors: Vec::new(),
            shadows: Vec::new(),
            lower_walls: Vec::new(),
            upper_walls: Vec::new(),
            roofs: Vec::new(),
            actors: Vec::new(),
            overlays: Vec::new(),
            missiles: Vec::new(),
            lights: Vec::new(),
            ambient_light: 24,
            ambient_tint: [1.0, 1.0, 1.0],
            hero_pos: None,
            hero_subtile: None,
            roof_cutaway_radius_tiles: 3,
            roof_fade_alpha: None,
            anim_time_s: 0.0,
            dt1_anim_fps: DT1_ANIM_FPS,
            animated_sequences: HashMap::new(),
        }
    }
}

impl LegacyScene {
    /// Returns the active hero focus subtile (`hero_subtile` if set, otherwise `hero_pos`).
    #[inline]
    pub fn focus_subtile(&self) -> Option<(f32, f32)> {
        self.hero_subtile
            .map(|p| (p[0], p[1]))
            .or(self.hero_pos)
    }

    /// Registers all animated DT1 tile sequences indexed in `library` so matching placed tiles
    /// advance automatically with [`Self::anim_time_s`].
    pub fn register_dt1_animations(&mut self, library: &Dt1Library) {
        for (&key, seq) in library.animated_sequences() {
            self.animated_sequences.insert(key, Arc::clone(seq));
        }
    }

    /// Registers an explicit animated frame sequence for `key`.
    pub fn register_animated_sequence(&mut self, key: Dt1TileKey, frames: Arc<[Dt1TileRef]>) {
        if frames.len() >= 2 {
            self.animated_sequences.insert(key, frames);
        }
    }

    /// Populates floor, shadow, lower wall, upper wall, and roof tiles from a parsed
    /// classic `.ds1` room and its [`Dt1Library`], registering any animated DT1 sequences.
    pub fn add_ds1_room(
        &mut self,
        room: &Ds1Room,
        library: &Dt1Library,
        origin_tile_x: i32,
        origin_tile_y: i32,
        seed: u64,
    ) {
        self.add_ds1_room_with_kill_edge(room, library, origin_tile_x, origin_tile_y, seed, false);
    }

    /// Populates a parsed classic `.ds1` room, trimming the far east column and south row when `kill_edge` is set.
    pub fn add_ds1_room_with_kill_edge(
        &mut self,
        room: &Ds1Room,
        library: &Dt1Library,
        origin_tile_x: i32,
        origin_tile_y: i32,
        seed: u64,
        kill_edge: bool,
    ) {
        self.register_dt1_animations(library);
        let width = if kill_edge {
            room.width.saturating_sub(1)
        } else {
            room.width
        };
        let height = if kill_edge {
            room.height.saturating_sub(1)
        } else {
            room.height
        };
        for ty in 0..height {
            for tx in 0..width {
                let idx = ty * room.width + tx;
                let world_tx = origin_tile_x + tx as i32;
                let world_ty = origin_tile_y + ty as i32;

                for layer in &room.floor_layers {
                    let Some(&cell) = layer.get(idx) else {
                        continue;
                    };
                    if !cell.visible
                        || is_hidden_ds1_tile(0, cell.main_index, cell.sub_index, cell.raw)
                    {
                        continue;
                    }
                    if let Some(tile) =
                        library.select(0, cell.main_index, cell.sub_index, seed, world_tx, world_ty)
                    {
                        self.floors.push(PlacedDt1Tile {
                            tile_x: world_tx,
                            tile_y: world_ty,
                            tile: tile.clone(),
                        });
                    }
                }

                if let Some(&shadow_cell) = room.shadow_layer.get(idx) {
                    if shadow_cell.visible
                        && !is_hidden_ds1_tile(
                            13,
                            shadow_cell.main_index,
                            shadow_cell.sub_index,
                            shadow_cell.raw,
                        )
                    {
                        if let Some(tile) = library.select(
                            13,
                            shadow_cell.main_index,
                            shadow_cell.sub_index,
                            seed,
                            world_tx,
                            world_ty,
                        ) {
                            self.shadows.push(PlacedDt1Tile {
                                tile_x: world_tx,
                                tile_y: world_ty,
                                tile: tile.clone(),
                            });
                        }
                    }
                }

                for layer in &room.wall_layers {
                    let Some(&cell) = layer.get(idx) else {
                        continue;
                    };
                    if !cell.visible
                        || is_hidden_ds1_tile(
                            cell.orientation,
                            cell.main_index,
                            cell.sub_index,
                            cell.raw_prop,
                        )
                    {
                        continue;
                    }
                    // Orientation 3 corners pair with orientation 4 in classic DS1/DT1.
                    let orientations: &[i32] = if cell.orientation == 3 {
                        &[3, 4]
                    } else {
                        std::slice::from_ref(&cell.orientation)
                    };
                    for &ori in orientations {
                        if let Some(tile) = library.select(
                            ori,
                            cell.main_index,
                            cell.sub_index,
                            seed,
                            world_tx,
                            world_ty,
                        ) {
                            let placed = PlacedDt1Tile {
                                tile_x: world_tx,
                                tile_y: world_ty,
                                tile: tile.clone(),
                            };
                            match ori {
                                15 => self.roofs.push(placed),
                                13 => self.shadows.push(placed),
                                o if o >= 16 => self.lower_walls.push(placed),
                                _ => self.upper_walls.push(placed),
                            }
                        }
                    }
                }
            }
        }
    }
}

#[inline]
fn is_hidden_ds1_tile(orientation: i32, main_index: i32, sub_index: i32, raw: u32) -> bool {
    (raw & 0x8000_0000) != 0
        || matches!(orientation, 10 | 11)
        || (orientation == 0 && main_index == 30 && (0..=1).contains(&sub_index))
}

/// Output frame produced by [`LegacyRenderer::render`].
#[derive(Clone, Debug)]
pub struct LegacyFrame {
    pub width: u32,
    pub height: u32,
    /// Final palette-indexed classic framebuffer (`width * height`).
    pub indexed: Vec<u8>,
    /// Per-pixel resolved lightmap levels (`0..=31`, `width * height`).
    pub lightmap: Vec<u8>,
    /// Final RGBA8 framebuffer (`width * height * 4`), ready for GPU upload or PNG export.
    pub rgba: Vec<u8>,
}

/// Renderer settings decoupled from store I/O so tests and live client share one code path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LegacyRenderConfig {
    pub resolution: LegacyResolution,
    pub blended_shadows: bool,
    pub lighting_quality: LegacyLightingQuality,
    pub gamma: i64,
    pub contrast: i64,
}

impl Default for LegacyRenderConfig {
    fn default() -> Self {
        Self {
            resolution: LegacyResolution::Res800x600,
            blended_shadows: true,
            lighting_quality: LegacyLightingQuality::High,
            gamma: LEGACY_GAMMA_DEFAULT,
            contrast: LEGACY_CONTRAST_DEFAULT,
        }
    }
}

impl LegacyRenderConfig {
    /// Builds renderer settings directly from `d2r_options::display::LegacyVideoOptions`.
    pub fn from_options(opts: &LegacyVideoOptions) -> Self {
        let clamped = opts.clone().clamped();
        Self {
            resolution: LegacyResolution::from_option_str(&clamped.resolution),
            blended_shadows: clamped.blended_shadows,
            lighting_quality: LegacyLightingQuality::from_option_str(&clamped.lighting_quality),
            gamma: i64::from(clamped.gamma),
            contrast: i64::from(clamped.contrast),
        }
    }
}

/// Sortable item for the Y-sorted walls + overlays + actors + missiles pass.
#[derive(Clone, Copy, Debug)]
enum SortItem {
    DrawUnderActor { idx: usize, depth_y: i32 },
    UpperWall { idx: usize, depth_y: i32 },
    BackOverlay { idx: usize, depth_y: i32 },
    Actor { idx: usize, depth_y: i32 },
    FrontOverlay { idx: usize, depth_y: i32 },
    Missile { idx: usize, depth_y: i32 },
}

impl SortItem {
    fn sort_key(self) -> (i32, u8) {
        match self {
            // Tie-breaker: draw-under -> walls -> back overlays -> actors -> front overlays -> missiles.
            Self::DrawUnderActor { depth_y, .. } => (depth_y, 0),
            Self::UpperWall { depth_y, .. } => (depth_y, 1),
            Self::BackOverlay { depth_y, .. } => (depth_y, 2),
            Self::Actor { depth_y, .. } => (depth_y, 3),
            Self::FrontOverlay { depth_y, .. } => (depth_y, 4),
            Self::Missile { depth_y, .. } => (depth_y, 5),
        }
    }
}

/// Zero-copy placed DT1 tile reference used by [`LegacyTileMap`] for large multi-room levels.
#[derive(Clone, Debug)]
pub struct PlacedDt1Ref {
    pub tile_x: i32,
    pub tile_y: i32,
    pub tile: Dt1TileRef,
}

#[derive(Clone, Debug)]
struct ChunkTileRef {
    placed: PlacedDt1Ref,
    anim_frames: Option<Arc<[Dt1TileRef]>>,
}

impl ChunkTileRef {
    #[inline]
    fn resolve_tile(&self, anim_time_s: f32, fps: f32) -> &Dt1Tile {
        if let Some(frames) = &self.anim_frames {
            if frames.len() > 1 {
                let idx = dt1_anim_frame_index(anim_time_s, fps, frames.len());
                return frames[idx].tile();
            }
        }
        self.placed.tile.tile()
    }
}

const TILE_CHUNK_SIZE: i32 = 8;

/// Smooth indoor roof opacity fade rate in alpha-per-second (0.25 s across classic PL2 alpha steps).
const ROOF_FADE_RATE: f32 = 4.0;

#[derive(Clone, Debug, Default)]
struct TileChunk {
    floors: Vec<ChunkTileRef>,
    shadows: Vec<ChunkTileRef>,
    lower_walls: Vec<ChunkTileRef>,
    upper_walls: Vec<ChunkTileRef>,
    roofs: Vec<ChunkTileRef>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CulledTileIdx {
    chunk_idx: u32,
    tile_idx: u32,
    sort_sum: i32,
    tile_x: i32,
}

/// Spatially-chunked (8×8-tile) zero-copy tile store for live multi-room levels across Acts I–V.
#[derive(Clone, Debug, Default)]
pub struct LegacyTileMap {
    chunks: Vec<TileChunk>,
    chunk_lookup: HashMap<(i32, i32), u32>,
    roof_coords: HashSet<(i32, i32)>,
    tile_count: usize,
}

impl LegacyTileMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.chunks.clear();
        self.chunk_lookup.clear();
        self.roof_coords.clear();
        self.tile_count = 0;
    }

    pub fn tile_count(&self) -> usize {
        self.tile_count
    }

    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Returns `true` if a roof tile (`orientation == 15`) occupies map tile `(tile_x, tile_y)`.
    #[inline]
    pub fn has_roof_at(&self, tile_x: i32, tile_y: i32) -> bool {
        self.roof_coords.contains(&(tile_x, tile_y))
    }

    /// Returns the 4-connected cluster of roof tile coordinates covering `focus_subtile`,
    /// or an empty set when `focus_subtile` is not underneath a roof tile.
    pub fn covered_roof_cluster(&self, focus_subtile: (f32, f32)) -> HashSet<(i32, i32)> {
        compute_covered_roof_cluster(&self.roof_coords, focus_subtile)
    }

    #[inline]
    fn chunk_key(tile_x: i32, tile_y: i32) -> (i32, i32) {
        (
            tile_x.div_euclid(TILE_CHUNK_SIZE),
            tile_y.div_euclid(TILE_CHUNK_SIZE),
        )
    }

    /// Computes the inclusive tile coordinate bounds `(min_tx, max_tx, min_ty, max_ty)` visible
    /// in a classic framebuffer of `(width, height)` centered on `(cam_x, cam_y)` (in subtiles),
    /// padded by `margin_tiles` on every side so tall walls and trees never clip at screen edges.
    pub fn visible_tile_bounds(
        cam_x: f32,
        cam_y: f32,
        width: u32,
        height: u32,
        margin_tiles: i32,
    ) -> (i32, i32, i32, i32) {
        let half_w = (width as f32) * 0.5;
        let half_h = (height as f32) * 0.5;
        let (cam_ix, cam_iy) = iso_project(cam_x, cam_y);
        // Extend bottom probe past ScreenSizeY so tall/offset bottom-edge tiles never clip beside the 800px panel.
        const BOTTOM_CULL_PAD_PX: f32 = 40.0;
        let corners = [
            (cam_ix - half_w, cam_iy - half_h),
            (cam_ix + half_w, cam_iy - half_h),
            (cam_ix - half_w, cam_iy + half_h + BOTTOM_CULL_PAD_PX),
            (cam_ix + half_w, cam_iy + half_h + BOTTOM_CULL_PAD_PX),
        ];
        let mut min_sx = f32::INFINITY;
        let mut max_sx = f32::NEG_INFINITY;
        let mut min_sy = f32::INFINITY;
        let mut max_sy = f32::NEG_INFINITY;
        for (ix, iy) in corners {
            let (sx, sy) = iso_unproject(ix, iy);
            min_sx = min_sx.min(sx);
            max_sx = max_sx.max(sx);
            min_sy = min_sy.min(sy);
            max_sy = max_sy.max(sy);
        }
        (
            (min_sx / 5.0).floor() as i32 - margin_tiles,
            (max_sx / 5.0).ceil() as i32 + margin_tiles,
            (min_sy / 5.0).floor() as i32 - margin_tiles,
            (max_sy / 5.0).ceil() as i32 + margin_tiles,
        )
    }

    /// Inserts one packed DS1/wild-room tile word at act tile `(tile_x, tile_y)`.
    pub fn add_packed_tile(
        &mut self,
        tile_x: i32,
        tile_y: i32,
        orientation: i32,
        packed: u32,
        library: &Dt1Library,
        seed: u64,
    ) {
        let prop1 = (packed & 0xFF) as u8;
        if prop1 == 0 {
            return;
        }
        let sub_index = ((packed >> 8) & 0xFF) as i32;
        let main_index = ((packed >> 20) & 0x3F) as i32;
        if is_hidden_ds1_tile(orientation, main_index, sub_index, packed) {
            return;
        }

        let orientations: &[i32] = if orientation == 3 {
            &[3, 4]
        } else {
            std::slice::from_ref(&orientation)
        };
        let key = Self::chunk_key(tile_x, tile_y);
        for &ori in orientations {
            let Some(tile) = library.select_ref(ori, main_index, sub_index, seed, tile_x, tile_y)
            else {
                continue;
            };
            let anim_frames = library.animation_frames(ori, main_index, sub_index);
            let placed = ChunkTileRef {
                placed: PlacedDt1Ref {
                    tile_x,
                    tile_y,
                    tile,
                },
                anim_frames,
            };
            let chunk_idx = match self.chunk_lookup.get(&key) {
                Some(&idx) => idx as usize,
                None => {
                    let idx = self.chunks.len();
                    self.chunks.push(TileChunk::default());
                    self.chunk_lookup.insert(key, idx as u32);
                    idx
                }
            };
            let chunk = &mut self.chunks[chunk_idx];
            match ori {
                0 => chunk.floors.push(placed),
                15 => {
                    self.roof_coords.insert((tile_x, tile_y));
                    chunk.roofs.push(placed);
                }
                13 => chunk.shadows.push(placed),
                o if o >= 16 => chunk.lower_walls.push(placed),
                _ => chunk.upper_walls.push(placed),
            }
            self.tile_count += 1;
        }
    }

    /// Populates all visible tiles of a parsed `.ds1` room at `(origin_tile_x, origin_tile_y)`
    /// into spatial chunks with zero pixel copying.
    pub fn add_ds1_room(
        &mut self,
        room: &Ds1Room,
        library: &Dt1Library,
        origin_tile_x: i32,
        origin_tile_y: i32,
        seed: u64,
    ) {
        self.add_ds1_room_with_kill_edge(room, library, origin_tile_x, origin_tile_y, seed, false);
    }

    /// Populates a parsed `.ds1` room into spatial chunks, trimming the far east column and south row when `kill_edge` is set.
    pub fn add_ds1_room_with_kill_edge(
        &mut self,
        room: &Ds1Room,
        library: &Dt1Library,
        origin_tile_x: i32,
        origin_tile_y: i32,
        seed: u64,
        kill_edge: bool,
    ) {
        let width = if kill_edge {
            room.width.saturating_sub(1)
        } else {
            room.width
        };
        let height = if kill_edge {
            room.height.saturating_sub(1)
        } else {
            room.height
        };
        for ty in 0..height {
            for tx in 0..width {
                let idx = ty * room.width + tx;
                let world_tx = origin_tile_x + tx as i32;
                let world_ty = origin_tile_y + ty as i32;

                for layer in &room.floor_layers {
                    if let Some(&cell) = layer.get(idx) {
                        if cell.visible {
                            self.add_packed_tile(world_tx, world_ty, 0, cell.raw, library, seed);
                        }
                    }
                }

                if let Some(&shadow_cell) = room.shadow_layer.get(idx) {
                    if shadow_cell.visible {
                        self.add_packed_tile(world_tx, world_ty, 13, shadow_cell.raw, library, seed);
                    }
                }

                for layer in &room.wall_layers {
                    if let Some(&cell) = layer.get(idx) {
                        if cell.visible {
                            self.add_packed_tile(
                                world_tx,
                                world_ty,
                                cell.orientation,
                                cell.raw_prop,
                                library,
                                seed,
                            );
                        }
                    }
                }
            }
        }
    }
}

/// Bidirectional screen <-> classic framebuffer <-> world subtile coordinate mapper matching
/// [`compute_present_uv`] for both [`LegacyAspectMode::Pillarbox4x3`] and [`LegacyAspectMode::WidescreenFit`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LegacyViewport {
    pub src_size: (u32, u32),
    pub dst_size: (u32, u32),
    pub aspect: LegacyAspectMode,
    pub camera_world: (f32, f32),
}

impl LegacyViewport {
    pub fn new(
        src_size: (u32, u32),
        dst_size: (u32, u32),
        aspect: LegacyAspectMode,
        camera_world: (f32, f32),
    ) -> Self {
        Self {
            src_size,
            dst_size,
            aspect,
            camera_world,
        }
    }

    /// Returns the exact presented swapchain rectangle `[x, y, w, h]` matching [`compute_present_uv`].
    pub fn present_rect(&self) -> [f32; 4] {
        compute_present_rect(
            self.src_size.0,
            self.src_size.1,
            self.dst_size.0,
            self.dst_size.1,
            self.aspect,
        )
    }

    /// Returns the logical classic UI reference dimensions `[w, h]` for this viewport.
    pub fn logical_ref_size(&self) -> [f32; 2] {
        [self.src_size.0 as f32, self.src_size.1 as f32]
    }

    /// Maps an output swapchain pixel `(dst_x, dst_y)` to classic framebuffer pixels `(src_x, src_y)`.
    /// Returns `None` if the point lies inside the black pillarbox/letterbox bars.
    pub fn screen_to_legacy_px(&self, dst_x: f32, dst_y: f32) -> Option<(f32, f32)> {
        if self.dst_size.0 == 0 || self.dst_size.1 == 0 || self.src_size.0 == 0 || self.src_size.1 == 0 {
            return None;
        }
        let (uv_scale, uv_offset) = compute_present_uv(
            self.src_size.0,
            self.src_size.1,
            self.dst_size.0,
            self.dst_size.1,
            self.aspect,
        );
        let dst_u = dst_x / (self.dst_size.0 as f32);
        let dst_v = dst_y / (self.dst_size.1 as f32);
        let src_u = dst_u * uv_scale[0] + uv_offset[0];
        let src_v = dst_v * uv_scale[1] + uv_offset[1];
        if !(0.0..=1.0).contains(&src_u) || !(0.0..=1.0).contains(&src_v) {
            return None;
        }
        Some((src_u * (self.src_size.0 as f32), src_v * (self.src_size.1 as f32)))
    }

    /// Like [`Self::screen_to_legacy_px`], clamping points inside pillarbox bars to the nearest
    /// classic viewport edge so held-mouse walking stays smooth near screen borders.
    pub fn screen_to_legacy_px_clamped(&self, dst_x: f32, dst_y: f32) -> (f32, f32) {
        if self.dst_size.0 == 0 || self.dst_size.1 == 0 || self.src_size.0 == 0 || self.src_size.1 == 0 {
            return (0.0, 0.0);
        }
        let (uv_scale, uv_offset) = compute_present_uv(
            self.src_size.0,
            self.src_size.1,
            self.dst_size.0,
            self.dst_size.1,
            self.aspect,
        );
        let dst_u = dst_x / (self.dst_size.0 as f32);
        let dst_v = dst_y / (self.dst_size.1 as f32);
        let src_u = (dst_u * uv_scale[0] + uv_offset[0]).clamp(0.0, 1.0);
        let src_v = (dst_v * uv_scale[1] + uv_offset[1]).clamp(0.0, 1.0);
        (src_u * (self.src_size.0 as f32), src_v * (self.src_size.1 as f32))
    }

    /// Maps classic framebuffer pixels `(src_x, src_y)` back to output swapchain pixels `(dst_x, dst_y)`.
    pub fn legacy_px_to_screen(&self, src_x: f32, src_y: f32) -> (f32, f32) {
        if self.dst_size.0 == 0 || self.dst_size.1 == 0 || self.src_size.0 == 0 || self.src_size.1 == 0 {
            return (0.0, 0.0);
        }
        let (uv_scale, uv_offset) = compute_present_uv(
            self.src_size.0,
            self.src_size.1,
            self.dst_size.0,
            self.dst_size.1,
            self.aspect,
        );
        let src_u = src_x / (self.src_size.0 as f32);
        let src_v = src_y / (self.src_size.1 as f32);
        let dst_u = if uv_scale[0].abs() > 1e-6 {
            (src_u - uv_offset[0]) / uv_scale[0]
        } else {
            0.5
        };
        let dst_v = if uv_scale[1].abs() > 1e-6 {
            (src_v - uv_offset[1]) / uv_scale[1]
        } else {
            0.5
        };
        (dst_u * (self.dst_size.0 as f32), dst_v * (self.dst_size.1 as f32))
    }

    /// Maps an output swapchain cursor `(dst_x, dst_y)` into world subtile coordinates `(wx, wy)`.
    /// Returns `None` when the cursor lies in a black pillarbox bar.
    pub fn screen_to_world(&self, dst_x: f32, dst_y: f32) -> Option<(f32, f32)> {
        let (lx, ly) = self.screen_to_legacy_px(dst_x, dst_y)?;
        Some(self.legacy_px_to_world(lx, ly))
    }

    /// Like [`Self::screen_to_world`], clamping pillarbox bar coordinates to the active 4:3 viewport.
    pub fn screen_to_world_clamped(&self, dst_x: f32, dst_y: f32) -> (f32, f32) {
        let (lx, ly) = self.screen_to_legacy_px_clamped(dst_x, dst_y);
        self.legacy_px_to_world(lx, ly)
    }

    #[inline]
    pub fn legacy_px_to_world(&self, lx: f32, ly: f32) -> (f32, f32) {
        let half_w = (self.src_size.0 as f32) * 0.5;
        let half_h = (self.src_size.1 as f32) * 0.5;
        let (cam_ix, cam_iy) = iso_project(self.camera_world.0, self.camera_world.1);
        iso_unproject(cam_ix + (lx - half_w), cam_iy + (ly - half_h))
    }

    /// Projects a world subtile position `(wx, wy)` into output swapchain pixels `(dst_x, dst_y)`.
    pub fn world_to_screen(&self, wx: f32, wy: f32) -> (f32, f32) {
        let half_w = (self.src_size.0 as f32) * 0.5;
        let half_h = (self.src_size.1 as f32) * 0.5;
        let (cam_ix, cam_iy) = iso_project(self.camera_world.0, self.camera_world.1);
        let (ix, iy) = iso_project(wx, wy);
        let lx = half_w + (ix - cam_ix);
        let ly = half_h + (iy - cam_iy);
        self.legacy_px_to_screen(lx, ly)
    }

    /// Projects a classic-pixel bounding box `[min_x, min_y, max_x, max_y]` anchored at world
    /// subtile `(wx, wy)` into an output swapchain rectangle `[x, y, w, h]`.
    pub fn world_box_to_screen(&self, wx: f32, wy: f32, rel_bounds: [i32; 4]) -> [f32; 4] {
        let half_w = (self.src_size.0 as f32) * 0.5;
        let half_h = (self.src_size.1 as f32) * 0.5;
        let (cam_ix, cam_iy) = iso_project(self.camera_world.0, self.camera_world.1);
        let (ix, iy) = iso_project(wx, wy);
        let ax = half_w + (ix - cam_ix);
        let ay = half_h + (iy - cam_iy);
        let (x0, y0) = self.legacy_px_to_screen(ax + rel_bounds[0] as f32, ay + rel_bounds[1] as f32);
        let (x1, y1) = self.legacy_px_to_screen(ax + rel_bounds[2] as f32, ay + rel_bounds[3] as f32);
        [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
    }
}

/// Per-frame dynamic inputs for [`LegacyRenderer::render_tile_map`].
#[derive(Clone, Debug)]
pub struct LegacyTileMapFrameParams<'a> {
    pub actors: &'a [LegacyActor],
    pub overlays: &'a [LegacyOverlaySprite],
    pub missiles: &'a [LegacyMissile],
    pub lights: &'a [LegacyLight],
    pub ambient_light: u8,
    /// Level ambient RGB tint multiplier applied in [`LegacyLightingQuality::Medium`] and [`LegacyLightingQuality::High`].
    pub ambient_tint: [f32; 3],
    pub hero_pos: Option<(f32, f32)>,
    pub roof_cutaway_radius_tiles: i32,
    /// Optional explicit opacity (`0.0..=1.0`) for the connected roof cluster covering `hero_pos`.
    /// When `None`, smoothly fades over `anim_time_s` (or hides immediately when time does not advance).
    pub roof_fade_alpha: Option<f32>,
    /// Elapsed world animation time in seconds for animated DT1 tiles and smooth roof fading.
    pub anim_time_s: f32,
    /// Playback speed in frames per second for animated DT1 tiles (default [`DT1_ANIM_FPS`]).
    pub dt1_anim_fps: f32,
}

impl Default for LegacyTileMapFrameParams<'_> {
    fn default() -> Self {
        Self {
            actors: &[],
            overlays: &[],
            missiles: &[],
            lights: &[],
            ambient_light: 24,
            ambient_tint: [1.0, 1.0, 1.0],
            hero_pos: None,
            roof_cutaway_radius_tiles: 3,
            roof_fade_alpha: None,
            anim_time_s: 0.0,
            dt1_anim_fps: DT1_ANIM_FPS,
        }
    }
}

/// Software classic Diablo II 2D isometric frame compositor.
pub struct LegacyRenderer {
    config: LegacyRenderConfig,
    gamma_lut: [u8; 256],
    frame: LegacyFrame,
    tint_buf: Vec<[f32; 3]>,
    light_acc: Vec<f32>,
    tint_weights: Vec<f32>,
    ambient_tint_weight: f32,
    ambient_tint_chroma: [f32; 3],
    has_ambient_tint: bool,
    has_light_tints: bool,
    visible_lights: Vec<(f32, f32, f32, f32, [f32; 3])>,
    gpu_lights: Vec<GpuLegacyLight>,
    gpu_ambient_light: u8,
    gpu_light_step: u32,
    shadow_stamp: Vec<u16>,
    shadow_stamp_gen: u16,
    full_bright_bits: Vec<u32>,
    has_full_bright_pixels: bool,
    has_colored_lights: bool,
    roof_fade_alpha: f32,
    active_roof_cluster: HashSet<(i32, i32)>,
    last_anim_time_s: Option<f32>,
    scene_roof_coords: HashSet<(i32, i32)>,
    floor_idx: Vec<usize>,
    lower_idx: Vec<usize>,
    roof_idx: Vec<usize>,
    sort_scratch: Vec<SortItem>,
    chunk_floors: Vec<CulledTileIdx>,
    chunk_shadows: Vec<(u32, u32)>,
    chunk_lowers: Vec<CulledTileIdx>,
    chunk_uppers: Vec<(u32, u32)>,
    chunk_roofs: Vec<CulledTileIdx>,
}

impl LegacyRenderer {
    /// Creates a new software legacy renderer with the requested configuration.
    pub fn new(config: LegacyRenderConfig) -> Self {
        let (width, height) = config.resolution.dimensions();
        let pixels = (width as usize) * (height as usize);
        let fb_words = pixels.div_ceil(32).max(1);
        let gamma_lut = gamma_contrast_lut(config.gamma, config.contrast);
        Self {
            config,
            gamma_lut,
            frame: LegacyFrame {
                width,
                height,
                indexed: vec![0; pixels],
                lightmap: vec![31; pixels],
                rgba: vec![0; pixels * 4],
            },
            tint_buf: Vec::new(),
            light_acc: Vec::new(),
            tint_weights: Vec::new(),
            ambient_tint_weight: 1.0,
            ambient_tint_chroma: [1.0, 1.0, 1.0],
            has_ambient_tint: false,
            has_light_tints: false,
            visible_lights: Vec::with_capacity(32),
            gpu_lights: Vec::with_capacity(32),
            gpu_ambient_light: 31,
            gpu_light_step: 1,
            shadow_stamp: vec![0; pixels],
            shadow_stamp_gen: 0,
            full_bright_bits: vec![0; fb_words],
            has_full_bright_pixels: false,
            has_colored_lights: false,
            roof_fade_alpha: 1.0,
            active_roof_cluster: HashSet::new(),
            last_anim_time_s: None,
            scene_roof_coords: HashSet::new(),
            floor_idx: Vec::with_capacity(256),
            lower_idx: Vec::with_capacity(128),
            roof_idx: Vec::with_capacity(128),
            sort_scratch: Vec::with_capacity(512),
            chunk_floors: Vec::with_capacity(256),
            chunk_shadows: Vec::with_capacity(128),
            chunk_lowers: Vec::with_capacity(128),
            chunk_uppers: Vec::with_capacity(256),
            chunk_roofs: Vec::with_capacity(128),
        }
    }

    /// Updates renderer configuration, resetting buffer dimensions only when `resolution` changes.
    pub fn set_config(&mut self, config: LegacyRenderConfig) {
        let res_changed = self.config.resolution != config.resolution;
        if self.config.gamma != config.gamma || self.config.contrast != config.contrast {
            self.gamma_lut = gamma_contrast_lut(config.gamma, config.contrast);
        }
        self.config = config;
        if res_changed {
            let (width, height) = config.resolution.dimensions();
            self.set_dimensions(width, height);
        }
    }

    /// Resizes internal CPU framebuffer and lighting buffers, reusing allocations when unchanged.
    pub fn set_dimensions(&mut self, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if self.frame.width != width || self.frame.height != height {
            let pixels = (width as usize) * (height as usize);
            let fb_words = pixels.div_ceil(32).max(1);
            self.frame.width = width;
            self.frame.height = height;
            self.frame.indexed.resize(pixels, 0);
            self.frame.lightmap.resize(pixels, 31);
            self.frame.rgba.resize(pixels * 4, 0);
            if !self.tint_buf.is_empty() {
                self.tint_buf.resize(pixels, [0.0, 0.0, 0.0]);
            }
            if !self.light_acc.is_empty() {
                self.light_acc.resize(pixels, 0.0);
            }
            if !self.tint_weights.is_empty() {
                self.tint_weights.resize(pixels, 0.0);
            }
            self.shadow_stamp.resize(pixels, 0);
            self.shadow_stamp.fill(0);
            self.shadow_stamp_gen = 0;
            self.full_bright_bits.resize(fb_words, 0);
            self.full_bright_bits.fill(0);
            self.has_full_bright_pixels = false;
        }
    }

    /// Resizes the framebuffer to the effective classic resolution for `dst_size` and `aspect`.
    pub fn set_effective_resolution(
        &mut self,
        dst_size: (u32, u32),
        aspect: LegacyAspectMode,
    ) -> (u32, u32) {
        let (width, height) = self.config.resolution.effective_size(dst_size, aspect);
        self.set_dimensions(width, height);
        (width, height)
    }

    /// Returns the active framebuffer dimensions `(width, height)`.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.frame.width, self.frame.height)
    }

    /// Returns the active renderer configuration.
    pub fn config(&self) -> LegacyRenderConfig {
        self.config
    }

    /// Returns the most recently rendered frame.
    pub fn frame(&self) -> &LegacyFrame {
        &self.frame
    }

    /// Returns the current indoor roof cluster opacity (`0.0` = hidden, `1.0` = fully opaque).
    pub fn roof_fade_alpha(&self) -> f32 {
        self.roof_fade_alpha
    }

    /// Resets stateful indoor roof fade progress (useful when changing areas or warps).
    pub fn reset_roof_fade(&mut self) {
        self.roof_fade_alpha = 1.0;
        self.active_roof_cluster.clear();
        self.last_anim_time_s = None;
    }

    #[inline]
    fn next_shadow_stamp(&mut self) -> u16 {
        let next = self.shadow_stamp_gen.wrapping_add(1);
        if next == 0 {
            self.shadow_stamp.fill(0);
            self.shadow_stamp_gen = 1;
            1
        } else {
            self.shadow_stamp_gen = next;
            next
        }
    }

    fn update_roof_fade_state(
        &mut self,
        covered_cluster: HashSet<(i32, i32)>,
        explicit_alpha: Option<f32>,
        anim_time_s: f32,
    ) -> f32 {
        let dt = self
            .last_anim_time_s
            .map_or(0.0, |prev| (anim_time_s - prev).max(0.0));
        self.last_anim_time_s = Some(anim_time_s);

        if let Some(alpha) = explicit_alpha {
            let clamped = alpha.clamp(0.0, 1.0);
            self.active_roof_cluster = covered_cluster;
            self.roof_fade_alpha = clamped;
            return clamped;
        }

        if dt <= 0.0 {
            if !covered_cluster.is_empty() {
                self.active_roof_cluster = covered_cluster;
                self.roof_fade_alpha = 0.0;
            } else {
                self.active_roof_cluster.clear();
                self.roof_fade_alpha = 1.0;
            }
            return self.roof_fade_alpha;
        }

        if !covered_cluster.is_empty() {
            self.active_roof_cluster = covered_cluster;
            self.roof_fade_alpha = (self.roof_fade_alpha - ROOF_FADE_RATE * dt).max(0.0);
        } else if !self.active_roof_cluster.is_empty() {
            self.roof_fade_alpha = (self.roof_fade_alpha + ROOF_FADE_RATE * dt).min(1.0);
            if self.roof_fade_alpha >= 1.0 {
                self.active_roof_cluster.clear();
            }
        } else {
            self.roof_fade_alpha = 1.0;
        }
        self.roof_fade_alpha
    }

    /// Renders `scene` centered on `(camera_world_x, camera_world_y)` (in subtiles)
    /// using `pl2` and returns the completed indexed + RGBA frame.
    pub fn render(
        &mut self,
        scene: &LegacyScene,
        pl2: &Pl2,
        camera_world_x: f32,
        camera_world_y: f32,
    ) -> &LegacyFrame {
        let w = self.frame.width as i32;
        let h = self.frame.height as i32;
        let half_w = w / 2;
        let half_h = h / 2;
        let (cam_iso_x, cam_iso_y) = iso_project(camera_world_x, camera_world_y);
        let cam_ix = cam_iso_x.round() as i32;
        let cam_iy = cam_iso_y.round() as i32;
        let (min_tx, max_tx, min_ty, max_ty) = LegacyTileMap::visible_tile_bounds(
            camera_world_x,
            camera_world_y,
            self.frame.width,
            self.frame.height,
            3,
        );
        let in_view = |tx: i32, ty: i32| tx >= min_tx && tx <= max_tx && ty >= min_ty && ty <= max_ty;

        self.frame.indexed.fill(0);
        if self.has_full_bright_pixels {
            self.full_bright_bits.fill(0);
            self.has_full_bright_pixels = false;
        }

        // Pass 1: Classic 2D radial lightmap (Low = 8x8 mono, Medium = 4x4 RGB, High = 1x1 RGB).
        self.build_lightmap_from_slice(
            &scene.lights,
            scene.ambient_light,
            scene.ambient_tint,
            camera_world_x,
            camera_world_y,
        );

        let world_to_screen = |wx: f32, wy: f32| -> (i32, i32) {
            let (ix, iy) = iso_project(wx, wy);
            (
                half_w + ix.round() as i32 - cam_ix,
                half_h + iy.round() as i32 - cam_iy,
            )
        };
        let anim_time_s = scene.anim_time_s;
        let anim_fps = if scene.dt1_anim_fps > 0.0 {
            scene.dt1_anim_fps
        } else {
            DT1_ANIM_FPS
        };

        // Pass 2: Viewport-culled DT1 Floor pass (sorted back-to-front by tile_x + tile_y).
        self.floor_idx.clear();
        for (i, t) in scene.floors.iter().enumerate() {
            if in_view(t.tile_x, t.tile_y) {
                self.floor_idx.push(i);
            }
        }
        self.floor_idx.sort_unstable_by_key(|&i| {
            let t = &scene.floors[i];
            (t.tile_x + t.tile_y, t.tile_x)
        });
        for &i in &self.floor_idx {
            let placed = &scene.floors[i];
            let tile = resolve_scene_tile(scene, placed, anim_fps);
            let (dx, dy) = world_to_screen((placed.tile_x * 5) as f32, (placed.tile_y * 5) as f32);
            let (sx, sy) = tile.screen_origin(dx, dy);
            blit_dt1_tile(
                &mut self.frame.indexed,
                Some(&self.frame.lightmap),
                None,
                None,
                w,
                h,
                tile,
                sx,
                sy,
                pl2,
                LegacyBlendMode::Opaque,
                true,
            );
        }

        // Pass 3: Single-pass Shadow pass (viewport-culled DT1 shadows + projected actor shadows).
        let shadow_stamp = self.next_shadow_stamp();
        for placed in &scene.shadows {
            if !in_view(placed.tile_x, placed.tile_y) {
                continue;
            }
            let tile = resolve_scene_tile(scene, placed, anim_fps);
            let (dx, dy) = world_to_screen((placed.tile_x * 5) as f32, (placed.tile_y * 5) as f32);
            let (sx, sy) = tile.screen_origin(dx, dy);
            blit_dt1_shadow(
                &mut self.frame.indexed,
                &mut self.shadow_stamp,
                shadow_stamp,
                w,
                h,
                tile,
                sx,
                sy,
                pl2,
                self.config.blended_shadows,
            );
        }
        for actor in &scene.actors {
            if !actor.cast_shadow {
                continue;
            }
            let (ax, ay) = world_to_screen(actor.world_x, actor.world_y);
            if ax < -256 || ax > w + 256 || ay < -256 || ay > h + 256 {
                continue;
            }
            draw_actor_shadow(
                &mut self.frame.indexed,
                &mut self.shadow_stamp,
                shadow_stamp,
                w,
                h,
                actor,
                ax,
                ay,
                pl2,
                self.config.blended_shadows,
            );
        }

        // Pass 4a: Lower walls (ori >= 16) drawn beneath upper walls and actors.
        self.lower_idx.clear();
        for (i, t) in scene.lower_walls.iter().enumerate() {
            if in_view(t.tile_x, t.tile_y) {
                self.lower_idx.push(i);
            }
        }
        self.lower_idx.sort_unstable_by_key(|&i| {
            let t = &scene.lower_walls[i];
            (t.tile_x + t.tile_y, t.tile_x)
        });
        for &i in &self.lower_idx {
            let placed = &scene.lower_walls[i];
            let tile = resolve_scene_tile(scene, placed, anim_fps);
            let (dx, dy) = world_to_screen((placed.tile_x * 5) as f32, (placed.tile_y * 5) as f32);
            let (sx, sy) = tile.screen_origin(dx, dy);
            blit_dt1_tile(
                &mut self.frame.indexed,
                Some(&self.frame.lightmap),
                None,
                None,
                w,
                h,
                tile,
                sx,
                sy,
                pl2,
                LegacyBlendMode::Opaque,
                false,
            );
        }

        // Pass 4b: Y-sorted upper walls, back overlays, actors, front overlays, and missiles.
        self.sort_scratch.clear();
        for (idx, placed) in scene.upper_walls.iter().enumerate() {
            if !in_view(placed.tile_x, placed.tile_y) {
                continue;
            }
            let (_, dy) = world_to_screen(
                (placed.tile_x * 5) as f32 + 2.5,
                (placed.tile_y * 5) as f32 + 2.5,
            );
            self.sort_scratch.push(SortItem::UpperWall { idx, depth_y: dy });
        }
        for (idx, overlay) in scene.overlays.iter().enumerate() {
            let (ox, oy) = world_to_screen(overlay.subtile[0], overlay.subtile[1]);
            if ox >= -256 && ox <= w + 256 && oy >= -256 && oy <= h + 256 {
                if overlay.pre_draw {
                    self.sort_scratch
                        .push(SortItem::BackOverlay { idx, depth_y: oy });
                } else {
                    self.sort_scratch
                        .push(SortItem::FrontOverlay { idx, depth_y: oy });
                }
            }
        }
        for (idx, actor) in scene.actors.iter().enumerate() {
            let (ax, ay) = world_to_screen(actor.world_x, actor.world_y);
            if ax >= -256 && ax <= w + 256 && ay >= -256 && ay <= h + 256 {
                let item = if actor.draw_under {
                    SortItem::DrawUnderActor { idx, depth_y: ay }
                } else {
                    SortItem::Actor { idx, depth_y: ay }
                };
                self.sort_scratch.push(item);
            }
        }
        for (idx, missile) in scene.missiles.iter().enumerate() {
            let (mx, my) = world_to_screen(missile.world_x, missile.world_y);
            if mx >= -256 && mx <= w + 256 && my >= -256 && my <= h + 256 {
                self.sort_scratch.push(SortItem::Missile { idx, depth_y: my });
            }
        }
        self.sort_scratch.sort_by_key(|item| item.sort_key());

        let mut wrote_fb = false;
        for i in 0..self.sort_scratch.len() {
            match self.sort_scratch[i] {
                SortItem::UpperWall { idx, .. } => {
                    let placed = &scene.upper_walls[idx];
                    let tile = resolve_scene_tile(scene, placed, anim_fps);
                    let (dx, dy) =
                        world_to_screen((placed.tile_x * 5) as f32, (placed.tile_y * 5) as f32);
                    let (sx, sy) = tile.screen_origin(dx, dy);
                    blit_dt1_tile(
                        &mut self.frame.indexed,
                        Some(&self.frame.lightmap),
                        None,
                        wrote_fb.then_some(self.full_bright_bits.as_mut_slice()),
                        w,
                        h,
                        tile,
                        sx,
                        sy,
                        pl2,
                        LegacyBlendMode::Opaque,
                        false,
                    );
                }
                SortItem::BackOverlay { idx, .. } | SortItem::FrontOverlay { idx, .. } => {
                    let overlay = &scene.overlays[idx];
                    let (ox, oy) = world_to_screen(overlay.subtile[0], overlay.subtile[1]);
                    if draw_overlay(
                        &mut self.frame.indexed,
                        Some(&self.frame.lightmap),
                        None,
                        &mut self.full_bright_bits,
                        wrote_fb,
                        w,
                        h,
                        overlay,
                        ox + overlay.pixel_offset[0],
                        oy + overlay.pixel_offset[1],
                        pl2,
                    ) {
                        wrote_fb = true;
                    }
                }
                SortItem::DrawUnderActor { idx, .. } | SortItem::Actor { idx, .. } => {
                    let actor = &scene.actors[idx];
                    let (ax, ay) = world_to_screen(actor.world_x, actor.world_y);
                    if draw_actor(
                        &mut self.frame.indexed,
                        Some(&self.frame.lightmap),
                        None,
                        &mut self.full_bright_bits,
                        wrote_fb,
                        w,
                        h,
                        actor,
                        ax,
                        ay,
                        pl2,
                    ) {
                        wrote_fb = true;
                    }
                }
                SortItem::Missile { idx, .. } => {
                    let missile = &scene.missiles[idx];
                    let (mx, my) = world_to_screen(missile.world_x, missile.world_y);
                    if draw_missile(
                        &mut self.frame.indexed,
                        Some(&self.frame.lightmap),
                        None,
                        &mut self.full_bright_bits,
                        wrote_fb,
                        w,
                        h,
                        missile,
                        mx,
                        my - missile.z_px,
                        pl2,
                    ) {
                        wrote_fb = true;
                    }
                }
            }
        }
        self.has_full_bright_pixels = wrote_fb;

        // Pass 5: Roof pass with connected-cluster indoor roof fade.
        self.scene_roof_coords.clear();
        for r in &scene.roofs {
            self.scene_roof_coords.insert((r.tile_x, r.tile_y));
        }
        let covered_cluster = scene
            .focus_subtile()
            .map(|focus| compute_covered_roof_cluster(&self.scene_roof_coords, focus))
            .unwrap_or_default();
        let cluster_alpha =
            self.update_roof_fade_state(covered_cluster, scene.roof_fade_alpha, anim_time_s);
        let cluster_blend = roof_blend_for_alpha(cluster_alpha);

        self.roof_idx.clear();
        for (i, t) in scene.roofs.iter().enumerate() {
            if in_view(t.tile_x, t.tile_y) {
                self.roof_idx.push(i);
            }
        }
        self.roof_idx.sort_unstable_by_key(|&i| {
            let t = &scene.roofs[i];
            (t.tile_x + t.tile_y, t.tile_x)
        });
        for &i in &self.roof_idx {
            let placed = &scene.roofs[i];
            let blend = if self
                .active_roof_cluster
                .contains(&(placed.tile_x, placed.tile_y))
            {
                let Some(mode) = cluster_blend else {
                    continue;
                };
                mode
            } else {
                LegacyBlendMode::Opaque
            };
            let tile = resolve_scene_tile(scene, placed, anim_fps);
            let (dx, dy) = world_to_screen((placed.tile_x * 5) as f32, (placed.tile_y * 5) as f32);
            let (sx, sy) = tile.screen_origin(dx, dy);
            blit_dt1_tile(
                &mut self.frame.indexed,
                Some(&self.frame.lightmap),
                None,
                self.has_full_bright_pixels
                    .then_some(self.full_bright_bits.as_mut_slice()),
                w,
                h,
                tile,
                sx,
                sy,
                pl2,
                blend,
                false,
            );
        }

        self.resolve_palette_to_rgba(pl2);
        &self.frame
    }

    /// High-throughput zero-copy render path over a spatially-chunked [`LegacyTileMap`]
    /// producing a fully CPU-lit RGBA8 frame for software capture and unit/CASC tests.
    pub fn render_tile_map(
        &mut self,
        tile_map: &LegacyTileMap,
        params: &LegacyTileMapFrameParams<'_>,
        pl2: &Pl2,
        camera_world_x: f32,
        camera_world_y: f32,
    ) -> &LegacyFrame {
        self.render_tile_map_passes(tile_map, params, pl2, camera_world_x, camera_world_y, true);
        self.resolve_palette_to_rgba(pl2);
        &self.frame
    }

    /// High-throughput GPU-lit render path over a spatially-chunked [`LegacyTileMap`]:
    /// skips CPU lightmap rasterization and Pass 6 RGBA palette resolve, returning the indexed
    /// framebuffer and visible radial light list for [`crate::blit::LegacyBlitPass`].
    pub fn render_tile_map_indexed(
        &mut self,
        tile_map: &LegacyTileMap,
        params: &LegacyTileMapFrameParams<'_>,
        pl2: &Pl2,
        camera_world_x: f32,
        camera_world_y: f32,
    ) -> LegacyIndexedFrame<'_> {
        self.render_tile_map_passes(tile_map, params, pl2, camera_world_x, camera_world_y, false);
        LegacyIndexedFrame {
            width: self.frame.width,
            height: self.frame.height,
            indexed: &self.frame.indexed,
            full_bright_bits: &self.full_bright_bits,
            has_full_bright_pixels: self.has_full_bright_pixels,
            gamma_lut: &self.gamma_lut,
            gamma: self.config.gamma,
            contrast: self.config.contrast,
            lighting: LegacyGpuLighting {
                ambient_light: self.gpu_ambient_light,
                ambient_tint_weight: self.ambient_tint_weight,
                ambient_tint_chroma: self.ambient_tint_chroma,
                light_step: self.gpu_light_step,
                compute_tint: self.has_colored_lights,
                lights: &self.gpu_lights,
            },
        }
    }

    fn render_tile_map_passes(
        &mut self,
        tile_map: &LegacyTileMap,
        params: &LegacyTileMapFrameParams<'_>,
        pl2: &Pl2,
        camera_world_x: f32,
        camera_world_y: f32,
        cpu_lit: bool,
    ) {
        let w = self.frame.width as i32;
        let h = self.frame.height as i32;
        let half_w = w / 2;
        let half_h = h / 2;
        let (cam_iso_x, cam_iso_y) = iso_project(camera_world_x, camera_world_y);
        let cam_ix = cam_iso_x.round() as i32;
        let cam_iy = cam_iso_y.round() as i32;

        let (min_tx, max_tx, min_ty, max_ty) = LegacyTileMap::visible_tile_bounds(
            camera_world_x,
            camera_world_y,
            self.frame.width,
            self.frame.height,
            3,
        );
        let in_view = |tx: i32, ty: i32| tx >= min_tx && tx <= max_tx && ty >= min_ty && ty <= max_ty;

        let min_cx = min_tx.div_euclid(TILE_CHUNK_SIZE);
        let max_cx = max_tx.div_euclid(TILE_CHUNK_SIZE);
        let min_cy = min_ty.div_euclid(TILE_CHUNK_SIZE);
        let max_cy = max_ty.div_euclid(TILE_CHUNK_SIZE);

        self.chunk_floors.clear();
        self.chunk_shadows.clear();
        self.chunk_lowers.clear();
        self.chunk_uppers.clear();
        self.chunk_roofs.clear();

        for cy in min_cy..=max_cy {
            for cx in min_cx..=max_cx {
                let Some(&chunk_idx) = tile_map.chunk_lookup.get(&(cx, cy)) else {
                    continue;
                };
                let chunk = &tile_map.chunks[chunk_idx as usize];
                for (ti, t) in chunk.floors.iter().enumerate() {
                    if in_view(t.placed.tile_x, t.placed.tile_y) {
                        self.chunk_floors.push(CulledTileIdx {
                            chunk_idx,
                            tile_idx: ti as u32,
                            sort_sum: t.placed.tile_x + t.placed.tile_y,
                            tile_x: t.placed.tile_x,
                        });
                    }
                }
                for (ti, t) in chunk.shadows.iter().enumerate() {
                    if in_view(t.placed.tile_x, t.placed.tile_y) {
                        self.chunk_shadows.push((chunk_idx, ti as u32));
                    }
                }
                for (ti, t) in chunk.lower_walls.iter().enumerate() {
                    if in_view(t.placed.tile_x, t.placed.tile_y) {
                        self.chunk_lowers.push(CulledTileIdx {
                            chunk_idx,
                            tile_idx: ti as u32,
                            sort_sum: t.placed.tile_x + t.placed.tile_y,
                            tile_x: t.placed.tile_x,
                        });
                    }
                }
                for (ti, t) in chunk.upper_walls.iter().enumerate() {
                    if in_view(t.placed.tile_x, t.placed.tile_y) {
                        self.chunk_uppers.push((chunk_idx, ti as u32));
                    }
                }
                for (ti, t) in chunk.roofs.iter().enumerate() {
                    if in_view(t.placed.tile_x, t.placed.tile_y) {
                        self.chunk_roofs.push(CulledTileIdx {
                            chunk_idx,
                            tile_idx: ti as u32,
                            sort_sum: t.placed.tile_x + t.placed.tile_y,
                            tile_x: t.placed.tile_x,
                        });
                    }
                }
            }
        }

        self.frame.indexed.fill(0);
        if self.has_full_bright_pixels {
            self.full_bright_bits.fill(0);
            self.has_full_bright_pixels = false;
        }
        if cpu_lit {
            self.build_lightmap_from_slice(
                params.lights,
                params.ambient_light,
                params.ambient_tint,
                camera_world_x,
                camera_world_y,
            );
        } else {
            self.prepare_gpu_lights(
                params.lights,
                params.ambient_light,
                params.ambient_tint,
                camera_world_x,
                camera_world_y,
            );
        }

        let world_to_screen = |wx: f32, wy: f32| -> (i32, i32) {
            let (ix, iy) = iso_project(wx, wy);
            (
                half_w + ix.round() as i32 - cam_ix,
                half_h + iy.round() as i32 - cam_iy,
            )
        };
        let anim_time_s = params.anim_time_s;
        let anim_fps = if params.dt1_anim_fps > 0.0 {
            params.dt1_anim_fps
        } else {
            DT1_ANIM_FPS
        };
        // Pass 2: Floors
        self.chunk_floors
            .sort_unstable_by_key(|c| (c.sort_sum, c.tile_x));
        {
            let lm_opt = cpu_lit.then_some(self.frame.lightmap.as_slice());
            for &c in &self.chunk_floors {
                let entry = &tile_map.chunks[c.chunk_idx as usize].floors[c.tile_idx as usize];
                let tile = entry.resolve_tile(anim_time_s, anim_fps);
                let (dx, dy) = world_to_screen(
                    (entry.placed.tile_x * 5) as f32,
                    (entry.placed.tile_y * 5) as f32,
                );
                let (sx, sy) = tile.screen_origin(dx, dy);
                blit_dt1_tile(
                    &mut self.frame.indexed,
                    lm_opt,
                    None,
                    None,
                    w,
                    h,
                    tile,
                    sx,
                    sy,
                    pl2,
                    LegacyBlendMode::Opaque,
                    true,
                );
            }
        }

        // Pass 3: Single-pass Shadows
        let shadow_stamp = self.next_shadow_stamp();
        for &(chunk_idx, tile_idx) in &self.chunk_shadows {
            let entry = &tile_map.chunks[chunk_idx as usize].shadows[tile_idx as usize];
            let tile = entry.resolve_tile(anim_time_s, anim_fps);
            let (dx, dy) = world_to_screen(
                (entry.placed.tile_x * 5) as f32,
                (entry.placed.tile_y * 5) as f32,
            );
            let (sx, sy) = tile.screen_origin(dx, dy);
            blit_dt1_shadow(
                &mut self.frame.indexed,
                &mut self.shadow_stamp,
                shadow_stamp,
                w,
                h,
                tile,
                sx,
                sy,
                pl2,
                self.config.blended_shadows,
            );
        }
        for actor in params.actors {
            if !actor.cast_shadow {
                continue;
            }
            let (ax, ay) = world_to_screen(actor.world_x, actor.world_y);
            if ax < -256 || ax > w + 256 || ay < -256 || ay > h + 256 {
                continue;
            }
            draw_actor_shadow(
                &mut self.frame.indexed,
                &mut self.shadow_stamp,
                shadow_stamp,
                w,
                h,
                actor,
                ax,
                ay,
                pl2,
                self.config.blended_shadows,
            );
        }

        // Pass 4a: Lower walls
        self.chunk_lowers
            .sort_unstable_by_key(|c| (c.sort_sum, c.tile_x));
        {
            let lm_opt = cpu_lit.then_some(self.frame.lightmap.as_slice());
            for &c in &self.chunk_lowers {
                let entry = &tile_map.chunks[c.chunk_idx as usize].lower_walls[c.tile_idx as usize];
                let tile = entry.resolve_tile(anim_time_s, anim_fps);
                let (dx, dy) = world_to_screen(
                    (entry.placed.tile_x * 5) as f32,
                    (entry.placed.tile_y * 5) as f32,
                );
                let (sx, sy) = tile.screen_origin(dx, dy);
                blit_dt1_tile(
                    &mut self.frame.indexed,
                    lm_opt,
                    None,
                    None,
                    w,
                    h,
                    tile,
                    sx,
                    sy,
                    pl2,
                    LegacyBlendMode::Opaque,
                    false,
                );
            }
        }

        // Pass 4b: Y-sorted upper walls, back overlays, actors, front overlays, and missiles
        self.sort_scratch.clear();
        for (idx, &(chunk_idx, tile_idx)) in self.chunk_uppers.iter().enumerate() {
            let entry = &tile_map.chunks[chunk_idx as usize].upper_walls[tile_idx as usize];
            let (_, dy) = world_to_screen(
                (entry.placed.tile_x * 5) as f32 + 2.5,
                (entry.placed.tile_y * 5) as f32 + 2.5,
            );
            self.sort_scratch.push(SortItem::UpperWall { idx, depth_y: dy });
        }
        for (idx, overlay) in params.overlays.iter().enumerate() {
            let (ox, oy) = world_to_screen(overlay.subtile[0], overlay.subtile[1]);
            if ox >= -256 && ox <= w + 256 && oy >= -256 && oy <= h + 256 {
                if overlay.pre_draw {
                    self.sort_scratch
                        .push(SortItem::BackOverlay { idx, depth_y: oy });
                } else {
                    self.sort_scratch
                        .push(SortItem::FrontOverlay { idx, depth_y: oy });
                }
            }
        }
        for (idx, actor) in params.actors.iter().enumerate() {
            let (ax, ay) = world_to_screen(actor.world_x, actor.world_y);
            if ax >= -256 && ax <= w + 256 && ay >= -256 && ay <= h + 256 {
                let item = if actor.draw_under {
                    SortItem::DrawUnderActor { idx, depth_y: ay }
                } else {
                    SortItem::Actor { idx, depth_y: ay }
                };
                self.sort_scratch.push(item);
            }
        }
        for (idx, missile) in params.missiles.iter().enumerate() {
            let (mx, my) = world_to_screen(missile.world_x, missile.world_y);
            if mx >= -256 && mx <= w + 256 && my >= -256 && my <= h + 256 {
                self.sort_scratch.push(SortItem::Missile { idx, depth_y: my });
            }
        }
        self.sort_scratch.sort_by_key(|item| item.sort_key());

        let lm_opt = cpu_lit.then_some(self.frame.lightmap.as_slice());
        let gpu_pt_light = (!cpu_lit).then_some((
            self.gpu_ambient_light,
            self.gpu_light_step,
            self.gpu_lights.as_slice(),
        ));
        let mut wrote_fb = false;
        for i in 0..self.sort_scratch.len() {
            match self.sort_scratch[i] {
                SortItem::UpperWall { idx, .. } => {
                    let (chunk_idx, tile_idx) = self.chunk_uppers[idx];
                    let entry = &tile_map.chunks[chunk_idx as usize].upper_walls[tile_idx as usize];
                    let tile = entry.resolve_tile(anim_time_s, anim_fps);
                    let (dx, dy) = world_to_screen(
                        (entry.placed.tile_x * 5) as f32,
                        (entry.placed.tile_y * 5) as f32,
                    );
                    let (sx, sy) = tile.screen_origin(dx, dy);
                    blit_dt1_tile(
                        &mut self.frame.indexed,
                        lm_opt,
                        gpu_pt_light,
                        wrote_fb.then_some(self.full_bright_bits.as_mut_slice()),
                        w,
                        h,
                        tile,
                        sx,
                        sy,
                        pl2,
                        LegacyBlendMode::Opaque,
                        false,
                    );
                }
                SortItem::BackOverlay { idx, .. } | SortItem::FrontOverlay { idx, .. } => {
                    let overlay = &params.overlays[idx];
                    let (ox, oy) = world_to_screen(overlay.subtile[0], overlay.subtile[1]);
                    if draw_overlay(
                        &mut self.frame.indexed,
                        lm_opt,
                        gpu_pt_light,
                        &mut self.full_bright_bits,
                        wrote_fb,
                        w,
                        h,
                        overlay,
                        ox + overlay.pixel_offset[0],
                        oy + overlay.pixel_offset[1],
                        pl2,
                    ) {
                        wrote_fb = true;
                    }
                }
                SortItem::DrawUnderActor { idx, .. } | SortItem::Actor { idx, .. } => {
                    let actor = &params.actors[idx];
                    let (ax, ay) = world_to_screen(actor.world_x, actor.world_y);
                    if draw_actor(
                        &mut self.frame.indexed,
                        lm_opt,
                        gpu_pt_light,
                        &mut self.full_bright_bits,
                        wrote_fb,
                        w,
                        h,
                        actor,
                        ax,
                        ay,
                        pl2,
                    ) {
                        wrote_fb = true;
                    }
                }
                SortItem::Missile { idx, .. } => {
                    let missile = &params.missiles[idx];
                    let (mx, my) = world_to_screen(missile.world_x, missile.world_y);
                    if draw_missile(
                        &mut self.frame.indexed,
                        lm_opt,
                        gpu_pt_light,
                        &mut self.full_bright_bits,
                        wrote_fb,
                        w,
                        h,
                        missile,
                        mx,
                        my - missile.z_px,
                        pl2,
                    ) {
                        wrote_fb = true;
                    }
                }
            }
        }
        self.has_full_bright_pixels = wrote_fb;

        // Pass 5: Roofs with connected-cluster indoor roof fade
        let covered_cluster = params
            .hero_pos
            .map(|focus| tile_map.covered_roof_cluster(focus))
            .unwrap_or_default();
        let cluster_alpha =
            self.update_roof_fade_state(covered_cluster, params.roof_fade_alpha, anim_time_s);
        let cluster_blend = roof_blend_for_alpha(cluster_alpha);

        self.chunk_roofs
            .sort_unstable_by_key(|c| (c.sort_sum, c.tile_x));
        let lm_opt = cpu_lit.then_some(self.frame.lightmap.as_slice());
        let roof_gpu_pt_light = (!cpu_lit && self.has_full_bright_pixels).then_some((
            self.gpu_ambient_light,
            self.gpu_light_step,
            self.gpu_lights.as_slice(),
        ));
        for &c in &self.chunk_roofs {
            let entry = &tile_map.chunks[c.chunk_idx as usize].roofs[c.tile_idx as usize];
            let blend = if self
                .active_roof_cluster
                .contains(&(entry.placed.tile_x, entry.placed.tile_y))
            {
                let Some(mode) = cluster_blend else {
                    continue;
                };
                mode
            } else {
                LegacyBlendMode::Opaque
            };
            let tile = entry.resolve_tile(anim_time_s, anim_fps);
            let (dx, dy) = world_to_screen(
                (entry.placed.tile_x * 5) as f32,
                (entry.placed.tile_y * 5) as f32,
            );
            let (sx, sy) = tile.screen_origin(dx, dy);
            blit_dt1_tile(
                &mut self.frame.indexed,
                lm_opt,
                roof_gpu_pt_light,
                self.has_full_bright_pixels
                    .then_some(self.full_bright_bits.as_mut_slice()),
                w,
                h,
                tile,
                sx,
                sy,
                pl2,
                blend,
                false,
            );
        }
    }

    /// High-throughput zero-copy render path over a spatially-chunked [`LegacyTileMap`],
    /// visiting only the 8×8-tile chunks visible in the active `640x480`/`800x600` viewport.
    #[allow(clippy::too_many_arguments)]
    pub fn render_with_tile_map(
        &mut self,
        tile_map: &LegacyTileMap,
        actors: &[LegacyActor],
        missiles: &[LegacyMissile],
        lights: &[LegacyLight],
        ambient_light: u8,
        hero_pos: Option<(f32, f32)>,
        roof_cutaway_radius_tiles: i32,
        pl2: &Pl2,
        camera_world_x: f32,
        camera_world_y: f32,
    ) -> &LegacyFrame {
        let params = LegacyTileMapFrameParams {
            actors,
            overlays: &[],
            missiles,
            lights,
            ambient_light,
            ambient_tint: [1.0, 1.0, 1.0],
            hero_pos,
            roof_cutaway_radius_tiles,
            roof_fade_alpha: None,
            anim_time_s: 0.0,
            dt1_anim_fps: DT1_ANIM_FPS,
        };
        self.render_tile_map(tile_map, &params, pl2, camera_world_x, camera_world_y)
    }

    fn resolve_palette_to_rgba(&mut self, pl2: &Pl2) {
        let rgba_table = pl2.base_palette.to_rgba_table(&self.gamma_lut);
        let apply_tint = self.has_colored_lights;
        let skip_fb = self.has_full_bright_pixels;
        let w_amb = self.ambient_tint_weight;
        let [ar, ag, ab] = self.ambient_tint_chroma;
        let has_ambient_tint = self.has_ambient_tint;
        let has_light_tints = self.has_light_tints;
        let amb_r = ar * w_amb;
        let amb_g = ag * w_amb;
        let amb_b = ab * w_amb;

        for (i, &color_idx) in self.frame.indexed.iter().enumerate() {
            let [mut r, mut g, mut b, a] = rgba_table[color_idx as usize];
            if apply_tint
                && color_idx != 0
                && (!skip_fb || ((self.full_bright_bits[i >> 5] >> (i & 31)) & 1) == 0)
            {
                let tw = if has_light_tints { self.tint_weights[i] } else { 0.0 };
                if tw > 0.0 {
                    let inv_w = 1.0 / (w_amb + tw);
                    let [tr, tg, tb] = self.tint_buf[i];
                    r = ((r as f32 * ((amb_r + tr) * inv_w)).round().clamp(0.0, 255.0)) as u8;
                    g = ((g as f32 * ((amb_g + tg) * inv_w)).round().clamp(0.0, 255.0)) as u8;
                    b = ((b as f32 * ((amb_b + tb) * inv_w)).round().clamp(0.0, 255.0)) as u8;
                } else if has_ambient_tint {
                    r = ((r as f32 * ar).round().clamp(0.0, 255.0)) as u8;
                    g = ((g as f32 * ag).round().clamp(0.0, 255.0)) as u8;
                    b = ((b as f32 * ab).round().clamp(0.0, 255.0)) as u8;
                }
            }
            let off = i * 4;
            self.frame.rgba[off] = r;
            self.frame.rgba[off + 1] = g;
            self.frame.rgba[off + 2] = b;
            self.frame.rgba[off + 3] = a;
        }
    }

    fn prepare_gpu_lights(
        &mut self,
        lights: &[LegacyLight],
        ambient_light: u8,
        ambient_tint: [f32; 3],
        cam_x: f32,
        cam_y: f32,
    ) {
        let w = self.frame.width as usize;
        let h = self.frame.height as usize;
        let max_lvl_u8 = (PL2_LIGHT_LEVELS - 1) as u8;
        let max_lvl = f32::from(max_lvl_u8);
        let ambient_u8 = ambient_light.min(max_lvl_u8);
        let ambient = f32::from(ambient_u8);

        let allow_color_tint = self.config.lighting_quality != LegacyLightingQuality::Low;
        let has_ambient_tint = allow_color_tint && is_non_neutral_tint(ambient_tint);
        let amb_chroma = [
            ambient_tint[0].clamp(0.0, 1.5),
            ambient_tint[1].clamp(0.0, 1.5),
            ambient_tint[2].clamp(0.0, 1.5),
        ];

        self.gpu_ambient_light = ambient_u8;
        self.gpu_light_step = match self.config.lighting_quality {
            LegacyLightingQuality::Low => 8,
            LegacyLightingQuality::Medium => 4,
            LegacyLightingQuality::High => 1,
        };
        self.ambient_tint_weight = (ambient / max_lvl).max(0.04);
        self.ambient_tint_chroma = if has_ambient_tint { amb_chroma } else { [1.0, 1.0, 1.0] };
        self.has_ambient_tint = has_ambient_tint;
        self.has_light_tints = false;
        self.has_colored_lights = has_ambient_tint;
        self.gpu_lights.clear();
        if lights.is_empty() {
            return;
        }

        let half_w = (w as f32) * 0.5;
        let half_h = (h as f32) * 0.5;
        let (cam_ix, cam_iy) = iso_project(cam_x, cam_y);

        let mut any_colored = false;
        for l in lights {
            if l.radius_subtiles <= 0.0 || l.intensity <= 0.0 {
                continue;
            }
            let (ix, iy) = iso_project(l.world_x, l.world_y);
            let sx = half_w + (ix - cam_ix);
            let sy = half_h + (iy - cam_iy);
            let rx = l.radius_subtiles * 22.0;
            let ry = rx * 0.5;
            if sx + rx < 0.0 || sx - rx >= w as f32 || sy + ry < 0.0 || sy - ry >= h as f32 {
                continue;
            }
            let chroma = normalize_light_chroma(l.tint_rgb);
            if (chroma[0] - 1.0).abs() > 1e-3
                || (chroma[1] - 1.0).abs() > 1e-3
                || (chroma[2] - 1.0).abs() > 1e-3
            {
                any_colored = true;
            }
            self.gpu_lights.push(GpuLegacyLight {
                pos_radius: [sx, sy, rx, 1.0 / rx],
                chroma_intensity: [chroma[0], chroma[1], chroma[2], l.intensity.clamp(0.0, 1.0)],
            });
        }
        self.has_colored_lights =
            allow_color_tint && (has_ambient_tint || (any_colored && !self.gpu_lights.is_empty()));
    }

    fn build_lightmap_from_slice(
        &mut self,
        lights: &[LegacyLight],
        ambient_light: u8,
        ambient_tint: [f32; 3],
        cam_x: f32,
        cam_y: f32,
    ) {
        let w = self.frame.width as usize;
        let h = self.frame.height as usize;
        let max_lvl_u8 = (PL2_LIGHT_LEVELS - 1) as u8;
        let max_lvl = f32::from(max_lvl_u8);
        let ambient_u8 = ambient_light.min(max_lvl_u8);
        let ambient = f32::from(ambient_u8);

        let allow_color_tint = self.config.lighting_quality != LegacyLightingQuality::Low;
        let has_ambient_tint = allow_color_tint && is_non_neutral_tint(ambient_tint);
        let amb_chroma = [
            ambient_tint[0].clamp(0.0, 1.5),
            ambient_tint[1].clamp(0.0, 1.5),
            ambient_tint[2].clamp(0.0, 1.5),
        ];

        self.frame.lightmap.fill(ambient_u8);
        self.ambient_tint_weight = (ambient / max_lvl).max(0.04);
        self.ambient_tint_chroma = if has_ambient_tint { amb_chroma } else { [1.0, 1.0, 1.0] };
        self.has_ambient_tint = has_ambient_tint;
        self.has_light_tints = false;
        self.has_colored_lights = has_ambient_tint;
        if lights.is_empty() {
            return;
        }

        let step = match self.config.lighting_quality {
            LegacyLightingQuality::Low => 8usize,
            LegacyLightingQuality::Medium => 4usize,
            LegacyLightingQuality::High => 1usize,
        };

        let half_w = (w as f32) * 0.5;
        let half_h = (h as f32) * 0.5;
        let (cam_ix, cam_iy) = iso_project(cam_x, cam_y);

        // Precompute screen-space positions, normalized RGB chroma, and cull offscreen lights.
        self.visible_lights.clear();
        let mut any_colored = false;
        for l in lights {
            if l.radius_subtiles <= 0.0 || l.intensity <= 0.0 {
                continue;
            }
            let (ix, iy) = iso_project(l.world_x, l.world_y);
            let sx = half_w + (ix - cam_ix);
            let sy = half_h + (iy - cam_iy);
            let rx = l.radius_subtiles * 22.0;
            let ry = rx * 0.5;
            if sx + rx < 0.0 || sx - rx >= w as f32 || sy + ry < 0.0 || sy - ry >= h as f32 {
                continue;
            }
            let chroma = normalize_light_chroma(l.tint_rgb);
            if (chroma[0] - 1.0).abs() > 1e-3
                || (chroma[1] - 1.0).abs() > 1e-3
                || (chroma[2] - 1.0).abs() > 1e-3
            {
                any_colored = true;
            }
            self.visible_lights
                .push((sx, sy, rx, l.intensity.clamp(0.0, 1.0), chroma));
        }
        if self.visible_lights.is_empty() {
            return;
        }

        let compute_tint = allow_color_tint && (any_colored || has_ambient_tint);
        self.has_colored_lights = compute_tint;
        self.has_light_tints = compute_tint;
        let pixels = w * h;
        if self.light_acc.len() != pixels {
            self.light_acc.resize(pixels, ambient);
        }
        self.light_acc.fill(ambient);
        if compute_tint {
            if self.tint_buf.len() != pixels {
                self.tint_buf.resize(pixels, [0.0, 0.0, 0.0]);
            }
            if self.tint_weights.len() != pixels {
                self.tint_weights.resize(pixels, 0.0);
            }
            self.tint_buf.fill([0.0, 0.0, 0.0]);
            self.tint_weights.fill(0.0);
        }

        // Rasterize each light only over its tight screen-space ellipse chord.
        if step == 1 {
            let mut dirty_min_x = w;
            let mut dirty_max_x = 0usize;
            let mut dirty_min_y = h;
            let mut dirty_max_y = 0usize;

            for i in 0..self.visible_lights.len() {
                let (lx, ly, radius, intensity, chroma) = self.visible_lights[i];
                let r_sq = radius * radius;
                let inv_r = 1.0 / radius;
                let ry = radius * 0.5;
                let min_y = ((ly - ry).floor() as isize).clamp(0, h as isize) as usize;
                let max_y = ((ly + ry).ceil() as isize).clamp(0, h as isize) as usize;
                if min_y >= max_y {
                    continue;
                }
                dirty_min_y = dirty_min_y.min(min_y);
                dirty_max_y = dirty_max_y.max(max_y);

                for y in min_y..max_y {
                    let sy = y as f32 + 0.5;
                    let dy = (sy - ly) * 2.0;
                    let dy_sq = dy * dy;
                    if dy_sq >= r_sq {
                        continue;
                    }
                    let half_dx = (r_sq - dy_sq).sqrt();
                    let x_lo = ((lx - half_dx - 0.5).floor() as isize).clamp(0, w as isize) as usize;
                    let x_hi = (((lx + half_dx - 0.5).ceil() as isize) + 1).clamp(0, w as isize) as usize;
                    if x_lo >= x_hi {
                        continue;
                    }
                    dirty_min_x = dirty_min_x.min(x_lo);
                    dirty_max_x = dirty_max_x.max(x_hi);

                    let row = y * w;
                    let light_row = &mut self.light_acc[row + x_lo..row + x_hi];
                    if compute_tint {
                        let tint_row = &mut self.tint_buf[row + x_lo..row + x_hi];
                        let weight_row = &mut self.tint_weights[row + x_lo..row + x_hi];
                        for (j, x) in (x_lo..x_hi).enumerate() {
                            let dx = (x as f32 + 0.5) - lx;
                            let dist_sq = dx * dx + dy_sq;
                            if dist_sq < r_sq {
                                let t = 1.0 - dist_sq.sqrt() * inv_r;
                                let falloff = t * t * (3.0 - 2.0 * t);
                                let weight = falloff * intensity;
                                light_row[j] = (light_row[j] + weight * max_lvl).min(max_lvl);
                                let dst_t = &mut tint_row[j];
                                dst_t[0] += chroma[0] * weight;
                                dst_t[1] += chroma[1] * weight;
                                dst_t[2] += chroma[2] * weight;
                                weight_row[j] += weight;
                            }
                        }
                    } else {
                        for (j, x) in (x_lo..x_hi).enumerate() {
                            let dx = (x as f32 + 0.5) - lx;
                            let dist_sq = dx * dx + dy_sq;
                            if dist_sq < r_sq {
                                let t = 1.0 - dist_sq.sqrt() * inv_r;
                                let falloff = t * t * (3.0 - 2.0 * t);
                                light_row[j] = (light_row[j] + falloff * intensity * max_lvl).min(max_lvl);
                            }
                        }
                    }
                }
            }

            if dirty_min_x < dirty_max_x && dirty_min_y < dirty_max_y {
                for y in dirty_min_y..dirty_max_y {
                    let row = y * w;
                    let acc_row = &self.light_acc[row + dirty_min_x..row + dirty_max_x];
                    let lm_row = &mut self.frame.lightmap[row + dirty_min_x..row + dirty_max_x];
                    for (dst, &acc) in lm_row.iter_mut().zip(acc_row.iter()) {
                        *dst = acc.round().clamp(0.0, max_lvl) as u8;
                    }
                }
            }
            return;
        }

        for i in 0..self.visible_lights.len() {
            let (lx, ly, radius, intensity, chroma) = self.visible_lights[i];
            let r_sq = radius * radius;
            let inv_r = 1.0 / radius;
            let ry = radius * 0.5;
            let min_x = (((lx - radius).floor() as isize).max(0) as usize / step) * step;
            let max_x = (((lx + radius).ceil() as isize).min(w as isize).max(0) as usize).min(w);
            let min_y = (((ly - ry).floor() as isize).max(0) as usize / step) * step;
            let max_y = (((ly + ry).ceil() as isize).min(h as isize).max(0) as usize).min(h);

            let mut y = min_y;
            while y < max_y {
                let sy = y as f32 + (step as f32) * 0.5;
                let dy = (sy - ly) * 2.0;
                let dy_sq = dy * dy;
                if dy_sq < r_sq {
                    let y_end = (y + step).min(h);
                    let mut x = min_x;
                    while x < max_x {
                        let sx = x as f32 + (step as f32) * 0.5;
                        let dx = sx - lx;
                        let dist_sq = dx * dx + dy_sq;
                        if dist_sq < r_sq {
                            let t = 1.0 - dist_sq.sqrt() * inv_r;
                            let falloff = t * t * (3.0 - 2.0 * t);
                            let weight = falloff * intensity;
                            let contrib = weight * max_lvl;
                            let x_end = (x + step).min(w);
                            for by in y..y_end {
                                let row = by * w;
                                for bx in x..x_end {
                                    let idx = row + bx;
                                    let next = (self.light_acc[idx] + contrib).min(max_lvl);
                                    self.light_acc[idx] = next;
                                    self.frame.lightmap[idx] =
                                        next.round().clamp(0.0, max_lvl) as u8;
                                    if compute_tint {
                                        let dst_t = &mut self.tint_buf[idx];
                                        dst_t[0] += chroma[0] * weight;
                                        dst_t[1] += chroma[1] * weight;
                                        dst_t[2] += chroma[2] * weight;
                                        self.tint_weights[idx] += weight;
                                    }
                                }
                            }
                        }
                        x += step;
                    }
                }
                y += step;
            }
        }
    }
}

#[inline]
fn is_non_neutral_tint(tint: [f32; 3]) -> bool {
    (tint[0] - 1.0).abs() > 1e-4
        || (tint[1] - 1.0).abs() > 1e-4
        || (tint[2] - 1.0).abs() > 1e-4
}

/// Resolves the active animation frame for a placed scene tile when its key is animated.
#[inline]
fn resolve_scene_tile<'a>(
    scene: &'a LegacyScene,
    placed: &'a PlacedDt1Tile,
    anim_fps: f32,
) -> &'a Dt1Tile {
    if !scene.animated_sequences.is_empty() {
        if let Some(seq) = scene.animated_sequences.get(&placed.tile.key()) {
            if seq.len() > 1 {
                let idx = dt1_anim_frame_index(scene.anim_time_s, anim_fps, seq.len());
                return seq[idx].tile();
            }
        }
    }
    &placed.tile
}

/// Normalizes a light's RGB color tint to unit perceptual luminance so colored radial lights
/// shift hue richly without fighting the `pal.pl2` 32-level indexed brightness curve.
#[inline]
fn normalize_light_chroma(rgb: [f32; 3]) -> [f32; 3] {
    let r = rgb[0].max(0.0);
    let g = rgb[1].max(0.0);
    let b = rgb[2].max(0.0);
    let luma = 0.299 * r + 0.587 * g + 0.114 * b;
    if luma <= 1e-4 {
        return [1.0, 1.0, 1.0];
    }
    let inv = 1.0 / luma;
    [
        (r * inv).clamp(0.30, 1.85),
        (g * inv).clamp(0.30, 1.85),
        (b * inv).clamp(0.30, 1.85),
    ]
}

/// Quantizes a smooth indoor roof opacity (`0.0..=1.0`) to classic `pal.pl2` blend modes.
#[inline]
fn roof_blend_for_alpha(alpha: f32) -> Option<LegacyBlendMode> {
    if alpha < 0.125 {
        None
    } else if alpha < 0.375 {
        Some(LegacyBlendMode::Alpha25)
    } else if alpha < 0.625 {
        Some(LegacyBlendMode::Alpha50)
    } else if alpha < 0.875 {
        Some(LegacyBlendMode::Alpha75)
    } else {
        Some(LegacyBlendMode::Opaque)
    }
}

#[inline]
fn fb_bit_is_set(bits: &[u32], idx: usize) -> bool {
    ((bits[idx >> 5] >> (idx & 31)) & 1) != 0
}

#[inline]
fn fb_bit_set(bits: &mut [u32], idx: usize) {
    bits[idx >> 5] |= 1u32 << (idx & 31);
}

#[inline]
fn fb_bit_clear(bits: &mut [u32], idx: usize) {
    bits[idx >> 5] &= !(1u32 << (idx & 31));
}

#[inline]
fn clear_fb_bit_range(bits: &mut [u32], start: usize, len: usize) {
    if len == 0 {
        return;
    }
    let mut cur = start;
    let end = start + len;
    if (cur & 31) != 0 {
        let word = cur >> 5;
        let bit0 = cur & 31;
        let take = (32 - bit0).min(end - cur);
        let mask = if take == 32 {
            u32::MAX
        } else {
            ((1u32 << take) - 1) << bit0
        };
        bits[word] &= !mask;
        cur += take;
    }
    while cur + 32 <= end {
        bits[cur >> 5] = 0;
        cur += 32;
    }
    if cur < end {
        let rem = end - cur;
        bits[cur >> 5] &= !((1u32 << rem) - 1);
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_dt1_tile(
    dst: &mut [u8],
    lightmap: Option<&[u8]>,
    gpu_point_light: Option<(u8, u32, &[GpuLegacyLight])>,
    mut full_bright_bits: Option<&mut [u32]>,
    fb_w: i32,
    fb_h: i32,
    tile: &Dt1Tile,
    dst_x: i32,
    dst_y: i32,
    pl2: &Pl2,
    blend: LegacyBlendMode,
    allow_zero_if_opaque: bool,
) {
    let tw = tile.pixel_width as i32;
    let th = tile.pixel_height as i32;
    if tw <= 0 || th <= 0 {
        return;
    }
    let y_start = (-dst_y).max(0);
    let y_end = th.min(fb_h - dst_y);
    let x_start = (-dst_x).max(0);
    let x_end = tw.min(fb_w - dst_x);
    if x_start >= x_end || y_start >= y_end {
        return;
    }

    let fb_wu = fb_w as usize;
    let twu = tw as usize;
    let skip_zero = !allow_zero_if_opaque && tile.opaque_spans.has_zero_opaque_pixel;

    match (lightmap, blend, skip_zero) {
        (None, LegacyBlendMode::Opaque, false) => {
            for sy in y_start..y_end {
                let src_row = (sy as usize) * twu;
                let dst_row = ((dst_y + sy) as usize) * fb_wu;
                for &span in tile.opaque_spans.row_spans(sy as usize) {
                    let sx0 = i32::from(span.x_start).max(x_start);
                    let sx1 = (i32::from(span.x_start) + i32::from(span.x_len)).min(x_end);
                    if sx0 >= sx1 {
                        continue;
                    }
                    let len = (sx1 - sx0) as usize;
                    let s0 = src_row + sx0 as usize;
                    let d0 = dst_row + (dst_x + sx0) as usize;
                    dst[d0..d0 + len].copy_from_slice(&tile.pixels[s0..s0 + len]);
                    if let Some(bits) = full_bright_bits.as_deref_mut() {
                        clear_fb_bit_range(bits, d0, len);
                    }
                }
            }
        }
        (None, LegacyBlendMode::Opaque, true) => {
            for sy in y_start..y_end {
                let src_row = (sy as usize) * twu;
                let dst_row = ((dst_y + sy) as usize) * fb_wu;
                for &span in tile.opaque_spans.row_spans(sy as usize) {
                    let sx0 = i32::from(span.x_start).max(x_start);
                    let sx1 = (i32::from(span.x_start) + i32::from(span.x_len)).min(x_end);
                    if sx0 >= sx1 {
                        continue;
                    }
                    let len = (sx1 - sx0) as usize;
                    let s0 = src_row + sx0 as usize;
                    let d0 = dst_row + (dst_x + sx0) as usize;
                    if let Some(bits) = full_bright_bits.as_deref_mut() {
                        for i in 0..len {
                            let raw = tile.pixels[s0 + i];
                            if raw != 0 {
                                dst[d0 + i] = raw;
                                fb_bit_clear(bits, d0 + i);
                            }
                        }
                    } else {
                        for (d, &raw) in dst[d0..d0 + len].iter_mut().zip(&tile.pixels[s0..s0 + len]) {
                            if raw != 0 {
                                *d = raw;
                            }
                        }
                    }
                }
            }
        }
        (Some(lm), LegacyBlendMode::Opaque, false) => {
            for sy in y_start..y_end {
                let src_row = (sy as usize) * twu;
                let dst_row = ((dst_y + sy) as usize) * fb_wu;
                for &span in tile.opaque_spans.row_spans(sy as usize) {
                    let sx0 = i32::from(span.x_start).max(x_start);
                    let sx1 = (i32::from(span.x_start) + i32::from(span.x_len)).min(x_end);
                    if sx0 >= sx1 {
                        continue;
                    }
                    let len = (sx1 - sx0) as usize;
                    let s0 = src_row + sx0 as usize;
                    let d0 = dst_row + (dst_x + sx0) as usize;
                    let src_slice = &tile.pixels[s0..s0 + len];
                    let lm_slice = &lm[d0..d0 + len];
                    let dst_slice = &mut dst[d0..d0 + len];
                    for i in 0..len {
                        dst_slice[i] = pl2.apply_light(src_slice[i], lm_slice[i]);
                    }
                    if let Some(bits) = full_bright_bits.as_deref_mut() {
                        clear_fb_bit_range(bits, d0, len);
                    }
                }
            }
        }
        (Some(lm), LegacyBlendMode::Opaque, true) => {
            for sy in y_start..y_end {
                let src_row = (sy as usize) * twu;
                let dst_row = ((dst_y + sy) as usize) * fb_wu;
                for &span in tile.opaque_spans.row_spans(sy as usize) {
                    let sx0 = i32::from(span.x_start).max(x_start);
                    let sx1 = (i32::from(span.x_start) + i32::from(span.x_len)).min(x_end);
                    if sx0 >= sx1 {
                        continue;
                    }
                    let len = (sx1 - sx0) as usize;
                    let s0 = src_row + sx0 as usize;
                    let d0 = dst_row + (dst_x + sx0) as usize;
                    let src_slice = &tile.pixels[s0..s0 + len];
                    let lm_slice = &lm[d0..d0 + len];
                    let dst_slice = &mut dst[d0..d0 + len];
                    if let Some(bits) = full_bright_bits.as_deref_mut() {
                        for i in 0..len {
                            let raw = src_slice[i];
                            if raw != 0 {
                                dst_slice[i] = pl2.apply_light(raw, lm_slice[i]);
                                fb_bit_clear(bits, d0 + i);
                            }
                        }
                    } else {
                        for i in 0..len {
                            let raw = src_slice[i];
                            if raw != 0 {
                                dst_slice[i] = pl2.apply_light(raw, lm_slice[i]);
                            }
                        }
                    }
                }
            }
        }
        (None, non_opaque, _) => {
            for sy in y_start..y_end {
                let src_row = (sy as usize) * twu;
                let py = (dst_y + sy) as u32;
                let dst_row = (py as usize) * fb_wu;
                for &span in tile.opaque_spans.row_spans(sy as usize) {
                    let sx0 = i32::from(span.x_start).max(x_start);
                    let sx1 = (i32::from(span.x_start) + i32::from(span.x_len)).min(x_end);
                    if sx0 >= sx1 {
                        continue;
                    }
                    let len = (sx1 - sx0) as usize;
                    let s0 = src_row + sx0 as usize;
                    let d0 = dst_row + (dst_x + sx0) as usize;
                    if let (Some(bits), Some((ambient, step, lights))) =
                        (full_bright_bits.as_deref(), gpu_point_light)
                    {
                        let px0 = (dst_x + sx0) as u32;
                        for i in 0..len {
                            let raw = tile.pixels[s0 + i];
                            if skip_zero && raw == 0 {
                                continue;
                            }
                            let d_idx = d0 + i;
                            let src_val = if fb_bit_is_set(bits, d_idx) {
                                let lvl = eval_gpu_light_level_at(
                                    px0 + i as u32,
                                    py,
                                    ambient,
                                    step,
                                    lights,
                                );
                                pl2.apply_light(raw, lvl)
                            } else {
                                raw
                            };
                            dst[d_idx] = blend_pixel(pl2, non_opaque, src_val, dst[d_idx]);
                        }
                    } else {
                        for (d, &raw) in dst[d0..d0 + len].iter_mut().zip(&tile.pixels[s0..s0 + len]) {
                            if skip_zero && raw == 0 {
                                continue;
                            }
                            *d = blend_pixel(pl2, non_opaque, raw, *d);
                        }
                    }
                }
            }
        }
        (Some(lm), non_opaque, _) => {
            for sy in y_start..y_end {
                let src_row = (sy as usize) * twu;
                let dst_row = ((dst_y + sy) as usize) * fb_wu;
                for &span in tile.opaque_spans.row_spans(sy as usize) {
                    let sx0 = i32::from(span.x_start).max(x_start);
                    let sx1 = (i32::from(span.x_start) + i32::from(span.x_len)).min(x_end);
                    if sx0 >= sx1 {
                        continue;
                    }
                    let len = (sx1 - sx0) as usize;
                    let s0 = src_row + sx0 as usize;
                    let d0 = dst_row + (dst_x + sx0) as usize;
                    let src_slice = &tile.pixels[s0..s0 + len];
                    let lm_slice = &lm[d0..d0 + len];
                    let dst_slice = &mut dst[d0..d0 + len];
                    for i in 0..len {
                        let raw = src_slice[i];
                        if skip_zero && raw == 0 {
                            continue;
                        }
                        let lit = pl2.apply_light(raw, lm_slice[i]);
                        dst_slice[i] = blend_pixel(pl2, non_opaque, lit, dst_slice[i]);
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_dt1_shadow(
    dst: &mut [u8],
    shadow_stamp: &mut [u16],
    stamp: u16,
    fb_w: i32,
    fb_h: i32,
    tile: &Dt1Tile,
    dst_x: i32,
    dst_y: i32,
    pl2: &Pl2,
    blended_shadows: bool,
) {
    let tw = tile.pixel_width as i32;
    let th = tile.pixel_height as i32;
    if tw <= 0 || th <= 0 {
        return;
    }
    let y_start = (-dst_y).max(0);
    let y_end = th.min(fb_h - dst_y);
    let x_start = (-dst_x).max(0);
    let x_end = tw.min(fb_w - dst_x);
    if x_start >= x_end || y_start >= y_end {
        return;
    }

    let fb_wu = fb_w as usize;
    let twu = tw as usize;
    let skip_zero = tile.opaque_spans.has_zero_opaque_pixel;
    for sy in y_start..y_end {
        let src_row = (sy as usize) * twu;
        let py = dst_y + sy;
        let dst_row = (py as usize) * fb_wu;
        for &span in tile.opaque_spans.row_spans(sy as usize) {
            let sx0 = i32::from(span.x_start).max(x_start);
            let sx1 = (i32::from(span.x_start) + i32::from(span.x_len)).min(x_end);
            if sx0 >= sx1 {
                continue;
            }
            for sx in sx0..sx1 {
                if skip_zero && tile.pixels[src_row + sx as usize] == 0 {
                    continue;
                }
                let px = dst_x + sx;
                let d_idx = dst_row + px as usize;
                if shadow_stamp[d_idx] == stamp {
                    continue;
                }
                shadow_stamp[d_idx] = stamp;
                if blended_shadows {
                    dst[d_idx] = pl2.darken(dst[d_idx]);
                } else if ((px + py) & 1) == 0 {
                    dst[d_idx] = 0;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_actor_shadow(
    dst: &mut [u8],
    shadow_stamp: &mut [u16],
    stamp: u16,
    fb_w: i32,
    fb_h: i32,
    actor: &LegacyActor,
    anchor_x: i32,
    anchor_y: i32,
    pl2: &Pl2,
    blended_shadows: bool,
) {
    match &actor.sprite {
        LegacyActorSprite::Composite {
            actor: comp,
            direction,
            frame,
        } => {
            for layer in comp.ordered_layers(*direction, *frame) {
                if !layer.layer.shadow {
                    continue;
                }
                blit_projected_shadow(
                    dst,
                    shadow_stamp,
                    stamp,
                    fb_w,
                    fb_h,
                    &layer.frame.pixels,
                    layer.frame.width as i32,
                    layer.frame.height as i32,
                    layer.frame.offset_x,
                    layer.frame.offset_y,
                    anchor_x,
                    anchor_y,
                    pl2,
                    blended_shadows,
                );
            }
        }
        LegacyActorSprite::Dc6 {
            sprite,
            direction,
            frame,
            ..
        } => {
            if let Some(f) = sprite.frame(*direction, *frame) {
                let (ox, oy) = f.draw_origin();
                blit_projected_shadow(
                    dst,
                    shadow_stamp,
                    stamp,
                    fb_w,
                    fb_h,
                    &f.pixels,
                    f.width as i32,
                    f.height as i32,
                    ox,
                    oy,
                    anchor_x,
                    anchor_y,
                    pl2,
                    blended_shadows,
                );
            }
        }
        LegacyActorSprite::Dcc {
            sprite,
            direction,
            frame,
            ..
        } => {
            if let Some(f) = sprite.frame(*direction, *frame) {
                blit_projected_shadow(
                    dst,
                    shadow_stamp,
                    stamp,
                    fb_w,
                    fb_h,
                    &f.pixels,
                    f.width as i32,
                    f.height as i32,
                    f.offset_x,
                    f.offset_y,
                    anchor_x,
                    anchor_y,
                    pl2,
                    blended_shadows,
                );
            }
        }
    }
}

/// Projects a classic Diablo II skewed ground shadow (compressed vertically to 50%
/// and sheared diagonally to the top-right from the unit's feet at `(anchor_x, anchor_y)`),
/// using `shadow_stamp` so overlapping layers or squashed rows darken each pixel at most once.
#[allow(clippy::too_many_arguments)]
fn blit_projected_shadow(
    dst: &mut [u8],
    shadow_stamp: &mut [u16],
    stamp: u16,
    fb_w: i32,
    fb_h: i32,
    pixels: &[u8],
    sw: i32,
    sh: i32,
    offset_x: i32,
    offset_y: i32,
    anchor_x: i32,
    anchor_y: i32,
    pl2: &Pl2,
    blended_shadows: bool,
) {
    if sw <= 0 || sh <= 0 {
        return;
    }
    let fb_wu = fb_w as usize;
    let swu = sw as usize;
    for sy in 0..sh {
        let rel_y = offset_y + sy;
        // Squash Y toward feet (`rel_y / 2`) and shear X right for higher pixels (`-rel_y / 2`).
        let py = anchor_y + (rel_y / 2);
        if py < 0 || py >= fb_h {
            continue;
        }
        let shear_x = -rel_y / 2;
        let src_row = (sy as usize) * swu;
        let dst_row = (py as usize) * fb_wu;
        for sx in 0..sw {
            if pixels[src_row + sx as usize] == 0 {
                continue;
            }
            let px = anchor_x + offset_x + sx + shear_x;
            if px < 0 || px >= fb_w {
                continue;
            }
            let d_idx = dst_row + px as usize;
            if shadow_stamp[d_idx] == stamp {
                continue;
            }
            shadow_stamp[d_idx] = stamp;
            if blended_shadows {
                dst[d_idx] = pl2.darken(dst[d_idx]);
            } else if ((px + py) & 1) == 0 {
                dst[d_idx] = 0;
            }
        }
    }
}

#[inline]
fn eval_gpu_light_level_at(
    px: u32,
    py: u32,
    ambient_light: u8,
    step: u32,
    lights: &[GpuLegacyLight],
) -> u8 {
    let mut light_acc = f32::from(ambient_light.min((PL2_LIGHT_LEVELS - 1) as u8));
    if !lights.is_empty() {
        let step = step.max(1);
        let sx = ((px / step) * step) as f32 + (step as f32) * 0.5;
        let sy = ((py / step) * step) as f32 + (step as f32) * 0.5;
        for l in lights {
            let dx = sx - l.pos_radius[0];
            let dy = (sy - l.pos_radius[1]) * 2.0;
            let dist_sq = dx * dx + dy * dy;
            let r = l.pos_radius[2];
            if dist_sq < r * r {
                let t = 1.0 - dist_sq.sqrt() * l.pos_radius[3];
                let falloff = t * t * (3.0 - 2.0 * t);
                light_acc = (light_acc + falloff * l.chroma_intensity[3] * 31.0).min(31.0);
            }
        }
    }
    light_acc.round().clamp(0.0, 31.0) as u8
}

#[allow(clippy::too_many_arguments)]
fn draw_overlay(
    dst: &mut [u8],
    lightmap: Option<&[u8]>,
    gpu_point_light: Option<(u8, u32, &[GpuLegacyLight])>,
    full_bright_bits: &mut [u32],
    has_prior_fb: bool,
    fb_w: i32,
    fb_h: i32,
    overlay: &LegacyOverlaySprite,
    anchor_x: i32,
    anchor_y: i32,
    pl2: &Pl2,
) -> bool {
    let full_bright = matches!(
        overlay.blend,
        LegacyBlendMode::Additive | LegacyBlendMode::MaxComponent
    );
    let mut mask = (full_bright || has_prior_fb).then_some(full_bright_bits);
    match &overlay.sprite {
        LegacyActorSprite::Composite {
            actor: comp,
            direction,
            frame,
        } => {
            for layer in comp.ordered_layers(*direction, *frame) {
                blit_indexed_sprite(
                    dst,
                    lightmap,
                    gpu_point_light,
                    mask.as_deref_mut(),
                    fb_w,
                    fb_h,
                    &layer.frame.pixels,
                    layer.frame.width as i32,
                    layer.frame.height as i32,
                    anchor_x + layer.frame.offset_x,
                    anchor_y + layer.frame.offset_y,
                    pl2,
                    layer.palshift,
                    None,
                    overlay.blend,
                    false,
                    full_bright,
                );
            }
        }
        LegacyActorSprite::Dc6 {
            sprite,
            direction,
            frame,
            palshift,
            ..
        } => {
            if let Some(f) = sprite.frame(*direction, *frame) {
                blit_sprite_frame(
                    dst,
                    lightmap,
                    gpu_point_light,
                    mask.as_deref_mut(),
                    fb_w,
                    fb_h,
                    LegacySpriteFrame::Dc6(f),
                    anchor_x,
                    anchor_y,
                    pl2,
                    palshift.as_ref(),
                    None,
                    overlay.blend,
                    false,
                    full_bright,
                );
            }
        }
        LegacyActorSprite::Dcc {
            sprite,
            direction,
            frame,
            palshift,
            ..
        } => {
            if let Some(f) = sprite.frame(*direction, *frame) {
                blit_sprite_frame(
                    dst,
                    lightmap,
                    gpu_point_light,
                    mask.as_deref_mut(),
                    fb_w,
                    fb_h,
                    LegacySpriteFrame::Dcc(f),
                    anchor_x,
                    anchor_y,
                    pl2,
                    palshift.as_ref(),
                    None,
                    overlay.blend,
                    false,
                    full_bright,
                );
            }
        }
    }
    full_bright
}

#[allow(clippy::too_many_arguments)]
fn draw_actor(
    dst: &mut [u8],
    lightmap: Option<&[u8]>,
    gpu_point_light: Option<(u8, u32, &[GpuLegacyLight])>,
    full_bright_bits: &mut [u32],
    has_prior_fb: bool,
    fb_w: i32,
    fb_h: i32,
    actor: &LegacyActor,
    anchor_x: i32,
    anchor_y: i32,
    pl2: &Pl2,
) -> bool {
    let color_map = actor.color_map.as_ref();
    let mut mask = (actor.selected || has_prior_fb).then_some(full_bright_bits);
    match &actor.sprite {
        LegacyActorSprite::Composite {
            actor: comp,
            direction,
            frame,
        } => {
            for layer in comp.ordered_layers(*direction, *frame) {
                let blend = LegacyBlendMode::from_cof_effect(layer.layer.draw_effect());
                blit_indexed_sprite(
                    dst,
                    lightmap,
                    gpu_point_light,
                    mask.as_deref_mut(),
                    fb_w,
                    fb_h,
                    &layer.frame.pixels,
                    layer.frame.width as i32,
                    layer.frame.height as i32,
                    anchor_x + layer.frame.offset_x,
                    anchor_y + layer.frame.offset_y,
                    pl2,
                    layer.palshift,
                    color_map,
                    blend,
                    actor.selected,
                    false,
                );
            }
        }
        LegacyActorSprite::Dc6 {
            sprite,
            direction,
            frame,
            palshift,
            blend,
        } => {
            if let Some(f) = sprite.frame(*direction, *frame) {
                blit_sprite_frame(
                    dst,
                    lightmap,
                    gpu_point_light,
                    mask.as_deref_mut(),
                    fb_w,
                    fb_h,
                    LegacySpriteFrame::Dc6(f),
                    anchor_x,
                    anchor_y,
                    pl2,
                    palshift.as_ref(),
                    color_map,
                    *blend,
                    actor.selected,
                    false,
                );
            }
        }
        LegacyActorSprite::Dcc {
            sprite,
            direction,
            frame,
            palshift,
            blend,
        } => {
            if let Some(f) = sprite.frame(*direction, *frame) {
                blit_sprite_frame(
                    dst,
                    lightmap,
                    gpu_point_light,
                    mask.as_deref_mut(),
                    fb_w,
                    fb_h,
                    LegacySpriteFrame::Dcc(f),
                    anchor_x,
                    anchor_y,
                    pl2,
                    palshift.as_ref(),
                    color_map,
                    *blend,
                    actor.selected,
                    false,
                );
            }
        }
    }
    actor.selected
}

#[allow(clippy::too_many_arguments)]
fn draw_missile(
    dst: &mut [u8],
    lightmap: Option<&[u8]>,
    gpu_point_light: Option<(u8, u32, &[GpuLegacyLight])>,
    full_bright_bits: &mut [u32],
    has_prior_fb: bool,
    fb_w: i32,
    fb_h: i32,
    missile: &LegacyMissile,
    anchor_x: i32,
    anchor_y: i32,
    pl2: &Pl2,
) -> bool {
    let mut mask = (missile.full_bright || has_prior_fb).then_some(full_bright_bits);
    let frame = match &missile.sprite {
        LegacyMissileSprite::Dc6 {
            sprite,
            direction,
            frame,
        } => sprite.frame(*direction, *frame).map(LegacySpriteFrame::Dc6),
        LegacyMissileSprite::Dcc {
            sprite,
            direction,
            frame,
        } => sprite.frame(*direction, *frame).map(LegacySpriteFrame::Dcc),
    };
    if let Some(frame) = frame {
        blit_sprite_frame(
            dst,
            lightmap,
            gpu_point_light,
            mask.as_deref_mut(),
            fb_w,
            fb_h,
            frame,
            anchor_x,
            anchor_y,
            pl2,
            None,
            None,
            missile.blend,
            false,
            missile.full_bright,
        );
    }
    missile.full_bright
}

#[allow(clippy::too_many_arguments)]
fn blit_sprite_frame(
    dst: &mut [u8],
    lightmap: Option<&[u8]>,
    gpu_point_light: Option<(u8, u32, &[GpuLegacyLight])>,
    full_bright_bits: Option<&mut [u32]>,
    fb_w: i32,
    fb_h: i32,
    frame: LegacySpriteFrame<'_>,
    anchor_x: i32,
    anchor_y: i32,
    pl2: &Pl2,
    palshift: Option<&LayerPalShift>,
    color_map: Option<&[u8; 256]>,
    blend: LegacyBlendMode,
    selected: bool,
    full_bright: bool,
) {
    let (w, h) = frame.dimensions();
    let (ox, oy) = frame.draw_origin();
    blit_indexed_sprite(
        dst,
        lightmap,
        gpu_point_light,
        full_bright_bits,
        fb_w,
        fb_h,
        frame.pixels(),
        w as i32,
        h as i32,
        anchor_x + ox,
        anchor_y + oy,
        pl2,
        palshift,
        color_map,
        blend,
        selected,
        full_bright,
    );
}

#[allow(clippy::too_many_arguments)]
fn blit_indexed_sprite(
    dst: &mut [u8],
    lightmap: Option<&[u8]>,
    gpu_point_light: Option<(u8, u32, &[GpuLegacyLight])>,
    mut full_bright_bits: Option<&mut [u32]>,
    fb_w: i32,
    fb_h: i32,
    pixels: &[u8],
    sw: i32,
    sh: i32,
    dst_x: i32,
    dst_y: i32,
    pl2: &Pl2,
    palshift: Option<&LayerPalShift>,
    color_map: Option<&[u8; 256]>,
    blend: LegacyBlendMode,
    selected: bool,
    full_bright: bool,
) {
    if sw <= 0 || sh <= 0 {
        return;
    }
    let y_start = (-dst_y).max(0);
    let y_end = sh.min(fb_h - dst_y);
    let x_start = (-dst_x).max(0);
    let x_end = sw.min(fb_w - dst_x);
    if x_start >= x_end || y_start >= y_end {
        return;
    }

    let fb_wu = fb_w as usize;
    let swu = sw as usize;
    let is_opaque = blend == LegacyBlendMode::Opaque;
    let is_prelit = full_bright || selected;
    for sy in y_start..y_end {
        let src_row = (sy as usize) * swu;
        let py = (dst_y + sy) as u32;
        let dst_row = (py as usize) * fb_wu;
        for sx in x_start..x_end {
            let mut color = pixels[src_row + sx as usize];
            if color == 0 {
                continue;
            }
            if let Some(ps) = palshift {
                color = ps.palshift.remap(ps.table_index, color);
            }
            if let Some(cmap) = color_map {
                color = cmap[color as usize];
            }
            let px = (dst_x + sx) as u32;
            let d_idx = dst_row + px as usize;
            if selected {
                color = pl2.highlight_selected(color);
            } else if !full_bright {
                if let Some(lm) = lightmap {
                    color = pl2.apply_light(color, lm[d_idx]);
                }
            }
            if is_opaque {
                dst[d_idx] = color;
                if let Some(bits) = full_bright_bits.as_deref_mut() {
                    if is_prelit {
                        fb_bit_set(bits, d_idx);
                    } else {
                        fb_bit_clear(bits, d_idx);
                    }
                }
            } else {
                let bg_already_lit = full_bright_bits
                    .as_deref()
                    .is_some_and(|bits| fb_bit_is_set(bits, d_idx));
                let mut bg = dst[d_idx];
                if is_prelit {
                    if lightmap.is_none() && !bg_already_lit {
                        if let Some((ambient, step, lights)) = gpu_point_light {
                            let lvl = eval_gpu_light_level_at(px, py, ambient, step, lights);
                            bg = pl2.apply_light(bg, lvl);
                        }
                    }
                    dst[d_idx] = blend_pixel(pl2, blend, color, bg);
                    if let Some(bits) = full_bright_bits.as_deref_mut() {
                        fb_bit_set(bits, d_idx);
                    }
                } else {
                    if lightmap.is_none() && bg_already_lit {
                        if let Some((ambient, step, lights)) = gpu_point_light {
                            let lvl = eval_gpu_light_level_at(px, py, ambient, step, lights);
                            color = pl2.apply_light(color, lvl);
                        }
                    }
                    dst[d_idx] = blend_pixel(pl2, blend, color, bg);
                }
            }
        }
    }
}

#[inline]
fn blend_pixel(pl2: &Pl2, mode: LegacyBlendMode, src: u8, dst: u8) -> u8 {
    match mode {
        LegacyBlendMode::Opaque => src,
        LegacyBlendMode::Alpha25 => pl2.blend_alpha(0, src, dst),
        LegacyBlendMode::Alpha50 => pl2.blend_alpha(1, src, dst),
        LegacyBlendMode::Alpha75 => pl2.blend_alpha(2, src, dst),
        LegacyBlendMode::Additive => pl2.blend_additive(src, dst),
        LegacyBlendMode::Multiplicative => pl2.blend_multiplicative(src, dst),
        LegacyBlendMode::MaxComponent => pl2.blend_max(src, dst),
        LegacyBlendMode::Darken => pl2.darken(dst),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blit::{
        apply_emulation_curve, build_palette_lut_rgba, eval_gpu_resolve_texel, LegacyEmulation,
    };
    use crate::dcc::DccDirection;
    use crate::dt1::Dt1;
    use crate::palette::Palette;

    fn solid_dc6(w: u32, h: u32, ox: i32, oy: i32, flip: bool, color: u8) -> Arc<Dc6> {
        Arc::new(Dc6 {
            version: 6,
            flags: 1,
            encoding: 0,
            termination: [0xEE; 4],
            directions: 1,
            frames_per_direction: 1,
            frames: vec![Dc6Frame {
                flip,
                width: w,
                height: h,
                offset_x: ox,
                offset_y: oy,
                pixels: vec![color; (w * h) as usize],
            }],
        })
    }

    fn solid_dcc(w: u32, h: u32, ox: i32, oy: i32, color: u8) -> Arc<Dcc> {
        Arc::new(Dcc {
            version: 6,
            frames_per_direction: 1,
            directions: vec![DccDirection {
                compression_flag: 0,
                box_min_x: ox,
                box_min_y: oy,
                box_width: w,
                box_height: h,
                frames: vec![DccFrame {
                    width: w,
                    height: h,
                    offset_x: ox,
                    offset_y: oy,
                    bottom_up: false,
                    pixels: vec![color; (w * h) as usize],
                }],
            }],
        })
    }

    #[test]
    fn effective_size_preserves_4x3_pillarbox_and_widens_widescreen() {
        for dst in [(1920, 1080), (1280, 720), (800, 450), (2560, 1080), (3840, 1080)] {
            assert_eq!(
                LegacyResolution::Res800x600.effective_size(dst, LegacyAspectMode::Pillarbox4x3),
                (800, 600)
            );
            assert_eq!(
                LegacyResolution::Res640x480.effective_size(dst, LegacyAspectMode::Pillarbox4x3),
                (640, 480)
            );
            assert_eq!(
                LegacyResolution::Res800x600.effective_size(dst, LegacyAspectMode::WidescreenFit),
                (1066, 600),
                "800x600 at {dst:?}"
            );
            assert_eq!(
                LegacyResolution::Res640x480.effective_size(dst, LegacyAspectMode::WidescreenFit),
                (853, 480),
                "640x480 at {dst:?}"
            );
        }

        for dst in [(1920, 1200), (1600, 1000)] {
            assert_eq!(
                LegacyResolution::Res800x600.effective_size(dst, LegacyAspectMode::WidescreenFit),
                (960, 600),
                "800x600 16:10 at {dst:?}"
            );
            assert_eq!(
                LegacyResolution::Res640x480.effective_size(dst, LegacyAspectMode::WidescreenFit),
                (768, 480),
                "640x480 16:10 at {dst:?}"
            );
        }

        for dst in [(1024, 768), (800, 600), (1080, 1920), (1920, 0), (0, 1080)] {
            assert_eq!(
                LegacyResolution::Res800x600.effective_size(dst, LegacyAspectMode::WidescreenFit),
                (800, 600),
                "800x600 narrow/zero at {dst:?}"
            );
            assert_eq!(
                LegacyResolution::Res640x480.effective_size(dst, LegacyAspectMode::WidescreenFit),
                (640, 480),
                "640x480 narrow/zero at {dst:?}"
            );
        }

        let mut renderer = LegacyRenderer::new(LegacyRenderConfig::default());
        assert_eq!(renderer.dimensions(), (800, 600));
        assert_eq!(
            renderer.set_effective_resolution((1920, 1080), LegacyAspectMode::WidescreenFit),
            (1066, 600)
        );
        assert_eq!(renderer.dimensions(), (1066, 600));
        assert_eq!(renderer.frame().rgba.len(), 1066 * 600 * 4);
        // Updating non-resolution config preserves widened widescreen dimensions.
        let mut cfg = renderer.config();
        cfg.gamma = 140;
        renderer.set_config(cfg);
        assert_eq!(renderer.dimensions(), (1066, 600));

        cfg.resolution = LegacyResolution::Res640x480;
        renderer.set_config(cfg);
        assert_eq!(
            renderer.set_effective_resolution((1920, 1080), LegacyAspectMode::WidescreenFit),
            (853, 480)
        );
        assert_eq!(renderer.dimensions(), (853, 480));
        assert_eq!(renderer.frame().rgba.len(), 853 * 480 * 4);
    }

    #[test]
    fn viewport_present_rect_logical_ref_and_world_roundtrip() {
        let vp_4x3 = LegacyViewport::new(
            (800, 600),
            (1920, 1080),
            LegacyAspectMode::Pillarbox4x3,
            (100.0, 50.0),
        );
        let rect_4x3 = vp_4x3.present_rect();
        assert!((rect_4x3[0] - 240.0).abs() < 1e-3);
        assert!(rect_4x3[1].abs() < 1e-3);
        assert!((rect_4x3[2] - 1440.0).abs() < 1e-3);
        assert!((rect_4x3[3] - 1080.0).abs() < 1e-3);
        assert_eq!(vp_4x3.logical_ref_size(), [800.0, 600.0]);
        assert!(vp_4x3.screen_to_legacy_px(100.0, 540.0).is_none());

        let vp_1066 = LegacyViewport::new(
            LegacyResolution::Res800x600.effective_size((1920, 1080), LegacyAspectMode::WidescreenFit),
            (1920, 1080),
            LegacyAspectMode::WidescreenFit,
            (100.0, 50.0),
        );
        let vp_853 = LegacyViewport::new(
            LegacyResolution::Res640x480.effective_size((1920, 1080), LegacyAspectMode::WidescreenFit),
            (1920, 1080),
            LegacyAspectMode::WidescreenFit,
            (100.0, 50.0),
        );
        let vp_960 = LegacyViewport::new(
            LegacyResolution::Res800x600.effective_size((1920, 1200), LegacyAspectMode::WidescreenFit),
            (1920, 1200),
            LegacyAspectMode::WidescreenFit,
            (100.0, 50.0),
        );
        let vp_ultrawide = LegacyViewport::new(
            LegacyResolution::Res800x600.effective_size((2560, 1080), LegacyAspectMode::WidescreenFit),
            (2560, 1080),
            LegacyAspectMode::WidescreenFit,
            (100.0, 50.0),
        );
        let rect_ultra = vp_ultrawide.present_rect();
        assert!(rect_ultra[0] > 300.0 && rect_ultra[1].abs() < 1e-3);
        assert!(vp_ultrawide.screen_to_legacy_px(100.0, 540.0).is_none());
        assert_eq!(vp_960.present_rect(), [0.0, 0.0, 1920.0, 1200.0]);

        for vp in [vp_4x3, vp_1066, vp_853, vp_960, vp_ultrawide] {
            let rect = vp.present_rect();
            let src_aspect = vp.src_size.0 as f32 / vp.src_size.1 as f32;
            assert!(((rect[2] / rect[3]) - src_aspect).abs() < 1e-4);
            assert_eq!(vp.logical_ref_size(), [vp.src_size.0 as f32, vp.src_size.1 as f32]);

            let (cx, cy) = vp.world_to_screen(100.0, 50.0);
            assert!((cx - vp.dst_size.0 as f32 * 0.5).abs() < 1e-3);
            assert!((cy - vp.dst_size.1 as f32 * 0.5).abs() < 1e-3);
            for (wx, wy) in [(100.0, 50.0), (108.5, 46.25), (92.0, 55.5)] {
                let (sx, sy) = vp.world_to_screen(wx, wy);
                let (rwx, rwy) = vp.screen_to_world(sx, sy).expect("in viewport");
                assert!((rwx - wx).abs() < 1e-3 && (rwy - wy).abs() < 1e-3);
                let (lx, ly) = vp.screen_to_legacy_px(sx, sy).expect("in legacy px");
                let (rsx, rsy) = vp.legacy_px_to_screen(lx, ly);
                assert!((rsx - sx).abs() < 1e-3 && (rsy - sy).abs() < 1e-3);
            }
            let box_rect = vp.world_box_to_screen(100.0, 50.0, [-10, -20, 10, 0]);
            assert!((box_rect[2] - box_rect[3]).abs() < 1e-2);
        }
    }

    #[test]
    fn widescreen_1066x600_renders_bottom_left_and_bottom_right_corner_tiles() {
        let mut floor_pixels = vec![0u8; 160 * 80];
        let mut floor_mask = vec![0u8; 160 * 80];
        for y in 0..80i32 {
            for x in 0..160i32 {
                if (2 * x - 159).abs() + 2 * (2 * y - 79).abs() <= 160 {
                    let idx = (y as usize) * 160 + (x as usize);
                    floor_pixels[idx] = 96;
                    floor_mask[idx] = 1;
                }
            }
        }
        let floor_spans = Dt1Tile::opaque_spans_from_mask(160, 80, &floor_pixels, &floor_mask);
        let floor_tile = Dt1Tile {
            direction: 0,
            roof_height: 0,
            sound: 0,
            animated: false,
            height: 80,
            width: 160,
            orientation: 0,
            main_index: 1,
            sub_index: 1,
            rarity: 1,
            subtile_flags: [0; 25],
            blocks: Vec::new(),
            origin_x: 0,
            origin_y: 0,
            pixel_width: 160,
            pixel_height: 80,
            pixels: floor_pixels,
            opaque_mask: floor_mask,
            opaque_spans: floor_spans,
        };
        let wall_pixels = vec![180; 160 * 120];
        let wall_mask = vec![1; 160 * 120];
        let wall_spans = Dt1Tile::opaque_spans_from_mask(160, 120, &wall_pixels, &wall_mask);
        let wall_tile = Dt1Tile {
            direction: 0,
            roof_height: 0,
            sound: 0,
            animated: false,
            height: 120,
            width: 160,
            orientation: 1,
            main_index: 1,
            sub_index: 1,
            rarity: 1,
            subtile_flags: [0; 25],
            blocks: Vec::new(),
            origin_x: 0,
            origin_y: -120,
            pixel_width: 160,
            pixel_height: 120,
            pixels: wall_pixels,
            opaque_mask: wall_mask,
            opaque_spans: wall_spans,
        };

        let mut lib = Dt1Library::new();
        lib.add_dt1(Arc::new(Dt1 {
            version: (7, 6),
            tiles: vec![floor_tile, wall_tile],
        }));

        let cam_x = 200.0f32;
        let cam_y = 200.0f32;
        let (min_tx, max_tx, min_ty, max_ty) =
            LegacyTileMap::visible_tile_bounds(cam_x, cam_y, 1066, 600, 0);
        let mut tile_map = LegacyTileMap::new();
        let packed = (1u32 << 20) | (1u32 << 8) | 0x01;
        for ty in (min_ty - 2)..=(max_ty + 2) {
            for tx in (min_tx - 2)..=(max_tx + 2) {
                tile_map.add_packed_tile(tx, ty, 0, packed, &lib, 0);
            }
        }

        // Verify a tile anchored below ScreenSizeY (y = 635) stays inside zero-margin visible_tile_bounds.
        let (cam_ix, cam_iy) = iso_project(cam_x, cam_y);
        for probe_x in [-533.0f32, 533.0f32] {
            let (sx, sy) = iso_unproject(cam_ix + probe_x, cam_iy + 335.0);
            let tx = (sx / 5.0).floor() as i32;
            let ty = (sy / 5.0).floor() as i32;
            assert!(
                tx >= min_tx && tx <= max_tx && ty >= min_ty && ty <= max_ty,
                "bottom corner tile ({tx}, {ty}) at x={probe_x} clipped by visible_tile_bounds"
            );
            tile_map.add_packed_tile(tx, ty, 1, packed, &lib, 0);
        }

        let pl2 = Pl2::synthetic_from_palette(Palette::grayscale());
        let mut renderer = LegacyRenderer::new(LegacyRenderConfig {
            resolution: LegacyResolution::Res800x600,
            lighting_quality: LegacyLightingQuality::Low,
            gamma: 100,
            contrast: 100,
            ..LegacyRenderConfig::default()
        });
        assert_eq!(
            renderer.set_effective_resolution((1920, 1080), LegacyAspectMode::WidescreenFit),
            (1066, 600)
        );
        let frame = renderer.render_tile_map(
            &tile_map,
            &LegacyTileMapFrameParams {
                ambient_light: 31,
                ..LegacyTileMapFrameParams::default()
            },
            &pl2,
            cam_x,
            cam_y,
        );
        assert_eq!((frame.width, frame.height), (1066, 600));

        let mut left_wall_hits = 0usize;
        let mut right_wall_hits = 0usize;
        for y in 553..600usize {
            for x in 0..133usize {
                let px = frame.indexed[y * 1066 + x];
                assert_ne!(px, 0, "unrendered bottom-left pixel at ({x}, {y})");
                if px == 180 {
                    left_wall_hits += 1;
                }
            }
            for x in 933..1066usize {
                let px = frame.indexed[y * 1066 + x];
                assert_ne!(px, 0, "unrendered bottom-right pixel at ({x}, {y})");
                if px == 180 {
                    right_wall_hits += 1;
                }
            }
        }
        assert!(left_wall_hits > 0, "expected below-edge wall to render into bottom-left corner");
        assert!(right_wall_hits > 0, "expected below-edge wall to render into bottom-right corner");
    }

    #[test]
    fn pre_draw_post_draw_overlays_and_draw_under_sort_order() {
        let pl2 = Pl2::synthetic_from_palette(Palette::grayscale());
        let mut renderer = LegacyRenderer::new(LegacyRenderConfig {
            resolution: LegacyResolution::Res640x480,
            lighting_quality: LegacyLightingQuality::Low,
            gamma: 100,
            contrast: 100,
            ..LegacyRenderConfig::default()
        });
        let cx = 320usize;
        let cy = 240usize;

        let mut scene = LegacyScene::default();
        scene.ambient_light = 31;

        let mut under = LegacyActor::new(
            0.0,
            0.0,
            LegacyActorSprite::Dcc {
                sprite: solid_dcc(12, 12, -6, -6, 40),
                direction: 0,
                frame: 0,
                palshift: None,
                blend: LegacyBlendMode::Opaque,
            },
        );
        under.cast_shadow = false;
        under.draw_under = true;

        let mut actor = LegacyActor::new(
            0.0,
            0.0,
            LegacyActorSprite::Dcc {
                sprite: solid_dcc(4, 4, -2, -2, 120),
                direction: 0,
                frame: 0,
                palshift: None,
                blend: LegacyBlendMode::Opaque,
            },
        );
        actor.cast_shadow = false;

        scene.actors.push(actor);
        scene.actors.push(under);

        let pre_ov = LegacyOverlaySprite {
            pre_draw: true,
            subtile: [0.0, 0.0],
            pixel_offset: [0, 0],
            sprite: LegacyActorSprite::Dcc {
                sprite: solid_dcc(8, 8, -4, -4, 80),
                direction: 0,
                frame: 0,
                palshift: None,
                blend: LegacyBlendMode::Opaque,
            },
            blend: LegacyBlendMode::Opaque,
        };

        let post_ov = LegacyOverlaySprite {
            pre_draw: false,
            subtile: [0.0, 0.0],
            pixel_offset: [0, 0],
            sprite: LegacyActorSprite::Dcc {
                sprite: solid_dcc(2, 2, -1, -1, 60),
                direction: 0,
                frame: 0,
                palshift: None,
                blend: LegacyBlendMode::Additive,
            },
            blend: LegacyBlendMode::Additive,
        };

        let offset_ov = LegacyOverlaySprite {
            pre_draw: false,
            subtile: [0.0, 0.0],
            pixel_offset: [20, -10],
            sprite: LegacyActorSprite::Dcc {
                sprite: solid_dcc(2, 2, 0, 0, 200),
                direction: 0,
                frame: 0,
                palshift: None,
                blend: LegacyBlendMode::Alpha50,
            },
            blend: LegacyBlendMode::Alpha50,
        };

        scene.overlays.push(post_ov);
        scene.overlays.push(pre_ov);
        scene.overlays.push(offset_ov);

        let frame = renderer.render(&scene, &pl2, 0.0, 0.0);
        // Outer ring: DrawUnder visible (40).
        assert_eq!(frame.indexed[(cy - 5) * 640 + (cx - 5)], 40);
        // Mid ring: PreOverlay over DrawUnder (80).
        assert_eq!(frame.indexed[(cy - 3) * 640 + (cx - 3)], 80);
        // Actor edge: Actor over PreOverlay (120).
        assert_eq!(frame.indexed[(cy - 2) * 640 + (cx - 2)], 120);
        // Center: PostOverlay additive over Actor (120 + 60 = 180).
        assert_eq!(frame.indexed[cy * 640 + cx], pl2.blend_additive(60, 120));
        // Offset alpha50 overlay over black background (200 * 0.5 = 100).
        assert_eq!(
            frame.indexed[(cy - 10) * 640 + (cx + 20)],
            pl2.blend_alpha(1, 200, 0)
        );
    }

    #[test]
    fn dc6_frame_origins_and_colormap_remapping() {
        let pl2 = Pl2::synthetic_from_palette(Palette::grayscale());
        let mut renderer = LegacyRenderer::new(LegacyRenderConfig {
            resolution: LegacyResolution::Res640x480,
            lighting_quality: LegacyLightingQuality::Low,
            gamma: 100,
            contrast: 100,
            ..LegacyRenderConfig::default()
        });

        let mut remap = [0u8; 256];
        for (i, v) in remap.iter_mut().enumerate() {
            *v = i as u8;
        }
        remap[50] = 210;
        remap[70] = 175;

        // Bottom-up DC6 (`flip == false`): draw_origin.y = offset_y - height = 0 - 4 = -4.
        let dc6_bottom_up = solid_dc6(4, 4, -2, 0, false, 50);
        let dc6_flipped = solid_dc6(4, 4, 10, 6, true, 70);

        let mut scene = LegacyScene::default();
        scene.ambient_light = 31;

        let mut actor = LegacyActor::new(
            0.0,
            0.0,
            LegacyActorSprite::Dc6 {
                sprite: dc6_bottom_up,
                direction: 0,
                frame: 0,
                palshift: None,
                blend: LegacyBlendMode::Opaque,
            },
        );
        actor.cast_shadow = false;
        actor.color_map = Some(remap);
        scene.actors.push(actor);

        let overlay = LegacyOverlaySprite {
            pre_draw: false,
            subtile: [0.0, 0.0],
            pixel_offset: [0, 0],
            sprite: LegacyActorSprite::Dc6 {
                sprite: dc6_flipped,
                direction: 0,
                frame: 0,
                palshift: Some(crate::tints::LegacyColorTable::palshift_from_table(remap)),
                blend: LegacyBlendMode::Opaque,
            },
            blend: LegacyBlendMode::Opaque,
        };
        scene.overlays.push(overlay);

        let frame = renderer.render(&scene, &pl2, 0.0, 0.0);
        // Bottom-up DC6 spans y in [236..240), x in [318..322), remapped 50 -> 210.
        assert_eq!(frame.indexed[237 * 640 + 319], 210);
        assert_eq!(frame.indexed[241 * 640 + 319], 0);
        // Flipped DC6 spans y in [246..250), x in [330..334), remapped 70 -> 175.
        assert_eq!(frame.indexed[247 * 640 + 331], 175);
    }

    #[test]
    fn ambient_tint_modulates_high_quality_rgb_and_preserves_neutral() {
        let pl2 = Pl2::synthetic_from_palette(Palette::grayscale());
        let mut renderer = LegacyRenderer::new(LegacyRenderConfig {
            resolution: LegacyResolution::Res640x480,
            lighting_quality: LegacyLightingQuality::High,
            gamma: 100,
            contrast: 100,
            ..LegacyRenderConfig::default()
        });

        let mut scene = LegacyScene::default();
        scene.ambient_light = 31;
        let mut actor = LegacyActor::new(
            0.0,
            0.0,
            LegacyActorSprite::Dcc {
                sprite: solid_dcc(8, 8, -4, -4, 200),
                direction: 0,
                frame: 0,
                palshift: None,
                blend: LegacyBlendMode::Opaque,
            },
        );
        actor.cast_shadow = false;
        scene.actors.push(actor);

        let base = gamma_contrast_lut(100, 100)[200];
        let neutral = renderer.render(&scene, &pl2, 0.0, 0.0).rgba.clone();
        let px = (240 * 640 + 320) * 4;
        assert_eq!([neutral[px], neutral[px + 1], neutral[px + 2]], [base, base, base]);

        scene.ambient_tint = [1.0, 0.5, 0.4];
        let tinted = renderer.render(&scene, &pl2, 0.0, 0.0).rgba.clone();
        assert_eq!(tinted[px], base);
        assert_eq!(tinted[px + 1], (base as f32 * 0.5).round() as u8);
        assert_eq!(tinted[px + 2], (base as f32 * 0.4).round() as u8);

        // Adding a neutral dynamic light at center lifts the green/blue channels smoothly.
        scene.lights.push(LegacyLight::neutral(0.0, 0.0, 6.0, 1.0));
        let lit = renderer.render(&scene, &pl2, 0.0, 0.0).rgba.clone();
        assert!(lit[px + 1] > tinted[px + 1]);
        assert!(lit[px + 2] > tinted[px + 2]);

        // Tile-map render path applies ambient_tint identically on both CPU and GPU resolve paths.
        let empty_map = LegacyTileMap::new();
        let map_params = LegacyTileMapFrameParams {
            actors: &scene.actors,
            overlays: &scene.overlays,
            missiles: &scene.missiles,
            lights: &scene.lights,
            ambient_light: scene.ambient_light,
            ambient_tint: scene.ambient_tint,
            hero_pos: scene.hero_pos,
            roof_cutaway_radius_tiles: scene.roof_cutaway_radius_tiles,
            ..LegacyTileMapFrameParams::default()
        };
        let map_lit = renderer
            .render_tile_map(&empty_map, &map_params, &pl2, 0.0, 0.0)
            .rgba
            .clone();
        assert_eq!(map_lit[px..px + 4], lit[px..px + 4]);

        let gpu_lit = renderer.render_tile_map_indexed(&empty_map, &map_params, &pl2, 0.0, 0.0);
        let pal_lut = build_palette_lut_rgba(&pl2, gpu_lit.gamma_lut);
        let gpu_px = eval_gpu_resolve_texel(
            gpu_lit.indexed,
            gpu_lit.full_bright_bits,
            gpu_lit.has_full_bright_pixels,
            &pal_lut,
            gpu_lit.width,
            gpu_lit.height,
            &gpu_lit.lighting,
            320,
            240,
        );
        for ch in 0..3 {
            assert!((i32::from(gpu_px[ch]) - i32::from(map_lit[px + ch])).abs() <= 1);
        }

        // Low lighting quality skips RGB tint cleanly.
        let mut low_cfg = renderer.config();
        low_cfg.lighting_quality = LegacyLightingQuality::Low;
        renderer.set_config(low_cfg);
        let low_rgba = renderer.render(&scene, &pl2, 0.0, 0.0).rgba.clone();
        assert_eq!(
            [low_rgba[px], low_rgba[px + 1], low_rgba[px + 2]],
            [base, base, base]
        );
    }

    fn reference_per_pixel_blit_dt1(
        dst: &mut [u8],
        lightmap: Option<&[u8]>,
        fb_w: i32,
        fb_h: i32,
        tile: &Dt1Tile,
        dst_x: i32,
        dst_y: i32,
        pl2: &Pl2,
        blend: LegacyBlendMode,
        allow_zero_if_opaque: bool,
    ) {
        let tw = tile.pixel_width as i32;
        let th = tile.pixel_height as i32;
        let y_start = (-dst_y).max(0);
        let y_end = th.min(fb_h - dst_y);
        let x_start = (-dst_x).max(0);
        let x_end = tw.min(fb_w - dst_x);
        if x_start >= x_end || y_start >= y_end {
            return;
        }
        for sy in y_start..y_end {
            for sx in x_start..x_end {
                let s_idx = (sy as usize) * (tw as usize) + (sx as usize);
                if tile.opaque_mask[s_idx] == 0 {
                    continue;
                }
                let raw = tile.pixels[s_idx];
                if raw == 0 && !allow_zero_if_opaque {
                    continue;
                }
                let d_idx = ((dst_y + sy) as usize) * (fb_w as usize) + ((dst_x + sx) as usize);
                let val = match lightmap {
                    Some(lm) => pl2.apply_light(raw, lm[d_idx]),
                    None => raw,
                };
                dst[d_idx] = blend_pixel(pl2, blend, val, dst[d_idx]);
            }
        }
    }

    fn make_sparse_test_tile(w: u32, h: u32, include_zero_opaque: bool) -> Dt1Tile {
        let count = (w * h) as usize;
        let mut pixels = vec![0u8; count];
        let mut mask = vec![0u8; count];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                let in_left = x >= 2 && x < 7 && y % 3 != 0;
                let in_right = x >= 11 && x < w.saturating_sub(1);
                if in_left || in_right {
                    mask[i] = 1;
                    pixels[i] = if include_zero_opaque && x == 4 && y == 1 {
                        0
                    } else {
                        (((x * 7 + y * 13) % 200) + 20) as u8
                    };
                }
            }
        }
        let opaque_spans = Dt1Tile::opaque_spans_from_mask(w, h, &pixels, &mask);
        Dt1Tile {
            direction: 3,
            roof_height: 0,
            sound: 0,
            animated: false,
            height: h as i32,
            width: w as i32,
            orientation: 0,
            main_index: 1,
            sub_index: 1,
            rarity: 1,
            subtile_flags: [0; 25],
            blocks: Vec::new(),
            origin_x: 0,
            origin_y: 0,
            pixel_width: w,
            pixel_height: h,
            pixels,
            opaque_mask: mask,
            opaque_spans,
        }
    }

    #[test]
    fn dt1_span_blit_matches_reference_per_pixel_blit() {
        let pl2 = Pl2::synthetic_from_palette(Palette::grayscale());
        let fb_w = 40i32;
        let fb_h = 30i32;
        let fb_len = (fb_w * fb_h) as usize;
        let lm: Vec<u8> = (0..fb_len).map(|i| (i % 32) as u8).collect();

        for include_zero in [false, true] {
            let tile = make_sparse_test_tile(18, 12, include_zero);
            for (dst_x, dst_y) in [(-5, -3), (10, 8), (30, 22)] {
                for allow_zero in [false, true] {
                    for blend in [LegacyBlendMode::Opaque, LegacyBlendMode::Alpha50] {
                        for use_lm in [false, true] {
                            let init: Vec<u8> = (0..fb_len).map(|i| ((i * 5) % 256) as u8).collect();
                            let mut got = init.clone();
                            let mut expected = init;
                            let lm_opt = use_lm.then_some(lm.as_slice());
                            blit_dt1_tile(
                                &mut got,
                                lm_opt,
                                None,
                                None,
                                fb_w,
                                fb_h,
                                &tile,
                                dst_x,
                                dst_y,
                                &pl2,
                                blend,
                                allow_zero,
                            );
                            reference_per_pixel_blit_dt1(
                                &mut expected,
                                lm_opt,
                                fb_w,
                                fb_h,
                                &tile,
                                dst_x,
                                dst_y,
                                &pl2,
                                blend,
                                allow_zero,
                            );
                            assert_eq!(
                                got, expected,
                                "mismatch for zero={include_zero} pos=({dst_x},{dst_y}) allow_zero={allow_zero} blend={blend:?} lm={use_lm}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn index_only_tile_culling_avoids_arc_clones_and_culls_offscreen() {
        let pl2 = Pl2::synthetic_from_palette(Palette::grayscale());
        let tile = make_sparse_test_tile(16, 16, false);
        let dt1 = Arc::new(Dt1 {
            version: (7, 6),
            tiles: vec![tile],
        });
        let mut lib = Dt1Library::new();
        lib.add_dt1(Arc::clone(&dt1));

        let mut map = LegacyTileMap::new();
        let packed = (1u32 << 20) | (1u32 << 8) | 0x02;
        // Place visible tiles near origin and far-offscreen tiles in another chunk.
        for ty in 0..3 {
            for tx in 0..3 {
                map.add_packed_tile(tx, ty, 0, packed, &lib, 1);
            }
        }
        map.add_packed_tile(100, 100, 0, packed, &lib, 1);
        assert_eq!(map.chunk_count(), 2);

        let refs_before = Arc::strong_count(&dt1);
        let mut renderer = LegacyRenderer::new(LegacyRenderConfig::default());
        let params = LegacyTileMapFrameParams::default();
        let _ = renderer.render_tile_map_indexed(&map, &params, &pl2, 5.0, 5.0);
        assert_eq!(Arc::strong_count(&dt1), refs_before);
        assert_eq!(renderer.chunk_floors.len(), 9);
        assert!(renderer
            .chunk_floors
            .windows(2)
            .all(|w| (w[0].sort_sum, w[0].tile_x) <= (w[1].sort_sum, w[1].tile_x)));
    }

    fn build_rich_test_palette() -> Palette {
        let mut colors = [[0u8; 3]; 256];
        for (i, rgb) in colors.iter_mut().enumerate() {
            let v = i as u8;
            *rgb = match i % 4 {
                0 => [v, v, v],
                1 => [v, (v / 2).saturating_add(20), v / 3],
                2 => [v / 3, v, (v / 2).saturating_add(15)],
                _ => [(v / 2).saturating_add(10), v / 3, v],
            };
        }
        colors[0] = [0, 0, 0];
        Palette { colors }
    }

    #[test]
    fn cpu_vs_gpu_lighting_and_palette_resolve_parity() {
        let pl2 = Pl2::synthetic_from_palette(build_rich_test_palette());
        let tile_pixels = vec![145u8; 160 * 80];
        let tile_mask = vec![1u8; 160 * 80];
        let tile_spans = Dt1Tile::opaque_spans_from_mask(160, 80, &tile_pixels, &tile_mask);
        let floor_tile = Dt1Tile {
            direction: 3,
            roof_height: 0,
            sound: 0,
            animated: false,
            height: 80,
            width: 160,
            orientation: 0,
            main_index: 1,
            sub_index: 1,
            rarity: 1,
            subtile_flags: [0; 25],
            blocks: Vec::new(),
            origin_x: 0,
            origin_y: 0,
            pixel_width: 160,
            pixel_height: 80,
            pixels: tile_pixels,
            opaque_mask: tile_mask,
            opaque_spans: tile_spans,
        };
        let dt1 = Arc::new(Dt1 {
            version: (7, 6),
            tiles: vec![floor_tile],
        });
        let mut lib = Dt1Library::new();
        lib.add_dt1(dt1);

        let mut map = LegacyTileMap::new();
        let packed = (1u32 << 20) | (1u32 << 8) | 0x02;
        for ty in -3..=3 {
            for tx in -3..=3 {
                map.add_packed_tile(tx, ty, 0, packed, &lib, 7);
            }
        }

        let missile_dc6 = Arc::new(Dc6 {
            version: 6,
            flags: 1,
            encoding: 0,
            termination: [0xEE; 4],
            directions: 1,
            frames_per_direction: 1,
            frames: vec![Dc6Frame {
                flip: false,
                width: 12,
                height: 12,
                offset_x: -6,
                offset_y: 6,
                pixels: vec![220u8; 12 * 12],
            }],
        });
        let full_bright_missile = LegacyMissile {
            world_x: 2.0,
            world_y: 1.0,
            z_px: 0,
            sprite: LegacyMissileSprite::Dc6 {
                sprite: missile_dc6,
                direction: 0,
                frame: 0,
            },
            blend: LegacyBlendMode::Additive,
            full_bright: true,
        };

        let cases: &[(&str, LegacyLightingQuality, i64, i64, u8, Vec<LegacyLight>, bool)] = &[
            ("ambient_only", LegacyLightingQuality::High, 175, 50, 12, vec![], false),
            (
                "grayscale_low",
                LegacyLightingQuality::Low,
                175,
                50,
                8,
                vec![LegacyLight::neutral(0.0, 0.0, 12.0, 0.9)],
                false,
            ),
            (
                "grayscale_medium",
                LegacyLightingQuality::Medium,
                140,
                65,
                10,
                vec![LegacyLight::neutral(1.0, -1.0, 14.0, 0.85)],
                false,
            ),
            (
                "hero_warm_plus_colored_high",
                LegacyLightingQuality::High,
                205,
                40,
                10,
                vec![
                    LegacyLight::colored(0.0, 0.0, 15.0, 0.85, [1.0, 0.99, 0.96]),
                    LegacyLight::colored(3.0, 1.0, 10.0, 0.95, [1.0, 0.55, 0.2]),
                    LegacyLight::colored(-3.0, -2.0, 11.0, 0.8, [0.3, 0.6, 1.0]),
                ],
                true,
            ),
        ];

        let assert_cpu_gpu_parity = |label: &str,
                                     cpu_frame: &LegacyFrame,
                                     gpu_frame: &LegacyIndexedFrame<'_>,
                                     pl2: &Pl2,
                                     full_scan: bool| {
            let pal_lut = build_palette_lut_rgba(pl2, gpu_frame.gamma_lut);
            let step = if full_scan { 1 } else { 3 };
            let mut max_diff = 0i32;
            let mut worst = (0u32, 0u32, [0u8; 4], [0u8; 4], false);
            for y in (0..gpu_frame.height).step_by(step) {
                for x in (0..gpu_frame.width).step_by(step) {
                    let gpu_px = eval_gpu_resolve_texel(
                        gpu_frame.indexed,
                        gpu_frame.full_bright_bits,
                        gpu_frame.has_full_bright_pixels,
                        &pal_lut,
                        gpu_frame.width,
                        gpu_frame.height,
                        &gpu_frame.lighting,
                        x,
                        y,
                    );
                    let off = ((y * gpu_frame.width + x) as usize) * 4;
                    let cpu_px = [
                        cpu_frame.rgba[off],
                        cpu_frame.rgba[off + 1],
                        cpu_frame.rgba[off + 2],
                        cpu_frame.rgba[off + 3],
                    ];
                    for ch in 0..3 {
                        let diff = (i32::from(gpu_px[ch]) - i32::from(cpu_px[ch])).abs();
                        if diff > max_diff {
                            max_diff = diff;
                            let px_idx = (y * gpu_frame.width + x) as usize;
                            let fb = gpu_frame.has_full_bright_pixels
                                && fb_bit_is_set(gpu_frame.full_bright_bits, px_idx);
                            worst = (x, y, cpu_px, gpu_px, fb);
                        }
                    }
                    assert_eq!(gpu_px[3], 255);
                }
            }
            assert!(
                max_diff <= 1,
                "case {label}: max RGB diff {max_diff} exceeded +/-1 LSB at ({},{}) cpu={:?} gpu={:?} fb={}",
                worst.0,
                worst.1,
                worst.2,
                worst.3,
                worst.4
            );
        };

        for &(label, quality, gamma, contrast, ambient, ref lights, with_missile) in cases {
            let cfg = LegacyRenderConfig {
                resolution: LegacyResolution::Res640x480,
                blended_shadows: true,
                lighting_quality: quality,
                gamma,
                contrast,
            };
            let missiles = if with_missile {
                std::slice::from_ref(&full_bright_missile)
            } else {
                &[]
            };
            let params = LegacyTileMapFrameParams {
                missiles,
                lights,
                ambient_light: ambient,
                ..Default::default()
            };

            let mut cpu_renderer = LegacyRenderer::new(cfg);
            let cpu_frame = cpu_renderer.render_tile_map(&map, &params, &pl2, 0.0, 0.0).clone();

            let mut gpu_renderer = LegacyRenderer::new(cfg);
            let gpu_frame = gpu_renderer.render_tile_map_indexed(&map, &params, &pl2, 0.0, 0.0);
            assert_cpu_gpu_parity(label, &cpu_frame, &gpu_frame, &pl2, false);
        }

        let make_solid_dc6 = |w: u32, h: u32, color: u8| {
            Arc::new(Dc6 {
                version: 6,
                flags: 1,
                encoding: 0,
                termination: [0xEE; 4],
                directions: 1,
                frames_per_direction: 1,
                frames: vec![Dc6Frame {
                    flip: false,
                    width: w,
                    height: h,
                    offset_x: -(w as i32) / 2,
                    offset_y: (h as i32) / 2,
                    pixels: vec![color; (w * h) as usize],
                }],
            })
        };
        let make_dt1_tile = |ori: i32, main_idx: i32, origin_x: i32, origin_y: i32, w: u32, h: u32, color: u8| {
            let pixels = vec![color; (w * h) as usize];
            let opaque_mask = vec![1u8; (w * h) as usize];
            let opaque_spans = Dt1Tile::opaque_spans_from_mask(w, h, &pixels, &opaque_mask);
            Dt1Tile {
                direction: 3,
                roof_height: 0,
                sound: 0,
                animated: false,
                height: h as i32,
                width: w as i32,
                orientation: ori,
                main_index: main_idx,
                sub_index: 1,
                rarity: 1,
                subtile_flags: [0; 25],
                blocks: Vec::new(),
                origin_x,
                origin_y,
                pixel_width: w,
                pixel_height: h,
                pixels,
                opaque_mask,
                opaque_spans,
            }
        };

        let mut occ_lib = Dt1Library::new();
        occ_lib.add_dt1(Arc::new(Dt1 {
            version: (7, 6),
            tiles: vec![
                make_dt1_tile(0, 1, 0, 0, 160, 80, 145),
                make_dt1_tile(1, 2, 48, -140, 64, 64, 165),
                make_dt1_tile(15, 3, 48, -24, 64, 64, 185),
            ],
        }));
        let mut occ_map = LegacyTileMap::new();
        let packed_floor = (1u32 << 20) | (1u32 << 8) | 0x02;
        let packed_wall = (2u32 << 20) | (1u32 << 8) | 0x02;
        let packed_roof = (3u32 << 20) | (1u32 << 8) | 0x02;
        for ty in -2..=2 {
            for tx in -2..=2 {
                occ_map.add_packed_tile(tx, ty, 0, packed_floor, &occ_lib, 7);
            }
        }
        // UpperWall at tile (1, 1) draws after (0, 0) sprites in Pass 4b; Roof at (0, 0) covers center in Pass 5.
        occ_map.add_packed_tile(1, 1, 1, packed_wall, &occ_lib, 7);
        occ_map.add_packed_tile(0, 0, 15, packed_roof, &occ_lib, 7);

        let dark_cfg = LegacyRenderConfig {
            resolution: LegacyResolution::Res640x480,
            blended_shadows: true,
            lighting_quality: LegacyLightingQuality::High,
            gamma: 175,
            contrast: 50,
        };
        let warm_lights = vec![LegacyLight::colored(2.0, -2.0, 12.0, 0.65, [1.0, 0.7, 0.35])];

        // (a) BackOverlay occluded by Opaque Actor + Opaque UpperWall & Opaque/Alpha50 Roof over full_bright missile.
        let back_overlay = LegacyOverlaySprite {
            pre_draw: true,
            subtile: [0.0, 0.0],
            pixel_offset: [0, 0],
            sprite: LegacyActorSprite::Dc6 {
                sprite: make_solid_dc6(32, 32, 230),
                direction: 0,
                frame: 0,
                palshift: None,
                blend: LegacyBlendMode::Additive,
            },
            blend: LegacyBlendMode::Additive,
        };
        let mut opaque_actor = LegacyActor::new(
            0.0,
            0.0,
            LegacyActorSprite::Dc6 {
                sprite: make_solid_dc6(16, 16, 130),
                direction: 0,
                frame: 0,
                palshift: None,
                blend: LegacyBlendMode::Opaque,
            },
        );
        opaque_actor.cast_shadow = false;
        let center_missile = LegacyMissile {
            world_x: 0.5,
            world_y: 0.5,
            z_px: 0,
            sprite: LegacyMissileSprite::Dc6 {
                sprite: make_solid_dc6(28, 28, 220),
                direction: 0,
                frame: 0,
            },
            blend: LegacyBlendMode::Additive,
            full_bright: true,
        };
        // (a1) BackOverlay occluded by Opaque Actor + Opaque UpperWall & Opaque Roof over full_bright missile.
        {
            let params = LegacyTileMapFrameParams {
                actors: std::slice::from_ref(&opaque_actor),
                overlays: std::slice::from_ref(&back_overlay),
                missiles: std::slice::from_ref(&center_missile),
                lights: &warm_lights,
                ambient_light: 6,
                hero_pos: Some((0.5, 0.5)),
                roof_fade_alpha: Some(1.0),
                ..Default::default()
            };
            let mut cpu_r = LegacyRenderer::new(dark_cfg);
            let cpu_f = cpu_r.render_tile_map(&occ_map, &params, &pl2, 0.0, 0.0).clone();
            let mut gpu_r = LegacyRenderer::new(dark_cfg);
            let gpu_f = gpu_r.render_tile_map_indexed(&occ_map, &params, &pl2, 0.0, 0.0);
            assert_cpu_gpu_parity("occlusion_opaque_roof_and_wall", &cpu_f, &gpu_f, &pl2, true);
        }

        // (a2) Translucent Alpha50 fading roof over full_bright missile: <=1 LSB on grayscale palette and on every fb=true pixel with colored lights.
        {
            let gray_pl2 = Pl2::synthetic_from_palette(Palette::grayscale());
            let neutral_lights = vec![LegacyLight::neutral(2.0, -2.0, 12.0, 0.65)];
            let gray_params = LegacyTileMapFrameParams {
                actors: std::slice::from_ref(&opaque_actor),
                overlays: std::slice::from_ref(&back_overlay),
                missiles: std::slice::from_ref(&center_missile),
                lights: &neutral_lights,
                ambient_light: 6,
                hero_pos: Some((0.5, 0.5)),
                roof_fade_alpha: Some(0.5),
                ..Default::default()
            };
            let mut cpu_r = LegacyRenderer::new(dark_cfg);
            let cpu_f = cpu_r.render_tile_map(&occ_map, &gray_params, &gray_pl2, 0.0, 0.0).clone();
            let mut gpu_r = LegacyRenderer::new(dark_cfg);
            let gpu_f = gpu_r.render_tile_map_indexed(&occ_map, &gray_params, &gray_pl2, 0.0, 0.0);
            assert_cpu_gpu_parity("occlusion_alpha50_fading_roof_gray", &cpu_f, &gpu_f, &gray_pl2, true);

            let rich_params = LegacyTileMapFrameParams {
                lights: &warm_lights,
                ..gray_params
            };
            let mut cpu_rich = LegacyRenderer::new(dark_cfg);
            let cpu_rf = cpu_rich.render_tile_map(&occ_map, &rich_params, &pl2, 0.0, 0.0).clone();
            let mut gpu_rich = LegacyRenderer::new(dark_cfg);
            let gpu_rf = gpu_rich.render_tile_map_indexed(&occ_map, &rich_params, &pl2, 0.0, 0.0);
            let pal_lut = build_palette_lut_rgba(&pl2, gpu_rf.gamma_lut);
            let mut fb_pixels_checked = 0usize;
            for y in 0..gpu_rf.height {
                for x in 0..gpu_rf.width {
                    let px_idx = (y * gpu_rf.width + x) as usize;
                    if !fb_bit_is_set(gpu_rf.full_bright_bits, px_idx) {
                        continue;
                    }
                    fb_pixels_checked += 1;
                    let gpu_px = eval_gpu_resolve_texel(
                        gpu_rf.indexed,
                        gpu_rf.full_bright_bits,
                        gpu_rf.has_full_bright_pixels,
                        &pal_lut,
                        gpu_rf.width,
                        gpu_rf.height,
                        &gpu_rf.lighting,
                        x,
                        y,
                    );
                    let off = px_idx * 4;
                    for ch in 0..3 {
                        let diff = (i32::from(gpu_px[ch]) - i32::from(cpu_rf.rgba[off + ch])).abs();
                        assert!(diff <= 1, "alpha50 roof over fb pixel ({x},{y}) diff {diff} > 1");
                    }
                }
            }
            assert!(fb_pixels_checked > 0);
        }

        // (b) Two overlapping full_bright Additive missiles in low ambient light (no double-darkening of bg).
        let overlap_missiles = vec![
            LegacyMissile {
                world_x: 0.0,
                world_y: 0.0,
                z_px: 0,
                sprite: LegacyMissileSprite::Dc6 {
                    sprite: make_solid_dc6(24, 24, 150),
                    direction: 0,
                    frame: 0,
                },
                blend: LegacyBlendMode::Additive,
                full_bright: true,
            },
            LegacyMissile {
                world_x: 0.25,
                world_y: 0.25,
                z_px: 0,
                sprite: LegacyMissileSprite::Dc6 {
                    sprite: make_solid_dc6(24, 24, 140),
                    direction: 0,
                    frame: 0,
                },
                blend: LegacyBlendMode::Additive,
                full_bright: true,
            },
        ];
        {
            let params = LegacyTileMapFrameParams {
                missiles: &overlap_missiles,
                lights: &[],
                ambient_light: 6,
                ..Default::default()
            };
            let mut cpu_r = LegacyRenderer::new(dark_cfg);
            let cpu_f = cpu_r.render_tile_map(&map, &params, &pl2, 0.0, 0.0).clone();
            let mut gpu_r = LegacyRenderer::new(dark_cfg);
            let gpu_f = gpu_r.render_tile_map_indexed(&map, &params, &pl2, 0.0, 0.0);
            assert_cpu_gpu_parity("overlapping_full_bright_missiles", &cpu_f, &gpu_f, &pl2, true);
        }

        // (c) Selected Alpha50 actor over a dark floor keeps background dark while highlighting actor.
        let mut selected_alpha_actor = LegacyActor::new(
            0.0,
            0.0,
            LegacyActorSprite::Dc6 {
                sprite: make_solid_dc6(24, 24, 120),
                direction: 0,
                frame: 0,
                palshift: None,
                blend: LegacyBlendMode::Alpha50,
            },
        );
        selected_alpha_actor.cast_shadow = false;
        selected_alpha_actor.selected = true;
        {
            let params = LegacyTileMapFrameParams {
                actors: std::slice::from_ref(&selected_alpha_actor),
                lights: &warm_lights,
                ambient_light: 6,
                ..Default::default()
            };
            let mut cpu_r = LegacyRenderer::new(dark_cfg);
            let cpu_f = cpu_r.render_tile_map(&map, &params, &pl2, 0.0, 0.0).clone();
            let mut gpu_r = LegacyRenderer::new(dark_cfg);
            let gpu_f = gpu_r.render_tile_map_indexed(&map, &params, &pl2, 0.0, 0.0);
            assert!(gpu_f.has_full_bright_pixels);
            assert_cpu_gpu_parity("selected_alpha50_actor_dark_floor", &cpu_f, &gpu_f, &pl2, true);
        }

        // (d) Reusing one LegacyRenderer across Frame 1 (full_bright) -> Frame 2 (none) -> Frame 3 (elsewhere).
        let shifted_missile = LegacyMissile {
            world_x: 3.0,
            world_y: -2.0,
            z_px: 0,
            sprite: LegacyMissileSprite::Dc6 {
                sprite: make_solid_dc6(20, 20, 225),
                direction: 0,
                frame: 0,
            },
            blend: LegacyBlendMode::Additive,
            full_bright: true,
        };
        {
            let mut cpu_r = LegacyRenderer::new(dark_cfg);
            let mut gpu_r = LegacyRenderer::new(dark_cfg);

            let p1 = LegacyTileMapFrameParams {
                missiles: std::slice::from_ref(&center_missile),
                lights: &warm_lights,
                ambient_light: 8,
                ..Default::default()
            };
            let c1 = cpu_r.render_tile_map(&map, &p1, &pl2, 0.0, 0.0).clone();
            let g1 = gpu_r.render_tile_map_indexed(&map, &p1, &pl2, 0.0, 0.0);
            assert!(g1.has_full_bright_pixels);
            assert_cpu_gpu_parity("reuse_frame1_full_bright", &c1, &g1, &pl2, true);

            let p2 = LegacyTileMapFrameParams {
                lights: &warm_lights,
                ambient_light: 8,
                ..Default::default()
            };
            let c2 = cpu_r.render_tile_map(&map, &p2, &pl2, 0.0, 0.0).clone();
            let g2 = gpu_r.render_tile_map_indexed(&map, &p2, &pl2, 0.0, 0.0);
            assert!(!g2.has_full_bright_pixels);
            assert_cpu_gpu_parity("reuse_frame2_no_full_bright", &c2, &g2, &pl2, true);

            let p3 = LegacyTileMapFrameParams {
                missiles: std::slice::from_ref(&shifted_missile),
                lights: &warm_lights,
                ambient_light: 8,
                ..Default::default()
            };
            let c3 = cpu_r.render_tile_map(&map, &p3, &pl2, 0.0, 0.0).clone();
            let g3 = gpu_r.render_tile_map_indexed(&map, &p3, &pl2, 0.0, 0.0);
            assert!(g3.has_full_bright_pixels);
            assert_cpu_gpu_parity("reuse_frame3_shifted_full_bright", &c3, &g3, &pl2, true);
        }

        // Verify Glide vs DirectDraw/GDI emulation curves on resolved RGB.
        let sample = [0.5f32, 0.4, 0.3];
        let gdi = apply_emulation_curve(sample, LegacyEmulation::Gdi);
        let none = apply_emulation_curve(sample, LegacyEmulation::None);
        let glide = apply_emulation_curve(sample, LegacyEmulation::Glide);
        assert_eq!(gdi, sample);
        assert_eq!(none, sample);
        assert!(glide[0] > sample[0] && glide[1] > sample[1] && glide[2] > sample[2]);
        assert!(glide[0] - sample[0] > glide[2] - sample[2]);
    }
}

#[cfg(test)]
mod ds1_visibility_tests {
    use super::*;
    use crate::dt1::{Ds1TileCell, Ds1WallCell, Dt1};

    fn synthetic_tile(orientation: i32, main_index: i32, sub_index: i32) -> Dt1Tile {
        let pixels = vec![1];
        let opaque_mask = vec![1];
        let opaque_spans = Dt1Tile::opaque_spans_from_mask(1, 1, &pixels, &opaque_mask);
        Dt1Tile {
            direction: 3,
            roof_height: 0,
            sound: 0,
            animated: false,
            height: 80,
            width: 160,
            orientation,
            main_index,
            sub_index,
            rarity: 1,
            subtile_flags: [0; 25],
            blocks: Vec::new(),
            origin_x: 0,
            origin_y: 0,
            pixel_width: 1,
            pixel_height: 1,
            pixels,
            opaque_mask,
            opaque_spans,
        }
    }

    fn test_library() -> Dt1Library {
        let dt1 = Arc::new(Dt1 {
            version: (7, 6),
            tiles: vec![
                synthetic_tile(0, 1, 0),
                synthetic_tile(0, 30, 0),
                synthetic_tile(0, 30, 1),
                synthetic_tile(0, 30, 2),
                synthetic_tile(1, 2, 0),
                synthetic_tile(10, 0, 0),
                synthetic_tile(11, 0, 0),
                synthetic_tile(13, 1, 0),
            ],
        });
        let mut lib = Dt1Library::new();
        lib.add_dt1(dt1);
        lib
    }

    fn pack(main_index: u32, sub_index: u32, prop1: u8, hidden: bool) -> u32 {
        (if hidden { 0x8000_0000 } else { 0 })
            | ((main_index & 0x3F) << 20)
            | ((sub_index & 0xFF) << 8)
            | u32::from(prop1)
    }

    #[test]
    fn tile_map_add_packed_tile_skips_hidden_blank_and_special_markers() {
        let lib = test_library();
        let mut map = LegacyTileMap::new();

        map.add_packed_tile(0, 0, 0, pack(1, 0, 0x02, true), &lib, 1);
        map.add_packed_tile(1, 0, 0, pack(30, 0, 0x02, false), &lib, 1);
        map.add_packed_tile(2, 0, 0, pack(30, 1, 0x02, false), &lib, 1);
        map.add_packed_tile(3, 0, 10, pack(0, 0, 0x01, false), &lib, 1);
        map.add_packed_tile(4, 0, 11, pack(0, 0, 0x01, false), &lib, 1);
        assert_eq!(map.tile_count(), 0);

        map.add_packed_tile(0, 1, 0, pack(1, 0, 0x02, false), &lib, 1);
        map.add_packed_tile(1, 1, 0, pack(30, 2, 0x02, false), &lib, 1);
        map.add_packed_tile(2, 1, 1, pack(2, 0, 0x01, false), &lib, 1);
        assert_eq!(map.tile_count(), 3);
    }

    #[test]
    fn ds1_room_omits_hidden_blank_markers_and_trims_kill_edge() {
        let lib = test_library();
        let normal_floor = Ds1TileCell::from_raw(pack(1, 0, 0x02, false));
        let hidden_floor = Ds1TileCell::from_raw(pack(1, 0, 0x02, true));
        let blank_floor_0 = Ds1TileCell::from_raw(pack(30, 0, 0x02, false));
        let blank_floor_1 = Ds1TileCell::from_raw(pack(30, 1, 0x02, false));

        let empty_wall = Ds1WallCell::from_raw(0, 0);
        let normal_wall = Ds1WallCell::from_raw(pack(2, 0, 0x01, false), 1);
        let hidden_wall = Ds1WallCell::from_raw(pack(2, 0, 0x01, true), 1);
        let marker_wall_10 = Ds1WallCell::from_raw(pack(0, 0, 0x01, false), 10);
        let marker_wall_11 = Ds1WallCell::from_raw(pack(0, 0, 0x01, false), 11);

        let empty_shadow = Ds1TileCell::from_raw(0);
        let hidden_shadow = Ds1TileCell::from_raw(pack(1, 0, 0x01, true));

        // 3x3 room: interior 2x2 plus east column (tx == 2) and south row (ty == 2) trimmed by KillEdge.
        let room = Ds1Room {
            version: 18,
            width: 3,
            height: 3,
            act: 4,
            tile_files: Vec::new(),
            floor_layers: vec![vec![
                normal_floor, blank_floor_0, normal_floor,
                blank_floor_1, hidden_floor, normal_floor,
                normal_floor, normal_floor, normal_floor,
            ]],
            shadow_layer: vec![
                hidden_shadow, empty_shadow, empty_shadow,
                empty_shadow, empty_shadow, empty_shadow,
                empty_shadow, empty_shadow, empty_shadow,
            ],
            wall_layers: vec![vec![
                normal_wall, marker_wall_10, normal_wall,
                marker_wall_11, hidden_wall, empty_wall,
                empty_wall, empty_wall, normal_wall,
            ]],
        };

        let mut map_trimmed = LegacyTileMap::new();
        map_trimmed.add_ds1_room_with_kill_edge(&room, &lib, 10, 20, 7, true);
        assert_eq!(map_trimmed.tile_count(), 2);

        let mut scene_trimmed = LegacyScene::default();
        scene_trimmed.add_ds1_room_with_kill_edge(&room, &lib, 10, 20, 7, true);
        assert_eq!(scene_trimmed.floors.len(), 1);
        assert_eq!(scene_trimmed.upper_walls.len(), 1);
        assert!(scene_trimmed.shadows.is_empty());
        assert_eq!((scene_trimmed.floors[0].tile_x, scene_trimmed.floors[0].tile_y), (10, 20));
        assert_eq!((scene_trimmed.upper_walls[0].tile_x, scene_trimmed.upper_walls[0].tile_y), (10, 20));

        let mut map_full = LegacyTileMap::new();
        map_full.add_ds1_room_with_kill_edge(&room, &lib, 10, 20, 7, false);
        assert_eq!(map_full.tile_count(), 9);

        let mut scene_full = LegacyScene::default();
        scene_full.add_ds1_room_with_kill_edge(&room, &lib, 10, 20, 7, false);
        assert_eq!(scene_full.floors.len(), 6);
        assert_eq!(scene_full.upper_walls.len(), 3);
        assert!(scene_full.shadows.is_empty());
    }
}
