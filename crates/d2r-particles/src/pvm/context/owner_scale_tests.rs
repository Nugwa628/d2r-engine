use super::*;
use crate::pvm::EffectInstance;

#[test]
fn sampled_spawn_position_and_velocity_scale_once() {
    let bytes = d2r_assets::gamefiles::require()
        .read_io("data/hd/vfx/particles/missiles/shaman_fireball_explode_final/vfx_shaman_fireball_explode_final.particles").unwrap();
    let mut program = EffectProgram::bind(&bytes).unwrap();
    let layer = &mut program.layers[17];
    // Isolate spawn outputs before gravity and the per-frame renderer calculations.
    layer.physics = Default::default();
    layer.time_fixed = Default::default();
    layer.time_varying = Default::default();
    let program = Arc::new(program);
    assert_eq!(
        InstanceConfig::default().owner_scale.to_bits(),
        1f32.to_bits()
    );
    // Pre-scale VM words from the first shape sample and its initial velocity.
    let position = [1049888171, 3198078976, 1054431471, 0];
    let velocity = [1076289965, 3224570868, 1081412124, 0];
    let mut unchanged = None;
    for owner_scale in [1., 2., 0.5] {
        let mut vm = EffectInstance::new(
            program.clone(),
            InstanceConfig {
                owner_scale,
                allow_reference_stubs: true,
                ..Default::default()
            },
        )
        .unwrap();
        for _ in 0..2 {
            vm.tick_frame(1. / 60.).unwrap();
        }
        assert!(vm.alive(17) > 0);
        let ext = &vm.pools[17].ext;
        for (slot, baseline) in [(5, position), (11, velocity)] {
            assert_eq!(
                ext[slot].l,
                baseline.map(|word| (f32::from_bits(word) * owner_scale).to_bits())
            );
        }
        let other_fields: Vec<_> = ext[..vm.pools[17].ext_count]
            .iter()
            .enumerate()
            .filter(|(slot, _)| !matches!(slot, 5 | 11))
            .map(|(_, value)| value.l)
            .collect();
        assert_eq!(
            unchanged.get_or_insert_with(|| other_fields.clone()),
            &other_fields
        );
    }
    for owner_scale in [0., -1., f32::INFINITY, f32::NAN] {
        assert!(
            EffectInstance::new(
                program.clone(),
                InstanceConfig {
                    owner_scale,
                    allow_reference_stubs: true,
                    ..Default::default()
                }
            )
            .is_err()
        );
    }
}

fn context(owner_scale: f32) -> Arc<SourceTransformContext> {
    let program =
        Arc::new(EffectProgram::bind(crate::test_inputs::unholy_skull().bytes()).unwrap());
    let parent = ActualAppInstanceConfig::new(
        program,
        InstanceConfig {
            owner_scale,
            seed: SeedPolicy::Native { root_word: 1 },
            ..Default::default()
        },
        AppIdentity {
            application: 1,
            instance: 2,
            generation: 3,
        },
        SourceEpoch {
            installation: 1,
            resource: 2,
        },
        Some(1),
    )
    .unwrap();
    let clock = ClockFrame {
        sequence: 2,
        previous_seconds: 1.,
        current_seconds: 1.25,
        delta_seconds: 0.25,
    };
    let owner = OwnerFrame {
        owner: 1,
        previous: PoseSample {
            sequence: 1,
            seconds: 1.,
            pose: Pose {
                q: [0., 0., 0., 1.],
                t: [2., 3., 4.],
            },
        },
        current: PoseSample {
            sequence: 2,
            seconds: 1.25,
            pose: Pose {
                q: [0., 0., 1., 0.],
                t: [7., 11., 13.],
            },
        },
        velocity: [5., -2., 9.],
    };
    let scene = SceneFrame {
        app: parent.app(),
        source: parent.source(),
        scene_generation: 1,
        view_generation: 1,
        scene_l2w: [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]],
        view: ViewInput::probe([0.; 3]),
    };
    let frame = FrameContext::new(parent, clock, Some(owner), scene).unwrap();
    let scalar = |v| ScalarTimeView::new(Arc::from([v]), 0, 1, 0).unwrap();
    SourceTransformContext::new(
        frame,
        SourceInputs {
            interval_seconds: 0.25,
            time_b8: scalar(0.25),
            time_c8: scalar(0.),
            owner_handles: Some(Arc::from([0])),
            times: TickTimes {
                scene_time: 1.25,
                effect_age: 0.25,
            },
            fp: FpPolicy::current_thread().unwrap(),
        },
    )
    .unwrap()
}

#[test]
fn scaled_pose_keeps_world_translation_and_owner_motion() {
    let p = [1., 2., 3.];
    let base = context(1.);
    let inverse = base.derivative107(107, p, None).unwrap();
    for s in [1., 2., 0.5] {
        let ctx = context(s);
        assert_eq!(
            ctx.point1718_at(18, p, None, (0, 0), None).unwrap(),
            [-s, -2. * s, 3. * s]
        );
        assert_eq!(
            ctx.point19_at(19, p, None, None).unwrap(),
            [7. - s, 11. - 2. * s, 13. + 3. * s]
        );
        assert_eq!(
            ctx.derivative19(19, p, None).unwrap(),
            [5. - 8. * s, -2. - 16. * s, 9.]
        );
        assert_eq!(ctx.point107(107, [3., 5., 7.]).unwrap(), p.map(|v| v / s));
        assert_eq!(
            ctx.derivative107(107, p, None).unwrap(),
            inverse.map(|v| v / s)
        );
    }
}
