//! CPU tests for route selection, carrier/interface validation and the receipt layout (882).
//! GPU and private-asset tests are `#[ignore]` and run only through the 882 runners.
use super::*;

// A minimal SPIR-V assembler for hand-built carrier modules.
fn inst(op: u32, operands: &[u32]) -> Vec<u32> {
    let mut v = vec![((operands.len() as u32 + 1) << 16) | op];
    v.extend_from_slice(operands);
    v
}
fn string(s: &str) -> Vec<u32> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    while b.len() % 4 != 0 {
        b.push(0);
    }
    b.chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

#[derive(Clone)]
struct Module {
    fc2: bool,
    default_mask: u32,
    fmul_mode: Option<u32>,
    fmul_no_contraction: bool,
    imul_no_contraction: bool,
    model: u32,
    block_last_offset: u32,
}
impl Default for Module {
    fn default() -> Self {
        Self { fc2: true, default_mask: 0x7000F, fmul_mode: Some(7), fmul_no_contraction: false, imul_no_contraction: false, model: 0, block_last_offset: 60 }
    }
}
impl Module {
    fn words(&self) -> Vec<u32> {
        let mut w = vec![spv::MAGIC, 0x0001_0200, 0, 40, 0];
        w.extend(inst(17, &[1]));
        if self.fc2 {
            w.extend(inst(17, &[spv::CAP_FLOAT_CONTROLS2]));
            w.extend(inst(10, &string(spv::FC2_EXTENSION)));
        }
        w.extend(inst(14, &[0, 1]));
        let mut ep = vec![self.model, 21];
        ep.extend(string("main"));
        ep.extend([8, 9, 10]);
        w.extend(inst(15, &ep));
        w.extend(inst(331, &[21, spv::MODE_FP_FAST_MATH_DEFAULT, 3, 20]));
        w.extend(inst(71, &[8, spv::DEC_LOCATION, 0]));
        w.extend(inst(71, &[9, spv::DEC_LOCATION, 0]));
        w.extend(inst(71, &[9, spv::DEC_FLAT]));
        w.extend(inst(71, &[10, spv::DEC_BUILTIN, 0]));
        w.extend(inst(71, &[11, spv::DEC_BLOCK]));
        w.extend(inst(72, &[11, 0, spv::DEC_OFFSET, 0]));
        w.extend(inst(72, &[11, 1, spv::DEC_OFFSET, 16]));
        w.extend(inst(72, &[11, 2, spv::DEC_OFFSET, self.block_last_offset]));
        w.extend(inst(71, &[13, spv::DEC_DESCRIPTOR_SET, 0]));
        w.extend(inst(71, &[13, spv::DEC_BINDING, 0]));
        w.extend(inst(71, &[16, spv::DEC_DESCRIPTOR_SET, 1]));
        w.extend(inst(71, &[16, spv::DEC_BINDING, 0]));
        w.extend(inst(71, &[19, spv::DEC_DESCRIPTOR_SET, 1]));
        w.extend(inst(71, &[19, spv::DEC_BINDING, 1]));
        if let Some(m) = self.fmul_mode {
            w.extend(inst(71, &[24, spv::DEC_FP_FAST_MATH_MODE, m]));
        }
        if self.fmul_no_contraction {
            w.extend(inst(71, &[24, spv::DEC_NO_CONTRACTION]));
        }
        if self.imul_no_contraction {
            w.extend(inst(71, &[27, spv::DEC_NO_CONTRACTION]));
        }
        w.extend(inst(19, &[1]));
        w.extend(inst(33, &[2, 1]));
        w.extend(inst(22, &[3, 32]));
        w.extend(inst(23, &[4, 3, 4]));
        w.extend(inst(21, &[5, 32, 0]));
        w.extend(inst(32, &[6, 1, 4]));
        w.extend(inst(32, &[7, 3, 4]));
        w.extend(inst(30, &[11, 4, 4, 3]));
        w.extend(inst(32, &[12, 2, 11]));
        w.extend(inst(25, &[14, 3, 1, 0, 0, 0, 1, 0]));
        w.extend(inst(32, &[15, 0, 14]));
        w.extend(inst(26, &[17]));
        w.extend(inst(32, &[18, 0, 17]));
        w.extend(inst(43, &[5, 20, self.default_mask]));
        w.extend(inst(43, &[5, 26, 3]));
        w.extend(inst(59, &[6, 8, 1]));
        w.extend(inst(59, &[7, 9, 3]));
        w.extend(inst(59, &[7, 10, 3]));
        w.extend(inst(59, &[12, 13, 2]));
        w.extend(inst(59, &[15, 16, 0]));
        w.extend(inst(59, &[18, 19, 0]));
        w.extend(inst(54, &[1, 21, 0, 2]));
        w.extend(inst(248, &[22]));
        w.extend(inst(61, &[4, 23, 8]));
        w.extend(inst(133, &[4, 24, 23, 23]));
        w.extend(inst(132, &[5, 27, 26, 26]));
        w.extend(inst(62, &[9, 24]));
        w.extend(inst(62, &[10, 24]));
        w.extend(inst(253, &[]));
        w.extend(inst(56, &[]));
        w
    }
}

