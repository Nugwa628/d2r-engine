//! The lobby captures (`lobbybackgroundpanelhd.json` MainCaptureCamera, `isCaptureCamera`): a hero alone,
//! with alpha, shown in the lobby's `MainFigurine` and `Figurine1..8` images over the panel art.
//!
//! SOURCE (installed layout): the capture camera's vertical FOV is 42; MainFigurine is 780 x 880 and Figurine1..8 are
//! 466 x 525 layout units, `isLinear`, `skipScaling`. Ref 08 (reference-measured, lobby): the centre panel's
//! stone art shows behind the main portrait and the grass band behind the figurines, so a capture holds the hero
//! only, with alpha.
//!
//! HOST FORM (not the original mechanism; how the original renders a capture target is not traced):
//! - the capture stage is the biome `ui_lobby.json` alone (no env preset, no placements): its window draws no
//!   terrain and no Standard model, so the scene depth holds the heroes only;
//! - [`Captures::build`]: inside the stage frame's encoder, after the scene, the centre crop of the frame at the
//!   image's aspect (a camera with the same vertical FOV at that aspect sees exactly that crop) is box-filtered to the
//!   image's pixel size. Alpha is the share of the footprint's texels whose scene depth differs from the clear value;
//!   the colour is premultiplied by it. So the hero's edge is the coverage average of a 4 x 4 tap grid;
//! - [`Captures::draw`]: the capture drawn premultiplied-alpha over a target (the realm window's swap image
//!   after the UI), at a pixel rectangle, clipped to the target.
//!
//! UNRESOLVED / labelled:
//! - what writes no depth is not in the coverage: particle effects and any translucent part of a hero (hair is
//!   checked on the GPU frame);
//! - a scRGB frame (`Rgba16Float`) onto an 8-bit target (the present route `Expose`) is refused by [`Captures::draw`]:
//!   the capture holds linear scRGB values there.
use std::collections::BTreeMap;

/// Taps per axis of the box filter (16 per output texel).
const TAPS: u32 = 4;

/// The full-screen triangle (both modules).
const VS: &str = r#"
struct V { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };

@vertex
fn vs(@builtin(vertex_index) i: u32) -> V {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: V;
    o.pos = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    o.uv = uv;
    return o;
}
"#;

const BUILD: &str = r#"
struct Build {
    // crop origin and size in frame texels, output size
    origin: vec2<f32>,
    crop: vec2<f32>,
    size: vec2<f32>,
    clear: f32,
    taps: f32,
};
@group(0) @binding(0) var frame: texture_2d<f32>;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var<uniform> b: Build;

@fragment
fn build(v: V) -> @location(0) vec4<f32> {
    let fd = vec2<f32>(textureDimensions(frame));
    let dd = vec2<f32>(textureDimensions(depth));
    let step = b.crop / b.size;
    let lo = b.origin + floor(v.pos.xy) * step;
    var sum = vec3<f32>(0.0);
    var cover = 0.0;
    let n = u32(b.taps);
    for (var y = 0u; y < n; y++) {
        for (var x = 0u; x < n; x++) {
            let p = lo + (vec2<f32>(f32(x), f32(y)) + 0.5) / b.taps * step;
            let fc = vec2<i32>(clamp(p, vec2<f32>(0.0), fd - 1.0));
            let dc = vec2<i32>(clamp(p * dd / fd, vec2<f32>(0.0), dd - 1.0));
            let hit = select(0.0, 1.0, textureLoad(depth, dc, 0) != b.clear);
            sum += textureLoad(frame, fc, 0).rgb * hit;
            cover += hit;
        }
    }
    let k = 1.0 / f32(n * n);
    return vec4<f32>(sum * k, cover * k);
}
"#;

const DRAW: &str = r#"
struct Draw {
    // source uv rectangle of the drawn part
    uv0: vec2<f32>,
    uv1: vec2<f32>,
};
@group(0) @binding(0) var capture: texture_2d<f32>;
@group(0) @binding(1) var linear: sampler;
@group(0) @binding(2) var<uniform> d: Draw;

@fragment
fn draw(v: V) -> @location(0) vec4<f32> {
    return textureSample(capture, linear, mix(d.uv0, d.uv1, v.uv));
}
"#;

struct View {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    build_uniform: wgpu::Buffer,
    draw_uniform: wgpu::Buffer,
    draw_bind: wgpu::BindGroup,
    draw_uv: Option<[f32; 4]>,
}

/// The capture targets (one per view) and their two pipelines.
pub struct Captures {
    format: wgpu::TextureFormat,
    /// A copy of the frame when the presented texture is not sampleable (the swap image: COPY_SRC | RENDER_ATTACHMENT).
    source: Option<wgpu::Texture>,
    draw_module: wgpu::ShaderModule,
    build_layout: wgpu::BindGroupLayout,
    draw_layout: wgpu::BindGroupLayout,
    build_pipeline: wgpu::RenderPipeline,
    draw_pipelines: Vec<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
    sampler: wgpu::Sampler,
    views: BTreeMap<u32, View>,
}

