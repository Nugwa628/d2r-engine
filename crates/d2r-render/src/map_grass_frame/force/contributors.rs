//! Offscreen shader probe. These two source meshes are inputs to the test,
//! not evidence of which models the game submits. Projection, pose, height
//! samples, R32F, replacement writes and pulse values are controlled fixtures.
//! There is no history pass or assumption about a frame interval here.
use super::{MODEL_PROFILE, Stage, compiler, map_environment, require, stage, verify_pair};
use crate::{map_hair, map_terrain::pollster_block};
use d2r_assets::{gr2::Reader, model::read_model};
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

const EDGE: u32 = 256;
const BYTES: u64 = EDGE as u64 * EDGE as u64 * 4;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;

fn pipeline(device: &wgpu::Device, skin: bool) -> wgpu::RenderPipeline {
    let vs = stage(
        "vs_models_grass_force_v",
        &[
            ("COLORS", "0"),
            ("SKINNING_MODE", if skin { "4" } else { "0" }),
        ],
        Stage::Vertex,
    );
    let ps = stage("ps_models_grass_force_p", &[], Stage::Fragment);
    let pair = verify_pair(MODEL_PROFILE, &vs, &ps, (73, 99, false));
    let module = |shader: &compiler::PreparedShader| {
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("grass contributor"),
            source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(
                shader.payload().module().unwrap(),
            )),
        })
    };
    let skinned = wgpu::vertex_attr_array![0 => Snorm16x4, 1 => Unorm8x4, 2 => Uint8x4, 3 => Snorm8x4, 4 => Snorm8x4, 5 => Float16x2];
    let rigid =
        wgpu::vertex_attr_array![0 => Snorm16x4, 1 => Snorm8x4, 2 => Snorm8x4, 3 => Float16x2];
    let attributes: &[wgpu::VertexAttribute] = if skin { &skinned } else { &rigid };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("grass contributor"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module(&pair.vertex),
            entry_point: None,
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: if skin { 28 } else { 20 },
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes,
            })],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module(&pair.fragment),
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

#[derive(Clone, Copy, PartialEq, Debug)]
enum Draw {
    Empty,
    Stationary,
    Repeat,
    Move,
    Reverse,
    Raised,
    Threshold,
    SplitX,
    SplitZ,
    Saturate,
    Zero,
    PreviousPose,
    CurrentPose,
}

