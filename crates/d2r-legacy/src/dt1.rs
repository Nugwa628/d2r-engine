//! Classic Diablo II DT1 isometric map tile decoder, DS1 room loader,
//! `lvltypes.txt` / `lvlprest.txt` helpers, and rarity-weighted tile selector.

use crate::{read_i16_le, read_i32_le, read_u16_le, read_u32_le, LegacyError, Result};
use std::collections::HashMap;
use std::sync::Arc;

const DT1_VERSION_MAJOR: i32 = 7;
const DT1_VERSION_MINOR: i32 = 6;
const DT1_HEADER_SIZE: usize = 276;
const DT1_TILE_HEADER_SIZE: usize = 96;
const DT1_BLOCK_HEADER_SIZE: usize = 20;

/// Classic Diablo II animated DT1 tile playback speed in frames per second
/// (water, lava, and animated floor/wall sequences).
pub const DT1_ANIM_FPS: f32 = 10.0;

/// Computes the deterministic looping frame index for an animated DT1 tile at `anim_time_s`.
#[inline]
pub fn dt1_anim_frame_index(anim_time_s: f32, fps: f32, frame_count: usize) -> usize {
    if frame_count <= 1 || !anim_time_s.is_finite() || !fps.is_finite() || fps <= 0.0 {
        return 0;
    }
    let steps = (anim_time_s.max(0.0) * fps).floor() as u64;
    (steps % (frame_count as u64)) as usize
}

/// Isometric 32×16 subtile diamond row layout (15 rows, 256 bytes total).
const ISO_X_JUMP: [usize; 15] = [14, 12, 10, 8, 6, 4, 2, 0, 2, 4, 6, 8, 10, 12, 14];
const ISO_ROW_LEN: [usize; 15] = [4, 8, 12, 16, 20, 24, 28, 32, 28, 24, 20, 16, 12, 8, 4];

/// Tile lookup key matching classic Diablo II map rooms (`(orientation, main_index, sub_index)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Dt1TileKey {
    pub orientation: i32,
    pub main_index: i32,
    pub sub_index: i32,
}

/// Block encoding inside a DT1 tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dt1BlockEncoding {
    /// 32×16 isometric diamond (256 literal bytes, `format == 1`).
    Isometric,
    /// 32×32 RLE-encoded sub-block (`format != 1`).
    Rle,
}

/// Metadata for a single 32×16 or 32×32 block inside a DT1 tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dt1BlockHeader {
    pub x: i16,
    pub y: i16,
    pub grid_x: u8,
    pub grid_y: u8,
    pub format: u16,
    pub encoding: Dt1BlockEncoding,
    pub length: u32,
    pub file_offset: u32,
}

/// Contiguous horizontal opaque pixel run `(x_start, x_len)` within one DT1 tile row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dt1RowSpan {
    pub x_start: u16,
    pub x_len: u16,
}

/// Precomputed per-row opaque spans in CSR layout for branchless DT1 blitting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dt1OpaqueSpans {
    pub row_offsets: Vec<u32>,
    pub spans: Vec<Dt1RowSpan>,
    pub has_zero_opaque_pixel: bool,
}

impl Dt1OpaqueSpans {
    /// Builds compact per-row opaque runs from `pixels` and `opaque_mask`.
    pub fn from_mask(
        pixel_width: u32,
        pixel_height: u32,
        pixels: &[u8],
        opaque_mask: &[u8],
    ) -> Self {
        let w = pixel_width as usize;
        let h = pixel_height as usize;
        if w == 0 || h == 0 || opaque_mask.len() < w.saturating_mul(h) || pixels.len() < w.saturating_mul(h) {
            return Self::default();
        }
        let mut row_offsets = Vec::with_capacity(h + 1);
        let mut spans = Vec::with_capacity(h);
        let mut has_zero_opaque_pixel = false;
        let limit_w = w.min(u16::MAX as usize);
        for y in 0..h {
            row_offsets.push(spans.len() as u32);
            let row_off = y * w;
            let mask_row = &opaque_mask[row_off..row_off + limit_w];
            let pix_row = &pixels[row_off..row_off + limit_w];
            let mut x = 0usize;
            while x < limit_w {
                if mask_row[x] == 0 {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < limit_w && mask_row[x] != 0 {
                    if pix_row[x] == 0 {
                        has_zero_opaque_pixel = true;
                    }
                    x += 1;
                }
                spans.push(Dt1RowSpan {
                    x_start: start as u16,
                    x_len: (x - start) as u16,
                });
            }
        }
        row_offsets.push(spans.len() as u32);
        Self {
            row_offsets,
            spans,
            has_zero_opaque_pixel,
        }
    }

    /// Returns the opaque `(x_start, x_len)` runs for row `y`.
    #[inline]
    pub fn row_spans(&self, y: usize) -> &[Dt1RowSpan] {
        if y + 1 >= self.row_offsets.len() {
            return &[];
        }
        let start = self.row_offsets[y] as usize;
        let end = self.row_offsets[y + 1] as usize;
        &self.spans[start..end]
    }
}

/// A single decoded DT1 map tile with its metadata, 5×5 subtile flags, and indexed pixel bitmap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dt1Tile {
    pub direction: i32,
    pub roof_height: u16,
    pub sound: u8,
    pub animated: bool,
    pub height: i32,
    pub width: i32,
    pub orientation: i32,
    pub main_index: i32,
    pub sub_index: i32,
    pub rarity: i32,
    pub subtile_flags: [u8; 25],
    pub blocks: Vec<Dt1BlockHeader>,
    /// Leftmost pixel X relative to the tile's 160px-wide diamond left edge (`0..160`).
    pub origin_x: i32,
    /// Topmost pixel Y relative to the tile's baseline (`0` for floors/roofs, `0` = diamond bottom for walls).
    pub origin_y: i32,
    pub pixel_width: u32,
    pub pixel_height: u32,
    /// Row-major palette indices (`0` = transparent).
    pub pixels: Vec<u8>,
    /// Bitmask of valid opaque pixels (1 = drawn pixel, 0 = transparent). Allows index 0 inside floor diamonds.
    pub opaque_mask: Vec<u8>,
    /// Precomputed contiguous opaque row spans built once at DT1 decode.
    pub opaque_spans: Dt1OpaqueSpans,
}

