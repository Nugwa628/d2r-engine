//! Precise DXBC `lt` receipt -> producer -> carrier -> import -> consumer.
//!
//! Numerical reference: Microsoft Learn "lt (sm4 - asm)": "performs the float comparison
//! (src0 < src1) for each component"; true gives 0xFFFFFFFF, otherwise 0x00000000;
//! "Denorms are flushed before comparison; original source registers are untouched";
//! "+0 equals -0"; "Comparison with NaN returns false". D3D11.3 Functional Specification
//! section 3.1.3, item 1 ("Comparisons ignore the sign of 0"; LT with a NaN operand returns FALSE) and
//! item 2 (denorms flushed to sign-preserved zero on input of float math).
//! These are CPU tests of the documented contract and of the actual lifted IR only.
//! No GPU/DXC/Vulkan result is claimed.
use crate::precision_carrier::prepare_spirv;
use iridia::precision::ProducerRole;
use iridia_naga as ir;

mod nan_self_compare;

// ---------------------------------------------------------------- numerical reference

/// Independent reference: flush denormals (any sign: +0 and -0 compare equal), NaN false,
/// otherwise the exact real-number order (f64 holds every f32 exactly).
fn d3d_lt(a: u32, b: u32) -> u32 {
    let (x, y) = (f32::from_bits(a), f32::from_bits(b));
    if x.is_nan() || y.is_nan() {
        return 0;
    }
    let v = |z: f32| if z.is_subnormal() { 0.0f64 } else { z as f64 };
    if v(x) < v(y) { u32::MAX } else { 0 }
}
/// The admitted lowering as bit operations: integer flush to the zero of the same sign, ordered
/// IEEE `<`, D3D mask. Mirrors the IR built by the lifter (also checked on the IR below).
fn flush(bits: u32) -> u32 {
    if bits & 0x7f80_0000 == 0 { bits & 0x8000_0000 } else { bits }
}
fn lowered_lt(a: u32, b: u32) -> u32 {
    if f32::from_bits(flush(a)) < f32::from_bits(flush(b)) { u32::MAX } else { 0 }
}

fn specials() -> Vec<u32> {
    let mut v = vec![
        0x0000_0000, 0x8000_0000, // +-0
        0x0000_0001, 0x8000_0001, // smallest denormals
        0x0040_0000, 0x8040_0000, // mid denormals
        0x007f_ffff, 0x807f_ffff, // largest denormals
        0x0080_0000, 0x8080_0000, // smallest normals
        0x0080_0001, 0x8080_0001,
        0x3f80_0000, 0xbf80_0000, // +-1
        0x3f80_0001, 0xbf7f_ffff,
        0x7f7f_ffff, 0xff7f_ffff, // +-max
        0x7f80_0000, 0xff80_0000, // +-inf
        0x7fc0_0000, 0xffc0_0000, 0x7f80_0001, 0xff80_0001, 0x7fff_ffff, // NaNs (quiet/signaling)
    ];
    v.sort();
    v.dedup();
    v
}

#[test]
fn compare_documented_semantics() {
    let t = |a: f32, b: f32| d3d_lt(a.to_bits(), b.to_bits());
    assert_eq!(t(-1.5, 2.5), u32::MAX);
    assert_eq!(t(2.5, -1.5), 0);
    assert_eq!(t(1.0, 1.0), 0);
    // +0 equals -0.
    assert_eq!(t(-0.0, 0.0), 0);
    assert_eq!(t(0.0, -0.0), 0);
    // NaN compares false on either side.
    for nan in [0x7fc0_0000u32, 0xffc0_0000, 0x7f80_0001, 0xff80_0001] {
        for x in specials() {
            assert_eq!(d3d_lt(nan, x), 0);
            assert_eq!(d3d_lt(x, nan), 0);
            assert_eq!(lowered_lt(nan, x), 0);
            assert_eq!(lowered_lt(x, nan), 0);
        }
    }
    // Infinities order normally.
    assert_eq!(t(f32::NEG_INFINITY, f32::MIN), u32::MAX);
    assert_eq!(t(f32::MAX, f32::INFINITY), u32::MAX);
    assert_eq!(t(f32::INFINITY, f32::INFINITY), 0);
    // Denormals are flushed before comparison: -denorm < +0 is false, +0 < +denorm is false,
    // -denorm < +denorm is false; plain IEEE (no flush) says true for all three.
    for (a, b) in [(0x8000_0001u32, 0u32), (0, 1), (0x8000_0001, 1), (0x807f_ffff, 0x007f_ffff)] {
        assert_eq!(d3d_lt(a, b), 0);
        assert_eq!(lowered_lt(a, b), 0);
        assert!(f32::from_bits(a) < f32::from_bits(b), "IEEE without flush differs");
    }
    // A denormal still orders against normals.
    assert_eq!(d3d_lt(0x8000_0001, 0x0080_0000), u32::MAX);
    assert_eq!(d3d_lt(0x0080_0000, 0x0000_0001), 0);
    assert_eq!(d3d_lt(0x8080_0000, 0x8000_0001), u32::MAX);
}

