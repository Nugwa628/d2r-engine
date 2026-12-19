use crate::assets::Sheet;
pub use d2r_legacy::dc6::Dc6Frame;

pub const UNITS_PALETTE: &str = "data/global/palette/units/pal.dat";

#[cfg(test)]
const DC6_VERSION: i32 = 6;
#[cfg(test)]
const DC6_HEADER_SIZE: usize = 24;
#[cfg(test)]
const DC6_FRAME_HEADER_SIZE: usize = 32;
const MAX_ATLAS_W: u32 = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BgrPalette(pub [[u8; 4]; 256]);

impl BgrPalette {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() != 768 {
            return Err(format!("expected 768-byte BGR palette, got {} bytes", bytes.len()));
        }
        let mut table = [[0u8; 4]; 256];
        for (i, entry) in table.iter_mut().enumerate().skip(1) {
            let off = i * 3;
            *entry = [bytes[off + 2], bytes[off + 1], bytes[off], 255];
        }
        Ok(Self(table))
    }

    pub fn fallback() -> Self {
        let mut table = [[0u8; 4]; 256];
        for (i, entry) in table.iter_mut().enumerate().skip(1) {
            let v = i as u8;
            *entry = [v, v, v, 255];
        }
        Self(table)
    }

    #[inline]
    pub fn rgba(&self, index: u8) -> [u8; 4] {
        self.0[usize::from(index)]
    }
}

pub fn parse_dc6(bytes: &[u8]) -> Result<Vec<Dc6Frame>, String> {
    d2r_legacy::dc6::Dc6::parse(bytes).map(|dc6| dc6.frames).map_err(|e| e.to_string())
}

pub fn decode_dc6_sheet(name: &str, bytes: &[u8], palette: &BgrPalette) -> Result<Sheet, String> {
    let frames = parse_dc6(bytes).map_err(|e| format!("{name}: {e}"))?;
    if frames.is_empty() {
        return Err(format!("{name}: DC6 has no frames"));
    }

    if frames.len() == 1 {
        let f = &frames[0];
        let mut rgba = Vec::with_capacity(f.pixels.len() * 4);
        for &idx in &f.pixels {
            rgba.extend_from_slice(&palette.rgba(idx));
        }
        return Ok(Sheet {
            name: name.to_string(),
            frame_w: f.width,
            h: f.height,
            frames: 1,
            stride: f.width,
            strip_w: f.width,
            rgba,
            frame_rects: Vec::new(),
        });
    }

    // Shelf-pack frames with a 1px edge-extruded border to prevent linear-filter bleed across tiles.
    let mut rects = Vec::with_capacity(frames.len());
    let mut cur_x = 0u32;
    let mut cur_y = 0u32;
    let mut row_h = 0u32;
    let mut atlas_w = 0u32;
    for f in &frames {
        let pad_w = if f.width > 0 { f.width + 2 } else { 0 };
        let pad_h = if f.height > 0 { f.height + 2 } else { 0 };
        if cur_x > 0 && cur_x.saturating_add(pad_w) > MAX_ATLAS_W {
            cur_y = cur_y.saturating_add(row_h);
            cur_x = 0;
            row_h = 0;
        }
        if f.width > 0 && f.height > 0 {
            rects.push([cur_x + 1, cur_y + 1, f.width, f.height]);
        } else {
            rects.push([cur_x, cur_y, 0, 0]);
        }
        cur_x = cur_x.saturating_add(pad_w);
        row_h = row_h.max(pad_h);
        atlas_w = atlas_w.max(cur_x);
    }
    let atlas_w = atlas_w.max(1);
    let atlas_h = cur_y.saturating_add(row_h).max(1);
    let mut rgba = vec![0u8; (atlas_w as usize) * (atlas_h as usize) * 4];

    for (f, &[rx, ry, fw, fh]) in frames.iter().zip(&rects) {
        if fw == 0 || fh == 0 {
            continue;
        }
        let aw = atlas_w as usize;
        let w = fw as usize;
        let h = fh as usize;
        let ox = rx as usize;
        let oy = ry as usize;
        for y in 0..h {
            let src_row = y * w;
            let dst_row = (oy + y) * aw + ox;
            for x in 0..w {
                let px = palette.rgba(f.pixels[src_row + x]);
                let o = (dst_row + x) * 4;
                rgba[o..o + 4].copy_from_slice(&px);
            }
            let left = palette.rgba(f.pixels[src_row]);
            let right = palette.rgba(f.pixels[src_row + w - 1]);
            let lo = (dst_row - 1) * 4;
            let ro = (dst_row + w) * 4;
            rgba[lo..lo + 4].copy_from_slice(&left);
            rgba[ro..ro + 4].copy_from_slice(&right);
        }
        let top_src = ((oy) * aw + (ox - 1)) * 4;
        let top_dst = ((oy - 1) * aw + (ox - 1)) * 4;
        let bot_src = ((oy + h - 1) * aw + (ox - 1)) * 4;
        let bot_dst = ((oy + h) * aw + (ox - 1)) * 4;
        let span = (w + 2) * 4;
        rgba.copy_within(top_src..top_src + span, top_dst);
        rgba.copy_within(bot_src..bot_src + span, bot_dst);
    }

    Ok(Sheet {
        name: name.to_string(),
        frame_w: frames[0].width,
        h: atlas_h,
        frames: frames.len() as u32,
        stride: frames[0].width,
        strip_w: atlas_w,
        rgba,
        frame_rects: rects,
    })
}

