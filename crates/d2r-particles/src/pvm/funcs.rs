//! FunctionCall dispatch: exact port of the reference `execFunctionCall` path for the functions the
//! resolved programs use. Symbols are resolved once at bind time (`FnKind`); anything the port does
//! not implement is refused (fail closed, UNRESOLVED) instead of the reference's warn-and-zero stub.
use super::bind::SamplerKind;
use super::libm;
pub(crate) mod generate;
pub(crate) mod payload;
pub(crate) mod hostguard;
use super::vm::{FloatSlot, Ins, REG_VOID, Run, Rv, SpawnEvent, VmError, VmResult, bank, components, decode_reg, fatal, float_bank, int_bank};

#[derive(Clone, Debug, PartialEq)]
pub enum FnKind {
    Rand,
    EffectAge,
    EffectIsRunning,
    EffectIsRenderingEnabled,
    EffectIsTeleporting,
    Duration,
    SelfKill,
    SelfReadKillBit,
    Generate,
    Trigger,
    InitPayload,
    Kick,
    HasPayloadElement,
    Sample,
    SamplePosition,
    XformL2W { point: bool },
    BuildPayloadElement,
    AppendPayload,
    SceneIntersect,
    ExtractPayload,
    SceneOrientation,
    ViewPosition,
    /// D2R_SOURCE_COMPAT `samplerCurve1:derive_float_pCtxI`.
    CurveDerive,
    /// D2R_EFFECT_ORIENTATION_HOST `effect.orientation_pCtxI`.
    EffectOrientation,
    // stub-path host functions (symbol based)
    W2W,
    W2WDir,
    DxformdtL2W,
    /// `xform_w2l_{f,d}_masked` and `dxformdt_w2l_f_masked`, only under the probe host profile
    /// (`probe_host`); refused otherwise.
    XformW2L { point: bool },
    DxformdtW2L,
    LightAlloc,
    LightKill,
    LightUpdate,
    /// `vvAllocateDecal_SI(bool IsInfinite)`, `vvKillDecalImmediate_SI(int2)`,
    /// `vvUpdateDecal_SI(int2, bool)`: the decal pool, same rules as the light pool (native vectors).
    DecalAlloc,
    DecalKill,
    DecalUpdate,
    /// D2R beta host value (`_pksi_vvGetVfxAttenuation_SI_float3` = 1, `sim.lodQueryPoint_float3_pCtxS` = 0).
    BetaHost(f32),
    ScalarNoise,
    // ---- 904 (doomknight3 ambient orbs) ----
    /// `dispatchSpecial` rotate / radians.rotate (axis-angle with 3+ args, else orientation).
    Rotate,
    /// `dispatchOrientationAxis` (0 side, 1 up, 2 forward).
    OrientationAxis(u8),
    /// `dispatchViewAxis` (camera basis column, sign); view.direction = (1, +1).
    ViewAxis(u8, f32),
    /// `dispatchEffectAxis` (normalised sceneL2W column, sign).
    EffectAxis(u8, f32),
    EffectPosition,
    /// pvmfn: `effect.velocity_pCtxI` (the owner interpolation helper on the owner velocity pair,
    /// current / previous, row 0). See [`owner_lerp`].
    EffectVelocity,
    /// pvmfn: `_pksi_vvHasTeleported_SI`: the manager teleport byte as a bool.
    HasTeleported,
    /// pvmfn: `_pksi_vvUpdateTeleportLight_SI_int2_bool_bool_float3_pCtxS`.
    TeleportLightUpdate,
    /// `_pksi_vvCreateAnimatedModelInstance_SI_pCtxI` -> int4 ids (`model`).
    ModelCreate,
    /// `_pksi_vvDestroyAnimatedModelInstance_SI_int4_bool_pCtxI` (int4 ids, bool) -> void.
    ModelDestroy,
    Vrand,
    Hsv2Rgb,
    Rgb2Hsv,
    OrientationMult,
    /// `dispatchNoise` (simplex 1..4D).
    Noise,
    /// Reference warn-and-zero stub (`stubFunctionCall`): reproduced only for symbols verified against the
    /// probe and only when the instance opts in (`InstanceConfig::allow_reference_stubs`). D2R semantics UNRESOLVED.
    ReferenceStub(String),
    /// Not ported (or a reference warn-and-zero stub): refused.
    Unported(String),
}
/// Reference stubs (no dispatcher in the reference runtime) reproduced as zero writes; each one was checked
/// byte-for-byte against probe captures (S/orbvm904). The in-game value is UNRESOLVED.
pub const VERIFIED_REFERENCE_STUBS: [&str; 1] = ["view.axisSide_int_SceneCtx"];
const MANGLE: [&str; 27] = [
    "int", "int2", "int3", "int4", "uint", "uint2", "uint3", "uint4", "float", "float2", "float3", "float4", "bool", "bool2", "bool3", "bool4", "half", "half2", "half3", "half4",
    "quaternion", "orientation", "pCtxS", "pCtxI", "SceneCtx", "RandCtx", "SI",
];
/// `canonicalizeSymbol`
/// skills: reference `EffectAxis(col, sign)` (Z up: side 0, forward 1, up 2) as the native selector-0
/// column and sign (Y up: side 0, up 1, forward -2). Up / Forward: probe `native_axis` (SOURCE on identity
/// owners); side and the negated forms from the same table (HYPOTHESIS).
pub fn native_axis(col: u8, sign: f32) -> (u8, f32) {
    match col {
        2 => (1, sign),
        1 => (2, -sign),
        c => (c, sign),
    }
}

/// skills: `scene.orientation_fu_norm(forward, up)` as the rotation whose Z axis is `forward` and Y axis is
/// `up` (orthonormalised, X = Y x Z). Reproduces the captured selector-0 cases (`probe_host::scene_orientation`):
/// (0,0,1)/(0,1,0) -> identity, (0,0,-1)/(0,1,0) -> (0,1,0,0), (0,1,0)/(0,0,1) -> (0,h,h,0). `None` when forward
/// is zero or parallel to up (caller keeps the reference rule).
pub fn look_fu(f: [f32; 3], u: [f32; 3]) -> Option<[f32; 4]> {
    let n = |v: [f32; 3]| -> Option<[f32; 3]> {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        (l > 1e-12 && l.is_finite()).then(|| [v[0] / l, v[1] / l, v[2] / l])
    };
    let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let z = n(f)?;
    let x = n(cross(u, z))?;
    let y = cross(z, x);
    // Rotation matrix with columns x, y, z: m[row][col].
    let m = [[x[0], y[0], z[0]], [x[1], y[1], z[1]], [x[2], y[2], z[2]]];
    let tr = m[0][0] + m[1][1] + m[2][2];
    let q = if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [(m[2][1] - m[1][2]) / s, (m[0][2] - m[2][0]) / s, (m[1][0] - m[0][1]) / s, 0.25 * s]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
        [0.25 * s, (m[0][1] + m[1][0]) / s, (m[0][2] + m[2][0]) / s, (m[2][1] - m[1][2]) / s]
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
        [(m[0][1] + m[1][0]) / s, 0.25 * s, (m[1][2] + m[2][1]) / s, (m[0][2] - m[2][0]) / s]
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
        [(m[0][2] + m[2][0]) / s, (m[1][2] + m[2][1]) / s, 0.25 * s, (m[1][0] - m[0][1]) / s]
    };
    Some(q.map(|c| if c == 0.0 { 0.0 } else { c }))
}

pub fn canonical(sym: &str) -> &str {
    let mut s = match sym.rfind(':') {
        Some(c) => &sym[c + 1..],
        None => sym,
    };
    while let Some(us) = s.rfind('_') {
        if !MANGLE.contains(&&s[us + 1..]) {
            break;
        }
        s = &s[..us];
    }
    s
}
pub fn resolve(symbol: &str) -> FnKind {
    use FnKind::*;
    if symbol == "self.readKillBit_pCtxS" {
        return SelfReadKillBit;
    }
    if symbol == "samplerCurve1:derive_float_pCtxI" {
        return CurveDerive;
    }
    if symbol == "effect.orientation_pCtxI" {
        return EffectOrientation;
    }
    let canon = canonical(symbol);
    // dispatchSpecial (the D2R_ICE_NATIVE_AXIS_SELECTOR path is outside the 887/904 flag set).
    let special = match canon {
        "rotate" | "radians.rotate" => Some(Rotate),
        "orientation_axisSide" => Some(OrientationAxis(0)),
        "orientation_axisUp" => Some(OrientationAxis(1)),
        "orientation_axisForward" => Some(OrientationAxis(2)),
        "view.axisLeft" => Some(ViewAxis(0, -1.0)),
        "view.axisRight" => Some(ViewAxis(0, 1.0)),
        "view.axisDown" => Some(ViewAxis(2, -1.0)),
        "view.axisUp" => Some(ViewAxis(2, 1.0)),
        "view.axisBackward" => Some(ViewAxis(1, -1.0)),
        "view.axisForward" => Some(ViewAxis(1, 1.0)),
        "effect.axisLeft" => Some(EffectAxis(0, -1.0)),
        "effect.axisRight" => Some(EffectAxis(0, 1.0)),
        "effect.axisDown" => Some(EffectAxis(2, -1.0)),
        "effect.axisUp" => Some(EffectAxis(2, 1.0)),
        "effect.axisBackward" => Some(EffectAxis(1, -1.0)),
        "effect.axisForward" => Some(EffectAxis(1, 1.0)),
        "effect.axisSide" => Some(EffectAxis(0, 1.0)),
        "effect.axisVertical" => Some(EffectAxis(2, 1.0)),
        "effect.axisDepth" => Some(EffectAxis(1, 1.0)),
        _ => None,
    };
    if let Some(k) = special {
        return k;
    }
    let k = match canon {
        "vrand" => Some(Vrand),
        "hsv2rgb" => Some(Hsv2Rgb),
        "rgb2hsv" => Some(Rgb2Hsv),
        "orientation_mult" => Some(OrientationMult),
        "noise" => Some(Noise),
        "view.direction" => Some(ViewAxis(1, 1.0)),
        "effect.position" => Some(EffectPosition),
        "effect.velocity" => Some(EffectVelocity),
        "rand" => Some(Rand),
        "effect.age" => Some(EffectAge),
        "effect.isRunning" => Some(EffectIsRunning),
        "effect.isRenderingEnabled" => Some(EffectIsRenderingEnabled),
        "effect.isTeleporting" => Some(EffectIsTeleporting),
        "duration" => Some(Duration),
        "self.kill" => Some(SelfKill),
        "generate" => Some(Generate),
        "trigger" => Some(Trigger),
        "initPayload" => Some(InitPayload),
        "kick" => Some(Kick),
        "hasPayloadElement" => Some(HasPayloadElement),
        "sample" => Some(Sample),
        "samplePosition" => Some(SamplePosition),
        "xform_l2w_f_masked" => Some(XformL2W { point: true }),
        "xform_l2w_d_masked" => Some(XformL2W { point: false }),
        "xform_w2l_f_masked" => Some(XformW2L { point: true }),
        "xform_w2l_d_masked" => Some(XformW2L { point: false }),
        "view.position" => Some(ViewPosition),
        _ => None,
    };
    if let Some(k) = k {
        return k;
    }
    if canon.starts_with("buildPayloadElement") {
        return BuildPayloadElement;
    }
    if canon.starts_with("appendPayload") {
        return AppendPayload;
    }
    if canon.starts_with("scene.intersect") {
        return SceneIntersect;
    }
    if canon.starts_with("extractPayloadElement") {
        return ExtractPayload;
    }
    if canon.starts_with("scene.orientation") {
        return SceneOrientation;
    }
    match symbol {
        "xform_w2w_f_masked_float3_int_pCtxS" => W2W,
        "xform_w2w_d_masked_float3_int_pCtxS" => W2WDir,
        "dxformdt_l2w_f_masked_float3_int_pCtxS" => DxformdtL2W,
        "dxformdt_w2l_f_masked_float3_int_pCtxS" => DxformdtW2L,
        "_pksi_vvAllocateLight_SI_pCtxS" => LightAlloc,
        "_pksi_vvKillLightImmediate_SI_int2_pCtxS" => LightKill,
        "_pksi_vvUpdateLight_SI_int2_bool_pCtxS" => LightUpdate,
        "_pksi_vvUpdateTeleportLight_SI_int2_bool_bool_float3_pCtxS" => TeleportLightUpdate,
        "_pksi_vvHasTeleported_SI" => HasTeleported,
        "_pksi_vvCreateAnimatedModelInstance_SI_pCtxI" => ModelCreate,
        "_pksi_vvDestroyAnimatedModelInstance_SI_int4_bool_pCtxI" => ModelDestroy,
        "_pksi_vvAllocateDecal_SI_bool_pCtxS" => DecalAlloc,
        "_pksi_vvKillDecalImmediate_SI_int2_pCtxS" => DecalKill,
        "_pksi_vvUpdateDecal_SI_int2_bool_pCtxS" => DecalUpdate,
        "_pksi_vvGetVfxAttenuation_SI_float3" => BetaHost(1.0),
        "sim.lodQueryPoint_float3_pCtxS" => BetaHost(0.0),
        "fast.noise_float" => ScalarNoise,
        s if VERIFIED_REFERENCE_STUBS.contains(&s) => ReferenceStub(symbol.into()),
        _ => Unported(symbol.into()),
    }
}

fn is_handle(reg: u32) -> bool {
    reg != REG_VOID && decode_reg(reg).bank == bank::HANDLE
}
fn read_kill_bit(ins: &Ins, prog: &super::bind::Program, scratch: &super::vm::Scratch) -> VmResult<Rv> {
    let [8, ctx] = ins.extra.as_slice() else {
        return fatal("self.readKillBit requires one particle context");
    };
    if ins.o[0] != 6
        || ins.o[1] != u32::MAX
        || ins.o[3] != 1
        || !is_handle(*ctx)
        || !scratch.handle_regs.iter().any(|&(reg, slot)| {
            reg == *ctx && prog.externals.iter().any(|b| {
                b.slot == slot && b.name == "ParticleContextS" && b.native_type == u32::MAX
            })
        })
        || decode_reg(ins.o[4]).bank != bank::BOOL
    {
        return fatal("self.readKillBit requires a particle context and scalar bool result");
    }
    Ok(Rv::scalar_i(if scratch.self_kill { -1 } else { 0 }))
}
fn source_w2l_point(symbol: &str) -> Option<bool> {
    match symbol {
        "xform_w2l_f_masked_float3_int_pCtxS" => Some(true),
        "dxformdt_w2l_f_masked_float3_int_pCtxS" => Some(false),
        _ => None,
    }
}

fn source_w2l_kinds(program: &super::EffectProgram) -> impl Iterator<Item = bool> {
    program.layers.iter().flat_map(|layer| layer.scopes()).flat_map(|scope| &scope.functions)
        .filter_map(|function| source_w2l_point(&function.symbol))
}

pub(crate) fn requires_context(program: &super::EffectProgram) -> bool {
    source_w2l_kinds(program).next().is_some()
}

pub(crate) fn requires_point_context(program: &super::EffectProgram) -> bool {
    source_w2l_kinds(program).any(|point| point)
}

