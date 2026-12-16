//! Mask 19 uses the payload of the current invocation.
//! Retained particle birth tags do not supply this payload.
use super::*;
use crate::pvm::vm::SpawnEvent;

impl SourceTransformContext {
    pub(crate) fn derivative19(
        &self, mask: i32, input: [f32; 3], payload: Option<&Arc<SpawnEvent>>,
    ) -> ContextResult<[f32; 3]> {
        TransformMask::from_signed(mask).require_exact(19)?;
        // Even an empty payload returns zero before owner, input or interval reads.
        if payload.is_some() { return Ok([0.; 3]); }
        self.inputs.fp.validate()?;
        let Some(owner) = self.owner_lane()? else { return Ok([0.; 3]); };
        math::finite(input, "source derivative input")?;
        let previous = math::rotation(owner.previous.pose.q);
        let current = math::rotation(owner.current.pose.q);
        let reciprocal = if self.inputs.interval_seconds > f32::from_bits(0x2b8cbccc) {
            1.0 / self.inputs.interval_seconds
        } else { 0.0 };
        let mut matrix: [[f32; 4]; 4] = std::array::from_fn(|i|
            std::array::from_fn(|j| (current[i][j] - previous[i][j]) * reciprocal));
        matrix[3] = [owner.velocity[0], owner.velocity[1], owner.velocity[2], 0.];
        for row in matrix { math::finite(row, "source derivative matrix")?; }
        math::apply(matrix, scale_local(input, self.owner_scale()))
    }

    pub(crate) fn point19_at(
        &self, mask: i32, input: [f32; 3], payload: Option<&Arc<SpawnEvent>>,
        lane: Option<(usize, usize)>,
    ) -> ContextResult<[f32; 3]> {
        TransformMask::from_signed(mask).require_exact(19)?;
        self.inputs.fp.validate()?;
        math::finite(input, "source point input")?;
        if let Some(phase) = &self.phase { phase.validate_origin()?; }
        // Existing owned task expansion supplies one selected scalar payload
        // record per Run. A partial payload suppresses ALL owner fallback.
        if let Some(event) = payload.filter(|e| e.has_position || e.has_orientation) {
            let mut out = input;
            if event.has_orientation {
                math::finite(event.orientation, "source payload quaternion")?;
                out = math::rotate_point(event.orientation, out)?;
            }
            if event.has_position {
                math::finite(event.position, "source payload translation")?;
                out = std::array::from_fn(|i| out[i] + event.position[i]);
            }
            return math::finite(out, "source payload point");
        }
        let Some(owner) = self.owner_lane()? else { return Ok(input); };
        let input = scale_local(input, self.owner_scale());
        // Check both time views for broadcast eligibility. Mask 19 selects `time_c8`.
        self.inputs.time_b8.checked_extent()?;
        self.inputs.time_c8.checked_extent()?;
        let (b8, c8) = if let Some(phase) = &self.phase {
            let (layer, index) = lane.unwrap_or_else(|| phase.first_lane());
            phase.lane(layer, index)?
        } else { (self.inputs.time_b8.value(), self.inputs.time_c8.value()) };
        need(b8.is_finite() && c8.is_finite(), "source nonfinite actual time lane")?;
        if self.inputs.time_c8.stride_bytes() != 0 || c8 != 0. {
            let phase = self.phase.as_ref().ok_or_else(|| ContextError(
                "NeedInput: mask 19 point interpolation requires an initialized phase with a normalization guard".into()))?;
            return interpolation::point19(owner.previous.pose, owner.current.pose, input,
                self.inputs.interval_seconds, b8, c8, phase.guard());
        }
        let rotated = math::rotate_point(owner.current.pose.q, input)?;
        math::finite(std::array::from_fn(|i| rotated[i] + owner.current.pose.t[i]),
            "source current owner point")
    }
}

#[cfg(test)]
#[path = "l2w_tests.rs"]
mod tests;
