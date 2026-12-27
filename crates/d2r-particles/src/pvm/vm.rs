//! CBEM scalar interpreter: exact port of the reference `cbem::step<ScalarBackend>` with the
//! live_particles flag set (D2R_SOURCE_BOOL_INT_MASK on: scalar paths only, bool-bank write masking).
use super::bind::{LayerProgram, Program};
use super::funcs;
use super::runtime::Particle;
use crate::bytecode::symbols::{CBEM::EOpcode as cbem, IR::EOpcode as ir};

pub const REG_VOID: u32 = 0xFFFF_FFFF;
pub mod bank {
    pub const HANDLE: u8 = 0x00;
    pub const BOOL: u8 = 0x02;
    pub const BOOL3: u8 = 0x04;
    pub const INT: u8 = 0x08;
    pub const INT2: u8 = 0x09;
    pub const PTR: u8 = 0x1A;
    pub const INT2_ALT: u8 = 0x1B;
    pub const INT3: u8 = 0x1C;
    pub const INT4: u8 = 0x1D;
    pub const FLOAT: u8 = 0x20;
    pub const FLOAT2: u8 = 0x21;
    pub const FLOAT3: u8 = 0x22;
    pub const FLOAT4: u8 = 0x23;
    pub const INT_ALT: u8 = 0x25;
    pub const INT2_ALT2: u8 = 0x26;
}
pub const fn components(b: u8) -> u8 {
    match b {
        bank::FLOAT2 | bank::INT2 | bank::INT2_ALT | bank::INT2_ALT2 => 2,
        bank::FLOAT3 | bank::INT3 | bank::BOOL3 => 3,
        bank::FLOAT4 | bank::INT4 | bank::INT_ALT => 4,
        _ => 1,
    }
}
pub const fn float_bank(n: u8) -> u8 {
    match n {
        2 => bank::FLOAT2,
        3 => bank::FLOAT3,
        4 => bank::FLOAT4,
        _ => bank::FLOAT,
    }
}
pub const fn int_bank(n: u8) -> u8 {
    match n {
        2 => bank::INT2,
        3 => bank::INT3,
        4 => bank::INT4,
        _ => bank::INT,
    }
}
pub const fn integral(b: u8) -> bool {
    matches!(b, bank::BOOL | bank::INT | bank::INT2 | bank::INT2_ALT | bank::INT2_ALT2 | bank::INT3 | bank::INT4 | bank::PTR)
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Float,
    Int,
    Bool,
    Other,
}
const fn family(b: u8) -> Family {
    if b == bank::BOOL || b == bank::BOOL3 {
        Family::Bool
    } else if integral(b) {
        Family::Int
    } else if matches!(b, bank::FLOAT | bank::FLOAT2 | bank::FLOAT3 | bank::FLOAT4 | bank::INT_ALT) {
        Family::Float
    } else {
        Family::Other
    }
}
/// `RegisterValue`: four 32-bit lanes (bit patterns), component count, type bank.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Rv {
    pub l: [u32; 4],
    pub n: u8,
    pub b: u8,
}
impl Rv {
    #[inline]
    pub fn f(&self, i: usize) -> f32 {
        f32::from_bits(self.l[i])
    }
    #[inline]
    pub fn setf(&mut self, i: usize, v: f32) {
        self.l[i] = v.to_bits();
    }
    #[inline]
    pub fn i(&self, i: usize) -> i32 {
        self.l[i] as i32
    }
    #[inline]
    pub fn seti(&mut self, i: usize, v: i32) {
        self.l[i] = v as u32;
    }
    pub fn scalar(v: f32) -> Rv {
        Rv { l: [v.to_bits(), 0, 0, 0], n: 1, b: bank::FLOAT }
    }
    pub fn scalar_i(v: i32) -> Rv {
        Rv { l: [v as u32, 0, 0, 0], n: 1, b: bank::INT }
    }
    pub fn typed(b: u8, n: u8) -> Rv {
        Rv { l: [0; 4], n, b }
    }
    #[inline]
    fn truthy(&self, lane: usize) -> bool {
        self.i(lane) != 0 || self.f(lane) != 0.0
    }
}
#[derive(Clone, Copy, Debug)]
pub struct RegId {
    pub bank: u8,
    pub scope: u8,
    pub local: u16,
}
#[inline]
pub const fn decode_reg(v: u32) -> RegId {
    let s = ((v >> 16) & 0xFF) as u8;
    RegId { bank: (v >> 24) as u8, scope: (if s >= 0x20 { s >> 5 } else { s }) & 3, local: v as u16 }
}
/// Decoded instruction (`CBEMInstruction`): normalized opcode, fixed operands, extra operands.
#[derive(Clone, Debug)]
pub struct Ins {
    pub op: u8,
    pub argc: u8,
    /// Index into the immutable layer sampler table for this bound call.
    pub sampler_index: Option<std::num::NonZeroU16>,
    pub o: [u32; 5],
    pub extra: Vec<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmError(pub String);
pub type VmResult<T> = Result<T, VmError>;
#[inline]
pub(crate) fn fatal<T>(m: impl Into<String>) -> VmResult<T> {
    Err(VmError(m.into()))
}

/// Pending payload element of the per-run context (`PendingPayloadElement`).
#[derive(Clone)]
pub struct Pending {
    pub(crate) orientation_field:Option<std::sync::Arc<super::funcs::payload::OrientationField>>,
    pub event_id: u32,
    pub position_payload_id: u32,
    pub orientation_payload_id: u32,
    pub position_count: u32,
    pub positions: [[f32; 3]; 64],
    pub(super) legacy_position: Option<LegacyPosition>,
    pub has_orientation: bool,
    pub orientation: [f32; 4],
    pub has_int: bool,
    pub int_width: u8,
    pub int_payload: [i32; 4],
    pub int_payload_id: u32,
    pub has_spawn_index: bool,
    pub spawn_index_id: u32,
    pub spawn_index_base: i32,
    pub has_bool: bool,
    pub bool_width: u8,
    pub bool_payload: [i32; 4],
    pub bool_payload_id: u32,
    pub float_slots: Vec<FloatSlot>,
    pub int_slots: Vec<super::typed_integer_events::IntSlot>,
    pub valid: bool,
}
impl Pending {
    fn reset_for(&mut self, event_id: u32) {
        self.orientation_field = None;
        self.event_id = event_id;
        self.position_payload_id = 0;
        self.orientation_payload_id = 0;
        self.position_count = 0;
        self.legacy_position = None;
        self.has_orientation = false;
        self.orientation = [0.0, 0.0, 0.0, 1.0];
        self.has_int = false;
        self.int_width = 0;
        self.int_payload = [0; 4];
        self.int_payload_id = 0;
        self.has_spawn_index = false;
        self.spawn_index_id = 0;
        self.spawn_index_base = 0;
        self.has_bool = false;
        self.bool_width = 0;
        self.bool_payload = [0; 4];
        self.bool_payload_id = 0;
        self.float_slots.clear();
        self.int_slots.clear();
        self.valid = true;
    }
}
impl Default for Pending {
    fn default() -> Self {
        Pending {
            orientation_field:None,
            event_id: 0,
            position_payload_id: 0,
            orientation_payload_id: 0,
            position_count: 0,
            positions: [[0.0; 3]; 64],
            legacy_position: None,
            has_orientation: false,
            orientation: [0.0, 0.0, 0.0, 1.0],
            has_int: false,
            int_width: 0,
            int_payload: [0; 4],
            int_payload_id: 0,
            has_spawn_index: false,
            spawn_index_id: 0,
            spawn_index_base: 0,
            has_bool: false,
            bool_width: 0,
            bool_payload: [0; 4],
            bool_payload_id: 0,
            float_slots: Vec::new(),
            int_slots: Vec::new(),
            valid: false,
        }
    }
}
/// `PayloadFloatSlot` (only valid slots are stored, in slot order).
#[derive(Clone, Copy, Default, Debug)]
pub struct FloatSlot {
    pub name_id: u32,
    pub width: u8,
    pub value: [f32; 4],
    pub linear: bool,
    pub a: [f32; 4],
    pub b: [f32; 4],
}
#[derive(Clone, Copy, Default)]
pub struct BuiltFloat {
    pub valid: bool,
    pub element_id: u32,
    pub width: u8,
    pub value: [f32; 4],
    pub linear: bool,
    pub a: [f32; 4],
    pub b: [f32; 4],
}
/// Legacy scalar VM schedule stored with the Generate result that owns it.
/// The strict source path retains its separate phase-owned task time.
#[derive(Clone, Copy)]
pub(super) enum LegacyEventTime {
    Fixed { fraction: f32, time: f32 },
    Rate { carry: f32, step: f32, start: f32, end: f32 },
}
impl LegacyEventTime {
    pub(super) fn sample(self, index: u32) -> (f32, f32) {
        match self {
            Self::Fixed { fraction, time } => (fraction, time),
            Self::Rate { carry, step, start, end } => {
                let raw = step * ((index + 1) as f32 - carry);
                let fraction = if raw > 1.0 { 1.0 } else if raw < 0.0 { 0.0 } else { raw };
                (fraction, start + (end - start) * fraction)
            }
        }
    }
}
#[derive(Clone, Copy)]
pub(super) enum LegacyPosition {
    Fixed([f32; 3]),
    Interpolation {
        start: [f32; 3],
        end: [f32; 3],
        derivatives: Option<([f32; 3], [f32; 3])>,
    },
}
impl LegacyPosition {
    pub(super) fn sample(self, t: f32) -> [f32; 3] {
        match self {
            Self::Fixed(point) => point,
            Self::Interpolation { start, end, derivatives } => std::array::from_fn(|i| {
                let linear = start[i] + (end[i] - start[i]) * t;
                let Some((a, b)) = derivatives else { return linear };
                let t2 = t * t;
                let t3 = t2 * t;
                let h10 = t3 - 2.0 * t2 + t;
                let h11 = t3 - t2;
                linear + h10 * a[i] + h11 * b[i]
            }),
        }
    }
}

#[derive(Clone, Copy)]
pub struct EventCache {
    pub key: u32,
    pub count: u32,
    pub valid: bool,
    pub(super) legacy_time: Option<LegacyEventTime>,
}
/// Spawn event (`SpawnEvent`) - fields read by the drain step.
#[derive(Clone, Debug)]
pub struct SpawnEvent {
    pub source_time: Option<std::sync::Arc<super::context::time::SourceEventTime>>,
    pub event_id: u32,
    pub parent_self_id: u64,
    /// probe D2R_ICE_SOURCE_IDENTITIES: the emitter's source self identity (`hasSourceParentIdentity`).
    pub source_parent_identity: Option<u64>,
    pub parent_rng: u32,
    pub has_position: bool,
    pub position: [f32; 3],
    pub position_payload_id: u32,
    pub has_orientation: bool,
    pub orientation: [f32; 4],
    pub orientation_payload_id: u32,
    pub has_int: bool,
    pub int_width: u8,
    pub int_payload: [i32; 4],
    pub int_payload_id: u32,
    pub has_bool: bool,
    pub bool_width: u8,
    pub bool_payload: [i32; 4],
    pub bool_payload_id: u32,
    pub float_slots: Vec<FloatSlot>,
    pub int_slots: Vec<super::typed_integer_events::IntSlot>,
    pub lerped_time: f32,
}
/// Persistent per-thread context of the reference (`static thread_local BytecodeExecContext`):
/// fields `resetPerScopeRun` does not clear survive across scope runs, so they live per instance.
pub struct Scratch {
    pub(crate) payload_keys:Vec<(usize,u32)>,
    pub(crate) orientations:Vec<std::sync::Arc<super::funcs::payload::OrientationBuild>>,
    pub(crate) source_generated: Vec<std::sync::Arc<super::funcs::generate::Generated>>,
    pub(crate) pending_generations: Vec<(u32,std::sync::Arc<super::funcs::generate::Generated>)>,
    pub pending_event_times: Vec<(u32,std::sync::Arc<super::context::time::SourceEventTime>)>,
    pub source_trigger: Option<std::sync::Arc<super::context::time::SourceEventTime>>,
    pub handle_regs: Vec<(u32, u16)>,
    pending_kick: [Option<(u32, EventCache)>; 8],
    pub pending: Vec<Pending>,
    pub next_payload_element_id: u32,
    pub last_generate_count: u32,
    pub last_generate_valid: bool,
    pub last_generate_ts: [f32; 64],
    pub last_generate_lerped: [f32; 64],
    pub built_floats: [BuiltFloat; 8],
    pub built_index: (bool, u32, i32),
    pub built_ints: super::typed_integer_events::Built,
    pub event_caches: Vec<EventCache>,
    pub self_kill: bool,
    pub function_depth: u32,
    pub scratch_counter: u32,
    event_caches_dirty: bool,
    pending_dirty: bool,
    pending_kick_dirty: bool,
    pub(super) built_floats_dirty: bool,
    pub(super) built_ints_dirty: bool,
}
impl Default for Scratch {
    fn default() -> Self {
        Scratch {
            payload_keys:Vec::new(),
            orientations:Vec::new(),
            source_generated:Vec::new(),
            pending_generations:Vec::new(),
            pending_event_times:Vec::new(),
            source_trigger:None,
            handle_regs: Vec::with_capacity(16),
            pending_kick: [None; 8],
            pending: Vec::new(),
            next_payload_element_id: 1,
            last_generate_count: 0,
            last_generate_valid: false,
            last_generate_ts: [0.0; 64],
            last_generate_lerped: [0.0; 64],
            built_floats: [BuiltFloat::default(); 8],
            built_index: (false, 0, 0),
            built_ints: Default::default(),
            event_caches: vec![EventCache { key: 0, count: 0, valid: false, legacy_time: None }; 16],
            self_kill: false,
            function_depth: 0,
            scratch_counter: 0,
            event_caches_dirty: false,
            pending_dirty: false,
            pending_kick_dirty: false,
            built_floats_dirty: false,
            built_ints_dirty: false,
        }
    }
}
impl Scratch {
    pub fn reset_per_scope_run(&mut self) {
        self.payload_keys.clear();
        self.orientations.clear();
        self.source_generated.clear();
        self.pending_generations.clear();
        self.source_trigger=None;
        self.scratch_counter = 0;
        self.next_payload_element_id = 1;
        self.self_kill = false;
        self.function_depth = 0;
        self.handle_regs.clear();
        self.last_generate_valid = false;
        self.last_generate_count = 0;
        self.built_index.0 = false;
        if self.built_ints_dirty {
            self.built_ints.reset();
            self.built_ints_dirty = false;
        }
        if self.event_caches_dirty {
            for e in &mut self.event_caches {
                e.valid = false;
            }
            self.event_caches_dirty = false;
        }
        if self.pending_dirty {
            for p in &mut self.pending {
                p.valid = false;
            }
            self.pending_dirty = false;
        }
        if self.pending_kick_dirty {
            self.pending_kick.fill(None);
            self.pending_kick_dirty = false;
        }
        if self.built_floats_dirty {
            for b in &mut self.built_floats {
                b.valid = false;
            }
            self.built_floats_dirty = false;
        }
    }
    /// `allocEventCacheEntry`
    pub fn alloc_event_cache(&mut self, key: u32) -> Option<&mut EventCache> {
        if let Some(i) = self.event_caches.iter().position(|e| e.valid && e.key == key) {
            return Some(&mut self.event_caches[i]);
        }
        let e = self.event_caches.iter_mut().find(|e| !e.valid)?;
        *e = EventCache { key, count: 0, valid: true, legacy_time: None };
        self.event_caches_dirty = true;
        Some(e)
    }
    pub(super) fn set_pending_kick(&mut self, event: u32, cache: Option<EventCache>) {
        if let Some(slot) = self.pending_kick.iter_mut().find(|p| p.is_some_and(|p| p.0 == event)) {
            *slot = cache.map(|cache| (event, cache));
            if slot.is_some() {
                self.pending_kick_dirty = true;
            }
        } else if let Some(slot) = self.pending_kick.iter_mut().find(|p| p.is_none()) {
            *slot = cache.map(|cache| (event, cache));
            if slot.is_some() {
                self.pending_kick_dirty = true;
            }
        }
    }
    pub(super) fn take_pending_kick(&mut self, event: u32) -> Option<EventCache> {
        if !self.pending_kick_dirty {
            return None;
        }
        self.pending_kick.iter_mut()
            .find(|p| p.is_some_and(|p| p.0 == event))
            .and_then(Option::take)
            .map(|(_, cache)| cache)
    }
    /// `findOrCreatePendingPayload`
    pub fn pending_for(&mut self, event: u32) -> Option<&mut Pending> {
        if let Some(i) = self.pending.iter().position(|s| s.valid && s.event_id == event) {
            return Some(&mut self.pending[i]);
        }
        if let Some(i) = self.pending.iter().position(|s| !s.valid) {
            self.pending[i].reset_for(event);
            self.pending_dirty = true;
            return Some(&mut self.pending[i]);
        }
        if self.pending.len() < 8 {
            self.pending.push(Pending { event_id: event, valid: true, ..Pending::default() });
            self.pending_dirty = true;
            return self.pending.last_mut();
        }
        None
    }
}

/// Host values that are uniform for every particle of one runtime tick.
#[derive(Clone, Copy, Debug)]
pub struct TickHost {
    pub(super) source_scene_side: Option<[f32; 3]>,
    pub effect_age: f32,
    pub effect_is_running: bool,
    /// `Mat4x3` rows.
    pub scene_l2w: [[f32; 4]; 3],
    pub camera_position: [f32; 3],
    /// `SceneCamera::basis` (`updateCameras`: row0, -row2, row1 of the view matrix).
    pub camera_basis: [[f32; 3]; 3],
    /// pvmfn: `_pksi_vvHasTeleported_SI` = the particle manager teleport byte (set by a native unit event,
    /// cleared by the manager frame step). Manager-wide, not per owner. Host input,
    /// producer UNRESOLVED: the viewer supplies `true` after a player warp until the next manager frame step.
    pub teleported: bool,
    /// teleport_rules: `effect.isTeleporting` = owner-cache bit 04 of this instance's owner (set at the owner transform
    /// update when the force bit 08 was set, or when the moved distance reaches the threshold, default +infinity;
    /// cleared at the next update). Host input: the viewer supplies `true` for the frame of a unit warp (producer of
    /// bit 08 UNRESOLVED, HYPOTHESIS the warp).
    pub owner_teleporting: bool,
    /// skills: `InstanceConfig::native_axes` (native axis selector 0 on any owner rotation).
    pub native_axes: bool,
    /// `InstanceConfig::no_scene_hit`.
    pub no_scene_hit: bool,
    /// `InstanceConfig::scene_collider`: optional world collider answered by `scene.intersect`.
    pub scene_collider: Option<super::SceneCollider>,
}
/// Owner (object) inputs of the 887b host functions.
#[derive(Clone, Copy, Debug)]
pub struct OwnerHost {
    pub scale: f32,
    pub has_owner: bool,
    pub q: [f32; 4],
    pub velocity: [f32; 3],
    /// 904 moving owner (probe D2R_POSE): current pose and the pose of the previous simulation tick.
    pub posed: bool,
    pub cur: super::native_host::Pose,
    pub prev: super::native_host::Pose,
    pub step_dt: f32,
}
/// One scope run (the bound `BytecodeExecContext`).
pub struct Run<'a> {
    pub lane:usize,
    pub source: Option<&'a std::sync::Arc<super::context::provider::SourceStep>>,
    pub context: Option<&'a super::context::SourceTransformContext>,
    pub payload: Option<&'a std::sync::Arc<SpawnEvent>>,
    pub prog: &'a Program,
    pub layer: &'a LayerProgram,
    pub regs: &'a mut [Vec<Rv>; 4],
    pub ext: &'a mut [Rv],
    pub p: &'a mut Particle,
    pub s: &'a mut Scratch,
    pub host: &'a TickHost,
    pub owner: &'a OwnerHost,
    pub lights: &'a mut super::native_host::LightPool,
    /// The decal handle pool (same rules, `LightPool::alloc_with`).
    pub decals: &'a mut super::native_host::LightPool,
    /// The object-effect model table (`vvCreate/DestroyAnimatedModelInstance_SI`).
    pub models: &'a mut super::model::ModelPool,
    pub effect_id: i32,
    pub queue: Option<&'a mut Vec<SpawnEvent>>,
    /// Probe host profile of this tick (`EffectInstance::new_probe_host`); `None` = refused.
    pub probe_state: Option<&'a super::probe_host::ProbeFrame>,
    /// The scope is the layer init program (`LayerTickHarness::inInitScope_`).
    pub in_init: bool,
    /// `EffectInstance::set_update_context` (masked `xform_l2w` outside init).
    pub update_context: super::runtime::UpdateContext,
}
impl Run<'_> {
    #[inline]
    fn const_hit(&self, d: RegId) -> bool {
        d.scope == 0
            && ((d.local as usize) < self.prog.const_words.len()
                || (self.prog.const_words.is_empty() && (d.local as usize) * 32 + 16 <= self.prog.constants.len()))
    }
    /// `readSrc`
    #[inline]
    pub fn read(&self, reg: u32) -> VmResult<Rv> {
        if reg == REG_VOID {
            return Ok(Rv { l: [0; 4], n: 1, b: bank::FLOAT });
        }
        let d = decode_reg(reg);
        if d.scope == 0 {
            if let Some(&l) = self.prog.const_words.get(d.local as usize) {
                return Ok(Rv { l, n: components(d.bank), b: d.bank });
            }
            if self.prog.const_words.is_empty() && (d.local as usize) * 32 + 16 <= self.prog.constants.len() {
                let off = d.local as usize * 32;
                let c = &self.prog.constants[off..off + 16];
                let mut v = Rv { l: [0; 4], n: components(d.bank), b: d.bank };
                for i in 0..4 {
                    v.l[i] = u32::from_le_bytes(c[i * 4..i * 4 + 4].try_into().unwrap());
                }
                return Ok(v);
            }
        }
        let Some(&r) = self.regs[d.scope as usize].get(d.local as usize) else {
            return fatal("VM: register index out of bounds");
        };
        let mut out = r;
        if out.n == 0 {
            out.n = components(d.bank);
            out.b = d.bank;
        }
        Ok(out)
    }
    /// `writeDst` (generic, no bool masking).
    #[inline]
    pub fn write(&mut self, reg: u32, v: Rv) -> VmResult<()> {
        self.write_decoded(decode_reg(reg), v)
    }
    #[inline]
    fn write_decoded(&mut self, d: RegId, v: Rv) -> VmResult<()> {
        if self.const_hit(d) {
            return fatal("VM: write to constant-pool or input register");
        }
        let Some(slot) = self.regs[d.scope as usize].get_mut(d.local as usize) else {
            return fatal("VM: register index out of bounds");
        };
        let mut st = v;
        if st.n == 0 {
            st.n = components(d.bank);
        }
        if st.b == 0 {
            st.b = d.bank;
        }
        *slot = st;
        Ok(())
    }
    /// `ScalarBackend::writeDst` with D2R_SOURCE_BOOL_INT_MASK.
    #[inline]
    fn write_masked_decoded(&mut self, d: RegId, v: Rv) -> VmResult<()> {
        let mut st = v;
        if d.bank == bank::BOOL || d.bank == bank::BOOL3 {
            st.n = components(d.bank);
            st.b = d.bank;
            for i in 0..st.n as usize {
                st.seti(i, if v.i(i) != 0 || v.f(i) != 0.0 { -1 } else { 0 });
            }
        }
        self.write_decoded(d, st)
    }
    /// `canonicalExternalSlot`
    #[inline]
    pub fn ext_slot(&self, byte_slot: u16) -> u16 {
        if let Some(&s) = self.prog.ext_resolved.get(byte_slot as usize) {
            return s;
        }
        match self.prog.externals.get(byte_slot as usize) {
            Some(b) => b.resolved_slot(),
            None => byte_slot,
        }
    }
    /// `readFnArg`
    #[inline]
    pub fn arg(&self, ins: &Ins, i: usize) -> VmResult<Rv> {
        match ins.extra.get(i * 2 + 1) {
            Some(&r) => self.read(r),
            None => fatal("IR: FunctionCall arg index out of range"),
        }
    }
}