impl Dt1Tile {
    /// Builds [`Dt1OpaqueSpans`] from a tile's pixel buffer and opaque mask.
    pub fn opaque_spans_from_mask(
        pixel_width: u32,
        pixel_height: u32,
        pixels: &[u8],
        opaque_mask: &[u8],
    ) -> Dt1OpaqueSpans {
        Dt1OpaqueSpans::from_mask(pixel_width, pixel_height, pixels, opaque_mask)
    }
    /// Returns the lookup key `(orientation, main_index, sub_index)`.
    #[inline]
    pub fn key(&self) -> Dt1TileKey {
        Dt1TileKey {
            orientation: self.orientation,
            main_index: self.main_index,
            sub_index: self.sub_index,
        }
    }

    /// Returns the tile's `rarity` header field, which stores selection weight on static tiles
    /// and the sequential 0-based frame index on animated DT1 tiles.
    #[inline]
    pub fn rarity_or_frame_index(&self) -> i32 {
        self.rarity
    }

    /// Returns `true` for classic Diablo II animated floor tiles (`orientation == 0 && direction == 0`,
    /// used by Act I–III water and Act IV River of Flame / Chaos Sanctuary lava).
    #[inline]
    pub fn is_animated_floor(&self) -> bool {
        self.orientation == 0 && self.direction == 0
    }

    /// Returns `true` if the tile is marked as an animated floor (`orientation == 0 && direction == 0`)
    /// or carries a non-zero animation/material flag byte in its DT1 header.
    #[inline]
    pub fn is_animated(&self) -> bool {
        self.is_animated_floor() || self.animated
    }

    /// Computes the screen-space top-left `(x, y)` where `self.pixels` should be blitted,
    /// given the tile diamond's top corner `(diamond_top_x, diamond_top_y)`.
    ///
    /// Classic DT1 coordinate conventions:
    /// - Floor (`orientation == 0`): block `(0, 0)` sits at `(diamond_top_x - 80, diamond_top_y)`.
    /// - Roof (`orientation == 15`): like floor, raised upward by `roof_height` pixels.
    /// - Walls / shadows / trees (`1..=14`): block `y == 0` sits at the diamond bottom (`diamond_top_y + 80`).
    /// - Lower walls (`orientation >= 16`): offset downward by `96` pixels below the wall baseline.
    #[inline]
    pub fn screen_origin(&self, diamond_top_x: i32, diamond_top_y: i32) -> (i32, i32) {
        let base_x = diamond_top_x - 80 + self.origin_x;
        let base_y = match self.orientation {
            0 => diamond_top_y + self.origin_y,
            15 => diamond_top_y - i32::from(self.roof_height) + self.origin_y,
            o if o >= 16 => diamond_top_y + 80 + 96 + self.origin_y,
            _ => diamond_top_y + 80 + self.origin_y,
        };
        (base_x, base_y)
    }
}

/// Decoded DT1 tile archive (`data/global/tiles/**/*.dt1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dt1 {
    pub version: (i32, i32),
    pub tiles: Vec<Dt1Tile>,
}

