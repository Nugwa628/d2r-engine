use super::*;
use d2r_map::generation::window_producer::RetainedRingFiles;

/// The root of the from_window_sources artifacts (outside git; only the ignored tests read them). The original programs come
/// from the installed game files, which this requires.
fn repo() -> PathBuf {
    d2r_assets::gamefiles::require();
    ["D2R_WINDOW_FIXTURE_ROOT", "D2R_ROOT", "D2R_MAP_FIXTURE_ROOT"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .next()
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
}

#[cfg(all(not(windows), not(target_vendor = "apple")))]
#[test]
fn vulkan_terrain_uses_a_separate_target_and_no_dxc() {
    let compiler = Compiler::VulkanNagaIr;
    assert_eq!(Compiler::parse(compiler.variant()).unwrap(), compiler);
    assert_eq!(compiler.instance_descriptor().unwrap().backends, wgpu::Backends::VULKAN);
    assert_eq!(target(&cache_limits()).backend, "vulkan");
    assert!(Compiler::SdkDxcOdPassthrough.instance_descriptor().is_err());
}

#[cfg(target_vendor = "apple")]
#[test]
fn metal_terrain_uses_a_separate_target_and_no_dxc() {
    let compiler = Compiler::MetalNagaIr;
    assert_eq!(Compiler::parse(compiler.variant()).unwrap(), compiler);
    assert_eq!(compiler.instance_descriptor().unwrap().backends, wgpu::Backends::METAL);
    assert_eq!(target(&cache_limits()).backend, "metal");
    assert!(Compiler::SdkDxcOdPassthrough.instance_descriptor().is_err());
}

#[cfg(windows)]
#[test]
fn qualified_route_is_sdk_dxc_unoptimized_only() {
    assert_eq!(Compiler::parse("sdk-dxc-od").unwrap(), Compiler::SdkDxcUnoptimized);
    assert!(Compiler::parse("fxc").is_err());
    for c in [Compiler::Auto, Compiler::SdkDxc, Compiler::SdkDxcUnoptimized, Compiler::SdkDxcOdPassthrough] {
        assert_eq!(Compiler::parse(c.variant()).unwrap(), c);
    }
    let path = Path::new("test/dxcompiler.dll");
    for c in [Compiler::SdkDxc, Compiler::SdkDxcUnoptimized, Compiler::SdkDxcOdPassthrough] {
        let d = c.descriptor_for(Some(path));
        assert_eq!(d.backends, wgpu::Backends::DX12);
        assert_eq!(d.flags, c.instance_flags());
        let opts = d.backend_options.dx12;
        assert!(matches!(opts.shader_compiler, wgpu::Dx12Compiler::DynamicDxc { dxc_path } if dxc_path == "test/dxcompiler.dll"));
        assert!(!opts.experimental_arithmetic_control_out_results);
        assert!(opts.experimental_dxc_validator_path.is_none());
        assert!(opts.dxc_denormal_mode.is_none());
    }
}

/// terrain_packet: the compute instance takes no flag from wgpu's build-config default (release:
/// `VALIDATION_INDIRECT_CALL`); `DEBUG` only on the hal route (its `-Zi -Od` compile). Skipped
/// when a `WGPU_*` flag variable is set (those are the explicit opt-ins).
#[test]
fn compute_instance_flags_are_explicit_only() {
    let vars = ["WGPU_DEBUG", "WGPU_VALIDATION", "WGPU_VALIDATION_INDIRECT_CALL", "WGPU_GPU_BASED_VALIDATION", "WGPU_DISCARD_HAL_LABELS", "WGPU_ALLOW_UNDERLYING_NONCOMPLIANT_ADAPTER", "WGPU_STRICT_WEBGPU_COMPLIANCE", "WGPU_VALIDATION_ABORT"];
    if vars.iter().any(|v| std::env::var_os(v).is_some()) {
        eprintln!("SKIP: a WGPU_* flag variable is set");
        return;
    }
    assert!(wgpu::InstanceFlags::default().contains(wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL), "wgpu's default this guards against");
    for c in [Compiler::Auto, Compiler::SdkDxc, Compiler::SdkDxcOdPassthrough] {
        assert_eq!(c.instance_flags(), wgpu::InstanceFlags::empty(), "{c:?}");
    }
    assert_eq!(Compiler::SdkDxcUnoptimized.instance_flags(), wgpu::InstanceFlags::DEBUG);
    assert_eq!(Compiler::Auto.instance_descriptor().unwrap().flags, wgpu::InstanceFlags::empty());
}

/// The upload ring is the default; only `D2R_TC_UPLOAD_RING=0` keeps the whole-window
/// buffer. A chunk holds whole rows of 2048-texel arrays, and the fixed ring is far below the
/// 434-446 MiB the whole-window buffers kept.
#[test]
fn upload_ring_default_on_and_bounded() {
    assert!(super::upload_ring_mode(None));
    assert!(super::upload_ring_mode(Some("1")));
    assert!(!super::upload_ring_mode(Some("0")));
    assert!(UPLOAD_CHUNK_BYTES >= (2048u64 * 4).next_multiple_of(256));
    assert_eq!(UPLOAD_CHUNK_BYTES % 512, 0);
    assert!(UPLOAD_CHUNK_BYTES * UPLOAD_CHUNKS as u64 <= 64 << 20);
}

#[cfg(all(windows, feature = "iridia-adapter"))]
#[test]
fn terrain_and_precise_paths_agree_without_loading_a_dll() {
    let path = sdk_dxc();
    assert_eq!(crate::precise_stage::dx12::compiler_paths(), (path.clone(), path));
}

#[test]
fn contract_matches_reference_host_registers() {
    let c = contract();
    assert_eq!(c.resources.len(), 2 + 3 + 8 + 4);
    for r in &c.resources {
        let want = match r.class {
            C::ConstantBuffer => (0, r.register),
            C::Sampler => (1, 64 + r.register),
            C::ShaderResource => (1, r.register),
            C::UnorderedAccess => (2, r.register),
        };
        assert_eq!((r.group, r.binding), want, "{r:?}");
        assert_eq!(r.space, 0);
    }
}

/// CPU: the lift of the original DXBC is the qualified payload for both ring formats (no device).
#[test]
fn lift_matches_pinned_payload() {
    for f in [RingFormat::Rgba32Float, RingFormat::Rgba8Unorm] {
        let p = prepare_for(&repo(), &wgpu::Limits::default(), f).expect("original terrain CS lift (installed game files)");
        assert_eq!(payload_sha256(&p).unwrap(), payload_pin(f), "{f:?}");
    }
    assert_eq!(payload_pin(RingFormat::Rgba32Float), PAYLOAD_WGSL_SHA256);
}

/// CPU (A8): the RGBA8 lift is the RGBA32F lift with only the four storage image formats changed.
#[test]
fn lift_rgba8_differs_only_in_storage_formats() {
    let l = wgpu::Limits::default();
    let f32w = prepare_for(&repo(), &l, RingFormat::Rgba32Float).unwrap().wgsl().unwrap().to_owned();
    let u8w = prepare_for(&repo(), &l, RingFormat::Rgba8Unorm).unwrap().wgsl().unwrap().to_owned();
    assert_eq!(f32w.matches("rgba32float").count(), 4, "four RGBA32F storage images");
    assert_eq!(u8w.matches("rgba8unorm").count(), 4, "four RGBA8 storage images");
    assert_eq!(f32w.replace("rgba32float", "rgba8unorm"), u8w);
}

/// CPU (A8): D3D float -> UNORM8 conversion and the ring quantiser.
#[test]
fn unorm8_is_the_d3d_write_rule() {
    assert_eq!([unorm8(f32::NAN), unorm8(-1.0), unorm8(0.0), unorm8(1.0), unorm8(7.0)], [0, 0, 0, 255, 255]);
    assert_eq!(unorm8(0.5), 128); // 127.5 + 0.5 = 128.0
    assert_eq!(unorm8(1.0 / 510.0 - 1e-6), 0);
    assert_eq!(unorm8(3.0 / 510.0), 2);
    for v in 0..=255u8 {
        assert_eq!(unorm8(f32::from(v) / 255.0), v);
    }
    let mut f = b"D2TCGPU1".to_vec();
    f.extend_from_slice(&2u32.to_le_bytes());
    f.extend_from_slice(&1u32.to_le_bytes());
    for c in [0.0f32, 0.25, 0.5, 1.0, 1.5, -0.5, f32::NAN, 0.1] {
        f.extend_from_slice(&c.to_le_bytes());
    }
    let q = quantise_ring(&f).unwrap();
    assert_eq!(&q[..8], b"D2TCGPU8");
    assert_eq!(&q[8..16], &f[8..16]);
    assert_eq!(&q[16..], &[0, 64, 128, 255, 255, 0, 0, 26]);
    assert!(quantise_ring(&q).is_err());
}

/// GPU (run only under the machine GPU lock): the producer impl is byte-equal to the original
/// DXBC run (from_window_sources region-5 ring outputs, content-addressed by packet SHA).
#[test]
#[ignore = "GPU: run with --ignored under gpu_lock.py"]
fn gpu_terrain_compute_equals_original_ring_outputs() {
    let r = repo();
    let keys: Vec<String> = std::env::var("D2R_TC_WINDOWS").unwrap_or_else(|_| "288-16,224-16".into()).split(',').map(str::to_owned).collect();
    let gpu = GpuTerrainCompute::with_format(&r, 1, RingFormat::Rgba32Float).expect("GPU terrain compute");
    let oracle = RetainedRingFiles::region5(&r).unwrap();
    eprintln!("{}", gpu.label());
    for key in keys {
        let packet = std::fs::read(r.join(format!("artifacts/blood-moor-endless151/pipeline17/region-5/terrain/ring-{key}/packet.bin"))).unwrap();
        let t = Instant::now();
        let got = gpu.compute(&packet).unwrap();
        let want = oracle.compute(&packet).unwrap();
        for (i, (g, w)) in [(&got.u4, &want.u4), (&got.u5, &want.u5), (&got.u6, &want.u6), (&got.u7, &want.u7)].into_iter().enumerate() {
            assert!(g[..] == w[..], "window {key} u{} differs from the original compute", i + 4);
        }
        eprintln!("window {key}: u4..u7 byte-equal ({:.0} ms)", t.elapsed().as_secs_f64() * 1e3);
    }
    assert!(gpu.gpu().errors().is_empty(), "{:?}", gpu.gpu().errors());
}

/// GPU (A8, under the machine GPU lock): the RGBA8 UAV outputs equal the D3D UNORM quantisation
/// of the original RGBA32F outputs ([`quantise_ring`]) within the spec tolerance: a channel may
/// differ by one step only where the exact value `c * 255` lies within 0.6 ULP of the written
/// step (D3D11/12 functional spec, FLOAT -> UNORM). Counted and printed.
#[test]
#[ignore = "GPU: run with --ignored under gpu_lock.py"]
fn gpu_rgba8_ring_equals_quantised_original() {
    let r = repo();
    let keys: Vec<String> = std::env::var("D2R_TC_WINDOWS").unwrap_or_else(|_| "288-16,224-16".into()).split(',').map(str::to_owned).collect();
    let gpu = GpuTerrainCompute::with_format(&r, 1, RingFormat::Rgba8Unorm).expect("GPU terrain compute");
    let oracle = RetainedRingFiles::region5(&r).unwrap();
    eprintln!("{}", gpu.label());
    for key in keys {
        let packet = std::fs::read(r.join(format!("artifacts/blood-moor-endless151/pipeline17/region-5/terrain/ring-{key}/packet.bin"))).unwrap();
        let got = gpu.compute(&packet).unwrap();
        assert_eq!(got.format, RingFormat::Rgba8Unorm);
        let want = oracle.compute(&packet).unwrap();
        for (i, (g, w)) in [(&got.u4, &want.u4), (&got.u5, &want.u5), (&got.u6, &want.u6), (&got.u7, &want.u7)].into_iter().enumerate() {
            let q = quantise_ring(w).unwrap();
            assert_eq!(g.len(), q.len());
            assert_eq!(g[..16], q[..16]);
            let (mut one, mut outside) = (0usize, 0usize);
            for ((a, b), c) in g[16..].iter().zip(&q[16..]).zip(w[16..].chunks_exact(4)) {
                if a == b {
                    continue;
                }
                let x = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                let x = if x.is_nan() { 0.0 } else { x.clamp(0.0, 1.0) as f64 * 255.0 };
                if a.abs_diff(*b) == 1 && (x - *a as f64).abs() <= 0.6 {
                    one += 1;
                } else {
                    outside += 1;
                }
            }
            eprintln!("A8GPU window {key} u{}: {} channels, {one} differ by one step within 0.6 ULP, {outside} outside", i + 4, q.len() - 16);
            assert_eq!(outside, 0, "window {key} u{}: RGBA8 write outside the D3D FLOAT -> UNORM tolerance", i + 4);
        }
    }
    assert!(gpu.gpu().errors().is_empty(), "{:?}", gpu.gpu().errors());
}

/// The hal trace (`D2R_QUALIFICATION104_TRACE` = `dir`) of the terrain CS compile: arguments,
/// HLSL, DXIL. The entry is removed so the next device's compile is found next.
#[cfg(windows)]
fn take_terrain_trace(dir: &Path) -> (Vec<String>, String, Vec<u8>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".args.txt")).map(str::to_owned) else { continue };
        let args: Vec<String> = std::fs::read_to_string(&path).unwrap().lines().map(str::to_owned).collect();
        if args.first().map(String::as_str) == Some(crate::terrain_dxil::SOURCE_NAME) {
            let hlsl = std::fs::read_to_string(dir.join(format!("{name}.hlsl"))).unwrap();
            let dxil = std::fs::read(dir.join(format!("{name}.dxil"))).unwrap();
            std::fs::remove_file(&path).unwrap();
            return (args, hlsl, dxil);
        }
    }
    panic!("hal trace of the terrain CS compile absent");
}

