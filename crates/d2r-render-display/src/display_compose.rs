//! perf OP4: the composed-layer colour correction (the host form of the original `ps_compose_p`).
//!
//! Original (STATIC):
//! - The UI is drawn into its own renderer target (R16G16B16A16_FLOAT, at the output size, cleared to
//!   alpha 1 each frame) before the 3D scene. `ps_ui_stencil_p` then marks the covered pixels in the
//!   main stencil.
//! - The display chain (tonemap with the LUT, AA, upsample, sharpen) writes the final scene target at
//!   the output size, in the swap-chain format.
//! - At the end of the frame, after the common CB10 upload, one fullscreen draw of `ps_compose_p` writes
//!   the swap-chain image:
//!   - t10 = the final scene target;
//!   - t11 = the UI target;
//!   - t12 = the classic-graphics frame (fallback: a renderer default texture).
//!   CB4[0].x is the classic-graphics crossfade value and selects the pipeline: 0 = mode 0 (t10 + t11),
//!   1 = mode 1, between = mode 2 (t12 also, sampled over CB4[0].y..z, the classic image's horizontal
//!   range for the aspect ratio). CB4[0].w is 1 or 0. In mode 0 the blend below is the same at both
//!   values. In mode 1 (read: t11 + t12) it shows or hides the UI over the classic frame, and that
//!   frame is corrected with the same second set (it has no LUT) and sRGB-decoded in HDR. A second
//!   permutation of each mode adds the watermark blend (WATERMARK_MODE).
//! - Mode 0 does the following:
//!   - it corrects the UI colour with the second colour-blind set (CB10 rows 39..41), using its own
//!     LMS basis and inverse, the error shift 0.7, strength [47].y and the gate `int([47].x) > 0`;
//!   - in HDR ([51].w != 0) it scales the result by [50].w * 0.00625 (paper white / 160);
//!   - it returns `lerp(ui, scene, ui.a)` with alpha 1, where the UI alpha is transmittance.
//!   The scene gets no correction here, because the LUT already applied the first set (rows 35..37). So
//!   each layer is corrected exactly once.
//!
//! Viewer host:
//! - The viewer draws its overlays (automap, text HUD, skill bar, ui panels) straight onto the
//!   presented image after the scene, all with `ALPHA_BLENDING` (the Bestiary preview writes alpha 1).
//! - When the correction is active, [`LayerCompositor::begin`] gives those passes a layer instead: the same
//!   format, cleared to 0. They then accumulate premultiplied colour P and coverage C.
//! - [`LayerCompositor::end`] corrects P (the correction is linear, so correcting P equals correcting the
//!   colour and multiplying by C) and blends `P' + (1 - C) * frame` onto the presented image. This is the
//!   original `lerp(ui, scene, transmittance)` written for a coverage layer. Without the correction it
//!   equals drawing the overlays directly.
//! - The frame already holds the scene, so the destination stands in for t10. The viewer has no
//!   classic-graphics frame, so t12 and pipeline modes 1 and 2 are not hosted.
//! - Default (Color Blind Normal, or strength 0): `begin` returns None and the overlays draw straight
//!   onto the frame as before. No layer, no pass, unchanged pixels. The layer is freed when the
//!   correction is switched off.
//! - Headless (the viewer's `main.rs`): both dump paths and the Bestiary cinematic capture record the same
//!   overlays through [`LayerCompositor::record`] / `begin` + `end` over their frame copy. The asynchronous dump
//!   records them over the copied display output. The synchronous dump draws automap, skill bar and panel
//!   into one layer (instead of three CPU round trips) only while the correction is active. The cinematic
//!   capture composes the Bestiary page (its preview has its own ACES tonemap and no display LUT, so it
//!   is corrected once) over its blank image. In Normal or at strength 0 every headless path stays the
//!   old one.
//! - HDR stays a separate dependency: [51].w is 0 in the viewer's SDR block, so the paper-white scale
//!   is off.

use crate::display_calibration::{self as cal, Calibration};

