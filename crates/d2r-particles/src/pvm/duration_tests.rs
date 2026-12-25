//! New duration-only CPU controls. Controlled source-model fixtures are TEST
//! DATA; the separately authenticated original association is not a full run.
use super::super::{
    context::*,
    runtime::{EffectInstance, InstanceConfig, SeedPolicy, SlotRule, ViewInput},
    vm::{self, Ins, REG_VOID, Rv},
};
use super::*;
use std::sync::Arc;

fn field(
    name: &'static str,
    kind: &'static str,
    words: &[u32],
    string: &str,
) -> super::super::asset::Field {
    super::super::asset::Field::new(
        name,
        kind,
        &words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>(),
        string,
        Vec::new(),
    )
}
fn fixture(times: &[f32]) -> Arc<EffectProgram> {
    // Genuine existing sampler/build_layer construction from controlled owned
    // source objects; no injected finished-duration value or ready capability.
    let mut words = vec![times.len() as u32];
    words.extend(times.iter().map(|t| t.to_bits()));
    let model = Model {
        version: (2, 9, 5),
        revision: 8000,
        objects: vec![
            Object {
                uid: 1,
                kind: "CLayerCompileCache".into(),
                fields: vec![field("Samplers", "link[]", &[1, 2], "")],
            },
            Object {
                uid: 2,
                kind: "CLayerCompileCacheSampler".into(),
                fields: vec![
                    field("SamplerName", "string", &[], "Primary"),
                    field("Sampler", "link", &[3], ""),
                ],
            },
            Object {
                uid: 3,
                kind: "CParticleNodeSamplerData_EventStream".into(),
                fields: vec![field("Times", "float[]", &words, "")],
            },
        ],
    };
    let mut layer = build_layer(&model, &model.objects[0], 0, true).unwrap();
    layer.init = Program {
        has_code: true,
        functions: vec![FunctionBinding {
            symbol: "samplerEventStream:duration_pCtxI".into(),
            kind: funcs::resolve("samplerEventStream:duration_pCtxI"),
        }],
        externals: vec![ExternalBinding {
            slot: 23,
            canonical: 23,
            name: "Primary".into(),
            native_type: 0,
        }],
        instructions: vec![Ins {
            sampler_index: None,
            op: 0x53,
            argc: 5,
            o: [0, 23, 0, 1, 0x20010000],
            extra: vec![8, REG_VOID],
        }],
        ..Program::default()
    };
    layer.registers_per_bank = [0, 2, 0, 0];
    Arc::new(EffectProgram {
        probe_host_functions: Vec::new(),
        layers: vec![layer],
        routes: Vec::new(),
        child_rsm: Some(0x1148),
        max_tick_delta: Ok(Some(0.2)),
        max_tick_count: Ok(Some(10)),
        unresolved_functions: Vec::new(),
        reference_stubs: Vec::new(),
        model,
    })
}
fn parents(
    program: Arc<EffectProgram>,
) -> (
    Arc<ActualAppInstanceConfig>,
    Arc<SourceTransformContext>,
) {
    let cfg = InstanceConfig {
        seed: SeedPolicy::Native {
            root_word: 0xa53c1148,
        },
        slot_rule: SlotRule::Native,
        effect_id: 1148,
        owner_q: Some([0., 0., 0.6, 0.8]),
        owner_velocity: [2., 3., 4.],
        object_state: None,
        camera_position: [5., 6., 7.],
        color_variant: None,
        allow_reference_stubs: false,
        ..InstanceConfig::default()
    };
    let app = AppIdentity {
        application: 1148,
        instance: 1,
        generation: 3,
    };
    let source = SourceEpoch {
        installation: 4,
        resource: 5,
    };
    let parent = ActualAppInstanceConfig::new(program, cfg, app, source, Some(17)).unwrap();
    let clock = ClockFrame {
        sequence: 2,
        previous_seconds: 0.,
        current_seconds: 0.125,
        delta_seconds: 0.125,
    };
    let owner = OwnerFrame {
        owner: 17,
        previous: PoseSample {
            sequence: 1,
            seconds: 0.,
            pose: super::super::native_host::Pose {
                t: [10., 20., 30.],
                q: [0., 0., 0., 1.],
            },
        },
        current: PoseSample {
            sequence: 2,
            seconds: 0.125,
            pose: super::super::native_host::Pose {
                t: [14., 26., 38.],
                q: [0., 0., 0.6, 0.8],
            },
        },
        velocity: [2., 3., 4.],
    };
    let scene = SceneFrame {
        app,
        source,
        scene_generation: 7,
        view_generation: 9,
        scene_l2w: [
            [0.28, -0.96, 0., 14.],
            [0.96, 0.28, 0., 26.],
            [0., 0., 1., 38.],
        ],
        view: ViewInput {
            view: [
                1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., -5., -6., -7., 1.,
            ],
        },
    };
    let frame = FrameContext::new(parent.clone(), clock, Some(owner), scene).unwrap();
    let inputs = SourceInputs {
        interval_seconds: 0.125,
        time_b8: ScalarTimeView::new(Arc::from([0.25]), 0, 1, 0).unwrap(),
        time_c8: ScalarTimeView::new(Arc::from([0.5]), 0, 1, 0).unwrap(),
        owner_handles: Some(Arc::from([0])),
        times: TickTimes {
            scene_time: 31.,
            effect_age: 0.5,
        },
        fp: FpPolicy::current_thread().unwrap(),
    };
    (
        parent,
        SourceTransformContext::new(frame, inputs).unwrap(),
    )
}
fn times_bits(program: &EffectProgram) -> Vec<Vec<u32>> {
    program
        .layers
        .iter()
        .flat_map(|l| &l.samplers)
        .filter_map(|s| match &s.kind {
            SamplerKind::EventStream(t) => Some(t.iter().map(|v| v.to_bits()).collect()),
            _ => None,
        })
        .collect()
}