impl Dt1 {
    /// Parses a DT1 binary buffer and decodes every tile's isometric and RLE blocks.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < DT1_HEADER_SIZE {
            return Err(LegacyError::Truncated {
                offset: 0,
                expected: DT1_HEADER_SIZE,
                actual: bytes.len(),
            });
        }
        let v1 = read_i32_le(bytes, 0)?;
        let v2 = read_i32_le(bytes, 4)?;
        if v1 != DT1_VERSION_MAJOR || v2 != DT1_VERSION_MINOR {
            return Err(LegacyError::InvalidHeader {
                format: "DT1",
                detail: format!("unsupported version ({v1}, {v2}), expected (7, 6)"),
            });
        }

        let tile_count = read_i32_le(bytes, 268)?;
        let body_offset = read_i32_le(bytes, 272)?;
        if tile_count < 0 || body_offset < 0 {
            return Err(LegacyError::InvalidHeader {
                format: "DT1",
                detail: format!("negative tile_count={tile_count} or body_offset={body_offset}"),
            });
        }
        let tile_count = tile_count as usize;
        let body_offset = body_offset as usize;
        let headers_end = body_offset
            .checked_add(tile_count.saturating_mul(DT1_TILE_HEADER_SIZE))
            .ok_or_else(|| LegacyError::InvalidHeader {
                format: "DT1",
                detail: "tile header table overflow".into(),
            })?;
        if headers_end > bytes.len() {
            return Err(LegacyError::Truncated {
                offset: body_offset,
                expected: headers_end,
                actual: bytes.len(),
            });
        }

        let mut tiles = Vec::with_capacity(tile_count);
        for idx in 0..tile_count {
            let off = body_offset + idx * DT1_TILE_HEADER_SIZE;
            let direction = read_i32_le(bytes, off)?;
            let roof_height = read_u16_le(bytes, off + 4)?;
            let sound = bytes[off + 6];
            let animated = bytes[off + 7] != 0;
            let height = read_i32_le(bytes, off + 8)?;
            let width = read_i32_le(bytes, off + 12)?;
            let orientation = read_i32_le(bytes, off + 20)?;
            let main_index = read_i32_le(bytes, off + 24)?;
            let sub_index = read_i32_le(bytes, off + 28)?;
            let rarity = read_i32_le(bytes, off + 32)?;

            let mut subtile_flags = [0u8; 25];
            subtile_flags.copy_from_slice(&bytes[off + 40..off + 65]);

            let block_ptr = read_i32_le(bytes, off + 72)?;
            let _block_datas_len = read_i32_le(bytes, off + 76)?;
            let block_count = read_i32_le(bytes, off + 80)?;
            if block_ptr < 0 || block_count < 0 {
                return Err(LegacyError::CorruptPayload {
                    format: "DT1",
                    detail: format!("tile {idx}: negative block_ptr or block_count"),
                });
            }
            let block_ptr = block_ptr as usize;
            let block_count = block_count as usize;

            let mut blocks = Vec::with_capacity(block_count);
            let mut min_x = i32::MAX;
            let mut min_y = i32::MAX;
            let mut max_x = i32::MIN;
            let mut max_y = i32::MIN;

            for b in 0..block_count {
                let boff = block_ptr + b * DT1_BLOCK_HEADER_SIZE;
                if boff + DT1_BLOCK_HEADER_SIZE > bytes.len() {
                    return Err(LegacyError::Truncated {
                        offset: boff,
                        expected: boff + DT1_BLOCK_HEADER_SIZE,
                        actual: bytes.len(),
                    });
                }
                let bx = read_i16_le(bytes, boff)?;
                let by = read_i16_le(bytes, boff + 2)?;
                let grid_x = bytes[boff + 6];
                let grid_y = bytes[boff + 7];
                let format = read_u16_le(bytes, boff + 8)?;
                let length = read_i32_le(bytes, boff + 10)?;
                let file_offset = read_i32_le(bytes, boff + 16)?;
                if length < 0 || file_offset < 0 {
                    return Err(LegacyError::CorruptPayload {
                        format: "DT1",
                        detail: format!("tile {idx} block {b}: negative length or file_offset"),
                    });
                }
                let encoding = if format == 1 {
                    Dt1BlockEncoding::Isometric
                } else {
                    Dt1BlockEncoding::Rle
                };
                let bh = match encoding {
                    Dt1BlockEncoding::Isometric => 16,
                    Dt1BlockEncoding::Rle => 32,
                };
                min_x = min_x.min(i32::from(bx));
                min_y = min_y.min(i32::from(by));
                max_x = max_x.max(i32::from(bx) + 32);
                max_y = max_y.max(i32::from(by) + bh);

                blocks.push(Dt1BlockHeader {
                    x: bx,
                    y: by,
                    grid_x,
                    grid_y,
                    format,
                    encoding,
                    length: length as u32,
                    file_offset: file_offset as u32,
                });
            }

            let (origin_x, origin_y, pixel_width, pixel_height, pixels, opaque_mask, opaque_spans) =
                if blocks.is_empty() {
                    (0, 0, 0, 0, Vec::new(), Vec::new(), Dt1OpaqueSpans::default())
                } else {
                    let pw = (max_x - min_x) as usize;
                    let ph = (max_y - min_y) as usize;
                    let mut pixels = vec![0u8; pw * ph];
                    let mut opaque_mask = vec![0u8; pw * ph];
                    for blk in &blocks {
                        let data_start = block_ptr
                            .checked_add(blk.file_offset as usize)
                            .ok_or_else(|| LegacyError::CorruptPayload {
                                format: "DT1",
                                detail: "block data offset overflow".into(),
                            })?;
                        let data_end = data_start
                            .checked_add(blk.length as usize)
                            .ok_or_else(|| LegacyError::CorruptPayload {
                                format: "DT1",
                                detail: "block data length overflow".into(),
                            })?;
                        let data = bytes.get(data_start..data_end).ok_or(LegacyError::Truncated {
                            offset: data_start,
                            expected: data_end,
                            actual: bytes.len(),
                        })?;

                        let dst_x0 = (i32::from(blk.x) - min_x) as usize;
                        let dst_y0 = (i32::from(blk.y) - min_y) as usize;

                        match blk.encoding {
                            Dt1BlockEncoding::Isometric => {
                                decode_iso_block(
                                    data,
                                    &mut pixels,
                                    &mut opaque_mask,
                                    pw,
                                    ph,
                                    dst_x0,
                                    dst_y0,
                                )?;
                            }
                            Dt1BlockEncoding::Rle => {
                                decode_rle_block(
                                    data,
                                    &mut pixels,
                                    &mut opaque_mask,
                                    pw,
                                    ph,
                                    dst_x0,
                                    dst_y0,
                                );
                            }
                        }
                    }
                    let opaque_spans =
                        Dt1OpaqueSpans::from_mask(pw as u32, ph as u32, &pixels, &opaque_mask);
                    (min_x, min_y, pw as u32, ph as u32, pixels, opaque_mask, opaque_spans)
                };

            tiles.push(Dt1Tile {
                direction,
                roof_height,
                sound,
                animated,
                height,
                width,
                orientation,
                main_index,
                sub_index,
                rarity,
                subtile_flags,
                blocks,
                origin_x,
                origin_y,
                pixel_width,
                pixel_height,
                pixels,
                opaque_mask,
                opaque_spans,
            });
        }

        Ok(Self {
            version: (v1, v2),
            tiles,
        })
    }
}

fn decode_iso_block(
    data: &[u8],
    pixels: &mut [u8],
    opaque_mask: &mut [u8],
    stride: usize,
    height: usize,
    dst_x0: usize,
    dst_y0: usize,
) -> Result<()> {
    if data.len() < 256 {
        return Err(LegacyError::CorruptPayload {
            format: "DT1",
            detail: format!("isometric block length {} < 256", data.len()),
        });
    }
    let mut cursor = 0usize;
    for row in 0..15 {
        let x_start = dst_x0 + ISO_X_JUMP[row];
        let y = dst_y0 + row;
        let run = ISO_ROW_LEN[row];
        if y < height {
            let row_off = y * stride;
            for i in 0..run {
                let x = x_start + i;
                let px = data[cursor + i];
                if x < stride {
                    pixels[row_off + x] = px;
                    opaque_mask[row_off + x] = 1;
                }
            }
        }
        cursor += run;
    }
    Ok(())
}

