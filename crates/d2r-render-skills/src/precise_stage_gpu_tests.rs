//! Private-asset probes and GPU tests (882). All `#[ignore]`; run only through the 882 runners
//! with D2R_PRECISE_VS relative to D2R_MAP_FIXTURE_ROOT. Outputs go to `D2R_PRECISE_OUT` (a fresh directory).
//!
//! The GPU tests draw every Foliage23 draw of one genuine streamed window (exported by the
//! build-area-only 882 exporter from 880's domain: raw24 vertices, u32 indices, original VS bank
//! roots 0/3/10) with the original precise foliage VS. The fragment stage is an authored
//! capture stage that writes SV_Position and the five VS outputs to Rgba32Float targets; it is a
//! measurement probe, never part of a frame and never a replacement for the original PS.
//! Each run draws two routes on the same device: the precise passthrough route (this module)
//! and the control route that hands the same imported module to wgpu as naga IR (the
//! `iridia_pipeline::create_shader_module` mechanism).
use crate::precise_stage::*;
use std::sync::Arc;
use d2r_shader_iridia as shader;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::path::PathBuf;
use std::time::Instant;

/// The original foliage VS (880 `map_foliage::VS_*`).
pub const VS_SHA: &str = "73fc27a632d87206f46ad99562fd0bb8b93e337f18c91c0e67592673439cce5f";
pub const VS_BYTES: u64 = 7800;
const W: u32 = 1920;
const H: u32 = 1080;

pub fn root() -> PathBuf {
    PathBuf::from(std::env::var_os("D2R_MAP_FIXTURE_ROOT")
        .filter(|p| !p.is_empty())
        .expect("D2R_MAP_FIXTURE_ROOT: checkout root holding the extracted original stages"))
}
pub fn out_dir() -> Option<PathBuf> {
    std::env::var_os("D2R_PRECISE_OUT").map(PathBuf::from)
}
pub fn foliage_vs() -> shader::SourceShader {
    let id = shader::SourceIdentity {
        path: std::env::var("D2R_PRECISE_VS")
            .expect("set D2R_PRECISE_VS to the relative DXBC path under D2R_MAP_FIXTURE_ROOT"),
        resource_sha256: VS_SHA.into(),
        resource_bytes: VS_BYTES,
        offset: 0,
        byte_count: VS_BYTES,
        dxbc_sha256: VS_SHA.into(),
        stage: shader::Stage::Vertex,
    };
    // extract_original validates the relative path before invoking the reader.
    // Require this exact fixture even when the shader client accepts other game builds.
    shader::extract_original(&id, |p| {
        use std::io::Read;
        let file = std::fs::File::open(root().join(p))?;
        let mut bytes = Vec::with_capacity(VS_BYTES as usize);
        file.take(VS_BYTES + 1).read_to_end(&mut bytes)?;
        assert_eq!(bytes.len() as u64, VS_BYTES);
        assert_eq!(bytes_sha256(&bytes), VS_SHA);
        Ok(bytes)
    }).unwrap()
}
pub fn foliage_payload() -> (PrecisePayload, shader::precision_carrier::PreparedSpirv) {
    let p = shader::prepare_precise_spirv(&foliage_vs()).unwrap();
    let bindings = bindings_from_module(p.imported_module()).unwrap();
    (PrecisePayload::from_prepared(&p, bindings).unwrap(), p)
}

/// Authored capture stage: SV_Position and every user output of the precise VS, unmodified.
fn capture_wgsl(vs: &PrecisePayload) -> String {
    let ty = |n: u32| if n == 1 { "f32".to_string() } else { format!("vec{n}<f32>") };
    let widen = |name: &str, n: u32| match n {
        1 => format!("vec4<f32>({name}, 0.0, 0.0, 0.0)"),
        2 => format!("vec4<f32>({name}, 0.0, 0.0)"),
        3 => format!("vec4<f32>({name}, 0.0)"),
        _ => name.to_string(),
    };
    let mut s = String::from("struct In {\n    @builtin(position) pos: vec4<f32>,\n");
    for v in &vs.interface().outputs {
        assert_eq!((v.scalar, v.interpolation), (ScalarKind::F32, Interpolation::Perspective));
        s += &format!("    @location({}) o{}: {},\n", v.location, v.location, ty(v.components));
    }
    s += "};\nstruct Out {\n    @location(0) t0: vec4<f32>,\n";
    for (i, _) in vs.interface().outputs.iter().enumerate() {
        s += &format!("    @location({}) t{}: vec4<f32>,\n", i + 1, i + 1);
    }
    s += "};\n@fragment\nfn main(i: In) -> Out {\n    var o: Out;\n    o.t0 = i.pos;\n";
    for (k, v) in vs.interface().outputs.iter().enumerate() {
        s += &format!("    o.t{} = {};\n", k + 1, widen(&format!("i.o{}", v.location), v.components));
    }
    s + "    return o;\n}\n"
}

struct Fixture {
    bin: Vec<u8>,
    index: Value,
}
impl Fixture {
    fn load() -> Self {
        let dir = PathBuf::from(std::env::var_os("D2R_PRECISE_FIXTURE")
            .filter(|p| !p.is_empty())
            .expect("D2R_PRECISE_FIXTURE"));
        let index: Value = serde_json::from_slice(&std::fs::read(dir.join("fixture.private.json")).unwrap()).unwrap();
        let bin = std::fs::read(dir.join("fixture.private.bin")).unwrap();
        assert_eq!(bytes_sha256(&bin), index["bin_sha256"].as_str().unwrap());
        assert_eq!(index["vs_sha256"].as_str().unwrap(), VS_SHA);
        Self { bin, index }
    }
    fn slice(&self, v: &Value) -> &[u8] {
        let (o, n) = (v["offset"].as_u64().unwrap() as usize, v["bytes"].as_u64().unwrap() as usize);
        let s = &self.bin[o..o + n];
        assert_eq!(bytes_sha256(s), v["sha256"].as_str().unwrap());
        s
    }
}

const RAW24: [(wgpu::VertexFormat, u64); 5] = [
    (wgpu::VertexFormat::Snorm16x4, 0),
    (wgpu::VertexFormat::Snorm8x4, 8),
    (wgpu::VertexFormat::Snorm8x4, 12),
    (wgpu::VertexFormat::Unorm8x4, 16),
    (wgpu::VertexFormat::Float16x2, 20),
];

struct Readback {
    targets: Vec<Vec<u8>>,
    depth: Vec<u8>,
}

fn scopes(d: &wgpu::Device) -> Vec<wgpu::ErrorScopeGuard> {
    [wgpu::ErrorFilter::OutOfMemory, wgpu::ErrorFilter::Internal, wgpu::ErrorFilter::Validation].into_iter().map(|f| d.push_error_scope(f)).collect()
}
fn pop(mut s: Vec<wgpu::ErrorScopeGuard>) -> Vec<String> {
    let mut e = Vec::new();
    while let Some(g) = s.pop() {
        if let Some(x) = crate::block_on(g.pop()) {
            e.push(x.to_string());
        }
    }
    e
}

/// Draws all fixture draws with `vs` and the capture stage, then reads every target back.
#[allow(clippy::too_many_arguments)]
fn draw_route(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &PreciseLayoutObjects,
    vs: &wgpu::ShaderModule,
    vs_entry: &str,
    fs: &wgpu::ShaderModule,
    fs_entry: &str,
    outputs: usize,
    fixture: &Fixture,
    label: &str,
) -> std::result::Result<Readback, String> {
    let s = scopes(device);
    let attributes: Vec<wgpu::VertexAttribute> = RAW24.iter().enumerate().map(|(i, (format, offset))| wgpu::VertexAttribute { format: *format, offset: *offset, shader_location: i as u32 }).collect();
    let targets: Vec<Option<wgpu::ColorTargetState>> = (0..=outputs).map(|_| Some(wgpu::ColorTargetState { format: wgpu::TextureFormat::Rgba32Float, blend: None, write_mask: wgpu::ColorWrites::ALL })).collect();
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout.pipeline_layout),
        vertex: wgpu::VertexState {
            module: vs,
            entry_point: Some(vs_entry),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 24, step_mode: wgpu::VertexStepMode::Vertex, attributes: &attributes })],
        },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, front_face: wgpu::FrontFace::Ccw, cull_mode: None, unclipped_depth: false, ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState { module: fs, entry_point: Some(fs_entry), compilation_options: Default::default(), targets: &targets }),
        multiview_mask: None,
        cache: None,
    });
    let errors = pop(s);
    if !errors.is_empty() {
        return Err(format!("pipeline: {errors:?}"));
    }
    let s = scopes(device);
    let extent = wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 };
    let tex = |format, label| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            texture_binding_view_dimension: None,
            view_formats: &[],
        })
    };
    let colors: Vec<_> = (0..=outputs).map(|_| tex(wgpu::TextureFormat::Rgba32Float, "precise capture")).collect();
    let depth = tex(wgpu::TextureFormat::Depth32Float, "precise depth");
    let views: Vec<_> = colors.iter().map(|t| t.create_view(&Default::default())).collect();
    let depth_view = depth.create_view(&Default::default());
    use wgpu::util::DeviceExt;
    let mut draws = Vec::new();
    for d in fixture.index["draws"].as_array().unwrap() {
        let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("raw24"), contents: fixture.slice(&d["vertices"]), usage: wgpu::BufferUsages::VERTEX });
        let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("u32 indices"), contents: fixture.slice(&d["indices"]), usage: wgpu::BufferUsages::INDEX });
        let cbs: Vec<_> = ["0", "3", "10"]
            .iter()
            .map(|r| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("bank root"), contents: fixture.slice(&d["vs_roots"][*r]), usage: wgpu::BufferUsages::UNIFORM }))
            .collect();
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("precise VS roots"),
            layout: &layout.bind_group_layouts[0],
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: cbs[0].as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: cbs[1].as_entire_binding() },
                wgpu::BindGroupEntry { binding: 10, resource: cbs[2].as_entire_binding() },
            ],
        });
        draws.push((vb, ib, bg, d["index_count"].as_u64().unwrap() as u32));
    }
    let mut enc = device.create_command_encoder(&Default::default());
    {
        let attachments: Vec<_> = views
            .iter()
            .map(|v| Some(wgpu::RenderPassColorAttachment { view: v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } }))
            .collect();
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &attachments,
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        for (vb, ib, bg, n) in &draws {
            pass.set_bind_group(0, bg, &[]);
            pass.set_vertex_buffer(0, vb.slice(..));
            pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..*n, 0, 0..1);
        }
    }
    let row = |bpp: u32| W * bpp;
    let read: Vec<(wgpu::Buffer, u32)> = colors.iter().map(|_| 16).chain(std::iter::once(4)).map(|bpp| (device.create_buffer(&wgpu::BufferDescriptor { label: Some("readback"), size: u64::from(row(bpp) * H), usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false }), bpp)).collect();
    for (i, t) in colors.iter().chain(std::iter::once(&depth)).enumerate() {
        enc.copy_texture_to_buffer(
            t.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &read[i].0, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row(read[i].1)), rows_per_image: Some(H) } },
            extent,
        );
    }
    let Some(sub) = queue.submit([enc.finish()]) else {
        return Err(format!("draw submission failed: {:?}", pop(s)));
    };
    let rx: Vec<_> = read.iter().map(|(b, _)| { let (tx, rx) = std::sync::mpsc::channel(); b.slice(..).map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); }); rx }).collect();
    device.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(std::time::Duration::from_secs(60)) }).map_err(|e| e.to_string())?;
    let mut out: Vec<Vec<u8>> = Vec::new();
    for (i, r) in rx.iter().enumerate() {
        r.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        out.push(read[i].0.slice(..).get_mapped_range().map_err(|e| e.to_string())?.to_vec());
    }
    let errors = pop(s);
    if !errors.is_empty() {
        return Err(format!("draw: {errors:?}"));
    }
    let depth = out.pop().unwrap();
    Ok(Readback { targets: out, depth })
}

fn coverage(depth: &[u8]) -> usize {
    depth.chunks_exact(4).filter(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]) < 1.0).count()
}
fn word_diff(a: &[u8], b: &[u8]) -> usize {
    a.chunks_exact(4).zip(b.chunks_exact(4)).filter(|(x, y)| x != y).count()
}

