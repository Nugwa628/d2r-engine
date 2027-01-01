//! Private depth targets filled from the scene depth without copying a stencil plane.
use crate::scene_marks::{depth_read_view, scene_depth_format, stencil_clear};
use std::sync::{Arc, Mutex};
use wgpu::{TextureFormat, TextureUsages};

pub const PRIVATE_DEPTH: TextureFormat = TextureFormat::Depth32Float;
const SAVED_FORMAT: TextureFormat = TextureFormat::R32Float;

const DRAW_WGSL: &str = r#"
@group(0) @binding(0) var depth: texture_depth_2d;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn attached(@builtin(position) p: vec4<f32>) -> @builtin(frag_depth) f32 {
    return textureLoad(depth, vec2<i32>(p.xy), 0);
}
@fragment fn saved(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(textureLoad(depth, vec2<i32>(p.xy), 0), 0.0, 0.0, 0.0);
}
"#;

#[derive(Clone)]
pub struct DepthDraw {
    device: wgpu::Device,
    pipeline: wgpu::RenderPipeline,
    source: Arc<Mutex<Option<(wgpu::Texture, wgpu::BindGroup)>>>,
}

impl DepthDraw {
    pub fn new(device: &wgpu::Device, into: TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("private depth"),
            source: wgpu::ShaderSource::Wgsl(DRAW_WGSL.into()),
        });
        let attached = into.is_depth_stencil_format();
        let colour = [Some(wgpu::ColorTargetState {
            format: into,
            blend: None,
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("private depth drawn from scene depth"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: attached.then(|| wgpu::DepthStencilState {
                format: into,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(if attached { "attached" } else { "saved" }),
                compilation_options: Default::default(),
                targets: if attached { &[] } else { &colour },
            }),
            multiview_mask: None,
            cache: None,
        });
        Self {
            device: device.clone(),
            pipeline,
            source: Default::default(),
        }
    }

    pub fn begin(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
        into: &wgpu::TextureView,
        label: &str,
    ) -> wgpu::RenderPass<'static> {
        let attached = into.texture().format().is_depth_stencil_format();
        let ops = wgpu::Operations {
            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            store: wgpu::StoreOp::Store,
        };
        let colour = (!attached).then_some(wgpu::RenderPassColorAttachment {
            view: into,
            depth_slice: None,
            resolve_target: None,
            ops,
        });
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: if attached {
                    &[]
                } else {
                    std::slice::from_ref(&colour)
                },
                depth_stencil_attachment: attached.then(|| wgpu::RenderPassDepthStencilAttachment {
                    view: into,
                    // Full-target overwrite; clearing discards prior contents.
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: stencil_clear(into),
                }),
                ..Default::default()
            })
            .forget_lifetime();
        pass.set_pipeline(&self.pipeline);
        let mut bound = self.source.lock().unwrap_or_else(|p| p.into_inner());
        if bound.as_ref().is_none_or(|(t, _)| t != source) {
            let read = depth_read_view(&source.create_view(&Default::default()));
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("private depth"),
                layout: &self.pipeline.get_bind_group_layout(0),
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&read),
                }],
            });
            *bound = Some((source.clone(), group));
        }
        if let Some((_, group)) = &*bound {
            pass.set_bind_group(0, group, &[]);
        }
        pass.draw(0..3, 0..1);
        pass
    }
}

fn target(
    device: &wgpu::Device,
    size: wgpu::Extent3d,
    format: TextureFormat,
    usage: TextureUsages,
    label: &str,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        texture_binding_view_dimension: None,
        view_formats: &[],
    })
}

fn has_plane(device: &wgpu::Device) -> bool {
    scene_depth_format(device).has_stencil_aspect()
}

pub struct PrivateDepth {
    pub view: wgpu::TextureView,
    draw: Option<DepthDraw>,
}

impl PrivateDepth {
    pub fn new(device: &wgpu::Device, size: wgpu::Extent3d, label: &str) -> Self {
        let texture = target(
            device,
            size,
            PRIVATE_DEPTH,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_DST,
            label,
        );
        static SAID: std::sync::Once = std::sync::Once::new();
        let draw = has_plane(device).then(|| DepthDraw::new(device, PRIVATE_DEPTH));
        if draw.is_some() {
            SAID.call_once(|| {
                println!("private depth: drawn from scene depth without stencil plane (no depth copy)")
            });
        }
        Self {
            view: texture.create_view(&Default::default()),
            draw,
        }
    }

    pub fn warm(device: &wgpu::Device) {
        if has_plane(device) {
            DepthDraw::new(device, PRIVATE_DEPTH);
        }
    }

    pub fn begin(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
        label: &str,
    ) -> wgpu::RenderPass<'static> {
        if let Some(draw) = &self.draw {
            return draw.begin(encoder, source, &self.view, label);
        }
        self.copy(encoder, source);
        encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            })
            .forget_lifetime()
    }

    pub fn fill(&self, encoder: &mut wgpu::CommandEncoder, source: &wgpu::Texture, label: &str) {
        match &self.draw {
            Some(draw) => drop(draw.begin(encoder, source, &self.view, label)),
            None => self.copy(encoder, source),
        }
    }

    fn copy(&self, encoder: &mut wgpu::CommandEncoder, source: &wgpu::Texture) {
        let own = self.view.texture();
        encoder.copy_texture_to_texture(source.as_image_copy(), own.as_image_copy(), own.size());
    }
}

#[derive(Clone)]
pub struct SavedDepths<const N: usize> {
    pub views: [wgpu::TextureView; N],
    draw: Option<DepthDraw>,
}

impl<const N: usize> SavedDepths<N> {
    pub fn new(device: &wgpu::Device, size: wgpu::Extent3d, labels: [&str; N]) -> Self {
        let draw = has_plane(device).then(|| DepthDraw::new(device, SAVED_FORMAT));
        let (format, by) = if draw.is_some() {
            (SAVED_FORMAT, TextureUsages::RENDER_ATTACHMENT)
        } else {
            (scene_depth_format(device), TextureUsages::COPY_DST)
        };
        let views = labels.map(|label| {
            target(device, size, format, by | TextureUsages::TEXTURE_BINDING, label)
                .create_view(&Default::default())
        });
        Self { views, draw }
    }

    pub fn drawn(&self) -> bool {
        self.draw.is_some()
    }

    pub fn save(&self, encoder: &mut wgpu::CommandEncoder, source: &wgpu::Texture, which: usize) {
        let view = &self.views[which];
        match &self.draw {
            Some(draw) => drop(draw.begin(encoder, source, view, "saved depth")),
            None => encoder.copy_texture_to_texture(
                source.as_image_copy(),
                view.texture().as_image_copy(),
                view.texture().size(),
            ),
        }
    }
}

#[cfg(all(test, feature = "map-shadow"))]
#[path = "scene_depth_tests.rs"]
mod scene_depth_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_marks::{SCENE_STENCIL, scene_depth_format_for};

    #[test]
    fn private_depth_matches_scene_depth_bits() {
        for scene in [wgpu::Features::empty(), SCENE_STENCIL].map(scene_depth_format_for) {
            assert_eq!(
                scene.aspect_specific_format(wgpu::TextureAspect::DepthOnly),
                Some(PRIVATE_DEPTH)
            );
        }
        assert_eq!(scene_depth_format_for(wgpu::Features::empty()), PRIVATE_DEPTH);
    }

    #[test]
    fn private_depth_shader_validates() {
        let module = naga::front::wgsl::parse_str(DRAW_WGSL)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(DRAW_WGSL)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .expect("valid");
    }
}