/// The words `ps_compose_p` reads, as bits: rows 39, 40, 41, then row 47 (x = mode int, y = strength),
/// then (row 50.w, row 51.w, 0, 0).
pub type ComposeWords = [u32; 20];

/// The correction runs only when it changes pixels: mode > 0 (the original gate) and strength > 0.
pub fn active(c: Calibration) -> bool {
    let c = c.clamped();
    c.mode > 0 && c.strength > 0
}

/// The compose words of a calibration, taken from the LUT_COMBINE1 block the displays upload (CB10 is
/// the common per-frame buffer in the original; the same words reach both programs).
pub fn compose_words(c: Calibration) -> crate::Result<ComposeWords> {
    let block = cal::lut_constants(c)?;
    let word = |i: usize| u32::from_le_bytes(block[i * 4..i * 4 + 4].try_into().unwrap());
    let mut w = [0u32; 20];
    for (k, row) in [39usize, 40, 41, 47].into_iter().enumerate() {
        for c in 0..4 {
            w[k * 4 + c] = word(row * 4 + c);
        }
    }
    w[16] = word(50 * 4 + 3);
    w[17] = word(51 * 4 + 3);
    Ok(w)
}

const LMS_OF: [[f32; 3]; 3] = [[0.3139, 0.6396, 0.0465], [0.1553, 0.7579, 0.0867], [0.0177, 0.1094, 0.8727]];
const RGB_OF: [[f32; 3]; 3] = [[5.4736, -4.6437, 0.1697], [-1.125, 2.2931, -0.1679], [0.03, -0.1933, 1.1635]];

/// CPU replay of the shader's colour step (the original's operation order) for one layer colour.
pub fn correct(w: &ComposeWords, rgb: [f32; 3]) -> [f32; 3] {
    let f = |i: usize| f32::from_bits(w[i]);
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (l, m, s) = (dot(LMS_OF[0], rgb), dot(LMS_OF[1], rgb), dot(LMS_OF[2], rgb));
    let sim: [f32; 3] = std::array::from_fn(|i| f(8 + i).mul_add(s, f(i).mul_add(l, m * f(4 + i))));
    let back: [f32; 3] = std::array::from_fn(|i| dot(RGB_OF[i], sim));
    let e: [f32; 3] = std::array::from_fn(|i| rgb[i] - back[i]);
    let shift = [0., e[0].mul_add(0.7, e[1]), e[0].mul_add(0.7, e[2])];
    let mut out = rgb;
    if (w[12] as i32) > 0 {
        out = std::array::from_fn(|i| f(13).mul_add(shift[i], rgb[i]));
    }
    if w[17] != 0 {
        let k = f(16) * 0.00625;
        out = out.map(|v| v * k);
    }
    out
}

const SHADER: &str = r#"
struct P { rows: array<vec4<u32>, 5> }
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var layer: texture_2d<f32>;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let t = textureLoad(layer, vec2<i32>(pos.xy), 0);
    var c = t.rgb;
    let r39 = bitcast<vec4<f32>>(p.rows[0]).xyz;
    let r40 = bitcast<vec4<f32>>(p.rows[1]).xyz;
    let r41 = bitcast<vec4<f32>>(p.rows[2]).xyz;
    let l = dot(vec3<f32>(0.3139, 0.6396, 0.0465), c);
    let m = dot(vec3<f32>(0.1553, 0.7579, 0.0867), c);
    let s = dot(vec3<f32>(0.0177, 0.1094, 0.8727), c);
    let sim = fma(r41, vec3<f32>(s), fma(r39, vec3<f32>(l), r40 * m));
    let back = vec3<f32>(
        dot(vec3<f32>(5.4736, -4.6437, 0.1697), sim),
        dot(vec3<f32>(-1.125, 2.2931, -0.1679), sim),
        dot(vec3<f32>(0.03, -0.1933, 1.1635), sim));
    let e = c - back;
    let shift = vec3<f32>(0.0, fma(e.x, 0.7, e.y), fma(e.x, 0.7, e.z));
    if (bitcast<i32>(p.rows[3].x) > 0) {
        c = fma(vec3<f32>(bitcast<f32>(p.rows[3].y)), shift, c);
    }
    if (p.rows[4].y != 0u) {
        c = c * (bitcast<f32>(p.rows[4].x) * 0.00625);
    }
    return vec4<f32>(c, t.a);
}
"#;

