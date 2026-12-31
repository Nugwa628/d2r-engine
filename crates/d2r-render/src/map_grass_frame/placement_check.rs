//! Read back one submitted crossing frame before another placement can reuse it.
#![cfg(test)]

use super::{FrameGrass, Result, bad, pl};
use crate::clutter_translate::COUNTER_WORDS;
use crate::map_clutter::ARGS_BYTES;
use d2r_map::clutter_table::{
    LAYERS_PER_BIOME, MAX_BIOMES, MAX_TYPES, RECORDS_PER_TYPE,
    frame::{ArgRow, ClutterFrame},
};
use std::time::Duration;

const BATCH: u64 = 16_384;
const STAGING_BYTES: u64 = BATCH * pl::RECORD_STRIDE;
const COUNTER_BYTES: usize = COUNTER_WORDS as usize * 4;
type Counts = [u32; MAX_BIOMES];

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

/// Read each live selector and layer as a full word. A masked low nibble
/// would hide stray bits or a stale sentinel. Never scan unused capacity.
fn grass_records(bytes: &[u8], first: u64, active: u8, counts: &mut Counts) -> Result<()> {
    let rows = bytes.chunks_exact(pl::RECORD_STRIDE as usize);
    if !rows.remainder().is_empty() {
        return Err(bad("incomplete grass placement record"));
    }
    for (i, row) in rows.enumerate() {
        let slot = word(row, 92);
        let layer = word(row, 12);
        if slot as usize >= MAX_BIOMES
            || active & (1 << slot) == 0
            || layer as usize >= LAYERS_PER_BIOME
        {
            return Err(bad(format!(
                "grass record {} has slot {slot} layer {layer}, active mask {active:#x}",
                first + i as u64
            )));
        }
        counts[slot as usize] += 1;
    }
    Ok(())
}

struct Layout {
    active: u8,
    owners: Vec<u8>,
    rows: Vec<ArgRow>,
}

impl Layout {
    fn snapshot(frame: &ClutterFrame, active: u8) -> Result<Self> {
        let types = (frame.record_elements() / u64::from(RECORDS_PER_TYPE)) as usize;
        if types > MAX_TYPES || active.count_ones() < 2 {
            return Err(bad("expected a bounded mixed placement"));
        }
        let mut owners = vec![u8::MAX; types];
        for slot in 0..MAX_BIOMES as u8 {
            let range = frame.slot(slot);
            if range.is_some() != (active & (1 << slot) != 0) {
                return Err(bad(format!(
                    "grass and clutter disagree on active slot {slot}"
                )));
            }
            if let Some(range) = range {
                for ty in range.types.clone() {
                    let owner = owners
                        .get_mut(ty as usize)
                        .ok_or_else(|| bad("clutter type overflow"))?;
                    if *owner != u8::MAX {
                        return Err(bad("overlapping clutter type ranges"));
                    }
                    *owner = slot;
                }
            }
        }
        if owners.contains(&u8::MAX) {
            return Err(bad("unassigned clutter type"));
        }
        Ok(Self {
            active,
            owners,
            rows: frame.arg_rows().to_vec(),
        })
    }

