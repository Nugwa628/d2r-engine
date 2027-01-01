use super::*;
use crate::object_pick::{drawn_objects_where, exact_object, object_hit};
use d2r_map::generation::object_pose::PreparedSkinVertex;

fn next(s: &mut u64) -> f32 {
    *s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (*s >> 40) as f32 / (1u64 << 23) as f32 - 1.
}

fn source(s: &mut u64, vertices: usize) -> Arc<SkinSource> {
    let verts = (0..vertices)
        .map(|_| PreparedSkinVertex {
            pos: std::array::from_fn(|_| next(s)),
            normal: [0., 1., 0.],
            tangent: [1., 0., 0.],
            nw: 1,
            tw: 2,
            uv: [1, 2, 3, 4],
        })
        .collect();
    let weights = (0..vertices)
        .map(|_| {
            let w = (next(s) + 1.) / 2.;
            ([0, 1, 0, 0], [w, 1. - w, 0., 0.])
        })
        .collect();
    Arc::new(SkinSource::new(verts, weights, 2))
}

fn moved(x: f32, y: f32) -> [f32; 16] {
    [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., x, y, 0., 1.]
}

fn skinned(source: &Arc<SkinSource>, skins: [[f32; 16]; 2]) -> SkinMesh<'_> {
    SkinMesh {
        name: "body",
        verts: &source.verts,
        weights: &source.weights,
        skins: skins.to_vec(),
        source: Some(source),
    }
}

fn set(body: usize, still: bool) -> ModelInstances {
    let mesh = |name: &str, n: usize, drawn: bool| ActorMesh {
        name: name.into(),
        raw20: [0u8; 20].repeat(n),
        indices: (0..n as u32 / 3 * 3).collect::<Vec<_>>().into(),
        groups: if drawn {
            vec![ActorGroup {
                first_index: 0,
                index_count: n as u32 / 3 * 3,
                material_name: String::new(),
                maps: Default::default(),
                block: [0; 4],
                threshold: None,
            }]
        } else {
            vec![]
        }
        .into(),
    };
    let mut meshes = vec![mesh("body", body, true), mesh("absent", 3, false)];
    if still {
        meshes.push(mesh("post", 3, true));
    }
    let model = InstancedModel {
        path: "corpse".into(),
        mesh_layers: vec![1; meshes.len()],
        pose: ActorPose {
            meshes,
            textures: Arc::new(ActorTexturePayload::resident(vec![])),
            root_rotation: [0., 0., 0., 1.],
            receipt: json!({}).into(),
        },
        views: None,
        gpu: None,
        donor: None,
        tail_id: None,
        staged: vec![],
        staged_cb4: vec![],
        shared: None,
        raw20_gen: 0,
        gpu_pose: None,
        gpu_rows: false,
        gpu_refused: false,
        glass: Default::default(),
    };
    ModelInstances {
        device: None,
        models: vec![model],
        gpu_sources: Default::default(),
        tails: Default::default(),
        instance_id: next_model_instance_id(),
        bind_epoch: 0,
        worn_masks_ready: false,
        skipped_ring_full: 0,
        skipped_no_donor: 0,
        terrain_donor_binds: 0,
        drawn_last_frame: 0,
        entry_states: vec![ENTRY_STAGED],
    }
}

fn by_gpu(models: &mut ModelInstances, source: &Arc<SkinSource>, skins: [[f32; 16]; 2]) {
    let m = &mut models.models[0];
    m.gpu_pose = Some(GpuPose {
        meshes: vec![GpuMesh { mesh: 0, source: source.clone(), skins: skins.to_vec(), target: None }],
        sent: None,
        others: 1 << 63,
    });
    m.raw20_gen += 1;
}

#[test]
fn boxes_and_hits_of_gpu_posed_variant() {
    let mut s = 0x5eed;
    let body = source(&mut s, 900);
    let id = moved(0., 0.);
    let vp: [f32; 16] = [0.2, 0., 0., 0., 0., 0.2, 0., 0., 0., 0., 0.01, 0., 0., 0., 0.5, 1.];
    let size = [1000., 1000.];
    let (worlds, owners) = ([(0, id)], [7u32]);
    for still in [false, true] {
        let (mut card, mut here) = (set(900, still), set(900, still));
        for step in 0..20 {
            let skins = [moved(next(&mut s) * 2., next(&mut s) * 2.), moved(next(&mut s) * 2., next(&mut s) * 2.)];
            by_gpu(&mut card, &body, skins);
            let rows = pose_rows(&[skinned(&body, skins)], &mut Default::default()).unwrap().remove(0);
            here.models[0].pose.meshes[0].raw20.copy_from_slice(&rows);
            here.models[0].raw20_gen += 1;
            let of = |m: &ModelInstances| drawn_objects_where(m, &worlds, &owners, &vp, size, |_| true)[0].screen;
            let (large, own) = (of(&card), of(&here));
            for a in 0..2 {
                assert!(large[a] <= own[a] && large[a] + large[a + 2] >= own[a] + own[a + 2] - 1e-3, "step {step}: {large:?} around {own:?}");
            }
            assert_eq!(exact_object(&card, &worlds, &owners, 7, &vp, size), Some(Some(own)), "step {step}");
            assert_eq!(exact_object(&here, &worlds, &owners, 7, &vp, size), None, "CPU pose is already exact");
            for _ in 0..20 {
                let pixel = [next(&mut s), next(&mut s)].map(|v| (500. + 250. * v) as i32);
                assert_eq!(object_hit(&card, &worlds, &owners, 7, &vp, size, pixel), object_hit(&here, &worlds, &owners, 7, &vp, size, pixel));
            }
            assert_eq!(card.posed_meshes(0).unwrap()[0].raw20, rows);
        }
        assert!(card.gpu_box(0, &id).is_some() && card.posed_by_gpu(0));
        card.models[0].leave_gpu_pose();
        assert!(card.gpu_box(0, &id).is_none() && card.posed_meshes(0).is_none() && !card.posed_by_gpu(0));
    }
}