fn receipt_bindings() -> Vec<ReceiptBinding> {
    vec![
        ReceiptBinding { group: 0, binding: 0, kind: BindingKind::Uniform { min_bytes: 1536 } },
        ReceiptBinding { group: 1, binding: 0, kind: BindingKind::Texture { dim: TexDim::D2, sample: SampleKind::Float { filterable: true }, multisampled: false } },
        ReceiptBinding { group: 1, binding: 1, kind: BindingKind::Sampler { comparison: false } },
    ]
}
fn payload_of(m: &Module, bindings: Vec<ReceiptBinding>) -> Result<PrecisePayload> {
    let words: Arc<[u32]> = m.words().into();
    let sha = words_sha256(&words);
    PrecisePayload::new(PreciseStageKind::Vertex, words, &sha, PreciseReceipt { identity: "test".into(), records: 1, bindings })
}

#[test]
fn scan_reads_the_declared_interface_and_carrier() {
    let i = SpirvInterface::scan(&Module::default().words()).unwrap();
    assert_eq!(i.version, (1, 2));
    assert_eq!(i.entry, "main");
    assert_eq!(i.execution_model, spv::MODEL_VERTEX);
    assert!(i.capabilities.contains(&spv::CAP_FLOAT_CONTROLS2));
    assert_eq!(i.fast_math_default, vec![(32, 0x7000F)]);
    assert_eq!(i.fast_math_modes.get(&7), Some(&1));
    assert_eq!(
        i.resources,
        vec![
            DeclaredResource { group: 0, binding: 0, kind: DeclaredKind::UniformBlock { bytes: Some(64) } },
            DeclaredResource { group: 1, binding: 0, kind: DeclaredKind::Image { dim: TexDim::D2, depth: Some(false), multisampled: false, scalar: ScalarKind::F32 } },
            DeclaredResource { group: 1, binding: 1, kind: DeclaredKind::Sampler },
        ]
    );
    assert_eq!(i.inputs.len(), 1);
    assert_eq!(i.outputs[0].interpolation, Interpolation::Flat);
    assert_eq!(i.builtin_outputs, vec![0]);
    i.check_precise_carrier().unwrap();
}

#[test]
fn carrier_rules_refuse_dropped_or_foreign_controls() {
    let refused = |m: Module| matches!(SpirvInterface::scan(&m.words()).unwrap().check_precise_carrier(), Err(PreciseError::Refused(_)));
    assert!(refused(Module { fc2: false, ..Default::default() }), "no FloatControls2");
    assert!(refused(Module { default_mask: 0x3000F, ..Default::default() }), "R2 default mask");
    assert!(refused(Module { fmul_no_contraction: true, ..Default::default() }), "float NoContraction must be R2 0x7");
    assert!(refused(Module { fmul_mode: Some(0x3), ..Default::default() }), "foreign mask");
    assert!(refused(Module { fmul_mode: None, ..Default::default() }), "no controls at all");
    // R2 rule 4: integer NoContraction is not a float control (it is counted, not refused).
    let i = SpirvInterface::scan(&Module { imul_no_contraction: true, ..Default::default() }.words()).unwrap();
    assert_eq!((i.float_no_contraction, i.other_no_contraction), (0, 1));
    i.check_precise_carrier().unwrap();
    // R3/R4 strict mask 0 is part of the carrier.
    SpirvInterface::scan(&Module { fmul_mode: Some(0), ..Default::default() }.words()).unwrap().check_precise_carrier().unwrap();
}

#[test]
fn payload_checks_digest_receipt_and_stage() {
    payload_of(&Module::default(), receipt_bindings()).unwrap();
    let words: Arc<[u32]> = Module::default().words().into();
    let receipt = PreciseReceipt { identity: "t".into(), records: 1, bindings: receipt_bindings() };
    assert!(matches!(PrecisePayload::new(PreciseStageKind::Vertex, words.clone(), &"0".repeat(64), receipt.clone()), Err(PreciseError::Mismatch(_))));
    let sha = words_sha256(&words);
    assert!(matches!(PrecisePayload::new(PreciseStageKind::Vertex, words.clone(), &sha, PreciseReceipt { records: 0, ..receipt.clone() }), Err(PreciseError::Refused(_))));
    assert!(matches!(PrecisePayload::new(PreciseStageKind::Fragment, words, &sha, receipt), Err(PreciseError::Mismatch(_))));
}

