//! 907/911 focused check: DLSS Neural Rendering (NGX feature 18) through the Rust owner on a
//! wgpu device, applied to an existing native 1920x1080 frame (2D still, guides absent, like
//! the 183/188 still paths). Writes the NR-off input and NR-on output per backend plus a receipt.
//!
//! ngx-nr-probe --input <frame.png> --out <dir> --runtime <dir with nvngx_dlssnr.dll>
//!             [--settings 188a|188b] [--iterations N] [--backend dx12|vulkan|both]
//!   both (911): the same input through DX12 and then Vulkan in one process; the receipt holds the
//!   DX12-vs-Vulkan output difference and, per backend, first-vs-last iteration (determinism).
//! ngx-nr-probe --vk-extensions --runtime <dir>   (911: NGX feature 18 Vulkan extension
//!             requirements vs the wgpu adapter's extensions; no device is created)
use d2r_ngx_nr::{NrContext, NrSettings};
use std::io::Write;
use std::path::{Path, PathBuf};

type Any = Box<dyn std::error::Error>;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn adapter_for(backends: wgpu::Backends) -> Result<wgpu::Adapter, Any> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = backends;
    desc.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: false, compatible_surface: None, apply_limit_buckets: false }))?;
    let ai = adapter.get_info();
    if ai.name != "NVIDIA GeForce RTX 5080" {
        return Err(format!("RTX 5080 required, got {:?}", ai.name).into());
    }
    Ok(adapter)
}

/// Vulkan device with wgpu-hal's own extensions/features plus the NGX feature 18 device
/// extensions, created like the traversal's precise owner (`device_from_raw`).
#[cfg(windows)]
fn vulkan_device(adapter: &wgpu::Adapter, runtime: &Path) -> Result<(wgpu::Device, wgpu::Queue), Any> {
    use ash::vk;
    let (_, ngx_dev) = d2r_ngx_nr::vulkan_required_extensions(adapter, runtime)?;
    let desc = wgpu::DeviceDescriptor { label: Some("nr-probe vulkan"), ..Default::default() };
    let open = unsafe {
        let hal = adapter.as_hal::<wgpu::hal::api::Vulkan>().ok_or("no Vulkan hal adapter")?;
        let instance = hal.shared_instance().raw_instance();
        let phd = hal.raw_physical_device();
        let mut extensions = hal.required_device_extensions(desc.required_features);
        for e in ngx_dev {
            let e: &'static std::ffi::CStr = Box::leak(std::ffi::CString::new(e)?.into_boxed_c_str());
            if !extensions.contains(&e) {
                extensions.push(e);
            }
        }
        let mut features = hal.physical_device_features(&extensions, desc.required_features);
        let priorities = [1.0f32];
        let family = [vk::DeviceQueueCreateInfo::default().queue_family_index(0).queue_priorities(&priorities)];
        let names: Vec<*const std::ffi::c_char> = extensions.iter().map(|s| s.as_ptr()).collect();
        let pre = vk::DeviceCreateInfo::default().queue_create_infos(&family).enabled_extension_names(&names);
        let create = features.add_to_device_create(pre);
        let raw = instance.create_device(phd, &create, None).map_err(|e| format!("vkCreateDevice: {e:?}"))?;
        hal.device_from_raw(raw, None, &extensions, desc.required_features, &desc.required_limits, &desc.memory_hints, 0, 0).map_err(|e| format!("device_from_raw: {e:?}"))?
    };
    Ok(unsafe { adapter.create_device_from_hal(open, &desc) }?)
}

struct Outcome {
    name: &'static str,
    off: Vec<u8>,
    first: Vec<u8>,
    last: Vec<u8>,
    create_ms: f64,
    eval_ms: Vec<f64>,
    gpu_ms: Vec<f64>,
    report: String,
}