#[test]
fn duration_last_stored_empty_negative_signed_zero_runtime_and_legacy() {
    for times in [vec![3.0f32, 9., -2.], vec![], vec![-5., -3.], vec![7., -0.0]] {
        let expected = times.last().copied().unwrap_or(0.0).to_bits();
        let program = fixture(&times);
        let before = times_bits(&program);
        let (parent, ctx) = parents(program.clone());
        assert!(Arc::ptr_eq(parent.program(), &program));
        let mut instance = EffectInstance::new_with_context(parent.clone(), ctx.clone()).unwrap();
        instance.tick_frame(0.125).unwrap();
        let actual = instance.pools[0].particles[0].regs[1][0].l[0];
        assert_eq!(actual, expected);
        assert_eq!(times_bits(&program), before);
        assert_eq!(instance.frame, 1);
        println!(
            "DURATION times_bits={before:?} result_bits={actual:08x} strict_frame={}",
            instance.frame
        );
        // This legacy receipt is a new directly affected control, not a replay
        // of old suites, and keeps its explicitly inherited reference value.
        let mut legacy = EffectInstance::new(program.clone(), parent.config().clone()).unwrap();
        legacy.tick_frame(0.125).unwrap();
        assert_eq!(
            legacy.pools[0].particles[0].regs[1][0].l[0],
            1.0e6f32.to_bits()
        );
    }
}