#[test]
fn receipt_bindings_must_equal_the_declared_interface() {
    let m = Module::default();
    let mut missing = receipt_bindings();
    missing.pop();
    assert!(matches!(payload_of(&m, missing), Err(PreciseError::Mismatch(_))));
    let mut extra = receipt_bindings();
    extra.push(ReceiptBinding { group: 2, binding: 0, kind: BindingKind::Storage { read_only: true } });
    assert!(matches!(payload_of(&m, extra), Err(PreciseError::Mismatch(_))));
    let mut small = receipt_bindings();
    small[0].kind = BindingKind::Uniform { min_bytes: 48 };
    assert!(matches!(payload_of(&m, small), Err(PreciseError::Mismatch(_))), "uniform below the 64-byte block");
    let mut dim = receipt_bindings();
    dim[1].kind = BindingKind::Texture { dim: TexDim::D2Array, sample: SampleKind::Float { filterable: true }, multisampled: false };
    assert!(matches!(payload_of(&m, dim), Err(PreciseError::Mismatch(_))));
    let mut depth = receipt_bindings();
    depth[1].kind = BindingKind::Texture { dim: TexDim::D2, sample: SampleKind::Depth, multisampled: false };
    assert!(matches!(payload_of(&m, depth), Err(PreciseError::Mismatch(_))), "declared non-depth image");
    let mut dup = receipt_bindings();
    dup.push(dup[0]);
    assert!(matches!(payload_of(&m, dup), Err(PreciseError::Invalid(_))));
    // The block end is computed from Offset decorations (last member f32 at 124 -> 128 bytes).
    let big = Module { block_last_offset: 124, ..Default::default() };
    let i = SpirvInterface::scan(&big.words()).unwrap();
    assert_eq!(i.resources[0].kind, DeclaredKind::UniformBlock { bytes: Some(128) });
}

#[test]
fn layout_merges_stage_receipts_and_refuses_kind_conflicts() {
    let vs = receipt_bindings();
    let fs = vec![
        ReceiptBinding { group: 1, binding: 1, kind: BindingKind::Sampler { comparison: false } },
        ReceiptBinding { group: 2, binding: 3, kind: BindingKind::Storage { read_only: true } },
    ];
    let l = PreciseLayout::from_receipts(&[(PreciseStageKind::Vertex, &vs), (PreciseStageKind::Fragment, &fs)]).unwrap();
    assert_eq!(l.group_count(), 3);
    let g1 = l.entries(1);
    assert_eq!(g1.iter().map(|e| e.binding).collect::<Vec<_>>(), vec![0, 1]);
    assert_eq!(g1[1].visibility, wgpu::ShaderStages::VERTEX_FRAGMENT);
    assert_eq!(g1[0].visibility, wgpu::ShaderStages::VERTEX);
    l.require_entries(1, &[g1[1].clone(), g1[0].clone()]).unwrap();
    assert!(l.require_entries(1, &g1[..1]).is_err());
    let conflict = vec![ReceiptBinding { group: 1, binding: 1, kind: BindingKind::Sampler { comparison: true } }];
    assert!(matches!(PreciseLayout::from_receipts(&[(PreciseStageKind::Vertex, &vs), (PreciseStageKind::Fragment, &conflict)]), Err(PreciseError::Mismatch(_))));
    // A payload is planned only against a layout that covers its receipt for its stage.
    let p = payload_of(&Module::default(), receipt_bindings()).unwrap();
    let plan = plan_vulkan(&p, &l).unwrap();
    match plan.source {
        PreciseModuleSource::Spirv { words, sha256 } => {
            assert_eq!(&words[..], &p.words()[..]);
            assert_eq!(sha256, p.sha256());
        }
        _ => panic!("Vulkan plans the SPIR-V words"),
    }
    let fs_only = PreciseLayout::from_receipts(&[(PreciseStageKind::Fragment, &vs)]).unwrap();
    assert!(matches!(plan_vulkan(&p, &fs_only), Err(PreciseError::Mismatch(_))), "visibility excludes the vertex stage");
}

