//! Keep the foliage pixel constants and the terrain overlay on the same donor.
use super::{RegisterClass, TBLEND_RANGES, TBlendWindow, g};
use std::sync::atomic::Ordering::Relaxed;

type Source = (wgpu::Buffer, u64, u64);

pub(super) fn donor(foliage: &g::FoliageWindowGpu) -> Option<Source> {
    foliage
        .draw0_resources
        .iter()
        .find_map(|(stage, class, reg, resource)| match resource {
            g::BoundResource::Buffer {
                buffer,
                offset,
                size,
            } if *stage == 1 && *class == RegisterClass::ConstantBuffer && *reg == 10 => {
                Some((buffer.clone(), *offset, *size))
            }
            _ => None,
        })
}

/// A different draw can use another root in the same backing buffer.
fn select<T: Eq>(source: &mut Option<T>, next: Option<T>, ready: bool) -> bool {
    if *source != next {
        *source = next;
        return false;
    }
    ready && source.is_some()
}

impl TBlendWindow {
    /// Also used inside an open render pass, where a copy is too late. In that
    /// case never expose the previous region's constants under a new binding.
    pub(super) fn select(&self, next: Option<Source>) -> bool {
        let Ok(mut source) = self.source.lock() else {
            return false;
        };
        let ready = select(&mut *source, next, self.primed.load(Relaxed));
        if !ready {
            self.primed.store(false, Relaxed);
        }
        ready
    }

    pub(super) fn prepare(&self, encoder: &mut wgpu::CommandEncoder, next: Option<Source>) {
        if !self.select(next) {
            self.refresh(encoder);
        }
    }

    /// Copy the donor first. The five subsequent patches preserve the other
    /// frame constants, including the donor's current lighting.
    pub(super) fn refresh(&self, encoder: &mut wgpu::CommandEncoder) {
        let Ok(source) = self.source.lock() else {
            return;
        };
        let Some((buffer, offset, size)) = source.as_ref() else {
            return;
        };
        if !buffer.usage().contains(wgpu::BufferUsages::COPY_SRC) {
            static NOTE: std::sync::Once = std::sync::Once::new();
            NOTE.call_once(|| {
                println!("clutter tblend WITHHELD: Foliage draw-0 CB10 buffer has no COPY_SRC")
            });
            return;
        }
        if !self.rows_set.load(Relaxed) {
            return;
        }
        encoder.copy_buffer_to_buffer(
            buffer,
            *offset,
            &self.cb10,
            0,
            (*size).min(self.cb10.size()),
        );
        for (at, n) in TBLEND_RANGES {
            encoder.copy_buffer_to_buffer(&self.overlay, at, &self.cb10, at, n);
        }
        if !self.primed.swap(true, Relaxed) {
            println!(
                "clutter tblend primed (Foliage draw-0 CB10 {size} B + rows 3, 7..12, 47, 52.w, 69..84)"
            );
        }
    }

    #[cfg(test)]
    pub(super) fn check_live_donor(&self, ready: bool) {
        if std::env::var_os("D2R_CLUTTER_CHECK_BLEND").is_some_and(|v| v == "1") {
            assert!(
                ready && self.rows_set.load(Relaxed),
                "mixed clutter draw did not prepare its current foliage PS CB10"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_donor_requires_current_buffer_offset_and_size() {
        let a = (1, 0, 1536);
        let mut current = None;
        assert!(!select(&mut current, None, true));
        assert!(!select(&mut current, Some(a), false));
        assert!(!select(&mut current, Some(a), false));
        assert!(select(&mut current, Some(a), true));
        for changed in [(1, 1536, 1536), (2, 1536, 1536), (2, 1536, 1024)] {
            assert!(!select(&mut current, Some(changed), true));
            assert_eq!(current, Some(changed));
            assert!(select(&mut current, Some(changed), true));
        }
        assert!(!select(&mut current, None, true));
        assert!(!select(&mut current, Some(a), true));
    }

    #[test]
    #[ignore = "DX12 readback, run under gpu_run"]
    fn dx12_blend_donor_changes_before_first_draw() {
        use crate::map_terrain::pollster_block;
        use wgpu::BufferUsages as Usage;
        use wgpu::util::DeviceExt;

        const ROOT: u64 = super::super::tr::ROOT_BYTES as u64;
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::DX12;
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster_block(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        }))
        .unwrap();
        assert_eq!(adapter.get_info().backend, wgpu::Backend::Dx12);
        let (device, queue) =
            pollster_block(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let input = |bytes: &[u8]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytes,
                usage: Usage::UNIFORM | Usage::COPY_SRC | Usage::COPY_DST,
            })
        };
        let region = input(&[vec![1; ROOT as usize], vec![2; ROOT as usize]].concat());
        let next = input(&[3; ROOT as usize]);
        let view = || {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d {
                        width: 1,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let tb = TBlendWindow {
            t35: view(),
            t41: view(),
            cb10: device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: ROOT,
                usage: Usage::UNIFORM | Usage::COPY_DST | Usage::COPY_SRC,
                mapped_at_creation: false,
            }),
            overlay: input(&[0x5a; ROOT as usize]),
            source: Default::default(),
            rows_set: true.into(),
            primed: false.into(),
        };
        let cases = [
            (&region, 0, 1),
            (&region, ROOT, 2),
            (&next, 0, 3),
            (&next, 0, 1),
            (&next, 0, 1),
        ];
        let rb = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: ROOT * cases.len() as u64,
            usage: Usage::MAP_READ | Usage::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        for (i, &(buffer, offset, _)) in cases.iter().enumerate() {
            // Placement refreshes the previous donor. Prepare the new one and
            // snapshot the exact bytes available to its first draw this frame.
            if i == 3 {
                // A continuing donor still receives fresh frame constants.
                encoder.copy_buffer_to_buffer(&region, 0, &next, 0, ROOT);
            } else if i == 4 {
                tb.prepare(&mut encoder, None);
                assert!(!tb.primed.load(Relaxed));
            }
            tb.refresh(&mut encoder);
            let source = Some((buffer.clone(), offset, ROOT));
            tb.prepare(&mut encoder, source.clone());
            assert!(tb.select(source));
            encoder.copy_buffer_to_buffer(&tb.cb10, 0, &rb, ROOT * i as u64, ROOT);
        }
        let submitted = queue.submit([encoder.finish()]).expect("GPU test submission failed");
        rb.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submitted),
                timeout: Some(std::time::Duration::from_secs(60)),
            })
            .unwrap();
        if let Some(error) = pollster_block(scope.pop()) {
            panic!("clutter blend donor validation: {error}");
        }
        let actual = rb.slice(..).get_mapped_range().unwrap();
        for (i, &(_, _, value)) in cases.iter().enumerate() {
            let mut expected = [value; ROOT as usize];
            for range in [48..64, 112..208, 752..768, 844..848, 1104..1360] {
                expected[range].fill(0x5a);
            }
            let at = i * ROOT as usize;
            assert_eq!(
                &actual[at..at + expected.len()],
                expected.as_slice(),
                "donor change {i}"
            );
        }
        drop(actual);
        rb.unmap();
    }
}
