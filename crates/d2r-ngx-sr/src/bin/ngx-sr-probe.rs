//! 1162 M1: DLSS Super Resolution (NGX feature 1) on a wgpu DX12 device with the game's own
//! nvngx_dlss.dll (loaded from the installed game folder, never copied).
//!
//! ngx-sr-probe --out <dir> [--runtime <dir with nvngx_dlss.dll>] [--input <frame.png>] [--iterations N]
//!
//! Steps: NGX init + capability query; optimal settings for every mode at 3840x2160 and 1920x1080;
//! feature create + N evaluations (original create flags 0xF, Halton(2,3) jitter as (jx, -jy),
//! zero motion vectors, constant far depth, exposure 1.0) for 4K Quality / Balanced / Performance
//! and 1080p Quality; per-evaluation GPU ms from timestamps around EvaluateFeature; the output of
//! the last evaluation as PNG; a second NGX Init on the same device (coexistence check with NR).
//! The input is the --input frame (a native frame dump) box-downsampled to the render size;
//! values are the 8-bit frame / 255 in an RGBA16F target (a still for the probe, not HDR scene
//! colour). Receipt: <out>/receipt.json.
use d2r_ngx_sr::{halton_jitter, CreateSpec, EvalInput, SrMode, SrNgx, SrState, SrTextures, ORIGINAL_CREATE_FLAGS};
use std::path::{Path, PathBuf};

type Any = Box<dyn std::error::Error>;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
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

fn f32_to_f16(v: f32) -> u16 {
    let x = v.to_bits();
    let sign = ((x >> 16) & 0x8000) as u16;
    let exp = ((x >> 23) & 0xFF) as i32 - 127 + 15;
    let mant = x & 0x7F_FFFF;
    if exp <= 0 {
        if exp < -10 {
            return sign;
        }
        let m = (mant | 0x80_0000) >> (1 - exp);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    if exp >= 31 {
        return sign | 0x7C00;
    }
    let h = sign as u32 | ((exp as u32) << 10) | (mant >> 13);
    // round to nearest
    (h + ((mant >> 12) & 1)) as u16
}

fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h & 0x8000) as u32) << 16;
    let exp = ((h >> 10) & 0x1F) as u32;
    let mant = (h & 0x3FF) as u32;
    let bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut e = 127 - 15 + 1;
            let mut m = mant;
            while m & 0x400 == 0 {
                m <<= 1;
                e -= 1;
            }
            sign | ((e as u32) << 23) | ((m & 0x3FF) << 13)
        }
    } else if exp == 31 {
        sign | 0x7F80_0000 | (mant << 13)
    } else {
        sign | ((exp + 127 - 15) << 23) | (mant << 13)
    };
    f32::from_bits(bits)
}

fn load_png(p: &Path) -> Result<(Vec<u8>, u32, u32), Any> {
    let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(p)?));
    let mut r = dec.read_info()?;
    let mut buf = vec![0; r.output_buffer_size().ok_or("png size")?];
    let info = r.next_frame(&mut buf)?;
    let (w, h) = (info.width, info.height);
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..(w * h * 4) as usize].to_vec(),
        png::ColorType::Rgb => buf[..(w * h * 3) as usize].chunks(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        t => return Err(format!("png color type {t:?}").into()),
    };
    Ok((rgba, w, h))
}

fn save_png(p: &Path, rgba: &[u8], w: u32, h: u32) -> Result<(), Any> {
    let mut e = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(p)?), w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header()?.write_image_data(rgba)?;
    Ok(())
}

/// Area-weighted resample of an RGBA8 image to (dw, dh), as f32 0..1.
fn resample(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<[f32; 4]> {
    let (fx, fy) = (sw as f64 / dw as f64, sh as f64 / dh as f64);
    let mut out = vec![[0f32; 4]; (dw * dh) as usize];
    for y in 0..dh {
        let (y0, y1) = (y as f64 * fy, (y + 1) as f64 * fy);
        for x in 0..dw {
            let (x0, x1) = (x as f64 * fx, (x + 1) as f64 * fx);
            let mut acc = [0f64; 4];
            let mut wsum = 0.0;
            let mut sy = y0.floor() as u32;
            while (sy as f64) < y1 && sy < sh {
                let wy = (y1.min(sy as f64 + 1.0) - y0.max(sy as f64)).max(0.0);
                let mut sx = x0.floor() as u32;
                while (sx as f64) < x1 && sx < sw {
                    let wx = (x1.min(sx as f64 + 1.0) - x0.max(sx as f64)).max(0.0);
                    let w = wx * wy;
                    let i = ((sy * sw + sx) * 4) as usize;
                    for c in 0..4 {
                        acc[c] += w * src[i + c] as f64;
                    }
                    wsum += w;
                    sx += 1;
                }
                sy += 1;
            }
            let o = &mut out[(y * dw + x) as usize];
            for c in 0..4 {
                o[c] = (acc[c] / wsum / 255.0) as f32;
            }
        }
    }
    out
}

fn psnr(a: &[u8], b: &[u8]) -> f64 {
    let mut se = 0f64;
    let mut n = 0f64;
    for (pa, pb) in a.chunks(4).zip(b.chunks(4)) {
        for c in 0..3 {
            let d = pa[c] as f64 - pb[c] as f64;
            se += d * d;
            n += 1.0;
        }
    }
    10.0 * (255.0f64 * 255.0 / (se / n).max(1e-12)).log10()
}

fn tex(device: &wgpu::Device, label: &str, w: u32, h: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        texture_binding_view_dimension: None,
        view_formats: &[],
    })
}