#[test]
fn dx12_registers_follow_wgpu_hal_layout_order() {
    let tex = BindingKind::Texture { dim: TexDim::D2, sample: SampleKind::Float { filterable: true }, multisampled: false };
    let b = |group, binding, kind| ReceiptBinding { group, binding, kind };
    let vs = vec![
        b(0, 3, BindingKind::Storage { read_only: true }),
        b(0, 0, BindingKind::Uniform { min_bytes: 256 }),
        b(0, 2, BindingKind::Sampler { comparison: false }),
        b(0, 1, tex),
        b(2, 0, BindingKind::Uniform { min_bytes: 16 }),
        b(2, 5, BindingKind::Storage { read_only: false }),
        b(2, 1, BindingKind::Sampler { comparison: true }),
    ];
    let l = PreciseLayout::from_receipts(&[(PreciseStageKind::Vertex, &vs)]).unwrap();
    let o = l.dx12_hlsl_options(naga::back::hlsl::ShaderModel::V6_0, &wgpu::Limits::default());
    let reg = |group, binding| {
        let t = &o.binding_map[&naga::ResourceBinding { group, binding }];
        (t.space, t.register)
    };
    assert_eq!(reg(0, 0), (0, 0), "first CBV");
    assert_eq!(reg(0, 1), (0, 0), "first SRV");
    assert_eq!(reg(0, 3), (0, 1), "second SRV");
    assert_eq!(reg(0, 2), (255, 0), "sampler index 0 of group 0");
    assert_eq!(o.sampler_buffer_binding_map[&naga::back::hlsl::SamplerIndexBufferKey { group: 0 }].register, 2, "group 0 sampler index buffer after its views");
    assert_eq!(reg(2, 0), (0, 1), "CBV counter continues across groups");
    assert_eq!(reg(2, 5), (0, 0), "first UAV");
    assert_eq!(reg(2, 1), (255, 0), "sampler index restarts per group");
    assert_eq!(o.sampler_buffer_binding_map[&naga::back::hlsl::SamplerIndexBufferKey { group: 2 }].register, 3);
    assert_eq!(o.special_constants_binding.as_ref().map(|t| (t.space, t.register)), Some((0, 2)), "special constants after all CBVs");
    assert_eq!((o.sampler_heap_target.standard_samplers.register, o.sampler_heap_target.comparison_samplers.register), (0, 2048));
    assert!(!o.fake_missing_bindings && o.restrict_indexing && !o.force_loop_bounding && o.zero_initialize_workgroup_memory);
}

#[test]
fn route_selection_is_explicit_per_backend() {
    use PreciseMode::{NagaIr, Passthrough};
    assert_eq!(select_route(wgpu::Backend::Vulkan, Passthrough), Ok(PreciseRoute::VulkanSpirv));
    match select_route(wgpu::Backend::Metal, Passthrough) {
        Err(PreciseError::Unresolved(m)) => assert_eq!(m, METAL_PASSTHROUGH_UNRESOLVED),
        other => panic!("Metal passthrough must stay unresolved: {other:?}"),
    }
    for mode in [NagaIr, Passthrough] {
        assert!(matches!(select_route(wgpu::Backend::Gl, mode), Err(PreciseError::Refused(_))));
        assert!(matches!(select_route(wgpu::Backend::BrowserWebGpu, mode), Err(PreciseError::Refused(_))));
        assert!(matches!(select_route(wgpu::Backend::Noop, mode), Err(PreciseError::Refused(_))));
    }
    if cfg!(feature = "iridia-adapter") {
        assert_eq!(select_route(wgpu::Backend::Dx12, Passthrough), Ok(PreciseRoute::Dx12Dxil));
        // 919: the runtime route is naga IR; it never selects passthrough. Metal uses the same
        // naga-IR route and lowers arithmetic controls when the MSL module is created.
        assert_eq!(select_route(wgpu::Backend::Vulkan, NagaIr), Ok(PreciseRoute::NagaIr));
        assert_eq!(select_route(wgpu::Backend::Dx12, NagaIr), Ok(PreciseRoute::NagaIr));
        assert_eq!(select_route(wgpu::Backend::Metal, NagaIr), Ok(PreciseRoute::NagaIr));
    } else {
        assert!(matches!(select_route(wgpu::Backend::Dx12, Passthrough), Err(PreciseError::Unresolved(_))));
        assert!(matches!(select_route(wgpu::Backend::Vulkan, NagaIr), Err(PreciseError::Unresolved(_))));
        assert!(matches!(select_route(wgpu::Backend::Dx12, NagaIr), Err(PreciseError::Unresolved(_))));
        assert!(matches!(select_route(wgpu::Backend::Metal, NagaIr), Err(PreciseError::Unresolved(_))));
    }
    assert_eq!(PreciseMode::parse("naga-ir"), Ok(NagaIr));
    assert_eq!(PreciseMode::parse("passthrough"), Ok(Passthrough));
    assert!(PreciseMode::parse("auto").is_err(), "no implicit route");
}