#[test]
fn compare_lowering_matches_reference_on_specials_all_denormals_and_a_sweep() {
    let s = specials();
    for &a in &s {
        for &b in &s {
            assert_eq!(lowered_lt(a, b), d3d_lt(a, b), "{a:#x} < {b:#x}");
        }
    }
    // The flush maps exactly the denormals to signed zero and leaves every other pattern.
    let mut diverge_without_flush = 0u64;
    for m in 1u32..=0x007f_ffff {
        for sign in [0u32, 0x8000_0000] {
            let d = sign | m;
            assert_eq!(flush(d), sign);
            for z in [0u32, 0x8000_0000, 0x0080_0000, 0x8080_0000, 0x7f80_0000, 0xff80_0000, 0x7fc0_0000] {
                assert_eq!(lowered_lt(d, z), d3d_lt(d, z), "{d:#x} < {z:#x}");
                assert_eq!(lowered_lt(z, d), d3d_lt(z, d), "{z:#x} < {d:#x}");
            }
            if (f32::from_bits(d) < 0.0) != (d3d_lt(d, 0) != 0) {
                diverge_without_flush += 1;
            }
        }
    }
    // IEEE without the flush differs exactly on every negative denormal against +0.
    assert_eq!(diverge_without_flush, 0x007f_ffff);
    for e in 1u32..=255 {
        for m in [0u32, 1, 0x0040_0000, 0x007f_ffff] {
            for sign in [0u32, 0x8000_0000] {
                let b = sign | (e << 23) | m;
                assert_eq!(flush(b), b);
            }
        }
    }
    // Fixed pseudo-random pairs over every exponent class.
    let mut seed = 0x8650_0001u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    for _ in 0..2_000_000 {
        let (a, b) = (next(), next());
        // Bias half the pairs to equal exponents to exercise close values.
        let b = if a & 1 == 0 { (b & 0x807f_ffff) | (a & 0x7f80_0000) } else { b };
        assert_eq!(lowered_lt(a, b), d3d_lt(a, b), "{a:#x} < {b:#x}");
    }
}

// ---------------------------------------------------------------- synthetic DXBC

const LT: u32 = 49;
const ADD: u32 = 0;
fn op(opcode: u32, len: u32, precise: u32, saturate: bool) -> u32 {
    opcode | (u32::from(saturate) << 13) | (precise << 19) | (len << 24)
}
const R0_ZW: u32 = 0x0010_00c2;
const R0_XXXY: u32 = 0x0010_0406;
const R0_YYYX: u32 = 0x0010_0156;
const R0_XY: u32 = 0x0010_0032;
const R0_XYXX: u32 = 0x0010_0046;
const IMM4: u32 = 0x0000_4002;