fn run_backend(name: &'static str, rgba: &[u8], w: u32, h: u32, settings: &NrSettings, runtime: &Path, out: &Path, iterations: u32) -> Result<Outcome, Any> {
    let (device, queue) = match name {
        "dx12" => pollster(adapter_for(wgpu::Backends::DX12)?.request_device(&wgpu::DeviceDescriptor { label: Some("ngx-nr-probe"), ..Default::default() }))?,
        _ => vulkan_device(&adapter_for(wgpu::Backends::VULKAN)?, runtime)?,
    };
    device.on_uncaptured_error(std::sync::Arc::new(|e| eprintln!("uncaptured wgpu error: {e}")));
    let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
    let color = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("907 native frame"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::RENDER_ATTACHMENT,
        texture_binding_view_dimension: None,
        view_formats: &[],
    });
    queue.write_texture(color.as_image_copy(), rgba, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) }, size);
    let read = |tex: &wgpu::Texture| -> Result<Vec<u8>, Any> {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (w * h * 4) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(tex.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) } }, size);
        queue.submit([enc.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely())?;
        let v = buffer.slice(..).get_mapped_range().map_err(|e| format!("{e:?}"))?.to_vec();
        Ok(v)
    };
    let log_dir = out.join(name);
    let t0 = std::time::Instant::now();
    let mut nr = NrContext::new(&device, &queue, w, h, settings.clone(), runtime, &log_dir)?;
    let create_ms = t0.elapsed().as_secs_f64() * 1e3;
    let (mut eval_ms, mut first) = (vec![], vec![]);
    for i in 0..iterations {
        let mut enc = device.create_command_encoder(&Default::default());
        nr.encode_inputs(&mut enc, &color, None, None);
        let t = std::time::Instant::now();
        nr.submit_frame(&queue, [enc.finish()], None)?;
        device.poll(wgpu::PollType::wait_indefinitely())?;
        eval_ms.push(t.elapsed().as_secs_f64() * 1e3);
        if i == 0 {
            first = read(nr.output())?;
        }
    }
    let off = read(nr.input())?;
    let last = read(nr.output())?;
    let report = nr.report();
    // Timestamps of evaluation n are read when its ring slot is reused (evaluation n + 3).
    let gpu_ms = nr.gpu_ms();
    drop(nr);
    Ok(Outcome { name, off, first, last, create_ms, eval_ms, gpu_ms, report })
}

fn stats(a: &[u8], b: &[u8]) -> (f64, f64, u32) {
    let (mut changed, mut sum, mut max) = (0u64, 0u64, 0u32);
    for (p, q) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        let d: Vec<u32> = (0..3).map(|c| (p[c] as i32 - q[c] as i32).unsigned_abs()).collect();
        let s: u32 = d.iter().sum();
        changed += (s > 0) as u64;
        sum += s as u64;
        max = max.max(*d.iter().max().unwrap());
    }
    let px = (a.len() / 4) as f64;
    (changed as f64 * 100.0 / px, sum as f64 / (px * 3.0), max)
}

