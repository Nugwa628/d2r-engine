use super::super::cast::{Read, tsv_rows};

// The ordinary type-2 overlay resolves Filename through celheaders.dcx, with
// the sprite header as fallback. Both give 16 for IceCastNew03; *Frames is 15.
#[derive(Clone, Copy)]
pub struct OverlayClock {
    frames: u32,
    rate: u32,
}
impl OverlayClock {
    // Each unique scene update adds truncated Q8 progress. At the terminal
    // phase the node goes inactive; the following update unlinks its HD owner.
    pub fn updates(self, hz: u32) -> u64 {
        let increment = u64::from(self.rate) * 16 * 25 / u64::from(hz);
        (u64::from(self.frames) * 256).div_ceil(increment)
    }
    pub fn owner_seconds(self) -> f32 {
        self.updates(60) as f32 / 60.
    }
}
pub fn overlay_clock(read: Read<'_>, name: &str) -> Result<OverlayClock, String> {
    let rows = tsv_rows(&read("data/global/excel/overlay.txt")?);
    let row = rows
        .iter()
        .find(|r| r.get("overlay").is_some_and(|v| v == name))
        .ok_or("missing overlay row")?;
    let rate: u32 = row
        .get("AnimRate")
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .ok_or("invalid overlay AnimRate")?;
    let file = row
        .get("Filename")
        .ok_or("missing overlay Filename")?
        .to_ascii_lowercase();
    let hash = file.bytes().fold(0x811c9dc5u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x1000193)
    });
    let headers = read("data/global/celheaders.dcx").unwrap_or_default();
    let frames = headers
        .chunks_exact(8)
        .find(|r| r[..4] == hash.to_le_bytes())
        .map(|r| u32::from_le_bytes(r[4..8].try_into().unwrap()));
    let frames = match frames {
        Some(n) => n,
        None => {
            let sprite = read(&format!("data/global/overlays/{file}.dcc"))?;
            let h = sprite
                .get(..7)
                .filter(|h| h[..2] == [0x74, 6] && h[2] > 0) // signature, version, directions
                .ok_or("invalid overlay DCC")?;
            u32::from_le_bytes(h[3..7].try_into().unwrap())
        }
    };
    if frames == 0 {
        return Err("empty overlay".into());
    }
    Ok(OverlayClock { frames, rate })
}
