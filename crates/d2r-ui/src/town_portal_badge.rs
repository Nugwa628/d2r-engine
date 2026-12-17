//! First frame of the installed classic Town Portal's open-loop glow layer.
//! Decode the original indexed pixels and turn its dark matte into straight alpha.
//! No game image is compiled into the viewer.
use crate::assets::{Files, Sheet};
use std::collections::HashMap;

pub(crate) const NAME: &str = "Bestiary/TownPortalBadge";

const GLOW: &str = "data/global/objects/tp/hd/tphdlitonhth.dcc";
const PALETTE: &str = "data/global/palette/act1/pal.dat";

pub(crate) fn load(files: &dyn Files) -> Result<Sheet, String> {
    let data = files.read(GLOW)?;
    let palette = files.read(PALETTE)?;
    let (width, height, indices) = open_frame(&data)
        .ok_or_else(|| format!("unsupported or incomplete Town Portal sprite: {GLOW}"))?;
    if palette.len() != 768 {
        return Err(format!("invalid Act I BGR palette: {PALETTE}"));
    }
    let mut rgba = Vec::with_capacity(indices.len() * 4);
    for index in indices {
        let offset = usize::from(index) * 3;
        let b = palette[offset];
        let g = palette[offset + 1];
        let r = palette[offset + 2];
        let peak = r.max(g).max(b);
        if index == 0 || peak <= 40 {
            rgba.extend_from_slice(&[0; 4]);
        } else {
            // The approved PNG removes the darkest blue interior and dark neutral
            // backdrop; brighter palette entries store their intensity in alpha.
            let color = |v| (255.0 * f64::from(v) / f64::from(peak)).round_ties_even() as u8;
            let alpha = (255.0 * f64::from(peak - 40) / 215.0).round_ties_even() as u8;
            rgba.extend_from_slice(&[color(r), color(g), color(b), alpha]);
        }
    }
    Ok(Sheet {
        name: NAME.into(),
        frame_w: width, strip_w: width, stride: width, h: height, frames: 1, rgba,
        frame_rects: Vec::new(),
    })
}

#[derive(Clone, Copy)]
struct Bits<'a> {
    bytes: &'a [u8],
    position: usize,
    end: usize,
}

impl Bits<'_> {
    fn take(&mut self, count: usize) -> Option<usize> {
        let end = self.position.checked_add(count)?;
        if end > self.end || count > 32 { return None; }
        let mut value = 0u32;
        let mut filled = 0;
        while self.position < end {
            let offset = self.position % 8;
            let n = (end - self.position).min(8 - offset);
            let byte = self.bytes.get(self.position / 8)? >> offset;
            value |= (u32::from(byte) & ((1 << n) - 1)) << filled;
            filled += n;
            self.position += n;
        }
        Some(value as usize)
    }

    fn signed(&mut self, count: usize) -> Option<i32> {
        let value = self.take(count)? as i64;
        if count != 0 && value & (1 << (count - 1)) != 0 {
            i32::try_from(value - (1 << count)).ok()
        } else {
            i32::try_from(value).ok()
        }
    }

    fn stream(&mut self, size: usize) -> Option<Self> {
        let end = self.position.checked_add(size)?;
        if end > self.end { return None; }
        let sub = Self { end, ..*self };
        self.position = end;
        Some(sub)
    }
}

struct Frame {
    left: i32,
    top: i32,
    w: usize,
    h: usize,
}

// DCC cells normally end on the direction's four-pixel grid. A final one-pixel
// remainder is merged into the preceding cell.
fn cells(offset: usize, length: usize) -> impl Iterator<Item = (usize, usize)> {
    let mut pos = offset;
    let end = offset + length;
    std::iter::from_fn(move || {
        if pos == end { return None; }
        let left = end - pos;
        let boundary = 4 - pos % 4;
        let span = if left <= boundary + 1 { left } else { boundary };
        let start = pos;
        pos += span;
        Some((start, span))
    })
}

fn next_codes(bits: &mut Bits, raw: &mut Bits, encoded: bool, mask: usize, previous: [u8; 4]) -> Option<[u8; 4]> {
    let mut stack = [0u8; 4];
    let mut used = 0;
    let mut last = 0u8;
    for _ in 0..mask.count_ones() {
        let code = if encoded {
            raw.take(8)? as u8
        } else {
            let mut value = last;
            loop {
                let delta = bits.take(4)? as u8;
                value = value.checked_add(delta)?;
                if delta != 15 { break; }
            }
            value
        };
        if code == last { break; }
        stack[used] = code;
        used += 1;
        last = code;
    }
    let mut codes = previous;
    for (i, code) in codes.iter_mut().enumerate() {
        if mask & (1 << i) != 0 {
            *code = if used == 0 { 0 } else { used -= 1; stack[used] };
        }
    }
    Some(codes)
}

