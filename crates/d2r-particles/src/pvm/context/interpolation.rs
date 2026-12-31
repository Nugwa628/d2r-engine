//! Finite point interpolation with a positive-infinity guard for quaternion normalization.
use super::{Pose, ContextResult, math as m, need};

enum PointMask {
    Inverse107,
    Forward19,
    Inverse67,
}

#[cfg(target_arch = "x86_64")]
fn normalize(q: [f32; 4], guard: f32) -> ContextResult<[f32; 4]> {
    let [x, y, z, w] = m::finite(q, "interpolated quaternion")?;
    let n = (z * z + x * x) + (w * w + y * y);
    need(
        n.is_finite() && n > 0.,
        "source zero/nonfinite interpolated quaternion norm",
    )?;
    let r = unsafe {
        use std::arch::x86_64::*;
        _mm_cvtss_f32(_mm_rsqrt_ss(_mm_set_ss(n)))
    };
    let u = (n * r) * r;
    let masked = f32::from_bits(u.to_bits() & if n != 0. && n != guard { u32::MAX } else { 0 });
    let s = (r * 0.5) * (3.0 - masked);
    m::finite(q.map(|v| s * v), "source normalized quaternion")
}
#[cfg(target_arch = "x86_64")]
fn point_selected(
    previous: Pose,
    current: Pose,
    input: [f32; 3],
    interval: f32,
    b8: f32,
    c8: f32,
    guard: f32,
    mask: PointMask,
) -> ContextResult<[f32; 3]> {
    use std::arch::x86_64::*;
    let forward19 = matches!(mask, PointMask::Forward19);
    need(
        guard.to_bits() == 0x7f800000,
        "uncharacterized source numeric profile",
    )?;
    let r = if interval > f32::from_bits(0x2b8cbccc) {
        1.0 / interval
    } else {
        0.0
    };
    let alpha_b = r * b8;
    let alpha_c = r * c8;
    need(
        alpha_b.is_finite() && alpha_c.is_finite(),
        "source alpha overflow unsupported",
    )?;
    let p = previous.q;
    let c = current.q;
    let dot = (p[2] * c[2] + p[0] * c[0]) + (p[3] * c[3] + p[1] * c[1]);
    need(
        dot.is_finite(),
        "source hemisphere dot overflow unsupported",
    )?;
    let short = if dot.to_bits() >> 31 != 0 {
        p.map(|v| f32::from_bits(v.to_bits() ^ 0x80000000))
    } else {
        p
    };
    // Each side's low selector chooses the time weight. Both selectors
    // are 1 for mask 107 and 0 for 19 and 67. High bits select direction.
    let alpha = match mask {
        PointMask::Inverse107 => alpha_b,
        PointMask::Forward19 | PointMask::Inverse67 => alpha_c,
    };
    let raw = std::array::from_fn(|i| (short[i] - c[i]) * alpha + c[i]);
    let enter_raw = normalize(raw, guard)?;
    let leave_raw = normalize(raw, guard)?;
    // Normalize both sides before masking. Mask 19 sets the entry rotation
    // to identity. Masks 67 and 107 set the exit rotation to identity below.
    let enter = unsafe {
        let mask = _mm_castsi128_ps(_mm_set1_epi32(if forward19 { -1 } else { 0 }));
        let identity = _mm_setr_ps(0., 0., 0., 1.);
        let normalized = _mm_loadu_ps(enter_raw.as_ptr());
        let selected = _mm_or_ps(_mm_andnot_ps(mask, normalized), _mm_and_ps(mask, identity));
        let mut out = [0.; 4];
        _mm_storeu_ps(out.as_mut_ptr(), selected);
        out
    };
    let inverse = m::inverse_point(enter)?;
    // Keep the quaternion product in this operand order, including the inverse
    // of identity for mask 19, to preserve zero terms and their sign bits.
    let qout = unsafe {
        let normalized_leave = _mm_loadu_ps(leave_raw.as_ptr());
        let all = _mm_castsi128_ps(_mm_set1_epi32(if forward19 { 0 } else { -1 }));
        let identity = _mm_setr_ps(0., 0., 0., 1.);
        let leave = _mm_or_ps(
            _mm_andnot_ps(all, normalized_leave),
            _mm_and_ps(all, identity),
        );
        let mut selected_leave=[0.;4];
        _mm_storeu_ps(selected_leave.as_mut_ptr(),leave);
        product(inverse,selected_leave)
    };
    m::finite(qout, "source interpolated product")?;
    let t: [f32; 3] =
        std::array::from_fn(|i| (previous.t[i] - current.t[i]) * alpha + current.t[i]);
    m::finite(t, "source interpolated translation")?;
    // Group the translation rotation as (cross2 + T) + (Q.w * twiceCross).
    let rotated = unsafe {
        let q = _mm_loadu_ps(qout.as_ptr());
        let v = [t[0], t[1], t[2], 0.];
        let v = _mm_loadu_ps(v.as_ptr());
        let enter_mask = _mm_castsi128_ps(_mm_set1_epi32(if forward19 { -1 } else { 0 }));
        let v = _mm_andnot_ps(enter_mask, v);
        let qs = _mm_shuffle_ps::<0xc9>(q, q);
        let vs = _mm_shuffle_ps::<0xc9>(v, v);
        let cross = _mm_sub_ps(_mm_mul_ps(vs, q), _mm_mul_ps(qs, v));
        let cross = _mm_shuffle_ps::<0xc9>(cross, cross);
        let twice = _mm_add_ps(cross, cross);
        let second = _mm_sub_ps(
            _mm_mul_ps(_mm_shuffle_ps::<0xc9>(twice, twice), q),
            _mm_mul_ps(qs, twice),
        );
        let second = _mm_shuffle_ps::<0xc9>(second, second);
        let out = _mm_add_ps(
            _mm_add_ps(second, v),
            _mm_mul_ps(_mm_shuffle_ps::<0xff>(q, q), twice),
        );
        let mut a = [0.; 4];
        _mm_storeu_ps(a.as_mut_ptr(), out);
        [a[0], a[1], a[2]]
    };
    m::finite(rotated, "source inverse translation")?;
    let rotated_input = m::rotate_point(qout, input)?;
    m::finite(
        std::array::from_fn(|i| {
            let leave = f32::from_bits(t[i].to_bits() & if forward19 { u32::MAX } else { 0 });
            rotated_input[i] + (leave - rotated[i])
        }),
        "source point output",
    )
}
#[cfg(target_arch = "aarch64")]
fn normalize(q: [f32; 4], guard: f32) -> ContextResult<[f32; 4]> {
    let [x, y, z, w] = m::finite(q, "interpolated quaternion")?;
    let n = (z * z + x * x) + (w * w + y * y);
    need(
        n.is_finite() && n > 0.,
        "source zero/nonfinite interpolated quaternion norm",
    )?;
    let r = unsafe {
        use std::arch::aarch64::*;
        vget_lane_f32(vrsqrte_f32(vdup_n_f32(n)), 0)
    };
    let u = (n * r) * r;
    let masked = f32::from_bits(u.to_bits() & if n != 0. && n != guard { u32::MAX } else { 0 });
    let s = (r * 0.5) * (3.0 - masked);
    m::finite(q.map(|v| s * v), "source normalized quaternion")
}
#[cfg(target_arch = "aarch64")]
fn point_selected(
    previous: Pose,
    current: Pose,
    input: [f32; 3],
    interval: f32,
    b8: f32,
    c8: f32,
    guard: f32,
    mask: PointMask,
) -> ContextResult<[f32; 3]> {
    let forward19 = matches!(mask, PointMask::Forward19);
    need(
        guard.to_bits() == 0x7f800000,
        "uncharacterized source numeric profile",
    )?;
    let r = if interval > f32::from_bits(0x2b8cbccc) {
        1.0 / interval
    } else {
        0.0
    };
    let alpha_b = r * b8;
    let alpha_c = r * c8;
    need(
        alpha_b.is_finite() && alpha_c.is_finite(),
        "source alpha overflow unsupported",
    )?;
    let p = previous.q;
    let c = current.q;
    let dot = (p[2] * c[2] + p[0] * c[0]) + (p[3] * c[3] + p[1] * c[1]);
    need(
        dot.is_finite(),
        "source hemisphere dot overflow unsupported",
    )?;
    let short = if dot.to_bits() >> 31 != 0 {
        p.map(|v| f32::from_bits(v.to_bits() ^ 0x80000000))
    } else {
        p
    };
    let alpha = match mask {
        PointMask::Inverse107 => alpha_b,
        PointMask::Forward19 | PointMask::Inverse67 => alpha_c,
    };
    let raw = std::array::from_fn(|i| (short[i] - c[i]) * alpha + c[i]);
    let enter_raw = normalize(raw, guard)?;
    let leave_raw = normalize(raw, guard)?;
    let enter = if forward19 { [0., 0., 0., 1.] } else { enter_raw };
    let inverse = m::inverse_point(enter)?;
    let leave = if forward19 { leave_raw } else { [0., 0., 0., 1.] };
    let qout = product(inverse, leave);
    m::finite(qout, "source interpolated product")?;
    let t: [f32; 3] =
        std::array::from_fn(|i| (previous.t[i] - current.t[i]) * alpha + current.t[i]);
    m::finite(t, "source interpolated translation")?;
    let rotated = if forward19 {
        [0.; 3]
    } else {
        m::rotate_point(qout, t)?
    };
    m::finite(rotated, "source inverse translation")?;
    let rotated_input = m::rotate_point(qout, input)?;
    m::finite(
        std::array::from_fn(|i| {
            let leave = f32::from_bits(t[i].to_bits() & if forward19 { u32::MAX } else { 0 });
            rotated_input[i] + (leave - rotated[i])
        }),
        "source point output",
    )
}
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
fn point_selected(
    _: Pose,
    _: Pose,
    _: [f32; 3],
    _: f32,
    _: f32,
    _: f32,
    _: f32,
    _: PointMask,
) -> ContextResult<[f32; 3]> {
    Err(super::ContextError(
        "source RCP/RSQRT SIMD primitive unavailable".into(),
    ))
}