#[test]
fn duration_actual_receiver_substitution_and_owner_release() {
    let mut program = (*fixture(&[1., 8., 2.])).clone();
    // Another genuine source receiver/node, with another external slot. This
    // detects first-sampler/slot8/canonical-slot substitutions in the callee.
    program.model.objects[0].fields[0] = field("Samplers", "link[]", &[2, 2, 4], "");
    program.model.objects.push(Object {
        uid: 4,
        kind: "CLayerCompileCacheSampler".into(),
        fields: vec![
            field("SamplerName", "string", &[], "Secondary"),
            field("Sampler", "link", &[5], ""),
        ],
    });
    program.model.objects.push(Object {
        uid: 5,
        kind: "CParticleNodeSamplerData_EventStream".into(),
        fields: vec![field(
            "Times",
            "float[]",
            &[2, 9.0f32.to_bits(), (-7.0f32).to_bits()],
            "",
        )],
    });
    let bound = build_layer(&program.model, &program.model.objects[0], 0, true).unwrap();
    program.layers[0].samplers = bound.samplers;
    let scope = &mut program.layers[0].init;
    scope.externals.push(ExternalBinding {
        slot: 47,
        canonical: 23,
        name: "Secondary".into(),
        native_type: 0,
    });
    let mut call = scope.instructions[0].clone();
    call.o[1] = 47;
    call.o[4] = 0x20010001;
    scope.instructions.push(call);
    let program = Arc::new(program);
    let weak = Arc::downgrade(&program);
    let before = times_bits(&program);
    let layer = &program.layers[0];
    let scope = &layer.init;
    {
        let resource = program
            .event_stream_resource(layer, scope, &scope.instructions[1])
            .unwrap();
        let SamplerKind::EventStream(times) = &layer.samplers[1].kind else {
            panic!()
        };
        assert!(std::ptr::eq(resource.receiver, &layer.samplers[1]));
        assert_eq!(resource.times().as_ptr(), times.as_ptr());
        assert_eq!(resource.duration(), -7.);
    }
    let (parent, ctx) = parents(program.clone());
    let facade = ctx.clone();
    let mut instance = EffectInstance::new_with_context(parent.clone(), ctx.clone()).unwrap();
    instance.tick_frame(0.125).unwrap();
    assert_eq!(instance.pools[0].particles[0].regs[1][0].f(0), 2.);
    assert_eq!(instance.pools[0].particles[0].regs[1][1].f(0), -7.);
    assert_eq!(times_bits(&program), before);
    drop(instance);
    drop(ctx);
    drop(parent);
    drop(program);
    assert!(weak.upgrade().is_some());
    drop(facade);
    assert!(weak.upgrade().is_none());
}

#[test]
fn duration_required_receiver_errors_foreign_parents_and_poison() {
    let base = fixture(&[1., -2.]);
    for case in 0..10 {
        let mut program = (*base).clone();
        match case {
            0 => program.layers[0].init.instructions[0].o[1] = u32::MAX,
            1 => program.layers[0].init.instructions[0].o[1] = 23 + 0x10000,
            2 => program.layers[0].init.externals.clear(),
            3 => {
                let b = program.layers[0].init.externals[0].clone();
                program.layers[0].init.externals.push(b);
            }
            4 => program.layers[0].init.externals[0].name.clear(),
            5 => program.layers[0].init.externals[0].name = "ForeignReceiver".into(),
            6 => program.layers[0].samplers.clear(),
            7 => program.layers[0].samplers[0].kind = SamplerKind::Curve(Curve::default()),
            8 => {
                let s = program.layers[0].samplers[0].clone();
                program.layers[0].samplers.push(s);
            }
            9 => program.layers[0].samplers[0].kind = SamplerKind::EventStream(vec![f32::NAN, 2.]),
            _ => unreachable!(),
        }
        let program = Arc::new(program);
        let before = times_bits(&program);
        let (parent, ctx) = parents(program.clone());
        let mut instance = EffectInstance::new_with_context(parent, ctx.clone()).unwrap();
        let error = instance.tick_frame(0.125).err().unwrap();
        assert!(error.0.contains("duration"), "{}", error.0);
        assert_eq!(instance.frame, 0);
        assert_eq!(times_bits(&program), before);
        assert!(
            instance
                .tick_frame(0.125)
                .err()
                .unwrap()
                .0
                .contains("poisoned")
        );
        assert!(
            instance
                .set_context(ctx)
                .err()
                .unwrap()
                .0
                .contains("poisoned")
        );
        println!("DURATION_REFUSAL case={case} {}", error.0);
    }
    let foreign = (*base).clone();
    let layer = &base.layers[0];
    let scope = &layer.init;
    let instruction = &scope.instructions[0];
    assert!(
        base.event_stream_resource(
            &foreign.layers[0],
            &foreign.layers[0].init,
            &foreign.layers[0].init.instructions[0]
        )
        .is_err()
    );
    assert!(
        base.event_stream_resource(layer, &scope.clone(), instruction)
            .is_err()
    );
    assert!(
        base.event_stream_resource(layer, scope, &instruction.clone())
            .is_err()
    );
    assert!(
        foreign
            .event_stream_resource(layer, scope, instruction)
            .is_err()
    );
    let (parent, ctx) = parents(base.clone());
    let (other, _) = parents(base);
    assert!(EffectInstance::new_with_context(other, ctx.clone()).is_err());
    let mut instance = EffectInstance::new_with_context(parent, ctx).unwrap();
    instance.program = Arc::new(foreign);
    assert!(
        instance
            .tick_frame(0.125)
            .err()
            .unwrap()
            .0
            .contains("foreign/mutated")
    );
    assert!(
        instance
            .tick_frame(0.125)
            .err()
            .unwrap()
            .0
            .contains("poisoned")
    );
}

