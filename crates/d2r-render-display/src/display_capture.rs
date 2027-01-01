//! perf OP4: format-aware capture of the presented frame (frame dumps and recording).
//!
//! The capture paths in the viewer all read 8-bit RGBA: the headless dump readback
//! (`read_rgba_output`, 4 bytes per texel), the draws dump composite (a copy into an
//! `Rgba8Unorm` texture, then the overlays) and the record capture (a copy of the swap image
//! into an `Rgba8Unorm` texture for the NV12 pass, or straight into a buffer with a 4-byte row).
//! On the linear FP16 path ([`crate::display_hdr::Presentation::LinearScRgb`]) the display
//! output and an HDR swap image are `Rgba16Float` (8 bytes per texel, linear scRGB), which those
//! copies cannot take.
//!
//! [`ToRgba8::rgba8`] sits in front of such a copy. It returns the source itself for every format
//! other than `Rgba16Float`, so SDR captures stay byte-identical and cost nothing. For an
//! `Rgba16Float` source it records one conversion pass into its own `Rgba8Unorm` texture and returns
//! that, so the caller's copy, row pitch (width x 4) and overlay pipelines are unchanged.
//!
//! The conversion is AUTHORED (the original has no capture stage): linear scRGB x 80 / paper white,
//! clipped to 0..1, sRGB-encoded, alpha 1, the GPU form of
//! [`crate::display_hdr::preview_srgb8`]. Paper white comes from the current linear request
//! (200 without one). An HDR swap image already holds the linear UI (scaled by paper white / 160 in
//! compose), so in a recording the UI shows at half the scene's paper-white level, as composed.
//!
//! The CPU helpers ([`bytes_per_texel`], [`padded_row`], [`pack_rows`], [`rgba8_bytes`]) do the same
//! for readbacks that map the source format directly.
//!
//! [`FramePresenter`] uses the same program for the world frame on the window. It records the route of
//! `display_hdr::present_route` into the swap image: the copy (SDR default, unchanged), the same values in
//! `Bgra8Unorm` store order, or this exposure for a linear frame on an SDR swap. [`swap_bytes`] is its CPU form.

use crate::display_hdr::{PAPER_WHITE_START, PresentRoute, present_extent_ok, present_route, preview_srgb8, requested};

/// Bytes per texel of a copyable colour format (4 when the format has no single block size).
pub fn bytes_per_texel(format: wgpu::TextureFormat) -> u32 {
    format.block_copy_size(None).unwrap_or(4)
}

/// The row pitch of a texture-to-buffer copy of `width` texels.
pub fn padded_row(width: u32, format: wgpu::TextureFormat) -> u32 {
    (width * bytes_per_texel(format)).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

/// Tightly packed rows from a mapped copy with `padded` bytes per row.
pub fn pack_rows(mapped: &[u8], width: u32, height: u32, padded: u32, bytes_per_texel: u32) -> Vec<u8> {
    let row = (width * bytes_per_texel) as usize;
    if row == padded as usize {
        return mapped[..row * height as usize].to_vec();
    }
    mapped.chunks_exact(padded as usize).take(height as usize).flat_map(|l| l[..row].iter().copied()).collect()
}

/// The paper white the conversion maps to 1.0: the linear request's, else the start value.
pub fn paper_white() -> i32 {
    requested().map_or(PAPER_WHITE_START, |h| h.paper_white)
}

/// Tightly packed texels of `format` as RGBA8: unchanged for `Rgba8Unorm` (the SDR bytes), the AUTHORED
/// preview for `Rgba16Float`; None for other formats.
pub fn rgba8_bytes(tight: Vec<u8>, format: wgpu::TextureFormat, paper_white: i32) -> Option<Vec<u8>> {
    match format {
        wgpu::TextureFormat::Rgba8Unorm => Some(tight),
        wgpu::TextureFormat::Rgba16Float => Some(preview_srgb8(&tight, paper_white)),
        _ => None,
    }
}

const SHADER: &str = r#"
struct P { k: vec4<f32> }
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var src: texture_2d<f32>;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

fn enc(v: f32) -> f32 {
    let c = clamp(v * p.k.x, 0.0, 1.0);
    return select(1.055 * pow(c, 1.0 / 2.4) - 0.055, c * 12.92, c <= 0.0031308);
}

@fragment fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = textureLoad(src, vec2<i32>(pos.xy), 0);
    return vec4<f32>(enc(c.r), enc(c.g), enc(c.b), 1.0);
}

