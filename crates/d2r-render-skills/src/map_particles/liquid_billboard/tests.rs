use super::*;
use crate::map_particles::{floats, ident, translate};

mod vine_identity;
mod vine_pod;

#[test]
fn screen_distortion_uses_rotation_and_mask_stream_without_color_map() {
    let mut rows = [particle(0), particle(1)];
    for (i, p) in rows.iter_mut().enumerate() {
        p.position = [1., 2., 3.];
        p.size = 2.;
        p.axis0 = [if i == 0 { 0. } else { std::f32::consts::FRAC_PI_2 }, 0., 0.];
        p.mask_distort = [2., 3., 4., i as f32, 0.5 + i as f32];
    }
    let material = LiquidMaterial([0; MATERIAL_BYTES / 4], 0, true);
    let packet = LiquidPacket::build(&rows, &ident(), &ident(), &ident(), &material).unwrap().unwrap();
    assert_eq!(packet.vertices.len(), 8);
    assert_eq!(packet.vertices[0].position, [-1., 0., 3.]);
    assert_eq!(packet.vertices[0].normal, [0., 0., 1.]);
    assert_eq!(packet.vertices[0].tangent, [1., 0., 0., 1.]);
    assert!((packet.vertices[4].position[0] - 3.).abs() < 1e-5);
    assert!(packet.vertices[4].position[1].abs() < 1e-5);
    assert!((packet.vertices[4].tangent[1] - 1.).abs() < 1e-5);
    assert_eq!(&packet.material[30..33], &[0, 2, 2]);
    assert_eq!(packet.material[51], 0);
    assert_eq!(&packet.material[58..60], &[0, 0]);
    for (i, row) in rows.iter().enumerate() {
        let uv = (packet.material[41] as usize + i) * 16;
        let intensity = packet.material[57] as usize + i * 4;
        assert_eq!(floats::<4>(&packet.stream[..], uv).unwrap(), row.mask_distort[..4]);
        assert_eq!(floats::<1>(&packet.stream[..], intensity).unwrap(), [row.mask_distort[4]]);
    }
    assert!(packet.stream[STREAM_BYTES_UV..].iter().all(|&b| b == 0));
}

#[test]
#[ignore = "reads the installed Sand Maggot spit and translates the scene liquid shader pair"]
fn installed_sand_maggot_spit_screen_distortion() {
    use crate::map_particles::liquid::Renderer;
    use d2r_particles::pvm::{EffectProgram, capture};
    use d2r_shader_iridia::resource_contract::{RegisterClass as R, ResourceContractKind as K};
    let path = source::MAGGOT_SPIT_PROGRAM;
    let game = d2r_assets::gamefiles::require();
    let mut assets = d2r_assets::source::ExtractedFolder::new(game.mirror()).unwrap();
    let program = EffectProgram::bind(&game.read(path).unwrap()).unwrap();
    let plans = capture::plan(&program).unwrap();
    let inputs = &plans[9].inputs;
    assert!(!inputs.iter().any(|p| p.renderer == 0 && p.semantic == 4));
    let rotation = inputs.iter().find(|p| p.renderer == 0 && p.semantic == 6).unwrap();
    assert_eq!(rotation.native_type, 31);
    assert!(LiquidSources::load_renderer(&mut assets, path, 9, 0, LightAbi::OneCell).is_err());
    let s = LiquidSources::load_renderer(&mut assets, path, 9, 0, LightAbi::Scene).unwrap();
    assert_eq!(s.at, (9, 0));
    assert_eq!(s.mode, 0);
    assert!(!s.size2d && s.uv && s.ribbon.is_none());
    assert_eq!(s.registers, [10, 11, 12, 13, 16]);
    assert!(s.textures[1].0.ends_with("T_FX_BloodDroplet_Mono.texture"));
    assert!(s.textures[4].0.ends_with("T_FX_goopy_distortion_02.texture"));
    assert_eq!(s.material[1], 3);
    assert_eq!(s.material[22], 0.1f32.to_bits());
    assert_eq!(s.material[26], 1);
    assert!(s.full_resolution_material_at(3, 3).is_err());
    for quality in [4, 5] {
        assert!(s.full_resolution_material_at(quality, 3).is_ok());
    }
    Renderer::bind_source(&plans, &s).unwrap();
    for semantic in [6, 113, 114] {
        let mut missing = plans.clone();
        missing[9].inputs.retain(|p| p.renderer != 0 || p.semantic != semantic);
        assert!(Renderer::bind_source(&missing, &s).is_err());
    }
    for (stage, key) in s.shaders.iter().zip([1, 2]) {
        let bytes = game.read(&stage.path).unwrap();
        let shader = d2r_assets::shader_container::ShaderResource::parse(&bytes).unwrap();
        let code = shader.dxbc(key).unwrap();
        assert_eq!(stage.offset, (code.as_ptr() as usize - bytes.as_ptr() as usize) as u64);
        assert_eq!(stage.byte_count, code.len() as u64);
    }
    let vs = s.prepared.vertex.binding_layout().unwrap();
    assert!(vs.resources.iter().any(|r| r.register == 4 && r.physical_binding_required
        && matches!(&r.resource, K::RawBuffer { view } if view.source_resource_bytes == STREAM_BYTES_UV as u64)));
    let ps = s.prepared.fragment.binding_layout().unwrap();
    let registers = |class: R| {
        let mut regs: Vec<_> = ps.resources.iter()
            .filter(|r| r.class == class && r.physical_binding_required)
            .map(|r| r.register).collect();
        regs.sort_unstable();
        regs
    };
    assert_eq!(registers(R::Sampler), [0, 1, 4]);
    assert_eq!(registers(R::ShaderResource), [4, 5, 8, 10, 11, 12, 13, 16, 34, 37, 45, 46, 47, 48]);
    for (reg, stride) in [(4, 4), (5, 1024)] {
        assert!(ps.resources.iter().any(|r| r.register == reg && r.physical_binding_required
            && matches!(&r.resource, K::StructuredBuffer { stride_bytes, view }
                if *stride_bytes == stride && view.source_num_elements == crate::map_lights::TILE_COUNT as u64)));
    }
}

