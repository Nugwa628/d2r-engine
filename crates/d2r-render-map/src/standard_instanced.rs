//! Equal neighbouring Standard model draws go out as one instanced call.
use std::ops::Range;

/// Most instances per draw call (uniform instance array bound at the call's first slot).
pub const INSTANCES_MAX: u32 = 32;
/// Slot alignment matching `min_uniform_buffer_offset_alignment`.
pub const SLOT_ALIGN: u32 = 256;
/// Largest CB0 slot supported for instancing.
pub const SLOT_MAX: u32 = 512;
pub const INSTANCING_ENV: &str = "D2R_MODEL_INSTANCING";

pub fn instancing_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var(INSTANCING_ENV).map_or(true, |v| v.trim() != "0"))
}

/// Key deciding whether two neighbouring draws can share one instanced draw call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrawKey {
    pub mirrored: bool,
    pub material: u32,
    pub group: usize,
    pub vertices: (u64, u64, u64),
    pub indices: (u64, u64, u64),
    pub index_count: u32,
}

/// Merge runs of equal neighbouring draw keys, capped at `max` per call, preserving order.
pub fn batches(keys: &[DrawKey], max: usize) -> Vec<Range<usize>> {
    let max = max.max(1);
    let mut out: Vec<Range<usize>> = vec![];
    for (i, k) in keys.iter().enumerate() {
        match out.last_mut() {
            Some(last) if keys[last.start] == *k && last.len() < max => last.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

/// Pack per-draw CB0 prefixes into aligned instance buffer slots in recording order.
pub fn instance_bytes(roots0: &[u8], models: &[usize], block: usize, slot: usize) -> Vec<u8> {
    let mut out = vec![0u8; models.len() * slot];
    for (k, m) in models.iter().enumerate() {
        out[k * slot..k * slot + block].copy_from_slice(&roots0[m * 1536..m * 1536 + block]);
    }
    out
}

/// Validated instanced vertex shader variant and slot layout.
#[derive(Debug)]
pub struct InstancedVertex {
    pub module: naga::Module,
    pub block: u32,
    pub slot: u32,
    pub max: u32,
}

fn rows_read(m: &naga::Module, cb0: naga::Handle<naga::GlobalVariable>) -> Result<Option<(naga::Handle<naga::Type>, u32)>, String> {
    use naga::{ArraySize, Expression, Literal, TypeInner};
    let TypeInner::Struct { members, .. } = &m.types[m.global_variables[cb0].ty].inner else { return Ok(None) };
    let [member] = members.as_slice() else { return Ok(None) };
    let TypeInner::Array { base, size: ArraySize::Constant(_), stride: 16 } = m.types[member.ty].inner else { return Ok(None) };
    let mut rows = 0u32;
    for f in m.functions.iter().map(|(_, f)| f).chain(m.entry_points.iter().map(|e| &e.function)) {
        let mut block = std::collections::HashSet::new();
        let mut array = std::collections::HashSet::new();
        for (h, e) in f.expressions.iter() {
            match e {
                Expression::GlobalVariable(g) if *g == cb0 => {
                    block.insert(h);
                }
                Expression::AccessIndex { base, index: 0 } if block.contains(base) => {
                    array.insert(h);
                }
                Expression::AccessIndex { base, index } if array.contains(base) => rows = rows.max(index.saturating_add(1)),
                Expression::Access { base, index } if array.contains(base) => {
                    let row = match f.expressions[*index] {
                        Expression::Literal(Literal::U32(v)) => Some(v),
                        Expression::Literal(Literal::I32(v)) => u32::try_from(v).ok(),
                        Expression::Constant(c) => match m.global_expressions[m.constants[c].init] {
                            Expression::Literal(Literal::U32(v)) => Some(v),
                            Expression::Literal(Literal::I32(v)) => u32::try_from(v).ok(),
                            _ => None,
                        },
                        _ => None,
                    };
                    rows = rows.max(row.ok_or("a row of CB0 is only known while the shader runs")?.saturating_add(1));
                }
                Expression::Load { pointer } if block.contains(pointer) || array.contains(pointer) => return Err("the shader reads CB0 as a whole".into()),
                _ => {}
            }
        }
        if calls_with(&f.body, &|h| block.contains(&h) || array.contains(&h)) {
            return Err("CB0 is handed to a function".into());
        }
    }
    Ok(Some((base, rows)))
}

fn calls_with(body: &naga::Block, held: &dyn Fn(naga::Handle<naga::Expression>) -> bool) -> bool {
    use naga::Statement;
    body.iter().any(|s| match s {
        Statement::Call { arguments, .. } => arguments.iter().any(|a| held(*a)),
        Statement::Block(b) => calls_with(b, held),
        Statement::If { accept, reject, .. } => calls_with(accept, held) || calls_with(reject, held),
        Statement::Switch { cases, .. } => cases.iter().any(|c| calls_with(&c.body, held)),
        Statement::Loop { body, continuing, .. } => calls_with(body, held) || calls_with(continuing, held),
        _ => false,
    })
}

/// Build a validated instanced variant of a translated model vertex shader (CB0 -> private copy from instance array).
pub fn instanced_vertex(module: &naga::Module) -> Result<InstancedVertex, String> {
    use naga::{AddressSpace, ArraySize, Binding, BuiltIn, Expression, ResourceBinding, Span, Statement, StructMember, Type, TypeInner};
    let mut m = module.clone();
    let [entry] = m.entry_points.as_slice() else { return Err("expected a single vertex entry point".into()) };
    if entry.stage != naga::ShaderStage::Vertex {
        return Err("expected a vertex stage".into());
    }
    let reads_instance = |b: &Option<Binding>| matches!(b, Some(Binding::BuiltIn(BuiltIn::InstanceIndex)));
    for a in &entry.function.arguments {
        let members = match &m.types[a.ty].inner {
            TypeInner::Struct { members, .. } => members.iter().any(|x| reads_instance(&x.binding)),
            _ => false,
        };
        if reads_instance(&a.binding) || members {
            return Err("the vertex shader reads the instance index itself".into());
        }
    }
    let at = ResourceBinding { group: 0, binding: 0 };
    let cb0 = m
        .global_variables
        .iter()
        .find(|(_, g)| g.binding == Some(at) && g.space == AddressSpace::Uniform)
        .map(|(h, _)| h)
        .ok_or("no uniform CB0 at group 0 binding 0")?;
    if !matches!(m.types[m.global_variables[cb0].ty].inner, TypeInner::Struct { .. }) {
        return Err("CB0 is not a struct".into());
    }
    if let Some((row, rows)) = rows_read(&m, cb0)? {
        let rows = std::num::NonZeroU32::new(rows).ok_or("the shader reads nothing of CB0")?;
        let array = m.types.insert(Type { name: None, inner: TypeInner::Array { base: row, size: ArraySize::Constant(rows), stride: 16 } }, Span::UNDEFINED);
        let member = StructMember { name: Some("rows".into()), ty: array, binding: None, offset: 0 };
        m.global_variables[cb0].ty = m.types.insert(
            Type { name: Some("Cb0Rows".into()), inner: TypeInner::Struct { members: vec![member], span: rows.get() * 16 } },
            Span::UNDEFINED,
        );
    }
    let block_ty = m.global_variables[cb0].ty;
    let mut layouter = naga::proc::Layouter::default();
    layouter.update(m.to_ctx()).map_err(|e| format!("layout: {e:?}"))?;
    let block = layouter[block_ty].size;
    let slot = block.div_ceil(SLOT_ALIGN) * SLOT_ALIGN;
    if block == 0 || slot > SLOT_MAX {
        return Err(format!("CB0 of {block} bytes does not fit an instance slot of {SLOT_MAX}"));
    }
    let max = INSTANCES_MAX.min(65536 / slot);
    let slot_ty = m.types.insert(
        Type {
            name: Some("InstanceSlot".into()),
            inner: TypeInner::Struct { members: vec![StructMember { name: Some("block".into()), ty: block_ty, binding: None, offset: 0 }], span: slot },
        },
        Span::UNDEFINED,
    );
    let array_ty = m.types.insert(
        Type {
            name: None,
            inner: TypeInner::Array { base: slot_ty, size: ArraySize::Constant(std::num::NonZeroU32::new(max).expect("at least one instance")), stride: slot },
        },
        Span::UNDEFINED,
    );
    let u32_ty = m.types.insert(Type { name: None, inner: TypeInner::Scalar(naga::Scalar::U32) }, Span::UNDEFINED);
    let mut instances = m.global_variables[cb0].clone();
    instances.name = Some("model_instances".into());
    instances.ty = array_ty;
    let instances = m.global_variables.append(instances, Span::UNDEFINED);
    {
        let g = &mut m.global_variables[cb0];
        g.space = AddressSpace::Private;
        g.binding = None;
    }
    let f = &mut m.entry_points[0].function;
    let arg = f.arguments.len() as u32;
    f.arguments.push(naga::FunctionArgument { name: Some("instance_idx".into()), ty: u32_ty, binding: Some(Binding::BuiltIn(BuiltIn::InstanceIndex)) });
    let e_instances = f.expressions.append(Expression::GlobalVariable(instances), Span::UNDEFINED);
    let e_index = f.expressions.append(Expression::FunctionArgument(arg), Span::UNDEFINED);
    let e_cb0 = f.expressions.append(Expression::GlobalVariable(cb0), Span::UNDEFINED);
    let emitted = f.expressions.len();
    let e_slot = f.expressions.append(Expression::Access { base: e_instances, index: e_index }, Span::UNDEFINED);
    let e_block = f.expressions.append(Expression::AccessIndex { base: e_slot, index: 0 }, Span::UNDEFINED);
    let e_value = f.expressions.append(Expression::Load { pointer: e_block }, Span::UNDEFINED);
    let range = f.expressions.range_from(emitted);
    let original = std::mem::take(&mut f.body);
    let mut body = naga::Block::with_capacity(original.len() + 2);
    body.push(Statement::Emit(range), Span::UNDEFINED);
    body.push(Statement::Store { pointer: e_cb0, value: e_value }, Span::UNDEFINED);
    body.extend_block(original);
    f.body = body;
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&m)
        .map_err(|e| format!("the instanced vertex shader does not validate: {e:?}"))?;
    Ok(InstancedVertex { module: m, block, slot, max })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(material: u32, mesh: u64) -> DrawKey {
        DrawKey { mirrored: false, material, group: 0, vertices: (7, mesh * 100, 80), indices: (9, mesh * 60, 36), index_count: 9 }
    }

    #[test]
    fn only_equal_neighbours_merge_and_order_stays() {
        let a = key(1, 1);
        assert_eq!(batches(&[a, a, a], 32), vec![0..3]);
        let others = [
            DrawKey { mirrored: true, ..a },
            DrawKey { material: 2, ..a },
            DrawKey { group: 1, ..a },
            DrawKey { vertices: (8, 100, 80), ..a },
            DrawKey { vertices: (7, 120, 80), ..a },
            DrawKey { vertices: (7, 100, 100), ..a },
            DrawKey { indices: (10, 60, 36), ..a },
            DrawKey { indices: (9, 96, 36), ..a },
            DrawKey { indices: (9, 60, 72), ..a },
            DrawKey { index_count: 12, ..a },
        ];
        for b in others {
            assert_eq!(batches(&[a, b], 32), vec![0..1, 1..2], "{b:?}");
            assert_eq!(batches(&[a, b, a], 32), vec![0..1, 1..2, 2..3], "{b:?}");
        }
        assert_eq!(batches(&[a; 70], 32), vec![0..32, 32..64, 64..70]);
        assert_eq!(batches(&[a; 3], 1), vec![0..1, 1..2, 2..3]);
        assert!(batches(&[], 32).is_empty());
        let (b, c) = (key(1, 2), key(2, 2));
        let keys = [a, a, b, b, b, c, a, a, c, c];
        let calls = batches(&keys, 32);
        assert_eq!(calls, vec![0..2, 2..5, 5..6, 6..8, 8..10]);
        let covered: Vec<usize> = calls.iter().flat_map(|r| r.clone()).collect();
        assert_eq!(covered, (0..keys.len()).collect::<Vec<_>>());
    }

    #[test]
    fn slot_holds_draw_cb0_prefix() {
        let models = 9usize;
        let roots0: Vec<u8> = (0..models * 1536).map(|i| (i as u32).wrapping_mul(2654435761).to_le_bytes()[3]).collect();
        let (block, slot) = (272usize, 512usize);
        let order = [4usize, 0, 7, 7, 2, 8];
        let bytes = instance_bytes(&roots0, &order, block, slot);
        assert_eq!(bytes.len(), order.len() * slot);
        for (k, m) in order.iter().enumerate() {
            assert_eq!(&bytes[k * slot..k * slot + block], &roots0[m * 1536..m * 1536 + block], "slot {k}");
            assert!(bytes[k * slot + block..(k + 1) * slot].iter().all(|b| *b == 0));
        }
    }

    const VS: &str = "
        struct Cb0 { rows: array<vec4<f32>, 17> }
        struct Cb3 { rows: array<vec4<f32>, 96> }
        @group(0) @binding(0) var<uniform> cb0: Cb0;
        @group(0) @binding(3) var<uniform> cb3: Cb3;
        fn world(p: vec4<f32>) -> vec4<f32> {
            return vec4<f32>(dot(p, cb0.rows[0]), dot(p, cb0.rows[1]), dot(p, cb0.rows[2]), 1.0);
        }
        @vertex fn main(@location(0) p: vec4<f32>) -> @builtin(position) vec4<f32> {
            let w = world(p);
            return vec4<f32>(dot(w, cb3.rows[17]), dot(w, cb3.rows[18]), dot(w, cb3.rows[19]), dot(w, cb3.rows[20])) * cb0.rows[16].x;
        }";

    #[test]
    fn variant_fills_cb0_from_instance_and_keeps_shader() {
        use naga::{AddressSpace, Binding, BuiltIn, Expression, ResourceBinding, Statement, TypeInner};
        let original = naga::front::wgsl::parse_str(VS).unwrap();
        let v = instanced_vertex(&original).unwrap();
        assert_eq!((v.block, v.slot, v.max), (272, 512, 32));
        let m = &v.module;
        let at = ResourceBinding { group: 0, binding: 0 };
        let (cb0, _) = original.global_variables.iter().find(|(_, g)| g.binding == Some(at)).unwrap();
        assert_eq!((m.global_variables[cb0].space, m.global_variables[cb0].binding), (AddressSpace::Private, None));
        let block = m.global_variables[cb0].ty;
        assert!(matches!(m.types[block].inner, TypeInner::Struct { span: 272, .. }));
        let (instances, array) = m.global_variables.iter().find(|(_, g)| g.binding == Some(at)).unwrap();
        assert_eq!(array.space, AddressSpace::Uniform);
        let TypeInner::Array { base, size: naga::ArraySize::Constant(n), stride } = m.types[array.ty].inner else { panic!("instance array") };
        assert_eq!((n.get(), stride), (32, 512));
        let TypeInner::Struct { ref members, span } = m.types[base].inner else { panic!("slot struct") };
        assert_eq!((members.len(), members[0].ty, members[0].offset, span), (1, block, 0, 512));
        let cam = ResourceBinding { group: 0, binding: 3 };
        assert_eq!(m.global_variables.iter().filter(|(_, g)| g.binding == Some(cam) && g.space == AddressSpace::Uniform).count(), 1);
        let (f0, f1) = (&original.entry_points[0].function, &m.entry_points[0].function);
        assert_eq!(f1.arguments.len(), f0.arguments.len() + 1);
        assert_eq!(f1.arguments.last().unwrap().binding, Some(Binding::BuiltIn(BuiltIn::InstanceIndex)));
        assert_eq!(f1.body.len(), f0.body.len() + 2);
        let mut statements = f1.body.iter();
        assert!(matches!(statements.next(), Some(Statement::Emit(_))));
        let Some(Statement::Store { pointer, value }) = statements.next() else { panic!("store") };
        assert!(matches!(f1.expressions[*pointer], Expression::GlobalVariable(h) if h == cb0));
        let Expression::Load { pointer: from } = f1.expressions[*value] else { panic!("load") };
        let Expression::AccessIndex { base: slot, index: 0 } = f1.expressions[from] else { panic!("slot block") };
        let Expression::Access { base, index } = f1.expressions[slot] else { panic!("slot") };
        assert!(matches!(f1.expressions[base], Expression::GlobalVariable(h) if h == instances));
        assert!(matches!(f1.expressions[index], Expression::FunctionArgument(a) if a as usize == f0.arguments.len()));
        assert_eq!(f1.expressions.len(), f0.expressions.len() + 6);
        for (h, e) in f0.expressions.iter() {
            assert_eq!(format!("{e:?}"), format!("{:?}", f1.expressions[h]));
        }
        assert_eq!(format!("{:?}", original.functions), format!("{:?}", m.functions));
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(m).unwrap();
        let mut hlsl = String::new();
        let options = naga::back::hlsl::Options { fake_missing_bindings: true, ..Default::default() };
        naga::back::hlsl::Writer::new(&mut hlsl, &options, &naga::back::hlsl::PipelineOptions::default()).write(m, &info, None).unwrap();
        assert!(hlsl.contains("model_instances") && hlsl.contains("SV_InstanceID"), "{hlsl}");
        let spv = naga::back::spv::write_vec(m, &info, &naga::back::spv::Options::default(), None).unwrap();
        assert!(!spv.is_empty());
    }

    #[test]
    fn block_declared_as_whole_page_is_cut_to_rows_read() {
        let exact = instanced_vertex(&naga::front::wgsl::parse_str(VS).unwrap()).unwrap();
        let page = VS.replace("array<vec4<f32>, 17>", "array<vec4<f32>, 96>");
        let v = instanced_vertex(&naga::front::wgsl::parse_str(&page).unwrap()).unwrap();
        assert_eq!((v.block, v.slot, v.max), (272, 512, 32));
        let hlsl = |m: &naga::Module| {
            let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(m).unwrap();
            let mut out = String::new();
            let options = naga::back::hlsl::Options { fake_missing_bindings: true, ..Default::default() };
            naga::back::hlsl::Writer::new(&mut out, &options, &naga::back::hlsl::PipelineOptions::default()).write(m, &info, None).unwrap();
            out[out.find("model_instances").unwrap()..].to_owned()
        };
        assert_eq!(hlsl(&v.module), hlsl(&exact.module));
    }

    #[test]
    fn shaders_that_cannot_be_instanced_are_refused() {
        let parse = |s: &str| naga::front::wgsl::parse_str(s).unwrap();
        let reads = VS.replace("@location(0) p: vec4<f32>)", "@location(0) p: vec4<f32>, @builtin(instance_index) i: u32)");
        assert!(instanced_vertex(&parse(&reads)).unwrap_err().contains("instance index"));
        let page = VS.replace("array<vec4<f32>, 17>", "array<vec4<f32>, 96>");
        let far = page.replace("cb0.rows[16]", "cb0.rows[32]");
        assert!(instanced_vertex(&parse(&far)).unwrap_err().contains("does not fit"));
        let running = page.replace("cb0.rows[16]", "cb0.rows[u32(p.x)]");
        assert!(instanced_vertex(&parse(&running)).unwrap_err().contains("while the shader runs"));
        let helper = page.replace("cb0.rows[1])", "cb0.rows[u32(p.y)])");
        assert!(instanced_vertex(&parse(&helper)).unwrap_err().contains("while the shader runs"));
        let whole = page.replace("let w = world(p);", "var all = cb0.rows; let w = world(p) + all[u32(p.x)];");
        assert!(instanced_vertex(&parse(&whole)).unwrap_err().contains("as a whole"));
        let none = VS.replace("@group(0) @binding(0)", "@group(0) @binding(1)");
        assert!(instanced_vertex(&parse(&none)).unwrap_err().contains("no uniform CB0"));
        let fragment = "@fragment fn main() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }";
        assert!(instanced_vertex(&parse(fragment)).is_err());
    }
}