/// One backend run: the passthrough route and the naga-IR control route on one owner.
fn run_backend(owner: &PreciseOwner, tag: &str) -> Value {
    let out = out_dir().expect("D2R_PRECISE_OUT");
    std::fs::create_dir_all(&out).unwrap();
    let fixture = Fixture::load();
    let (payload, _prepared) = foliage_payload();
    let device = owner.device();
    let layout = PreciseLayout::from_payloads(&[&payload]).unwrap();
    let objects = layout.create(device, "precise layout");
    let wgsl = capture_wgsl(&payload);
    let fs_module = naga::front::wgsl::parse_str(&wgsl).unwrap();
    let fs = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("precise capture stage"), source: wgpu::ShaderSource::Wgsl(Cow::Owned(wgsl.clone())) });
    let outputs = payload.interface().outputs.len();
    let t = Instant::now();
    let module = PreciseStageModule::create(owner, &payload, &layout, Some(FragmentLink { module: &fs_module, entry: "main" }));
    let create_ms = t.elapsed().as_secs_f64() * 1e3;
    let mut report = json!({
        "visibility": "private", "publish": false, "draft": true,
        "schema": "precise882-gpu-v1", "backend": tag, "adapter": format!("{:?}", owner.adapter_info()),
        "payload_sha256": payload.sha256(), "receipt_records": payload.receipt().records,
        "capture_stage_sha256": bytes_sha256(wgsl.as_bytes()), "draws": fixture.index["draws"].as_array().unwrap().len(),
        "window": fixture.index["window"], "module_create_ms": create_ms,
    });
    let module = match module {
        Ok(m) => m,
        Err(e) => {
            report["passthrough_error"] = json!(e.to_string());
            return report;
        }
    };
    report["route"] = json!(module.plan.route);
    report["driver_received_sha256"] = json!(module.driver_received_sha256);
    if let PreciseModuleSource::Dxil { hlsl, hlsl_sha256, dxil, dxil_sha256, profile, entry } = &module.plan.source {
        std::fs::write(out.join(format!("{tag}-precise.hlsl")), hlsl.as_bytes()).unwrap();
        std::fs::write(out.join(format!("{tag}-precise.dxil")), &dxil[..]).unwrap();
        report["hlsl_sha256"] = json!(hlsl_sha256);
        report["dxil_sha256"] = json!(dxil_sha256);
        report["profile"] = json!(profile);
        report["hlsl_entry"] = json!(entry);
    }
    // Every stage of a precise pipeline is passthrough: the capture stage is a companion.
    let companion = match PreciseStageModule::create_companion(owner, PreciseStageKind::Fragment, &fs_module, "main", &layout, None) {
        Ok(c) => c,
        Err(e) => {
            report["passthrough_error"] = json!(format!("companion: {e}"));
            return report;
        }
    };
    report["companion_sha256"] = json!(companion.plan.payload_sha256);
    report["companion_driver_received_sha256"] = json!(companion.driver_received_sha256);
    let t = Instant::now();
    let a = draw_route(device, owner.queue(), &objects, &module.module, &module.entry, &companion.module, &companion.entry, outputs, &fixture, "precise passthrough");
    report["passthrough_ms"] = json!(t.elapsed().as_secs_f64() * 1e3);
    let a = match a {
        Ok(a) => a,
        Err(e) => {
            report["passthrough_error"] = json!(e);
            return report;
        }
    };
    report["passthrough"] = json!({
        "coverage_px": coverage(&a.depth),
        "depth_sha256": bytes_sha256(&a.depth),
        "targets_sha256": a.targets.iter().map(|t| bytes_sha256(t)).collect::<Vec<_>>(),
    });
    std::fs::write(out.join(format!("{tag}-passthrough-depth.d32f")), &a.depth).unwrap();
    for (i, t) in a.targets.iter().enumerate() {
        std::fs::write(out.join(format!("{tag}-passthrough-t{i}.rgba32f")), t).unwrap();
    }
    // Control: the same imported module as naga IR through wgpu's own writer.
    let s = scopes(device);
    let control = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("precise naga-IR control"),
        source: wgpu::ShaderSource::Naga(Cow::Owned((**payload.imported_module().unwrap()).clone())),
    });
    let errors = pop(s);
    let b = if errors.is_empty() {
        draw_route(device, owner.queue(), &objects, &control, payload.entry(), &fs, "main", outputs, &fixture, "precise naga-IR control")
    } else {
        Err(format!("module: {errors:?}"))
    };
    match b {
        Ok(b) => {
            report["control"] = json!({
                "coverage_px": coverage(&b.depth),
                "depth_sha256": bytes_sha256(&b.depth),
                "targets_sha256": b.targets.iter().map(|t| bytes_sha256(t)).collect::<Vec<_>>(),
                "depth_words_differing": word_diff(&a.depth, &b.depth),
                "target_words_differing": a.targets.iter().zip(&b.targets).map(|(x, y)| word_diff(x, y)).collect::<Vec<_>>(),
            });
        }
        Err(e) => report["control_error"] = json!(e),
    }
    report["driver_receipts"] = json!(driver::receipts());
    report["validation_messages"] = json!(driver::validation_messages());
    report
}

fn vk_flags() -> wgpu::InstanceFlags {
    if std::env::var_os("D2R_PRECISE_VALIDATION").is_some() { wgpu::InstanceFlags::VALIDATION | wgpu::InstanceFlags::DEBUG } else { wgpu::InstanceFlags::empty() }
}

fn finish(report: Value, tag: &str) {
    let out = out_dir().unwrap();
    let text = serde_json::to_string_pretty(&report).unwrap();
    println!("{text}");
    std::fs::write(out.join(format!("GPU-{tag}.private.json")), text).unwrap();
    assert!(report.get("passthrough_error").is_none(), "passthrough route failed");
}

#[test]
#[ignore = "requires D2R_PRECISE_VS under D2R_MAP_FIXTURE_ROOT"]
fn probe_foliage_vs_interface() {
    let (payload, prepared) = foliage_payload();
    let report = json!({
        "payload_sha256": payload.sha256(),
        "words": payload.words().len(),
        "receipt": payload.receipt(),
        "interface": payload.interface(),
        "receipt_records": prepared.receipt().records().len(),
    });
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    if let Some(out) = out_dir() {
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("foliage-vs-interface.private.json"), serde_json::to_string_pretty(&report).unwrap()).unwrap();
        let bytes: Vec<u8> = payload.words().iter().flat_map(|w| w.to_le_bytes()).collect();
        std::fs::write(out.join("foliage-vs.spv"), bytes).unwrap();
        let fs = naga::front::wgsl::parse_str(&capture_wgsl(&payload)).unwrap();
        let layout = PreciseLayout::from_payloads(&[&payload]).unwrap();
        let plan = plan_companion(wgpu::Backend::Vulkan, PreciseStageKind::Fragment, &fs, "main", &layout, &wgpu::Limits::default(), None).unwrap();
        if let PreciseModuleSource::Spirv { words, .. } = &plan.source {
            std::fs::write(out.join("capture-fs.spv"), words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        }
    }
}

/// Diagnostic separators of the carrier on Vulkan (never product modules): each variant removes
/// only the named carrier instructions from the payload words.
fn variant(words: &[u32], drop_fc2: bool, drop_default: bool, drop_modes: bool) -> Vec<u32> {
    let mut out = words[..5].to_vec();
    let mut i = 5;
    while i < words.len() {
        let n = (words[i] >> 16) as usize;
        let op = words[i] & 0xffff;
        let w = &words[i..i + n];
        let fc2_ext = op == spv::OP_EXTENSION && w[1..].iter().flat_map(|x| x.to_le_bytes()).take_while(|b| *b != 0).collect::<Vec<u8>>() == spv::FC2_EXTENSION.as_bytes();
        let skip = (drop_fc2 && ((op == spv::OP_CAPABILITY && w[1] == spv::CAP_FLOAT_CONTROLS2) || fc2_ext))
            || (drop_default && op == spv::OP_EXECUTION_MODE_ID && w[2] == spv::MODE_FP_FAST_MATH_DEFAULT)
            || (drop_modes && op == spv::OP_DECORATE && w[2] == spv::DEC_FP_FAST_MATH_MODE);
        if !skip {
            out.extend_from_slice(w);
        }
        i += n;
    }
    out
}

#[cfg(not(target_vendor = "apple"))]
#[test]
#[ignore = "requires D2R_PRECISE_VS under D2R_MAP_FIXTURE_ROOT, D2R_PRECISE_FIXTURE and D2R_PRECISE_OUT"]
fn gpu_vulkan_carrier_separators() {
    let out = out_dir().expect("D2R_PRECISE_OUT");
    std::fs::create_dir_all(&out).unwrap();
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    desc.flags = vk_flags();
    let instance = wgpu::Instance::new(desc);
    let adapter = crate::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: false, compatible_surface: None, apply_limit_buckets: false })).unwrap();
    let owner = PreciseOwner::Vulkan(VulkanPreciseOwner::open(&adapter, wgpu::DeviceDescriptor { label: Some("precise Vulkan separators"), required_limits: limits(), ..Default::default() }, PreciseMode::Passthrough).unwrap());
    let fixture = Fixture::load();
    let (payload, _) = foliage_payload();
    let device = owner.device();
    let layout = PreciseLayout::from_payloads(&[&payload]).unwrap();
    let objects = layout.create(device, "precise layout");
    let fs_module = naga::front::wgsl::parse_str(&capture_wgsl(&payload)).unwrap();
    let companion = PreciseStageModule::create_companion(&owner, PreciseStageKind::Fragment, &fs_module, "main", &layout, None).unwrap();
    let outputs = payload.interface().outputs.len();
    let mut rows = Vec::new();
    for (name, words) in [
        ("r2", payload.words().to_vec()),
        ("no-default", variant(payload.words(), false, true, false)),
        ("no-controls", variant(payload.words(), true, true, true)),
    ] {
        let sha256 = words_sha256(&words);
        let plan = PreciseModulePlan { stage: PreciseStageKind::Vertex, route: PreciseRoute::VulkanSpirv, entry: "main".into(), payload_sha256: sha256.clone(), precise: name == "r2", source: PreciseModuleSource::Spirv { words: words.into(), sha256: sha256.clone() } };
        let m = owner.create_module(plan).unwrap();
        let r = draw_route(device, owner.queue(), &objects, &m.module, "main", &companion.module, "main", outputs, &fixture, name);
        let row = match r {
            Ok(a) => {
                std::fs::write(out.join(format!("vulkan-{name}-passthrough-depth.d32f")), &a.depth).unwrap();
                for (i, t) in a.targets.iter().enumerate() {
                    std::fs::write(out.join(format!("vulkan-{name}-passthrough-t{i}.rgba32f")), t).unwrap();
                }
                json!({"variant": name, "sha256": sha256, "driver_received_sha256": m.driver_received_sha256, "coverage_px": coverage(&a.depth), "depth_sha256": bytes_sha256(&a.depth)})
            }
            Err(e) => json!({"variant": name, "sha256": sha256, "error": e}),
        };
        println!("{row}");
        rows.push(row);
    }
    let report = json!({"visibility": "private", "publish": false, "draft": true, "schema": "precise882-vulkan-separators-v1", "adapter": format!("{:?}", owner.adapter_info()), "rows": rows, "driver_receipts": driver::receipts(), "validation_messages": driver::validation_messages()});
    std::fs::write(out.join("GPU-vulkan-separators.private.json"), serde_json::to_string_pretty(&report).unwrap()).unwrap();
}

/// CPU: the DX12 route end to end without a device (HLSL, pinned DXC, SDK validator), and the
/// HLSL text is independent of the HLSL shader model for this program.
#[test]
#[ignore = "requires D2R_PRECISE_VS under D2R_MAP_FIXTURE_ROOT"]
#[cfg(windows)]
fn cpu_dx12_plan_foliage_vs() {
    let (payload, _) = foliage_payload();
    let layout = PreciseLayout::from_payloads(&[&payload]).unwrap();
    let fs = naga::front::wgsl::parse_str(&capture_wgsl(&payload)).unwrap();
    let link = Some(FragmentLink { module: &fs, entry: "main" });
    let plan = dx12::plan_cpu(&payload, &layout, &wgpu::Limits::default(), link).unwrap();
    let PreciseModuleSource::Dxil { hlsl, dxil, hlsl_sha256, dxil_sha256, profile, entry } = &plan.source else { panic!() };
    let mut opts = layout.dx12_hlsl_options(naga::back::hlsl::ShaderModel::V6_7, &wgpu::Limits::default());
    opts.experimental_arithmetic_control_out_results = true;
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(payload.imported_module().unwrap()).unwrap();
    let mut text67 = String::new();
    let pipe = naga::back::hlsl::PipelineOptions { entry_point: Some((naga::ShaderStage::Vertex, "main".into())), multisampled: false };
    let refusals = {
        let mut w = naga::back::hlsl::Writer::new(&mut text67, &opts, &pipe);
        w.set_experimental_arithmetic_control_inline_isolated(true);
        w.write(payload.imported_module().unwrap(), &info, Some(&naga::back::hlsl::FragmentEntryPoint::new(&fs, "main").unwrap())).unwrap();
        w.experimental_arithmetic_control_inline_refusals().to_vec()
    };
    // Dropping the out-result option must refuse, never silently drop `precise`.
    let mut plain = layout.dx12_hlsl_options(naga::back::hlsl::ShaderModel::V6_0, &wgpu::Limits::default());
    plain.experimental_arithmetic_control_out_results = false;
    let mut t = String::new();
    let refused = naga::back::hlsl::Writer::new(&mut t, &plain, &pipe).write(payload.imported_module().unwrap(), &info, None).is_err();
    assert!(refused);
    let report = json!({
        "visibility": "private", "publish": false, "draft": true,
        "payload_sha256": payload.sha256(), "hlsl_sha256": hlsl_sha256, "dxil_sha256": dxil_sha256, "dxil_bytes": dxil.len(),
        "profile": profile, "entry": entry, "precise_declarations": hlsl.matches("precise ").count(),
        "hlsl_sm67_identical": text67 == **hlsl, "writer_refuses_without_out_results": refused,
        "noinline_helpers": hlsl.matches("[noinline]").count(), "inline_refusal_rules": refusals,
    });
    // 891/920: the foliage VS body is straight-line and every DXC-markable predecessor of a
    // controlled operation (per lane, through reaching register stores) is controlled or exact,
    // so the route writes no `[noinline]`.
    assert_eq!(hlsl.matches("[noinline]").count(), 0, "refusal rules {refusals:?}");
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    if let Some(out) = out_dir() {
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("dx12-plan.hlsl"), hlsl.as_bytes()).unwrap();
        std::fs::write(out.join("dx12-plan.dxil"), &dxil[..]).unwrap();
        std::fs::write(out.join("DX12_PLAN.private.json"), serde_json::to_string_pretty(&report).unwrap()).unwrap();
    }
}