struct CaseResult {
    json: serde_json::Value,
}

#[allow(clippy::too_many_arguments)]
fn run_case(device: &wgpu::Device, queue: &wgpu::Queue, ngx: &mut SrNgx, frame: &(Vec<u8>, u32, u32), mode: SrMode, out_w: u32, out_h: u32, iterations: u32, out: &Path) -> Result<CaseResult, Any> {
    let opt = ngx.optimal(mode, out_w, out_h);
    let (rw, rh) = (opt.render_w, opt.render_h);
    let name = format!("{}-{}x{}", mode.name(), out_w, out_h);
    let usage_in = wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING;
    let color = tex(device, "sr color", rw, rh, wgpu::TextureFormat::Rgba16Float, usage_in);
    let depth = tex(device, "sr depth", rw, rh, wgpu::TextureFormat::R32Float, usage_in);
    let mvec = tex(device, "sr mvec", rw, rh, wgpu::TextureFormat::Rg16Float, usage_in);
    let exposure = tex(device, "sr exposure", 1, 1, wgpu::TextureFormat::R32Float, usage_in);
    let output = tex(device, "sr output", out_w, out_h, wgpu::TextureFormat::Rgba16Float, wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING);

    // Inputs: frame resampled to the render size; far depth 0 (inverted Z); zero motion; exposure 1.
    let rgb = resample(&frame.0, frame.1, frame.2, rw, rh);
    let color_bytes: Vec<u8> = rgb.iter().flat_map(|p| [p[0], p[1], p[2], 1.0]).flat_map(|v| f32_to_f16(v).to_le_bytes()).collect();
    let extent = |w, h| wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
    queue.write_texture(color.as_image_copy(), &color_bytes, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(rw * 8), rows_per_image: Some(rh) }, extent(rw, rh));
    queue.write_texture(depth.as_image_copy(), &vec![0u8; (rw * rh * 4) as usize], wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(rw * 4), rows_per_image: Some(rh) }, extent(rw, rh));
    queue.write_texture(mvec.as_image_copy(), &vec![0u8; (rw * rh * 4) as usize], wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(rw * 4), rows_per_image: Some(rh) }, extent(rw, rh));
    queue.write_texture(exposure.as_image_copy(), &1.0f32.to_le_bytes(), wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) }, extent(1, 1));
    // Bring the output into the wgpu tracker state COPY_SRC (lazy zero-init + copy).
    let readback = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (out_w * out_h * 8) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
    let copy_out = |enc: &mut wgpu::CommandEncoder| {
        enc.copy_texture_to_buffer(output.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &readback, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(out_w * 8), rows_per_image: Some(out_h) } }, extent(out_w, out_h));
    };
    let mut enc = device.create_command_encoder(&Default::default());
    copy_out(&mut enc);
    queue.submit([enc.finish()]);
    device.poll(wgpu::PollType::wait_indefinitely())?;

    let spec = CreateSpec { render_w: rw, render_h: rh, out_w, out_h, mode, flags: ORIGINAL_CREATE_FLAGS };
    let t0 = std::time::Instant::now();
    let created = ngx.create(spec);
    let create_ms = t0.elapsed().as_secs_f64() * 1e3;
    for l in ngx.take_log() {
        println!("1162 {name}: {l}");
    }
    let feature = match created {
        Ok(f) => f,
        Err(e) => {
            println!("1162 {name}: CREATE FAILED {e}");
            return Ok(CaseResult { json: serde_json::json!({ "case": name, "optimal": opt.line(), "create": e.to_string(), "create_ms": create_ms }) });
        }
    };
    if let Some((p, v)) = d2r_ngx_sr::loaded_runtime() {
        println!("1162 loaded nvngx_dlss.dll: {p} version {v}");
    }
    let textures = SrTextures {
        color: (&color, SrState::CopyDst),
        depth: (&depth, SrState::CopyDst),
        mvec: (&mvec, SrState::CopyDst),
        exposure: Some((&exposure, SrState::CopyDst)),
        output: (&output, SrState::CopySrc),
    };
    let mut eval_err = None;
    let mut cpu_ms = Vec::new();
    for i in 0..iterations {
        let (jx, jy) = halton_jitter(i as u64);
        let e = EvalInput { jitter: (jx, -jy), mv_scale: (-(rw as f32), -(rh as f32)), reset: i == 0, sharpness: 0.0, render_w: rw, render_h: rh, pre_exposure: 0.0 };
        queue.submit([]);
        let t = std::time::Instant::now();
        if let Err(err) = ngx.evaluate(&feature, &textures, &e) {
            eval_err = Some(err.to_string());
            break;
        }
        cpu_ms.push(t.elapsed().as_secs_f64() * 1e3);
    }
    for l in ngx.take_log() {
        println!("1162 {name}: {l}");
    }
    let gpu_ms = ngx.drain_gpu_ms();
    let mut enc = device.create_command_encoder(&Default::default());
    copy_out(&mut enc);
    queue.submit([enc.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely())?;
    let half = readback.slice(..).get_mapped_range().map_err(|e| format!("{e:?}"))?.to_vec();
    readback.unmap();
    let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let rgba: Vec<u8> = half.chunks(8).flat_map(|p| {
        let c = |k: usize| f16_to_f32(u16::from_le_bytes([p[2 * k], p[2 * k + 1]]));
        [to8(c(0)), to8(c(1)), to8(c(2)), 255]
    }).collect();
    let png_out = out.join(format!("sr-{name}.png"));
    save_png(&png_out, &rgba, out_w, out_h)?;
    // Reference: the original frame at the output size and a bilinear-equivalent (area) upscale of the input.
    let reference: Vec<u8> = resample(&frame.0, frame.1, frame.2, out_w, out_h).iter().flat_map(|p| [to8(p[0]), to8(p[1]), to8(p[2]), 255]).collect();
    let input8: Vec<u8> = rgb.iter().flat_map(|p| [to8(p[0]), to8(p[1]), to8(p[2]), 255]).collect();
    let upscaled: Vec<u8> = resample(&input8, rw, rh, out_w, out_h).iter().flat_map(|p| [to8(p[0]), to8(p[1]), to8(p[2]), 255]).collect();
    let (psnr_sr, psnr_up) = (psnr(&rgba, &reference), psnr(&upscaled, &reference));
    let release = ngx.release(feature);
    let sorted = {
        let mut s = gpu_ms.clone();
        s.sort_by(|a, b| a.partial_cmp(b).unwrap());
        s
    };
    let p50 = sorted.get(sorted.len() / 2).copied().unwrap_or(f64::NAN);
    let steady: Vec<f64> = gpu_ms.iter().skip(2).copied().collect();
    let mean = if steady.is_empty() { f64::NAN } else { steady.iter().sum::<f64>() / steady.len() as f64 };
    println!(
        "1162 {name}: render {rw}x{rh} create {create_ms:.1} ms; {} evaluations, GPU evaluate p50 {p50:.3} ms mean(after 2) {mean:.3} ms first {:.3} ms; PSNR vs native frame: SR {psnr_sr:.2} dB, area upscale {psnr_up:.2} dB; release=0x{release:X}{}",
        gpu_ms.len(),
        gpu_ms.first().copied().unwrap_or(f64::NAN),
        eval_err.as_ref().map(|e| format!("; EVALUATE ERROR {e}")).unwrap_or_default()
    );
    Ok(CaseResult {
        json: serde_json::json!({
            "case": name, "optimal": opt.line(), "render": [rw, rh], "output": [out_w, out_h], "sharpness": opt.sharpness,
            "create_ms": create_ms, "evaluations": gpu_ms.len(), "evaluate_error": eval_err,
            "gpu_evaluate_ms": gpu_ms, "gpu_evaluate_p50_ms": p50, "gpu_evaluate_mean_after2_ms": mean, "cpu_record_execute_ms": cpu_ms,
            "psnr_sr_db": psnr_sr, "psnr_area_upscale_db": psnr_up, "png": png_out.display().to_string(), "release": format!("0x{release:X}"),
        }),
    })
}

