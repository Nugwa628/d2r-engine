//! Characterized source scalar orientation callbacks and distinct pCtxI parents.
use super::provider::{SourceContext, SourceOwner, SourceStep};
use super::*;
use std::sync::Weak;

pub struct SourceCoordinates {
    context: Weak<SourceContext>,
    generation: u64,
    selector: usize,
    basis:[[f32;4];4],
}
pub(crate) struct SourcePctxI {
    owner: Weak<SourceOwner>,
    frame: Arc<FrameContext>,
    coordinates: Arc<SourceCoordinates>,
    current_matrix: [[f32; 4]; 3],
}
impl SourceContext {
    /// A standalone owned context initializes the coordinate selector to zero.
    /// This immutable generation exposes no other selector publisher.
    pub fn coordinates_source_initialized(self: &Arc<Self>) -> Arc<SourceCoordinates> {
        self.coordinates
            .get_or_init(|| {
                Arc::new(SourceCoordinates {
                    context: Arc::downgrade(self),
                    generation: self.generation(),
                    selector: 0,
                    basis:super::transform::initialized_basis(),
                })
            })
            .clone()
    }
    pub(crate) fn coordinates(&self) -> ContextResult<&Arc<SourceCoordinates>> {
        self.coordinates.get().ok_or_else(|| {
            ContextError("NeedInput: source coordinate initializer absent".into())
        })
    }
}
impl SourceCoordinates {
    fn require(&self, context: &Arc<SourceContext>) -> ContextResult<()> {
        need(
            self.context
                .upgrade()
                .is_some_and(|c| Arc::ptr_eq(&c, context))
                && self.generation == context.generation(),
            "foreign/expired source coordinate generation",
        )
    }
    fn codes(&self) -> [i32; 3] {
        [
            [1, 2, 3],
            [1, 3, -2],
            [1, 2, -3],
            [1, 3, 2],
            [1, 2, 3],
            [1, 2, 3],
        ][self.selector]
    }
    fn handedness(&self) -> f32 {
        if [true, true, false, false, true, true][self.selector] {
            1.
        } else {
            -1.
        }
    }
    fn direction(&self, index: usize) -> [f32; 3] {
        let code = match index {
            0 => -self.codes()[0],
            1 => self.codes()[0],
            2 => -self.codes()[1],
            3 => self.codes()[1],
            4 => self.codes()[2],
            5 => -self.codes()[2],
            _ => unreachable!(),
        };
        let mut v = [0.; 3];
        v[code.unsigned_abs() as usize - 1] = if code < 0 { -1. } else { 1. };
        v
    }
    pub(crate) fn forward(&self, input: [f32; 3]) -> ContextResult<[f32; 4]> {
        forward_orientation(input, self.direction(5), self.direction(2))
    }
    pub(crate) fn forward_up(&self, f: [f32; 3], u: [f32; 3]) -> ContextResult<[f32; 4]> {
        math::finite(f, "source FU arg0")?;
        math::finite(u, "source FU arg1")?;
        let f = normalize_or(f, 1e-13, self.direction(4), true)?;
        let h = self.handedness();
        let fallback = normalize_or(
            cross(self.direction(3), f).map(|v| h * v),
            1e-13,
            self.direction(1),
            true,
        )?;
        let side = normalize_or(cross(u, f).map(|v| h * v), 1e-13, fallback, true)?;
        let raw = cross(f, side);
        let n = raw[2] * raw[2] + ((raw[0] * raw[0] + 0.) + raw[1] * raw[1]);
        let root = refined_root(n, true)?;
        let up = raw.map(|v| h * (v * root));
        let mut matrix = [[0.; 3]; 3];
        for (i, row) in [side, [up[0], up[1], up[2]], f].into_iter().enumerate() {
            let code = self.codes()[i];
            let sign = if code < 0 { -h } else { h };
            matrix[code.unsigned_abs() as usize - 1] = row.map(|v| v * sign);
        }
        matrix_quaternion(matrix)
    }
}
/// The native particle host uses initialized coordinate selector zero (forward -Z, fallback -Y).
pub(crate) fn initialized_forward(input: [f32; 3]) -> ContextResult<[f32; 4]> {
    forward_orientation(input, [0., 0., -1.], [0., -1., 0.])
}