// perf present route Reorder: the frame's values unchanged (the target's store order does the rest).
@fragment fn fs_same(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(src, vec2<i32>(pos.xy), 0);
}
"#;

/// CPU form of what [`FramePresenter`] leaves in a swap image of `swap` format, from tight texels of `frame` format:
/// the bytes in the swap's own store order. `None` when no route exists (the presenter refuses).
pub fn swap_bytes(tight: &[u8], frame: wgpu::TextureFormat, swap: wgpu::TextureFormat, paper_white: i32) -> Option<Vec<u8>> {
    let rgba8 = match present_route(frame, swap)? {
        PresentRoute::Copy => return Some(tight.to_vec()),
        PresentRoute::Reorder => tight.to_vec(),
        PresentRoute::Expose => preview_srgb8(tight, paper_white),
    };
    Some(match swap {
        wgpu::TextureFormat::Bgra8Unorm => rgba8.chunks_exact(4).flat_map(|t| [t[2], t[1], t[0], t[3]]).collect(),
        _ => rgba8,
    })
}

struct CachedBind {
    source: wgpu::Texture,
    _view: wgpu::TextureView,
    group: wgpu::BindGroup,
}

struct Gpu {
    pipeline: wgpu::RenderPipeline,
    bind_layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    cached_bind: Option<CachedBind>,
}

struct Targets {
    size: wgpu::Extent3d,
    /// `Rgba16Float` copy of the source when it cannot be sampled (a swap image).
    staging: wgpu::Texture,
    out: wgpu::Texture,
    out_view: wgpu::TextureView,
}

/// Converts an `Rgba16Float` frame to an `Rgba8Unorm` texture for capture copies. Nothing is created on
/// the GPU until the first `Rgba16Float` source (an SDR run never builds it).
#[derive(Default)]
pub struct ToRgba8 {
    gpu: Option<Gpu>,
    targets: Option<Targets>,
    written: Option<i32>,
}

fn params_bytes(paper_white: i32) -> [u8; 16] {
    let k = 80.0 / paper_white.max(1) as f32;
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&k.to_le_bytes());
    out
}

pub(crate) fn overwrite_load_op() -> wgpu::LoadOp<wgpu::Color> {
    // SAFETY: full-screen triangle draws cover every target pixel with blending disabled.
    wgpu::LoadOp::DontCare(unsafe { wgpu::LoadOpDontCare::enabled() })
}

impl Gpu {
    /// The capture pass (`fs` into `Rgba8Unorm`), or a present route's pass into the swap format.
    fn new(device: &wgpu::Device) -> Self {
        Self::with_target(device, wgpu::TextureFormat::Rgba8Unorm, "fs")
    }

    fn with_target(device: &wgpu::Device, format: wgpu::TextureFormat, entry: &'static str) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("op4 capture rgba8"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("op4 capture rgba8"),
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("op4 capture rgba8"), bind_group_layouts: &[Some(&bind_layout)], immediate_size: 0 });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("op4 capture rgba8"),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor { label: Some("op4 capture rgba8"), size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        Self { pipeline, bind_layout, params, cached_bind: None }
    }

    /// Reuses the view and bind group whenever the sampled source texture is unchanged,
    /// returning both the pipeline and cached bind group under a shared borrow.
    fn pipeline_and_bind(&mut self, device: &wgpu::Device, read: &wgpu::Texture, label: &str) -> (&wgpu::RenderPipeline, &wgpu::BindGroup) {
        let hit = self.cached_bind.as_ref().is_some_and(|cached| cached.source == *read);
        if !hit {
            let view = read.create_view(&wgpu::TextureViewDescriptor {
                mip_level_count: Some(1),
                base_array_layer: 0,
                array_layer_count: Some(1),
                dimension: Some(wgpu::TextureViewDimension::D2),
                ..Default::default()
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.bind_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: self.params.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
                ],
            });
            self.cached_bind = Some(CachedBind { source: read.clone(), _view: view, group });
        }
        (&self.pipeline, &self.cached_bind.as_ref().expect("cached bind set above").group)
    }
}