fn container(body: &[u32], flags: bool) -> Vec<u8> {
    let mut w: Vec<u32> = vec![0x50050, 0];
    if flags {
        w.push(0x0100086a); // dcl_globalFlags refactoringAllowed
    }
    w.extend([0x02000068, 1, 0x0400009b, 1, 1, 1]);
    // mov r0.xyzw, l(-1.5, 2.5, -0.0, 3.0): ordinary producer of the compare inputs.
    w.extend([0x08000036, 0x0010_00f2, 0, IMM4, 0xbfc0_0000, 0x4020_0000, 0x8000_0000, 0x4040_0000]);
    w.extend(body);
    w.push(0x0100003e);
    w[1] = w.len() as u32;
    let bytes: Vec<u8> = w.iter().flat_map(|w| w.to_le_bytes()).collect();
    let chunks = [
        (*b"ISGN", vec![0, 0, 0, 0, 8, 0, 0, 0]),
        (*b"OSGN", vec![0, 0, 0, 0, 8, 0, 0, 0]),
        (*b"SHEX", bytes),
    ];
    let mut b = b"DXBC".to_vec();
    b.extend([0; 16]);
    let len = 44 + chunks.iter().map(|(_, b)| 8 + b.len()).sum::<usize>();
    for x in [1, len as u32, 3] {
        b.extend(x.to_le_bytes())
    }
    let mut at = 44u32;
    for (_, c) in &chunks {
        b.extend(at.to_le_bytes());
        at += 8 + c.len() as u32;
    }
    for (tag, c) in chunks {
        b.extend(tag);
        b.extend((c.len() as u32).to_le_bytes());
        b.extend(c)
    }
    b
}
/// lt [precise(zw)] r0.zw, r0.xxxy, r0.yyyx ; add [precise(xy)] r0.xy, r0.xyxx, r0.xyxx
fn precise_body() -> Vec<u32> {
    vec![
        op(LT, 7, 12, false), R0_ZW, 0, R0_XXXY, 0, R0_YYYX, 0,
        op(ADD, 7, 3, false), R0_XY, 0, R0_XYXX, 0, R0_XYXX, 0,
    ]
}
fn refusal(body: &[u32], flags: bool) -> &'static str {
    match iridia_dxbc::precision_inventory(&container(body, flags)).unwrap() {
        Ok(_) => "admitted",
        Err(d) => d.reason,
    }
}

/// Evaluate the lifted IR subset of the lowering on CPU: literals, splats, bitcasts, And,
/// Equal, Less (f32 ordered), Select. `inputs` substitutes the flushed values' sources.
fn eval(
    f: &ir::Function,
    h: ir::Handle<ir::Expression>,
    inputs: &[(ir::Handle<ir::Expression>, Vec<u32>)],
) -> Vec<u32> {
    if let Some((_, v)) = inputs.iter().find(|(x, _)| *x == h) {
        return v.clone();
    }
    let zip = |a: Vec<u32>, b: Vec<u32>, g: &dyn Fn(u32, u32) -> u32| -> Vec<u32> {
        let n = a.len().max(b.len());
        (0..n).map(|i| g(a[i % a.len()], b[i % b.len()])).collect()
    };
    match f.expressions[h] {
        ir::Expression::Literal(ir::Literal::U32(v)) => vec![v],
        ir::Expression::Splat { size, value } => vec![eval(f, value, inputs)[0]; size as usize],
        ir::Expression::As { expr, convert: None, .. } => eval(f, expr, inputs),
        ir::Expression::Binary { op, left, right } => {
            let (a, b) = (eval(f, left, inputs), eval(f, right, inputs));
            match op {
                ir::BinaryOperator::And => zip(a, b, &|x, y| x & y),
                ir::BinaryOperator::Equal => zip(a, b, &|x, y| u32::from(x == y)),
                ir::BinaryOperator::Less => {
                    zip(a, b, &|x, y| u32::from(f32::from_bits(x) < f32::from_bits(y)))
                }
                _ => panic!("unexpected op {op:?}"),
            }
        }
        ir::Expression::Select { condition, accept, reject } => {
            let (c, a, r) = (eval(f, condition, inputs), eval(f, accept, inputs), eval(f, reject, inputs));
            let n = c.len().max(a.len()).max(r.len());
            (0..n)
                .map(|i| if c[i % c.len()] != 0 { a[i % a.len()] } else { r[i % r.len()] })
                .collect()
        }
        ref e => panic!("unexpected expression {e:?}"),
    }
}