fn value_arg_count(ins: &Ins) -> u32 {
    (0..ins.o[3] as usize).filter(|i| ins.extra.get(i * 2 + 1).is_some_and(|&r| !is_handle(r))).count() as u32
}
fn read_value_arg(r: &Run, ins: &Ins, n: u32) -> VmResult<Option<Rv>> {
    let mut seen = 0;
    for i in 0..ins.o[3] as usize {
        let Some(&reg) = ins.extra.get(i * 2 + 1) else { continue };
        if is_handle(reg) {
            continue;
        }
        if seen == n {
            return r.read(reg).map(Some);
        }
        seen += 1;
    }
    Ok(None)
}
fn eval_scene_intersect(
    r: &Run,
    ins: &Ins,
    collider: super::SceneCollider,
) -> VmResult<Option<super::SceneHit>> {
    let Some(origin_rv) = read_value_arg(r, ins, 0)? else {
        return Ok(None);
    };
    let Some(dir_rv) = read_value_arg(r, ins, 1)? else {
        return Ok(None);
    };
    let Some(len_rv) = read_value_arg(r, ins, 2)? else {
        return Ok(None);
    };
    if let Some(a3) = read_value_arg(r, ins, 3)? {
        if a3.b == bank::BOOL {
            if a3.l[0] == 0 {
                return Ok(None);
            }
        } else if a3.b == bank::FLOAT {
            // Sweep overload (`scene.intersectExt`): optional bool lane mask follows radius at arg 4.
            if let Some(a4) = read_value_arg(r, ins, 4)?
                && a4.b == bank::BOOL
                && a4.l[0] == 0
            {
                return Ok(None);
            }
        }
    }
    let origin = [origin_rv.f(0), origin_rv.f(1), origin_rv.f(2)];
    let dir = [dir_rv.f(0), dir_rv.f(1), dir_rv.f(2)];
    let length = len_rv.f(0);
    Ok(collider.intersect(origin, dir, length))
}
fn obj_slot(_r: &Run, ins: &Ins) -> Option<u32> {
    // V2.9 bindings have symbolSlot unbound: the instruction's object operand is used.
    let s = ins.o[1];
    (s != u32::MAX).then_some(s)
}
/// `resolveKickEventIdFromObjSlot`
fn kick_event(r: &Run, ins: &Ins) -> Option<u32> {
    let s = obj_slot(r, ins)? as u16;
    let b = r.prog.externals.iter().find(|b| b.slot == s)?;
    let c = b.resolved_slot() as usize;
    r.ext.get(c).map(|v| v.l[0])
}
/// `resolveEventChannelName` (D2R_SOURCE_COMPAT fallback to the object operand).
fn channel<'a>(r: &'a Run, ins: &Ins) -> &'a str {
    let Some(s) = obj_slot(r, ins) else { return "" };
    r.prog.externals.iter().find(|b| b.slot == s as u16).map(|b| b.name.as_str()).unwrap_or("")
}
/// `resolveTargetSampler`
fn target_sampler<'a>(r: &'a Run, ins: &Ins) -> Option<&'a super::bind::Sampler> {
    if let Some(index) = ins.sampler_index {
        return r.layer.samplers.get(usize::from(index.get() - 1));
    }
    let s = obj_slot(r, ins)? as u16;
    let name = &r.prog.externals.iter().find(|b| b.slot == s)?.name;
    if name.is_empty() {
        return None;
    }
    r.layer.samplers.iter().find(|x| &x.name == name)
}
#[inline]
fn unit12(raw: u32) -> f32 {
    f32::from_bits((raw >> 9) | 0x3F80_0000)
}

