//! GPU presentation pass (`LegacyBlitPass`) resolving the indexed classic framebuffer,
//! `pal.pl2` 32-level light LUT, gamma/contrast curve, colored radial lights, and emulation filter.

use crate::palette::{Pl2, PL2_LIGHT_LEVELS};
use crate::renderer::LegacyResolution;
use bytemuck::{Pod, Zeroable};

/// Classic emulation presentation filter (`display.legacy_emulation`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyEmulation {
    None,
    Glide,
    GlideResurrected,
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

pub const LEGACY_BLIT_FLAG_COMPUTE_TINT: u32 = 1 << 0;
pub const LEGACY_BLIT_FLAG_HAS_FULL_BRIGHT: u32 = 1 << 1;
pub const LEGACY_BLIT_FLAG_TARGET_SRGB: u32 = 1 << 2;

const INITIAL_LIGHT_CAPACITY: usize = 64;

/// GPU-ready screen-space radial light record uploaded to the legacy blit storage buffer.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuLegacyLight {
    /// `[center_x, center_y, radius_x, inv_radius_x]` in classic framebuffer pixel space.
    pub pos_radius: [f32; 4],
    /// `[chroma_r, chroma_g, chroma_b, intensity]` with unit-luminance normalized chroma.
    pub chroma_intensity: [f32; 4],
}

/// Per-frame GPU radial lighting inputs produced by `LegacyRenderer::render_tile_map_indexed`.
#[derive(Clone, Copy, Debug)]
pub struct LegacyGpuLighting<'a> {
    pub ambient_light: u8,
    pub ambient_tint_weight: f32,
    pub ambient_tint_chroma: [f32; 3],
    pub light_step: u32,
    pub compute_tint: bool,
    pub lights: &'a [GpuLegacyLight],
}

/// Borrowed indexed classic framebuffer and GPU lighting state ready for [`LegacyBlitPass`].
#[derive(Clone, Copy, Debug)]
pub struct LegacyIndexedFrame<'a> {
    pub width: u32,
    pub height: u32,
    pub indexed: &'a [u8],
    pub full_bright_bits: &'a [u32],
    pub has_full_bright_pixels: bool,
    pub gamma_lut: &'a [u8; 256],
    pub gamma: i64,
    pub contrast: i64,
    pub lighting: LegacyGpuLighting<'a>,
}

/// Uniform block uploaded to the legacy presentation and GPU lighting shader.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct LegacyBlitUniforms {
    pub uv_scale: [f32; 2],
    pub uv_offset: [f32; 2],
    pub tex_size: [f32; 2],
    pub tex_width: u32,
    pub tex_height: u32,
    pub emulation_mode: u32,
    pub ambient_light: f32,
    pub ambient_tint_weight: f32,
    pub light_step: u32,
    pub light_count: u32,
    pub flags: u32,
    pub _pad: [u32; 2],
    pub ambient_tint_chroma: [f32; 4],
}

/// Builds the compact `256x32` RGBA8 palette LUT combining `pal.pl2` light levels and gamma/contrast.
pub fn build_palette_lut_rgba(pl2: &Pl2, gamma_lut: &[u8; 256]) -> Vec<u8> {
    let rgba_table = pl2.base_palette.to_rgba_table(gamma_lut);
    let mut out = vec![0u8; 256 * PL2_LIGHT_LEVELS * 4];
    for lvl in 0..PL2_LIGHT_LEVELS {
        let row = &pl2.light_level_variations[lvl];
        let row_off = lvl * 256 * 4;
        for idx in 0..256usize {
            let lit = row[idx] as usize;
            let dst = row_off + idx * 4;
            out[dst..dst + 4].copy_from_slice(&rgba_table[lit]);
        }
    }
    out
}

