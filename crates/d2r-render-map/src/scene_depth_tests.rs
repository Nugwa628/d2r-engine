//! Depth-stencil parity tests for scene depth, floor-model stencil marks, and drawn private depths.
use super::*;
use crate::map_grunge_mask as mask;
use crate::map_terrain::{HOST_DEPTH, pollster_block, terrain_colour_depth_state_for, terrain_prepass_depth_state};
use crate::scene_marks::{
    self as marks, FloorRule, SCENE_STENCIL, depth_read_view, scene_depth_format,
    scene_depth_format_for, stencil_clear,
};

#[test]
fn scene_depth_format_depends_only_on_device_feature() {
    let others = wgpu::Features::all() - SCENE_STENCIL;
    assert_eq!(scene_depth_format_for(others), wgpu::TextureFormat::Depth32Float);
    assert_eq!(
        scene_depth_format_for(SCENE_STENCIL),
        wgpu::TextureFormat::Depth32FloatStencil8
    );
    for format in [others, SCENE_STENCIL].map(scene_depth_format_for) {
        assert_eq!(
            format.aspect_specific_format(wgpu::TextureAspect::DepthOnly),
            Some(wgpu::TextureFormat::Depth32Float)
        );
    }
}

#[test]
fn ground_neither_marks_nor_tests_stencil() {
    for state in [
        terrain_prepass_depth_state(),
        terrain_colour_depth_state_for(true),
        terrain_colour_depth_state_for(false),
    ] {
        assert!(
            !state.stencil.is_enabled() && state.stencil.is_read_only(None),
            "{state:?}"
        );
    }
}

const SIZE: [u32; 2] = [256, 128];
const WGSL: &str = r#"
struct V { @builtin(position) p: vec4<f32>, @location(0) @interpolate(flat) c: vec4<f32> }
fn rnd(n: u32) -> f32 {
    var x = n * 747796405u + 2891336453u;
    x = ((x >> ((x >> 28u) + 4u)) ^ x) * 277803737u;
    return f32(((x >> 22u) ^ x) & 0xffffffu) / 16777216.0;
}
@vertex fn vs(@builtin(vertex_index) i: u32) -> V {
    var v: V;
    let w = 1.0 + 40.0 * rnd(i * 5u + 2u);
    v.p = vec4<f32>((rnd(i * 5u) * 3.0 - 1.5) * w, (rnd(i * 5u + 1u) * 3.0 - 1.5) * w, 0.7, w);
    let t = i / 3u;
    v.c = vec4<f32>(rnd(t + 7000u), rnd(t + 8000u), rnd(t + 9000u), 1.0);
    return v;
}
@fragment fn colour(v: V) -> @location(0) vec4<f32> { return v.c; }

@vertex fn full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0, 0.0, 1.0);
}
@group(0) @binding(0) var depth: texture_depth_2d;
@fragment fn read(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(textureLoad(depth, vec2<i32>(p.xy), 0), 0.0, 0.0, 1.0);
}
@fragment fn weigh(v: V) -> Weighted { return Weighted(v.c, v.c); }
struct Weighted { @location(0) sum: vec4<f32>, @location(1) reveal: vec4<f32> }
"#;

type Card = (wgpu::Device, wgpu::Queue);
fn card(plane: bool) -> Card {
    let backends = if cfg!(windows) {
        wgpu::Backends::DX12
    } else {
        wgpu::Backends::VULKAN
    };
    let mut descriptor = wgpu::InstanceDescriptor {
        backends,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    descriptor.flags = wgpu::InstanceFlags::empty();
    if let Some(folder) = std::env::var_os("D2R_DXC_DIR") {
        let dxc_path = std::path::Path::new(&folder)
            .join("dxcompiler.dll")
            .to_str()
            .unwrap()
            .to_owned();
        descriptor.backend_options.dx12.shader_compiler =
            wgpu::Dx12Compiler::DynamicDxc { dxc_path };
    }
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster_block(instance.request_adapter(&Default::default()))
        .expect("a graphics card");
    let required_features = if plane {
        SCENE_STENCIL
    } else {
        wgpu::Features::empty()
    };
    pollster_block(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features,
        ..Default::default()
    }))
    .expect("a device")
}