/// 904 diagnostic trace (PVM_TRACE=<file>, PVM_TRACE_AGE=<max effect age>): same line format as the
/// probe_t `D2R_TRACE` trace. Read-only.
fn trace_sink() -> Option<&'static (std::sync::Mutex<std::io::BufWriter<std::fs::File>>, f32)> {
    static T: std::sync::OnceLock<Option<(std::sync::Mutex<std::io::BufWriter<std::fs::File>>, f32)>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let p = std::env::var("PVM_TRACE").ok()?;
        let age = std::env::var("PVM_TRACE_AGE").ok().and_then(|v| v.parse().ok()).unwrap_or(1e30);
        Some((std::sync::Mutex::new(std::io::BufWriter::new(std::fs::File::create(p).ok()?)), age))
    })
    .as_ref()
}
pub fn flush_trace() {
    if let Some((w, _)) = trace_sink() {
        use std::io::Write;
        let _ = w.lock().unwrap().flush();
    }
}
pub fn call(ins: &Ins, r: &mut Run) -> VmResult<()> {
    let Some((w, max_age)) = trace_sink() else { return call_inner(ins, r) };
    if r.host.effect_age > *max_age {
        return call_inner(ins, r);
    }
    use std::fmt::Write as _;
    let sym = r.prog.functions.get(ins.o[2] as usize).map(|f| f.symbol.as_str()).unwrap_or("");
    let mut s = format!("T {:08x} {} {}", r.host.effect_age.to_bits(), r.p.self_id, sym);
    for i in 0..ins.o[3] as usize {
        match r.arg(ins, i) {
            Ok(a) => {
                let _ = write!(s, " a{i}={}/{}:{:08x},{:08x},{:08x},{:08x}", a.b, a.n, a.l[0], a.l[1], a.l[2], a.l[3]);
            }
            Err(_) => {
                let _ = write!(s, " a{i}=?");
            }
        }
    }
    let res = call_inner(ins, r);
    let ret = ins.o[4];
    if ret != REG_VOID {
        if let Ok(v) = r.read(ret) {
            let _ = write!(s, " r={:08x},{:08x},{:08x},{:08x}", v.l[0], v.l[1], v.l[2], v.l[3]);
        }
    }
    use std::io::Write;
    let _ = writeln!(w.lock().unwrap(), "{s}");
    res
}
fn call_inner(ins: &Ins, r: &mut Run) -> VmResult<()> {
    let ext = ins.o[2] as usize;
    let Some(fb) = r.prog.functions.get(ext) else { return fatal("FunctionCall: unresolved symbol slot (reference stub)") };
    let ret = ins.o[4];
    let mut out = Rv { l: [0; 4], n: 1, b: bank::FLOAT };
    use FnKind::*;
    if let Some(source)=r.source {
        source.validate().map_err(|e|super::vm::VmError(e.0))?;
        if matches!(fb.kind,EffectIsRunning|EffectIsRenderingEnabled|EffectIsTeleporting) {
            if ins.o[3]!=1||ins.extra.len()!=2 {return fatal("source lifecycle signature requires actual pCtxI argument");}
            let value=source.lifecycle(&fb.symbol).map_err(|e|super::vm::VmError(e.0))?;
            if ret==REG_VOID {return Ok(());}
            return r.write(ret,Rv::scalar_i(if value {-1}else{0}));
        }
        match fb.kind {
            LightAlloc=>{let(a,b)=source.allocate_light().map_err(|e|super::vm::VmError(e.0))?;return write_ints(r,ret,a,b);},
            LightKill|LightUpdate=>{
                if ins.o[3]<1{return fatal("source light handle argument missing");}
                let h=r.arg(ins,0)?;
                if fb.kind==LightKill {return write_ints(r,ret,source.kill_light(h.i(0),h.i(1)),0);}
                if ins.o[3]<2{return fatal("source light isDead argument missing");}
                source.update_light(h.i(0),h.i(1),r.arg(ins,1)?.l[0]!=0).map_err(|e|super::vm::VmError(e.0))?;return Ok(());
            },_=>{}
        }
    }
    if r.context.is_some() && matches!(fb.kind,EffectAxis(..)|EffectOrientation|SceneOrientation) {
        let source=r.source.ok_or_else(||super::vm::VmError("NeedInput: source orientation actual pCtxI/provider absent".into()))?;
        source.validate().map_err(|e|super::vm::VmError(e.0))?;
        if let Some(phase)=r.context.and_then(|c|c.phase()){phase.require_call(r.layer,r.prog).map_err(|e|super::vm::VmError(e.0))?;}
        let coordinates=source.owner().context().coordinates().map_err(|e|super::vm::VmError(e.0))?;
        let result=match fb.symbol.as_str() {
            "effect.axisUp_pCtxI"|"effect.axisForward_pCtxI"=>{
                if ins.o[3]!=1 || ins.extra.len()!=2 {return fatal("source pCtxI axis signature");}
                let v=source.axis(&fb.symbol,r.layer.id as usize,r.lane).map_err(|e|super::vm::VmError(e.0))?;
                return r.write(ret,float3(v));
            },
            "effect.orientation_pCtxI"=>{
                if ins.o[3]!=1 || ins.extra.len()!=2 {return fatal("source pCtxI orientation signature");}
                source.orientation_field(r.layer.id as usize,r.lane)
            },
            "scene.orientation_f_norm_float3"=>{
                if ins.o[3]!=1 || ins.extra.len()!=2 {return fatal("source F orientation signature");}
                let f=r.arg(ins,0)?;if f.n!=3{return fatal("source F requires float3");}
                coordinates.forward([f.f(0),f.f(1),f.f(2)])
            },
            "scene.orientation_fu_norm_float3_float3"=>{
                if ins.o[3]!=2 || ins.extra.len()!=4 {return fatal("source FU orientation signature");}
                let f=r.arg(ins,0)?;let u=r.arg(ins,1)?;
                if f.n!=3 || u.n!=3 {return fatal("source FU requires two float3 operands");}
                coordinates.forward_up([f.f(0),f.f(1),f.f(2)],[u.f(0),u.f(1),u.f(2)])
            },_=>return fatal("uncharacterized strict source orientation symbol"),
        }.map_err(|e|super::vm::VmError(format!("{} layer {} UID {}: {}",fb.symbol,r.layer.id,r.layer.source_uid,e.0)))?;
        let mut out=Rv::typed(bank::FLOAT4,4);for i in 0..4 {out.setf(i,result[i]);}return r.write(ret,out);
    }
    if let Some(h) = r.probe_state.copied() {
        match &fb.kind {
            // probe: reference warn-and-zero stubs (`stubFunctionCall`), no 887b host.
            DxformdtL2W | DxformdtW2L | LightAlloc | LightKill | LightUpdate | DecalAlloc | DecalKill | DecalUpdate | TeleportLightUpdate => {
                if ret == REG_VOID {
                    return Ok(());
                }
                let d = decode_reg(ret);
                return r.write(ret, Rv::typed(d.bank, components(d.bank)));
            }
            W2W => return probe_w2w(r, ins, &h, ret),
            _ => {}
        }
    }
    if let Some(ctx) = r.context {
        if let Some(point) = source_w2l_point(&fb.symbol) {
            if ins.o[3] < 2 {
                return fatal("source W2L vector/mask operands missing");
            }
            let vector = r.arg(ins, 0)?;
            let mask = r.arg(ins, 1)?.i(0);
            if vector.n != 3 {
                return fatal("source W2L requires actual float3 operand");
            }
            let input = [vector.f(0), vector.f(1), vector.f(2)];
            if point && let Some(phase) = ctx.phase() {
                phase.require_call(r.layer, r.prog).map_err(|error| super::vm::VmError(error.0))?;
            }
            let result = if point && matches!(mask, 0x43 | 0x4b) {
                let actual_context = |reg| {
                    is_handle(reg) && r.s.handle_regs.iter().any(|&(loaded, slot)| {
                        loaded == reg && r.prog.externals.iter().any(|binding| {
                            binding.slot == slot && binding.name == "ParticleContextS"
                                && binding.native_type == u32::MAX
                        })
                    })
                };
                let exact_args = match ins.extra.as_slice() {
                    [24, vector, 0, mask_reg, 8, context] => {
                        decode_reg(*vector).bank == bank::FLOAT3
                            && decode_reg(*mask_reg).bank == bank::PTR
                            && actual_context(*context)
                    }
                    _ => false,
                };
                if !exact_args || ins.o[0] != 6 || ins.o[1] != u32::MAX || ins.o[3] != 3
                    || ret == REG_VOID || decode_reg(ret).bank != bank::FLOAT3
                {
                    return fatal(format!("point{mask} requires the source Float3/int/ParticleContextS packet"));
                }
                if mask == 0x43 {
                    ctx.point67_at(input, r.layer.id as usize, r.lane)
                } else {
                    ctx.point75_at(input, r.layer.id as usize, r.lane)
                }
            } else if point {
                ctx.point107_at(mask, input, Some((r.layer.id as usize, r.lane)))
            } else {
                ctx.derivative107(mask, input, r.payload)
            }.map_err(|error| super::vm::VmError(format!(
                "{} layer {} UID {}: {}", fb.symbol, r.layer.id, r.layer.source_uid, error.0,
            )))?;
            return r.write(ret, float3(result));
        }
        if matches!(fb.kind, DecalAlloc | DecalKill | DecalUpdate | ModelCreate | ModelDestroy
            | TeleportLightUpdate | HasTeleported | CurveDerive)
        {
            return hostguard::refuse(ins, r, &fb.symbol);
        }
    }
    match &fb.kind {
        DxformdtW2L => return fatal("dxformdt_w2l_f_masked: needs the probe host profile (UNRESOLVED)"),
        XformW2L { point } => match r.probe_state.copied() {
            Some(h) => probe_xform_w2l(r, ins, &h, *point, &mut out)?,
            None => return fatal("xform_w2l_*_masked: needs the probe host profile (UNRESOLVED)"),
        },
        // ---- stub-path host functions write their own result (plain writeDst) ----
        W2W | W2WDir | DxformdtL2W => {
            if ins.o[3] < 2 {
                return fatal("887b transform arguments");
            }
            let p = r.arg(ins, 0)?;
            let m = r.arg(ins, 1)?;
            if p.n != 3 {
                return fatal("887b transform arguments");
            }
            let mask = m.l[0];
            let pin = [p.f(0), p.f(1), p.f(2)];
            let o = if fb.kind == W2W {
                let pose = super::native_host::Pose { t: [0.0; 3], q: r.owner.q };
                let (cur, prev) = if r.owner.posed { (&r.owner.cur, &r.owner.prev) } else { (&pose, &pose) };
                super::native_host::w2w(mask, r.owner.has_owner || r.owner.posed, cur, prev, pin).ok_or_else(|| super::vm::VmError("887b xform_w2w mask without original evidence (refused)".into()))?
            } else if fb.kind == W2WDir {
                let pose = super::native_host::Pose { t: [0.0; 3], q: r.owner.q };
                let (cur, prev) = if r.owner.posed { (&r.owner.cur, &r.owner.prev) } else { (&pose, &pose) };
                super::native_host::w2w_dir(mask, r.owner.has_owner || r.owner.posed, cur, prev, pin).ok_or_else(|| super::vm::VmError("887b xform_w2w_d mask without original evidence (refused)".into()))?
            } else {
                // A present event takes precedence over birth tags, even when empty.
                // Preserve the historical adapter for legacy instances.
                let payload = if r.context.is_some() {r.payload.is_some()} else {r.p.spawn_position_payload_id != 0 || r.p.spawn_orientation_payload_id != 0};
                if let Some(context) = r.context.filter(|_| mask == 19) {
                    if ins.o[3] != 3 || ins.extra.len() != 6 { return fatal("source derivative19 requires exact float3/int/pCtxS signature"); }
                    if let Some(phase) = context.phase() { phase.require_call(r.layer,r.prog).map_err(|e|super::vm::VmError(e.0))?; }
                    context.derivative19(mask as i32, pin, r.payload).map_err(|e|super::vm::VmError(format!("source derivative19 layer {} UID {}: {}",r.layer.id,r.layer.source_uid,e.0)))?
                } else if mask == 19 {
                    let pose = super::native_host::Pose { t: [0.0; 3], q: r.owner.q };
                    let (cur, prev) = if r.owner.posed { (&r.owner.cur, &r.owner.prev) } else { (&pose, &pose) };
                    let pin = super::context::scale_local(pin, r.owner.scale);
                    super::native_host::dxformdt_l2w_19(r.owner.has_owner || r.owner.posed, payload, cur, prev, r.owner.step_dt, pin, r.owner.velocity)
                } else {
                    super::native_host::dxformdt_l2w(mask, r.owner.has_owner || r.owner.posed, payload, r.owner.velocity).ok_or_else(|| super::vm::VmError(if r.context.is_some() {format!("887b dxformdt_l2w mask {mask} layer {} UID {} without original evidence (refused)",r.layer.id,r.layer.source_uid)} else {"887b dxformdt_l2w mask without original evidence (refused)".into()}))?
                }
            };
            if ret == REG_VOID {
                return Ok(());
            }
            if decode_reg(ret).bank != bank::FLOAT3 {
                return fatal("887b host function requires float3 return");
            }
            let mut v = Rv::typed(bank::FLOAT3, 3);
            for i in 0..3 {
                v.setf(i, o[i]);
            }
            return r.write(ret, v);
        }
        LightAlloc => {
            let (a, b) = r.lights.alloc(r.effect_id);
            return write_ints(r, ret, a, b);
        }
        // Object-effect model instances.
        ModelCreate => {
            let renderers: Vec<bool> = r.layer.renderers.iter().filter_map(|x| x.model).collect();
            let ids = r.models.create(&renderers);
            if ret == REG_VOID {
                return Ok(());
            }
            let d = decode_reg(ret);
            let mut o = Rv::typed(d.bank, components(d.bank));
            for (k, id) in ids.iter().enumerate().take(o.n as usize) {
                o.seti(k, *id);
            }
            return r.write(ret, o);
        }
        ModelDestroy => {
            if ins.o[3] < 2 {
                return fatal("vvDestroyAnimatedModelInstance_SI arguments (int4, bool)");
            }
            let (ids, kill) = (r.arg(ins, 0)?, r.arg(ins, 1)?);
            if kill.l[0] != 0 {
                let mut v = [super::model::INVALID; 4];
                for (k, x) in v.iter_mut().enumerate().take(ids.n as usize) {
                    *x = ids.i(k);
                }
                r.models.destroy(v);
            }
            return Ok(());
        }
        DecalAlloc => {
            // Wrapper: the optional IsInfinite byte, false for an empty input.
            let infinite = if ins.o[3] >= 1 { r.arg(ins, 0)?.l[0] != 0 } else { false };
            let (a, b) = r.decals.alloc_with(r.effect_id, infinite);
            return write_ints(r, ret, a, b);
        }
        DecalKill | DecalUpdate => {
            if ins.o[3] < 1 {
                return fatal("decal handle");
            }
            let h = r.arg(ins, 0)?;
            let (uid, slot) = (h.i(0), h.i(1));
            if fb.kind == DecalKill {
                let k = r.decals.kill(uid, slot, r.effect_id);
                return write_ints(r, ret, k, 0);
            }
            if ins.o[3] < 2 {
                return fatal("decal isDead");
            }
            let dead = r.arg(ins, 1)?;
            // hostFlag: the same virtual call as the lights, producer UNRESOLVED: host policy 0.
            r.decals.update(uid, slot, r.effect_id, 0, dead.l[0] != 0);
            return Ok(());
        }
        LightKill | LightUpdate => {
            if ins.o[3] < 1 {
                return fatal("887b light handle");
            }
            let h = r.arg(ins, 0)?;
            let (uid, slot) = (h.i(0), h.i(1));
            if fb.kind == LightKill {
                let k = r.lights.kill(uid, slot, r.effect_id);
                return write_ints(r, ret, k, 0);
            }
            if ins.o[3] < 2 {
                return fatal("887b light isDead");
            }
            let dead = r.arg(ins, 1)?;
            // hostFlag producer UNRESOLVED (887r C.1): host policy 0.
            r.lights.update(uid, slot, r.effect_id, 0, dead.l[0] != 0);
            return Ok(());
        }
        TeleportLightUpdate => {
            // Wrapper `(int2 UIDHandle, bool IsDead, bool HasOverlay, float3 TeleportPosition) ->
            // float3 FinalPosition`: FinalPosition = TeleportPosition, then the light helper
            // (the `vvUpdateLight` helper) with flag = (hostFlag != 0 || HasOverlay). hostFlag is the
            // same virtual call as `vvUpdateLight`: producer UNRESOLVED (887r C.1), host policy 0.
            if ins.o[3] < 4 {
                return fatal("vvUpdateTeleportLight arguments");
            }
            let h = r.arg(ins, 0)?;
            let dead = r.arg(ins, 1)?;
            let overlay = r.arg(ins, 2)?;
            let tp = r.arg(ins, 3)?;
            let pos = [tp.f(0), tp.f(1), tp.f(2)];
            let host_flag: u8 = 0;
            let flag = host_flag != 0 || overlay.l[0] as u8 != 0;
            r.lights.update(h.i(0), h.i(1), r.effect_id, flag as i32, dead.l[0] as u8 != 0);
            return finish(r, ret, float3(pos));
        }
        BetaHost(v) => {
            #[cfg(test)]
            hostguard::record(ins,r,&fb.symbol);
            if r.context.is_some() || r.source.is_some() {
                return hostguard::refuse(ins,r,&fb.symbol);
            }
            if ret == REG_VOID {
                return Ok(());
            }
            let b = super::lod::applied();
            let v = if b != 0.0 && fb.symbol == super::lod::SYMBOL { *v + b } else { *v };
            let d = decode_reg(ret);
            let mut o = Rv::typed(d.bank, components(d.bank));
            for l in &mut o.l {
                *l = v.to_bits();
            }
            return r.write(ret, o);
        }
        ScalarNoise => {
            let input = if ins.o[3] == 1 { Some(r.arg(ins, 0)?) } else { None };
            let Some(input) = input.filter(|i| i.n == 1 && i.b == bank::FLOAT) else { return fatal("Source scalar noise requires one scalar argument") };
            if ret == REG_VOID {
                return Ok(());
            }
            let d = decode_reg(ret);
            if components(d.bank) != 1 || d.bank != bank::FLOAT {
                return fatal("Source scalar noise requires scalar return");
            }
            let mut o = Rv::typed(d.bank, 1);
            o.setf(0, super::noise::d2r_source_scalar_noise(input.f(0)));
            return r.write(ret, o);
        }
        Unported(name) => return fatal(format!("FunctionCall {name}: not ported / reference stub (UNRESOLVED)")),
        ReferenceStub(symbol) => {
            if let Some(side) = r.host.source_scene_side {
                if symbol != super::scene_view::SIDE_SYMBOL {
                    return fatal("unsupported source SceneCtx symbol");
                }
                return super::scene_view::write_axis(ins, r, side);
            }
            // stubFunctionCall: zero value of the return register's bank (a warning in the reference).
            if ret == REG_VOID {
                return Ok(());
            }
            let d = decode_reg(ret);
            return r.write(ret, Rv::typed(d.bank, components(d.bank)));
        }
        Rotate => {
            out = if ins.o[3] >= 3 { rotate_axis_angle(r, ins)? } else { rotate_orientation(r, ins)? };
        }
        OrientationAxis(a) => {
            if ins.o[3] < 1 {
                return fatal("IR: orientation_axis* requires arg");
            }
            let q = r.arg(ins, 0)?;
            let (qx, qy, qz, qw) = (q.f(0), q.f(1), q.f(2), q.f(3));
            let v = match a {
                0 => [1.0 - 2.0 * (qy * qy + qz * qz), 2.0 * (qx * qy + qw * qz), 2.0 * (qx * qz - qw * qy)],
                1 => [2.0 * (qx * qy - qw * qz), 1.0 - 2.0 * (qx * qx + qz * qz), 2.0 * (qy * qz + qw * qx)],
                _ => [2.0 * (qx * qz + qw * qy), 2.0 * (qy * qz - qw * qx), 1.0 - 2.0 * (qx * qx + qy * qy)],
            };
            out = float3(v);
        }
        ViewAxis(col, sign) => {
            // readCameraIndex: one camera; other indices -> kIdentityCamera basis.
            let idx = if value_arg_count(ins) > 0 { read_value_arg(r, ins, 0)?.map(|a| a.i(0) as u32).unwrap_or(0) } else { 0 };
            const IDENTITY: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
            let basis = if idx >= 1 { IDENTITY } else { r.host.camera_basis };
            let a = basis[*col as usize];
            out = float3([a[0] * sign, a[1] * sign, a[2] * sign]);
        }
        EffectAxis(col, sign) => {
            if r.probe_state.is_some_and(|h| h.native_axis_selector0) {
                match super::probe_host::native_axis(canonical(&fb.symbol), &r.host.scene_l2w) {
                    Some(Some(v)) => return finish(r, ret, float3(v)),
                    Some(None) => return fatal("probe native axis selector 0: owner rotation is not identity (refused)"),
                    None => {}
                }
            }
            // skills native selector 0 (Y up): reference column 2 (up) -> column 1, reference column 1
            // (forward) -> -column 2, column 0 unchanged; no normalisation.
            let (col, sign) = if r.host.native_axes { native_axis(*col, *sign) } else { (*col, *sign) };
            if r.host.native_axes {
                let m = &r.host.scene_l2w;
                let c = col as usize;
                return finish(r, ret, float3([m[0][c] * sign, m[1][c] * sign, m[2][c] * sign]));
            }
            let c = col as usize;
            let m = &r.host.scene_l2w;
            let mut a = [m[0][c], m[1][c], m[2][c]];
            let len_sq = (a[0] * a[0]) + (a[1] * a[1]) + (a[2] * a[2]);
            if len_sq > 0.0 {
                let inv = 1.0 / len_sq.sqrt();
                a = [a[0] * inv, a[1] * inv, a[2] * inv];
            } else {
                a = [0.0; 3];
                a[c] = 1.0;
            }
            out = float3([a[0] * sign, a[1] * sign, a[2] * sign]);
        }
        EffectPosition => {
            let m = &r.host.scene_l2w;
            out = float3([m[0][3], m[1][3], m[2][3]]);
        }
        EffectVelocity => {
            // Owner interpolation helper (A = current owner velocity, B = previous, row 0):
            // out = A + (B - A) * (t[i] * inv) (see `owner_lerp`). The time stream t and its divisor are
            // UNRESOLVED host values: the port takes the native uniform-zero path (out = 1.0 * A), the same t = 0
            // choice as `effect.position`. A is the owner velocity
            // of `dxformdt_l2w` mask 17 (887r C.4, host input `set_owner_velocity`, producer UNRESOLVED).
            // Owner id -1 (no owner) leaves the zeroed vectors: out = 0.
            let v = if r.owner.has_owner || r.owner.posed { r.owner.velocity } else { [0.0; 3] };
            let a = [v[0], v[1], v[2], 0.0];
            let o = owner_lerp(a, a, 0.0, 0.0, true);
            out = float3([o[0], o[1], o[2]]);
        }
        Vrand => out = vrand(r, ins)?,
        Hsv2Rgb => {
            if ins.o[3] < 1 {
                return fatal("IR: hsv2rgb requires 1 vec3 arg");
            }
            let a = r.arg(ins, 0)?;
            let h = a.f(0);
            let s = cmin(1.0, cmax(0.0, a.f(1)));
            let v = cmax(0.0, a.f(2));
            let frac = |x: f32| x - libm::floorf(x);
            let clamp01 = |x: f32| cmin(1.0, cmax(0.0, x));
            let px = (frac(h + 1.0) * 6.0 - 3.0).abs();
            let py = (frac(h + 2.0 / 3.0) * 6.0 - 3.0).abs();
            let pz = (frac(h + 1.0 / 3.0) * 6.0 - 3.0).abs();
            let (rx, ry, rz) = (clamp01(px - 1.0), clamp01(py - 1.0), clamp01(pz - 1.0));
            out = Rv::typed(bank::FLOAT4, 4);
            out.setf(3, if a.n >= 4 { a.f(3) } else { 1.0 });
            out.setf(0, v * (1.0 + (rx - 1.0) * s));
            out.setf(1, v * (1.0 + (ry - 1.0) * s));
            out.setf(2, v * (1.0 + (rz - 1.0) * s));
        }
        Rgb2Hsv => {
            if ins.o[3] < 1 {
                return fatal("IR: rgb2hsv requires 1 vec3 arg");
            }
            let a = r.arg(ins, 0)?;
            let (rr, g, b) = (a.f(0), a.f(1), a.f(2));
            // std::max({r,g,b}) / std::min({r,g,b}): max_element / min_element (first extreme wins).
            let mut vmax = rr;
            for x in [g, b] {
                if vmax < x {
                    vmax = x;
                }
            }
            let mut vmin = rr;
            for x in [g, b] {
                if x < vmin {
                    vmin = x;
                }
            }
            let d = vmax - vmin;
            let (mut h, mut s) = (0.0f32, 0.0f32);
            if d > 1.0e-6 {
                let inv = 1.0 / d;
                if vmax == rr {
                    h = (g - b) * inv;
                    if h < 0.0 {
                        h += 6.0;
                    }
                } else if vmax == g {
                    h = 2.0 + (b - rr) * inv;
                } else {
                    h = 4.0 + (rr - g) * inv;
                }
                h /= 6.0;
                s = d / vmax;
            }
            out = Rv::typed(bank::FLOAT4, 4);
            out.setf(0, h);
            out.setf(1, s);
            out.setf(2, vmax);
            out.setf(3, if a.n >= 4 { a.f(3) } else { 1.0 });
        }
        OrientationMult => {
            let (Some(a), Some(b)) = (read_value_arg(r, ins, 0)?, read_value_arg(r, ins, 1)?) else { return fatal("orientation_mult: missing argument (reference returns failure)") };
            let (ax, ay, az, aw) = (a.f(0), a.f(1), a.f(2), a.f(3));
            let (bx, by, bz, bw) = (b.f(0), b.f(1), b.f(2), b.f(3));
            out = Rv::typed(bank::FLOAT4, 4);
            out.setf(0, (aw * bx) + (ax * bw) + (ay * bz) - (az * by));
            out.setf(1, (aw * by) - (ax * bz) + (ay * bw) + (az * bx));
            out.setf(2, (aw * bz) + (ax * by) - (ay * bx) + (az * bw));
            out.setf(3, (aw * bw) - (ax * bx) - (ay * by) - (az * bz));
        }
        Noise => {
            // FailMode::Stub in the reference: a failing call becomes a zero stub there; refused here.
            let a = if value_arg_count(ins) >= 1 { read_value_arg(r, ins, 0)? } else { None };
            let Some(a) = a else { return fatal("noise: no value argument (reference stub path, UNRESOLVED)") };
            let v = match a.n {
                1 => super::simplex::noise1(a.f(0)),
                2 => super::simplex::noise2(a.f(0), a.f(1)),
                3 => super::simplex::noise3(a.f(0), a.f(1), a.f(2)),
                4 => super::simplex::noise4(a.f(0), a.f(1), a.f(2), a.f(3)),
                _ => return fatal("noise: component count (reference stub path, UNRESOLVED)"),
            };
            out = Rv::scalar(v);
        }

        // ---- table dispatch: `out`, then the generic return write ----
        CurveDerive => {
            if !curve_derive(r, ins, &mut out)? {
                return fatal("samplerCurve1:derive fallback is a reference stub (UNRESOLVED)");
            }
            return r.write(ret, out);
        }
        EffectOrientation => {
            let mut m = [0f32; 9];
            for rr in 0..3 {
                for c in 0..3 {
                    m[rr * 3 + c] = r.host.scene_l2w[rr][c];
                }
            }
            let Some(q) = emitter_quaternion(m) else { return fatal("Host effect.orientation requires a finite non-reflected rotation/scale matrix") };
            out = Rv::typed(bank::FLOAT4, 4);
            for c in 0..4 {
                out.setf(c, q[c]);
            }
            return r.write(ret, out);
        }
        Rand => rand(r, ins, ret, &mut out)?,
        EffectAge => {
            let age = r.host.effect_age - r.p.time_window_end;
            out = Rv::scalar(if age > 0.0 { age } else { 0.0 });
        }
        EffectIsRunning => out = Rv::scalar_i(if r.host.effect_is_running { -1 } else { 0 }),
        EffectIsRenderingEnabled => out = Rv::scalar_i(-1),
        EffectIsTeleporting => out = Rv::scalar_i(if r.host.owner_teleporting { -1 } else { 0 }),
        // Wrapper: `-1` if the manager teleport byte != 0 else `0` into every int output lane.
        HasTeleported => out = Rv::scalar_i(if r.host.teleported { -1 } else { 0 }),
        Duration => {
            out = Rv::scalar(if let Some(context) = r.context {
                context.frame().parent().program().event_stream_resource(r.layer, r.prog, ins)
                    .map_err(|e| super::vm::VmError(e.0))?.duration()
            } else { 1.0e6 });
        }
        SelfReadKillBit => out = read_kill_bit(ins, r.prog, r.s)?,
        SelfKill => {
            if ins.o[3] >= 1 {
                let c = r.arg(ins, 0)?;
                if c.i(0) != 0 || c.f(0) != 0.0 {
                    r.s.self_kill = true;
                }
            } else {
                r.s.self_kill = true;
            }
            out = Rv::scalar_i(0);
        }
        Generate => generate(r, ins, &mut out)?,
        Trigger => trigger(r, ins, &mut out)?,
        InitPayload => {
            if ins.o[3] < 2 {
                return fatal("IR: initPayload requires 2+ args");
            }
            let event = match kick_event(r, ins) {
                Some(e) => e,
                None => r.arg(ins, 0)?.l[0],
            };
            let n = value_arg_count(ins);
            let key = if n == 0 { None } else { read_value_arg(r, ins, n - 1)?.map(|v| v.l[2]) };
            let cache = key.and_then(|key| r.s.event_caches.iter().find(|e| e.valid && e.key == key).copied());
            let count = cache.map_or(0, |cache| cache.count);
            r.s.set_pending_kick(event, cache);
            if r.context.is_some_and(|c|c.phase().is_some()) {
                let key = key.ok_or_else(|| VmError("source event key absent".into()))?;
                if let Some(cache)=r.s.source_generated.iter().find(|c|c.key==key).cloned() {
                    cache.check(r,None)?;
                    r.s.pending_generations.retain(|(id,_)|*id!=event);
                    r.s.pending_generations.push((event,cache));
                } else if count==1 {
                    let time=r.s.source_trigger.as_ref().filter(|t|t.key()==key).ok_or_else(||super::vm::VmError("NeedInput: actual selected trigger event cache timing parent required".into()))?.clone();
                    r.s.pending_event_times.retain(|(id,_)|*id!=event);r.s.pending_event_times.push((event,time));
                } else if count>1 || !r.s.event_caches.iter().any(|e|e.valid && e.key==key) {
                    return fatal("source event key has no actual generated/trigger cache");
                }
            }
            out = Rv::scalar_i(0);
        }
        Kick => kick(r, ins, &mut out)?,
        HasPayloadElement => {
            out = Rv::typed(bank::INT, 1);
            out.seti(0, if r.p.self_id != 0 { -1 } else { 0 });
        }
        Sample => {
            if r.context.is_some() && fb.symbol.starts_with("samplerVectorField:") {
                let Some(has_time) = super::context::vectorfield::sampler_has_time(ins, &fb.symbol) else {
                    return fatal("uncharacterized source vector-field symbol/signature");
                };
                let source = r.source
                    .ok_or_else(|| VmError("NeedInput: source vector-field owner absent".into()))?;
                let position = r.arg(ins, 0)?;
                if position.n != 3 {
                    return fatal("source vector-field float3 position required");
                }
                let explicit_time = if has_time {
                    let time = r.arg(ins, 1)?;
                    if time.n != 1 {
                        return fatal("source vector-field float time required");
                    }
                    Some(time.f(0))
                } else {
                    let exact_args = match ins.extra.as_slice() {
                        [24, position, 0, scene] => {
                            decode_reg(*position).bank == bank::FLOAT3 && is_handle(*scene)
                                && r.s.handle_regs.iter().any(|&(loaded, slot)| {
                                    loaded == *scene && r.prog.externals.iter().any(|binding| {
                                        binding.slot == slot && binding.name == "SceneContext"
                                            && binding.native_type == u32::MAX
                                    })
                                })
                        }
                        _ => false,
                    };
                    if !exact_args || ins.o[0] != 6 || ret == REG_VOID || decode_reg(ret).bank != bank::FLOAT3 {
                        return fatal("source vector-field Float3/SceneContext packet required");
                    }
                    None
                };
                let point = [position.f(0), position.f(1), position.f(2)];
                let value = source.vector_field(r, ins, point, explicit_time).map_err(|e| VmError(e.0))?;
                return r.write(ret, float3(value));
            }

            let Some(s) = target_sampler(r, ins) else { return fatal("sample: no sampler (reference stub)") };
            if let SamplerKind::Turbulence(tb) = &s.kind {
                // sampleTurbulenceToReg (D2R_SOURCE_TURBULENCE, procedural data source).
                if tb.external {
                    return fatal("sample: external vector-field turbulence not ported (UNRESOLVED)");
                }
                let mut q = [0f32; 3];
                if ins.o[3] >= 1 {
                    let a = r.arg(ins, 0)?;
                    q = [a.f(0), a.f(1), a.f(2)];
                }
                out = float3(tb.velocity(q, r.host.effect_age));
                if ret == REG_VOID {
                    return Ok(());
                }
                out.b = decode_reg(ret).bank;
                return r.write(ret, out);
            }
            let SamplerKind::Curve(c) = &s.kind else { return fatal("sample: non-curve sampler not ported") };
            if ins.o[3] < 1 {
                return fatal("IR: sample requires a t arg");
            }
            let t = r.arg(ins, 0)?.f(0);
            if !(1..=4).contains(&c.components) {
                return fatal("sample: curve components (reference stub)");
            }
            out = Rv::typed(float_bank(c.components), c.components);
            let mut lanes = [0f32; 4];
            if c.eval_vec(t, &mut lanes) == 0 {
                return fatal("sample: empty curve (reference stub)");
            }
            for i in 0..4 {
                out.setf(i, lanes[i]);
            }
        }
        SamplePosition => sample_position(r, ins, &mut out)?,
        XformL2W { point } => xform_l2w(r, ins, *point, &mut out)?,
        BuildPayloadElement => {
            if r.context.is_some() && payload::is_orientation(r.prog,ins) {
                return if let Some(value)=payload::dispatch(r,ins)? {r.write(ret,value)}else{Ok(())};
            }
            build_payload_element(r, ins, &mut out)?;
        },
        AppendPayload => append_payload(r, ins, &mut out)?,
        SceneIntersect => {
            out = Rv::typed(bank::FLOAT4, 4);
            if r.host.no_scene_hit || r.probe_state.is_some_and(|h| h.no_scene_hit) {
                // Explicit no-hit host policy: miss (+inf distance).
                out.setf(3, f32::INFINITY);
            } else if let Some(collider) = r.host.scene_collider {
                if let Some(hit) = eval_scene_intersect(r, ins, collider)? {
                    out.setf(0, hit.normal[0]);
                    out.setf(1, hit.normal[1]);
                    out.setf(2, hit.normal[2]);
                    out.setf(3, hit.distance);
                } else {
                    out.setf(0, 1.0);
                    out.setf(1, 0.0);
                    out.setf(2, 0.0);
                    out.setf(3, f32::INFINITY);
                }
            }
        }
        ExtractPayload => extract_payload(r, ins, canonical(&fb.symbol), &mut out)?,
        SceneOrientation => {
            if ins.o[3] < 1 {
                return fatal("IR: scene.orientation requires forward arg");
            }
            let f = r.arg(ins, 0)?;
            if r.probe_state.is_some_and(|h| h.source_orientation) {
                // probe D2R_KNIGHT_SOURCE_ORIENTATION (selector 0): bounded rule, other inputs refused.
                let fu = fb.symbol.contains("orientation_fu_norm");
                let up = if fu && ins.o[3] >= 2 { r.arg(ins, 1).ok().map(|u| [u.f(0), u.f(1), u.f(2)]) } else { None };
                let Some(q) = super::probe_host::scene_orientation(&fb.symbol, [f.f(0), f.f(1), f.f(2)], up) else {
                    return fatal(format!("probe {}: input outside the selector-0 rule (refused): forward={:?} up={:?}", fb.symbol, [f.f(0), f.f(1), f.f(2)], up));
                };
                out = Rv::typed(bank::FLOAT4, 4);
                for i in 0..4 {
                    out.setf(i, q[i]);
                }
                return finish(r, ret, out);
            }
            if r.host.native_axes && fb.symbol == "scene.orientation_f_norm_float3" {
                let q = super::context::orientation_field::initialized_forward([f.f(0), f.f(1), f.f(2)])
                    .map_err(|e| VmError(e.0))?;
                out = Rv::typed(bank::FLOAT4, 4);
                for (i, value) in q.into_iter().enumerate() {
                    out.setf(i, value);
                }
                return finish(r, ret, out);
            }
            if r.host.native_axes && fb.symbol.contains("orientation_fu_norm") && ins.o[3] >= 2 {
                let u = r.arg(ins, 1)?;
                if let Some(q) = look_fu([f.f(0), f.f(1), f.f(2)], [u.f(0), u.f(1), u.f(2)]) {
                    out = Rv::typed(bank::FLOAT4, 4);
                    for i in 0..4 {
                        out.setf(i, q[i]);
                    }
                    return finish(r, ret, out);
                }
            }
            let (mut qx, mut qy, mut qz, mut qw) = (-f.f(1), f.f(0), 0.0f32, 1.0 + f.f(2));
            let mag2 = qx * qx + qy * qy + qz * qz + qw * qw;
            if mag2 < 1e-12 {
                (qx, qy, qz, qw) = (1.0, 0.0, 0.0, 0.0);
            } else {
                let inv = 1.0 / mag2.sqrt();
                qx *= inv;
                qy *= inv;
                qz *= inv;
                qw *= inv;
            }
            out = Rv::typed(bank::FLOAT4, 4);
            out.setf(0, qx);
            out.setf(1, qy);
            out.setf(2, qz);
            out.setf(3, qw);
        }
        ViewPosition => {
            // readCameraIndex: one camera (index 0); other indices -> +inf.
            let idx = if value_arg_count(ins) > 0 { read_value_arg(r, ins, 0)?.map(|a| a.i(0) as u32).unwrap_or(0) } else { 0 };
            out = Rv::typed(bank::FLOAT3, 3);
            let p = if idx >= 1 { [f32::INFINITY; 3] } else { r.host.camera_position };
            for i in 0..3 {
                out.setf(i, p[i]);
            }
        }
    }
    if ret == REG_VOID {
        return Ok(());
    }
    let d = decode_reg(ret);
    out.b = d.bank;
    if out.n == 0 {
        out.n = components(d.bank);
    }
    r.write(ret, out)
}