/// Computes `(uv_scale, uv_offset)` mapping full-screen swapchain UVs `(0..1, 0..1)`
/// into source texture UVs `(0..1, 0..1)` for pillarboxed 4:3 or widescreen-fit presentation.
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
        let scale_x = dst_aspect / src_aspect;
        let offset_x = 0.5 * (1.0 - scale_x);
        ([scale_x, 1.0], [offset_x, 0.0])
    } else {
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

/// WGSL fullscreen shader resolving `R8Uint` indexed pixels + `256x32` `pal.pl2` LUT + radial
/// colored lights and emulation filtering (`none`, `glide`, `glide-resurrected`, `gdi`).
pub const LEGACY_BLIT_WGSL: &str = r#"
const FLAG_COMPUTE_TINT: u32 = 1u;
const FLAG_HAS_FULL_BRIGHT: u32 = 2u;
const FLAG_TARGET_SRGB: u32 = 4u;

struct Uniforms {
    uv_scale: vec2<f32>,
    uv_offset: vec2<f32>,
    tex_size: vec2<f32>,
    tex_width: u32,
    tex_height: u32,
    emulation_mode: u32,
    ambient_light: f32,
    ambient_tint_weight: f32,
    light_step: u32,
    light_count: u32,
    flags: u32,
    _pad0: u32,
    _pad1: u32,
    ambient_tint_chroma: vec4<f32>,
};

struct GpuLight {
    pos_radius: vec4<f32>,
    chroma_intensity: vec4<f32>,
};

@group(0) @binding(0) var indexed_tex: texture_2d<u32>;
@group(0) @binding(1) var pal_lut_tex: texture_2d<f32>;
@group(0) @binding(2) var<uniform> u: Uniforms;
@group(0) @binding(3) var<storage, read> lights: array<GpuLight>;
@group(0) @binding(4) var<storage, read> full_bright_bits: array<u32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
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

fn srgb_to_linear_channel(c: f32) -> f32 {
    if (c <= 0.04045) {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn srgb_to_linear(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        srgb_to_linear_channel(rgb.r),
        srgb_to_linear_channel(rgb.g),
        srgb_to_linear_channel(rgb.b),
    );
}

fn resolve_texel(px: vec2<i32>) -> vec3<f32> {
    let idx = textureLoad(indexed_tex, px, 0).r;
    let px_idx = u32(px.y) * u.tex_width + u32(px.x);
    let is_full_bright = (u.flags & FLAG_HAS_FULL_BRIGHT) != 0u
        && ((full_bright_bits[px_idx >> 5u] >> (px_idx & 31u)) & 1u) != 0u;

    var rgb: vec3<f32>;
    if (is_full_bright) {
        rgb = textureLoad(pal_lut_tex, vec2<i32>(i32(idx), 31), 0).rgb;
    } else {
        let compute_tint = (u.flags & FLAG_COMPUTE_TINT) != 0u;
        var light_acc = u.ambient_light;
        var tint_acc = vec3<f32>(0.0);
        var tint_weight = 0.0;
        if (u.light_count > 0u) {
            let step = max(u.light_step, 1u);
            let bx0 = (u32(px.x) / step) * step;
            let by0 = (u32(px.y) / step) * step;
            let sx = f32(bx0) + f32(step) * 0.5;
            let sy = f32(by0) + f32(step) * 0.5;
            for (var i = 0u; i < u.light_count; i = i + 1u) {
                let l = lights[i];
                let dx = sx - l.pos_radius.x;
                let dy = (sy - l.pos_radius.y) * 2.0;
                let dist_sq = dx * dx + dy * dy;
                let r = l.pos_radius.z;
                if (dist_sq < r * r) {
                    let t = 1.0 - sqrt(dist_sq) * l.pos_radius.w;
                    let falloff = t * t * (3.0 - 2.0 * t);
                    let weight = falloff * l.chroma_intensity.w;
                    light_acc = min(light_acc + weight * 31.0, 31.0);
                    if (compute_tint) {
                        tint_acc = tint_acc + l.chroma_intensity.xyz * weight;
                        tint_weight = tint_weight + weight;
                    }
                }
            }
        }
        // Round half away from zero to match Rust f32::round on non-negative values.
        let light_lvl = i32(clamp(floor(light_acc + 0.5), 0.0, 31.0));
        rgb = textureLoad(pal_lut_tex, vec2<i32>(i32(idx), light_lvl), 0).rgb;
        if (compute_tint && idx != 0u) {
            if (tint_weight > 0.0) {
                let inv_w = 1.0 / (u.ambient_tint_weight + tint_weight);
                rgb = clamp(
                    rgb * ((u.ambient_tint_chroma.xyz * u.ambient_tint_weight + tint_acc) * inv_w),
                    vec3<f32>(0.0),
                    vec3<f32>(1.0),
                );
            } else {
                rgb = clamp(
                    rgb * u.ambient_tint_chroma.xyz,
                    vec3<f32>(0.0),
                    vec3<f32>(1.0),
                );
            }
        }
    }

    if ((u.flags & FLAG_TARGET_SRGB) != 0u) {
        return srgb_to_linear(rgb);
    }
    return rgb;
}

fn sample_nearest(uv: vec2<f32>) -> vec3<f32> {
    let clamped_uv = clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0));
    let tex_max = vec2<i32>(i32(u.tex_width) - 1, i32(u.tex_height) - 1);
    let px = clamp(vec2<i32>(floor(clamped_uv * u.tex_size)), vec2<i32>(0), tex_max);
    return resolve_texel(px);
}

