//! Literal finite noninterpolated source math. No legacy kernel changed.
#[cfg(not(target_arch = "x86_64"))]
use super::ContextError;
use super::{ContextResult, need};

pub(crate) fn scale_local(v: [f32; 3], scale: f32) -> [f32; 3] {
    if scale == 1.0 { v } else { v.map(|x| x * scale) }
}

pub(crate) fn unscale_local(v: [f32; 3], scale: f32) -> [f32; 3] {
    if scale == 1.0 { v } else { v.map(|x| x / scale) }
}

pub(super) fn controls() -> ContextResult<u32> {
    #[cfg(target_arch = "x86_64")]
    {
        let mut value = 0u32;
        // Read only: the engine owns its thread FP state. Ignore sticky status.
        unsafe {
            std::arch::asm!("stmxcsr [{p}]",p=in(reg)&mut value,options(nostack,preserves_flags));
        }
        need(
            value & 0x6000 == 0 && value & 0x1f80 == 0x1f80,
            "NeedInput: source requires actual round-nearest/masked-exception FP policy",
        )?;
        Ok(value & 0xffc0)
    }
    #[cfg(target_arch = "aarch64")]
    {
        let mut fpcr = 0u64;
        unsafe {
            std::arch::asm!("mrs {v}, fpcr", v = out(reg) fpcr, options(nomem, nostack, preserves_flags));
        }
        need(
            fpcr & 0x00c0_0000 == 0,
            "NeedInput: source requires actual round-nearest/masked-exception FP policy",
        )?;
        Ok(0)
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        Err(ContextError(
            "source RCPSS primitive unavailable on this target".into(),
        ))
    }
}
pub(super) fn finite<const N: usize>(v: [f32; N], name: &str) -> ContextResult<[f32; N]> {
    need(
        v.iter().all(|x| x.is_finite()),
        format!("source nonfinite/overflow {name}"),
    )?;
    Ok(v)
}
pub(super) fn inverse_point(q: [f32; 4]) -> ContextResult<[f32; 4]> {
    let [x, y, z, w] = finite(q, "point quaternion")?;
    let n = (z * z + x * x) + (w * w + y * y);
    need(
        n.is_finite() && n > 0.,
        "source point quaternion norm is zero/nonfinite",
    )?;
    #[cfg(target_arch = "x86_64")]
    let r = unsafe {
        use std::arch::x86_64::*;
        _mm_cvtss_f32(_mm_rcp_ss(_mm_set_ss(n)))
    };
    #[cfg(target_arch = "aarch64")]
    let r = unsafe {
        use std::arch::aarch64::*;
        vget_lane_f32(vrecpe_f32(vdup_n_f32(n)), 0)
    };
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    let r = {
        return Err(ContextError("source RCPSS unavailable".into()));
        0.
    };
    let term = (n * r) * r;
    let masked = f32::from_bits(term.to_bits() & if n != 0. && r != 0. { u32::MAX } else { 0 });
    let s = (r + r) - masked;
    let neg = f32::from_bits(s.to_bits() ^ 0x80000000);
    finite([x * neg, y * neg, z * neg, w * s], "point inverse")
}
pub(super) fn inverse_scalar(q: [f32; 4]) -> ContextResult<[f32; 4]> {
    let [x, y, z, w] = finite(q, "derivative quaternion")?;
    let n = ((x * x + y * y) + z * z) + w * w;
    need(
        n.is_finite() && n > 0.,
        "source derivative quaternion norm is zero/nonfinite",
    )?;
    let s = 1.0 / n;
    let neg = f32::from_bits(s.to_bits() ^ 0x80000000);
    finite([neg * x, neg * y, neg * z, w * s], "scalar inverse")
}
/// Both point paths use the same SIMD operation order and return only XYZ.
pub(super) fn rotate_point(q: [f32; 4], v: [f32; 3]) -> ContextResult<[f32; 3]> {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        use std::arch::x86_64::*;
        let q = _mm_loadu_ps(q.as_ptr());
        let padded = [v[0], v[1], v[2], 0.];
        let p = _mm_loadu_ps(padded.as_ptr());
        let qs = _mm_shuffle_ps::<0xc9>(q, q);
        let ps = _mm_shuffle_ps::<0xc9>(p, p);
        let c = _mm_sub_ps(_mm_mul_ps(ps, q), _mm_mul_ps(qs, p));
        let c = _mm_shuffle_ps::<0xc9>(c, c);
        let t = _mm_add_ps(c, c);
        let ts = _mm_shuffle_ps::<0xc9>(t, t);
        let c2 = _mm_sub_ps(_mm_mul_ps(ts, q), _mm_mul_ps(qs, t));
        let c2 = _mm_shuffle_ps::<0xc9>(c2, c2);
        let out = _mm_add_ps(
            _mm_mul_ps(_mm_shuffle_ps::<0xff>(q, q), t),
            _mm_add_ps(c2, p),
        );
        let mut a = [0.; 4];
        _mm_storeu_ps(a.as_mut_ptr(), out);
        finite([a[0], a[1], a[2]], "point rotate")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        finite(rotate_scalar(q, v), "point rotate")
    }
}
/// Scalar rotation doubles `w` before multiplying by the cross product, unlike the SIMD path.
fn rotate_scalar(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let [x, y, z, w] = q;
    let [vx, vy, vz] = v;
    let u = [y * vz - z * vy, z * vx - x * vz, x * vy - y * vx];
    let ww = w + w;
    [
        (2. * (u[2] * y - u[1] * z) + vx) + u[0] * ww,
        (2. * (u[0] * z - u[2] * x) + vy) + u[1] * ww,
        (2. * (u[1] * x - u[0] * y) + vz) + u[2] * ww,
    ]
}
pub(super) fn rotation(q: [f32; 4]) -> [[f32; 4]; 4] {
    let [x, y, z, w] = q;
    let xx = (x + x) * x;
    let yy = (y + y) * y;
    let zz = (z + z) * z;
    let xy = x * y;
    let xz = x * z;
    let yz = y * z;
    let xw = x * w;
    let yw = y * w;
    let zw = z * w;
    [
        [
            1. - (zz + yy),
            (zw + zw) + (xy + xy),
            (xz - yw) + (xz - yw),
            0.,
        ],
        [
            (xy - zw) + (xy - zw),
            1. - (zz + xx),
            (yz + yz) + (xw + xw),
            0.,
        ],
        [
            (yw + yw) + (xz + xz),
            (yz - xw) + (yz - xw),
            1. - (xx + yy),
            0.,
        ],
        [0.; 4],
    ]
}
pub(super) fn point(previous: super::Pose, input: [f32; 3]) -> ContextResult<[f32; 3]> {
    let q = inverse_point(previous.q)?;
    let t = rotate_point(q, previous.t.map(|x| 0.0 - x))?;
    let p = rotate_point(q, input)?;
    finite(std::array::from_fn(|i| p[i] + t[i]), "point output")
}
pub(super) fn derivative_matrix(
    previous: [f32; 4],
    current: [f32; 4],
    velocity: [f32; 3],
    interval: f32,
) -> ContextResult<[[f32; 4]; 4]> {
    let prev = rotation(inverse_scalar(previous)?);
    let curq = inverse_scalar(current)?;
    let cur = rotation(curq);
    let r = if interval > f32::from_bits(0x2b8cbccc) {
        1.0 / interval
    } else {
        0.
    };
    let mut out = std::array::from_fn(|i| std::array::from_fn(|j| r * (cur[i][j] - prev[i][j])));
    let v = finite(rotate_scalar(curq, velocity), "owner58 rotate")?;
    out[3] = [
        f32::from_bits(v[0].to_bits() ^ 0x80000000),
        f32::from_bits(v[1].to_bits() ^ 0x80000000),
        f32::from_bits(v[2].to_bits() ^ 0x80000000),
        0.,
    ];
    for row in out {
        finite(row, "derivative matrix")?;
    }
    Ok(out)
}
pub(super) fn apply(m: [[f32; 4]; 4], p: [f32; 3]) -> ContextResult<[f32; 3]> {
    finite(
        std::array::from_fn(|i| (p[2] * m[2][i] + p[0] * m[0][i]) + (p[1] * m[1][i] + m[3][i])),
        "derivative output",
    )
}