#[test]
fn duration_one_authenticated_original_selected_receiver_call() {
    let asset = crate::test_inputs::unholy_skull();
    let program = Arc::new(EffectProgram::bind(asset.bytes()).unwrap());
    let before = times_bits(&program);
    let layer = &program.layers[0];
    let scope = layer.evolve();
    let calls: Vec<_> = scope
        .instructions
        .iter()
        .filter(|i| i.op == 0x53 && scope.functions[i.o[2] as usize].kind == FnKind::Duration)
        .collect();
    assert_eq!(calls.len(), 1);
    let instruction = calls[0];
    let external = scope
        .externals
        .iter()
        .find(|b| b.slot as u32 == instruction.o[1])
        .unwrap();
    let cache = program
        .model()
        .objects
        .iter()
        .find(|o| o.uid_is(&layer.source_uid))
        .unwrap();
    let links: Vec<_> = cache
        .links("Samplers")
        .into_iter()
        .filter_map(|u| program.model().object(u))
        .filter(|s| s.string("SamplerName") == external.name)
        .collect();
    assert_eq!(links.len(), 1);
    let node = program
        .model()
        .object(links[0].link("Sampler").unwrap())
        .unwrap();
    assert_eq!(node.kind, "CParticleNodeSamplerData_EventStream");
    let source_times = node.floats("Times");
    let resource = program
        .event_stream_resource(layer, scope, instruction)
        .unwrap();
    assert_eq!(
        resource
            .times()
            .iter()
            .map(|t| t.to_bits())
            .collect::<Vec<_>>(),
        source_times.iter().map(|t| t.to_bits()).collect::<Vec<_>>()
    );
    let expected = source_times.last().copied().unwrap_or(0.0).to_bits();
    let (parent, ctx) = parents(program.clone());
    let mut instance = EffectInstance::new_with_context(parent, ctx.clone()).unwrap();
    // Execute JUST the actual selected Duration FunctionCall through production
    // dispatch, using the same original program/layer/scope/instruction owners.
    let particle = &mut instance.pools[0].particles[0];
    let mut regs = std::mem::take(&mut particle.regs);
    let mut ext = vec![Rv::default(); layer.external_count];
    let mut scratch = vm::Scratch::default();
    let mut lights = super::super::native_host::LightPool::default();
    let scene = ctx.frame().scene();
    let (camera_position, camera_basis) = scene.view.camera();
    let host = vm::TickHost {
        source_scene_side: None,
        teleported: false,
        owner_teleporting: false,
        native_axes: false,
        no_scene_hit: false,
        scene_collider: None,
        effect_age: ctx.inputs().times.effect_age,
        effect_is_running: true,
        scene_l2w: scene.scene_l2w,
        camera_position,
        camera_basis,
    };
    let owner = vm::OwnerHost {
        scale: 1.0,
        has_owner: true,
        q: [0., 0., 0.6, 0.8],
        velocity: [2., 3., 4.],
        posed: true,
        cur: ctx.frame().owner().unwrap().current.pose,
        prev: ctx.frame().owner().unwrap().previous.pose,
        step_dt: ctx.inputs().interval_seconds,
    };
    let mut run = vm::Run {
        decals: &mut Default::default(),
        models: &mut Default::default(),
        probe_state: None,
        in_init: false,
        update_context: Default::default(),
        lane:0,
        source: None,
        context: Some(&ctx),
        payload: None,
        prog: scope,
        layer,
        regs: &mut regs,
        ext: &mut ext,
        p: particle,
        s: &mut scratch,
        host: &host,
        owner: &owner,
        lights: &mut lights,
        effect_id: 1148,
        queue: None,
    };
    funcs::call(instruction, &mut run).unwrap();
    let ret = vm::decode_reg(instruction.o[4]);
    let actual = run.regs[ret.scope as usize][ret.local as usize].l[0];
    assert_eq!(actual, expected);
    particle.regs = regs;
    assert_eq!(times_bits(&program), before);
    assert_eq!(instance.frame, 0);
    let input = serde_json::json!({"logical_path": asset.original_path(), "sha256": asset.sha256_hex()});
    let record = serde_json::json!({"source":input,"source_sha":asset.sha256_hex(),"layer":layer.id,"cache_uid":layer.source_uid,"object_slot":instruction.o[1],"external_name":external.name,"cache_sampler_uid":links[0].uid,"node_uid":node.uid,"Times_bits":source_times.iter().map(|t|t.to_bits()).collect::<Vec<_>>(),"duration_bits":actual,"whole_effect_tick":false,"GPU":false});
    println!("DURATION_ORIGINAL {record}");
    if let Ok(path) = std::env::var("PVM_DURATION_REPORT") {
        std::fs::write(path, serde_json::to_vec_pretty(&record).unwrap()).unwrap();
    }
}

