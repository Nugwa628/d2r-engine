//! Actual current single-View side axis, from the verified native source.
use super::{
    runtime::{RuntimeError, ViewInput},
    vm::{Ins, REG_VOID, Run, Rv, VmResult, bank, decode_reg, fatal},
};

pub(super) const SIDE_SYMBOL: &str = "view.axisSide_int_SceneCtx";
type AxisResult<T> = Result<T, RuntimeError>;

fn need(value: bool, reason: &str) -> AxisResult<()> {
    if value { Ok(()) } else { Err(RuntimeError(reason.into())) }
}

fn require_fp() -> AxisResult<()> {
    #[cfg(target_arch = "x86_64")]
    {
        let mut value = 0u32;
        // The host owns its FP state. This path only reads the control word.
        unsafe {
            std::arch::asm!("stmxcsr [{p}]", p = in(reg) &mut value, options(nostack, preserves_flags));
        }
        need(value & 0x6000 == 0 && value & 0x1f80 == 0x1f80,
            "source SceneCtx needs round-nearest/masked-exception FP")
    }
    #[cfg(target_arch = "aarch64")]
    {
        let mut fpcr = 0u64;
        unsafe {
            std::arch::asm!("mrs {v}, fpcr", v = out(reg) fpcr, options(nomem, nostack, preserves_flags));
        }
        need(fpcr & 0x00c0_0000 == 0, "source SceneCtx needs round-nearest/masked-exception FP")
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    Err(RuntimeError("the verified SceneCtx arithmetic requires x86-64 or aarch64".into()))
}

pub(super) fn write_axis(ins: &Ins, run: &mut Run, side: [f32; 3]) -> VmResult<()> {
    let ret = ins.o[4];
    if ins.o[3] != 2 || !matches!(ins.extra.as_slice(), [8, _, 0, 0x0020_0000]) {
        return fatal("source SceneCtx side-axis signature");
    }
    let register = decode_reg(ins.extra[1]);
    let index = run.arg(ins, 0)?;
    let packed_literal = register.bank == bank::PTR && register.scope == 0
        && (usize::from(register.local) * 32 + 16 <= run.prog.constants.len());
    if index.n != 1 || (index.b != bank::INT && !packed_literal)
        || (ret != REG_VOID && decode_reg(ret).bank != bank::FLOAT3)
    {
        return fatal("source SceneCtx side-axis register types");
    }
    if ret == REG_VOID {
        return Ok(());
    }
    // All six initialized selectors read canonical axis zero for an unsigned
    // index outside the one registered record. The original scale is +1.
    let axis = if index.i(0) == 0 { side } else { [1.0, 0.0, 0.0] };
    let mut result = Rv::typed(bank::FLOAT3, 3);
    for (component, value) in axis.into_iter().enumerate() {
        result.setf(component, value * 1.0);
    }
    run.write(ret, result)
}

struct CameraInverseCofactors {
    reciprocal: f32,
    c00: f32,
    minor_zw: f32,
    minor_yz: f32,
    minor_yw: f32,
}

fn inverse_cofactors(view: ViewInput) -> AxisResult<CameraInverseCofactors> {
    let [a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p] = view.view;
    need(
        view.view.iter().all(|value| value.is_finite())
            && [d, h, l].map(f32::to_bits) == [0; 3]
            && p.to_bits() == 1.0_f32.to_bits(),
        "source particle camera needs a finite affine active view",
    )?;

    let minor_zw = k * p - l * o;
    let minor_xw = m * l - i * p;
    let minor_xy = n * i - j * m;
    let minor_yz = j * o - n * k;
    let minor_yw = n * l - j * p;
    let minor_xz = i * o - m * k;

    let cofactor_00 = (g * minor_yw + f * minor_zw) + h * minor_yz;
    let cofactor_01 = (e * minor_zw + g * minor_xw) + h * minor_xz;
    let cofactor_02 = (f * minor_xw - e * minor_yw) + h * minor_xy;
    let cofactor_03 = (e * minor_yz - f * minor_xz) + g * minor_xy;
    let determinant = ((a * cofactor_00 - b * cofactor_01) + c * cofactor_02) - d * cofactor_03;
    if !determinant.is_finite() || determinant == 0. {
        return Err(RuntimeError(
            "source particle camera singular inverse".into(),
        ));
    }
    Ok(CameraInverseCofactors {
        reciprocal: 1.0 / determinant,
        c00: cofactor_00,
        minor_zw,
        minor_yz,
        minor_yw,
    })
}

/// The three consumed components of the first stored camera inverse row.
/// The characterized ambient app has a unit translation-row multiplier.
pub(super) fn side(view: ViewInput) -> AxisResult<[f32; 3]> {
    require_fp()?;
    let CameraInverseCofactors { reciprocal, c00, minor_zw, minor_yw, minor_yz, .. } =
        inverse_cofactors(view)?;
    let [_, b, c, d, _, f, g, h, _, _, _, _, _, n, o, p] = view.view;
    let cofactor_10 = (c * minor_yw + b * minor_zw) + d * minor_yz;
    let cofactor_20 = (n * (c * h - d * g) + o * (d * f - b * h)) + (b * g - c * f) * p;
    let side = [
        reciprocal * c00,
        -(reciprocal * cofactor_10),
        reciprocal * cofactor_20,
    ];
    need(side.iter().all(|word| word.is_finite()), "nonfinite source camera side")?;
    Ok(side)
}