#[test]
fn compare_lifted_ir_evaluates_to_the_d3d_mask() {
    let p = iridia_dxbc::lift(&container(&precise_body(), true)).unwrap();
    let b = p
        .precision
        .bindings()
        .iter()
        .find(|b| b.role == ProducerRole::CompareLess)
        .unwrap();
    let f = &p.module.entry_points[0].function;
    let sources: Vec<_> = b
        .operands
        .iter()
        .map(|o| iridia::precision::flushed_input(f, o.expression).unwrap())
        .collect();
    let mask = f
        .expressions
        .iter()
        .find(|(_, e)| matches!(e, ir::Expression::Select { condition, .. } if *condition == b.producer.expression))
        .map(|(h, _)| h)
        .unwrap();
    let s = specials();
    for &a in &s {
        for &c in &s {
            for &d in &[0x8000_0001u32, 0x3f80_0000] {
                // Two lanes: (a < c) and (d < a), each through the actual IR.
                let got = eval(f, mask, &[(sources[0], vec![a, d]), (sources[1], vec![c, a])]);
                assert_eq!(got, vec![d3d_lt(a, c), d3d_lt(d, a)], "{a:#x} {c:#x} {d:#x}");
            }
        }
    }
}

#[test]
fn compare_receipt_and_producer_preserve_control() {
    let p = iridia_dxbc::lift(&container(&precise_body(), true)).unwrap();
    let less: Vec<_> = p
        .precision
        .bindings()
        .iter()
        .filter(|b| b.role == ProducerRole::CompareLess)
        .collect();
    assert_eq!(less.len(), 1);
    let b = less[0];
    assert!(b.controlled);
    assert_eq!(b.original_lanes, [2, 3]);
    assert_eq!(b.packed_positions, [0, 1]);
    assert_eq!(b.width.get(), 2);
    assert_eq!(b.control(), Some(ir::ArithmeticControl::LessF32NoRefactoringV1));
    let f = &p.module.entry_points[0].function;
    assert!(matches!(
        f.expressions[b.producer.expression],
        ir::Expression::Binary { op: ir::BinaryOperator::Less, .. }
    ));
    assert_eq!(
        f.expression_controls.get(&b.producer.expression),
        Some(&ir::ArithmeticControl::LessF32NoRefactoringV1)
    );
    // The flush itself is integer-only and uncontrolled.
    for o in &b.operands {
        assert!(iridia::precision::flushed_input(f, o.expression).is_some());
        assert!(f.expression_controls.get(&o.expression).is_none());
    }
    p.precision.validate(&p.module, p.provenance.source_hash.as_deref()).unwrap();
    let reseal = |m: &ir::Module| {
        let mut r = iridia::precision::PrecisionReceipt::new(p.precision.records().to_vec());
        for w in p.precision.visited() {
            r.visit(*w)
        }
        for b in p.precision.bindings() {
            r.bind(b.clone())
        }
        r.seal_initial(m, p.provenance.source_hash.as_deref())
    };
    // Dropping the control.
    let mut dropped = p.module.clone();
    dropped.entry_points[0].function.expression_controls.shift_remove(&b.producer.expression);
    assert_eq!(
        p.precision.validate(&dropped, p.provenance.source_hash.as_deref()).unwrap_err(),
        "PreciseStaleModuleIdentity"
    );
    assert_eq!(reseal(&dropped).unwrap_err(), "PreciseProducerMismatch");
    // Substituting the control is invalid IR and refused by the receipt.
    let mut swapped = p.module.clone();
    swapped.entry_points[0]
        .function
        .expression_controls
        .insert(b.producer.expression, ir::ArithmeticControl::NoContraction);
    assert!(reseal(&swapped).is_err());
    assert!(ir::valid::Validator::new(ir::valid::ValidationFlags::all(), ir::valid::Capabilities::all())
        .validate(&swapped)
        .is_err());
    // Tampering with the flush constant, the flush shape or the mask is refused.
    let find_lit = |m: &ir::Module, v: u32| {
        m.entry_points[0]
            .function
            .expressions
            .iter()
            .filter(|(_, e)| matches!(e, ir::Expression::Literal(ir::Literal::U32(x)) if *x == v))
            .map(|(h, _)| h)
            .collect::<Vec<_>>()
    };
    for (old, new) in [(0x7f80_0000u32, 0x7f00_0000u32), (0x8000_0000, 0), (u32::MAX, 1)] {
        let mut m = p.module.clone();
        let hs = find_lit(&m, old);
        assert!(!hs.is_empty());
        for h in hs {
            m.entry_points[0].function.expressions[h] = ir::Expression::Literal(ir::Literal::U32(new));
        }
        assert_eq!(reseal(&m).unwrap_err(), "PreciseProducerMismatch", "{old:#x}");
    }
    // Replacing a flushed operand by its unflushed source is refused.
    let mut m = p.module.clone();
    let fx = &mut m.entry_points[0].function;
    let src = iridia::precision::flushed_input(fx, b.operands[0].expression).unwrap();
    let ir::Expression::Binary { right, .. } = fx.expressions[b.producer.expression] else { unreachable!() };
    fx.expressions[b.producer.expression] = ir::Expression::Binary { op: ir::BinaryOperator::Less, left: src, right };
    assert!(reseal(&m).is_err());
}