/// Separate from the CPU vine_pod filter. Validate the installed shader pair, texture
/// uploads and VS bind groups on the world device. Scene lighting and pixels need a cast.
#[cfg(feature = "map-viewer")]
#[test]
#[ignore = "requires gpu_run, installed game assets and the product shader translator"]
fn installed_liquid_dissolve_gpu() {
    use crate::map_particles::liquid::Renderer;
    use crate::world_device::{open_world_device, plain_vulkan_owner};
    use vine_pod::{DEATH, instance, program};

    let game = d2r_assets::gamefiles::require();
    let mut assets = d2r_assets::source::ExtractedFolder::new(game.mirror()).unwrap();
    let program = program();
    let plans = d2r_particles::pvm::capture::plan(&program).unwrap();
    let mut inst = instance(program, 3);
    for _ in 0..16 {
        inst.tick_frame(1. / 60.).unwrap();
    }
    let world = open_world_device("dx12", false, "liquid dissolve", &plain_vulkan_owner).unwrap();
    let mut cache = LiquidTextureCache::default();
    for layer in [8, 9] {
        let s = LiquidSources::load_renderer(&mut assets, DEATH, layer, 0, LightAbi::Scene).unwrap();
        let scope = world.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pipeline = LiquidPipeline::new_shared(
            &world.device,
            &world.queue,
            game.mirror(),
            &s,
            crate::scene_marks::scene_depth_format(&world.device),
            wgpu::CompareFunction::LessEqual,
            &mut cache,
        )
        .unwrap();
        let cpu = Renderer::bind_source(&plans, &s).unwrap();
        let mut rows = Vec::new();
        cpu.rows(&inst, &mut rows).unwrap();
        let material = s.full_resolution_material(3).unwrap();
        let packet = LiquidPacket::build(&rows, &ident(), &translate([0., -1., -12.]), &ident(), &material)
            .unwrap()
            .unwrap();
        let _draw = pipeline.prepare_draw(&world.device, &packet).unwrap();
        if let Some(error) = crate::block_on(scope.pop()) {
            panic!("L{layer}/0 liquid pipeline validation: {error}");
        }
        println!(
            "PODLIQUID GPU L{layer}/0 pipeline and VS bindings for {} quads, no pixel verdict",
            rows.len()
        );
    }
    let submission = world.queue.submit([]).expect("GPU test submission failed");
    world
        .device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(std::time::Duration::from_secs(60)),
        })
        .unwrap();
}