/// pvmfn: owner interpolation helper (shared by `effect.position` row 3 with the matrix
/// pair and `effect.velocity` row 0 with the velocity pair).
/// `uniform_zero` = the time stream has stride 0 and its value is 0.0: branch writes `1.0 * A`.
/// Otherwise `inv = 1.0 / d` when `d > 1e-12` else 0, and `out = A + (B - A) * (t * inv)`.
pub fn owner_lerp(a: [f32; 4], b: [f32; 4], t: f32, d: f32, uniform_zero: bool) -> [f32; 4] {
    if uniform_zero && t == 0.0 {
        return a.map(|x| 1.0 * x);
    }
    let inv = if d > 1e-12 { 1.0 / d } else { 0.0 };
    let s = t * inv;
    let mut o = [0.0f32; 4];
    for i in 0..4 {
        o[i] = a[i] + (b[i] - a[i]) * s;
    }
    o
}

#[inline]
fn float3(v: [f32; 3]) -> Rv {
    let mut o = Rv::typed(bank::FLOAT3, 3);
    for i in 0..3 {
        o.setf(i, v[i]);
    }
    o
}
/// `std::max(a, b)` = `(a < b) ? b : a`.
#[inline]
fn cmax(a: f32, b: f32) -> f32 {
    if a < b { b } else { a }
}
/// `std::min(a, b)` = `(b < a) ? b : a`.
#[inline]
fn cmin(a: f32, b: f32) -> f32 {
    if b < a { b } else { a }
}
/// `dispatchRotateAxisAngle`
fn rotate_axis_angle(r: &Run, ins: &Ins) -> VmResult<Rv> {
    let v = r.arg(ins, 0)?;
    let axis = r.arg(ins, 1)?;
    let ang = r.arg(ins, 2)?;
    let (mut ax, mut ay, mut az) = (axis.f(0), axis.f(1), axis.f(2));
    let len = (ax * ax + ay * ay + az * az).sqrt();
    if len > 0.0 {
        ax /= len;
        ay /= len;
        az /= len;
    }
    let c = libm::cosf(ang.f(0));
    let s = libm::sinf(ang.f(0));
    let omc = 1.0 - c;
    let (vx, vy, vz) = (v.f(0), v.f(1), v.f(2));
    let dot = ax * vx + ay * vy + az * vz;
    let cx = ay * vz - az * vy;
    let cy = az * vx - ax * vz;
    let cz = ax * vy - ay * vx;
    Ok(float3([vx * c + cx * s + ax * dot * omc, vy * c + cy * s + ay * dot * omc, vz * c + cz * s + az * dot * omc]))
}
/// `dispatchRotateOrientation`
fn rotate_orientation(r: &Run, ins: &Ins) -> VmResult<Rv> {
    if ins.o[3] < 2 {
        return fatal("IR: rotate(orientation) requires 2 args");
    }
    let v = r.arg(ins, 0)?;
    let q = r.arg(ins, 1)?;
    let (qx, qy, qz, qw) = (q.f(0), q.f(1), q.f(2), q.f(3));
    let (vx, vy, vz) = (v.f(0), v.f(1), v.f(2));
    let tx = qy * vz - qz * vy + qw * vx;
    let ty = qz * vx - qx * vz + qw * vy;
    let tz = qx * vy - qy * vx + qw * vz;
    Ok(float3([vx + 2.0 * (qy * tz - qz * ty), vy + 2.0 * (qz * tx - qx * tz), vz + 2.0 * (qx * ty - qy * tx)]))
}
/// `dispatchVrand`
fn vrand(r: &mut Run, ins: &Ins) -> VmResult<Rv> {
    let unit = |r: &mut Run| unit12(r.p.rng.advance()) - 1.0;
    let u_phi = unit(r);
    let u_cos = unit(r);
    const TWO_PI: f32 = 6.283_185_307_179_586_476_92;
    let phi = u_phi * TWO_PI;
    let cos_t = 1.0 - 2.0 * u_cos;
    let sin_t = cmax(0.0, 1.0 - cos_t * cos_t).sqrt();
    let mut rad = 1.0f32;
    if ins.o[3] >= 2 {
        let a0 = r.arg(ins, 0)?;
        let a1 = r.arg(ins, 1)?;
        let a = cmax(0.0, a0.f(0));
        let b = cmax(0.0, a1.f(0));
        let rmax = cmax(a, b);
        let rmin = cmin(a, b);
        let u_r = unit(r);
        let r3min = rmin * rmin * rmin;
        let r3max = rmax * rmax * rmax;
        rad = libm::cbrtf(r3min + (r3max - r3min) * u_r);
    }
    Ok(float3([sin_t * libm::cosf(phi) * rad, cos_t * rad, sin_t * libm::sinf(phi) * rad]))
}