#[test]
fn duration_strict_symbol_gate_before_parent_admission() {
    for symbol in ["unsupportedClass:duration_pCtxI", "duration_pCtxI", "samplerEventStream:duration_float_pCtxI", "samplerEventStream:duration"] {
        let mut program=(*fixture(&[9.,-2.])).clone();
        let kind=funcs::resolve(symbol);assert_eq!(kind,FnKind::Duration);
        // Construct this actual bound request BEFORE genuine parent admission;
        // public-program mutation detection is not the tested refusal.
        program.layers[0].init.functions[0]=FunctionBinding{symbol:symbol.into(),kind};
        let program=Arc::new(program);let (parent,ctx)=parents(program.clone());
        let mut instance=EffectInstance::new_with_context(parent.clone(),ctx.clone()).unwrap();
        let error=instance.tick_frame(0.125).err().unwrap();assert!(error.0.contains("not an actual bound duration call"),"{}",error.0);assert_eq!(instance.frame,0);
        assert!(instance.tick_frame(0.125).err().unwrap().0.contains("poisoned"));
        let mut legacy=EffectInstance::new(program,parent.config().clone()).unwrap();legacy.tick_frame(0.125).unwrap();assert_eq!(legacy.pools[0].particles[0].regs[1][0].f(0),1.0e6);
        println!("DURATION refused-before-parent-qualified symbol={symbol}: {}",error.0);
    }
    for malformed in [false,true] {
        let mut program=(*fixture(&[9.,-2.])).clone();
        if malformed {program.layers[0].init.instructions[0].o[3]=0;}
        let (parent,ctx)=parents(Arc::new(program));let mut instance=EffectInstance::new_with_context(parent,ctx).unwrap();
        if malformed {assert!(instance.tick_frame(0.125).is_err());} else {instance.tick_frame(0.125).unwrap();assert_eq!(instance.pools[0].particles[0].regs[1][0].f(0),-2.);}
    }
}