fn particle(i: usize) -> LiquidBillboardParticle {
    let v = |index| (32 * i + index) as f32;
    LiquidBillboardParticle {
        position: [1.285365, 1.631924, -2.954075],
        size: 0.544628,
        axis0: [-0.98945, 1.388876, -1.140382],
        roughness: v(1),
        normal_intensity: v(2),
        speckle_intensity: v(3),
        cubemap_intensity: v(4),
        alpha_threshold: v(5),
        liquid_hardness: v(6),
        edge_control: v(7),
        edge_hardness: v(8),
        base_uv_scale_and_offset: [v(9), v(10), v(11), v(12)],
        edge_color: [v(13), v(14), v(15)],
        center_color: [v(16), v(17), v(18)],
        mask_distort: [0.; 5],
        plane5: None,
    }
}

#[test]
fn packet_addresses_each_particle_from_its_quad_vertex_id() {
    let rows: Vec<_> = (0..=MAX_QUADS).map(particle).collect();
    let world = translate([5., 8., 1.]);
    let view = translate([-11.628055, -0.900482, -7.557954]);
    let pack = |count| LiquidPacket::pack(&rows[..count], &world, &view, &ident(), [0; 74]);
    assert!(pack(0).unwrap().is_none());
    assert!(pack(65).is_err());
    for count in [1, 2, 14, 17, 18, 20, 22, MAX_QUADS] {
        let p = pack(count).unwrap().unwrap();
        assert_eq!(p.vertices.len(), count * 4);
        assert_eq!(&p.material[30..33], &[0, count as u32, count as u32]);
        assert_eq!(
            &p.material[42..54],
            &[0, 256, 512, 768, 1024, 1280, 1536, 1792, 128, 0, 3072, 3840]
        );
        for i in 0..count {
            let value = |n| (32 * i + n) as f32;
            for field in 0..8 {
                assert_eq!(
                    floats::<1>(&p.stream[..], p.material[42 + field] as usize + i * 4).unwrap(),
                    [value(1 + field)]
                );
            }
            assert_eq!(
                floats::<4>(&p.stream[..], (p.material[50] as usize + i) * 16).unwrap(),
                [value(9), value(10), value(11), value(12)]
            );
            assert_eq!(
                floats::<3>(&p.stream[..], p.material[52] as usize + i * 12).unwrap(),
                [value(13), value(14), value(15)]
            );
            assert_eq!(
                floats::<3>(&p.stream[..], p.material[53] as usize + i * 12).unwrap(),
                [value(16), value(17), value(18)]
            );
        }
        // Retained independent mode-2 scalar kernel control (same inputs as tests).
        let corners = [
            [1.411286, 0.561302, -2.522049],
            [2.148894, 1.31367, -2.24572],
            [1.159444, 2.702547, -3.386102],
            [0.421836, 1.950178, -3.662431],
        ];
        for (k, vertex) in p.vertices[..4].iter().enumerate() {
            for axis in 0..3 {
                assert!((vertex.position[axis] - corners[k][axis]).abs() < 2e-5);
            }
            assert_eq!(vertex.uv, [[0., 1.], [1., 1.], [1., 0.], [0., 0.]][k]);
        }
    }
}