fn decode_rle_block(
    data: &[u8],
    pixels: &mut [u8],
    opaque_mask: &mut [u8],
    stride: usize,
    height: usize,
    dst_x0: usize,
    dst_y0: usize,
) {
    let mut cursor = 0usize;
    let mut x = 0usize;
    let mut y = 0usize;
    while cursor + 2 <= data.len() {
        let skip = data[cursor] as usize;
        let draw = data[cursor + 1] as usize;
        cursor += 2;
        if skip == 0 && draw == 0 {
            x = 0;
            y += 1;
        } else {
            x += skip;
            let avail = draw.min(data.len() - cursor);
            let py = dst_y0 + y;
            if py < height {
                let row_off = py * stride;
                for i in 0..avail {
                    let px_idx = data[cursor + i];
                    let px = dst_x0 + x + i;
                    if px < stride && px_idx != 0 {
                        pixels[row_off + px] = px_idx;
                        opaque_mask[row_off + px] = 1;
                    }
                }
            }
            cursor += avail;
            x += draw;
        }
    }
}

/// Zero-copy handle referencing one decoded [`Dt1Tile`] inside a shared `Arc<Dt1>`.
#[derive(Clone, Debug)]
pub struct Dt1TileRef {
    pub dt1: Arc<Dt1>,
    pub tile_idx: usize,
}

impl Dt1TileRef {
    /// Borrows the underlying decoded [`Dt1Tile`].
    #[inline]
    pub fn tile(&self) -> &Dt1Tile {
        &self.dt1.tiles[self.tile_idx]
    }
}

/// Combined indexed library of one or more DT1 archives for a level type,
/// supporting deterministic rarity-weighted static selection and sequential
/// frame-indexed animated tile lookup.
#[derive(Clone, Debug, Default)]
pub struct Dt1Library {
    archives: Vec<Arc<Dt1>>,
    /// Maps `(orientation, main_index, sub_index)` -> list of `(archive_idx, tile_idx)`.
    index: HashMap<Dt1TileKey, Vec<(usize, usize)>>,
    /// Cached ordered frame sequences for animated DT1 tile keys (e.g. water, lava, torches).
    animated_sequences: HashMap<Dt1TileKey, Arc<[Dt1TileRef]>>,
}

impl Dt1Library {
    /// Creates an empty tile library.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a decoded DT1 archive and indexes all of its tiles and animated sequences.
    pub fn add_dt1(&mut self, dt1: Arc<Dt1>) {
        let archive_idx = self.archives.len();
        let mut touched_keys = Vec::new();
        for (tile_idx, tile) in dt1.tiles.iter().enumerate() {
            let key = tile.key();
            let entry = self.index.entry(key).or_default();
            if entry.last().is_none_or(|&(a, _)| a != archive_idx) {
                touched_keys.push(key);
            }
            entry.push((archive_idx, tile_idx));
        }
        self.archives.push(dt1);
        for key in touched_keys {
            self.rebuild_animation_sequence(key);
        }
    }

    fn rebuild_animation_sequence(&mut self, key: Dt1TileKey) {
        let Some(entries) = self.index.get(&key) else {
            self.animated_sequences.remove(&key);
            return;
        };
        if entries.len() < 2 {
            self.animated_sequences.remove(&key);
            return;
        }

        // Case 1: Classic Diablo II animated floor (`orientation == 0 && direction == 0`),
        // e.g. Act I/II/III rivers & water and Act IV lava.
        let mut seq_indices: Option<Vec<(usize, usize)>> = None;
        if key.orientation == 0 {
            let mut floor_anim: Vec<(usize, usize)> = entries
                .iter()
                .copied()
                .filter(|&(a, t)| self.archives[a].tiles[t].direction == 0)
                .collect();
            if floor_anim.len() >= 2 {
                // If multiple archives define the same animated floor key, keep the first
                // archive that provides a full sequence so adjacent frames stay coherent.
                let first_arch = floor_anim[0].0;
                let same_arch_count = floor_anim.iter().filter(|&&(a, _)| a == first_arch).count();
                if same_arch_count >= 2 && same_arch_count < floor_anim.len() {
                    floor_anim.retain(|&(a, _)| a == first_arch);
                }
                floor_anim.sort_by_key(|&(a, t)| self.archives[a].tiles[t].rarity);
                seq_indices = Some(floor_anim);
            }
        }

        // Case 2: Explicitly flagged animated tile sequence (floors or walls/torches) whose
        // `rarity_or_frame_index` values form a sequential `0..N` frame sequence.
        // Requiring sequential `0..N` distinguishes animated tiles from static Act V snow floors
        // whose upper material-flag byte is non-zero (`0x0200`) but whose `rarity` holds static weights.
        if seq_indices.is_none() {
            let mut flagged: Vec<(usize, usize)> = entries
                .iter()
                .copied()
                .filter(|&(a, t)| self.archives[a].tiles[t].animated)
                .collect();
            if flagged.len() >= 2 {
                let first_arch = flagged[0].0;
                let same_arch_count = flagged.iter().filter(|&&(a, _)| a == first_arch).count();
                if same_arch_count >= 2 && same_arch_count < flagged.len() {
                    flagged.retain(|&(a, _)| a == first_arch);
                }
                flagged.sort_by_key(|&(a, t)| self.archives[a].tiles[t].rarity);
                let is_sequential = flagged
                    .iter()
                    .enumerate()
                    .all(|(i, &(a, t))| self.archives[a].tiles[t].rarity == i as i32);
                if is_sequential {
                    seq_indices = Some(flagged);
                }
            }
        }

        if let Some(ordered) = seq_indices {
            let refs: Vec<Dt1TileRef> = ordered
                .into_iter()
                .map(|(a, t)| Dt1TileRef {
                    dt1: Arc::clone(&self.archives[a]),
                    tile_idx: t,
                })
                .collect();
            self.animated_sequences.insert(key, Arc::from(refs));
        } else {
            self.animated_sequences.remove(&key);
        }
    }

