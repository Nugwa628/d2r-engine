//! Classic Diablo II DC6 multi-direction, multi-frame RLE sprite decoder
//! (`data/global/ui/**/*.dc6`, `data/global/items/**/*.dc6`, `data/global/missiles/**/*.dc6`).

use crate::{read_i32_le, read_u32_le, LegacyError, Result};

const DC6_VERSION: i32 = 6;
const DC6_HEADER_SIZE: usize = 24;
const DC6_FRAME_HEADER_SIZE: usize = 32;

/// A single decoded DC6 sprite frame in top-down row-major indexed pixels (`0` = transparent).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dc6Frame {
    pub flip: bool,
    pub width: u32,
    pub height: u32,
    pub offset_x: i32,
    pub offset_y: i32,
    /// Top-down row-major palette indices (`width * height`), `0` = transparent.
    pub pixels: Vec<u8>,
}

impl Dc6Frame {
    /// Returns the top-left `(x, y)` draw offset relative to the sprite anchor `(0, 0)`.
    ///
    /// For standard bottom-up (`flip == false`) DC6 frames, `offset_y` is the bottom edge
    /// relative to the anchor, so the top edge sits at `offset_y - height as i32`.
    #[inline]
    pub fn draw_origin(&self) -> (i32, i32) {
        if self.flip {
            (self.offset_x, self.offset_y)
        } else {
            (self.offset_x, self.offset_y - self.height as i32)
        }
    }
}

/// Decoded DC6 sprite archive containing `directions * frames_per_direction` frames.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dc6 {
    pub version: i32,
    pub flags: u32,
    pub encoding: u32,
    pub termination: [u8; 4],
    pub directions: u32,
    pub frames_per_direction: u32,
    pub frames: Vec<Dc6Frame>,
}

impl Dc6 {
    /// Parses a DC6 binary buffer and decodes all direction/frame scanlines.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < DC6_HEADER_SIZE {
            return Err(LegacyError::Truncated {
                offset: 0,
                expected: DC6_HEADER_SIZE,
                actual: bytes.len(),
            });
        }
        let version = read_i32_le(bytes, 0)?;
        if version != DC6_VERSION {
            return Err(LegacyError::InvalidHeader {
                format: "DC6",
                detail: format!("unsupported version {version}, expected 6"),
            });
        }
        let flags = read_u32_le(bytes, 4)?;
        let encoding = read_u32_le(bytes, 8)?;
        let termination = [bytes[12], bytes[13], bytes[14], bytes[15]];
        let directions = read_u32_le(bytes, 16)?;
        let frames_per_direction = read_u32_le(bytes, 20)?;

        let total_frames = (directions as usize)
            .checked_mul(frames_per_direction as usize)
            .ok_or_else(|| LegacyError::InvalidHeader {
                format: "DC6",
                detail: "frame count overflow".into(),
            })?;
        let ptr_table_end = DC6_HEADER_SIZE
            .checked_add(total_frames.saturating_mul(4))
            .ok_or_else(|| LegacyError::InvalidHeader {
                format: "DC6",
                detail: "frame pointer table overflow".into(),
            })?;
        if ptr_table_end > bytes.len() {
            return Err(LegacyError::Truncated {
                offset: DC6_HEADER_SIZE,
                expected: ptr_table_end,
                actual: bytes.len(),
            });
        }

        let mut frames = Vec::with_capacity(total_frames);
        for idx in 0..total_frames {
            let ptr = read_u32_le(bytes, DC6_HEADER_SIZE + idx * 4)? as usize;
            let hdr_end = ptr
                .checked_add(DC6_FRAME_HEADER_SIZE)
                .ok_or_else(|| LegacyError::CorruptPayload {
                    format: "DC6",
                    detail: format!("frame {idx} pointer overflow"),
                })?;
            if hdr_end > bytes.len() {
                return Err(LegacyError::Truncated {
                    offset: ptr,
                    expected: hdr_end,
                    actual: bytes.len(),
                });
            }

            let flip = read_u32_le(bytes, ptr)? != 0;
            let width = read_u32_le(bytes, ptr + 4)?;
            let height = read_u32_le(bytes, ptr + 8)?;
            let offset_x = read_i32_le(bytes, ptr + 12)?;
            let offset_y = read_i32_le(bytes, ptr + 16)?;
            let length = read_u32_le(bytes, ptr + 28)? as usize;

            let data_end = hdr_end
                .checked_add(length)
                .ok_or_else(|| LegacyError::CorruptPayload {
                    format: "DC6",
                    detail: format!("frame {idx} length overflow"),
                })?;
            let rle = bytes.get(hdr_end..data_end).ok_or(LegacyError::Truncated {
                offset: hdr_end,
                expected: data_end,
                actual: bytes.len(),
            })?;

            let w = width as usize;
            let h = height as usize;
            let pixel_count = w.checked_mul(h).ok_or_else(|| LegacyError::CorruptPayload {
                format: "DC6",
                detail: format!("frame {idx} dimensions {w}x{h} overflow"),
            })?;
            let mut pixels = vec![0u8; pixel_count];

            if w > 0 && h > 0 {
                let mut x = 0usize;
                let mut y = if flip { 0usize } else { h - 1 };
                let mut cursor = 0usize;
                while cursor < rle.len() {
                    let b = rle[cursor];
                    cursor += 1;
                    if b == 0x80 {
                        x = 0;
                        if flip {
                            y += 1;
                            if y >= h {
                                break;
                            }
                        } else if y == 0 {
                            break;
                        } else {
                            y -= 1;
                        }
                    } else if (b & 0x80) != 0 {
                        x += (b & 0x7F) as usize;
                    } else {
                        let run = (b as usize).min(rle.len() - cursor);
                        let row_off = y * w;
                        for i in 0..run {
                            let px = x + i;
                            if px < w {
                                pixels[row_off + px] = rle[cursor + i];
                            }
                        }
                        cursor += run;
                        x += run;
                    }
                }
            }

            frames.push(Dc6Frame {
                flip,
                width,
                height,
                offset_x,
                offset_y,
                pixels,
            });
        }

        Ok(Self {
            version,
            flags,
            encoding,
            termination,
            directions,
            frames_per_direction,
            frames,
        })
    }

    /// Returns the frame at `(direction, frame)` if in bounds.
    #[inline]
    pub fn frame(&self, direction: usize, frame: usize) -> Option<&Dc6Frame> {
        if direction >= self.directions as usize || frame >= self.frames_per_direction as usize {
            return None;
        }
        self.frames
            .get(direction * self.frames_per_direction as usize + frame)
    }
}