fn exercise(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    sampler: &wgpu::Sampler,
    path: &str,
    skin: bool,
) {
    use Draw::*;
    let model = read_model(&mut Reader::new(&require().read(path).unwrap()).unwrap()).unwrap();
    let mesh = model
        .meshes
        .iter()
        .filter(|m| m.skinned == skin && m.raw_vertices.stride() == if skin { 28 } else { 20 })
        .max_by_key(|m| m.indices.len())
        .unwrap_or_else(|| panic!("no compatible source mesh in {path}"));
    let raw = &mesh.raw_vertices;
    assert!(!mesh.indices.is_empty() && mesh.indices.len().is_multiple_of(3));
    assert_eq!(raw.field("Position").unwrap().offset, 0);
    assert_eq!(
        raw.field("Normal").unwrap().offset,
        if skin { 16 } else { 8 }
    );
    if skin {
        map_hair::check_raw28(raw, mesh).unwrap();
    }
    // Normalize only the world matrix. Both source layouts encode position
    // identically in their first eight bytes. No substitute collision mesh.
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for &index in &mesh.indices {
        let v = raw.row(index).unwrap();
        let mut p = Vec3::from_array(d2r_map::caster_bounds::raw20_position(v));
        if skin {
            p *= v[8..12].iter().map(|&w| f32::from(w)).sum::<f32>() / 255.;
        }
        lo = lo.min(p);
        hi = hi.max(p);
    }
    let scale = 24. / (hi - lo).max_element();
    assert!(scale.is_finite() && scale > 0.);
    let center = (hi + lo) * 0.5;
    let pipe = pipeline(device, skin);
    let buffer = |usage, contents: &[u8]| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            usage,
            contents,
        })
    };
    let uniform = |data: &[f32]| buffer(wgpu::BufferUsages::UNIFORM, bytemuck::cast_slice(data));
    let vertices = buffer(wgpu::BufferUsages::VERTEX, raw.bytes());
    let indices = buffer(
        wgpu::BufferUsages::INDEX,
        bytemuck::cast_slice(&mesh.indices),
    );
    // Top-down. X increases left, Z increases down. Two pixels per unit.
    let mut projection = [0f32; 25 * 4];
    projection[21 * 4] = -1. / 64.;
    projection[23 * 4 + 1] = -1. / 64.;
    projection[24 * 4 + 2] = 0.5;
    projection[24 * 4 + 3] = 1.;
    let view = uniform(&projection);
    let mut grass = [0f32; 48 * 4];
    grass[47 * 4 + 2..].fill(-90.);
    let terrain = uniform(&grass);
    let texture = |width, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width,
                height: width,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage,
            texture_binding_view_dimension: None,
            view_formats: &[],
        })
    };
    let target = texture(
        EDGE,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let dst = target.create_view(&Default::default());
    // PS height = 512 - 4096 * sample. Lower one half to -512
    // along each UV axis separately, so a transposition also fails.
    let heights = [
        [0.125f32; 4],
        [0.25, 0.125, 0.25, 0.125],
        [0.125, 0.125, 0.25, 0.25],
    ]
    .map(|data| {
        let tex = texture(
            2,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            tex.as_image_copy(),
            bytemuck::bytes_of(&data),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: Some(2),
            },
            tex.size(),
        );
        tex.create_view(&Default::default())
    });
    let mut cases = vec![
        Empty, Stationary, Repeat, Move, Reverse, Raised, Threshold, SplitX, SplitZ, Saturate, Zero,
    ];
    if skin {
        cases.extend([PreviousPose, CurrentPose]);
    }
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("contributor masks"),
        size: BYTES * cases.len() as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    for (i, &draw) in cases.iter().enumerate() {
        let position = match draw {
            Move => Vec3::new(32., -32., 16.),
            Reverse => Vec3::new(-32., -32., -16.),
            Raised | Threshold => Vec3::new(0., 32., 0.),
            _ => Vec3::new(0., -32., 0.),
        };
        let world = Mat4::from_translation(position - center * scale)
            * Mat4::from_scale(Vec3::splat(scale));
        let root = uniform(&world.to_cols_array());
        let mut constants = [0f32; 8];
        constants[3] = if draw == Threshold { 64. } else { 0. };
        constants[6] = if draw == Saturate { 4. } else { 1. };
        constants[7] = if draw == Zero { 0. } else { 0.5 };
        let force = uniform(&constants);
        let palette = skin.then(|| {
            let joints: Vec<u32> = (0..mesh.bone_names.len() as u32).collect();
            let bind = vec![Mat4::IDENTITY.to_cols_array(); joints.len()];
            let raised =
                vec![Mat4::from_translation(Vec3::Y * (64. / scale)).to_cols_array(); joints.len()];
            let bytes = map_hair::palette_bytes(
                if draw == CurrentPose { &raised } else { &bind },
                &joints,
                if draw == PreviousPose { &raised } else { &bind },
            )
            .unwrap();
            buffer(wgpu::BufferUsages::UNIFORM, &bytes)
        });
        let mut vs = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: root.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: view.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: force.as_entire_binding(),
            },
        ];
        if let Some(b) = &palette {
            vs.push(wgpu::BindGroupEntry {
                binding: 2,
                resource: b.as_entire_binding(),
            });
        }
        let g0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipe.get_bind_group_layout(0),
            entries: &vs,
        });
        let g1 = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipe.get_bind_group_layout(1),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: terrain.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 13,
                    resource: force.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 73,
                    resource: wgpu::BindingResource::TextureView(
                        &heights[match draw {
                            SplitX => 1,
                            SplitZ => 2,
                            _ => 0,
                        }],
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 99,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &dst,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        if draw != Empty {
            pass.set_pipeline(&pipe);
            pass.set_bind_group(0, &g0, &[]);
            pass.set_bind_group(1, &g1, &[]);
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.indices.len() as u32, 0, 0..1);
        }
        drop(pass);
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: BYTES * i as u64,
                    bytes_per_row: Some(EDGE * 4),
                    rows_per_image: Some(EDGE),
                },
            },
            target.size(),
        );
    }
    let submission = queue.submit([encoder.finish()]).expect("GPU test submission failed");
    read.slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(std::time::Duration::from_secs(60)),
        })
        .unwrap();
    let mapped = read.slice(..).get_mapped_range().unwrap();
    let masks: &[f32] = bytemuck::cast_slice(&mapped[..]);
    let at = |i: usize, x: i32, y: i32| {
        let n = EDGE as i32;
        if (0..n).contains(&x) && (0..n).contains(&y) {
            masks[i * n as usize * n as usize + (y * n + x) as usize]
        } else {
            0.
        }
    };
    let base = |x, y| at(1, x, y);
    let mut coverage = 0usize;
    for (i, &draw) in cases.iter().enumerate() {
        let (dx, dy) = match draw {
            Move => (-64, 32),
            Reverse => (64, -32),
            _ => (0, 0),
        };
        let mut active = 0;
        let mut edge_delta = 0usize;
        for y in 0..EDGE as i32 {
            for x in 0..EDGE as i32 {
                let v = at(i, x, y);
                let b = base(x - dx, y - dy);
                let expected = match draw {
                    Empty | Raised | Zero | CurrentPose => 0.,
                    SplitX if x >= 128 => 0.,
                    SplitZ if y >= 128 => 0.,
                    Saturate => 2. * b,
                    _ => b,
                };
                assert!(
                    v == 0. || v == if draw == Saturate { 1. } else { 0.5 },
                    "{draw:?} ({x},{y}) value {v}"
                );
                if v != expected && dx != 0 {
                    // Independent root transforms can straddle fixed point
                    // subpixel ties. Allow only isolated contour differences.
                    assert!((-1..=1).any(|a| (-1..=1).any(|b| base(x - dx + a, y - dy + b) == v)));
                    edge_delta += 1;
                } else {
                    assert_eq!(v, expected, "{path} {draw:?} ({x},{y})");
                }
                active += usize::from(v != 0.);
            }
        }
        if draw == Stationary {
            coverage = active;
            assert!(coverage > 16);
        }
        if matches!(draw, SplitX | SplitZ) {
            assert!(active > 0 && active < coverage);
        }
        assert!(
            edge_delta <= 1 + coverage / 100,
            "{draw:?} shifted mask differs at {edge_delta} pixels"
        );
        println!(
            "GRASS_FORCE_CONTRIBUTOR path={path} mesh={} draw={draw:?} pixels={active} edge_delta={edge_delta}",
            mesh.name
        );
    }
    drop(mapped);
    read.unmap();
}