fn forward_orientation(input: [f32; 3], reference: [f32; 3], fallback: [f32; 3]) -> ContextResult<[f32; 4]> {
    math::finite(input, "source F orientation operand")?;
    let f = normalize_or(input, 1e-8, reference, false)?;
    let axis = normalize_or(cross(reference, f), 1e-5, fallback, false)?;
    let dot = (((reference[0] * f[0]) + 0.) + (reference[1] * f[1])) + (reference[2] * f[2]);
    let dot = dot.max(-1.).min(1.);
    let half = dot * 0.5;
    let sin = (0.5 - half).sqrt();
    let w = (half + 0.5).sqrt();
    math::finite(
        [axis[0] * sin, axis[1] * sin, axis[2] * sin, w],
        "source F orientation output",
    )
}
#[cfg(target_arch = "x86_64")]
fn refined_root(n: f32, masked: bool) -> ContextResult<f32> {
    need(
        n.is_finite() && n > 0.,
        "source orientation degenerate/nonfinite normalization unsupported",
    )?;
    let r = unsafe {
        use std::arch::x86_64::*;
        _mm_cvtss_f32(_mm_rsqrt_ss(_mm_set_ss(n)))
    };
    let product = (n * r) * r;
    let term = if masked && (n == 0. || n == f32::INFINITY) {
        0.
    } else {
        product
    };
    let value = (r * 0.5) * (3. - term);
    need(value.is_finite(), "source orientation root overflow")?;
    Ok(value)
}
#[cfg(target_arch = "aarch64")]
fn refined_root(n: f32, masked: bool) -> ContextResult<f32> {
    need(
        n.is_finite() && n > 0.,
        "source orientation degenerate/nonfinite normalization unsupported",
    )?;
    let r = unsafe {
        use std::arch::aarch64::*;
        vget_lane_f32(vrsqrte_f32(vdup_n_f32(n)), 0)
    };
    let product = (n * r) * r;
    let term = if masked && (n == 0. || n == f32::INFINITY) {
        0.
    } else {
        product
    };
    let value = (r * 0.5) * (3. - term);
    need(value.is_finite(), "source orientation root overflow")?;
    Ok(value)
}
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
fn refined_root(_: f32, _: bool) -> ContextResult<f32> {
    Err(ContextError(
        "source orientation needs characterized x86_64 SSE profile".into(),
    ))
}
fn normalize_or(
    v: [f32; 3],
    threshold: f32,
    fallback: [f32; 3],
    masked: bool,
) -> ContextResult<[f32; 3]> {
    let n = ((v[0] * v[0] + 0.) + v[1] * v[1]) + v[2] * v[2];
    need(n.is_finite(), "source orientation norm overflow")?;
    if n > threshold {
        let r = refined_root(n, masked)?;
        math::finite(v.map(|x| x * r), "source orientation normalized vector")
    } else {
        Ok(fallback)
    }
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn matrix_quaternion(m: [[f32; 3]; 3]) -> ContextResult<[f32; 4]> {
    let trace = (m[0][0] + m[1][1]) + m[2][2];
    let (t, values) = if trace > 0. {
        let t = trace + 1.;
        (
            t,
            [m[1][2] - m[2][1], m[2][0] - m[0][2], m[0][1] - m[1][0], t],
        )
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let t = ((m[0][0] - m[1][1]) - m[2][2]) + 1.;
        (
            t,
            [t, m[1][0] + m[0][1], m[2][0] + m[0][2], m[1][2] - m[2][1]],
        )
    } else if m[1][1] > m[0][0] && m[1][1] > m[2][2] {
        let t = ((m[1][1] - m[0][0]) - m[2][2]) + 1.;
        (
            t,
            [m[1][0] + m[0][1], t, m[2][1] + m[1][2], m[2][0] - m[0][2]],
        )
    } else {
        let t = (m[2][2] - (m[0][0] + m[1][1])) + 1.;
        (
            t,
            [m[2][0] + m[0][2], m[2][1] + m[1][2], t, m[0][1] - m[1][0]],
        )
    };
    let r = refined_root(t, false)? * 0.5;
    math::finite(values.map(|v| v * r), "source matrix quaternion")
}
impl SourceStep {
    pub fn publish_owner_matrix(
        self: &Arc<Self>,
        coordinates: Arc<SourceCoordinates>,
        current_matrix: [[f32; 4]; 3],
    ) -> ContextResult<()> {
        self.validate()?;
        coordinates.require(self.owner().context())?;
        need(
            self.transform().frame().owner().is_some(),
            "pCtxI actual owner registry missing",
        )?;
        need(
            current_matrix.iter().flatten().all(|v| v.is_finite()),
            "source owner matrix finite supported domain",
        )?;
        self.pctxi
            .set(Arc::new(SourcePctxI {
                owner: Arc::downgrade(self.owner()),
                frame: self.transform().frame().clone(),
                coordinates,
                current_matrix,
            }))
            .map_err(|_| ContextError("source owner matrix already published for step".into()))
    }
    pub(crate) fn axis(
        self: &Arc<Self>,
        symbol: &str,
        layer: usize,
        lane: usize,
    ) -> ContextResult<[f32; 3]> {
        let p = self.pctxi.get().ok_or_else(|| {
            ContextError("NeedInput: actual pCtxI owner matrix absent".into())
        })?;
        p.require(self)?;
        let context = self.transform();
        let (_, c) = time_lane(context, layer, lane)?;
        let code = match symbol {
            "effect.axisUp_pCtxI" => p.coordinates.codes()[1],
            "effect.axisForward_pCtxI" => -p.coordinates.codes()[2],
            _ => {
                return Err(ContextError(
                    "uncharacterized source pCtxI axis symbol".into(),
                ));
            }
        };
        if context.inputs().time_c8.stride_bytes()!=0 || c!=0. {
            let phase=context.phase().ok_or_else(||ContextError("source axis interpolation phase absent".into()))?;
            need(phase.guard()==f32::INFINITY,"uncharacterized source axis norm guard")?;
            let previous=context.frame().owner().unwrap().previous.pose.q;
            let dot=(previous[0]*previous[0]+previous[2]*previous[2])+(previous[1]*previous[1]+previous[3]*previous[3]);
            need(dot.is_finite(),"source axis self-square overflow")?;
            let signed=if dot.to_bits()>>31!=0{previous.map(|v|f32::from_bits(v.to_bits()^0x80000000))}else{previous};
            let inverse=if context.inputs().interval_seconds>f32::from_bits(0x2b8cbccc){1./context.inputs().interval_seconds}else{0.};let alpha=inverse*c;
            need(alpha.is_finite(),"source axis alpha overflow")?;
            let raw=std::array::from_fn(|i|previous[i]+(signed[i]-previous[i])*alpha);
            let q=normalize_quaternion(raw)?;
            let row=p.coordinates.basis[code.unsigned_abs() as usize-1];
            let sign=if code<0{-1.}else{1.};
            return math::rotate_point(q,[row[0]*sign,row[1]*sign,row[2]*sign]);
        }
        let sign = if code < 0 { -1. } else { 1. };
        let col = code.unsigned_abs() as usize - 1;
        math::finite(
            std::array::from_fn(|i| p.current_matrix[i][col] * sign),
            "source pCtxI matrix column",
        )
    }
    pub(crate) fn orientation_field(
        self: &Arc<Self>,
        layer: usize,
        lane: usize,
    ) -> ContextResult<[f32; 4]> {
        let p = self.pctxi.get().ok_or_else(|| {
            ContextError("NeedInput: actual pCtxI owner pair absent".into())
        })?;
        p.require(self)?;
        let context = self.transform();
        let (_, c8) = time_lane(context, layer, lane)?;
        let owner = context.frame().owner().unwrap();
        let current = owner.current.pose.q;
        let previous = owner.previous.pose.q;
        if context.inputs().time_c8.stride_bytes() == 0 && c8 == 0. {
            return Ok(current);
        }
        let phase = context.phase().ok_or_else(|| {
            ContextError("source orientation interpolation phase absent".into())
        })?;
        need(
            phase.guard() == f32::INFINITY,
            "uncharacterized source orientation norm guard",
        )?;
        let dot = (current[0] * previous[0] + current[2] * previous[2])
            + (current[1] * previous[1] + current[3] * previous[3]);
        need(dot.is_finite(), "source orientation dot overflow")?;
        let previous = if dot.to_bits() >> 31 != 0 {
            previous.map(|v| f32::from_bits(v.to_bits() ^ 0x80000000))
        } else {
            previous
        };
        let inverse = if context.inputs().interval_seconds > f32::from_bits(0x2b8cbccc) {
            1. / context.inputs().interval_seconds
        } else {
            0.
        };
        let alpha = inverse * c8;
        need(
            alpha.is_finite(),
            "source orientation interpolation overflow",
        )?;
        let q: [f32; 4] = std::array::from_fn(|i| current[i] + (previous[i] - current[i]) * alpha);
        let n = (q[0] * q[0] + q[2] * q[2]) + (q[1] * q[1] + q[3] * q[3]);
        let r = refined_root(n, true)?;
        math::finite(q.map(|v| r * v), "source pCtxI interpolated orientation")
    }
}
impl SourcePctxI {
    fn require(&self, step: &Arc<SourceStep>) -> ContextResult<()> {
        step.validate()?;
        self.coordinates.require(step.owner().context())?;
        need(
            self.owner
                .upgrade()
                .is_some_and(|owner| Arc::ptr_eq(&owner, step.owner()))
                && Arc::ptr_eq(&self.frame, step.transform().frame()),
            "foreign pCtxI owner/frame",
        )?;
        let handles = step
            .transform()
            .inputs()
            .owner_handles
            .as_ref()
            .ok_or_else(|| ContextError("source pCtxI handle association missing".into()))?;
        need(
            handles.as_ref() == [0],
            "source pCtxI supported uniform owner handle0 required; invalid/partial handles refused",
        )
    }
}
fn time_lane(
    context: &SourceTransformContext,
    layer: usize,
    lane: usize,
) -> ContextResult<(f32, f32)> {
    context.inputs().fp.validate()?;
    if let Some(phase) = context.phase() {
        phase.validate_origin()?;
        let (selected, _, first, count) = phase.selection();
        need(
            layer == selected && lane >= first && lane - first < count,
            "pCtxI time lane outside actual source span",
        )?;
        Ok((0., phase.views().1.lane(lane - first)?))
    } else {
        context.inputs().time_c8.checked_extent()?;
        Ok((0., context.inputs().time_c8.lane(0)?))
    }
}
#[cfg(test)]
#[path = "orientation_tests.rs"]
mod tests;

pub(super) fn normalize_quaternion(q:[f32;4])->ContextResult<[f32;4]> {
    math::finite(q,"source raw quaternion")?;
    let n=(q[0]*q[0]+q[2]*q[2])+(q[1]*q[1]+q[3]*q[3]);
    let r=refined_root(n,true)?;
    math::finite(q.map(|v|r*v),"source normalized quaternion")
}
