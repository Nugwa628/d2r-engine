//! Classic Diablo II DCC bitstream sprite decoder
//! (`data/global/chars/**/*.dcc`, `data/global/monsters/**/*.dcc`,
//! `data/global/objects/**/*.dcc`, `data/global/missiles/**/*.dcc`,
//! `data/global/overlays/**/*.dcc`).

use crate::{read_u32_le, LegacyError, Result};

const DCC_SIGNATURE: u8 = 0x74;
const DCC_VERSION: u8 = 6;
const DCC_HEADER_SIZE: usize = 15;

/// Classic DCC bit-width lookup table indexed by 4-bit header selectors.
const WIDTH_TABLE: [u8; 16] = [0, 1, 2, 4, 6, 8, 10, 12, 14, 16, 20, 24, 26, 28, 30, 32];

/// Least-significant-bit-first bitstream reader over an immutable byte slice.
#[derive(Clone, Debug)]
struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
    bit_end: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8], bit_pos: usize, bit_end: usize) -> Self {
        Self {
            data,
            bit_pos,
            bit_end: bit_end.min(data.len().saturating_mul(8)),
        }
    }

    #[inline]
    fn align_byte(&mut self) {
        let rem = self.bit_pos & 7;
        if rem != 0 {
            self.bit_pos = self.bit_pos.saturating_add(8 - rem);
        }
    }

    #[inline]
    fn skip_bits(&mut self, count: usize) -> Result<()> {
        let next = self
            .bit_pos
            .checked_add(count)
            .ok_or_else(|| LegacyError::CorruptPayload {
                format: "DCC",
                detail: "bitstream offset overflow".into(),
            })?;
        if next > self.bit_end {
            return Err(LegacyError::CorruptPayload {
                format: "DCC",
                detail: format!(
                    "bitstream overrun: wanted bit {next}, limit {}",
                    self.bit_end
                ),
            });
        }
        self.bit_pos = next;
        Ok(())
    }

    #[inline]
    fn read_bits(&mut self, count: u8) -> Result<u32> {
        let n = usize::from(count);
        if n == 0 {
            return Ok(0);
        }
        if n > 32 {
            return Err(LegacyError::CorruptPayload {
                format: "DCC",
                detail: format!("cannot read {n} bits into u32"),
            });
        }
        if self.bit_pos.saturating_add(n) > self.bit_end {
            return Err(LegacyError::CorruptPayload {
                format: "DCC",
                detail: format!(
                    "bitstream truncated at bit {} (need {n}, end {})",
                    self.bit_pos, self.bit_end
                ),
            });
        }

        let mut value = 0u32;
        let mut shift = 0usize;
        let mut remaining = n;
        while remaining > 0 {
            let byte_idx = self.bit_pos >> 3;
            let bit_in_byte = self.bit_pos & 7;
            let take = remaining.min(8 - bit_in_byte);
            let mask = ((1u16 << take) - 1) as u8;
            let chunk = (self.data[byte_idx] >> bit_in_byte) & mask;
            value |= u32::from(chunk) << shift;
            self.bit_pos += take;
            shift += take;
            remaining -= take;
        }
        Ok(value)
    }

    #[inline]
    fn read_signed(&mut self, count: u8) -> Result<i32> {
        if count == 0 {
            return Ok(0);
        }
        let raw = self.read_bits(count)?;
        if count == 32 {
            return Ok(raw as i32);
        }
        let sign_bit = 1u32 << (count - 1);
        if (raw & sign_bit) != 0 {
            let ext = !((1u32 << count) - 1);
            Ok((raw | ext) as i32)
        } else {
            Ok(raw as i32)
        }
    }
}

/// A single decoded DCC animation frame in top-down row-major indexed pixels (`0` = transparent).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DccFrame {
    pub width: u32,
    pub height: u32,
    /// Top-left X offset relative to the sprite anchor `(0, 0)`.
    pub offset_x: i32,
    /// Top-left Y offset relative to the sprite anchor `(0, 0)`.
    pub offset_y: i32,
    pub bottom_up: bool,
    /// Top-down row-major palette indices (`width * height`), `0` = transparent.
    pub pixels: Vec<u8>,
}

/// Decoded DCC direction containing all frames for that facing angle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DccDirection {
    pub compression_flag: u8,
    pub box_min_x: i32,
    pub box_min_y: i32,
    pub box_width: u32,
    pub box_height: u32,
    pub frames: Vec<DccFrame>,
}