#[test]
#[ignore = "DX12 under gpu_run, installed game files and shader translator"]
fn dx12_installed_grass_force_contributor_masks() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::DX12;
    // The model vertex programs require no-contraction outputs.
    desc.backend_options.dx12 = crate::precise_stage::dx12::compiler_options();
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster_block(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .unwrap();
    assert_eq!(adapter.get_info().backend, wgpu::Backend::Dx12);
    let (device, queue) = pollster_block(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::FLOAT32_FILTERABLE,
        ..Default::default()
    }))
    .unwrap();
    let table = map_environment::original_sampler_table(std::path::Path::new(".")).unwrap();
    let point = map_environment::wgpu_sampler(&table[3]).unwrap();
    assert_eq!(point.address_mode_u, wgpu::AddressMode::ClampToEdge);
    assert_eq!(point.address_mode_v, wgpu::AddressMode::ClampToEdge);
    assert_eq!(point.min_filter, wgpu::FilterMode::Nearest);
    assert_eq!(point.mag_filter, wgpu::FilterMode::Nearest);
    let sampler = device.create_sampler(&point);
    for (path, skin) in [
        (
            "data/hd/env/model/act1/outdoors/act1_outdoors_stones/boulder04_lod0.model",
            false,
        ),
        ("data/hd/character/player/sorceress/head_lod0.model", true),
    ] {
        exercise(&device, &queue, &sampler, path, skin);
    }
}
