use super::*;
use d2r_map::generation::object_pose::PreparedSkinVertex;
use d2r_map::generation::skin_source::SkinSource;

type Matrix = [f32; 16];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 23) as f32 - 1.
    }
}

fn mesh(r: &mut Rng, vertices: usize, joints: usize, size: f32) -> SkinSource {
    let (mut verts, mut weights) = (vec![], vec![]);
    for i in 0..vertices {
        let mut three = || -> [f32; 3] { std::array::from_fn(|_| (r.next() as i8 as f32 / 127.).max(-1.)) };
        let (normal, tangent) = (three(), three());
        let normal = if i % 97 == 0 { [0.; 3] } else { normal };
        verts.push(PreparedSkinVertex {
            pos: std::array::from_fn(|_| r.unit() * size),
            normal,
            tangent,
            nw: r.next() as u8,
            tw: r.next() as u8,
            uv: (r.next() as u32).to_le_bytes(),
        });
        let used = 1 + i % 4;
        let mut w = [0f32; 4];
        (0..used).for_each(|c| w[c] = 0.05 + r.unit().abs());
        let sum: f32 = w.iter().sum();
        let w = if used == 1 { [1., 0., 0., 0.] } else { w.map(|x| (x / sum * 255.).round() / 255.) };
        weights.push((std::array::from_fn(|c| if c < used { r.next() as u32 % joints as u32 } else { 70_000 }), w));
    }
    SkinSource::new(verts, weights, joints)
}

fn matrix(r: &mut Rng, reach: f32) -> Matrix {
    let ((s, c), (t, d)) = ((r.unit() * 3.).sin_cos(), (r.unit() * 3.).sin_cos());
    let k = 1. + 0.3 * r.unit();
    let rows = [[c, s * d, s * t], [-s, c * d, c * t], [0., -t, d]];
    let mut m = [0f32; 16];
    (0..3).for_each(|i| (0..3).for_each(|j| m[i * 4 + j] = rows[i][j] * k));
    (0..3).for_each(|i| m[12 + i] = r.unit() * reach);
    m[15] = 1.;
    m
}

#[derive(Debug, Default)]
struct Apart {
    position: f32,
    steps: i32,
    bytes: i32,
    turned: usize,
}

fn compare(source: &SkinSource, skins: &[Matrix], card: &[u8], apart: &mut Apart) {
    let mesh = d2r_map::generation::object_pose::SkinMesh {
        name: "",
        verts: &source.verts,
        weights: &source.weights,
        skins: skins.to_vec(),
        source: None,
    };
    let cpu = d2r_map::generation::object_pose::skin_meshes(&[mesh], 1., &mut Default::default(), &|_, work| work())
        .unwrap()
        .remove(0);
    assert_eq!(cpu.len(), card.len());
    let (w, k) = source.scale(skins).unwrap();
    let place = d2r_map::caster_bounds::raw20_position;
    let own = |v: &[u8]| place(v).map(|x| (x / k * 32767.).round() as i32);
    let largest = cpu.chunks_exact(20).flat_map(place).fold(0f32, |a, x| a.max(x.abs()));
    for (i, (a, b)) in cpu.chunks_exact(20).zip(card.chunks_exact(20)).enumerate() {
        assert_eq!(i16::from_le_bytes([b[6], b[7]]), w, "vertex {i}: scale exponent");
        assert_eq!((a[11], a[15], &a[16..]), (b[11], b[15], &b[16..]), "vertex {i}: copied fields");
        for ((x, y), (p, q)) in place(a).into_iter().zip(place(b)).zip(own(a).into_iter().zip(own(b))) {
            apart.position = apart.position.max((x - y).abs() / largest);
            apart.steps = apart.steps.max((p - q).abs());
        }
        let worst = (8..11).chain(12..15).map(|c| (i32::from(a[c] as i8) - i32::from(b[c] as i8)).abs()).max().unwrap();
        apart.bytes = apart.bytes.max(worst);
        apart.turned += usize::from(worst > 0);
    }
}

fn read(device: &wgpu::Device, queue: &wgpu::Queue, list: Vec<wgpu::CommandEncoder>, from: &wgpu::Buffer) -> Vec<u8> {
    let back = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: from.size(),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut e = device.create_command_encoder(&Default::default());
    e.copy_buffer_to_buffer(from, 0, &back, 0, from.size());
    queue.submit(list.into_iter().chain([e]).map(|e| e.finish()));
    back.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    back.slice(..).get_mapped_range().unwrap().to_vec()
}

fn on_device(device: wgpu::Device, queue: wgpu::Queue) {
    release();
    assert!(poser(&device).is_none(), "compiled asynchronously");
    let p = (0..600)
        .find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            poser(&device)
        })
        .expect("compute poser");
    let mut r = Rng(0x9e37_79b9_7f4a_7c15);
    let (mut apart, mut vertices) = (Apart::default(), 0);
    for round in 0..40 {
        let (joints, size) = (1 + round % 60, [0.02, 1.5, 90.][round % 3]);
        let source = mesh(&mut r, [1, 63, 64, 65, 5000][round % 5], joints, size);
        let n = source.verts.len();
        assert!(p.fits(n, source.card_len()));
        let rows = p.rows(n as u64 * ROW);
        let target = p.target(&p.source(&source.card_words()).expect("device"), &rows, source.pose_len());
        for _ in 0..2 {
            let skins: Vec<Matrix> = (0..joints).map(|_| matrix(&mut r, size)).collect();
            let mut words = vec![];
            source.pose_words(&skins, &mut words).unwrap();
            assert!(!p.pose(&target, n, &words), "no frame is open");
            frame_upload::begin_frame(&device, 1 << 16);
            assert!(p.pose(&target, n, &words));
            assert!(!std::thread::scope(|s| s.spawn(|| p.pose(&target, n, &words)).join().unwrap()), "wrong thread");
            let list: Vec<_> = frame_upload::take_encoder().into_iter().collect();
            frame_upload::pause();
            compare(&source, &skins, &read(&device, &queue, list, &rows), &mut apart);
            vertices += n;
        }
    }
    assert!(apart.position < 1e-4 && apart.steps <= 1 && apart.bytes <= 1, "{apart:?}");
    assert!(apart.turned * 1000 < vertices, "{apart:?} of {vertices}");
    frame_upload::uninstall();
    release();
    device.destroy();
    let _ = poser(&device);
    release();
}

#[test]
#[ignore = "needs a Vulkan graphics card"]
fn vulkan_gpu_pose_matches_cpu() {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let adapter = crate::block_on(wgpu::Instance::new(desc).request_adapter(&wgpu::RequestAdapterOptions::default()))
        .expect("a Vulkan adapter");
    let (device, queue) = crate::block_on(adapter.request_device(&Default::default())).expect("a device");
    on_device(device, queue);
}

#[test]
fn compute_shader_translates_to_hlsl_and_spirv() {
    let ir = naga::front::wgsl::parse_str(include_str!("gpu_pose.wgsl")).unwrap();
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
        .validate(&ir)
        .unwrap();
    let mut out = String::new();
    naga::back::hlsl::Writer::new(&mut out, &naga::back::hlsl::Options::default(), &naga::back::hlsl::PipelineOptions::default())
        .write(&ir, &info, None)
        .unwrap();
    assert!(out.contains("RWByteAddressBuffer"));
    assert!(!naga::back::spv::write_vec(&ir, &info, &Default::default(), None).unwrap().is_empty());
    let text = include_str!("gpu_pose.wgsl");
    assert!(text.contains(&format!("@workgroup_size({GROUP})")));
}