#[test]
fn compare_ordinary_lt_stays_uncontrolled() {
    let body = [op(LT, 7, 0, false), R0_ZW, 0, R0_XXXY, 0, R0_YYYX, 0];
    let p = iridia_dxbc::lift(&container(&body, true)).unwrap();
    assert!(p.precision.bindings().iter().all(|b| b.role != ProducerRole::CompareLess));
    let f = &p.module.entry_points[0].function;
    assert!(f.expressions.iter().any(|(_, e)| matches!(e, ir::Expression::Binary { op: ir::BinaryOperator::Less, .. })));
    assert!(f.expression_controls.is_empty());
}

#[test]
fn compare_refuses_what_it_cannot_preserve() {
    assert_eq!(refusal(&precise_body(), true), "admitted");
    // Partially precise write mask.
    assert_eq!(
        refusal(&[op(LT, 7, 4, false), R0_ZW, 0, R0_XXXY, 0, R0_YYYX, 0], true),
        "PreciseLessPartialPrecisionUnsupported"
    );
    // Saturate bit.
    assert_eq!(
        refusal(&[op(LT, 7, 12, true), R0_ZW, 0, R0_XXXY, 0, R0_YYYX, 0], true),
        "PreciseLessModifierOrControlUnsupported"
    );
    // -src, |src|, -|src| and minimum precision on either source (extended operand token).
    for ext in [0x41u32, 0x81, 0xc1, 0x4001] {
        assert_eq!(
            refusal(&[op(LT, 8, 12, false), R0_ZW, 0, R0_XXXY | 0x8000_0000, ext, 0, R0_YYYX, 0], true),
            "PreciseLessModifierOrControlUnsupported"
        );
        assert_eq!(
            refusal(&[op(LT, 8, 12, false), R0_ZW, 0, R0_XXXY, 0, R0_YYYX | 0x8000_0000, ext, 0], true),
            "PreciseLessModifierOrControlUnsupported"
        );
    }
    // Immediate source: not in the admitted domain.
    assert_eq!(
        refusal(&[op(LT, 10, 12, false), R0_ZW, 0, R0_XXXY, 0, IMM4, 0, 0, 0, 0], true),
        "PreciseLessInputDomainUnsupported"
    );
    // Precise without refactoringAllowed remains the existing global refusal.
    assert_eq!(refusal(&precise_body(), false), "PreciseWithoutRefactoringAllowed");
}