fn frame((device, queue): &Card) -> (Vec<(&'static str, Vec<u8>)>, Option<Vec<u8>>) {
    use wgpu::{CompareFunction as C, LoadOp, StoreOp, TextureFormat as F, TextureUsages as U};
    device.on_uncaptured_error(std::sync::Arc::new(|e| panic!("{e}")));
    device.set_device_lost_callback(|reason, why| {
        if reason != wgpu::DeviceLostReason::Destroyed {
            println!("device lost: {why}");
        }
    });
    let format = scene_depth_format(device);
    let size = wgpu::Extent3d {
        width: SIZE[0],
        height: SIZE[1],
        depth_or_array_layers: 1,
    };
    let target = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            texture_binding_view_dimension: None,
            view_formats: &[],
        })
    };
    let drawn = |format| target(format, U::RENDER_ATTACHMENT | U::COPY_SRC | U::TEXTURE_BINDING);
    let view = |t: &wgpu::Texture| t.create_view(&Default::default());
    let (depth, colour, read, sum, reveal) = (
        drawn(format),
        drawn(F::Rgba8Unorm),
        drawn(F::R32Float),
        drawn(F::Rgba16Float),
        drawn(F::Rgba16Float),
    );
    let private = PrivateDepth::new(device, size, "private");
    let (depth_v, colour_v, read_v, sum_v, reveal_v) = (
        view(&depth),
        view(&colour),
        view(&read),
        view(&sum),
        view(&reveal),
    );

    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(WGSL.into()),
    });
    let pipeline =
        |vs: &str, fs: Option<&str>, targets: &[F], depth_stencil: Option<wgpu::DepthStencilState>| {
            let targets: Vec<_> = targets.iter().map(|f| Some((*f).into())).collect();
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil,
                multisample: Default::default(),
                fragment: fs.map(|fs| wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
    let state = |write, compare| wgpu::DepthStencilState {
        format,
        depth_write_enabled: Some(write),
        depth_compare: Some(compare),
        stencil: Default::default(),
        bias: Default::default(),
    };
    let prepass = pipeline("vs", None, &[], Some(state(true, HOST_DEPTH.compare())));
    let equal = pipeline("vs", Some("colour"), &[F::Rgba8Unorm], Some(state(false, C::Equal)));
    let unit = pipeline(
        "vs",
        Some("colour"),
        &[F::Rgba8Unorm],
        Some(state(true, C::GreaterEqual)),
    );
    let layer = pipeline(
        "vs",
        Some("colour"),
        &[F::Rgba8Unorm],
        Some(wgpu::DepthStencilState {
            format: PRIVATE_DEPTH,
            ..state(true, C::GreaterEqual)
        }),
    );
    let reader = pipeline(
        "full",
        Some("read"),
        &[F::R32Float],
        Some(state(false, C::Always)),
    );
    let weigh = pipeline(
        "vs",
        Some("weigh"),
        &[F::Rgba16Float; 2],
        Some(state(false, C::Greater)),
    );
    let depth_read = depth_read_view(&depth_v);
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &reader.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&depth_read),
        }],
    });
    let bundle = |pipeline: &wgpu::RenderPipeline, vertices| {
        let mut e = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
            label: None,
            color_formats: &[Some(F::Rgba8Unorm)],
            depth_stencil: Some(wgpu::RenderBundleDepthStencil {
                format,
                depth_read_only: false,
                stencil_read_only: true,
            }),
            sample_count: 1,
            multiview: None,
        });
        e.set_pipeline(pipeline);
        e.draw(vertices, 0..1);
        e.finish(&Default::default())
    };
    let (props, floor, units) = (
        bundle(&unit, 300..360),
        bundle(&unit, 600..640),
        bundle(&unit, 900..960),
    );

    let mut e = device.create_command_encoder(&Default::default());
    let kept = |view| wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations {
            load: LoadOp::Load,
            store: StoreOp::Store,
        }),
        stencil_ops: None,
    };
    let onto = |view, load| {
        Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: StoreOp::Store,
            },
        })
    };
    macro_rules! pass {
        ($colours:expr, $depth:expr) => {
            e.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: $colours,
                depth_stencil_attachment: Some($depth),
                ..Default::default()
            })
        };
    }
    {
        let cleared = wgpu::RenderPassDepthStencilAttachment {
            view: &depth_v,
            depth_ops: Some(wgpu::Operations {
                load: LoadOp::Clear(HOST_DEPTH.clear()),
                store: StoreOp::Store,
            }),
            stencil_ops: stencil_clear(&depth_v),
        };
        let mut p = pass!(&[], cleared);
        p.set_pipeline(&prepass);
        p.draw(0..120, 0..1);
    }
    pass!(&[onto(&colour_v, LoadOp::Clear(wgpu::Color::BLACK))], kept(&depth_v))
        .execute_bundles([&props]);
    let units_v =
        mask::floor_depth::split_units(device, &mut e, &depth_v).expect("the units' own depth");
    pass!(&[onto(&colour_v, LoadOp::Load)], kept(&depth_v)).execute_bundles([&floor]);
    assert!(mask::capture_before(device, &mut e, &units_v));
    pass!(&[onto(&colour_v, LoadOp::Load)], kept(&units_v)).execute_bundles([&units]);
    assert!(mask::build_mask(&mut e));
    mask::floor_depth::merge_units(&mut e, &depth_v);
    {
        let mut p = pass!(&[onto(&colour_v, LoadOp::Load)], kept(&depth_v));
        p.set_pipeline(&equal);
        p.draw(0..120, 0..1);
    }
    let read_only = || wgpu::RenderPassDepthStencilAttachment {
        view: &depth_v,
        depth_ops: None,
        stencil_ops: None,
    };
    {
        let mut p = pass!(&[onto(&read_v, LoadOp::Clear(wgpu::Color::BLACK))], read_only());
        p.set_pipeline(&reader);
        p.set_bind_group(0, &group, &[]);
        p.draw(0..3, 0..1);
    }
    {
        let mut p = pass!(
            &[
                onto(&sum_v, LoadOp::Clear(wgpu::Color::TRANSPARENT)),
                onto(&reveal_v, LoadOp::Clear(wgpu::Color::WHITE)),
            ],
            read_only()
        );
        p.set_pipeline(&weigh);
        p.draw(1200..1260, 0..1);
        assert!(mask::record_erase(device, &mut p, [F::Rgba16Float; 2], format));
    }
    for _ in 0..2 {
        private.fill(&mut e, &depth, "fill");
        let thrown = wgpu::RenderPassDepthStencilAttachment {
            view: &private.view,
            depth_ops: Some(wgpu::Operations {
                load: LoadOp::Load,
                store: StoreOp::Discard,
            }),
            stencil_ops: None,
        };
        let mut p = pass!(&[onto(&colour_v, LoadOp::Load)], thrown);
        p.set_pipeline(&layer);
        p.draw(1500..1530, 0..1);
    }

    let mut copy = |texture: &wgpu::Texture, aspect, texel: u32| {
        let row = (SIZE[0] * texel).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * SIZE[1]),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        e.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                aspect,
                ..texture.as_image_copy()
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            size,
        );
        buffer
    };
    use wgpu::TextureAspect as A;
    let planes = [
        ("depth", copy(&depth, A::DepthOnly, 4)),
        ("units depth", copy(units_v.texture(), A::DepthOnly, 4)),
        ("depth read by shader", copy(&read, A::All, 4)),
        ("colour", copy(&colour, A::All, 4)),
        ("weighted sum", copy(&sum, A::All, 8)),
        ("reveal", copy(&reveal, A::All, 8)),
    ];
    let stencil = format
        .has_stencil_aspect()
        .then(|| copy(&depth, A::StencilOnly, 1));
    queue.submit([e.finish()]);
    let bytes = |b: wgpu::Buffer| {
        b.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        b.slice(..).get_mapped_range().unwrap().to_vec()
    };
    let out = (planes.map(|(name, b)| (name, bytes(b))).into(), stencil.map(bytes));
    mask::release();
    out
}

