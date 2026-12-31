//! Exercise only the installed fullscreen history update. The two slices, R32F
//! storage, motion and time inputs below are diagnostic fixtures. They do not
//! establish the game's target format, frame constants or when it resets.

use super::{Stage, map_environment, stage, verify_pair};
use crate::{actor_resolve, map_terrain::pollster_block};
use wgpu::util::DeviceExt;

const W: usize = 64; // One 256-byte row. Both axes have exact binary texel centers.
const H: usize = 8;
const PIXELS: usize = W * H;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;

#[derive(Clone, Copy, Debug)]
struct Update {
    // Offset of the *sample* in half texels. Positive X moves an imprint left.
    offset: [i32; 2],
    curve: [f32; 3],
    elapsed: f32,
}

impl Update {
    fn constants(self) -> [f32; 16] {
        let mut cb4 = [0.; 16];
        cb4[..3].copy_from_slice(&self.curve);
        cb4[7] = self.elapsed;
        cb4[12] = self.offset[0] as f32 / (2 * W) as f32;
        cb4[13] = self.offset[1] as f32 / (2 * H) as f32;
        cb4
    }

    /// Independent CPU reference for PS t10/s4 at LOD 0. Integer half-texel
    /// offsets make four equally weighted taps sufficient even at the border.
    fn apply(self, src: &[f32]) -> Vec<f32> {
        let [speed, base, scale] = self.curve;
        let tap = |x: i32, y: i32| {
            if (0..W as i32).contains(&x) && (0..H as i32).contains(&y) {
                src[y as usize * W + x as usize]
            } else {
                0.
            }
        };
        (0..PIXELS)
            .map(|i| {
                let x = 2 * (i % W) as i32 + self.offset[0];
                let y = 2 * (i / W) as i32 + self.offset[1];
                let [l, r] = [x, x + 1].map(|v| v.div_euclid(2));
                let [t, b] = [y, y + 1].map(|v| v.div_euclid(2));
                let p = (tap(l, t) + tap(r, t) + tap(l, b) + tap(r, b)) * 0.25;
                let decay = speed * self.elapsed * base.powf((p - scale) / scale);
                (p - decay).clamp(0., 1.)
            })
            .collect()
    }
}

fn shift(x: i32, y: i32) -> Update {
    Update {
        offset: [x, y],
        curve: [0.5, 4., 1.],
        elapsed: 0.,
    }
}

fn imprint() -> Vec<f32> {
    let mut field = vec![0.; PIXELS];
    field[0] = 1.;
    field[PIXELS - 1] = 0.25;
    field[2 * W + 9] = 0.5;
    field[4 * W + 14] = 1.;
    field[5 * W + 6] = 0.0625;
    field
}

#[test]
fn history_fixture_distinguishes_motion_border_and_recovery() {
    let src = imprint();
    assert_eq!(shift(0, 0).apply(&src), src);
    assert_eq!(shift(2, -2).apply(&src)[3 * W + 8], 0.5);
    assert_eq!(shift(-1, -1).apply(&src)[0], 0.25);
    assert_eq!(shift(-2, -2).apply(&src)[0], 0.);
    let recover = Update {
        elapsed: 0.5,
        ..shift(0, 0)
    }
    .apply(&src);
    assert_eq!(recover[0], 0.75);
    assert_eq!(recover[2 * W + 9], 0.375);
    assert_eq!(recover[5 * W + 6], 0.);
}

fn pipeline(device: &wgpu::Device) -> wgpu::RenderPipeline {
    let vs = stage("vs_fullscreen_v", &[], Stage::Vertex);
    let ps = stage("ps_grass_force_update_p", &[], Stage::Fragment);
    let pair = verify_pair("grass-force-history", &vs, &ps, (42, 100, false));
    let module = |shader: &super::compiler::PreparedShader| {
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("grass force history"),
            source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(
                shader.payload().module().unwrap(),
            )),
        })
    };
    let vertex = module(&pair.vertex);
    let fragment = module(&pair.fragment);
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("grass force history"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &vertex,
            entry_point: None,
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 20,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 3 => Float32x2],
            })],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &fragment,
            entry_point: None,
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::RED,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn attachment(
    view: &wgpu::TextureView,
    clear: wgpu::Color,
) -> Option<wgpu::RenderPassColorAttachment<'_>> {
    Some(wgpu::RenderPassColorAttachment {
        view,
        resolve_target: None,
        depth_slice: None,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Clear(clear),
            store: wgpu::StoreOp::Store,
        },
    })
}

