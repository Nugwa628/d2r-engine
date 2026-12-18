//! GPU presentation pass (`LegacyBlitPass`) uploading the `640x480` / `800x600` classic
//! RGBA framebuffer to a dynamic `wgpu::Texture` and presenting it pillarboxed (4:3) or
//! widescreen-fit onto the swapchain respecting `display.legacy_emulation`.

use crate::renderer::LegacyResolution;
use bytemuck::{Pod, Zeroable};

/// Classic emulation presentation filter (`display.legacy_emulation`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyEmulation {
    /// Crisp nearest-neighbor presentation (`"none"`).
    None,
    /// Smooth bilinear filtering with warm 3dfx Glide gamma lift (`"glide"`).
    Glide,
    /// Sharp pixel-edge bilinear filtering (`"glide-resurrected"`).
    GlideResurrected,
    /// Crisp GDI nearest-neighbor presentation (`"gdi"`).
    Gdi,
}

impl LegacyEmulation {
    /// Parses `d2r_options::display::ids::LEGACY_EMULATION` word values.
    pub fn from_option_str(word: &str) -> Self {
        match word {
            "none" => Self::None,
            "glide" => Self::Glide,
            "glide-resurrected" => Self::GlideResurrected,
            "gdi" => Self::Gdi,
            _ => Self::Glide,
        }
    }

    #[inline]
    pub const fn shader_mode(self) -> u32 {
        match self {
            Self::None => 0,
            Self::Glide => 1,
            Self::GlideResurrected => 2,
            Self::Gdi => 3,
        }
    }
}

/// Swapchain aspect presentation mode for the classic framebuffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyAspectMode {
    /// Classic centered 4:3 image with black pillarbox/letterbox bars.
    Pillarbox4x3,
    /// Aspect-clamped (4:3..=16:9) widened viewport presented without stretching.
    WidescreenFit,
}

impl LegacyAspectMode {
    /// Parses a case-insensitive `D2R_LEGACY_ASPECT` string into an aspect mode.
    pub fn parse_env_value(s: &str) -> Option<Self> {
        d2r_options::display::parse_legacy_aspect_env(s).map(|widescreen| {
            if widescreen {
                Self::WidescreenFit
            } else {
                Self::Pillarbox4x3
            }
        })
    }

    /// Reads `D2R_LEGACY_ASPECT` from the process environment if set and valid.
    pub fn from_env() -> Option<Self> {
        std::env::var(d2r_options::display::LEGACY_ASPECT_ENV)
            .ok()
            .as_deref()
            .and_then(Self::parse_env_value)
    }

    /// Resolves the active aspect mode, preferring `D2R_LEGACY_ASPECT` over `widescreen`.
    pub fn resolve(widescreen: bool) -> Self {
        Self::from_env().unwrap_or(if widescreen {
            Self::WidescreenFit
        } else {
            Self::Pillarbox4x3
        })
    }
}

/// Uniform block uploaded to the legacy presentation shader.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct LegacyBlitUniforms {
    /// Scale transforming swapchain UV `[0, 1]` into source texture UV.
    pub uv_scale: [f32; 2],
    /// Offset transforming swapchain UV `[0, 1]` into source texture UV.
    pub uv_offset: [f32; 2],
    /// Source classic texture dimensions `(width, height)`.
    pub tex_size: [f32; 2],
    /// Emulation mode selector (`0=none, 1=glide, 2=glide-resurrected, 3=gdi`).
    pub emulation_mode: u32,
    pub _pad: u32,
}

/// Computes `(uv_scale, uv_offset)` mapping full-screen swapchain UVs `(0..1, 0..1)`
/// into source texture UVs `(0..1, 0..1)` for pillarboxed 4:3 or widescreen-fit presentation.
///
/// Any pixel whose transformed UV falls outside `[0, 1]^2` renders solid black pillarbox bars.
pub fn compute_present_uv(
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    _aspect: LegacyAspectMode,
) -> ([f32; 2], [f32; 2]) {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return ([1.0, 1.0], [0.0, 0.0]);
    }
    let src_aspect = (src_w as f32) / (src_h as f32);
    let dst_aspect = (dst_w as f32) / (dst_h as f32);
    if (dst_aspect - src_aspect).abs() < 1e-4 {
        return ([1.0, 1.0], [0.0, 0.0]);
    }
    if dst_aspect > src_aspect {
        // Wider swapchain (e.g. 16:9 displaying 4:3): black bars left & right.
        let scale_x = dst_aspect / src_aspect;
        let offset_x = 0.5 * (1.0 - scale_x);
        ([scale_x, 1.0], [offset_x, 0.0])
    } else {
        // Taller swapchain: black bars top & bottom.
        let scale_y = src_aspect / dst_aspect;
        let offset_y = 0.5 * (1.0 - scale_y);
        ([1.0, scale_y], [0.0, offset_y])
    }
}

