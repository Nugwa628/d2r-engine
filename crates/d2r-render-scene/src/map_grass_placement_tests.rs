use super::*;
use std::path::PathBuf;

fn window(name: &str) -> PathBuf {
    let root = std::env::var_os("D2R_MAP_FIXTURE_ROOT")
        .or_else(|| std::env::var_os("D2R_ROOT"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(option_env!("D2R_MAP_FIXTURE_ROOT")
            .unwrap_or(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.."))));
    root.join(format!("artifacts/blood-moor-endless151/pipeline17/region-5/terrain/grass-height-{name}"))
}
/// A captured window file (host fixtures outside git, read only by ignored tests).
fn window_file(name: &str, file: &str) -> Vec<u8> {
    let p = window(name).join(file);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e} (set D2R_MAP_FIXTURE_ROOT or D2R_ROOT)", p.display()))
}
fn original_cs(name: &str) -> Vec<u8> {
    let meta = window_file(name, "runtime-grass.d12");
    let at = meta.windows(4).position(|w| w == b"DXBC").unwrap();
    let n = u32::from_le_bytes(meta[at + 24..at + 28].try_into().unwrap()) as usize;
    meta[at..at + n].to_vec()
}
fn small() -> PlacementInputs {
    let tex = |slot, w: u32, h: u32, array| InputTexture { slot, width: w, height: h, layers: 1, array, texels: vec![0u8; (w * h * 16) as usize].into() };
    PlacementInputs { extent: [16, 8], capacity: 128, constants: CB_BYTES.map(|n| Arc::<[u8]>::from(vec![0u8; n as usize])), textures: vec![tex(10, 1, 1, true), tex(35, 4, 4, false), tex(36, 4, 4, false), tex(41, 4, 4, false)] }
}
fn encode(i: &PlacementInputs) -> Vec<u8> {
    let mut b = b"D2GRASS1".to_vec();
    for v in [i.extent[0], i.extent[1], i.capacity] { b.extend(v.to_le_bytes()); }
    for c in &i.constants { b.extend_from_slice(c); }
    b.extend((i.textures.len() as u32).to_le_bytes());
    for t in &i.textures { for v in [t.slot, t.width, t.height, t.layers, t.array as u32, t.texels.len() as u32] { b.extend(v.to_le_bytes()); } b.extend_from_slice(&t.texels); }
    b
}

#[test]
#[ignore = "reads captured region-5 grass window inputs outside git (D2R_MAP_FIXTURE_ROOT)"]
fn genuine_window_inputs_give_the_original_dispatch_domain() {
    let b = window_file("272-16", "input.d12");
    let i = PlacementInputs::parse_d2grass1(&b).unwrap();
    let p = PlacementPlan::new(&i).unwrap();
    assert_eq!(p, PlacementPlan { dispatch: [144, 144, 1], capacity: 1_327_104, record_bytes: 212_336_640 });
    assert_eq!(i.textures.iter().map(|t| (t.slot, t.width, t.layers, t.array)).collect::<Vec<_>>(), [(10, 1, 1, true), (35, 2304, 1, false), (36, 2304, 1, false), (41, 2304, 1, false)]);
}

#[test]
fn original_cs_bindings_and_single_append_match_the_runtime() {
    // The strict and tolerant modes are passed explicitly: the result must not depend on whether the
    // test process inherits D2R_VERSION_TOLERANT (lane test scripts export it, the package sets it).
    d2r_assets::gamefiles::require();
    let bytes = d2r_assets::gamefiles::shader_permutation("data/hd/shaders/cs_grass_placement_c.bin", 0).unwrap();
    let cs = Dxbc::parse(&bytes).unwrap();
    check_original_cs(&cs).unwrap();
    for tolerant in [false, true] { check_original_cs_in(&cs, tolerant).unwrap(); }
    assert_eq!(cs.opcode_counts[&opcode::IMM_ATOMIC_IADD], 1);
    let mut other = cs.clone();
    other.sha256[3] ^= 1;
    assert!(check_original_cs_in(&other, false).is_err(), "strict: a CS whose hash differs from the pinned original is refused");
    // A truly modified container: one byte of the DXBC checksum field flipped. It parses to the same
    // bindings and opcodes, so only the pinned hash can tell it from the original.
    let mut changed = bytes.clone();
    changed[4] ^= 1;
    let modified = Dxbc::parse(&changed).unwrap();
    assert_ne!(modified.sha256, cs.sha256);
    assert_eq!((&modified.declarations, &modified.opcode_counts), (&cs.declarations, &cs.opcode_counts));
    assert!(check_original_cs_in(&modified, false).is_err(), "strict: a modified original CS is refused");
    // Game-version tolerance (another D2R patch): the hash difference only warns, the GPU runs the
    // bundled translation of the pinned program.
    assert!(check_original_cs_in(&modified, true).is_ok());
    for tolerant in [false, true] {
        let mut two = cs.clone();
        *two.opcode_counts.get_mut(&opcode::IMM_ATOMIC_IADD).unwrap() = 2;
        assert!(check_original_cs_in(&two, tolerant).is_err(), "a second append would make counter word 1 differ from the record count");
        let mut raw = cs.clone();
        raw.opcode_counts.insert(166, 1);
        assert!(check_original_cs_in(&raw, tolerant).is_err(), "store_raw could write the counter");
    }
}

#[test]
#[ignore = "reads captured region-5 grass window runtimes outside git (D2R_MAP_FIXTURE_ROOT)"]
fn every_window_uses_the_same_original_cs() {
    let all = ["224-16", "224-32", "240-16", "240-32", "256-16", "256-32", "272-16", "272-32"];
    let first = original_cs(all[0]);
    for w in &all[1..] { assert_eq!(original_cs(w), first); }
}

#[test]
fn plan_refuses_non_source_domains() {
    let ok = small();
    assert_eq!(PlacementPlan::new(&ok).unwrap().dispatch, [2, 1, 1]);
    let mut i = small(); i.extent = [12, 8]; i.capacity = 96; assert!(PlacementPlan::new(&i).is_err());
    let mut i = small(); i.capacity = 127; assert!(PlacementPlan::new(&i).is_err());
    let mut i = small(); i.extent = [1256, 1200]; i.capacity = 1256 * 1200; assert!(PlacementPlan::new(&i).is_err(), "capacity bound");
    let mut i = small(); i.constants[2] = vec![0u8; 56320].into(); assert!(PlacementPlan::new(&i).is_err());
    let mut i = small(); i.textures[1].slot = 34; assert!(PlacementPlan::new(&i).is_err());
    let mut i = small(); i.textures[1].array = true; assert!(PlacementPlan::new(&i).is_err());
    let mut i = small(); i.textures[0].array = false; assert!(PlacementPlan::new(&i).is_err());
    let mut i = small(); i.textures[2].texels = vec![0u8; 16].into(); assert!(PlacementPlan::new(&i).is_err());
}

#[test]
fn d2grass1_reader_is_exact() {
    let b = encode(&small());
    let i = PlacementInputs::parse_d2grass1(&b).unwrap();
    assert_eq!(i.extent, [16, 8]);
    assert!(PlacementInputs::parse_d2grass1(&b[..b.len() - 1]).is_err());
    let mut t = b.clone(); t.push(0); assert!(PlacementInputs::parse_d2grass1(&t).is_err());
    let mut m = b.clone(); m[0] = b'X'; assert!(PlacementInputs::parse_d2grass1(&m).is_err());
}

#[test]
fn reference_setters_write_only_their_documented_words() {
    let mut cbs = CB_BYTES.map(|n| vec![0u8; n as usize]);
    let vp: [f32; 16] = std::array::from_fn(|i| i as f32 + 1.0);
    apply_reference_setters(&mut cbs, &ReferenceSetters { world_view_projection: vp, eye_object: [7.0, 8.0, 9.0], wind: None }).unwrap();
    let f = |b: &[u8], at: usize| f32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    assert_eq!((f(&cbs[1], 336), f(&cbs[1], 396)), (1.0, 16.0));
    assert_eq!((f(&cbs[0], 16), f(&cbs[0], 24)), (7.0, 9.0));
    assert_eq!(cbs[0].iter().filter(|b| **b != 0).count() + cbs[1].iter().filter(|b| **b != 0).count(), cbs[0][16..28].iter().filter(|b| **b != 0).count() + cbs[1][336..400].iter().filter(|b| **b != 0).count());
    assert!(cbs[2].iter().chain(&cbs[3]).all(|b| *b == 0));
    apply_reference_setters(&mut cbs, &ReferenceSetters { world_view_projection: vp, eye_object: [7.0, 8.0, 9.0], wind: Some(([1.0, 0.0, 0.0, 0.5, 2.0, 3.0, 4.0, 5.0], 1.25)) }).unwrap();
    assert_eq!((f(&cbs[0], 55 * 16), f(&cbs[0], 55 * 16 + 12), f(&cbs[0], 57 * 16), f(&cbs[0], 44)), (1.0, 0.5, 2.0, 1.25));
    assert!(apply_reference_setters(&mut cbs, &ReferenceSetters { world_view_projection: [f32::NAN; 16], eye_object: [0.0; 3], wind: None }).is_err());
    let mut short = cbs.clone(); short[0].pop();
    assert!(apply_reference_setters(&mut short, &ReferenceSetters { world_view_projection: vp, eye_object: [0.0; 3], wind: None }).is_err());
}

#[test]
fn payload_and_reset_words_are_pinned() {
    assert!(PlacementShader::from_compiler_wgsl("@compute @workgroup_size(8,8,1) fn main() {}").is_err());
    assert_eq!(ARGS_RESET, [11, 0, 0, 0]);
    assert_eq!(COUNTER_RESET, [0; 8]);
    let l = required_limits(&PlacementPlan { dispatch: [144, 144, 1], capacity: 1_327_104, record_bytes: 212_336_640 }, wgpu::Limits::default());
    assert!(l.max_storage_buffer_binding_size >= 212_336_640 && l.max_buffer_size >= 212_336_640);
}

/// GPU (root grant only): original CS placement through the pinned compiler payload on a hardware
/// Vulkan adapter. Env: D2R_GRASS_WGSL, D2R_GRASS_WINDOW (input.d12), D2R_GRASS_OUT.
#[test]
#[ignore = "GPU: run only under a root grant and the Job wrapper"]
fn gpu_original_placement_readback() {
    let wgsl = std::fs::read_to_string(std::env::var("D2R_GRASS_WGSL").unwrap()).unwrap();
    let inputs = PlacementInputs::parse_d2grass1(&std::fs::read(std::env::var("D2R_GRASS_WINDOW").unwrap()).unwrap()).unwrap();
    let out = PathBuf::from(std::env::var("D2R_GRASS_OUT").unwrap());
    std::fs::create_dir_all(&out).unwrap();
    let shader = PlacementShader::from_compiler_wgsl(&wgsl).unwrap();
    let plan = PlacementPlan::new(&inputs).unwrap();
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    // D2R_GRASS_BACKEND=dx12-warp: CPU dry run of the same path on the D3D12 WARP adapter.
    let warp = std::env::var("D2R_GRASS_BACKEND").as_deref() == Ok("dx12-warp");
    desc.backends = if warp { wgpu::Backends::DX12 } else { wgpu::Backends::VULKAN };
    desc.flags = wgpu::InstanceFlags::empty();
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster_block(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: warp, compatible_surface: None, apply_limit_buckets: false })).unwrap();
    let info = adapter.get_info();
    if warp { assert_eq!(info.device_type, wgpu::DeviceType::Cpu, "WARP dry run must not touch the GPU"); } else { assert!(matches!(info.device_type, wgpu::DeviceType::DiscreteGpu | wgpu::DeviceType::IntegratedGpu), "hardware adapter required"); }
    let ts = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
    let features = required_features() | if ts { wgpu::Features::TIMESTAMP_QUERY } else { wgpu::Features::empty() };
    println!("ADAPTER {:?} limits storage={} buffer={}", info, adapter.limits().max_storage_buffer_binding_size, adapter.limits().max_buffer_size);
    let (device, queue) = pollster_block(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("grass placement"), required_features: features, required_limits: required_limits(&plan, wgpu::Limits::default()), ..Default::default() })).unwrap();
    let t0 = std::time::Instant::now();
    let pipe = PlacementPipeline::new(&device, &shader);
    let constants = inputs.constants.clone().map(|c| c.to_vec());
    let w = WindowPlacement::new(&device, &queue, &pipe, &inputs, &constants).unwrap();
    let setup_ms = t0.elapsed().as_secs_f64() * 1e3;
    let query = ts.then(|| device.create_query_set(&wgpu::QuerySetDescriptor { label: Some("grass ts"), ty: wgpu::QueryType::Timestamp, count: 2 }));
    let qbuf = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 16, usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
    let read = |size: u64| device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let mut gpu_ms = vec![];
    let mut wall_ms = vec![];
    let (rc, ra, rr, rq) = (read(32), read(16), read(plan.record_bytes), read(16));
    for run in 0..6 {
        let mut e = device.create_command_encoder(&Default::default());
        w.record_timed(&pipe, &mut e, query.as_ref().map(|q| wgpu::ComputePassTimestampWrites { query_set: q, beginning_of_pass_write_index: Some(0), end_of_pass_write_index: Some(1) }));
        if let Some(q) = &query { e.resolve_query_set(q, 0..2, &qbuf, 0); e.copy_buffer_to_buffer(&qbuf, 0, &rq, 0, 16); }
        let last = run == 5;
        if last { e.copy_buffer_to_buffer(&w.counter, 0, &rc, 0, 32); e.copy_buffer_to_buffer(&w.args, 0, &ra, 0, 16); e.copy_buffer_to_buffer(&w.records, 0, &rr, 0, plan.record_bytes); }
        let t = std::time::Instant::now();
        let sub = queue.submit([e.finish()]).expect("GPU test submission failed");
        let bufs: Vec<&wgpu::Buffer> = if last { vec![&rq, &rc, &ra, &rr] } else { vec![&rq] };
        let (tx, rx) = std::sync::mpsc::channel();
        for b in &bufs { let tx = tx.clone(); b.slice(..).map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); }); }
        device.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(std::time::Duration::from_secs(60)) }).unwrap();
        for _ in &bufs { rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap().unwrap(); }
        wall_ms.push(t.elapsed().as_secs_f64() * 1e3);
        if ts { let v = rq.slice(..).get_mapped_range().unwrap(); let t: [u64; 2] = bytemuck::pod_read_unaligned(&v[..16]); gpu_ms.push((t[1].wrapping_sub(t[0])) as f64 * f64::from(queue.get_timestamp_period()) / 1e6); }
        rq.unmap();
        if last {
            let counter: Vec<u32> = bytemuck::pod_collect_to_vec(&rc.slice(..).get_mapped_range().unwrap()[..]);
            let args: Vec<u32> = bytemuck::pod_collect_to_vec(&ra.slice(..).get_mapped_range().unwrap()[..]);
            let n = counter[1] as usize;
            assert!(n as u32 <= plan.capacity);
            assert_eq!(args, [11, counter[1], 0, 0]);
            std::fs::write(out.join("counter.bin"), bytemuck::cast_slice(&counter)).unwrap();
            std::fs::write(out.join("records.bin"), &rr.slice(..).get_mapped_range().unwrap()[..n * 160]).unwrap();
            let report = serde_json::json!({"visibility":"private","publish":false,"draft":true,"adapter":format!("{} {:?} {}", info.name, info.backend, info.driver_info),"payload_sha256":CS_PAYLOAD_WGSL_SHA256,"dispatch":plan.dispatch,"counter":counter,"args":args,"setup_ms":setup_ms,"gpu_ms":gpu_ms,"submit_wall_ms":wall_ms,"note":"run 0 includes first-use costs; source CB bytes unmodified (no camera setters)"});
            std::fs::write(out.join("GPU.private.json"), serde_json::to_vec_pretty(&report).unwrap()).unwrap();
            println!("{report}");
        }
    }
}