#[test]
#[ignore = "needs a graphics card with the stencil format: D3D12 on Windows (with D2R_DXC_DIR), else Vulkan"]
fn stencil_plane_changes_no_depth_bit() {
    let (without, none) = frame(&card(false));
    let (with, stencil) = frame(&card(true));
    assert!(none.is_none());
    for ((name, a), (_, b)) in without.iter().zip(&with) {
        let values = a
            .chunks_exact(4)
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        println!(
            "{name}: {values} different values, {}",
            if a == b { "the same" } else { "CHANGED" }
        );
        assert!(values > 8, "{name} shows nothing");
        assert!(a == b, "{name} changed");
    }
    let bytes = |i: usize| &with[i].1;
    assert!(bytes(0) == bytes(2), "shader reads the depth that is there");
    assert!(bytes(0) != bytes(1), "floor models are only in scene depth");
    assert!(
        stencil.expect("stencil plane").iter().all(|s| *s == 0),
        "stencil plane is clear and unwritten"
    );
}

fn floor_models((device, queue): &Card, rule: FloorRule, tiles: bool) -> ([Vec<u8>; 3], Option<Vec<u8>>) {
    use wgpu::{CompareFunction as C, LoadOp, StoreOp, TextureFormat as F, TextureUsages as U};
    device.on_uncaptured_error(std::sync::Arc::new(|e| panic!("{e}")));
    let format = scene_depth_format(device);
    let size = wgpu::Extent3d {
        width: SIZE[0],
        height: SIZE[1],
        depth_or_array_layers: 1,
    };
    let target = |format| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: U::RENDER_ATTACHMENT | U::COPY_SRC | U::TEXTURE_BINDING,
            texture_binding_view_dimension: None,
            view_formats: &[],
        })
    };
    let (depth, colour, sum, reveal) = (
        target(format),
        target(F::Rgba8Unorm),
        target(F::Rgba16Float),
        target(F::Rgba16Float),
    );
    let view = |t: &wgpu::Texture| t.create_view(&Default::default());
    let (depth_v, colour_v, sum_v, reveal_v) = (
        view(&depth),
        view(&colour),
        view(&sum),
        view(&reveal),
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl([WGSL, TILES].concat().into()),
    });
    let pipeline = |vs: &str, fs: Option<&str>, targets: &[F], write, compare, stencil| {
        let targets: Vec<_> = targets.iter().map(|f| Some((*f).into())).collect();
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some(vs),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format,
                depth_write_enabled: Some(write),
                depth_compare: Some(compare),
                stencil,
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: fs.map(|fs| wgpu::FragmentState {
                module: &module,
                entry_point: Some(fs),
                compilation_options: Default::default(),
                targets: &targets,
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let [ground, wall, floor, unit, cut_floor] = if tiles {
        ["t_ground", "t_wall", "t_floor", "t_unit", "t_cut_floor"].map(|vs| (vs, 0..768))
    } else {
        [0..120, 300..360, 600..660, 900..960, 1200..1230].map(|vertices| ("vs", vertices))
    };
    let off_units = || marks::keeps_off_units(format);
    let depth_of = |layer: &(&str, _)| pipeline(layer.0, None, &[], true, C::GreaterEqual, Default::default());
    let colour_of = |layer: &(&str, _), stencil| pipeline(layer.0, Some("colour"), &[F::Rgba8Unorm], false, C::Equal, stencil);
    let (ground_d, wall_d, floor_d) = (depth_of(&ground), depth_of(&wall), depth_of(&floor));
    let (ground_c, wall_c, floor_c, cut_c) = (
        colour_of(&ground, Default::default()),
        colour_of(&wall, off_units()),
        colour_of(&floor, off_units()),
        colour_of(&cut_floor, off_units()),
    );
    let cut_d = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some(cut_floor.0),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format,
            depth_write_enabled: Some(true),
            depth_compare: Some(C::GreaterEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("colour"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: F::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::empty(),
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    let unit_c = pipeline(
        unit.0,
        Some("holed"),
        &[F::Rgba8Unorm],
        true,
        C::GreaterEqual,
        marks::marks_units(format),
    );
    let decal = pipeline(
        "vs",
        Some("weigh"),
        &[F::Rgba16Float; 2],
        false,
        C::Greater,
        Default::default(),
    );
    let bundle = |pipeline: &wgpu::RenderPipeline, vertices: std::ops::Range<u32>| {
        let mut e = device.create_render_bundle_encoder(&wgpu::RenderBundleEncoderDescriptor {
            label: None,
            color_formats: &[Some(F::Rgba8Unorm)],
            depth_stencil: Some(wgpu::RenderBundleDepthStencil {
                format,
                depth_read_only: false,
                stencil_read_only: true,
            }),
            sample_count: 1,
            multiview: None,
        });
        e.set_pipeline(pipeline);
        e.draw(vertices, 0..1);
        e.finish(&Default::default())
    };
    let props = [
        bundle(&wall_c, wall.1.clone()),
        bundle(&floor_c, floor.1.clone()),
        bundle(&cut_d, cut_floor.1.clone()),
        bundle(&cut_c, cut_floor.1.clone()),
    ];

    let mut e = device.create_command_encoder(&Default::default());
    let onto = |view, load| {
        Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: StoreOp::Store,
            },
        })
    };
    let kept = Some(wgpu::Operations {
        load: LoadOp::Load,
        store: StoreOp::Store,
    });
    macro_rules! pass {
        ($colours:expr, $view:expr, $depth:expr, $stencil:expr) => {
            e.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: $colours,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: $view,
                    depth_ops: $depth,
                    stencil_ops: $stencil,
                }),
                ..Default::default()
            })
        };
    }
    drop(e.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[onto(&colour_v, LoadOp::Clear(wgpu::Color::BLACK))],
        ..Default::default()
    }));
    {
        let mut p = pass!(
            &[],
            &depth_v,
            Some(wgpu::Operations {
                load: LoadOp::Clear(HOST_DEPTH.clear()),
                store: StoreOp::Store,
            }),
            stencil_clear(&depth_v)
        );
        for (pipeline, layer) in [(&ground_d, &ground), (&wall_d, &wall)] {
            p.set_pipeline(pipeline);
            p.draw(layer.1.clone(), 0..1);
        }
    }
    macro_rules! floor_depth {
        () => {{
            let mut p = pass!(&[], &depth_v, kept, None);
            p.set_pipeline(&floor_d);
            p.draw(floor.1.clone(), 0..1);
        }};
    }
    let own = (rule == FloorRule::Copy).then(|| {
        let own =
            mask::floor_depth::split_units(device, &mut e, &depth_v).expect("the units' own depth");
        floor_depth!();
        own
    });
    let units_v = own.as_ref().unwrap_or(&depth_v);
    for props_now in [rule == FloorRule::Copy, rule == FloorRule::Marks] {
        if props_now {
            let mut p = pass!(
                &[onto(&colour_v, LoadOp::Load)],
                &depth_v,
                kept,
                marks::stencil_keep(&depth_v)
            );
            marks::expect_no_marks(&mut p, &unit_c);
            p.execute_bundles(&props);
            continue;
        }
        assert!(mask::capture_before(device, &mut e, units_v));
        {
            let mut p = pass!(
                &[onto(&colour_v, LoadOp::Load)],
                units_v,
                kept,
                marks::stencil_keep(units_v)
            );
            if rule == FloorRule::Marks {
                marks::mark_units(&mut p);
            }
            p.set_pipeline(&unit_c);
            p.draw(unit.1.clone(), 0..1);
        }
        assert!(mask::build_mask(&mut e));
        if rule == FloorRule::Copy {
            mask::floor_depth::merge_units(&mut e, &depth_v);
        } else {
            floor_depth!();
        }
    }
    {
        let mut p = pass!(&[onto(&colour_v, LoadOp::Load)], &depth_v, kept, None);
        p.set_pipeline(&ground_c);
        p.draw(ground.1.clone(), 0..1);
    }
    {
        let mut p = pass!(
            &[
                onto(&sum_v, LoadOp::Clear(wgpu::Color::TRANSPARENT)),
                onto(&reveal_v, LoadOp::Clear(wgpu::Color::WHITE)),
            ],
            &depth_v,
            None,
            None
        );
        p.set_pipeline(&decal);
        p.draw(1500..1560, 0..1);
        assert!(mask::record_erase(device, &mut p, [F::Rgba16Float; 2], format));
    }
    let mut copy = |texture: &wgpu::Texture, aspect, texel: u32| {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(SIZE[0] * SIZE[1] * texel),
            usage: U_COPY_READ,
            mapped_at_creation: false,
        });
        e.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                aspect,
                ..texture.as_image_copy()
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(SIZE[0] * texel),
                    rows_per_image: None,
                },
            },
            size,
        );
        buffer
    };
    use wgpu::TextureAspect as A;
    let planes = [
        copy(&colour, A::All, 4),
        copy(&depth, A::DepthOnly, 4),
        copy(&sum, A::All, 8),
    ];
    let stencil = format
        .has_stencil_aspect()
        .then(|| copy(&depth, A::StencilOnly, 1));
    queue.submit([e.finish()]);
    let bytes = |b: wgpu::Buffer| {
        b.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        b.slice(..).get_mapped_range().unwrap().to_vec()
    };
    let out = (planes.map(bytes), stencil.map(bytes));
    mask::release();
    out
}

