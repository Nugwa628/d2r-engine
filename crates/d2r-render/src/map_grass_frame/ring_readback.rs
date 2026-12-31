//! Check submitted frame t36 against the exact resident mip-zero blocks held
//! by the frame. Only the crossing fixture should stall for this readback.
#![cfg(test)]

use super::{FrameGrass, RING, Result, at, bad, frame_anchor};
use std::time::Duration;

const STAGING_LIMIT: usize = 8 * 1024 * 1024;
const SLOTS: usize = (RING * RING) as usize;

fn coordinates(index: usize) -> [u32; 2] {
    let i = index as u32;
    [i % RING as u32, i / RING as u32]
}

fn check_block(
    index: usize,
    owner: Option<([i32; 2], u8)>,
    side: usize,
    pitch: usize,
    pair: &[u8],
) -> Result<()> {
    let (frame, resident) = pair.split_at(side * pitch);
    for y in 0..side {
        let row = y * pitch;
        for x in 0..side {
            let p = row + x * 4;
            let got = &frame[p..p + 4];
            // A missing block has no source copy. Its previous staging bytes
            // must never become the reference for an empty ring slot.
            let mut expected = [0; 4];
            if let Some((_, selector)) = owner {
                expected.copy_from_slice(&resident[p..p + 4]);
                if selector != 0 {
                    expected[2] = (expected[2] & 0xf0) | selector;
                }
            }
            if got != expected || owner.is_some_and(|(_, selector)| got[2] & 15 != selector) {
                let raw = owner.map(|_| &resident[p..p + 4]);
                return Err(bad(format!(
                    "t36 slot {:?}, owner (cell, selector) {owner:?}, local texel ({x}, {y}): resident {raw:?}, expected {expected:?}, frame {got:?}",
                    coordinates(index)
                )));
            }
        }
    }
    Ok(())
}

impl FrameGrass {
    /// Call after the frame has submitted, before recording the next one.
    /// Counts include only occupied blocks. Every remaining block must be zero.
    pub(crate) fn check_material_ring(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<[usize; 4]> {
        // Keep texture handles alive without holding the ring lock while polling.
        let held = self
            .ring
            .held
            .lock()
            .map_err(|_| bad("ring poisoned"))?
            .clone();
        let frame = &self.ring.textures[1];
        let side = self.ring.block;
        let valid = |t: &wgpu::Texture| {
            t.format() == wgpu::TextureFormat::Rgba8Unorm
                && t.dimension() == wgpu::TextureDimension::D2
                && t.sample_count() == 1
                && t.depth_or_array_layers() == 1
                && t.width() == side * RING as u32
                && t.height() == t.width()
                && t.usage().contains(wgpu::TextureUsages::COPY_SRC)
        };
        if side == 0 || held.len() != SLOTS || !valid(frame) {
            return Err(bad("t36 readback requires an RGBA8 UNORM frame ring"));
        }
        let anchor = frame_anchor();
        for (i, entry) in held.iter().enumerate() {
            if let Some((cell, src, selector)) = entry {
                let slot = d2r_map::generation::game_ring::ring_phase_with(*cell, anchor);
                if *selector > 3
                    || !valid(src)
                    || src == frame
                    || slot != coordinates(i).map(|v| v as i32)
                {
                    return Err(bad(format!(
                        "invalid t36 source at slot {i}, cell {cell:?}, selector {selector}"
                    )));
                }
            }
        }
        // Interleave actual and reference blocks. A 128-square ring needs
        // six batches at most, regardless of the number of source windows.
        let pitch = (side * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let pair_bytes = 2 * pitch as usize * side as usize;
        let capacity = SLOTS.min(STAGING_LIMIT / pair_bytes);
        if capacity == 0 {
            return Err(bad("t36 block pair exceeds staging limit"));
        }
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grass t36 block comparison"),
            size: (capacity * pair_bytes) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let extent = wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        };
        let mut counts = [0; 4];
        for (batch, entries) in held.chunks(capacity).enumerate() {
            let mut encoder = device.create_command_encoder(&Default::default());
            for (j, entry) in entries.iter().enumerate() {
                let [x, y] = coordinates(batch * capacity + j).map(|v| v * side);
                let mut copy = |t: &wgpu::Texture, offset: usize| {
                    encoder.copy_texture_to_buffer(
                        at(t, x, y),
                        wgpu::TexelCopyBufferInfo {
                            buffer: &staging,
                            layout: wgpu::TexelCopyBufferLayout {
                                offset: offset as u64,
                                bytes_per_row: Some(pitch),
                                rows_per_image: Some(side),
                            },
                        },
                        extent,
                    );
                };
                copy(frame, j * pair_bytes);
                if let Some((_, src, _)) = entry {
                    copy(src, j * pair_bytes + pair_bytes / 2);
                }
            }
            let submission = queue.submit([encoder.finish()]).ok_or_else(|| bad("grass readback submission failed"))?;
            let slice = staging.slice(..(entries.len() * pair_bytes) as u64);
            let (send, receive) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |r| {
                let _ = send.send(r);
            });
            let timeout = Duration::from_secs(60);
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(timeout),
                })
                .map_err(bad)?;
            receive.recv_timeout(timeout).map_err(bad)?.map_err(bad)?;
            let bytes = slice.get_mapped_range().map_err(bad)?;
            for (j, entry) in entries.iter().enumerate() {
                let pair = &bytes[j * pair_bytes..(j + 1) * pair_bytes];
                let owner = entry.as_ref().map(|(cell, _, slot)| (*cell, *slot));
                check_block(
                    batch * capacity + j,
                    owner,
                    side as usize,
                    pitch as usize,
                    pair,
                )?;
                if let Some((_, selector)) = owner {
                    counts[usize::from(selector)] += 1;
                }
            }
            drop(bytes);
            staging.unmap();
        }
        Ok(counts)
    }
}

#[test]
fn ring_reference_checks_all_channels_selectors_and_empty_blocks() {
    let owner = |s| Some(([1, 2], s));
    let mut pair = [0; 16]; // One texel + four padding bytes per row.
    pair[8..12].copy_from_slice(&[42, 33, 0x70, 255]);
    pair[4] = 123;
    assert!(check_block(0, None, 1, 8, &pair).is_ok());
    for selector in 0..=3 {
        pair[..4].copy_from_slice(&[42, 33, 0x70 | selector, 255]);
        assert!(check_block(0, owner(selector), 1, 8, &pair).is_ok());
        assert!(check_block(0, None, 1, 8, &pair).is_err());
        for channel in 0..4 {
            pair[channel] ^= 0x10;
            assert!(check_block(0, owner(selector), 1, 8, &pair).is_err());
            pair[channel] ^= 0x10;
        }
        assert!(check_block(0, owner(selector ^ 1), 1, 8, &pair).is_err());
    }
    // Slot zero must be an unmodified copy AND carry the correct selector.
    pair[10] = pair[2];
    assert!(check_block(0, owner(0), 1, 8, &pair).is_err());
}