/// Returns the presented swapchain rectangle `[x, y, w, h]` matching [`compute_present_uv`].
pub fn compute_present_rect(
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    aspect: LegacyAspectMode,
) -> [f32; 4] {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return [0.0; 4];
    }
    let (uv_scale, uv_offset) = compute_present_uv(src_w, src_h, dst_w, dst_h, aspect);
    let dw = dst_w as f32;
    let dh = dst_h as f32;
    let x0 = if uv_scale[0].abs() > 1e-6 {
        (-uv_offset[0] / uv_scale[0]) * dw
    } else {
        0.0
    };
    let x1 = if uv_scale[0].abs() > 1e-6 {
        ((1.0 - uv_offset[0]) / uv_scale[0]) * dw
    } else {
        dw
    };
    let y0 = if uv_scale[1].abs() > 1e-6 {
        (-uv_offset[1] / uv_scale[1]) * dh
    } else {
        0.0
    };
    let y1 = if uv_scale[1].abs() > 1e-6 {
        ((1.0 - uv_offset[1]) / uv_scale[1]) * dh
    } else {
        dh
    };
    [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
}

/// WGSL fullscreen presentation shader supporting crisp nearest, warm 3dfx Glide bilinear,
/// sharp-bilinear Glide Resurrected, and GDI modes with exact black pillarbox clipping.
pub const LEGACY_BLIT_WGSL: &str = r#"
struct Uniforms {
    uv_scale: vec2<f32>,
    uv_offset: vec2<f32>,
    tex_size: vec2<f32>,
    emulation_mode: u32,
    _pad: u32,
};

@group(0) @binding(0) var legacy_tex: texture_2d<f32>;
@group(0) @binding(1) var sampler_nearest: sampler;
@group(0) @binding(2) var sampler_linear: sampler;
@group(0) @binding(3) var<uniform> u: Uniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    // Fullscreen triangle covering NDC [-1, 1]^2.
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    var uv = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 2.0),
        vec2<f32>(2.0, 0.0),
        vec2<f32>(0.0, 0.0),
    );
    var out: VsOut;
    out.pos = vec4<f32>(pos[vid], 0.0, 1.0);
    out.uv = uv[vid];
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let suv = in.uv * u.uv_scale + u.uv_offset;
    let in_bounds = suv.x >= 0.0 && suv.x <= 1.0 && suv.y >= 0.0 && suv.y <= 1.0;

    // Sample in uniform control flow for derivative/filter validity.
    let c_nearest = textureSample(legacy_tex, sampler_nearest, clamp(suv, vec2<f32>(0.0), vec2<f32>(1.0)));
    let c_linear = textureSample(legacy_tex, sampler_linear, clamp(suv, vec2<f32>(0.0), vec2<f32>(1.0)));

    // Sharp bilinear coordinate for glide-resurrected: preserves crisp pixel interiors
    // while anti-aliasing only the sub-pixel transition across texel boundaries.
    let texel = suv * u.tex_size;
    let texel_floor = floor(texel);
    let frac = texel - texel_floor;
    let pixel_rate = max(fwidth(texel), vec2<f32>(1e-4));
    let sharp_frac = clamp((frac - 0.5) / pixel_rate + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
    let sharp_uv = clamp((texel_floor + sharp_frac) / u.tex_size, vec2<f32>(0.0), vec2<f32>(1.0));
    let c_sharp = textureSample(legacy_tex, sampler_linear, sharp_uv);

    if (!in_bounds) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }

    if (u.emulation_mode == 1u) {
        // 3dfx Glide: smooth bilinear with warm Voodoo gamma curve.
        let rgb = pow(max(c_linear.rgb, vec3<f32>(0.0)), vec3<f32>(0.92, 0.94, 0.98));
        return vec4<f32>(rgb, 1.0);
    } else if (u.emulation_mode == 2u) {
        // Glide Resurrected: crisp sharp-bilinear presentation.
        return vec4<f32>(c_sharp.rgb, 1.0);
    } else {
        // None / GDI: pixel-exact nearest presentation.
        return vec4<f32>(c_nearest.rgb, 1.0);
    }
}
"#;