fn write_ints(r: &mut Run, ret: u32, a: i32, b: i32) -> VmResult<()> {
    if ret == REG_VOID {
        return Ok(());
    }
    let d = decode_reg(ret);
    let mut o = Rv::typed(d.bank, components(d.bank));
    o.seti(0, a);
    if o.n > 1 {
        o.seti(1, b);
    }
    r.write(ret, o)
}

fn rand(r: &mut Run, ins: &Ins, ret: u32, out: &mut Rv) -> VmResult<()> {
    if ins.o[3] < 2 {
        return fatal("IR: rand requires at least 2 args");
    }
    let lo = r.arg(ins, 0)?;
    let hi = r.arg(ins, 1)?;
    let mut n = if ret != REG_VOID { components(decode_reg(ret).bank) } else { lo.n.max(hi.n) };
    if n == 0 {
        n = 1;
    }
    *out = Rv::typed(float_bank(n), n);
    for i in 0..n as usize {
        let t12 = unit12(r.p.rng.advance());
        let (a, b) = (lo.f(i), hi.f(i));
        let d = b - a;
        out.setf(i, t12 * d + (a - d));
    }
    Ok(())
}

/// Event cache entry of a generate/trigger key (only `count` is read back).
fn record_generate(r: &mut Run, key: u32, count: u32) {
    if let Some(e) = r.s.alloc_event_cache(key) {
        e.count = count;
    }
}

fn record_legacy_generate(r: &mut Run, key: u32, count: u32, time: super::vm::LegacyEventTime) -> VmResult<()> {
    let cache = r.s.alloc_event_cache(key).ok_or_else(|| VmError("legacy event registry capacity exhausted".into()))?;
    cache.count = count;
    cache.legacy_time = Some(time);
    Ok(())
}

fn generate(r: &mut Run, ins: &Ins, out: &mut Rv) -> VmResult<()> {
    if r.context.is_some_and(|c|c.phase().is_some()) {return generate::dispatch(r,ins,out);}
    if ins.o[3] < 5 {
        return fatal("IR: generate requires 5+ args");
    }
    if let Some(s) = target_sampler(r, ins) {
        if let SamplerKind::EventStream(times) = &s.kind {
            let prev = r.arg(ins, 1)?.f(0);
            let cur = r.arg(ins, 2)?.f(0);
            let accum = r.arg(ins, 0)?;
            let count = times.iter().filter(|&&t| t >= prev && t < cur).count() as u32;
            let key = r.s.scratch_counter;
            r.s.scratch_counter = key.wrapping_add(1);
            let total = accum.i(1).wrapping_add(count as i32);
            *out = Rv::typed(bank::INT3, 3);
            out.seti(0, 0);
            out.seti(1, total);
            out.seti(2, key as i32);
            return record_legacy_generate(r, key, count, super::vm::LegacyEventTime::Fixed {
                fraction: 1.0,
                time: r.p.time_window_end,
            });
        }
    }
    let accum = r.arg(ins, 0)?;
    let offsets = r.arg(ins, 1)?.f(0);
    let intervals = r.arg(ins, 2)?.f(0);
    let carry = accum.f(0);
    let prior = accum.i(1);
    let offsets = generate::legacy_bare_offset(r.prog, ins, offsets, carry, intervals);
    let advance = if intervals > 1e-12 { offsets / intervals } else { 0.0 };
    let total_f = carry + advance;
    let count = if total_f > 0.0 { libm::f2i(total_f) } else { 0 };
    let count_u32 = u32::try_from(count).map_err(|_| VmError("legacy Generate count outside nonnegative domain".into()))?;
    let new_carry = total_f - count as f32;
    let key = r.s.scratch_counter;
    r.s.scratch_counter = key.wrapping_add(1);
    *out = Rv::typed(bank::INT3, 3);
    out.setf(0, new_carry);
    out.seti(1, prior.wrapping_add(count));
    out.seti(2, key as i32);
    let (start, end) = (r.p.time_window_start, r.p.time_window_end);
    let time = if advance > 0.0 {
        super::vm::LegacyEventTime::Rate { carry, step: 1.0 / advance, start, end }
    } else {
        super::vm::LegacyEventTime::Fixed { fraction: 1.0, time: end }
    };
    record_legacy_generate(r, key, count_u32, time)
}

fn trigger(r: &mut Run, ins: &Ins, out: &mut Rv) -> VmResult<()> {
    if ins.o[3] < 2 {
        return fatal("IR: trigger requires 2+ args (condition, fraction)");
    }
    let cond = r.arg(ins, 0)?;
    let frac = r.arg(ins, 1)?;
    let trig = (cond.i(0) != 0) as u32;
    let key = r.s.scratch_counter;
    r.s.scratch_counter = key.wrapping_add(1);
    *out = Rv::typed(bank::INT3, 3);
    out.seti(0, 0);
    out.seti(1, trig as i32);
    out.seti(2, key as i32);
    let phase = r.context.and_then(|c| c.phase());
    let mut legacy_time = super::vm::LegacyEventTime::Fixed { fraction: 0.0, time: r.p.time_window_end };
    r.s.last_generate_count = trig;
    r.s.last_generate_valid = true;
    if trig != 0 {
        let f = frac.f(0);
        let c = if f > 1.0 { 1.0 } else if f < 0.0 { 0.0 } else { f };
        r.s.last_generate_ts[0] = c;
        let (ws, we) = (r.p.time_window_start, r.p.time_window_end);
        r.s.last_generate_lerped[0] = ws + (we - ws) * c;
        legacy_time = super::vm::LegacyEventTime::Fixed { fraction: c, time: r.s.last_generate_lerped[0] };
        if let Some(phase) = phase {
            phase.require_call(r.layer,r.prog).map_err(|e|super::vm::VmError(e.0))?;
            let time=phase.trigger(r.layer.id as usize,r.lane,f,key).map_err(|e|super::vm::VmError(e.0))?;
            r.s.last_generate_lerped[0]=time.value();r.s.source_trigger=Some(time);
        }
    }
    if phase.is_none() {
        return record_legacy_generate(r, key, trig, legacy_time);
    }
    record_generate(r, key, trig);
    Ok(())
}

fn kick(r: &mut Run, ins: &Ins, out: &mut Rv) -> VmResult<()> {
    if ins.o[3] < 1 {
        return fatal("IR: kick requires 1+ args");
    }
    let event = match kick_event(r, ins) {
        Some(e) => e,
        None => r.arg(ins, 0)?.l[0],
    };
    let cache = r.s.take_pending_kick(event);
    let count = cache.map_or(0, |cache| cache.count);
    let legacy_time = cache.and_then(|cache| cache.legacy_time);
    let generated=if let Some(at)=r.s.pending_generations.iter().position(|(id,_)|*id==event) {
        let cache=r.s.pending_generations.remove(at).1;
        let lane=cache.check(r,None)?;let events=cache.lane_events(lane)?;
        if events.len()!=count as usize {return fatal("source kick count differs from owned event task");}
        Some((cache,events))
    }else{None};
    let time=if generated.is_none() && r.context.is_some_and(|c|c.phase().is_some())&&count!=0 {
        if count!=1{return fatal("NeedInput: uncharacterized source event expansion timing");}
        let at=r.s.pending_event_times.iter().position(|(id,_)|*id==event).ok_or_else(||super::vm::VmError("NeedInput: source event timing owner not retained".into()))?;
        Some(r.s.pending_event_times.remove(at).1)
    }else{None};
    let pending_idx = r.s.pending.iter().position(|s| s.valid && s.event_id == event);
    let (pending_pos_count, pending_has_orientation) = if let Some(idx) = pending_idx {
        let slot = &mut r.s.pending[idx];
        let saved = (slot.position_count, slot.has_orientation);
        slot.valid = false;
        slot.position_count = 0;
        slot.has_orientation = false;
        saved
    } else {
        (0, false)
    };
    let parent = r.p.self_id;
    let source_parent = r.p.source_identity.map(|s| s.0);
    // A scope run without a bound spawn queue (root init on the first tick) drops the kick
    // entirely: no events and no parent RNG advance (reference `ctx.spawnQueue == nullptr`).
    let orientation_lane=if let Some((cache,_))=&generated {Some(cache.check(r,None)?)}else{None};
    let Some(queue) = r.queue.as_deref_mut() else {
        if generated.is_some() && count!=0 {return fatal("source generated task has no actual target queue");}
        *out = Rv::scalar_i(0);
        return Ok(());
    };
    if count != 0 && generated.is_none() && time.is_none() && legacy_time.is_none() {
        return fatal("kick has no timing for the selected event cache");
    }
    if legacy_time.is_some() {
        queue.try_reserve(count as usize).map_err(|e| VmError(format!("legacy event queue allocation: {e}")))?;
    }
    let pending = pending_idx.map(|idx| &r.s.pending[idx]);
    let pending_pos_payload_id = pending.map_or(0, |p| p.position_payload_id);
    let mut copied_seed=r.p.rng;
    for i in 0..count {
        let time=generated.as_ref().map(|(_,events)|events[i as usize].clone()).or_else(||time.clone());
        if generated.as_ref().is_some_and(|(cache,_)|cache.compressed()) && time.as_ref().is_some_and(|t|t.task_start()) {copied_seed=r.p.rng;}
        let parent_rng = if generated.as_ref().is_some_and(|(cache,_)|cache.compressed()) {copied_seed.advance()} else {r.p.rng.advance()};
        let mut ev = SpawnEvent {
            source_time:time.clone(),
            event_id: event,
            parent_self_id: parent,
            source_parent_identity: source_parent,
            parent_rng,
            has_position: false,
            position: [0.0; 3],
            position_payload_id: 0,
            has_orientation: false,
            orientation: [0.0, 0.0, 0.0, 1.0],
            orientation_payload_id: 0,
            has_int: false,
            int_width: 0,
            int_payload: [0; 4],
            int_payload_id: 0,
            has_bool: false,
            bool_width: 0,
            bool_payload: [0; 4],
            bool_payload_id: 0,
            float_slots: pending.map_or_else(Vec::new, |p| p.float_slots.clone()),
            int_slots: pending.map_or_else(Vec::new, |p| p.int_slots.clone()),
            lerped_time: 0.0,
        };
        let (fraction, lerped_time) = if let Some(time) = &time {
            (time.fraction(), time.value())
        } else {
            legacy_time.expect("timing validated before kick").sample(i)
        };
        ev.lerped_time = lerped_time;
        if let Some(p) = pending {
            if let Some(position) = p.legacy_position {
                ev.has_position = true;
                ev.position = position.sample(fraction);
                ev.position_payload_id = p.position_payload_id;
            } else if i < pending_pos_count {
                ev.has_position = true;
                ev.position = p.positions[i as usize];
                ev.position_payload_id = p.position_payload_id;
            }
            if let Some(field)=&p.orientation_field {
                let time=time.as_ref().ok_or_else(||VmError("source orientation kick task time absent".into()))?;
                let lane=orientation_lane.ok_or_else(||VmError("source orientation kick generated owner absent".into()))?;
                let (value,name)=field.emit(time,i as usize,lane)?;
                ev.has_orientation=true;ev.orientation=value;ev.orientation_payload_id=name;
            } else if pending_has_orientation {
                ev.has_orientation = true;
                ev.orientation = p.orientation;
                ev.orientation_payload_id = p.orientation_payload_id;
            }
            if p.has_int {
                ev.has_int = true;
                ev.int_width = p.int_width;
                ev.int_payload = p.int_payload;
                ev.int_payload_id = p.int_payload_id;
            }
            if p.has_spawn_index {
                ev.has_int = true;
                ev.int_width = 1;
                ev.int_payload_id = p.spawn_index_id;
                ev.int_payload = [p.spawn_index_base.wrapping_add(i as i32), 0, 0, 0];
            }
            if p.has_bool {
                ev.has_bool = true;
                ev.bool_width = p.bool_width;
                ev.bool_payload = p.bool_payload;
                ev.bool_payload_id = p.bool_payload_id;
            }
        }
        // D2R_SOURCE_LINEAR_F3 / _F1: original linear payload expansion with the event fraction.
        for fs in ev.float_slots.iter_mut().filter(|f| f.linear) {
            let t = fraction;
            for c in 0..fs.width as usize {
                let delta = fs.b[c] - fs.a[c];
                let scaled = delta * t;
                fs.value[c] = scaled + fs.a[c];
            }
            if fs.width == 3 && ((generated.is_some() && fs.name_id == pending_pos_payload_id)
                || (ev.has_position && fs.name_id == ev.position_payload_id)) {
                ev.has_position=true;ev.position_payload_id=pending_pos_payload_id;
                ev.position = [fs.value[0], fs.value[1], fs.value[2]];
            }
        }
        if generated.is_some() && i>=pending_pos_count && pending_pos_count!=0 && !ev.has_position {
            if let Some(fs)=ev.float_slots.iter().find(|f|f.width==3 && f.name_id==pending_pos_payload_id) {
                ev.has_position=true;ev.position_payload_id=pending_pos_payload_id;ev.position=[fs.value[0],fs.value[1],fs.value[2]];
            } else {return fatal("source position payload lacks retained interpolation operands beyond legacy cache");}
        }
        queue.push(ev);
    }
    *out = Rv::scalar_i(0);
    Ok(())
}

fn stash_built_float(r: &mut Run, element: u32, width: u8, value: [f32; 4]) {
    r.s.built_floats_dirty = true;
    let bf = &mut r.s.built_floats;
    if let Some(b) = bf.iter_mut().find(|b| b.valid && b.element_id == element) {
        b.width = width;
        b.value = value;
        b.linear = false;
        return;
    }
    if let Some(b) = bf.iter_mut().find(|b| !b.valid) {
        b.valid = true;
        b.element_id = element;
        b.width = width;
        b.value = value;
        b.linear = false;
        return;
    }
    bf[0] = super::vm::BuiltFloat { valid: true, element_id: element, width, value, ..Default::default() };
}