// The direction stores every frame's cell palettes before the pixel selectors.
// Consume the palettes for the whole direction, retaining selectors only for frame zero.
fn open_frame(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if data.get(..3)? != [0x74, 6, 1] { return None; }
    let word = |pos| Some(u32::from_le_bytes(data.get(pos..pos + 4)?.try_into().ok()?) as usize);
    let count = word(3)?;
    if count == 0 || count > 64 { return None; }
    let mut bits = Bits { bytes: data, position: word(15)?.checked_mul(8)?, end: data.len().checked_mul(8)? };
    bits.take(32)?;
    let flags = bits.take(2)?;
    let mut widths = [0; 7];
    for width in &mut widths {
        *width = [0,1,2,4,6,8,10,12,14,16,20,24,26,28,30,32][bits.take(4)?];
    }
    let [variable, width, height, x, y, optional, coded] = widths;
    let mut frames = Vec::with_capacity(count);
    for _ in 0..count {
        bits.take(variable)?;
        let w = bits.take(width)?;
        let h = bits.take(height)?;
        if !(1..=512).contains(&w) || !(1..=512).contains(&h) { return None; }
        let left = bits.signed(x)?;
        let top = bits.signed(y)?.checked_sub(h as i32 - 1)?;
        if bits.take(optional)? != 0 { return None; }
        bits.take(coded)?;
        if bits.take(1)? != 0 { return None; }
        frames.push(Frame { left, top, w, h });
    }
    let xmin = frames.iter().map(|f| f.left).min()?;
    let ymin = frames.iter().map(|f| f.top).min()?;
    let equal_size = if flags & 2 != 0 { bits.take(20)? } else { 0 };
    let mask_size = bits.take(20)?;
    let (enc_size, raw_size) = if flags & 1 != 0 { (bits.take(20)?, bits.take(20)?) } else { (0, 0) };
    let mut lookup = Vec::new();
    for index in 0..=255 {
        if bits.take(1)? != 0 { lookup.push(index); }
    }
    let mut equal = bits.stream(equal_size)?;
    let mut masks = bits.stream(mask_size)?;
    let mut encoding = bits.stream(enc_size)?;
    let mut raw = bits.stream(raw_size)?;
    let mut previous = HashMap::new();
    let mut first = Vec::new();
    for (i, frame) in frames.iter().enumerate() {
        let x0 = frame.left.checked_sub(xmin)? as usize;
        let y0 = frame.top.checked_sub(ymin)? as usize;
        for (cy, h) in cells(y0, frame.h) {
            for (cx, w) in cells(x0, frame.w) {
                let key = (cx / 4, cy / 4);
                let old = previous.get(&key).copied();
                if old.is_some() && equal_size != 0 && equal.take(1)? != 0 { continue; }
                let mask = if old.is_some() { masks.take(4)? } else { 15 };
                let encoded = mask != 0 && enc_size != 0 && encoding.take(1)? != 0;
                let codes = next_codes(&mut bits, &mut raw, encoded, mask, old.unwrap_or_default())?;
                previous.insert(key, codes);
                if i == 0 {
                    let mut colors = [0; 4];
                    for (dst, idx) in colors.iter_mut().zip(codes) { *dst = *lookup.get(idx as usize)?; }
                    first.push((cx - x0, cy - y0, w, h, colors));
                }
            }
        }
    }
    if [equal, masks, encoding, raw].iter().any(|s| s.position != s.end) { return None; }
    let frame = &frames[0];
    let mut out = vec![0; frame.w * frame.h];
    for (x, y, w, h, colors) in first {
        let count = if colors[0] == colors[1] { 0 } else if colors[1] == colors[2] { 1 } else { 2 };
        for row in y..y + h {
            for col in x..x + w {
                out[row * frame.w + col] = colors[bits.take(count)?];
            }
        }
    }
    Some((frame.w as u32, frame.h as u32, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the installed classic Town Portal sprite and Act I palette"]
    fn installed_badge_matches_approved_transparent_png() {
        let asset = load(&crate::assets::GameReader::new().unwrap()).unwrap();
        assert_eq!((asset.frame_w, asset.h), (108, 155));
        // FNV-1a of straight RGBA pixels from town-portal-glow.png, before scaling.
        let hash = asset.rgba.iter().fold(0xcbf29ce484222325u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
        });
        assert_eq!(hash, 0x25642285253ecc9f);
    }
}