    /// Validate the count copies into every draw, including all parts of a
    /// shared type. Count instances once per type rather than per draw.
    fn check(&self, bytes: &[u8], capacity: u32) -> Result<(u32, Counts)> {
        if bytes.len() != 8 + COUNTER_BYTES + self.rows.len() * ARGS_BYTES as usize {
            return Err(bad("wrong placement counter readback size"));
        }
        let blades = word(bytes, 0);
        let instances = word(bytes, 4);
        if blades > capacity || blades != instances {
            return Err(bad(format!(
                "grass count {blades}, capacity {capacity}, indirect instances {instances}"
            )));
        }
        let (counters, args) = bytes[8..].split_at(COUNTER_BYTES);
        let mut counts = [0; MAX_BIOMES];
        for i in 0..COUNTER_WORDS as usize {
            let n = word(counters, 4 * i);
            if n > RECORDS_PER_TYPE || (i >= self.owners.len() && n != 0) {
                return Err(bad(format!("invalid clutter counter {i}: {n}")));
            }
            if let Some(&slot) = self.owners.get(i) {
                counts[slot as usize] += n;
            }
        }
        // The entire dispatch shares a single grid. One sample can match
        // only one authored interval, even across a biome boundary.
        if counts.iter().sum::<u32>() > RECORDS_PER_TYPE {
            return Err(bad(format!(
                "clutter exceeds the placement grid: {counts:?}"
            )));
        }
        for (i, &(ty, mut expected)) in self.rows.iter().enumerate() {
            if ty as usize >= self.owners.len() {
                return Err(bad(format!("unassigned type {ty} for clutter draw {i}")));
            }
            expected[1] = word(counters, ty as usize * 4);
            let actual: [u32; 5] =
                std::array::from_fn(|j| word(args, i * ARGS_BYTES as usize + j * 4));
            if actual != expected {
                return Err(bad(format!(
                    "clutter draw {i} type {ty}: {actual:?}, expected {expected:?}"
                )));
            }
        }
        eprintln!(
            "clutter placement type owners {:?}, counters {:?}",
            self.owners,
            (0..self.owners.len())
                .map(|i| word(counters, 4 * i))
                .collect::<Vec<_>>()
        );
        Ok((blades, counts))
    }
}

fn read<T>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    staging: &wgpu::Buffer,
    sources: &[(&wgpu::Buffer, u64, u64)],
    check: impl FnOnce(&[u8]) -> Result<T>,
) -> Result<T> {
    let mut encoder = device.create_command_encoder(&Default::default());
    let mut used = 0;
    for &(src, offset, size) in sources {
        if !src.usage().contains(wgpu::BufferUsages::COPY_SRC)
            || offset + size > src.size()
            || used + size > staging.size()
            || size == 0
        {
            return Err(bad("invalid placement readback range or buffer usage"));
        }
        encoder.copy_buffer_to_buffer(src, offset, staging, used, size);
        used += size;
    }
    submit_readback(device, queue, staging, encoder, used, check)
}

fn submit_readback<T>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    staging: &wgpu::Buffer,
    encoder: wgpu::CommandEncoder,
    used: u64,
    check: impl FnOnce(&[u8]) -> Result<T>,
) -> Result<T> {
    let submission = queue.submit([encoder.finish()]).ok_or_else(|| bad("grass readback submission failed"))?;
    let slice = staging.slice(..used);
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
    let checked = check(&bytes);
    drop(bytes);
    staging.unmap();
    checked
}

// Capture only requested frames. Bracket just the blade draw, excluding
// clutter and later compositing. Count changed RGB at live IDs, never alpha.
#[derive(Default)]
pub(super) struct LitProbe {
    requested: bool,
    pub(super) mask_all: bool,
    pub(super) pair: Option<LitPair>,
}

pub(super) struct LitPair {
    staging: wgpu::Buffer,
    pitch: u32,
    rgb: usize,
    height: u32,
}

impl LitProbe {
    pub(super) fn begin(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        hdr: &wgpu::Texture,
    ) -> Option<LitPair> {
        if !std::mem::take(&mut self.requested) {
            return None;
        }
        let (pixel, rgb) = match hdr.format() {
            wgpu::TextureFormat::Rg11b10Ufloat => (4, 4),
            wgpu::TextureFormat::Rgba16Float => (8, 6),
            other => panic!("unexpected HDR format {other:?}"),
        };
        let pitch = (pixel * hdr.width()).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let height = hdr.height();
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grass draw HDR and visibility check"),
            size: 3 * u64::from(pitch) * u64::from(height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let pair = LitPair {
            staging,
            pitch,
            rgb,
            height,
        };
        pair.copy(encoder, hdr, 0);
        Some(pair)
    }
}

impl LitPair {
    pub(super) fn copy(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        plane: u64,
    ) {
        assert_eq!(texture.height(), self.height);
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: plane * u64::from(self.pitch) * u64::from(self.height),
                    bytes_per_row: Some(self.pitch),
                    rows_per_image: None,
                },
            },
            texture.size(),
        );
    }
}

