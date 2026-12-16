//! Source specialized masks17/18 and characterized canonical basis constructor.
use super::provider::{SourceOwner, SourceStep};
use super::*;
use crate::pvm::vm::SpawnEvent;
use std::sync::Weak;
pub(crate) struct SourceOwnerMatrices {
    owner: Weak<SourceOwner>,
    frame: Arc<FrameContext>,
    previous: [[f32; 4]; 4],
    current: [[f32; 4]; 4],
}
pub(super) fn initialized_basis() -> [[f32; 4]; 4] {
    let mut rows = [[0.; 4]; 4];
    for i in 0..4 {
        rows[i][i] = f32::from_bits(0x3f800000);
    }
    rows
}
impl SourceStep {
    pub fn publish_owner_matrices(
        self: &Arc<Self>,
        previous: [[f32; 4]; 4],
        current: [[f32; 4]; 4],
    ) -> ContextResult<()> {
        self.validate()?;
        let frame = self.transform().frame();
        let scale = frame.parent().config().owner_scale;
        let scaled = |mut matrix: [[f32; 4]; 4]| {
            if scale != 1.0 {
                for row in &mut matrix[..3] {
                    for component in &mut row[..3] {
                        *component *= scale;
                    }
                }
            }
            matrix
        };
        let (previous, current) = (scaled(previous), scaled(current));
        need(
            previous
                .iter()
                .flatten()
                .chain(current.iter().flatten())
                .all(|v| v.is_finite()),
            "source full owner matrices finite supported domain",
        )?;
        let owner = frame.owner().ok_or_else(|| {
            ContextError("source owner matrices require actual pose samples".into())
        })?;
        need(
            previous[3][..3].iter().map(|v| v.to_bits()).eq(owner
                .previous
                .pose
                .t
                .iter()
                .map(|v| v.to_bits()))
                && current[3][..3].iter().map(|v| v.to_bits()).eq(owner
                    .current
                    .pose
                    .t
                    .iter()
                    .map(|v| v.to_bits())),
            "source full owner matrices differ from actual pose translation",
        )?;
        self.matrices
            .set(Arc::new(SourceOwnerMatrices {
                owner: Arc::downgrade(self.owner()),
                frame: frame.clone(),
                previous,
                current,
            }))
            .map_err(|_| ContextError("source owner matrices already published".into()))
    }
    pub(crate) fn matrix_parent(&self) -> Option<&Arc<SourceOwnerMatrices>> {
        self.matrices.get()
    }
    pub(crate) fn matrices(self: &Arc<Self>) -> ContextResult<&Arc<SourceOwnerMatrices>> {
        self.validate()?;
        let m = self.matrices.get().ok_or_else(|| {
            ContextError("NeedInput: actual full owner matrix history absent".into())
        })?;
        need(
            m.owner
                .upgrade()
                .is_some_and(|owner| Arc::ptr_eq(&owner, self.owner()))
                && Arc::ptr_eq(&m.frame, self.transform().frame()),
            "foreign source owner matrices",
        )?;
        Ok(m)
    }
}
impl SourceTransformContext {
    pub(crate) fn point1718_at(
        &self,
        mask: i32,
        input: [f32; 3],
        payload: Option<&Arc<SpawnEvent>>,
        lane: (usize, usize),
        matrices: Option<&Arc<SourceOwnerMatrices>>,
    ) -> ContextResult<[f32; 3]> {
        need(
            mask == 17 || mask == 18,
            "source unsupported signed mask",
        )?;
        self.inputs.fp.validate()?;
        math::finite(input, "source vector")?;
        if let Some(phase) = self.phase() {
            phase.validate_origin()?;
        }
        if let Some(event) = payload.filter(|e| e.has_position || e.has_orientation) {
            if mask == 17 && event.has_position {
                return math::finite(
                    std::array::from_fn(|i| input[i] + event.position[i]),
                    "source17 actual payload translation",
                );
            }
            if mask == 18 && event.has_orientation {
                return math::rotate_point(
                    math::finite(event.orientation, "source18 actual payload Q")?,
                    input,
                );
            }
            return Ok(input); // A present partial payload suppresses owner fallback.
        }
        let Some(owner) = self.owner_lane()? else {
            return Ok(input);
        };
        self.inputs.time_b8.checked_extent()?;
        self.inputs.time_c8.checked_extent()?;
        let (b8, c8) = if let Some(phase) = self.phase() {
            phase.lane(lane.0, lane.1)?
        } else {
            (self.inputs.time_b8.value(), self.inputs.time_c8.value())
        };
        need(
            b8.is_finite() && c8.is_finite(),
            "source finite time views required",
        )?;
        let interp = self.inputs.time_c8.stride_bytes() != 0 || c8 != 0.;
        if mask == 17 {
            let matrices = matrices.ok_or_else(|| {
                ContextError("NeedInput: source17 actual full owner matrices absent".into())
            })?;
            let actual = matrices
                .owner
                .upgrade()
                .ok_or_else(|| ContextError("source17 matrix owner expired".into()))?;
            actual.require_live()?;
            need(
                Arc::ptr_eq(&matrices.frame, &self.frame),
                "foreign source17 matrix frame",
            )?;
            if let Some(phase) = self.phase() {
                phase.require_owner(&actual)?;
            }
            let t = if !interp {
                matrices.current[3]
            } else {
                let r = if self.inputs.interval_seconds > f32::from_bits(0x2b8cbccc) {
                    1. / self.inputs.interval_seconds
                } else {
                    0.
                };
                let alpha_b = r * b8;
                let alpha_c = r * c8;
                need(
                    alpha_b.is_finite() && alpha_c.is_finite(),
                    "source17 alpha overflow",
                )?;
                let delta: [f32; 4] =
                    std::array::from_fn(|i| matrices.previous[3][i] - matrices.current[3][i]);
                let enter: [f32; 4] =
                    std::array::from_fn(|i| delta[i] * alpha_c + matrices.current[3][i]);
                let leave: [f32; 4] =
                    std::array::from_fn(|i| delta[i] * alpha_c + matrices.current[3][i]);
                math::finite(enter, "source17 full enter translation")?;
                math::finite(leave, "source17 full leave translation")?;
                std::array::from_fn(|i| leave[i] - f32::from_bits(enter[i].to_bits() & 0))
            };
            return math::finite(std::array::from_fn(|i| input[i] + t[i]), "source17 output");
        }
        let q = if !interp {
            owner.current.pose.q
        } else {
            let phase = self.phase().ok_or_else(|| {
                ContextError("source18 actual interpolation phase absent".into())
            })?;
            need(
                phase.guard() == f32::INFINITY,
                "source18 norm guard uncharacterized",
            )?;
            let r = if self.inputs.interval_seconds > f32::from_bits(0x2b8cbccc) {
                1. / self.inputs.interval_seconds
            } else {
                0.
            };
            let alpha_b = r * b8;
            let alpha_c = r * c8;
            need(
                alpha_b.is_finite() && alpha_c.is_finite(),
                "source18 alpha overflow",
            )?;
            let p = owner.previous.pose.q;
            let c = owner.current.pose.q;
            let dot = (c[0] * p[0] + c[2] * p[2]) + (c[1] * p[1] + c[3] * p[3]);
            need(dot.is_finite(), "source18 hemisphere overflow")?;
            let p = if dot.to_bits() >> 31 != 0 {
                p.map(|v| f32::from_bits(v.to_bits() ^ 0x80000000))
            } else {
                p
            };
            let raw_enter = std::array::from_fn(|i| (p[i] - c[i]) * alpha_c + c[i]);
            let raw_leave = std::array::from_fn(|i| (p[i] - c[i]) * alpha_c + c[i]);
            let normalized_enter = orientation_field::normalize_quaternion(raw_enter)?;
            let normalized_leave = orientation_field::normalize_quaternion(raw_leave)?;
            // Actual source ANDN/OR enter mask, after both normalizations.
            let enter = std::array::from_fn(|i| {
                f32::from_bits((normalized_enter[i].to_bits() & 0) | [0, 0, 0, 0x3f800000][i])
            });
            let inverse = math::inverse_point(enter)?;
            interpolation::product(inverse, normalized_leave)
        };
        math::rotate_point(q, scale_local(input, self.owner_scale()))
    }
}
#[cfg(test)]
#[path = "transform_tests.rs"]
mod tests;
