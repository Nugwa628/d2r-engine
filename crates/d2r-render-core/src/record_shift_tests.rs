use super::*;

const TRANSLATED_WGSL: &str = r#"
@group(2) @binding(0)
var<storage, read_write> u0_: array<u32>;
@group(2) @binding(1)
var<storage, read_write> u1_: array<atomic<u32>>;

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) SV_DispatchThreadID0_: vec3<u32>) {
    var r0_: vec4<u32>;
    var r1_: vec4<u32>;
    var r2_: vec4<u32>;
    var vThreadID: vec4<u32>;
    var old: u32;

    vThreadID.x = SV_DispatchThreadID0_.x;
    vThreadID.y = SV_DispatchThreadID0_.y;
    vThreadID.z = SV_DispatchThreadID0_.z;
    let _e9 = vThreadID;
    let _e12 = bitcast<vec2<u32>>(vec2<f32>(_e9.xy));
    r0_.x = _e12.x;
    r0_.y = _e12.y;
    let _e19 = r0_;
    let _e29 = bitcast<vec2<u32>>(fma(bitcast<vec2<f32>>(_e19.xy), vec2<f32>(0.15625f, 0.15625f), vec2<f32>(11000f, 12000f)));
    r0_.x = _e29.x;
    r0_.y = _e29.y;
    let _e37 = vec2<u32>(1069547520u, 1075838976u);
    r0_.z = _e37.x;
    r0_.w = _e37.y;
    let _e46 = (4u >> 2u);
    old = 0u;
    if (_e46 < arrayLength((&u1_))) {
        let _e53 = atomicAdd((&u1_[_e46]), 1u);
        old = _e53;
    }
    let _e56 = old;
    r1_.x = _e56;
    let _e62 = r1_;
    let _e68 = (((_e62.x * 160u) + 0u) >> 2u);
    let _e70 = r0_;
    let _e71 = _e70.xyzw;
    let _e73 = (_e68 + 0u);
    if (_e73 < arrayLength((&u0_))) {
        u0_[_e73] = _e71.x;
    }
    let _e79 = (_e68 + 1u);
    if (_e79 < arrayLength((&u0_))) {
        u0_[_e79] = _e71.y;
    }
    let _e85 = (_e68 + 2u);
    if (_e85 < arrayLength((&u0_))) {
        u0_[_e85] = _e71.z;
    }
    let _e91 = (_e68 + 3u);
    if (_e91 < arrayLength((&u0_))) {
        u0_[_e91] = _e71.w;
    }
    let _e99 = r1_;
    let _e105 = (((_e99.x * 160u) + 64u) >> 2u);
    let _e107 = r0_;
    let _e108 = _e107.xyz;
    let _e110 = (_e105 + 0u);
    if (_e110 < arrayLength((&u0_))) {
        u0_[_e110] = _e108.x;
    }
    let _e116 = (_e105 + 1u);
    if (_e116 < arrayLength((&u0_))) {
        u0_[_e116] = _e108.y;
    }
    let _e122 = (_e105 + 2u);
    if (_e122 < arrayLength((&u0_))) {
        u0_[_e122] = _e108.z;
    }
    return;
}
"#;

fn program(stride: u32, stores: &[(u32, u32)]) -> String {
    let mut body = String::new();
    for (i, (byte, words)) in stores.iter().enumerate() {
        body += &format!("let b{i} = (((r1_.x * {stride}u) + {byte}u) >> 2u);\nlet v{i} = r0_;\n");
        for w in 0..*words {
            body += &format!(
                "let i{i}_{w} = (b{i} + {w}u);\nif (i{i}_{w} < arrayLength((&u0_))) {{ u0_[i{i}_{w}] = v{i}[{w}]; }}\n"
            );
        }
    }
    format!(
        "@group(2) @binding(0) var<storage, read_write> u0_: array<u32>;
@group(2) @binding(1) var<storage, read_write> u1_: array<atomic<u32>>;
@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) SV_DispatchThreadID0_: vec3<u32>) {{
    var r0_: vec4<u32>;
    var r1_: vec4<u32>;
    let p = bitcast<vec2<u32>>(fma(vec2<f32>(SV_DispatchThreadID0_.xy), vec2<f32>(0.15625f, 0.15625f), vec2<f32>(11000f, 12000f)));
    r0_ = vec4<u32>(p.x, 0u, p.y, 0u);
    let old = atomicAdd((&u1_[1]), 1u);
    r1_.x = old;
    {body}
}}"
    )
}

