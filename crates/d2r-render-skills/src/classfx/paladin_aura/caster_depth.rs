//! Depth for the two player-owned floor lights. The ordinary scene depth
//! identifies visible equipped character pixels before particles are drawn.
use crate::depth_copy::SavedDepths;
use wgpu::{CommandEncoder, Device, Texture, TextureUsages, TextureView};

const DEPTH_SHADER: &str = r#"
@group(0) @binding(0) var before: SAVED_TYPE;
@group(0) @binding(1) var after: SAVED_TYPE;
@group(0) @binding(2) var scene: texture_depth_2d;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let xy = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(xy * 2.0 - 1.0, 0.0, 1.0);
}

@fragment fn fs(@builtin(position) p: vec4<f32>) -> @builtin(frag_depth) f32 {
    let at = vec2<i32>(p.xy);
    let scene_z = textureLoad(scene, at, 0);
    let player_z = textureLoad(after, at, 0)SAVED_VALUE;
    let prior_z = textureLoad(before, at, 0)SAVED_VALUE;
    // Preserve all ordinary depth, including later grass and creature writes.
    // A visible player sample uses the near plane of the scene's depth convention.
    return select(scene_z, select(0.0, 1.0, player_z > prior_z),
                  player_z != prior_z && player_z == scene_z);
}
@group(0) @binding(3) var covered: texture_depth_2d;
@fragment fn commit_opaque(@builtin(position) p: vec4<f32>) -> @builtin(frag_depth) f32 {
    let at = vec2<i32>(p.xy);
    let z = textureLoad(covered, at, 0);
    let prior_z = textureLoad(before, at, 0)SAVED_VALUE;
    let player_z = textureLoad(after, at, 0)SAVED_VALUE;
    if (player_z != prior_z && z == select(0.0, 1.0, player_z > prior_z)) { discard; }
    return z;
}
"#;

fn depth_shader(drawn: bool) -> String {
    let (kind, value) = if drawn {
        ("texture_2d<f32>", ".x")
    } else {
        ("texture_depth_2d", "")
    };
    DEPTH_SHADER
        .replace("SAVED_TYPE", kind)
        .replace("SAVED_VALUE", value)
}

#[derive(Clone)]
pub struct CasterDepth {
    scene: TextureView,
    saved: SavedDepths<2>,
    result: TextureView,
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    commit_pipeline: wgpu::RenderPipeline,
    commit_group: wgpu::BindGroup,
}