impl ToRgba8 {
    /// The texture to copy from: `src` itself unless it is `Rgba16Float`; then an `Rgba8Unorm` texture of
    /// the same size (usage COPY_SRC | TEXTURE_BINDING) that this call fills in `enc`. `src` needs
    /// TEXTURE_BINDING or COPY_SRC.
    pub fn rgba8<'a>(&'a mut self, device: &wgpu::Device, queue: &wgpu::Queue, enc: &mut wgpu::CommandEncoder, src: &'a wgpu::Texture) -> &'a wgpu::Texture {
        if src.format() != wgpu::TextureFormat::Rgba16Float || src.width() == 0 || src.height() == 0 {
            return src;
        }
        let gpu = self.gpu.get_or_insert_with(|| Gpu::new(device));
        let pw = paper_white();
        if self.written != Some(pw) {
            let bytes = params_bytes(pw);
            crate::frame_upload::write(queue, &gpu.params, 0, &bytes);
            self.written = Some(pw);
        }
        let size = wgpu::Extent3d { width: src.width(), height: src.height(), depth_or_array_layers: 1 };
        if self.targets.as_ref().is_none_or(|t| t.size != size) {
            let tex = |label, format, usage| device.create_texture(&wgpu::TextureDescriptor { label: Some(label), size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage, texture_binding_view_dimension: None, view_formats: &[] });
            let out = tex("op4 capture rgba8", wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING);
            let out_view = out.create_view(&Default::default());
            self.targets = Some(Targets {
                size,
                staging: tex("op4 capture linear copy", wgpu::TextureFormat::Rgba16Float, wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING),
                out,
                out_view,
            });
        }
        let t = self.targets.as_ref().expect("targets set above");
        let read = if src.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING) {
            src
        } else {
            enc.copy_texture_to_texture(src.as_image_copy(), t.staging.as_image_copy(), size);
            &t.staging
        };
        let (pipeline, bind) = gpu.pipeline_and_bind(device, read, "op4 capture rgba8");
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("op4 capture rgba8"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &t.out_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: overwrite_load_op(), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        &self.targets.as_ref().expect("targets set above").out
    }
}

