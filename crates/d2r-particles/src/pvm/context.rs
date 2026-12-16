//! Explicit owned application/frame parents for source PVM transforms.
//!
//! These immutable inputs carry data only. Application time cannot substitute
//! for the `time_b8` and `time_c8` interpolation inputs. The finite path
//! without interpolation depends on the actual owned time views.
//! Interpolation requires additional initialized operands.
use super::{
    EffectProgram,
    native_host::Pose,
    runtime::{InstanceConfig, SeedPolicy, SlotRule, ViewInput},
};
use std::sync::Arc;
mod math;
pub(super) use math::{scale_local, unscale_local};
pub mod provider;
pub mod time;
mod interpolation;
mod l2w;
pub mod lifecycle;
pub mod orientation_field;
pub mod vectorfield;
mod transform;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("PVM context: {0}")]
pub struct ContextError(pub String);
pub type ContextResult<T> = Result<T, ContextError>;
fn need(ok: bool, message: impl Into<String>) -> ContextResult<()> {
    if ok {
        Ok(())
    } else {
        Err(ContextError(message.into()))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppIdentity {
    pub application: u64,
    pub instance: u64,
    pub generation: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceEpoch {
    pub installation: u64,
    pub resource: u64,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PoseSample {
    pub sequence: u64,
    pub seconds: f64,
    pub pose: Pose,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OwnerFrame {
    pub owner: u64,
    pub previous: PoseSample,
    pub current: PoseSample,
    pub velocity: [f32; 3],
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneFrame {
    pub app: AppIdentity,
    pub source: SourceEpoch,
    pub scene_generation: u64,
    pub view_generation: u64,
    pub scene_l2w: [[f32; 4]; 3],
    pub view: ViewInput,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClockFrame {
    pub sequence: u64,
    pub previous_seconds: f64,
    pub current_seconds: f64,
    pub delta_seconds: f32,
}
/// Actual shared program and complete caller-issued instance configuration.
/// No Default, seed derivation, camera probe, source admission or stub opt-in.
pub struct ActualAppInstanceConfig {
    program: Arc<EffectProgram>,
    config: InstanceConfig,
    app: AppIdentity,
    source: SourceEpoch,
    owner: Option<u64>,
}
impl ActualAppInstanceConfig {
    pub fn new(
        program: Arc<EffectProgram>,
        config: InstanceConfig,
        app: AppIdentity,
        source: SourceEpoch,
        owner: Option<u64>,
    ) -> ContextResult<Arc<Self>> {
        need(
            config.owner_scale.is_finite() && config.owner_scale > 0.,
            "owner scale must be finite and positive",
        )?;
        need(
            matches!(config.seed, SeedPolicy::Native { .. }),
            "actual app must supply explicit native root random word",
        )?;
        need(
            config.slot_rule == SlotRule::Native,
            "actual app requires original child seed slot rule",
        )?;
        need(
            !config.allow_reference_stubs,
            "actual app cannot enable reference warn-and-zero stubs",
        )?;
        need(
            config
                .owner_velocity
                .iter()
                .chain(config.camera_position.iter())
                .all(|x| x.is_finite()),
            "nonfinite instance velocity/camera",
        )?;
        if let Some(q) = config.owner_q {
            need(
                q.iter().all(|x| x.is_finite()),
                "nonfinite instance owner quaternion",
            )?;
        }
        Ok(Arc::new(Self {
            program,
            config,
            app,
            source,
            owner,
        }))
    }
    pub fn program(&self) -> &Arc<EffectProgram> {
        &self.program
    }
    pub fn config(&self) -> &InstanceConfig {
        &self.config
    }
    pub fn app(&self) -> AppIdentity {
        self.app
    }
    pub fn source(&self) -> SourceEpoch {
        self.source
    }
    pub fn owner(&self) -> Option<u64> {
        self.owner
    }
}
/// One actual application's complete immutable pose/clock/scene/view input set.
/// Finite/value association validation does not recover original native fields.
pub struct FrameContext {
    parent: Arc<ActualAppInstanceConfig>,
    clock: ClockFrame,
    owner: Option<OwnerFrame>,
    scene: SceneFrame,
}
impl FrameContext {
    pub fn new(
        parent: Arc<ActualAppInstanceConfig>,
        clock: ClockFrame,
        owner: Option<OwnerFrame>,
        scene: SceneFrame,
    ) -> ContextResult<Arc<Self>> {
        need(
            scene.app == parent.app,
            "foreign application/instance/generation in scene",
        )?;
        need(
            scene.source == parent.source,
            "foreign installation/resource generation in scene",
        )?;
        need(
            clock.delta_seconds.is_finite() && clock.delta_seconds > 0.,
            "actual simulation dt must be finite positive",
        )?;
        need(
            clock.previous_seconds.is_finite()
                && clock.current_seconds.is_finite()
                && clock.previous_seconds < clock.current_seconds,
            "actual simulation clock must advance",
        )?;
        need(
            scene
                .scene_l2w
                .iter()
                .flatten()
                .chain(scene.view.view.iter())
                .all(|x| x.is_finite()),
            "nonfinite actual scene/view matrix",
        )?;
        need(
            owner.as_ref().map(|o| o.owner) == parent.owner,
            "missing/foreign actual owner",
        )?;
        if let Some(o) = owner {
            need(
                o.previous.sequence < o.current.sequence && o.current.sequence == clock.sequence,
                "owner previous/current/clock sequence differs",
            )?;
            need(
                o.previous.seconds == clock.previous_seconds
                    && o.current.seconds == clock.current_seconds,
                "owner previous/current samples differ from actual app clock",
            )?;
            need(
                o.velocity.iter().all(|x| x.is_finite()),
                "nonfinite actual owner velocity",
            )?;
            for (name, sample) in [("previous", o.previous), ("current", o.current)] {
                need(
                    sample
                        .pose
                        .t
                        .iter()
                        .chain(sample.pose.q.iter())
                        .all(|x| x.is_finite()),
                    format!("nonfinite {name} actual owner pose"),
                )?;
                need(
                    sample.pose.q.iter().any(|x| *x != 0.),
                    format!("zero {name} actual owner quaternion"),
                )?;
            }
        }
        Ok(Arc::new(Self {
            parent,
            clock,
            owner,
            scene,
        }))
    }
    pub fn parent(&self) -> &Arc<ActualAppInstanceConfig> {
        &self.parent
    }
    pub fn clock(&self) -> ClockFrame {
        self.clock
    }
    pub fn owner(&self) -> Option<OwnerFrame> {
        self.owner
    }
    pub fn scene(&self) -> SceneFrame {
        self.scene
    }
    /// Same actual configuration allocation, not equality of descriptive IDs.
    pub fn require_parent(&self, parent: &Arc<ActualAppInstanceConfig>) -> ContextResult<()> {
        need(
            Arc::ptr_eq(parent, &self.parent),
            "foreign actual instance configuration owner",
        )
    }
}
/// Raw signed int carrier preserved exactly, including high bits. Original
/// source constants may use the VM PTR bank; no pointer dereference is implied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransformMask(u32);
impl TransformMask {
    pub fn from_signed(mask: i32) -> Self {
        Self(mask as u32)
    }
    pub fn raw(self) -> u32 {
        self.0
    }
    pub fn filter(self) -> u32 {
        self.0 & 7
    }
    pub fn enter(self) -> u32 {
        (self.0 >> 3) & 3
    }
    pub fn leave(self) -> u32 {
        (self.0 >> 5) & 3
    }
    /// Exact source-contract guard only. It does not establish math for a mask.
    pub fn require_exact(self, expected: u32) -> ContextResult<Self> {
        need(
            self.0 == expected,
            format!(
                "unsupported raw mask {:#010x}; exact source contract requires {expected:#010x}",
                self.0
            ),
        )?;
        Ok(self)
    }
}

/// Owned source scalar descriptor. Counts are retained verbatim: original
/// eligibility reads lane0 regardless of count, so backing must exist even at0.
#[derive(Clone, Debug)]
pub struct ScalarTimeView {
    backing: Arc<[f32]>,
    base: usize,
    count: u32,
    stride_bytes: u32,
}
impl ScalarTimeView {
    pub(crate) fn checked_extent(&self)->ContextResult<()> {
        if self.count==0{return need(self.base<self.backing.len(),"source zero-count view still needs readable source backing");}
        let last=(self.count as usize-1).checked_mul(self.stride_bytes as usize/4).and_then(|o|self.base.checked_add(o));
        need(last.is_some_and(|i|i<self.backing.len()),"source view count/stride/backing extent overflow")
    }
    pub(crate) fn lane(&self,index:usize)->ContextResult<f32> {
        self.checked_extent()?;need(index<self.count as usize,"source time lane outside logical count")?;
        Ok(self.backing[self.base+index*(self.stride_bytes as usize/4)])
    }
    pub(crate) fn subview(&self,start:usize,count:usize)->ContextResult<Self> {
        self.checked_extent()?;
        need(count>0&&start.checked_add(count).is_some_and(|n|n<=self.count as usize),"source time subview outside actual count")?;
        let base=start.checked_mul(self.stride_bytes as usize/4).and_then(|o|self.base.checked_add(o)).ok_or_else(||ContextError("source time subview offset overflow".into()))?;
        let view=Self::new(self.backing.clone(),base,count as u32,self.stride_bytes)?;view.checked_extent()?;Ok(view)
    }
    pub fn new(
        backing: Arc<[f32]>,
        base: usize,
        count: u32,
        stride_bytes: u32,
    ) -> ContextResult<Self> {
        need(
            base < backing.len(),
            "NeedInput: scalar source time view has no readable lane0",
        )?;
        need(
            stride_bytes % 4 == 0,
            "NeedInput: typed source time view requires f32 word stride",
        )?;
        need(
            backing[base].is_finite(),
            "NeedInput: nonfinite source time lane",
        )?;
        Ok(Self {
            backing,
            base,
            count,
            stride_bytes,
        })
    }
    pub fn backing(&self) -> &Arc<[f32]> {
        &self.backing
    }
    pub fn value(&self) -> f32 {
        self.backing[self.base]
    }
    pub fn count(&self) -> u32 {
        self.count
    }
    pub fn stride_bytes(&self) -> u32 {
        self.stride_bytes
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TickTimes {
    pub scene_time: f32,
    pub effect_age: f32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FpPolicy {
    control: u32,
}
impl FpPolicy {
    pub fn current_thread() -> ContextResult<Self> {
        Ok(Self {
            control: math::controls()?,
        })
    }
    pub fn control_bits(self) -> u32 {
        self.control
    }
    fn validate(self) -> ContextResult<()> {
        need(
            math::controls()? == self.control,
            "NeedInput: actual thread FP control differs from source context",
        )
    }
}
pub struct SourceInputs {
    pub interval_seconds: f32,
    pub time_b8: ScalarTimeView,
    pub time_c8: ScalarTimeView,
    pub owner_handles: Option<Arc<[i32]>>,
    pub times: TickTimes,
    pub fp: FpPolicy,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct TransformCounts {
    pub point: u64,
    pub derivative: u64,
    pub source_payload_zero: u64,
}
/// Scalar execution context built from real owned app inputs, not a finished
/// transform callback. No native time publisher or interpolation default.
pub struct SourceTransformContext {
    phase: Option<Arc<time::SourcePhase>>,
    frame: Arc<FrameContext>,
    inputs: SourceInputs,
    counts: [std::sync::atomic::AtomicU64; 3],
}
impl SourceTransformContext {
    pub fn new(frame: Arc<FrameContext>, inputs: SourceInputs) -> ContextResult<Arc<Self>> {
        need(
            inputs.interval_seconds.is_finite(),
            "NeedInput: nonfinite source interval",
        )?;
        need(
            inputs.times.scene_time.is_finite() && inputs.times.effect_age.is_finite(),
            "NeedInput: nonfinite actual scene/effect clock",
        )?;
        inputs.fp.validate()?;
        Ok(Arc::new(Self {
            phase: None,
            frame,
            inputs,
            counts: std::array::from_fn(|_| std::sync::atomic::AtomicU64::new(0)),
        }))
    }
    pub fn frame(&self) -> &Arc<FrameContext> {
        &self.frame
    }
    pub fn phase(&self)->Option<&Arc<time::SourcePhase>> {self.phase.as_ref()}
    pub fn from_phase(frame:Arc<FrameContext>,phase:Arc<time::SourcePhase>,owner_handles:Option<Arc<[i32]>>,times:TickTimes,fp:FpPolicy)->ContextResult<Arc<Self>> {
        phase.validate_origin()?;
        need(Arc::ptr_eq(&frame,phase.frame()),"foreign source phase frame owner")?;
        let (b,c)=phase.views();let inputs=SourceInputs{interval_seconds:phase.update().interval(),time_b8:b.clone(),time_c8:c.clone(),owner_handles,times,fp};
        let mut context=Self::new(frame,inputs)?;Arc::get_mut(&mut context).unwrap().phase=Some(phase);Ok(context)
    }
    pub fn inputs(&self) -> &SourceInputs {
        &self.inputs
    }
    pub fn counts(&self) -> TransformCounts {
        use std::sync::atomic::Ordering::Relaxed;
        TransformCounts {
            point: self.counts[0].load(Relaxed),
            derivative: self.counts[1].load(Relaxed),
            source_payload_zero: self.counts[2].load(Relaxed),
        }
    }
    fn owner_scale(&self) -> f32 {
        self.frame.parent().config().owner_scale
    }
    fn inverse_scale(&self, value: [f32; 3]) -> ContextResult<[f32; 3]> {
        let scale = self.owner_scale();
        if scale == 1.0 {
            return Ok(value);
        }
        math::finite(unscale_local(value, scale), "inverse scaled owner vector")
    }
    fn owner_lane(&self) -> ContextResult<Option<OwnerFrame>> {
        let Some(handles) = &self.inputs.owner_handles else {
            return Ok(None);
        };
        // Scalar VM output count1. Source copy/zero occurs before handle reads
        // when owner count mismatches, including an actual empty descriptor.
        if handles.len() != 1 {
            return Ok(None);
        }
        need(
            handles[0] >= 0 && handles[0] == 0,
            "source invalid packed owner handle (not safe absence)",
        )?;
        let owner = self.frame.owner().ok_or_else(|| {
            ContextError("source missing actual owner registry slot".into())
        })?;
        Ok(Some(owner))
    }
    pub(crate) fn validate_point_inputs(&self) -> ContextResult<()> {
        if let Some(phase)=&self.phase{phase.validate_origin()?;}
        self.inputs.fp.validate()?;
        if self.owner_lane()?.is_some() {
            // Check for a broadcast zero in `time_c8` even though mask 107 selects `time_b8`.
            let _c8_zero =
                self.inputs.time_c8.stride_bytes() == 0 && self.inputs.time_c8.value() == 0.;
            need(
                self.phase.is_some() || self.inputs.time_b8.stride_bytes() == 0
                    && self.inputs.time_b8.value() == self.inputs.interval_seconds,
                "NeedInput: source107 selects interpolation for actual B8/stride/interval; characterized initialized interpolation operand required",
            )?;
        }
        Ok(())
    }
    pub fn point107(&self, mask: i32, input: [f32; 3]) -> ContextResult<[f32; 3]> {
        self.point107_at(mask,input,None)
    }
    pub(crate) fn point107_at(&self,mask:i32,input:[f32;3],lane:Option<(usize,usize)>)->ContextResult<[f32;3]> {
        TransformMask::from_signed(mask).require_exact(107)?;
        self.inverse_previous_point(input, lane)
    }

    fn inverse_previous_point(&self, input: [f32; 3], lane: Option<(usize, usize)>) -> ContextResult<[f32; 3]> {
        math::finite(input, "point input")?;
        self.validate_point_inputs()?;
        let out = match self.owner_lane()? {
            Some(o) => {
                let local = if let Some(phase) = &self.phase {
                    let (layer, index) = lane.unwrap_or_else(|| phase.first_lane());
                    let (b, c) = phase.lane(layer, index)?;
                    let interval = self.inputs.interval_seconds;
                    if self.inputs.time_b8.stride_bytes() == 0 && b == interval {
                        math::point(o.previous.pose, input)?
                    } else {
                        interpolation::point(o.previous.pose, o.current.pose, input, interval, b, c, phase.guard())?
                    }
                } else {
                    math::point(o.previous.pose, input)?
                };
                self.inverse_scale(local)?
            }
            None => input,
        };
        self.counts[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(out)
    }
    /// Mask 0x43 resolves the owner pose independently of the
    /// owner's matrix basis.
    pub(crate) fn point67_at(
        &self, input: [f32; 3], layer: usize, lane: usize,
    ) -> ContextResult<[f32; 3]> {
        math::finite(input, "point67 input")?;
        self.inputs.fp.validate()?;
        let phase = self.phase.as_ref().ok_or_else(|| {
            ContextError("NeedInput: point67 requires actual occupied phase".into())
        })?;
        let (b8, c8) = phase.lane(layer, lane)?;
        let Some(owner) = self.owner_lane()? else { return Ok(input) };
        use time::{SourcePhaseKind, SourceScope};
        let (b8_view, c8_view) = phase.views();
        let out = match phase.kind() {
            SourcePhaseKind::OccupiedRegular
                if b8.is_finite() && c8_view.stride_bytes() == 0 && c8 == 0.0 =>
            {
                math::point(owner.current.pose, input)?
            }
            SourcePhaseKind::Endpoint
                if phase.selection().1 == SourceScope::TimeVarying
                    && b8_view.stride_bytes() == 0 && c8_view.stride_bytes() == 4 =>
            {
                interpolation::point67(
                    owner.previous.pose, owner.current.pose, input,
                    phase.update().interval(), b8, c8, phase.guard(),
                )?
            }
            _ => return Err(ContextError(
                "NeedInput: point67 requires ordinary broadcast C8 zero or actual TimeVarying tail timing".into(),
            )),
        };
        let out = self.inverse_scale(out)?;
        self.counts[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(out)
    }

    /// The installed Lower Resist initialization selects the same previous
    /// pose and `time_b8` interpolation as the verified mask 107 point branch.
    pub(crate) fn point75_at(&self, input: [f32; 3], layer: usize, lane: usize) -> ContextResult<[f32; 3]> {
        need(self.phase.is_some(), "NeedInput: point75 requires actual occupied phase")?;
        self.inverse_previous_point(input, Some((layer, lane)))
    }

    pub fn derivative107(
        &self,
        mask: i32,
        input: [f32; 3],
        payload: Option<&Arc<super::vm::SpawnEvent>>,
    ) -> ContextResult<[f32; 3]> {
        TransformMask::from_signed(mask).require_exact(107)?;
        // A present payload, even an empty event, gives a zero derivative
        // before any tag, owner or timing reads. This is the defined result.
        let out = if payload.is_some() {
            self.counts[2].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            [0.; 3]
        } else {
            self.inputs.fp.validate()?;
            math::finite(input, "derivative input")?;
            match self.owner_lane()? {
                None => [0.; 3],
                Some(o) => {
                    let matrix = math::derivative_matrix(
                        o.previous.pose.q,
                        o.current.pose.q,
                        o.velocity,
                        self.inputs.interval_seconds,
                    )?;
                    self.inverse_scale(math::apply(matrix, input)?)?
                }
            }
        };
        self.counts[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(out)
    }
}

#[cfg(test)]
#[path = "context_tests.rs"]
mod tests;

#[cfg(test)]
mod owner_scale_tests;