#[test]
#[ignore = "requires original game assets and the product shader translator"]
fn installed_liquid_stages_material_textures_and_weighted_targets() {
    use d2r_shader_iridia::resource_contract::{RegisterClass as R, ResourceContractKind as K};
    let path = std::env::var_os("D2R_LIQUID_TEST_GAME").expect("D2R_LIQUID_TEST_GAME");
    let mut source = d2r_assets::source::ExtractedFolder::new(path).unwrap();
    let s = LiquidSources::load(&mut source).unwrap();
    assert_eq!(s.shaders.each_ref().map(|x| x.path.as_str()), [VS_PATH, PS_PATH]);
    assert_eq!(
        s.textures.iter().map(|(_, t)| (t.source_format, t.mips.len())).collect::<Vec<_>>(),
        [(61, 4), (63, 11), (61, 11), (63, 10)]
    );
    assert_eq!(
        s.textures.iter().map(|(p, _)| p.rsplit('/').next().unwrap()).collect::<Vec<_>>(),
        [
            "White.texture",
            "T_FX_fluid_blood_spray_02.texture",
            "T_FX_fluid_blood_spray_02_NRM.texture",
            "T_FX_Noise_Dots.texture"
        ]
    );
    let nonzero: Vec<_> = s
        .material
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, v)| *v != 0)
        .collect();
    assert_eq!(
        nonzero,
        [(1, 3), (23, 3), (34, 1.0f32.to_bits()), (35, 0.002f32.to_bits())]
    );
    assert_eq!(s.material[26], 0);
    for quality in 3..=5 {
        for aa in 0..=3 {
            assert_eq!(
                f32::from_bits(s.material_for_frame(quality, aa).unwrap().0[25]),
                if aa == 3 { -0.5 } else { 0. }
            );
        }
    }
    let vs = s.prepared.vertex.binding_layout().unwrap();
    let ps = s.prepared.fragment.binding_layout().unwrap();
    assert!(vs.resources.iter().any(|r| r.register == 4
        && matches!(&r.resource, K::RawBuffer { view } if view.source_resource_bytes == STREAM_BYTES as u64)));
    for (class, expected) in [
        (
            R::ShaderResource,
            &[4, 5, 8, 10, 11, 12, 13, 34, 37, 45, 46, 47, 48][..],
        ),
        (R::ConstantBuffer, &[0, 1, 3, 4, 10][..]),
        (R::Sampler, &[0, 1, 4][..]),
    ] {
        let mut actual: Vec<_> = ps
            .resources
            .iter()
            .filter(|r| r.class == class && r.physical_binding_required)
            .map(|r| r.register)
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, expected);
    }
    let targets = super::super::particle_gpu::particle_color_targets(super::super::particle_gpu::ParticlePass::Weighted);
    assert_eq!(targets.len(), 2);
    assert!(
        targets
            .iter()
            .flatten()
            .all(|t| t.format == wgpu::TextureFormat::Rgba16Float)
    );
    let reveal = targets[1].as_ref().unwrap().blend.unwrap();
    assert_eq!(reveal.color.dst_factor, wgpu::BlendFactor::Src);
    assert_eq!(reveal.alpha.dst_factor, wgpu::BlendFactor::OneMinusSrcAlpha);
    for id in &s.shaders {
        println!(
            "{} offset={} bytes={} sha256={}",
            id.path, id.offset, id.byte_count, id.dxbc_sha256
        );
    }
}

#[test]
fn settings_match_original_writer_across_draw_resolutions() {
    // Native writer controls for transparency settings 3, 4 and 5 (AA below T2x).
    let biases = [[0., 0., 0.], [-1., 0., 0.], [-2., -1., 0.]];
    for (draw, expected) in biases.iter().enumerate() {
        for (q, &bias) in expected.iter().enumerate() {
            for aa in 0..=3 {
                assert_eq!(
                    source::quality_mip_bias(0., draw as u32, q as u32 + 3, aa).unwrap(),
                    bias - if aa == 3 { 0.5 } else { 0. }
                );
            }
        }
    }
    for (draw, quality, aa) in [(3, 5, 3), (0, 0, 0), (0, 5, 4)] {
        assert!(source::quality_mip_bias(0., draw, quality, aa).is_err());
    }
}

/// A reduced DrawResolution class draws at full resolution where its level is 0: every class at Ultra (5), class 1
/// at Very High (4), class 0 everywhere. A reduced level is refused.
#[test]
fn draw_resolution_level_gates_the_receiver() {
    for (draw, quality, full) in [(0, 3, true), (0, 5, true), (1, 5, true), (2, 5, true), (3, 3, true),
        (1, 4, true), (2, 4, false), (1, 3, false), (2, 3, false)] {
        assert_eq!(source::full_resolution_level(draw, quality).is_ok(), full, "DR {draw} quality {quality}");
    }
    // At Ultra the mip bias of every class is the authored one (no reduction).
    for draw in 0..=2 {
        assert_eq!(source::quality_mip_bias(0.25, draw, 5, 0).unwrap(), 0.25);
    }
}

fn close3(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
}

