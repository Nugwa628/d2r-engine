//! Rewrites placement compute shaders so record positions are shifted into our world frame as they are stored.
use naga::{
    AddressSpace, ArraySize, BinaryOperator as Op, Block, Expression as E, Function,
    GlobalVariable, Handle, Literal, Module, ResourceBinding, Scalar, Span, Statement as S,
    StorageAccess, Type, TypeInner, VectorSize,
};
use std::collections::HashMap;
use std::sync::Mutex;

const RECORDS: ResourceBinding = ResourceBinding { group: 2, binding: 0 };
pub const PARAMS_BINDING: u32 = 2;
pub const PARAMS_BYTES: u64 = 16;

pub struct Positions {
    pub record_words: u32,
    pub x: &'static [u32],
    pub z: &'static [u32],
}

pub const GRASS: Positions = Positions { record_words: 40, x: &[0, 4, 16], z: &[2, 6, 18] };
pub const CLUTTER: Positions = Positions { record_words: 8, x: &[0], z: &[2] };

pub fn params(d: [f32; 2], last: [u32; 2]) -> [u8; PARAMS_BYTES as usize] {
    let mut b = [0; PARAMS_BYTES as usize];
    b[4..8].copy_from_slice(&d[0].to_le_bytes());
    b[8..12].copy_from_slice(&d[1].to_le_bytes());
    b[12..].copy_from_slice(&(last[0] | (last[1] << 16)).to_le_bytes());
    b
}

pub fn shift_stores(wgsl: &str, positions: &Positions) -> Result<Module, String> {
    let mut m = naga::front::wgsl::parse_str(wgsl).map_err(|e| e.message().to_string())?;
    let records = m
        .global_variables
        .iter()
        .find(|(_, g)| g.binding == Some(RECORDS))
        .map(|(h, _)| h)
        .ok_or("no records binding")?;
    let g = &m.global_variables[records];
    let words = match m.types[g.ty].inner {
        TypeInner::Array { base, size: ArraySize::Dynamic, stride: 4 } => {
            m.types[base].inner == TypeInner::Scalar(Scalar::U32)
        }
        _ => false,
    };
    if !words
        || !matches!(g.space, AddressSpace::Storage { access } if access.contains(StorageAccess::STORE))
    {
        return Err("the records are no writable array of u32".into());
    }
    if m.global_variables
        .iter()
        .any(|(_, g)| g.binding == Some(ResourceBinding { group: RECORDS.group, binding: PARAMS_BINDING }))
    {
        return Err("the added binding is taken".into());
    }
    if m.functions.iter().any(|(_, f)| {
        f.expressions.iter().any(|(_, e)| matches!(e, E::GlobalVariable(g) if *g == records))
    }) {
        return Err("a helper function uses the records".into());
    }
    let ty = m.types.insert(
        Type { name: None, inner: TypeInner::Vector { size: VectorSize::Quad, scalar: Scalar::U32 } },
        Span::UNDEFINED,
    );
    let f32_ty = m.types.insert(
        Type { name: None, inner: TypeInner::Scalar(Scalar::F32) },
        Span::UNDEFINED,
    );
    let u32_ty = m.types.insert(
        Type { name: None, inner: TypeInner::Scalar(Scalar::U32) },
        Span::UNDEFINED,
    );
    let params = m.global_variables.append(
        GlobalVariable {
            name: Some("record_shift_params".into()),
            space: AddressSpace::Uniform,
            binding: Some(ResourceBinding { group: RECORDS.group, binding: PARAMS_BINDING }),
            ty,
            init: None,
            memory_decorations: Default::default(),
        },
        Span::UNDEFINED,
    );
    let [entry] = m.entry_points.as_mut_slice() else {
        return Err("expected one entry point".into());
    };
    let f = &mut entry.function;
    // Refuse shaders that read records back because reads would observe shifted coordinates.
    let element = |f: &Function, p: Handle<E>| {
        matches!(f.expressions[p], E::Access { base, .. } | E::AccessIndex { base, .. } if matches!(f.expressions[base], E::GlobalVariable(g) if g == records))
    };
    if f.expressions.iter().any(|(_, e)| matches!(e, E::Load { pointer } if element(f, *pointer))) {
        return Err("the program reads its records".into());
    }
    let mut body = std::mem::take(&mut f.body);
    let mut seen = vec![false; positions.record_words as usize];
    rewrite(f, &mut body, &mut |f, out, statement, span| {
        let S::Store { pointer, value } = statement else {
            return match &statement {
                S::Atomic { pointer, .. } if element(f, *pointer) => {
                    Err("an atomic on the records".into())
                }
                S::Call { arguments, .. }
                    if arguments.iter().any(|a| {
                        element(f, *a)
                            || matches!(f.expressions[*a], E::GlobalVariable(g) if g == records)
                    }) =>
                {
                    Err("a call that gets the records".into())
                }
                _ => Ok(out.push(statement, span)),
            };
        };
        let word = match f.expressions[pointer] {
            E::GlobalVariable(g) if g == records => return Err("a store of all records".into()),
            E::AccessIndex { .. } if element(f, pointer) => {
                return Err("a store at a fixed place".into());
            }
            E::Access { index, .. } if element(f, pointer) => {
                remainder(f, index, positions.record_words)
                    .ok_or("a store at an unknown word of its record")?
            }
            _ => return Ok(out.push(S::Store { pointer, value }, span)),
        };
        seen[word as usize] = true;
        let axis = match (positions.x.contains(&word), positions.z.contains(&word)) {
            (true, _) => 1,
            (_, true) => 2,
            _ => return Ok(out.push(S::Store { pointer, value }, span)),
        };
        let base = f.expressions.append(E::GlobalVariable(params), span);
        let first = f.expressions.len();
        let mut add = |e| f.expressions.append(e, span);
        let mut param = |index| {
            let pointer = add(E::AccessIndex { base, index });
            add(E::Load { pointer })
        };
        // XOR with a uniform zero prevents compilers from re-associating float math across the subtraction.
        let (zero, d) = (param(0), param(axis));
        let bits = add(E::Binary { op: Op::ExclusiveOr, left: value, right: zero });
        let stored = add(E::Bitcast { expr: bits, ty: f32_ty });
        let d = add(E::Bitcast { expr: d, ty: f32_ty });
        let moved = add(E::Binary { op: Op::Subtract, left: stored, right: d });
        let value = add(E::Bitcast { expr: moved, ty: u32_ty });
        out.push(S::Emit(f.expressions.range_from(first)), span);
        out.push(S::Store { pointer, value }, span);
        Ok(())
    })?;
    f.body = body;
    if let Some(w) = positions.x.iter().chain(positions.z).find(|w| !seen[**w as usize]) {
        return Err(format!("no store of record word {w}"));
    }
    Ok(m)
}