fn pollster_block<F: std::future::Future>(f: F) -> F::Output {
    struct Wake(std::thread::Thread);
    impl std::task::Wake for Wake { fn wake(self: Arc<Self>) { self.0.unpark(); } }
    let waker = std::task::Waker::from(Arc::new(Wake(std::thread::current())));
    let mut cx = std::task::Context::from_waker(&waker);
    let mut f = std::pin::pin!(f);
    loop { if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) { return v; } std::thread::park_timeout(std::time::Duration::from_millis(5)); }
}

/// Returned destination textures beyond DEST_SETS window sets go to
/// the excess list whatever the video-memory fraction (no adapter set = no budget query), and
/// trim_step frees them at most one set's bytes per step. D3D12 WARP (CPU) device only.
#[test]
#[ignore = "D3D12 WARP device (CPU)"]
fn grasspool_dest_cap_on_warp() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::DX12;
    desc.flags = wgpu::InstanceFlags::empty();
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster_block(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::LowPower, force_fallback_adapter: true, compatible_surface: None, apply_limit_buckets: false })).unwrap();
    assert_eq!(adapter.get_info().device_type, wgpu::DeviceType::Cpu, "WARP only");
    let (device, _queue) = pollster_block(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
    let td = |w: u32, f: wgpu::TextureFormat| wgpu::TextureDescriptor { label: Some("grasspool test"), size: wgpu::Extent3d { width: w, height: w, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: f, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, texture_binding_view_dimension: None, view_formats: &[] };
    // One window set: two textures of key A (as t35 / t36), one of key B (as t41).
    let (a, b) = (td(64, wgpu::TextureFormat::Rgba32Float), td(64, wgpu::TextureFormat::R32Float));
    let pool = GrassPool::default();
    pool.note_set([&a, &a, &b]);
    let (ab, bb) = (64 * 64 * 16u64, 64 * 64 * 4u64);
    let set = 2 * ab + bb;
    let sets: Vec<Vec<wgpu::Texture>> = (0..5).map(|_| vec![device.create_texture(&a), device.create_texture(&a), device.create_texture(&b)]).collect();
    for s in sets {
        for t in s {
            pool.give_texture(t);
        }
    }
    let st = pool.status_bytes();
    assert_eq!(st[0], DEST_SETS as u64 * set, "retained = DEST_SETS sets");
    assert_eq!(st[1], (5 - DEST_SETS as u64) * set, "excess = the other sets");
    let mut steps = 0;
    loop {
        let (bufs, texs, stg) = pool.trim_step();
        if bufs.is_empty() && texs.is_empty() && stg.is_empty() {
            break;
        }
        let bytes: u64 = texs.iter().map(|t| if t.format() == wgpu::TextureFormat::R32Float { bb } else { ab }).sum();
        assert!(bytes < set + ab, "one set's bytes per step (plus the last resource)");
        steps += 1;
    }
    assert!(steps >= 3);
    assert_eq!(pool.status_bytes()[1], 0);
    assert_eq!(pool.status_bytes()[0], DEST_SETS as u64 * set, "no budget query: retained sets stay");
    // Takes reuse the retained sets.
    let _t = pool.take_texture(&device, &a);
    assert_eq!(pool.stats().0, 1);
}

/// A container whose t35/t36 carry no texels names the window's
/// resident ring; t10 must still carry its texels (an empty t41 is grass B1 height-resident).
#[test]
fn a5ring_ring_resident_inputs_parse() {
    let mut i = small();
    for k in [1, 2] { i.textures[k].texels = Arc::from(Vec::<u8>::new()); }
    let p = PlacementInputs::parse_d2grass1(&encode(&i)).unwrap();
    assert!(p.texture(35).ring_resident() && p.texture(36).ring_resident());
    assert!(!p.texture(10).ring_resident() && !p.texture(41).ring_resident());
    assert_eq!(uploaded_slots(&p, false).collect::<Vec<_>>(), [10, 41]);
    assert_eq!(uploaded_slots(&small(), false).collect::<Vec<_>>(), INPUT_SLOTS);
    // grass B1: a height-mode pipeline never uploads t41; an empty t41 is height-resident.
    assert_eq!(uploaded_slots(&small(), true).collect::<Vec<_>>(), [10, 35, 36]);
    let mut h = small(); h.textures[3].texels = Arc::from(Vec::<u8>::new());
    assert!(h.texture(41).height_resident() && PlacementPlan::new(&h).is_ok());
    assert_eq!(uploaded_slots(&h, false).collect::<Vec<_>>(), [10, 35, 36]);
    assert!(PlacementInputs::parse_d2grass1(&encode(&h)).is_ok(), "0 B t41 admitted");
    let mut j = small(); j.textures[0].texels = Arc::from(Vec::<u8>::new());
    assert!(PlacementPlan::new(&j).is_err(), "t10 is never ring-resident");
}

#[test]
fn ring_inputs_up_to_the_game_formula_sizes_are_admitted() {
    for (n, ok) in [(2304, true), (3888, true), (5904, true), (8064, true), (MAX_INPUT_EXTENT + 8, false)] {
        let mut i = small();
        for k in [1, 2] { i.textures[k].width = n; i.textures[k].height = n; i.textures[k].texels = Arc::from(Vec::<u8>::new()); }
        assert_eq!(PlacementPlan::new(&i).is_ok(), ok, "ring {n}");
    }
}

/// a5ring (memory A5) A/B: the genuine window's placement with uploaded t35/t36 against
/// the same inputs with t35/t36 ring-resident, bound from two-mip ring textures (mip 0 = the same
/// texels, mip 1 = noise the mip-0 view must hide). Sorted records must be byte-equal.
/// Env as gpu_original_placement_readback (D2R_GRASS_WGSL, D2R_GRASS_WINDOW,
/// D2R_GRASS_BACKEND=dx12-warp for the CPU adapter); D2R_GRASS_OUT gets the report.
#[test]
#[ignore = "device: WARP (CPU) or a GPU under a root grant"]
fn a5ring_ring_binding_ab() {
    let wgsl = std::fs::read_to_string(std::env::var("D2R_GRASS_WGSL").unwrap()).unwrap();
    let inputs = PlacementInputs::parse_d2grass1(&std::fs::read(std::env::var("D2R_GRASS_WINDOW").unwrap()).unwrap()).unwrap();
    let out = PathBuf::from(std::env::var("D2R_GRASS_OUT").unwrap());
    std::fs::create_dir_all(&out).unwrap();
    let shader = PlacementShader::from_compiler_wgsl(&wgsl).unwrap();
    let plan = PlacementPlan::new(&inputs).unwrap();
    let warp = std::env::var("D2R_GRASS_BACKEND").as_deref() == Ok("dx12-warp");
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = if warp { wgpu::Backends::DX12 } else { wgpu::Backends::VULKAN };
    desc.flags = wgpu::InstanceFlags::empty();
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster_block(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: warp, compatible_surface: None, apply_limit_buckets: false })).unwrap();
    let info = adapter.get_info();
    if warp { assert_eq!(info.device_type, wgpu::DeviceType::Cpu, "WARP only"); }
    let (device, queue) = pollster_block(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("a5ring"), required_features: required_features(), required_limits: required_limits(&plan, wgpu::Limits::default()), ..Default::default() })).unwrap();
    let pipe = PlacementPipeline::new(&device, &shader);
    let constants = inputs.constants.clone().map(|c| c.to_vec());
    let a = WindowPlacement::new(&device, &queue, &pipe, &inputs, &constants).unwrap();
    assert!(!a.needs_ring());
    let mut ring_inputs = inputs.clone();
    let mut ring = vec![];
    for t in ring_inputs.textures.iter_mut().filter(|t| matches!(t.slot, 35 | 36)) {
        let format = input_format(t);
        let tex = device.create_texture(&wgpu::TextureDescriptor { label: Some("a5ring ring"), size: wgpu::Extent3d { width: t.width, height: t.height, depth_or_array_layers: 1 }, mip_level_count: 2, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, texture_binding_view_dimension: None, view_formats: &[] });
        let px = input_texel_bytes(t);
        let write = |mip: u32, w: u32, h: u32, b: &[u8]| queue.write_texture(wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: mip, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All }, b, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * px), rows_per_image: Some(h) }, wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 });
        write(0, t.width, t.height, &input_upload_texels(t));
        let (w1, h1) = ((t.width / 2).max(1), (t.height / 2).max(1));
        let noise: Vec<u8> = (0..w1 * h1 * px).map(|i| if px == 4 { (i * 37 % 251) as u8 } else { [0u8, 0, 0x80, 0x3f][(i % 4) as usize] }).collect();
        write(1, w1, h1, &noise);
        ring.push((t.slot, tex));
        t.texels = Arc::from(Vec::<u8>::new());
    }
    let b = WindowPlacement::new(&device, &queue, &pipe, &ring_inputs, &constants).unwrap();
    assert!(b.needs_ring());
    let (t35, t36) = (&ring.iter().find(|r| r.0 == 35).unwrap().1, &ring.iter().find(|r| r.0 == 36).unwrap().1);
    let other = device.create_texture(&wgpu::TextureDescriptor { label: Some("a5ring other"), size: wgpu::Extent3d { width: 4, height: 4, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::TEXTURE_BINDING, texture_binding_view_dimension: None, view_formats: &[] });
    assert!(b.bind_ring(&device, &pipe, &other, t36).is_err(), "wrong extent refused");
    assert!(b.needs_ring(), "a refused bind leaves the inputs unbound");
    b.bind_ring(&device, &pipe, t35, t36).unwrap();
    assert!(!b.needs_ring());
    assert!(b.bind_ring(&device, &pipe, t35, t36).is_err(), "bound once");
    assert!(a.bind_ring(&device, &pipe, t35, t36).is_err(), "uploaded inputs take no ring");
    let read = |w: &WindowPlacement| -> Vec<u8> {
        let rc = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 32, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let rr = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: plan.record_bytes, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let mut e = device.create_command_encoder(&Default::default());
        w.record(&pipe, &mut e);
        e.copy_buffer_to_buffer(&w.counter, 0, &rc, 0, 32);
        e.copy_buffer_to_buffer(&w.records, 0, &rr, 0, plan.record_bytes);
        let sub = queue.submit([e.finish()]).expect("GPU test submission failed");
        let (tx, rx) = std::sync::mpsc::channel();
        for buf in [&rc, &rr] { let tx = tx.clone(); buf.slice(..).map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); }); }
        device.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(std::time::Duration::from_secs(600)) }).unwrap();
        for _ in 0..2 { rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap().unwrap(); }
        let n = bytemuck::pod_read_unaligned::<u32>(&rc.slice(..).get_mapped_range().unwrap()[4..8]) as usize;
        let mut recs: Vec<Vec<u8>> = rr.slice(..).get_mapped_range().unwrap()[..n * 160].chunks_exact(160).map(|c| c.to_vec()).collect();
        recs.sort_unstable();
        recs.concat()
    };
    let (ra, rb) = (read(&a), read(&b));
    let report = serde_json::json!({"visibility":"private","publish":false,"draft":true,"adapter":format!("{} {:?}", info.name, info.backend),"records_a":ra.len() / 160,"records_b":rb.len() / 160,"sha_a":hex32(&sha(&ra)),"sha_b":hex32(&sha(&rb)),"equal":ra == rb});
    std::fs::write(out.join("a5ring-ab.private.json"), serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    println!("{report}");
    assert!(!ra.is_empty(), "the window places grass");
    assert_eq!(ra, rb, "sorted records byte-equal");
}
fn hex32(b: &[u8; 32]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }

/// T41 as R32Float in the container (4 B/texel) parses and
/// uploads the same R32Float bytes as the 16 B form's `.x` (unless D2R_GRASS_T41_RGBA=1).
#[test]
fn a5ring_t41_r32float_container() {
    let x: Vec<u8> = (0..16u32).flat_map(|i| (i as f32 * 0.5).to_le_bytes()).collect();
    let wide: Vec<u8> = x.chunks_exact(4).flat_map(|c| [c[0], c[1], c[2], c[3], 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9]).collect();
    let mut a = small(); a.textures[3].texels = wide.into();
    let mut b = small(); b.textures[3].texels = x.clone().into();
    let pb = PlacementInputs::parse_d2grass1(&encode(&b)).unwrap();
    let t = pb.texture(41);
    assert!(t.height32() && t.stride() == 4 && !a.texture(41).height32());
    assert_eq!(input_upload_texels(t).len(), if t41_r32() { 64 } else { 256 });
    if t41_r32() {
        assert_eq!(&*input_upload_texels(t), &x[..]);
        assert_eq!(&*input_upload_texels(a.texture(41)), &x[..]);
    }
    let mut c = small(); c.textures[1].texels = vec![0u8; 4 * 4 * 4].into(); c.textures[3].texels = vec![0u8; 4 * 4 * 8].into();
    assert!(PlacementInputs::parse_d2grass1(&encode(&c)).is_err(), "8 B t41 refused");
    let mut d = small(); d.textures[0].texels = vec![0u8; 4].into();
    assert!(PlacementInputs::parse_d2grass1(&encode(&d)).is_err(), "4 B t10 refused");
}