    /// Total number of unique `(orientation, main_index, sub_index)` keys indexed.
    pub fn key_count(&self) -> usize {
        self.index.len()
    }

    /// Total number of animated multi-frame tile keys indexed in this library.
    pub fn animated_key_count(&self) -> usize {
        self.animated_sequences.len()
    }

    /// Returns `true` if `(orientation, main_index, sub_index)` is a multi-frame animated tile sequence.
    pub fn is_animated_key(&self, orientation: i32, main_index: i32, sub_index: i32) -> bool {
        self.animated_sequences.contains_key(&Dt1TileKey {
            orientation,
            main_index,
            sub_index,
        })
    }

    /// Returns the number of animation frames for `(orientation, main_index, sub_index)`,
    /// or `0` if the key is static or missing.
    pub fn animation_frame_count(&self, orientation: i32, main_index: i32, sub_index: i32) -> usize {
        self.animated_sequences
            .get(&Dt1TileKey {
                orientation,
                main_index,
                sub_index,
            })
            .map_or(0, |seq| seq.len())
    }

    /// Returns the shared ordered animation frame sequence for `(orientation, main_index, sub_index)`.
    pub fn animation_frames(
        &self,
        orientation: i32,
        main_index: i32,
        sub_index: i32,
    ) -> Option<Arc<[Dt1TileRef]>> {
        self.animated_sequences
            .get(&Dt1TileKey {
                orientation,
                main_index,
                sub_index,
            })
            .cloned()
    }

    /// Borrows the complete map of animated tile sequences indexed in this library.
    pub fn animated_sequences(&self) -> &HashMap<Dt1TileKey, Arc<[Dt1TileRef]>> {
        &self.animated_sequences
    }

    /// Returns all candidate tile variants for `(orientation, main_index, sub_index)`.
    pub fn variants(&self, orientation: i32, main_index: i32, sub_index: i32) -> Vec<&Dt1Tile> {
        let key = Dt1TileKey {
            orientation,
            main_index,
            sub_index,
        };
        let Some(entries) = self.index.get(&key) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|&(a, t)| &self.archives[a].tiles[t])
            .collect()
    }

    /// Deterministically selects one tile variant matching `(orientation, main_index, sub_index)`
    /// using classic Diablo II rarity weights and a deterministic spatial hash of `(seed, tile_x, tile_y)`.
    /// For animated tile sequences, returns frame `0`.
    pub fn select(
        &self,
        orientation: i32,
        main_index: i32,
        sub_index: i32,
        seed: u64,
        tile_x: i32,
        tile_y: i32,
    ) -> Option<&Dt1Tile> {
        if let Some(seq) = self.animated_sequences.get(&Dt1TileKey {
            orientation,
            main_index,
            sub_index,
        }) {
            return seq.first().map(|r| r.tile());
        }
        let (a, t) = self.select_indices(orientation, main_index, sub_index, seed, tile_x, tile_y)?;
        Some(&self.archives[a].tiles[t])
    }

    /// Selects the tile for `(orientation, main_index, sub_index)` at `anim_time_s`:
    /// advances sequentially through animation frames at [`DT1_ANIM_FPS`] for animated keys,
    /// or falls back to deterministic rarity-weighted [`Self::select`] for static keys.
    #[allow(clippy::too_many_arguments)]
    pub fn select_at_time(
        &self,
        orientation: i32,
        main_index: i32,
        sub_index: i32,
        seed: u64,
        tile_x: i32,
        tile_y: i32,
        anim_time_s: f32,
    ) -> Option<&Dt1Tile> {
        if let Some(seq) = self.animated_sequences.get(&Dt1TileKey {
            orientation,
            main_index,
            sub_index,
        }) {
            let idx = dt1_anim_frame_index(anim_time_s, DT1_ANIM_FPS, seq.len());
            return seq.get(idx).map(|r| r.tile());
        }
        self.select(orientation, main_index, sub_index, seed, tile_x, tile_y)
    }

    /// Zero-copy variant of [`Self::select`] returning an `Arc<Dt1>`-backed [`Dt1TileRef`].
    pub fn select_ref(
        &self,
        orientation: i32,
        main_index: i32,
        sub_index: i32,
        seed: u64,
        tile_x: i32,
        tile_y: i32,
    ) -> Option<Dt1TileRef> {
        if let Some(seq) = self.animated_sequences.get(&Dt1TileKey {
            orientation,
            main_index,
            sub_index,
        }) {
            return seq.first().cloned();
        }
        let (a, t) = self.select_indices(orientation, main_index, sub_index, seed, tile_x, tile_y)?;
        Some(Dt1TileRef {
            dt1: Arc::clone(&self.archives[a]),
            tile_idx: t,
        })
    }

    /// Zero-copy time-varying variant of [`Self::select_at_time`].
    #[allow(clippy::too_many_arguments)]
    pub fn select_ref_at_time(
        &self,
        orientation: i32,
        main_index: i32,
        sub_index: i32,
        seed: u64,
        tile_x: i32,
        tile_y: i32,
        anim_time_s: f32,
    ) -> Option<Dt1TileRef> {
        if let Some(seq) = self.animated_sequences.get(&Dt1TileKey {
            orientation,
            main_index,
            sub_index,
        }) {
            let idx = dt1_anim_frame_index(anim_time_s, DT1_ANIM_FPS, seq.len());
            return seq.get(idx).cloned();
        }
        self.select_ref(orientation, main_index, sub_index, seed, tile_x, tile_y)
    }

    fn select_indices(
        &self,
        orientation: i32,
        main_index: i32,
        sub_index: i32,
        seed: u64,
        tile_x: i32,
        tile_y: i32,
    ) -> Option<(usize, usize)> {
        let key = Dt1TileKey {
            orientation,
            main_index,
            sub_index,
        };
        let entries = self.index.get(&key)?;
        if entries.len() == 1 {
            return Some(entries[0]);
        }

        let total_weight: u64 = entries
            .iter()
            .map(|&(a, t)| self.archives[a].tiles[t].rarity.max(0) as u64)
            .sum();

        if total_weight == 0 {
            return Some(entries[0]);
        }

        let hash = splitmix64(
            seed ^ ((tile_x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
                ^ ((tile_y as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)),
        );
        let mut pick = hash % total_weight;
        for &(a, t) in entries {
            let tile = &self.archives[a].tiles[t];
            let w = tile.rarity.max(0) as u64;
            if w == 0 {
                continue;
            }
            if pick < w {
                return Some((a, t));
            }
            pick -= w;
        }

        Some(entries[0])
    }
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Decoded classic Diablo II `.ds1` map room (versions 8..=18) for direct legacy 2D rendering.
#[derive(Clone, Debug)]
pub struct Ds1Room {
    pub version: u32,
    pub width: usize,
    pub height: usize,
    pub act: u32,
    pub tile_files: Vec<String>,
    /// Wall layers: each layer holds `width * height` `(prop_bits, orientation)` cells.
    pub wall_layers: Vec<Vec<Ds1WallCell>>,
    /// Floor layers: each layer holds `width * height` cells.
    pub floor_layers: Vec<Vec<Ds1TileCell>>,
    /// Shadow layer: `width * height` cells.
    pub shadow_layer: Vec<Ds1TileCell>,
}

/// Unpacked DS1 floor or shadow cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ds1TileCell {
    pub raw: u32,
    pub prop1: u8,
    pub sub_index: i32,
    pub main_index: i32,
    pub visible: bool,
}

impl Ds1TileCell {
    pub fn from_raw(raw: u32) -> Self {
        let prop1 = (raw & 0xFF) as u8;
        let sub_index = ((raw >> 8) & 0xFF) as i32;
        let main_index = ((raw >> 20) & 0x3F) as i32;
        Self {
            raw,
            prop1,
            sub_index,
            main_index,
            visible: prop1 != 0 && (raw & 0x8000_0000) == 0,
        }
    }
}

/// Unpacked DS1 wall cell combining the prop word and orientation word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ds1WallCell {
    pub raw_prop: u32,
    pub orientation: i32,
    pub main_index: i32,
    pub sub_index: i32,
    pub visible: bool,
}