pub fn run(ins: &[Ins], r: &mut Run) -> VmResult<()> {
    for i in ins {
        step(i, r)?;
    }
    Ok(())
}

fn step(ins: &Ins, r: &mut Run) -> VmResult<()> {
    match ins.op {
        ir::Opcode_NOP => Ok(()),
        ir::Opcode_LoadExternal => {
            // LoadExternal
            let dst = ins.o[0];
            let byte_slot = ins.o[1] as u16;
            let d = decode_reg(dst);
            let slot = r.ext_slot(byte_slot);
            let Some(&e) = r.ext.get(slot as usize) else { return fatal("IR: LoadExternal slot out of bounds") };
            let mut v = e;
            if v.n == 0 {
                v.n = components(d.bank);
                v.b = d.bank;
            }
            if d.bank == bank::HANDLE {
                if let Some(h) = r.s.handle_regs.iter_mut().find(|h| h.0 == dst) {
                    h.1 = byte_slot;
                } else if r.s.handle_regs.len() < 16 {
                    r.s.handle_regs.push((dst, byte_slot));
                }
            }
            r.write_masked_decoded(d, v)
        }
        ir::Opcode_StoreToExternal => {
            let slot = r.ext_slot(ins.o[1] as u16) as usize;
            if slot >= r.ext.len() {
                return fatal("IR: StoreToExternal slot out of bounds");
            }
            let v = r.read(ins.o[0])?;
            r.ext[slot] = v;
            Ok(())
        }
        cbem::Opcode_ExternalClear => {
            if ins.argc != 1 {
                return fatal("CBEM: ExternalClear operand count");
            }
            let slot = r.ext_slot(ins.o[0] as u16) as usize;
            if slot >= r.ext.len() {
                return fatal("CBEM: external slot out of bounds");
            }
            r.ext[slot] = Rv::scalar(0.0);
            Ok(())
        }
        ir::Opcode_Reinterpret | ir::Opcode_TypeConverter => exec_move(ins, r),
        ir::Opcode_GenericNativeVectorConstructor => {
            // VecCtor
            let argc = ins.o[0] as u8;
            let dst = ins.o[1];
            let n = argc as usize + 1;
            if n > 4 || ins.extra.len() != n {
                return fatal("IR: VecCtor source count mismatch");
            }
            let d = decode_reg(dst);
            let dc = components(d.bank);
            let mut flat = [0u32; 4];
            let mut fc = 0usize;
            for i in 0..n {
                let s = r.read(ins.extra[i])?;
                let sc = if s.n > 0 { s.n } else { 1 } as usize;
                for j in 0..sc {
                    if fc >= 4 {
                        break;
                    }
                    flat[fc] = s.l[j];
                    fc += 1;
                }
            }
            let mut v = Rv::typed(d.bank, dc);
            if fc == 1 && dc > 1 {
                for i in 0..dc as usize {
                    v.l[i] = flat[0];
                }
            } else {
                for i in 0..dc as usize {
                    v.l[i] = if i < fc { flat[i] } else { 0 };
                }
            }
            r.write_masked_decoded(d, v)
        }
        ir::Opcode_VectorSwizzler => {
            // VecSwizzle
            let m = ins.o[0];
            let dst = ins.o[1];
            let b2 = (m >> 8) & 0xFF;
            let b3 = (m >> 16) & 0xFF;
            let packed = ((b3 & 0xF0) << 4) | b2;
            let d = decode_reg(dst);
            let dc = components(d.bank);
            let src = r.read(ins.o[2])?;
            let mut out = Rv::typed(d.bank, dc);
            for i in 0..(dc as usize).min(4) {
                let code = (packed >> (3 * i)) & 7;
                match code {
                    0..=3 => out.l[i] = src.l[code as usize],
                    4 => out.l[i] = 0f32.to_bits(),
                    5 => {
                        if d.bank == bank::BOOL {
                            out.l[i] = 0xFFFF_FFFF;
                        } else if integral(d.bank) {
                            out.seti(i, 1);
                        } else {
                            out.setf(i, 1.0);
                        }
                    }
                    _ => return fatal("IR: VecSwizzle component code out of range"),
                }
            }
            r.write_masked_decoded(d, out)
        }
        ir::Opcode_MathOp | cbem::Opcode_MathOp => {
            let op = ins.o[0] as u8;
            binary(r, op, ins.o[1], ins.o[2], ins.o[3])
        }
        cbem::Opcode_MathOpAdd..=cbem::Opcode_MathOpDiv => {
            if ins.argc != 3 {
                return fatal("CBEM: MathOp* operand count");
            }
            binary(r, ins.op - cbem::Opcode_MathOpAdd, ins.o[0], ins.o[1], ins.o[2])
        }
        ir::Opcode_MathFunc1 => math_func1(ins, r),
        ir::Opcode_MathFunc2 => math_func2(ins, r),
        ir::Opcode_MathFunc3 => math_func3(ins, r),
        ir::Opcode_Select => {
            // Select: operands[3]=cond, [2]=true, [1]=false
            let dst = ins.o[0];
            let d = decode_reg(dst);
            let dc = components(d.bank);
            let cond = r.read(ins.o[3])?;
            let tv = r.read(ins.o[2])?;
            let fv = r.read(ins.o[1])?;
            let mut out = Rv::typed(d.bank, dc);
            for i in 0..dc as usize {
                let cl = if i < cond.n as usize { i } else { 0 };
                out.l[i] = if cond.truthy(cl) { tv.l[i] } else { fv.l[i] };
            }
            r.write_masked_decoded(d, out)
        }
        ir::Opcode_FunctionCall => funcs::call(ins, r),
        cbem::Opcode_Broadcast => {
            if ins.argc != 2 {
                return fatal("CBEM: Broadcast operand count");
            }
            let dst = ins.o[0];
            let d = decode_reg(dst);
            let dc = components(d.bank);
            let s = r.read(ins.o[1])?;
            let mut v = Rv::typed(d.bank, dc);
            for i in 0..dc as usize {
                v.l[i] = s.l[0];
            }
            r.write_masked_decoded(d, v)
        }
        cbem::Opcode_Madd => {
            if ins.argc != 4 {
                return fatal("CBEM: Madd operand count");
            }
            let dst = ins.o[0];
            let d = decode_reg(dst);
            let c = components(d.bank);
            let a = r.read(ins.o[1])?;
            let b = r.read(ins.o[2])?;
            let cc = r.read(ins.o[3])?;
            let mut out = Rv::typed(d.bank, c);
            for i in 0..c as usize {
                out.setf(i, a.f(i) * b.f(i) + cc.f(i));
            }
            r.write_masked_decoded(d, out)
        }
        cbem::Opcode_IDivMulInv => {
            if ins.argc != 5 {
                return fatal("CBEM: IDivMulInv operand count");
            }
            let dst = ins.o[0];
            let d = decode_reg(dst);
            let c = components(d.bank);
            let src0 = r.read(ins.o[1])?;
            let m_inv_sign = r.read(ins.o[2])?.i(0);
            let magic = r.read(ins.o[3])?.i(0);
            let shift = (r.read(ins.o[4])?.i(0) as u32) & 31;
            let m_signbit = (m_inv_sign >> 31) as u32;
            let add_signbit = (magic >> 31) as u32;
            let v15 = m_signbit & !add_signbit;
            let mut out = Rv::typed(d.bank, c);
            for i in 0..c as usize {
                let x = src0.i(i);
                let v16 = (x as u32) & add_signbit & !m_signbit;
                let prod = magic as i64 * x as i64;
                let hi = ((prod as u64) >> 32) as u32;
                let adjusted = hi.wrapping_add(v16).wrapping_sub((x as u32) & v15);
                let shifted = (adjusted as i32) >> shift;
                out.seti(i, shifted.wrapping_add(((shifted as u32) >> 31) as i32));
            }
            r.write_masked_decoded(d, out)
        }
        cbem::Opcode_FunctionProlog => {
            r.s.function_depth += 1;
            Ok(())
        }
        cbem::Opcode_FunctionEpilog => {
            if r.s.function_depth == 0 {
                return fatal("CBEM: FunctionEpilog without matching Prolog");
            }
            r.s.function_depth -= 1;
            Ok(())
        }
        _ => fatal(format!("VM: opcode {:#x} not in IR or CBEM range", ins.op)),
    }
}