#[test]
fn compare_naga_validation_binds_control_to_f32_less_only() {
    let p = iridia_dxbc::lift(&container(&precise_body(), true)).unwrap();
    let v = || ir::valid::Validator::new(ir::valid::ValidationFlags::all(), ir::valid::Capabilities::all());
    v().validate(&p.module).unwrap();
    let add = p.module.entry_points[0]
        .function
        .expression_controls
        .iter()
        .find(|(_, c)| **c == ir::ArithmeticControl::NoContraction)
        .map(|(h, _)| *h)
        .unwrap();
    // On an add: invalid.
    let mut m = p.module.clone();
    m.entry_points[0].function.expression_controls.insert(add, ir::ArithmeticControl::LessF32NoRefactoringV1);
    assert!(v().validate(&m).is_err());
    // On an integer Less (the flush's Equal is not Less; build a u32 Less in place of it).
    let mut m = p.module.clone();
    let fm = &mut m.entry_points[0].function;
    let eq = fm
        .expressions
        .iter()
        .find(|(_, e)| matches!(e, ir::Expression::Binary { op: ir::BinaryOperator::Equal, .. }))
        .map(|(h, _)| h)
        .unwrap();
    let ir::Expression::Binary { left, right, .. } = fm.expressions[eq] else { unreachable!() };
    fm.expressions[eq] = ir::Expression::Binary { op: ir::BinaryOperator::Less, left, right };
    fm.expression_controls.insert(eq, ir::ArithmeticControl::LessF32NoRefactoringV1);
    assert!(v().validate(&m).is_err());
}

// ---------------------------------------------------------------- carrier, import, consumer

fn prepared() -> crate::precision_carrier::PreparedSpirv {
    let p = iridia_dxbc::lift(&container(&precise_body(), true)).unwrap();
    prepare_spirv(&p, &Default::default()).unwrap()
}

#[test]
fn compare_carrier_and_import_join() {
    let a = prepared();
    let j = a.ordered_less();
    assert_eq!(j.len(), 1);
    let j = &j[0];
    assert_eq!(j.opcode, 184);
    assert_eq!(j.original_lanes, [2, 3]);
    assert_eq!(j.control, naga::ArithmeticControl::LessF32NoRefactoringV1);
    let w = a.words();
    // OpCapability FloatControls2 and OpDecorate %less FPFastMathMode None.
    assert!(w.windows(2).any(|x| x == [(2 << 16) | 17, 6029]));
    assert!(w.windows(4).any(|x| x == [(4 << 16) | 71, j.result_id, 40, 0]));
    // The decorated instruction is an OpFOrdLessThan on the joined operand ids.
    assert!(w.windows(5).any(|x| x[0] == (5 << 16) | 184 && x[2] == j.result_id && x[3] == j.operands[0].0 && x[4] == j.operands[1].0));
    // R2 (FC2 module): exactly one strict FPFastMathMode 0 (the compare), the precise add
    // carries FPFastMathMode 0x7 instead of NoContraction, and the f32 FPFastMathDefault is declared.
    // R3: plus the two strict asfloat(flushed) operand bitcasts of the compare.
    assert_eq!(w.windows(4).filter(|x| x[0] == (4 << 16) | 71 && x[2] == 40 && x[3] == 0).count(), 3);
    assert_eq!(w.windows(4).filter(|x| x[0] == (4 << 16) | 71 && x[2] == 40 && x[3] == 7).count(), 1);
    assert!(!w.windows(3).any(|x| x[0] == (3 << 16) | 71 && x[2] == 42));
    assert!(w.windows(3).any(|x| x[0] == (5 << 16) | 331 && x[2] == 6028));
    let f = crate::unary_carrier::function(a.imported_module(), j.imported);
    assert_eq!(
        f.expression_controls.get(&j.imported.expression),
        Some(&naga::ArithmeticControl::LessF32NoRefactoringV1)
    );
    a.validate_payload(a.words()).unwrap();
}

