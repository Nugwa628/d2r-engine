//! Classic Diablo II 2D isometric software compositor.
//!
//! Renders an authentic indexed-color + RGBA classic frame at `640x480` or `800x600`
//! directly from decoded DT1 tiles, COF+DCC composite actors, DC6/DCC sprites/missiles,
//! and `pal.pl2` 32-level lightmaps & blend tables.

use crate::blit::{compute_present_uv, LegacyAspectMode};
use crate::cof::{CofDrawEffect, CompositeActor, LayerPalShift};
use crate::dc6::Dc6;
use crate::dcc::Dcc;
use crate::dt1::{Ds1Room, Dt1Library, Dt1Tile, Dt1TileRef};
use crate::palette::{gamma_contrast_lut, Pl2, PL2_LIGHT_LEVELS};
pub use d2r_options::display::LegacyVideoOptions;
use d2r_options::display::{LEGACY_CONTRAST_DEFAULT, LEGACY_GAMMA_DEFAULT};
use std::collections::HashMap;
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
            } => {
                let f = sprite.frame(*direction, *frame)?;
                if f.width == 0 || f.height == 0 {
                    return None;
                }
                let (ox, oy) = f.draw_origin();
                Some([ox, oy, ox + f.width as i32, oy + f.height as i32])
            }
            Self::Dcc {
                sprite,
                direction,
                frame,
                ..
            } => {
                let f = sprite.frame(*direction, *frame)?;
                if f.width == 0 || f.height == 0 {
                    return None;
                }
                Some([
                    f.offset_x,
                    f.offset_y,
                    f.offset_x + f.width as i32,
                    f.offset_y + f.height as i32,
                ])
            }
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
    pub missiles: Vec<LegacyMissile>,
    pub lights: Vec<LegacyLight>,
    /// Base ambient light level (`0..=31`, where `31` is full daylight).
    pub ambient_light: u8,
    /// Optional hero subtile position used for indoor roof cutaway.
    pub hero_pos: Option<(f32, f32)>,
    /// Cutaway radius in full tiles when `hero_pos` stands beneath a roof.
    pub roof_cutaway_radius_tiles: i32,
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
            missiles: Vec::new(),
            lights: Vec::new(),
            ambient_light: 24,
            hero_pos: None,
            roof_cutaway_radius_tiles: 3,
        }
    }
}