fn main() -> Result<(), Any> {
    let args: Vec<String> = std::env::args().collect();
    let out = PathBuf::from(arg(&args, "--out").ok_or("--out <dir> required")?);
    std::fs::create_dir_all(&out)?;
    let runtime = arg(&args, "--runtime").map(PathBuf::from).or_else(d2r_ngx_sr::game_runtime_dir).ok_or("no game folder with nvngx_dlss.dll (use --runtime)")?;
    let iterations: u32 = arg(&args, "--iterations").and_then(|s| s.parse().ok()).unwrap_or(32);
    let frame = match arg(&args, "--input") {
        Some(p) => load_png(Path::new(&p))?,
        None => {
            let (w, h) = (3840u32, 2160u32);
            let v = (0..w * h).flat_map(|i| {
                let (x, y) = (i % w, i / w);
                let c = (((x / 64) + (y / 64)) % 2) as u8 * 200 + 30;
                [c, (x * 255 / w) as u8, (y * 255 / h) as u8, 255]
            }).collect();
            (v, w, h)
        }
    };
    println!("1162 runtime folder: {} (nvngx_dlss.dll present: {})", runtime.display(), runtime.join("nvngx_dlss.dll").is_file());
    println!("1162 input frame {}x{}", frame.1, frame.2);

    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::DX12;
    desc.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: false, compatible_surface: None, apply_limit_buckets: false }))?;
    let ai = adapter.get_info();
    println!("1162 adapter: {} driver {} {}", ai.name, ai.driver, ai.driver_info);
    let (device, queue) = pollster(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("ngx-sr-probe"), ..Default::default() }))?;
    device.on_uncaptured_error(std::sync::Arc::new(|e| eprintln!("uncaptured wgpu error: {e}")));

    let runtime_dirs = vec![runtime.clone()];
    let t0 = std::time::Instant::now();
    let ngx = SrNgx::new(&device, &queue, &runtime_dirs, &out.join("ngx-logs"));
    let init_ms = t0.elapsed().as_secs_f64() * 1e3;
    let mut ngx = match ngx {
        Ok(n) => n,
        Err(e) => {
            println!("1162 NGX INIT FAILED: {e}");
            std::fs::write(out.join("receipt.json"), serde_json::to_vec_pretty(&serde_json::json!({ "adapter": ai.name, "driver": ai.driver_info, "init": e.to_string() }))?)?;
            return Err(e.into());
        }
    };
    let mut receipt = serde_json::json!({ "adapter": ai.name, "driver": ai.driver_info, "runtime_folder": runtime.display().to_string(), "init_ms": init_ms });
    for l in ngx.take_log() {
        println!("1162 {l}");
    }
    let cap = ngx.capability();
    for l in &cap {
        println!("1162 capability {l}");
    }
    receipt["capability"] = serde_json::json!(cap);
    let mut optimal = Vec::new();
    for (w, h) in [(3840u32, 2160u32), (1920, 1080)] {
        for m in SrMode::ALL {
            let o = ngx.optimal(m, w, h);
            println!("1162 {}", o.line());
            optimal.push(o.line());
        }
    }
    receipt["optimal"] = serde_json::json!(optimal);
    let mut cases = Vec::new();
    if ngx.available() {
        for (m, w, h) in [(SrMode::Quality, 3840u32, 2160u32), (SrMode::Balanced, 3840, 2160), (SrMode::Performance, 3840, 2160), (SrMode::Quality, 1920, 1080)] {
            match run_case(&device, &queue, &mut ngx, &frame, m, w, h, iterations, &out) {
                Ok(r) => cases.push(r.json),
                Err(e) => {
                    println!("1162 case {} {w}x{h} error: {e}", m.name());
                    cases.push(serde_json::json!({ "case": format!("{}-{w}x{h}", m.name()), "error": e.to_string() }));
                }
            }
        }
    } else {
        println!("1162 SuperSampling.Available is 0: no create attempted");
    }
    receipt["cases"] = serde_json::json!(cases);
    if let Some((p, v)) = d2r_ngx_sr::loaded_runtime() {
        receipt["loaded_runtime"] = serde_json::json!({ "path": p, "version": v });
    }
    let second = ngx.second_init_code(&runtime_dirs, &out.join("ngx-logs"));
    println!("1162 second Init on the same device = 0x{second:X}");
    receipt["second_init"] = serde_json::json!(format!("0x{second:X}"));
    drop(ngx);
    std::fs::write(out.join("receipt.json"), serde_json::to_vec_pretty(&receipt)?)?;
    println!("1162 receipt {}", out.join("receipt.json").display());
    Ok(())
}