#[test]
fn vulkan_descriptor_numbers_follow_wgpu_hal_dense_numbering() {
    // The foliage VS shape: one set with sparse bindings 0/3/10 (wgpu-hal numbers them 0/1/2).
    let sparse = |b| ReceiptBinding { group: 0, binding: b, kind: BindingKind::Uniform { min_bytes: 1536 } };
    let mut words = Module::default().words();
    // Move the uniform block from binding 0 to binding 10.
    let at = words.windows(4).position(|w| w == [(4 << 16) | 71, 13, spv::DEC_BINDING, 0]).unwrap();
    words[at + 3] = 10;
    let mut bindings = receipt_bindings();
    bindings[0] = sparse(10);
    let words: Arc<[u32]> = words.into();
    let sha = words_sha256(&words);
    let p = PrecisePayload::new(PreciseStageKind::Vertex, words.clone(), &sha, PreciseReceipt { identity: "t".into(), records: 1, bindings: bindings.clone() }).unwrap();
    let mut with_extra = bindings.clone();
    with_extra.push(sparse(3));
    let layout = PreciseLayout::from_receipts(&[(PreciseStageKind::Vertex, &with_extra)]).unwrap();
    assert_eq!(layout.vulkan_bindings().get(&(0, 3)), Some(&0));
    assert_eq!(layout.vulkan_bindings().get(&(0, 10)), Some(&1), "dense per set in binding order");
    assert!(layout.vulkan_binding_map().values().all(|info| !info.external_texture));
    let plan = plan_vulkan(&p, &layout).unwrap();
    let PreciseModuleSource::Spirv { words: sent, sha256 } = &plan.source else { panic!() };
    assert_ne!(sha256, p.sha256(), "submitted words differ from the payload");
    assert_eq!(plan.payload_sha256, p.sha256());
    let diff: Vec<usize> = (0..sent.len()).filter(|i| sent[*i] != words[*i]).collect();
    assert_eq!(diff, vec![at + 3], "only the Binding operand changes");
    assert_eq!(sent[at + 3], 1);
    assert!(matches!(remap_vulkan_bindings(&words, &BTreeMap::new()), Err(PreciseError::Mismatch(_))));
}

#[test]
fn companion_stages_are_planned_against_the_receipt_layout() {
    let wgsl = "@group(1) @binding(0) var t: texture_2d<f32>;\n@group(1) @binding(1) var s: sampler;\n@fragment fn main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> { return textureSample(t, s, uv); }\n";
    let module = naga::front::wgsl::parse_str(wgsl).unwrap();
    let vs = receipt_bindings();
    let fs = bindings_from_module(&module).unwrap();
    assert_eq!(fs, vs[1..].to_vec(), "module globals in receipt form");
    let layout = PreciseLayout::from_receipts(&[(PreciseStageKind::Vertex, &vs), (PreciseStageKind::Fragment, &fs)]).unwrap();
    let plan = plan_companion(wgpu::Backend::Vulkan, PreciseStageKind::Fragment, &module, "main", &layout, &wgpu::Limits::default(), None).unwrap();
    assert!(!plan.precise);
    let PreciseModuleSource::Spirv { words, sha256 } = &plan.source else { panic!("Vulkan companion is SPIR-V") };
    assert_eq!(&words_sha256(words), sha256);
    let i = SpirvInterface::scan(words).unwrap();
    assert_eq!(i.execution_model, spv::MODEL_FRAGMENT);
    check_receipt_interface(&fs, &i.resources).unwrap();
    // The vertex-only layout does not cover the fragment bindings; a wrong entry is refused.
    let vs_only = PreciseLayout::from_receipts(&[(PreciseStageKind::Vertex, &vs)]).unwrap();
    assert!(matches!(plan_companion(wgpu::Backend::Vulkan, PreciseStageKind::Fragment, &module, "main", &vs_only, &wgpu::Limits::default(), None), Err(PreciseError::Mismatch(_))));
    assert!(plan_companion(wgpu::Backend::Vulkan, PreciseStageKind::Vertex, &module, "main", &layout, &wgpu::Limits::default(), None).is_err());
    assert!(matches!(plan_companion(wgpu::Backend::Metal, PreciseStageKind::Fragment, &module, "main", &layout, &wgpu::Limits::default(), None), Err(PreciseError::Unresolved(_))));
}