fn build_payload_element(r: &mut Run, ins: &Ins, out: &mut Rv) -> VmResult<()> {
    let element=if r.context.is_some() {
        if let Some((_,key))=r.s.payload_keys.iter().find(|(pc,_)|*pc==ins as *const Ins as usize) {*key}
        else {
            let key=r.arg(ins,0)?.l[2];
            let Some(cache)=r.s.source_generated.iter().find(|c|c.key==key).cloned() else {return Ok(())};
            cache.check(r,None)?;cache.payload_key()?
        }
    }else{let element=r.s.next_payload_element_id;r.s.next_payload_element_id=element.wrapping_add(1);element};
    *out = Rv::scalar_i(element as i32);
    let argc = value_arg_count(ins); // D2R_SOURCE_COMPAT
    if argc < 3 {
        return Ok(());
    }
    let pa = r.arg(ins, 1)?;
    let pb = r.arg(ins, 2)?;
    let mut has_deriv = false;
    let mut pad = Rv::default();
    let mut pbd = Rv::default();
    let mut packed = 1u32;
    if argc >= 6 {
        pad = r.arg(ins, 3)?;
        pbd = r.arg(ins, 4)?;
        has_deriv = true;
        if let Ok(sem) = r.arg(ins, 5) {
            packed = sem.l[0];
        }
    } else if argc == 5 {
        if let (Ok(a), Ok(b)) = (r.arg(ins, 3), r.arg(ins, 4)) {
            pad = a;
            pbd = b;
            has_deriv = true;
            packed = 2;
        }
    } else if argc == 4 {
        if let Ok(sem) = r.arg(ins, 3) {
            packed = sem.l[0];
        }
    }
    let sem = (packed & 0xFF) as u8;
    let bk = pa.b;
    let is_int = matches!(bk, bank::INT | bank::INT2 | bank::INT2_ALT | bank::INT2_ALT2 | bank::INT3 | bank::INT4 | bank::PTR);
    let is_bool = bk == bank::BOOL && pa.n == 1;
    let is_quat = bk == bank::INT_ALT;
    let iw = pa.n.min(4);
    let fw = pa.n.max(pb.n).min(4);
    if !is_int && !is_bool {
        let mut fval = [0f32; 4];
        for l in 0..4 {
            fval[l] = if sem == 0 { pa.f(l) } else { pb.f(l) };
        }
        stash_built_float(r, element, fw, fval);
        if (fw == 3 || fw == 1) && sem == 1 {
            for b in r.s.built_floats.iter_mut().filter(|b| b.valid && b.element_id == element) {
                b.linear = true;
                for c in 0..4 {
                    b.a[c] = pa.f(c);
                    b.b[c] = pb.f(c);
                }
            }
        }
    } else if is_int {
        let mut base = 0i32;
        if let Ok(keys) = r.arg(ins, 0) {
            base = keys.i(1);
            if packed == 0x300 {
                // D2R_SOURCE_EVENT_INDEX
                let key = keys.l[2];
                match r.s.event_caches.iter().find(|e| e.valid && e.key == key) {
                    Some(e) => {
                        if e.count > base.max(0) as u32 {
                            return fatal("D2R index payload range exceeds cumulative end");
                        }
                        base = base.wrapping_sub(e.count as i32);
                    }
                    None => return fatal("D2R index payload event range missing"),
                }
            }
        }
        r.s.built_index = (true, element, base);
    }
    if is_int && r.s.built_ints.build(super::typed_integer_events::on(), true, packed, iw, element, [pa.i(0), pa.i(1), pa.i(2), pa.i(3)], [pb.i(0), pb.i(1), pb.i(2), pb.i(3)]) {
        r.s.built_ints_dirty = true;
    }
    let Some(event) = kick_event(r, ins) else { return Ok(()) };
    let (lgv, lgc, ts) = (r.s.last_generate_valid, r.s.last_generate_count, r.s.last_generate_ts);
    let Some(slot) = r.s.pending_for(event) else { return Ok(()) };
    if is_bool {
        slot.has_bool = true;
        slot.bool_width = 1;
        slot.bool_payload_id = element;
        let src = if sem == 0 { pa.i(0) } else { pb.i(0) };
        slot.bool_payload[0] = (src != 0) as i32;
        return Ok(());
    }
    if is_int && (1..=4).contains(&iw) {
        slot.has_int = true;
        slot.int_width = iw;
        slot.int_payload_id = element;
        for l in 0..iw as usize {
            slot.int_payload[l] = if sem == 0 { pa.i(l) } else { pb.i(l) };
        }
        return Ok(());
    }
    if is_quat {
        slot.has_orientation = true;
        slot.orientation_payload_id = element;
        for i in 0..4 {
            slot.orientation[i] = if sem == 0 { pa.f(i) } else { pb.f(i) };
        }
        return Ok(());
    }
    if fw == 3 {
        use super::vm::LegacyPosition;
        let xyz = |value: Rv| [value.f(0), value.f(1), value.f(2)];
        let position = if sem == 0 {
            LegacyPosition::Fixed(xyz(pa))
        } else {
            LegacyPosition::Interpolation {
                start: xyz(pa), end: xyz(pb),
                derivatives: (sem == 2 && has_deriv).then(|| (xyz(pad), xyz(pbd))),
            }
        };
        slot.position_payload_id = element;
        if r.context.is_none() {
            slot.legacy_position = Some(position);
        } else {
            let count = if lgv { lgc.min(64) } else { 0 };
            slot.position_count = count;
            for (point, &fraction) in slot.positions.iter_mut().zip(&ts).take(count as usize) {
                *point = position.sample(fraction);
            }
        }
    }
    Ok(())
}

/// `payloadNameId` (FNV-1a 32).
pub fn payload_name_id(name: &str) -> u32 {
    name.bytes().fold(0x811C_9DC5u32, |h, c| (h ^ c as u32).wrapping_mul(0x0100_0193))
}

fn append_payload(r: &mut Run, ins: &Ins, out: &mut Rv) -> VmResult<()> {
    if r.context.is_some() && payload::append(r,ins)? {*out=r.arg(ins,0)?;return Ok(());}
    *out = Rv::scalar_i(0);
    let argc = ins.o[3];
    // resolveSpatialLayer needs a bound symbolSlot: never for V2.9 bindings.
    if argc >= 1 {
        if let Ok(a0) = r.arg(ins, 0) {
            *out = a0;
        }
    }
    if argc < 3 {
        return Ok(());
    }
    let Some(event) = kick_event(r, ins) else { return Ok(()) };
    let (Ok(slot_reg), Ok(elem_reg)) = (r.arg(ins, 1), r.arg(ins, 2)) else { return Ok(()) };
    let pe = slot_reg.l[0];
    let element = elem_reg.l[0];
    let ch = channel(r, ins);
    let mut name_id = 0u32;
    if let Some(d) = r.layer.kicked_events.iter().find(|d| d.channel == ch && (pe as usize) < d.elements.len()) {
        name_id = d.elements[pe as usize].name_id;
    }
    if super::typed_integer_events::on() && name_id != 0 && r.s.built_ints.find(element).is_some() { let built = r.s.built_ints; if let Some(slot) = r.s.pending_for(event) { super::typed_integer_events::append(true, &built, element, name_id, &mut slot.int_slots); } }
    if r.s.built_index.0 && r.s.built_index.1 == element {
        let base = r.s.built_index.2;
        if let Some(slot) = r.s.pending_for(event) {
            slot.has_spawn_index = true;
            slot.spawn_index_id = if name_id != 0 { name_id } else { pe };
            slot.spawn_index_base = base;
        }
        return Ok(());
    }
    let Some(b) = r.s.built_floats.iter().find(|b| b.valid && b.element_id == element).copied() else { return Ok(()) };
    let Some(slot) = r.s.pending_for(event) else { return Ok(()) };
    if name_id != 0 {
        let fs = FloatSlot { name_id, width: b.width, value: b.value, linear: b.linear, a: b.a, b: b.b };
        if let Some(d) = slot.float_slots.iter_mut().find(|f| f.name_id == name_id) {
            *d = fs;
        } else if slot.float_slots.len() < 16 {
            slot.float_slots.push(fs);
        }
    }
    if name_id == payload_name_id("Position") && b.width == 3 {
        slot.position_payload_id = name_id;
        let position = [b.value[0], b.value[1], b.value[2]];
        if r.context.is_none() {
            slot.legacy_position = Some(super::vm::LegacyPosition::Fixed(position));
        } else {
            slot.position_count = 64;
            slot.positions.fill(position);
        }
    }
    if name_id == payload_name_id("Orientation") && b.width == 4 {
        slot.has_orientation = true;
        slot.orientation_payload_id = name_id;
        slot.orientation = b.value;
    }
    Ok(())
}

fn extract_payload(r: &mut Run, ins: &Ins, canon: &str, out: &mut Rv) -> VmResult<()> {
    *out = Rv::default();
    let base = "extractPayloadElement".len();
    let cb = canon.as_bytes();
    let suffix = cb.get(base).copied().unwrap_or(0);
    let width_ch = cb.get(base + 1).copied().unwrap_or(0);
    let mut index = 0u32;
    if ins.o[3] >= 1 {
        if let Ok(id) = r.arg(ins, 0) {
            index = id.l[0];
        }
    }
    let decl = r.layer.root_event.get(index as usize).map(|e| e.name_id).unwrap_or(0);
    let matches = |staged: u32| (decl != 0 && decl == staged) || index == 0 || index == staged;
    let p = &*r.p;
    if suffix == b'O' {
        if r.context.is_some() {
            if let Some(value)=payload::extract(r,index as usize)? {let mut result=Rv::typed(bank::FLOAT4,4);for i in 0..4{result.setf(i,value[i]);}*out=result;return Ok(());}
            if r.payload.is_some_and(|p|p.has_orientation) {return fatal("NeedInput: source orientation payload has no actual layout/name lease");}
        }
        *out = Rv::typed(bank::FLOAT4, 4);
        if matches(p.spawn_orientation_payload_id) {
            for i in 0..4 {
                out.setf(i, p.spawn_quat[i]);
            }
        }
        return Ok(());
    }
    let w = if (b'1'..=b'4').contains(&width_ch) { width_ch - b'0' } else { 1 };
    if suffix == b'F' {
        *out = Rv::typed(float_bank(w), w);
        if decl != 0 {
            if let Some(fs) = p.float_slots.iter().find(|f| f.name_id == decl) {
                for i in 0..w as usize {
                    out.setf(i, fs.value[i]);
                }
            }
        }
        return Ok(());
    }
    *out = Rv::typed(int_bank(w), w);
    if suffix == b'I' { if let Some(v) = super::typed_integer_events::extract(super::typed_integer_events::on(), decl, w, &p.int_slots) { for i in 0..w.min(4) as usize { out.seti(i, v[i]); } return Ok(()); } }
    if suffix == b'I' && p.has_int && matches(p.int_payload_id) {
        let staged = p.int_width.min(w) as usize;
        for i in 0..staged {
            out.seti(i, p.int_payload[i]);
        }
        return Ok(());
    }
    if suffix == b'B' && p.has_bool && matches(p.bool_payload_id) {
        let staged = p.bool_width.min(w) as usize;
        for i in 0..staged {
            out.seti(i, p.bool_payload[i]);
        }
    }
    Ok(())
}

/// The common tail of `call_inner` (write `out` with the destination bank).
fn finish(r: &mut Run, ret: u32, mut out: Rv) -> VmResult<()> {
    if ret == REG_VOID {
        return Ok(());
    }
    let d = decode_reg(ret);
    out.b = d.bank;
    if out.n == 0 {
        out.n = components(d.bank);
    }
    r.write(ret, out)
}
/// probe `stubFunctionCall` ChainMask11 consumer (`xform_w2w_f_masked` mask 11 only).
fn probe_w2w(r: &mut Run, ins: &Ins, h: &super::probe_host::ProbeFrame, ret: u32) -> VmResult<()> {
    if ins.o[3] != 3 {
        return fatal("probe mask11: unsupported transform/mask/history");
    }
    let v = r.arg(ins, 0)?;
    let m = r.arg(ins, 1)?;
    if v.n != 3 || v.b != bank::FLOAT3 || m.l[0] != 11 {
        return fatal("probe mask11: unsupported transform/mask/history");
    }
    if ret == REG_VOID {
        return Ok(());
    }
    if decode_reg(ret).bank != bank::FLOAT3 {
        return fatal("probe mask11 requires float3 return");
    }
    let o = super::probe_host::apply_w2w(&h.row, [v.f(0), v.f(1), v.f(2)]);
    let mut out = Rv::typed(bank::FLOAT3, 3);
    for i in 0..3 {
        out.setf(i, o[i]);
    }
    r.write(ret, out)
}
/// probe `dispatchXformW2LShared`.
fn probe_xform_w2l(r: &mut Run, ins: &Ins, h: &super::probe_host::ProbeFrame, point: bool, out: &mut Rv) -> VmResult<()> {
    if ins.o[3] < 1 {
        return fatal("IR: xform_w2l_*_masked requires arg");
    }
    let p = r.arg(ins, 0)?;
    let pin = [p.f(0), p.f(1), p.f(2)];
    let mut o = None;
    if h.mask107_history {
        let m = r.arg(ins, 1)?;
        if m.l[0] == 107 {
            if h.row.interpolate != 0 || r.p.spawn_position_payload_id != 0 || r.p.spawn_orientation_payload_id != 0 {
                return fatal("Knight mask107 unsupported interpolation/payload");
            }
            o = Some(super::probe_host::w2l_mask107(&h.row, &r.host.scene_l2w, r.in_init && h.equal_birth, point, pin));
        }
    }
    let o = o.unwrap_or_else(|| super::probe_host::w2l_generic(&r.host.scene_l2w, point, pin));
    let o = super::context::unscale_local(o, r.owner.scale);
    *out = Rv::typed(bank::FLOAT3, 3);
    for i in 0..3 {
        out.setf(i, o[i]);
    }
    Ok(())
}
fn xform_l2w(r: &mut Run, ins: &Ins, point: bool, out: &mut Rv) -> VmResult<()> {
    if ins.o[3] < 1 {
        return fatal("IR: xform_l2w_*_masked requires arg");
    }
    let p = r.arg(ins, 0)?;
    let mut mask = 0x07 | (0x01 << 3);
    if ins.o[3] >= 2 {
        let mv = r.arg(ins, 1)?.i(0);
        if mv != 0 {
            mask = mv as u32;
        }
    }
    let filter = mask & 7;
    let enter = (mask >> 3) & 3;
    let leave = (mask >> 5) & 3;
    let inv = [p.f(0), p.f(1), p.f(2)];
    if let Some(context)=r.context.filter(|_|mask==17 || mask==18) {
        if p.n!=3 || ins.o[3]!=3 || ins.extra.len()!=6 || !r.prog.functions.get(ins.o[2] as usize).is_some_and(|f|matches!(f.symbol.as_str(),"xform_l2w_f_masked_float3_int_pCtxS"|"xform_l2w_d_masked_float3_int_pCtxS")){return fatal("source exact float3/int/pCtxS signature required");}
        if let Some(phase)=context.phase(){phase.require_call(r.layer,r.prog).map_err(|e|VmError(e.0))?;}
        let matrices=if mask==17 {r.source.and_then(|s|s.matrix_parent())}else{None};
        *out=float3(context.point1718_at(mask as i32,inv,r.payload,(r.layer.id as usize,r.lane),matrices).map_err(|e|VmError(e.0))?);return Ok(());
    }
    if let Some(context) = r.context.filter(|_| point && mask == 19) {
        if p.n != 3 || ins.o[3] != 3 || ins.extra.len() != 6
            || !r.prog.functions.get(ins.o[2] as usize).is_some_and(|f| f.symbol == "xform_l2w_f_masked_float3_int_pCtxS") {
            return fatal("source point19 requires exact float3/int/pCtxS symbol/signature");
        }
        if let Some(phase) = context.phase() { phase.require_call(r.layer,r.prog).map_err(|e|super::vm::VmError(e.0))?; }
        let value = context.point19_at(mask as i32, inv, r.payload, Some((r.layer.id as usize,r.lane)))
            .map_err(|e|super::vm::VmError(format!("source point19 layer {} UID {}: {}",r.layer.id,r.layer.source_uid,e.0)))?;
        *out = float3(value);
        return Ok(());
    }
    let mut o = inv;
    let both_payload = enter & 2 != 0 && leave & 2 != 0;
    if !(enter == leave || both_payload) {
        let try_payload = enter & 2 != 0 && leave & 2 == 0;
        let has_pos = r.p.spawn_position_payload_id != 0;
        let has_ori = r.p.spawn_orientation_payload_id != 0;
        // Update context (`runtime::UpdateContext`, default Off = former path): outside init the probes of the
        // accepted Enchant / ShockhitSm native19 captures do not read the spawn payload here.
        let skip = r.update_context.skips_payload(r.in_init);
        let use_payload = try_payload && (has_pos || has_ori) && !skip;
        let want_q = filter & 2 != 0;
        let want_t = point && filter & 1 != 0;
        if use_payload {
            if want_q && has_ori {
                let [qx, qy, qz, qw] = r.p.spawn_quat;
                let tx = qy * inv[2] - qz * inv[1] + qw * inv[0];
                let ty = qz * inv[0] - qx * inv[2] + qw * inv[1];
                let tz = qx * inv[1] - qy * inv[0] + qw * inv[2];
                o[0] = inv[0] + 2.0 * (qy * tz - qz * ty);
                o[1] = inv[1] + 2.0 * (qz * tx - qx * tz);
                o[2] = inv[2] + 2.0 * (qx * ty - qy * tx);
            }
            if want_t {
                for i in 0..3 {
                    o[i] += r.p.spawn_translate[i];
                }
            }
        } else {
            let m = &r.host.scene_l2w;
            if want_q {
                let inv = super::context::scale_local(inv, r.owner.scale);
                for i in 0..3 {
                    o[i] = m[i][0] * inv[0] + m[i][1] * inv[1] + m[i][2] * inv[2];
                }
            }
            if want_t {
                for i in 0..3 {
                    o[i] += m[i][3];
                }
            }
        }
    }
    *out = Rv::typed(bank::FLOAT3, 3);
    for i in 0..3 {
        out.setf(i, o[i]);
    }
    Ok(())
}

