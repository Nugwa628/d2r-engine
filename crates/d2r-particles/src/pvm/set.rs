//! Dynamic native effect instances (904): spawn / despawn / same-frame swap of original programs with a
//! moving owner, for the exp-orb gameplay lane (903) and any other dynamically placed effect.
//!
//! - Programs are bound once (`ProgramCache`) and `Arc`-shared; an instance owns only its pools.
//! - `spawn` is instant: the instance exists immediately and receives its first simulation tick in the next
//!   `advance` (the same host frame when called before `advance`). `swap` despawns and spawns in one call, so
//!   a colour change shows the new program on the same frame the old one disappears.
//! - Seeds: native seed rule (887r A.1): root lane word `rootWord + layer*0x9E3779B1 + 111`, children
//!   `parentWord + RandomSeedModifier + 111` without the destination slot (`SlotRule::Native`). The root word
//!   provider of the game is UNRESOLVED (887r A.3); `root_word_policy` is the labelled HOST POLICY.
//! - Owner transform per frame (887r C.2-C.4 semantics, see `EffectInstance::set_owner_pose`).
use super::runtime::{EffectInstance, InstanceConfig, RuntimeError, SeedPolicy, SlotRule, ViewInput};
use super::EffectProgram;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

/// Bound programs by key (bind once, share by `Arc`).
#[derive(Default)]
pub struct ProgramCache {
    pub programs: BTreeMap<String, Arc<EffectProgram>>,
}
impl ProgramCache {
    pub fn load(&mut self, key: &str, bytes: &[u8]) -> Result<Arc<EffectProgram>, RuntimeError> {
        if let Some(p) = self.programs.get(key) {
            return Ok(p.clone());
        }
        let p = Arc::new(EffectProgram::bind(bytes).map_err(|e| RuntimeError(format!("{key}: {}", e.0)))?);
        if !p.unresolved_functions.is_empty() {
            return Err(RuntimeError(format!("{key}: unported functions {:?} (UNRESOLVED)", p.unresolved_functions)));
        }
        self.programs.insert(key.to_owned(), p.clone());
        Ok(p)
    }
}

/// HOST POLICY root word (native root provider UNRESOLVED, 887r A.3): FNV-1a32 of `key#serial`.
pub fn root_word_policy(key: &str, serial: u64) -> u32 {
    format!("{key}#{serial}").bytes().fold(0x811C_9DC5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

#[derive(Clone, Debug)]
pub struct SpawnParams {
    /// Root random word of the native seed rule (use `root_word_policy` when the game value is unknown).
    pub root_word: u32,
    /// World owner pose at spawn (translation, quaternion x,y,z,w).
    pub t: [f32; 3],
    pub q: [f32; 4],
    /// Owner velocity (`dxformdt_l2w`; producer UNRESOLVED, host input).
    pub velocity: [f32; 3],
    /// `__a_ColorVariantIndex`; `None` = program default (= CVI 0, the approved 843/897 orb look).
    pub color_variant: Option<i32>,
    /// Allow verified reference warn-and-zero stubs (`funcs::VERIFIED_REFERENCE_STUBS`, e.g. view.axisSide).
    pub allow_reference_stubs: bool,
}

/// Per-instance cost (wall time of this process; iter/release builds differ).
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct InstanceCost {
    pub handle: u64,
    pub key: String,
    pub root_word: u32,
    pub frames: u64,
    pub spawn_us: f64,
    pub tick_ms_total: f64,
    pub tick_ms_max: f64,
    pub tick_ms_mean: f64,
    pub alive: usize,
    pub pool_slots: usize,
}

struct Live {
    key: String,
    inst: EffectInstance,
    cost: InstanceCost,
}

/// d2r bundles: one instance's tick of a host frame (see [`InstanceSet::ticks`]).
pub struct Tick<'a> {
    pub handle: u64,
    inst: &'a mut EffectInstance,
    cost: &'a mut InstanceCost,
}
impl Tick<'_> {
    /// The same tick and cost bookkeeping as one iteration of [`InstanceSet::advance`].
    pub fn tick(&mut self, dt: f32) -> Result<(), RuntimeError> {
        let t = Instant::now();
        self.inst.tick_frame(dt)?;
        let ms = t.elapsed().as_secs_f64() * 1e3;
        self.cost.frames += 1;
        self.cost.tick_ms_total += ms;
        self.cost.tick_ms_max = self.cost.tick_ms_max.max(ms);
        Ok(())
    }
}

