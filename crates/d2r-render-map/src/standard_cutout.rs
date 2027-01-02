//! Cut-out variant of a model pixel shader.
//!
//! A material with `PrimaryAlphaThresholdEnabled` is a cut-out: its program discards
//! pixels whose albedo alpha is below `PrimaryAlphaThreshold`, the first 32-bit word of
//! the material block (PS b4). This transform inserts that discard test into the pipeline's
//! fragment IR while preserving all inputs, bindings, and lighting.
use naga::{BinaryOperator, Binding, BuiltIn, Expression, Handle, ResourceBinding, Span, Statement, TypeInner};

const ALBEDO: ResourceBinding = ResourceBinding { group: 1, binding: 42 };
const MATERIAL: ResourceBinding = ResourceBinding { group: 1, binding: 4 };

fn global(m: &naga::Module, at: ResourceBinding) -> Option<Handle<naga::GlobalVariable>> {
    m.global_variables.iter().find(|(_, g)| g.binding == Some(at)).map(|(h, _)| h)
}

fn steps_to_f32(m: &naga::Module, mut ty: Handle<naga::Type>) -> Option<(usize, bool)> {
    for steps in 0..6 {
        ty = match &m.types[ty].inner {
            TypeInner::Scalar(s) => return (s.width == 4).then_some((steps, *s != naga::Scalar::F32)),
            TypeInner::Vector { scalar, .. } => return (scalar.width == 4).then_some((steps + 1, *scalar != naga::Scalar::F32)),
            TypeInner::Array { base, .. } => *base,
            TypeInner::Struct { members, .. } => members.first()?.ty,
            _ => return None,
        };
    }
    None
}

fn insert(body: &mut naga::Block, expressions: &mut naga::Arena<Expression>, albedo: Handle<naga::GlobalVariable>, material: Handle<naga::GlobalVariable>, steps: usize, bitcast_f32: Option<Handle<naga::Type>>) -> bool {
    for at in 0..body.len() {
        let sample = match &mut body[at] {
            Statement::Emit(range) => range.clone().find(|h| {
                matches!(expressions[*h], Expression::ImageSample { image, gather: None, depth_ref: None, .. }
                    if matches!(expressions[image], Expression::GlobalVariable(g) if g == albedo))
            }),
            Statement::Block(inner) => {
                if insert(inner, expressions, albedo, material, steps, bitcast_f32) {
                    return true;
                }
                None
            }
            _ => None,
        };
        let Some(sample) = sample else { continue };
        let mut pointer = expressions.append(Expression::GlobalVariable(material), Span::UNDEFINED);
        let first = expressions.len();
        for _ in 0..steps {
            pointer = expressions.append(Expression::AccessIndex { base: pointer, index: 0 }, Span::UNDEFINED);
        }
        let mut threshold = expressions.append(Expression::Load { pointer }, Span::UNDEFINED);
        if let Some(ty) = bitcast_f32 {
            threshold = expressions.append(Expression::Bitcast { expr: threshold, ty }, Span::UNDEFINED);
        }
        let alpha = expressions.append(Expression::AccessIndex { base: sample, index: 3 }, Span::UNDEFINED);
        let below = expressions.append(Expression::Binary { op: BinaryOperator::Less, left: alpha, right: threshold }, Span::UNDEFINED);
        let mut test = naga::Block::new();
        test.push(Statement::Emit(expressions.range_from(first)), Span::UNDEFINED);
        let mut accept = naga::Block::new();
        accept.push(Statement::Kill, Span::UNDEFINED);
        test.push(Statement::If { condition: below, accept, reject: naga::Block::new() }, Span::UNDEFINED);
        body.splice(at + 1..at + 1, test);
        return true;
    }
    false
}