fn sample_bilinear(uv: vec2<f32>) -> vec3<f32> {
    let clamped_uv = clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0));
    let coord = clamped_uv * u.tex_size - vec2<f32>(0.5);
    let base = vec2<i32>(floor(coord));
    let f = coord - vec2<f32>(base);
    let tex_max = vec2<i32>(i32(u.tex_width) - 1, i32(u.tex_height) - 1);
    let p00 = clamp(base, vec2<i32>(0), tex_max);
    let p10 = clamp(base + vec2<i32>(1, 0), vec2<i32>(0), tex_max);
    let p01 = clamp(base + vec2<i32>(0, 1), vec2<i32>(0), tex_max);
    let p11 = clamp(base + vec2<i32>(1, 1), vec2<i32>(0), tex_max);

    let c00 = resolve_texel(p00);
    let need_x = p10.x != p00.x && f.x > 1e-5;
    let need_y = p01.y != p00.y && f.y > 1e-5;
    if (!need_x && !need_y) {
        return c00;
    }
    var top = c00;
    if (need_x) {
        top = mix(c00, resolve_texel(p10), f.x);
    }
    if (!need_y) {
        return top;
    }
    let c01 = resolve_texel(p01);
    var bot = c01;
    if (need_x) {
        bot = mix(c01, resolve_texel(p11), f.x);
    }
    return mix(top, bot, f.y);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let suv = in.uv * u.uv_scale + u.uv_offset;
    let texel = suv * u.tex_size;
    // Evaluate fwidth in uniform control flow before bounds/mode branches.
    let pixel_rate = max(fwidth(texel), vec2<f32>(1e-4));

    if (suv.x < 0.0 || suv.x > 1.0 || suv.y < 0.0 || suv.y > 1.0) {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }

    if (u.emulation_mode == 1u) {
        let c_linear = sample_bilinear(suv);
        let safe_rgb = max(c_linear, vec3<f32>(1e-6));
        let rgb = select(
            pow(safe_rgb, vec3<f32>(0.92, 0.94, 0.98)),
            vec3<f32>(0.0),
            c_linear <= vec3<f32>(0.0),
        );
        return vec4<f32>(rgb, 1.0);
    } else if (u.emulation_mode == 2u) {
        let texel_floor = floor(texel);
        let frac = texel - texel_floor;
        let sharp_frac = clamp((frac - 0.5) / pixel_rate + 0.5, vec2<f32>(0.0), vec2<f32>(1.0));
        let sharp_uv = clamp((texel_floor + sharp_frac) / u.tex_size, vec2<f32>(0.0), vec2<f32>(1.0));
        return vec4<f32>(sample_bilinear(sharp_uv), 1.0);
    } else {
        return vec4<f32>(sample_nearest(suv), 1.0);
    }
}
"#;