#[cfg(test)]
pub(crate) fn encode_dc6_for_test(frames: &[(u32, u32, &[u8])]) -> Vec<u8> {
    let count = frames.len() as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&DC6_VERSION.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&[0xEE, 0xEE, 0xEE, 0xEE]);
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());

    let mut payloads = Vec::with_capacity(frames.len());
    for &(w, h, pixels) in frames {
        let mut rle = Vec::new();
        for y in (0..h as usize).rev() {
            let row = &pixels[y * w as usize..(y + 1) * w as usize];
            let mut x = 0usize;
            while x < w as usize {
                if row[x] == 0 {
                    let mut skip = 0usize;
                    while x + skip < w as usize && row[x + skip] == 0 && skip < 0x7F {
                        skip += 1;
                    }
                    rle.push(0x80 | (skip as u8));
                    x += skip;
                } else {
                    let mut run = 0usize;
                    while x + run < w as usize && row[x + run] != 0 && run < 0x7F {
                        run += 1;
                    }
                    rle.push(run as u8);
                    rle.extend_from_slice(&row[x..x + run]);
                    x += run;
                }
            }
            rle.push(0x80);
        }
        payloads.push((w, h, rle));
    }

    let mut ptr = DC6_HEADER_SIZE + frames.len() * 4;
    for (_, _, rle) in &payloads {
        out.extend_from_slice(&(ptr as u32).to_le_bytes());
        ptr += DC6_FRAME_HEADER_SIZE + rle.len() + 3;
    }
    for (w, h, rle) in payloads {
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        out.extend_from_slice(&0i32.to_le_bytes());
        out.extend_from_slice(&0i32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(rle.len() as u32).to_le_bytes());
        out.extend_from_slice(&rle);
        out.extend_from_slice(&[0xEE, 0xEE, 0xEE]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heterogeneous_dc6_decodes_with_palette_transparency_and_exact_frame_rects() {
        let mut pal_bytes = vec![0u8; 768];
        // Index 0 must decode transparent even if palette bytes are non-zero.
        pal_bytes[0..3].copy_from_slice(&[255, 255, 255]);
        // Index 1: BGR (10, 20, 30) -> RGBA (30, 20, 10, 255).
        pal_bytes[3..6].copy_from_slice(&[10, 20, 30]);
        // Index 2: BGR (200, 100, 50) -> RGBA (50, 100, 200, 255).
        pal_bytes[6..9].copy_from_slice(&[200, 100, 50]);
        let pal = BgrPalette::parse(&pal_bytes).unwrap();
        assert_eq!(pal.rgba(0), [0, 0, 0, 0]);
        assert_eq!(pal.rgba(1), [30, 20, 10, 255]);
        assert_eq!(pal.rgba(2), [50, 100, 200, 255]);

        let f0 = vec![1u8; 256 * 256];
        let mut f1 = vec![2u8; 64 * 256];
        f1[0] = 0;
        let f2 = vec![1u8; 256 * 176];
        let f3 = vec![2u8; 64 * 176];
        let bytes = encode_dc6_for_test(&[
            (256, 256, &f0),
            (64, 256, &f1),
            (256, 176, &f2),
            (64, 176, &f3),
        ]);

        let sheet = decode_dc6_sheet("panel/test.dc6", &bytes, &pal).unwrap();
        assert_eq!(sheet.frames, 4);
        assert_eq!(sheet.frame_size(0), (256, 256));
        assert_eq!(sheet.frame_size(1), (64, 256));
        assert_eq!(sheet.frame_size(2), (256, 176));
        assert_eq!(sheet.frame_size(3), (64, 176));
        assert_eq!(sheet.frame_size(99), (64, 176));

        for idx in 0..4u32 {
            let r = sheet.frame_rect(idx);
            assert_eq!(sheet.frame_uv(idx), [r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32]);
            assert!(r[0] + r[2] <= sheet.strip_w && r[1] + r[3] <= sheet.h);
        }

        let r0 = sheet.frame_rect(0);
        let o0 = ((r0[1] * sheet.strip_w + r0[0]) * 4) as usize;
        assert_eq!(&sheet.rgba[o0..o0 + 4], &[30, 20, 10, 255]);

        let r1 = sheet.frame_rect(1);
        let o1_0 = ((r1[1] * sheet.strip_w + r1[0]) * 4) as usize;
        let o1_1 = ((r1[1] * sheet.strip_w + r1[0] + 1) * 4) as usize;
        assert_eq!(&sheet.rgba[o1_0..o1_0 + 4], &[0, 0, 0, 0]);
        assert_eq!(&sheet.rgba[o1_1..o1_1 + 4], &[50, 100, 200, 255]);
    }
}