fn sample_position(r: &mut Run, ins: &Ins, out: &mut Rv) -> VmResult<()> {
    let Some(s) = target_sampler(r, ins) else { return fatal("samplePosition: no sampler (reference stub)") };
    let SamplerKind::Shape(sh) = &s.kind else { return fatal("samplePosition: non-shape sampler not ported") };
    let sh = sh.clone();
    *out = Rv::typed(bank::FLOAT3, 3);
    // readShapePCoordsArg: a float3+ value argument means parametric coordinates (not ported).
    if let Some(a) = read_value_arg(r, ins, 0)? {
        if a.n >= 3 {
            return fatal("samplePosition with parametric coordinates not ported");
        }
    }
    // shape_sampler: PORT of the reference dispatchSamplePosition for every analytic shape type (Box, Sphere,
    // ComplexEllipsoid, Cylinder, Capsule, Cone); field values come from the native registration decode.
    // Mesh needs the mesh resource provider and stays not ported.
    if !(0..=5).contains(&sh.shape_type) {
        return fatal(format!("samplePosition shape type {} not ported", sh.shape_type));
    }
    let volume = sh.dimensionality == 3;
    let p = shape_point(&sh, volume, &mut || r.p.rng.advance());
    let [sx, sy, sz] = place_shape_point(&sh, p);
    out.setf(0, sx);
    out.setf(1, sy);
    out.setf(2, sz);
    Ok(())
}

/// Shape transform of a local sample point (reference `applyShapeTrs`), then the shape_frame frame transition.
fn place_shape_point(sh: &super::bind::Shape, p: [f32; 3]) -> [f32; 3] {
    // applyShapeTrs: non-uniform scale for ComplexEllipsoid only (reference).
    let (mut sx, mut sy, mut sz) = if sh.shape_type == 2 {
        (p[0] * sh.non_uniform_scale[0], p[1] * sh.non_uniform_scale[1], p[2] * sh.non_uniform_scale[2])
    } else {
        (p[0], p[1], p[2])
    };
    let e = sh.euler;
    if sh.transform_rotate && (e[0] != 0.0 || e[1] != 0.0 || e[2] != 0.0) {
        let (cx, sxn) = (libm::cosf(e[0]), libm::sinf(e[0]));
        let (cy, syn) = (libm::cosf(e[1]), libm::sinf(e[1]));
        let (cz, szn) = (libm::cosf(e[2]), libm::sinf(e[2]));
        let (ix, iy, iz) = (sx, sz, -sy);
        let x1 = ix;
        let y1 = cx * iy - sxn * iz;
        let z1 = sxn * iy + cx * iz;
        let x2 = cy * x1 + syn * z1;
        let y2 = y1;
        let z2 = -syn * x1 + cy * z1;
        let x3 = cz * x2 - szn * y2;
        let y3 = szn * x2 + cz * y2;
        let z3 = z2;
        sx = x3;
        sy = -z3;
        sz = y3;
    }
    if sh.transform_translate {
        sx += sh.position[0];
        sy += sh.position[1];
        sz += sh.position[2];
    }
    if sh.y_up {
        // shape_frame: right-handed Z-up -> the graph's right-handed Y-up (selector 0): (x, y, z) -> (x, z, -y),
        // the reference's own conversion before the Euler rotation. Undoes the bind's Position swap exactly.
        (sy, sz) = (sz, -sy);
    }
    [sx, sy, sz]
}

/// Reference `halfToUnitBits`: 15 bits of `half` as a [1,2) mantissa, minus `bias`.
#[inline]
fn half_unit(half: u32, bias: f32) -> f32 {
    f32::from_bits(((half & 0x7FFF) << 8) | 0x3F80_0000) - bias
}

/// shape_sampler: local (pre-transform) sample point of an analytic shape, PORT of the reference
/// `dispatchSamplePosition` switch with the same random draw order. `rng` yields raw RNG words.
fn shape_point(sh: &super::bind::Shape, volume: bool, rng: &mut dyn FnMut() -> u32) -> [f32; 3] {
    const TWO_PI: f32 = 6.283_185_5;
    const PI: f32 = std::f32::consts::PI;
    let unit = |rng: &mut dyn FnMut() -> u32| unit12(rng()) - 1.0;
    // sphereVolumePoint / sphereSurfacePoint
    let sphere = |rng: &mut dyn FnMut() -> u32, outer: f32, inner: f32| -> [f32; 3] {
        let angle = unit(rng) * TWO_PI;
        let raw = rng();
        let cos_t = 1.0 - 2.0 * half_unit(raw, 1.0);
        let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
        let rad = if volume {
            let (r3min, r3max) = (inner * inner * inner, outer * outer * outer);
            libm::cbrtf(r3min + (r3max - r3min) * half_unit(raw >> 16, 1.0))
        } else {
            let mut shell = outer;
            if inner > 0.0 {
                let outer_a = outer * outer;
                let total = outer_a + inner * inner;
                if total > 0.0 && half_unit(raw >> 16, 1.0) * total >= outer_a {
                    shell = inner;
                }
            }
            shell
        };
        [rad * sin_t * libm::cosf(angle), rad * sin_t * libm::sinf(angle), rad * cos_t]
    };
    // cylinderVolumePoint / cylinderSurfacePoint
    let cylinder = |rng: &mut dyn FnMut() -> u32, outer: f32, inner: f32, height: f32| -> [f32; 3] {
        let angle = unit(rng) * TWO_PI;
        if volume {
            let raw = rng();
            let h = half_unit(raw, 1.5) * height;
            let expo = 0.5 * ((if outer > 0.0 { inner / outer } else { 0.0 }) + 1.0);
            let rr = libm::powf(half_unit(raw >> 16, 1.0), expo) * (outer - inner) + inner;
            [rr * libm::sinf(angle), rr * libm::cosf(angle), h]
        } else {
            let mut shell = outer;
            if inner > 0.0 && outer + inner > 0.0 {
                let inner_sel = inner / (outer + inner);
                shell = if unit(rng) > inner_sel { outer } else { inner };
            }
            let h = height * unit(rng) - 0.5 * height;
            [shell * libm::sinf(angle), shell * libm::cosf(angle), h]
        }
    };
    match sh.shape_type {
        0 => {
            let dim = sh.box_dimensions;
            let extent = [dim[0] * 0.5, dim[1] * 0.5, dim[2] * 0.5];
            let r0 = unit(rng) * 2.0 - 1.0;
            let r1 = unit(rng) * 2.0 - 1.0;
            let r2 = unit(rng) * 2.0 - 1.0;
            let s0 = dim[1] * dim[2];
            let s1 = dim[2] * dim[0];
            let s2 = dim[0] * dim[1];
            let total = s0 + s1 + s2;
            if volume || total == 0.0 {
                return [r0 * extent[0], r1 * extent[1], r2 * extent[2]];
            }
            let r2b = r2.to_bits();
            let sign = r2b & 0x8000_0000;
            let surf = r2b & 0x7FFF_FFFF;
            let l0 = (s0 / total).to_bits();
            let l1 = ((s0 + s1) / total).to_bits();
            let id0 = ((l1.wrapping_sub(surf)) >> 31) + ((l0.wrapping_sub(surf)) >> 31);
            const WRAP: [u32; 4] = [1, 2, 0, 1];
            let id1 = WRAP[id0 as usize];
            let id2 = WRAP[id0 as usize + 1];
            let mut p = [0f32; 3];
            p[id0 as usize] = f32::from_bits(extent[id0 as usize].to_bits() ^ sign);
            p[id1 as usize] = r0 * extent[id1 as usize];
            p[id2 as usize] = r1 * extent[id2 as usize];
            p
        }
        1 | 2 => {
            let mut p = sphere(rng, sh.radius, sh.inner_radius);
            if sh.shape_type == 2 && sh.hemisphere && p[2] < 0.0 {
                p[2] = -p[2];
            }
            p
        }
        3 => cylinder(rng, sh.radius, sh.inner_radius, sh.height),
        4 => {
            let (outer, inner, height) = (sh.radius, sh.inner_radius, sh.height);
            let (cyl, sph) = if volume {
                (PI * (outer * outer - inner * inner).max(0.0) * height, (4.0 / 3.0) * PI * (outer * outer * outer - inner * inner * inner).max(0.0))
            } else {
                (TWO_PI * (outer + inner) * height, 2.0 * TWO_PI * (outer * outer + if inner > 0.0 { inner * inner } else { 0.0 }))
            };
            let total = cyl + sph;
            if total > 0.0 && unit(rng) * total < cyl {
                cylinder(rng, outer, inner, height)
            } else {
                let mut p = sphere(rng, outer, inner);
                p[2] += if p[2] >= 0.0 { 0.5 } else { -0.5 } * height;
                p
            }
        }
        _ => {
            let (radius, height) = (sh.radius, sh.height);
            let angle = unit(rng) * TWO_PI;
            if volume {
                let v = libm::cbrtf(unit(rng));
                let rr = radius * v * unit(rng).sqrt();
                [rr * libm::sinf(angle), rr * libm::cosf(angle), height * (1.0 - v)]
            } else {
                let s = unit(rng).sqrt();
                [radius * s * libm::sinf(angle), radius * s * libm::cosf(angle), height * (1.0 - s)]
            }
        }
    }
}

fn curve_derive(r: &mut Run, ins: &Ins, out: &mut Rv) -> VmResult<bool> {
    let Some(s) = target_sampler(r, ins) else { return Ok(false) };
    let SamplerKind::Curve(c) = &s.kind else { return Ok(false) };
    if c.components != 1 || c.times.len() < 2 || c.values.len() < c.times.len() || c.looped {
        return Ok(false);
    }
    let t = r.arg(ins, 0)?.f(0);
    if !t.is_finite() {
        return Ok(false);
    }
    let mut d = 0f32;
    if t >= c.times[0] && t <= *c.times.last().unwrap() {
        let mut up = 1;
        while up + 1 < c.times.len() && t >= c.times[up] {
            up += 1;
        }
        let dt = c.times[up] - c.times[up - 1];
        if !(dt > 0.0) {
            return Ok(false);
        }
        let u = (t - c.times[up - 1]) / dt;
        if c.tangents.len() >= 2 * c.values.len() {
            d = ((6.0 * u * u - 6.0 * u) * c.values[up - 1] + (3.0 * u * u - 4.0 * u + 1.0) * c.tangents[2 * (up - 1) + 1] + (-6.0 * u * u + 6.0 * u) * c.values[up] + (3.0 * u * u - 2.0 * u) * c.tangents[2 * up]) / dt;
        } else {
            d = (c.values[up] - c.values[up - 1]) / dt;
        }
    }
    *out = Rv::scalar(d);
    Ok(true)
}

/// `D2REmitterQuaternion` (host matrix conversion).
pub fn emitter_quaternion(mut m: [f32; 9]) -> Option<[f32; 4]> {
    if m.iter().any(|v| !v.is_finite()) {
        return None;
    }
    for c in 0..3 {
        let n = (m[c] * m[c] + m[3 + c] * m[3 + c] + m[6 + c] * m[6 + c]).sqrt();
        if !n.is_finite() || n < 1e-8 {
            return None;
        }
        for r in 0..3 {
            m[r * 3 + c] /= n;
        }
    }
    for a in 0..3 {
        for b in a + 1..3 {
            if (m[a] * m[b] + m[3 + a] * m[3 + b] + m[6 + a] * m[6 + b]).abs() > 1e-4 {
                return None;
            }
        }
    }
    let det = m[0] * (m[4] * m[8] - m[5] * m[7]) - m[1] * (m[3] * m[8] - m[5] * m[6]) + m[2] * (m[3] * m[7] - m[4] * m[6]);
    if det < 0.999 {
        return None;
    }
    let trace = m[0] + m[4] + m[8];
    let mut q = [0f32; 4];
    if trace > 0.0 {
        let s = 2.0 * (trace + 1.0).sqrt();
        q = [(m[7] - m[5]) / s, (m[2] - m[6]) / s, (m[3] - m[1]) / s, s * 0.25];
    } else {
        let mut i = if m[0] > m[4] { 0 } else { 1 };
        if m[8] > m[i * 3 + i] {
            i = 2;
        }
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        let s = 2.0 * (1.0 + m[i * 3 + i] - m[j * 3 + j] - m[k * 3 + k]).sqrt();
        q[i] = s * 0.25;
        q[j] = (m[i * 3 + j] + m[j * 3 + i]) / s;
        q[k] = (m[i * 3 + k] + m[k * 3 + i]) / s;
        q[3] = (m[k * 3 + j] - m[j * 3 + k]) / s;
    }
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    for v in &mut q {
        *v /= n;
    }
    Some(q)
}

#[cfg(test)]
mod pvmfn {
    use super::{FnKind, owner_lerp, resolve};