/// Reference CPU evaluator mirroring `LEGACY_BLIT_WGSL::resolve_texel` and emulation modes for parity testing.
pub fn eval_gpu_resolve_texel(
    indexed: &[u8],
    full_bright_bits: &[u32],
    has_full_bright: bool,
    pal_lut_rgba: &[u8],
    width: u32,
    height: u32,
    lighting: &LegacyGpuLighting<'_>,
    px: u32,
    py: u32,
) -> [u8; 4] {
    let x = px.min(width.saturating_sub(1));
    let y = py.min(height.saturating_sub(1));
    let px_idx = (y as usize) * (width as usize) + (x as usize);
    let idx = indexed[px_idx];
    let is_full_bright = has_full_bright
        && full_bright_bits
            .get(px_idx >> 5)
            .is_some_and(|&w| ((w >> (px_idx & 31)) & 1) != 0);

    let mut rgb = if is_full_bright {
        let off = (31 * 256 + idx as usize) * 4;
        [
            f32::from(pal_lut_rgba[off]) / 255.0,
            f32::from(pal_lut_rgba[off + 1]) / 255.0,
            f32::from(pal_lut_rgba[off + 2]) / 255.0,
        ]
    } else {
        let mut light_acc = f32::from(lighting.ambient_light.min((PL2_LIGHT_LEVELS - 1) as u8));
        let mut tint_acc = [0.0f32; 3];
        let mut tint_weight = 0.0f32;
        if !lighting.lights.is_empty() {
            let step = lighting.light_step.max(1);
            let bx0 = (x / step) * step;
            let by0 = (y / step) * step;
            let sx = bx0 as f32 + (step as f32) * 0.5;
            let sy = by0 as f32 + (step as f32) * 0.5;
            for l in lighting.lights {
                let dx = sx - l.pos_radius[0];
                let dy = (sy - l.pos_radius[1]) * 2.0;
                let dist_sq = dx * dx + dy * dy;
                let r = l.pos_radius[2];
                if dist_sq < r * r {
                    let t = 1.0 - dist_sq.sqrt() * l.pos_radius[3];
                    let falloff = t * t * (3.0 - 2.0 * t);
                    let weight = falloff * l.chroma_intensity[3];
                    light_acc = (light_acc + weight * 31.0).min(31.0);
                    if lighting.compute_tint {
                        tint_acc[0] += l.chroma_intensity[0] * weight;
                        tint_acc[1] += l.chroma_intensity[1] * weight;
                        tint_acc[2] += l.chroma_intensity[2] * weight;
                        tint_weight += weight;
                    }
                }
            }
        }
        let light_lvl = (light_acc + 0.5).floor().clamp(0.0, 31.0) as usize;
        let off = (light_lvl * 256 + idx as usize) * 4;
        let mut c = [
            f32::from(pal_lut_rgba[off]) / 255.0,
            f32::from(pal_lut_rgba[off + 1]) / 255.0,
            f32::from(pal_lut_rgba[off + 2]) / 255.0,
        ];
        if lighting.compute_tint && idx != 0 {
            let [ar, ag, ab] = lighting.ambient_tint_chroma;
            if tint_weight > 0.0 {
                let inv_w = 1.0 / (lighting.ambient_tint_weight + tint_weight);
                c[0] = (c[0] * ((ar * lighting.ambient_tint_weight + tint_acc[0]) * inv_w))
                    .clamp(0.0, 1.0);
                c[1] = (c[1] * ((ag * lighting.ambient_tint_weight + tint_acc[1]) * inv_w))
                    .clamp(0.0, 1.0);
                c[2] = (c[2] * ((ab * lighting.ambient_tint_weight + tint_acc[2]) * inv_w))
                    .clamp(0.0, 1.0);
            } else {
                c[0] = (c[0] * ar).clamp(0.0, 1.0);
                c[1] = (c[1] * ag).clamp(0.0, 1.0);
                c[2] = (c[2] * ab).clamp(0.0, 1.0);
            }
        }
        c
    };

    for ch in &mut rgb {
        *ch = (*ch * 255.0).round().clamp(0.0, 255.0);
    }
    [rgb[0] as u8, rgb[1] as u8, rgb[2] as u8, 255]
}

/// Applies the `LegacyEmulation` transfer curve to an unorm RGB triplet `[0.0..=1.0]`.
pub fn apply_emulation_curve(rgb: [f32; 3], emulation: LegacyEmulation) -> [f32; 3] {
    match emulation {
        LegacyEmulation::Glide => [
            if rgb[0] <= 0.0 { 0.0 } else { rgb[0].powf(0.92) },
            if rgb[1] <= 0.0 { 0.0 } else { rgb[1].powf(0.94) },
            if rgb[2] <= 0.0 { 0.0 } else { rgb[2].powf(0.98) },
        ],
        LegacyEmulation::None | LegacyEmulation::GlideResurrected | LegacyEmulation::Gdi => rgb,
    }
}