/// `wgpu` presentation pass uploading and presenting classic 2D software frames.
pub struct LegacyBlitPass {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler_nearest: wgpu::Sampler,
    sampler_linear: wgpu::Sampler,
    uniform_buf: wgpu::Buffer,
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    tex_format: wgpu::TextureFormat,
    tex_width: u32,
    tex_height: u32,
}

impl LegacyBlitPass {
    /// Creates the `wgpu` pipeline and initial dynamic RGBA8 texture for `initial_resolution`.
    pub fn new(
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        initial_resolution: LegacyResolution,
    ) -> Self {
        Self::new_with_size(device, target_format, initial_resolution.dimensions())
    }

    /// Creates the `wgpu` pipeline and initial dynamic RGBA8 texture for an explicit `(width, height)`.
    pub fn new_with_size(
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        initial_size: (u32, u32),
    ) -> Self {
        let (tex_width, tex_height) = (initial_size.0.max(1), initial_size.1.max(1));

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("d2r-legacy-blit-shader"),
            source: wgpu::ShaderSource::Wgsl(LEGACY_BLIT_WGSL.into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("d2r-legacy-blit-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("d2r-legacy-blit-layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("d2r-legacy-blit-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let sampler_nearest = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("d2r-legacy-sampler-nearest"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let sampler_linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("d2r-legacy-sampler-linear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("d2r-legacy-blit-uniforms"),
            size: std::mem::size_of::<LegacyBlitUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let tex_format = if target_format.is_srgb() {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };

        let (texture, bind_group) = Self::create_texture_and_bg(
            device,
            &bind_group_layout,
            &sampler_nearest,
            &sampler_linear,
            &uniform_buf,
            tex_format,
            tex_width,
            tex_height,
        );

        Self {
            pipeline,
            bind_group_layout,
            sampler_nearest,
            sampler_linear,
            uniform_buf,
            texture,
            bind_group,
            tex_format,
            tex_width,
            tex_height,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn create_texture_and_bg(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler_nearest: &wgpu::Sampler,
        sampler_linear: &wgpu::Sampler,
        uniform_buf: &wgpu::Buffer,
        tex_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> (wgpu::Texture, wgpu::BindGroup) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("d2r-legacy-framebuffer"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: tex_format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("d2r-legacy-blit-bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler_nearest),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler_linear),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: uniform_buf.as_entire_binding(),
                },
            ],
        });
        (texture, bind_group)
    }

    /// Uploads a classic RGBA8 frame (`width * height * 4` bytes) to the dynamic GPU texture,
    /// recreating the texture cleanly whenever resolution changes (`640x480` <-> `800x600`).
    pub fn upload_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) {
        assert_eq!(
            rgba.len(),
            (width as usize) * (height as usize) * 4,
            "legacy RGBA buffer length mismatch"
        );
        if width == 0 || height == 0 {
            return;
        }
        if self.tex_width != width || self.tex_height != height {
            let (texture, bind_group) = Self::create_texture_and_bg(
                device,
                &self.bind_group_layout,
                &self.sampler_nearest,
                &self.sampler_linear,
                &self.uniform_buf,
                self.tex_format,
                width,
                height,
            );
            self.texture = texture;
            self.bind_group = bind_group;
            self.tex_width = width;
            self.tex_height = height;
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Updates presentation uniforms and draws the fullscreen legacy blit onto `render_pass`.
    pub fn draw<'a>(
        &'a self,
        queue: &wgpu::Queue,
        render_pass: &mut wgpu::RenderPass<'a>,
        viewport_size: (u32, u32),
        emulation: LegacyEmulation,
        aspect: LegacyAspectMode,
    ) {
        let (uv_scale, uv_offset) = compute_present_uv(
            self.tex_width,
            self.tex_height,
            viewport_size.0,
            viewport_size.1,
            aspect,
        );
        let uniforms = LegacyBlitUniforms {
            uv_scale,
            uv_offset,
            tex_size: [self.tex_width as f32, self.tex_height as f32],
            emulation_mode: emulation.shader_mode(),
            _pad: 0,
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));
        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(0, &self.bind_group, &[]);
        render_pass.draw(0..3, 0..1);
    }

    /// Current GPU texture dimensions `(width, height)`.
    pub fn texture_dimensions(&self) -> (u32, u32) {
        (self.tex_width, self.tex_height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_aspect_mode_parse_env_value() {
        for s in [
            "4x3",
            "4:3",
            "pillarbox",
            "pillarbox4x3",
            "off",
            "false",
            "0",
            " 4X3 ",
            " PILLARBOX4X3\t",
            "False",
        ] {
            assert_eq!(
                LegacyAspectMode::parse_env_value(s),
                Some(LegacyAspectMode::Pillarbox4x3),
                "expected Pillarbox4x3 for {s:?}"
            );
        }
        for s in [
            "widescreen",
            "fit",
            "16x9",
            "16:9",
            "stretch",
            "on",
            "true",
            "1",
            " 16:9 ",
            "WideScreen",
            "TRUE",
        ] {
            assert_eq!(
                LegacyAspectMode::parse_env_value(s),
                Some(LegacyAspectMode::WidescreenFit),
                "expected WidescreenFit for {s:?}"
            );
        }
        for s in ["", "   ", "auto", "21:9", "4:4", "2", "yes", "no"] {
            assert_eq!(
                LegacyAspectMode::parse_env_value(s),
                None,
                "expected None for {s:?}"
            );
        }
    }

    #[test]
    fn compute_present_rect_preserves_aspect_across_modes_and_ratios() {
        let r_pillar = compute_present_rect(800, 600, 1920, 1080, LegacyAspectMode::Pillarbox4x3);
        assert!((r_pillar[0] - 240.0).abs() < 1e-3);
        assert!(r_pillar[1].abs() < 1e-3);
        assert!((r_pillar[2] - 1440.0).abs() < 1e-3);
        assert!((r_pillar[3] - 1080.0).abs() < 1e-3);

        let r_4x3_wide_mode =
            compute_present_rect(800, 600, 1920, 1080, LegacyAspectMode::WidescreenFit);
        assert_eq!(r_4x3_wide_mode, r_pillar);

        let r_letter = compute_present_rect(800, 600, 800, 900, LegacyAspectMode::Pillarbox4x3);
        assert!(r_letter[0].abs() < 1e-3);
        assert!((r_letter[1] - 150.0).abs() < 1e-3);
        assert!((r_letter[2] - 800.0).abs() < 1e-3);
        assert!((r_letter[3] - 600.0).abs() < 1e-3);

        let cases = [
            ((1066, 600), (1920, 1080), LegacyAspectMode::WidescreenFit),
            ((853, 480), (1920, 1080), LegacyAspectMode::WidescreenFit),
            ((960, 600), (1920, 1200), LegacyAspectMode::WidescreenFit),
            ((1066, 600), (2560, 1080), LegacyAspectMode::WidescreenFit),
            ((1066, 600), (3840, 1080), LegacyAspectMode::WidescreenFit),
            ((1066, 600), (800, 900), LegacyAspectMode::WidescreenFit),
            ((800, 600), (2560, 1080), LegacyAspectMode::Pillarbox4x3),
        ];
        for ((sw, sh), (dw, dh), mode) in cases {
            let r = compute_present_rect(sw, sh, dw, dh, mode);
            let src_aspect = sw as f32 / sh as f32;
            let rect_aspect = r[2] / r[3];
            assert!(
                (rect_aspect - src_aspect).abs() < 1e-4,
                "aspect mismatch for {sw}x{sh} -> {dw}x{dh} ({mode:?}): rect={r:?}"
            );
            assert!((r[0] + r[2] * 0.5 - dw as f32 * 0.5).abs() < 1e-3);
            assert!((r[1] + r[3] * 0.5 - dh as f32 * 0.5).abs() < 1e-3);
        }

        let r_ultra = compute_present_rect(1066, 600, 2560, 1080, LegacyAspectMode::WidescreenFit);
        assert!(r_ultra[0] > 300.0 && r_ultra[1].abs() < 1e-3);
        assert!((r_ultra[2] - 1080.0 * (1066.0 / 600.0)).abs() < 1e-2);
        assert!((r_ultra[3] - 1080.0).abs() < 1e-3);

        let r_16x10 = compute_present_rect(960, 600, 1920, 1200, LegacyAspectMode::WidescreenFit);
        assert_eq!(r_16x10, [0.0, 0.0, 1920.0, 1200.0]);

        assert_eq!(
            compute_present_rect(0, 600, 1920, 1080, LegacyAspectMode::Pillarbox4x3),
            [0.0; 4]
        );
    }
}