fn entry(binding: u32, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty, count: None }
}

fn texture(sample_type: wgpu::TextureSampleType) -> wgpu::BindingType {
    wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }
}

fn uniform() -> wgpu::BindingType {
    wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }
}

/// The centre crop of a `frame` extent at the aspect of `size` (width / height): [x, y, w, h] in frame texels.
pub fn crop(frame: [u32; 2], size: [u32; 2]) -> [f32; 4] {
    let (fw, fh) = (frame[0] as f32, frame[1] as f32);
    let aspect = size[0] as f32 / size[1].max(1) as f32;
    let (w, h) = if fw / fh > aspect { (fh * aspect, fh) } else { (fw, fw / aspect) };
    [(fw - w) / 2., (fh - h) / 2., w, h]
}

/// `rect` ([x, y, w, h] target pixels) clipped to a target of `extent`: the drawn pixel rectangle and its source uv
/// rectangle, or None when nothing is left.
pub fn clip(rect: [f32; 4], extent: [u32; 2]) -> Option<([f32; 4], [f32; 4])> {
    let [x, y, w, h] = rect;
    if !(w > 0. && h > 0.) {
        return None;
    }
    let (x0, y0) = (x.max(0.), y.max(0.));
    let (x1, y1) = ((x + w).min(extent[0] as f32), (y + h).min(extent[1] as f32));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let uv = [(x0 - x) / w, (y0 - y) / h, (x1 - x) / w, (y1 - y) / h];
    Some(([x0, y0, x1 - x0, y1 - y0], uv))
}