impl LegacyScene {
    /// Populates floor, shadow, lower wall, upper wall, and roof tiles from a parsed
    /// classic `.ds1` room and its [`Dt1Library`].
    pub fn add_ds1_room(
        &mut self,
        room: &Ds1Room,
        library: &Dt1Library,
        origin_tile_x: i32,
        origin_tile_y: i32,
        seed: u64,
    ) {
        for ty in 0..room.height {
            for tx in 0..room.width {
                let idx = ty * room.width + tx;
                let world_tx = origin_tile_x + tx as i32;
                let world_ty = origin_tile_y + ty as i32;

                for layer in &room.floor_layers {
                    let cell = layer[idx];
                    if !cell.visible {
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

                let shadow_cell = room.shadow_layer[idx];
                if shadow_cell.visible {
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

                for layer in &room.wall_layers {
                    let cell = layer[idx];
                    if !cell.visible {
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

/// Sortable item for the Y-sorted walls + actors + missiles pass.
#[derive(Clone, Copy, Debug)]
enum SortItem {
    UpperWall { idx: usize, depth_y: i32 },
    Actor { idx: usize, depth_y: i32 },
    Missile { idx: usize, depth_y: i32 },
}

impl SortItem {
    fn sort_key(self) -> (i32, u8) {
        match self {
            // Tie-breaker: walls behind entities at the exact same scanline draw first,
            // then actors, then missiles on top.
            Self::UpperWall { depth_y, .. } => (depth_y, 0),
            Self::Actor { depth_y, .. } => (depth_y, 1),
            Self::Missile { depth_y, .. } => (depth_y, 2),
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

const TILE_CHUNK_SIZE: i32 = 8;

#[derive(Clone, Debug, Default)]
struct TileChunk {
    floors: Vec<PlacedDt1Ref>,
    shadows: Vec<PlacedDt1Ref>,
    lower_walls: Vec<PlacedDt1Ref>,
    upper_walls: Vec<PlacedDt1Ref>,
    roofs: Vec<PlacedDt1Ref>,
}

/// Spatially-chunked (8×8-tile) zero-copy tile store for live multi-room levels across Acts I–V.
///
/// Every tile references its decoded bitmap via `Arc<Dt1>` + tile index with zero pixel cloning,
/// and viewport culling visits only the chunks intersecting the active `640x480`/`800x600` view.
#[derive(Clone, Debug, Default)]
pub struct LegacyTileMap {
    chunks: HashMap<(i32, i32), TileChunk>,
    tile_count: usize,
}

impl LegacyTileMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.chunks.clear();
        self.tile_count = 0;
    }

    pub fn tile_count(&self) -> usize {
        self.tile_count
    }

    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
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
        let corners = [
            (cam_ix - half_w, cam_iy - half_h),
            (cam_ix + half_w, cam_iy - half_h),
            (cam_ix - half_w, cam_iy + half_h),
            (cam_ix + half_w, cam_iy + half_h),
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
        // Special warp / invisible map-marker orientations (10, 11) are never drawn in world space.
        if matches!(orientation, 10 | 11) {
            return;
        }
        let sub_index = ((packed >> 8) & 0xFF) as i32;
        let main_index = ((packed >> 20) & 0x3F) as i32;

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
            let placed = PlacedDt1Ref {
                tile_x,
                tile_y,
                tile,
            };
            let chunk = self.chunks.entry(key).or_default();
            match ori {
                0 => chunk.floors.push(placed),
                15 => chunk.roofs.push(placed),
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
        for ty in 0..room.height {
            for tx in 0..room.width {
                let idx = ty * room.width + tx;
                let world_tx = origin_tile_x + tx as i32;
                let world_ty = origin_tile_y + ty as i32;

                for layer in &room.floor_layers {
                    let cell = layer[idx];
                    if cell.visible {
                        self.add_packed_tile(world_tx, world_ty, 0, cell.raw, library, seed);
                    }
                }

                let shadow_cell = room.shadow_layer[idx];
                if shadow_cell.visible {
                    self.add_packed_tile(world_tx, world_ty, 13, shadow_cell.raw, library, seed);
                }

                for layer in &room.wall_layers {
                    let cell = layer[idx];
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

/// Software classic Diablo II 2D isometric frame compositor.
pub struct LegacyRenderer {
    config: LegacyRenderConfig,
    frame: LegacyFrame,
    tint_buf: Vec<[f32; 3]>,
    light_acc: Vec<f32>,
    tint_weights: Vec<f32>,
    floor_idx: Vec<usize>,
    lower_idx: Vec<usize>,
    roof_idx: Vec<usize>,
    sort_scratch: Vec<SortItem>,
    chunk_floors: Vec<PlacedDt1Ref>,
    chunk_shadows: Vec<PlacedDt1Ref>,
    chunk_lowers: Vec<PlacedDt1Ref>,
    chunk_uppers: Vec<PlacedDt1Ref>,
    chunk_roofs: Vec<PlacedDt1Ref>,
}

impl LegacyRenderer {
    /// Creates a new software legacy renderer with the requested configuration.
    pub fn new(config: LegacyRenderConfig) -> Self {
        let (width, height) = config.resolution.dimensions();
        let pixels = (width as usize) * (height as usize);
        Self {
            config,
            frame: LegacyFrame {
                width,
                height,
                indexed: vec![0; pixels],
                lightmap: vec![31; pixels],
                rgba: vec![0; pixels * 4],
            },
            tint_buf: vec![[1.0, 1.0, 1.0]; pixels],
            light_acc: vec![0.0; pixels],
            tint_weights: vec![0.0; pixels],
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

    /// Updates renderer configuration, reallocating internal buffers if resolution changed.
    pub fn set_config(&mut self, config: LegacyRenderConfig) {
        self.config = config;
        let (width, height) = config.resolution.dimensions();
        if self.frame.width != width || self.frame.height != height {
            let pixels = (width as usize) * (height as usize);
            self.frame.width = width;
            self.frame.height = height;
            self.frame.indexed.resize(pixels, 0);
            self.frame.lightmap.resize(pixels, 31);
            self.frame.rgba.resize(pixels * 4, 0);
            self.tint_buf.resize(pixels, [1.0, 1.0, 1.0]);
            self.light_acc.resize(pixels, 0.0);
            self.tint_weights.resize(pixels, 0.0);
        }
    }

    /// Returns the active renderer configuration.
    pub fn config(&self) -> LegacyRenderConfig {
        self.config
    }

    /// Returns the most recently rendered frame.
    pub fn frame(&self) -> &LegacyFrame {
        &self.frame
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

        // Pass 1: Classic 2D radial lightmap (Low = 8x8, Medium = 4x4, High = per-pixel + tint).
        self.build_lightmap_from_slice(
            &scene.lights,
            scene.ambient_light,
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
            let (dx, dy) = world_to_screen((placed.tile_x * 5) as f32, (placed.tile_y * 5) as f32);
            let (sx, sy) = placed.tile.screen_origin(dx, dy);
            blit_dt1_tile(
                &mut self.frame.indexed,
                &self.frame.lightmap,
                w,
                h,
                &placed.tile,
                sx,
                sy,
                pl2,
                LegacyBlendMode::Opaque,
                true,
            );
        }

        // Pass 3: Shadow pass (viewport-culled DT1 shadow tiles + projected actor shadows).
        for placed in &scene.shadows {
            if !in_view(placed.tile_x, placed.tile_y) {
                continue;
            }
            let (dx, dy) = world_to_screen((placed.tile_x * 5) as f32, (placed.tile_y * 5) as f32);
            let (sx, sy) = placed.tile.screen_origin(dx, dy);
            blit_dt1_shadow(
                &mut self.frame.indexed,
                w,
                h,
                &placed.tile,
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
            let (dx, dy) = world_to_screen((placed.tile_x * 5) as f32, (placed.tile_y * 5) as f32);
            let (sx, sy) = placed.tile.screen_origin(dx, dy);
            blit_dt1_tile(
                &mut self.frame.indexed,
                &self.frame.lightmap,
                w,
                h,
                &placed.tile,
                sx,
                sy,
                pl2,
                LegacyBlendMode::Opaque,
                false,
            );
        }

        // Pass 4b: Y-sorted upper walls, actors (hero/monsters/NPCs/objects), and missiles.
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
        for (idx, actor) in scene.actors.iter().enumerate() {
            let (ax, ay) = world_to_screen(actor.world_x, actor.world_y);
            if ax >= -256 && ax <= w + 256 && ay >= -256 && ay <= h + 256 {
                self.sort_scratch.push(SortItem::Actor { idx, depth_y: ay });
            }
        }
        for (idx, missile) in scene.missiles.iter().enumerate() {
            let (mx, my) = world_to_screen(missile.world_x, missile.world_y);
            if mx >= -256 && mx <= w + 256 && my >= -256 && my <= h + 256 {
                self.sort_scratch.push(SortItem::Missile { idx, depth_y: my });
            }
        }
        self.sort_scratch.sort_by_key(|item| item.sort_key());

        for i in 0..self.sort_scratch.len() {
            match self.sort_scratch[i] {
                SortItem::UpperWall { idx, .. } => {
                    let placed = &scene.upper_walls[idx];
                    let (dx, dy) =
                        world_to_screen((placed.tile_x * 5) as f32, (placed.tile_y * 5) as f32);
                    let (sx, sy) = placed.tile.screen_origin(dx, dy);
                    blit_dt1_tile(
                        &mut self.frame.indexed,
                        &self.frame.lightmap,
                        w,
                        h,
                        &placed.tile,
                        sx,
                        sy,
                        pl2,
                        LegacyBlendMode::Opaque,
                        false,
                    );
                }
                SortItem::Actor { idx, .. } => {
                    let actor = &scene.actors[idx];
                    let (ax, ay) = world_to_screen(actor.world_x, actor.world_y);
                    draw_actor(
                        &mut self.frame.indexed,
                        &self.frame.lightmap,
                        w,
                        h,
                        actor,
                        ax,
                        ay,
                        pl2,
                    );
                }
                SortItem::Missile { idx, .. } => {
                    let missile = &scene.missiles[idx];
                    let (mx, my) = world_to_screen(missile.world_x, missile.world_y);
                    draw_missile(
                        &mut self.frame.indexed,
                        &self.frame.lightmap,
                        w,
                        h,
                        missile,
                        mx,
                        my - missile.z_px,
                        pl2,
                    );
                }
            }
        }

        // Pass 5: Roof pass with automatic indoor roof cutaway when hero stands beneath a roof.
        let hero_under_roof = scene.hero_pos.is_some_and(|(hx, hy)| {
            let htx = (hx / 5.0).floor() as i32;
            let hty = (hy / 5.0).floor() as i32;
            scene
                .roofs
                .iter()
                .any(|r| (r.tile_x - htx).abs() <= 1 && (r.tile_y - hty).abs() <= 1)
        });
        let cutaway_center = if hero_under_roof {
            scene
                .hero_pos
                .map(|(hx, hy)| ((hx / 5.0).floor() as i32, (hy / 5.0).floor() as i32))
        } else {
            None
        };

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
            if let Some((cx, cy)) = cutaway_center {
                if (placed.tile_x - cx).abs() <= scene.roof_cutaway_radius_tiles
                    && (placed.tile_y - cy).abs() <= scene.roof_cutaway_radius_tiles
                {
                    continue;
                }
            }
            let (dx, dy) = world_to_screen((placed.tile_x * 5) as f32, (placed.tile_y * 5) as f32);
            let (sx, sy) = placed.tile.screen_origin(dx, dy);
            blit_dt1_tile(
                &mut self.frame.indexed,
                &self.frame.lightmap,
                w,
                h,
                &placed.tile,
                sx,
                sy,
                pl2,
                LegacyBlendMode::Opaque,
                false,
            );
        }

        self.resolve_palette_to_rgba(pl2, !scene.lights.is_empty());
        &self.frame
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
                let Some(chunk) = tile_map.chunks.get(&(cx, cy)) else {
                    continue;
                };
                for t in &chunk.floors {
                    if in_view(t.tile_x, t.tile_y) {
                        self.chunk_floors.push(t.clone());
                    }
                }
                for t in &chunk.shadows {
                    if in_view(t.tile_x, t.tile_y) {
                        self.chunk_shadows.push(t.clone());
                    }
                }
                for t in &chunk.lower_walls {
                    if in_view(t.tile_x, t.tile_y) {
                        self.chunk_lowers.push(t.clone());
                    }
                }
                for t in &chunk.upper_walls {
                    if in_view(t.tile_x, t.tile_y) {
                        self.chunk_uppers.push(t.clone());
                    }
                }
                for t in &chunk.roofs {
                    if in_view(t.tile_x, t.tile_y) {
                        self.chunk_roofs.push(t.clone());
                    }
                }
            }
        }

        self.frame.indexed.fill(0);
        self.build_lightmap_from_slice(lights, ambient_light, camera_world_x, camera_world_y);

        let world_to_screen = |wx: f32, wy: f32| -> (i32, i32) {
            let (ix, iy) = iso_project(wx, wy);
            (
                half_w + ix.round() as i32 - cam_ix,
                half_h + iy.round() as i32 - cam_iy,
            )
        };

        // Pass 2: Floors
        self.chunk_floors
            .sort_unstable_by_key(|t| (t.tile_x + t.tile_y, t.tile_x));
        for placed in &self.chunk_floors {
            let tile = placed.tile.tile();
            let (dx, dy) = world_to_screen((placed.tile_x * 5) as f32, (placed.tile_y * 5) as f32);
            let (sx, sy) = tile.screen_origin(dx, dy);
            blit_dt1_tile(
                &mut self.frame.indexed,
                &self.frame.lightmap,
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

        // Pass 3: Shadows
        for placed in &self.chunk_shadows {
            let tile = placed.tile.tile();
            let (dx, dy) = world_to_screen((placed.tile_x * 5) as f32, (placed.tile_y * 5) as f32);
            let (sx, sy) = tile.screen_origin(dx, dy);
            blit_dt1_shadow(
                &mut self.frame.indexed,
                w,
                h,
                tile,
                sx,
                sy,
                pl2,
                self.config.blended_shadows,
            );
        }
        for actor in actors {
            if !actor.cast_shadow {
                continue;
            }
            let (ax, ay) = world_to_screen(actor.world_x, actor.world_y);
            if ax < -256 || ax > w + 256 || ay < -256 || ay > h + 256 {
                continue;
            }
            draw_actor_shadow(
                &mut self.frame.indexed,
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
            .sort_unstable_by_key(|t| (t.tile_x + t.tile_y, t.tile_x));
        for placed in &self.chunk_lowers {
            let tile = placed.tile.tile();
            let (dx, dy) = world_to_screen((placed.tile_x * 5) as f32, (placed.tile_y * 5) as f32);
            let (sx, sy) = tile.screen_origin(dx, dy);
            blit_dt1_tile(
                &mut self.frame.indexed,
                &self.frame.lightmap,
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

        // Pass 4b: Y-sorted upper walls, actors, and missiles
        self.sort_scratch.clear();
        for (idx, placed) in self.chunk_uppers.iter().enumerate() {
            let (_, dy) = world_to_screen(
                (placed.tile_x * 5) as f32 + 2.5,
                (placed.tile_y * 5) as f32 + 2.5,
            );
            self.sort_scratch.push(SortItem::UpperWall { idx, depth_y: dy });
        }
        for (idx, actor) in actors.iter().enumerate() {
            let (ax, ay) = world_to_screen(actor.world_x, actor.world_y);
            if ax >= -256 && ax <= w + 256 && ay >= -256 && ay <= h + 256 {
                self.sort_scratch.push(SortItem::Actor { idx, depth_y: ay });
            }
        }
        for (idx, missile) in missiles.iter().enumerate() {
            let (mx, my) = world_to_screen(missile.world_x, missile.world_y);
            if mx >= -256 && mx <= w + 256 && my >= -256 && my <= h + 256 {
                self.sort_scratch.push(SortItem::Missile { idx, depth_y: my });
            }
        }
        self.sort_scratch.sort_by_key(|item| item.sort_key());

        for i in 0..self.sort_scratch.len() {
            match self.sort_scratch[i] {
                SortItem::UpperWall { idx, .. } => {
                    let placed = &self.chunk_uppers[idx];
                    let tile = placed.tile.tile();
                    let (dx, dy) =
                        world_to_screen((placed.tile_x * 5) as f32, (placed.tile_y * 5) as f32);
                    let (sx, sy) = tile.screen_origin(dx, dy);
                    blit_dt1_tile(
                        &mut self.frame.indexed,
                        &self.frame.lightmap,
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
                SortItem::Actor { idx, .. } => {
                    let actor = &actors[idx];
                    let (ax, ay) = world_to_screen(actor.world_x, actor.world_y);
                    draw_actor(
                        &mut self.frame.indexed,
                        &self.frame.lightmap,
                        w,
                        h,
                        actor,
                        ax,
                        ay,
                        pl2,
                    );
                }
                SortItem::Missile { idx, .. } => {
                    let missile = &missiles[idx];
                    let (mx, my) = world_to_screen(missile.world_x, missile.world_y);
                    draw_missile(
                        &mut self.frame.indexed,
                        &self.frame.lightmap,
                        w,
                        h,
                        missile,
                        mx,
                        my - missile.z_px,
                        pl2,
                    );
                }
            }
        }

        // Pass 5: Roofs with indoor cutaway
        let hero_under_roof = hero_pos.is_some_and(|(hx, hy)| {
            let htx = (hx / 5.0).floor() as i32;
            let hty = (hy / 5.0).floor() as i32;
            self.chunk_roofs
                .iter()
                .any(|r| (r.tile_x - htx).abs() <= 1 && (r.tile_y - hty).abs() <= 1)
        });
        let cutaway_center = if hero_under_roof {
            hero_pos.map(|(hx, hy)| ((hx / 5.0).floor() as i32, (hy / 5.0).floor() as i32))
        } else {
            None
        };

        self.chunk_roofs
            .sort_unstable_by_key(|t| (t.tile_x + t.tile_y, t.tile_x));
        for placed in &self.chunk_roofs {
            if let Some((cx, cy)) = cutaway_center {
                if (placed.tile_x - cx).abs() <= roof_cutaway_radius_tiles
                    && (placed.tile_y - cy).abs() <= roof_cutaway_radius_tiles
                {
                    continue;
                }
            }
            let tile = placed.tile.tile();
            let (dx, dy) = world_to_screen((placed.tile_x * 5) as f32, (placed.tile_y * 5) as f32);
            let (sx, sy) = tile.screen_origin(dx, dy);
            blit_dt1_tile(
                &mut self.frame.indexed,
                &self.frame.lightmap,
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

        self.resolve_palette_to_rgba(pl2, !lights.is_empty());
        &self.frame
    }

    fn resolve_palette_to_rgba(&mut self, pl2: &Pl2, has_lights: bool) {
        let lut = gamma_contrast_lut(self.config.gamma, self.config.contrast);
        let rgba_table = pl2.base_palette.to_rgba_table(&lut);
        let apply_tint =
            self.config.lighting_quality == LegacyLightingQuality::High && has_lights;

        for (i, &color_idx) in self.frame.indexed.iter().enumerate() {
            let [mut r, mut g, mut b, a] = rgba_table[color_idx as usize];
            if apply_tint && color_idx != 0 && self.tint_weights[i] > 0.0 {
                let [tr, tg, tb] = self.tint_buf[i];
                r = ((r as f32 * tr).round().clamp(0.0, 255.0)) as u8;
                g = ((g as f32 * tg).round().clamp(0.0, 255.0)) as u8;
                b = ((b as f32 * tb).round().clamp(0.0, 255.0)) as u8;
            }
            let off = i * 4;
            self.frame.rgba[off] = r;
            self.frame.rgba[off + 1] = g;
            self.frame.rgba[off + 2] = b;
            self.frame.rgba[off + 3] = a;
        }
    }

    fn build_lightmap_from_slice(
        &mut self,
        lights: &[LegacyLight],
        ambient_light: u8,
        cam_x: f32,
        cam_y: f32,
    ) {
        let w = self.frame.width as usize;
        let h = self.frame.height as usize;
        let max_lvl_u8 = (PL2_LIGHT_LEVELS - 1) as u8;
        let max_lvl = f32::from(max_lvl_u8);
        let ambient_u8 = ambient_light.min(max_lvl_u8);
        let ambient = f32::from(ambient_u8);

        self.frame.lightmap.fill(ambient_u8);
        self.tint_weights.fill(0.0);
        if lights.is_empty() {
            self.tint_buf.fill([1.0, 1.0, 1.0]);
            return;
        }

        let step = match self.config.lighting_quality {
            LegacyLightingQuality::Low => 8usize,
            LegacyLightingQuality::Medium => 4usize,
            LegacyLightingQuality::High => 1usize,
        };
        let compute_tint = self.config.lighting_quality == LegacyLightingQuality::High;

        let half_w = (w as f32) * 0.5;
        let half_h = (h as f32) * 0.5;
        let (cam_ix, cam_iy) = iso_project(cam_x, cam_y);

        // Precompute screen-space positions and cull offscreen lights before rasterizing.
        let mut visible_lights = Vec::with_capacity(lights.len());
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
            visible_lights.push((sx, sy, rx, l.intensity.clamp(0.0, 1.0), l.tint_rgb));
        }
        if visible_lights.is_empty() {
            if compute_tint {
                self.tint_buf.fill([1.0, 1.0, 1.0]);
            }
            return;
        }

        self.light_acc.fill(ambient);
        if compute_tint {
            self.tint_buf.fill([1.0, 1.0, 1.0]);
        }

        // Rasterize each light only over its tight screen-space bounding box.
        for &(lx, ly, radius, intensity, tint) in &visible_lights {
            let r_sq = radius * radius;
            let inv_r = 1.0 / radius;
            let ry = radius * 0.5;
            let min_x = (((lx - radius).floor() as isize).max(0) as usize / step) * step;
            let max_x = (((lx + radius).ceil() as isize).min(w as isize).max(0) as usize).min(w);
            let min_y = (((ly - ry).floor() as isize).max(0) as usize / step) * step;
            let max_y = (((ly + ry).ceil() as isize).min(h as isize).max(0) as usize).min(h);

            let has_color_tint = compute_tint
                && ((tint[0] - 1.0).abs() > 1e-4
                    || (tint[1] - 1.0).abs() > 1e-4
                    || (tint[2] - 1.0).abs() > 1e-4);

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
                            let contrib = falloff * intensity * max_lvl;
                            let w_t = if has_color_tint {
                                falloff * intensity * 0.35
                            } else {
                                0.0
                            };
                            let x_end = (x + step).min(w);
                            for by in y..y_end {
                                let row = by * w;
                                for bx in x..x_end {
                                    let idx = row + bx;
                                    let next = (self.light_acc[idx] + contrib).min(max_lvl);
                                    self.light_acc[idx] = next;
                                    self.frame.lightmap[idx] =
                                        next.round().clamp(0.0, max_lvl) as u8;
                                    if w_t > 0.0 {
                                        let dst_t = &mut self.tint_buf[idx];
                                        dst_t[0] = (dst_t[0] + (tint[0] - 1.0) * w_t).clamp(0.75, 1.30);
                                        dst_t[1] = (dst_t[1] + (tint[1] - 1.0) * w_t).clamp(0.75, 1.30);
                                        dst_t[2] = (dst_t[2] + (tint[2] - 1.0) * w_t).clamp(0.75, 1.30);
                                        self.tint_weights[idx] += w_t;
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

#[allow(clippy::too_many_arguments)]
fn blit_dt1_tile(
    dst: &mut [u8],
    lightmap: &[u8],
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
    for sy in y_start..y_end {
        let src_row = (sy as usize) * twu;
        let dst_row = ((dst_y + sy) as usize) * fb_wu;
        for sx in x_start..x_end {
            let s_idx = src_row + sx as usize;
            if tile.opaque_mask[s_idx] == 0 {
                continue;
            }
            let raw = tile.pixels[s_idx];
            if raw == 0 && !allow_zero_if_opaque {
                continue;
            }
            let d_idx = dst_row + (dst_x + sx) as usize;
            let lit = pl2.apply_light(raw, lightmap[d_idx]);
            dst[d_idx] = blend_pixel(pl2, blend, lit, dst[d_idx]);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_dt1_shadow(
    dst: &mut [u8],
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
    for sy in y_start..y_end {
        let src_row = (sy as usize) * twu;
        let py = dst_y + sy;
        let dst_row = (py as usize) * fb_wu;
        for sx in x_start..x_end {
            let s_idx = src_row + sx as usize;
            if tile.opaque_mask[s_idx] == 0 || tile.pixels[s_idx] == 0 {
                continue;
            }
            let px = dst_x + sx;
            let d_idx = dst_row + px as usize;
            if blended_shadows {
                dst[d_idx] = pl2.darken(dst[d_idx]);
            } else if ((px + py) & 1) == 0 {
                // Classic non-blended dithered shadow pattern.
                dst[d_idx] = 0;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_actor_shadow(
    dst: &mut [u8],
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
/// and sheared diagonally to the top-right from the unit's feet at `(anchor_x, anchor_y)`).
#[allow(clippy::too_many_arguments)]
fn blit_projected_shadow(
    dst: &mut [u8],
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
            if blended_shadows {
                dst[d_idx] = pl2.darken(dst[d_idx]);
            } else if ((px + py) & 1) == 0 {
                dst[d_idx] = 0;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_actor(
    dst: &mut [u8],
    lightmap: &[u8],
    fb_w: i32,
    fb_h: i32,
    actor: &LegacyActor,
    anchor_x: i32,
    anchor_y: i32,
    pl2: &Pl2,
) {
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
                    fb_w,
                    fb_h,
                    &layer.frame.pixels,
                    layer.frame.width as i32,
                    layer.frame.height as i32,
                    anchor_x + layer.frame.offset_x,
                    anchor_y + layer.frame.offset_y,
                    pl2,
                    layer.palshift,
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
                let (ox, oy) = f.draw_origin();
                blit_indexed_sprite(
                    dst,
                    lightmap,
                    fb_w,
                    fb_h,
                    &f.pixels,
                    f.width as i32,
                    f.height as i32,
                    anchor_x + ox,
                    anchor_y + oy,
                    pl2,
                    palshift.as_ref(),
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
                blit_indexed_sprite(
                    dst,
                    lightmap,
                    fb_w,
                    fb_h,
                    &f.pixels,
                    f.width as i32,
                    f.height as i32,
                    anchor_x + f.offset_x,
                    anchor_y + f.offset_y,
                    pl2,
                    palshift.as_ref(),
                    *blend,
                    actor.selected,
                    false,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_missile(
    dst: &mut [u8],
    lightmap: &[u8],
    fb_w: i32,
    fb_h: i32,
    missile: &LegacyMissile,
    anchor_x: i32,
    anchor_y: i32,
    pl2: &Pl2,
) {
    match &missile.sprite {
        LegacyMissileSprite::Dc6 {
            sprite,
            direction,
            frame,
        } => {
            if let Some(f) = sprite.frame(*direction, *frame) {
                let (ox, oy) = f.draw_origin();
                blit_indexed_sprite(
                    dst,
                    lightmap,
                    fb_w,
                    fb_h,
                    &f.pixels,
                    f.width as i32,
                    f.height as i32,
                    anchor_x + ox,
                    anchor_y + oy,
                    pl2,
                    None,
                    missile.blend,
                    false,
                    missile.full_bright,
                );
            }
        }
        LegacyMissileSprite::Dcc {
            sprite,
            direction,
            frame,
        } => {
            if let Some(f) = sprite.frame(*direction, *frame) {
                blit_indexed_sprite(
                    dst,
                    lightmap,
                    fb_w,
                    fb_h,
                    &f.pixels,
                    f.width as i32,
                    f.height as i32,
                    anchor_x + f.offset_x,
                    anchor_y + f.offset_y,
                    pl2,
                    None,
                    missile.blend,
                    false,
                    missile.full_bright,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_indexed_sprite(
    dst: &mut [u8],
    lightmap: &[u8],
    fb_w: i32,
    fb_h: i32,
    pixels: &[u8],
    sw: i32,
    sh: i32,
    dst_x: i32,
    dst_y: i32,
    pl2: &Pl2,
    palshift: Option<&LayerPalShift>,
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
    for sy in y_start..y_end {
        let src_row = (sy as usize) * swu;
        let dst_row = ((dst_y + sy) as usize) * fb_wu;
        for sx in x_start..x_end {
            let mut color = pixels[src_row + sx as usize];
            if color == 0 {
                continue;
            }
            if let Some(ps) = palshift {
                color = ps.palshift.remap(ps.table_index, color);
                if color == 0 {
                    continue;
                }
            }
            let d_idx = dst_row + (dst_x + sx) as usize;
            if selected {
                color = pl2.highlight_selected(color);
            } else if !full_bright {
                color = pl2.apply_light(color, lightmap[d_idx]);
            }
            dst[d_idx] = blend_pixel(pl2, blend, color, dst[d_idx]);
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
