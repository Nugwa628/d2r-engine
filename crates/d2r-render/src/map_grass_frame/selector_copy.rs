//! Host transfer for t36 mip zero only. The resident source keeps its original
//! bytes. Slot zero still uses the ordinary texture copy in the frame ring.
use super::{RING, Result, bad};
use wgpu::util::DeviceExt;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const SLOTS: usize = (RING * RING) as usize;
const LABEL: Option<&str> = Some("grass frame t36 selector transfer");

// Each dispatch slice covers one physical block. No filtering, sRGB conversion,
// texture aliasing or dependency on a previous window's transfer.
const COPY: &str = r#"
@group(0) @binding(0) var resident: texture_2d<f32>;
@group(0) @binding(1) var frame_ring: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(2) var<storage, read> changes: array<vec4<u32>>;

@compute @workgroup_size(8, 8, 1)
fn copy_blocks(@builtin(global_invocation_id) id: vec3<u32>) {
    let change = changes[id.z];
    if (id.x >= change.z || id.y >= change.z) { return; }
    let pixel = vec2<i32>(change.xy + id.xy);
    var value = textureLoad(resident, pixel, 0);
    let layer = u32(round(value.z * 255.0)) & 0xf0u;
    value.z = f32(layer | change.w) / 255.0;
    textureStore(frame_ring, pixel, value);
}
"#;

pub(super) struct SelectorCopy(wgpu::ComputePipeline);

fn pack(block: u32, slots: &[(u32, u32, u8)]) -> Result<Vec<[u32; 4]>> {
    if slots.len() > SLOTS || block == 0 || block.checked_mul(RING as u32).is_none() {
        return Err(bad("invalid selector block dimensions"));
    }
    let mut seen = [false; SLOTS];
    let mut changes = Vec::with_capacity(slots.len());
    for &(x, z, selector) in slots {
        if x >= RING as u32 || z >= RING as u32 || !(1..=3).contains(&selector) {
            return Err(bad(format!(
                "invalid physical slot ({x}, {z}) or selector {selector}"
            )));
        }
        let index = (z * RING as u32 + x) as usize;
        if std::mem::replace(&mut seen[index], true) {
            return Err(bad(format!("duplicate selector block ({x}, {z})")));
        }
        changes.push([x * block, z * block, block, u32::from(selector)]);
    }
    Ok(changes)
}

impl SelectorCopy {
    /// Only add STORAGE_BINDING to frame t36 if this succeeds. The resident
    /// texture needs only its existing TEXTURE_BINDING usage for this step.
    pub(super) fn supported(device: &wgpu::Device, format: wgpu::TextureFormat) -> bool {
        let caps = format.guaranteed_format_features(device.features());
        let limits = device.limits();
        format == FORMAT
            && caps.allowed_usages.contains(
                wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            )
            && caps
                .flags
                .contains(wgpu::TextureFormatFeatureFlags::STORAGE_WRITE_ONLY)
            && limits.max_storage_textures_per_shader_stage >= 1
            && limits.max_storage_buffers_per_shader_stage >= 1
            && u64::from(limits.max_storage_buffer_binding_size) >= (SLOTS * 16) as u64
            && limits.max_compute_invocations_per_workgroup >= 64
            && limits.max_compute_workgroup_size_x >= 8
            && limits.max_compute_workgroup_size_y >= 8
            && limits.max_compute_workgroups_per_dimension >= SLOTS as u32
    }

