//! Effect runtime: exact port of the reference `EffectRuntime::tick` (LayerModel A), `ParticlePool`
//! and `LayerTickHarness` with the probe_b host loop semantics. One instance = one placed effect.
use super::bind::{EffectProgram, LayerProgram, Program};
use super::native_host::LightPool;
use super::vm::{self, FloatSlot, OwnerHost, Run, Rv, Scratch, SpawnEvent, TickHost, VmError};
use std::sync::Arc;
pub mod cohort;
pub mod scopes;
mod source;
pub mod life;

const FIB: u32 = 0x9E37_79B1;
const SPAWN_ADDEND: u32 = 111;
const MAX_POOL: usize = 1 << 17;

/// TFastRandU32
#[derive(Clone, Copy, Default, Debug)]
pub struct Rng(pub u32);
impl Rng {
    #[inline]
    pub fn advance(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(0x000D_0F95).wrapping_add(0x00D1_9EC3);
        self.0
    }
}
/// Per-particle harness state (`LayerTickHarness`), minus the per-tick uniform host values.
#[derive(Clone)]
pub struct Particle {
    pub regs: [Vec<Rv>; 4],
    pub rng: Rng,
    pub init_scene_time: f32,
    pub time_window_end: f32,
    pub time_window_start: f32,
    pub spawn_translate: [f32; 3],
    pub spawn_quat: [f32; 4],
    pub spawn_scale: [f32; 3],
    pub has_int: bool,
    pub int_width: u8,
    pub int_payload: [i32; 4],
    pub int_payload_id: u32,
    pub has_bool: bool,
    pub bool_width: u8,
    pub bool_payload: [i32; 4],
    pub bool_payload_id: u32,
    pub spawn_position_payload_id: u32,
    pub spawn_orientation_payload_id: u32,
    pub float_slots: Vec<FloatSlot>,
    pub int_slots: Vec<super::typed_integer_events::IntSlot>,
    pub self_id: u64,
    pub parent_self_id: u64,
    /// grass probe D2R_ICE_SOURCE_IDENTITIES: (self, parent) source identity pair.
    pub source_identity: Option<(u64, u64)>,
    pub parent_rng: u32,
    pub was_dead_at_frame_start: bool,
    pub life_ratio: f32,
}
impl Particle {
    pub(crate) fn new(regs: [usize; 4]) -> Particle {
        Particle {
            regs: std::array::from_fn(|b| vec![Rv::default(); regs[b]]),
            rng: Rng(0),
            init_scene_time: 0.0,
            time_window_end: 0.0,
            time_window_start: 0.0,
            spawn_translate: [0.0; 3],
            spawn_quat: [0.0, 0.0, 0.0, 1.0],
            spawn_scale: [1.0; 3],
            has_int: false,
            int_width: 0,
            int_payload: [0; 4],
            int_payload_id: 0,
            has_bool: false,
            bool_width: 0,
            bool_payload: [0; 4],
            bool_payload_id: 0,
            spawn_position_payload_id: 0,
            spawn_orientation_payload_id: 0,
            float_slots: Vec::new(),
            int_slots: Vec::new(),
            self_id: 0,
            parent_self_id: 0,
            source_identity: None,
            parent_rng: 0,
            was_dead_at_frame_start: false,
            life_ratio: 0.0,
        }
    }
    #[inline]
    pub fn is_dead(&self) -> bool {
        self.life_ratio.to_bits() >= 0x3F80_0000
    }
    #[inline]
    fn mark_dead(&mut self) {
        self.life_ratio = 1.0;
    }
}
pub struct Pool {
    pub particles: Vec<Particle>,
    /// AoS externals: `ext[p * ext_count + slot]`.
    pub ext: Vec<Rv>,
    pub ext_count: usize,
}
impl Pool {
    fn new(lp: &LayerProgram) -> Pool {
        Pool { particles: vec![Particle::new(lp.registers_per_bank)], ext: vec![Rv::default(); lp.external_count], ext_count: lp.external_count }
    }
    fn grow(&mut self, lp: &LayerProgram, n: usize) {
        while self.particles.len() < n {
            self.particles.push(Particle::new(lp.registers_per_bank));
        }
        self.ext.resize(n * self.ext_count, Rv::default());
    }
}