const U_COPY_READ: wgpu::BufferUsages =
    wgpu::BufferUsages::COPY_DST.union(wgpu::BufferUsages::MAP_READ);

const TILES: &str = r#"
fn tile(i: u32, near: u32, c: vec3<f32>) -> V {
    let n = i / 6u;
    let k = i % 6u;
    let corner = vec2<f32>(f32(k == 1u || k == 2u || k == 4u), f32(k == 2u || k == 4u || k == 5u));
    let at = (vec2<f32>(f32(n % 16u), f32(n / 16u)) + corner) / vec2<f32>(8.0, 4.0) - 1.0;
    var v: V;
    v.p = vec4<f32>(at.x, -at.y, f32(near) * 0.25, 1.0);
    if near == 0u { v.p = vec4<f32>(3.0, 3.0, 0.5, 1.0); }
    v.c = vec4<f32>(c, 1.0);
    return v;
}
@vertex fn t_ground(@builtin(vertex_index) i: u32) -> V { return tile(i, 1u, vec3<f32>(0.0, 0.0, 1.0)); }
@vertex fn t_wall(@builtin(vertex_index) i: u32) -> V { return tile(i, i / 6u % 4u, vec3<f32>(1.0, 0.0, 0.0)); }
@vertex fn t_floor(@builtin(vertex_index) i: u32) -> V { return tile(i, i / 24u % 4u, vec3<f32>(0.0, 1.0, 0.0)); }
@vertex fn t_unit(@builtin(vertex_index) i: u32) -> V { return tile(i, i / 96u % 4u, vec3<f32>(1.0, 1.0, 0.0)); }
@vertex fn t_cut_floor(@builtin(vertex_index) i: u32) -> V { return tile(i, i / 384u * 2u, vec3<f32>(0.0, 1.0, 1.0)); }
@fragment fn holed(v: V) -> @location(0) vec4<f32> {
    if (u32(v.p.x) + u32(v.p.y)) % 3u == 0u { discard; }
    return v.c;
}
"#;