struct Layer {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind: wgpu::BindGroup,
    size: (u32, u32),
}

struct Gpu {
    pipeline: wgpu::RenderPipeline,
    bind_layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
}

/// The UI layer and the compose pass of one presenting window. Nothing is created on the GPU until the
/// correction is first switched on (a default run never builds the program).
pub struct LayerCompositor {
    format: wgpu::TextureFormat,
    gpu: Option<Gpu>,
    layer: Option<Layer>,
    written: Option<ComposeWords>,
    pending: bool,
    on: bool,
    failed: bool,
}

impl Gpu {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("op4 compose"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("op4 compose"),
            entries: &[
                wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("op4 compose"), bind_group_layouts: &[Some(&bind_layout)], immediate_size: 0 });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("op4 compose"),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                // P' + (1 - C) * frame; the frame's alpha stays (the original writes alpha 1)
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: wgpu::ColorWrites::COLOR })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor { label: Some("op4 compose"), size: 80, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        Self { pipeline, bind_layout, params }
    }
}

impl LayerCompositor {
    /// `format` = the presented image's format (the overlay pipelines' format).
    pub fn new(format: wgpu::TextureFormat) -> Self {
        Self { format, gpu: None, layer: None, written: None, pending: false, on: false, failed: false }
    }

    /// Start of the overlay passes of a frame of `w` x `h`. Returns the cleared UI layer to draw the
    /// overlays into when the correction is active, otherwise None: draw onto the frame as before.
    pub fn begin(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, enc: &mut wgpu::CommandEncoder, w: u32, h: u32) -> Option<wgpu::TextureView> {
        self.pending = false;
        let c = cal::current().clamped();
        let on = active(c) && !self.failed && w > 0 && h > 0;
        if on != self.on {
            println!("906 perf OP4 compose: UI layer {} ({})", if on { "ON" } else { "OFF" }, cal::describe(c));
            self.on = on;
        }
        if !on {
            self.layer = None;
            return None;
        }
        let words = match compose_words(c) {
            Ok(words) => words,
            Err(e) => {
                eprintln!("906 perf OP4 compose WARNING off: {e}");
                self.failed = true;
                self.layer = None;
                return None;
            }
        };
        let format = self.format;
        let gpu = self.gpu.get_or_insert_with(|| Gpu::new(device, format));
        if self.written != Some(words) {
            let bytes: Vec<u8> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
            queue.write_buffer(&gpu.params, 0, &bytes);
            self.written = Some(words);
        }
        if self.layer.as_ref().is_none_or(|l| l.size != (w, h)) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("op4 compose UI layer"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                texture_binding_view_dimension: None,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("op4 compose"),
                layout: &gpu.bind_layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: gpu.params.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) }],
            });
            self.layer = Some(Layer { _texture: texture, view, bind, size: (w, h) });
        }
        let layer = self.layer.as_ref()?;
        drop(enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("op4 compose UI layer clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &layer.view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        }));
        self.pending = true;
        Some(layer.view.clone())
    }

    /// End of the overlay passes: composes the layer onto `target` (the presented image, the size given to
    /// `begin`). Does nothing when `begin` returned None.
    pub fn end(&mut self, enc: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        if !std::mem::take(&mut self.pending) {
            return;
        }
        let (Some(layer), Some(gpu)) = (self.layer.as_ref(), self.gpu.as_ref()) else { return };
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("op4 compose"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: target, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&gpu.pipeline);
        pass.set_bind_group(0, &layer.bind, &[]);
        pass.draw(0..3, 0..1);
    }

    /// True while the overlays go through the layer.
    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Whether [`LayerCompositor::begin`] would give a layer now for a `w` x `h` target (Color Blind active).
    /// Headless callers keep their own unchanged path when this is false.
    pub fn would_run(&self, w: u32, h: u32) -> bool {
        active(cal::current()) && !self.failed && w > 0 && h > 0
    }

    /// Records overlay passes onto `target` the way the window does: into the cleared layer and then composed
    /// when the correction is active, otherwise straight onto `target` (`draw` is called once either way).
    pub fn record(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, enc: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, w: u32, h: u32, draw: impl FnOnce(&mut wgpu::CommandEncoder, &wgpu::TextureView)) {
        match self.begin(device, queue, enc, w, h) {
            Some(layer) => {
                draw(enc, &layer);
                self.end(enc, target);
            }
            None => draw(enc, target),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn over(p: [f32; 3], cov: f32, frame: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| p[i] + (1. - cov) * frame[i])
    }

    #[test]
    fn program_parses_and_validates() {
        let module = naga::front::wgsl::parse_str(SHADER).unwrap();
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
    }

    #[test]
    fn default_and_zero_strength_stay_on_the_direct_path() {
        assert!(!active(Calibration::default()));
        assert!(!active(Calibration { mode: 2, strength: 0, ..Default::default() }));
        assert!(active(Calibration { mode: 1, ..Default::default() }));
        assert!(active(Calibration { mode: 3, strength: 1, gamma_hd: 3200 }));
        assert!(!active(Calibration { mode: 0, strength: 100, gamma_hd: 1600 }), "Brightness alone touches the LUT only");
    }

    #[test]
    fn words_are_the_rows_the_original_reads() {
        let c = Calibration { mode: 1, strength: 40, ..Default::default() };
        let w = compose_words(c).unwrap();
        let rows = cal::compose_rows(1);
        for k in 0..3 {
            assert_eq!(&w[k * 4..k * 4 + 4], &rows[k].map(f32::to_bits));
        }
        assert_eq!(w[12], 1, "[47].x = mode as an integer");
        assert_eq!(f32::from_bits(w[13]), 0.4);
        assert_eq!(w[17], 0, "[51].w = 0: SDR, no paper-white scale");
        assert_eq!(cal::COMPOSE_ROWS, [39, 40, 41, 47, 50, 51]);
    }

    #[test]
    fn correction_matches_the_replay_and_is_linear() {
        let w = compose_words(Calibration { mode: 1, ..Default::default() }).unwrap();
        let px = [0.8, 0.2, 0.1];
        let c = correct(&w, px);
        assert!((c[0] - px[0]).abs() < 1e-6 && (c[1] - 0.446).abs() < 2e-3, "{c:?} (the calibration test's Protan value)");
        // premultiplied: correct(C * u) == C * correct(u), so the coverage layer can be corrected as stored
        let cov = 0.37;
        let pre = correct(&w, px.map(|v| v * cov));
        for i in 0..3 {
            assert!((pre[i] - c[i] * cov).abs() < 1e-6, "{pre:?} vs {c:?} * {cov}");
        }
        // Normal with the gate open would be ~identity; the gate keeps mode 0 exact
        let normal = compose_words(Calibration { mode: 0, ..Default::default() }).unwrap();
        assert_eq!(correct(&normal, px), px);
    }

    #[test]
    fn coverage_over_equals_the_original_transmittance_lerp() {
        // original: lerp(ui, scene, a) with a = transmittance; viewer layer: P = ui * C, C = 1 - a
        let w = compose_words(Calibration { mode: 2, strength: 70, ..Default::default() }).unwrap();
        let (ui, scene) = ([0.9, 0.5, 0.05], [0.1, 0.6, 0.3]);
        for cov in [0., 0.25, 1.] {
            let a = 1. - cov;
            let cu = correct(&w, ui);
            let original: [f32; 3] = std::array::from_fn(|i| cu[i] + a * (scene[i] - cu[i]));
            let host = over(correct(&w, ui.map(|v| v * cov)), cov, scene);
            for i in 0..3 {
                assert!((original[i] - host[i]).abs() < 1e-5, "cov {cov}: {original:?} vs {host:?}");
            }
        }
    }
}