#[test]
fn cyclic_light_color_constant_binds_and_rejects_unrelated_fields() {
    let rgb = [1.0f32.to_bits(), 0.337f32.to_bits(), 0.080f32.to_bits()];
    let mut const_words = vec![1u32]; // 4-byte header before slot 0
    for i in 0..8 {
        const_words.push(rgb[i % 3]);
    }
    let build = |semantic: u32, field_name: &str, field_type: u32| {
        let model = Model {
            version: (2, 9, 5),
            revision: 8000,
            objects: vec![
                Object {
                    uid: 1,
                    kind: "CLayerCompileCache".into(),
                    fields: vec![
                        field("Fields", "link[]", &[1, 2], ""),
                        field("Renderers", "link[]", &[1, 3], ""),
                        field("ConstantData", "u8[]", &const_words, ""),
                    ],
                },
                Object {
                    uid: 2,
                    kind: "CLayerCompileCacheField".into(),
                    fields: vec![
                        field("FieldFlags", "u32", &[5], ""),
                        field("FieldConstantSlot", "u32", &[0], ""),
                        field("FieldStorageSize", "u32", &[16], ""),
                        field("FieldType", "u32", &[34], ""),
                    ],
                },
                Object {
                    uid: 3,
                    kind: "CLayerCompileCacheRenderer".into(),
                    fields: vec![field("Streams", "link[]", &[1, 4], "")],
                },
                Object {
                    uid: 4,
                    kind: "CLayerCompileCacheRendererParticleInput".into(),
                    fields: vec![
                        field("IndexInStorage", "uint", &[0], ""),
                        field("Semantic", "uint", &[semantic], ""),
                        field("AdditionalFieldName", "string", &[], field_name),
                        field("AdditionalFieldType", "int", &[field_type], ""),
                    ],
                },
            ],
        };
        stored_constant(&model, &model.objects[0], 0)
    };
    let ok_light = build(100, "Light.Color", 34).expect("Light.Color cyclic RGB must bind");
    assert_eq!(ok_light, Some([rgb[0], rgb[1], rgb[2], rgb[0]]));
    let ok_color = build(106, "Color.Color", 34).expect("Color.Color cyclic RGB must bind");
    assert_eq!(ok_color, Some([rgb[0], rgb[1], rgb[2], rgb[0]]));
    let ok_diffuse = build(100, "Diffuse.Color", 34).expect("Diffuse.Color cyclic RGB must bind");
    assert_eq!(ok_diffuse, Some([rgb[0], rgb[1], rgb[2], rgb[0]]));
    assert!(build(100, "Other.Field", 34).is_err(), "unrelated semantic/name must still fail");
    assert!(build(100, "Light.Color", 33).is_err(), "wrong field type must still fail");
}

#[test]
#[ignore = "installed cyclic color binding probe (D2R_GAME_FILES)"]
fn installed_cyclic_light_color_programs_bind() {
    let gf = d2r_assets::gamefiles::require();
    for rel in [
        "data/hd/vfx/particles/objects/characters/e_burning_pit/vfx_e_burning_pit.particles",
        "data/hd/vfx/particles/objects/characters/e_burning_bodies_1/vfx_e_burning_bodies1.particles",
        "data/hd/vfx/particles/objects/shrines_other/shrine_temple_magic_2/vfx_shrine_temple_magic_2.particles",
    ] {
        let bytes = gf.read(rel).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let prog = EffectProgram::bind(&bytes).unwrap_or_else(|e| panic!("{rel}: {}", e.0));
        assert!(!prog.layers.is_empty(), "{rel}: expected layers");
    }
}