/// The world frame into the swap image by its [`PresentRoute`] (`world_frame::Present` callback). Nothing is
/// created on the GPU for the copy route, so the SDR default costs what the plain copy cost.
#[derive(Default)]
pub struct FramePresenter {
    /// One pass per (swap format, entry point), built at the first frame that needs it.
    passes: Vec<(wgpu::TextureFormat, &'static str, Gpu)>,
    /// A sampleable copy of a frame without TEXTURE_BINDING.
    staging: Option<wgpu::Texture>,
    written: Vec<(wgpu::TextureFormat, i32)>,
}

impl FramePresenter {
    /// Records `frame` into `swap` and returns the route; `None` (nothing recorded) when the sizes differ or no route
    /// converts the formats. The draw routes clear and fully cover the swap image, so the UI loads over it as after
    /// the copy. `swap` needs COPY_DST for the copy and RENDER_ATTACHMENT for a draw (`display_hdr::host_present`).
    pub fn present(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, enc: &mut wgpu::CommandEncoder, frame: &wgpu::Texture, swap: &wgpu::Texture) -> Option<PresentRoute> {
        #[cfg(feature = "map-display")]
        if crate::final_direct::take(enc, swap) {
            return Some(PresentRoute::Copy);
        }
        if !present_extent_ok(frame.size(), swap.size()) {
            return None;
        }
        let route = present_route(frame.format(), swap.format())?;
        let size = frame.size();
        if route == PresentRoute::Copy {
            enc.copy_texture_to_texture(frame.as_image_copy(), swap.as_image_copy(), size);
            return Some(route);
        }
        let (format, entry) = (swap.format(), if route == PresentRoute::Expose { "fs" } else { "fs_same" });
        let at = match self.passes.iter().position(|(f, e, _)| *f == format && *e == entry) {
            Some(at) => at,
            None => {
                self.passes.push((format, entry, Gpu::with_target(device, format, entry)));
                self.passes.len() - 1
            }
        };
        let gpu = &mut self.passes[at].2;
        if route == PresentRoute::Expose {
            let pw = paper_white();
            if !self.written.contains(&(format, pw)) {
                let bytes = params_bytes(pw);
                crate::frame_upload::write(queue, &gpu.params, 0, &bytes);
                self.written.retain(|(f, _)| *f != format);
                self.written.push((format, pw));
            }
        }
        let read = if frame.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING) {
            frame
        } else {
            if self.staging.as_ref().is_none_or(|t| t.size() != size || t.format() != frame.format()) {
                self.staging = Some(device.create_texture(&wgpu::TextureDescriptor { label: Some("op4 present frame copy"), size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: frame.format(), usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING, texture_binding_view_dimension: None, view_formats: &[] }));
            }
            let staging = self.staging.as_ref().expect("staging set above");
            enc.copy_texture_to_texture(frame.as_image_copy(), staging.as_image_copy(), size);
            staging
        };
        let (pipeline, bind) = gpu.pipeline_and_bind(device, read, "op4 present");
        let swap_view = swap.create_view(&Default::default());
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("op4 present"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &swap_view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: overwrite_load_op(), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
        Some(route)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_parses_and_validates_with_both_entry_points() {
        let module = naga::front::wgsl::parse_str(SHADER).unwrap();
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
        for entry in ["fs", "fs_same"] {
            assert!(module.entry_points.iter().any(|e| e.name == entry), "{entry}");
        }
    }

    #[test]
    fn swap_bytes_follow_the_present_route() {
        // Tiny authored fixture: two texels per format, no game data.
        use wgpu::TextureFormat as F;
        let sdr = [10u8, 20, 30, 255, 200, 100, 0, 255];
        // Copy: unchanged bytes (the SDR default).
        assert_eq!(swap_bytes(&sdr, F::Rgba8Unorm, F::Rgba8Unorm, 200).unwrap(), sdr.to_vec());
        // Reorder: the same values in BGRA store order.
        assert_eq!(swap_bytes(&sdr, F::Rgba8Unorm, F::Bgra8Unorm, 200).unwrap(), vec![30, 20, 10, 255, 0, 100, 200, 255]);
        // Expose: the capture preview (2.5 x 80 / 200 = 1.0 -> 255; 1.0 x 0.4 -> 170; 0 -> 0), then the store order.
        let lin: Vec<u8> = [0x4100u16, 0x3c00, 0, 0x3c00].iter().flat_map(|h| h.to_le_bytes()).collect();
        assert_eq!(swap_bytes(&lin, F::Rgba16Float, F::Rgba8Unorm, 200).unwrap(), vec![255, 170, 0, 255]);
        assert_eq!(swap_bytes(&lin, F::Rgba16Float, F::Bgra8Unorm, 200).unwrap(), vec![0, 170, 255, 255]);
        assert_eq!(swap_bytes(&lin, F::Rgba16Float, F::Rgba16Float, 200).unwrap(), lin);
        // Refused: no route.
        assert_eq!(swap_bytes(&sdr, F::Rgba8Unorm, F::Rgb10a2Unorm, 200), None);
        assert_eq!(swap_bytes(&sdr, F::Rgba8Unorm, F::Rgba16Float, 200), None);
    }

    #[test]
    fn sdr_bytes_and_rows_unchanged() {
        assert_eq!(bytes_per_texel(wgpu::TextureFormat::Rgba8Unorm), 4);
        assert_eq!(bytes_per_texel(wgpu::TextureFormat::Rgba16Float), 8);
        assert_eq!(padded_row(100, wgpu::TextureFormat::Rgba8Unorm), 512);
        assert_eq!(padded_row(100, wgpu::TextureFormat::Rgba16Float), 1024);
        let mapped: Vec<u8> = (0..512u32 * 2).map(|i| i as u8).collect();
        let tight = pack_rows(&mapped, 100, 2, 512, 4);
        assert_eq!((tight.len(), tight[400], tight[401]), (800, 0, 1));
        let sdr = vec![1, 2, 3, 4];
        assert_eq!(rgba8_bytes(sdr.clone(), wgpu::TextureFormat::Rgba8Unorm, 200), Some(sdr));
        let px: Vec<u8> = [0x4100u16, 0x3c00, 0, 0x3c00].iter().flat_map(|h| h.to_le_bytes()).collect();
        assert_eq!(rgba8_bytes(px, wgpu::TextureFormat::Rgba16Float, 200), Some(vec![255, 170, 0, 255]));
        assert_eq!(rgba8_bytes(vec![0; 4], wgpu::TextureFormat::Bgra8Unorm, 200), None);
    }

    #[test]
    fn params_bytes_pack_paper_white_scale_without_allocation() {
        let b = params_bytes(200);
        assert_eq!(f32::from_le_bytes(b[0..4].try_into().unwrap()), 0.4f32);
        assert_eq!(&b[4..], &[0u8; 12]);
        let clamped = params_bytes(0);
        assert_eq!(f32::from_le_bytes(clamped[0..4].try_into().unwrap()), 80.0f32);
    }
}