pub fn reverse_threads(m: &mut Module) -> Result<(), String> {
    use naga::{Binding, BuiltIn};
    let params = m
        .global_variables
        .iter()
        .find(|(_, g)| {
            g.binding == Some(ResourceBinding { group: RECORDS.group, binding: PARAMS_BINDING })
        })
        .map(|(h, _)| h)
        .ok_or("no added constants")?;
    let [entry] = m.entry_points.as_mut_slice() else {
        return Err("expected one entry point".into());
    };
    let id = match entry.function.arguments.as_slice() {
        [a] if a.binding == Some(Binding::BuiltIn(BuiltIn::GlobalInvocationId)) => a.clone(),
        _ => return Err("the program takes more than its thread's place in the dispatch".into()),
    };
    let mut program = std::mem::take(&mut entry.function);
    program.name = Some("placement_thread_body".into());
    program.arguments[0].binding = None;
    let span = Span::UNDEFINED;
    let function = m.functions.append(program, span);
    let mut f = Function {
        name: entry.function.name.clone(),
        arguments: vec![id.clone()],
        ..Default::default()
    };
    let argument = f.expressions.append(E::FunctionArgument(0), span);
    let base = f.expressions.append(E::GlobalVariable(params), span);
    let low = f.expressions.append(E::Literal(Literal::U32(0xffff)), span);
    let sixteen = f.expressions.append(E::Literal(Literal::U32(16)), span);
    let first = f.expressions.len();
    let mut add = |e| f.expressions.append(e, span);
    let [x, y, z] = [0, 1, 2].map(|index| add(E::AccessIndex { base: argument, index }));
    let pointer = add(E::AccessIndex { base, index: 3 });
    let last = add(E::Load { pointer });
    let last_x = add(E::Binary { op: Op::And, left: last, right: low });
    let last_y = add(E::Binary { op: Op::ShiftRight, left: last, right: sixteen });
    let x = add(E::Binary { op: Op::Subtract, left: last_x, right: x });
    let y = add(E::Binary { op: Op::Subtract, left: last_y, right: y });
    let opposite = add(E::Compose { ty: id.ty, components: vec![x, y, z] });
    f.body.push(S::Emit(f.expressions.range_from(first)), span);
    f.body.push(S::Call { function, arguments: vec![opposite], result: None }, span);
    f.body.push(S::Return { value: None }, span);
    entry.function = f;
    Ok(())
}