const GRASS_STORES: &[(u32, u32)] = &[(0, 4), (16, 4), (32, 4), (64, 3), (76, 1)];

fn hlsl(m: &Module) -> String {
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(m)
    .expect("the rewritten program is valid");
    let mut out = String::new();
    naga::back::hlsl::Writer::new(
        &mut out,
        &naga::back::hlsl::Options::default(),
        &naga::back::hlsl::PipelineOptions::default(),
    )
    .write(m, &info, None)
    .unwrap();
    out
}

#[test]
fn only_position_words_are_moved_and_program_stays_valid() {
    for (stride, stores, positions) in [
        (160, GRASS_STORES, &GRASS),
        (32, &[(0u32, 4u32), (16, 4)][..], &CLUTTER),
    ] {
        let text = program(stride, stores);
        let before = naga::front::wgsl::parse_str(&text).unwrap();
        let after = shift_stores(&text, positions).unwrap();
        hlsl(&after);
        let subtractions = |m: &Module| {
            m.entry_points[0]
                .function
                .expressions
                .iter()
                .filter(|(_, e)| matches!(e, E::Binary { op: Op::Subtract, .. }))
                .count()
        };
        assert_eq!(subtractions(&before), 0);
        assert_eq!(subtractions(&after), positions.x.len() + positions.z.len());
        let old: Vec<String> =
            before.entry_points[0].function.expressions.iter().map(|(_, e)| format!("{e:?}")).collect();
        let new: Vec<String> =
            after.entry_points[0].function.expressions.iter().map(|(_, e)| format!("{e:?}")).collect();
        assert_eq!(new[..old.len()], old[..]);
    }
}

#[test]
fn x_words_take_x_offset_and_z_words_take_z_offset() {
    let m = shift_stores(&program(160, GRASS_STORES), &GRASS).unwrap();
    let f = &m.entry_points[0].function;
    let mut moved = std::collections::BTreeMap::new();
    let mut plain = std::collections::BTreeSet::new();
    fn walk(b: &Block, each: &mut impl FnMut(&S)) {
        for s in b {
            each(s);
            if let S::If { accept, reject, .. } = s {
                walk(accept, each);
                walk(reject, each);
            }
        }
    }
    walk(&f.body, &mut |s| {
        let S::Store { pointer, value } = s else { return };
        let E::Access { index, base } = f.expressions[*pointer] else { return };
        if !matches!(f.expressions[base], E::GlobalVariable(_)) {
            return;
        }
        let word = remainder(f, index, 40).unwrap();
        let axis = (|| {
            let E::Bitcast { expr, .. } = f.expressions[*value] else { return None };
            let E::Binary { op: Op::Subtract, left, right } = f.expressions[expr] else {
                return None;
            };
            let E::Bitcast { expr: bits, .. } = f.expressions[left] else { return None };
            assert!(matches!(f.expressions[bits], E::Binary { op: Op::ExclusiveOr, .. }));
            let E::Bitcast { expr: d, .. } = f.expressions[right] else { return None };
            let E::Load { pointer } = f.expressions[d] else { return None };
            let E::AccessIndex { index, .. } = f.expressions[pointer] else { return None };
            Some(index)
        })();
        match axis {
            Some(a) => assert!(moved.insert(word, a).is_none()),
            None => assert!(plain.insert(word)),
        }
    });
    assert_eq!(moved.into_iter().collect::<Vec<_>>(), [(0, 1), (2, 2), (4, 1), (6, 2), (16, 1), (18, 2)]);
    assert_eq!(plain.into_iter().collect::<Vec<_>>(), [1, 3, 5, 7, 8, 9, 10, 11, 17, 19]);
    let p = params([10640., -30.], [1151, 1151]);
    assert_eq!(p[0..4], [0; 4]);
    assert_eq!((&p[4..8], &p[8..12]), (&10640f32.to_le_bytes()[..], &(-30f32).to_le_bytes()[..]));
}