fn visible_ids(
    bytes: &[u8],
    slots: &[u8],
    clear: u32,
    pitch: usize,
    width: usize,
    rgb: usize,
) -> Result<(Counts, Counts)> {
    let (mut visible, mut lit) = ([0; MAX_BIOMES], [0; MAX_BIOMES]);
    let stride = match rgb {
        4 => 4,
        6 => 8,
        _ => return Err(bad("unsupported grass HDR pixel format")),
    };
    if width == 0 || width > pitch / stride || bytes.is_empty() || bytes.len() % (3 * pitch) != 0 {
        return Err(bad("expected three complete padded grass planes"));
    }
    let (before, tail) = bytes.split_at(bytes.len() / 3);
    let (after, ids) = tail.split_at(before.len());
    for (row, line) in ids.chunks_exact(pitch).enumerate() {
        for x in 0..width {
            let at = row * pitch + x * stride;
            let changed = before[at..at + rgb] != after[at..at + rgb];
            let id = word(line, 4 * x);
            if id == clear {
                if changed {
                    return Err(bad(format!("grass lit uncovered pixel {x},{row}")));
                }
                continue;
            }
            let slot = *slots
                .get(id as usize)
                .ok_or_else(|| bad(format!("grass ID {id} exceeds live count {}", slots.len())))?
                as usize;
            visible[slot] += 1;
            if changed {
                lit[slot] += 1;
            }
        }
    }
    Ok((visible, lit))
}

#[test]
fn visibility_uses_live_records_skips_clear_and_checks_lit_rgb() {
    let ids = [2u32, 0, 9, 1, 1].map(u32::to_le_bytes).concat();
    let mut pixels = vec![0; 120];
    pixels[40] = 4;
    pixels[54] = 1; // alpha only
    pixels[64] = 7;
    pixels[80..100].copy_from_slice(&ids);
    let check = |data: &[u8]| visible_ids(data, &[3, 0, 2], 9, 40, 5, 6);
    assert!(check(&pixels[..100]).is_err());
    assert_eq!(check(&pixels).unwrap(), ([2, 0, 1, 1], [1, 0, 1, 0]));
    pixels[56] = 1;
    assert!(check(&pixels).is_err());
    pixels[56] = 0;
    pixels[80] = 3;
    assert!(check(&pixels).is_err());
}

impl FrameGrass {
    pub(crate) fn request_masked_check(&self) {
        self.request_lit_check();
        self.lit_probe.lock().unwrap().mask_all = true;
    }

    pub(crate) fn request_lit_check(&self) {
        *self.lit_probe.lock().unwrap() = LitProbe {
            requested: true,
            mask_all: false,
            pair: None,
        };
    }