fn limits() -> wgpu::Limits {
    wgpu::Limits { max_color_attachments: 8, max_color_attachment_bytes_per_sample: 128, ..Default::default() }
}

/// CPU dry run of the DX12 route on WARP (never a hardware result).
#[test]
#[ignore = "requires D2R_PRECISE_VS under D2R_MAP_FIXTURE_ROOT, D2R_PRECISE_FIXTURE and D2R_PRECISE_OUT"]
#[cfg(windows)]
fn warp_dx12_foliage_vs() {
    let owner = PreciseOwner::Dx12(dx12::Dx12PreciseOwner::open_with(wgpu::Features::empty(), limits(), wgpu::InstanceFlags::empty(), true, PreciseMode::Passthrough).unwrap());
    finish(run_backend(&owner, "warp-dx12"), "warp-dx12");
}

#[test]
#[ignore = "requires D2R_PRECISE_VS under D2R_MAP_FIXTURE_ROOT, D2R_PRECISE_FIXTURE and D2R_PRECISE_OUT"]
#[cfg(windows)]
fn gpu_dx12_foliage_vs() {
    let owner = PreciseOwner::Dx12(dx12::Dx12PreciseOwner::open(wgpu::Features::empty(), limits(), wgpu::InstanceFlags::empty(), PreciseMode::Passthrough).unwrap());
    finish(run_backend(&owner, "dx12"), "dx12");
}

#[test]
#[ignore = "requires D2R_PRECISE_VS under D2R_MAP_FIXTURE_ROOT, D2R_PRECISE_FIXTURE and D2R_PRECISE_OUT"]
#[cfg(not(target_vendor = "apple"))]
fn gpu_vulkan_foliage_vs() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    desc.flags = vk_flags();
    let instance = wgpu::Instance::new(desc);
    let adapter = crate::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .unwrap();
    assert!(matches!(adapter.get_info().device_type, wgpu::DeviceType::DiscreteGpu | wgpu::DeviceType::IntegratedGpu));
    let owner = VulkanPreciseOwner::open(&adapter, wgpu::DeviceDescriptor { label: Some("precise Vulkan owner"), required_limits: limits(), ..Default::default() }, PreciseMode::Passthrough).unwrap();
    let extensions = owner.enabled_extensions.clone();
    let mut report = run_backend(&PreciseOwner::Vulkan(owner), "vulkan");
    report["enabled_extensions"] = json!(extensions);
    finish(report, "vulkan");
}

/// Prepared, not yet run (needs a GPU grant): separates the Vulkan owner, the passthrough
/// mechanics and the payload words. A: imported module with controls removed as naga IR + WGSL
/// capture (fully reflected); B: the same module written by `plan_companion` (passthrough) + the
/// companion capture; C: the payload words + companion. Controls-removed modules are diagnostic.
#[cfg(not(target_vendor = "apple"))]
#[test]
#[ignore = "requires D2R_PRECISE_VS under D2R_MAP_FIXTURE_ROOT, D2R_PRECISE_FIXTURE and D2R_PRECISE_OUT"]
fn gpu_vulkan_route_separators() {
    let out = out_dir().expect("D2R_PRECISE_OUT");
    std::fs::create_dir_all(&out).unwrap();
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    desc.flags = vk_flags();
    let instance = wgpu::Instance::new(desc);
    let adapter = crate::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: false, compatible_surface: None, apply_limit_buckets: false })).unwrap();
    let owner = PreciseOwner::Vulkan(VulkanPreciseOwner::open(&adapter, wgpu::DeviceDescriptor { label: Some("precise Vulkan route separators"), required_limits: limits(), ..Default::default() }, PreciseMode::Passthrough).unwrap());
    let fixture = Fixture::load();
    let (payload, _) = foliage_payload();
    let device = owner.device();
    let layout = PreciseLayout::from_payloads(&[&payload]).unwrap();
    let objects = layout.create(device, "precise layout");
    let wgsl = capture_wgsl(&payload);
    let fs_module = naga::front::wgsl::parse_str(&wgsl).unwrap();
    let fs = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("capture"), source: wgpu::ShaderSource::Wgsl(Cow::Owned(wgsl.clone())) });
    let companion = PreciseStageModule::create_companion(&owner, PreciseStageKind::Fragment, &fs_module, "main", &layout, None).unwrap();
    let mut stripped = (**payload.imported_module().unwrap()).clone();
    for (_, f) in stripped.functions.iter_mut() {
        f.expression_controls.clear();
    }
    for e in stripped.entry_points.iter_mut() {
        e.function.expression_controls.clear();
    }
    let outputs = payload.interface().outputs.len();
    let mut rows = Vec::new();
    let mut record = |name: &str, r: std::result::Result<Readback, String>| {
        let row = match r {
            Ok(a) => {
                std::fs::write(out.join(format!("vulkan-{name}-passthrough-depth.d32f")), &a.depth).unwrap();
                json!({"variant": name, "coverage_px": coverage(&a.depth), "depth_sha256": bytes_sha256(&a.depth)})
            }
            Err(e) => json!({"variant": name, "error": e}),
        };
        println!("{row}");
        rows.push(row);
    };
    let s = scopes(device);
    let a_vs = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("A naga IR"), source: wgpu::ShaderSource::Naga(Cow::Owned(stripped.clone())) });
    let e = pop(s);
    record("A-reflected-naga", if e.is_empty() { draw_route(device, owner.queue(), &objects, &a_vs, "main", &fs, "main", outputs, &fixture, "A") } else { Err(format!("{e:?}")) });
    match plan_companion(wgpu::Backend::Vulkan, PreciseStageKind::Vertex, &stripped, "main", &layout, &device.limits(), None).and_then(|p| owner.create_module(p)) {
        Ok(m) => record("B-passthrough-naga-words", draw_route(device, owner.queue(), &objects, &m.module, "main", &companion.module, "main", outputs, &fixture, "B")),
        Err(e) => record("B-passthrough-naga-words", Err(e.to_string())),
    }
    let m = PreciseStageModule::create(&owner, &payload, &layout, None).unwrap();
    record("C-payload-words", draw_route(device, owner.queue(), &objects, &m.module, &m.entry, &companion.module, "main", outputs, &fixture, "C"));
    let report = json!({"visibility": "private", "publish": false, "draft": true, "schema": "precise882-vulkan-route-separators-v1", "adapter": format!("{:?}", owner.adapter_info()), "rows": rows, "driver_receipts": driver::receipts(), "validation_messages": driver::validation_messages()});
    std::fs::write(out.join("GPU-vulkan-route-separators.private.json"), serde_json::to_string_pretty(&report).unwrap()).unwrap();
}

/// CPU: a compiler `ShaderPayload::ControlledSpirv` stage (the form 883's PreparedGraphics
/// carries) reaches the DX12 DXIL route through `StagePayload` with its controls intact.
#[test]
#[ignore = "requires D2R_PRECISE_VS under D2R_MAP_FIXTURE_ROOT"]
#[cfg(windows)]
fn cpu_stage_payload_dx12_route() {
    let (payload, prepared) = foliage_payload();
    let controlled = shader::shader_payload::ShaderPayload::controlled(&prepared).unwrap();
    let StagePayload::Precise(sp) = StagePayload::from_shader_payload(&controlled).unwrap() else { panic!("precise stage expected") };
    assert_eq!(sp.sha256(), payload.sha256());
    assert_eq!(sp.receipt().bindings, payload.receipt().bindings);
    let layout = PreciseLayout::from_payloads(&[&sp]).unwrap();
    let fs = naga::front::wgsl::parse_str(&capture_wgsl(&sp)).unwrap();
    let link = Some(FragmentLink { module: &fs, entry: "main" });
    let a = dx12::plan_cpu(&sp, &layout, &wgpu::Limits::default(), link).unwrap();
    let b = dx12::plan_cpu(&payload, &layout, &wgpu::Limits::default(), link).unwrap();
    let dx = |p: &PreciseModulePlan| match &p.source { PreciseModuleSource::Dxil { dxil_sha256, hlsl_sha256, .. } => (hlsl_sha256.clone(), dxil_sha256.clone()), _ => panic!() };
    println!("{}", json!({"stage_payload": dx(&a), "prepared_spirv": dx(&b)}));
    assert_eq!(dx(&a), dx(&b), "the payload module and the imported module give the same HLSL/DXIL");
}

// =============================================================================================
// 919: the naga-IR route against the passthrough route for every precise pair in use.
//
// Two owners per backend on the same adapter: `PreciseMode::Passthrough` (882 evidence route:
// renumbered R2 words / pinned-DXC DXIL) and `PreciseMode::NagaIr` (runtime route:
// `ShaderSource::Naga`). Cases: the Foliage23 VS on the genuine export2 fixture (capture stage),
// and every compiler-prepared precise pair the map host creates (shadow casters 895, Standard668
// props 878, map/orb particle pairs 887/904) drawn with the ORIGINAL pair on a deterministic
// synthetic fixture (vertex streams, uniform/storage contents and textures from a fixed
// generator; identical bytes on both routes). A vertex-precise pair is also drawn with the
// authored capture stage. The synthetic fixture is a route-equivalence probe, not a frame.
// =============================================================================================

const SW: u32 = 512;
const SH: u32 = 512;

fn route_limits() -> wgpu::Limits {
    wgpu::Limits { max_color_attachments: 8, max_color_attachment_bytes_per_sample: 128, max_sampled_textures_per_shader_stage: 32, ..Default::default() }
}

fn stage_iface(s: &StagePayload) -> SpirvInterface {
    match s {
        StagePayload::Precise(p) => p.interface().clone(),
        StagePayload::Ordinary { words, .. } => SpirvInterface::scan(words).unwrap(),
    }
}

struct RouteCase {
    label: String,
    vs: StagePayload,
    fs: StagePayload,
    particle: Option<Arc<ParticleData>>,
}

/// Recorded original data of one particle pair: the export_particles CB bank and raw stream of recorded
/// frames (effect world = identity, an orthographic camera framing the recording bounds), the
/// record's VFX76 geometry and its PNG textures (`particle_gpu` binding rules).
struct ParticleData {
    source: String,
    frames: Vec<(usize, Vec<u8>, Vec<u8>)>,
    vb: Arc<[u8]>,
    ib: Arc<[u8]>,
    attrs: Vec<wgpu::VertexAttribute>,
    rows: [Vec<d2r_shader_iridia::resource_contract::BindingManifestEntry>; 2],
    pngs: Vec<PathBuf>,
}