fn seen(x: u32, y: u32) -> ([u8; 4], u32) {
    let n = x / 16 + y / 16 * 16;
    let (ground, wall, floor, cut) = (1, n % 4, n / 4 % 4, n / 64 * 2);
    let unit = if (x + y) % 3 == 0 { 0 } else { n / 16 % 4 };
    let behind = wall.max(ground);
    let unit_won = unit != 0 && unit >= behind;
    let nearest = behind
        .max(floor)
        .max(cut)
        .max(if unit_won { unit } else { 0 });
    let colour = match () {
        _ if nearest == ground => [0, 0, 255, 255],
        _ if unit_won => [255, 255, 0, 255],
        _ if cut == nearest => [0, 255, 255, 255],
        _ if floor == nearest => [0, 255, 0, 255],
        _ => [255, 0, 0, 255],
    };
    (colour, nearest)
}

#[test]
fn tiles_cover_every_depth_order() {
    let mut orders = std::collections::BTreeSet::new();
    for y in 0..8 {
        for x in 0..16 {
            let n = x + y * 16;
            orders.insert([n % 4, n / 4 % 4, n / 16 % 4, n / 64]);
        }
    }
    assert_eq!(orders.len(), 128);
    let n = 1 + 3 * 4 + 2 * 16;
    assert_eq!(seen(n % 16 * 16 + 1, n / 16 * 16), ([255, 255, 0, 255], 3));
}