    pub(super) fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: LABEL,
            source: wgpu::ShaderSource::Wgsl(COPY.into()),
        });
        Self(
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: LABEL,
                layout: None,
                module: &module,
                entry_point: Some("copy_blocks"),
                compilation_options: Default::default(),
                cache: None,
            }),
        )
    }

    pub(super) fn compatible(src: &wgpu::Texture, dst: &wgpu::Texture) -> bool {
        src != dst
            && src.size() == dst.size()
            && src.width() == src.height()
            && src.width() % RING as u32 == 0
            && src.depth_or_array_layers() == 1
            && [src, dst].iter().all(|t| {
                t.format() == FORMAT
                    && t.dimension() == wgpu::TextureDimension::D2
                    && t.sample_count() == 1
            })
            && src.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING)
            && dst.usage().contains(wgpu::TextureUsages::STORAGE_BINDING)
    }

    /// A single window's changed (physical x, physical z, selector) tuples.
    /// Validate the complete batch before encoding. Each command owns immutable
    /// parameters, even for multiple windows recorded before a single submit.
    pub(super) fn record(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        src: &wgpu::Texture,
        dst: &wgpu::Texture,
        slots: &[(u32, u32, u8)],
    ) -> Result<()> {
        if slots.is_empty() {
            return Ok(());
        }
        if !Self::compatible(src, dst) {
            return Err(bad("incompatible frame t36 selector copy"));
        }
        let block = src.width() / RING as u32;
        let groups = block.div_ceil(8);
        if groups > device.limits().max_compute_workgroups_per_dimension {
            return Err(bad("frame t36 selector dispatch exceeds device limit"));
        }
        let changes = pack(block, slots)?;
        let data = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: LABEL,
            contents: bytemuck::cast_slice(&changes),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let view = |t: &wgpu::Texture| {
            t.create_view(&wgpu::TextureViewDescriptor {
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let (input, output) = (view(src), view(dst));
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: LABEL,
            layout: &self.0.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&input),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&output),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: data.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: LABEL,
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.0);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(groups, groups, changes.len() as u32);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_program_and_physical_bounds() {
        let module = naga::front::wgsl::parse_str(COPY).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap();
        let last = RING as u32 - 1;
        assert_eq!(
            pack(128, &[(0, 0, 1), (last, last, 3)]).unwrap(),
            [[0, 0, 128, 1], [2176, 2176, 128, 3]]
        );
        assert!(pack(128, &[]).unwrap().is_empty());
        for invalid in [(0, 0, 0), (0, 0, 4), (0, 18, 1), (18, 0, 1)] {
            assert!(pack(128, &[invalid]).is_err());
        }
        assert!(pack(128, &[(1, 0, 1), (1, 0, 2)]).is_err());
        assert!(pack(0, &[(0, 0, 1)]).is_err());
        assert!(pack(u32::MAX, &[(0, 0, 1)]).is_err());
    }

    #[test]
    #[ignore = "DX12 readback, run under gpu_run"]
    fn dx12_selector_copy_interleaved_windows() {
        use crate::map_terrain::pollster_block;
        use wgpu::TextureUsages as Usage;
        // 289 distinct positions per block cover all 256 byte values and force
        // a partial workgroup on both axes. Untouched neighbours detect spill.
        const B: u32 = 17;
        const SIDE: u32 = B * RING as u32;
        const PITCH: u32 = (4 * SIDE).div_ceil(256) * 256;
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
        assert!(SelectorCopy::supported(&device, FORMAT));
        for other in [
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureFormat::Rgba32Float,
        ] {
            assert!(!SelectorCopy::supported(&device, other));
        }
        let transfer = SelectorCopy::new(&device);
        let size = wgpu::Extent3d {
            width: SIDE,
            height: SIDE,
            depth_or_array_layers: 1,
        };
        let layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(PITCH),
            rows_per_image: Some(SIDE),
        };
        let offset = |x: u32, y: u32| (y * PITCH + x * 4) as usize;
        let texture = |mips, storage: Usage, bytes: &[u8]| {
            let t = device.create_texture(&wgpu::TextureDescriptor {
                label: LABEL,
                size,
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: Usage::TEXTURE_BINDING | Usage::COPY_DST | Usage::COPY_SRC | storage,
                texture_binding_view_dimension: None,
                view_formats: &[],
            });
            queue.write_texture(t.as_image_copy(), bytes, layout, size);
            t
        };
        let len = (PITCH * SIDE) as usize;
        let window = |salt: u8| {
            let mut bytes = vec![0u8; len];
            for y in 0..SIDE {
                for x in 0..SIDE {
                    let at = offset(x, y);
                    let z = ((y % B) * B + x % B) as u8;
                    bytes[at..at + 4].copy_from_slice(&[
                        z ^ salt,
                        x as u8 ^ salt,
                        z,
                        y as u8 ^ !salt,
                    ]);
                }
            }
            (texture(2, Usage::empty(), &bytes), bytes)
        };
        let (a, a_bytes) = window(0x55);
        let (b, b_bytes) = window(0x93);
        let mut expected = vec![0xcd; len];
        let frame = texture(1, Usage::STORAGE_BINDING, &expected);
        assert!(!SelectorCopy::compatible(&a, &b));
        assert!(!SelectorCopy::compatible(&frame, &frame));
        let mut encoder = device.create_command_encoder(&Default::default());
        // A -> B -> A, all before one submit. Include one reassignment and one
        // slot restored to its unmodified source by a normal copy.
        for (src, bytes, changes) in [
            (&a, &a_bytes, &[(0, 0, 1), (8, 4, 3), (9, 9, 1)][..]),
            (&b, &b_bytes, &[(1, 0, 2), (8, 4, 2)][..]),
            (&a, &a_bytes, &[(17, 17, 3)][..]),
        ] {
            transfer
                .record(&device, &mut encoder, src, &frame, changes)
                .unwrap();
            for &(x, y, selector) in changes {
                for j in 0..B {
                    for i in 0..B {
                        let at = offset(x * B + i, y * B + j);
                        expected[at..at + 4].copy_from_slice(&bytes[at..at + 4]);
                        expected[at + 2] = (bytes[at + 2] & 0xf0) | selector;
                    }
                }
            }
        }
        let origin = wgpu::Origin3d {
            x: 9 * B,
            y: 9 * B,
            z: 0,
        };
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                origin,
                ..b.as_image_copy()
            },
            wgpu::TexelCopyTextureInfo {
                origin,
                ..frame.as_image_copy()
            },
            wgpu::Extent3d {
                width: B,
                height: B,
                depth_or_array_layers: 1,
            },
        );
        for j in 0..B {
            let start = offset(origin.x, origin.y + j);
            let end = start + (B * 4) as usize;
            expected[start..end].copy_from_slice(&b_bytes[start..end]);
        }
        let rb = device.create_buffer(&wgpu::BufferDescriptor {
            label: LABEL,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            size: len as u64,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            frame.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &rb,
                layout,
            },
            size,
        );
        let submitted = queue.submit([encoder.finish()]).expect("GPU test submission failed");
        rb.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submitted),
                timeout: Some(std::time::Duration::from_secs(60)),
            })
            .unwrap();
        if let Some(error) = pollster_block(scope.pop()) {
            panic!("t36 selector copy validation failed: {error}");
        }
        let actual = rb.slice(..).get_mapped_range().unwrap();
        for y in 0..SIDE {
            for x in 0..SIDE {
                let at = offset(x, y);
                assert_eq!(
                    &actual[at..at + 4],
                    &expected[at..at + 4],
                    "t36 texel ({x}, {y})"
                );
            }
        }
        drop(actual);
        rb.unmap();
    }
}