struct RoutePixels {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// Copy of `map_particles::particle_gpu::cb_offset` (VERBATIM product scene_particles647 table).
fn cb_offset(stage: u32, r: u32) -> Option<u64> {
    Some(match (stage, r) {
        (0, 3) => 0,
        (0, 4) => 512,
        (0, 10) => 1024,
        (1, 3) => 2560,
        (1, 4) => 1280,
        (1, 10) => 1536,
        _ => return None,
    })
}

#[cfg(feature = "map-particles")]
fn particle_data(catalogue: &crate::map_particles::Catalogue, of_record: &std::collections::BTreeMap<(String, usize), usize>, pair: usize, prepared: &d2r_shader_iridia::PreparedGraphics) -> Option<ParticleData> {
    use crate::map_particles as mp;
    let ((key, r), _) = of_record.iter().find(|(_, i)| **i == pair)?;
    let effect = &catalogue.effects[key];
    let rec = &effect.records[*r];
    let enabled: Vec<usize> = (0..rec.frames).filter(|f| rec.enabled(*f)).collect();
    let picks: Vec<usize> = [0, enabled.len() / 2, enabled.len().saturating_sub(1)].iter().filter_map(|i| enabled.get(*i).copied()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let b = effect.bounds;
    let c = [(b[0] + b[3]) / 2.0, (b[1] + b[4]) / 2.0, (b[2] + b[5]) / 2.0];
    let half = ((b[3] - b[0]).max(b[4] - b[1]).max(b[5] - b[2]) / 2.0).max(1e-3);
    let s = 0.9 / half;
    let view = mp::mat(&mp::translate([-c[0], -c[1], -c[2]]), &mp::scale([s, s, s * 0.5]));
    let projection = mp::translate([0.0, 0.0, 0.5]);
    let frames = picks
        .into_iter()
        .filter_map(|f| mp::export_particles(rec, f, &mp::ident(), &view, &projection).ok().map(|(bank, stream)| (f, bank.to_vec(), stream.to_vec())))
        .collect::<Vec<_>>();
    let mut rows = [prepared.vertex.binding_layout().ok()?.resources, prepared.fragment.binding_layout().ok()?.resources];
    for rr in &mut rows {
        rr.retain(|x| x.physical_binding_required);
    }
    let (vb, ib) = effect.geometry[*r].clone();
    Some(ParticleData {
        source: format!("{key} record {r}"),
        frames,
        vb,
        ib,
        attrs: mp::particle_gpu::vertex_attributes_with_lighting(rec.billboard(), false),
        rows,
        pngs: effect.textures[*r].clone(),
    })
}

/// Draws one recorded frame of a particle pair with the given stage modules.
#[allow(clippy::too_many_arguments)]
fn draw_route_particle(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, layout: &PreciseLayout, vs: (&wgpu::ShaderModule, &str), fs: (&wgpu::ShaderModule, &str), fs_outputs: &[Varying], data: &ParticleData, frame: usize) -> std::result::Result<Readback, String> {
    use d2r_shader_iridia::resource_contract::{RegisterClass, ResourceContractKind as K};
    use wgpu::util::DeviceExt;
    let (_, bank, stream) = &data.frames[frame];
    let s = scopes(device);
    let objects = layout.create(device, label);
    let mut formats: Vec<Option<wgpu::TextureFormat>> = vec![None; fs_outputs.iter().map(|v| v.location as usize + 1).max().unwrap_or(0)];
    for v in fs_outputs {
        formats[v.location as usize] = Some(target_format(v).ok_or_else(|| format!("fragment output {v:?}"))?);
    }
    let targets: Vec<Option<wgpu::ColorTargetState>> = formats.iter().map(|f| f.map(|format| wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })).collect();
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&objects.pipeline_layout),
        vertex: wgpu::VertexState { module: vs.0, entry_point: Some(vs.1), compilation_options: Default::default(), buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 76, step_mode: wgpu::VertexStepMode::Vertex, attributes: &data.attrs })] },
        primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState { format: wgpu::TextureFormat::Depth32Float, depth_write_enabled: Some(true), depth_compare: Some(wgpu::CompareFunction::LessEqual), stencil: Default::default(), bias: Default::default() }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState { module: fs.0, entry_point: Some(fs.1), compilation_options: Default::default(), targets: &targets }),
        multiview_mask: None,
        cache: None,
    });
    let errors = pop(s);
    if !errors.is_empty() {
        return Err(format!("pipeline: {errors:?}"));
    }
    let s = scopes(device);
    let bank_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("919 export bank"), contents: bank, usage: wgpu::BufferUsages::UNIFORM });
    let stream_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("919 export stream"), contents: stream, usage: wgpu::BufferUsages::STORAGE });
    let zero = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("919 instance zero"), contents: &[0u8; 16], usage: wgpu::BufferUsages::UNIFORM });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("919 linear repeat"), address_mode_u: wgpu::AddressMode::Repeat, address_mode_v: wgpu::AddressMode::Repeat, address_mode_w: wgpu::AddressMode::Repeat, mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, mipmap_filter: wgpu::MipmapFilterMode::Linear, ..Default::default() });
    let mut views: Vec<((u32, u32), wgpu::TextureView)> = Vec::new();
    let mut fallback = Vec::new();
    for group in 0..layout.group_count() {
        for e in layout.entries(group) {
            let row = data.rows.get(group as usize).and_then(|rr| rr.iter().find(|x| x.binding == e.binding));
            let png = match row {
                Some(x) if x.class == RegisterClass::ShaderResource && matches!(x.resource, K::Texture { .. }) && (10..20).contains(&x.register) => Some(data.pngs[(x.register - 10) as usize].clone()),
                _ => None,
            };
            if let Some(path) = png {
                #[cfg(feature = "map-particles")]
                let px = crate::map_particles::particle_gpu::decode_texture_pixels(&std::fs::read(&path).map_err(|e| e.to_string())?).map(|p| (p.width, p.height, p.rgba)).map_err(|e| e.to_string())?;
                #[cfg(not(feature = "map-particles"))]
                let px: (u32, u32, Vec<u8>) = return Err(format!("{} needs map-particles", path.display()));
                let px = RoutePixels { width: px.0, height: px.1, rgba: px.2 };
                let tex = device.create_texture(&wgpu::TextureDescriptor { label: Some("919 original PNG"), size: wgpu::Extent3d { width: px.width, height: px.height, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, texture_binding_view_dimension: None, view_formats: &[] });
                queue.write_texture(tex.as_image_copy(), &px.rgba, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(px.width * 4), rows_per_image: Some(px.height) }, tex.size());
                views.push(((group, e.binding), tex.create_view(&Default::default())));
            } else if !(row.is_some_and(|x| matches!(x.resource, K::ConstantBuffer { .. } | K::RawBuffer { .. } | K::Sampler { .. })) || e.binding == 127) {
                // Soft-depth t38 and anything without an original source: synthetic, same on both routes.
                fallback.push(((group, e.binding), synthetic_resource(device, queue, &e, &mut Gen::regime(label.split(" route=").next().unwrap(), u64::from(group) << 16 | u64::from(e.binding), 1))?));
            }
        }
    }
    let mut groups = Vec::new();
    for group in 0..layout.group_count() {
        let mut entries = Vec::new();
        for e in layout.entries(group) {
            let row = data.rows.get(group as usize).and_then(|rr| rr.iter().find(|x| x.binding == e.binding));
            let resource = if e.binding == 127 && row.is_none() {
                zero.as_entire_binding()
            } else if let Some(v) = views.iter().find(|(k, _)| *k == (group, e.binding)) {
                wgpu::BindingResource::TextureView(&v.1)
            } else if let Some((_, (b, v, smp))) = fallback.iter().find(|(k, _)| *k == (group, e.binding)) {
                match (b, v, smp) {
                    (Some(b), _, _) => b.as_entire_binding(),
                    (_, Some(v), _) => wgpu::BindingResource::TextureView(v),
                    (_, _, Some(s)) => wgpu::BindingResource::Sampler(s),
                    _ => unreachable!(),
                }
            } else {
                match row.map(|x| (&x.resource, x.register)) {
                    Some((K::ConstantBuffer { bound_bytes }, reg)) => {
                        let offset = cb_offset(group, reg).ok_or_else(|| format!("CB page group {group} register {reg}"))?;
                        wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &bank_buf, offset, size: std::num::NonZeroU64::new(u64::from(*bound_bytes)) })
                    }
                    Some((K::RawBuffer { .. }, _)) => stream_buf.as_entire_binding(),
                    Some((K::Sampler { .. }, _)) => wgpu::BindingResource::Sampler(&sampler),
                    other => return Err(format!("particle binding ({group}, {}) {other:?}", e.binding)),
                }
            };
            entries.push(wgpu::BindGroupEntry { binding: e.binding, resource });
        }
        groups.push(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("919 particle group"), layout: &objects.bind_group_layouts[group as usize], entries: &entries }));
    }
    let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("919 VFX76"), contents: &data.vb, usage: wgpu::BufferUsages::VERTEX });
    let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("919 indices"), contents: &data.ib, usage: wgpu::BufferUsages::INDEX });
    let extent = wgpu::Extent3d { width: SW, height: SH, depth_or_array_layers: 1 };
    let tex = |format, label| device.create_texture(&wgpu::TextureDescriptor { label: Some(label), size: extent, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, texture_binding_view_dimension: None, view_formats: &[] });
    let colors: Vec<Option<wgpu::Texture>> = formats.iter().map(|f| f.map(|f| tex(f, "919 target"))).collect();
    let depth = tex(wgpu::TextureFormat::Depth32Float, "919 depth");
    let cviews: Vec<Option<wgpu::TextureView>> = colors.iter().map(|t| t.as_ref().map(|t| t.create_view(&Default::default()))).collect();
    let depth_view = depth.create_view(&Default::default());
    let mut enc = device.create_command_encoder(&Default::default());
    {
        let attachments: Vec<_> = cviews.iter().map(|v| v.as_ref().map(|v| wgpu::RenderPassColorAttachment { view: v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } })).collect();
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &attachments,
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &depth_view, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }), stencil_ops: None }),
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        for (i, bg) in groups.iter().enumerate() {
            pass.set_bind_group(i as u32, bg, &[]);
        }
        pass.set_vertex_buffer(0, vb.slice(..));
        pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..(data.ib.len() / 4) as u32, 0, 0..1);
    }
    let mut reads = Vec::new();
    for t in colors.iter().flatten().chain(std::iter::once(&depth)) {
        let bpp = t.format().block_copy_size(Some(wgpu::TextureAspect::All)).unwrap_or(4);
        let buf = device.create_buffer(&wgpu::BufferDescriptor { label: Some("919 readback"), size: u64::from(SW * bpp * SH), usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        enc.copy_texture_to_buffer(t.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SW * bpp), rows_per_image: Some(SH) } }, extent);
        reads.push(buf);
    }
    let Some(sub) = queue.submit([enc.finish()]) else {
        return Err(format!("draw submission failed: {:?}", pop(s)));
    };
    let rx: Vec<_> = reads.iter().map(|b| { let (tx, rx) = std::sync::mpsc::channel(); b.slice(..).map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); }); rx }).collect();
    device.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(std::time::Duration::from_secs(60)) }).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for (i, r) in rx.iter().enumerate() {
        r.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        out.push(reads[i].slice(..).get_mapped_range().map_err(|e| e.to_string())?.to_vec());
    }
    let errors = pop(s);
    if !errors.is_empty() {
        return Err(format!("draw: {errors:?}"));
    }
    let depth = out.pop().unwrap();
    Ok(Readback { targets: out, depth })
}
/// A controlled pair the host creates without `create_pair` (Standard668, or particle pairs whose
/// controls are NoContraction-only and declare no FloatControls2): words + reflected module.
struct RawStage {
    words: Arc<[u32]>,
    module: naga::Module,
    entry: String,
    digest: String,
}
struct RawRouteCase {
    label: String,
    vs: RawStage,
    fs: RawStage,
    particle: Option<Arc<ParticleData>>,
}