#[test]
#[ignore = "needs a graphics card with the stencil format: D3D12 on Windows (with D2R_DXC_DIR), else Vulkan"]
fn stencil_marks_match_depth_copy_picture() {
    let (without, with) = (card(false), card(true));
    for tiles in [true, false] {
        let (old, none) = floor_models(&without, FloorRule::Copy, tiles);
        let (copied, clear) = floor_models(&with, FloorRule::Copy, tiles);
        let (marked, stencil) = floor_models(&with, FloorRule::Marks, tiles);
        assert!(none.is_none());
        assert!(
            clear.unwrap().iter().all(|s| *s == 0),
            "without a reference nothing is marked"
        );
        for (i, name) in ["colour", "depth", "ground marks"].iter().enumerate() {
            let values = old[i]
                .chunks_exact(4)
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            let differ = |b: &[u8]| old[i].iter().zip(b).filter(|(a, b)| a != b).count();
            println!(
                "tiles {tiles}, {name}: {values} different values; bytes that differ: copy with plane {}, marks {}",
                differ(&copied[i]),
                differ(&marked[i])
            );
            assert!(values >= 3, "{name} shows nothing");
            assert!(old[i] == copied[i] && old[i] == marked[i], "{name} changed");
        }
        let stencil = stencil.unwrap();
        let units = stencil.iter().filter(|s| **s == marks::UNIT).count();
        assert!(
            units > 1000
                && units < stencil.len()
                && stencil.iter().all(|s| [0, marks::UNIT].contains(s)),
            "{units} marked"
        );
        if tiles {
            for y in 0..SIZE[1] {
                for x in 0..SIZE[0] {
                    let i = (x + y * SIZE[0]) as usize * 4;
                    let depth = f32::from_le_bytes(marked[1][i..i + 4].try_into().unwrap());
                    let (colour, near) = seen(x, y);
                    assert_eq!(
                        (&marked[0][i..i + 4], depth),
                        (&colour[..], near as f32 * 0.25),
                        "pixel {x} {y}"
                    );
                }
            }
        }
    }
}