#[test]
#[ignore = "DX12 under gpu_run, installed game files and shader translator"]
fn dx12_installed_grass_force_history_update() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::DX12;
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster_block(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .unwrap();
    assert_eq!(adapter.get_info().backend, wgpu::Backend::Dx12);
    let (device, queue) = pollster_block(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::FLOAT32_FILTERABLE
            | wgpu::Features::ADDRESS_MODE_CLAMP_TO_BORDER,
        ..Default::default()
    }))
    .unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let pipeline = pipeline(&device);
    if let Some(error) = pollster_block(scope.pop()) {
        panic!("grass history pipeline: {error}");
    }
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let table = map_environment::original_sampler_table(std::path::Path::new(".")).unwrap();
    let desc = map_environment::wgpu_sampler(&table[4]).unwrap();
    assert_eq!(desc.address_mode_u, wgpu::AddressMode::ClampToBorder);
    assert_eq!(desc.address_mode_v, wgpu::AddressMode::ClampToBorder);
    assert_eq!(
        desc.border_color,
        Some(wgpu::SamplerBorderColor::TransparentBlack)
    );
    assert_eq!(desc.min_filter, wgpu::FilterMode::Linear);
    assert_eq!(desc.mag_filter, wgpu::FilterMode::Linear);
    let s4 = device.create_sampler(&desc);
    let buffer = |usage, contents: &[u8]| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents,
            usage,
        })
    };
    let vertices = buffer(wgpu::BufferUsages::VERTEX, &actor_resolve::quad_bytes());
    let cb3 = buffer(wgpu::BufferUsages::UNIFORM, &actor_resolve::constants());
    let g0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 3,
            resource: cb3.as_entire_binding(),
        }],
    });
    let size = wgpu::Extent3d {
        width: W as u32,
        height: H as u32,
        depth_or_array_layers: 2,
    };
    let pitch = wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some((4 * W) as u32),
        rows_per_image: Some(H as u32),
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("two diagnostic history slices"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        texture_binding_view_dimension: None,
        view_formats: &[],
    });
    let views = [0, 1].map(|base_array_layer| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer,
            array_layer_count: Some(1),
            ..Default::default()
        })
    });
    let mut field = [imprint(), vec![0.875; PIXELS]];
    queue.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(&field.concat()),
        pitch,
        size,
    );

    let slow = Update {
        elapsed: 0.125,
        ..shift(0, 0)
    };
    let steps = [
        Some(shift(0, 0)),
        // The top-left texel must sample one quarter of its own value. Edge
        // clamp would keep its full value and repeat would mix in bottom right.
        Some(shift(-1, -1)),
        Some(shift(2, -2)),
        Some(shift(-2, 2)),
        Some(shift(-1, 1)),
        Some(slow),
        Some(Update {
            offset: [1, -1],
            curve: [0.25, 2., 0.5],
            elapsed: 0.25,
        }),
        None, // Explicitly clear two nonempty slices. No assumption about a game reset threshold.
        Some(slow),
        Some(Update {
            offset: [2, -1],
            ..slow
        }),
    ];
    let bytes = (2 * PIXELS * 4) as u64;
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: bytes * steps.len() as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    let mut expected = Vec::new();
    let mut src = 0;
    for (i, step) in steps.into_iter().enumerate() {
        if let Some(update) = step {
            let dst = 1 - src;
            // Each draw gets its own immutable constants, even within a single submission.
            let cb4 = buffer(
                wgpu::BufferUsages::UNIFORM,
                bytemuck::bytes_of(&update.constants()),
            );
            let g1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(1),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: cb4.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 42,
                        resource: wgpu::BindingResource::TextureView(&views[src]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 100,
                        resource: wgpu::BindingResource::Sampler(&s4),
                    },
                ],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[attachment(&views[dst], wgpu::Color::WHITE)],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &g0, &[]);
            pass.set_bind_group(1, &g1, &[]);
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.draw(0..6, 0..1);
            drop(pass);
            field[dst] = update.apply(&field[src]);
            src = dst;
        } else {
            for (layer, view) in field.iter_mut().zip(&views) {
                assert!(layer.iter().any(|&v| v > 0.));
                drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[attachment(view, wgpu::Color::BLACK)],
                    ..Default::default()
                }));
                layer.fill(0.);
            }
        }
        // Capture both the updated slice and the untouched previous slice after every pass.
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: bytes * i as u64,
                    ..pitch
                },
            },
            size,
        );
        expected.push(field.clone());
    }
    let submission = queue.submit([encoder.finish()]).expect("GPU test submission failed");
    if let Some(error) = pollster_block(scope.pop()) {
        panic!("grass history passes: {error}");
    }
    read.slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(std::time::Duration::from_secs(60)),
        })
        .unwrap();
    let mapped = read.slice(..).get_mapped_range().unwrap();
    for (i, layers) in expected.iter().enumerate() {
        let mut max_error = 0f32;
        for (z, field) in layers.iter().enumerate() {
            for (j, &wanted) in field.iter().enumerate() {
                let at = ((2 * i + z) * PIXELS + j) * 4;
                let actual = f32::from_le_bytes(mapped[at..at + 4].try_into().unwrap());
                // Dyadic motion and neutral values are exact. Allow rounding only for log/exp recovery.
                let tolerance = if wanted == 0. || steps[i].is_some_and(|s| s.elapsed == 0.) {
                    0.
                } else {
                    2e-6
                };
                let delta = (actual - wanted).abs();
                assert!(
                    delta <= tolerance,
                    "step {i} {:?} slice {z} ({},{}) actual={actual} expected={wanted}",
                    steps[i],
                    j % W,
                    j / W
                );
                max_error = max_error.max(delta);
            }
        }
        println!(
            "GRASS_FORCE_HISTORY step={i} {:?} checked={} max_error={max_error}",
            steps[i],
            2 * PIXELS
        );
    }
    drop(mapped);
    read.unmap();
}