/// Decoded classic Diablo II DCC sprite archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dcc {
    pub version: u8,
    pub directions: Vec<DccDirection>,
    pub frames_per_direction: u32,
}

impl Dcc {
    /// Parses a DCC binary buffer and decodes all directions and frames.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < DCC_HEADER_SIZE {
            return Err(LegacyError::Truncated {
                offset: 0,
                expected: DCC_HEADER_SIZE,
                actual: bytes.len(),
            });
        }
        let signature = bytes[0];
        let version = bytes[1];
        if signature != DCC_SIGNATURE || version != DCC_VERSION {
            return Err(LegacyError::InvalidHeader {
                format: "DCC",
                detail: format!(
                    "expected signature 0x74 version 6, got 0x{signature:02x} version {version}"
                ),
            });
        }
        let dir_count = usize::from(bytes[2]);
        let frames_per_direction = read_u32_le(bytes, 3)?;
        let _tag = read_u32_le(bytes, 7)?;
        let _final_dc6_size = read_u32_le(bytes, 11)?;

        let dir_table_end = DCC_HEADER_SIZE + dir_count * 4;
        if dir_table_end > bytes.len() {
            return Err(LegacyError::Truncated {
                offset: DCC_HEADER_SIZE,
                expected: dir_table_end,
                actual: bytes.len(),
            });
        }

        let mut dir_offsets = Vec::with_capacity(dir_count);
        for d in 0..dir_count {
            dir_offsets.push(read_u32_le(bytes, DCC_HEADER_SIZE + d * 4)? as usize);
        }

        let mut directions = Vec::with_capacity(dir_count);
        for d in 0..dir_count {
            let start = dir_offsets[d];
            let end = if d + 1 < dir_count {
                dir_offsets[d + 1]
            } else {
                bytes.len()
            };
            if start > end || end > bytes.len() {
                return Err(LegacyError::CorruptPayload {
                    format: "DCC",
                    detail: format!("direction {d} range {start}..{end} out of bounds"),
                });
            }
            directions.push(decode_direction(
                bytes,
                start,
                end,
                frames_per_direction as usize,
            )?);
        }

        Ok(Self {
            version,
            directions,
            frames_per_direction,
        })
    }

    /// Returns the decoded frame at `(direction, frame)` if in bounds.
    #[inline]
    pub fn frame(&self, direction: usize, frame: usize) -> Option<&DccFrame> {
        self.directions.get(direction)?.frames.get(frame)
    }

    /// Number of facing directions encoded in this DCC.
    #[inline]
    pub fn direction_count(&self) -> usize {
        self.directions.len()
    }
}

#[derive(Clone, Copy, Debug)]
struct FrameHeader {
    width: u32,
    height: u32,
    xmin: i32,
    ymin: i32,
    xmax: i32,
    ymax: i32,
    optional_bytes: u32,
    bottom_up: bool,
}

#[derive(Clone, Copy, Debug)]
struct PixelBufferEntry {
    val: [u8; 4],
    w: usize,
    h: usize,
    frame_idx: usize,
    cell_x: usize,
    cell_y: usize,
}

#[derive(Clone, Copy, Debug)]
struct FrameCellRef {
    x0: usize,
    y0: usize,
    w: usize,
    h: usize,
    buf_idx: usize,
    pb_entry: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default)]
struct CachedCellPixels {
    w: usize,
    h: usize,
    /// Up to 5×5 pixels (classic DCC edge cells can be 5 px wide/tall).
    pixels: [u8; 25],
}

/// Splits a frame span `(offset, size)` into classic DCC cell widths/heights:
/// aligned to 4px boundaries, merging any trailing 1px remainder into a 5px cell.
fn split_dcc_axis(offset: usize, size: usize) -> Vec<usize> {
    if size == 0 {
        return Vec::new();
    }
    let first = 4 - (offset % 4);
    if size <= first + 1 {
        return vec![size];
    }
    let mut out = Vec::with_capacity(size / 4 + 2);
    out.push(first);
    let mut rem = size - first;
    while rem > 5 {
        out.push(4);
        rem -= 4;
    }
    out.push(rem);
    out
}

/// The pixels of an "equal" cell of size `w x h`: the last frame's cell when it had the same size, else transparent.
/// A frame box that starts or ends inside the 4 px grid gives its edge cells another size; copying the overlap there
/// leaves stray pixels of the last pose at the edge of the sprite. SOURCE: Paul Siramy's DCC documentation and
/// ds1edit `dcc_make_frames` ("either copy the frame cell or clear it").
fn equal_cell(last: CachedCellPixels, w: usize, h: usize) -> CachedCellPixels {
    if (last.w, last.h) == (w, h) {
        last
    } else {
        CachedCellPixels { w, h, pixels: [0; 25] }
    }
}