/// Mode 5 rows: right = normalize(Axis0 x Axis1), up = Axis1 x right (Axis1's length kept), turned by the
/// rotation (right' = c right - s up, up' = c up + s right) and scaled by the half extents.
#[test]
fn plane5_rows_follow_the_generic_plane_kernel() {
    let plane = |rotation, half_extents| Plane5Liquid {
        axis1: [0., 0., 2.],
        rotation,
        half_extents,
        dissolve: None,
    };
    let (r, u) = plane5_rows([1., 0., 0.], &plane(0., [0.5, 0.5])).unwrap();
    assert!(close3(r, [0., -0.5, 0.]) && close3(u, [1., 0., 0.]), "{r:?} {u:?}");
    let (r, u) = plane5_rows([1., 0., 0.], &plane(std::f32::consts::FRAC_PI_2, [0.5, 0.25])).unwrap();
    assert!(close3(r, [-1., 0., 0.]) && close3(u, [0., -0.25, 0.]), "{r:?} {u:?}");
    // Zero Axis0: the fallback basis, up still carrying |Axis1|.
    let (r, u) = plane5_rows([0.; 3], &plane(0., [1., 1.])).unwrap();
    let dot = r[0] * u[0] + r[1] * u[1] + r[2] * u[2];
    let len = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    assert!(dot.abs() < 1e-5 && (len(r) - 1.).abs() < 1e-5 && (len(u) - 2.).abs() < 1e-5, "{r:?} {u:?}");
    // Parallel axes without the fallback branch's plane: refused, never a made-up quad.
    assert!(
        plane5_rows(
            [0., 0., 1.],
            &Plane5Liquid {
                axis1: [0.; 3],
                rotation: 0.,
                half_extents: [1., 1.],
                dissolve: None
            }
        )
        .is_err()
    );
}

/// A mode 5 packet: corners P +- right +- up in CORNERS order, normal = raw Axis1, tangent = unit turned right.
#[test]
fn plane5_packet_corners_normal_and_tangent() {
    let mut p = particle(0);
    p.axis0 = [1., 0., 0.];
    p.plane5 = Some(Plane5Liquid { axis1: [0., 0., 2.], rotation: 0., half_extents: [0.5, 0.5], dissolve: None });
    let packet = LiquidPacket::pack_mode(&[p], &ident(), &translate([0., 0., -10.]), &ident(), [0; 74], 5, false).unwrap().unwrap();
    assert_eq!(packet.vertices.len(), 4);
    for (v, (x, y)) in packet.vertices.iter().zip(d2r_particles::normal_bend::CORNERS) {
        let want: [f32; 3] = std::array::from_fn(|k| p.position[k] + x * [0., -0.5, 0.][k] + y * [1., 0., 0.][k]);
        assert!(close3(v.position, want), "{:?} {want:?}", v.position);
        assert_eq!(v.normal, [0., 0., 2.]);
        assert!(close3([v.tangent[0], v.tangent[1], v.tangent[2]], [0., -1., 0.]) && v.tangent[3] == 1.);
    }
    p.plane5 = None;
    assert!(LiquidPacket::pack_mode(&[p], &ident(), &translate([0., 0., -10.]), &ident(), [0; 74], 5, false).is_err());
}

/// Particle `s9` (`AlphaRemap.Sample`) selects linear WRAP (`table[0]`) only when its low byte is 1,
/// and linear CLAMP (`table[1]`) otherwise, never scene `table[9]` (point wrap).
#[test]
fn alpha_remap_sampler_follows_particle_sample_policy() {
    assert_eq!(source::alpha_remap_sampler_index(0), 1);
    assert_eq!(source::alpha_remap_sampler_index(1), 0);
    assert_eq!(source::alpha_remap_sampler_index(0x0101), 0);
    assert_eq!(source::alpha_remap_sampler_index(0x0100), 1);
    assert_eq!(source::alpha_remap_sampler_index(2), 1);
    assert_eq!(source::alpha_remap_sampler_index(u32::MAX), 1);
    let table = crate::map_environment::original_quality0_sampler_table(std::path::Path::new(".")).unwrap();
    let wrap = table[source::alpha_remap_sampler_index(1)];
    let clamp = table[source::alpha_remap_sampler_index(0)];
    assert_eq!((wrap.filter, wrap.address), (0x15, [1, 1, 1]));
    assert_eq!((clamp.filter, clamp.address), (0x15, [3, 3, 3]));
    assert_ne!(clamp, table[9]);
}