    /// After submission return counts of grass and clutter records per
    /// material slot. A visible slot may have no placement on a given frame.
    pub(crate) fn check_material_placement(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        ids: &wgpu::Texture,
    ) -> Result<(Counts, Counts, Counts, Counts)> {
        let (layout, counter, args) = {
            let state = self
                .materials
                .lock()
                .map_err(|_| bad("materials poisoned"))?;
            let combined = state
                .combined
                .as_ref()
                .ok_or_else(|| bad("no mixed clutter placement"))?;
            let active = state
                .slots
                .iter()
                .fold(0u8, |mask, (slot, _)| mask | (1 << slot));
            let (frame, place) = combined.placement_check_inputs();
            let layout = Layout::snapshot(frame, active)?;
            if place.records.size()
                != frame.record_elements() * u64::from(crate::clutter_translate::RECORD_STRIDE)
                || place.counter.size() != COUNTER_BYTES as u64
                || place.args.size() != layout.rows.len() as u64 * ARGS_BYTES
            {
                return Err(bad("clutter buffer sizes disagree with the active layout"));
            }
            (layout, place.counter.clone(), place.args.clone())
        };
        let p = &self.placement;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grass crossing placement readback"),
            size: STAGING_BYTES,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let (n, clutter) = read(
            device,
            queue,
            &staging,
            &[
                (&p.counter, 4, 4),
                (&p.args, 4, 4),
                (&counter, 0, counter.size()),
                (&args, 0, args.size()),
            ],
            |bytes| layout.check(bytes, p.plan.capacity),
        )?;
        let mut slots = Vec::with_capacity(n as usize);
        let mut grass = [0; MAX_BIOMES];
        let mut first = 0;
        while first < u64::from(n) {
            let count = (u64::from(n) - first).min(BATCH);
            read(
                device,
                queue,
                &staging,
                &[(
                    &p.records,
                    first * pl::RECORD_STRIDE,
                    count * pl::RECORD_STRIDE,
                )],
                |bytes| {
                    grass_records(bytes, first, layout.active, &mut grass)?;
                    slots.extend(
                        bytes
                            .chunks_exact(pl::RECORD_STRIDE as usize)
                            .map(|row| row[92]),
                    );
                    Ok(())
                },
            )?;
            first += count;
        }
        assert_eq!(ids.format(), wgpu::TextureFormat::R32Uint);
        let pair = self
            .lit_probe
            .lock()
            .unwrap()
            .pair
            .take()
            .ok_or_else(|| bad("missing blade draw capture"))?;
        let mut enc = device.create_command_encoder(&Default::default());
        pair.copy(&mut enc, ids, 2);
        let (visible, lit) = submit_readback(
            device,
            queue,
            &pair.staging,
            enc,
            pair.staging.size(),
            |bytes| {
                visible_ids(
                    bytes,
                    &slots,
                    p.plan.capacity,
                    pair.pitch as usize,
                    ids.width() as usize,
                    pair.rgb,
                )
            },
        )?;
        Ok((grass, clutter, visible, lit))
    }
}

#[test]
fn grass_readback_checks_full_selector_layer_and_sparse_membership() {
    let mut records = vec![0; 320];
    records[92] = 3;
    records[160 + 92] = 1;
    records[160 + 12] = 9;
    let mut counts = [0; 4];
    grass_records(&records, BATCH, 0b1010, &mut counts).unwrap();
    assert_eq!(counts, [0, 1, 0, 1]);
    for (offset, value) in [(12, 10), (92, 0), (92, 4), (95, 1)] {
        let mut bad = records.clone();
        bad[offset] = value;
        assert!(grass_records(&bad, 0, 0b1010, &mut [0; 4]).is_err());
    }
    assert!(grass_records(&records[..319], 0, 0b1010, &mut [0; 4]).is_err());
}

#[test]
fn placement_readback_checks_counter_bounds_and_each_draw_copy() {
    let layout = Layout {
        active: 0b1010,
        owners: vec![3, 1],
        rows: vec![
            (0, [3, 0, 0, 0, 0]),
            (0, [6, 0, 0, 0, 0]),
            (1, [12, 0, 0, 0, 0]),
        ],
    };
    let args = 8 + COUNTER_BYTES;
    let mut bytes = vec![0; args + 60];
    bytes[..16].copy_from_slice(&[42, 0, 0, 0, 42, 0, 0, 0, 13, 0, 0, 0, 7, 0, 0, 0]);
    for (i, (indices, instances)) in [(3, 13), (6, 13), (12, 7)].into_iter().enumerate() {
        bytes[args + 20 * i] = indices;
        bytes[args + 20 * i + 4] = instances;
    }
    assert_eq!(layout.check(&bytes, 42).unwrap(), (42, [0, 7, 0, 13]));
    assert!(layout.check(&bytes, 41).is_err());
    for (offset, value) in [
        (4, 0u32),
        (8, 5185),
        (8, 5184),
        (16, 1),
        (args + 24, 7),
        (args + 40, 11),
        (args + 56, 1),
    ] {
        let mut bad = bytes.clone();
        bad[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        assert!(layout.check(&bad, 42).is_err());
    }
}