const LAYERS: &str = r#"
@vertex fn slope(@builtin(vertex_index) i: u32) -> V {
    var v: V;
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    v.p = vec4<f32>(p * 2.0 - 1.0, 1.0 - p.x, 1.0);
    return v;
}
"#;

fn private_depths((device, queue): &Card, copy: bool) -> [(&'static str, Vec<u8>); 5] {
    use wgpu::{CompareFunction as C, LoadOp, StoreOp, TextureFormat as F, TextureUsages as U};
    device.on_uncaptured_error(std::sync::Arc::new(|e| panic!("{e}")));
    let scene = scene_depth_format(device);
    assert!(scene.has_stencil_aspect());
    let format = if copy { scene } else { PRIVATE_DEPTH };
    let size = wgpu::Extent3d {
        width: SIZE[0],
        height: SIZE[1],
        depth_or_array_layers: 1,
    };
    let target = |format| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: U::RENDER_ATTACHMENT | U::COPY_SRC | U::COPY_DST | U::TEXTURE_BINDING,
            texture_binding_view_dimension: None,
            view_formats: &[],
        })
    };
    let view = |t: &wgpu::Texture| t.create_view(&Default::default());
    let (depth, colour, private, saved, other) = (
        target(scene),
        target(F::Rgba8Unorm),
        target(format),
        target(F::R32Float),
        target(scene),
    );
    let (depth_v, colour_v, private_v, saved_v) = (
        view(&depth),
        view(&colour),
        view(&private),
        view(&saved),
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl([WGSL, LAYERS].concat().into()),
    });
    let pipeline = |vs: &str, format, compare, stencil, colour: bool| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some(vs),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format,
                depth_write_enabled: Some(!colour),
                depth_compare: Some(compare),
                stencil,
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: colour.then(|| wgpu::FragmentState {
                module: &module,
                entry_point: Some("colour"),
                compilation_options: Default::default(),
                targets: const {
                    &[Some(wgpu::ColorTargetState {
                        format: F::Rgba8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })]
                },
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let slope = pipeline("slope", scene, C::GreaterEqual, Default::default(), false);
    let unit = pipeline("vs", scene, C::GreaterEqual, marks::marks_units(scene), false);
    let layer = pipeline("vs", format, C::Greater, Default::default(), false);
    let equal = pipeline("vs", format, C::Equal, Default::default(), true);
    let draw = DepthDraw::new(device, format);
    let saver = DepthDraw::new(device, F::R32Float);

    let mut e = device.create_command_encoder(&Default::default());
    let kept = Some(wgpu::Operations {
        load: LoadOp::Load,
        store: StoreOp::Store,
    });
    let scene_pass = |e: &mut wgpu::CommandEncoder, first: bool, vertices| {
        let depth_ops = Some(wgpu::Operations {
            load: if first {
                LoadOp::Clear(HOST_DEPTH.clear())
            } else {
                LoadOp::Load
            },
            store: StoreOp::Store,
        });
        let stencil_ops = if first {
            stencil_clear(&depth_v)
        } else {
            marks::stencil_keep(&depth_v)
        };
        let mut p = e.begin_render_pass(&wgpu::RenderPassDescriptor {
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_v,
                depth_ops,
                stencil_ops,
            }),
            ..Default::default()
        });
        if first {
            p.set_pipeline(&slope);
            p.draw(0..3, 0..1);
        }
        marks::mark_units(&mut p);
        p.set_pipeline(&unit);
        p.draw(vertices, 0..1);
    };
    scene_pass(&mut e, true, 0..90);
    drop(e.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &colour_v,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: LoadOp::Clear(wgpu::Color::BLACK),
                store: StoreOp::Store,
            },
        })],
        ..Default::default()
    }));
    let mut buffers = vec![];
    let mut read = |e: &mut wgpu::CommandEncoder, name, texture: &wgpu::Texture| {
        let aspect = if texture.format().is_depth_stencil_format() {
            wgpu::TextureAspect::DepthOnly
        } else {
            wgpu::TextureAspect::All
        };
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(SIZE[0] * SIZE[1] * 4),
            usage: U_COPY_READ,
            mapped_at_creation: false,
        });
        e.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                aspect,
                ..texture.as_image_copy()
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(SIZE[0] * 4),
                    rows_per_image: None,
                },
            },
            size,
        );
        buffers.push((name, buffer));
    };
    drop(draw.begin(&mut e, &other, &private_v, "another source"));
    for (i, vertices) in [600..660, 900..960].into_iter().enumerate() {
        let attach = || {
            Some(wgpu::RenderPassDepthStencilAttachment {
                view: &private_v,
                depth_ops: kept,
                stencil_ops: None,
            })
        };
        let mut p = if copy {
            e.copy_texture_to_texture(depth.as_image_copy(), private.as_image_copy(), size);
            e.begin_render_pass(&wgpu::RenderPassDescriptor {
                depth_stencil_attachment: attach(),
                ..Default::default()
            })
            .forget_lifetime()
        } else {
            draw.begin(&mut e, &depth, &private_v, "drawn")
        };
        p.set_pipeline(&layer);
        p.draw(vertices.clone(), 0..1);
        drop(p);
        let mut p = e.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &colour_v,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: LoadOp::Load,
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: attach(),
            ..Default::default()
        });
        p.set_pipeline(&equal);
        p.draw(vertices, 0..1);
        drop(p);
        read(&mut e, ["first layer depth", "second layer depth"][i], &private);
        scene_pass(&mut e, false, 1200 + i as u32 * 30..1230 + i as u32 * 30);
    }
    if copy {
        e.copy_texture_to_texture(depth.as_image_copy(), private.as_image_copy(), size);
        read(&mut e, "depth alone", &private);
        read(&mut e, "saved for shaders", &private);
    } else {
        drop(draw.begin(&mut e, &depth, &private_v, "drawn"));
        read(&mut e, "depth alone", &private);
        drop(saver.begin(&mut e, &depth, &saved_v, "saved"));
        read(&mut e, "saved for shaders", &saved);
    }
    read(&mut e, "colour", &colour);
    queue.submit([e.finish()]);
    let out: Vec<_> = buffers
        .into_iter()
        .map(|(name, b)| {
            b.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            (name, b.slice(..).get_mapped_range().unwrap().to_vec())
        })
        .collect();
    out.try_into().unwrap()
}

#[test]
#[ignore = "needs a graphics card with the stencil format: D3D12 on Windows (with D2R_DXC_DIR), else Vulkan"]
fn drawn_private_depth_matches_copy_bits() {
    let with = card(true);
    let (copied, drawn) = (private_depths(&with, true), private_depths(&with, false));
    for ((name, a), (_, b)) in copied.iter().zip(&drawn) {
        let values = a
            .chunks_exact(4)
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        println!(
            "{name}: {values} different values; bytes that differ: {}",
            a.iter().zip(b).filter(|(a, b)| a != b).count()
        );
        assert!(values > 8, "{name} shows nothing");
        assert!(a == b, "{name} changed");
    }
    let size = wgpu::Extent3d {
        width: 8,
        height: 8,
        depth_or_array_layers: 1,
    };
    assert!(SavedDepths::new(&with.0, size, ["a"]).drawn());
    assert!(!SavedDepths::new(&card(false).0, size, ["a"]).drawn());
}