/// `wgpu` presentation pass uploading `R8Uint` indexed classic frames, a `256x32` `pal.pl2` + gamma LUT,
/// and the visible radial light list, resolving lighting and palette lookup in the fragment shader.
pub struct LegacyBlitPass {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    indexed_tex: wgpu::Texture,
    pal_lut_tex: wgpu::Texture,
    lights_buf: wgpu::Buffer,
    lights_capacity: usize,
    full_bright_buf: wgpu::Buffer,
    full_bright_words: usize,
    bind_group: wgpu::BindGroup,
    target_is_srgb: bool,
    tex_width: u32,
    tex_height: u32,
    cached_lut_key: Option<(u64, i64, i64)>,
    ambient_light: f32,
    ambient_tint_weight: f32,
    ambient_tint_chroma: [f32; 3],
    light_step: u32,
    light_count: u32,
    compute_tint: bool,
    has_full_bright: bool,
}

impl LegacyBlitPass {
    /// Creates the `wgpu` pipeline, `256x32` palette LUT texture, and initial `R8Uint` framebuffer.
    pub fn new(
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        initial_resolution: LegacyResolution,
    ) -> Self {
        Self::new_with_size(device, target_format, initial_resolution.dimensions())
    }

    /// Creates the `wgpu` pipeline, `256x32` palette LUT texture, and initial `R8Uint` framebuffer for an explicit `(width, height)`.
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
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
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

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("d2r-legacy-blit-uniforms"),
            size: std::mem::size_of::<LegacyBlitUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let pal_lut_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("d2r-legacy-pal-lut"),
            size: wgpu::Extent3d {
                width: 256,
                height: PL2_LIGHT_LEVELS as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });

        let lights_capacity = INITIAL_LIGHT_CAPACITY;
        let lights_buf = Self::create_lights_buffer(device, lights_capacity);
        let indexed_tex = Self::create_indexed_texture(device, tex_width, tex_height);
        let full_bright_words = ((tex_width as usize) * (tex_height as usize)).div_ceil(32).max(1);
        let full_bright_buf = Self::create_full_bright_buffer(device, full_bright_words);
        let bind_group = Self::create_bind_group(
            device,
            &bind_group_layout,
            &indexed_tex,
            &pal_lut_tex,
            &uniform_buf,
            &lights_buf,
            &full_bright_buf,
        );

        Self {
            pipeline,
            bind_group_layout,
            uniform_buf,
            indexed_tex,
            pal_lut_tex,
            lights_buf,
            lights_capacity,
            full_bright_buf,
            full_bright_words,
            bind_group,
            target_is_srgb: target_format.has_srgb_suffix(),
            tex_width,
            tex_height,
            cached_lut_key: None,
            ambient_light: 31.0,
            ambient_tint_weight: 1.0,
            ambient_tint_chroma: [1.0, 1.0, 1.0],
            light_step: 1,
            light_count: 0,
            compute_tint: false,
            has_full_bright: false,
        }
    }

    fn create_indexed_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("d2r-legacy-indexed-fb"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            texture_binding_view_dimension: None,
            view_formats: &[],
        })
    }

    fn create_lights_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("d2r-legacy-lights"),
            size: (capacity.max(1) * std::mem::size_of::<GpuLegacyLight>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn create_full_bright_buffer(device: &wgpu::Device, words: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("d2r-legacy-full-bright-bits"),
            size: (words.max(1) * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn create_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        indexed_tex: &wgpu::Texture,
        pal_lut_tex: &wgpu::Texture,
        uniform_buf: &wgpu::Buffer,
        lights_buf: &wgpu::Buffer,
        full_bright_buf: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        let indexed_view = indexed_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let pal_lut_view = pal_lut_tex.create_view(&wgpu::TextureViewDescriptor::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("d2r-legacy-blit-bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&indexed_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&pal_lut_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: lights_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: full_bright_buf.as_entire_binding(),
                },
            ],
        })
    }

    /// Uploads the `256x32` `pal.pl2` + gamma/contrast LUT texture only when `cache_key` changes.
    pub fn upload_palette_lut(
        &mut self,
        queue: &wgpu::Queue,
        cache_key: (u64, i64, i64),
        pl2: &Pl2,
        gamma_lut: &[u8; 256],
    ) {
        if self.cached_lut_key == Some(cache_key) {
            return;
        }
        let lut_rgba = build_palette_lut_rgba(pl2, gamma_lut);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.pal_lut_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &lut_rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256 * 4),
                rows_per_image: Some(PL2_LIGHT_LEVELS as u32),
            },
            wgpu::Extent3d {
                width: 256,
                height: PL2_LIGHT_LEVELS as u32,
                depth_or_array_layers: 1,
            },
        );
        self.cached_lut_key = Some(cache_key);
    }

    /// Uploads the `R8Uint` indexed framebuffer, visible radial lights, and optional full-bright bitmask.
    pub fn upload_indexed_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &LegacyIndexedFrame<'_>,
    ) {
        assert!(
            frame.width > 0 && frame.height > 0,
            "legacy indexed frame dimensions must be non-zero"
        );
        let pixels = (frame.width as usize) * (frame.height as usize);
        assert_eq!(
            frame.indexed.len(),
            pixels,
            "legacy indexed buffer length mismatch"
        );
        let needed_fb_words = pixels.div_ceil(32).max(1);
        if frame.has_full_bright_pixels {
            assert!(
                frame.full_bright_bits.len() >= needed_fb_words,
                "legacy full-bright bitmask length {} < required {} words",
                frame.full_bright_bits.len(),
                needed_fb_words
            );
        }
        let mut recreate_bg = false;

        if self.tex_width != frame.width || self.tex_height != frame.height {
            self.indexed_tex = Self::create_indexed_texture(device, frame.width, frame.height);
            self.tex_width = frame.width;
            self.tex_height = frame.height;
            recreate_bg = true;
        }
        if needed_fb_words > self.full_bright_words {
            self.full_bright_buf = Self::create_full_bright_buffer(device, needed_fb_words);
            self.full_bright_words = needed_fb_words;
            recreate_bg = true;
        }
        if frame.lighting.lights.len() > self.lights_capacity {
            self.lights_capacity = frame.lighting.lights.len().next_power_of_two();
            self.lights_buf = Self::create_lights_buffer(device, self.lights_capacity);
            recreate_bg = true;
        }
        if recreate_bg {
            self.bind_group = Self::create_bind_group(
                device,
                &self.bind_group_layout,
                &self.indexed_tex,
                &self.pal_lut_tex,
                &self.uniform_buf,
                &self.lights_buf,
                &self.full_bright_buf,
            );
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.indexed_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            frame.indexed,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(frame.width),
                rows_per_image: Some(frame.height),
            },
            wgpu::Extent3d {
                width: frame.width,
                height: frame.height,
                depth_or_array_layers: 1,
            },
        );

        if !frame.lighting.lights.is_empty() {
            queue.write_buffer(
                &self.lights_buf,
                0,
                bytemuck::cast_slice(frame.lighting.lights),
            );
        }
        if frame.has_full_bright_pixels {
            queue.write_buffer(
                &self.full_bright_buf,
                0,
                bytemuck::cast_slice(&frame.full_bright_bits[..needed_fb_words]),
            );
        }

        self.ambient_light = f32::from(frame.lighting.ambient_light.min((PL2_LIGHT_LEVELS - 1) as u8));
        self.ambient_tint_weight = frame.lighting.ambient_tint_weight;
        self.ambient_tint_chroma = frame.lighting.ambient_tint_chroma;
        self.light_step = frame.lighting.light_step.max(1);
        self.light_count = frame.lighting.lights.len() as u32;
        self.compute_tint = frame.lighting.compute_tint;
        self.has_full_bright = frame.has_full_bright_pixels;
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
        let mut flags = 0u32;
        if self.compute_tint {
            flags |= LEGACY_BLIT_FLAG_COMPUTE_TINT;
        }
        if self.has_full_bright {
            flags |= LEGACY_BLIT_FLAG_HAS_FULL_BRIGHT;
        }
        if self.target_is_srgb {
            flags |= LEGACY_BLIT_FLAG_TARGET_SRGB;
        }
        let uniforms = LegacyBlitUniforms {
            uv_scale,
            uv_offset,
            tex_size: [self.tex_width as f32, self.tex_height as f32],
            tex_width: self.tex_width,
            tex_height: self.tex_height,
            emulation_mode: emulation.shader_mode(),
            ambient_light: self.ambient_light,
            ambient_tint_weight: self.ambient_tint_weight,
            light_step: self.light_step,
            light_count: self.light_count,
            flags,
            _pad: [0, 0],
            ambient_tint_chroma: [
                self.ambient_tint_chroma[0],
                self.ambient_tint_chroma[1],
                self.ambient_tint_chroma[2],
                0.0,
            ],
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