impl Ds1WallCell {
    pub fn from_raw(raw_prop: u32, raw_orientation: u32) -> Self {
        let prop1 = (raw_prop & 0xFF) as u8;
        let sub_index = ((raw_prop >> 8) & 0xFF) as i32;
        let main_index = ((raw_prop >> 20) & 0x3F) as i32;
        let orientation = (raw_orientation & 0xFF) as i32;
        Self {
            raw_prop,
            orientation,
            main_index,
            sub_index,
            visible: prop1 != 0 && (raw_prop & 0x8000_0000) == 0,
        }
    }
}

impl Ds1Room {
    /// Parses a classic `.ds1` map room file (versions 8..=18).
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut at = 0usize;
        let read_u32 = |pos: &mut usize| -> Result<u32> {
            let v = read_u32_le(bytes, *pos)?;
            *pos += 4;
            Ok(v)
        };

        let version = read_u32(&mut at)?;
        if !(8..=18).contains(&version) {
            return Err(LegacyError::InvalidHeader {
                format: "DS1",
                detail: format!("unsupported version {version}"),
            });
        }
        let width = (read_u32(&mut at)? as usize) + 1;
        let height = (read_u32(&mut at)? as usize) + 1;
        let act = if version >= 8 { read_u32(&mut at)? } else { 0 };
        let tag = if version >= 10 { read_u32(&mut at)? } else { 0 };
        let file_count = read_u32(&mut at)? as usize;

        let mut tile_files = Vec::with_capacity(file_count);
        for _ in 0..file_count {
            let nul = bytes
                .get(at..)
                .and_then(|s| s.iter().position(|&b| b == 0))
                .ok_or_else(|| LegacyError::CorruptPayload {
                    format: "DS1",
                    detail: "unterminated tile filename".into(),
                })?;
            let raw_name = String::from_utf8_lossy(&bytes[at..at + nul]).into_owned();
            tile_files.push(raw_name);
            at += nul + 1;
        }
        if (9..14).contains(&version) {
            at += 8;
        }
        let num_walls = read_u32(&mut at)? as usize;
        let num_floors = if version >= 16 {
            read_u32(&mut at)? as usize
        } else {
            1
        };
        let cells = width.checked_mul(height).ok_or_else(|| LegacyError::InvalidHeader {
            format: "DS1",
            detail: "room dimensions overflow".into(),
        })?;

        let mut wall_layers = Vec::with_capacity(num_walls);
        for _ in 0..num_walls {
            let mut props = Vec::with_capacity(cells);
            for _ in 0..cells {
                props.push(read_u32(&mut at)?);
            }
            let mut oris = Vec::with_capacity(cells);
            for _ in 0..cells {
                oris.push(read_u32(&mut at)?);
            }
            let layer = props
                .into_iter()
                .zip(oris)
                .map(|(p, o)| Ds1WallCell::from_raw(p, o))
                .collect();
            wall_layers.push(layer);
        }

        let mut floor_layers = Vec::with_capacity(num_floors);
        for _ in 0..num_floors {
            let mut layer = Vec::with_capacity(cells);
            for _ in 0..cells {
                layer.push(Ds1TileCell::from_raw(read_u32(&mut at)?));
            }
            floor_layers.push(layer);
        }

        let mut shadow_layer = Vec::with_capacity(cells);
        for _ in 0..cells {
            shadow_layer.push(Ds1TileCell::from_raw(read_u32(&mut at)?));
        }