/// Root random word policy (887r A.3/A.5: the native root provider is UNRESOLVED).
/// Masked local-to-world (`xform_l2w_*_masked`) outside the layer init scope. In the probes of the accepted captures
/// the occupied update path does not read the saved spawn position/orientation payload; the masked transform takes
/// the owner / emitter transform instead. `Off` (default) = the former path: every scope reads the payload, so
/// every evolve adds the spawn translation again. One predicate for both accepted fixtures: the ShockhitSm
/// native19 switch (`!inInitScope`, every masked call); the narrower Enchant probe gate (`isPoint && mask == 17
/// && !inInitScope`) gives the same Enchant output (CPU test enchant, and vfx_enchant calls the masked
/// transform outside init only as point mask 17). Native newborn-update scheduling and phase lifetime:
/// HYPOTHESIS. `D2R_PVM_UPDATE_CONTEXT=all` (diagnostic) starts every instance with `Update`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UpdateContext {
    /// The former path (payload in every scope).
    #[default]
    Off,
    /// Outside init the masked transform does not read the spawn payload (owner / emitter transform instead).
    Update,
}
impl UpdateContext {
    /// `D2R_PVM_UPDATE_CONTEXT=all`: diagnostic default for every new instance (unset = `Off`).
    pub fn env_default() -> UpdateContext {
        static D: std::sync::OnceLock<UpdateContext> = std::sync::OnceLock::new();
        *D.get_or_init(|| UpdateContext::from_var(std::env::var(UpdateContext::ENV).ok().as_deref()))
    }
    /// The switch of [`UpdateContext::env_default`].
    pub const ENV: &'static str = "D2R_PVM_UPDATE_CONTEXT";
    /// The decision of [`UpdateContext::env_default`] for a `D2R_PVM_UPDATE_CONTEXT` value (`None` = unset).
    pub fn from_var(value: Option<&str>) -> UpdateContext {
        match value {
            Some(v) if v.trim().eq_ignore_ascii_case("all") => UpdateContext::Update,
            _ => UpdateContext::Off,
        }
    }
    /// Outside the init scope, the masked transform skips the spawn payload.
    #[inline]
    pub fn skips_payload(self, in_init: bool) -> bool {
        self == UpdateContext::Update && !in_init
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SeedPolicy {
    /// Reference runtime default: `baseRngSeed (0xC0FFEE00) + layer*0x9E3779B1 + 111`, children
    /// `parent + base + layer*0x9E3779B1 + 111` (EffectId-free reference policy; recordings 867/887).
    Reference,
    /// probe_b D2R_NATIVE_SEED: root `rootWord + layer*0x9E3779B1 + 111` (HOST POLICY), children
    /// `parentWord + RandomSeedModifier + 111` (887r A.1 native).
    Native { root_word: u32 },
}
/// Child seed destination-slot rule (887r A.1 / task 141).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SlotRule {
    /// Native: the destination pool index is NOT added (probe D2R_SEED_SLOT).
    Native,
    /// Unpatched reference `ParticlePool::initRange`: seed + slot index (probe_b as run by live_particles).
    ReferenceAddsSlot,
}
#[derive(Clone, Debug)]
pub struct InstanceConfig {
    pub seed: SeedPolicy,
    pub slot_rule: SlotRule,
    /// Per-instance EffectID (light-pool equality only).
    pub effect_id: i32,
    /// Object owner rotation (emitter rotation; translation applied by the renderer).
    pub owner_q: Option<[f32; 4]>,
    /// Positive finite uniform scale of local offsets and velocities, independent of particle size.
    pub owner_scale: f32,
    /// Owner velocity (producer UNRESOLVED, default 0).
    pub owner_velocity: [f32; 3],
    /// `__a_ObjectState` (object mode mapping UNRESOLVED).
    pub object_state: Option<i32>,
    /// Camera position for `view.*` (probe inspection camera (3,2,-8) by default). Builds the default
    /// view matrix (identity rotation, translation = -position) until `set_view` supplies one.
    pub camera_position: [f32; 3],
    /// `__a_ColorVariantIndex` host attribute (probe D2R_COLOR_VARIANT_INDEX, set every frame); `None` = the
    /// program's installed default (probe default; the approved 843/897 orb look).
    pub color_variant: Option<i32>,
    /// Allow the program's verified reference warn-and-zero stubs (`EffectProgram::reference_stubs`).
    pub allow_reference_stubs: bool,
    /// Missile host attributes (probe D2R_MISSILE_FRAMES / D2R_MISSILE_HZ, main.cpp): `(frames, hz)`.
    /// Each frame publishes `__a_MissileFrames = frames/hz`, `__a_MissileSlowFactor = 1`,
    /// `__a_MissileCurrentFrame = min(frames, floor(age*hz))/hz`, `__a_MissileRange = frames/hz` (druid-skills3);
    /// the effect runs while `age*hz < frames`.
    pub missile_frames: Option<(f32, f32)>,
    /// skills: D2R native axis selector 0 on any owner rotation (probe `D2R_ICE_NATIVE_AXIS_SELECTOR=0`
    /// rule, `probe_host::native_axis`, there bounded to identity owners): `effect.axisUp` = l2w column 1,
    /// `effect.axisForward` = -column 2 (the other `effect.axis*` from the same table), and
    /// `scene.orientation_fu_norm` = the basis Z = forward, Y = up (reproduces the three captured selector-0
    /// cases, `scene_orientation`). Off = the reference (887/904) Z-up mapping (Up = column 2, Forward = column 1).
    pub native_axes: bool,
    /// `scene.intersect` reports no hit (distance +inf), taking precedence over `scene_collider`.
    /// Off without `scene_collider` falls back to the reference stub (distance 0).
    pub no_scene_hit: bool,
    /// Optional world collider answered by `scene.intersect` (e.g. horizontal ground plane at
    /// simulation-space elevation `y = ground_y`) when `no_scene_hit` is false.
    pub scene_collider: Option<super::SceneCollider>,
    /// Int host attributes (native type 25) set once at creation, before the first tick, through
    /// [`EffectInstance::set_host_int`] (e.g. `__a_WeaponState`); a program without the attribute ignores it.
    pub host_ints: Vec<(String, i32)>,
}
/// druid-skills3: the `__a_MissileRange` host attribute is published with `missile_frames` (`D2R_MISSILE_RANGE=0` off).
pub fn missile_range_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("D2R_MISSILE_RANGE").map_or(true, |v| v.trim() != "0"))
}
impl Default for InstanceConfig {
    fn default() -> Self {
        InstanceConfig {
            seed: SeedPolicy::Reference,
            slot_rule: SlotRule::Native,
            effect_id: 1,
            owner_q: None,
            owner_scale: 1.0,
            owner_velocity: [0.0; 3],
            object_state: None,
            camera_position: [3.0, 2.0, -8.0],
            color_variant: None,
            allow_reference_stubs: false,
            missile_frames: None,
            native_axes: false,
            no_scene_hit: false,
            scene_collider: None,
            host_ints: Vec::new(),
        }
    }
}
/// Per-frame view input (`EffectFrameInputs::view.view`, column-major 4x4 as the reference `Mat4`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewInput {
    pub view: [f32; 16],
}
impl ViewInput {
    /// The probe capture camera: identity rotation, `m[12..14] = -position`.
    pub fn probe(position: [f32; 3]) -> Self {
        let mut view = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        view[12] = -position[0];
        view[13] = -position[1];
        view[14] = -position[2];
        ViewInput { view }
    }
    /// `EffectRuntime::updateCameras` (renderUnitsPerSimUnit = 1): camera position and basis.
    pub fn camera(&self) -> ([f32; 3], [[f32; 3]; 3]) {
        let m = &self.view;
        let inv_scale = 1.0f32;
        let mut pos = [0f32; 3];
        for j in 0..3 {
            pos[j] = -((m[j * 4] * m[12]) + (m[j * 4 + 1] * m[13]) + (m[j * 4 + 2] * m[14])) * inv_scale;
        }
        let row = |i: usize| [m[i], m[4 + i], m[8 + i]];
        let r2 = row(2);
        (pos, [row(0), [-r2[0], -r2[1], -r2[2]], row(1)])
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeError(pub String);
impl From<VmError> for RuntimeError {
    fn from(e: VmError) -> Self {
        RuntimeError(e.0)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum SceneView {
    Disabled,
    Explicit,
    Renderer,
}

/// One running original effect instance (all mutable state; the program is shared).
pub struct EffectInstance {
    lifecycle: Option<life::LifecycleRuntime>,
    pending: bool,
    scope_plan: Option<Arc<scopes::SourceScopePlan>>,
    last_host:Option<super::context::ClockFrame>,
    source:Option<Arc<super::context::provider::SourceStep>>,
    actual:Option<ActualRuntime>,
    payloads:Vec<Vec<Option<Arc<SpawnEvent>>>>,
    pub program: Arc<EffectProgram>,
    pub cfg: InstanceConfig,
    pub pools: Vec<Pool>,
    queues: Vec<Vec<SpawnEvent>>,
    spawn_heads: Vec<u32>,
    pub spawned_totals: Vec<u64>,
    next_self_id: u64,
    scene_time: f32,
    initialized: bool,
    /// Per-layer pre-resolved `(slot, words)` for `attribute_defaults` and host attributes.
    default_slots: Vec<Vec<(u16, [u32; 4])>>,
    /// Per-layer pre-resolved `(slot, words)` for `overrides`.
    override_slots: Vec<Vec<(u16, [u32; 4])>>,
    /// `attributeOverrides_` in insertion order.
    overrides: Vec<(String, [u32; 4])>,
    /// Cached indices into `overrides` for [`super::bind::STD_HOST_ATTR_NAMES`].
    std_override_idx: [Option<usize>; 7],
    scratch: Box<Scratch>,
    lights: LightPool,
    decals: LightPool,
    /// Object-effect model instances.
    models: super::model::ModelPool,
    owner: OwnerHost,
    /// Host frame counter (probe `frame`).
    pub frame: u64,
    effect_age: f32,
    effect_running: bool,
    /// `_pksi_vvHasTeleported_SI` host input (pvmfn, producer UNRESOLVED, default false).
    teleported: bool,
    /// teleport_rules: `effect.isTeleporting` host input (owner-cache bit 04, default false).
    owner_teleporting: bool,
    /// hitend: [`EffectInstance::stop_effect`] (sticky).
    stopped: bool,
    /// ce-pool 1211: [`EffectInstance::set_missile_residence`] (frames at the `missile_frames` rate).
    missile_residence: Option<f32>,
    max_tick_delta: f32,
    max_tick_count: i32,
    incoming: Vec<SpawnEvent>,
    /// 904 moving owner: pose of the current host frame and of the last simulation tick.
    pose: Option<super::native_host::Pose>,
    last_pose: Option<super::native_host::Pose>,
    /// Explicit view (`set_view`); `None` = probe camera at `cfg.camera_position` (read every tick).
    view: Option<ViewInput>,
    scene_view: SceneView,
    /// Probe host profile (`new_probe_host`) and its view for the current tick.
    probe_state: Option<super::probe_host::ProbeHost>,
    probe_frame: Option<super::probe_host::ProbeFrame>,
    source_reservations: Vec<u32>,
    /// [`UpdateContext`] of the masked transform (default `Off`, or `D2R_PVM_UPDATE_CONTEXT=all`).
    update_context: UpdateContext,
}
struct ActualRuntime {
    parent:Arc<super::context::ActualAppInstanceConfig>,
    context:Arc<super::context::SourceTransformContext>,
    committed:Option<Arc<super::context::SourceTransformContext>>,
    poisoned:bool,
}
enum SpawnOwner {Legacy(SpawnEvent),Actual(Arc<SpawnEvent>)}
impl std::ops::Deref for SpawnOwner {
    type Target=SpawnEvent;
    fn deref(&self)->&SpawnEvent {match self {Self::Legacy(e)=>e,Self::Actual(e)=>e}}
}
fn same_config(a:&InstanceConfig,b:&InstanceConfig)->bool {
    a.seed==b.seed && a.slot_rule==b.slot_rule && a.effect_id==b.effect_id
        && a.owner_q.map(|v|v.map(f32::to_bits))==b.owner_q.map(|v|v.map(f32::to_bits))
        && a.owner_scale == b.owner_scale
        && a.owner_velocity.map(f32::to_bits)==b.owner_velocity.map(f32::to_bits)
        && a.camera_position.map(f32::to_bits)==b.camera_position.map(f32::to_bits)
        && a.object_state==b.object_state && a.color_variant==b.color_variant && a.allow_reference_stubs==b.allow_reference_stubs
        && a.missile_frames.map(|(frames, hz)| (frames.to_bits(), hz.to_bits()))
            == b.missile_frames.map(|(frames, hz)| (frames.to_bits(), hz.to_bits()))
        && a.native_axes==b.native_axes
        && a.no_scene_hit==b.no_scene_hit
        && super::SceneCollider::same_bits(a.scene_collider, b.scene_collider)
        && a.host_ints==b.host_ints
}

impl EffectInstance {
    pub fn install_phase(&mut self,phase:Arc<super::context::time::SourcePhase>)->Result<(),RuntimeError> {
        if self.actual.as_ref().is_some_and(|actual|actual.poisoned){return Err(RuntimeError("source phase instance poisoned; no retry after failure".into()));}
        let current=self.source.as_ref().ok_or_else(||RuntimeError("actual source provider absent".into()))?.clone();
        phase.require_owner(current.owner()).map_err(|e|RuntimeError(e.0))?;
        let old=current.transform();let context=super::context::SourceTransformContext::from_phase(phase.frame().clone(),phase,old.inputs().owner_handles.clone(),old.inputs().times,old.inputs().fp).map_err(|e|RuntimeError(e.0))?;
        let next=current.rephase(context).map_err(|e|RuntimeError(e.0))?;self.set_source_provider(next)
    }
    pub fn tick_frame_with_source_batch(&mut self,batch:Arc<super::context::time::SourceSubstepBatch>)->Result<(),RuntimeError> {
        if self.pending {return Err(RuntimeError("source cohort host frame pending".into()));}
        use super::context::time::SourceStepPublication;
        let result=(||->Result<(),RuntimeError>{
            let actual=self.actual.as_ref().ok_or_else(||RuntimeError("actual context absent".into()))?;
            if actual.poisoned{return Err(RuntimeError("source batch instance poisoned".into()));}
            batch.require_owner().map_err(|e|RuntimeError(e.0))?;
            if !Arc::ptr_eq(&self.program,batch.owner.parent().program())||!same_config(&self.cfg,batch.owner.parent().config())||!self.source.as_ref().is_some_and(|s|Arc::ptr_eq(s.owner(),&batch.owner)){return Err(RuntimeError("foreign source batch owner/config/program".into()));}
            if let Some(old)=self.last_host {if batch.host.sequence<=old.sequence||batch.host.previous_seconds!=old.current_seconds{return Err(RuntimeError("stale actual host batch clock".into()));}}
            if let Some(old)=&actual.committed {let first=batch.samples[0].transform.frame();if first.clock().sequence<=old.frame().clock().sequence||first.clock().previous_seconds!=old.frame().clock().current_seconds||first.owner().map(|o|o.previous)!=old.frame().owner().map(|o|o.current){return Err(RuntimeError("source batch does not continue committed actual samples".into()));}}
            for sample in &batch.samples {
                let source=match &sample.provider {
                    SourceStepPublication::Existing(existing)=>{if !Arc::ptr_eq(existing.owner(),&batch.owner){return Err(RuntimeError("foreign existing source step".into()));}existing.rephase(sample.transform.clone()).map_err(|e|RuntimeError(e.0))?},
                    SourceStepPublication::AdvancePublished{camera,bounds,actions}=>batch.owner.begin_step(sample.transform.clone(),camera.clone(),*bounds,*actions).map_err(|e|RuntimeError(e.0))?,
                    SourceStepPublication::Advance{scene,clip_columns,bounds,actions}=>{
                        let data=sample.transform.frame().scene();let camera=scene.publish_camera(sample.transform.frame().clock(),data.view_generation,data.view,*clip_columns).map_err(|e|RuntimeError(e.0))?;
                        batch.owner.begin_step(sample.transform.clone(),camera,*bounds,*actions).map_err(|e|RuntimeError(e.0))?
                    }
                };
                self.set_source_provider(source.clone())?;source.claim(&sample.transform).map_err(|e|RuntimeError(e.0))?;
                if super::funcs::requires_point_context(&self.program){sample.transform.validate_point_inputs().map_err(|e|RuntimeError(e.0))?;}
                self.set_std_host_attr(0,batch.step.to_bits(),31)?;
                if let Some(s)=self.cfg.object_state{self.set_std_host_attr(1,s as u32,25)?;}
                if let Some(c)=self.cfg.color_variant{self.set_std_host_attr(2,c as u32,25)?;}
                self.tick(batch.step,sample.transform.inputs().times.effect_age)?;
                self.effect_age=sample.transform.inputs().times.effect_age+batch.step;
                self.actual.as_mut().unwrap().committed=Some(self.context().unwrap().clone());
            }
            self.frame+=1;self.last_host=Some(batch.host);Ok(())
        })();
        if result.is_err(){if let Some(actual)=&mut self.actual{actual.poisoned=true;}}
        result
    }
    pub fn new_with_source_provider(step:Arc<super::context::provider::SourceStep>)->Result<Self,RuntimeError> {
        step.validate().map_err(|e|RuntimeError(e.0))?;
        let mut instance=Self::new_with_context(step.owner().parent().clone(),step.transform().clone())?;
        step.owner().attach().map_err(|e|RuntimeError(e.0))?;instance.source=Some(step);Ok(instance)
    }
    pub fn source_provider(&self)->Option<&Arc<super::context::provider::SourceStep>> {self.source.as_ref()}
    pub fn set_source_provider(&mut self,step:Arc<super::context::provider::SourceStep>)->Result<(),RuntimeError> {
        let old=self.source.as_ref().ok_or_else(||RuntimeError("instance lacks actual source owner".into()))?;
        if !Arc::ptr_eq(old.owner(),step.owner()){return Err(RuntimeError("foreign actual source owner".into()));}
        step.validate().map_err(|e|RuntimeError(e.0))?;self.set_context(step.transform().clone())?;self.source=Some(step);Ok(())
    }
    pub fn new(program: Arc<EffectProgram>, cfg: InstanceConfig) -> Result<EffectInstance, RuntimeError> {
        if !program.probe_host_functions.is_empty() {
            return Err(RuntimeError(format!("functions of the probe host profile need new_host (UNRESOLVED otherwise): {:?}", program.probe_host_functions)));
        }
        Self::create(program, cfg, None, SceneView::Disabled, None)
    }
    /// An instance under the probe host profile (`probe_host`), the host of the recorded
    /// Oblivion Knight skull captures. Explicit history rows must cover every frame that is ticked.
    pub fn new_probe_host(program: Arc<EffectProgram>, cfg: InstanceConfig, host: super::probe_host::ProbeHost) -> Result<EffectInstance, RuntimeError> {
        Self::create(program, cfg, Some(host), SceneView::Disabled, None)
    }
    /// Use the original single-active-camera SceneCtx callback with an explicit
    /// View on every tick. The other viewer host callbacks retain their domains.
    pub fn new_with_source_scene_view(
        program: Arc<EffectProgram>,
        cfg: InstanceConfig,
    ) -> Result<Self, RuntimeError> {
        if cfg.allow_reference_stubs
            || !program.probe_host_functions.is_empty()
            || program.reference_stubs.as_slice() != [super::scene_view::SIDE_SYMBOL]
        {
            return Err(RuntimeError("source SceneCtx requires the selected side-axis dependency and reference stubs disabled".into()));
        }
        Self::create(program, cfg, None, SceneView::Explicit, None)
    }

    /// Resolve SceneCtx from set_view each frame, using the configured probe camera during capture.
    pub fn new_with_render_view(program: Arc<EffectProgram>, mut cfg: InstanceConfig) -> Result<Self, RuntimeError> {
        cfg.allow_reference_stubs = false;
        let mut instance = Self::new_with_source_scene_view(program, cfg)?;
        instance.scene_view = SceneView::Renderer;
        Ok(instance)
    }

    /// Install real context before the deferred first initialization, with no
    /// change to the legacy InstanceConfig or constructor signature.
    pub fn new_with_context(parent:Arc<super::context::ActualAppInstanceConfig>,context:Arc<super::context::SourceTransformContext>)->Result<Self,RuntimeError> {
        context.frame().require_parent(&parent).map_err(|e|RuntimeError(e.0))?;
        Self::create(parent.program().clone(), parent.config().clone(), None, SceneView::Disabled,
            Some(ActualRuntime { parent, context, committed: None, poisoned: false }))
    }

    fn create(
        program: Arc<EffectProgram>,
        cfg: InstanceConfig,
        probe_state: Option<super::probe_host::ProbeHost>,
        scene_view: SceneView,
        actual: Option<ActualRuntime>,
    ) -> Result<EffectInstance, RuntimeError> {
        if !cfg.owner_scale.is_finite() || cfg.owner_scale <= 0.0 {
            return Err(RuntimeError("owner scale must be finite and positive".into()));
        }
        if !program.unresolved_functions.is_empty() {
            return Err(RuntimeError(format!("unported/stubbed functions (UNRESOLVED): {:?}", program.unresolved_functions)));
        }
        if !program.reference_stubs.is_empty() && !cfg.allow_reference_stubs && scene_view == SceneView::Disabled {
            return Err(RuntimeError(format!("reference warn-and-zero stubs need allow_reference_stubs (UNRESOLVED): {:?}", program.reference_stubs)));
        }
        if actual.is_none() && probe_state.is_none() && super::funcs::requires_context(&program) {
            return Err(RuntimeError("source W2L functions require actual context before initialization".into()));
        }
        if let SeedPolicy::Native { .. } = cfg.seed {
            if program.child_rsm.is_none() {
                return Err(RuntimeError("native seed: RandomSeedModifier absent or non-uniform".into()));
            }
        }
        let (mtd, mtc) = match (program.max_tick_delta, program.max_tick_count) {
            (Ok(d), Ok(c)) => (d.unwrap_or(1.0), c.map(|c| c as i32).unwrap_or(1)),
            _ => (-2.0, -2),
        };
        let pools = program.layers.iter().map(Pool::new).collect();
        let n = program.layers.len();
        let default_slots = program
            .layers
            .iter()
            .map(|lp| {
                let mut out: Vec<(u16, [u32; 4])> = Vec::with_capacity(lp.attribute_defaults.len());
                for (name, v) in &lp.attribute_defaults {
                    let Some(b) = lp.binding(name) else { continue };
                    let s = b.resolved_slot();
                    match out.iter_mut().find(|d| d.0 == s) {
                        Some(d) => d.1 = *v,
                        None => out.push((s, *v)),
                    }
                }
                out
            })
            .collect();
        let owner = OwnerHost {
            scale: cfg.owner_scale,
            has_owner: cfg.owner_q.is_some(),
            q: cfg.owner_q.unwrap_or([0.0, 0.0, 0.0, 1.0]),
            velocity: cfg.owner_velocity,
            posed: false,
            cur: Default::default(),
            prev: Default::default(),
            step_dt: 0.0,
        };

        let mut inst = EffectInstance {
            lifecycle:None,
            pending:false,
            scope_plan:None,
            last_host:None,
            source:None,
            payloads:if actual.is_some() {(0..n).map(|_|Vec::new()).collect()} else {Vec::new()},
            actual,
            program,
            cfg,
            pools,
            queues: vec![Vec::new(); n],
            spawn_heads: vec![0; n],
            spawned_totals: vec![0; n],
            next_self_id: 1,
            scene_time: 0.0,
            initialized: false,
            default_slots,
            override_slots: vec![Vec::new(); n],
            overrides: Vec::new(),
            std_override_idx: [None; 7],
            scratch: Box::default(),
            lights: LightPool::default(),
            decals: LightPool::default(),
            models: Default::default(),
            owner,
            frame: 0,
            effect_age: 0.0,
            effect_running: true,
            teleported: false,
            owner_teleporting: false,
            stopped: false,
            missile_residence: None,
            max_tick_delta: mtd,
            max_tick_count: mtc,
            incoming: Vec::new(),
            pose: None,
            last_pose: None,
            view: None,
            scene_view,
            probe_state,
            probe_frame: None,
            source_reservations: vec![0; n],
            update_context: UpdateContext::env_default(),
        };
        // main.cpp: capture mode `runtime.setAttribute("effect.dt", {1/60,0,0,0})`.
        inst.set_override("effect.dt", [(1.0f32 / 60.0).to_bits(), 0, 0, 0]);
        for (name, v) in inst.cfg.host_ints.clone() {
            inst.set_host_int(&name, v)?;
        }
        Ok(inst)
    }
    pub fn context(&self)->Option<&Arc<super::context::SourceTransformContext>> {self.actual.as_ref().map(|a|&a.context)}
    pub fn source_payload(&self,layer:usize,slot:usize)->Option<&Arc<SpawnEvent>> {self.payloads.get(layer)?.get(slot)?.as_ref()}
    pub fn set_context(&mut self,context:Arc<super::context::SourceTransformContext>)->Result<(),RuntimeError> {
        let a=self.actual.as_mut().ok_or_else(||RuntimeError("legacy instance has no context parent".into()))?;
        if a.poisoned {return Err(RuntimeError("context instance poisoned; no retry after failure".into()));}
        context.frame().require_parent(&a.parent).map_err(|e|RuntimeError(e.0))?;a.context=context;Ok(())
    }
    fn set_override(&mut self, name: &str, v: [u32; 4]) {
        match self.overrides.iter_mut().find(|o| o.0 == name) {
            Some(o) => o.1 = v,
            None => self.overrides.push((name.to_owned(), v)),
        }
        for (li, lp) in self.program.layers.iter().enumerate() {
            let Some(b) = lp.binding(name) else { continue };
            let s = b.resolved_slot();
            let dest = &mut self.override_slots[li];
            match dest.iter_mut().find(|o| o.0 == s) {
                Some(o) => o.1 = v,
                None => dest.push((s, v)),
            }
        }
    }
    /// Fast path for [`super::bind::STD_HOST_ATTR_NAMES`] using pre-resolved per-layer slot tables.
    fn set_std_host_attr(&mut self, idx: usize, bits: u32, expected: u32) -> Result<(), RuntimeError> {
        let name = super::bind::STD_HOST_ATTR_NAMES[idx];
        let v = [bits, 0, 0, 0];
        for lp in &self.program.layers {
            let found = match lp.std_host_slots {
                Some(table) => table[idx],
                None => lp.binding(name).map(|b| (b.resolved_slot(), b.native_type)),
            };
            if let Some((_, native_type)) = found {
                if native_type != expected {
                    return Err(RuntimeError(format!("Unexpected host attribute type for {name}")));
                }
            }
        }
        for (li, lp) in self.program.layers.iter().enumerate() {
            let found = match lp.std_host_slots {
                Some(table) => table[idx],
                None => lp.binding(name).map(|b| (b.resolved_slot(), b.native_type)),
            };
            let Some((slot, _)) = found else { continue };
            let d = &mut self.default_slots[li];
            match d.iter_mut().find(|x| x.0 == slot) {
                Some(x) => x.1 = v,
                None => d.push((slot, v)),
            }
            let o = &mut self.override_slots[li];
            match o.iter_mut().find(|x| x.0 == slot) {
                Some(x) => x.1 = v,
                None => o.push((slot, v)),
            }
        }
        if let Some(oi) = self.std_override_idx[idx] {
            self.overrides[oi].1 = v;
        } else if let Some(oi) = self.overrides.iter().position(|o| o.0 == name) {
            self.overrides[oi].1 = v;
            self.std_override_idx[idx] = Some(oi);
        } else {
            let oi = self.overrides.len();
            self.overrides.push((name.to_owned(), v));
            self.std_override_idx[idx] = Some(oi);
        }
        Ok(())
    }
    /// `D2RSourceDefaults::hostAttribute`
    fn host_attribute(&mut self, name: &str, bits: u32, expected: u32) -> Result<(), RuntimeError> {
        self.host_words(name, [bits, 0, 0, 0], expected)
    }
    /// [`Self::host_attribute`] with all four value words (vector attributes).
    fn host_words(&mut self, name: &str, v: [u32; 4], expected: u32) -> Result<(), RuntimeError> {
        for (li, lp) in self.program.layers.iter().enumerate() {
            let Some(b) = lp.binding(name) else { continue };
            if b.native_type != expected {
                return Err(RuntimeError(format!("Unexpected host attribute type for {name}")));
            }
            let s = b.resolved_slot();
            let dest = &mut self.default_slots[li];
            match dest.iter_mut().find(|d| d.0 == s) {
                Some(d) => d.1 = v,
                None => dest.push((s, v)),
            }
        }
        self.set_override(name, v);
        Ok(())
    }
    /// Float3 host attribute `name` (`__a_TargetBone`), w word 0.
    /// `expected` is the float3 native type of the binding (the caller's constant, checked like the int and float setters).
    pub fn set_host_float3(&mut self, name: &str, v: [f32; 3], expected: u32) -> Result<(), RuntimeError> {
        self.host_words(name, [v[0].to_bits(), v[1].to_bits(), v[2].to_bits(), 0], expected)
    }
    /// The native type of host attribute `name` in the first layer that binds it (None = no layer binds it).
    pub fn host_attribute_type(&self, name: &str) -> Option<u32> {
        self.program.layers.iter().find_map(|lp| lp.binding(name).map(|b| b.native_type))
    }
    /// 904 moving owner: world pose of the owner for the next host frame (probe `pose` live key).
    /// The emitter local-to-world becomes rotation(q) + translation(t); `xform_w2w` mask 11 uses the pose
    /// of the previous simulation tick as history (887r C.2; first tick: previous = current).
    pub fn set_owner_pose(&mut self, t: [f32; 3], q: [f32; 4]) {
        self.pose = Some(super::native_host::Pose { t, q });
    }
    /// Owner velocity for `dxformdt_l2w` mask 17 (887r C.4; producer UNRESOLVED, host input).
    pub fn set_owner_velocity(&mut self, v: [f32; 3]) {
        self.owner.velocity = v;
    }
    /// `_pksi_vvHasTeleported_SI` reads the particle manager teleport flag. The native flag is set by the
    /// unit event (event identity UNRESOLVED, HYPOTHESIS a unit warp), cleared by the manager frame
    /// step. The viewer sets it after a player warp and clears it after the next simulation frame
    /// (ordering against the particle update UNRESOLVED). `effect.velocity` reads [`Self::set_owner_velocity`].
    pub fn set_teleported(&mut self, v: bool) {
        self.teleported = v;
    }
    /// teleport_rules: `effect.isTeleporting` (owner-cache bit 04 of this instance's owner; [`TickHost::owner_teleporting`]).
    /// The owner's transform update sets it when the host forces a teleport (bit 08) and clears it at the next
    /// update; the viewer forces it in the frame of a unit warp.
    pub fn set_owner_teleporting(&mut self, v: bool) {
        self.owner_teleporting = v;
    }
    /// Updates the host world collider answered by `scene.intersect` for subsequent ticks.
    pub fn set_scene_collider(&mut self, collider: Option<super::SceneCollider>) {
        self.cfg.scene_collider = collider;
    }
    /// skills caster overlays: `effect.isRunning` for an instance without `missile_frames` (an overlay
    /// whose owner went away with `hardKillOnDestroy=false` keeps ticking with isRunning false so its born
    /// particles finish; the owner-destroy = isRunning-false mapping is a HYPOTHESIS). With `missile_frames`
    /// the missile clock sets the flag every frame and this call has no effect.
    pub fn set_effect_running(&mut self, v: bool) {
        self.effect_running = v && !self.stopped;
    }
    /// hitend: the owner entity is gone (a missile hit) and its effect stops softly (EMULATED
    /// `hardKillOnDestroy:false`: `effect.isRunning` false at once, the program's own rules end its particles). Sticky:
    /// it also overrides the missile clock of `missile_frames`, whose attributes keep running.
    pub fn stop_effect(&mut self) {
        self.stopped = true;
        self.effect_running = false;
    }
    /// ce-pool 1211: the missile unit stays resident after its Range, so the missile clock of `missile_frames`
    /// keeps `effect.isRunning` true until `frames` (same rate) instead of the Range frames. The missile
    /// attributes are unchanged (`__a_MissileFrames` = Range, the current frame stops at Range). SOURCE: the Corpse
    /// Explosion guts missile (`corpseexplosion`, pCltDoFunc 69) lives Range + CltParam1 ("guts timeout") frames.
    /// HYPOTHESIS (as [`EffectInstance::set_effect_running`]): isRunning follows the life of the owning missile unit.
    /// None = isRunning ends at Range. [`EffectInstance::stop_effect`] still wins.
    pub fn set_missile_residence(&mut self, frames: Option<f32>) {
        self.missile_residence = frames;
    }
    /// A stopped VM can retain its initialization-only spawner roots. Queued
    /// births and live child layers still belong to the retiring instance.
    pub fn stopped_and_drained(&self) -> bool {
        self.stopped_and_drained_except(|_| false)
    }

    /// A terminal renderer can remain allocated after its output has ended
    /// (for example a zero-power point light). A caller may qualify that layer.
    pub fn stopped_and_drained_except(&self, inactive_renderer: impl Fn(usize) -> bool) -> bool {
        self.stopped && self.queues.iter().all(Vec::is_empty)
            && self.program.layers.iter().enumerate().all(|(i, layer)| {
                (layer.renderers.is_empty() && !self.program.is_kick_target(layer.id)) || self.alive(i) == 0
                    || (layer.kicked_events.is_empty() && inactive_renderer(i))
            })
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped
    }
    /// The [`UpdateContext`] of the masked local-to-world (set by the host per program; default `Off`).
    pub fn set_update_context(&mut self, c: UpdateContext) {
        self.update_context = c;
    }
    pub fn update_context(&self) -> UpdateContext {
        self.update_context
    }
    /// A float host attribute (native type 31), kept like the other host attributes.
    pub fn set_host_float(&mut self, name: &str, v: f32) -> Result<(), RuntimeError> {
        self.host_attribute(name, v.to_bits(), 31)
    }
    /// Reads the current float override value of host attribute `name`, if set.
    pub fn host_float(&self, name: &str) -> Option<f32> {
        self.overrides
            .iter()
            .find(|o| o.0 == name)
            .map(|o| f32::from_bits(o.1[0]))
    }
    /// A bool host attribute (native type 1, e.g. `__a_HighlightState`): true is all bits set, as the declaration
    /// defaults (`DefaultValueB*`) are read.
    pub fn set_host_bool(&mut self, name: &str, v: bool) -> Result<(), RuntimeError> {
        self.host_attribute(name, if v { u32::MAX } else { 0 }, 1)
    }
    /// castapi (sorcfire Hydra): an int host attribute (native type 25, e.g. `__a_MonsterState`), kept in the
    /// defaults and overrides like the other host attributes.
    pub fn set_host_int(&mut self, name: &str, v: i32) -> Result<(), RuntimeError> {
        self.host_attribute(name, v as u32, 25)
    }
    /// Camera view matrix for `view.*` (probe `view` live key / the engine camera).
    pub fn set_view(&mut self, view: ViewInput) {
        self.view = Some(view);
    }
    /// ribbon: the camera position the `view.*` functions read this tick (effect space): the
    /// explicit view, else the probe camera at `cfg.camera_position`.
    pub fn view_camera(&self) -> [f32; 3] {
        self.view.unwrap_or_else(|| ViewInput::probe(self.cfg.camera_position)).camera().0
    }
    /// Scene clock of the current particle snapshot, in the same epoch as init_scene_time.
    pub fn scene_time(&self) -> f32 {
        self.scene_time
    }
    /// One host frame (`tick <dt>` of probe_b live mode, 887r B.2 sub-steps).
    pub fn tick_frame(&mut self, dt: f32) -> Result<(), RuntimeError> {
        if self.pending {return Err(RuntimeError("source cohort host frame pending".into()));}
        if self.actual.is_some() {return self.tick_context(dt);}
        let side = self.render_side()?;
        self.tick_frame_impl(dt, side, None)
    }

    fn render_side(&self) -> Result<Option<[f32; 3]>, RuntimeError> {
        match self.scene_view {
            SceneView::Disabled => Ok(None),
            SceneView::Explicit => Err(RuntimeError("NeedInput: actual active SceneCtx View for this tick".into())),
            SceneView::Renderer => super::scene_view::side(self.view.unwrap_or_else(|| ViewInput::probe(self.cfg.camera_position))).map(Some),
        }
    }

    /// True when this instance has at least one layer with `>= 64` live particles
    /// whose evolve scope is pure (touches no shared light/decal/model pools) and eligible for
    /// intra-layer parallel evolve (`D2R_PVM_EVOLVE_PAR=0` off).
    pub fn has_large_parallel_layer(&self) -> bool {
        if !pvm_evolve_par_on()
            || self.pending
            || self.actual.is_some()
            || self.scene_view != SceneView::Disabled
            || self.scope_plan.is_some()
            || self.lifecycle.is_some()
        {
            return false;
        }
        self.program.layers.iter().enumerate().any(|(i, lp)| {
            self.pools[i].particles.len() >= PVM_EVOLVE_PAR_MIN
                && lp.evolve().is_pure_parallel_evolve()
                && self.pools[i].particles.iter().filter(|p| !p.is_dead()).count() >= PVM_EVOLVE_PAR_MIN
        })
    }

    /// Like [`Self::tick_frame`], spreading pure evolve layers with `>= 64` live
    /// particles across `pool_run(workers, work_fn)` (per-chunk `Scratch` + local event queue
    /// merged in ascending particle-slot order -> bit-identical to serial).
    pub fn tick_frame_with_pool(
        &mut self,
        dt: f32,
        pool_run: &(dyn Fn(usize, &(dyn Fn() + Sync)) + Sync),
    ) -> Result<(), RuntimeError> {
        if self.pending {return Err(RuntimeError("source cohort host frame pending".into()));}
        if self.actual.is_some() {return self.tick_context(dt);}
        if self.scene_view != SceneView::Disabled {
            return self.tick_frame(dt);
        }
        let pool = pvm_evolve_par_on().then_some(pool_run);
        self.tick_frame_impl(dt, None, pool)
    }

    /// Advance with this frame's actual finite affine world-to-view matrix.
    /// A source-camera tick has one active camera and native unit scale.
    pub fn tick_with_source_scene_view(
        &mut self,
        dt: f32,
        view: ViewInput,
    ) -> Result<(), RuntimeError> {
        if self.scene_view != SceneView::Explicit || !(dt.is_finite() && dt > 0.0) {
            return Err(RuntimeError("source SceneCtx tick requires an admitted instance and finite positive dt".into()));
        }
        let axis = super::scene_view::side(view)?;
        self.view = Some(view);
        self.tick_frame_impl(dt, Some(axis), None)
    }

    fn tick_frame_impl(
        &mut self,
        dt: f32,
        source_scene_side: Option<[f32; 3]>,
        pool_run: Option<&(dyn Fn(usize, &(dyn Fn() + Sync)) + Sync)>,
    ) -> Result<(), RuntimeError> {
        if !(dt > 0.0) {
            return Err(RuntimeError("tick dt".into()));
        }
        if self.max_tick_delta < -1.0 || self.max_tick_count < -1 {
            return Err(RuntimeError("non-uniform layer sub-step parameters (per-layer sub-steps not implemented)".into()));
        }
        let frame = self.frame;
        let base_dt = 1.0f32 / 60.0;
        // per-frame host attributes at the frame dt (main.cpp order)
        self.set_std_host_attr(0, base_dt.to_bits(), 31)?;
        if let Some(s) = self.cfg.object_state {
            self.set_std_host_attr(1, s as u32, 25)?;
        }
        if let Some(c) = self.cfg.color_variant {
            self.set_std_host_attr(2, c as u32, 25)?;
        }
        if let Some((frames, hz)) = self.cfg.missile_frames {
            // main.cpp: attributes at the frame-start effect age (frame/60 on the uniform path).
            let age = self.effect_age;
            self.set_std_host_attr(3, (frames / hz).to_bits(), 31)?;
            self.set_std_host_attr(4, 1.0f32.to_bits(), 31)?;
            self.set_std_host_attr(5, (frames.min((age * hz).floor()) / hz).to_bits(), 31)?;
            // `__a_MissileRange` is the missile's total duration in seconds. The initial binding divides the
            // signed 16-bit range by 25. For missile units, `frames` holds the `missiles.txt` Range at 25 Hz,
            // so `frames / hz` gives that duration. Installed programs using this attribute include the three
            // Hurricane debris programs and Druid Tornado (`druid_missile_range_census`).
            // `D2R_MISSILE_RANGE=0` disables the binding. It is enabled when the variable is unset.
            if missile_range_on() {
                self.set_std_host_attr(6, (frames / hz).to_bits(), 31)?;
            }
            self.effect_running = !self.stopped && age * hz < self.missile_residence.map_or(frames, |r| r.max(frames));
        }
        let mtc = self.max_tick_count;
        let substeps = if mtc <= 1 {
            mtc
        } else {
            let x = (dt / self.max_tick_delta.max(1e-12)).clamp(0.0, 1_073_741_824.0);
            let n = -(super::libm::lrint(-0.5 - 2.0 * x) >> 1);
            n.clamp(1, mtc)
        };
        let step = dt * (1.0 / substeps as f32);
        if substeps != 1 || step != base_dt {
            for _ in 0..substeps.max(0) {
                self.set_std_host_attr(0, step.to_bits(), 31)?;
                let age = self.effect_age;
                self.tick_with_scene_side(step, age, source_scene_side, pool_run)?;
                self.effect_age += step;
            }
        } else {
            self.tick_with_scene_side(base_dt, frame as f32 / 60.0, source_scene_side, pool_run)?;
            self.effect_age = (frame + 1) as f32 / 60.0;
        }
        self.frame += ((dt * 60.0).round() as u64).max(1);
        Ok(())
    }
    fn tick_context(&mut self,dt:f32)->Result<(),RuntimeError> {
        let a=self.actual.as_ref().unwrap();
        if a.poisoned {return Err(RuntimeError("context instance poisoned; no retry after failure".into()));}
        let ctx=a.context.clone();let previous=a.committed.clone();
        let result=(||->Result<(),RuntimeError> {
            ctx.frame().require_parent(&a.parent).map_err(|e|RuntimeError(e.0))?;
            if !Arc::ptr_eq(&self.program,a.parent.program()) || !same_config(&self.cfg,a.parent.config()) {return Err(RuntimeError("foreign/mutated context program/config".into()));}
            let clock=ctx.frame().clock();
            if !dt.is_finite() || dt<=0. || dt.to_bits()!=clock.delta_seconds.to_bits() {return Err(RuntimeError("context tick dt differs from actual app clock".into()));}
            if let Some(old)=&previous {
                if clock.sequence<=old.frame().clock().sequence || clock.previous_seconds!=old.frame().clock().current_seconds
                    || ctx.frame().owner().map(|o|o.previous)!=old.frame().owner().map(|o|o.current) {
                    return Err(RuntimeError("context stale/foreign previous pose/clock epoch".into()));
                }
            }
            if self.max_tick_delta < -1. || self.max_tick_count < -1 {return Err(RuntimeError("context nonuniform substeps".into()));}
            let steps=if self.max_tick_count<=1 {self.max_tick_count} else {
                let x=(dt/self.max_tick_delta.max(1e-12)).clamp(0.,1_073_741_824.);
                (-(super::libm::lrint(-0.5-2.*x)>>1)).clamp(1,self.max_tick_count)
            };
            if steps!=1 {return Err(RuntimeError("NeedInput: context requires actual per-substep contexts for this delta".into()));}
            if let Some(source)=&self.source {source.claim(&ctx).map_err(|e|RuntimeError(e.0))?;}
            if super::funcs::requires_point_context(&self.program) {ctx.validate_point_inputs().map_err(|e|RuntimeError(e.0))?;}
            Ok(())
        })();
        let result=result.and_then(|_| {
            self.set_std_host_attr(0,dt.to_bits(),31)?;
            if let Some(s)=self.cfg.object_state {self.set_std_host_attr(1,s as u32,25)?;}
            if let Some(c)=self.cfg.color_variant {self.set_std_host_attr(2,c as u32,25)?;}
            self.tick(dt,ctx.inputs().times.effect_age)?;
            self.effect_age=ctx.inputs().times.effect_age+dt;self.frame+=1;Ok(())
        });
        let committed=if self.scope_plan.is_some() || self.lifecycle.is_some(){self.context().unwrap().clone()}else{ctx};
        let a=self.actual.as_mut().unwrap();
        if result.is_ok() {a.committed=Some(committed);} else {a.poisoned=true;}
        result
    }
    fn host(&self, age: f32, source_scene_side: Option<[f32; 3]>) -> TickHost {
        if let Some(a)=&self.actual {
            let s=a.context.frame().scene();let(camera_position,camera_basis)=s.view.camera();
            return TickHost {
                effect_age: age,
                effect_is_running: true,
                scene_l2w: s.scene_l2w,
                camera_position,
                camera_basis,
                source_scene_side: None,
                teleported: false,
                owner_teleporting: false,
                native_axes: false,
                no_scene_hit: false,
                scene_collider: None,
            };
        }
        let mut l2w = [[1.0f32, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        if let Some([x, y, z, w]) = self.cfg.owner_q {
            l2w[0][0] = 1.0 - 2.0 * (y * y + z * z);
            l2w[0][1] = 2.0 * (x * y - w * z);
            l2w[0][2] = 2.0 * (x * z + w * y);
            l2w[1][0] = 2.0 * (x * y + w * z);
            l2w[1][1] = 1.0 - 2.0 * (x * x + z * z);
            l2w[1][2] = 2.0 * (y * z - w * x);
            l2w[2][0] = 2.0 * (x * z - w * y);
            l2w[2][1] = 2.0 * (y * z + w * x);
            l2w[2][2] = 1.0 - 2.0 * (x * x + y * y);
        }
        if let Some(p) = self.pose {
            let [x, y, z, w] = p.q;
            l2w[0][0] = 1.0 - 2.0 * (y * y + z * z);
            l2w[0][1] = 2.0 * (x * y - w * z);
            l2w[0][2] = 2.0 * (x * z + w * y);
            l2w[1][0] = 2.0 * (x * y + w * z);
            l2w[1][1] = 1.0 - 2.0 * (x * x + z * z);
            l2w[1][2] = 2.0 * (y * z - w * x);
            l2w[2][0] = 2.0 * (x * z - w * y);
            l2w[2][1] = 2.0 * (y * z + w * x);
            l2w[2][2] = 1.0 - 2.0 * (x * x + y * y);
            l2w[0][3] = p.t[0];
            l2w[1][3] = p.t[1];
            l2w[2][3] = p.t[2];
        }
        let (camera_position, camera_basis) = self.view.unwrap_or_else(|| ViewInput::probe(self.cfg.camera_position)).camera();
        TickHost { source_scene_side, effect_age: age, effect_is_running: self.effect_running, scene_l2w: l2w, camera_position, camera_basis, teleported: self.teleported, owner_teleporting: self.owner_teleporting, native_axes: self.cfg.native_axes, no_scene_hit: self.cfg.no_scene_hit, scene_collider: self.cfg.scene_collider }
    }
    /// `EffectRuntime::tick`
    fn tick(&mut self, dt: f32, age: f32) -> Result<(), RuntimeError> {
        self.tick_with_scene_side(dt, age, None, None)
    }

    fn tick_with_scene_side(
        &mut self,
        dt: f32,
        age: f32,
        source_scene_side: Option<[f32; 3]>,
        pool_run: Option<&(dyn Fn(usize, &(dyn Fn() + Sync)) + Sync)>,
    ) -> Result<(), RuntimeError> {
        self.owner.step_dt = dt;
        if self.lifecycle.is_some() {self.begin_lifecycle_work()?;}
        if let Some(a)=&self.actual {
            if let Some(o)=a.context.frame().owner() {
                self.owner.has_owner=true;self.owner.posed=true;self.owner.cur=o.current.pose;self.owner.prev=o.previous.pose;
                self.owner.q=o.current.pose.q;self.owner.velocity=o.velocity;
            } else {self.owner.has_owner=false;self.owner.posed=false;}
            self.scene_time=a.context.inputs().times.scene_time;
        } else if let Some(p) = self.pose {
            // Previous = pose of the last simulation tick (first: current).
            self.owner.posed = true;
            self.owner.cur = p;
            self.owner.prev = self.last_pose.unwrap_or(p);
            self.last_pose = Some(p);
        }
        if let Some(h) = &self.probe_state {
            // probe `ChainMask11::frame(frame)`: the row of the host frame (constant over sub-steps).
            let row = match &h.rows {
                Some(rows) => *rows.get(self.frame as usize).ok_or_else(|| RuntimeError("probe mask11 missing frame".into()))?,
                None => super::probe_host::OwnerHistory::from_poses(&self.owner.prev, &self.owner.cur),
            };
            if !row.valid() {
                return Err(RuntimeError("probe mask11 history row invalid".into()));
            }
            self.probe_frame = Some(super::probe_host::ProbeFrame { mask107_history: h.mask107_history, equal_birth: h.equal_birth, source_orientation: h.source_orientation, no_scene_hit: h.no_scene_hit, native_axis_selector0: h.native_axis_selector0, row });
        }
        let host = self.host(age, source_scene_side);
        let program = self.program.clone();
        if !self.initialized {
            self.initialize(&program, &host)?;
            self.initialized = true;
        }
        if self.actual.is_none() {self.scene_time += dt;}
        for i in 0..program.layers.len() {
            let lp = &program.layers[i];
            if program.is_kick_target(lp.id) {
                self.drain(&program, i, &host)?;
            } else {
                self.queues[i].clear();
            }
            if self.lifecycle.is_none() {self.prepare(lp, i, dt);}
            let pool = &mut self.pools[i];
            let ec = pool.ext_count;
            let n_parts = pool.particles.len();
            if !lp.scene_dt_slots.is_empty() || !lp.scene_time_slots.is_empty() {
                let dt_rv = Rv::scalar(dt);
                let st_rv = Rv::scalar(self.scene_time);
                for p in 0..n_parts {
                    let base = p * ec;
                    for &s in &lp.scene_dt_slots {
                        if (s as usize) < ec {
                            pool.ext[base + s as usize] = dt_rv;
                        }
                    }
                    for &s in &lp.scene_time_slots {
                        if (s as usize) < ec {
                            pool.ext[base + s as usize] = st_rv;
                        }
                    }
                }
            }
            for &(slot, v) in &self.override_slots[i] {
                let s = slot as usize;
                if s < ec {
                    let rv = Rv { l: v, n: 4, b: 0 };
                    for p in 0..n_parts {
                        pool.ext[p * ec + s] = rv;
                    }
                }
            }
            // tickBatch (spawner layers always enabled)
            if self.lifecycle.is_some() {
                self.run_occupied(lp,i,&host)?;
            } else {
            let evolve = if let Some(plan)=&self.scope_plan {plan.selected_evolve(self,lp)?} else {lp.evolve()};
            if evolve.has_code {
                let can_par = pool_run.is_some()
                    && self.scope_plan.is_none()
                    && self.actual.is_none()
                    && evolve.is_pure_parallel_evolve()
                    && self.pools[i].particles.len() >= PVM_EVOLVE_PAR_MIN
                    && self.pools[i].particles.iter().filter(|p| !p.was_dead_at_frame_start).count() >= PVM_EVOLVE_PAR_MIN;
                if let (true, Some(run_pool)) = (can_par, pool_run) {
                    self.evolve_layer_parallel(lp, evolve, i, &host, run_pool)?;
                } else {
                    let mut p=0;
                    while p<self.pools[i].particles.len() {
                        if self.pools[i].particles[p].was_dead_at_frame_start {
                            p+=1;
                            continue;
                        }
                        if let Some(plan)=self.scope_plan.clone() {
                            let phase=plan.select(self,lp,evolve,i,p)?;
                            let (_,_,first,count)=phase.selection();
                            if first!=p || (p..p+count).any(|j|self.pools[i].particles[j].was_dead_at_frame_start) {
                                return Err(RuntimeError("NeedInput: selected source span differs from actual occupied rows".into()));
                            }
                            self.install_phase(phase)?;
                            self.run_source_span(lp,evolve,i,p,count,&host,true)?;
                            p+=count;
                        } else {
                            self.run_scope(lp, evolve, i, p, &host, true)?;
                            p+=1;
                        }
                    }
                }
            }
            }
            // routeEventsForLayer
            let q = std::mem::take(&mut self.queues[i]);
            for ev in &q {
                for r in program.routes.iter().filter(|r| r.global_event == ev.event_id) {
                    let t = r.target as usize;
                    if t >= self.queues.len() {
                        continue;
                    }
                    if t == i {
                        return Err(RuntimeError("self-routed event (reference iterator invalidation) refused".into()));
                    }
                    self.queues[t].push(ev.clone());
                }
            }
            let mut q = q;
            q.clear();
            if self.queues[i].is_empty() {
                self.queues[i] = q;
            }
        }
        if self.lifecycle.is_some() {self.finish_lifecycle_work();}
        Ok(())
    }
    fn initialize(&mut self, program: &EffectProgram, host: &TickHost) -> Result<(), RuntimeError> {
        for i in 0..program.layers.len() {
            let lp = &program.layers[i];
            let spawner_root = lp.renderers.is_empty() && !program.is_kick_target(lp.id);
            if !spawner_root {
                for p in &mut self.pools[i].particles {
                    p.mark_dead();
                }
                continue;
            }
            let seed = match self.cfg.seed {
                SeedPolicy::Reference => 0xC0FF_EE00u32.wrapping_add((i as u32).wrapping_mul(FIB)),
                SeedPolicy::Native { root_word } => root_word.wrapping_add((i as u32).wrapping_mul(FIB)),
            }
            .wrapping_add(SPAWN_ADDEND);
            for p in 0..self.pools[i].particles.len() {
                self.pools[i].particles[p].init_scene_time = self.scene_time;
                self.pools[i].particles[p].rng = Rng(seed.wrapping_add(p as u32));
                self.init_particle(lp, i, p, host, false)?;
            }
        }
        Ok(())
    }
    fn drain(&mut self, program: &EffectProgram, i: usize, host: &TickHost) -> Result<(), RuntimeError> {
        if self.lifecycle.is_some() {return self.drain_lifecycle(program,i,host);}
        if self.queues[i].is_empty() {
            return Ok(());
        }
        let lp = &program.layers[i];
        let mut incoming = std::mem::take(&mut self.incoming);
        incoming.clear();
        std::mem::swap(&mut incoming, &mut self.queues[i]);
        let mut cap = self.pools[i].particles.len() as u32;
        let layer_rsm = 0xC0FF_EE00u32.wrapping_add((i as u32).wrapping_mul(FIB));
        for ev in incoming.drain(..) {
            let event_owner=if self.actual.is_some() {SpawnOwner::Actual(Arc::new(ev))} else {SpawnOwner::Legacy(ev)};
            let ev=&*event_owner;
            let pool = &mut self.pools[i];
            let mut slot = self.spawn_heads[i] % cap;
            let mut probed = 0;
            while probed < cap && !pool.particles[slot as usize].is_dead() {
                slot = (slot + 1) % cap;
                probed += 1;
            }
            if probed >= cap {
                let old = pool.particles.len();
                if old >= MAX_POOL {
                    if ev.source_time.is_some() {return Err(RuntimeError("source child allocation exceeds actual pool budget; event cannot be dropped".into()));}
                    continue;
                }
                let new = MAX_POOL.min((old * 2).max(old + 1));
                pool.grow(lp, new);
                for np in old..new {
                    pool.particles[np].mark_dead();
                }
                cap = new as u32;
                slot = old as u32;
            }
            self.spawn_heads[i] = (slot + 1) % cap;
            let p = &mut pool.particles[slot as usize];
            p.self_id = self.next_self_id;
            self.next_self_id += 1;
            p.parent_self_id = ev.parent_self_id;
            // probe D2R_ICE_SOURCE_IDENTITIES (effect_runtime.cpp spawn): self = (owning list slot = layer
            // index) << 32 | per-layer reservation counter (mod 2^32); parent = the emitter's source self
            // identity, else all ones.
            p.source_identity = if self.probe_state.as_ref().is_some_and(|h| h.source_identities) {
                let low = self.source_reservations[i];
                self.source_reservations[i] = low.wrapping_add(1);
                Some(((i as u64) << 32 | low as u64, ev.source_parent_identity.unwrap_or(u64::MAX)))
            } else {
                None
            };
            p.parent_rng = ev.parent_rng;
            if ev.has_int {
                (p.has_int, p.int_width, p.int_payload, p.int_payload_id) = (true, ev.int_width, ev.int_payload, ev.int_payload_id);
            } else {
                (p.has_int, p.int_width, p.int_payload, p.int_payload_id) = (false, 0, [0; 4], 0);
            }
            if ev.has_bool {
                (p.has_bool, p.bool_width, p.bool_payload, p.bool_payload_id) = (true, ev.bool_width, ev.bool_payload, ev.bool_payload_id);
            } else {
                (p.has_bool, p.bool_width, p.bool_payload, p.bool_payload_id) = (false, 0, [0; 4], 0);
            }
            p.spawn_position_payload_id = if ev.has_position { ev.position_payload_id } else { 0 };
            p.spawn_orientation_payload_id = if ev.has_orientation { ev.orientation_payload_id } else { 0 };
            p.float_slots.clone_from(&ev.float_slots);
            p.int_slots.clone_from(&ev.int_slots);
            p.time_window_end = ev.lerped_time;
            if ev.has_position {
                p.spawn_translate = ev.position;
                p.spawn_quat = if ev.has_orientation { ev.orientation } else { [0.0, 0.0, 0.0, 1.0] };
                p.spawn_scale = [1.0; 3];
            } else if ev.has_orientation {
                p.spawn_translate = [0.0; 3];
                p.spawn_quat = ev.orientation;
                p.spawn_scale = [1.0; 3];
            }
            p.init_scene_time = self.scene_time;
            let rsm = match self.cfg.seed {
                SeedPolicy::Native { .. } => self.program.child_rsm.unwrap(),
                SeedPolicy::Reference => layer_rsm,
            };
            let seed = ev.parent_rng.wrapping_add(rsm).wrapping_add(SPAWN_ADDEND);
            p.rng = Rng(match self.cfg.slot_rule {
                SlotRule::Native => seed,
                SlotRule::ReferenceAddsSlot => seed.wrapping_add(slot),
            });
            if let SpawnOwner::Actual(e)=event_owner {
                self.payloads[i].resize(self.pools[i].particles.len(),None);
                self.payloads[i][slot as usize]=Some(e);
            }
            self.init_particle(lp, i, slot as usize, host, true)?;
            self.spawned_totals[i] += 1;
        }
        self.incoming = incoming;
        Ok(())
    }
    fn prepare(&mut self, lp: &LayerProgram, i: usize, dt: f32) {
        let pool = &mut self.pools[i];
        let ec = pool.ext_count;
        for (pi, p) in pool.particles.iter_mut().enumerate() {
            p.was_dead_at_frame_start = p.is_dead();
            if let Some(s) = lp.inv_life_slot.filter(|s| (*s as usize) < ec) {
                let inv = pool.ext[pi * ec + s as usize].f(0);
                p.life_ratio += dt * inv;
                if !(p.life_ratio < 1.0) {
                    p.life_ratio = 1.0;
                }
            }
            if let Some(s) = lp.life_ratio_slot.filter(|s| (*s as usize) < ec) {
                pool.ext[pi * ec + s as usize] = Rv::scalar(p.life_ratio);
            }
        }
    }
    /// `LayerTickHarness::initParticle`
    fn init_particle(&mut self, lp: &LayerProgram, i: usize, p: usize, host: &TickHost, queue: bool) -> Result<(), RuntimeError> {
        let Pool { particles, ext, ext_count } = &mut self.pools[i];
        let ec = *ext_count;
        let part = &mut particles[p];
        for bank in &mut part.regs {
            bank.fill(Rv::default());
        }
        let ext = &mut ext[p * ec..(p + 1) * ec];
        ext.fill(Rv::default());
        for &(slot, v) in &self.default_slots[i] {
            let s = slot as usize;
            if s < ec {
                ext[s] = Rv { l: v, n: 4, b: 0 };
            }
        }
        if lp.std_host_slots.is_some() {
            for &(slot, g) in &lp.event_external_slots {
                let s = slot as usize;
                if s < ec {
                    ext[s] = Rv::scalar_i(g);
                }
            }
        } else {
            for (name, g) in &lp.event_externals {
                let Some(b) = lp.binding(name) else { continue };
                let s = b.resolved_slot() as usize;
                if s < ec {
                    ext[s] = Rv::scalar_i(*g as i32);
                }
            }
        }
        if let Some(s) = lp.init_scene_time_slot.filter(|s| (*s as usize) < ec) {
            ext[s as usize] = Rv::scalar(part.init_scene_time);
        }
        part.life_ratio = 0.0;
        self.run_scope(lp, &lp.init, i, p, host, queue)
    }
    /// `LayerTickHarness::runScope` + `finishScope`.
    fn run_scope(&mut self, lp: &LayerProgram, prog: &Program, i: usize, p: usize, host: &TickHost, queue: bool) -> Result<(), RuntimeError> {
        if !prog.has_code {
            return Ok(());
        }
        if self.lifecycle.is_some() && std::ptr::eq(prog,&lp.init) {
            self.lifecycle_init(lp,i,p)?;
        } else if let Some(plan)=self.scope_plan.clone() {
            let phase=plan.select(self,lp,prog,i,p)?;
            self.install_phase(phase)?;
        } else if std::ptr::eq(prog,&lp.init) {
            if let (Some(context),Some(event))=(self.context().cloned(),self.source_payload(i,p).cloned()) {
                if let Some(phase)=context.phase() {
                    let next=phase.update().initializer_from_event(self,context.frame().clone(),i,p,&event).map_err(|e|RuntimeError(e.0))?;
                    self.install_phase(next)?;
                }
            }
        }
        self.scratch.reset_per_scope_run();
        let Pool { particles, ext, ext_count } = &mut self.pools[i];
        let ec = *ext_count;
        let part = &mut particles[p];
        let mut regs = std::mem::take(&mut part.regs);
        let mut run = Run {
            lane:p,
            source:self.source.as_ref(),
            context:self.actual.as_ref().map(|a|a.context.as_ref()),
            payload:self.payloads.get(i).and_then(|v|v.get(p)).and_then(Option::as_ref),
            prog,
            layer: lp,
            regs: &mut regs,
            ext: &mut ext[p * ec..(p + 1) * ec],
            p: part,
            s: &mut self.scratch,
            host,
            owner: &self.owner,
            lights: &mut self.lights,
            decals: &mut self.decals,
            models: &mut self.models,
            effect_id: self.cfg.effect_id,
            queue: if queue { Some(&mut self.queues[i]) } else { None },
            probe_state: self.probe_frame.as_ref(),
            in_init: std::ptr::eq(prog, &lp.init),
            update_context: self.update_context,
        };
        let r = vm::run(&prog.instructions, &mut run);
        part.regs = regs;
        if self.scratch.self_kill && self.lifecycle.is_some() {
            self.lifecycle.as_mut().unwrap().killed[i][p]=true;
        }
        r?;
        if self.scratch.self_kill && self.lifecycle.is_none() {
            part.mark_dead();
        }
        Ok(())
    }
    /// Evolve a pure layer (`>= PVM_EVOLVE_PAR_MIN` live particles, no shared light/decal/model
    /// pool mutations) in contiguous 64-particle chunks via `pool_run`, merging per-chunk spawn events in exact
    /// ascending particle-slot order. Bit-identical to serial `run_scope`.
    fn evolve_layer_parallel(
        &mut self,
        lp: &LayerProgram,
        evolve: &Program,
        i: usize,
        host: &TickHost,
        pool_run: &(dyn Fn(usize, &(dyn Fn() + Sync)) + Sync),
    ) -> Result<(), RuntimeError> {
        const CHUNK: usize = 64;
        let Pool { particles, ext, ext_count } = &mut self.pools[i];
        let ec = *ext_count;
        let total = particles.len();
        let owner = &self.owner;
        let effect_id = self.cfg.effect_id;
        let probe_state = self.probe_frame.as_ref();
        let update_context = self.update_context;
        let chunk_count = (total + CHUNK - 1) / CHUNK;
        let mut chunks: Vec<std::sync::Mutex<Option<(usize, &mut [Particle], &mut [Rv])>>> = Vec::with_capacity(chunk_count);
        let mut p_rest: &mut [Particle] = particles.as_mut_slice();
        let mut e_rest: &mut [Rv] = ext.as_mut_slice();
        let mut base = 0usize;
        while !p_rest.is_empty() {
            let take = p_rest.len().min(CHUNK);
            let (p_head, p_tail) = p_rest.split_at_mut(take);
            let (e_head, e_tail) = e_rest.split_at_mut(take * ec);
            chunks.push(std::sync::Mutex::new(Some((base, p_head, e_head))));
            p_rest = p_tail;
            e_rest = e_tail;
            base += take;
        }
        let results: Vec<std::sync::Mutex<Option<Result<Vec<SpawnEvent>, RuntimeError>>>> =
            (0..chunks.len()).map(|_| std::sync::Mutex::new(None)).collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let workers = chunks.len().min(8);
        pool_run(workers, &|| {
            let mut scratch = Scratch::default();
            let mut dummy_lights = LightPool::default();
            let mut dummy_decals = LightPool::default();
            let mut dummy_models = super::model::ModelPool::default();
            loop {
                let ci = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(slot) = chunks.get(ci) else { break };
                let Some((base, p_slice, e_slice)) = slot.lock().unwrap_or_else(|p| p.into_inner()).take() else { continue };
                let mut local_events: Vec<SpawnEvent> = Vec::new();
                let mut err: Option<RuntimeError> = None;
                for local_idx in 0..p_slice.len() {
                    let part = &mut p_slice[local_idx];
                    if part.was_dead_at_frame_start {
                        continue;
                    }
                    scratch.reset_per_scope_run();
                    let mut regs = std::mem::take(&mut part.regs);
                    let ext_row = &mut e_slice[local_idx * ec..(local_idx + 1) * ec];
                    let mut run = Run {
                        lane: base + local_idx,
                        source: None,
                        context: None,
                        payload: None,
                        prog: evolve,
                        layer: lp,
                        regs: &mut regs,
                        ext: ext_row,
                        p: part,
                        s: &mut scratch,
                        host,
                        owner,
                        lights: &mut dummy_lights,
                        decals: &mut dummy_decals,
                        models: &mut dummy_models,
                        effect_id,
                        queue: Some(&mut local_events),
                        probe_state,
                        in_init: false,
                        update_context,
                    };
                    let r = vm::run(&evolve.instructions, &mut run);
                    part.regs = regs;
                    if let Err(e) = r {
                        err = Some(e.into());
                        break;
                    }
                    if scratch.self_kill {
                        part.mark_dead();
                    }
                }
                let out = match err {
                    Some(e) => Err(e),
                    None => Ok(local_events),
                };
                *results[ci].lock().unwrap_or_else(|p| p.into_inner()) = Some(out);
            }
        });
        for slot in results {
            if let Some(res) = slot.into_inner().unwrap_or_else(|p| p.into_inner()) {
                let evs = res?;
                self.queues[i].extend(evs);
            }
        }
        Ok(())
    }
    pub fn alive(&self, layer: usize) -> usize {
        if self.lifecycle.is_some() {self.pools[layer].particles.iter().filter(|p|(p.life_ratio.to_bits() as i32)<0x3f800000).count()} else {self.pools[layer].particles.iter().filter(|p| !p.is_dead()).count()}
    }
    pub fn layer_count(&self) -> usize {
        self.program.layers.len()
    }
    /// Live light handles of this instance (for a light consumer, M3.4).
    pub fn lights(&self) -> &LightPool {
        &self.lights
    }
    /// The effect was spawned on an entity model (SpawnObjectEffect): the first
    /// `vvCreateAnimatedModelInstance_SI` of the effect takes it.
    pub fn set_object_context(&mut self, available: bool) {
        self.models.set_context(available);
    }
    /// The object-effect model table (live ids, refused creates).
    pub fn models(&self) -> &super::model::ModelPool {
        &self.models
    }
    /// The decal handle pool (`vvAllocateDecal_SI` and friends).
    pub fn decals(&self) -> &LightPool {
        &self.decals
    }
}

#[cfg(test)]
mod decal_handle_tests {
    #[test]
    fn installed_decal_scalar_uid_and_slot_on_reuse() {
        use super::{Arc, EffectProgram, InstanceConfig, EffectInstance};
        let files = d2r_assets::gamefiles::require();
        for (path, layer) in [
            ("missiles/blood_large_01/vfx_bloodlarge_1", 4),
            ("missiles/blood_large_02/vfx_bloodlarge_2", 4),
            ("character/enemy/fallen1/death/vfx_fallen_bloodarc", 2),
            ("character/enemy/fallen1/death/vfx_fallen_bloodspray", 5),
            ("character/enemy/arach1/vfx_arach1_death_slime_pool", 3),
        ] {
            let bytes = files.read(&format!("data/hd/vfx/particles/{path}.particles")).unwrap();
            let program = Arc::new(EffectProgram::bind(&bytes).unwrap());
            let plans = super::super::capture::plan(&program).unwrap();
            let inputs = &plans[layer].inputs;
            let scalar = |name: &str| inputs.iter().find(|p| p.native_type == 25 && p.name == name).unwrap().slot.unwrap() as usize;
            let (uid, slot) = (scalar("Light.UID"), scalar("Light.Handle"));
            // Initialize the actual VM pool with a recycled slot before the authored graph allocates.
            // The spray uses the reference hit exclusively to exercise handle wiring in this test.
            let mut vm = EffectInstance::new(program, InstanceConfig { native_axes: true, ..Default::default() }).unwrap();
            let old = vm.decals.alloc(19);
            vm.decals.update(old.0, old.1, 19, 0, true);
            let mut observed = None;
            for _ in 0..160 {
                vm.tick_frame(1. / 60.).unwrap();
                let pool = &vm.pools[layer];
                let live: Vec<_> = vm.decals.live().filter(|r| r.2).collect();
                observed = pool.particles.iter().enumerate().filter(|(_, p)| !p.is_dead()).find_map(|(n, _)| {
                    let base = n * pool.ext_count;
                    let pair = (pool.ext[base + uid].l[0] as i32, pool.ext[base + slot].l[0] as i32, true);
                    (pair.0 != pair.1 && live.contains(&pair)).then_some(pair)
                });
                if observed.is_some() { break; }
            }
            println!("{path} Light.UID@{uid}, Light.Handle@{slot} = {observed:?}");
            assert!(observed.is_some(), "{path} scalar renderer streams must match the unequal live (UID, slot)");
        }
    }
}

/// Intra-layer parallel evolve threshold (minimum live particles in a pure evolve layer).
const PVM_EVOLVE_PAR_MIN: usize = 64;

/// `D2R_PVM_EVOLVE_PAR=0` disables intra-layer parallel evolve for pure layers
/// (`rain.particles` / `snow.particles`, `>= 64` live particles).
pub fn pvm_evolve_par_for(v: Option<&str>) -> bool {
    v.map_or(true, |s| s.trim() != "0")
}
pub fn pvm_evolve_par_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("PVM_TRACE").is_none()
            && pvm_evolve_par_for(std::env::var("D2R_PVM_EVOLVE_PAR").ok().as_deref())
    })
}

#[cfg(test)]
mod update_context {
    use super::*;
    #[test]
    fn render_view_reads_camera_side_without_weakening_explicit_ticks() {
        let program = Arc::new(EffectProgram {
            layers: vec![], routes: vec![], child_rsm: None,
            max_tick_delta: Ok(None), max_tick_count: Ok(None),
            unresolved_functions: vec![], reference_stubs: vec![super::super::scene_view::SIDE_SYMBOL.into()],
            probe_host_functions: vec![],
            model: super::super::asset::Model { version: (2, 9, 5), revision: 0, objects: vec![] },
        });
        let mut strict = EffectInstance::new_with_source_scene_view(program.clone(), InstanceConfig::default()).unwrap();
        assert!(strict.tick_frame(1.0 / 60.0).is_err());
        let cfg = InstanceConfig { allow_reference_stubs: true, ..Default::default() };
        let mut inst = EffectInstance::new_with_render_view(program, cfg).unwrap();
        assert!(!inst.cfg.allow_reference_stubs);
        assert_eq!(inst.render_side().unwrap(), Some([1.0, 0.0, 0.0]));
        inst.tick_frame(1.0 / 60.0).unwrap();
        let mut camera = ViewInput::probe([3.0, 2.0, 1.0]);
        camera.view[..6].copy_from_slice(&[0.0, -1.0, 0.0, 0.0, 1.0, 0.0]);
        inst.set_view(camera);
        assert_eq!(inst.render_side().unwrap(), Some([0.0, 1.0, 0.0]));
        inst.tick_frame(1.0 / 60.0).unwrap();
        inst.set_view(ViewInput { view: [0.0; 16] });
        assert!(inst.tick_frame(1.0 / 60.0).is_err());
    }

    /// Default `Off` = the former path for every program; `Update` only outside init.
    #[test]
    fn update_context_predicates() {
        assert_eq!(UpdateContext::default(), UpdateContext::Off);
        for in_init in [false, true] {
            assert!(!UpdateContext::Off.skips_payload(in_init));
            assert_eq!(UpdateContext::Update.skips_payload(in_init), !in_init);
        }
    }

    #[test]
    fn pvm_evolve_par_gate_and_matches_serial_exact() {
        assert!(pvm_evolve_par_for(None));
        assert!(pvm_evolve_par_for(Some("1")));
        assert!(!pvm_evolve_par_for(Some("0")));
        assert!(!pvm_evolve_par_for(Some(" 0 ")));

        let mut pure = Program::default();
        pure.has_code = true;
        assert!(pure.is_pure_parallel_evolve());
        let mut impure = pure.clone();
        impure.functions.push(super::super::bind::FunctionBinding {
            symbol: "light_alloc".into(),
            kind: super::super::funcs::FnKind::LightAlloc,
        });
        assert!(!impure.is_pure_parallel_evolve());

        // Synthetic 160-particle pure evolve layer (writes ext slot 0 = life_ratio + 1.0 via constant/add
        // or empty no-op evolve): exercise parallel chunk splitting & slot-order merge against serial.
        let mut lp = LayerProgram::default();
        lp.id = 0;
        lp.external_count = 2;
        lp.inv_life_slot = Some(0);
        lp.life_ratio_slot = Some(1);
        lp.physics.has_code = true;
        // Single return/nop-free program: 0 instructions still exercises `evolve_layer_parallel`
        // chunk partitioning, Scratch reset, and exact particle/ext parity over 160 particles.
        let prog = Arc::new(EffectProgram {
            layers: vec![lp],
            routes: vec![],
            child_rsm: None,
            max_tick_delta: Ok(None),
            max_tick_count: Ok(None),
            unresolved_functions: vec![],
            reference_stubs: vec![],
            probe_host_functions: vec![],
            model: super::super::asset::Model { version: (2, 9, 5), revision: 0, objects: vec![] },
        });
        let make_inst = || {
            let mut inst = EffectInstance::new(prog.clone(), InstanceConfig::default()).unwrap();
            inst.initialized = true;
            inst.pools[0].grow(&prog.layers[0], 160);
            for p in 0..160 {
                inst.pools[0].particles[p].life_ratio = (p as f32) * 0.002;
                inst.pools[0].particles[p].rng = Rng(0x1234_5678u32.wrapping_add(p as u32));
                inst.pools[0].ext[p * 2] = Rv::scalar(0.5);
                inst.pools[0].ext[p * 2 + 1] = Rv::scalar(inst.pools[0].particles[p].life_ratio);
            }
            inst
        };
        let mut a = make_inst();
        let mut b = make_inst();
        assert!(b.has_large_parallel_layer());
        let scoped_pool = |workers: usize, f: &(dyn Fn() + Sync)| {
            std::thread::scope(|sc| {
                for _ in 1..workers {
                    sc.spawn(f);
                }
                f();
            });
        };
        for _ in 0..5 {
            a.tick_frame(1.0 / 60.0).unwrap();
            b.tick_frame_with_pool(1.0 / 60.0, &scoped_pool).unwrap();
        }
        assert_eq!(a.pools[0].ext, b.pools[0].ext);
        for p in 0..160 {
            assert_eq!(a.pools[0].particles[p].life_ratio.to_bits(), b.pools[0].particles[p].life_ratio.to_bits());
            assert_eq!(a.pools[0].particles[p].rng.0, b.pools[0].particles[p].rng.0);
        }
    }

    #[test]
    fn predecoded_tables_and_host_slots_match_raw_fallback() {
        use super::super::bind::{ExternalBinding, STD_HOST_ATTR_NAMES};
        use super::super::vm::{bank, Ins};

        let make_const_bytes = |entries: &[[u32; 4]]| -> Vec<u8> {
            let mut out = vec![0u8; entries.len() * 32];
            for (idx, words) in entries.iter().enumerate() {
                for (w, val) in words.iter().enumerate() {
                    let off = idx * 32 + w * 4;
                    out[off..off + 4].copy_from_slice(&val.to_le_bytes());
                }
            }
            out
        };

        let c0 = [1.5f32.to_bits(), 2.5f32.to_bits(), 3.5f32.to_bits(), 4.5f32.to_bits()];
        let c1 = [7.0f32.to_bits(), 0, 0, 0];
        let constants = make_const_bytes(&[c0, c1]);

        let reg = |bank_id: u8, scope: u8, local: u16| -> u32 {
            ((bank_id as u32) << 24) | ((scope as u32) << 16) | (local as u32)
        };
        let ext_bindings = vec![
            ExternalBinding { slot: 0, canonical: 0, name: "effect.dt".into(), native_type: 31 },
            ExternalBinding { slot: 1, canonical: 1, name: "__a_ColorVariantIndex".into(), native_type: 25 },
            ExternalBinding { slot: 2, canonical: 2, name: "__a_MissileCurrentFrame".into(), native_type: 31 },
            ExternalBinding { slot: 3, canonical: 3, name: "OutVec".into(), native_type: 34 },
            ExternalBinding { slot: 4, canonical: 4, name: "OutScalar".into(), native_type: 31 },
            ExternalBinding { slot: 5, canonical: 5, name: "EvtSlot".into(), native_type: 25 },
        ];
        // Copy constant entry 0 (scope 0, local 0) -> temp reg (scope 1) -> ext slot 3,
        // and load ext slot 0 (effect.dt) -> temp reg (scope 1) -> ext slot 4.
        let r_vec = reg(bank::FLOAT4, 1, 0);
        let r_dt = reg(bank::FLOAT, 1, 1);
        let ins = vec![
            Ins { op: 0x4A, argc: 2, sampler_index: None, o: [r_vec, reg(bank::FLOAT4, 0, 0), 0, 0, 0], extra: vec![] },
            Ins { op: 0x44, argc: 2, sampler_index: None, o: [r_vec, 3, 0, 0, 0], extra: vec![] },
            Ins { op: 0x43, argc: 2, sampler_index: None, o: [r_dt, 0, 0, 0, 0], extra: vec![] },
            Ins { op: 0x44, argc: 2, sampler_index: None, o: [r_dt, 4, 0, 0, 0], extra: vec![] },
        ];

        let build_effect = |predecoded: bool| -> Arc<EffectProgram> {
            let mut evolve = Program {
                has_code: true,
                instructions: ins.clone(),
                constants: constants.clone(),
                externals: ext_bindings.clone(),
                ..Default::default()
            };
            if predecoded {
                evolve.const_words = vec![c0, c1];
                evolve.ext_resolved = ext_bindings.iter().map(ExternalBinding::resolved_slot).collect();
            }
            let mut lp = LayerProgram {
                id: 0,
                external_count: 6,
                registers_per_bank: [0, 2, 0, 0],
                physics: evolve,
                attribute_defaults: vec![("OutVec".into(), [9.0f32.to_bits(), 0, 0, 0])],
                event_externals: vec![("EvtSlot".into(), 42)],
                ..Default::default()
            };
            if predecoded {
                lp.event_external_slots = vec![(5, 42)];
                lp.std_host_slots = Some(std::array::from_fn(|k| {
                    lp.binding(STD_HOST_ATTR_NAMES[k]).map(|b| (b.resolved_slot(), b.native_type))
                }));
            }
            Arc::new(EffectProgram {
                layers: vec![lp],
                routes: vec![],
                child_rsm: None,
                max_tick_delta: Ok(None),
                max_tick_count: Ok(None),
                unresolved_functions: vec![],
                reference_stubs: vec![],
                probe_host_functions: vec![],
                model: super::super::asset::Model { version: (2, 9, 5), revision: 0, objects: vec![] },
            })
        };

        let cfg = InstanceConfig {
            color_variant: Some(3),
            missile_frames: Some((10.0, 25.0)),
            ..Default::default()
        };
        let mut fast = EffectInstance::new(build_effect(true), cfg.clone()).unwrap();
        let mut fallback = EffectInstance::new(build_effect(false), cfg).unwrap();

        for _ in 0..4 {
            fast.tick_frame(1.0 / 60.0).unwrap();
            fallback.tick_frame(1.0 / 60.0).unwrap();
            assert_eq!(fast.pools[0].ext, fallback.pools[0].ext);
            assert_eq!(fast.host_float("effect.dt"), fallback.host_float("effect.dt"));
            assert_eq!(fast.host_float("__a_MissileCurrentFrame"), fallback.host_float("__a_MissileCurrentFrame"));
        }
        assert_eq!(fast.pools[0].ext[3].l, c0);
        assert_eq!(fast.pools[0].ext[4].l[0], (1.0f32 / 60.0).to_bits());
        assert_eq!(fast.pools[0].ext[5].l[0], 42);

        // Type mismatch must error cleanly on the fast path too.
        let mut bad_lp = LayerProgram {
            id: 0,
            external_count: 1,
            physics: Program {
                externals: vec![ExternalBinding { slot: 0, canonical: 0, name: "effect.dt".into(), native_type: 25 }],
                ..Default::default()
            },
            ..Default::default()
        };
        bad_lp.std_host_slots = Some(std::array::from_fn(|k| {
            bad_lp.binding(STD_HOST_ATTR_NAMES[k]).map(|b| (b.resolved_slot(), b.native_type))
        }));
        let bad_prog = Arc::new(EffectProgram {
            layers: vec![bad_lp],
            routes: vec![],
            child_rsm: None,
            max_tick_delta: Ok(None),
            max_tick_count: Ok(None),
            unresolved_functions: vec![],
            reference_stubs: vec![],
            probe_host_functions: vec![],
            model: super::super::asset::Model { version: (2, 9, 5), revision: 0, objects: vec![] },
        });
        let mut bad_inst = EffectInstance::new(bad_prog, InstanceConfig::default()).unwrap();
        assert!(bad_inst.tick_frame(1.0 / 60.0).is_err());
    }

    #[test]
    fn scratch_lazy_pending_and_dirty_reset() {
        let mut s = Scratch::default();
        assert!(s.pending.is_empty());
        // Clean reset keeps pending empty.
        s.reset_per_scope_run();
        assert!(s.pending.is_empty());

        // Populating scratch tables sets dirty flags and reset clears them.
        assert!(s.alloc_event_cache(7).is_some());
        s.set_pending_kick(11, Some(super::super::vm::EventCache { key: 7, count: 2, valid: true, legacy_time: None }));
        {
            let p = s.pending_for(11).unwrap();
            p.has_int = true;
            p.int_payload = [1, 2, 3, 4];
            p.position_count = 3;
        }
        assert_eq!(s.pending.len(), 1);
        assert!(s.pending[0].valid);
        assert!(s.built_ints.build(true, true, 0, 1, 99, [5, 0, 0, 0], [5, 0, 0, 0]));
        s.built_ints_dirty = true;
        s.built_floats[0].valid = true;
        s.built_floats_dirty = true;

        s.reset_per_scope_run();
        assert!(!s.pending[0].valid);
        assert!(s.take_pending_kick(11).is_none());
        assert!(s.event_caches.iter().all(|e| !e.valid));
        assert!(s.built_ints.find(99).is_none());
        assert!(s.built_floats.iter().all(|b| !b.valid));

        // Reuse of an existing pending slot resets stale fields without growing capacity.
        let p = s.pending_for(19).unwrap();
        assert_eq!(p.event_id, 19);
        assert!(!p.has_int);
        assert_eq!(p.position_count, 0);
        assert_eq!(s.pending.len(), 1);
    }
}
