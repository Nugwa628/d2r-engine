//! One mixed placement, with per-domain material policy and immutable VS roots.

use super::{
    Arc, ClutterDomain, ClutterDomains, ClutterTerrainFrame, ClutterWindowState, Mutex, Result,
    WindowDraw, bad, ct, g, tr,
};
use crate::map_grass_placement::{PlacementPipeline, WindowPlacement};
use ct::frame::{ClutterFrame, SlotRange};
use std::num::NonZeroU64;

const TYPE_BYTES: u64 = tr::RECORDS_PER_TYPE as u64 * tr::RECORD_STRIDE as u64;

/// Both clutter VS layouts use CB0.x solely to address t4 at
/// `local_type * 5184 + SV_InstanceID`. Rebase the SRV instead of rewriting
/// shared roots. A domain can simultaneously be used in a single window.
#[derive(Clone, Copy, Debug)]
pub(super) struct DrawRange {
    offset: u64,
    size: NonZeroU64,
    pub(super) first_draw: usize,
}

impl DrawRange {
    fn new(range: &SlotRange, capacity: u64, alignment: u32) -> Result<Self> {
        let offset = u64::from(range.types.start) * TYPE_BYTES;
        let end = u64::from(range.types.end) * TYPE_BYTES;
        if end <= offset
            || end > capacity
            || alignment == 0
            || !offset.is_multiple_of(u64::from(alignment))
        {
            return Err(bad("invalid mixed clutter record range"));
        }
        Ok(Self {
            offset,
            size: NonZeroU64::new(end - offset).unwrap(),
            first_draw: range.draws.start,
        })
    }

    pub(super) fn binding(self, records: &wgpu::Buffer) -> wgpu::BindingResource<'_> {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: records,
            offset: self.offset,
            size: Some(self.size),
        })
    }
}

/// The pixel shader selects one of four sets of blend presets from the
/// physical cell of the wrapped terrain ring, two bits per cell (CB10 7..12).
fn blend_cells(selectors: &[u8; 324], active: u8) -> Result<[u8; 96]> {
    let mut bytes = [0; 96];
    for (i, &slot) in selectors.iter().enumerate() {
        if usize::from(slot) >= ct::MAX_BIOMES || active & (1 << slot) == 0 {
            return Err(bad("invalid terrain blend slot"));
        }
        bytes[i / 4] |= slot << (2 * (i % 4));
    }
    Ok(bytes)
}