        if tag == 1 || tag == 2 {
            at = at.saturating_add(cells * 4);
        }

        Ok(Self {
            version,
            width,
            height,
            act,
            tile_files,
            wall_layers,
            floor_layers,
            shadow_layer,
        })
    }
}

/// Parses `data/global/excel/lvltypes.txt` and returns the DT1 CASC paths (`data/global/tiles/...`)
/// registered for level type `lvl_type_id`.
pub fn parse_lvltypes_dt1_paths(lvltypes_bytes: &[u8], lvl_type_id: u32) -> Vec<String> {
    let text = String::from_utf8_lossy(lvltypes_bytes);
    let mut lines = text.lines();
    let Some(header_line) = lines.next() else {
        return Vec::new();
    };
    let headers: Vec<&str> = header_line.split('\t').collect();
    let Some(id_col) = headers.iter().position(|&h| h.eq_ignore_ascii_case("Id")) else {
        return Vec::new();
    };
    let file_cols: Vec<usize> = headers
        .iter()
        .enumerate()
        .filter_map(|(i, h)| h.starts_with("File ").then_some(i))
        .collect();

    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let Ok(id) = cols.get(id_col).copied().unwrap_or("").trim().parse::<u32>() else {
            continue;
        };
        if id != lvl_type_id {
            continue;
        }
        let mut out = Vec::new();
        for &col in &file_cols {
            let raw = cols.get(col).copied().unwrap_or("").trim();
            if raw.is_empty() || raw == "0" {
                continue;
            }
            let norm = raw.replace('\\', "/").to_ascii_lowercase();
            let path = if norm.starts_with("data/") {
                norm
            } else {
                format!("data/global/tiles/{norm}")
            };
            out.push(path);
        }
        return out;
    }
    Vec::new()
}

/// Parses `data/global/excel/lvlprest.txt` and returns the `.ds1` CASC paths for preset `def_id`.
pub fn parse_lvlprest_ds1_paths(lvlprest_bytes: &[u8], def_id: u32) -> Vec<String> {
    let text = String::from_utf8_lossy(lvlprest_bytes);
    let mut lines = text.lines();
    let Some(header_line) = lines.next() else {
        return Vec::new();
    };
    let headers: Vec<&str> = header_line.split('\t').collect();
    let Some(def_col) = headers.iter().position(|&h| h.eq_ignore_ascii_case("Def")) else {
        return Vec::new();
    };
    let file_cols: Vec<usize> = headers
        .iter()
        .enumerate()
        .filter_map(|(i, h)| h.starts_with("File").then_some(i))
        .collect();

    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let Ok(def) = cols.get(def_col).copied().unwrap_or("").trim().parse::<u32>() else {
            continue;
        };
        if def != def_id {
            continue;
        }
        let mut out = Vec::new();
        for &col in &file_cols {
            let raw = cols.get(col).copied().unwrap_or("").trim();
            if raw.is_empty() || raw == "0" {
                continue;
            }
            let norm = raw.replace('\\', "/").to_ascii_lowercase();
            let path = if norm.starts_with("data/") {
                norm
            } else {
                format!("data/global/tiles/{norm}")
            };
            out.push(path);
        }
        return out;
    }
    Vec::new()
}

/// Parsed `lvlprest.txt` preset entry preserving exact `File1..=File6` slot positions and `Dt1Mask`.
#[derive(Clone, Debug, Default)]
pub struct LvlPrestEntry {
    pub files: [Option<String>; 6],
    pub dt1_mask: u32,
    pub size_x: i32,
    pub size_y: i32,
    pub kill_edge: bool,
}

/// Parses `data/global/excel/lvltypes.txt` into a map of `Id -> [Option<String>; 32]`
/// preserving exact `File 1`..`File 32` bit positions for `Dt1Mask` selection.
pub fn parse_lvltypes_table(lvltypes_bytes: &[u8]) -> HashMap<u32, [Option<String>; 32]> {
    let text = String::from_utf8_lossy(lvltypes_bytes);
    let mut lines = text.lines();
    let Some(header_line) = lines.next() else {
        return HashMap::new();
    };
    let headers: Vec<&str> = header_line.split('\t').collect();
    let Some(id_col) = headers.iter().position(|&h| h.eq_ignore_ascii_case("Id")) else {
        return HashMap::new();
    };
    let file_cols: [Option<usize>; 32] = std::array::from_fn(|i| {
        let name = format!("File {}", i + 1);
        headers.iter().position(|&h| h.eq_ignore_ascii_case(&name))
    });

    let mut map = HashMap::new();
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let Ok(id) = cols.get(id_col).copied().unwrap_or("").trim().parse::<u32>() else {
            continue;
        };
        let files: [Option<String>; 32] = std::array::from_fn(|i| {
            let col = file_cols[i]?;
            let raw = cols.get(col).copied().unwrap_or("").trim();
            if raw.is_empty() || raw == "0" {
                return None;
            }
            let norm = raw.replace('\\', "/").to_ascii_lowercase();
            Some(if norm.starts_with("data/") {
                norm
            } else {
                format!("data/global/tiles/{norm}")
            })
        });
        map.insert(id, files);
    }
    map
}

/// Selects DT1 CASC paths for `lvl_type_id` using `dt1_mask` (if `dt1_mask == 0`, returns all non-empty files).
pub fn select_lvltype_dt1s(
    table: &HashMap<u32, [Option<String>; 32]>,
    lvl_type_id: u32,
    dt1_mask: u32,
) -> Vec<String> {
    let Some(slots) = table.get(&lvl_type_id) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (i, slot) in slots.iter().enumerate() {
        if dt1_mask != 0 && ((dt1_mask >> i) & 1) == 0 {
            continue;
        }
        if let Some(path) = slot {
            out.push(path.clone());
        }
    }
    out
}