/// Returns a validated clone of `module` (single fragment entry point) with an alpha cut-out test.
pub fn cutout_fragment(module: &naga::Module) -> Result<naga::Module, String> {
    let mut m = module.clone();
    let [entry] = m.entry_points.as_slice() else { return Err("expected a single entry point".into()) };
    if entry.stage != naga::ShaderStage::Fragment {
        return Err("expected a fragment stage".into());
    }
    if entry.early_depth_test.is_some() {
        return Err("the shader tests its depth first".into());
    }
    let writes_depth = entry.function.result.as_ref().is_some_and(|r| r.binding == Some(Binding::BuiltIn(BuiltIn::FragDepth)));
    if writes_depth {
        return Err("the shader writes its own depth".into());
    }
    let albedo = global(&m, ALBEDO).ok_or("no albedo texture")?;
    let material = global(&m, MATERIAL).ok_or("no material block")?;
    let (steps, needs_bitcast) = steps_to_f32(&m, m.global_variables[material].ty).ok_or("the material block does not start with a number")?;
    let bitcast_f32 = needs_bitcast.then(|| m.types.insert(naga::Type { name: None, inner: TypeInner::Scalar(naga::Scalar::F32) }, Span::UNDEFINED));
    let mut done = {
        let f = &mut m.entry_points[0].function;
        insert(&mut f.body, &mut f.expressions, albedo, material, steps, bitcast_f32)
    };
    if !done {
        let handles: Vec<_> = m.functions.iter().map(|(h, _)| h).collect();
        for h in handles {
            let f = m.functions.get_mut(h);
            if insert(&mut f.body, &mut f.expressions, albedo, material, steps, bitcast_f32) {
                done = true;
                break;
            }
        }
    }
    if !done {
        return Err("the albedo is not sampled where every pixel passes".into());
    }
    naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all())
        .validate(&m)
        .map_err(|e| format!("the cut-out shader does not validate: {e:?}"))?;
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(body: &str) -> naga::Module {
        naga::front::wgsl::parse_str(&format!(
            "struct Material {{ rows: array<vec4<f32>, 96> }}
            @group(1) @binding(4) var<uniform> material: Material;
            @group(1) @binding(42) var albedo: texture_2d<f32>;
            @group(1) @binding(43) var normal: texture_2d<f32>;
            @group(1) @binding(96) var s: sampler;
            {body}"
        ))
        .unwrap()
    }

    fn kills(b: &naga::Block) -> usize {
        b.iter()
            .map(|s| match s {
                Statement::Kill => 1,
                Statement::If { accept, reject, .. } => kills(accept) + kills(reject),
                Statement::Block(b) => kills(b),
                _ => 0,
            })
            .sum()
    }

    #[test]
    fn cutout_drops_pixels_below_threshold() {
        let m = parse(
            "@fragment fn main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
                let n = textureSample(normal, s, uv);
                let a = textureSample(albedo, s, uv);
                return vec4<f32>(a.rgb * n.r * material.rows[0].w, 1.0);
            }",
        );
        let cut = cutout_fragment(&m).unwrap();
        let f = &cut.entry_points[0].function;
        assert_eq!((kills(&m.entry_points[0].function.body), kills(&f.body)), (0, 1));
        let condition = f.body.iter().find_map(|s| match s { Statement::If { condition, .. } => Some(*condition), _ => None }).unwrap();
        let Expression::Binary { op: BinaryOperator::Less, left, right } = f.expressions[condition] else { panic!("no comparison") };
        let Expression::AccessIndex { base, index: 3 } = f.expressions[left] else { panic!("no alpha") };
        let Expression::ImageSample { image, .. } = f.expressions[base] else { panic!("no sample") };
        let Expression::GlobalVariable(g) = f.expressions[image] else { panic!("no texture") };
        assert_eq!(cut.global_variables[g].name.as_deref(), Some("albedo"));
        let Expression::Load { mut pointer } = f.expressions[right] else { panic!("no threshold") };
        let mut steps = 0;
        while let Expression::AccessIndex { base, index } = f.expressions[pointer] {
            assert_eq!(index, 0);
            (pointer, steps) = (base, steps + 1);
        }
        assert_eq!(steps, 3, "block, row, number");
    }

    #[test]
    fn u32_material_block_is_read_by_its_bits() {
        let m = naga::front::wgsl::parse_str(
            "@group(1) @binding(4) var<uniform> material: array<vec4<u32>, 96>;
            @group(1) @binding(42) var albedo: texture_2d<f32>;
            @group(1) @binding(96) var s: sampler;
            @fragment fn main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
                let a = textureSample(albedo, s, uv);
                return vec4<f32>(a.rgb, f32(material[0].w));
            }",
        )
        .unwrap();
        let cut = cutout_fragment(&m).unwrap();
        let f = &cut.entry_points[0].function;
        let condition = f.body.iter().find_map(|s| match s { Statement::If { condition, .. } => Some(*condition), _ => None }).unwrap();
        let Expression::Binary { op: BinaryOperator::Less, right, .. } = f.expressions[condition] else { panic!("no comparison") };
        let Expression::Bitcast { expr, ty } = f.expressions[right] else { panic!("expected bitcast to f32") };
        assert_eq!(cut.types[ty].inner, TypeInner::Scalar(naga::Scalar::F32));
        assert!(matches!(f.expressions[expr], Expression::Load { .. }));
    }
}