/// Every precise pair the map host creates, prepared for `backend` (`vulkan` | `dx12`).
fn route_cases(backend: &str) -> (Vec<RouteCase>, Vec<RawRouteCase>, Vec<Value>) {
    let mut cases = Vec::new();
    let mut raw = Vec::new();
    let mut notes = Vec::new();
    #[cfg(feature = "map-shadow")]
    {
        let p = crate::map_shadows::CasterPrograms::prepare(&root(), backend).unwrap();
        cases.push(RouteCase {
            label: "caster".into(),
            vs: StagePayload::from_shader_payload(p.prepared.vertex.payload()).unwrap(),
            fs: StagePayload::from_shader_payload(p.prepared.fragment.payload()).unwrap(),
            particle: None,
        });
    }
    #[cfg(feature = "map-particles")]
    {
        use crate::map_particles as mp;
        let keys: std::collections::BTreeSet<String> = mp::BUNDLES.iter().chain(mp::experience_orbs::ORB_BUNDLES.iter()).map(|(k, _)| k.to_string()).collect();
        let catalogue = mp::Catalogue::load_with(&root(), &keys, false).unwrap();
        let (pairs, of_record, receipt) = mp::particle_gpu::prepare_pairs(&catalogue, &root()).unwrap();
        notes.push(json!({"particles_prepare": receipt}));
        for (i, p) in pairs.iter().enumerate() {
            let label = format!("particle pair{i} {}/{}", &p.vs.identity().dxbc_sha256[..12], &p.ps.identity().dxbc_sha256[..12]);
            let particle = particle_data(&catalogue, &of_record, i, &p.prepared).map(Arc::new);
            notes.push(json!({"case": label, "recorded_source": particle.as_ref().map(|d| (d.source.clone(), d.frames.iter().map(|f| f.0).collect::<Vec<_>>()))}));
            match (StagePayload::from_shader_payload(p.prepared.vertex.payload()), StagePayload::from_shader_payload(p.prepared.fragment.payload())) {
                (Ok(vs), Ok(fs)) if matches!(vs, StagePayload::Precise(_)) || matches!(fs, StagePayload::Precise(_)) => cases.push(RouteCase { label, vs, fs, particle }),
                (vs, fs) => {
                    // Not an FC2 precise pair: the host creates it with create_shader_module
                    // (ShaderSource::Naga before and after 919). Compared as words vs naga IR.
                    let stage = |s: &d2r_shader_iridia::shader_payload::ShaderPayload| {
                        let d2r_shader_iridia::shader_payload::ShaderPayload::ControlledSpirv { words, .. } = s else { return None };
                        let module = s.module().ok()?;
                        let entry = module.entry_points.first()?.name.clone();
                        Some(RawStage { words: words.clone(), module, entry, digest: words_sha256(words) })
                    };
                    let why = [vs.err().map(|e| e.to_string()), fs.err().map(|e| e.to_string())];
                    match (stage(p.prepared.vertex.payload()), stage(p.prepared.fragment.payload())) {
                        (Some(v), Some(f)) => {
                            notes.push(json!({"case": label, "create_pair": why, "compared_as": "raw controlled words vs naga IR"}));
                            raw.push(RawRouteCase { label, vs: v, fs: f, particle });
                        }
                        _ => notes.push(json!({"case": label, "create_pair": why, "skipped": "not controlled SPIR-V"})),
                    }
                }
            }
        }
    }
    #[cfg(feature = "map-traversal")]
    {
        let export = PathBuf::from(std::env::var_os("D2R_PRECISE_STAGE_EXPORT").expect("D2R_PRECISE_STAGE_EXPORT: the authored scene STAGE_EXPORT manifest (map-traversal --stage-export)"));
        let s = crate::map_standard::StandardProgram::load(&root(), &export).unwrap();
        let st = |x: &crate::map_standard::StandardStage| RawStage { words: x.words.clone(), module: x.module.clone(), entry: x.entry.clone(), digest: x.payload_sha256.clone() };
        raw.push(RawRouteCase { label: "standard668".into(), vs: st(&s.vertex), fs: st(&s.fragment), particle: None });
    }
    let _ = backend;
    (cases, raw, notes)
}

/// Data regimes of the synthetic fixture (the same bytes on both routes): 0 = [-1, 1],
/// 1 = [0, 1], 2 = [0, 16], 3 = identity-matrix pattern (1.0 on every 4x4 diagonal, small
/// values elsewhere), 4 = affine-screen pattern (each float4 = (x, y, small z >= 0, 1); keeps a
/// positive clip w through chains of row transforms). All values are exact binary fractions.
const REGIMES: u32 = 5;

/// Deterministic generator (xorshift64*), seeded per case, resource and regime.
struct Gen(u64, u32, u64);
impl Gen {
    fn regime(label: &str, salt: u64, regime: u32) -> Self {
        let mut h = 0xcbf29ce484222325u64 ^ salt.wrapping_mul(0x9e3779b97f4a7c15) ^ u64::from(regime) << 56;
        for b in label.bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
        }
        Self(h | 1, regime, 0)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545f4914f6cdd1d)
    }
    fn f(&mut self) -> f32 {
        let u = ((self.next() >> 40) % 513) as f32 / 256.0 - 1.0;
        let i = self.2;
        self.2 += 1;
        match self.1 {
            0 => u,
            1 => u.abs(),
            2 => u.abs() * 16.0,
            3 => {
                if (i % 16) % 5 == 0 {
                    1.0
                } else {
                    u / 8.0
                }
            }
            _ => match i % 4 {
                0 | 1 => u,
                2 => u.abs() / 4.0,
                _ => 1.0,
            },
        }
    }
    fn floats(&mut self, n: usize) -> Vec<u8> {
        (0..n).flat_map(|_| self.f().to_le_bytes()).collect()
    }
}

fn target_format(v: &Varying) -> Option<wgpu::TextureFormat> {
    use wgpu::TextureFormat as T;
    Some(match (v.scalar, v.components) {
        (ScalarKind::F32, 1) => T::R32Float,
        (ScalarKind::F32, 2 | 3) => T::Rg32Float,
        (ScalarKind::F32, 4) => T::Rgba32Float,
        (ScalarKind::U32, 1) => T::R32Uint,
        (ScalarKind::U32, 2 | 3) => T::Rg32Uint,
        (ScalarKind::U32, 4) => T::Rgba32Uint,
        (ScalarKind::I32, 1) => T::R32Sint,
        (ScalarKind::I32, 2 | 3) => T::Rg32Sint,
        (ScalarKind::I32, 4) => T::Rgba32Sint,
        _ => return None,
    })
}
fn vertex_format(v: &Varying) -> Option<wgpu::VertexFormat> {
    use wgpu::VertexFormat as V;
    Some(match (v.scalar, v.components) {
        (ScalarKind::F32, 1) => V::Float32,
        (ScalarKind::F32, 2) => V::Float32x2,
        (ScalarKind::F32, 3) => V::Float32x3,
        (ScalarKind::F32, 4) => V::Float32x4,
        (ScalarKind::U32, 1) => V::Uint32,
        (ScalarKind::U32, 2) => V::Uint32x2,
        (ScalarKind::U32, 3) => V::Uint32x3,
        (ScalarKind::U32, 4) => V::Uint32x4,
        (ScalarKind::I32, 1) => V::Sint32,
        (ScalarKind::I32, 2) => V::Sint32x2,
        (ScalarKind::I32, 3) => V::Sint32x3,
        (ScalarKind::I32, 4) => V::Sint32x4,
        _ => return None,
    })
}

/// Synthetic resources for one layout entry (identical bytes for both routes).
fn synthetic_resource(device: &wgpu::Device, queue: &wgpu::Queue, e: &wgpu::BindGroupLayoutEntry, g: &mut Gen) -> std::result::Result<(Option<wgpu::Buffer>, Option<wgpu::TextureView>, Option<wgpu::Sampler>), String> {
    use wgpu::util::DeviceExt;
    match e.ty {
        wgpu::BindingType::Buffer { ty, min_binding_size, .. } => {
            let floats = match ty {
                wgpu::BufferBindingType::Uniform => (min_binding_size.map_or(256, |n| n.get()).max(16).div_ceil(16) * 4) as usize,
                _ => 65536,
            };
            let usage = match ty {
                wgpu::BufferBindingType::Uniform => wgpu::BufferUsages::UNIFORM,
                _ => wgpu::BufferUsages::STORAGE,
            };
            // The compiler draw transport (binding 127: first-instance base, 16 B) is zero, as the
            // host writes it for a draw with first_instance 0; a random base would index arrays
            // far out of bounds.
            let contents = if e.binding == 127 { vec![0u8; floats * 4] } else { g.floats(floats) };
            Ok((Some(device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("919 synthetic buffer"), contents: &contents, usage })), None, None))
        }
        wgpu::BindingType::Sampler(kind) => {
            let compare = matches!(kind, wgpu::SamplerBindingType::Comparison).then_some(wgpu::CompareFunction::LessEqual);
            let linear = !matches!(kind, wgpu::SamplerBindingType::NonFiltering);
            let f = if linear { wgpu::FilterMode::Linear } else { wgpu::FilterMode::Nearest };
            Ok((None, None, Some(device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("919 synthetic sampler"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                address_mode_w: wgpu::AddressMode::Repeat,
                mag_filter: f,
                min_filter: f,
                compare,
                ..Default::default()
            }))))
        }
        wgpu::BindingType::Texture { sample_type, view_dimension, multisampled } => {
            if multisampled {
                return Err("multisampled texture in a precise layout".into());
            }
            use wgpu::TextureViewDimension as D;
            let (dimension, size) = match view_dimension {
                D::D1 => (wgpu::TextureDimension::D1, (8, 1, 1)),
                D::D2 => (wgpu::TextureDimension::D2, (8, 8, 1)),
                D::D2Array => (wgpu::TextureDimension::D2, (8, 8, 2)),
                D::Cube => (wgpu::TextureDimension::D2, (8, 8, 6)),
                D::CubeArray => (wgpu::TextureDimension::D2, (8, 8, 12)),
                D::D3 => (wgpu::TextureDimension::D3, (8, 8, 8)),
            };
            let (format, bpp) = match sample_type {
                wgpu::TextureSampleType::Float { .. } => (wgpu::TextureFormat::Rgba8Unorm, 4u32),
                wgpu::TextureSampleType::Depth => (wgpu::TextureFormat::Depth32Float, 4),
                wgpu::TextureSampleType::Sint => (wgpu::TextureFormat::Rgba32Sint, 16),
                wgpu::TextureSampleType::Uint => (wgpu::TextureFormat::Rgba32Uint, 16),
            };
            let depth = format == wgpu::TextureFormat::Depth32Float;
            if depth && dimension != wgpu::TextureDimension::D2 {
                return Err(format!("depth texture with view {view_dimension:?}"));
            }
            let extent = wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: size.2 };
            let usage = wgpu::TextureUsages::TEXTURE_BINDING | if depth { wgpu::TextureUsages::RENDER_ATTACHMENT } else { wgpu::TextureUsages::COPY_DST };
            let tex = device.create_texture(&wgpu::TextureDescriptor { label: Some("919 synthetic texture"), size: extent, mip_level_count: 1, sample_count: 1, dimension, format, usage, texture_binding_view_dimension: None, view_formats: &[] });
            if depth {
                let mut enc = device.create_command_encoder(&Default::default());
                for layer in 0..size.2 {
                    let v = tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(D::D2), base_array_layer: layer, array_layer_count: Some(1), ..Default::default() });
                    let d = 0.25 + 0.5 * (g.next() % 3) as f32 / 2.0;
                    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("919 synthetic depth"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &v, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(d), store: wgpu::StoreOp::Store }), stencil_ops: None }),
                        ..Default::default()
                    });
                }
                queue.submit([enc.finish()]).ok_or("synthetic depth submission failed")?;
            } else {
                let texels = (size.0 * size.1 * size.2) as usize;
                let data: Vec<u8> = match format {
                    wgpu::TextureFormat::Rgba8Unorm => (0..texels * 4).map(|_| (g.next() >> 56) as u8).collect(),
                    _ => (0..texels * 4).flat_map(|_| ((g.next() >> 61) as u32).to_le_bytes()).collect(),
                };
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                    &data,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size.0 * bpp), rows_per_image: Some(size.1) },
                    extent,
                );
            }
            let view = tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(view_dimension), ..Default::default() });
            Ok((None, Some(view), None))
        }
        other => Err(format!("binding type {other:?} in a precise layout")),
    }
}