pub(super) fn point(previous: Pose, current: Pose, input: [f32; 3], interval: f32,
    b8: f32, c8: f32, guard: f32) -> ContextResult<[f32; 3]> {
    point_selected(previous, current, input, interval, b8, c8, guard, PointMask::Inverse107)
}

pub(super) fn point19(previous: Pose, current: Pose, input: [f32; 3], interval: f32,
    b8: f32, c8: f32, guard: f32) -> ContextResult<[f32; 3]> {
    point_selected(previous, current, input, interval, b8, c8, guard, PointMask::Forward19)
}

pub(super) fn point67(previous: Pose, current: Pose, input: [f32; 3], interval: f32,
    b8: f32, c8: f32, guard: f32) -> ContextResult<[f32; 3]> {
    point_selected(previous, current, input, interval, b8, c8, guard, PointMask::Inverse67)
}

#[cfg(target_arch="x86_64")]
pub(super) fn product(inverse:[f32;4],leave:[f32;4])->[f32;4] {
    use std::arch::x86_64::*;
    unsafe {
        let q=_mm_loadu_ps(inverse.as_ptr());
        let leave=_mm_loadu_ps(leave.as_ptr());
        let sign = _mm_castsi128_ps(_mm_setr_epi32(0, 0, 0, i32::MIN));
        let a = _mm_mul_ps(
            _mm_xor_ps(_mm_shuffle_ps::<0xb2>(q, q), sign),
            _mm_shuffle_ps::<0xa9>(leave, leave),
        );
        let b = _mm_mul_ps(
            _mm_xor_ps(_mm_shuffle_ps::<0x5f>(q, q), sign),
            _mm_movelh_ps(leave, leave),
        );
        let d = _mm_mul_ps(
            _mm_shuffle_ps::<0x09>(q, q),
            _mm_shuffle_ps::<0x12>(leave, leave),
        );
        let out = _mm_add_ps(
            _mm_add_ps(a, b),
            _mm_sub_ps(_mm_mul_ps(_mm_shuffle_ps::<0xff>(leave, leave), q), d),
        );
        let mut v = [0.; 4];
        _mm_storeu_ps(v.as_mut_ptr(), out);
        v
    }
}
#[cfg(target_arch = "aarch64")]
pub(super) fn product(inverse: [f32; 4], leave: [f32; 4]) -> [f32; 4] {
    let [x, y, z, w] = inverse;
    let [lx, ly, lz, lw] = leave;
    [
        w * lx + x * lw + y * lz - z * ly,
        w * ly - x * lz + y * lw + z * lx,
        w * lz + x * ly - y * lx + z * lw,
        w * lw - x * lx - y * ly - z * lz,
    ]
}
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
pub(super) fn product(_:[f32;4],_:[f32;4])->[f32;4] {unreachable!("source SSE admission precedes product")}