/// a5ring origin A/B (memory A5, step 3): the pinned window's placement (A: window-local
/// t35/t36, CB10[3].zw = window origin) against B: the same texels rotated into ring phase
/// ((key mod 18) x 128 texels per axis) and bound as the resident ring, CB10[3].zw = ring origin
/// (key - key mod 18) x 10 (bank_template's form). Writes the records only in A / only in B (160 B each,
/// as 40 [f32, u32] words) for inspection. Env as a5ring_ring_binding_ab plus
/// D2R_GRASS_KEY = "x,z" (window key).
#[test]
#[ignore = "device: WARP (CPU) or a GPU under a root grant"]
fn a5ring_origin_ab() {
    let wgsl = std::fs::read_to_string(std::env::var("D2R_GRASS_WGSL").unwrap()).unwrap();
    let inputs = PlacementInputs::parse_d2grass1(&std::fs::read(std::env::var("D2R_GRASS_WINDOW").unwrap()).unwrap()).unwrap();
    let key: Vec<i64> = std::env::var("D2R_GRASS_KEY").unwrap().split(',').map(|v| v.trim().parse().unwrap()).collect();
    let out = PathBuf::from(std::env::var("D2R_GRASS_OUT").unwrap());
    std::fs::create_dir_all(&out).unwrap();
    let shader = PlacementShader::from_compiler_wgsl(&wgsl).unwrap();
    let plan = PlacementPlan::new(&inputs).unwrap();
    let warp = std::env::var("D2R_GRASS_BACKEND").as_deref() == Ok("dx12-warp");
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = if warp { wgpu::Backends::DX12 } else { wgpu::Backends::VULKAN };
    desc.flags = wgpu::InstanceFlags::empty();
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster_block(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter: warp, compatible_surface: None, apply_limit_buckets: false })).unwrap();
    let info = adapter.get_info();
    if warp { assert_eq!(info.device_type, wgpu::DeviceType::Cpu, "WARP only"); }
    let (device, queue) = pollster_block(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("a5ring origin"), required_features: required_features(), required_limits: required_limits(&plan, wgpu::Limits::default()), ..Default::default() })).unwrap();
    let pipe = PlacementPipeline::new(&device, &shader);
    let ca = inputs.constants.clone().map(|c| c.to_vec());
    let f = |c: &[u8], at: usize| f32::from_le_bytes(c[at..at + 4].try_into().unwrap());
    let (ox, oz) = (f(&ca[0], 3 * 16 + 8), f(&ca[0], 3 * 16 + 12));
    assert_eq!((ox, oz), (key[0] as f32 * 10.0, key[1] as f32 * 10.0), "pinned CB10[3].zw = window origin");
    let ph = [key[0].rem_euclid(18), key[1].rem_euclid(18)];
    let mut cb = ca.clone();
    cb[0][3 * 16 + 8..3 * 16 + 12].copy_from_slice(&(((key[0] - ph[0]) * 10) as f32).to_le_bytes());
    cb[0][3 * 16 + 12..3 * 16 + 16].copy_from_slice(&(((key[1] - ph[1]) * 10) as f32).to_le_bytes());
    let a = WindowPlacement::new(&device, &queue, &pipe, &inputs, &ca).unwrap();
    let mut ring_inputs = inputs.clone();
    let mut ring = vec![];
    for t in ring_inputs.textures.iter_mut().filter(|t| matches!(t.slot, 35 | 36)) {
        let px = t.stride() as usize;
        let (w, h) = (t.width as usize, t.height as usize);
        let (sx, sz) = (ph[0] as usize * w / 18, ph[1] as usize * h / 18);
        let mut rot = vec![0u8; t.texels.len()];
        for row in 0..h {
            for col in 0..w {
                let d = (((row + sz) % h) * w + (col + sx) % w) * px;
                let s = (row * w + col) * px;
                rot[d..d + px].copy_from_slice(&t.texels[s..s + px]);
            }
        }
        let tex = device.create_texture(&wgpu::TextureDescriptor { label: Some("a5ring ring"), size: wgpu::Extent3d { width: t.width, height: t.height, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: input_format(t), usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, texture_binding_view_dimension: None, view_formats: &[] });
        queue.write_texture(wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All }, &rot, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(t.width * px as u32), rows_per_image: Some(t.height) }, wgpu::Extent3d { width: t.width, height: t.height, depth_or_array_layers: 1 });
        ring.push((t.slot, tex));
        t.texels = Arc::from(Vec::<u8>::new());
    }
    let b = WindowPlacement::new(&device, &queue, &pipe, &ring_inputs, &cb).unwrap();
    b.bind_ring(&device, &pipe, &ring.iter().find(|r| r.0 == 35).unwrap().1, &ring.iter().find(|r| r.0 == 36).unwrap().1).unwrap();
    let read = |w: &WindowPlacement| -> Vec<[u8; 160]> {
        let rc = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 32, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let rr = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: plan.record_bytes, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let mut e = device.create_command_encoder(&Default::default());
        w.record(&pipe, &mut e);
        e.copy_buffer_to_buffer(&w.counter, 0, &rc, 0, 32);
        e.copy_buffer_to_buffer(&w.records, 0, &rr, 0, plan.record_bytes);
        let sub = queue.submit([e.finish()]).expect("GPU test submission failed");
        let (tx, rx) = std::sync::mpsc::channel();
        for buf in [&rc, &rr] { let tx = tx.clone(); buf.slice(..).map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); }); }
        device.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(std::time::Duration::from_secs(600)) }).unwrap();
        for _ in 0..2 { rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap().unwrap(); }
        let n = bytemuck::pod_read_unaligned::<u32>(&rc.slice(..).get_mapped_range().unwrap()[4..8]) as usize;
        let mut recs: Vec<[u8; 160]> = rr.slice(..).get_mapped_range().unwrap()[..n * 160].chunks_exact(160).map(|c| c.try_into().unwrap()).collect();
        recs.sort_unstable();
        recs
    };
    let (ra, rb) = (read(&a), read(&b));
    let sa: std::collections::BTreeSet<_> = ra.iter().copied().collect();
    let sb: std::collections::BTreeSet<_> = rb.iter().copied().collect();
    let words = |r: &[u8; 160]| -> Vec<serde_json::Value> { r.chunks_exact(4).map(|c| { let u = u32::from_le_bytes(c.try_into().unwrap()); serde_json::json!([f32::from_bits(u), u]) }).collect() };
    let only_a: Vec<_> = sa.difference(&sb).map(words).collect();
    let only_b: Vec<_> = sb.difference(&sa).map(words).collect();
    let report = serde_json::json!({"visibility":"private","publish":false,"draft":true,"adapter":format!("{} {:?}", info.name, info.backend),"key":key,"window_origin":[ox,oz],"ring_origin":[(key[0]-ph[0])*10,(key[1]-ph[1])*10],"records_a":ra.len(),"records_b":rb.len(),"equal":ra == rb,"only_a":only_a.len(),"only_b":only_b.len()});
    std::fs::write(out.join("a5ring-origin.private.json"), serde_json::to_vec_pretty(&serde_json::json!({"summary":report,"only_a":only_a,"only_b":only_b})).unwrap()).unwrap();
    println!("{report}");
}