#[test]
fn compare_carrier_refuses_dropped_or_altered_correspondence() {
    let a = prepared();
    let join = |e: &ir::correspondence::EmissionReport, i: &naga::correspondence::ImportReport| {
        crate::compare_carrier::join(a.receipt(), a.imported_module(), e, i)
    };
    join(a.emission_report(), a.import_report()).unwrap();
    let k = a
        .emission_report()
        .compare
        .iter()
        .position(|e| e.control.is_some())
        .unwrap();
    // Emission control dropped / opcode substituted / row missing.
    let mut e = a.emission_report().clone();
    e.compare[k].control = None;
    assert!(join(&e, a.import_report()).is_err());
    let mut e = a.emission_report().clone();
    e.compare[k].opcode = 185; // OpFUnordLessThan
    assert!(join(&e, a.import_report()).is_err());
    let mut e = a.emission_report().clone();
    e.compare.remove(k);
    assert_eq!(join(&e, a.import_report()).unwrap_err(), "LessEmissionMissingOrAmbiguous");
    // Import control dropped / substituted / opcode changed / row unsupported.
    let r = a.ordered_less()[0].result_id;
    let ik = a
        .import_report()
        .compare
        .iter()
        .position(|x| matches!(x, naga::correspondence::ImportedCompare865::Direct { result_id, .. } if *result_id == r))
        .unwrap();
    for mutate in 0..4 {
        let mut i = a.import_report().clone();
        match &mut i.compare[ik] {
            naga::correspondence::ImportedCompare865::Direct { control, opcode, result_id, function_id, .. } => match mutate {
                0 => *control = None,
                1 => *control = Some(naga::ArithmeticControl::NoContraction),
                2 => *opcode = 185,
                _ => {
                    let (r, f) = (*result_id, *function_id);
                    i.compare[ik] = naga::correspondence::ImportedCompare865::Unsupported { function_id: f, result_id: r };
                }
            },
            _ => panic!("expected a direct compare import"),
        }
        assert!(join(a.emission_report(), &i).is_err(), "{mutate}");
    }
    // The imported module losing its control, its flush, or its mask.
    let j = &a.ordered_less()[0];
    fn owned(m: &mut naga::Module, owner: naga::correspondence::Owner) -> &mut naga::Function {
        match owner {
            naga::correspondence::Owner::Function(h) => &mut m.functions[h],
            naga::correspondence::Owner::EntryPoint(k) => &mut m.entry_points[k].function,
        }
    }
    let mut m = a.imported_module().clone();
    owned(&mut m, j.imported.owner).expression_controls.shift_remove(&j.imported.expression);
    assert!(crate::compare_carrier::join(a.receipt(), &m, a.emission_report(), a.import_report()).is_err());
    let mut m = a.imported_module().clone();
    let f = owned(&mut m, j.imported.owner);
    let naga::Expression::Bitcast { expr: select, .. } = f.expressions[j.operands[0].1.expression] else { panic!() };
    let naga::Expression::Select { reject, .. } = f.expressions[select] else { panic!() };
    f.expressions[select] = naga::Expression::Select { condition: reject, accept: reject, reject };
    assert!(crate::compare_carrier::join(a.receipt(), &m, a.emission_report(), a.import_report()).is_err());
    let mut m = a.imported_module().clone();
    let f = owned(&mut m, j.imported.owner);
    let mask = f
        .expressions
        .iter()
        .find(|(_, e)| matches!(e, naga::Expression::Select { condition, .. } if *condition == j.imported.expression))
        .map(|(h, _)| h)
        .unwrap();
    let naga::Expression::Select { condition, accept, reject } = f.expressions[mask] else { panic!() };
    f.expressions[mask] = naga::Expression::Select { condition, accept: reject, reject: accept };
    assert_eq!(
        crate::compare_carrier::join(a.receipt(), &m, a.emission_report(), a.import_report()).unwrap_err(),
        "LessImportedMaskMismatch"
    );
}