/// 891: write `source` with NoContraction on the `nth` `op` Binary of each listed function (the
/// entry point is `None`); returns the HLSL text and the inline refusal rules.
#[cfg(feature = "iridia-adapter")]
fn isolation_hlsl(source: &str, controls: &[(Option<&str>, naga::BinaryOperator, usize)], inline: bool) -> (String, Vec<u32>) {
    let mut m = naga::front::wgsl::parse_str(source).unwrap();
    for &(function, op, nth) in controls {
        let f = match function {
            None => &mut m.entry_points[0].function,
            Some(name) => m.functions.iter_mut().find(|(_, f)| f.name.as_deref() == Some(name)).unwrap().1,
        };
        let h = f.expressions.iter().filter(|(_, e)| matches!(e, naga::Expression::Binary { op: o, .. } if *o == op)).nth(nth).unwrap().0;
        f.expression_controls.insert(h, naga::ArithmeticControl::NoContraction);
    }
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&m).unwrap();
    let options = naga::back::hlsl::Options {
        shader_model: naga::back::hlsl::ShaderModel::V6_0,
        experimental_arithmetic_control_out_results: true,
        ..Default::default()
    };
    let pipeline = naga::back::hlsl::PipelineOptions { entry_point: Some((naga::ShaderStage::Vertex, "main".into())), multisampled: false };
    let mut text = String::new();
    let refusals = {
        let mut writer = naga::back::hlsl::Writer::new(&mut text, &options, &pipeline);
        writer.set_experimental_arithmetic_control_inline_isolated(inline);
        writer.write(&m, &info, None).unwrap();
        writer.experimental_arithmetic_control_inline_refusals().to_vec()
    };
    (text, refusals)
}

/// 924: like [`isolation_hlsl`] for a module of any stage: every expression named `ctl_*` gets
/// NoContraction, and every entry point is written.
#[cfg(feature = "iridia-adapter")]
fn isolation_named_hlsl(source: &str) -> (String, Vec<u32>) {
    let mut m = naga::front::wgsl::parse_str(source).unwrap();
    for f in m.functions.iter_mut().map(|(_, f)| f).chain(m.entry_points.iter_mut().map(|e| &mut e.function)) {
        let handles: Vec<_> = f.named_expressions.iter().filter_map(|(&h, n)| n.starts_with("ctl_").then_some(h)).collect();
        for h in handles {
            f.expression_controls.insert(h, naga::ArithmeticControl::NoContraction);
        }
    }
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&m).unwrap();
    let options = naga::back::hlsl::Options { shader_model: naga::back::hlsl::ShaderModel::V6_2, experimental_arithmetic_control_out_results: true, ..Default::default() };
    let mut text = String::new();
    let refusals = {
        let pipeline = naga::back::hlsl::PipelineOptions::default();
        let mut writer = naga::back::hlsl::Writer::new(&mut text, &options, &pipeline);
        writer.set_experimental_arithmetic_control_inline_isolated(true);
        writer.write(&m, &info, None).unwrap();
        writer.experimental_arithmetic_control_inline_refusals().to_vec()
    };
    (text, refusals)
}