#[test]
fn unsupported_program_shapes_are_refused() {
    let good = program(160, GRASS_STORES);
    for bad in [
        program(160, &[(0, 4), (16, 4)]),
        program(156, GRASS_STORES),
        good.replace("(b3 + 0u)", "(b3 + r1_.y)"),
        good.replace("r1_.x = old;", "r1_.x = old; r0_.y = u0_[old];"),
        good.replace("@group(2) @binding(0)", "@group(2) @binding(5)"),
        good.replace("@group(2) @binding(1)", "@group(2) @binding(2)"),
        "not a program".into(),
    ] {
        assert!(shift_stores(&bad, &GRASS).is_err(), "{bad}");
    }
    assert!(shift_stores(&good, &GRASS).is_ok());
}

#[test]
fn translated_wgsl_is_understood() {
    let positions = Positions { record_words: 40, x: &[0, 16], z: &[2, 18] };
    let m = shift_stores(TRANSLATED_WGSL, &positions).unwrap();
    assert!(hlsl(&m).contains("record_shift_params"));
    assert_eq!(
        m.entry_points[0]
            .function
            .expressions
            .iter()
            .filter(|(_, e)| matches!(e, E::Binary { op: Op::Subtract, .. }))
            .count(),
        4
    );
    assert_eq!(shift_stores(TRANSLATED_WGSL, &GRASS).unwrap_err(), "no store of record word 4");
}

#[test]
fn opposite_thread_order_runs_every_thread_once() {
    let mut m = shift_stores(&program(160, GRASS_STORES), &GRASS).unwrap();
    let program_before = m.entry_points[0].function.clone();
    reverse_threads(&mut m).unwrap();
    let text = hlsl(&m);
    let (_, moved) = m.functions.iter().last().unwrap();
    assert_eq!(
        format!("{:?}{:?}", moved.expressions, moved.body),
        format!("{:?}{:?}", program_before.expressions, program_before.body)
    );
    assert_eq!(m.entry_points[0].workgroup_size, [8, 8, 1]);
    assert_eq!(text.matches("placement_thread_body(").count(), 2, "{text}");
    let last = [144 * 8 - 1, 144 * 8 - 1];
    let w = u32::from_le_bytes(params([0.; 2], last)[12..].try_into().unwrap());
    for (side, last) in [w & 0xffff, w >> 16].into_iter().zip(last) {
        assert_eq!(
            (0..=last).map(|id| side - id).collect::<std::collections::BTreeSet<_>>(),
            (0..=last).collect()
        );
    }
}

#[test]
fn program_using_workgroup_id_keeps_thread_order() {
    let text = program(160, GRASS_STORES)
        .replace("vec3<u32>) {", "vec3<u32>, @builtin(workgroup_id) g: vec3<u32>) {");
    let mut m = shift_stores(&text, &GRASS).unwrap();
    let before = hlsl(&m);
    assert!(reverse_threads(&mut m).is_err());
    assert_eq!(hlsl(&m), before);
}

#[test]
fn higher_placement_thread_is_nearer_to_camera() {
    let forward = crate::camera::pose([500., 0., 500.], 40.).forward();
    assert!(forward[0] < -0.1 && forward[2] < -0.1, "{forward:?}");
}