    #[test]
    fn resolve_pvmfn() {
        assert_eq!(resolve("effect.velocity_pCtxI"), FnKind::EffectVelocity);
        assert_eq!(resolve("_pksi_vvHasTeleported_SI"), FnKind::HasTeleported);
        assert_eq!(resolve("_pksi_vvUpdateTeleportLight_SI_int2_bool_bool_float3_pCtxS"), FnKind::TeleportLightUpdate);
        // effect.isTeleporting stays the separate owner-cache function.
        assert_eq!(resolve("effect.isTeleporting_pCtxI"), FnKind::EffectIsTeleporting);
    }

    /// Helper: uniform-zero branch writes `1.0 * A`; otherwise `A + (B - A) * (t * inv)` with
    /// `inv = 1 / d` only when `d > 1e-12`.
    #[test]
    fn owner_lerp_pvmfn() {
        let a = [1.0, -2.0, 3.0, 0.0];
        let b = [5.0, 2.0, -1.0, 0.0];
        assert_eq!(owner_lerp(a, b, 0.0, 0.0, true), a);
        assert_eq!(owner_lerp(a, b, 0.5, 1.0, false), [3.0, 0.0, 1.0, 0.0]);
        assert_eq!(owner_lerp(a, b, 1.0, 2.0, false), [3.0, 0.0, 1.0, 0.0]);
        // divisor at or below the 1e-12 threshold: inv = 0, out = A
        assert_eq!(owner_lerp(a, b, 0.5, 1e-12, false), a);
        assert_eq!(owner_lerp(a, b, 0.5, 0.0, false), a);
        // stride 0 but a non-zero time takes the general path
        assert_eq!(owner_lerp(a, b, 1.0, 1.0, true), b);
    }

    /// pvmfn: the 25 census programs whose only unported functions were `effect.velocity_pCtxI`,
    /// `_pksi_vvHasTeleported_SI` and `_pksi_vvUpdateTeleportLight_*` bind with no unresolved function and run
    /// 300 frames. Owner present (identity rotation), owner velocity (1, 2, 3) as a host input (not a native
    /// value), teleported = true for frames 0..2 only. With `PVM_TRACE=<file>` set, the trace is checked per
    /// function: effect.velocity returns the owner velocity, HasTeleported returns -1 or 0 (and both when the
    /// program calls it in the teleported frames), UpdateTeleportLight returns its TeleportPosition argument.
    /// `D2R_PVMFN` = the extracted `data/hd/vfx/particles` root.
    #[test]
    #[ignore = "installed programs (D2R_PVMFN)"]
    fn census_pvmfn() {
        use crate::pvm::{EffectInstance, EffectProgram, InstanceConfig};
        const FILES: [&str; 25] = [
            "character/enemy/fallenshaman1/attack2/vfx_fallenshaman1_attack1_cast.particles",
            "character/enemy/firegolem/vfx_fire_golem_back_fire.particles",
            "character/enemy/firegolem/vfx_fire_golem_head_fire.particles",
            "missiles/bone_spear/vfx_bone_spear.particles",
            "missiles/expansion_arctic_blast_ice/fx_expansion_artic_blast_ice.particles",
            "missiles/expansion_armageddon_rock/fx_armageddon_rock.particles",
            "missiles/expansion_hurricane_swoosh/vfx_hurricane_swoosh.particles",
            "missiles/expansion_molten_fragment_d/vfx_expansion_molten_fragment_d.particles",
            "missiles/expansion_volcano_rock/vfx_expansion_volcano_rock.particles",
            "missiles/flamethrower/vfx_flamethrower_impinf.particles",
            "missiles/frost_nova/fx_ice_frost_nova.particles",
            "missiles/ice_blast/fx_ice_projectile_blast.particles",
            "missiles/ice_blizzard/fx_ice_blizzard_missile.particles",
            "missiles/ice_glacial_spike/fx_ice_glacial_spike.particles",
            "missiles/ice_icestormfallvar01/fx_ice_icestormfallvar01.particles",
            "missiles/poison_smoke_puff/fx_poison_smoke_puff.particles",
            "missiles/shaman_fireball/vfx_shaman_fireball_trail.particles",
            "overlays/common/oak_sage/vfx_oaksage_overlay.particles",
            "overlays/sorceress/ice_icecastnew01/fx_ice_cast_1.particles",
            "overlays/sorceress/ice_icecastnew02/fx_ice_cast_2.particles",
            "overlays/sorceress/ice_icecastnew03/fx_ice_cast_3.particles",
            "overlays/sorceress/ice_icefrozenarmor/fx_ice_frozen_armor.particles",
            "overlays/sorceress/shiverarmor/fx_ice_shivern_armor.particles",
            "overlays/sorceress/teleport/teleportoverlay.particles",
            "overlays/warlock/binddemon/vfx_binddemon.particles",
        ];
        const VEL: [f32; 3] = [1.0, 2.0, 3.0];
        let root = std::path::PathBuf::from(std::env::var("D2R_PVMFN").unwrap());
        let mut kinds_seen = [0usize; 3];
        let mut other_refusals = vec![];
        for f in FILES {
            let bytes = std::fs::read(root.join(f)).unwrap();
            let program = std::sync::Arc::new(EffectProgram::bind(&bytes).unwrap());
            assert!(program.unresolved_functions.is_empty(), "{f}: {:?}", program.unresolved_functions);
            let has = |k: FnKind| program.layers.iter().flat_map(|l| [&l.init, &l.physics, &l.time_fixed, &l.time_varying]).flat_map(|p| p.functions.iter()).any(|b| b.kind == k);
            let ks = [has(FnKind::EffectVelocity), has(FnKind::HasTeleported), has(FnKind::TeleportLightUpdate)];
            for (n, k) in kinds_seen.iter_mut().zip(ks) {
                *n += k as usize;
            }
            let cfg = InstanceConfig { owner_q: Some([0.0, 0.0, 0.0, 1.0]), allow_reference_stubs: true, ..Default::default() };
            let mut inst = EffectInstance::new(program.clone(), cfg).unwrap();
            inst.set_owner_velocity(VEL);
            let mut max_live = 0usize;
            let mut max_lights = 0usize;
            for frame in 0..300 {
                inst.set_teleported(frame < 2);
                if let Err(e) = inst.tick_frame(1.0 / 60.0) {
                    // A refusal by one of the three ported functions fails the test; other gaps of the
                    // program (e.g. an unported dxformdt_l2w mask) are listed and stop that program only.
                    let m = format!("{e:?}");
                    assert!(!["velocity", "Teleport", "teleport"].iter().any(|k| m.contains(k)), "{f} frame {frame}: {m}");
                    other_refusals.push(format!("{f} frame {frame}: {m}"));
                    break;
                }
                max_live = max_live.max(inst.pools.iter().map(|p| p.particles.iter().filter(|q| !q.is_dead()).count()).sum());
                max_lights = max_lights.max(inst.lights().live().count());
            }
            println!("{f}: velocity {} hasTeleported {} teleportLight {} | max live {max_live} max lights {max_lights}", ks[0], ks[1], ks[2]);
        }
        println!("programs using: velocity {} hasTeleported {} teleportLight {}", kinds_seen[0], kinds_seen[1], kinds_seen[2]);
        println!("refusals outside the three functions: {}", other_refusals.len());
        for r in &other_refusals {
            println!("  {r}");
        }
        assert!(kinds_seen.iter().all(|&n| n > 0));
        let Ok(trace) = std::env::var("PVM_TRACE") else { return };
        super::flush_trace();
        let vel: Vec<String> = VEL.iter().map(|v| format!("{:08x}", v.to_bits())).collect();
        let (mut nv, mut nt, mut nl) = (0usize, [0usize; 2], 0usize);
        for line in std::fs::read_to_string(trace).unwrap().lines() {
            let r = line.split(" r=").nth(1).map(|r| r.split(',').collect::<Vec<_>>());
            if line.contains(" effect.velocity_pCtxI") {
                let r = r.expect("velocity return");
                assert_eq!(&r[..3], &vel[..], "{line}");
                nv += 1;
            } else if line.contains(" _pksi_vvHasTeleported_SI") {
                let r = r.expect("teleported return");
                match r[0] {
                    "ffffffff" => nt[0] += 1,
                    "00000000" => nt[1] += 1,
                    _ => panic!("{line}"),
                }
            } else if line.contains(" _pksi_vvUpdateTeleportLight_") {
                let a3 = line.split(" a3=").nth(1).expect("a3").split(':').nth(1).unwrap().split(' ').next().unwrap();
                if let Some(r) = r {
                    assert_eq!(&r[..3], &a3.split(',').collect::<Vec<_>>()[..3], "{line}");
                }
                nl += 1;
            }
        }
        println!("trace: velocity calls {nv}, hasTeleported -1/0 {nt:?}, teleportLight calls {nl}");
    }
}

#[cfg(test)]
mod native_axes {
    use super::{look_fu, native_axis};
    /// The three captured selector-0 orientations (`probe_host::scene_orientation` cases) and the selector-0 axis table.
    #[test]
    fn look_fu_matches_the_selector0_captures() {
        let h = 0.707_106_77f32;
        assert_eq!(look_fu([0.0, 0.0, 1.0], [0.0, 1.0, 0.0]), Some([0.0, 0.0, 0.0, 1.0]));
        assert_eq!(look_fu([0.0, 0.0, -1.0], [0.0, 1.0, 0.0]), Some([0.0, 1.0, 0.0, 0.0]));
        let q = look_fu([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]).unwrap();
        assert!(q[0] == 0.0 && (q[1] - h).abs() < 1e-7 && (q[2] - h).abs() < 1e-7 && q[3] == 0.0, "{q:?}");
        assert_eq!(look_fu([0.0, 0.0, 0.0], [0.0, 1.0, 0.0]), None);
        // effect.axisUp (reference column 2) -> column 1; effect.axisForward (reference column 1) -> -column 2.
        assert_eq!(native_axis(2, 1.0), (1, 1.0));
        assert_eq!(native_axis(1, 1.0), (2, -1.0));
        assert_eq!(native_axis(0, -1.0), (0, -1.0));
    }
}

#[cfg(test)]
mod shape_frame {
    use super::place_shape_point;
    use crate::pvm::bind::Shape;

    /// A shape as the bind leaves it: authored Y-up Position swapped into the reference's Z-up frame.
    fn bound(authored_position: [f32; 3], euler_deg: [f32; 3], y_up: bool) -> Shape {
        let p = authored_position;
        Shape {
            shape_type: 3,
            transform_translate: true,
            transform_rotate: true,
            position: [p[0], -p[2], p[1]],
            euler: euler_deg.map(|d| d * 0.01745329252),
            non_uniform_scale: [1.0; 3],
            y_up,
            ..Default::default()
        }
    }

    /// Act I campfire FireLicks sampler (Cylinder r 1.2, Height 0, authored Position (0,-1,0)): in the graph's
    /// Y-up frame the disc is horizontal at y = -1; the reference frame put it upright with the offset in depth.
    #[test]
    fn campfire_disc_is_horizontal_one_unit_below_the_effect() {
        let disc_point = [0.5, 0.3, 0.0]; // local cylinder point: radius plane x/y, axis z, Height 0
        assert_eq!(place_shape_point(&bound([0.0, -1.0, 0.0], [0.0; 3], true), disc_point), [0.5, -1.0, -0.3]);
        assert_eq!(place_shape_point(&bound([0.0, -1.0, 0.0], [0.0; 3], false), disc_point), [0.5, 0.3, -1.0]);
        // The cylinder axis (local z) is the graph's up axis.
        assert_eq!(place_shape_point(&bound([0.0; 3], [0.0; 3], true), [0.0, 0.0, 2.0]), [0.0, 2.0, 0.0]);
    }

    /// The Euler rotation stays the reference's (applied in Y-up); only the output frame changes: the Y-up result
    /// equals the reference result mapped (x, y, z) -> (x, z, -y), translation included.
    #[test]
    fn rotation_and_translation_follow_the_reference_then_the_frame_transition() {
        for (pos, euler) in [([0.0, 4.0, 0.0], [0.0; 3]), ([0.3, -0.4, 0.2], [90.0, 0.0, 0.0]), ([1.0, 2.0, 3.0], [10.0, 20.0, 30.0])] {
            for local in [[0.25, -0.5, 1.5], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]] {
                let r = place_shape_point(&bound(pos, euler, false), local);
                let y = place_shape_point(&bound(pos, euler, true), local);
                assert_eq!(y, [r[0], r[2], -r[1]], "pos {pos:?} euler {euler:?} local {local:?}");
            }
        }
        // Without rotation the shape origin lands on the authored Position, off-axis components included
        // (installed fx_nebula: (0, 0, 0.00205)).
        for pos in [[0.0, 0.0, 0.002_050_4], [0.3, -0.4, 0.2]] {
            assert_eq!(place_shape_point(&bound(pos, [0.0; 3], true), [0.0; 3]), pos);
        }
        // Forest altar sampler (Orientation 90,0,0): the cylinder axis turns from up (+Y) to +Z.
        let axis = place_shape_point(&bound([0.0; 3], [90.0, 0.0, 0.0], true), [0.0, 0.0, 1.0]);
        assert!(axis[0].abs() < 1e-6 && axis[1].abs() < 1e-6 && (axis[2] - 1.0).abs() < 1e-6, "{axis:?}");
    }
}

#[cfg(test)]
#[test]
fn read_kill_bit_installed_ward_scopes() {
    let game = d2r_assets::gamefiles::require();
    let path = "data/hd/vfx/particles/overlays/warlock/psychic_ward/psychic_ward_Overlay.particles";
    let effect = super::EffectProgram::bind(&game.read(path).unwrap()).unwrap();
    assert!(
        effect.unresolved_functions.is_empty(),
        "{:?}",
        effect.unresolved_functions
    );
    super::capture::plan(&effect).unwrap();
    let mut calls = [0; 4];
    for layer in &effect.layers {
        for (index, scope) in layer.scopes().into_iter().enumerate() {
            let mut s = Box::<super::vm::Scratch>::default();
            for ins in &scope.instructions {
                if ins.op == 0x43 && is_handle(ins.o[0]) {
                    s.handle_regs.retain(|h| h.0 != ins.o[0]);
                    s.handle_regs.push((ins.o[0], ins.o[1] as u16));
                }
                if ins.op != 0x53 {
                    continue;
                }
                let binding = &scope.functions[ins.o[2] as usize];
                if binding.symbol != "self.readKillBit_pCtxS" {
                    continue;
                }
                assert_eq!(binding.kind, FnKind::SelfReadKillBit);
                calls[index] += 1;
                assert_eq!(read_kill_bit(ins, scope, &s).unwrap().i(0), 0);
                s.self_kill = true;
                assert_eq!(read_kill_bit(ins, scope, &s).unwrap().i(0), -1);
                let mut bad = ins.clone();
                bad.extra.clear();
                assert!(read_kill_bit(&bad, scope, &s).is_err());
                let mut bad = ins.clone();
                bad.o[4] = REG_VOID;
                assert!(read_kill_bit(&bad, scope, &s).is_err());
                s.handle_regs.clear();
                assert!(read_kill_bit(ins, scope, &s).is_err());
            }
        }
    }
    assert_eq!(calls, [0, 1, 1, 1]);
    assert!(matches!(
        resolve("self.readKillBit_pCtxI"),
        FnKind::Unported(_)
    ));
}