fn floats(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

impl Captures {
    /// Pipelines for frames of `format` (the scene's presentation format).
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let module = |label, fs: &str| device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(format!("{VS}{fs}").into()) });
        let (build_module, draw_module) = (module("realm lobby capture build", BUILD), module("realm lobby capture draw", DRAW));
        let build_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("realm lobby capture build"),
            entries: &[entry(0, texture(wgpu::TextureSampleType::Float { filterable: false })), entry(1, texture(wgpu::TextureSampleType::Depth)), entry(2, uniform())],
        });
        let draw_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("realm lobby capture draw"),
            entries: &[
                entry(0, texture(wgpu::TextureSampleType::Float { filterable: true })),
                entry(1, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
                entry(2, uniform()),
            ],
        });
        let build_pipeline = Self::pipeline(device, &build_module, &build_layout, "build", format, None);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("realm lobby capture"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self { format, source: None, draw_module, build_layout, draw_layout, build_pipeline, draw_pipelines: vec![], sampler, views: BTreeMap::new() }
    }

    fn pipeline(device: &wgpu::Device, module: &wgpu::ShaderModule, group: &wgpu::BindGroupLayout, entry: &str, format: wgpu::TextureFormat, blend: Option<wgpu::BlendState>) -> wgpu::RenderPipeline {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("realm lobby capture"), bind_group_layouts: &[Some(group)], immediate_size: 0 });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(if entry == "build" { "realm lobby capture build" } else { "realm lobby capture draw" }),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    /// The capture of `view` (its texture: the presentation format, premultiplied alpha), if built.
    pub fn texture(&self, view: u32) -> Option<&wgpu::Texture> {
        self.views.get(&view).map(|v| &v.texture)
    }

    /// Builds the capture of `view` at `size` from the stage frame `frame` and its scene `depth` (recorded into the
    /// frame's encoder, after the scene).
    pub fn build(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, frame: &wgpu::Texture, depth: &wgpu::TextureView, view: u32, size: [u32; 2]) -> Result<(), String> {
        if frame.format() != self.format {
            return Err(format!("capture: frame format {:?}, pipelines for {:?}", frame.format(), self.format));
        }
        if size[0] == 0 || size[1] == 0 || size[0] > 8192 || size[1] > 8192 {
            return Err(format!("capture size {size:?}"));
        }
        if self.views.get(&view).is_none_or(|v| [v.texture.width(), v.texture.height()] != size) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("realm lobby capture"),
                size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                texture_binding_view_dimension: None,
                view_formats: &[],
            });
            let tv = texture.create_view(&Default::default());
            let buffer = |label| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: 32, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            let (build_uniform, draw_uniform) = (buffer("realm lobby capture build"), buffer("realm lobby capture draw"));
            let draw_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("realm lobby capture draw"),
                layout: &self.draw_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&tv) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    wgpu::BindGroupEntry { binding: 2, resource: draw_uniform.as_entire_binding() },
                ],
            });
            self.views.insert(view, View { texture, view: tv, build_uniform, draw_uniform, draw_bind, draw_uv: None });
        }
        let v = &self.views[&view];
        let [x, y, w, h] = crop([frame.width(), frame.height()], size);
        queue.write_buffer(&v.build_uniform, 0, &floats(&[x, y, w, h, size[0] as f32, size[1] as f32, crate::map_terrain::HOST_DEPTH.clear(), TAPS as f32]));
        let sampled = if frame.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING) {
            frame
        } else {
            let fits = self.source.as_ref().is_some_and(|t| t.size() == frame.size());
            if !fits {
                self.source = Some(device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("realm lobby capture source"),
                    size: frame.size(),
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.format,
                    usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                    texture_binding_view_dimension: None,
                    view_formats: &[],
                }));
            }
            let source = self.source.as_ref().expect("set above");
            encoder.copy_texture_to_texture(frame.as_image_copy(), source.as_image_copy(), frame.size());
            source
        };
        let fv = sampled.create_view(&Default::default());
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("realm lobby capture build"),
            layout: &self.build_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&fv) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&crate::scene_marks::depth_read_view(depth)) },
                wgpu::BindGroupEntry { binding: 2, resource: v.build_uniform.as_entire_binding() },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("realm lobby capture build"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &v.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.build_pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
        Ok(())
    }

    /// Draws the capture of `view` premultiplied over `target` (format `format`, extent `extent`) at `rect`
    /// ([x, y, w, h] pixels, clipped). False when there is no capture or nothing of the rect is on the target.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, format: wgpu::TextureFormat, extent: [u32; 2], view: u32, rect: [f32; 4]) -> Result<bool, String> {
        self.draw_many(device, queue, encoder, target, format, extent, &[(view, rect)]).map(|n| n != 0)
    }

    /// Draw distinct views in layout order in one pass over the UI.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_many(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, format: wgpu::TextureFormat, extent: [u32; 2], placements: &[(u32, [f32; 4])]) -> Result<usize, String> {
        use wgpu::TextureFormat as F;
        if self.format == F::Rgba16Float && format != F::Rgba16Float {
            return Err(format!("capture: a scRGB capture onto {format:?} is UNRESOLVED (the Expose route)"));
        }
        let clipped: Vec<_> = placements.iter().filter_map(|&(view, rect)| {
            let (rect, uv) = clip(rect, extent)?;
            let v = self.views.get_mut(&view)?;
            if v.draw_uv != Some(uv) {
                queue.write_buffer(&v.draw_uniform, 0, &floats(&uv));
                v.draw_uv = Some(uv);
            }
            Some((view, rect))
        }).collect();
        if clipped.is_empty() {
            return Ok(0);
        }
        if !self.draw_pipelines.iter().any(|(f, _)| *f == format) {
            let blend = wgpu::BlendState { color: wgpu::BlendComponent::OVER, alpha: wgpu::BlendComponent::OVER };
            let p = Self::pipeline(device, &self.draw_module, &self.draw_layout, "draw", format, Some(blend));
            self.draw_pipelines.push((format, p));
        }
        let pipeline = &self.draw_pipelines.iter().find(|(f, _)| *f == format).expect("inserted above").1;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("realm lobby capture draw"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        for &(view, [x, y, w, h]) in &clipped {
            pass.set_bind_group(0, &self.views[&view].draw_bind, &[]);
            pass.set_viewport(x, y, w, h, 0., 1.);
            pass.draw(0..3, 0..1);
        }
        Ok(clipped.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_capture_is_the_centre_crop_at_the_image_aspect() {
        // MainFigurine 780 x 880 of a 1920 x 1080 frame: the centre 957 x 1080
        let [x, y, w, h] = crop([1920, 1080], [780, 880]);
        assert!((w - 957.27).abs() < 0.01 && h == 1080. && y == 0. && (x - (1920. - w) / 2.).abs() < 1e-3);
        // Figurine1..8 (466 x 525) at 4K
        let [_, _, w, h] = crop([3840, 2160], [466, 525]);
        assert!((w / h - 466. / 525.).abs() < 1e-5 && h == 2160.);
        // a wider image than the frame keeps the width
        let [x, y, w, h] = crop([1000, 1000], [200, 100]);
        assert_eq!([x, y, w, h], [0., 250., 1000., 500.]);
    }

    #[test]
    fn a_rect_off_the_target_is_clipped_with_its_uvs() {
        assert_eq!(clip([10., 20., 100., 50.], [1920, 1080]), Some(([10., 20., 100., 50.], [0., 0., 1., 1.])));
        let (r, uv) = clip([-50., 1050., 100., 60.], [1920, 1080]).unwrap();
        assert_eq!(r, [0., 1050., 50., 30.]);
        assert_eq!(uv, [0.5, 0., 1., 0.5]);
        assert_eq!(clip([2000., 0., 10., 10.], [1920, 1080]), None);
        assert_eq!(clip([0., 0., 0., 10.], [1920, 1080]), None);
    }
}