fn decode_direction(
    bytes: &[u8],
    start_byte: usize,
    end_byte: usize,
    frame_count: usize,
) -> Result<DccDirection> {
    let end_bit = end_byte * 8;
    let mut r = BitReader::new(bytes, start_byte * 8, end_bit);

    let _outsize_coded = r.read_bits(32)?;
    let compression_flag = r.read_bits(2)? as u8;
    let var0_bits = WIDTH_TABLE[r.read_bits(4)? as usize];
    let width_bits = WIDTH_TABLE[r.read_bits(4)? as usize];
    let height_bits = WIDTH_TABLE[r.read_bits(4)? as usize];
    let xoff_bits = WIDTH_TABLE[r.read_bits(4)? as usize];
    let yoff_bits = WIDTH_TABLE[r.read_bits(4)? as usize];
    let opt_bits = WIDTH_TABLE[r.read_bits(4)? as usize];
    let coded_bits = WIDTH_TABLE[r.read_bits(4)? as usize];

    let mut headers = Vec::with_capacity(frame_count);
    let mut any_optional = false;
    for _ in 0..frame_count {
        let _var0 = r.read_bits(var0_bits)?;
        let width = r.read_bits(width_bits)?;
        let height = r.read_bits(height_bits)?;
        let x_offset = r.read_signed(xoff_bits)?;
        let y_offset = r.read_signed(yoff_bits)?;
        let optional_bytes = r.read_bits(opt_bits)?;
        let _coded_bytes = r.read_bits(coded_bits)?;
        let bottom_up = r.read_bits(1)? != 0;

        if optional_bytes > 0 {
            any_optional = true;
        }

        let xmin = x_offset;
        let xmax = xmin + width as i32 - 1;
        let ymin = if bottom_up {
            y_offset
        } else {
            y_offset - height as i32 + 1
        };
        let ymax = ymin + height as i32 - 1;

        headers.push(FrameHeader {
            width,
            height,
            xmin,
            ymin,
            xmax,
            ymax,
            optional_bytes,
            bottom_up,
        });
    }

    if any_optional {
        r.align_byte();
        for hdr in &headers {
            r.skip_bits(hdr.optional_bytes as usize * 8)?;
        }
    }

    let equal_cell_bits = if (compression_flag & 2) != 0 {
        r.read_bits(20)? as usize
    } else {
        0
    };
    let pixel_mask_bits = r.read_bits(20)? as usize;
    let (encoding_type_bits, raw_pixel_bits) = if (compression_flag & 1) != 0 {
        (r.read_bits(20)? as usize, r.read_bits(20)? as usize)
    } else {
        (0, 0)
    };

    let mut pixel_values = Vec::with_capacity(256);
    for i in 0..256u16 {
        if r.read_bits(1)? != 0 {
            pixel_values.push(i as u8);
        }
    }

    let mut eq_r = BitReader::new(bytes, r.bit_pos, r.bit_pos + equal_cell_bits);
    r.skip_bits(equal_cell_bits)?;
    let mut pm_r = BitReader::new(bytes, r.bit_pos, r.bit_pos + pixel_mask_bits);
    r.skip_bits(pixel_mask_bits)?;
    let mut et_r = BitReader::new(bytes, r.bit_pos, r.bit_pos + encoding_type_bits);
    r.skip_bits(encoding_type_bits)?;
    let mut rp_r = BitReader::new(bytes, r.bit_pos, r.bit_pos + raw_pixel_bits);
    r.skip_bits(raw_pixel_bits)?;
    let mut pcd_r = BitReader::new(bytes, r.bit_pos, end_bit);

    let mut dir_min_x = i32::MAX;
    let mut dir_min_y = i32::MAX;
    let mut dir_max_x = i32::MIN;
    let mut dir_max_y = i32::MIN;
    for hdr in &headers {
        if hdr.width == 0 || hdr.height == 0 {
            continue;
        }
        dir_min_x = dir_min_x.min(hdr.xmin);
        dir_min_y = dir_min_y.min(hdr.ymin);
        dir_max_x = dir_max_x.max(hdr.xmax);
        dir_max_y = dir_max_y.max(hdr.ymax);
    }

    if dir_min_x > dir_max_x || dir_min_y > dir_max_y {
        let frames = headers
            .iter()
            .map(|h| DccFrame {
                width: 0,
                height: 0,
                offset_x: h.xmin,
                offset_y: h.ymin,
                bottom_up: h.bottom_up,
                pixels: Vec::new(),
            })
            .collect();
        return Ok(DccDirection {
            compression_flag,
            box_min_x: 0,
            box_min_y: 0,
            box_width: 0,
            box_height: 0,
            frames,
        });
    }

    let dir_width = (dir_max_x - dir_min_x + 1) as usize;
    let dir_height = (dir_max_y - dir_min_y + 1) as usize;
    let nb_cells_w = 1 + (dir_width - 1) / 4;
    let nb_cells_h = 1 + (dir_height - 1) / 4;

    let mut buf_cells: Vec<Option<usize>> = vec![None; nb_cells_w * nb_cells_h];
    let mut pixel_buffer: Vec<PixelBufferEntry> = Vec::new();
    let mut all_frame_cells: Vec<Vec<FrameCellRef>> = Vec::with_capacity(frame_count);

    // Stage 1: Fill the pixel buffer (4-color local cell palettes) across all frames.
    for (fi, hdr) in headers.iter().enumerate() {
        if hdr.width == 0 || hdr.height == 0 {
            all_frame_cells.push(Vec::new());
            continue;
        }
        let fx0 = (hdr.xmin - dir_min_x) as usize;
        let fy0 = (hdr.ymin - dir_min_y) as usize;
        let xs = split_dcc_axis(fx0, hdr.width as usize);
        let ys = split_dcc_axis(fy0, hdr.height as usize);
        let cx0 = fx0 / 4;
        let cy0 = fy0 / 4;

        let mut fcells = Vec::with_capacity(xs.len() * ys.len());
        let mut cy_off = fy0;
        for (cy, &ch) in ys.iter().enumerate() {
            let mut cx_off = fx0;
            for (cx, &cw) in xs.iter().enumerate() {
                let bidx = (cy0 + cy) * nb_cells_w + (cx0 + cx);
                let prev_pb_idx = buf_cells[bidx];

                let pixel_mask = if prev_pb_idx.is_some() {
                    if equal_cell_bits > 0 && eq_r.read_bits(1)? == 1 {
                        fcells.push(FrameCellRef {
                            x0: cx_off,
                            y0: cy_off,
                            w: cw,
                            h: ch,
                            buf_idx: bidx,
                            pb_entry: None,
                        });
                        cx_off += cw;
                        continue;
                    }
                    pm_r.read_bits(4)? as u8
                } else {
                    0x0F
                };

                let nb_pix = pixel_mask.count_ones() as usize;
                let mut stack = [0u32; 4];
                let mut decoded = 0usize;
                if nb_pix > 0 {
                    let raw_encoding = encoding_type_bits > 0 && et_r.read_bits(1)? != 0;
                    let mut last_pixel = 0u32;
                    for slot in stack.iter_mut().take(nb_pix) {
                        let pix = if raw_encoding {
                            rp_r.read_bits(8)?
                        } else {
                            let mut acc = last_pixel;
                            loop {
                                let disp = pcd_r.read_bits(4)?;
                                acc = acc.saturating_add(disp);
                                if disp != 15 {
                                    break;
                                }
                            }
                            acc
                        };
                        if pix == last_pixel {
                            break;
                        }
                        *slot = pix;
                        last_pixel = pix;
                        decoded += 1;
                    }
                }

                let old_val = prev_pb_idx.map_or([0u8; 4], |idx| pixel_buffer[idx].val);
                let mut val = [0u8; 4];
                let mut cur = decoded as isize - 1;
                for slot in 0..4 {
                    if (pixel_mask & (1 << slot)) != 0 {
                        if cur >= 0 {
                            let p = stack[cur as usize] as usize;
                            cur -= 1;
                            val[slot] = pixel_values.get(p).copied().unwrap_or(0);
                        } else {
                            val[slot] = 0;
                        }
                    } else {
                        val[slot] = old_val[slot];
                    }
                }

                let pb_idx = pixel_buffer.len();
                pixel_buffer.push(PixelBufferEntry {
                    val,
                    w: cw,
                    h: ch,
                    frame_idx: fi,
                    cell_x: cx_off,
                    cell_y: cy_off,
                });
                buf_cells[bidx] = Some(pb_idx);
                fcells.push(FrameCellRef {
                    x0: cx_off,
                    y0: cy_off,
                    w: cw,
                    h: ch,
                    buf_idx: bidx,
                    pb_entry: Some(pb_idx),
                });

                cx_off += cw;
            }
            cy_off += ch;
        }
        all_frame_cells.push(fcells);
    }

    // Stage 2: Reconstruct pixel codes from `pcd_r` into per-frame indexed bitmaps.
    let mut cached_cells = vec![CachedCellPixels::default(); nb_cells_w * nb_cells_h];
    let mut decoded_frames = Vec::with_capacity(frame_count);

    for (fi, hdr) in headers.iter().enumerate() {
        let fw = hdr.width as usize;
        let fh = hdr.height as usize;
        if fw == 0 || fh == 0 {
            decoded_frames.push(DccFrame {
                width: 0,
                height: 0,
                offset_x: hdr.xmin,
                offset_y: hdr.ymin,
                bottom_up: hdr.bottom_up,
                pixels: Vec::new(),
            });
            continue;
        }

        let fx0 = (hdr.xmin - dir_min_x) as usize;
        let fy0 = (hdr.ymin - dir_min_y) as usize;
        let mut frame_pixels = vec![0u8; fw * fh];

        for cell in &all_frame_cells[fi] {
            if let Some(pb_idx) = cell.pb_entry {
                let entry = pixel_buffer[pb_idx];
                debug_assert_eq!(entry.frame_idx, fi);
                debug_assert_eq!(entry.cell_x, cell.x0);
                debug_assert_eq!(entry.cell_y, cell.y0);
                let v = entry.val;
                let bits_per_pixel: u8 = if v[0] == v[1] {
                    0
                } else if v[1] == v[2] {
                    1
                } else {
                    2
                };

                let mut block = CachedCellPixels {
                    w: entry.w,
                    h: entry.h,
                    pixels: [0u8; 25],
                };
                for y in 0..entry.h {
                    let dst_y = (cell.y0 - fy0) + y;
                    let row_off = dst_y * fw;
                    for x in 0..entry.w {
                        let px = if bits_per_pixel == 0 {
                            v[0]
                        } else {
                            let code = pcd_r.read_bits(bits_per_pixel)? as usize;
                            v[code]
                        };
                        block.pixels[y * entry.w + x] = px;
                        let dst_x = (cell.x0 - fx0) + x;
                        if dst_y < fh && dst_x < fw {
                            frame_pixels[row_off + dst_x] = px;
                        }
                    }
                }
                cached_cells[cell.buf_idx] = block;
            } else {
                let block = equal_cell(cached_cells[cell.buf_idx], cell.w, cell.h);
                for y in 0..cell.h {
                    let dst_y = (cell.y0 - fy0) + y;
                    let row_off = dst_y * fw;
                    for x in 0..cell.w {
                        let dst_x = (cell.x0 - fx0) + x;
                        if dst_y < fh && dst_x < fw {
                            frame_pixels[row_off + dst_x] = block.pixels[y * cell.w + x];
                        }
                    }
                }
                cached_cells[cell.buf_idx] = block;
            }
        }

        if hdr.bottom_up && fh > 1 {
            let mut flipped = vec![0u8; fw * fh];
            for y in 0..fh {
                let src = (fh - 1 - y) * fw;
                let dst = y * fw;
                flipped[dst..dst + fw].copy_from_slice(&frame_pixels[src..src + fw]);
            }
            frame_pixels = flipped;
        }

        decoded_frames.push(DccFrame {
            width: hdr.width,
            height: hdr.height,
            offset_x: hdr.xmin,
            offset_y: hdr.ymin,
            bottom_up: hdr.bottom_up,
            pixels: frame_pixels,
        });
    }

    Ok(DccDirection {
        compression_flag,
        box_min_x: dir_min_x,
        box_min_y: dir_min_y,
        box_width: dir_width as u32,
        box_height: dir_height as u32,
        frames: decoded_frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_equal_cell_of_another_size_is_transparent() {
        let last = CachedCellPixels { w: 4, h: 4, pixels: [7; 25] };
        assert_eq!(equal_cell(last, 4, 4).pixels, [7; 25]);
        for (w, h) in [(5, 4), (4, 3), (2, 2)] {
            let cell = equal_cell(last, w, h);
            assert_eq!((cell.w, cell.h, cell.pixels), (w, h, [0; 25]));
        }
    }
}
