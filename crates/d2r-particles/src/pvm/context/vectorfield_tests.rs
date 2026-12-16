use super::super::{provider::*, time::*};
use super::*;
use crate::pvm::{
    bind::EffectProgram,
    funcs,
    native_host::LightPool,
    runtime::{EffectInstance, InstanceConfig, SeedPolicy, SlotRule, ViewInput},
    vm::{OwnerHost, Rv, Scratch, bank},
};
use crate::test_inputs::skull_programs;

struct Fixture {
    runtime: EffectInstance,
    context: Arc<SourceContext>,
    update: Arc<SourceUpdate>,
}
fn setup(p: Arc<EffectProgram>, layer: usize) -> Fixture {
    let cfg = InstanceConfig {
        seed: SeedPolicy::Native { root_word: 1197 },
        slot_rule: SlotRule::Native,
        effect_id: 1197,
        owner_q: Some([0., 0., 0., 1.]),
        owner_velocity: [1., 2., 3.],
        object_state: None,
        camera_position: [0.; 3],
        color_variant: None,
        allow_reference_stubs: false,
        ..InstanceConfig::default()
    };
    let parent = ActualAppInstanceConfig::new(
        p,
        cfg,
        AppIdentity {
            application: 1197,
            instance: 1,
            generation: 1,
        },
        SourceEpoch {
            installation: 2,
            resource: 3,
        },
        Some(42),
    )
    .unwrap();
    let context = SourceContext::new_source_defaults(1197, parent.source(), 4);
    let owner = SourceOwner::admit(context.clone(), parent.clone(), 5).unwrap();
    let clock = ClockFrame {
        sequence: 1,
        previous_seconds: 0.,
        current_seconds: 0.1f32 as f64,
        delta_seconds: 0.1,
    };
    let sample = |sequence, seconds, q| PoseSample {
        sequence,
        seconds,
        pose: crate::pvm::native_host::Pose { t: [4., 5., 6.], q },
    };
    let frame = FrameContext::new(
        parent.clone(),
        clock,
        Some(OwnerFrame {
            owner: 42,
            previous: sample(0, 0., [0., 0., 0., 1.]),
            current: sample(1, clock.current_seconds, [0., 0., 0., 2.]),
            velocity: [1., 2., 3.],
        }),
        SceneFrame {
            app: parent.app(),
            source: parent.source(),
            scene_generation: 6,
            view_generation: 7,
            scene_l2w: [[99., 0., 0., 0.], [0., 99., 0., 0.], [0., 0., 99., 0.]],
            view: ViewInput {
                view: [
                    1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
                ],
            },
        },
    )
    .unwrap();
    let scene = SourceCullScene::new_source_defaults(context.clone(), 6);
    let camera = scene
        .publish_camera(
            clock,
            7,
            frame.scene().view,
            [
                [1., 0., 0., 0.],
                [0., 1., 0., 0.],
                [0., 0., 1., 0.],
                [0., 0., 0., 1.],
            ],
        )
        .unwrap();
    let engine = SourceTimeContext::new_source_initialized(context.clone());
    let update = engine.publish_update(clock, 0.08).unwrap();
    let runtime = update
        .new_occupied_instance(
            owner,
            frame,
            camera,
            SourceBounds::Present {
                min: [-1.; 3],
                max: [1.; 3],
            },
            SourceActions {
                running: None,
                rendering: RenderingPolicy::Keep,
                update: TransformUpdate::Dirty,
                discontinuity: Discontinuity::None,
            },
            layer,
            SourceScope::TimeVarying,
            Some(Arc::from([0])),
            TickTimes {
                scene_time: 12.,
                effect_age: 0.,
            },
            FpPolicy::current_thread().unwrap(),
        )
        .unwrap();
    Fixture {
        runtime,
        context,
        update,
    }
}

