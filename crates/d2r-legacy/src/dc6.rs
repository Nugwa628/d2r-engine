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
            let next_block = read_u32_le(bytes, ptr + 24)?;
            let length = read_u32_le(bytes, ptr + 28)? as usize;

            // Some classic UI DC6 frames encode `next_block == 0` followed by 3 zero
            // padding bytes immediately before the RLE payload. Skip that 3-byte prefix
            // when the full `length`-byte payload still fits inside the buffer.
            let rle_start = if next_block == 0
                && bytes.get(hdr_end..hdr_end + 3) == Some(&[0, 0, 0])
                && hdr_end
                    .checked_add(3)
                    .and_then(|s| s.checked_add(length))
                    .is_some_and(|end| end <= bytes.len())
            {
                hdr_end + 3
            } else {
                hdr_end
            };

            let data_end = rle_start
                .checked_add(length)
                .ok_or_else(|| LegacyError::CorruptPayload {
                    format: "DC6",
                    detail: format!("frame {idx} length overflow"),
                })?;
            let rle = bytes.get(rle_start..data_end).ok_or(LegacyError::Truncated {
                offset: rle_start,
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

    /// Parses a DC6 buffer and verifies every frame's RLE stream decodes without
    /// truncated literal runs or scanline column overruns.
    pub fn parse_strict(bytes: &[u8]) -> Result<Self> {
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
        let directions = read_u32_le(bytes, 16)?;
        let frames_per_direction = read_u32_le(bytes, 20)?;
        let total_frames = (directions as usize)
            .checked_mul(frames_per_direction as usize)
            .ok_or_else(|| LegacyError::InvalidHeader {
                format: "DC6",
                detail: "frame count overflow".into(),
            })?;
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
            let w = read_u32_le(bytes, ptr + 4)? as usize;
            let h = read_u32_le(bytes, ptr + 8)? as usize;
            let next_block = read_u32_le(bytes, ptr + 24)?;
            let length = read_u32_le(bytes, ptr + 28)? as usize;
            let rle_start = if next_block == 0
                && bytes.get(hdr_end..hdr_end + 3) == Some(&[0, 0, 0])
                && hdr_end
                    .checked_add(3)
                    .and_then(|s| s.checked_add(length))
                    .is_some_and(|end| end <= bytes.len())
            {
                hdr_end + 3
            } else {
                hdr_end
            };
            let data_end = rle_start
                .checked_add(length)
                .ok_or_else(|| LegacyError::CorruptPayload {
                    format: "DC6",
                    detail: format!("frame {idx} length overflow"),
                })?;
            let rle = bytes.get(rle_start..data_end).ok_or(LegacyError::Truncated {
                offset: rle_start,
                expected: data_end,
                actual: bytes.len(),
            })?;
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
                        if x > w {
                            return Err(LegacyError::CorruptPayload {
                                format: "DC6",
                                detail: format!("frame {idx} row {y} transparent skip overrun ({x} > {w})"),
                            });
                        }
                    } else {
                        let run = b as usize;
                        if cursor + run > rle.len() {
                            return Err(LegacyError::CorruptPayload {
                                format: "DC6",
                                detail: format!(
                                    "frame {idx} row {y} literal run overrun ({} + {run} > {})",
                                    cursor,
                                    rle.len()
                                ),
                            });
                        }
                        if x + run > w {
                            return Err(LegacyError::CorruptPayload {
                                format: "DC6",
                                detail: format!("frame {idx} row {y} literal pixel overrun ({} > {w})", x + run),
                            });
                        }
                        cursor += run;
                        x += run;
                    }
                }
            }
        }
        Self::parse(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestFrameSpec<'a> {
        flip: bool,
        width: u32,
        height: u32,
        offset_x: i32,
        offset_y: i32,
        next_block: u32,
        leading_zero_pad: bool,
        rle: &'a [u8],
    }

    fn encode_test_dc6(specs: &[TestFrameSpec<'_>]) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&DC6_VERSION.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes()); // flags
        buf.extend_from_slice(&0u32.to_le_bytes()); // encoding
        buf.extend_from_slice(&[0xEE, 0xEE, 0xEE, 0xEE]); // termination
        buf.extend_from_slice(&1u32.to_le_bytes()); // directions
        buf.extend_from_slice(&(specs.len() as u32).to_le_bytes()); // frames_per_direction

        let ptr_table_start = buf.len();
        buf.resize(ptr_table_start + specs.len() * 4, 0);

        for (i, spec) in specs.iter().enumerate() {
            let frame_ptr = buf.len() as u32;
            buf[ptr_table_start + i * 4..ptr_table_start + (i + 1) * 4]
                .copy_from_slice(&frame_ptr.to_le_bytes());
            buf.extend_from_slice(&u32::from(spec.flip).to_le_bytes());
            buf.extend_from_slice(&spec.width.to_le_bytes());
            buf.extend_from_slice(&spec.height.to_le_bytes());
            buf.extend_from_slice(&spec.offset_x.to_le_bytes());
            buf.extend_from_slice(&spec.offset_y.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes()); // alloc_size
            buf.extend_from_slice(&spec.next_block.to_le_bytes());
            buf.extend_from_slice(&(spec.rle.len() as u32).to_le_bytes());
            if spec.leading_zero_pad {
                buf.extend_from_slice(&[0, 0, 0]);
            }
            buf.extend_from_slice(spec.rle);
            if !spec.leading_zero_pad {
                buf.extend_from_slice(&[0xEE, 0xEE, 0xEE]);
            }
        }
        buf
    }

    #[test]
    fn decodes_standard_and_three_byte_padded_dc6_frames_identically() {
        // 4x3 bottom-up image:
        // y=2 (bottom): [10, 0, 20, 21] -> literal 1 (10), skip 1, literal 2 (20, 21), EOL
        // y=1 (middle): [0, 30, 31, 0]  -> skip 1, literal 2 (30, 31), EOL
        // y=0 (top):    [40, 41, 42, 43] -> literal 4 (40, 41, 42, 43), EOL
        let rle: &[u8] = &[
            1, 10, 0x81, 2, 20, 21, 0x80,
            0x81, 2, 30, 31, 0x80,
            4, 40, 41, 42, 43, 0x80,
        ];
        let expected_pixels = vec![
            40, 41, 42, 43,
            0, 30, 31, 0,
            10, 0, 20, 21,
        ];

        // Standard frame with non-zero next_block and no leading padding.
        let standard_bytes = encode_test_dc6(&[TestFrameSpec {
            flip: false,
            width: 4,
            height: 3,
            offset_x: -2,
            offset_y: 3,
            next_block: 128,
            leading_zero_pad: false,
            rle,
        }]);
        let standard = Dc6::parse_strict(&standard_bytes).expect("standard DC6 must decode cleanly");
        assert_eq!(standard.frames.len(), 1);
        assert_eq!(standard.frames[0].pixels, expected_pixels);
        assert_eq!(standard.frames[0].draw_origin(), (-2, 0));

        // Padded frame with next_block == 0 and 3 leading 0x00 bytes before RLE.
        // Without skipping the 3 zero bytes, the final 3 bytes of `rle` (42, 43, 0x80)
        // would be truncated and `parse_strict` would report a literal run overrun.
        let padded_bytes = encode_test_dc6(&[
            TestFrameSpec {
                flip: false,
                width: 4,
                height: 3,
                offset_x: -2,
                offset_y: 3,
                next_block: 0,
                leading_zero_pad: true,
                rle,
            },
            TestFrameSpec {
                flip: true,
                width: 4,
                height: 3,
                offset_x: 1,
                offset_y: 2,
                next_block: 0,
                leading_zero_pad: true,
                rle,
            },
        ]);
        let padded = Dc6::parse_strict(&padded_bytes).expect("3-byte padded DC6 must decode cleanly");
        assert_eq!(padded.frames.len(), 2);
        assert_eq!(padded.frames[0].pixels, expected_pixels);
        // Flipped frame writes rows top-down instead of bottom-up.
        assert_eq!(
            padded.frames[1].pixels,
            vec![
                10, 0, 20, 21,
                0, 30, 31, 0,
                40, 41, 42, 43,
            ]
        );
        assert_eq!(padded.frames[1].draw_origin(), (1, 2));
    }

    #[test]
    fn unpadded_frame_with_zero_next_block_is_not_shifted() {
        let rle: &[u8] = &[2, 55, 66, 0x80, 2, 77, 88, 0x80];
        let bytes = encode_test_dc6(&[TestFrameSpec {
            flip: false,
            width: 2,
            height: 2,
            offset_x: 0,
            offset_y: 2,
            next_block: 0,
            leading_zero_pad: false,
            rle,
        }]);
        let parsed = Dc6::parse_strict(&bytes).expect("unpadded next_block==0 frame decodes");
        assert_eq!(parsed.frames[0].pixels, vec![77, 88, 55, 66]);
    }
}