/// 891/920: the DX12 writer drops `[noinline]` only when DXC's backward precise propagation from
/// the controlled operations can reach nothing but controlled or exact operations; it must keep
/// the helpers whenever propagation could reach an uncontrolled inexact operation.
///
/// 924 (920 analysis): every expectation of the 891 cases below is unchanged; each agrees with
/// the DXC rules R1-R10 (wiki "DXC precise propagation rules920"): `leaky` R1 operands of a
/// marked value, `lane_y`/`copied`/`after` R2+R4 reaching lane stores, `dyn_text` R6, the
/// private-global pair R9, `branch` control flow (R8; refused wholesale, conservative). The
/// seven `f*` cases are the 891 failing cases: 891 inlined six of them although DXC then marks
/// an uncontrolled operation (CPU DXIL, pinned dxc.exe); 920 refuses all seven.
#[cfg(feature = "iridia-adapter")]
#[test]
fn hlsl_inlines_arithmetic_helpers_only_when_isolated() {
    use naga::BinaryOperator::{Add, Multiply};
    let helpers = |t: &str| t.matches("precise ").count();
    let noinline = |t: &str| t.matches("[noinline]").count();
    let values = "@vertex fn main(@location(0) a: f32, @location(1) b: f32) -> @builtin(position) vec4<f32> {\n\
                  let n = -a;\n    let t = a * b;\n    let u = t + n;\n    let v = n * b;\n    return vec4<f32>(u, v, 0.0, 1.0);\n}\n";
    // u = t + n with t = a * b uncontrolled: inlining would mark the multiply precise. Refused.
    let (leaky, rules) = isolation_hlsl(values, &[(None, Add, 0)], true);
    assert_eq!((helpers(&leaky), noinline(&leaky), rules.len()), (1, 1, 1), "{leaky}");
    // The refused function keeps `[noinline]` but takes its operands by value and returns
    // the result (no operand array, which the NVIDIA D3D12 compiler keeps in memory per call).
    assert!(!leaky.contains("inout") && leaky.contains("return result;") && !leaky.contains("naga_operands"), "{leaky}");
    // Controlling the multiply too leaves only the exact negation and arguments in the slice.
    let (isolated, rules) = isolation_hlsl(values, &[(None, Add, 0), (None, Multiply, 0)], true);
    assert_eq!((helpers(&isolated), noinline(&isolated), rules.len()), (2, 0, 0), "{isolated}");
    // v = n * b: negation and arguments only.
    let (exact, _) = isolation_hlsl(values, &[(None, Multiply, 1)], true);
    assert_eq!((helpers(&exact), noinline(&exact)), (1, 0), "{exact}");
    // Switch off: the unchanged noinline helpers, identical text apart from the attribute.
    let (default, rules) = isolation_hlsl(values, &[(None, Add, 0), (None, Multiply, 0)], false);
    assert_eq!((noinline(&default), rules.len()), (2, 0));
    assert_eq!(default.replace("[noinline]\n", ""), isolated);
    // The switch-off writer and isolated functions keep the operand-array form.
    assert!(default.contains("inout") && isolated.contains("inout"), "{default}");

    // Register-style local: lane x holds an uncontrolled product, lane y an argument. A controlled
    // read of lane y reaches only `a`; a read of lane x, or of y after x is copied into it, reaches
    // the product (DXC propagates through the reaching store).
    let lanes = |read: &str| {
        format!(
            "@vertex fn main(@location(0) a: f32, @location(1) b: f32) -> @builtin(position) vec4<f32> {{\n\
             var r: vec4<f32>;\n    r.x = a * b;\n    r.y = a;\n{read}    let u = r.y + b;\n    return vec4<f32>(u, r.x, 0.0, 1.0);\n}}\n"
        )
    };
    let (lane_y, rules) = isolation_hlsl(&lanes(""), &[(None, Add, 0)], true);
    assert_eq!((noinline(&lane_y), rules.len()), (0, 0), "{lane_y}");
    let (copied, rules) = isolation_hlsl(&lanes("    r.y = r.x;\n"), &[(None, Add, 0)], true);
    assert_eq!((noinline(&copied), rules.len()), (1, 1), "{copied}");
    // A store after the controlled read does not reach it.
    let later = "@vertex fn main(@location(0) a: f32, @location(1) b: f32) -> @builtin(position) vec4<f32> {\n\
                 var r: vec4<f32>;\n    r.y = a;\n    let u = r.y + b;\n    r.y = a * b;\n    return vec4<f32>(u, r.y, 0.0, 1.0);\n}\n";
    let (after, rules) = isolation_hlsl(later, &[(None, Add, 0)], true);
    assert_eq!((noinline(&after), rules.len()), (0, 0), "{after}");
    // Dynamically indexed array: every store to it may reach the read, in any order.
    let dynamic = "@vertex fn main(@location(0) a: f32, @location(1) b: f32, @location(2) @interpolate(flat) i: u32) -> @builtin(position) vec4<f32> {\n\
                   var r: array<f32, 2>;\n    r[0] = a;\n    let u = r[i] + b;\n    r[1] = a * b;\n    return vec4<f32>(u, r[1], 0.0, 1.0);\n}\n";
    let (dyn_text, rules) = isolation_hlsl(dynamic, &[(None, Add, 0)], true);
    assert_eq!((noinline(&dyn_text), rules.len()), (1, 1), "{dyn_text}");

    // Controls in a helper function that reads a private global written by the entry point:
    // DXC inlines the helper, so the entry point's store is followed.
    let global = |store: &str| {
        format!(
            "var<private> g: f32;\nvar<private> o: f32;\nfn body() {{\n    let u = g + 1.0;\n    o = u;\n}}\n\
             @vertex fn main(@location(0) a: f32, @location(1) b: f32) -> @builtin(position) vec4<f32> {{\n\
             g = {store};\n    body();\n    return vec4<f32>(o, 0.0, 0.0, 1.0);\n}}\n"
        )
    };
    let (arg_store, rules) = isolation_hlsl(&global("a"), &[(Some("body"), Add, 0)], true);
    assert_eq!((noinline(&arg_store), rules.len()), (0, 0), "{arg_store}");
    let (product_store, rules) = isolation_hlsl(&global("a * b"), &[(Some("body"), Add, 0)], true);
    assert_eq!((noinline(&product_store), rules.len()), (1, 1), "{product_store}");

    // Control flow is outside the straight-line model: helpers kept.
    let branch = "@vertex fn main(@location(0) a: f32, @location(1) b: f32) -> @builtin(position) vec4<f32> {\n\
                  var u = 0.0;\n    if a > 0.0 {\n        u = a + b;\n    }\n    return vec4<f32>(u, 0.0, 0.0, 1.0);\n}\n";
    let (branch_text, rules) = isolation_hlsl(branch, &[(None, Add, 0)], true);
    assert_eq!((noinline(&branch_text), rules.len()), (1, 1), "{branch_text}");

    // 920: the 891 failing cases. Each keeps its one helper `[noinline]` with one refusal rule.
    let head = "struct Input { a: vec4<f32>, b: vec4<f32>, index: u32 }
                @group(0) @binding(0) var<storage, read_write> output: array<vec4<f32>>;
                @group(0) @binding(1) var<uniform> input: Input;
";
    for (case, body) in [
        // R1: a lane read of a vector negation marks the whole vector, so the product.
        ("f1 vector lane", "@compute @workgroup_size(1) fn main() { let product = input.a.x * input.b.x; let v = -vec2<f32>(product, input.a.y); let ctl_r = v.y + input.a.z; output[0] = vec4<f32>(v, ctl_r, 0.0); }"),
        // R9: the inlined callee's control marks its call-site condition.
        ("f2 conditional call", "var<private> p_out: f32;
fn callee() { let ctl_r = input.a.x * input.a.y; p_out = ctl_r; }
@compute @workgroup_size(1) fn main() { if input.a.z * input.a.w > 1.0 { callee(); } output[0] = vec4<f32>(p_out); }"),
        // R6: a dynamic lane store reaches every load (891 already refused this one).
        ("f3 dynamic component", "@compute @workgroup_size(1) fn main() { let product = input.a.x * input.b.x; var v = input.a; let ctl_r = v.z + input.a.y; v[input.index] = product; output[0] = v + ctl_r; }"),
        // unpack4x8unorm is written with a division that becomes precise.
        ("f4 unpack", "@compute @workgroup_size(1) fn main() { let ctl_r = unpack4x8unorm(input.index).x + input.a.z; output[0] = vec4<f32>(ctl_r); }"),
        // R10: min becomes precise (NaN handling may change).
        ("f5 minimum", "@compute @workgroup_size(1) fn main() { let ctl_r = min(input.a.x, input.b.x) + input.a.z; output[0] = vec4<f32>(ctl_r); }"),
        // R3/R5: a swizzle under a vector bit cast reads the whole register, so the product.
        ("f6 register history", "@compute @workgroup_size(1) fn main() { let product = input.a.x * input.b.x; var r = vec4<u32>(); r.x = bitcast<u32>(product); r.y = input.index; let ctl_r = bitcast<vec2<f32>>(r.yy).x + input.a.z; output[0] = vec4<f32>(r) + ctl_r; }"),
        // A float-to-int conversion is written with a clamp whose FMin/FMax become precise.
        ("f7 integer conversion", "@compute @workgroup_size(1) fn main() { let ctl_r = f32(i32(input.a.x)) + input.a.z; output[0] = vec4<f32>(ctl_r); }"),
    ] {
        let (text, rules) = isolation_named_hlsl(&format!("{head}{body}
"));
        assert_eq!((helpers(&text), noinline(&text), rules.len()), (1, 1, 1), "{case}: {text}");
    }
}

#[cfg(feature = "iridia-adapter")]
#[test]
fn metal_compatibility_is_not_reported_as_precise_and_does_not_change_other_backends() {
    let code = "@vertex fn main(@location(0) p: vec4f) -> @builtin(position) vec4f { return p * 2.0 + 1.0; }";
    let mut ir = naga::front::wgsl::parse_str(code).unwrap();
    let f = &mut ir.entry_points[0].function;
    let add = f.expressions.iter().find(|(_, e)| matches!(e, naga::Expression::Binary { op: naga::BinaryOperator::Add, .. })).unwrap().0;
    f.expression_controls.insert(add, naga::ArithmeticControl::NoContraction);
    let ir = std::sync::Arc::new(ir);
    let plan = PreciseModulePlan {
        stage: PreciseStageKind::Vertex, route: PreciseRoute::NagaIr, entry: "main".into(), payload_sha256: "ab".repeat(32),
        precise: true, source: PreciseModuleSource::Naga { controls: module_controls(&ir), module: ir.clone() },
    };
    for backend in [wgpu::Backend::Metal, wgpu::Backend::Vulkan, wgpu::Backend::Dx12] {
        let actual = plan_for_backend(backend, plan.clone()).unwrap();
        let PreciseModuleSource::Naga { controls, module } = actual.source else { panic!("changed module type") };
        let metal = backend == wgpu::Backend::Metal;
        assert_eq!(actual.precise, !metal);
        assert_eq!(actual.payload_sha256, plan.payload_sha256);
        assert_eq!(controls, usize::from(!metal));
        assert_eq!(module_controls(&module), controls);
        assert_eq!(std::sync::Arc::ptr_eq(&module, &ir), !metal);
        assert_eq!(module_controls(&ir), 1);
    }
}