#[test]
#[ignore = "full installed particle audit (D2R_GAME_FILES)"]
fn env_weather_camp_particles_audit() {
    let gf = d2r_assets::gamefiles::require();
    let mut paths: Vec<String> = gf
        .paths()
        .into_iter()
        .filter(|p| {
            let l = p.to_ascii_lowercase();
            l.ends_with(".particles")
                && (l.starts_with("data/hd/vfx/particles/env/")
                    || l.starts_with("data/hd/vfx/particles/items/")
                    || l.starts_with("data/hd/vfx/particles/overlays/"))
        })
        .map(str::to_owned)
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no installed particle programs found");
    println!("AUDITING {} env/items/overlays .particles", paths.len());
    let mut bind_errs = Vec::new();
    let mut unknown_types = Vec::new();
    let mut dropped_defaults = Vec::new();
    let mut cache_zero_overrode_decl = Vec::new();
    let mut sem2_named = Vec::new();
    let mut sem2_unnamed = 0usize;
    let mut unres_fns = std::collections::BTreeMap::<String, usize>::new();
    for rel in &paths {
        let bytes = gf.read_io(rel).unwrap_or_else(|e| panic!("{rel}: {e}"));
        let prog = match EffectProgram::bind(&bytes) {
            Ok(p) => p,
            Err(e) => {
                bind_errs.push((rel.clone(), e.0));
                continue;
            }
        };
        for f in &prog.unresolved_functions {
            *unres_fns.entry(f.clone()).or_default() += 1;
        }
        let is_weather = rel.to_ascii_lowercase().contains("/weather/");
        if is_weather {
            println!("WEATHER FILE: {rel} layers={} unres={:?} stubs={:?}", prog.layers.len(), prog.unresolved_functions, prog.reference_stubs);
        }
        // Check all CParticleAttributeDeclaration objects
        let mut decls = std::collections::BTreeMap::<String, (u32, String, Vec<u8>)>::new();
        for o in &prog.model().objects {
            if o.kind != "CParticleAttributeDeclaration" {
                continue;
            }
            let ty = o.field("ExportedType").and_then(|f| f.bytes.get(..4)).map(|b| u32::from_le_bytes(b.try_into().unwrap())).unwrap_or(0);
            let name = o.string("ExportedName").to_string();
            let def_field = o.fields.iter().find(|f| f.name.starts_with("DefaultValue"));
            if is_weather {
                println!("  WEATHER DECL: name={name} ty={ty} def={:?}", def_field.map(|f| (f.name, &f.bytes)));
            }
            if !(1..=4).contains(&ty) && !(25..=28).contains(&ty) && !(31..=34).contains(&ty) {
                unknown_types.push((rel.clone(), name.clone(), ty, def_field.map(|f| f.name.to_string())));
            }
            if let Some(df) = def_field {
                if df.bytes.iter().any(|&b| b != 0) {
                    decls.insert(format!("__a_{name}"), (ty, df.name.to_string(), df.bytes.to_vec()));
                }
            }
        }
        for lp in &prog.layers {
            let cache = prog.model().objects.iter().find(|o| o.uid_is(&lp.source_uid)).unwrap();
            for uid in cache.links("Attribs") {
                let Some(a) = prog.model().object(uid) else { continue };
                let Some(nf) = a.field("AttrName") else { continue };
                if lp.binding(&nf.string).is_none() {
                    continue;
                }
                if let Some((dty, dfname, dbytes)) = decls.get(nf.string.as_str()) {
                    let bound_v = lp.attribute_defaults.iter().find(|d| d.0 == nf.string.as_str()).map(|d| d.1).unwrap_or([0; 4]);
                    if bound_v == [0; 4] {
                        let has_f4 = a.field("AttrDefaultValueF4").map(|f| f.bytes.to_vec());
                        let has_i4 = a.field("AttrDefaultValueI4").map(|f| f.bytes.to_vec());
                        if has_f4.as_ref().is_some_and(|b| b.len() >= 16 && b.iter().all(|&x| x == 0)) {
                            cache_zero_overrode_decl.push((rel.clone(), lp.id, nf.string.as_str().to_owned(), *dty, dfname.clone(), dbytes.clone()));
                        } else {
                            dropped_defaults.push((rel.clone(), lp.id, nf.string.as_str().to_owned(), *dty, dfname.clone(), has_f4.is_some(), has_i4.is_some()));
                        }
                    }
                }
            }
            for (ri, r) in lp.renderers.iter().enumerate() {
                for inp in &r.inputs {
                    if inp.semantic == 2 || inp.name.contains("Enabled") {
                        if inp.name.is_empty() && inp.semantic == 2 {
                            sem2_unnamed += 1;
                        } else {
                            sem2_named.push((rel.clone(), lp.id, ri, inp.semantic, inp.name.clone()));
                        }
                    }
                }
            }
        }
    }
    println!("bind_errs ({}):", bind_errs.len());
    for e in &bind_errs { println!("  BIND_ERR: {} -> {}", e.0, e.1); }
    println!("unresolved_functions: {:?}", unres_fns);
    println!("unknown_types ({}): {:?}", unknown_types.len(), &unknown_types[..unknown_types.len().min(20)]);
    println!("dropped_defaults ({}):", dropped_defaults.len());
    for d in &dropped_defaults { println!("  DROPPED: {:?}", d); }
    println!("cache_zero_overrode_decl ({}):", cache_zero_overrode_decl.len());
    for d in &cache_zero_overrode_decl { println!("  CACHE_ZERO: {:?}", d); }
    println!("sem2_unnamed={sem2_unnamed}, sem2_named ({}): {:?}", sem2_named.len(), &sem2_named[..sem2_named.len().min(20)]);
}
