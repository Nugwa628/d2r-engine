//! The movie picture on the GPU: the decoded Y, U and V planes as three R8 textures, converted by the BT.601
//! limited-range matrix of [`crate::movie::YUV_601`] (the same conversion as the start-up movie, logo; the
//! game's `ps_ui_video` matrix is UNRESOLVED), sampled bilinearly into the fitted rectangle, black around it.
//! The planes are uploaded only when the shown picture changes ([`crate::MovieView::serial`]).

use crate::MovieView;
use crate::movie::YUV_601;

const SHADER: &str = r#"
struct Params { m0: vec4<f32>, m1: vec4<f32>, m2: vec4<f32> };
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var ty: texture_2d<f32>;
@group(0) @binding(2) var tu: texture_2d<f32>;
@group(0) @binding(3) var tv: texture_2d<f32>;
@group(0) @binding(4) var samp: sampler;
struct VOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs(@builtin(vertex_index) i: u32) -> VOut {
    // one triangle over the viewport (the fitted rectangle)
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    var o: VOut;
    o.pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    o.uv = vec2<f32>(x, y);
    return o;
}
@fragment fn fs(i: VOut) -> @location(0) vec4<f32> {
    let yuv = vec3<f32>(
        textureSample(ty, samp, i.uv).r - 16.0 / 255.0,
        textureSample(tu, samp, i.uv).r - 128.0 / 255.0,
        textureSample(tv, samp, i.uv).r - 128.0 / 255.0,
    );
    let rgb = vec3<f32>(dot(p.m0.xyz, yuv), dot(p.m1.xyz, yuv), dot(p.m2.xyz, yuv));
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
"#;

struct Planes {
    size: (u32, u32),
    tex: [wgpu::Texture; 3],
    bind: wgpu::BindGroup,
}

pub struct MoviePass {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    sampler: wgpu::Sampler,
    planes: Option<Planes>,
    serial: Option<u64>,
}

impl MoviePass {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cinema movie"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let tex_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cinema movie"),
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
                tex_entry(1),
                tex_entry(2),
                tex_entry(3),
                wgpu::BindGroupLayoutEntry { binding: 4, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cinema movie"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cinema movie"),
            layout: Some(&pl),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let mut m = [0f32; 12];
        for (r, row) in YUV_601.iter().enumerate() {
            m[r * 4..r * 4 + 3].copy_from_slice(row);
        }
        let params = wgpu::util::DeviceExt::create_buffer_init(device, &wgpu::util::BufferInitDescriptor { label: Some("cinema movie matrix"), contents: bytemuck::cast_slice(&m), usage: wgpu::BufferUsages::UNIFORM });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cinema movie"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self { pipeline, layout, params, sampler, planes: None, serial: None }
    }

    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, v: &MovieView<'_>) {
        let f = v.frame;
        if self.planes.as_ref().is_none_or(|p| p.size != (f.w, f.h)) {
            let mk = |w: u32, h: u32| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("cinema movie plane"),
                    size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::R8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                })
            };
            let [(yw, yh, _), (cw, ch, _), _] = f.planes();
            let tex = [mk(yw, yh), mk(cw, ch), mk(cw, ch)];
            let views: Vec<wgpu::TextureView> = tex.iter().map(|t| t.create_view(&Default::default())).collect();
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cinema movie"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&views[0]) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&views[1]) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&views[2]) },
                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                ],
            });
            self.planes = Some(Planes { size: (f.w, f.h), tex, bind });
            self.serial = None;
        }
        if self.serial == Some(v.serial) {
            return;
        }
        let p = self.planes.as_ref().expect("planes");
        for (t, (w, h, off)) in p.tex.iter().zip(f.planes()) {
            let len = (w * h) as usize;
            let Some(bytes) = f.yuv.get(off..off + len) else { return };
            queue.write_texture(
                t.as_image_copy(),
                bytes,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w), rows_per_image: Some(h) },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
        }
        self.serial = Some(v.serial);
    }

    /// Clears `target` (`tw` x `th`) to black and draws the picture in `v.dst`.
    pub fn encode(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, v: Option<&MovieView<'_>>, tw: u32, th: u32) {
        if let Some(v) = v {
            self.upload(device, queue, v);
        } else {
            self.serial = None;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cinema movie"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let (Some(v), Some(p)) = (v, self.planes.as_ref()) else { return };
        if tw == 0 || th == 0 {
            return;
        }
        let [x, y, w, h] = v.dst;
        let (x0, y0) = (x.max(0.), y.max(0.));
        let (x1, y1) = ((x + w).min(tw as f32), (y + h).min(th as f32));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let sx = (x0.floor() as u32).min(tw);
        let sy = (y0.floor() as u32).min(th);
        let sw = (x1.ceil() as u32).min(tw).saturating_sub(sx);
        let sh = (y1.ceil() as u32).min(th).saturating_sub(sy);
        if sw == 0 || sh == 0 {
            return;
        }
        pass.set_viewport(x0, y0, (x1 - x0).max(1e-3), (y1 - y0).max(1e-3), 0., 1.);
        pass.set_scissor_rect(sx, sy, sw, sh);
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &p.bind, &[]);
        pass.draw(0..3, 0..1);
    }
}