#[test]
fn compare_spirv_frontend_refuses_control_on_other_shapes() {
    let a = prepared();
    let options = naga::front::spv::Options {
        adjust_coordinate_space: false,
        strict_capabilities: true,
        block_ctx_dump_prefix: None,
    };
    let parse = |w: &[u32]| naga::front::spv::Frontend::new(w.iter().copied(), &options).parse();
    parse(a.words()).unwrap();
    // Without OpCapability FloatControls2 the decoration is refused.
    let mut w = a.words().to_vec();
    let at = w.windows(2).position(|x| x == [(2 << 16) | 17, 6029]).unwrap();
    w.drain(at..at + 2);
    assert!(parse(&w).is_err());
    // The same decoration on an unordered or inverted comparison is refused.
    let j = &a.ordered_less()[0];
    for other in [185u32, 186, 190] {
        let mut w = a.words().to_vec();
        let at = w
            .windows(5)
            .position(|x| x[0] == (5 << 16) | 184 && x[2] == j.result_id)
            .unwrap();
        w[at] = (5 << 16) | other;
        assert!(parse(&w).is_err(), "{other}");
    }
}

#[test]
fn compare_hlsl_consumer_isolates_ordered_less_per_lane() {
    let a = prepared();
    let m = a.imported_module();
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(m)
        .unwrap();
    let hlsl = |model, experimental| {
        let mut text = String::new();
        let options = naga::back::hlsl::Options {
            shader_model: model,
            experimental_arithmetic_control_out_results: experimental,
            ..Default::default()
        };
        let pipeline = naga::back::hlsl::PipelineOptions::default();
        naga::back::hlsl::Writer::new(&mut text, &options, &pipeline)
            .write(m, &info, None)
            .map(|_| text)
    };
    let text = hlsl(naga::back::hlsl::ShaderModel::V6_0, true).unwrap();
    if let Some(dir) = std::env::var_os("D2R_IRIDIA_HLSL_DUMP") { let _ = std::fs::write(std::path::Path::new(&dir).join("compare865-synthetic.hlsl"), &text); }
    assert_eq!(
        text.matches("_(inout float operands[2], out bool result) {\n    precise bool less = operands[0] < operands[1];\n    result = less;\n}")
            .count(),
        1
    );
    assert!(text.contains("[noinline]\nvoid gen_naga_less_no_refactoring_v1_(inout float operands[2], out bool result)"));
    // One isolated helper call per written lane (z, w), each with its own bool out-result.
    assert_eq!(
        text.lines()
            .filter(|l| l.trim_start().starts_with("gen_naga_less_no_refactoring_v1_(gen_naga_operands"))
            .count(),
        2
    );
    // The integer flush stays outside the helper as asuint/asfloat bit operations.
    assert!(text.contains("2139095040u"), "exponent mask 0x7f800000");
    assert!(text.contains("2147483648u"), "sign mask 0x80000000");
    // The precise add keeps its own isolated helper.
    assert!(text.contains("precise float result = operands[0] + operands[1];"));
    // A consumer that cannot preserve the control refuses instead of dropping it.
    assert!(hlsl(naga::back::hlsl::ShaderModel::V5_1, true).is_err());
    assert!(hlsl(naga::back::hlsl::ShaderModel::V6_0, false).is_err());
}

#[test]
fn stock_bitcast_distinguishes_numeric_casts_and_destination_lanes() {
    use naga::{Expression, Scalar, Type, TypeInner, VectorSize};
    let mut m = naga::Module::default();
    let mut f = naga::Function::default();
    let h = f.expressions.append(Expression::Literal(naga::Literal::U32(1)), naga::Span::UNDEFINED);
    let numeric = Expression::As { expr: h, target: Scalar::F32 };
    assert!(crate::compare_carrier::stock_bitcast(&m, &numeric, Scalar::F32).is_none());
    for (inner, expected) in [
        (TypeInner::Scalar(Scalar::F32), Some(h)),
        (TypeInner::Vector { size: VectorSize::Quad, scalar: Scalar::F32 }, Some(h)),
        (TypeInner::Scalar(Scalar::U32), None),
        (TypeInner::Vector { size: VectorSize::Bi, scalar: Scalar::F16 }, None),
    ] {
        let ty = m.types.insert(Type { name: None, inner }, naga::Span::UNDEFINED);
        let bits = Expression::Bitcast { expr: h, ty };
        assert_eq!(crate::compare_carrier::stock_bitcast(&m, &bits, Scalar::F32), expected);
    }
}