/// Parses `data/global/excel/lvlprest.txt` into a map of `Def -> LvlPrestEntry`.
pub fn parse_lvlprest_table(lvlprest_bytes: &[u8]) -> HashMap<u32, LvlPrestEntry> {
    let text = String::from_utf8_lossy(lvlprest_bytes);
    let mut lines = text.lines();
    let Some(header_line) = lines.next() else {
        return HashMap::new();
    };
    let headers: Vec<&str> = header_line.split('\t').collect();
    let Some(def_col) = headers.iter().position(|&h| h.eq_ignore_ascii_case("Def")) else {
        return HashMap::new();
    };
    let dt1_mask_col = headers.iter().position(|&h| h.eq_ignore_ascii_case("Dt1Mask"));
    let size_x_col = headers.iter().position(|&h| h.eq_ignore_ascii_case("SizeX"));
    let size_y_col = headers.iter().position(|&h| h.eq_ignore_ascii_case("SizeY"));
    let kill_edge_col = headers.iter().position(|&h| h.eq_ignore_ascii_case("KillEdge"));
    let file_cols: [Option<usize>; 6] = std::array::from_fn(|i| {
        let name = format!("File{}", i + 1);
        headers.iter().position(|&h| h.eq_ignore_ascii_case(&name))
    });

    let mut map = HashMap::new();
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        let Ok(def) = cols.get(def_col).copied().unwrap_or("").trim().parse::<u32>() else {
            continue;
        };
        let files: [Option<String>; 6] = std::array::from_fn(|i| {
            let col = file_cols[i]?;
            let raw = cols.get(col).copied().unwrap_or("").trim();
            if raw.is_empty() || raw == "0" {
                return None;
            }
            let norm = raw.replace('\\', "/").to_ascii_lowercase();
            Some(if norm.starts_with("data/") {
                norm
            } else {
                format!("data/global/tiles/{norm}")
            })
        });
        let dt1_mask = dt1_mask_col
            .and_then(|c| cols.get(c))
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(0);
        let size_x = size_x_col
            .and_then(|c| cols.get(c))
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0);
        let size_y = size_y_col
            .and_then(|c| cols.get(c))
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0);
        let kill_edge = kill_edge_col
            .and_then(|c| cols.get(c))
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(0)
            != 0;
        map.insert(
            def,
            LvlPrestEntry {
                files,
                dt1_mask,
                size_x,
                size_y,
                kill_edge,
            },
        );
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ds1_cells_mark_bit31_hidden_as_invisible() {
        let visible_floor = Ds1TileCell::from_raw((3 << 20) | (2 << 8) | 0x02);
        assert!(visible_floor.visible);

        let hidden_floor = Ds1TileCell::from_raw(0x8000_0000 | (3 << 20) | (2 << 8) | 0x02);
        assert!(!hidden_floor.visible);

        let empty_floor = Ds1TileCell::from_raw((3 << 20) | (2 << 8));
        assert!(!empty_floor.visible);

        let visible_wall = Ds1WallCell::from_raw((5 << 20) | (1 << 8) | 0x01, 1);
        assert!(visible_wall.visible);

        let hidden_wall = Ds1WallCell::from_raw(0x8000_0000 | (5 << 20) | (1 << 8) | 0x01, 1);
        assert!(!hidden_wall.visible);
    }

    #[test]
    fn parse_lvlprest_reads_kill_edge_flag() {
        let table = b"Name\tDef\tKillEdge\tSizeX\tSizeY\tFile1\tDt1Mask\n\
TownA\t863\t1\t64\t64\tAct5/Town/town.ds1\t3\n\
TownB\t1\t0\t40\t40\tAct1/Town/townN1.ds1\t1\n";
        let parsed = parse_lvlprest_table(table);
        assert!(parsed[&863].kill_edge);
        assert!(!parsed[&1].kill_edge);
    }

    #[test]
    fn opaque_spans_match_iso_diamond_rows() {
        let mut pixels = vec![0u8; 32 * 16];
        let mut mask = vec![0u8; 32 * 16];
        let data = vec![42u8; 256];
        decode_iso_block(&data, &mut pixels, &mut mask, 32, 16, 0, 0).unwrap();
        let spans = Dt1OpaqueSpans::from_mask(32, 16, &pixels, &mask);
        assert!(!spans.has_zero_opaque_pixel);
        for row in 0..15 {
            assert_eq!(
                spans.row_spans(row),
                &[Dt1RowSpan {
                    x_start: ISO_X_JUMP[row] as u16,
                    x_len: ISO_ROW_LEN[row] as u16,
                }]
            );
        }
        assert!(spans.row_spans(15).is_empty());
    }

    #[test]
    fn opaque_spans_handle_gaps_empty_rows_and_zero_opaque_pixels() {
        let w = 10u32;
        let h = 4u32;
        let mut mask = vec![0u8; (w * h) as usize];
        let mut pixels = vec![0u8; (w * h) as usize];
        for x in [1, 2, 5, 7, 8, 9] {
            mask[10 + x] = 1;
            pixels[10 + x] = (x as u8) + 10;
        }
        for x in 0..10 {
            mask[20 + x] = 1;
            pixels[20 + x] = if x == 4 { 0 } else { 77 };
        }
        let spans = Dt1OpaqueSpans::from_mask(w, h, &pixels, &mask);
        assert!(spans.has_zero_opaque_pixel);
        assert!(spans.row_spans(0).is_empty());
        assert_eq!(
            spans.row_spans(1),
            &[
                Dt1RowSpan { x_start: 1, x_len: 2 },
                Dt1RowSpan { x_start: 5, x_len: 1 },
                Dt1RowSpan { x_start: 7, x_len: 3 },
            ]
        );
        assert_eq!(spans.row_spans(2), &[Dt1RowSpan { x_start: 0, x_len: 10 }]);
        assert!(spans.row_spans(3).is_empty());
    }
}