impl CasterDepth {
    pub fn for_scene(slot: &mut Option<Self>, device: &Device, scene: &TextureView) {
        if slot.as_ref().is_some_and(|s| s.scene == *scene) {
            return;
        }
        let source = scene.texture();
        let labels = [
            "Paladin depth before equipped player",
            "Paladin depth after equipped player",
        ];
        let saved = SavedDepths::new(device, source.size(), labels);
        let result = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("Paladin ground aura depth"),
                size: source.size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: source.format(),
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                texture_binding_view_dimension: None,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Paladin visible caster depth"),
            source: wgpu::ShaderSource::Wgsl(depth_shader(saved.drawn()).into()),
        });
        let pipe = |entry| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("Paladin floor light behind the worn character"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: source.format(),
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                primitive: Default::default(),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        use crate::scene_marks::depth_read_view as read;
        let [before_v, after_v] = saved.views.each_ref().map(read);
        let bind = |pipeline: &wgpu::RenderPipeline, last_binding, last_view: &TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Paladin equipped caster depth comparisons"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[(0, &before_v), (1, &after_v), (last_binding, last_view)].map(
                    |(binding, v)| wgpu::BindGroupEntry {
                        binding,
                        resource: wgpu::BindingResource::TextureView(v),
                    },
                ),
            })
        };
        let pipeline = pipe("fs");
        let group = bind(&pipeline, 2, &read(scene));
        let commit_pipeline = pipe("commit_opaque");
        let commit_group = bind(&commit_pipeline, 3, &read(&result));
        *slot = Some(Self {
            scene: scene.clone(),
            saved,
            result,
            pipeline,
            group,
            commit_pipeline,
            commit_group,
        });
    }

    pub fn before_player(&self, encoder: &mut CommandEncoder, units: &Texture) {
        self.saved.save(encoder, units, 0);
    }
    pub fn after_player(&self, encoder: &mut CommandEncoder, units: &Texture) {
        self.saved.save(encoder, units, 1);
    }

    pub fn build(&self, encoder: &mut CommandEncoder) -> &TextureView {
        Self::draw_depth(
            encoder,
            &self.result,
            &self.pipeline,
            &self.group,
            wgpu::LoadOp::Clear(0.),
        );
        &self.result
    }

    /// The Salvation disks write depth. Keep those writes for subsequent particles
    /// outside the caster, while preserving his actual depth inside the silhouette.
    pub fn commit_opaque(&self, encoder: &mut CommandEncoder) {
        Self::draw_depth(
            encoder,
            &self.scene,
            &self.commit_pipeline,
            &self.commit_group,
            wgpu::LoadOp::Load,
        );
    }

    fn draw_depth(
        encoder: &mut CommandEncoder,
        view: &TextureView,
        pipeline: &wgpu::RenderPipeline,
        group: &wgpu::BindGroup,
        load: wgpu::LoadOp<f32>,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Paladin floor aura depth"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: matches!(load, wgpu::LoadOp::Clear(_))
                    .then(|| crate::scene_marks::stencil_clear(view))
                    .flatten(),
            }),
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{SALVATION, SANCTUARY, behind_caster};
    use super::*;

    #[test]
    fn paladin_ground_coverage_preserves_orbits_and_other_owners() {
        for layer in 0..14 {
            assert_eq!(
                behind_caster(Some(119), SANCTUARY, layer),
                matches!(layer, 6 | 7 | 11)
            );
            assert_eq!(
                behind_caster(Some(125), SALVATION, layer),
                matches!(layer, 5 | 8)
            );
            for owner in [None, Some(98), Some(118)] {
                assert!(!behind_caster(owner, SALVATION, layer));
                assert!(!behind_caster(owner, SANCTUARY, layer));
            }
            assert!(!behind_caster(Some(119), SALVATION, layer));
            assert!(!behind_caster(Some(125), SANCTUARY, layer));
        }
        for drawn in [false, true] {
            let shader = naga::front::wgsl::parse_str(&depth_shader(drawn)).unwrap();
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&shader)
            .unwrap();
        }
    }

    fn frame(plane: bool) -> [Vec<u8>; 2] {
        use crate::map_terrain as t;
        use crate::scene_marks as sm;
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
        let adapter = t::pollster_block(
            wgpu::Instance::new(descriptor).request_adapter(&Default::default()),
        )
        .expect("a graphics card");
        let required_features = if plane {
            sm::SCENE_STENCIL
        } else {
            wgpu::Features::empty()
        };
        let (device, queue) = t::pollster_block(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features,
            ..Default::default()
        }))
        .expect("a device");
        device.on_uncaptured_error(std::sync::Arc::new(|e| panic!("{e}")));
        let format = sm::scene_depth_format(&device);
        assert_eq!(format.has_stencil_aspect(), plane);
        let size = wgpu::Extent3d {
            width: 256,
            height: 128,
            depth_or_array_layers: 1,
        };
        let scene = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        let scene_v = scene.create_view(&Default::default());
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(
                r#"
fn rnd(n: u32) -> f32 {
    var x = n * 747796405u + 2891336453u;
    x = ((x >> ((x >> 28u) + 4u)) ^ x) * 277803737u;
    return f32(((x >> 22u) ^ x) & 0xffffffu) / 16777216.0;
}
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let w = 1.0 + 40.0 * rnd(i * 5u + 2u);
    return vec4<f32>((rnd(i * 5u) * 3.0 - 1.5) * w, (rnd(i * 5u + 1u) * 3.0 - 1.5) * w, 0.7, w);
}
"#
                .into(),
            ),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        });
        let draw = |e: &mut CommandEncoder, view: &TextureView, first: bool, vertices| {
            let load = if first {
                wgpu::LoadOp::Clear(0.)
            } else {
                wgpu::LoadOp::Load
            };
            let mut pass = e.begin_render_pass(&wgpu::RenderPassDescriptor {
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view,
                    depth_ops: Some(wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: first.then(|| sm::stencil_clear(view)).flatten(),
                }),
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.draw(vertices, 0..1);
        };
        let mut slot = None;
        CasterDepth::for_scene(&mut slot, &device, &scene_v);
        let caster = slot.unwrap();
        assert_eq!(caster.saved.drawn(), plane);
        let mut e = device.create_command_encoder(&Default::default());
        draw(&mut e, &scene_v, true, 0..60);
        caster.before_player(&mut e, &scene);
        draw(&mut e, &scene_v, false, 300..330);
        draw(&mut e, &scene_v, false, 0..15);
        caster.after_player(&mut e, &scene);
        draw(&mut e, &scene_v, false, 600..612);
        let buffer = || {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 256 * 128 * 4,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        };
        let read = |e: &mut CommandEncoder, texture: &Texture, buffer: &wgpu::Buffer| {
            e.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    aspect: wgpu::TextureAspect::DepthOnly,
                    ..texture.as_image_copy()
                },
                wgpu::TexelCopyBufferInfo {
                    buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(1024),
                        rows_per_image: None,
                    },
                },
                size,
            )
        };
        let result = caster.build(&mut e).clone();
        draw(&mut e, &result, false, 900..906);
        let outs = [buffer(), buffer()];
        let shown = crate::depth_copy::DepthDraw::new(&device, wgpu::TextureFormat::R32Float);
        let plain = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        drop(shown.begin(
            &mut e,
            result.texture(),
            &plain.create_view(&Default::default()),
            "read",
        ));
        e.copy_texture_to_buffer(
            plain.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &outs[0],
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(1024),
                    rows_per_image: None,
                },
            },
            size,
        );
        caster.commit_opaque(&mut e);
        read(&mut e, &scene, &outs[1]);
        queue.submit([e.finish()]);
        outs.map(|b| {
            b.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            b.slice(..).get_mapped_range().unwrap().to_vec()
        })
    }

    #[test]
    #[ignore = "needs a graphics card with the stencil format: D3D12 on Windows (with D2R_DXC_DIR), else Vulkan"]
    fn drawn_saves_match_aura_depth_copies() {
        let (copied, drawn) = (frame(false), frame(true));
        let near = |b: &[u8]| b.chunks_exact(4).filter(|v| **v == 1f32.to_le_bytes()).count();
        println!(
            "player pixels in aura depth: {}, in scene depth: {}",
            near(&copied[0]),
            near(&copied[1])
        );
        assert!(near(&copied[0]) > 1000 && near(&copied[1]) == 0);
        for (i, name) in ["aura depth", "scene depth after"].iter().enumerate() {
            let values = copied[i]
                .chunks_exact(4)
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            println!(
                "{name}: {values} different values; bytes that differ: {}",
                copied[i]
                    .iter()
                    .zip(&drawn[i])
                    .filter(|(a, b)| a != b)
                    .count()
            );
            assert!(values > 1000 && copied[i] == drawn[i], "{name}");
        }
    }
}