pub(super) fn write_blend_rows(
    dst: &mut [u8],
    biomes: impl IntoIterator<Item = (u8, [[f32; 4]; 4])>,
    diagnostic: Option<[f32; 4]>,
) {
    for (slot, rows) in biomes {
        for (mode, mut row) in rows.into_iter().enumerate() {
            if mode != 0 {
                row = diagnostic.unwrap_or(row);
            }
            let start = (69 + 4 * usize::from(slot) + mode) * 16;
            for (i, v) in row.into_iter().enumerate() {
                let at = start + i * 4;
                dst[at..at + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
    }
}

struct AdditionalDomain {
    slot: u8,
    domain: Arc<ClutterDomain>,
    draw: WindowDraw,
}

/// One active ring only. A change of domain identity, order or slot requires
/// rebuilding the layout, SRV ranges and indirect draw offsets together.
pub struct CombinedClutter {
    layout: ClutterFrame,
    window: ClutterWindowState,
    first: (u8, Arc<ClutterDomain>),
    others: Vec<AdditionalDomain>,
    // The terrain donor uses its own frame bank, with the same overlay as
    // the foliage path. Each occupied slot writes all four modes every frame.
    overlay: Mutex<Vec<u8>>,
}

impl CombinedClutter {
    pub fn bind(
        device: &wgpu::Device,
        grass: &PlacementPipeline,
        w: &WindowPlacement,
        domains: &[(u8, &Arc<ClutterDomain>)],
    ) -> Result<Option<Self>> {
        if !(2..=ct::MAX_BIOMES).contains(&domains.len()) {
            return Ok(None);
        }
        let (first_slot, first) = domains[0];
        let blend = g::clutter_tblend();
        for (i, &(_, domain)) in domains.iter().enumerate() {
            if !Arc::ptr_eq(&domain.placement, &first.placement)
                || domains[..i].iter().any(|(_, d)| Arc::ptr_eq(d, domain))
                || domain.draw.draws() == 0
                || (blend && domain.tblend_rows.is_none())
            {
                return Ok(None);
            }
        }
        let rows: Vec<_> = domains.iter().map(|(_, d)| d.draw.arg_rows()).collect();
        let layout = ClutterFrame::pack(
            domains
                .iter()
                .zip(&rows)
                .map(|(&(slot, d), rows)| (slot, &d.table, rows.as_slice())),
        )
        .map_err(bad)?;
        let alignment = device.limits().min_storage_buffer_offset_alignment;
        let range = |slot| {
            DrawRange::new(
                layout.slot(slot).expect("packed clutter slot"),
                layout.record_elements() * u64::from(tr::RECORD_STRIDE),
                alignment,
            )
        };
        let mut others = Vec::with_capacity(domains.len() - 1);
        for &(slot, domain) in &domains[1..] {
            others.push(AdditionalDomain {
                slot,
                domain: Arc::clone(domain),
                draw: WindowDraw {
                    range: Some(range(slot)?),
                    ..Default::default()
                },
            });
        }
        let Some(mut window) = first.bind_layout(
            device,
            grass,
            w,
            layout.record_elements(),
            layout.arg_rows(),
        )?
        else {
            return Ok(None);
        };
        if blend && window.tblend.is_none() {
            return Ok(None);
        }
        window.draw.range = Some(range(first_slot)?);
        Ok(Some(Self {
            layout,
            window,
            first: (first_slot, Arc::clone(first)),
            others,
            overlay: Mutex::new(if blend {
                vec![0; tr::ROOT_BYTES as usize]
            } else {
                Vec::new()
            }),
        }))
    }

    fn active(&self) -> impl Iterator<Item = (u8, &Arc<ClutterDomain>, &WindowDraw)> {
        std::iter::once((self.first.0, &self.first.1, &self.window.draw))
            .chain(self.others.iter().map(|d| (d.slot, &d.domain, &d.draw)))
    }

    pub fn matches(&self, domains: &[(u8, &Arc<ClutterDomain>)]) -> bool {
        domains.len() == 1 + self.others.len()
            && self
                .active()
                .zip(domains)
                .all(|((slot, domain, _), &(s, d))| slot == s && Arc::ptr_eq(domain, d))
    }

    pub fn bytes(&self) -> u64 {
        self.window.place.bytes()
    }

    #[cfg(test)]
    pub(crate) fn placement_check_inputs(
        &self,
    ) -> (&ClutterFrame, &crate::map_clutter::ClutterWindow) {
        (&self.layout, &self.window.place)
    }

    pub fn write(&self, cb11: &mut [u8]) -> Result<()> {
        self.layout.write(cb11).map_err(bad)
    }

    pub fn set_frame_rows(
        &self,
        queue: &wgpu::Queue,
        cb10: &[u8],
        d: Option<[f32; 2]>,
        selectors: &[u8; 324],
    ) -> Result<()> {
        let Some(tb) = &self.window.tblend else {
            return Ok(());
        };
        if cb10.len() < 48 * 16 {
            return Err(bad("short clutter CB10"));
        }
        let active = self
            .active()
            .fold(0u8, |mask, (slot, _, _)| mask | (1 << slot));
        let cells = blend_cells(selectors, active)?;
        let rows = self
            .active()
            .filter_map(|(slot, domain, _)| Some((slot, domain.tblend_rows?)));
        let mut overlay = self
            .overlay
            .lock()
            .map_err(|_| bad("clutter overlay poisoned"))?;
        ClutterDomain::write_overlay(queue, tb, cb10, d, Some(&cells), rows, &mut overlay);
        Ok(())
    }

    pub fn record_place(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        d: Option<[f32; 2]>,
    ) {
        self.first.1.record_place(encoder, &self.window);
        if let Some(shift) = d {
            let place = &self.window.place;
            crate::map_grass::grass_frame::shared(device).record_clutter(
                device,
                queue,
                encoder,
                &place.records,
                &place.counter,
                shift,
            );
        }
    }

    /// Select the same region as the upcoming foliage passes. Placement has
    /// already refreshed a continuing donor, so only a new one needs a copy.
    pub fn prepare_foliage_blend(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        donor: Option<&g::FoliageWindowGpu>,
    ) {
        if let Some(tb) = &self.window.tblend {
            tb.prepare(encoder, donor.and_then(super::blend::donor));
        }
    }

    pub fn record_draw(
        &self,
        device: &wgpu::Device,
        pass: &mut wgpu::RenderPass<'_>,
        foliage: &g::FoliageWindowGpu,
        zero: &g::ZeroResources,
        samplers: &g::HostSamplers,
    ) -> Result<usize> {
        let mut total = 0;
        for (_, domain, draw) in self.active() {
            total += domain.record_foliage(
                device,
                pass,
                &self.window,
                draw,
                foliage,
                zero,
                samplers,
                None,
            )?;
        }
        Ok(total)
    }

    pub fn record_extra(
        &self,
        device: &wgpu::Device,
        pass: &mut wgpu::RenderPass<'_>,
        foliage: &g::FoliageWindowGpu,
        zero: &g::ZeroResources,
        samplers: &g::HostSamplers,
        which: usize,
    ) -> Result<usize> {
        let mut total = 0;
        for (_, domain, draw) in self.active() {
            total += domain.record_foliage(
                device,
                pass,
                &self.window,
                draw,
                foliage,
                zero,
                samplers,
                Some(which),
            )?;
        }
        Ok(total)
    }

    pub fn record_terrain_extra(
        &self,
        cache: &ClutterDomains,
        pass: &mut wgpu::RenderPass<'_>,
        frame: &ClutterTerrainFrame<'_>,
        which: usize,
    ) -> Result<usize> {
        let overlay = self
            .overlay
            .lock()
            .map_err(|_| bad("clutter overlay poisoned"))?;
        let bytes = self.window.tblend.as_ref().map(|_| overlay.as_slice());
        let mut total = 0;
        for (_, domain, draw) in self.active() {
            total +=
                domain.record_terrain_at(cache, pass, &self.window, draw, frame, which, bytes)?;
        }
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combined_ranges_preserve_local_vertex_roots_and_draw_rows() {
        let range = SlotRange {
            types: 21..39,
            draws: 24..46,
        };
        let size = 39 * 5184 * 32;
        let view = DrawRange::new(&range, size, 256).unwrap();
        assert_eq!(view.offset + view.size.get(), size);
        for ty in 0..18 {
            for instance in [0, 1, 5183] {
                let local = (ty * 5184 + instance) * 32;
                let global = ((21 + ty) * 5184 + instance) * 32;
                assert_eq!(view.offset + local, global);
                assert!(local + 32 <= view.size.get());
            }
        }
        assert_eq!((view.first_draw + 21) * 20, 900);
        assert!(DrawRange::new(&range, size - 1, 256).is_err());
        assert!(DrawRange::new(&range, size, 4096).is_err());
        let empty = SlotRange {
            types: 3..3,
            draws: 0..0,
        };
        assert!(DrawRange::new(&empty, size, 256).is_err());
    }

    #[test]
    fn combined_blend_selectors_match_wrapped_cell_word_and_component() {
        let mut selectors = std::array::from_fn(|i| ((i * 13 + i / 18) % 4) as u8);
        let bytes = blend_cells(&selectors, 0xf).unwrap();
        for (i, &slot) in selectors.iter().enumerate() {
            let at = (i >> 6) * 16 + ((i >> 4) & 3) * 4;
            let word = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
            assert_eq!(u32::from(slot), word >> ((i & 15) * 2) & 3);
        }
        assert_eq!(bytes[81..], [0; 15]);
        assert!(blend_cells(&selectors, 0b1010).is_err());
        selectors[323] = 4;
        assert!(blend_cells(&selectors, 0xf).is_err());
    }

    #[test]
    fn combined_blend_presets_follow_sparse_slots_not_draw_order() {
        let mut dst = [0; tr::ROOT_BYTES as usize];
        let a = std::array::from_fn(|mode| [mode as f32 + 0.125; 4]);
        let b = std::array::from_fn(|mode| [mode as f32 - 0.25; 4]);
        write_blend_rows(&mut dst, [(3, a), (1, b)], None);
        for slot in 0..4 {
            for mode in 0..4 {
                let row = 69 + slot * 4 + mode;
                let expected = match slot {
                    1 => b[mode],
                    3 => a[mode],
                    _ => [0.0; 4],
                };
                for (i, v) in expected.iter().enumerate() {
                    let at = row * 16 + i * 4;
                    assert_eq!(&dst[at..at + 4], &v.to_le_bytes());
                }
            }
        }
        assert!(
            dst[..69 * 16]
                .iter()
                .chain(&dst[85 * 16..])
                .all(|&b| b == 0)
        );
    }
}