#[test]
fn poses_of_a_model_share_indices_groups_and_receipt() {
    let mut models = set(3, false);
    models.append_named_pose(&[("body".into(), vec![7; 60])]).unwrap();
    models.add_variant(1).unwrap();
    let rows = |k: usize| models.models[k].pose.meshes[0].raw20[0];
    assert_eq!([rows(0), rows(1), rows(2)], [0, 7, 7]);
    let first = &models.models[0].pose;
    for other in models.models[1..].iter().map(|m| &m.pose) {
        assert!(Arc::ptr_eq(&first.receipt, &other.receipt));
        assert!(first.meshes.iter().zip(&other.meshes).all(|(a, b)| Arc::ptr_eq(&a.indices, &b.indices) && Arc::ptr_eq(&a.groups, &b.groups)));
    }
    Arc::make_mut(&mut models.models[1].pose.meshes[0].groups)[0].block = [9; 4];
    assert_eq!([0, 1, 2].map(|k| models.models[k].pose.meshes[0].groups[0].block[0]), [0, 9, 0]);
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

#[test]
#[ignore = "needs a Vulkan graphics card"]
fn vulkan_variant_keeps_pose_across_releases() {
    use crate::frame_upload as belt;
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let adapter = crate::block_on(wgpu::Instance::new(desc).request_adapter(&wgpu::RequestAdapterOptions::default()))
        .expect("a Vulkan adapter");
    let (device, queue) = crate::block_on(adapter.request_device(&Default::default())).expect("a device");
    let mut s = 0x5eed;
    let n = MIN_VERTICES;
    let body = source(&mut s, n);
    let mut models = set(n, true);
    let pose = |x: f32| [moved(x, 0.), moved(0., x)];
    assert!(!models.pose_on_gpu(0, &[skinned(&body, pose(1.))]), "no device yet");
    models.device = Some(device.clone());
    while !models.pose_on_gpu(0, &[skinned(&body, pose(1.))]) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let small = source(&mut s, 60);
    assert!(!models.pose_on_gpu(0, &[skinned(&small, pose(1.))]), "below vertex threshold");

    let frame = |models: &mut ModelInstances, want: [[f32; 16]; 2]| {
        belt::begin_frame(&device, 1 << 16);
        settle(&mut models.models[0], &mut models.gpu_sources, &device, &queue);
        let list: Vec<_> = belt::take_encoder().into_iter().collect();
        belt::pause();
        let sent = !list.is_empty();
        let m = &models.models[0];
        let bytes = read(&device, &queue, list, &m.shared.as_ref().unwrap()[0].0);
        let rows = pose_rows(&[skinned(&body, want)], &mut Default::default()).unwrap().remove(0);
        let place = d2r_map::caster_bounds::raw20_position;
        let far = rows
            .chunks_exact(20)
            .zip(bytes.chunks_exact(20))
            .flat_map(|(a, b)| {
                let (a, b) = (place(a), place(b));
                (0..3).map(move |c| (a[c] - b[c]).abs())
            })
            .fold(0f32, f32::max);
        assert!(far < 1e-3, "{far}");
        sent
    };
    assert!(frame(&mut models, pose(1.)));
    assert!(!frame(&mut models, pose(1.)), "unchanged pose skips upload");
    let first = models.models[0].shared.as_ref().unwrap()[0].0.clone();
    assert!(models.pose_on_gpu(0, &[skinned(&body, pose(2.))]));
    assert!(frame(&mut models, pose(2.)));
    assert!(first == models.models[0].shared.as_ref().unwrap()[0].0, "reuses vertex buffer");
    models.models[0].release_gpu_pose();
    assert!(models.models[0].shared.is_none());
    assert!(frame(&mut models, pose(2.)), "recreates after release");
    belt::bump_era();
    assert!(frame(&mut models, pose(2.)), "re-sends after era bump");
    assert!(models.pose_on_gpu(0, &[skinned(&body, pose(3.))]));
    settle(&mut models.models[0], &mut models.gpu_sources, &device, &queue);
    let m = &models.models[0];
    assert!(m.gpu_pose.is_none() && m.shared.is_none());
    assert_eq!(m.pose.meshes[0].raw20, pose_rows(&[skinned(&body, pose(3.))], &mut Default::default()).unwrap()[0]);
    belt::uninstall();
    crate::gpu_pose::release();
}