fn selected(p: &EffectProgram) -> (usize, usize) {
    p.layers
        .iter()
        .enumerate()
        .find_map(|(l, lp)| {
            lp.time_varying
                .instructions
                .iter()
                .enumerate()
                .find(|(_, i)| {
                    i.op == 0x53
                        && lp.time_varying.functions[i.o[2] as usize].symbol
                            == "samplerVectorField:sample_float3_float_SceneCtx"
                })
                .map(|(pc, _)| (l, pc))
        })
        .unwrap()
}
fn invoke(
    t: &mut Fixture,
    layer: usize,
    pc: usize,
    position: [f32; 3],
    age: f32,
) -> Result<[f32; 3], VmError> {
    let p = t.runtime.program.clone();
    let lp = &p.layers[layer];
    let scope = &lp.time_varying;
    let ins = &scope.instructions[pc];
    let source = t.runtime.source_provider().unwrap().clone();
    let context = t.runtime.context().unwrap().clone();
    let pool = &mut t.runtime.pools[layer];
    let part = &mut pool.particles[0];
    let mut regs = std::mem::take(&mut part.regs);
    let mut scratch = Scratch::default();
    let mut lights = LightPool::default();
    let owner = OwnerHost {
        scale: 1.0,
        has_owner: true,
        q: [0., 0., 0., 2.],
        velocity: [1., 2., 3.],
        posed: false,
        cur: Default::default(),
        prev: Default::default(),
        step_dt: 1.0 / 60.0,
    };
    let host = crate::pvm::vm::TickHost {
        source_scene_side: None,
        teleported: false,
        owner_teleporting: false,
        native_axes: false,
        no_scene_hit: false,
        scene_collider: None,
        effect_age: age,
        effect_is_running: true,
        scene_l2w: [[99., 0., 0., 0.], [0., 99., 0., 0.], [0., 0., 99., 0.]],
        camera_position: [0.; 3],
        camera_basis: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
    };
    let mut run = Run {
        decals: &mut Default::default(),
        models: &mut Default::default(),
        probe_state: None,
        in_init: false,
        update_context: Default::default(),
        lane: 0,
        source: Some(&source),
        context: Some(&context),
        payload: None,
        prog: scope,
        layer: lp,
        regs: &mut regs,
        ext: &mut pool.ext[..pool.ext_count],
        p: part,
        s: &mut scratch,
        host: &host,
        owner: &owner,
        lights: &mut lights,
        effect_id: 1197,
        queue: None,
    };
    let input = Rv {
        l: [
            position[0].to_bits(),
            position[1].to_bits(),
            position[2].to_bits(),
            0,
        ],
        n: 3,
        b: bank::FLOAT3,
    };
    run.write(ins.extra[1], input)?;
    assert_eq!(run.arg(ins, 1)?.f(0).to_bits(), 0);
    let result = funcs::call(ins, &mut run)
        .and_then(|_| run.read(ins.o[4]))
        .map(|v| [v.f(0), v.f(1), v.f(2)]);
    part.regs = regs;
    result
}
#[test]
fn vectorfield_actual_four_bound_calls_clock_and_persistent_owners() {
    for (name, p) in skull_programs() {
        let (l, pc) = selected(&p);
        let mut t = setup(p.clone(), l);
        let coords = t.context.coordinates_source_initialized();
        let set = t.context.default_vector_fields(p.clone(), 16).unwrap();
        assert!(Arc::ptr_eq(
            &set,
            &t.context.default_vector_fields(p.clone(), 16).unwrap()
        ));
        let clock = t.context.scene_clock_from_app(12.5, 91).unwrap();
        let frame = clock.publish(t.update.clone()).unwrap();
        assert!(Arc::ptr_eq(
            &frame,
            &clock.publish(t.update.clone()).unwrap()
        ));
        let step = t.runtime.source_provider().unwrap();
        step.publish_vector_fields(set.clone(), frame.clone())
            .unwrap();
        let v = invoke(&mut t, l, pc, [0.125, -0.25, 0.5], 0.).unwrap();
        assert!(v.iter().all(|v| v.is_finite()));
        assert!(v.iter().any(|v| *v != 0.));
        assert_eq!(v, invoke(&mut t, l, pc, [0.125, -0.25, 0.5], 991.).unwrap());
        let binding = resolve(
            &p,
            &p.layers[l],
            &p.layers[l].time_varying,
            &p.layers[l].time_varying.instructions[pc],
        )
        .unwrap();
        let sampler = &set.samplers[&binding.uid];
        let actual = sampler.noise.lock().unwrap();
        if name.contains("poison") {
            assert_eq!(actual.phase.to_bits(), 0);
            let fresh = Noise::new(&sampler.definition);
            assert_eq!(
                actual.table.map(f32::to_bits),
                fresh.table.map(f32::to_bits)
            );
        } else {
            assert_ne!(actual.phase.to_bits(), 0);
        }
        drop(actual);
        let weak = Arc::downgrade(&set);
        let owner = t.runtime.source_provider().unwrap().owner().clone();
        owner.retire();
        assert!(invoke(&mut t, l, pc, [0.; 3], 0.).is_err());
        drop(owner);
        drop(coords);
        drop(frame);
        drop(clock);
        drop(set);
        drop(t);
        assert!(weak.upgrade().is_none());
        println!(
            "VECTOR {name} layer{l} PC{pc}: actual instruction/default procedural owner/frame clock; effect-age independence; cache persisted/final0 PASS"
        );
    }
}
#[test]
#[ignore = "requires a vector field JSON capture (PVM_VECTOR_FIELD_CAPTURE) and installed game files"]
fn vectorfield_constructor_data_phase_and_shared_cell_edge() {
    let source = crate::test_inputs::capture("PVM_VECTOR_FIELD_CAPTURE");
    let p = skull_programs()
        .into_iter()
        .find(|(n, _)| n.contains("unholy"))
        .unwrap()
        .1;
    let (l, pc) = selected(&p);
    let binding = resolve(
        &p,
        &p.layers[l],
        &p.layers[l].time_varying,
        &p.layers[l].time_varying.instructions[pc],
    )
    .unwrap();
    let d = definition(p.model.object(binding.link("Sampler").unwrap()).unwrap()).unwrap();
    assert_eq!(d.seed, 0x4269cafe);
    assert_eq!(
        source.sha256_hex(),
        "9e3c989311d4f78c99b90e33027a5c6183908f15aa3f53d6d41bf2210182a590"
    );
    let reference: serde_json::Value = serde_json::from_slice(source.bytes()).unwrap();
    let mut noise = Noise::new(&d);
    for (i, v) in reference["gradients"]
        .as_array()
        .unwrap()
        .iter()
        .take(256)
        .enumerate()
    {
        assert!((noise.table[i] - v.as_f64().unwrap() as f32).abs() < 1e-7);
    }
    let (basis, spin) = noise.construction();
    for (name, values) in [("basis", basis), ("spin", spin)] {
        for (i, v) in reference[name]
            .as_array()
            .unwrap()
            .iter()
            .take(256)
            .enumerate()
        {
            assert!(
                (values[i] - v.as_f64().unwrap() as f32).abs() < 3e-6,
                "{name}[{i}]"
            );
        }
    }
    let initial = noise.table;
    noise.animate(0.).unwrap();
    assert_eq!(initial.map(f32::to_bits), noise.table.map(f32::to_bits));
    noise.animate(0.5).unwrap();
    assert_ne!(initial.map(f32::to_bits), noise.table.map(f32::to_bits));
    let evolved = noise.table;
    noise.animate(0.5).unwrap();
    assert_eq!(evolved.map(f32::to_bits), noise.table.map(f32::to_bits));
    noise.animate(0.).unwrap();
    assert_ne!(initial.map(f32::to_bits), noise.table.map(f32::to_bits));
    let eps = f32::from_bits(0x38d1b717);
    let probes = [
        [0.3, 0.7, 1. + eps],
        [0.3, 0.7, 1. - eps],
        [0.3, 0.7 + eps, 1.],
        [0.3, 0.7 - eps, 1.],
    ];
    let shared = noise.shared_cell(probes).unwrap();
    let independent = probes.map(|q| noise.shared_cell([q; 4]).unwrap()[0]);
    assert_ne!(shared.map(f32::to_bits), independent.map(f32::to_bits));
    assert!(noise.animate(f32::MAX).is_err());
    assert!(noise.velocity(&d, [f32::MAX; 3]).is_err());
    println!(
        "VECTOR authenticated retained constructor DATA; real initial0/history differs, Ice shared-cell crossing differs from independent floor, numeric refusal PASS"
    );
}
#[test]
fn vectorfield_missing_foreign_partial_and_clock_refusals() {
    let p = skull_programs().remove(0).1;
    let (l, pc) = selected(&p);
    let mut t = setup(p.clone(), l);
    assert!(
        invoke(&mut t, l, pc, [0.; 3], 0.)
            .unwrap_err()
            .0
            .contains("publication absent")
    );
    t.context.coordinates_source_initialized();
    let fields = t.context.default_vector_fields(p.clone(), 16).unwrap();
    let clock = t.context.scene_clock_from_app(18., 1).unwrap();
    assert!(t.context.scene_clock_from_app(0., 1).is_err());
    let frame = clock.publish(t.update.clone()).unwrap();
    let other = setup(p, l);
    other.context.coordinates_source_initialized();
    let foreign = other
        .context
        .default_vector_fields(other.runtime.program.clone(), 16)
        .unwrap();
    assert!(
        t.runtime
            .source_provider()
            .unwrap()
            .publish_vector_fields(foreign, frame.clone())
            .is_err()
    );
    t.runtime
        .source_provider()
        .unwrap()
        .publish_vector_fields(fields, frame)
        .unwrap();
    assert!(invoke(&mut t, l, pc, [f32::NAN, 0., 0.], 0.).is_err());
    let mut invalid = t.runtime.program.model.clone();
    let binding = resolve(
        &t.runtime.program,
        &t.runtime.program.layers[l],
        &t.runtime.program.layers[l].time_varying,
        &t.runtime.program.layers[l].time_varying.instructions[pc],
    )
    .unwrap();
    let data = binding.link("Sampler").unwrap();
    let obj = &mut invalid.objects[data as usize - 1];
    obj.fields.push(crate::pvm::asset::Field::new("InitialSeed", "uint", &[0], "", Vec::new()));
    assert!(definition(obj).is_err());
    println!(
        "VECTOR real absent/foreign/partial current parents and conflicting APP clock origins refused PASS"
    );
}