fn exec_move(ins: &Ins, r: &mut Run) -> VmResult<()> {
    let dst = ins.o[0];
    let d = decode_reg(dst);
    let dc = components(d.bank);
    let convert = ins.op == ir::Opcode_TypeConverter;
    let dfam = family(d.bank);
    let mut v = r.read(ins.o[1])?;
    if !convert {
        v.b = d.bank;
        v.n = dc;
        return r.write_masked_decoded(d, v);
    }
    let sfam = family(v.b);
    let mut out = Rv::typed(d.bank, dc);
    for i in 0..dc.min(v.n) as usize {
        if sfam == Family::Float && dfam == Family::Int {
            out.seti(i, crate::pvm::libm::f2i(v.f(i)));
        } else if sfam == Family::Int && dfam == Family::Float {
            out.setf(i, v.i(i) as f32);
        } else if sfam == Family::Bool && dfam == Family::Float {
            out.setf(i, if v.i(i) != 0 { 1.0 } else { 0.0 });
        } else if sfam == Family::Bool && dfam == Family::Int {
            out.seti(i, if v.i(i) != 0 { 1 } else { 0 });
        } else {
            out.l[i] = v.l[i];
        }
    }
    r.write_masked_decoded(d, out)
}

/// `applyMathOp` + `B::writeDst`.
fn binary(r: &mut Run, op: u8, dst: u32, s0: u32, s1: u32) -> VmResult<()> {
    use crate::bytecode::symbols::IR::SOp_MathOp::EOp;
    let d = decode_reg(dst);
    let c = components(d.bank);
    let int_op = integral(d.bank);
    let a = r.read(s0)?;
    let b = r.read(s1)?;
    let mut out = Rv::typed(d.bank, c);
    for i in 0..c as usize {
        if !int_op {
            let (av, bv) = (a.f(i), b.f(i));
            let v = match op {
                EOp::Op_Add => av + bv,
                EOp::Op_Sub => av - bv,
                EOp::Op_Mul => av * bv,
                EOp::Op_Div => av / bv,
                EOp::Op_Mod => crate::pvm::libm::fmodf(av, bv),
                EOp::Op_Neg => -av,
                EOp::Op_Cmp_Lower..=EOp::Op_Cmp_NotEqual => {
                    let t = match op {
                        EOp::Op_Cmp_Lower => av < bv,
                        EOp::Op_Cmp_LowerOrEqual => av <= bv,
                        EOp::Op_Cmp_Greater => av > bv,
                        EOp::Op_Cmp_GreaterOrEqual => av >= bv,
                        EOp::Op_Cmp_Equal => av == bv,
                        _ => av != bv,
                    };
                    out.seti(i, t as i32);
                    continue;
                }
                _ => return fatal(format!("IR: MathOp sub-id {op} not implemented (reference: warn + no-op)")),
            };
            out.setf(i, v);
        } else {
            let (av, bv) = (a.i(i), b.i(i));
            let v = match op {
                EOp::Op_Add => av.wrapping_add(bv),
                EOp::Op_Sub => av.wrapping_sub(bv),
                EOp::Op_Mul => av.wrapping_mul(bv),
                EOp::Op_Div => {
                    if bv == 0 {
                        0
                    } else {
                        av.wrapping_div(bv)
                    }
                }
                EOp::Op_Mod => {
                    if bv == 0 {
                        0
                    } else {
                        av.wrapping_rem(bv)
                    }
                }
                EOp::Op_Neg => av.wrapping_neg(),
                EOp::Op_Bitwise_ShiftLeft => av.wrapping_shl((bv & 31) as u32),
                EOp::Op_Bitwise_ShiftRight => av >> (bv & 31),
                EOp::Op_Bitwise_And => av & bv,
                EOp::Op_Bitwise_Or => av | bv,
                EOp::Op_Bitwise_Xor => av ^ bv,
                EOp::Op_Bitwise_Not => !av,
                EOp::Op_Cmp_Lower => (av < bv) as i32,
                EOp::Op_Cmp_LowerOrEqual => (av <= bv) as i32,
                EOp::Op_Cmp_Greater => (av > bv) as i32,
                EOp::Op_Cmp_GreaterOrEqual => (av >= bv) as i32,
                EOp::Op_Cmp_Equal => (av == bv) as i32,
                EOp::Op_Cmp_NotEqual => (av != bv) as i32,
                _ => return fatal(format!("IR: MathOp sub-id {op} not implemented (reference: warn + no-op)")),
            };
            out.seti(i, v);
        }
    }
    r.write_masked_decoded(d, out)
}