fn main() -> Result<(), Any> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--vk-extensions") {
        return vk_extensions(&PathBuf::from(arg(&args, "--runtime").ok_or("--runtime required")?));
    }
    let input = PathBuf::from(arg(&args, "--input").ok_or("--input required")?);
    let out = PathBuf::from(arg(&args, "--out").ok_or("--out required")?);
    let runtime = PathBuf::from(arg(&args, "--runtime").ok_or("--runtime required")?);
    let preset = arg(&args, "--settings").unwrap_or_else(|| "188a".into());
    let iterations: u32 = arg(&args, "--iterations").map(|s| s.parse()).transpose()?.unwrap_or(1).max(1);
    let backend = arg(&args, "--backend").unwrap_or_else(|| "dx12".into());
    let settings = match preset.as_str() {
        "188a" | "188b" => NrSettings::by_name(&preset, true).unwrap(),
        _ => return Err("probe has no host depth: use 188a or 188b (guides absent)".into()),
    };
    if !d2r_ngx_nr::built_with_ngx() {
        return Err("built without D2R_NGX_SDK".into());
    }
    std::fs::create_dir_all(&out)?;

    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&input)?));
    let mut reader = decoder.read_info()?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or("png size")?];
    let info = reader.next_frame(&mut buf)?;
    let (w, h) = (info.width, info.height);
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => buf[..(w * h * 4) as usize].to_vec(),
        png::ColorType::Rgb => buf[..(w * h * 3) as usize].chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        t => return Err(format!("unsupported png color {t:?}").into()),
    };
    let names: &[&'static str] = match backend.as_str() {
        "dx12" => &["dx12"],
        "vulkan" => &["vulkan"],
        "both" => &["dx12", "vulkan"],
        _ => return Err("--backend dx12|vulkan|both".into()),
    };
    let save = |name: &str, px: &[u8]| -> Result<(), Any> {
        let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(out.join(name))?), w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let rgb: Vec<u8> = px.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        enc.write_header()?.write_image_data(&rgb)?;
        Ok(())
    };
    let mut results = Vec::new();
    for name in names {
        let o = run_backend(name, &rgba, w, h, &settings, &runtime, &out, iterations)?;
        save(&format!("{name}-nr-off-input.png"), &o.off)?;
        save(&format!("{name}-nr-on-output.png"), &o.last)?;
        results.push(o);
    }
    let mut json = format!("{{\n \"input\": {:?},\n \"size\": [{w}, {h}],\n \"settings\": {:?},\n \"iterations\": {iterations},\n \"backends\": [\n", input.display().to_string(), settings.describe());
    for (k, o) in results.iter().enumerate() {
        let input_exact = o.off.chunks_exact(4).zip(rgba.chunks_exact(4)).all(|(a, b)| a[..3] == b[..3]);
        let (ch, mean, max) = stats(&o.off, &o.last);
        let det = o.first == o.last;
        let (dch, dmean, dmax) = stats(&o.first, &o.last);
        json += &format!(
            "  {{\"backend\": {:?}, \"createMs\": {:.2}, \"evaluateWaitMs\": {:?}, \"gpuMs\": {:?}, \"nrInputEqualsSourceRgb\": {input_exact}, \"changedPixelPercent\": {ch:.4}, \"meanAbsRgbDelta\": {mean:.5}, \"maxAbsDelta\": {max}, \"firstEqualsLastIteration\": {det}, \"firstVsLast\": [{dch:.4}, {dmean:.5}, {dmax}], \"ngx\": {:?}}}{}\n",
            o.name, o.create_ms, o.eval_ms, o.gpu_ms, o.report, if k + 1 < results.len() { "," } else { "" }
        );
    }
    json += " ]";
    if results.len() == 2 {
        let (ich, imean, imax) = stats(&results[0].off, &results[1].off);
        let (och, omean, omax) = stats(&results[0].last, &results[1].last);
        json += &format!(",\n \"dx12VsVulkanInput\": [{ich:.4}, {imean:.5}, {imax}],\n \"dx12VsVulkanOutput\": {{\"changedPixelPercent\": {och:.4}, \"meanAbsRgbDelta\": {omean:.5}, \"maxAbsDelta\": {omax}, \"identical\": {}}}", results[0].last == results[1].last);
    }
    json += "\n}\n";
    std::fs::File::create(out.join("receipt.json"))?.write_all(json.as_bytes())?;
    print!("{json}");
    Ok(())
}

#[cfg(windows)]
fn vk_extensions(runtime: &Path) -> Result<(), Any> {
    let adapter = adapter_for(wgpu::Backends::VULKAN)?;
    let (ngx_inst, ngx_dev) = d2r_ngx_nr::vulkan_required_extensions(&adapter, runtime)?;
    let hal = unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }.ok_or("not Vulkan")?;
    let inst: Vec<String> = hal.shared_instance().extensions().iter().map(|s| s.to_string_lossy().into_owned()).collect();
    let dev: Vec<String> = hal.required_device_extensions(adapter.features()).iter().map(|s| s.to_string_lossy().into_owned()).collect();
    println!("adapter {:?}", adapter.get_info().name);
    println!("ngx instance {ngx_inst:?}\nngx device {ngx_dev:?}");
    println!("wgpu instance {inst:?}\nwgpu device (all adapter features) {dev:?}");
    println!("missing instance {:?}", ngx_inst.iter().filter(|e| !inst.contains(e)).collect::<Vec<_>>());
    println!("missing device {:?}", ngx_dev.iter().filter(|e| !dev.contains(e)).collect::<Vec<_>>());
    Ok(())
}

fn pollster<F: std::future::Future>(f: F) -> F::Output {
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    fn noop(_: *const ()) {}
    fn clone(p: *const ()) -> RawWaker {
        RawWaker::new(p, &VT)
    }
    static VT: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
    let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VT)) };
    let mut cx = Context::from_waker(&waker);
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}
