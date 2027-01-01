//! Isolate two additive renderers of one installed death clip. The sampled
//! depth varies while hardware depth, draw data and blend targets stay fixed.
use super::*;
use crate::prepared::packaging::{
    PackOptions,
    direct::{DirectSession, bind_direct_effect},
};
use d2r_particles::pvm::{InstanceConfig, SeedPolicy, SlotRule};

const SOURCE: &str = "data/hd/vfx/particles/character/enemy/corruptrogue1/vfx_corrupt_rogue_death.particles";
const W: u32 = 512;
const H: u32 = 288;
const SIZE: wgpu::Extent3d = wgpu::Extent3d {
    width: W,
    height: H,
    depth_or_array_layers: 1,
};

fn clear_depth(encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, value: f32) {
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(value),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    });
}

#[test]
#[ignore = "DX12 hardware, installed particle and shader assets, translator and GPU lock"]
fn installed_corrupt_rogue_soft_depth_dx12() {
    let game = d2r_assets::gamefiles::require();
    let plan = castapi::monfx::clip_plans(&|p| game.read(p).map_err(|e| e.to_string()), false)
        .into_iter()
        .filter_map(|(_, p)| p.ok())
        .find(|p| p.program == SOURCE)
        .expect("installed death clip");
    let spec = cast::missile_pack_spec(&plan);
    let opt = cast::missile_pack_options(
        &spec,
        &plan,
        PackOptions {
            soft_all_records: true,
            painted_meshes: true,
            axial_quads: true,
            default_mesh_adapter: true,
            soft_billboards: castapi::druid::soft_billboard_on(),
            ..Default::default()
        },
    );
    assert!(
        spec.soft_ps && opt.soft_billboards,
        "requires the default soft billboard path"
    );
    let effect = bind_direct_effect(&DirectSession::new(game.mirror()).unwrap(), &spec, &opt).unwrap();
    let native = native_particles::NativeEffect::load(Path::new("."), effect.clone()).unwrap();
    let templates = &effect.direct_pvm.as_ref().unwrap().templates;
    let cam = crate::map_terrain::OriginalCamera::gameplay([0., 2.5, 0.])
        .unwrap()
        .with_zoom(2.)
        .unwrap();
    let far = crate::map_terrain::depth_convention(&cam.projection).unwrap().clear();
    eprintln!(
        "clip={} stubs={:?} host={:?}",
        plan.program, native.program.reference_stubs, native.program.probe_host_functions
    );
    let mut inst = cast::new_instance(
        native.program.clone(),
        InstanceConfig {
            seed: SeedPolicy::Native { root_word: 1 },
            slot_rule: SlotRule::Native,
            native_axes: true,
            camera_position: cam.eye,
            ..Default::default()
        },
    )
    .unwrap();
    // Simulate the complete program. Filter only after its renderer conversion.
    for _ in 0..25 {
        inst.set_owner_pose([0., 3., 0.], [0., 0., 0., 1.]);
        inst.tick_frame(1. / 60.).unwrap();
    }
    let frames = native.frames_indexed(&inst).unwrap();
    let key = SOURCE.to_owned();
    let catalogue = Arc::new(Catalogue {
        effects: BTreeMap::from([(key.clone(), effect.clone())]),
    });
    let mut streamer = ParticleStreamer::new(catalogue.clone(), BTreeMap::new()).unwrap();
    streamer.instances.insert(
        1,
        ParticleInstance {
            serial: 1,
            window: (0, 0),
            key: key.clone(),
            world: ident(),
            spawned: 0.,
            entity_id: 1,
            source: key,
            owner: None,
            world_bounds: [-50., -50., -50., 50., 50., 50.],
        },
    );
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::DX12;
    desc.backend_options.dx12 = crate::precise_stage::dx12::compiler_options();
    let instance = wgpu::Instance::new(desc);
    let adapter = crate::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .unwrap();
    let info = adapter.get_info();
    assert!(matches!(
        info.device_type,
        wgpu::DeviceType::DiscreteGpu | wgpu::DeviceType::IntegratedGpu
    ));
    let (device, queue) = crate::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::FLOAT32_FILTERABLE | wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::RG11B10UFLOAT_RENDERABLE,
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .unwrap();
    // Require the native scene colour format, four bytes per pixel.
    assert_eq!(crate::formats::hdr_format(), wgpu::TextureFormat::Rg11b10Ufloat);
    let texture = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: SIZE,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
            texture_binding_view_dimension: None,
            view_formats: &[],
        })
    };
    let hdr = texture(
        crate::formats::hdr_format(),
        wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let hdr_view = hdr.create_view(&Default::default());
    let depth = || {
        texture(
            crate::scene_marks::scene_depth_format(&device),
            wgpu::TextureUsages::TEXTURE_BINDING,
        )
        .create_view(&Default::default())
    };
    let sampled = depth();
    let hardware = depth();
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(W * H * 4),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut gpu = MapParticlesGpu::prepare_preview(
        &device,
        &queue,
        Path::new("."),
        &catalogue,
        &sampled,
        &cam.projection,
        [W, H],
    )
    .unwrap();
    // Plain unlit quads select the billboard sidecar in preference to the
    // mesh pair recorded in effect metadata. The zero-distance renderer
    // uses billboard VS290/PS3750 and its positive control VS295/PS3789.
    for (layer, distance, vs, ps) in [
        (
            15,
            None,
            "b5a2598f3aa929e7f081eb6cd56a537ffa209587144a8793cff5b288e57a298f",
            "3da4742c231349041ab4b43b1845a4be870cfc024a993288d2a569ed4a052ac1",
        ),
        (
            18,
            Some(2.0f32),
            "90dd62e3ebd897899927be414a32172b0eb952b6570fc86a831b7d30df8c6f84",
            "59f13c2b73dfcfb5bb4b0436724f85816feffb9d90cce3f579f38a4604ab65ef",
        ),
    ] {
        let authored = native_particles::renderer_properties(&native.program, layer, 0).unwrap();
        assert_ne!(authored["SoftParticles"] & 0xff, 0);
        assert_eq!(
            f32::from_bits(authored["SoftParticles.SoftnessDistance"]),
            distance.unwrap_or(0.0),
        );
        let matching: Vec<_> = templates
            .iter()
            .enumerate()
            .filter(|(_, t)| t.convert.layer == layer && t.convert.renderer == 0)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(matching.len(), 1, "L{layer}/R0");
        let index = matching[0];
        let rec = &effect.records[index];
        assert!(rec.additive && rec.container.ends_with("billboard-source.d12"));
        let side = &rec.files["billboard-source.d12"];
        assert_eq!(&side[..8], b"D2NVB101");
        assert!(rec.container_bytes.as_deref() == Some(side.as_ref()));
        let mut at = 12;
        for (stage, expected) in [(&rec.vs, vs), (&rec.ps, ps)] {
            let len = u32::from_le_bytes(side[at..at + 4].try_into().unwrap()) as usize;
            at += 4;
            assert_eq!((stage.0, stage.1), (at, len));
            assert_eq!(stage.2, expected);
            assert_eq!(d2r_assets::prepared::sha256_hex(&side[at..at + len]), expected);
            at += len;
        }
        assert_eq!(at, side.len());
        eprintln!("L{layer}/R0 effective billboard VS={vs} PS={ps} distance={distance:?}");
        assert_eq!(rec.files.contains_key("source-soft11.d12"), distance.is_some());
        assert_eq!(rec.soft_distance(), distance);
        let draws: Vec<_> = frames
            .iter()
            .filter(|(i, _)| *i == index)
            .map(|(i, data)| ParticleDraw {
                instance: 1,
                record: *i,
                frame: 0,
                data: Some(data.clone()),
            })
            .collect();
        assert!(!draws.is_empty(), "no live draws L{layer}");
        let stats = gpu
            .update(&device, &queue, &streamer, &draws, &cam.view, &cam.projection)
            .unwrap();
        assert_eq!(stats.withheld_draws + stats.refused_draws + stats.zero_area_draws, 0);
        assert!(stats.additive_draws > 0);
        assert_eq!(gpu.has_active_soft_particles(), distance.is_some());
        for item in &gpu.frame_items {
            assert_ne!(item.ring, usize::MAX);
            let pair = gpu.pairs[gpu.records.get_by_id(item.record_id).pair].as_ref().unwrap();
            let ps = &pair.bindings[1];
            assert_eq!(
                ps.iter()
                    .any(|b| b.class == RegisterClass::ShaderResource && b.register == 38),
                distance.is_some()
            );
            assert_eq!(
                ps.iter().any(|b| b.class == RegisterClass::Sampler && b.register == 3),
                distance.is_some()
            );
            let offset = at(&gpu.cpu.places[item.ring], 1280) as usize + 84;
            let inv = f32::from_le_bytes(gpu.cpu.bank_bytes()[offset..offset + 4].try_into().unwrap());
            assert_eq!(inv, distance.map(f32::recip).unwrap_or(0.));
        }
        let render = |input| {
            let mut enc = device.create_command_encoder(&Default::default());
            clear_depth(&mut enc, &sampled, input);
            clear_depth(&mut enc, &hardware, far);
            {
                let _clear = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &hdr_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
            }
            gpu.encode(
                &mut enc,
                &hdr,
                &hdr_view,
                &hardware,
                None,
                &mut ParticleGpuStats::default(),
            )
            .unwrap();
            enc.copy_texture_to_buffer(
                hdr.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &output,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(W * 4),
                        rows_per_image: Some(H),
                    },
                },
                SIZE,
            );
            let sub = queue.submit([enc.finish()]).expect("GPU test submission failed");
            let slice = output.slice(..);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(sub),
                    timeout: Some(std::time::Duration::from_secs(60)),
                })
                .unwrap();
            rx.recv().unwrap().unwrap();
            let bytes = slice.get_mapped_range().unwrap();
            let pixels = bytes
                .chunks_exact(4)
                .map(|v| {
                    let p = u32::from_le_bytes(v.try_into().unwrap());
                    assert!(
                        [6, 17, 27].iter().all(|&s| (p >> s) & 31 != 31),
                        "nonfinite HDR L{layer}"
                    );
                    p
                })
                .collect::<Vec<_>>();
            drop(bytes);
            output.unmap();
            pixels
        };
        let open = render(far);
        let near = render(1. - far);
        let again = render(far);
        assert!(open == again, "uncontrolled frame change L{layer}");
        let lit = open.iter().filter(|&&p| p != 0).count();
        let delta = open.iter().zip(&near).filter(|(a, b)| a != b).count();
        eprintln!(
            "{} L{layer}/R0 distance={distance:?} live={} draws={} lit={lit} changed={delta}",
            info.name,
            draws.len(),
            stats.additive_draws
        );
        assert!(lit > 0, "empty render L{layer}");
        assert_eq!(delta > 0, distance.is_some(), "depth response L{layer}");
        drop(gpu.take_released());
    }
}