struct PlacementMemo {
    device: wgpu::Device,
    modules: HashMap<([u8; 32], bool), wgpu::ShaderModule>,
}

static PLACEMENT_MEMO: Mutex<Option<PlacementMemo>> = Mutex::new(None);

fn wgsl_digest(text: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes()).into()
}

pub fn placement_wgsl(
    device: &wgpu::Device,
    label: &str,
    text: &str,
    positions: &Positions,
    reverse: bool,
) -> (wgpu::ShaderModule, bool) {
    if let std::borrow::Cow::Owned(overridden) = crate::shader_checks::resolve_wgsl(label, text) {
        let module = crate::shader_checks::wgsl_module_resolved(
            device,
            label,
            std::borrow::Cow::Owned(overridden),
            true,
            false,
        );
        return (module, false);
    }
    let key = (wgsl_digest(text), reverse);
    {
        let guard = PLACEMENT_MEMO.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(m) = guard.as_ref().filter(|m| m.device == *device) {
            if let Some(module) = m.modules.get(&key) {
                return (module.clone(), true);
            }
        }
    }
    let mut ir = match shift_stores(text, positions) {
        Ok(ir) => ir,
        Err(e) => {
            eprintln!("{label}: positions are moved in a pass of their own ({e})");
            let module = crate::shader_checks::wgsl_module_resolved(
                device,
                label,
                std::borrow::Cow::Borrowed(text),
                false,
                true,
            );
            return (module, false);
        }
    };
    let reversed = if reverse {
        match reverse_threads(&mut ir) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("{label}: thread order kept ({e})");
                false
            }
        }
    } else {
        false
    };
    if reversed {
        println!("{label}: positions are moved as they are stored, near to far");
    } else {
        println!("{label}: positions are moved as they are stored");
    }
    let module = crate::shader_checks::game_module(
        device,
        wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Naga(std::borrow::Cow::Owned(ir)),
        },
    );
    let mut guard = PLACEMENT_MEMO.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().is_none_or(|m| m.device != *device) {
        *guard = Some(PlacementMemo { device: device.clone(), modules: HashMap::new() });
    }
    if let Some(m) = guard.as_mut() {
        m.modules.insert(key, module.clone());
    }
    (module, true)
}

fn rewrite(
    f: &mut Function,
    block: &mut Block,
    each: &mut impl FnMut(&mut Function, &mut Block, S, Span) -> Result<(), String>,
) -> Result<(), String> {
    let mut out = Block::with_capacity(block.len());
    for (mut s, span) in std::mem::take(block).span_into_iter() {
        match &mut s {
            S::Block(b) => rewrite(f, b, each)?,
            S::If { accept, reject, .. } => {
                rewrite(f, accept, each)?;
                rewrite(f, reject, each)?;
            }
            S::Switch { cases, .. } => {
                for c in cases {
                    rewrite(f, &mut c.body, each)?;
                }
            }
            S::Loop { body, continuing, .. } => {
                rewrite(f, body, each)?;
                rewrite(f, continuing, each)?;
            }
            _ => {
                each(f, &mut out, s, span)?;
                continue;
            }
        }
        out.push(s, span);
    }
    *block = out;
    Ok(())
}

fn remainder(f: &Function, e: Handle<E>, m: u32) -> Option<u32> {
    match f.expressions[e] {
        E::Literal(Literal::U32(v)) => Some(v % m),
        E::Binary { op: Op::Add, left, right } => {
            Some((remainder(f, left, m)? + remainder(f, right, m)?) % m)
        }
        E::Binary { op: Op::Multiply, left, right } => {
            let whole = |e| matches!(f.expressions[e], E::Literal(Literal::U32(v)) if v % m == 0);
            (whole(left) || whole(right)).then_some(0)
        }
        E::Binary { op: Op::ShiftRight, left, right } => {
            let E::Literal(Literal::U32(n @ 0..=4)) = f.expressions[right] else { return None };
            let inner = remainder(f, left, m << n)?;
            (inner % (1 << n) == 0).then_some(inner >> n)
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "record_shift_tests.rs"]
mod tests;