fn math_func1(ins: &Ins, r: &mut Run) -> VmResult<()> {
    use crate::bytecode::symbols::IR::SOp_MathFunc::EFunc;
    use crate::pvm::libm as m;
    let f = ins.o[0] as u8;
    let dst = ins.o[1];
    let d = decode_reg(dst);
    let dc = components(d.bank);
    let a = r.read(ins.o[2])?;
    let mut out = Rv::typed(d.bank, dc);
    let length = |a: &Rv| {
        let mut acc = 0f32;
        for i in 0..a.n as usize {
            acc += a.f(i) * a.f(i);
        }
        acc.sqrt()
    };
    match f {
        EFunc::Func_Length | EFunc::Func_FastLength => {
            out.setf(0, length(&a));
            return r.write_masked_decoded(d, out);
        }
        EFunc::Func_Normalize | EFunc::Func_FastNormalize => {
            let len = length(&a);
            let inv = if len > 1e-12 { 1.0 / len } else { 0.0 };
            for i in 0..dc as usize {
                out.setf(i, if i < a.n as usize { a.f(i) * inv } else { 0.0 });
            }
            return r.write_masked_decoded(d, out);
        }
        EFunc::Func_SinCos | EFunc::Func_FastSinCos => {
            for i in 0..dc as usize {
                let si = i / 2;
                let x = if si < a.n as usize { a.f(si) } else { 0.0 };
                let (s, c) = m::engine_sincos(x);
                out.setf(i, if i & 1 != 0 { c } else { s });
            }
            return r.write_masked_decoded(d, out);
        }
        EFunc::Func_All | EFunc::Func_Any => {
            let any = f == EFunc::Func_Any;
            let mut res = !any;
            for i in 0..a.n as usize {
                if any && a.f(i) != 0.0 {
                    res = true;
                    break;
                }
                if !any && a.f(i) == 0.0 {
                    res = false;
                    break;
                }
            }
            out.setf(0, if res { 1.0 } else { 0.0 });
            return r.write_masked_decoded(d, out);
        }
        _ => {}
    }
    for i in 0..dc as usize {
        let x = a.f(i);
        let v = match f {
            EFunc::Func_Sqrt | EFunc::Func_FastSqrt => m::engine_sqrt(x),
            EFunc::Func_Rsqrt | EFunc::Func_FastRsqrt => m::engine_rsqrt(x),
            EFunc::Func_Cbrt | EFunc::Func_FastCbrt => m::cbrtf(x),
            EFunc::Func_Sin | EFunc::Func_FastSin => m::sinf(x),
            EFunc::Func_Cos | EFunc::Func_FastCos => m::cosf(x),
            EFunc::Func_Tan | EFunc::Func_FastTan => m::tanf(x),
            EFunc::Func_ArcSin | EFunc::Func_FastArcSin => m::asinf(x),
            EFunc::Func_ArcCos | EFunc::Func_FastArcCos => m::acosf(x),
            EFunc::Func_ArcTan | EFunc::Func_FastArcTan => m::atanf(x),
            EFunc::Func_Exp | EFunc::Func_FastExp => m::engine_exp(x),
            EFunc::Func_Exp2 | EFunc::Func_FastExp2 => m::engine_exp2(x),
            EFunc::Func_Log | EFunc::Func_FastLog => m::logf(x),
            EFunc::Func_Log2 | EFunc::Func_FastLog2 => m::log2f(x),
            EFunc::Func_Rcp | EFunc::Func_FastRcp => m::engine_rcp(x),
            EFunc::Func_Abs => x.abs(),
            EFunc::Func_Sign => ((x > 0.0) as i32 - (x < 0.0) as i32) as f32,
            EFunc::Func_Ceil => m::ceilf(x),
            EFunc::Func_Floor => m::floorf(x),
            EFunc::Func_Frac => x - m::floorf(x),
            EFunc::Func_FracSign => x - m::truncf(x),
            EFunc::Func_Saturate => {
                if x < 0.0 {
                    0.0
                } else if x > 1.0 {
                    1.0
                } else {
                    x
                }
            }
            EFunc::Func_IsFinite => (x.is_finite() as i32) as f32,
            EFunc::Func_IsInfinite => (x.is_infinite() as i32) as f32,
            _ => return fatal(format!("IR: MathFunc1 sub-id {f} not implemented (reference: warn + no-op)")),
        };
        out.setf(i, v);
    }
    r.write_masked_decoded(d, out)
}