/// Draws `triangles` synthetic triangles with the given stage modules on the receipt layout and
/// reads back every color target and the depth target.
#[allow(clippy::too_many_arguments)]
fn draw_synthetic(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    layout: &PreciseLayout,
    vs: (&wgpu::ShaderModule, &str),
    vs_inputs: &[Varying],
    fs: (&wgpu::ShaderModule, &str),
    fs_outputs: &[Varying],
    triangles: u32,
    regime: u32,
) -> std::result::Result<Readback, String> {
    use wgpu::util::DeviceExt;
    let s = scopes(device);
    let objects = layout.create(device, label);
    let mut stride = 0u64;
    let mut attributes = Vec::new();
    for v in vs_inputs {
        let format = vertex_format(v).ok_or_else(|| format!("vertex input {v:?}"))?;
        attributes.push(wgpu::VertexAttribute { format, offset: stride, shader_location: v.location });
        stride += format.size();
    }
    let max_loc = fs_outputs.iter().map(|v| v.location).max().unwrap_or(0);
    if max_loc >= 8 {
        return Err("fragment output location above 7".into());
    }
    let mut formats: Vec<Option<wgpu::TextureFormat>> = vec![None; if fs_outputs.is_empty() { 0 } else { max_loc as usize + 1 }];
    for v in fs_outputs {
        formats[v.location as usize] = Some(target_format(v).ok_or_else(|| format!("fragment output {v:?}"))?);
    }
    let targets: Vec<Option<wgpu::ColorTargetState>> = formats.iter().map(|f| f.map(|format| wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })).collect();
    let buffers = [Some(wgpu::VertexBufferLayout { array_stride: stride.max(4), step_mode: wgpu::VertexStepMode::Vertex, attributes: &attributes })];
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&objects.pipeline_layout),
        vertex: wgpu::VertexState { module: vs.0, entry_point: Some(vs.1), compilation_options: Default::default(), buffers: if attributes.is_empty() { &[] } else { &buffers } },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState { format: wgpu::TextureFormat::Depth32Float, depth_write_enabled: Some(true), depth_compare: Some(wgpu::CompareFunction::LessEqual), stencil: Default::default(), bias: Default::default() }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState { module: fs.0, entry_point: Some(fs.1), compilation_options: Default::default(), targets: &targets }),
        multiview_mask: None,
        cache: None,
    });
    let errors = pop(s);
    if !errors.is_empty() {
        return Err(format!("pipeline: {errors:?}"));
    }
    let s = scopes(device);
    let mut keep = Vec::new();
    let mut groups = Vec::new();
    for group in 0..layout.group_count() {
        let entries = layout.entries(group);
        let mut owned = Vec::new();
        for e in &entries {
            owned.push((e.binding, synthetic_resource(device, queue, e, &mut Gen::regime(label.split(" route=").next().unwrap(), u64::from(group) << 16 | u64::from(e.binding), regime))?));
        }
        let bg_entries: Vec<wgpu::BindGroupEntry> = owned
            .iter()
            .map(|(binding, (b, v, smp))| wgpu::BindGroupEntry {
                binding: *binding,
                resource: match (b, v, smp) {
                    (Some(b), _, _) => b.as_entire_binding(),
                    (_, Some(v), _) => wgpu::BindingResource::TextureView(v),
                    (_, _, Some(s)) => wgpu::BindingResource::Sampler(s),
                    _ => unreachable!(),
                },
            })
            .collect();
        groups.push(device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("919 synthetic group"), layout: &objects.bind_group_layouts[group as usize], entries: &bg_entries }));
        keep.push(owned);
    }
    let mut g = Gen::regime(label.split(" route=").next().unwrap(), 0xfeed, regime);
    let vertices = triangles * 3;
    let mut vdata = Vec::with_capacity((stride * u64::from(vertices)) as usize);
    for _ in 0..vertices {
        for v in vs_inputs {
            for _ in 0..v.components {
                match v.scalar {
                    ScalarKind::F32 => vdata.extend_from_slice(&g.f().to_le_bytes()),
                    _ => vdata.extend_from_slice(&((g.next() >> 61) as u32).to_le_bytes()),
                }
            }
        }
    }
    if vdata.is_empty() {
        vdata.resize(4, 0);
    }
    let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("919 synthetic vertices"), contents: &vdata, usage: wgpu::BufferUsages::VERTEX });
    let extent = wgpu::Extent3d { width: SW, height: SH, depth_or_array_layers: 1 };
    let tex = |format, label| device.create_texture(&wgpu::TextureDescriptor { label: Some(label), size: extent, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, texture_binding_view_dimension: None, view_formats: &[] });
    let colors: Vec<Option<wgpu::Texture>> = formats.iter().map(|f| f.map(|f| tex(f, "919 target"))).collect();
    let depth = tex(wgpu::TextureFormat::Depth32Float, "919 depth");
    let views: Vec<Option<wgpu::TextureView>> = colors.iter().map(|t| t.as_ref().map(|t| t.create_view(&Default::default()))).collect();
    let depth_view = depth.create_view(&Default::default());
    let mut enc = device.create_command_encoder(&Default::default());
    {
        let attachments: Vec<_> = views
            .iter()
            .map(|v| v.as_ref().map(|v| wgpu::RenderPassColorAttachment { view: v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } }))
            .collect();
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &attachments,
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment { view: &depth_view, depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }), stencil_ops: None }),
            ..Default::default()
        });
        pass.set_pipeline(&pipeline);
        for (i, bg) in groups.iter().enumerate() {
            pass.set_bind_group(i as u32, bg, &[]);
        }
        if !attributes.is_empty() {
            pass.set_vertex_buffer(0, vb.slice(..));
        }
        pass.draw(0..vertices, 0..1);
    }
    let mut reads = Vec::new();
    for t in colors.iter().flatten().chain(std::iter::once(&depth)) {
        let bpp = t.format().block_copy_size(Some(wgpu::TextureAspect::All)).unwrap_or(4);
        let buf = device.create_buffer(&wgpu::BufferDescriptor { label: Some("919 readback"), size: u64::from(SW * bpp * SH), usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        enc.copy_texture_to_buffer(t.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SW * bpp), rows_per_image: Some(SH) } }, extent);
        reads.push(buf);
    }
    let Some(sub) = queue.submit([enc.finish()]) else {
        return Err(format!("draw submission failed: {:?}", pop(s)));
    };
    let rx: Vec<_> = reads.iter().map(|b| { let (tx, rx) = std::sync::mpsc::channel(); b.slice(..).map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); }); rx }).collect();
    device.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(std::time::Duration::from_secs(60)) }).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for (i, r) in rx.iter().enumerate() {
        r.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        out.push(reads[i].slice(..).get_mapped_range().map_err(|e| e.to_string())?.to_vec());
    }
    let errors = pop(s);
    if !errors.is_empty() {
        return Err(format!("draw: {errors:?}"));
    }
    drop(keep);
    let depth = out.pop().unwrap();
    Ok(Readback { targets: out, depth })
}

/// Authored capture stage for a vertex stage whose user outputs are all perspective f32.
/// Authored capture stages for the perspective-f32 user outputs of a vertex stage, seven per
/// stage (eight color targets with SV_Position); other outputs are not captured.
fn capture_chunks(iface: &SpirvInterface) -> Vec<(String, usize)> {
    let eligible: Vec<Varying> = iface.outputs.iter().filter(|v| v.scalar == ScalarKind::F32 && v.interpolation == Interpolation::Perspective && !v.centroid && !v.sample).cloned().collect();
    let chunks: Vec<&[Varying]> = if eligible.is_empty() { vec![&[][..]] } else { eligible.chunks(7).collect() };
    chunks
        .into_iter()
        .filter_map(|c| {
            let mut sub = iface.clone();
            sub.outputs = c.to_vec();
            capture_wgsl_iface(&sub).map(|s| (s, c.len()))
        })
        .collect()
}

fn capture_wgsl_iface(iface: &SpirvInterface) -> Option<String> {
    if iface.outputs.len() > 7 || iface.outputs.iter().any(|v| v.scalar != ScalarKind::F32 || v.interpolation != Interpolation::Perspective || v.centroid || v.sample) {
        return None;
    }
    let ty = |n: u32| if n == 1 { "f32".to_string() } else { format!("vec{n}<f32>") };
    let widen = |name: &str, n: u32| match n {
        1 => format!("vec4<f32>({name}, 0.0, 0.0, 0.0)"),
        2 => format!("vec4<f32>({name}, 0.0, 0.0)"),
        3 => format!("vec4<f32>({name}, 0.0)"),
        _ => name.to_string(),
    };
    let mut s = String::from("struct In {\n    @builtin(position) pos: vec4<f32>,\n");
    for v in &iface.outputs {
        s += &format!("    @location({}) o{}: {},\n", v.location, v.location, ty(v.components));
    }
    s += "};\nstruct Out {\n    @location(0) t0: vec4<f32>,\n";
    for (i, _) in iface.outputs.iter().enumerate() {
        s += &format!("    @location({}) t{}: vec4<f32>,\n", i + 1, i + 1);
    }
    s += "};\n@fragment\nfn main(i: In) -> Out {\n    var o: Out;\n    o.t0 = i.pos;\n";
    for (k, v) in iface.outputs.iter().enumerate() {
        s += &format!("    o.t{} = {};\n", k + 1, widen(&format!("i.o{}", v.location), v.components));
    }
    Some(s + "    return o;\n}\n")
}

fn compare_readbacks(a: &std::result::Result<Readback, String>, b: &std::result::Result<Readback, String>) -> Value {
    match (a, b) {
        (Ok(a), Ok(b)) => json!({
            "coverage_px": [coverage(&a.depth), coverage(&b.depth)],
            "depth_words_differing": word_diff(&a.depth, &b.depth),
            "target_words_differing": a.targets.iter().zip(&b.targets).map(|(x, y)| word_diff(x, y)).collect::<Vec<_>>(),
            "nonzero_target_words": a.targets.iter().map(|t| t.chunks_exact(4).filter(|c| c.iter().any(|x| *x != 0)).count()).collect::<Vec<_>>(),
            "identical": a.depth == b.depth && a.targets == b.targets,
        }),
        (a, b) => json!({"passthrough_error": a.as_ref().err(), "naga_ir_error": b.as_ref().err(), "identical": false}),
    }
}

/// Per-regime comparison; identical only if every regime is identical and one covers pixels.
fn compare_regimes(a: &[std::result::Result<Readback, String>], b: &[std::result::Result<Readback, String>]) -> Value {
    let rows: Vec<Value> = a.iter().zip(b).map(|(x, y)| compare_readbacks(x, y)).collect();
    let covered = rows.iter().filter_map(|r| r["coverage_px"][0].as_u64()).max().unwrap_or(0);
    let identical = !rows.is_empty() && rows.iter().all(|r| r["identical"] == true) && covered > 0;
    json!({"identical": identical, "max_coverage_px": covered, "regimes": rows})
}

/// One generic case on both owners.
fn run_case(pt: &PreciseOwner, nir: &PreciseOwner, case: &RouteCase) -> Value {
    let vs_if = stage_iface(&case.vs);
    let fs_if = stage_iface(&case.fs);
    let mut row = json!({"case": case.label, "vs_precise": matches!(case.vs, StagePayload::Precise(_)), "fs_precise": matches!(case.fs, StagePayload::Precise(_)),
        "vs_inputs": vs_if.inputs.len(), "fs_outputs": fs_if.outputs.len()});
    let synthetic = case.particle.is_none();
    let (vs_loop, fs_loop) = (module_has_loop(case.vs.module()), module_has_loop(case.fs.module()));
    row["loops"] = json!({"vs": vs_loop, "fs": fs_loop});
    if synthetic && (vs_loop || fs_loop) {
        row["pair_draw"] = json!({"identical": false, "skipped": "loops with synthetic data (passthrough words have no loop bounding)"});
        return row;
    }
    let mut draws: Vec<Vec<std::result::Result<Readback, String>>> = Vec::new();
    let mut captures: Vec<Option<Vec<std::result::Result<Readback, String>>>> = Vec::new();
    for (tag, owner) in [("passthrough", pt), ("naga-ir", nir)] {
        let t = Instant::now();
        let mods = match create_pair(owner, &case.vs, &case.fs) {
            Ok(m) => m,
            Err(e) => {
                row[tag] = json!({"create_error": e.to_string()});
                draws.push((0..REGIMES).map(|_| Err(format!("create_pair: {e}"))).collect());
                captures.push(None);
                continue;
            }
        };
        row[tag] = json!({"create_ms": t.elapsed().as_secs_f64() * 1e3, "vertex": mods.vertex.summary(), "fragment": mods.fragment.summary()});
        if let (Some(out), PreciseModuleSource::Dxil { hlsl, .. }) = (out_dir(), &mods.vertex.plan.source) {
            let _ = std::fs::write(out.join(format!("{}-vs.hlsl", case.label.replace([' ', '/'], "_"))), hlsl.as_bytes());
        }
        let label = format!("{} route={tag}", case.label);
        draws.push(match &case.particle {
            Some(d) => (0..d.frames.len()).map(|f| draw_route_particle(owner.device(), owner.queue(), &label, &mods.layout, (&mods.vertex.module, &mods.vertex.entry), (&mods.fragment.module, &mods.fragment.entry), &fs_if.outputs, d, f)).collect(),
            None => (0..REGIMES).map(|r| draw_synthetic(owner.device(), owner.queue(), &label, &mods.layout, (&mods.vertex.module, &mods.vertex.entry), &vs_if.inputs, (&mods.fragment.module, &mods.fragment.entry), &fs_if.outputs, 2048, r)).collect(),
        });
        // Vertex-precise pairs: the VS outputs themselves through the authored capture stage.
        // The VS is created again, linked to the capture stage (DX12 passthrough prunes outputs
        // the linked fragment stage does not read).
        let capture = match &case.vs {
            StagePayload::Precise(p) => {
                let mut all = Vec::new();
                for (k, (wgsl, n)) in capture_chunks(&vs_if).into_iter().enumerate() {
                    let fs_module = naga::front::wgsl::parse_str(&wgsl).unwrap();
                    let link = FragmentLink { module: &fs_module, entry: "main" };
                    let made = PreciseStageModule::create(owner, p, &mods.layout, Some(link))
                        .and_then(|v| Ok((v, PreciseStageModule::create_companion(owner, PreciseStageKind::Fragment, &fs_module, "main", &mods.layout, None)?)))
                        .map_err(|e| e.to_string());
                    let outs: Vec<Varying> = (0..=n as u32).map(|l| Varying { location: l, components: 4, scalar: ScalarKind::F32, interpolation: Interpolation::Perspective, centroid: false, sample: false }).collect();
                    match made {
                        Ok((v, c)) => match &case.particle {
                            Some(d) => all.extend((0..d.frames.len()).map(|f| draw_route_particle(owner.device(), owner.queue(), &format!("{label} capture{k}"), &mods.layout, (&v.module, &v.entry), (&c.module, &c.entry), &outs, d, f))),
                            None => all.extend((0..REGIMES).map(|r| draw_synthetic(owner.device(), owner.queue(), &format!("{label} capture{k}"), &mods.layout, (&v.module, &v.entry), &vs_if.inputs, (&c.module, &c.entry), &outs, 2048, r))),
                        },
                        Err(e) => all.extend((0..REGIMES).map(|_| Err(e.clone()))),
                    }
                }
                Some(all)
            }
            _ => None,
        };
        captures.push(capture);
    }
    row["pair_draw"] = compare_regimes(&draws[0], &draws[1]);
    if let (Some(a), Some(b)) = (&captures[0], &captures[1]) {
        row["vs_capture"] = compare_regimes(a, b);
    }
    row
}