/// The explicit staging budget overrides the implicit cap; the viewer default is
/// 0 (staging freed after upload); clearing the budget restores the implicit 384 MiB.
#[test]
fn grassc_staging_budget() {
    let p = GrassPool::default();
    assert_eq!(p.staging_cap_bytes(), 384 << 20);
    p.set_staging_budget(VIEWER_STAGING_BUDGET);
    assert_eq!(p.staging_cap_bytes(), 0);
    assert_eq!(p.staging_sizes_status(8), "cap 0.0 MiB sizes 0");
    p.set_staging_budget(100 << 20);
    assert_eq!(p.staging_cap_bytes(), 100 << 20);
    assert_eq!(p.staging_sizes_status(8), "cap 100.0 MiB sizes 0");
    p.clear_staging_budget();
    assert_eq!(p.staging_cap_bytes(), 384 << 20);
    assert!(p.staging_sizes().is_empty());
}

#[test]
fn canonical_bitonic_schedule_sorts_arbitrary_permutations() {
    assert_eq!(canonical_sort_len(0), 512);
    assert_eq!(canonical_sort_len(128), 512);
    assert_eq!(canonical_sort_len(512), 512);
    assert_eq!(canonical_sort_len(513), 1024);
    assert_eq!(canonical_sort_len(1_327_104), 2_097_152);
    assert_eq!(bitonic_schedule(512), vec![(0, 0)]);
    assert_eq!(bitonic_schedule(1024), vec![(0, 0), (1024, 512), (1024, 0)]);
    assert_eq!(
        bitonic_schedule(2048),
        vec![(0, 0), (1024, 512), (1024, 0), (2048, 1024), (2048, 512), (2048, 0)]
    );

    // Simulate the exact WGSL bitonic sort schedule over arbitrary permutations with duplicates and sentinels.
    let run_sort = |input: &[u32], pow2_n: usize| -> Vec<u32> {
        let mut keys: Vec<u32> = input.to_vec();
        keys.resize(pow2_n, u32::MAX);
        // local_sort_512 per 512-element block
        for base in (0..pow2_n).step_by(512) {
            let mut k = 2usize;
            while k <= 512 {
                let mut j = k >> 1;
                while j > 0 {
                    let low_mask = j - 1;
                    for t in 0..256 {
                        let lo = ((t & !low_mask) << 1) | (t & low_mask);
                        let hi = lo | j;
                        let asc = ((base + lo) & k) == 0;
                        let (a, b) = (keys[base + lo], keys[base + hi]);
                        if if asc { b < a } else { a < b } {
                            keys[base + lo] = b;
                            keys[base + hi] = a;
                        }
                    }
                    j >>= 1;
                }
                k <<= 1;
            }
        }
        // global_step and local_merge_512 for k >= 1024
        for &(k, j) in bitonic_schedule(pow2_n as u32).iter().skip(1) {
            let (k, j) = (k as usize, j as usize);
            if j > 0 {
                let low_mask = j - 1;
                for t in 0..(pow2_n / 2) {
                    let lo = ((t & !low_mask) << 1) | (t & low_mask);
                    let hi = lo | j;
                    let asc = (lo & k) == 0;
                    let (a, b) = (keys[lo], keys[hi]);
                    if if asc { b < a } else { a < b } {
                        keys[lo] = b;
                        keys[hi] = a;
                    }
                }
            } else {
                for base in (0..pow2_n).step_by(512) {
                    let asc = (base & k) == 0;
                    let mut lj = 256usize;
                    while lj > 0 {
                        let low_mask = lj - 1;
                        for t in 0..256 {
                            let lo = ((t & !low_mask) << 1) | (t & low_mask);
                            let hi = lo | lj;
                            let (a, b) = (keys[base + lo], keys[base + hi]);
                            if if asc { b < a } else { a < b } {
                                keys[base + lo] = b;
                                keys[base + hi] = a;
                            }
                        }
                        lj >>= 1;
                    }
                }
            }
        }
        keys
    };

    for (count, pow2_n) in [(700usize, 1024usize), (1500usize, 2048usize)] {
        let mut expected: Vec<u32> = (0..count as u32).map(|i| (i.wrapping_mul(2654435761) >> 16) % 500).collect();
        let mut perm_a = expected.clone();
        let mut perm_b = expected.clone();
        perm_b.reverse();
        perm_a.rotate_left(137);
        expected.sort_unstable();
        let out_a = run_sort(&perm_a, pow2_n);
        let out_b = run_sort(&perm_b, pow2_n);
        assert_eq!(&out_a[..count], expected.as_slice());
        assert_eq!(out_a, out_b);
        assert!(out_a[count..].iter().all(|&v| v == u32::MAX));
    }
}