fn math_func2(ins: &Ins, r: &mut Run) -> VmResult<()> {
    use crate::bytecode::symbols::IR::SOp_MathFunc::EFunc;
    let f = ins.o[0] as u8;
    let dst = ins.o[1];
    let d = decode_reg(dst);
    let dc = components(d.bank);
    let a = r.read(ins.o[2])?;
    let b = r.read(ins.o[3])?;
    let mut out = Rv::typed(d.bank, dc);
    for i in 0..dc as usize {
        let (x, y) = (a.f(i), b.f(i));
        let v = match f {
            EFunc::Func_ArcTan2 | EFunc::Func_FastArcTan2 => crate::pvm::libm::atan2f(x, y),
            EFunc::Func_Step => {
                if y < x {
                    0.0
                } else {
                    1.0
                }
            }
            EFunc::Func_Discretize => {
                if y != 0.0 {
                    crate::pvm::libm::truncf(x / y) * y
                } else {
                    0.0
                }
            }
            EFunc::Func_Min => {
                if x < y {
                    x
                } else {
                    y
                }
            }
            EFunc::Func_Max => {
                if x > y {
                    x
                } else {
                    y
                }
            }
            EFunc::Func_Dot => {
                let mut acc = 0f32;
                let mut j = 0;
                while j < a.n as usize && j < b.n as usize {
                    acc += a.f(j) * b.f(j);
                    j += 1;
                }
                out.n = 1;
                out.setf(0, acc);
                return r.write_masked_decoded(d, out);
            }
            EFunc::Func_Cross => {
                out.n = 3;
                out.setf(0, a.f(1) * b.f(2) - a.f(2) * b.f(1));
                out.setf(1, a.f(2) * b.f(0) - a.f(0) * b.f(2));
                out.setf(2, a.f(0) * b.f(1) - a.f(1) * b.f(0));
                return r.write_masked_decoded(d, out);
            }
            _ => return fatal(format!("IR: MathFunc2 sub-id {f} not implemented (reference: warn + no-op)")),
        };
        out.setf(i, v);
    }
    r.write_masked_decoded(d, out)
}

fn math_func3(ins: &Ins, r: &mut Run) -> VmResult<()> {
    use crate::bytecode::symbols::IR::SOp_MathFunc3::EFunc;
    let f = ins.o[0] as u8;
    let dst = ins.o[1];
    let d = decode_reg(dst);
    let dc = components(d.bank);
    let a = r.read(ins.o[2])?;
    let b = r.read(ins.o[3])?;
    let c = r.read(ins.o[4])?;
    let mut out = Rv::typed(d.bank, dc);
    for i in 0..dc as usize {
        let (x, y, z) = (a.f(i), b.f(i), c.f(i));
        match f {
            EFunc::Func_Lerp => out.setf(i, x + (y - x) * z),
            EFunc::Func_Clamp => out.setf(i, if x < y { y } else if x > z { z } else { x }),
            EFunc::Func_Within => out.seti(i, (x >= y && x <= z) as i32),
            _ => return fatal("IR: MathFunc3 sub-id not implemented"),
        }
    }
    r.write_masked_decoded(d, out)
}