/// Ring formats of one B2 GPU gate run: `D2R_TC_RING_FORMATS` = `rgba8`, `rgba32f` or both (default),
/// so each hold stays under the 5-minute GPU lock limit.
#[cfg(windows)]
fn b2_formats() -> Vec<RingFormat> {
    match std::env::var("D2R_TC_RING_FORMATS").as_deref() {
        Ok("rgba8") => vec![RingFormat::Rgba8Unorm],
        Ok("rgba32f") => vec![RingFormat::Rgba32Float],
        _ => vec![RingFormat::Rgba8Unorm, RingFormat::Rgba32Float],
    }
}

/// GPU (B2, under the machine GPU lock): the hal's own compile of the terrain CS on the compute
/// device (hal trace `D2R_QUALIFICATION104_TRACE`: HLSL, arguments, DXIL) equals the CPU compile
/// of `terrain_dxil` at the profile the device chose. Prints that profile.
#[test]
#[ignore = "GPU: run alone with --ignored --exact under gpu_lock.py (sets a process env var)"]
#[cfg(windows)]
fn gpu_hal_compile_equals_cpu_dxil() {
    use crate::terrain_dxil as t;
    let r = repo();
    let dir = std::env::temp_dir().join(format!("ringdev-trace-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: set before the device exists; this test runs alone (see the ignore note).
    unsafe { std::env::set_var("D2R_QUALIFICATION104_TRACE", &dir) };
    let limits = cache_limits();
    for f in b2_formats() {
        let gpu = TerrainCacheGpu::new_for(&r, Compiler::SdkDxcUnoptimized, f).expect("compute device");
        assert!(gpu.errors().is_empty(), "{:?}", gpu.errors());
        let (args, hlsl, dxil) = take_terrain_trace(&dir);
        let minor: u32 = args[4].strip_prefix("cs_6_").and_then(|m| m.parse().ok()).expect("cs_6_x profile");
        let dxc = t::Dxc::sdk().unwrap();
        let p = prepare_for(&r, &limits, f).unwrap();
        let c = t::compile_terrain(&dxc, p.wgsl().unwrap(), p.entry_point().unwrap(), f, t::dxc_shader_model(1, minor), &limits).unwrap();
        eprintln!("B2GPU {f:?}: device profile {} (hal args {:?})", args[4], args);
        assert_eq!(c.args, args, "{f:?}: DXC arguments");
        assert!(c.hlsl == hlsl, "{f:?}: HLSL differs from the hal's");
        assert!(c.dxil == dxil, "{f:?}: DXIL differs from the hal's");
        eprintln!("B2GPU {f:?}: HLSL {} and DXIL {} equal the hal compile", c.hlsl_sha256, c.dxil_sha256);
    }
    unsafe { std::env::remove_var("D2R_QUALIFICATION104_TRACE") };
}

/// GPU (B2, under the machine GPU lock): the passthrough DXIL pipeline writes u4..u7 byte-equal
/// to the hal-compiled pipeline, both ring formats, same packets. The passthrough profile is the
/// one the hal chose on this device (its trace), never a guess.
#[test]
#[ignore = "GPU: run alone with --ignored --exact under gpu_lock.py (sets process env vars)"]
#[cfg(windows)]
fn gpu_passthrough_ring_equals_hal_route() {
    let r = repo();
    let dir = std::env::temp_dir().join(format!("ringdev-pt-trace-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: set before any device exists; this test runs alone (see the ignore note).
    unsafe { std::env::set_var("D2R_QUALIFICATION104_TRACE", &dir) };
    let keys: Vec<String> = std::env::var("D2R_TC_WINDOWS").unwrap_or_else(|_| "288-16,224-16".into()).split(',').map(str::to_owned).collect();
    for f in b2_formats() {
        let hal = GpuTerrainCompute::with_compiler(&r, 1, f, Compiler::SdkDxcUnoptimized).expect("hal route");
        let (args, _, hal_dxil) = take_terrain_trace(&dir);
        let sm = args[4].strip_prefix("cs_").expect("cs_6_x profile").to_owned();
        // SAFETY: as above.
        unsafe { std::env::set_var("D2R_TC_SHADER_MODEL", &sm) };
        let pt = GpuTerrainCompute::with_compiler(&r, 1, f, Compiler::SdkDxcOdPassthrough).expect("passthrough route");
        let facts = &pt.gpu().info["passthrough_dxil"];
        assert_eq!(facts["profile"].as_str(), Some(args[4].as_str()), "passthrough profile vs hal trace");
        assert_eq!(facts["dxil_sha256"].as_str().map(str::to_owned), Some(Sha256::digest(&hal_dxil).iter().map(|x| format!("{x:02x}")).collect::<String>()), "{f:?}: passthrough DXIL vs hal DXIL");
        eprintln!("{}
{}
{}", hal.label(), pt.label(), pt.gpu().info["passthrough_dxil"]);
        for key in &keys {
            let packet = std::fs::read(r.join(format!("artifacts/blood-moor-endless151/pipeline17/region-5/terrain/ring-{key}/packet.bin"))).unwrap();
            let a = hal.compute(&packet).unwrap();
            let b = pt.compute(&packet).unwrap();
            for (i, (x, y)) in [(&a.u4, &b.u4), (&a.u5, &b.u5), (&a.u6, &b.u6), (&a.u7, &b.u7)].into_iter().enumerate() {
                assert!(x[..] == y[..], "{f:?} window {key} u{}: passthrough differs from the hal route", i + 4);
            }
            eprintln!("B2GPU {f:?} window {key}: u4..u7 byte-equal");
        }
        assert!(hal.gpu().errors().is_empty() && pt.gpu().errors().is_empty(), "{:?} {:?}", hal.gpu().errors(), pt.gpu().errors());
    }
    unsafe { std::env::remove_var("D2R_QUALIFICATION104_TRACE") };
    unsafe { std::env::remove_var("D2R_TC_SHADER_MODEL") };
}

/// Test-only readback of a resident ring: u4, u5, u6, u7 texels (t35/t36 mips 0 and 1).
#[cfg(windows)]
fn read_resident(device: &wgpu::Device, queue: &wgpu::Queue, ring: &ResidentRing, f: RingFormat) -> Vec<Vec<u8>> {
    let texel = f.texel_bytes() as u32;
    let mut enc = device.create_command_encoder(&Default::default());
    let mut bufs = vec![];
    for (t, mip) in [(&ring.t35, 0), (&ring.t36, 0), (&ring.t35, 1), (&ring.t36, 1)] {
        let (w, h) = (t.width() >> mip, t.height() >> mip);
        let b = device.create_buffer(&wgpu::BufferDescriptor { label: Some("b3 test readback"), size: u64::from(w * h * texel), usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: t, mip_level: mip, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer: &b, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * texel), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        bufs.push(b);
    }
    queue.submit([enc.finish()]).expect("GPU test submission failed");
    for b in &bufs {
        b.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    }
    device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(120)) }).unwrap();
    bufs.iter().map(|b| b.slice(..).get_mapped_range().unwrap().to_vec()).collect()
}

/// The DXIL shas the B2 gate measured at cs_6_8 (RTX 5080; arrow's owner allow list).
const ALLOWED_TERRAIN_DXIL_HASHES: [&str; 2] = [
    "20d2f10853cdc2301e21850d8cbb19e15d542292c8e49289bf81470adafd3d9b",
    "a209057c39073aafb3d2990ce6a7eeab4d878e11f90ada5e170a17c6698f196d",
];

/// GPU (B3, under the machine GPU lock): the producer on a device it did not open
/// ([`GpuTerrainCompute::on_device`]; a scene-like device with PASSTHROUGH_SHADERS, default instance
/// flags and its own uncaptured-error handler), with the module from an allow-list closure, writes
/// u4..u7 byte-equal to the hal route on its own compute device. The profile comes from the hal
/// trace. The scene handler sees no error. Prints per-call timings (submit to readback = GPU part).
#[test]
#[ignore = "GPU: run alone with --ignored --exact under gpu_lock.py (sets a process env var)"]
#[cfg(windows)]
fn gpu_scene_device_ring_equals_hal_route() {
    let r = repo();
    let dir = std::env::temp_dir().join(format!("b3ring-trace-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: set before any device exists; this test runs alone (see the ignore note).
    unsafe { std::env::set_var("D2R_QUALIFICATION104_TRACE", &dir) };
    let keys: Vec<String> = std::env::var("D2R_TC_WINDOWS").unwrap_or_else(|_| "288-16,224-16".into()).split(',').map(str::to_owned).collect();
    for f in b2_formats() {
        let hal = GpuTerrainCompute::with_compiler(&r, 1, f, Compiler::SdkDxcUnoptimized).expect("hal route");
        let (args, _, hal_dxil) = take_terrain_trace(&dir);
        let minor: u32 = args[4].strip_prefix("cs_6_").expect("cs_6_x profile").parse().unwrap();
        let hal_sha: String = Sha256::digest(&hal_dxil).iter().map(|x| format!("{x:02x}")).collect();
        // Scene-like device: default flags, the features the owner asks for, the terrain limits.
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends: wgpu::Backends::DX12, ..wgpu::InstanceDescriptor::new_without_display_handle() });
        let adapter = crate::block(instance.enumerate_adapters(wgpu::Backends::DX12))
            .into_iter()
            .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
            .expect("discrete DX12 adapter");
        let (device, queue) = crate::block(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("b3 scene-like device"),
            required_features: wgpu::Features::PASSTHROUGH_SHADERS,
            required_limits: cache_limits(),
            ..Default::default()
        }))
        .expect("scene-like device");
        let scene_errors = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = scene_errors.clone();
        device.on_uncaptured_error(Arc::new(move |e| sink.lock().unwrap().push(e.to_string())));
        let created = Mutex::new(Vec::<String>::new());
        let d = device.clone();
        let module = |label: &str, entry: &str, dxil: &[u8]| -> std::result::Result<wgpu::ShaderModule, String> {
            let sha: String = Sha256::digest(dxil).iter().map(|x| format!("{x:02x}")).collect();
            if !ALLOWED_TERRAIN_DXIL_HASHES.contains(&sha.as_str()) {
                return Err(format!("DXIL {sha} not in the allow list"));
            }
            created.lock().unwrap().push(sha);
            let entry_points = [wgpu::PassthroughShaderEntryPoint { name: entry.to_owned().into(), workgroup_size: (0, 0, 0) }];
            let desc = wgpu::ShaderModuleDescriptorPassthrough { label: Some(label), entry_points: entry_points[..].into(), dxil: Some(dxil.into()), ..Default::default() };
            // SAFETY: allow-listed DXIL, the hal's own compile of this module (B2 gate).
            Ok(unsafe { d.create_shader_module_passthrough(desc) })
        };
        let sc = GpuTerrainCompute::on_device(&r, device.clone(), queue.clone(), adapter.get_info(), f, (6, minor), &module).expect("scene-device route");
        // b3ring S1: the same route with the outputs kept on the device.
        let rs = GpuTerrainCompute::on_device(&r, device.clone(), queue.clone(), adapter.get_info(), f, (6, minor), &module).expect("scene-device route").resident().expect("resident");
        assert_eq!(created.lock().unwrap().as_slice(), [hal_sha.clone(), hal_sha.clone()], "{f:?}: module created per producer, from the hal's DXIL");
        assert_eq!(sc.gpu().info["scene_device"], serde_json::json!(true));
        eprintln!("{}\n{}", hal.label(), sc.label());
        for key in &keys {
            let packet = std::fs::read(r.join(format!("artifacts/blood-moor-endless151/pipeline17/region-5/terrain/ring-{key}/packet.bin"))).unwrap();
            let a = hal.compute(&packet).unwrap();
            let b = sc.compute(&packet).unwrap();
            for (i, (x, y)) in [(&a.u4, &b.u4), (&a.u5, &b.u5), (&a.u6, &b.u6), (&a.u7, &b.u7)].into_iter().enumerate() {
                assert!(x[..] == y[..], "{f:?} window {key} u{}: scene-device route differs from the hal route", i + 4);
            }
            eprintln!("B3GPU {f:?} window {key}: u4..u7 byte-equal");
            let run = rs.run(&packet).unwrap();
            let ring = run.resident.clone().expect("resident ring");
            assert!(run.files.iter().all(|h| h.len() == 16), "resident files are headers only");
            assert!(crate::terrain_cache_compute::resident_ring(&ring.id).is_some());
            let got = read_resident(&device, &queue, &ring, f);
            for (i, (x, y)) in [&a.u4, &a.u5, &a.u6, &a.u7].into_iter().zip(&got).enumerate() {
                assert!(x[16..] == y[..], "{f:?} window {key} u{}: resident ring differs from the hal route", i + 4);
            }
            assert!(release_resident_ring(&ring.id));
            eprintln!("B3GPU {f:?} window {key}: resident t35/t36 (mips 0/1) byte-equal ({} MB, submit to done {:.0} ms)", ring.bytes() / 1_000_000, run.submit_to_readback_ms);
        }
        eprintln!("B3GPU {f:?} stats resident {}", rs.stats());
        eprintln!("B3GPU {f:?} stats hal {}", hal.stats());
        eprintln!("B3GPU {f:?} stats scene {}", sc.stats());
        assert!(hal.gpu().errors().is_empty() && sc.gpu().errors().is_empty(), "{:?} {:?}", hal.gpu().errors(), sc.gpu().errors());
        assert!(scene_errors.lock().unwrap().is_empty(), "scene handler saw {:?}", scene_errors.lock().unwrap());
    }
    unsafe { std::env::remove_var("D2R_QUALIFICATION104_TRACE") };
}

// ---- 908 integration: live producer with the GPU terrain compute ----------------------------

#[cfg(windows)]
mod live_terrain_tests {
    use super::*;
    use d2r_map::authority::{Authority, Domain, SnapshotStore, parse_sha};
    use d2r_map::cache;
    use d2r_map::encoded::{LocalResolver, Reference, VerifiedWorld, WindowValidator};
    use d2r_map::generation::stream_source::{GeneratedDriver, GeneratedWorld, WindowDriver, WindowKey, prepared_fingerprint};
    use d2r_map::generation::window_producer::{EngineConfig, ProducerConfig, ProducerInputs, WindowEngine, WindowProducer, WindowState};
    use d2r_map::generation::world::WorldConfig;
    use d2r_map::renderer_prep::RendererPrepared;
    use d2r_map::streaming::Priority;
    use d2r_map::streaming_runtime::{self as rt, Event, Limits, RequestedWindow};
    use std::io::Write;
    use std::time::Duration;

    type Any = Box<dyn std::error::Error>;
    const OWNER: &str = "artifacts/blood-moor-endless151/service52/native-host17/actual02/owner.json";
    const REGION5: [&str; 8] = ["224-16", "224-32", "240-16", "240-32", "256-16", "256-32", "272-16", "272-32"];

    #[repr(C)]
    #[derive(Default)]
    struct Pmc { cb: u32, pf: u32, peak_ws: usize, ws: usize, a: usize, b: usize, c: usize, d: usize, e: usize, f: usize }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(p: isize, c: *mut Pmc, cb: u32) -> i32;
    }
    /// (working set, peak working set) GiB.
    fn memory() -> (f64, f64) {
        let mut c = Pmc { cb: std::mem::size_of::<Pmc>() as u32, ..Default::default() };
        // SAFETY: documented Win32 call writing into a correctly sized struct.
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
        (c.ws as f64 / (1u64 << 30) as f64, c.peak_ws as f64 / (1u64 << 30) as f64)
    }
    fn read(p: impl AsRef<Path>) -> std::result::Result<Value, Any> {
        let p = p.as_ref();
        Ok(serde_json::from_slice(&std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?)?)
    }
    fn ms(d: Duration) -> f64 {
        d.as_secs_f64() * 1e3
    }
    fn limits() -> Limits {
        Limits { windows: 8, completed: 8, total_row_bytes: 4 * 1024 * 1024, source_fact_cache_bytes: 32 * 1024 * 1024 }
    }
    fn fresh(p: &Path, v: &Value) -> std::result::Result<(), Any> {
        std::fs::create_dir_all(p.parent().ok_or("parent")?)?;
        std::fs::OpenOptions::new().write(true).create_new(true).open(p)?.write_all(&serde_json::to_vec(v)?)?;
        Ok(())
    }
    fn reference(p: &Path) -> std::result::Result<Value, Any> {
        let b = std::fs::read(p)?;
        Ok(json!({"path":p.canonicalize()?,"bytes":b.len(),"sha256":sha(&b)}))
    }
    fn prepared(d: &mut dyn WindowDriver, timeout: Duration) -> std::result::Result<(RendererPrepared, Duration), Any> {
        let end = Instant::now() + timeout;
        loop {
            if let Some(e) = d.poll()? {
                return match e {
                    Event::Prepared(h) => {
                        let wall = h.preparation_wall();
                        Ok((h.into_inputs()?, wall))
                    }
                    Event::Failed { key, error } => Err(format!("{key} failed: {error}").into()),
                    Event::Stale { key } => Err(format!("{key} stale").into()),
                };
            }
            if Instant::now() >= end {
                return Err("prepare timeout".into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    /// Pinned-path fingerprints (same recipe as the d2r-map window_producer test).
    fn pinned_fingerprints(r: &Path, keys: &[&str]) -> std::result::Result<Vec<(String, Value)>, Any> {
        let owner = read(r.join(OWNER))?;
        let mut active = owner["active"].clone();
        let base = read(active["runtimeStorage"]["manifest"]["path"].as_str().ok_or("manifest")?)?;
        let mut rows: Vec<(String, Value)> = base["windows"].as_object().ok_or("rows")?.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        for k in ["272-16", "272-32"] {
            rows.push((k.into(), read(r.join(OWNER).parent().unwrap().join(format!("{k}-row.json")))?));
        }
        let out = std::env::temp_dir().join(format!("d2r-908-live-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()));
        let manifest = out.join("active/stream-manifest50.json");
        fresh(&manifest, &base)?;
        let mut txn = read(active["runtimeStorage"]["transaction"]["path"].as_str().ok_or("txn")?)?;
        active["runtimeStorage"]["manifest"] = reference(&manifest)?;
        txn["files"]["manifest"] = active["runtimeStorage"]["manifest"].clone();
        let txn_path = out.join("active/transaction50.json");
        fresh(&txn_path, &txn)?;
        active["runtimeStorage"]["transaction"] = reference(&txn_path)?;
        let world_p = VerifiedWorld::load(&mut LocalResolver, &active, &Reference::parse(&owner["originalCatalog"])?)?;
        let domain = Domain::new();
        let authority = Arc::new(Authority::from_snapshots(domain.clone(), parse_sha(active["logical"]["assemblySHA256"].as_str().ok_or("assembly")?)?, world_p.facts())?);
        let store_root = PathBuf::from(base["windows"].as_object().ok_or("w")?.values().next().ok_or("w")?["inputs"][0]["storeRoot"].as_str().ok_or("root")?);
        let validator = WindowValidator::new(authority.source(), SnapshotStore::new(domain.clone())?, store_root, PathBuf::from(owner["inputRoot"].as_str().ok_or("input")?), world_p)?;
        let baseline = validator.pin_base(&mut LocalResolver)?;
        let config = cache::Config { active, directory: out.clone(), active_revision: owner["activeRevision"].as_u64().ok_or("rev")?, world_seed: 151 };
        let mut pinned: Box<dyn WindowDriver> = Box::new(rt::Driver::start(authority, validator, baseline, config, LocalResolver, true, limits())?);
        let mut fps = Vec::new();
        for (i, key) in keys.iter().enumerate() {
            let row = rows.iter().find(|(k, _)| k == key).ok_or("pinned row")?.1.clone();
            pinned.publish_ranked(i as u64 + 1, vec![(RequestedWindow { key: key.to_string(), row: row.into(), priority: Priority::Current }, 0)])?;
            let (p, _) = prepared(pinned.as_mut(), Duration::from_secs(600))?;
            fps.push((key.to_string(), prepared_fingerprint(&p)?));
        }
        pinned.shutdown()?;
        let _ = std::fs::remove_dir_all(&out);
        Ok(fps)
    }
    fn env_keys(var: &str, default: &str) -> Vec<WindowKey> {
        std::env::var(var).unwrap_or_else(|_| default.into()).split(',').filter(|s| !s.is_empty()).map(|k| WindowKey::parse(k).unwrap()).collect()
    }

    /// GPU (under the machine GPU lock): live production with `GpuTerrainCompute`.
    /// 1. region-5 windows produced live -> GeneratedDriver -> RendererPrepared
    ///    fingerprints equal the pinned rt::Driver's (all 8 pinned windows);
    /// 2. windows beyond region-5 produce and prepare (D2R_TC_BEYOND);
    /// 3. producer throughput over a +x strip (D2R_TC_STRIP_COLUMNS columns x 4 rows
    ///    from x = D2R_TC_STRIP_X, D2R_TC_WORKERS threads): windows/s, peak WS.
    #[test]
    #[ignore = "GPU: run with --ignored under gpu_lock.py"]
    fn live_producer_equals_pinned_and_sustains() -> std::result::Result<(), Any> {
        let r = repo();
        let workers: usize = std::env::var("D2R_TC_WORKERS").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
        let t = Instant::now();
        // The pinned path holds RGBA32F ring files, so the live producer runs the same form here.
        let compute = Arc::new(GpuTerrainCompute::with_format(&r, device_count(), RingFormat::Rgba32Float)?);
        eprintln!("908LIVE compute ready {:.0} ms ({} devices): {} {}", ms(t.elapsed()), compute.devices(), compute.label(), compute.gpu().info);
        let t = Instant::now();
        let inputs = ProducerInputs::from_window_sources(&r, WorldConfig::default(), compute.clone())?;
        let engine = Arc::new(WindowEngine::new(inputs, EngineConfig { max_pieces: 8, max_neighbourhoods: 3 }));
        eprintln!("908LIVE inputs {:.0} ms; memory {:?}", ms(t.elapsed()), memory());
        let producer = WindowProducer::start(engine.clone(), ProducerConfig { workers, window_budget_bytes: 24 << 30 });
        let world = GeneratedWorld::new(&json!({"worldSeed":151,"producer":"908 live test"}))?;
        let mut driver: Box<dyn WindowDriver> = Box::new(GeneratedDriver::start(&world, 2, limits())?);
        let mut seq = 0u64;
        let mut check = |key: WindowKey, want: Option<&Value>| -> std::result::Result<Value, Any> {
            let k = key.to_string();
            let w = match producer.wait(key, Duration::from_secs(900)) {
                WindowState::Ready(w) => w,
                WindowState::Failed(e) => return Err(format!("{k}: {e}").into()),
                WindowState::ComputeUnavailable(c) => return Err(format!("{k}: {}", c.reason).into()),
                WindowState::Outside => return Err(format!("{k}: outside").into()),
                WindowState::Pending => return Err(format!("{k}: timeout").into()),
            };
            let (gkey, row) = world.add_window(w.generated())?;
            seq += 1;
            driver.publish_ranked(seq, vec![(RequestedWindow { key: gkey, row: row.into(), priority: Priority::Current }, 0)])?;
            let (prep, wall) = prepared(driver.as_mut(), Duration::from_secs(600))?;
            let fp = prepared_fingerprint(&prep)?;
            drop(prep);
            let equal = want.map(|p| p == &fp);
            if let Some(false) = equal {
                return Err(format!("{k}: live RendererPrepared fingerprint differs from the pinned path").into());
            }
            assert!(world.remove_window(&k)?);
            producer.release(key);
            let tm = &w.timing;
            Ok(json!({"window":k,"pinnedFingerprintEqual":equal,"packetSHA256":w.packet_sha256,"bytes":w.bytes(),"prepareMs":ms(wall),
                "ms":{"total":ms(tm.total),"hood":ms(tm.neighbourhood),"packet":ms(tm.packet),"serialize":ms(tm.serialize),"compute":ms(tm.compute),
                "bank":ms(tm.bank),"foliage":ms(tm.foliage),"grass":ms(tm.grass),"label":ms(tm.label)},"memory":memory()}))
        };
        // 1. Region-5 live vs pinned.
        let pinned = pinned_fingerprints(&r, &REGION5)?;
        let t = Instant::now();
        producer.demand(REGION5.iter().map(|k| WindowKey::parse(k).unwrap()).collect());
        let mut region5 = vec![];
        for (k, fp) in &pinned {
            let row = check(WindowKey::parse(k)?, Some(fp))?;
            eprintln!("908LIVE region-5 {row}");
            region5.push(row);
        }
        eprintln!("908LIVE region-5: 8/8 live fingerprints equal the pinned path ({:.1} s)", t.elapsed().as_secs_f64());
        // 2. Beyond region-5.
        let beyond_keys = env_keys("D2R_TC_BEYOND", "320-16,320-32,480-48,-16-16");
        producer.demand(beyond_keys.clone());
        let mut beyond = vec![];
        for k in beyond_keys {
            let row = check(k, None)?;
            eprintln!("908LIVE beyond {row}");
            beyond.push(row);
        }
        // 3. Throughput strip (production only; every window must be Ready).
        let x0: i64 = std::env::var("D2R_TC_STRIP_X").ok().and_then(|v| v.parse().ok()).unwrap_or(304);
        let cols: i64 = std::env::var("D2R_TC_STRIP_COLUMNS").ok().and_then(|v| v.parse().ok()).unwrap_or(8);
        let strip: Vec<WindowKey> = (0..cols).flat_map(|c| [0i64, 16, 32, 48].map(move |z| WindowKey::new(x0 + 16 * c, z).unwrap())).collect();
        let (_, peak0) = memory();
        let t = Instant::now();
        producer.demand(strip.clone());
        let mut totals = vec![];
        let mut stages = [0f64; 10];
        for k in &strip {
            match producer.wait(*k, Duration::from_secs(900)) {
                WindowState::Ready(w) => {
                    totals.push((ms(w.timing.total), ms(w.timing.compute)));
                    let tm = &w.timing;
                    for (a, d) in stages.iter_mut().zip([tm.neighbourhood, tm.floors, tm.stamps, tm.packet, tm.serialize, tm.compute, tm.bank, tm.foliage, tm.grass, tm.label]) {
                        *a += ms(d) / strip.len() as f64;
                    }
                    producer.release(*k);
                }
                WindowState::Failed(e) => return Err(format!("strip {k}: {e}").into()),
                s => return Err(format!("strip {k}: {}", matches!(s, WindowState::Pending)).into()),
            }
        }
        let wall = t.elapsed().as_secs_f64();
        let n = strip.len() as f64;
        let mean = |f: fn(&(f64, f64)) -> f64| totals.iter().map(f).sum::<f64>() / n;
        let stage_map: serde_json::Map<String, Value> = ["hood", "floors", "stamps", "packet", "serialize", "compute", "bank", "foliage", "grass", "label"].iter().zip(stages).map(|(k, v)| (k.to_string(), json!(v))).collect();
        let summary = json!({"workers":workers,"windows":strip.len(),"wall_s":wall,"windows_per_s":n / wall,"hd_per_s_4rows":n / wall / 4.0 * 160.0,
            "mean_total_ms":mean(|x| x.0),"mean_compute_ms":mean(|x| x.1),"peak_ws_gb_before":peak0,"memory":memory(),"stats":format!("{:?}", producer.stats().produced),
            "compute":compute.stats(),
            "mean_stage_ms":stage_map});
        eprintln!("908LIVE THROUGHPUT {summary}");
        assert!(compute.errors().is_empty(), "{:?}", compute.errors());
        drop(producer);
        driver.shutdown()?;
        eprintln!("908LIVE RESULT {}", json!({"region5":region5,"beyond":beyond,"throughput":summary}));
        Ok(())
    }
}
/// `packet` with its act1_outdoors layer arrays (t10..t13) and path masks (t34)
/// replaced by the stored BC blocks of the installed files (the game's own array form); every
/// other byte (CB4, CB7, the window's t32 masks, the tile records) is kept.
fn stored_twin(packet: &[u8]) -> Vec<u8> {
    let gf = d2r_assets::gamefiles::require();
    let mut read = |rel: &str| gf.read(rel).map(Arc::from);
    let (_, arrays) = d2r_map::terrain_packet::biome_parts(d2r_map::terrain_packet::ACT1_OUTDOORS, &mut read).expect("installed arrays");
    let parsed = d2r_map::inputs::composite(&mut std::io::Cursor::new(packet)).expect("RGBA8 packet parses");
    let (mut out, mut at) = (Vec::with_capacity(packet.len()), 0usize);
    for t in &parsed.textures {
        let Some(a) = arrays.iter().find(|a| a.slot == t.slot) else { continue };
        // A texture record = 6 x u32 descriptor, then per subresource u32 length + bytes.
        let first = t.subresources.first().expect("subresources");
        let last = t.subresources.last().expect("subresources");
        let (start, end) = (first.offset as usize - 4 - 24, (last.offset + last.bytes) as usize);
        out.extend_from_slice(&packet[at..start]);
        a.write_bmtc_stored(&mut out).expect("stored record");
        at = end;
    }
    out.extend_from_slice(&packet[at..]);
    out
}

/// The stored twin of a region-5 packet parses, carries the DXGI words of the
/// game's arrays and is about a quarter of the RGBA8 packet.
#[test]
#[ignore = "reads a region-5 ring packet outside git (D2R_WINDOW_FIXTURE_ROOT)"]
fn stored_twin_parses_with_bc_words() {
    let r = repo();
    let p = r.join("artifacts/blood-moor-endless151/pipeline17/region-5/terrain/ring-288-16/packet.bin");
    let packet = std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let twin = stored_twin(&packet);
    let parsed = d2r_map::inputs::composite(&mut std::io::Cursor::new(&twin[..])).expect("stored twin parses");
    use d2r_map::inputs::Format as F;
    let formats: Vec<(u32, F)> = parsed.textures.iter().map(|t| (t.slot, t.format)).collect();
    for (slot, f) in [(10, F::Bc3Srgb), (11, F::Bc3Unorm), (12, F::Bc3Unorm), (13, F::Bc4Unorm), (34, F::Bc4Unorm)] {
        assert!(formats.contains(&(slot, f)), "t{slot} not {f:?}: {formats:?}");
    }
    eprintln!("stored twin 288-16: {} B (RGBA8 {} B), textures {formats:?}", twin.len(), packet.len());
    assert!(twin.len() < packet.len() / 2);
}

/// GPU (stored, under the machine GPU lock): the terrain CS fed the stored BC arrays (sampled
/// by the graphics card, as the game does) against the original RGBA32F ring outputs of the game.
/// Reports equal bytes and the largest float difference per output; asserts nothing beyond a
/// clean run (the RGBA8 route is the byte-equal one; this measures how far the BC route is).
#[test]
#[ignore = "GPU: run with --ignored under gpu_lock.py (needs D2R_GAME_FILES)"]
fn gpu_stored_arrays_against_original_ring_outputs() {
    let r = repo();
    let keys: Vec<String> = std::env::var("D2R_TC_WINDOWS").unwrap_or_else(|_| "288-16,224-16".into()).split(',').map(str::to_owned).collect();
    let gpu = GpuTerrainCompute::with_format(&r, 1, RingFormat::Rgba32Float).expect("GPU terrain compute");
    let oracle = RetainedRingFiles::region5(&r).unwrap();
    for key in keys {
        let packet = std::fs::read(r.join(format!("artifacts/blood-moor-endless151/pipeline17/region-5/terrain/ring-{key}/packet.bin"))).unwrap();
        let twin = stored_twin(&packet);
        let got = gpu.compute(&twin).unwrap();
        let want = oracle.compute(&packet).unwrap();
        for (i, (g, w)) in [(&got.u4, &want.u4), (&got.u5, &want.u5), (&got.u6, &want.u6), (&got.u7, &want.u7)].into_iter().enumerate() {
            assert_eq!(g.len(), w.len());
            let eq = g.iter().zip(w.iter()).filter(|(a, b)| a == b).count();
            let (mut diff, mut max) = (0usize, 0f32);
            // 16-byte output header, then RGBA32F texels.
            assert_eq!(g[..16], w[..16], "u{} header", i + 4);
            for (a, b) in g[16..].chunks_exact(4).zip(w[16..].chunks_exact(4)) {
                let (a, b) = (f32::from_le_bytes(a.try_into().unwrap()), f32::from_le_bytes(b.try_into().unwrap()));
                if a.to_bits() != b.to_bits() {
                    diff += 1;
                    max = max.max((a - b).abs());
                }
            }
            eprintln!("stored {key} u{}: bytes equal {eq}/{}, floats differ {diff}/{}, max |d| {max}", i + 4, g.len(), (g.len() - 16) / 4);
        }
    }
    assert!(gpu.gpu().errors().is_empty(), "{:?}", gpu.gpu().errors());
}

/// A finished window's resource set is pooled only while another window is inside the
/// compute; the last one of a burst frees it. With the switch off (928 rule) it is always pooled.
#[test]
fn tcidle_pool_only_while_another_window_is_on_its_way() {
    assert!(!pool_reuse(0, true), "last window of a burst frees its set");
    assert!(pool_reuse(1, true) && pool_reuse(3, true), "a waiting window reuses the set");
    assert!(pool_reuse(0, false) && pool_reuse(2, false), "D2R_TC_IDLE_RELEASE=0: 928 rule");
}

#[test]
fn resident_ring_session_release_is_idempotent_when_empty() {
    assert_eq!(release_pending_rings(), 0);
    assert_eq!(release_pending_rings(), 0);
    assert_eq!(release_resident_rings(), 0);
    assert_eq!(release_resident_rings(), 0);
}