/// True if the entry point (or any function) contains a loop. Synthetic data must not drive a
/// loop: passthrough words carry no loop bounding, and a random trip count hangs the GPU.
fn module_has_loop(module: &naga::Module) -> bool {
    fn block(b: &naga::Block) -> bool {
        b.iter().any(|s| match s {
            naga::Statement::Loop { .. } => true,
            naga::Statement::Block(x) => block(x),
            naga::Statement::If { accept, reject, .. } => block(accept) || block(reject),
            naga::Statement::Switch { cases, .. } => cases.iter().any(|c| block(&c.body)),
            _ => false,
        })
    }
    module.functions.iter().any(|(_, f)| block(&f.body)) || module.entry_points.iter().any(|e| block(&e.function.body))
}

/// A pair the host creates itself (Standard668 via `StandardPipeline::new_on`, NoContraction-only
/// particle pairs via `create_shader_module`): Vulkan passthrough = the words with renumbered bindings
/// (evidence route), naga IR = `ShaderSource::Naga` of the reflected modules. On DX12 these pairs
/// were naga IR before and after 919 (no passthrough route), so only Vulkan compares.
fn run_raw(pt: &PreciseOwner, nir: &PreciseOwner, case: &RawRouteCase) -> Value {
    let label = case.label.as_str();
    let mut row = json!({"case": label, "kind": "raw controlled pair", "vs_controls": module_controls(&case.vs.module), "fs_controls": module_controls(&case.fs.module)});
    let layout = match PreciseLayout::from_receipts(&[(PreciseStageKind::Vertex, &bindings_from_module(&case.vs.module).unwrap()), (PreciseStageKind::Fragment, &bindings_from_module(&case.fs.module).unwrap())]) {
        Ok(l) => l,
        Err(e) => {
            row["pair_draw"] = json!({"layout_error": e.to_string(), "identical": false});
            return row;
        }
    };
    let vs_if = SpirvInterface::scan(&case.vs.words).unwrap();
    let fs_if = SpirvInterface::scan(&case.fs.words).unwrap();
    row["vs_fc2"] = json!(vs_if.capabilities.contains(&spv::CAP_FLOAT_CONTROLS2));
    row["fs_fc2"] = json!(fs_if.capabilities.contains(&spv::CAP_FLOAT_CONTROLS2));
    let synthetic = case.particle.is_none();
    let (vs_loop, fs_loop) = (module_has_loop(&case.vs.module), module_has_loop(&case.fs.module));
    row["loops"] = json!({"vs": vs_loop, "fs": fs_loop});
    if synthetic && vs_loop {
        row["pair_draw"] = json!({"identical": false, "skipped": "vertex stage has loops; no synthetic draw (passthrough words have no loop bounding)"});
        return row;
    }
    let mut draws: Vec<Vec<std::result::Result<Readback, String>>> = Vec::new();
    let mut captures: Vec<Vec<std::result::Result<Readback, String>>> = Vec::new();
    for (tag, owner) in [("passthrough", pt), ("naga-ir", nir)] {
        let plan = |st: &RawStage, stage: PreciseStageKind| -> Result<PreciseModulePlan> {
            if owner.mode() == PreciseMode::Passthrough {
                let words: Arc<[u32]> = remap_vulkan_bindings(&st.words, &layout.vulkan_bindings())?.into();
                let sha256 = words_sha256(&words);
                Ok(PreciseModulePlan { stage, route: PreciseRoute::VulkanSpirv, entry: st.entry.clone(), payload_sha256: sha256.clone(), precise: true, source: PreciseModuleSource::Spirv { words, sha256 } })
            } else {
                let m = Arc::new(st.module.clone());
                Ok(PreciseModulePlan { stage, route: PreciseRoute::NagaIr, entry: st.entry.clone(), payload_sha256: st.digest.clone(), precise: true, source: PreciseModuleSource::Naga { controls: module_controls(&m), module: m } })
            }
        };
        let mods = plan(&case.vs, PreciseStageKind::Vertex).and_then(|v| owner.create_module(v)).and_then(|v| Ok((v, owner.create_module(plan(&case.fs, PreciseStageKind::Fragment)?)?)));
        // Vertex stage through the capture stage (passthrough: companion words on the same layout).
        if let Ok((v, _)) = &mods {
            let mut all = Vec::new();
            for (k, (wgsl, n)) in capture_chunks(&vs_if).into_iter().enumerate() {
                let fs_module = naga::front::wgsl::parse_str(&wgsl).unwrap();
                let made = if owner.mode() == PreciseMode::Passthrough {
                    plan_companion(wgpu::Backend::Vulkan, PreciseStageKind::Fragment, &fs_module, "main", &layout, &owner.device().limits(), None)
                } else {
                    plan_naga_companion(PreciseStageKind::Fragment, Arc::new(fs_module.clone()), "main", &layout, bytes_sha256(wgsl.as_bytes()))
                }
                .and_then(|pl| owner.create_module(pl));
                let outs: Vec<Varying> = (0..=n as u32).map(|l| Varying { location: l, components: 4, scalar: ScalarKind::F32, interpolation: Interpolation::Perspective, centroid: false, sample: false }).collect();
                match made {
                    Ok(c) => match &case.particle {
                        Some(d) => all.extend((0..d.frames.len()).map(|f| draw_route_particle(owner.device(), owner.queue(), &format!("{label} route={tag} capture{k}"), &layout, (&v.module, &v.entry), (&c.module, &c.entry), &outs, d, f))),
                        None => all.extend((0..REGIMES).map(|r| draw_synthetic(owner.device(), owner.queue(), &format!("{label} route={tag} capture{k}"), &layout, (&v.module, &v.entry), &vs_if.inputs, (&c.module, &c.entry), &outs, 2048, r))),
                    },
                    Err(e) => all.push(Err(e.to_string())),
                }
            }
            captures.push(all);
        } else {
            captures.push(vec![Err("modules".into())]);
        }
        if synthetic && fs_loop {
            row[tag] = json!({"pair_draw": "skipped: fragment stage has loops (synthetic data)"});
            continue;
        }
        match mods {
            Ok((v, f)) => {
                row[tag] = json!({"vertex": v.summary(), "fragment": f.summary()});
                draws.push(match &case.particle {
                    Some(d) => (0..d.frames.len()).map(|fr| draw_route_particle(owner.device(), owner.queue(), &format!("{label} route={tag}"), &layout, (&v.module, &v.entry), (&f.module, &f.entry), &fs_if.outputs, d, fr)).collect(),
                    None => (0..REGIMES).map(|r| draw_synthetic(owner.device(), owner.queue(), &format!("{label} route={tag}"), &layout, (&v.module, &v.entry), &vs_if.inputs, (&f.module, &f.entry), &fs_if.outputs, 2048, r)).collect(),
                });
            }
            Err(e) => {
                row[tag] = json!({"create_error": e.to_string()});
                draws.push((0..REGIMES).map(|_| Err(e.to_string())).collect());
            }
        }
    }
    row["vs_capture"] = compare_regimes(&captures[0], &captures[1]);
    row["pair_draw"] = if draws.len() == 2 {
        compare_regimes(&draws[0], &draws[1])
    } else {
        json!({"skipped": "fragment stage has loops; pair not drawn with synthetic data", "identical": null})
    };
    row
}

/// The Foliage23 VS on the genuine export2 fixture through one owner (capture stage companion).
fn foliage_route(owner: &PreciseOwner, payload: &PrecisePayload, fixture: &Fixture) -> (Value, std::result::Result<Readback, String>) {
    let device = owner.device();
    let layout = PreciseLayout::from_payloads(&[payload]).unwrap();
    let objects = layout.create(device, "919 foliage layout");
    let fs_module = naga::front::wgsl::parse_str(&capture_wgsl(payload)).unwrap();
    let outputs = payload.interface().outputs.len();
    let vs = match PreciseStageModule::create(owner, payload, &layout, Some(FragmentLink { module: &fs_module, entry: "main" })) {
        Ok(m) => m,
        Err(e) => return (json!({"create_error": e.to_string()}), Err(e.to_string())),
    };
    let fs = match PreciseStageModule::create_companion(owner, PreciseStageKind::Fragment, &fs_module, "main", &layout, None) {
        Ok(m) => m,
        Err(e) => return (json!({"companion_error": e.to_string()}), Err(e.to_string())),
    };
    let t = Instant::now();
    let r = draw_route(device, owner.queue(), &objects, &vs.module, &vs.entry, &fs.module, &fs.entry, outputs, fixture, "919 foliage VS");
    (json!({"vertex": vs.summary(), "capture": fs.summary(), "draw_ms": t.elapsed().as_secs_f64() * 1e3}), r)
}

/// naga-IR capture of a raw case's vertex stage on one owner (synthetic regimes).
fn naga_capture(owner: &PreciseOwner, case: &RawRouteCase) -> Vec<std::result::Result<Readback, String>> {
    let layout = PreciseLayout::from_receipts(&[(PreciseStageKind::Vertex, &bindings_from_module(&case.vs.module).unwrap()), (PreciseStageKind::Fragment, &bindings_from_module(&case.fs.module).unwrap())]).unwrap();
    let vs_if = SpirvInterface::scan(&case.vs.words).unwrap();
    let m = Arc::new(case.vs.module.clone());
    let plan = PreciseModulePlan { stage: PreciseStageKind::Vertex, route: PreciseRoute::NagaIr, entry: case.vs.entry.clone(), payload_sha256: case.vs.digest.clone(), precise: true, source: PreciseModuleSource::Naga { controls: module_controls(&m), module: m } };
    let v = match owner.create_module(plan) {
        Ok(v) => v,
        Err(e) => return vec![Err(e.to_string())],
    };
    let mut all = Vec::new();
    for (k, (wgsl, n)) in capture_chunks(&vs_if).into_iter().enumerate() {
        let fs_module = naga::front::wgsl::parse_str(&wgsl).unwrap();
        let outs: Vec<Varying> = (0..=n as u32).map(|l| Varying { location: l, components: 4, scalar: ScalarKind::F32, interpolation: Interpolation::Perspective, centroid: false, sample: false }).collect();
        match plan_naga_companion(PreciseStageKind::Fragment, Arc::new(fs_module), "main", &layout, bytes_sha256(wgsl.as_bytes())).and_then(|pl| owner.create_module(pl)) {
            Ok(c) => all.extend((0..REGIMES).map(|r| draw_synthetic(owner.device(), owner.queue(), &format!("{} route=naga-ir capture{k}", case.label), &layout, (&v.module, &v.entry), &vs_if.inputs, (&c.module, &c.entry), &outs, 2048, r))),
            Err(e) => all.push(Err(e.to_string())),
        }
    }
    all
}

/// DX12 against Vulkan for capture readbacks: depth and user outputs word by word; the SV_Position
/// target (t0) separately for xyz and w (DX12 SV_Position.w = clip w, Vulkan FragCoord.w = 1/w).
#[cfg(windows)]
fn cross_backend(dx: &[std::result::Result<Readback, String>], vk: &[std::result::Result<Readback, String>]) -> Value {
    let rows: Vec<Value> = dx
        .iter()
        .zip(vk)
        .map(|(a, b)| match (a, b) {
            (Ok(a), Ok(b)) => {
                let lanes = |x: &[u8], y: &[u8], w: bool| x.chunks_exact(4).zip(y.chunks_exact(4)).enumerate().filter(|(i, (p, q))| (i % 4 == 3) == w && p != q).count();
                json!({"coverage_px": [coverage(&a.depth), coverage(&b.depth)], "depth_words_differing": word_diff(&a.depth, &b.depth),
                    "t0_xyz_words_differing": lanes(&a.targets[0], &b.targets[0], false), "t0_w_words_differing": lanes(&a.targets[0], &b.targets[0], true),
                    "user_target_words_differing": a.targets.iter().zip(&b.targets).skip(1).map(|(x, y)| word_diff(x, y)).collect::<Vec<_>>()})
            }
            (a, b) => json!({"dx12_error": a.as_ref().err(), "vulkan_error": b.as_ref().err()}),
        })
        .collect();
    let equal = !rows.is_empty() && rows.iter().all(|r| r["depth_words_differing"] == 0 && r["t0_xyz_words_differing"] == 0 && r["user_target_words_differing"].as_array().is_some_and(|v| v.iter().all(|x| x == 0)));
    json!({"equal_except_position_w": equal, "regimes": rows})
}

