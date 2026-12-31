//! grass P7 GPU A/B: the translated resolve pair and the stored resolve09 text, each drawn by
//! the consumer (`WeightedResolve`) over the same fixed HDR / accumulation / revealage textures,
//! compared texel for texel. Needs a GPU (run under the GPU lock) and the installed game:
//! `D2R_GAME_FILES`, `D2R_CASCLIB`, `D2R_RESOLVE_ROOT` (repository root holding resolve09).
use crate::map_particles::particle_gpu::WeightedResolve;
use crate::resolve_translate as t;

const W: u32 = 256;
const H: u32 = 256;

/// Deterministic finite half-float texels: exponent in `[lo, hi]`, random mantissa, positive.
fn halves(seed: u64, lo: u16, hi: u16) -> Vec<u8> {
    let mut s = seed;
    let mut out = Vec::with_capacity((W * H * 8) as usize);
    for _ in 0..W * H * 4 {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let r = (s >> 33) as u32;
        let e = lo + (r % u32::from(hi - lo + 1)) as u16;
        let m = ((r >> 8) & 0x3ff) as u16;
        out.extend_from_slice(&((e << 10) | m).to_le_bytes());
    }
    out
}

fn run(device: &wgpu::Device, queue: &wgpu::Queue, texts: (&str, &str), hdr0: &[u8], sum0: &[u8], reveal0: &[u8]) -> Vec<u8> {
    crate::formats::keep_before("resolve GPU test uploads RGBA16F HDR texels");
    let tex = |label, usage| device.create_texture(&wgpu::TextureDescriptor { label: Some(label), size: wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba16Float, usage, texture_binding_view_dimension: None, view_formats: &[] });
    let hdr = tex("hdr", wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST);
    let sum = tex("sum", wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
    let reveal = tex("reveal", wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
    let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(W * 8), rows_per_image: Some(H) };
    for (t, b) in [(&hdr, hdr0), (&sum, sum0), (&reveal, reveal0)] {
        queue.write_texture(t.as_image_copy(), b, layout, t.size());
    }
    let (sv, rv, hv) = (sum.create_view(&Default::default()), reveal.create_view(&Default::default()), hdr.create_view(&Default::default()));
    let resolve = WeightedResolve::prepare_at(device, queue, texts, "resolve A/B", &sv, &rv, [W, H]).unwrap();
    let read = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: u64::from(W * H * 8), usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let mut e = device.create_command_encoder(&Default::default());
    resolve.encode(&mut e, &hdr, &hv).unwrap();
    e.copy_texture_to_buffer(hdr.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &read, layout }, hdr.size());
    let sub = queue.submit([e.finish()]).expect("GPU test submission failed");
    read.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(std::time::Duration::from_secs(60)) }).unwrap();
    let v = read.slice(..).get_mapped_range().unwrap().to_vec();
    v
}

#[test]
#[ignore = "GPU; run under the GPU lock with D2R_GAME_FILES, D2R_CASCLIB, D2R_RESOLVE_ROOT"]
fn gpu_translated_resolve_equals_frozen_resolve() {
    d2r_assets::gamefiles::require();
    let g = d2r_assets::gamefiles::active().unwrap();
    let rd = |rel: &str| g.read(rel).unwrap_or_else(|e| panic!("{rel}: {}", e.0));
    let dxbc = t::dxbc_from_containers(&rd(t::VS_BIN), &rd(t::PS_BIN)).unwrap();
    let [(_, tv), (_, tf)] = t::translate(&dxbc).unwrap().files;
    let root = std::path::PathBuf::from(std::env::var("D2R_RESOLVE_ROOT").expect("D2R_RESOLVE_ROOT"));
    let stored = crate::actor_resolve::OriginalResolveProgram::load_frozen_resolve(&root).unwrap();
    let (sv, sf) = stored.wgsl();

    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::DX12;
    desc.flags = wgpu::InstanceFlags::empty();
    let instance = wgpu::Instance::new(desc);
    let adapter = crate::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: false, compatible_surface: None, apply_limit_buckets: false })).unwrap();
    let info = adapter.get_info();
    assert!(matches!(info.device_type, wgpu::DeviceType::DiscreteGpu | wgpu::DeviceType::IntegratedGpu), "hardware adapter required");
    let (device, queue) = crate::block_on(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("resolve A/B"), ..Default::default() })).unwrap();

    // HDR scene ~[2^-8, 2^3], accumulation ~[2^-10, 2^4], revealage ~[2^-14, 1).
    let (hdr0, sum0, reveal0) = (halves(1129, 7, 18), halves(1130, 5, 19), halves(1131, 1, 14));
    let a = run(&device, &queue, (&tv, &tf), &hdr0, &sum0, &reveal0);
    let b = run(&device, &queue, (sv, sf), &hdr0, &sum0, &reveal0);
    let a16: Vec<u16> = a.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let b16: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let differing_texels = a16.chunks_exact(4).zip(b16.chunks_exact(4)).filter(|(x, y)| x != y).count();
    let max_ulp = a16.iter().zip(&b16).map(|(x, y)| (i32::from(*x) - i32::from(*y)).unsigned_abs()).max().unwrap();
    let changed = a16.chunks_exact(4).zip(hdr0.chunks_exact(8)).filter(|(x, h)| x.iter().flat_map(|v| v.to_le_bytes()).ne(h.iter().copied())).count();
    println!(
        "RESOLVE_GPU adapter {} {:?}: texels {} differing {} max_half_ulp {} (resolve changed {} of the input texels) translated fs {} resolve09 fs {}",
        info.name, info.backend, W * H, differing_texels, max_ulp, changed, d2r_shader_iridia::sha256(tf.as_bytes()), d2r_shader_iridia::sha256(sf.as_bytes())
    );
    assert!(changed > 0, "the resolve wrote the target");
    assert_eq!(differing_texels, 0, "translated resolve output equals resolve09 texel for texel");
}