/// The dynamic instances of one host (one camera shared by all instances).
pub struct InstanceSet {
    live: BTreeMap<u64, Live>,
    next: u64,
    view: ViewInput,
    pub despawned: Vec<InstanceCost>,
}
impl Default for InstanceSet {
    fn default() -> Self {
        InstanceSet { live: BTreeMap::new(), next: 1, view: ViewInput::probe([3.0, 2.0, -8.0]), despawned: Vec::new() }
    }
}
impl InstanceSet {
    /// Instant spawn; returns the handle. The first tick happens in the next `advance`.
    pub fn spawn(&mut self, key: &str, program: Arc<EffectProgram>, p: &SpawnParams) -> Result<u64, RuntimeError> {
        let t0 = Instant::now();
        let handle = self.next;
        let cfg = InstanceConfig {
            seed: SeedPolicy::Native { root_word: p.root_word },
            slot_rule: SlotRule::Native,
            effect_id: (handle as u32 & 0x7fff_ffff) as i32,
            owner_q: None,
            owner_scale: 1.0,
            owner_velocity: p.velocity,
            object_state: None,
            camera_position: [3.0, 2.0, -8.0],
            color_variant: p.color_variant,
            allow_reference_stubs: p.allow_reference_stubs,
            missile_frames: None,
            native_axes: false,
            no_scene_hit: false,
            scene_collider: None,
            host_ints: Vec::new(),
        };
        let mut inst = EffectInstance::new(program, cfg)?;
        inst.set_owner_pose(p.t, p.q);
        inst.set_view(self.view);
        self.next += 1;
        let cost = InstanceCost { handle, key: key.to_owned(), root_word: p.root_word, spawn_us: t0.elapsed().as_secs_f64() * 1e6, ..Default::default() };
        self.live.insert(handle, Live { key: key.to_owned(), inst, cost });
        Ok(handle)
    }
    /// Remove an instance immediately; returns its final cost record.
    pub fn despawn(&mut self, handle: u64) -> Option<InstanceCost> {
        let l = self.live.remove(&handle)?;
        let c = Self::finish(l);
        self.despawned.push(c.clone());
        Some(c)
    }
    /// Same-frame replacement (colour swap): despawn `old`, spawn the new program at the same pose.
    pub fn swap(&mut self, old: u64, key: &str, program: Arc<EffectProgram>, p: &SpawnParams) -> Result<u64, RuntimeError> {
        self.despawn(old);
        self.spawn(key, program, p)
    }
    /// Owner pose (and velocity) for the next frame.
    pub fn set_pose(&mut self, handle: u64, t: [f32; 3], q: [f32; 4], velocity: [f32; 3]) -> bool {
        let Some(l) = self.live.get_mut(&handle) else { return false };
        l.inst.set_owner_pose(t, q);
        l.inst.set_owner_velocity(velocity);
        true
    }
    /// Camera of the next frame (`view.*`), shared by every instance.
    pub fn set_view(&mut self, view: ViewInput) {
        self.view = view;
        for l in self.live.values_mut() {
            l.inst.set_view(view);
        }
    }
    /// Camera of the next frame for one instance (its own effect space, e.g. anchored simulations).
    pub fn set_view_for(&mut self, handle: u64, view: ViewInput) -> bool {
        let Some(l) = self.live.get_mut(&handle) else { return false };
        l.inst.set_view(view);
        true
    }
    /// One host frame for every live instance. A failing instance is removed and reported.
    pub fn advance(&mut self, dt: f32) -> Vec<(u64, RuntimeError)> {
        let mut failed = Vec::new();
        for (&h, l) in self.live.iter_mut() {
            let t = Instant::now();
            if let Err(e) = l.inst.tick_frame(dt) {
                failed.push((h, e));
                continue;
            }
            let ms = t.elapsed().as_secs_f64() * 1e3;
            l.cost.frames += 1;
            l.cost.tick_ms_total += ms;
            l.cost.tick_ms_max = l.cost.tick_ms_max.max(ms);
        }
        for (h, _) in &failed {
            self.despawn(*h);
        }
        failed
    }
    /// d2r bundles (local authored, same results as [`Self::advance`]): the per-instance ticks of one host
    /// frame, in handle order, for a caller that runs them on several threads (the instances are independent).
    /// Call [`Tick::tick`] once on every element, then [`Self::reap`] with the failures in handle order.
    pub fn ticks(&mut self) -> Vec<Tick<'_>> {
        self.live.iter_mut().map(|(&handle, l)| Tick { handle, inst: &mut l.inst, cost: &mut l.cost }).collect()
    }
    /// d2r bundles: removes the instances that failed their tick (as [`Self::advance`] does).
    pub fn reap(&mut self, failed: &[(u64, RuntimeError)]) {
        for (h, _) in failed {
            self.despawn(*h);
        }
    }
    pub fn get(&self, handle: u64) -> Option<&EffectInstance> {
        self.live.get(&handle).map(|l| &l.inst)
    }
    pub fn handles(&self) -> impl Iterator<Item = (u64, &str, &EffectInstance)> {
        self.live.iter().map(|(h, l)| (*h, l.key.as_str(), &l.inst))
    }
    fn snapshot(l: &Live) -> InstanceCost {
        let mut c = l.cost.clone();
        c.tick_ms_mean = if c.frames > 0 { c.tick_ms_total / c.frames as f64 } else { 0.0 };
        c.alive = (0..l.inst.layer_count()).map(|i| l.inst.alive(i)).sum();
        c.pool_slots = l.inst.pools.iter().map(|p| p.particles.len()).sum();
        c
    }
    fn finish(l: Live) -> InstanceCost {
        Self::snapshot(&l)
    }
    /// Cost of every live instance (plus `despawned` for removed ones).
    pub fn cost_report(&self) -> Vec<InstanceCost> {
        self.live.values().map(Self::snapshot).collect()
    }
}