fn run_backend_routes(pt: PreciseOwner, nir: PreciseOwner, tag: &str) -> Value {
    let out = out_dir().expect("D2R_PRECISE_OUT");
    std::fs::create_dir_all(&out).unwrap();
    let mut report = json!({"visibility": "private", "publish": false, "draft": true, "schema": "precise919-routes-v1", "backend": tag,
        "adapter": format!("{:?}", nir.adapter_info()), "modes": [pt.mode(), nir.mode()],
        "naga_ir_device_features": format!("{:?}", nir.device().features()),
        "naga_ir_passthrough_feature": nir.device().features().contains(wgpu::Features::PASSTHROUGH_SHADERS)});
    #[cfg(not(target_vendor = "apple"))]
    if let PreciseOwner::Vulkan(o) = &nir {
        report["naga_ir_enabled_extensions"] = json!(o.enabled_extensions);
    }
    // Foliage23 VS, genuine fixture.
    let fixture = Fixture::load();
    let (payload, _prepared) = foliage_payload();
    let (a_info, a) = foliage_route(&pt, &payload, &fixture);
    let (b_info, b) = foliage_route(&nir, &payload, &fixture);
    let mut f = compare_readbacks(&a, &b);
    f["passthrough"] = a_info;
    f["naga_ir"] = b_info;
    f["case"] = json!("foliage23-vs export2 (genuine fixture, capture stage)");
    let mut rows = vec![f];
    let (cases, raw, mut notes) = route_cases(if tag.ends_with("dx12") { "dx12" } else { tag });
    for case in &cases {
        let row = run_case(&pt, &nir, case);
        println!("{}", serde_json::to_string(&row).unwrap());
        rows.push(row);
        std::fs::write(out.join(format!("GPU-{tag}.partial.private.json")), serde_json::to_string_pretty(&rows).unwrap()).unwrap();
    }
    for case in &raw {
        if {
            #[cfg(not(target_vendor = "apple"))]
            {
                matches!(pt, PreciseOwner::Vulkan(_))
            }
            #[cfg(target_vendor = "apple")]
            {
                false
            }
        } {
            let row = run_raw(&pt, &nir, case);
            println!("{}", serde_json::to_string(&row).unwrap());
            rows.push(row);
            std::fs::write(out.join(format!("GPU-{tag}.partial.private.json")), serde_json::to_string_pretty(&rows).unwrap()).unwrap();
        } else {
            notes.push(json!({"case": case.label, "skipped": "DX12 creates this pair as naga IR before and after 919 (no passthrough route)"}));
        }
    }
    // Standard668 VS through naga IR on this backend (cross-backend comparison in gpu_routes).
    if let Some(case) = raw.iter().find(|c| c.label == "standard668") {
        for (i, r) in naga_capture(&nir, case).iter().enumerate() {
            if let Ok(r) = r {
                std::fs::write(out.join(format!("std668-{tag}-{i}-depth.d32f")), &r.depth).unwrap();
                for (k, t) in r.targets.iter().enumerate() {
                    std::fs::write(out.join(format!("std668-{tag}-{i}-t{k}.rgba32f")), t).unwrap();
                }
            } else {
                std::fs::write(out.join(format!("std668-{tag}-{i}.error.txt")), r.as_ref().err().cloned().unwrap_or_default()).unwrap();
            }
        }
    }
    let all_identical = rows.iter().all(|r| {
        let pair = r.get("identical").or_else(|| r.get("pair_draw").and_then(|p| p.get("identical")));
        let pair_ok = pair.and_then(Value::as_bool) == Some(true) || (pair.is_some_and(Value::is_null) && r.get("vs_capture").is_some());
        pair_ok && r.get("vs_capture").is_none_or(|c| c["identical"] == true)
    });
    report["rows"] = json!(rows);
    report["notes"] = json!(notes);
    report["all_identical"] = json!(all_identical);
    report["driver_receipts"] = json!(driver::receipts().len());
    report["validation_messages"] = json!(driver::validation_messages());
    let text = serde_json::to_string_pretty(&report).unwrap();
    std::fs::write(out.join(format!("GPU-{tag}.private.json")), &text).unwrap();
    report
}

#[cfg(not(target_vendor = "apple"))]
fn vulkan_owners() -> (PreciseOwner, PreciseOwner) {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    desc.flags = vk_flags();
    let instance = wgpu::Instance::new(desc);
    let adapter = crate::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: false, compatible_surface: None, apply_limit_buckets: false })).unwrap();
    assert!(matches!(adapter.get_info().device_type, wgpu::DeviceType::DiscreteGpu | wgpu::DeviceType::IntegratedGpu));
    let d = |label| wgpu::DeviceDescriptor { label: Some(label), required_limits: route_limits(), ..Default::default() };
    let pt = VulkanPreciseOwner::open(&adapter, d("919 Vulkan passthrough evidence owner"), PreciseMode::Passthrough).unwrap();
    let nir = VulkanPreciseOwner::open(&adapter, d("919 Vulkan naga-IR owner"), PreciseMode::NagaIr).unwrap();
    (PreciseOwner::Vulkan(pt), PreciseOwner::Vulkan(nir))
}
#[cfg(windows)]
fn dx12_owners(warp: bool) -> (PreciseOwner, PreciseOwner) {
    let o = |mode| dx12::Dx12PreciseOwner::open_with(wgpu::Features::empty(), route_limits(), wgpu::InstanceFlags::empty(), warp, mode).unwrap();
    (PreciseOwner::Dx12(o(PreciseMode::Passthrough)), PreciseOwner::Dx12(o(PreciseMode::NagaIr)))
}

/// 924: diagnostic HLSL of one stage as both DX12 routes write it (out-result helpers, isolated
/// helpers inlined, as `dx12::write_hlsl` and wgpu-hal do), written to the output dir for the
/// DXIL check; returns the `[noinline]` count and the inline refusal rule lines.
fn dump_stage_hlsl(backend: &str, label: &str, stage: &str, module: &naga::Module) -> Value {
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(module).unwrap();
    let mut opts = naga::back::hlsl::Options::default();
    opts.shader_model = naga::back::hlsl::ShaderModel::V6_2;
    opts.experimental_arithmetic_control_out_results = true;
    let mut text = String::new();
    let (r, refusals) = {
        let pipeline = naga::back::hlsl::PipelineOptions::default();
        let mut w = naga::back::hlsl::Writer::new(&mut text, &opts, &pipeline);
        w.set_experimental_arithmetic_control_inline_isolated(true);
        let r = w.write(module, &info, None).map(|_| ());
        (r, w.experimental_arithmetic_control_inline_refusals().to_vec())
    };
    if let Some(out) = out_dir() {
        std::fs::create_dir_all(&out).unwrap();
        let name = format!("{backend}-{}-{stage}.hlsl", label.replace([' ', '/'], "_"));
        std::fs::write(out.join(name), if r.is_ok() { text.clone() } else { format!("{r:?}") }).unwrap();
    }
    json!({"controls": module_controls(module), "written": r.is_ok(), "noinline": text.matches("[noinline]").count(), "inline_refusal_rules": refusals})
}

/// CPU: every 919 case prepares on both backends' target contracts (no device).
#[test]
#[ignore]
fn cpu_cases() {
    let mut rows = Vec::new();
    for backend in ["vulkan", "dx12"] {
        let (cases, raw, notes) = route_cases(backend);
        for c in &raw {
            // Private diagnostic text of the raw stages (HLSL with arithmetic controls admitted).
            let hlsl = [dump_stage_hlsl(backend, &c.label, "vs", &c.vs.module), dump_stage_hlsl(backend, &c.label, "fs", &c.fs.module)];
            let caps = |w: &[u32]| SpirvInterface::scan(w).unwrap().capabilities.contains(&spv::CAP_FLOAT_CONTROLS2);
            rows.push(json!({"backend": backend, "raw_case": c.label, "vs_controls": module_controls(&c.vs.module), "fs_controls": module_controls(&c.fs.module), "vs_fc2": caps(&c.vs.words), "fs_fc2": caps(&c.fs.words),
                "vs_loop": module_has_loop(&c.vs.module), "fs_loop": module_has_loop(&c.fs.module), "vs_hlsl": hlsl[0], "fs_hlsl": hlsl[1]}));
        }
        for c in &cases {
            let hlsl = [dump_stage_hlsl(backend, &c.label, "vs", c.vs.module()), dump_stage_hlsl(backend, &c.label, "fs", c.fs.module())];
            let layout = PreciseLayout::from_receipts(&[(PreciseStageKind::Vertex, c.vs.bindings()), (PreciseStageKind::Fragment, c.fs.bindings())]);
            rows.push(json!({"backend": backend, "case": c.label, "vs_precise": matches!(c.vs, StagePayload::Precise(_)), "fs_precise": matches!(c.fs, StagePayload::Precise(_)),
                "vs_controls": module_controls(c.vs.module()), "fs_controls": module_controls(c.fs.module()), "layout_ok": layout.is_ok(),
                "vs_inputs": format!("{:?}", stage_iface(&c.vs).inputs), "fs_outputs": format!("{:?}", stage_iface(&c.fs).outputs), "vs_hlsl": hlsl[0], "fs_hlsl": hlsl[1]}));
        }
        rows.push(json!({"backend": backend, "notes": notes}));
    }

    let text = serde_json::to_string_pretty(&json!({"visibility": "private", "publish": false, "draft": true, "rows": rows})).unwrap();
    println!("{text}");
    if let Some(out) = out_dir() {
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("CPU-cases.private.json"), text).unwrap();
    }
}

/// CPU dry run of the 919 comparison on the D3D12 WARP adapter (never a hardware result).
#[test]
#[ignore = "requires D2R_PRECISE_VS under D2R_MAP_FIXTURE_ROOT, D2R_PRECISE_FIXTURE and D2R_PRECISE_OUT"]
#[cfg(windows)]
fn warp_routes() {
    let (pt, nir) = dx12_owners(true);
    let r = run_backend_routes(pt, nir, "warp-dx12");
    assert!(r["rows"].as_array().is_some_and(|v| !v.is_empty()));
}

/// GPU (one process, both backends): naga-IR route vs passthrough route.
#[test]
#[ignore = "requires D2R_PRECISE_VS under D2R_MAP_FIXTURE_ROOT, D2R_PRECISE_FIXTURE and D2R_PRECISE_OUT"]
#[cfg(windows)]
fn gpu_routes() {
    // DX12 first: a Vulkan device loss must not cost the DX12 half.
    let (pt, nir) = dx12_owners(false);
    let dx = run_backend_routes(pt, nir, "dx12");
    let (pt, nir) = vulkan_owners();
    let vk = run_backend_routes(pt, nir, "vulkan");
    println!("919 all_identical vulkan={} dx12={}", vk["all_identical"], dx["all_identical"]);
    // Standard668 VS: DX12 naga IR (its route before and after 919) against Vulkan naga IR.
    let out = out_dir().unwrap();
    let load = |tag: &str| -> Vec<std::result::Result<Readback, String>> {
        (0..64)
            .map_while(|i| {
                let d = std::fs::read(out.join(format!("std668-{tag}-{i}-depth.d32f"))).ok()?;
                let targets: Vec<Vec<u8>> = (0..8).map_while(|k| std::fs::read(out.join(format!("std668-{tag}-{i}-t{k}.rgba32f"))).ok()).collect();
                Some(Ok(Readback { targets, depth: d }))
            })
            .collect()
    };
    let cross = cross_backend(&load("dx12"), &load("vulkan"));
    println!("919 standard668 cross-backend {cross}");
    std::fs::write(out.join("GPU-standard668-cross.private.json"), serde_json::to_string_pretty(&json!({"visibility": "private", "publish": false, "draft": true, "standard668_vs_naga_ir_dx12_vs_vulkan": cross})).unwrap()).unwrap();
}

#[cfg(all(not(windows), not(target_vendor = "apple")))]
#[test]
#[ignore = "requires D2R precise shader fixtures and Vulkan"]
fn gpu_routes() {
    let (pt, nir) = vulkan_owners();
    let vk = run_backend_routes(pt, nir, "vulkan");
    println!("919 all_identical vulkan={}", vk["all_identical"]);
}
